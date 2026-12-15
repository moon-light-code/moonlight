//! DLSS-G depth and motion vectors as the warped camera has them.
//! Adapted from tomk134/vodka-fw Build 30 (GPL-3.0-or-later), co-authored by
//! Claude Fable 5.2.
//!
//! A warped picture tagged with the rendered frame's depth, motion vectors and
//! camera gives DLSS-G inputs of two cameras, and the warp differs from frame
//! to frame. The frames it generates then do not carry the change of the warp
//! in even steps. Here the depth is re-projected to the warp's target camera
//! and the vectors lead from the warped picture to the preceding warped
//! picture. With the target camera in the frame's constants the warp is an
//! ordinary camera turn to DLSS-G. No distortion field is tagged, and a
//! translated target needs no special case.
//!
//! A motion vector times mvecScale is read as Streamline defines it: from a
//! pixel to its place in the preceding frame, in UV.

use std::sync::Arc;

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::s;

use super::{View, to_f32_16, transition};

pub(crate) const REST: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
const WRITE: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
const SLOTS: usize = 8;
const VIEWS: u32 = 4;
const DEPTH: DXGI_FORMAT = DXGI_FORMAT_R32_FLOAT;

const SHADER: &str = r#"
cbuffer Constants : register(b0) {
    row_major float4x4 now;
    row_major float4x4 before;
    float2 depthSize;
    float2 vectorSize;
    float2 mvecScale;
    float2 padding;
};
Texture2D<float> depthIn : register(t0);
Texture2D<float2> vectorsIn : register(t1);
RWTexture2D<float> depthOut : register(u0);
RWTexture2D<float2> vectorsOut : register(u1);

// Past the picture's edges the warp shows its mirror image.
float2 mirrored(float2 uv) {
    uv = abs(uv);
    return 1.0 - abs(1.0 - uv);
}

float depthAt(float2 uv) {
    int2 p = clamp(int2(mirrored(uv) * depthSize), int2(0, 0), int2(depthSize) - 1);
    return depthIn.Load(int3(p, 0));
}

float4 through(float4x4 m, float2 uv, float d) {
    return (uv.x * 2.0 - 1.0) * m[0] + (1.0 - uv.y * 2.0) * m[1] + d * m[2] + m[3];
}

// Where the warp `m` shows a rendered pixel.
float2 shown(float4x4 m, float2 uv, float d) {
    float4 c = through(m, uv, d);
    float2 to = float2(c.x, -c.y) / max(c.w, 1e-6) * 0.5 + 0.5;
    return c.w > 1e-6 ? to : uv;
}

// The rendered pixel this frame's warp shows at `q`: a first estimate and two
// fixed-point refinements. The warp never moves a pixel a tenth of the screen.
float2 source(float2 q) {
    float2 s = q - (shown(now, q, depthAt(q)) - q);
    s -= shown(now, s, depthAt(s)) - q;
    s -= shown(now, s, depthAt(s)) - q;
    return q + clamp(s - q, -0.1, 0.1);
}

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (all(float2(id.xy) < depthSize)) {
        float2 s = source((float2(id.xy) + 0.5) / depthSize);
        float d = depthAt(s);
        float4 c = through(now, s, d);
        depthOut[id.xy] = c.w > 1e-6 ? c.z / c.w : d;
    }
    if (all(float2(id.xy) < vectorSize)) {
        float2 q = (float2(id.xy) + 0.5) / vectorSize;
        float2 s = source(q);
        int2 p = clamp(int2(mirrored(s) * vectorSize), int2(0, 0), int2(vectorSize) - 1);
        // Its place in the preceding rendered frame, then where that frame's warp showed it.
        float2 was = s + vectorsIn.Load(int3(p, 0)) * mvecScale;
        vectorsOut[id.xy] = (shown(before, was, depthAt(s)) - q) / mvecScale;
    }
}
"#;

#[repr(C)]
struct Constants {
    now: [f32; 16],
    before: [f32; 16],
    depth_size: [f32; 2],
    vector_size: [f32; 2],
    mvec_scale: [f32; 2],
    padding: [f32; 2],
}

const WORDS: u32 = (size_of::<Constants>() / 4) as u32;

/// A frame shown as rendered: clip space to itself.
const IDENTITY: [f32; 16] = [
    1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Layout {
    depth: [u32; 2],
    vectors: [u32; 2],
    depth_srv: DXGI_FORMAT,
    vectors_srv: DXGI_FORMAT,
    vectors_out: DXGI_FORMAT,
}

impl Layout {
    fn new(
        depth: &D3D12_RESOURCE_DESC,
        vectors: &D3D12_RESOURCE_DESC,
        depth_size: [u32; 2],
        vectors_size: [u32; 2],
    ) -> Option<Self> {
        let readable = |d: &D3D12_RESOURCE_DESC, size: [u32; 2]| {
            d.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
                && d.DepthOrArraySize == 1
                && d.SampleDesc.Count == 1
                && !d.Flags.contains(D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE)
                && size
                    .iter()
                    .all(|n| (1..=D3D12_REQ_TEXTURE2D_U_OR_V_DIMENSION).contains(n))
                && u64::from(size[0]) <= d.Width
                && size[1] <= d.Height
        };
        if !readable(depth, depth_size) || !readable(vectors, vectors_size) {
            return None;
        }
        // Plane zero of a typeless depth/stencil resource is the depth.
        let depth_srv = match depth.Format {
            DXGI_FORMAT_R32_TYPELESS | DXGI_FORMAT_R32_FLOAT => DEPTH,
            DXGI_FORMAT_R16_TYPELESS | DXGI_FORMAT_R16_UNORM => DXGI_FORMAT_R16_UNORM,
            DXGI_FORMAT_R24G8_TYPELESS => DXGI_FORMAT_R24_UNORM_X8_TYPELESS,
            DXGI_FORMAT_R32G8X24_TYPELESS => DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS,
            _ => return None,
        };
        // DLSS-G reads the first two channels. Ours hold nothing else.
        let (vectors_srv, vectors_out) = match vectors.Format {
            DXGI_FORMAT_R16G16_TYPELESS | DXGI_FORMAT_R16G16_FLOAT => {
                (DXGI_FORMAT_R16G16_FLOAT, DXGI_FORMAT_R16G16_FLOAT)
            }
            DXGI_FORMAT_R32G32_TYPELESS | DXGI_FORMAT_R32G32_FLOAT => {
                (DXGI_FORMAT_R32G32_FLOAT, DXGI_FORMAT_R32G32_FLOAT)
            }
            DXGI_FORMAT_R16G16B16A16_TYPELESS | DXGI_FORMAT_R16G16B16A16_FLOAT => {
                (DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_R16G16_FLOAT)
            }
            DXGI_FORMAT_R32G32B32A32_TYPELESS | DXGI_FORMAT_R32G32B32A32_FLOAT => {
                (DXGI_FORMAT_R32G32B32A32_FLOAT, DXGI_FORMAT_R32G32_FLOAT)
            }
            _ => return None,
        };
        Some(Self {
            depth: depth_size,
            vectors: vectors_size,
            depth_srv,
            vectors_srv,
            vectors_out,
        })
    }
}

struct Pass {
    root: ID3D12RootSignature,
    pipeline: ID3D12PipelineState,
    heap: ID3D12DescriptorHeap,
    slots: [Arc<()>; SLOTS],
}

impl Pass {
    fn new(device: &ID3D12Device) -> windows::core::Result<Self> {
        let range = |kind, at| D3D12_DESCRIPTOR_RANGE {
            RangeType: kind,
            NumDescriptors: 2,
            OffsetInDescriptorsFromTableStart: at,
            ..Default::default()
        };
        let ranges = [
            range(D3D12_DESCRIPTOR_RANGE_TYPE_SRV, 0),
            range(D3D12_DESCRIPTOR_RANGE_TYPE_UAV, 2),
        ];
        let root = crate::host::root_signature_from_params(
            device,
            &[
                crate::host::root_param_constants(0, WORDS),
                D3D12_ROOT_PARAMETER {
                    ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
                    Anonymous: D3D12_ROOT_PARAMETER_0 {
                        DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE {
                            NumDescriptorRanges: ranges.len() as u32,
                            pDescriptorRanges: ranges.as_ptr(),
                        },
                    },
                    ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
                },
            ],
        )?;
        let code = crate::host::compile(SHADER, s!("main"), s!("cs_5_1"))?;
        // SAFETY: the PSO description borrows the root and bytecode for creation.
        unsafe {
            let pipeline =
                device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                    pRootSignature: std::mem::transmute_copy(&root),
                    CS: D3D12_SHADER_BYTECODE {
                        pShaderBytecode: code.as_ptr().cast(),
                        BytecodeLength: code.len(),
                    },
                    ..Default::default()
                })?;
            let heap = device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                NumDescriptors: SLOTS as u32 * VIEWS,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })?;
            Ok(Self {
                root,
                pipeline,
                heap,
                slots: std::array::from_fn(|_| Arc::new(())),
            })
        }
    }
}

struct Targets {
    layout: Layout,
    depth: ID3D12Resource,
    vectors: ID3D12Resource,
}

impl Targets {
    fn new(device: &ID3D12Device, layout: Layout) -> Option<Self> {
        for (format, write) in [
            (layout.depth_srv, false),
            (layout.vectors_srv, false),
            (DEPTH, true),
            (layout.vectors_out, true),
        ] {
            let mut support = D3D12_FEATURE_DATA_FORMAT_SUPPORT {
                Format: format,
                ..Default::default()
            };
            // SAFETY: a plain query into a matching, live support structure.
            unsafe {
                device
                    .CheckFeatureSupport(
                        D3D12_FEATURE_FORMAT_SUPPORT,
                        (&raw mut support).cast(),
                        size_of_val(&support) as u32,
                    )
                    .ok()?;
            }
            let mut required = D3D12_FORMAT_SUPPORT1_TEXTURE2D | D3D12_FORMAT_SUPPORT1_SHADER_LOAD;
            if write {
                required |= D3D12_FORMAT_SUPPORT1_TYPED_UNORDERED_ACCESS_VIEW;
                if !support
                    .Support2
                    .contains(D3D12_FORMAT_SUPPORT2_UAV_TYPED_STORE)
                {
                    return None;
                }
            }
            if !support.Support1.contains(required) {
                return None;
            }
        }
        let texture = |[width, height]: [u32; 2], format| {
            let heap = D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_DEFAULT,
                ..Default::default()
            };
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: u64::from(width),
                Height: height,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                ..Default::default()
            };
            let mut made: Option<ID3D12Resource> = None;
            // SAFETY: checked extent and typed UAV format, default heap.
            unsafe {
                device
                    .CreateCommittedResource(
                        &heap,
                        D3D12_HEAP_FLAG_NONE,
                        &desc,
                        REST,
                        None,
                        &mut made,
                    )
                    .ok()?;
            }
            made.inspect(|t| crate::hostmem::committed(crate::hostmem::Pool::FrameGen, &heap, t))
        };
        Some(Self {
            layout,
            depth: texture(layout.depth, DEPTH)?,
            vectors: texture(layout.vectors, layout.vectors_out)?,
        })
    }
}

/// The calling list holds this through its completion fence. No modulo reuse
/// of live descriptor ranges.
#[must_use]
pub(crate) struct Hold {
    _slot: Arc<()>,
    _pass: Arc<Pass>,
    _targets: Arc<Targets>,
    _resources: [ID3D12Resource; 2],
}

/// What to tag in place of the title's depth and motion vectors, in `REST`
/// and of the same extents.
pub(crate) struct Output {
    pub(crate) depth: ID3D12Resource,
    pub(crate) vectors: ID3D12Resource,
    _hold: Hold,
}

/// A frame's pass, textures and descriptor slot. Everything that can fail is
/// done before the frame's constants name the warped camera.
pub(crate) struct Ready {
    slot: usize,
    lease: Arc<()>,
    pass: Arc<Pass>,
    targets: Arc<Targets>,
}

/// Each presenter owns the pass, one pair of textures and the preceding
/// frame's warp. The same graphics queue writes the pair each frame after the
/// preceding Present. A replaced pair lives on in the lists that name it.
#[derive(Default)]
pub(crate) struct Reproject {
    pass: Option<Arc<Pass>>,
    targets: Option<Arc<Targets>>,
    /// The preceding frame's rendered clip space to its warp's target clip
    /// space. `None` when it was shown as rendered.
    pub(crate) before: Option<[f32; 16]>,
}

impl Reproject {
    /// `Ok(None)` leaves this frame unwarped: lists in flight hold every
    /// descriptor slot. An error is permanent for these inputs.
    pub(crate) fn ready(
        &mut self,
        device: &ID3D12Device,
        depth: &ID3D12Resource,
        depth_size: [u32; 2],
        vectors: &ID3D12Resource,
        vectors_size: [u32; 2],
        mvec_scale: [f32; 2],
    ) -> Result<Option<Ready>, String> {
        if !mvec_scale.into_iter().all(f32::is_normal) {
            return Ok(None);
        }
        // SAFETY: the caller owns both textures.
        let (depth_desc, vectors_desc) = unsafe { (depth.GetDesc(), vectors.GetDesc()) };
        let layout = Layout::new(&depth_desc, &vectors_desc, depth_size, vectors_size)
            .ok_or_else(|| {
                format!(
                    "unsupported depth (format {}) or motion vectors (format {})",
                    depth_desc.Format.0, vectors_desc.Format.0
                )
            })?;
        if self.pass.is_none() {
            let pass = Pass::new(device).map_err(|e| format!("re-projection pass: {e}"))?;
            self.pass = Some(Arc::new(pass));
        }
        let Some(pass) = self.pass.clone() else {
            return Err("missing re-projection pass".into());
        };
        let Some(slot) = pass.slots.iter().position(|s| Arc::strong_count(s) == 1) else {
            return Ok(None);
        };
        if self.targets.as_ref().is_none_or(|t| t.layout != layout) {
            let made = Targets::new(device, layout)
                .ok_or_else(|| format!("re-projection targets {layout:?}"))?;
            tracing::info!(?layout, "frame warp: DLSS-G input re-projection targets created");
            self.targets = Some(Arc::new(made));
        }
        let Some(targets) = self.targets.clone() else {
            return Err("missing re-projection targets".into());
        };
        Ok(Some(Ready {
            slot,
            lease: pass.slots[slot].clone(),
            pass,
            targets,
        }))
    }
}

impl Ready {
    /// Records the pass unless this frame and the preceding one are both shown
    /// as rendered, where the title's own depth and vectors are right. `depth`
    /// and `vectors` enter and leave in `REST`. `target` is the camera the
    /// recorded warp shows. Returns this frame's warp for the next frame's
    /// `before`, and what to tag.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn record(
        self,
        device: &ID3D12Device,
        list: &ID3D12GraphicsCommandList,
        depth: &ID3D12Resource,
        vectors: &ID3D12Resource,
        rendered: &View,
        target: Option<&View>,
        before: Option<[f32; 16]>,
        mvec_scale: [f32; 2],
    ) -> (Option<[f32; 16]>, Option<Output>) {
        let now = target
            .map(|target| to_f32_16(&rendered.clip_to_clip_of(target)))
            .filter(|m| m.iter().all(|v| v.is_finite()));
        if now.is_none() && before.is_none() {
            return (None, None);
        }
        let Self {
            slot,
            lease,
            pass,
            targets,
        } = self;
        let layout = targets.layout;
        let cb = Constants {
            now: now.unwrap_or(IDENTITY),
            before: before.unwrap_or(IDENTITY),
            depth_size: layout.depth.map(|n| n as f32),
            vector_size: layout.vectors.map(|n| n as f32),
            mvec_scale,
            padding: [0.0; 2],
        };
        let [x, y] = [0, 1].map(|i| layout.depth[i].max(layout.vectors[i]).div_ceil(8));
        // SAFETY: the slot is exclusively leased until this list retires. Both
        // inputs are in REST. Only our two private textures change state here.
        unsafe {
            let step =
                device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
            let offset = slot as u32 * VIEWS * step;
            let cpu = |i: u32| D3D12_CPU_DESCRIPTOR_HANDLE {
                ptr: pass.heap.GetCPUDescriptorHandleForHeapStart().ptr
                    + (offset + i * step) as usize,
            };
            let gpu = D3D12_GPU_DESCRIPTOR_HANDLE {
                ptr: pass.heap.GetGPUDescriptorHandleForHeapStart().ptr + u64::from(offset),
            };
            for (i, src, dst, format) in [
                (0, depth, &targets.depth, layout.depth_srv),
                (1, vectors, &targets.vectors, layout.vectors_srv),
            ] {
                let srv = D3D12_SHADER_RESOURCE_VIEW_DESC {
                    Format: format,
                    ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                    Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                    Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                        Texture2D: D3D12_TEX2D_SRV {
                            MipLevels: 1,
                            ..Default::default()
                        },
                    },
                };
                device.CreateShaderResourceView(src, Some(&srv), cpu(i));
                // These are our own fully typed, single-mip textures.
                device.CreateUnorderedAccessView(dst, None, None, cpu(i + 2));
            }
            list.SetDescriptorHeaps(&[Some(pass.heap.clone())]);
            list.SetComputeRootSignature(&pass.root);
            list.SetPipelineState(&pass.pipeline);
            list.SetComputeRoot32BitConstants(0, WORDS, (&raw const cb).cast(), 0);
            list.SetComputeRootDescriptorTable(1, gpu);
            let barriers = |from, to| {
                [
                    transition(&targets.depth, from, to),
                    transition(&targets.vectors, from, to),
                ]
            };
            list.ResourceBarrier(&barriers(REST, WRITE));
            list.Dispatch(x, y, 1);
            list.ResourceBarrier(&barriers(WRITE, REST));
        }
        let output = Output {
            depth: targets.depth.clone(),
            vectors: targets.vectors.clone(),
            _hold: Hold {
                _slot: lease,
                _pass: pass,
                _targets: targets,
                _resources: [depth.clone(), vectors.clone()],
            },
        };
        (now, Some(output))
    }
}

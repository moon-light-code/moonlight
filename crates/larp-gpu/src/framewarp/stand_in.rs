//! The layer's own warp, in place of NVIDIA's runtime: a picture drawn with
//! one camera shown as a camera turned from it would see it.
//!
//! `LARP_FRAME_WARP_BACKEND=reproject`, with Frame Warp of every picture
//! shown (`super::each`). It is not Reflex 2 and does not stand in for it:
//! it turns the picture and nothing else. A turn of the camera about its own
//! place moves every point of the picture the same way whatever its depth,
//! so for a turn this is exact; the little the camera of a third-person view
//! moves as it turns (`super::orbit_view`, at most 5 cm) is left out, nothing
//! is drawn where the turn uncovers what the picture never held (the edge's
//! texels are stretched over it), and nothing in the picture moves on its
//! own. It is here so that the path around the warp (which camera a
//! generated picture is taken as drawn with, where each picture is aimed,
//! the interface laid on last) can be seen and measured on a machine without
//! `nvngx_latewarp.dll`.
//!
//! Vectors are rows and matrices stand to their right, as in
//! [`crate::dlssfg::View`]; clip space has x to the right and y up, both
//! from -1 to 1, and the camera looks down its negative third axis.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use crate::dlssfg::View;

type M3 = [[f64; 3]; 3];

fn mul(a: &M3, b: &M3) -> M3 {
    std::array::from_fn(|i| std::array::from_fn(|j| (0..3).map(|k| a[i][k] * b[k][j]).sum()))
}

fn inverse(m: &M3) -> Option<M3> {
    let cofactor = |i: usize, j: usize| {
        let (a, b) = ((i + 1) % 3, (i + 2) % 3);
        let (c, d) = ((j + 1) % 3, (j + 2) % 3);
        m[a][c] * m[b][d] - m[a][d] * m[b][c]
    };
    let det: f64 = (0..3).map(|j| m[0][j] * cofactor(0, j)).sum();
    if !det.is_finite() || det.abs() < 1e-12 {
        return None;
    }
    Some(std::array::from_fn(|i| {
        std::array::from_fn(|j| cofactor(j, i) / det)
    }))
}

/// A direction in a camera's space to its place in the picture, as x, y and
/// w of clip space: the rows of `to_clip` a direction meets, without depth.
fn projection(to_clip: &[[f64; 4]; 4]) -> M3 {
    std::array::from_fn(|i| [to_clip[i][0], to_clip[i][1], to_clip[i][3]])
}

fn turn(m: &[[f64; 4]; 4]) -> M3 {
    std::array::from_fn(|i| std::array::from_fn(|j| m[i][j]))
}

/// Where the picture the camera `target` would see takes each of its points
/// from in the picture drawn with `rendered`, both standing at one place:
/// `(x, y, 1) * H` for a point of the target's picture is that point in the
/// drawn picture, to be divided by its third number. `None` if a projection
/// cannot be inverted.
pub(crate) fn homography(target: &View, rendered: &View) -> Option<M3> {
    let back = inverse(&projection(&target.to_clip))?;
    let h = mul(
        &mul(
            &mul(&back, &turn(&target.to_world)),
            &turn(&rendered.from_world),
        ),
        &projection(&rendered.to_clip),
    );
    // Scaled so that the picture's middle keeps a third number of one: the
    // shader's numbers stay near one whatever the projections' signs.
    let scale = h[2][2];
    if !scale.is_finite() || scale.abs() < 1e-9 || !h.iter().flatten().all(|v| v.is_finite()) {
        return None;
    }
    Some(h.map(|row| row.map(|v| v / scale)))
}

const SOURCE: &str = r#"
Texture2D<float4> picture : register(t0);
SamplerState edge : register(s0);
cbuffer Params : register(b0) {
    float3 row0; float pad0;
    float3 row1; float pad1;
    float3 row2; float pad2;
};
struct Corner {
    float4 at : SV_Position;
    float2 uv : TEXCOORD0;
};
Corner corner(uint i : SV_VertexID) {
    Corner c;
    c.uv = float2(float(i & 1), float(i >> 1)) * 2.0;
    c.at = float4(c.uv.x * 2.0 - 1.0, 1.0 - c.uv.y * 2.0, 0.0, 1.0);
    return c;
}
float4 texel(Corner c) : SV_Target {
    float2 at = float2(c.uv.x * 2.0 - 1.0, 1.0 - c.uv.y * 2.0);
    float3 from = at.x * row0 + at.y * row1 + row2;
    // Behind the drawn camera (no turn the warp is asked for comes near it): as drawn.
    if (from.z < 0.05) {
        return picture.SampleLevel(edge, c.uv, 0.0);
    }
    float2 drawn = from.xy / from.z;
    return picture.SampleLevel(edge, float2(drawn.x * 0.5 + 0.5, 0.5 - drawn.y * 0.5), 0.0);
}
"#;

/// Views of pictures, in a heap of ours used as a ring: a view lasts until
/// its list has run, and a warp records one.
const VIEWS: u32 = 32;

struct Pass {
    views: ID3D12DescriptorHeap,
    cpu: usize,
    gpu: u64,
    step: u32,
    next: AtomicU32,
    root: ID3D12RootSignature,
    made: Mutex<Vec<(i32, Option<ID3D12PipelineState>)>>,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Pass {}
// SAFETY: as above.
unsafe impl Sync for Pass {}

static PASS: OnceLock<Option<Pass>> = OnceLock::new();

fn pass(device: &ID3D12Device) -> Option<&'static Pass> {
    PASS.get_or_init(|| match Pass::new(device) {
        Ok(pass) => Some(pass),
        Err(e) => {
            tracing::warn!(error = %e, "frame warp (the layer's own): nothing to draw it with; pictures are shown as they are");
            None
        }
    })
    .as_ref()
}

impl Pass {
    fn new(device: &ID3D12Device) -> windows::core::Result<Pass> {
        let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        let range = D3D12_DESCRIPTOR_RANGE {
            RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
            NumDescriptors: 1,
            BaseShaderRegister: 0,
            RegisterSpace: 0,
            OffsetInDescriptorsFromTableStart: D3D12_DESCRIPTOR_RANGE_OFFSET_APPEND,
        };
        let params = [
            D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE {
                        NumDescriptorRanges: 1,
                        pDescriptorRanges: &range,
                    },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
            },
            D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    Constants: D3D12_ROOT_CONSTANTS {
                        ShaderRegister: 0,
                        RegisterSpace: 0,
                        Num32BitValues: 12,
                    },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
            },
        ];
        let sampler = D3D12_STATIC_SAMPLER_DESC {
            Filter: D3D12_FILTER_MIN_MAG_MIP_LINEAR,
            AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            ComparisonFunc: D3D12_COMPARISON_FUNC_NEVER,
            MaxLOD: f32::MAX,
            ShaderRegister: 0,
            RegisterSpace: 0,
            ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
            ..Default::default()
        };
        let desc = D3D12_ROOT_SIGNATURE_DESC {
            NumParameters: params.len() as u32,
            pParameters: params.as_ptr(),
            NumStaticSamplers: 1,
            pStaticSamplers: &sampler,
            Flags: D3D12_ROOT_SIGNATURE_FLAG_NONE,
        };
        // SAFETY: the description points at the live parameters, range and
        // sampler; the blob's bytes are used before it is dropped; plain
        // heap creation and queries.
        unsafe {
            let mut blob: Option<windows::Win32::Graphics::Direct3D::ID3DBlob> = None;
            D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)?;
            let blob = blob.ok_or_else(windows::core::Error::empty)?;
            let bytes = std::slice::from_raw_parts(
                blob.GetBufferPointer().cast::<u8>(),
                blob.GetBufferSize(),
            );
            let root: ID3D12RootSignature = device.CreateRootSignature(0, bytes)?;
            let views: ID3D12DescriptorHeap =
                device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: kind,
                    NumDescriptors: VIEWS,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    NodeMask: 0,
                })?;
            Ok(Pass {
                cpu: views.GetCPUDescriptorHandleForHeapStart().ptr,
                gpu: views.GetGPUDescriptorHandleForHeapStart().ptr,
                step: device.GetDescriptorHandleIncrementSize(kind),
                views,
                next: AtomicU32::new(0),
                root,
                made: Mutex::default(),
            })
        }
    }

    fn pipeline(&self, device: &ID3D12Device, format: DXGI_FORMAT) -> Option<ID3D12PipelineState> {
        let mut made = self.made.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, pipeline)) = made.iter().find(|m| m.0 == format.0) {
            return pipeline.clone();
        }
        let pipeline = match self.make(device, format) {
            Ok(pipeline) => Some(pipeline),
            Err(e) => {
                tracing::warn!(error = %e, format = format.0, "frame warp (the layer's own): no pipeline for this format; pictures are shown as they are");
                None
            }
        };
        made.push((format.0, pipeline.clone()));
        pipeline
    }

    /// The pipeline for `format` if it is made, without waiting for one being made.
    fn ready(&self, format: DXGI_FORMAT) -> Option<ID3D12PipelineState> {
        let made = self.made.try_lock().ok()?;
        made.iter()
            .find(|m| m.0 == format.0)
            .and_then(|m| m.1.clone())
    }

    fn make(
        &self,
        device: &ID3D12Device,
        format: DXGI_FORMAT,
    ) -> windows::core::Result<ID3D12PipelineState> {
        use windows::core::s;
        let vs = crate::host::compile(SOURCE, s!("corner"), s!("vs_5_1"))?;
        let ps = crate::host::compile(SOURCE, s!("texel"), s!("ps_5_1"))?;
        let code = |bytes: &[u8]| D3D12_SHADER_BYTECODE {
            pShaderBytecode: bytes.as_ptr().cast(),
            BytecodeLength: bytes.len(),
        };
        let mut blending = D3D12_BLEND_DESC::default();
        blending.RenderTarget[0].RenderTargetWriteMask = D3D12_COLOR_WRITE_ENABLE_ALL.0 as u8;
        let mut targets = [DXGI_FORMAT_UNKNOWN; 8];
        targets[0] = format;
        // SAFETY: the description points at live data through the call.
        unsafe {
            let desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&self.root),
                VS: code(&vs[..]),
                PS: code(&ps[..]),
                BlendState: blending,
                SampleMask: u32::MAX,
                RasterizerState: D3D12_RASTERIZER_DESC {
                    FillMode: D3D12_FILL_MODE_SOLID,
                    CullMode: D3D12_CULL_MODE_NONE,
                    DepthClipEnable: true.into(),
                    ..Default::default()
                },
                PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
                NumRenderTargets: 1,
                RTVFormats: targets,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                ..Default::default()
            };
            device.CreateGraphicsPipelineState(&desc)
        }
    }
}

/// Makes what pictures of `format` are drawn with, once, on a thread of its
/// own: the driver may take seconds over a pipeline (5.4 s were read while
/// the title's own were being made), and [`record`] is called where a
/// picture is on its way to the screen. Until it is made nothing is drawn.
pub(crate) fn prepare(format: DXGI_FORMAT) {
    static ASKED: Mutex<Vec<i32>> = Mutex::new(Vec::new());
    {
        let mut asked = ASKED.lock().unwrap_or_else(|e| e.into_inner());
        if asked.contains(&format.0) {
            return;
        }
        asked.push(format.0);
    }
    let spawned = std::thread::Builder::new()
        .name("frame warp: own pipeline".to_owned())
        .spawn(move || {
            let Some(host) = crate::host::host() else {
                return;
            };
            let began = std::time::Instant::now();
            let made = pass(&host.device)
                .is_some_and(|pass| pass.pipeline(&host.device, format).is_some());
            tracing::info!(
                format = format.0,
                made,
                ms = began.elapsed().as_millis() as u64,
                "frame warp (the layer's own): what pictures are turned with"
            );
        });
    if let Err(error) = spawned {
        tracing::warn!(%error, "frame warp (the layer's own): no thread to make its pipeline on; pictures are shown as they are");
    }
}

/// Records into `list`, a list of the layer's own, the draw of `picture`
/// (readable by pixel shaders, of `format`), drawn with the camera
/// `rendered`, over all of `back` (a render target of `size` and the same
/// format, another texture than `picture`) as the camera `target` would see
/// it. The draw sets the list's descriptor heap, root signature, pipeline,
/// target, viewport, scissor and topology and puts none of them back. False
/// if nothing was drawn: the two cameras do not give a turn, or what it is
/// drawn with is not made ([`prepare`]).
#[allow(clippy::too_many_arguments)]
pub(crate) fn record(
    host: &crate::host::Host,
    list: &ID3D12GraphicsCommandList,
    back: &ID3D12Resource,
    size: [u32; 2],
    format: DXGI_FORMAT,
    picture: &ID3D12Resource,
    target: &View,
    rendered: &View,
) -> bool {
    let Some(h) = homography(target, rendered) else {
        return false;
    };
    let Some(pass) = PASS.get().and_then(Option::as_ref) else {
        return false;
    };
    let Some(pipeline) = pass.ready(format) else {
        return false;
    };
    let slot = pass.next.fetch_add(1, Ordering::Relaxed) % VIEWS;
    let view = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: format,
        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2D: D3D12_TEX2D_SRV {
                MostDetailedMip: 0,
                MipLevels: 1,
                ..Default::default()
            },
        },
    };
    let cpu = D3D12_CPU_DESCRIPTOR_HANDLE {
        ptr: pass.cpu + (slot * pass.step) as usize,
    };
    let gpu = D3D12_GPU_DESCRIPTOR_HANDLE {
        ptr: pass.gpu + u64::from(slot * pass.step),
    };
    let to = host.rtv(0, Some(back), None);
    let mut constants = [0.0f32; 12];
    for (i, row) in h.iter().enumerate() {
        for (j, v) in row.iter().enumerate() {
            constants[i * 4 + j] = *v as f32;
        }
    }
    // SAFETY: an open list; a slot of our heap; live resources and objects
    // (the pass's own live as long as the process).
    unsafe {
        host.device
            .CreateShaderResourceView(picture, Some(&view), cpu);
        list.SetDescriptorHeaps(&[Some(pass.views.clone())]);
        list.SetGraphicsRootSignature(&pass.root);
        list.SetPipelineState(&pipeline);
        list.SetGraphicsRootDescriptorTable(0, gpu);
        list.SetGraphicsRoot32BitConstants(1, constants.len() as u32, constants.as_ptr().cast(), 0);
        list.OMSetRenderTargets(1, Some(&to), false, None);
        list.RSSetViewports(&[D3D12_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: size[0] as f32,
            Height: size[1] as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        }]);
        list.RSSetScissorRects(&[RECT {
            left: 0,
            top: 0,
            right: size[0] as i32,
            bottom: size[1] as i32,
        }]);
        list.IASetPrimitiveTopology(windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY(
            4,
        ));
        list.DrawInstanced(3, 1, 0, 0);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn camera(yaw_right: f64, pitch_up: f64) -> View {
        // Looking along the world's y, the world's z up.
        let fov = 1.0f64;
        let aspect = 16.0 / 9.0;
        let (sx, sy) = (1.0 / ((fov / 2.0).tan() * aspect), 1.0 / (fov / 2.0).tan());
        let base = View {
            to_world: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, -1.0, 0.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
            from_world: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 0.0, -1.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
            to_clip: [
                [sx, 0.0, 0.0, 0.0],
                [0.0, sy, 0.0, 0.0],
                [0.0, 0.0, 0.0001, -1.0],
                [0.0, 0.0, 0.1, 0.0],
            ],
            from_clip: [
                [1.0 / sx, 0.0, 0.0, 0.0],
                [0.0, 1.0 / sy, 0.0, 0.0],
                [0.0, 0.0, 0.0, 10.0],
                [0.0, 0.0, -1.0, 0.001],
            ],
            near: 0.1,
            far: 1000.0,
            fov: fov as f32,
            aspect: aspect as f32,
        };
        super::super::orbit_view(&base, yaw_right, pitch_up, 0.0)
    }

    fn through(h: &M3, x: f64, y: f64) -> (f64, f64) {
        let p: [f64; 3] = std::array::from_fn(|j| x * h[0][j] + y * h[1][j] + h[2][j]);
        (p[0] / p[2], p[1] / p[2])
    }

    #[test]
    fn the_same_camera_takes_each_point_from_itself() {
        let v = camera(0.3, -0.1);
        let h = homography(&v, &v).unwrap();
        for (x, y) in [(0.0, 0.0), (1.0, 1.0), (-0.7, 0.4)] {
            let (fx, fy) = through(&h, x, y);
            assert!((fx - x).abs() < 1e-12 && (fy - y).abs() < 1e-12);
        }
    }

    #[test]
    fn a_camera_turned_right_takes_its_middle_from_the_right_of_the_picture() {
        let drawn = camera(0.0, 0.0);
        let turned = camera(0.02, 0.0);
        let h = homography(&turned, &drawn).unwrap();
        let (x, y) = through(&h, 0.0, 0.0);
        let sx = drawn.to_clip[0][0];
        assert!((x - 0.02f64.tan() * sx).abs() < 1e-9, "x={x}");
        assert!(y.abs() < 1e-12);
        // And what was the drawn picture's middle is now to the left of the middle.
        let back = homography(&drawn, &turned).unwrap();
        let (x, _) = through(&back, 0.0, 0.0);
        assert!((x + 0.02f64.tan() * sx).abs() < 1e-9);
    }

    #[test]
    fn a_camera_turned_up_takes_its_middle_from_above() {
        let drawn = camera(0.0, 0.0);
        let turned = camera(0.0, 0.015);
        let h = homography(&turned, &drawn).unwrap();
        let (x, y) = through(&h, 0.0, 0.0);
        let sy = drawn.to_clip[1][1];
        assert!(
            x.abs() < 1e-12 && (y - 0.015f64.tan() * sy).abs() < 1e-9,
            "y={y}"
        );
    }

    #[test]
    fn a_point_of_the_world_is_found_where_it_was_drawn() {
        // A direction in the world, seen by both cameras: where the turned
        // one has it, the warp must read where the drawn one had it.
        let drawn = camera(0.1, 0.05);
        let turned = camera(0.13, 0.02);
        let seen = |v: &View, d: [f64; 3]| {
            let c: [f64; 3] =
                std::array::from_fn(|j| (0..3).map(|i| d[i] * v.from_world[i][j]).sum());
            (
                c[0] * v.to_clip[0][0] / -c[2],
                c[1] * v.to_clip[1][1] / -c[2],
            )
        };
        let h = homography(&turned, &drawn).unwrap();
        for d in [[0.1, 1.0, 0.05], [0.3, 1.0, -0.1], [-0.2, 1.0, 0.2]] {
            let (tx, ty) = seen(&turned, d);
            let (dx, dy) = seen(&drawn, d);
            let (fx, fy) = through(&h, tx, ty);
            assert!((fx - dx).abs() < 1e-9 && (fy - dy).abs() < 1e-9, "{d:?}");
        }
    }
}

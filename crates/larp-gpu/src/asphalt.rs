//! Opt-in via LARP_DLSS_ROAD_FILTER=1. Suppress isolated dark light samples on continuous ground before DLSS SR.
//! In the sharpening path, also check the reconstructed image before sharpening.
//! Each stage owns a different scratch texture, heap, and pipeline.
//! Buffer addresses are hints only. Pin the resources, check freshness, formats and sizes,
//! and skip processing whenever the expected render targets cannot be confirmed.
use crate::barriers::{ACCESS_SHADER_RESOURCE, LAYOUT_UNORDERED_ACCESS};
use crate::host::HostList;
use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;
// Each dispatch needs five SRVs and one UAV, with a separate ring per stage.
const VIEWS: u32 = 32 * 6;
const FIRST: [u32; 6] = [0; 6];
const CONSTANTS: u32 = 4;
// A CPU frame token can advance before the preceding list is upscaled.
// Preserve only resource identities, never a copy of the preceding image.
// A six-target binding can refresh a set identified by a known road draw.
#[derive(Clone, Copy)]
struct Targets {
    frame: u64,
    addresses: [usize; 3],
    depth: usize,
    draw: u64,
}

pub(crate) fn enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var("LARP_DLSS_ROAD_FILTER").as_deref() == Ok("1"))
}

impl Targets {
    fn matches(&self, now: u64, depth: usize) -> bool {
        depth != 0
            && self.depth == depth
            && now.saturating_sub(self.frame) <= 1
            && now.saturating_sub(self.draw) <= 2
    }
}

static LAST: Mutex<Option<Targets>> = Mutex::new(None);

pub(crate) fn note(addresses: [usize; 3], depth: usize) {
    let frame = crate::frame::current();
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    *last = Some(Targets {
        frame,
        addresses,
        depth,
        draw: frame,
    });
}

pub(crate) fn bound(slots: &[(usize, u32)], depth: usize) {
    const FORMATS: [u32; 6] = [29, 28, 28, 28, 34, 28];
    if slots.len() != FORMATS.len()
        || !slots
            .iter()
            .zip(FORMATS)
            .all(|(&(r, fmt), expected)| r != 0 && (fmt == 0 || fmt == expected))
    {
        return;
    }
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let Some(t) = last.as_mut() else { return };
    let frame = crate::frame::current();
    if depth == t.depth
        && t.addresses == [slots[0].0, slots[1].0, slots[3].0]
        && frame.saturating_sub(t.draw) <= 2
    {
        t.frame = frame;
    }
}

fn give_up(why: String) {
    tracing::warn!("asphalt: {why}");
}

struct Pass {
    views: ID3D12DescriptorHeap,
    cpu: usize,
    gpu: u64,
    step: u32,
    next: AtomicU32,
    root: ID3D12RootSignature,
    pipeline: OnceLock<Option<ID3D12PipelineState>>,
    copy: Mutex<Option<ID3D12Resource>>,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Pass {}
// SAFETY: as above.
unsafe impl Sync for Pass {}

fn pass(device: &ID3D12Device, post: bool) -> Option<&'static Pass> {
    static PASS: OnceLock<Option<Pass>> = OnceLock::new();
    static HIGH: OnceLock<Option<Pass>> = OnceLock::new();
    (if post { &HIGH } else { &PASS })
        .get_or_init(|| {
            Pass::new(device)
                .map_err(|e| give_up(format!("its heap or root signature ({e})")))
                .ok()
        })
        .as_ref()
}

impl Pass {
    fn new(device: &ID3D12Device) -> windows::core::Result<Pass> {
        let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        let range = |kind, at| D3D12_DESCRIPTOR_RANGE {
            RangeType: kind,
            NumDescriptors: if at == 0 { 5 } else { 1 },
            BaseShaderRegister: 0,
            RegisterSpace: 0,
            OffsetInDescriptorsFromTableStart: at,
        };
        // Five input SRVs followed by the scratch UAV.
        let ranges = [
            range(D3D12_DESCRIPTOR_RANGE_TYPE_SRV, 0),
            range(D3D12_DESCRIPTOR_RANGE_TYPE_UAV, 5),
        ];
        let params = [
            crate::host::root_param_constants(0, CONSTANTS),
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
        ];
        let desc = D3D12_ROOT_SIGNATURE_DESC {
            NumParameters: params.len() as u32,
            pParameters: params.as_ptr(),
            NumStaticSamplers: 0,
            pStaticSamplers: std::ptr::null(),
            Flags: D3D12_ROOT_SIGNATURE_FLAG_NONE,
        };
        // SAFETY: the description points at the live parameters and ranges;
        // the blob's bytes are used before it is dropped; plain heap creation.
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
                pipeline: OnceLock::new(),
                copy: Mutex::new(None),
            })
        }
    }

    /// The lighting repair kernel.
    fn pipeline(&self, device: &ID3D12Device, post: bool) -> Option<&ID3D12PipelineState> {
        self.pipeline
            .get_or_init(|| {
                let made = self.make(device, post);
                made.map_err(|e| give_up(format!("road pipeline ({e})")))
                    .ok()
            })
            .as_ref()
    }

    fn make(
        &self,
        device: &ID3D12Device,
        post: bool,
    ) -> windows::core::Result<ID3D12PipelineState> {
        use windows::core::s;
        let source = if post {
            include_str!("asphalt_high.hlsl")
        } else {
            include_str!("asphalt.hlsl")
        };
        let code = crate::host::compile(source, s!("main"), s!("cs_5_1"))?;
        // SAFETY: the description points at the live code and root signature.
        unsafe {
            device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&self.root),
                CS: D3D12_SHADER_BYTECODE {
                    pShaderBytecode: code.as_ptr().cast(),
                    BytecodeLength: code.len(),
                },
                ..Default::default()
            })
        }
    }

    /// Our scratch UAV texture matching `desc`'s size and format.
    fn copy(&self, device: &ID3D12Device, desc: &D3D12_RESOURCE_DESC) -> Option<ID3D12Resource> {
        let mut copy = self.copy.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(c) = copy.as_ref() {
            // SAFETY: a live resource.
            let d = unsafe { c.GetDesc() };
            if (d.Width, d.Height, d.Format) == (desc.Width, desc.Height, desc.Format) {
                return Some(c.clone());
            }
        }
        if desc.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D
            || desc.DepthOrArraySize != 1
            || desc.SampleDesc.Count != 1
        {
            give_up(format!("the output is no plain 2D texture ({desc:?})"));
            return None;
        }
        if !usable(device, desc.Format) {
            give_up(format!(
                "the output's format {} cannot be loaded and stored by shaders on this host",
                desc.Format.0
            ));
            return None;
        }
        let made_desc = D3D12_RESOURCE_DESC {
            MipLevels: 1,
            Alignment: 0,
            Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            ..*desc
        };
        let heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..Default::default()
        };
        let mut made: Option<ID3D12Resource> = None;
        // SAFETY: create a texture in UAV layout and return it to that layout
        // after each upscale.
        let result = unsafe {
            device.CreateCommittedResource(
                &heap,
                D3D12_HEAP_FLAG_NONE,
                &made_desc,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                None,
                &mut made,
            )
        };
        let made = match (result, made) {
            (Ok(()), Some(t)) => t,
            (result, _) => {
                give_up(format!(
                    "a scratch target ({}x{}, format {}: {result:?})",
                    desc.Width, desc.Height, desc.Format.0
                ));
                return None;
            }
        };
        crate::hostmem::committed(crate::hostmem::Pool::Sharpen, &heap, &made);
        *copy = Some(made.clone());
        Some(made)
    }
}

/// Whether shaders on the host can load from `format` and store to it through
/// a typed unordered access view.
fn usable(device: &ID3D12Device, format: DXGI_FORMAT) -> bool {
    let mut support = D3D12_FEATURE_DATA_FORMAT_SUPPORT {
        Format: format,
        ..Default::default()
    };
    // SAFETY: a plain query into a struct of its size.
    let asked = unsafe {
        device.CheckFeatureSupport(
            D3D12_FEATURE_FORMAT_SUPPORT,
            (&raw mut support).cast(),
            size_of_val(&support) as u32,
        )
    };
    asked.is_ok()
        && support.Support1.0 & D3D12_FORMAT_SUPPORT1_SHADER_LOAD.0 != 0
        && support.Support1.0 & D3D12_FORMAT_SUPPORT1_TYPED_UNORDERED_ACCESS_VIEW.0 != 0
        && support.Support2.0 & D3D12_FORMAT_SUPPORT2_UAV_TYPED_STORE.0 != 0
}

pub(crate) fn run(
    list: &HostList,
    state: &mut crate::draw::State,
    color: *mut c_void,
    depth: *mut c_void,
    title_depth: usize,
    render: [u32; 2],
    upscale: Option<[u32; 2]>,
) -> Option<(ID3D12Resource, crate::barriers::Texture)> {
    if !enabled() {
        return None;
    }
    let targets = (*LAST.lock().unwrap_or_else(|e| e.into_inner()))?;
    if !targets.matches(crate::frame::current(), title_depth) {
        return None;
    }
    let [a, n, g] = targets.addresses;
    let post = upscale.is_some();
    let size = upscale.unwrap_or(render);
    if post && (render[0] > size[0] || render[1] > size[1] || render.contains(&0)) {
        return None;
    }

    let host = crate::host::host()?;
    let device = &host.device;
    // SAFETY: both resources were resolved and retained by DLSS for this dispatch.
    let color = unsafe { ID3D12Resource::from_raw_borrowed(&color) }?;
    let depth = unsafe { ID3D12Resource::from_raw_borrowed(&depth) }?;
    let ap = crate::resource::held_texture(a)?;
    let np = crate::resource::held_texture(n)?;
    let albedo = crate::dlss::input_resource(list, ap.get())?;
    let normals = crate::dlss::input_resource(list, np.get())?;
    let gp = crate::resource::held_texture(g)?;
    let material = crate::dlss::input_resource(list, gp.get())?;
    let textures = [color, depth, albedo, normals, material];
    // SAFETY: the DLSS inputs and all three held G-buffer resources are live.
    let desc = textures.map(|t| unsafe { t.GetDesc() });
    if !desc.iter().enumerate().all(|(i, d)| {
        d.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
            && d.Width == (if i == 0 { size[0] } else { render[0] }) as u64
            && d.Height == (if i == 0 { size[1] } else { render[1] })
            && d.SampleDesc.Count == 1
            && d.DepthOrArraySize == 1
            && d.Flags.0 & D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE.0 == 0
    }) || desc[0].Format.0 != 10
        || !matches!(desc[1].Format.0, 19 | 39 | 41)
        || !matches!(desc[2].Format.0, 27 | 28)
        || !matches!(desc[3].Format.0, 27 | 28)
        || !matches!(desc[4].Format.0, 27 | 28)
    {
        return None;
    }
    let pass = pass(device, post)?;
    let pipeline = pass.pipeline(device, post)?;
    let scratch = pass.copy(device, &desc[0])?;
    let slot = pass.next.fetch_add(1, Relaxed) % (VIEWS / 6) * 6;
    let cpu = |i: u32| D3D12_CPU_DESCRIPTOR_HANDLE {
        ptr: pass.cpu + ((slot + i) * pass.step) as usize,
    };
    let formats = [
        DXGI_FORMAT_R16G16B16A16_FLOAT,
        if desc[1].Format.0 == 19 {
            DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS
        } else {
            DXGI_FORMAT_R32_FLOAT
        },
        DXGI_FORMAT_R8G8B8A8_UNORM,
        DXGI_FORMAT_R8G8B8A8_UNORM,
        DXGI_FORMAT_R8G8B8A8_UNORM,
    ];
    for (i, t) in textures.into_iter().enumerate() {
        let view = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: formats[i],
            ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                Texture2D: D3D12_TEX2D_SRV {
                    MipLevels: 1,
                    ..Default::default()
                },
            },
        };
        // SAFETY: formats and dimensions checked above. Each view has its own slot.
        unsafe { device.CreateShaderResourceView(t, Some(&view), cpu(i as u32)) };
        list.keep(t);
    }
    let [read, restore] = crate::barriers::around(
        &scratch,
        FIRST,
        LAYOUT_UNORDERED_ACCESS,
        ACCESS_SHADER_RESOURCE,
    );
    // Barriers the title queued on this list go first (LARP_COALESCE_LIST_BARRIERS).
    list.flush_pending_barriers();
    let cmd = &list.list;
    let params = [
        size[0],
        size[1],
        if post { render[0] } else { 1 },
        render[1],
    ];
    // DLSS left its output in UAV layout. Restore that layout for the next frame.
    let [to_srv, to_uav] = crate::barriers::around(
        color,
        FIRST,
        LAYOUT_UNORDERED_ACCESS,
        ACCESS_SHADER_RESOURCE,
    );
    if post {
        crate::barriers::record_textures(cmd, &[to_srv]);
    }
    // SAFETY: the six adjacent descriptors match the root table. The list retains the inputs and output.
    unsafe {
        device.CreateUnorderedAccessView(&scratch, None::<&ID3D12Resource>, None, cpu(5));
        cmd.SetDescriptorHeaps(&[Some(pass.views.clone())]);
        cmd.SetComputeRootSignature(&pass.root);
        cmd.SetPipelineState(pipeline);
        cmd.SetComputeRoot32BitConstants(0, CONSTANTS, params.as_ptr().cast(), 0);
        cmd.SetComputeRootDescriptorTable(
            1,
            D3D12_GPU_DESCRIPTOR_HANDLE {
                ptr: pass.gpu + u64::from(slot * pass.step),
            },
        );
        cmd.Dispatch(size[0].div_ceil(8), size[1].div_ceil(8), 1);
    }
    if post {
        // record_from transitions our result to SRV and back itself.
        crate::barriers::record_textures(cmd, &[to_uav]);
        static POST: OnceLock<()> = OnceLock::new();
        POST.get_or_init(|| {
            tracing::info!("asphalt: reconstruction guard before sharpening {:?}", size)
        });
    } else {
        crate::barriers::record_textures(cmd, &[read]);
    }
    list.keep(&scratch);
    state.after_foreign(list);
    Some((scratch, restore))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn address_hints_expire_and_require_correct_depth() {
        let t = Targets {
            frame: 7,
            draw: 7,
            depth: 55,
            addresses: [1, 2, 3],
        };
        assert!(t.matches(7, 55));
        assert!(t.matches(8, 55));
        assert!(!t.matches(9, 55));
        assert!(!t.matches(7, 0));
        assert!(!t.matches(7, 56));
        assert!(!Targets { frame: 10, ..t }.matches(10, 55));
    }

    #[test]
    fn compile_road_shaders() {
        use windows::core::s;
        for source in [
            include_str!("asphalt.hlsl"),
            include_str!("asphalt_high.hlsl"),
        ] {
            assert!(
                !crate::host::compile(source, s!("main"), s!("cs_5_1"))
                    .unwrap()
                    .is_empty()
            );
        }
    }
}

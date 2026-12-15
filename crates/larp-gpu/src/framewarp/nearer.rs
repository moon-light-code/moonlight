//! A frame's depth with what is near grown outwards by a few texels, for
//! NVIDIA's warp of a picture turned about what its camera circles
//! (`super::each`).
//!
//! That warp moves every point of the picture by its depth, and the figure
//! the camera circles stays while what is behind it turns. The depth is of
//! the render size and not anti-aliased, the picture is of the output size
//! and is: along the figure's outline there are points of the picture that
//! show the figure and whose depth is the background's (seen at 2560x1440
//! from a render of 1488x832), and they are carried off with the background:
//! the outline tears. With the nearest depth of a point's neighbourhood
//! given as its own, the outline and a rim of the background around it go
//! with the figure instead.
//!
//! `LARP_FRAME_WARP_EACH_DEPTH_GROW`: how far, in texels of the depth, 0 to
//! 4; 0 gives the depth as the title made it. Unset, 2.
//!
//! A depth of a format with a view shaders read is grown ([`read_as`]);
//! any other is given as it is, said once. The typeless ones are read by
//! the book; the depth-stencil formats of one type (`D32_FLOAT` and the
//! like) are read as their typeless ones would be, which an RTX 5080
//! (driver of December 2026) did rightly in
//! `tests::the_near_is_grown_on_a_device` — run without the debug layer,
//! which was not installed, so whether D3D12 allows that view is not
//! checked.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use crate::host::Host;

const SOURCE: &str = r#"
Texture2D<float> depth : register(t0);
RWTexture2D<float> grown : register(u0);
cbuffer Params : register(b0) {
    int reach;
    int inverted;
    int width;
    int height;
};
[numthreads(8, 8, 1)]
void grow(uint3 id : SV_DispatchThreadID) {
    int2 here = int2(id.xy);
    if (here.x >= width || here.y >= height) {
        return;
    }
    int2 last = int2(width - 1, height - 1);
    float nearest = depth.Load(int3(here, 0));
    [loop] for (int y = -reach; y <= reach; y++) {
        [loop] for (int x = -reach; x <= reach; x++) {
            float d = depth.Load(int3(clamp(here + int2(x, y), int2(0, 0), last), 0));
            nearest = inverted != 0 ? max(nearest, d) : min(nearest, d);
        }
    }
    grown[here] = nearest;
}
"#;

/// The most the near is grown by, texels of the depth.
const MOST: u32 = 4;

/// How far the near is grown, texels of the depth; 0, not at all.
pub(crate) fn reach() -> u32 {
    static REACH: OnceLock<u32> = OnceLock::new();
    *REACH.get_or_init(|| match std::env::var("LARP_FRAME_WARP_EACH_DEPTH_GROW") {
        Ok(v) => match v.trim().parse::<u32>() {
            Ok(n) if n <= MOST => n,
            _ => {
                tracing::warn!(
                    value = v,
                    "LARP_FRAME_WARP_EACH_DEPTH_GROW: expected 0 to 4; 2"
                );
                2
            }
        },
        Err(_) => 2,
    })
}

/// The format a shader reads the first plane of a depth of `format` as, if
/// there is one (the module's head says how far that is checked).
pub(crate) fn read_as(format: DXGI_FORMAT) -> Option<DXGI_FORMAT> {
    Some(match format {
        DXGI_FORMAT_R32_TYPELESS | DXGI_FORMAT_R32_FLOAT | DXGI_FORMAT_D32_FLOAT => {
            DXGI_FORMAT_R32_FLOAT
        }
        DXGI_FORMAT_R32G8X24_TYPELESS
        | DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS
        | DXGI_FORMAT_D32_FLOAT_S8X24_UINT => DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS,
        DXGI_FORMAT_R24G8_TYPELESS
        | DXGI_FORMAT_R24_UNORM_X8_TYPELESS
        | DXGI_FORMAT_D24_UNORM_S8_UINT => DXGI_FORMAT_R24_UNORM_X8_TYPELESS,
        DXGI_FORMAT_R16_TYPELESS | DXGI_FORMAT_R16_UNORM | DXGI_FORMAT_D16_UNORM => {
            DXGI_FORMAT_R16_UNORM
        }
        _ => return None,
    })
}

/// Pairs of views (the depth, the grown depth) in a heap of ours used as a
/// ring: a pair lasts until its list has run, and a picture records one.
const PAIRS: u32 = 32;

struct Pass {
    views: ID3D12DescriptorHeap,
    cpu: usize,
    gpu: u64,
    step: u32,
    next: AtomicU32,
    root: ID3D12RootSignature,
    pipeline: ID3D12PipelineState,
    /// The grown depth, by its width and height, and the ones before it:
    /// a list not yet run may still name one, so none is let go of (a
    /// depth changes its size with the render size, seldom).
    grown: Mutex<Vec<(u64, u32, ID3D12Resource)>>,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Pass {}
// SAFETY: as above.
unsafe impl Sync for Pass {}

static PASS: OnceLock<Option<Pass>> = OnceLock::new();

/// The state the grown depth is in between the lists that use it, the one
/// the frame's own depth is handed over in.
const REST: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;

impl Pass {
    fn new(device: &ID3D12Device) -> windows::core::Result<Pass> {
        use windows::core::s;
        let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        let ranges = [
            D3D12_DESCRIPTOR_RANGE {
                RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
                NumDescriptors: 1,
                BaseShaderRegister: 0,
                RegisterSpace: 0,
                OffsetInDescriptorsFromTableStart: 0,
            },
            D3D12_DESCRIPTOR_RANGE {
                RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_UAV,
                NumDescriptors: 1,
                BaseShaderRegister: 0,
                RegisterSpace: 0,
                OffsetInDescriptorsFromTableStart: 1,
            },
        ];
        let params = [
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
            D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    Constants: D3D12_ROOT_CONSTANTS {
                        ShaderRegister: 0,
                        RegisterSpace: 0,
                        Num32BitValues: 4,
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
        let code = crate::host::compile(SOURCE, s!("grow"), s!("cs_5_1"))?;
        // SAFETY: the descriptions point at the live parameters, ranges and
        // shader code through the calls; the blob's bytes are used before
        // it is dropped; plain creation and queries.
        unsafe {
            let mut blob: Option<windows::Win32::Graphics::Direct3D::ID3DBlob> = None;
            D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)?;
            let blob = blob.ok_or_else(windows::core::Error::empty)?;
            let bytes = std::slice::from_raw_parts(
                blob.GetBufferPointer().cast::<u8>(),
                blob.GetBufferSize(),
            );
            let root: ID3D12RootSignature = device.CreateRootSignature(0, bytes)?;
            let pipeline: ID3D12PipelineState =
                device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                    pRootSignature: std::mem::transmute_copy(&root),
                    CS: D3D12_SHADER_BYTECODE {
                        pShaderBytecode: code.as_ptr().cast(),
                        BytecodeLength: code.len(),
                    },
                    ..Default::default()
                })?;
            let views: ID3D12DescriptorHeap =
                device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: kind,
                    NumDescriptors: PAIRS * 2,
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
                pipeline,
                grown: Mutex::default(),
            })
        }
    }

    /// The texture the grown depth of a depth `width` by `height` is
    /// written to, made if there is none; `None` if it cannot be made, or
    /// while another thread is at it.
    fn target(&self, device: &ID3D12Device, width: u64, height: u32) -> Option<ID3D12Resource> {
        let mut grown = self.grown.try_lock().ok()?;
        if let Some((.., texture)) = grown.iter().find(|g| g.0 == width && g.1 == height) {
            return Some(texture.clone());
        }
        let heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..Default::default()
        };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: width,
            Height: height,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_R32_FLOAT,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            ..Default::default()
        };
        let mut made: Option<ID3D12Resource> = None;
        // SAFETY: plain creation of a texture.
        let result = unsafe {
            device.CreateCommittedResource(
                &heap,
                D3D12_HEAP_FLAG_NONE,
                &desc,
                REST,
                None,
                &mut made,
            )
        };
        match (result, made) {
            (Ok(()), Some(texture)) => {
                crate::hostmem::committed(crate::hostmem::Pool::FrameGen, &heap, &texture);
                grown.push((width, height, texture.clone()));
                Some(texture)
            }
            (result, _) => {
                static SAID: AtomicBool = AtomicBool::new(false);
                if !SAID.swap(true, Ordering::Relaxed) {
                    tracing::warn!(
                        error = ?result.err(),
                        width,
                        height,
                        "frame warp, each picture: no texture for the grown depth; the depth is given as it is (said once)"
                    );
                }
                None
            }
        }
    }
}

/// Makes what the depth is grown with, once, on a thread of its own: the
/// driver may take seconds over a pipeline, and [`record`] is called where
/// a picture is on its way to the screen. Until it is made the depth is
/// given as it is.
pub(crate) fn prepare() {
    static ASKED: AtomicBool = AtomicBool::new(false);
    if reach() == 0 || ASKED.swap(true, Ordering::AcqRel) {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("frame warp: grown depth".to_owned())
        .spawn(|| {
            let Some(host) = crate::host::host() else {
                return;
            };
            let began = std::time::Instant::now();
            let made = PASS.get_or_init(|| match Pass::new(&host.device) {
                Ok(pass) => Some(pass),
                Err(e) => {
                    tracing::warn!(error = %e, "frame warp, each picture: nothing to grow the depth with; it is given as it is");
                    None
                }
            });
            tracing::info!(
                made = made.is_some(),
                texels = reach(),
                ms = began.elapsed().as_millis() as u64,
                "frame warp, each picture: what the near of the depth is grown with (LARP_FRAME_WARP_EACH_DEPTH_GROW)"
            );
        });
    if let Err(error) = spawned {
        tracing::warn!(%error, "frame warp, each picture: no thread to make the grown depth's pipeline on; the depth is given as it is");
    }
}

/// Records into `list`, a list of the layer's own, the growing of `depth`
/// (in [`REST`], left in it; its first `size` texels used, nearer being
/// greater if `inverted`), and gives the texture it is written to, in
/// [`REST`] when the list has got past this: of the depth's width and
/// height, one channel of 32-bit floats, only its first `size` texels
/// written. The list's descriptor heaps, compute root signature and
/// pipeline are set and not put back. `None`, with nothing recorded, if the
/// depth is not to be grown, cannot be ([`read_as`]), or what it is grown
/// with is not made ([`prepare`]).
pub(crate) fn record(
    host: &Host,
    list: &ID3D12GraphicsCommandList,
    depth: &ID3D12Resource,
    size: [u32; 2],
    inverted: bool,
) -> Option<ID3D12Resource> {
    let pass = PASS.get().and_then(Option::as_ref)?;
    grow(&host.device, pass, list, depth, size, inverted, reach())
}

/// [`record`] with `pass` on `device`, by `reach` texels.
fn grow(
    device: &ID3D12Device,
    pass: &Pass,
    list: &ID3D12GraphicsCommandList,
    depth: &ID3D12Resource,
    size: [u32; 2],
    inverted: bool,
    reach: u32,
) -> Option<ID3D12Resource> {
    if reach == 0 || size[0] == 0 || size[1] == 0 {
        return None;
    }
    // SAFETY: a live resource.
    let desc = unsafe { depth.GetDesc() };
    let plain = desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
        && desc.SampleDesc.Count == 1
        && u64::from(size[0]) <= desc.Width
        && size[1] <= desc.Height;
    let Some(read) = read_as(desc.Format).filter(|_| plain) else {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Ordering::Relaxed) {
            tracing::info!(
                format = desc.Format.0,
                width = desc.Width,
                height = desc.Height,
                samples = desc.SampleDesc.Count,
                "frame warp, each picture: the frame's depth is of a kind not grown; it is given as it is (said once)"
            );
        }
        return None;
    };
    let target = pass.target(device, desc.Width, desc.Height)?;
    static SAID: AtomicBool = AtomicBool::new(false);
    if !SAID.swap(true, Ordering::Relaxed) {
        tracing::info!(
            format = desc.Format.0,
            read_as = read.0,
            width = desc.Width,
            height = desc.Height,
            used = format_args!("{}x{}", size[0], size[1]),
            texels = reach,
            inverted,
            "frame warp, each picture: the near of the frame's depth is grown before NVIDIA's warp (said once)"
        );
    }
    let slot = pass.next.fetch_add(1, Ordering::Relaxed) % PAIRS * 2;
    let cpu = |i: u32| D3D12_CPU_DESCRIPTOR_HANDLE {
        ptr: pass.cpu + ((slot + i) * pass.step) as usize,
    };
    let gpu = D3D12_GPU_DESCRIPTOR_HANDLE {
        ptr: pass.gpu + u64::from(slot * pass.step),
    };
    let from = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: read,
        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2D: D3D12_TEX2D_SRV {
                MostDetailedMip: 0,
                MipLevels: 1,
                PlaneSlice: 0,
                ResourceMinLODClamp: 0.0,
            },
        },
    };
    let to = D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: DXGI_FORMAT_R32_FLOAT,
        ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
            Texture2D: D3D12_TEX2D_UAV {
                MipSlice: 0,
                PlaneSlice: 0,
            },
        },
    };
    let constants: [i32; 4] = [
        reach as i32,
        i32::from(inverted),
        size[0] as i32,
        size[1] as i32,
    ];
    // SAFETY: an open list; a pair of slots of our heap; live resources and
    // objects (the pass's own live as long as the process); the depth in a
    // state compute shaders read it in; our texture in its state of rest
    // before and after.
    unsafe {
        device.CreateShaderResourceView(depth, Some(&from), cpu(0));
        device.CreateUnorderedAccessView(&target, None, Some(&to), cpu(1));
        list.ResourceBarrier(&[super::transition(
            &target,
            REST,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        )]);
        list.SetDescriptorHeaps(&[Some(pass.views.clone())]);
        list.SetComputeRootSignature(&pass.root);
        list.SetPipelineState(&pass.pipeline);
        list.SetComputeRootDescriptorTable(0, gpu);
        list.SetComputeRoot32BitConstants(1, constants.len() as u32, constants.as_ptr().cast(), 0);
        list.Dispatch(size[0].div_ceil(8), size[1].div_ceil(8), 1);
        list.ResourceBarrier(&[super::transition(
            &target,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            REST,
        )]);
    }
    Some(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_depth_a_view_may_be_made_of_is_read() {
        assert_eq!(
            read_as(DXGI_FORMAT_R32_TYPELESS),
            Some(DXGI_FORMAT_R32_FLOAT)
        );
        assert_eq!(
            read_as(DXGI_FORMAT_R32G8X24_TYPELESS),
            Some(DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS)
        );
        assert_eq!(
            read_as(DXGI_FORMAT_R24G8_TYPELESS),
            Some(DXGI_FORMAT_R24_UNORM_X8_TYPELESS)
        );
        assert_eq!(
            read_as(DXGI_FORMAT_R16_TYPELESS),
            Some(DXGI_FORMAT_R16_UNORM)
        );
        assert_eq!(read_as(DXGI_FORMAT_D32_FLOAT), Some(DXGI_FORMAT_R32_FLOAT));
        assert_eq!(
            read_as(DXGI_FORMAT_D24_UNORM_S8_UINT),
            Some(DXGI_FORMAT_R24_UNORM_X8_TYPELESS)
        );
        assert_eq!(read_as(DXGI_FORMAT_R8G8B8A8_UNORM), None);
    }

    #[test]
    fn the_shader_compiles() {
        use windows::core::s;
        let code = crate::host::compile(SOURCE, s!("grow"), s!("cs_5_1")).expect("cs_5_1");
        assert!(code.len() > 64);
    }

    /// A depth cleared to far with a near square in it, of each kind read,
    /// both ways round, grown by two texels on a real device: the square
    /// comes back two texels bigger each way inside the part used, and the
    /// debug layer, where there is one, has nothing to say.
    #[test]
    #[ignore = "requires a D3D12 device; checks the calls where the debug layer is installed"]
    fn the_near_is_grown_on_a_device() {
        use windows::Win32::Foundation::{CloseHandle, RECT};
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
        use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
        use windows::core::Interface;

        const SIZE: [u32; 2] = [64, 48];
        const USED: [u32; 2] = [40, 32];
        const SQUARE: [i32; 4] = [20, 10, 30, 20];

        // SAFETY: the device, queue, textures and lists live until their fences complete.
        unsafe {
            // The debug layer where it is installed (Windows' Graphics
            // Tools): without it the pass is run and read back all the
            // same, and nothing checks the calls.
            let mut debug: Option<ID3D12Debug> = None;
            let checked = D3D12GetDebugInterface(&mut debug).is_ok();
            if let Some(debug) = &debug {
                debug.EnableDebugLayer();
            }
            eprintln!("debug layer: {checked}");
            let mut device = None;
            D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device).expect("D3D12 device");
            let device: ID3D12Device = device.expect("D3D12 device");
            let messages: Option<ID3D12InfoQueue> = device.cast().ok();
            let errors = |messages: &Option<ID3D12InfoQueue>| {
                let mut errors = Vec::new();
                let Some(messages) = messages else {
                    return errors;
                };
                for i in 0..messages.GetNumStoredMessages() {
                    let mut size = 0;
                    if messages.GetMessage(i, None, &mut size).is_err() || size == 0 {
                        continue;
                    }
                    let mut storage = vec![0u64; size.div_ceil(8)];
                    let message = storage.as_mut_ptr().cast::<D3D12_MESSAGE>();
                    if messages.GetMessage(i, Some(message), &mut size).is_ok()
                        && (*message).Severity.0 <= D3D12_MESSAGE_SEVERITY_ERROR.0
                    {
                        let text = std::slice::from_raw_parts(
                            (*message).pDescription,
                            (*message).DescriptionByteLength,
                        );
                        errors.push(String::from_utf8_lossy(text).into_owned());
                    }
                }
                messages.ClearStoredMessages();
                errors
            };
            let pass = Pass::new(&device).expect("the pass");
            let queue: ID3D12CommandQueue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                    Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                    ..Default::default()
                })
                .expect("queue");
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("fence");
            let mut fenced = 0u64;
            let views: ID3D12DescriptorHeap = device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_DSV,
                    NumDescriptors: 1,
                    ..Default::default()
                })
                .expect("depth view heap");
            let heap = |kind| D3D12_HEAP_PROPERTIES {
                Type: kind,
                ..Default::default()
            };
            let depth_desc = |format| D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: u64::from(SIZE[0]),
                Height: SIZE[1],
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Flags: D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL,
                ..Default::default()
            };

            // What the debug layer, where there is one, says of a view of
            // floats of a depth-stencil format of one type.
            let mut typed: Option<ID3D12Resource> = None;
            device
                .CreateCommittedResource(
                    &heap(D3D12_HEAP_TYPE_DEFAULT),
                    D3D12_HEAP_FLAG_NONE,
                    &depth_desc(DXGI_FORMAT_D32_FLOAT),
                    REST,
                    None,
                    &mut typed,
                )
                .expect("typed depth");
            let typed = typed.expect("typed depth");
            let as_float = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT_R32_FLOAT,
                ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Texture2D: D3D12_TEX2D_SRV {
                        MostDetailedMip: 0,
                        MipLevels: 1,
                        PlaneSlice: 0,
                        ResourceMinLODClamp: 0.0,
                    },
                },
            };
            let _ = errors(&messages);
            device.CreateShaderResourceView(
                &typed,
                Some(&as_float),
                D3D12_CPU_DESCRIPTOR_HANDLE { ptr: pass.cpu },
            );
            let refused = errors(&messages);
            eprintln!("a view of 32-bit floats of a D32_FLOAT texture: {refused:?}");

            for (format, as_depth) in [
                (DXGI_FORMAT_R32_TYPELESS, DXGI_FORMAT_D32_FLOAT),
                (
                    DXGI_FORMAT_R32G8X24_TYPELESS,
                    DXGI_FORMAT_D32_FLOAT_S8X24_UINT,
                ),
                (DXGI_FORMAT_R24G8_TYPELESS, DXGI_FORMAT_D24_UNORM_S8_UINT),
                (DXGI_FORMAT_R16_TYPELESS, DXGI_FORMAT_D16_UNORM),
                (DXGI_FORMAT_D32_FLOAT, DXGI_FORMAT_D32_FLOAT),
                (
                    DXGI_FORMAT_D32_FLOAT_S8X24_UINT,
                    DXGI_FORMAT_D32_FLOAT_S8X24_UINT,
                ),
                (DXGI_FORMAT_D24_UNORM_S8_UINT, DXGI_FORMAT_D24_UNORM_S8_UINT),
                (DXGI_FORMAT_D16_UNORM, DXGI_FORMAT_D16_UNORM),
            ] {
                for inverted in [true, false] {
                    let (far, near) = if inverted {
                        (0.0f32, 0.5f32)
                    } else {
                        (1.0, 0.5)
                    };
                    let mut depth: Option<ID3D12Resource> = None;
                    device
                        .CreateCommittedResource(
                            &heap(D3D12_HEAP_TYPE_DEFAULT),
                            D3D12_HEAP_FLAG_NONE,
                            &depth_desc(format),
                            D3D12_RESOURCE_STATE_DEPTH_WRITE,
                            None,
                            &mut depth,
                        )
                        .expect("depth");
                    let depth = depth.expect("depth");
                    let at = views.GetCPUDescriptorHandleForHeapStart();
                    device.CreateDepthStencilView(
                        &depth,
                        Some(&D3D12_DEPTH_STENCIL_VIEW_DESC {
                            Format: as_depth,
                            ViewDimension: D3D12_DSV_DIMENSION_TEXTURE2D,
                            ..Default::default()
                        }),
                        at,
                    );
                    let out_desc = D3D12_RESOURCE_DESC {
                        Format: DXGI_FORMAT_R32_FLOAT,
                        Flags: D3D12_RESOURCE_FLAG_NONE,
                        ..depth_desc(format)
                    };
                    let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
                    let mut bytes = 0u64;
                    device.GetCopyableFootprints(
                        &out_desc,
                        0,
                        1,
                        0,
                        Some(&mut footprint),
                        None,
                        None,
                        Some(&mut bytes),
                    );
                    let mut readback: Option<ID3D12Resource> = None;
                    device
                        .CreateCommittedResource(
                            &heap(D3D12_HEAP_TYPE_READBACK),
                            D3D12_HEAP_FLAG_NONE,
                            &D3D12_RESOURCE_DESC {
                                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                                Width: bytes,
                                Height: 1,
                                DepthOrArraySize: 1,
                                MipLevels: 1,
                                SampleDesc: DXGI_SAMPLE_DESC {
                                    Count: 1,
                                    Quality: 0,
                                },
                                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                                ..Default::default()
                            },
                            D3D12_RESOURCE_STATE_COPY_DEST,
                            None,
                            &mut readback,
                        )
                        .expect("readback");
                    let readback = readback.expect("readback");
                    let alloc: ID3D12CommandAllocator = device
                        .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
                        .expect("allocator");
                    let list: ID3D12GraphicsCommandList = device
                        .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None)
                        .expect("list");
                    list.ClearDepthStencilView(at, D3D12_CLEAR_FLAG_DEPTH, far, 0, None);
                    list.ClearDepthStencilView(
                        at,
                        D3D12_CLEAR_FLAG_DEPTH,
                        near,
                        0,
                        Some(&[RECT {
                            left: SQUARE[0],
                            top: SQUARE[1],
                            right: SQUARE[2],
                            bottom: SQUARE[3],
                        }]),
                    );
                    list.ResourceBarrier(&[crate::framewarp::transition(
                        &depth,
                        D3D12_RESOURCE_STATE_DEPTH_WRITE,
                        REST,
                    )]);
                    let grown = grow(&device, &pass, &list, &depth, USED, inverted, 2)
                        .unwrap_or_else(|| panic!("format {} is grown", format.0));
                    list.ResourceBarrier(&[crate::framewarp::transition(
                        &grown,
                        REST,
                        D3D12_RESOURCE_STATE_COPY_SOURCE,
                    )]);
                    list.CopyTextureRegion(
                        &D3D12_TEXTURE_COPY_LOCATION {
                            pResource: std::mem::transmute_copy(&readback),
                            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                                PlacedFootprint: footprint,
                            },
                        },
                        0,
                        0,
                        0,
                        &D3D12_TEXTURE_COPY_LOCATION {
                            pResource: std::mem::transmute_copy(&grown),
                            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                                SubresourceIndex: 0,
                            },
                        },
                        None,
                    );
                    list.ResourceBarrier(&[crate::framewarp::transition(
                        &grown,
                        D3D12_RESOURCE_STATE_COPY_SOURCE,
                        REST,
                    )]);
                    list.Close().expect("close");
                    queue.ExecuteCommandLists(&[Some(list.cast().expect("command list"))]);
                    fenced += 1;
                    let event = CreateEventW(None, false, false, None).expect("event");
                    queue.Signal(&fence, fenced).expect("signal");
                    fence
                        .SetEventOnCompletion(fenced, event)
                        .expect("fence event");
                    WaitForSingleObject(event, INFINITE);
                    let _ = CloseHandle(event);

                    let mut ptr = std::ptr::null_mut();
                    readback.Map(0, None, Some(&mut ptr)).expect("map readback");
                    let pitch = footprint.Footprint.RowPitch as usize;
                    for y in 0..USED[1] as i32 {
                        let row = std::slice::from_raw_parts(
                            ptr.cast::<u8>().add(y as usize * pitch).cast::<f32>(),
                            USED[0] as usize,
                        );
                        for x in 0..USED[0] as i32 {
                            let inside = (SQUARE[0] - 2..SQUARE[2] + 2).contains(&x)
                                && (SQUARE[1] - 2..SQUARE[3] + 2).contains(&y);
                            let expected = if inside { near } else { far };
                            assert!(
                                (row[x as usize] - expected).abs() < 1e-4,
                                "format {} inverted {inverted} at {x},{y}: {} for {expected}",
                                format.0,
                                row[x as usize]
                            );
                        }
                    }
                    readback.Unmap(0, None);
                    let said = errors(&messages);
                    assert!(
                        said.is_empty(),
                        "D3D12 debug errors for format {} inverted {inverted}: {said:?}",
                        format.0
                    );
                }
            }
        }
    }
}

//! Stereo output for VR headsets (`LARP_VR`), from the one picture the title
//! renders: each eye is the scene shifted by the parallax its depth gives
//! two eyes `LARP_VR_IPD` apart (metres, 0.064 by default), the way a
//! depth-based 3D converter does. The title draws one camera; nothing here
//! renders the scene twice.
//!
//! `LARP_VR=sbs`: full side-by-side in the window, left eye in the left
//! half, each eye squeezed to half the width (what a headset's side-by-side
//! viewer, or the OpenXR path built on it, takes). The interface planes are
//! drawn flat into each half by the present (`crate::host`), at no depth.
//!
//! Inputs: the scene picture before the interface (the present's first
//! plane) and the frame's depth and camera, which the title gives its
//! upscaler and [`crate::dlssfg`] copies (`take_for_framewarp`); so one of
//! the layer's upscalers (DLSS, FSR) must answer the title's, and frame
//! generation must be off (it presents by itself). Without inputs a frame
//! goes out flat.
//!
//! The shift: a point at distance `z` along the view seen by an eye moved
//! `e` sideways lands `sx * e / z` further in clip x (`sx` the projection's
//! x scale), half a screen width per clip unit. Device depth gives `z` as
//! `b / (d + a)` with the projection's `a` and `b` (both depth orders,
//! `crate::dlssfg::View::of`). Each output pixel finds its source by a few
//! fixed-point steps of `x_src = x_eye -/+ shift(x_src)`; the shift is
//! capped (`LARP_VR_MAX_SHIFT`, a share of the width) so the near weapon and
//! hands do not tear the picture. `LARP_VR_DEPTH` scales the whole effect.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::{Interface, s};

use crate::host::{Host, transition};

/// What `LARP_VR` asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Off,
    /// Full side-by-side in the window.
    Sbs,
}

fn env_f32(name: &str, default: f32, range: std::ops::RangeInclusive<f32>) -> f32 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.trim().parse::<f32>().ok())
        .filter(|v| v.is_finite())
        .map_or(default, |v| v.clamp(*range.start(), *range.end()))
}

struct Settings {
    mode: Mode,
    ipd: f32,
    depth: f32,
    max_shift: f32,
    screen: f32,
}

fn settings() -> &'static Settings {
    static S: OnceLock<Settings> = OnceLock::new();
    S.get_or_init(|| {
        let raw = std::env::var("LARP_VR").unwrap_or_default().trim().to_ascii_lowercase();
        let mode = match raw.as_str() {
            "" | "0" | "off" | "false" | "no" => Mode::Off,
            "1" | "on" | "sbs" | "side-by-side" | "true" | "yes" => Mode::Sbs,
            other => {
                tracing::warn!(value = other, "LARP_VR: not a mode (off, sbs); off");
                Mode::Off
            }
        };
        let s = Settings {
            mode,
            ipd: env_f32("LARP_VR_IPD", 0.064, 0.0..=0.2),
            depth: env_f32("LARP_VR_DEPTH", 1.0, 0.0..=10.0),
            max_shift: env_f32("LARP_VR_MAX_SHIFT", 0.04, 0.0..=0.25),
            screen: env_f32("LARP_VR_SCREEN", 2.0, 0.2..=100.0),
        };
        if s.mode != Mode::Off {
            tracing::info!(
                mode = ?s.mode,
                ipd_m = s.ipd,
                depth = s.depth,
                max_shift = s.max_shift,
                screen_m = s.screen,
                "stereo (LARP_VR): two eyes from the scene's depth, side by side; needs DLSS or FSR answering the \
                 title's upscaler and frame generation off"
            );
        }
        s
    })
}

/// Whether stereo output is asked for.
pub(crate) fn active() -> bool {
    settings().mode != Mode::Off
}

const SHADER: &str = r#"
cbuffer Params : register(b0) {
    uint2 outSize;
    uint2 depthSize;
    float depthA;
    float depthB;
    float shiftPerInvZ;
    float maxShift;
    float shiftAtScreen;
};
Texture2D<float4> colorIn : register(t0);
Texture2D<float> depthIn : register(t1);
RWTexture2D<float4> outTex : register(u0);

float distanceAt(float x, float y) {
    float2 uv = float2(x, y) / float2(outSize);
    int2 p = clamp(int2(uv * float2(depthSize)), int2(0, 0), int2(depthSize) - 1);
    float d = depthIn.Load(int3(p, 0));
    return depthB / max(d + depthA, 1e-6);
}

// An eye's shift of the point at (x, y): zero at the screen's distance, positive (away from
// the nose: behind the screen) further, negative (in front of it) nearer.
float shiftAt(float x, float y) {
    return clamp(shiftAtScreen - shiftPerInvZ / max(distanceAt(x, y), 1e-4), -maxShift, maxShift);
}

float4 fetch(float x, float y) {
    float fx = clamp(x - 0.5, 0.0, float(outSize.x) - 1.0);
    int x0 = int(floor(fx));
    int x1 = min(x0 + 1, int(outSize.x) - 1);
    int yy = clamp(int(y), 0, int(outSize.y) - 1);
    float t = fx - float(x0);
    return lerp(colorIn.Load(int3(x0, yy, 0)), colorIn.Load(int3(x1, yy, 0)), t);
}

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (id.x >= outSize.x || id.y >= outSize.y) {
        return;
    }
    uint half = outSize.x / 2;
    bool rightEye = id.x >= half;
    float u = (float(rightEye ? id.x - half : id.x) + 0.5) / float(half);
    float eyeX = u * float(outSize.x);
    float y = float(id.y) + 0.5;
    // A source point xs lands at xs + side * shift(xs) in this eye. Search every shift the
    // range allows for the source points that land here: of those, the nearest (the least
    // shift) hides the others; with none, the place was hidden from the middle camera and
    // takes the farthest candidate around it (the background).
    float side = rightEye ? 1.0 : -1.0;
    const int STEPS = 48;
    float step = 2.0 * maxShift / STEPS;
    float hitShift = 1e9;
    float hitX = eyeX;
    float farShift = -1e9;
    float farX = eyeX;
    [loop] for (int i = 0; i < STEPS; i++) {
        float d = -maxShift + (float(i) + 0.5) * step;
        float xs = eyeX - side * d;
        float s = shiftAt(xs, y);
        if (abs(s - d) <= step * 0.75 && s < hitShift) {
            hitShift = s;
            hitX = xs;
        }
        if (s > farShift) {
            farShift = s;
            farX = xs;
        }
    }
    float x = farX;
    if (hitShift < 1e8) {
        // Refine on the surface found, staying on it.
        x = hitX;
        [unroll] for (int r = 0; r < 2; r++) {
            float next = eyeX - side * shiftAt(x, y);
            if (abs(next - hitX) <= step * 1.5) {
                x = next;
            }
        }
    }
    outTex[id.xy] = fetch(x, y);
}
"#;

const SLOTS: u32 = 8;
const VIEWS: u32 = 3;

struct Pass {
    root: ID3D12RootSignature,
    pipeline: ID3D12PipelineState,
    heap: ID3D12DescriptorHeap,
    next: AtomicU32,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Pass {}
// SAFETY: as above.
unsafe impl Sync for Pass {}

fn pass(device: &ID3D12Device) -> Option<&'static Pass> {
    static PASS: OnceLock<Option<Pass>> = OnceLock::new();
    PASS.get_or_init(|| match Pass::new(device) {
        Ok(p) => Some(p),
        Err(e) => {
            tracing::warn!(error = %e, "stereo (LARP_VR): no pass to draw the eyes with; the picture goes out flat");
            None
        }
    })
    .as_ref()
}

impl Pass {
    fn new(device: &ID3D12Device) -> windows::core::Result<Pass> {
        let ranges = [
            D3D12_DESCRIPTOR_RANGE {
                RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
                NumDescriptors: 2,
                OffsetInDescriptorsFromTableStart: 0,
                ..Default::default()
            },
            D3D12_DESCRIPTOR_RANGE {
                RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_UAV,
                NumDescriptors: 1,
                OffsetInDescriptorsFromTableStart: 2,
                ..Default::default()
            },
        ];
        let root = crate::host::root_signature_from_params(
            device,
            &[
                crate::host::root_param_constants(0, 9),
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
        // SAFETY: the description borrows the root and bytecode for the call.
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
                NumDescriptors: SLOTS * VIEWS,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })?;
            Ok(Pass {
                root,
                pipeline,
                heap,
                next: AtomicU32::new(0),
            })
        }
    }
}

/// The output picture, kept from one present to the next (the queue runs
/// the presents in order); it rests in `COPY_SOURCE`, as the present copies
/// from it.
static OUTPUT: Mutex<Option<(ID3D12Resource, [u32; 2], i32)>> = Mutex::new(None);

fn output(device: &ID3D12Device, size: [u32; 2], format: DXGI_FORMAT) -> Option<ID3D12Resource> {
    let mut kept = OUTPUT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((texture, s, f)) = kept.as_ref()
        && *s == size
        && *f == format.0
    {
        return Some(texture.clone());
    }
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(size[0]),
        Height: size[1],
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..Default::default()
    };
    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT,
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: a plain committed texture of ours.
    let r = unsafe {
        device.CreateCommittedResource(
            &heap,
            D3D12_HEAP_FLAG_NONE,
            &desc,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
            None,
            &mut made,
        )
    };
    if let Err(e) = r {
        tracing::warn!(error = %e, width = size[0], height = size[1], format = format.0, "stereo (LARP_VR): no output picture");
        return None;
    }
    let made = made?;
    *kept = Some((made.clone(), size, format.0));
    Some(made)
}

/// The typed view of a colour format the pass reads and writes, or `None`.
fn typed(format: DXGI_FORMAT) -> Option<DXGI_FORMAT> {
    Some(match format {
        DXGI_FORMAT_R8G8B8A8_TYPELESS
        | DXGI_FORMAT_R8G8B8A8_UNORM
        | DXGI_FORMAT_R8G8B8A8_UNORM_SRGB => DXGI_FORMAT_R8G8B8A8_UNORM,
        DXGI_FORMAT_B8G8R8A8_TYPELESS
        | DXGI_FORMAT_B8G8R8A8_UNORM
        | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB => DXGI_FORMAT_B8G8R8A8_UNORM,
        DXGI_FORMAT_R10G10B10A2_TYPELESS | DXGI_FORMAT_R10G10B10A2_UNORM => {
            DXGI_FORMAT_R10G10B10A2_UNORM
        }
        DXGI_FORMAT_R16G16B16A16_TYPELESS | DXGI_FORMAT_R16G16B16A16_FLOAT => {
            DXGI_FORMAT_R16G16B16A16_FLOAT
        }
        _ => return None,
    })
}

fn depth_view(format: DXGI_FORMAT) -> Option<DXGI_FORMAT> {
    Some(match format {
        DXGI_FORMAT_R32_TYPELESS | DXGI_FORMAT_R32_FLOAT | DXGI_FORMAT_D32_FLOAT => {
            DXGI_FORMAT_R32_FLOAT
        }
        DXGI_FORMAT_R16_TYPELESS | DXGI_FORMAT_R16_UNORM | DXGI_FORMAT_D16_UNORM => {
            DXGI_FORMAT_R16_UNORM
        }
        DXGI_FORMAT_R24G8_TYPELESS | DXGI_FORMAT_D24_UNORM_S8_UINT => {
            DXGI_FORMAT_R24_UNORM_X8_TYPELESS
        }
        DXGI_FORMAT_R32G8X24_TYPELESS | DXGI_FORMAT_D32_FLOAT_S8X24_UINT => {
            DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS
        }
        _ => return None,
    })
}

static MADE: AtomicU64 = AtomicU64::new(0);
static FLAT: AtomicU64 = AtomicU64::new(0);

/// Records into `list` (the present's own) the two eyes of `shown` side by
/// side into a picture of `size` and `format` (the window's back buffer's),
/// and returns that picture, resting in `COPY_SOURCE`, for the present to
/// copy; `None` (the frame goes out flat) if this frame has no inputs or a
/// format the pass cannot take.
pub(crate) fn record(
    host: &Host,
    list: &ID3D12GraphicsCommandList,
    shown: &crate::resource::HostTexture,
    size: [u32; 2],
    format: DXGI_FORMAT,
    inputs: &crate::framewarp::WarpFrameInputs,
) -> Option<ID3D12Resource> {
    let s = settings();
    let flat = || {
        if FLAT.fetch_add(1, Ordering::Relaxed) % 600 == 0 {
            tracing::info!(
                made = MADE.load(Ordering::Relaxed),
                "stereo (LARP_VR): a frame went out flat"
            );
        }
        None
    };
    // SAFETY: plain queries of live resources.
    let (color, depth) = unsafe { (shown.texture.GetDesc(), inputs.depth.GetDesc()) };
    let (Some(color_view), Some(out_view), Some(depth_srv)) =
        (typed(color.Format), typed(format), depth_view(depth.Format))
    else {
        return flat();
    };
    if (color.Width, color.Height) != (u64::from(size[0]), size[1]) || color_view != out_view {
        return flat();
    }
    let Some(pass) = pass(&host.device) else {
        return flat();
    };
    let Some(out) = output(&host.device, size, format) else {
        return flat();
    };
    let view = &inputs.view;
    let sx = view.to_clip[0][0] as f32;
    let (a, b) = (view.to_clip[2][2] as f32, view.to_clip[3][2] as f32);
    // Clip x to pixels: half the width per clip unit; the eye sits half the IPD off centre.
    let shift_per_inv_z = sx * (s.ipd * 0.5) * s.depth * (size[0] as f32 * 0.5);
    let max_shift = s.max_shift * size[0] as f32;
    let render = inputs.depth_size;
    let constants: [u32; 9] = [
        size[0],
        size[1],
        render[0].min(depth.Width as u32).max(1),
        render[1].min(depth.Height).max(1),
        a.to_bits(),
        b.to_bits(),
        shift_per_inv_z.to_bits(),
        max_shift.to_bits(),
        (shift_per_inv_z / s.screen).to_bits(),
    ];
    let slot = pass.next.fetch_add(1, Ordering::Relaxed) % SLOTS;
    let (read, unread) = crate::barriers::bracket(shown, crate::barriers::ACCESS_SHADER_RESOURCE);
    crate::barriers::record_textures(list, &read);
    // SAFETY: an open list; a slot of our ring (it outlives the lists in
    // flight); live textures. The depth copy rests readable by compute
    // (`crate::dlssfg`); our output goes to UAV and back to COPY_SOURCE.
    unsafe {
        let step = host
            .device
            .GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
        let offset = slot * VIEWS * step;
        let cpu = |i: u32| D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: pass.heap.GetCPUDescriptorHandleForHeapStart().ptr + (offset + i * step) as usize,
        };
        let gpu = D3D12_GPU_DESCRIPTOR_HANDLE {
            ptr: pass.heap.GetGPUDescriptorHandleForHeapStart().ptr + u64::from(offset),
        };
        let srv = |format| D3D12_SHADER_RESOURCE_VIEW_DESC {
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
        host.device
            .CreateShaderResourceView(&shown.texture, Some(&srv(color_view)), cpu(0));
        host.device
            .CreateShaderResourceView(&inputs.depth, Some(&srv(depth_srv)), cpu(1));
        let uav = D3D12_UNORDERED_ACCESS_VIEW_DESC {
            Format: out_view,
            ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
            Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                Texture2D: D3D12_TEX2D_UAV {
                    MipSlice: 0,
                    PlaneSlice: 0,
                },
            },
        };
        host.device
            .CreateUnorderedAccessView(&out, None, Some(&uav), cpu(2));
        list.ResourceBarrier(&[transition(
            &out,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        )]);
        list.SetDescriptorHeaps(&[Some(pass.heap.clone())]);
        list.SetComputeRootSignature(&pass.root);
        list.SetPipelineState(&pass.pipeline);
        list.SetComputeRoot32BitConstants(0, 9, constants.as_ptr().cast(), 0);
        list.SetComputeRootDescriptorTable(1, gpu);
        list.Dispatch(size[0].div_ceil(8), size[1].div_ceil(8), 1);
        list.ResourceBarrier(&[transition(
            &out,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
        )]);
    }
    crate::barriers::record_textures(list, &unread);
    if link_on() {
        link_frame(host, list, &out, size, format, view);
    }
    if MADE.fetch_add(1, Ordering::Relaxed) == 0 {
        tracing::info!(
            width = size[0],
            height = size[1],
            near = view.near,
            far = view.far,
            fov_deg = view.fov.to_degrees(),
            shift_px_at_1m = shift_per_inv_z,
            "stereo (LARP_VR): first side-by-side frame"
        );
    }
    Some(out)
}

/// The viewports the interface planes are drawn into with stereo on: one
/// per eye, each half the window wide.
pub(crate) fn eye_viewports(size: [u32; 2]) -> [[f32; 4]; 2] {
    let half = size[0] as f32 * 0.5;
    [
        [0.0, 0.0, half, size[1] as f32],
        [half, 0.0, half, size[1] as f32],
    ]
}

// ---------------------------------------------------------------------------
// The headset link: the two eyes to a viewer outside Wine, the head back.
//
// A file shared with a native Linux OpenXR viewer (`tools/vr-viewer`), by
// default `Z:\dev\shm\larp-vr` (`/dev/shm/larp-vr`; `LARP_VR_SHM`), plain
// reads and writes on both sides, little-endian:
//
//   0   magic "LVR1", version 1
//   8   eye width, eye height (each eye RGBA8, sRGB-encoded, side by side)
//   16  frame number (u64, written last; 0: none yet)
//   24  slot of that frame (0 or 1)
//   28  the title's vertical field of view (radians), 32 its aspect
//   64  the viewer's head pose: number (u64), yaw, pitch, roll (radians,
//       OpenXR's: yaw left, pitch up positive)
//   4096 + slot * eye_w * 2 * eye_h * 4: the frame's pixels, rows packed
//
// Each frame the picture of [`record`] is packed on the card to
// `LARP_VR_EYE_HEIGHT` (1080) high per eye at the title's aspect, copied to
// one of three readback buffers with its frame number written after it
// (`WriteBufferImmediate`), and a thread of ours writes it to the file once
// that number shows the copy is done. The head pose read back turns the
// title's camera through `larp_hle`'s look hook ([`take_head_turn`]).

use std::io::{Read, Seek, SeekFrom};
use std::os::windows::fs::FileExt;

const LINK_MAGIC: u32 = 0x3152_564C;
const LINK_HEADER: u64 = 4096;
const POSE_AT: u64 = 64;
const READBACKS: usize = 3;

fn link_path() -> String {
    std::env::var("LARP_VR_SHM")
        .ok()
        .filter(|p| !p.trim().is_empty())
        .unwrap_or_else(|| r"Z:\dev\shm\larp-vr".into())
}

/// Whether the headset link runs (`LARP_VR` on and `LARP_VR_LINK` not off).
pub(crate) fn link_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        active()
            && !matches!(
                std::env::var("LARP_VR_LINK")
                    .unwrap_or_default()
                    .trim()
                    .to_ascii_lowercase()
                    .as_str(),
                "0" | "off" | "false" | "no"
            )
    })
}

/// How much wider every gameplay camera is with `LARP_VR` (the tangent of
/// half its angle times this; `LARP_VR_FOV_SCALE`, 2 by default: the usual
/// 54 degrees become 90, near a headset's view; 1 leaves the title's).
pub fn fov_scale() -> Option<f32> {
    static K: OnceLock<Option<f32>> = OnceLock::new();
    *K.get_or_init(|| {
        let k = env_f32("LARP_VR_FOV_SCALE", 2.0, 0.5..=4.0);
        (active() && (k - 1.0).abs() > 1e-3).then_some(k)
    })
}

/// Whether the headset's turn drives the title's camera (`LARP_VR_HEAD`, on with the link).
pub fn head_tracking() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        link_on()
            && !matches!(
                std::env::var("LARP_VR_HEAD")
                    .unwrap_or_default()
                    .trim()
                    .to_ascii_lowercase()
                    .as_str(),
                "0" | "off" | "false" | "no"
            )
    })
}

const PACK: &str = r#"
cbuffer P : register(b0) {
    uint2 srcSize;
    uint2 eyeSize;
    uint encode;
};
Texture2D<float4> src : register(t0);
RWTexture2D<float4> dst : register(u0);
float4 at(int2 p) {
    return src.Load(int3(clamp(p, int2(0, 0), int2(srcSize) - 1), 0));
}
float3 srgb(float3 c) {
    c = saturate(c);
    return c <= 0.0031308 ? 12.92 * c : 1.055 * pow(c, 1.0 / 2.4) - 0.055;
}
[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (id.x >= eyeSize.x * 2 || id.y >= eyeSize.y) {
        return;
    }
    uint eye = id.x >= eyeSize.x ? 1 : 0;
    float halfW = float(srcSize.x) * 0.5;
    float x = (float(id.x - eye * eyeSize.x) + 0.5) / float(eyeSize.x) * halfW + float(eye) * halfW - 0.5;
    float y = (float(id.y) + 0.5) / float(eyeSize.y) * float(srcSize.y) - 0.5;
    int2 p = int2(floor(float2(x, y)));
    float2 f = float2(x, y) - float2(p);
    float4 c = lerp(lerp(at(p), at(p + int2(1, 0)), f.x), lerp(at(p + int2(0, 1)), at(p + int2(1, 1)), f.x), f.y);
    float3 rgb = encode != 0 ? srgb(c.rgb) : saturate(c.rgb);
    dst[id.xy] = float4(rgb, 1.0);
}
"#;

struct Readback {
    buffer: ID3D12Resource,
    mapped: usize,
}

struct Link {
    root: ID3D12RootSignature,
    pipeline: ID3D12PipelineState,
    heap: ID3D12DescriptorHeap,
    packed: ID3D12Resource,
    eye: [u32; 2],
    pitch: u32,
    readbacks: Vec<Readback>,
    frame: u32,
    send: std::sync::mpsc::Sender<(usize, u32)>,
}

// SAFETY: D3D12 objects are free-threaded; the mapped pointers are only read
// by the writer thread, for buffers that live as long as the process.
unsafe impl Send for Link {}

static LINK: Mutex<Option<Link>> = Mutex::new(None);
static LINK_FAILED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn eye_height() -> u32 {
    env_f32("LARP_VR_EYE_HEIGHT", 1080.0, 360.0..=2160.0) as u32
}

impl Link {
    fn new(device: &ID3D12Device, aspect: f32) -> Result<Link, String> {
        let h = eye_height() & !1;
        let w = ((h as f32 * aspect.clamp(0.5, 4.0)) as u32 + 31) & !31;
        fn e(what: &'static str) -> impl Fn(windows::core::Error) -> String {
            move |err| format!("{what}: {err}")
        }
        let ranges = [
            D3D12_DESCRIPTOR_RANGE {
                RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
                NumDescriptors: 1,
                ..Default::default()
            },
            D3D12_DESCRIPTOR_RANGE {
                RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_UAV,
                NumDescriptors: 1,
                OffsetInDescriptorsFromTableStart: 1,
                ..Default::default()
            },
        ];
        let root = crate::host::root_signature_from_params(
            device,
            &[
                crate::host::root_param_constants(0, 5),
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
        )
        .map_err(e("root signature"))?;
        let code =
            crate::host::compile(PACK, s!("main"), s!("cs_5_1")).map_err(e("pack shader"))?;
        let pitch = (w * 2 * 4).div_ceil(D3D12_TEXTURE_DATA_PITCH_ALIGNMENT)
            * D3D12_TEXTURE_DATA_PITCH_ALIGNMENT;
        let size = u64::from(pitch) * u64::from(h);
        // SAFETY: plain object creation; the readback buffers stay mapped for the process.
        unsafe {
            let pipeline = device
                .CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                    pRootSignature: std::mem::transmute_copy(&root),
                    CS: D3D12_SHADER_BYTECODE {
                        pShaderBytecode: code.as_ptr().cast(),
                        BytecodeLength: code.len(),
                    },
                    ..Default::default()
                })
                .map_err(e("pack pipeline"))?;
            let heap: ID3D12DescriptorHeap = device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                    NumDescriptors: 2 * READBACKS as u32,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    NodeMask: 0,
                })
                .map_err(e("pack views"))?;
            let tex = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: u64::from(w * 2),
                Height: h,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                ..Default::default()
            };
            let mut packed: Option<ID3D12Resource> = None;
            device
                .CreateCommittedResource(
                    &D3D12_HEAP_PROPERTIES {
                        Type: D3D12_HEAP_TYPE_DEFAULT,
                        ..Default::default()
                    },
                    D3D12_HEAP_FLAG_NONE,
                    &tex,
                    D3D12_RESOURCE_STATE_COPY_SOURCE,
                    None,
                    &mut packed,
                )
                .map_err(e("packed picture"))?;
            let buf = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: size + 256,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: DXGI_FORMAT_UNKNOWN,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                ..Default::default()
            };
            let mut readbacks = Vec::new();
            for _ in 0..READBACKS {
                let mut b: Option<ID3D12Resource> = None;
                device
                    .CreateCommittedResource(
                        &D3D12_HEAP_PROPERTIES {
                            Type: D3D12_HEAP_TYPE_READBACK,
                            ..Default::default()
                        },
                        D3D12_HEAP_FLAG_NONE,
                        &buf,
                        D3D12_RESOURCE_STATE_COPY_DEST,
                        None,
                        &mut b,
                    )
                    .map_err(e("readback buffer"))?;
                let b = b.ok_or("no readback buffer")?;
                let mut p: *mut c_void = std::ptr::null_mut();
                b.Map(0, None, Some(&mut p)).map_err(e("readback map"))?;
                readbacks.push(Readback {
                    buffer: b,
                    mapped: p as usize,
                });
            }
            let send = writer(
                [w, h],
                pitch,
                size,
                readbacks.iter().map(|r| r.mapped).collect(),
            )?;
            Ok(Link {
                root,
                pipeline,
                heap,
                packed: packed.ok_or("no packed picture")?,
                eye: [w, h],
                pitch,
                readbacks,
                frame: 0,
                send,
            })
        }
    }
}

use std::ffi::c_void;

/// The thread that writes finished frames to the shared file.
fn writer(
    eye: [u32; 2],
    pitch: u32,
    size: u64,
    mapped: Vec<usize>,
) -> Result<std::sync::mpsc::Sender<(usize, u32)>, String> {
    let path = link_path();
    let image = u64::from(eye[0] * 2 * 4) * u64::from(eye[1]);
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open(&path)
        .map_err(|e| format!("{path}: {e}"))?;
    file.set_len(LINK_HEADER + 2 * image)
        .map_err(|e| format!("{path}: {e}"))?;
    let mut head = Vec::new();
    for v in [LINK_MAGIC, 1, eye[0], eye[1]] {
        head.extend_from_slice(&v.to_le_bytes());
    }
    file.seek_write(&head, 0)
        .map_err(|e| format!("{path}: {e}"))?;
    let (send, recv) = std::sync::mpsc::channel::<(usize, u32)>();
    std::thread::Builder::new()
        .name("larp-vr-link".into())
        .spawn(move || {
            let row = (eye[0] * 2 * 4) as usize;
            let mut packed = vec![0u8; image as usize];
            let mut written = 0u64;
            while let Ok((slot, frame)) = recv.recv() {
                let base = mapped[slot] as *const u8;
                // The copy is done when the frame number written after it is there.
                let began = std::time::Instant::now();
                loop {
                    // SAFETY: the mapped readback buffer, `size + 256` bytes long.
                    let mark = unsafe { (base.add(size as usize) as *const u32).read_volatile() };
                    if mark == frame {
                        break;
                    }
                    if began.elapsed() > std::time::Duration::from_millis(500) {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_micros(500));
                }
                for y in 0..eye[1] as usize {
                    // SAFETY: within the mapped buffer (pitch * height bytes).
                    let src = unsafe { std::slice::from_raw_parts(base.add(y * pitch as usize), row) };
                    packed[y * row..(y + 1) * row].copy_from_slice(src);
                }
                let at = u64::from(frame % 2);
                if file.seek_write(&packed, LINK_HEADER + at * image).is_err() {
                    continue;
                }
                let (fov, aspect) = {
                    let v = VIEW.lock().unwrap_or_else(|e| e.into_inner());
                    (v.0, v.1)
                };
                let mut tail = Vec::new();
                tail.extend_from_slice(&(at as u32).to_le_bytes());
                tail.extend_from_slice(&fov.to_le_bytes());
                tail.extend_from_slice(&aspect.to_le_bytes());
                let _ = file.seek_write(&tail, 24);
                let _ = file.seek_write(&u64::from(frame).to_le_bytes(), 16);
                written += 1;
                if written == 1 {
                    tracing::info!(path = %link_path(), eye_w = eye[0], eye_h = eye[1], "stereo (LARP_VR): first frame to the headset link");
                }
            }
        })
        .map_err(|e| format!("writer thread: {e}"))?;
    Ok(send)
}

/// The title's vertical field of view and aspect, for the viewer.
static VIEW: Mutex<(f32, f32)> = Mutex::new((0.0, 0.0));

/// Packs `out` (the side-by-side picture, resting in `COPY_SOURCE`) for the
/// headset and records its readback, on the present's list.
fn link_frame(
    host: &Host,
    list: &ID3D12GraphicsCommandList,
    out: &ID3D12Resource,
    size: [u32; 2],
    format: DXGI_FORMAT,
    view: &crate::dlssfg::View,
) {
    if LINK_FAILED.load(Ordering::Relaxed) {
        return;
    }
    let mut kept = LINK.lock().unwrap_or_else(|e| e.into_inner());
    if kept.is_none() {
        match Link::new(&host.device, view.aspect) {
            Ok(l) => {
                tracing::info!(eye_w = l.eye[0], eye_h = l.eye[1], path = %link_path(), "stereo (LARP_VR): headset link made");
                *kept = Some(l);
            }
            Err(e) => {
                tracing::warn!(error = %e, "stereo (LARP_VR): no headset link");
                LINK_FAILED.store(true, Ordering::Relaxed);
                return;
            }
        }
    }
    let Some(l) = kept.as_mut() else { return };
    *VIEW.lock().unwrap_or_else(|e| e.into_inner()) = (view.fov, view.aspect);
    l.frame = l.frame.wrapping_add(1).max(1);
    let frame = l.frame;
    let slot = frame as usize % READBACKS;
    let encode = u32::from(matches!(format, DXGI_FORMAT_R16G16B16A16_FLOAT));
    let constants = [size[0], size[1], l.eye[0], l.eye[1], encode];
    let src_view = typed(format).unwrap_or(format);
    // SAFETY: an open list; our own resources, each back in its resting state at the end.
    unsafe {
        let step = host
            .device
            .GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
        let offset = slot as u32 * 2 * step;
        let cpu = |i: u32| D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: l.heap.GetCPUDescriptorHandleForHeapStart().ptr + (offset + i * step) as usize,
        };
        let gpu = D3D12_GPU_DESCRIPTOR_HANDLE {
            ptr: l.heap.GetGPUDescriptorHandleForHeapStart().ptr + u64::from(offset),
        };
        host.device.CreateShaderResourceView(
            out,
            Some(&D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: src_view,
                ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Texture2D: D3D12_TEX2D_SRV {
                        MipLevels: 1,
                        ..Default::default()
                    },
                },
            }),
            cpu(0),
        );
        host.device
            .CreateUnorderedAccessView(&l.packed, None, None, cpu(1));
        list.ResourceBarrier(&[
            transition(
                out,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
                D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
            ),
            transition(
                &l.packed,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            ),
        ]);
        list.SetDescriptorHeaps(&[Some(l.heap.clone())]);
        list.SetComputeRootSignature(&l.root);
        list.SetPipelineState(&l.pipeline);
        list.SetComputeRoot32BitConstants(0, 5, constants.as_ptr().cast(), 0);
        list.SetComputeRootDescriptorTable(1, gpu);
        list.Dispatch((l.eye[0] * 2).div_ceil(8), l.eye[1].div_ceil(8), 1);
        list.ResourceBarrier(&[
            transition(
                out,
                D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
            ),
            transition(
                &l.packed,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
            ),
        ]);
        let rb = &l.readbacks[slot];
        let dst = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(&rb.buffer),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: 0,
                    Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                        Width: l.eye[0] * 2,
                        Height: l.eye[1],
                        Depth: 1,
                        RowPitch: l.pitch,
                    },
                },
            },
        };
        let src = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(&l.packed),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: 0,
            },
        };
        list.CopyTextureRegion(&dst, 0, 0, 0, &src, None);
        if let Ok(list2) = list.cast::<ID3D12GraphicsCommandList2>() {
            let mark = D3D12_WRITEBUFFERIMMEDIATE_PARAMETER {
                Dest: rb.buffer.GetGPUVirtualAddress() + u64::from(l.pitch) * u64::from(l.eye[1]),
                Value: frame,
            };
            list2.WriteBufferImmediate(1, &mark, None);
        }
    }
    let _ = l.send.send((slot, frame));
}

/// The head's turn since the last call, as (heading, pitch) radians in the
/// title's sense (heading left, pitch up positive), from the viewer's pose;
/// `None` before a pose, or with head tracking off.
pub fn take_head_turn() -> Option<(f32, f32)> {
    static FILE: Mutex<Option<std::fs::File>> = Mutex::new(None);
    static LAST: Mutex<Option<(u64, f32, f32)>> = Mutex::new(None);
    if !head_tracking() {
        return None;
    }
    let mut f = FILE.lock().unwrap_or_else(|e| e.into_inner());
    if f.is_none() {
        *f = std::fs::File::open(link_path()).ok();
    }
    let file = f.as_mut()?;
    let mut b = [0u8; 16];
    file.seek(SeekFrom::Start(POSE_AT)).ok()?;
    file.read_exact(&mut b).ok()?;
    let seq = u64::from_le_bytes(b[0..8].try_into().ok()?);
    let yaw = f32::from_le_bytes(b[8..12].try_into().ok()?);
    let pitch = f32::from_le_bytes(b[12..16].try_into().ok()?);
    if seq == 0 || !yaw.is_finite() || !pitch.is_finite() {
        return None;
    }
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let turn = last.map(|(s, y, p)| {
        if s == seq {
            return (0.0, 0.0);
        }
        let mut dy = yaw - y;
        if dy > std::f32::consts::PI {
            dy -= std::f32::consts::TAU;
        } else if dy < -std::f32::consts::PI {
            dy += std::f32::consts::TAU;
        }
        (dy, pitch - p)
    });
    *last = Some((seq, yaw, pitch));
    turn
}

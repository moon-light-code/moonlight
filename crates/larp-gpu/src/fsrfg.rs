//! AMD FSR frame generation: the second of [`crate::dlssfg`]'s two
//! generators, through AMD's runtime ([`crate::ffx`]), which runs the newest
//! version the card has (FSR 4's frame generation on the cards that have
//! it, else FSR 3.1's frame interpolation). It generates one frame to each
//! of the title's.
//!
//! It is driven by hand (`frame-interpolation-api.md`, "Dispatch frame
//! generation"): AMD's replacement swap chain is not made, since
//! [`crate::dlssfg`] shows and paces the pictures itself. The configuration
//! and the preparation name `FFX_FRAMEGENERATION_FLAG_NO_SWAPCHAIN_CONTEXT_NOTIFY`
//! (the generation has no flags), which keeps the
//! context off the swap chain, as AMD's sample does where it has no
//! replacement swap chain (`fsrapirendermodule.cpp`).
//!
//! A frame of the title's is given to it by three calls, in the order FSR 4
//! requires (`frame-interpolation-ml.md`, "Call order"), all recorded at the
//! title's present on [`crate::dlssfg`]'s list, on the graphics queue
//! (no asynchronous work): the configuration; the preparation, with the
//! frame's depth, motion vectors, jitter and camera, as the title gives
//! them to its own FidelityFX upscaler; and the generation, with the
//! title's picture in and the frame before it out. The three name one
//! frame number, one more than the last frame's: any other step, or a
//! reset, starts the generation anew.
//!
//! The context is not thread-safe (`frame-interpolation-api.md`, "Thread
//! safety"): it is made, used and destroyed under [`crate::dlssfg`]'s lock
//! of its presenting side.

use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::{Acquire, Relaxed, Release}};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_BARRIER,
    D3D12_RESOURCE_BARRIER_0, D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES, D3D12_RESOURCE_BARRIER_FLAG_NONE,
    D3D12_RESOURCE_BARRIER_TYPE_TRANSITION, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_TEXTURE2D,
    D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
    D3D12_RESOURCE_STATES, D3D12_RESOURCE_TRANSITION_BARRIER, D3D12_TEXTURE_LAYOUT_UNKNOWN, ID3D12CommandQueue,
    ID3D12Device, ID3D12GraphicsCommandList, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_R10G10B10A2_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{DXGI_SWAP_CHAIN_DESC1, IDXGIFactory2, IDXGISwapChain3, IDXGISwapChain4};
use windows::core::Interface;

use crate::ffx::{self, Header, OK, Resource};

/// `FfxApiCreateContextFramegenerationFlags`.
const ENABLE_ASYNC_WORKLOAD: u32 = 1 << 0;
const MOTION_VECTORS_AT_OUTPUT: u32 = 1 << 1;
const MOTION_VECTORS_JITTERED: u32 = 1 << 2;
const DEPTH_INVERTED: u32 = 1 << 3;
const DEPTH_INFINITE: u32 = 1 << 4;
const HIGH_DYNAMIC_RANGE: u32 = 1 << 5;

/// `FFX_FRAMEGENERATION_FLAG_NO_SWAPCHAIN_CONTEXT_NOTIFY`.
const NO_SWAP_CHAIN: u32 = 1 << 3;

/// `FFX_FRAMEGENERATION_VERSION`: the headers these descriptions are from
/// (4.0.2).
const HEADERS_VERSION: u32 = (4 << 22) | 2;

/// `FfxApiBackbufferTransferFunction`.
const TRANSFER_SRGB: u32 = 0;
const TRANSFER_PQ: u32 = 1;
const TRANSFER_SCRGB: u32 = 2;

/// `ffxCreateContextDescFrameGeneration`.
#[repr(C)]
struct CreateDesc {
    header: Header,
    flags: u32,
    display: [u32; 2],
    max_render: [u32; 2],
    format: u32,
}

/// `ffxCreateContextDescFrameGenerationVersion`.
#[repr(C)]
struct CreateVersion {
    header: Header,
    version: u32,
}

/// `ffxConfigureDescFrameGeneration`.
#[repr(C)]
struct Configure {
    header: Header,
    swap_chain: *mut c_void,
    present_callback: *const c_void,
    present_callback_context: *mut c_void,
    generation_callback: *const c_void,
    generation_callback_context: *mut c_void,
    enabled: bool,
    allow_async: bool,
    hudless: Resource,
    flags: u32,
    only_generated: bool,
    rect: [i32; 4],
    frame: u64,
}

/// `ffxDispatchDescFrameGenerationPrepareV2`.
#[repr(C)]
struct Prepare {
    header: Header,
    frame: u64,
    flags: u32,
    list: *mut c_void,
    render: [u32; 2],
    jitter: [f32; 2],
    vectors_scale: [f32; 2],
    frame_ms: f32,
    reset: bool,
    near: f32,
    far: f32,
    fov: f32,
    meters: f32,
    depth: Resource,
    vectors: Resource,
    position: [f32; 3],
    up: [f32; 3],
    right: [f32; 3],
    forward: [f32; 3],
}

/// `ffxDispatchDescFrameGeneration`.
#[repr(C)]
struct Generate {
    header: Header,
    list: *mut c_void,
    picture: Resource,
    outputs: [Resource; 4],
    count: u32,
    reset: bool,
    transfer: u32,
    luminance: [f32; 2],
    rect: [i32; 4],
    frame: u64,
}

/// `FfxApiEffectMemoryUsage` and `ffxQueryDescFrameGenerationGetGPUMemoryUsage`.
#[repr(C)]
#[derive(Default)]
struct MemoryUsage {
    total: u64,
    aliasable: u64,
}

#[repr(C)]
struct MemoryQuery {
    header: Header,
    usage: *mut MemoryUsage,
}

// The headers' layouts on x64.
const _: () = {
    assert!(std::mem::size_of::<Resource>() == 48);
    assert!(std::mem::size_of::<CreateDesc>() == 40);
    assert!(std::mem::size_of::<Configure>() == 144);
    assert!(std::mem::size_of::<Prepare>() == 232);
    assert!(std::mem::size_of::<Generate>() == 312);
};

/// The context's creation flags for these inputs and pictures; a context
/// is made again when they change.
pub(crate) fn flags(
    depth_inverted: bool,
    depth_infinite: bool,
    vectors_jittered: bool,
    vectors_at_output: bool,
    picture: DXGI_FORMAT,
) -> u32 {
    let mut flags = 0;
    for (on, flag) in [
        (depth_inverted, DEPTH_INVERTED),
        (depth_infinite, DEPTH_INFINITE),
        (vectors_jittered, MOTION_VECTORS_JITTERED),
        (vectors_at_output, MOTION_VECTORS_AT_OUTPUT),
        (hdr(picture), HIGH_DYNAMIC_RANGE),
    ] {
        if on {
            flags |= flag;
        }
    }
    flags
}

/// The swap chain's colour space is left at DXGI's default, which for a
/// half-float picture is linear scRGB: the one picture format of ours that
/// is high dynamic range.
fn hdr(picture: DXGI_FORMAT) -> bool {
    picture == DXGI_FORMAT_R16G16B16A16_FLOAT
        || (picture == DXGI_FORMAT_R10G10B10A2_UNORM && crate::hdr::hdr_active())
}

fn transfer_and_luminance(picture: DXGI_FORMAT) -> (u32, [f32; 2]) {
    if picture == DXGI_FORMAT_R10G10B10A2_UNORM && crate::hdr::hdr_active() {
        (TRANSFER_PQ, [0.0, 10000.0])
    } else if picture == DXGI_FORMAT_R16G16B16A16_FLOAT {
        (TRANSFER_SCRGB, [0.0, 80.0])
    } else {
        (TRANSFER_SRGB, [0.0, 0.0])
    }
}

/// Why a context for pictures of `size` in the runtime's surface format
/// `format`, from inputs of `render` at most, is not asked of the runtime,
/// if it is not: a size of nothing, inputs larger than the pictures or a
/// format the runtime has no name for (0). What it would make of such a
/// description it does not always return as an error.
fn unfit_context(size: [u32; 2], render: [u32; 2], format: u32) -> Option<String> {
    let [w, h] = size;
    let [rw, rh] = render;
    if w == 0 || h == 0 || rw == 0 || rh == 0 {
        return Some(format!("a size of nothing (pictures {w}x{h}, inputs {rw}x{rh})"));
    }
    if rw > w || rh > h {
        return Some(format!("inputs of {rw}x{rh}, larger than the pictures of {w}x{h}"));
    }
    if format == 0 {
        return Some("a picture format the runtime has no name for".to_owned());
    }
    None
}

/// Why a frame is not given to a context made for pictures of `size` and
/// inputs of `max_render` at most, if it is not: its pictures and inputs
/// are not of the sizes the context was made for, or its depth or motion
/// vector texture is smaller than the part of it the frame uses (the
/// runtime would read outside it).
fn unfit_frame(
    size: [u32; 2],
    max_render: [u32; 2],
    frame: [u32; 2],
    render: [u32; 2],
    depth: [u32; 2],
    vectors: [u32; 2],
    picture: [u32; 2],
    output: [u32; 2],
) -> Option<String> {
    let fits = |inner: [u32; 2], outer: [u32; 2]| inner[0] <= outer[0] && inner[1] <= outer[1];
    let text = |s: [u32; 2]| format!("{}x{}", s[0], s[1]);
    if frame != size || picture != size || output != size {
        return Some(format!(
            "pictures of {} (ours {} and {}) given to a context made for {}",
            text(frame),
            text(picture),
            text(output),
            text(size)
        ));
    }
    if render[0] == 0 || render[1] == 0 || !fits(render, max_render) {
        return Some(format!("inputs of {} given to a context made for {} at most", text(render), text(max_render)));
    }
    if !fits(render, depth) || !fits(render, vectors) {
        return Some(format!(
            "inputs of {} in a depth texture of {} and a motion vector texture of {}",
            text(render),
            text(depth),
            text(vectors)
        ));
    }
    None
}

/// The width and height of a texture.
fn dims(texture: &ID3D12Resource) -> [u32; 2] {
    // SAFETY: a live resource.
    let desc = unsafe { texture.GetDesc() };
    [u32::try_from(desc.Width).unwrap_or(u32::MAX), desc.Height]
}

/// A frame generation context of the runtime's.
pub(crate) struct Context {
    handle: ffx::Context,
    /// The pictures' size and the largest inputs it was made for.
    size: [u32; 2],
    max_render: [u32; 2],
    /// The number of the next frame given to it.
    next: AtomicU64,
    /// The version the runtime runs for it, as it names it.
    pub(crate) provider: String,
    /// The card memory it took, in bytes (0: not said).
    pub(crate) memory: u64,
}

// SAFETY: the runtime's handle, used under [`crate::dlssfg`]'s lock.
unsafe impl Send for Context {}
// SAFETY: as above.
unsafe impl Sync for Context {}

impl Drop for Context {
    fn drop(&mut self) {
        let Some(api) = ffx::api() else { return };
        // Every list of ours that named the context has run (as for NGX's
        // feature, `crate::dlssfg`). The SDK's shutdown configures the
        // context off first to flush its replacement swap chain's work,
        // which there is none of here.
        // SAFETY: a context the runtime made.
        let result = unsafe { (api.destroy)(&mut self.handle, std::ptr::null()) };
        if result != OK {
            tracing::warn!(result, "FSR frame generation: the context could not be destroyed");
        }
    }
}

/// What one generation is given.
pub(crate) struct Frame<'a> {
    /// The swap chain the pictures are shown on.
    pub swap_chain: *mut c_void,
    /// Our copies of the frame's depth and motion vectors, in the state of
    /// a shader's read outside the pixel stage.
    pub depth: &'a ID3D12Resource,
    pub vectors: &'a ID3D12Resource,
    /// The title's picture, in the same state; and the generated one's
    /// texture, in the state of unordered access. Each is left as it was.
    pub picture: &'a ID3D12Resource,
    pub output: &'a ID3D12Resource,
    pub size: [u32; 2],
    pub format: DXGI_FORMAT,
    pub render: [u32; 2],
    /// As the title gives them to its upscaler: jitter in render pixels,
    /// the motion vectors' scale to pixels, the two plane distances in its
    /// order and the vertical field of view in radians.
    pub jitter: [f32; 2],
    pub vectors_scale: [f32; 2],
    pub planes: [f32; 2],
    pub fov: f32,
    pub frame_ms: f32,
    pub reset: bool,
    /// The camera in the world: its position and its unit axes.
    pub position: [f32; 3],
    pub up: [f32; 3],
    pub right: [f32; 3],
    pub forward: [f32; 3],
}

impl Context {
    /// A context for pictures of `size` and `format`, from inputs of
    /// `render` at most, with creation `flags` ([`flags`]).
    pub(crate) fn make(size: [u32; 2], format: DXGI_FORMAT, render: [u32; 2], flags: u32) -> Result<Context, String> {
        let api = ffx::api().ok_or("no FidelityFX runtime")?;
        if ffx::device_removed() {
            return Err("the host device is removed".to_owned());
        }
        if let Some(why) = unfit_context(size, render, ffx::surface_format(format)) {
            return Err(format!("the context is not asked for: {why}"));
        }
        let mut backend = ffx::backend().ok_or("no host device")?;
        let mut version =
            CreateVersion { header: Header { kind: ffx::CREATE_FRAMEGENERATION_VERSION, next: &mut backend.header }, version: HEADERS_VERSION };
        let mut desc = CreateDesc {
            header: Header { kind: ffx::CREATE_FRAMEGENERATION, next: &mut version.header },
            flags,
            display: size,
            max_render: render,
            format: ffx::surface_format(format),
        };
        let mut handle: ffx::Context = std::ptr::null_mut();
        // SAFETY: a chain of descriptions that live until the call returns;
        // no allocation callbacks.
        let result = unsafe { (api.create)(&mut handle, &mut desc.header, std::ptr::null()) };
        if result != OK || handle.is_null() {
            return Err(format!("the context could not be made (FidelityFX {result})"));
        }
        let provider = ffx::provider(&mut handle).unwrap_or_else(|| "?".to_owned());
        let mut usage = MemoryUsage::default();
        let mut query = MemoryQuery { header: Header::new(ffx::QUERY_FRAMEGENERATION_GPU_MEMORY_USAGE), usage: &mut usage };
        // SAFETY: a context the runtime made; it writes the usage.
        let memory = if unsafe { (api.query)(&mut handle, &mut query.header) } == OK { usage.total } else { 0 };
        Ok(Context { handle, size, max_render: render, next: AtomicU64::new(0), provider, memory })
    }

    /// Records the generation of the frame before `f`'s picture on `list`;
    /// Err: the call that failed and its code.
    pub(crate) fn generate(&self, list: &ID3D12GraphicsCommandList, f: &Frame) -> Result<(), String> {
        let api = ffx::api().ok_or("no FidelityFX runtime")?;
        if ffx::device_removed() {
            return Err("the host device is removed".to_owned());
        }
        let unfit = unfit_frame(
            self.size,
            self.max_render,
            f.size,
            f.render,
            dims(f.depth),
            dims(f.vectors),
            dims(f.picture),
            dims(f.output),
        );
        if let Some(why) = unfit {
            return Err(format!("the frame is not given to the context: {why}"));
        }
        let frame = self.next.fetch_add(1, Relaxed);
        let rect = [0, 0, f.size[0] as i32, f.size[1] as i32];
        let mut handle = self.handle;
        let configure = Configure {
            header: Header::new(ffx::CONFIGURE_FRAMEGENERATION),
            swap_chain: f.swap_chain,
            present_callback: std::ptr::null(),
            present_callback_context: std::ptr::null_mut(),
            generation_callback: std::ptr::null(),
            generation_callback_context: std::ptr::null_mut(),
            enabled: true,
            allow_async: false,
            hudless: Resource::NONE,
            flags: NO_SWAP_CHAIN,
            only_generated: false,
            rect,
            frame,
        };
        // SAFETY: a context the runtime made and a description that lives
        // until the call returns.
        let result = unsafe { (api.configure)(&mut handle, &configure.header) };
        if result != OK {
            return Err(format!("configuring returned FidelityFX {result}"));
        }
        let prepare = Prepare {
            header: Header::new(ffx::DISPATCH_FRAMEGENERATION_PREPARE_V2),
            frame,
            flags: NO_SWAP_CHAIN,
            list: list.as_raw(),
            render: f.render,
            jitter: f.jitter,
            vectors_scale: f.vectors_scale.map(|v| if v == 0.0 { 1.0 } else { v }),
            frame_ms: f.frame_ms,
            reset: f.reset,
            near: f.planes[0],
            far: f.planes[1],
            fov: f.fov,
            // As AMD's sample: the runtime's own unit.
            meters: 0.0,
            depth: ffx::resource(f.depth, ffx::STATE_COMPUTE_READ),
            vectors: ffx::resource(f.vectors, ffx::STATE_COMPUTE_READ),
            position: f.position,
            up: f.up,
            right: f.right,
            forward: f.forward,
        };
        // SAFETY: as above; an open list of ours and live textures.
        let result = unsafe { (api.dispatch)(&mut handle, &prepare.header) };
        if result != OK {
            return Err(format!("the preparation returned FidelityFX {result}"));
        }
        let mut outputs = [Resource::NONE; 4];
        outputs[0] = ffx::resource(f.output, ffx::STATE_UNORDERED_ACCESS);
        let (transfer, luminance) = transfer_and_luminance(f.format);
        let generate = Generate {
            header: Header::new(ffx::DISPATCH_FRAMEGENERATION),
            list: list.as_raw(),
            picture: ffx::resource(f.picture, ffx::STATE_COMPUTE_READ),
            outputs,
            count: 1,
            reset: f.reset,
            transfer,
            luminance,
            rect,
            frame,
        };
        // SAFETY: as above.
        let result = unsafe { (api.dispatch)(&mut handle, &generate.header) };
        if result != OK {
            return Err(format!("the generation returned FidelityFX {result}"));
        }
        Ok(())
    }
}

// ============================================================================
// AMD FidelityFX Replacement SwapChain (Driver-Assisted Frame Pacing + Async)
// ============================================================================

/// `ffxCreateContextDescFrameGenerationSwapChainForHwndDX12`.
#[repr(C)]
struct CreateSwapChainForHwndDX12 {
    header: Header,
    swapchain: *mut *mut c_void,
    hwnd: *mut c_void,
    desc: *const DXGI_SWAP_CHAIN_DESC1,
    fullscreen_desc: *const c_void,
    dxgi_factory: *mut c_void,
    game_queue: *mut c_void,
}

const _: () = {
    assert!(std::mem::size_of::<CreateSwapChainForHwndDX12>() == 64);
};

static SWAPCHAIN_ACTIVE: AtomicBool = AtomicBool::new(false);
static SWAPCHAIN_GENERATING_NOW: AtomicBool = AtomicBool::new(false);

/// Swap-chain buffer count when AMD's FidelityFX replacement swapchain owns the swapchain.
/// Defaults to 3 (triple buffering) so the pacer can hold generated + real frames in flight
/// without stalling `GetCurrentBackBufferIndex()` / `Present()` on double-buffered swapchains.
/// Override with `LARP_FSR_BUFFERS` (`2..=8`).
pub(crate) fn buffers() -> u32 {
    static BUFFERS: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *BUFFERS.get_or_init(|| {
        std::env::var("LARP_FSR_BUFFERS")
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok())
            .map(|n| n.clamp(2, 8))
            .unwrap_or(3)
    })
}

/// Whether AMD's FidelityFX replacement swapchain should wrap DXGI at startup:
/// only on AMD cards (it is untested on others) and when FSR is the frame
/// generator asked for, with frames to generate, so
/// DLSS or XeSS frame generation and frame generation off keep the plain swap
/// chain. It is decided once, when the title makes its swap chain; switching to
/// FSR later in the run uses the plain swap chain until the next start.
/// Disabled if `LARP_FSR_SWAPCHAIN=0|off|false` or the FidelityFX runtime has no FG provider.
pub(crate) fn swapchain_wanted() -> bool {
    if matches!(
        std::env::var("LARP_FSR_SWAPCHAIN").ok().as_deref().map(str::trim),
        Some("0" | "off" | "OFF" | "false" | "FALSE")
    ) {
        return false;
    }
    larp_shader::emit::host_is_amd()
        && crate::dlssfg::fsr_wanted()
        && crate::fsr::ready()
        && !ffx::versions(ffx::CREATE_FRAMEGENERATION).is_empty()
}

/// Whether AMD's FidelityFX replacement swapchain is currently presenting.
pub(crate) fn swapchain_active() -> bool {
    SWAPCHAIN_ACTIVE.load(Acquire)
}

/// Whether `dlssfg::dispatched` should capture depth/MV copies for AMD's replacement swapchain.
pub(crate) fn swapchain_generating() -> bool {
    swapchain_active() && crate::dlssfg::fsr_wanted()
}

/// Whether AMD's replacement swapchain actively generated on the last present (for F9 overlay).
pub(crate) fn swapchain_generating_now() -> bool {
    SWAPCHAIN_GENERATING_NOW.load(Relaxed)
}

/// Whether async compute is allowed for FSR FG on the replacement swapchain.
/// Defaults to `false` because AMD's async FG queue can TDR (`0x887A0006`) when combined
/// with `LARP_ASYNC_COMPUTE=1`; set `LARP_FSR_FG_ASYNC=1` to opt in.
fn allow_async_workload() -> bool {
    matches!(
        std::env::var("LARP_FSR_FG_ASYNC").ok().as_deref().map(str::trim),
        Some("1" | "on" | "ON" | "true" | "TRUE")
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct SwapChainFgKey {
    size: [u32; 2],
    format: i32,
    flags: u32,
}

struct HudlessRing {
    size: [u32; 2],
    format: DXGI_FORMAT,
    slots: [ID3D12Resource; 3],
}

struct SwapChainState {
    /// FidelityFX swapchain context (kept alive for the lifetime of the swapchain).
    _swapchain_ctx: ffx::Context,
    /// AMD's `IDXGISwapChain4` proxy (also handed to `host.rs` as `IDXGISwapChain3`).
    swap_chain: IDXGISwapChain4,
    /// Heap-pinned FSR FG context handle so `generation_callback_context` stays address-stable.
    fg_ctx: Option<Box<ffx::Context>>,
    fg_key: Option<SwapChainFgKey>,
    fg_max_render: [u32; 2],
    provider: Option<String>,
    /// 3-slot owned copies of the HUD-less scene texture so async compute never races the title.
    hudless: Option<HudlessRing>,
    enabled: bool,
    frame_id: u64,
    last_present: Option<Instant>,
    failures: u32,
    refused: Option<SwapChainFgKey>,
}

// SAFETY: accessed only under `SWAPCHAIN_STATE` mutex from the presenter thread.
unsafe impl Send for SwapChainState {}

static SWAPCHAIN_STATE: Mutex<Option<SwapChainState>> = Mutex::new(None);

fn lock_state() -> std::sync::MutexGuard<'static, Option<SwapChainState>> {
    SWAPCHAIN_STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Provider version string currently running on AMD's replacement swapchain, if any.
pub(crate) fn swapchain_provider() -> Option<String> {
    lock_state().as_ref().and_then(|s| s.provider.clone())
}

/// Callback invoked by AMD's replacement swapchain during `Present()` to dispatch FSR FG.
unsafe extern "C" fn generate_callback(desc: *mut Header, user_ctx: *mut c_void) -> u32 {
    if desc.is_null() || user_ctx.is_null() {
        return ffx::PARAMETER;
    }
    let Some(api) = ffx::api() else {
        return ffx::ERROR;
    };
    if ffx::device_removed() || crate::host::host().is_some_and(|h| unsafe { h.device.GetDeviceRemovedReason() }.is_err()) {
        SWAPCHAIN_GENERATING_NOW.store(false, Relaxed);
        return ffx::ERROR;
    }
    // SAFETY: `user_ctx` points to the heap-pinned `Box<ffx::Context>` in `SwapChainState`,
    // which is always disabled (`configure_off`) and flushed before being dropped or replaced.
    let result = unsafe { (api.dispatch)(user_ctx.cast::<ffx::Context>(), desc) };
    static LOGGED_OK: AtomicBool = AtomicBool::new(false);
    static LOGGED_ERR: AtomicBool = AtomicBool::new(false);
    if result == OK {
        if !LOGGED_OK.swap(true, Relaxed) {
            // SAFETY: `desc` is valid for the duration of the callback.
            let kind = unsafe { (*desc).kind };
            tracing::info!(
                desc_kind = format_args!("{kind:#x}"),
                "FSR frame generation (swapchain): first generation callback dispatched OK"
            );
        }
    } else if !LOGGED_ERR.swap(true, Relaxed) {
        let kind = unsafe { (*desc).kind };
        tracing::warn!(
            result,
            desc_kind = format_args!("{kind:#x}"),
            "FSR frame generation (swapchain): generation callback returned error (said once)"
        );
    }
    result
}

fn transition_barrier(
    resource: &ID3D12Resource,
    before: D3D12_RESOURCE_STATES,
    after: D3D12_RESOURCE_STATES,
) -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                // SAFETY: the barrier borrows the resource's pointer without a reference of
                // its own (it is never dropped); the caller holds the resource.
                pResource: unsafe { std::mem::transmute_copy(resource) },
                Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                StateBefore: before,
                StateAfter: after,
            }),
        },
    }
}

fn make_hudless_ring(device: &ID3D12Device, size: [u32; 2], format: DXGI_FORMAT) -> Option<HudlessRing> {
    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT,
        ..Default::default()
    };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(size[0]),
        Height: size[1],
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
        Flags: D3D12_RESOURCE_FLAG_NONE,
        ..Default::default()
    };
    let make_one = || -> Option<ID3D12Resource> {
        let mut tex: Option<ID3D12Resource> = None;
        // SAFETY: valid D3D12 device and committed texture description.
        unsafe {
            device
                .CreateCommittedResource(
                    &heap,
                    D3D12_HEAP_FLAG_NONE,
                    &desc,
                    D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
                    None,
                    &mut tex,
                )
                .ok()?;
        }
        tex
    };
    Some(HudlessRing {
        size,
        format,
        slots: [make_one()?, make_one()?, make_one()?],
    })
}

impl SwapChainState {
    /// Turns FSR FG off on AMD's replacement swapchain, flushing any pending async work.
    fn configure_off(&mut self) {
        if !self.enabled {
            return;
        }
        self.enabled = false;
        SWAPCHAIN_GENERATING_NOW.store(false, Relaxed);
        let (Some(api), Some(fg_ctx)) = (ffx::api(), self.fg_ctx.as_mut()) else {
            return;
        };
        let frame = self.frame_id;
        self.frame_id = self.frame_id.wrapping_add(1);
        let configure = Configure {
            header: Header::new(ffx::CONFIGURE_FRAMEGENERATION),
            swap_chain: self.swap_chain.as_raw(),
            present_callback: std::ptr::null(),
            present_callback_context: std::ptr::null_mut(),
            generation_callback: std::ptr::null(),
            generation_callback_context: std::ptr::null_mut(),
            enabled: false,
            allow_async: false,
            hudless: Resource::NONE,
            flags: 0,
            only_generated: false,
            rect: [0, 0, 0, 0],
            frame,
        };
        // SAFETY: live FG context and swapchain; disabling flushes the proxy's worker thread.
        let _ = unsafe { (api.configure)(fg_ctx.as_mut(), &configure.header) };
    }

    fn destroy_fg_context(&mut self) {
        self.configure_off();
        if let Some(mut fg_ctx) = self.fg_ctx.take() {
            if let Some(api) = ffx::api() {
                // SAFETY: FG was disabled and flushed above.
                let result = unsafe { (api.destroy)(fg_ctx.as_mut(), std::ptr::null()) };
                if result != OK {
                    tracing::warn!(result, "FSR frame generation (swapchain): context destroy returned error");
                }
            }
        }
        self.fg_key = None;
        self.fg_max_render = [0, 0];
    }
}

/// Creates AMD's FidelityFX replacement swapchain for `hwnd` in place of a plain DXGI swapchain.
/// Returns `None` if not wanted or if creation fails (caller falls back to plain DXGI).
pub(crate) fn swap_chain(
    factory: &IDXGIFactory2,
    queue: &ID3D12CommandQueue,
    hwnd: HWND,
    desc: &DXGI_SWAP_CHAIN_DESC1,
) -> Option<IDXGISwapChain3> {
    if !swapchain_wanted() {
        return None;
    }
    let api = ffx::api()?;
    let mut raw_sc: *mut c_void = std::ptr::null_mut();
    let mut create_sc = CreateSwapChainForHwndDX12 {
        header: Header::new(ffx::CREATE_FRAMEGENERATIONSWAPCHAIN_FOR_HWND_DX12),
        swapchain: &mut raw_sc,
        hwnd: hwnd.0,
        desc,
        fullscreen_desc: std::ptr::null(),
        dxgi_factory: factory.as_raw(),
        game_queue: queue.as_raw(),
    };
    let mut sc_ctx: ffx::Context = std::ptr::null_mut();
    // SAFETY: live DXGI factory, D3D12 command queue, HWND, and valid desc for the call.
    let result = unsafe { (api.create)(&mut sc_ctx, &mut create_sc.header, std::ptr::null()) };
    if result != OK || sc_ctx.is_null() || raw_sc.is_null() {
        tracing::warn!(
            result,
            "FSR frame generation: replacement swap chain could not be made; falling back to plain swap chain"
        );
        return None;
    }
    // SAFETY: `ffxCreateContext` returns an `IDXGISwapChain4` with one reference for the caller.
    let sc4 = unsafe { IDXGISwapChain4::from_raw(raw_sc) };
    let sc3: IDXGISwapChain3 = match sc4.cast() {
        Ok(sc3) => sc3,
        Err(error) => {
            tracing::warn!(%error, "FSR frame generation: replacement swap chain did not cast to IDXGISwapChain3");
            // SAFETY: destroy the FidelityFX swapchain context before returning.
            unsafe { (api.destroy)(&mut sc_ctx, std::ptr::null()) };
            return None;
        }
    };
    let allow_async = allow_async_workload();
    tracing::info!(
        async_compute = allow_async,
        buffers = desc.BufferCount,
        "FSR frame generation: FidelityFX replacement swap chain active (driver-assisted pacing; LARP_FSR_SWAPCHAIN=0 disables)"
    );
    *lock_state() = Some(SwapChainState {
        _swapchain_ctx: sc_ctx,
        swap_chain: sc4,
        fg_ctx: None,
        fg_key: None,
        fg_max_render: [0, 0],
        provider: None,
        hudless: None,
        enabled: false,
        frame_id: 0,
        last_present: None,
        failures: 0,
        refused: None,
    });
    SWAPCHAIN_GENERATING_NOW.store(false, Relaxed);
    SWAPCHAIN_ACTIVE.store(true, Release);
    Some(sc3)
}

/// Called right before `ResizeBuffers`: disables FSR FG and releases internal resources
/// so AMD's replacement swapchain holds no stale backbuffers during resize.
pub(crate) fn before_resize() {
    if !swapchain_active() {
        return;
    }
    let mut guard = lock_state();
    if let Some(state) = guard.as_mut() {
        state.destroy_fg_context();
        state.hudless = None;
        state.last_present = None;
    }
}

/// Prepares the current frame for AMD's FidelityFX replacement swapchain on `list`.
/// `hudless_src` must be in `D3D12_RESOURCE_STATE_COPY_SOURCE` (immediately after copying to the backbuffer).
/// Returns resources that must be held alive on `list` until it finishes on the GPU.
#[must_use]
pub(crate) fn prepare_frame(
    device: &ID3D12Device,
    list: &ID3D12GraphicsCommandList,
    hudless_src: &ID3D12Resource,
    size: [u32; 2],
    format: DXGI_FORMAT,
    plain: bool,
) -> Option<Box<dyn std::any::Any + Send>> {
    if ffx::device_removed() || unsafe { device.GetDeviceRemovedReason() }.is_err() {
        SWAPCHAIN_GENERATING_NOW.store(false, Relaxed);
        return None;
    }
    let mut guard = lock_state();
    let state = guard.as_mut()?;

    let now = Instant::now();
    let frame_ms = state
        .last_present
        .replace(now)
        .map_or(16.667, |last| now.duration_since(last).clamp(Duration::from_millis(1), Duration::from_millis(250)).as_secs_f32() * 1000.0);

    if plain || !crate::dlssfg::fsr_wanted() {
        state.configure_off();
        return None;
    }
    let Some(inputs) = crate::dlssfg::take_for_fsrfg() else {
        state.configure_off();
        return None;
    };
    let Some([right, up, forward, position]) = inputs.axes else {
        state.configure_off();
        return None;
    };

    let allow_async = allow_async_workload();
    let mut ctx_flags = flags(
        inputs.depth_inverted,
        inputs.depth_infinite,
        inputs.vectors_jittered,
        inputs.vectors_at_output,
        format,
    );
    if allow_async {
        ctx_flags |= ENABLE_ASYNC_WORKLOAD;
    }
    let key = SwapChainFgKey {
        size,
        format: format.0,
        flags: ctx_flags,
    };
    if state.refused == Some(key) {
        state.configure_off();
        return None;
    }

    let api = ffx::api()?;
    let exceeds_max = inputs.render[0] > state.fg_max_render[0] || inputs.render[1] > state.fg_max_render[1];
    if state.fg_key != Some(key) || state.fg_ctx.is_none() || exceeds_max {
        let max_render = [size[0].max(inputs.render[0]), size[1].max(inputs.render[1])];
        if let Some(why) = unfit_context(size, max_render, ffx::surface_format(format)) {
            tracing::warn!(why, "FSR frame generation (swapchain): unfit context parameters");
            state.refused = Some(key);
            state.configure_off();
            return None;
        }
        state.destroy_fg_context();
        let Some(mut backend) = ffx::backend() else {
            return None;
        };
        let mut version = CreateVersion {
            header: Header {
                kind: ffx::CREATE_FRAMEGENERATION_VERSION,
                next: &mut backend.header,
            },
            version: HEADERS_VERSION,
        };
        let mut create_desc = CreateDesc {
            header: Header {
                kind: ffx::CREATE_FRAMEGENERATION,
                next: &mut version.header,
            },
            flags: ctx_flags,
            display: size,
            max_render,
            format: ffx::surface_format(format),
        };
        let mut handle: ffx::Context = std::ptr::null_mut();
        // SAFETY: valid chain of creation descriptors alive for the call.
        let result = unsafe { (api.create)(&mut handle, &mut create_desc.header, std::ptr::null()) };
        if result != OK || handle.is_null() {
            tracing::warn!(
                result,
                picture = format_args!("{}x{} format {}", size[0], size[1], format.0),
                max_render = format_args!("{}x{}", max_render[0], max_render[1]),
                flags = format_args!("{ctx_flags:#x}"),
                "FSR frame generation (swapchain): context could not be made"
            );
            state.refused = Some(key);
            return None;
        }
        let provider = ffx::provider(&mut handle).unwrap_or_else(|| "?".to_owned());
        let mut usage = MemoryUsage::default();
        let mut query = MemoryQuery {
            header: Header::new(ffx::QUERY_FRAMEGENERATION_GPU_MEMORY_USAGE),
            usage: &mut usage,
        };
        // SAFETY: live FG context.
        let memory_mb = if unsafe { (api.query)(&mut handle, &mut query.header) } == OK {
            usage.total >> 20
        } else {
            0
        };
        tracing::info!(
            picture = format_args!("{}x{} format {}", size[0], size[1], format.0),
            max_render = format_args!("{}x{}", max_render[0], max_render[1]),
            flags = format_args!("{ctx_flags:#x}"),
            version = %provider,
            async_compute = allow_async,
            card_memory_mb = memory_mb,
            "FSR frame generation (swapchain): context made"
        );
        state.fg_ctx = Some(Box::new(handle));
        state.fg_key = Some(key);
        state.fg_max_render = max_render;
        state.provider = Some(provider);
        state.failures = 0;
    }

    if state.hudless.as_ref().is_none_or(|r| r.size != size || r.format != format) {
        state.hudless = make_hudless_ring(device, size, format);
    }
    let Some(ring) = state.hudless.as_ref() else {
        state.configure_off();
        return None;
    };

    let frame = state.frame_id;
    state.frame_id = state.frame_id.wrapping_add(1);
    let hudless_slot = ring.slots[(frame as usize) % ring.slots.len()].clone();

    // Copy the HUD-less scene picture into our owned ring slot so async compute can safely
    // read it after Present() while the title starts writing the next frame's render target.
    // SAFETY: `list` is open; `hudless_src` is in COPY_SOURCE; `hudless_slot` rests in NON_PIXEL_SHADER_RESOURCE.
    unsafe {
        list.ResourceBarrier(&[transition_barrier(
            &hudless_slot,
            D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
            D3D12_RESOURCE_STATE_COPY_DEST,
        )]);
        list.CopyResource(&hudless_slot, hudless_src);
        list.ResourceBarrier(&[transition_barrier(
            &hudless_slot,
            D3D12_RESOURCE_STATE_COPY_DEST,
            D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
        )]);
    }

    let reset = inputs.reset || !state.enabled;
    let rect = [0, 0, size[0] as i32, size[1] as i32];
    let fg_ctx_ptr = state.fg_ctx.as_mut().unwrap().as_mut() as *mut ffx::Context;
    let configure = Configure {
        header: Header::new(ffx::CONFIGURE_FRAMEGENERATION),
        swap_chain: state.swap_chain.as_raw(),
        present_callback: std::ptr::null(),
        present_callback_context: std::ptr::null_mut(),
        generation_callback: generate_callback as *const c_void,
        generation_callback_context: fg_ctx_ptr.cast::<c_void>(),
        enabled: true,
        allow_async,
        hudless: ffx::resource(&hudless_slot, ffx::STATE_COMPUTE_READ),
        flags: 0,
        only_generated: false,
        rect,
        frame,
    };
    // From here the runtime may hold our callback and the context it points to, also when a call
    // below fails: `configure_off` must then turn it off before the context can be destroyed.
    state.enabled = true;
    // SAFETY: live pinned FG context, live replacement swapchain, valid hudless resource.
    let cfg_result = unsafe { (api.configure)(fg_ctx_ptr, &configure.header) };
    if cfg_result != OK {
        state.failures += 1;
        if state.failures <= 5 {
            tracing::warn!(result = cfg_result, "FSR frame generation (swapchain): configure failed");
        }
        state.configure_off();
        return Some(Box::new((inputs.depth, inputs.vectors, hudless_slot)));
    }

    let prepare = Prepare {
        header: Header::new(ffx::DISPATCH_FRAMEGENERATION_PREPARE_V2),
        frame,
        flags: 0,
        list: list.as_raw(),
        render: inputs.render,
        jitter: inputs.jitter,
        vectors_scale: inputs.vectors_scale.map(|v| if v == 0.0 { 1.0 } else { v }),
        frame_ms,
        reset,
        near: inputs.planes[0],
        far: inputs.planes[1],
        fov: inputs.fov,
        meters: 0.0,
        depth: ffx::resource(&inputs.depth, ffx::STATE_COMPUTE_READ),
        vectors: ffx::resource(&inputs.vectors, ffx::STATE_COMPUTE_READ),
        position,
        up,
        right,
        forward,
    };
    // SAFETY: live FG context, open command list, depth & motion vectors in NON_PIXEL_SHADER_RESOURCE.
    let prep_result = unsafe { (api.dispatch)(fg_ctx_ptr, &prepare.header) };
    if prep_result != OK {
        state.failures += 1;
        if state.failures <= 5 {
            tracing::warn!(result = prep_result, "FSR frame generation (swapchain): prepare dispatch failed");
        }
        state.configure_off();
        return Some(Box::new((inputs.depth, inputs.vectors, hudless_slot)));
    }

    state.failures = 0;
    SWAPCHAIN_GENERATING_NOW.store(true, Relaxed);
    Some(Box::new((inputs.depth, inputs.vectors, hudless_slot)))
}

#[cfg(test)]
mod tests {
    use super::{unfit_context, unfit_frame};

    #[test]
    fn a_context_is_asked_only_for_sizes_and_a_format_it_can_take() {
        // The run that crashed: 2560x1440 pictures (R8G8B8A8_UNORM, 10 to
        // the runtime) from FSR Quality's 1712x960.
        assert_eq!(unfit_context([2560, 1440], [1712, 960], 10), None);
        assert_eq!(unfit_context([2560, 1440], [2560, 1440], 10), None);
        assert!(unfit_context([0, 1440], [1712, 960], 10).is_some());
        assert!(unfit_context([2560, 1440], [1712, 0], 10).is_some());
        assert!(unfit_context([1712, 960], [2560, 1440], 10).is_some());
        assert!(unfit_context([2560, 1440], [1712, 960], 0).is_some());
    }

    #[test]
    fn a_frame_is_given_only_as_the_context_was_made() {
        let (size, render) = ([2560, 1440], [1712, 960]);
        // Inputs in textures of the render size or larger (the part the
        // frame uses at their top left), motion vectors at either size.
        assert_eq!(unfit_frame(size, render, size, render, render, render, size, size), None);
        assert_eq!(unfit_frame(size, render, size, render, size, size, size, size), None);
        assert_eq!(unfit_frame(size, render, size, [1280, 720], render, render, size, size), None);
        // Pictures of another size than the context's, or ours not of it.
        assert!(unfit_frame(size, render, [3840, 2160], render, render, render, size, size).is_some());
        assert!(unfit_frame(size, render, size, render, render, render, [3840, 2160], size).is_some());
        assert!(unfit_frame(size, render, size, render, render, render, size, render).is_some());
        // Inputs past the most the context was made for, or of nothing.
        assert!(unfit_frame(size, render, size, [1968, 1104], size, size, size, size).is_some());
        assert!(unfit_frame(size, render, size, [0, 960], render, render, size, size).is_some());
        // A depth or motion vector texture smaller than the part used.
        assert!(unfit_frame(size, render, size, render, [1280, 720], render, size, size).is_some());
        assert!(unfit_frame(size, render, size, render, render, [1712, 720], size, size).is_some());
    }
}

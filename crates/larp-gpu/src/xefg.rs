//! Intel XeSS frame generation (`LARP_XESS_FG=<2..4>`, the multiplier: 2x to 4x, within what the card offers) from
//! Intel's `libxess_fg.dll` and `libxell.dll` in `LARP_XESS_PATH`. Unlike [`crate::dlssfg`], whose own pacer shows
//! the frames it generates, XeSS FG is a swap chain: Intel's proxy is made in place of ours ([`swap_chain`]) and
//! generates and paces the frames itself at each present. It needs Intel's latency library (XeLL) beside it, whose
//! markers carry each frame's present id.
//!
//! Each frame's inputs are the ones the upscaler's dispatch gives frame generation ([`crate::dlssfg::dispatched`]:
//! our copies of its depth and motion vectors, its jitter and motion-vector scale, the camera), tagged on the list
//! that copies the frame into the back buffer ([`tag`]), with the picture before the title's interface planes as the
//! HUD-less picture: the interface is kept out of the generated frames. Works with any upscaler of the layer's (FSR,
//! XeSS, DLSS), not with the title's own (no dispatch of ours gives the inputs).
//!
//! Ported from MrEikka/jaxe (GPL-3.0, as larp), `crates/jaxe-gpu/src/xefg.rs`. While its swap chain presents,
//! FSR/DLSS frame generation ([`crate::dlssfg`]) and AMD's swap chain ([`crate::fsrfg`]) stay off: one generator.

use std::ffi::{CStr, c_char, c_void};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::{Acquire, Relaxed, Release}};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D12::{D3D12_RESOURCE_STATES, ID3D12CommandQueue, ID3D12Device, ID3D12GraphicsCommandList, ID3D12Resource};
use windows::Win32::Graphics::Dxgi::{DXGI_SWAP_CHAIN_DESC1, IDXGIFactory2, IDXGISwapChain3, IDXGISwapChain4};
use windows::core::{GUID, Interface};

type Handle = *mut c_void;
type LogFn = unsafe extern "C" fn(*const c_char, u32, *mut c_void);

const SUCCESS: i32 = 0;
// xefg_swapchain.h, xefg_swapchain_d3d12.h, xell.h (XeSS SDK 3.0).
const INIT_INVERTED_DEPTH: u32 = 1 << 0;
const INIT_HIGH_RES_MV: u32 = 1 << 2;
const INIT_JITTERED_MV: u32 = 1 << 4;
const RES_HUDLESS_COLOR: u32 = 0;
const RES_DEPTH: u32 = 1;
const RES_MOTION_VECTOR: u32 = 2;
const RV_ONLY_NOW: u32 = 1;
const UI_MODE_BACKBUFFER_HUDLESS: u32 = 4;
const LOG_WARNING: u32 = 2;
const XELL_SIMULATION_START: u32 = 0;
const XELL_SIMULATION_END: u32 = 1;
const XELL_RENDERSUBMIT_START: u32 = 2;
const XELL_RENDERSUBMIT_END: u32 = 3;
const XELL_PRESENT_START: u32 = 4;
const XELL_PRESENT_END: u32 = 5;

#[repr(C)]
struct InitParams {
    application_swap_chain: *mut c_void,
    init_flags: u32,
    max_interpolated_frames: u32,
    creation_node_mask: u32,
    visible_node_mask: u32,
    temp_buffer_heap: *mut c_void,
    buffer_heap_offset: u64,
    temp_texture_heap: *mut c_void,
    texture_heap_offset: u64,
    pipeline_library: *mut c_void,
    ui_mode: u32,
}

#[repr(C)]
struct ResourceData {
    kind: u32,
    validity: u32,
    base: [u32; 2],
    size: [u32; 2],
    resource: *mut c_void,
    incoming_state: i32,
}

#[repr(C)]
struct FrameConstants {
    view: [f32; 16],
    projection: [f32; 16],
    jitter: [f32; 2],
    motion_scale: [f32; 2],
    reset_history: u32,
    frame_render_time: f32,
}

#[repr(C)]
#[derive(Default)]
struct PresentStatus {
    frames_presented: u32,
    frame_gen_result: i32,
    is_frame_gen_enabled: u32,
}

#[repr(C)]
#[derive(Default)]
struct Properties {
    required_descriptor_count: u32,
    temp_buffer_heap_size: u64,
    temp_texture_heap_size: u64,
    constant_buffer_size: u64,
    max_supported_interpolations: u32,
}

#[repr(C)]
#[derive(Default)]
struct Version {
    major: u16,
    minor: u16,
    patch: u16,
    reserved: u16,
}

#[repr(C)]
struct SleepParams {
    minimum_interval_us: u32,
    bits: u32,
}

const _: () = {
    assert!(size_of::<InitParams>() == 72);
    assert!(size_of::<ResourceData>() == 40);
    assert!(size_of::<FrameConstants>() == 152);
    assert!(size_of::<Properties>() == 40);
};

struct Api {
    create: unsafe extern "C" fn(*mut c_void, *mut Handle) -> i32,
    set_logging: unsafe extern "C" fn(Handle, u32, LogFn, *mut c_void) -> i32,
    set_latency: unsafe extern "C" fn(Handle, Handle) -> i32,
    init_from_desc: unsafe extern "C" fn(Handle, HWND, *const DXGI_SWAP_CHAIN_DESC1, *const c_void, *mut c_void, *mut c_void, *const InitParams) -> i32,
    swap_chain_ptr: unsafe extern "C" fn(Handle, *const GUID, *mut *mut c_void) -> i32,
    properties: unsafe extern "C" fn(Handle, *mut Properties) -> i32,
    set_interpolated: unsafe extern "C" fn(Handle, u32) -> i32,
    set_enabled: unsafe extern "C" fn(Handle, u32) -> i32,
    tag_resource: unsafe extern "C" fn(Handle, *mut c_void, u32, *const ResourceData) -> i32,
    tag_constants: unsafe extern "C" fn(Handle, u32, *const FrameConstants) -> i32,
    set_present_id: unsafe extern "C" fn(Handle, u32) -> i32,
    last_status: unsafe extern "C" fn(Handle, *mut PresentStatus) -> i32,
    xell_create: unsafe extern "C" fn(*mut c_void, *mut Handle) -> i32,
    xell_sleep_mode: unsafe extern "C" fn(Handle, *const SleepParams) -> i32,
    xell_sleep: unsafe extern "C" fn(Handle, u32) -> i32,
    xell_marker: unsafe extern "C" fn(Handle, u32, u32) -> i32,
}

static API: OnceLock<Result<Api, String>> = OnceLock::new();
static VERSION: OnceLock<String> = OnceLock::new();

/// The multiplier asked for (`LARP_XESS_FG` or `settings.ini` `frame_generator = xess`:
/// 2 to 6; anything else: off).
fn asked() -> u32 {
    static ASKED: OnceLock<u32> = OnceLock::new();
    *ASKED.get_or_init(|| match std::env::var("LARP_XESS_FG") {
        Ok(v) if !v.trim().is_empty() => v
            .trim()
            .trim_end_matches(['x', 'X'])
            .parse()
            .ok()
            .filter(|n| (2..=6).contains(n))
            .unwrap_or(0),
        _ => crate::dlssfg::asked_xess_multiplier(),
    })
}

/// XeSS frame generation is asked for in this run (the upscaler dispatch then gathers its inputs).
pub(crate) fn on() -> bool {
    asked() > 0
}

/// Intel's swap chain presents in this run (made at the swap chain's creation). Read without [`RUNNING`]'s lock: the
/// presenting thread holds it through XeLL's wait ([`sleep`]), and other threads ask this each frame.
pub(crate) fn presents() -> bool {
    PRESENTS.load(Acquire)
}

/// Universal MFG-Unlocker's XeMFG standalone host owns the swap chain in this run
/// (unlocking 2x-6x XeSS Multi-Frame Generation with live F10/Backspace sync on AMD and NVIDIA GPUs).
pub fn mfg_standalone() -> bool {
    MFG_STANDALONE.load(Acquire)
}

/// Whether this run should hand XeSS Frame Generation (2x-6x) to Universal
/// MFG-Unlocker's XeMFG standalone host. Intel GPUs (0x8086) use Intel's native
/// Arc provider; non-Intel GPUs (AMD/NVIDIA) use MFG-Unlocker whenever
/// `LARP_MFG_UNLOCKER` is provided so 2x-6x and live switching work seamlessly.
pub(crate) fn wants_mfg_unlocker(vendor: u32) -> bool {
    wants_mfg_unlocker_for(vendor, asked(), std::env::var_os("LARP_MFG_UNLOCKER").is_some_and(|p| !p.is_empty()))
}

fn wants_mfg_unlocker_for(vendor: u32, multiplier: u32, has_mfg_env: bool) -> bool {
    vendor != 0x8086 && (2..=6).contains(&multiplier) && has_mfg_env
}

static PRESENTS: AtomicBool = AtomicBool::new(false);
static MFG_STANDALONE: AtomicBool = AtomicBool::new(false);
/// Current configured multiplier (`0` = off, `2..=6` = fixed multiplier) while
/// [`mfg_standalone`] is active, kept in sync between F10 and MFG-Unlocker.
static LIVE_MULTIPLIER: AtomicU32 = AtomicU32::new(0);

/// The frames shown to each of the title's while XeSS FG generates now (0: not generating).
static SHOWN_EACH: AtomicU32 = AtomicU32::new(0);
/// If the user asked for a higher multiplier than Intel's SDK allows on this GPU
/// (e.g. 3x-6x on NVIDIA/AMD without MFG-Unlocker, where Intel caps `libxess_fg` to 2x),
/// stores the capped multiplier (`> 0`) so the overlay and logs can explain why.
static CAPPED_TO: AtomicU32 = AtomicU32::new(0);
static GENERATED: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MfgLiveStatus {
    standalone: bool,
    generating: bool,
    active_frames: u32,
    saved_frames: u32,
    dynamic: bool,
}

fn json_bool_field(text: &str, key: &str) -> Option<bool> {
    let needle = format!("\"{key}\":");
    let rest = text[text.find(&needle)? + needle.len()..].trim_start();
    if rest.starts_with("true") {
        Some(true)
    } else if rest.starts_with("false") {
        Some(false)
    } else {
        json_uint_field(text, key).map(|n| n != 0)
    }
}

fn json_uint_field(text: &str, key: &str) -> Option<u32> {
    let needle = format!("\"{key}\":");
    let rest = text[text.find(&needle)? + needle.len()..].trim_start();
    let digits_len = rest.bytes().take_while(u8::is_ascii_digit).count();
    (digits_len > 0).then(|| rest[..digits_len].parse().ok()).flatten()
}

fn parse_mfg_status_json(text: &str) -> Option<MfgLiveStatus> {
    let standalone = json_bool_field(text, "xemfgStandalone")?;
    let generating = json_bool_field(text, "xemfgGenerating").unwrap_or(false);
    let saved_frames = json_uint_field(text, "xemfgSavedFrames").unwrap_or(2).clamp(2, 6);
    let active_frames = json_uint_field(text, "xemfgFrames").unwrap_or(0);
    let dynamic = json_bool_field(text, "xemfgDynamic").unwrap_or(false);
    Some(MfgLiveStatus {
        standalone,
        generating,
        active_frames,
        saved_frames,
        dynamic,
    })
}

fn mfg_path_hash(wide: &[u16]) -> u64 {
    let mut hash: u64 = 14695981039346656037;
    for &unit in wide {
        let mut ch = if unit == b'/' as u16 { b'\\' as u16 } else { unit };
        if ch >= b'A' as u16 && ch <= b'Z' as u16 {
            ch += (b'a' - b'A') as u16;
        }
        hash ^= u64::from(ch);
        hash = hash.wrapping_mul(1099511628211);
    }
    hash
}

/// Reads MFG-Unlocker's in-process shared-memory status snapshot
/// (`Local\RTXMFG-Status-<pid>-<birth>-<pathHash>`, zero disk I/O), updating
/// [`LIVE_MULTIPLIER`] when the user changes settings in MFG-Unlocker's
/// Backspace menu.
fn read_mfg_live_status() -> Option<MfgLiveStatus> {
    use windows_sys::Win32::Foundation::{FILETIME, WAIT_ABANDONED, WAIT_OBJECT_0};
    use windows_sys::Win32::System::LibraryLoader::GetModuleFileNameW;
    use windows_sys::Win32::System::Memory::{FILE_MAP_READ, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, OpenFileMappingW};
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetCurrentProcessId, GetProcessTimes, OpenMutexW, ReleaseMutex,
        WaitForSingleObject,
    };
    const SYNCHRONIZE: u32 = 0x0010_0000;

    struct Identity {
        pid: u32,
        birth: u64,
        mapping_name: Vec<u16>,
        lock_name: Vec<u16>,
    }
    struct Mapping {
        view: *const u8,
        lock: *mut c_void,
    }
    // SAFETY: process-lifetime read-only shared memory view and Win32 mutex handle.
    unsafe impl Send for Mapping {}

    static ID: OnceLock<Option<Identity>> = OnceLock::new();
    static MAPPING: Mutex<Option<Mapping>> = Mutex::new(None);
    static LAST: Mutex<Option<MfgLiveStatus>> = Mutex::new(None);

    let id = ID
        .get_or_init(|| unsafe {
            let pid = GetCurrentProcessId();
            let (mut created, mut exited, mut kernel, mut user) =
                (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
            if GetProcessTimes(GetCurrentProcess(), &mut created, &mut exited, &mut kernel, &mut user) == 0 {
                return None;
            }
            let birth = (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);
            if birth == 0 {
                return None;
            }
            let mut exe_buf = vec![0u16; 32768];
            let len = GetModuleFileNameW(null_mut(), exe_buf.as_mut_ptr(), exe_buf.len() as u32) as usize;
            if len == 0 || len >= exe_buf.len() {
                return None;
            }
            exe_buf.truncate(len);
            let sep = exe_buf.iter().rposition(|&c| c == b'\\' as u16 || c == b'/' as u16)?;
            let mut primary = exe_buf[..sep].to_vec();
            primary.push(b'\\' as u16);
            primary.extend("RTXMFG-Universal.status.json".encode_utf16());
            let hash = mfg_path_hash(&primary);
            let name = format!("Local\\RTXMFG-Status-{pid}-{birth:016X}-{hash:016X}");
            let lock = format!("{name}-Lock");
            Some(Identity {
                pid,
                birth,
                mapping_name: name.encode_utf16().chain([0]).collect(),
                lock_name: lock.encode_utf16().chain([0]).collect(),
            })
        })
        .as_ref()?;

    let mut guard = MAPPING.lock().unwrap_or_else(|e| e.into_inner());
    if guard.is_none() {
        // SAFETY: null-terminated wide names; handles kept for process lifetime if opened.
        unsafe {
            let lock = OpenMutexW(SYNCHRONIZE, 0, id.lock_name.as_ptr());
            if lock.is_null() {
                return *LAST.lock().unwrap_or_else(|e| e.into_inner());
            }
            let mapping = OpenFileMappingW(FILE_MAP_READ, 0, id.mapping_name.as_ptr());
            if mapping.is_null() {
                windows_sys::Win32::Foundation::CloseHandle(lock);
                return *LAST.lock().unwrap_or_else(|e| e.into_inner());
            }
            let MEMORY_MAPPED_VIEW_ADDRESS { Value: view } =
                MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, 20 + 1024 * 1024);
            if view.is_null() {
                windows_sys::Win32::Foundation::CloseHandle(mapping);
                windows_sys::Win32::Foundation::CloseHandle(lock);
                return *LAST.lock().unwrap_or_else(|e| e.into_inner());
            }
            *guard = Some(Mapping { view: view.cast(), lock });
        }
    }
    let mapping = guard.as_ref()?;
    // SAFETY: synchronized by MFG-Unlocker's named mutex with 0ms non-blocking wait.
    let parsed = unsafe {
        let wait = WaitForSingleObject(mapping.lock, 0);
        if wait != WAIT_OBJECT_0 && wait != WAIT_ABANDONED {
            return *LAST.lock().unwrap_or_else(|e| e.into_inner());
        }
        let magic = mapping.view.cast::<u32>().read_unaligned();
        let snap_pid = mapping.view.add(4).cast::<u32>().read_unaligned();
        let snap_birth = mapping.view.add(8).cast::<u64>().read_unaligned();
        let bytes = mapping.view.add(16).cast::<u32>().read_unaligned() as usize;
        let out = if magic == 0x5354_464d
            && snap_pid == id.pid
            && snap_birth == id.birth
            && (1..=1024 * 1024).contains(&bytes)
        {
            let slice = std::slice::from_raw_parts(mapping.view.add(20), bytes);
            std::str::from_utf8(slice).ok().and_then(parse_mfg_status_json)
        } else {
            None
        };
        ReleaseMutex(mapping.lock);
        out
    };
    if let Some(status) = parsed {
        LIVE_MULTIPLIER.store(if status.standalone { status.saved_frames } else { 0 }, Relaxed);
        *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some(status);
        return Some(status);
    }
    *LAST.lock().unwrap_or_else(|e| e.into_inner())
}

/// Configured XeMFG multiplier (`Some(0)` when off, `Some(2..=6)` when enabled)
/// read from `RTXMFG-Universal.json` or live status so opening F10 reflects
/// changes made in MFG-Unlocker's Backspace menu.
pub fn mfg_configured_multiplier() -> Option<u32> {
    if !mfg_standalone() {
        return None;
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(exe_dir) = exe.parent()
        && let Ok(text) = std::fs::read_to_string(exe_dir.join("RTXMFG-Universal.json"))
        && let Some(on) = json_bool_field(&text, "xemfgStandalone")
    {
        let mult = if !on {
            0
        } else {
            json_uint_field(&text, "xemfgFrames")
                .or_else(|| json_uint_field(&text, "multiplier"))
                .unwrap_or(2)
                .clamp(2, 6)
        };
        LIVE_MULTIPLIER.store(mult, Relaxed);
        return Some(mult);
    }
    read_mfg_live_status().map(|s| if s.standalone { s.saved_frames } else { 0 })
}

/// Applies an in-game F10 `frame_generation` choice (`0` = off, `2..=6` = 2x..6x)
/// live to `RTXMFG-Universal.json`, which MFG-Unlocker's control watcher picks
/// up within ~100 ms.
pub(crate) fn set_mfg_live_multiplier(mult: u32) {
    if !mfg_standalone() {
        return;
    }
    let normalized = if mult < 2 { 0 } else { mult.clamp(2, 6) };
    LIVE_MULTIPLIER.store(normalized, Relaxed);
    if let Ok(exe) = std::env::current_exe()
        && let Some(exe_dir) = exe.parent()
    {
        let json_path = exe_dir.join("RTXMFG-Universal.json");
        let existing = std::fs::read_to_string(&json_path).unwrap_or_default();
        let updated = if normalized == 0 {
            update_mfg_control_json(&existing, false, 2)
        } else {
            update_mfg_control_json(&existing, true, normalized)
        };
        if updated != existing {
            let _ = std::fs::write(&json_path, updated);
        }
    }
}

/// Human-readable status line for the F10 settings menu while [`mfg_standalone`] is active.
pub(crate) fn mfg_status_line() -> String {
    if let Some(live) = read_mfg_live_status() {
        if !live.standalone {
            return "Intel XeSS via Universal MFG-Unlocker is paused (Off; choose 2x-6x here or press Backspace).".to_owned();
        }
        if live.generating && live.active_frames > 1 {
            let mode = if live.dynamic {
                format!("Dynamic ({}x now, up to {}x)", live.active_frames, live.saved_frames)
            } else {
                format!("{}x", live.active_frames)
            };
            return format!(
                "Intel XeSS {mode} generates via Universal MFG-Unlocker (F10 and Backspace stay synced, up to 6x)."
            );
        }
        return format!(
            "Intel XeSS {}x armed via Universal MFG-Unlocker, waiting for 3D upscaler frames (F10 and Backspace stay synced).",
            live.saved_frames
        );
    }
    let mult = LIVE_MULTIPLIER.load(Relaxed);
    if mult < 2 {
        "Intel XeSS via Universal MFG-Unlocker is paused (Off; choose 2x-6x here or press Backspace).".to_owned()
    } else {
        format!(
            "Intel XeSS {mult}x via Universal MFG-Unlocker (F10 and Backspace stay synced, up to 6x)."
        )
    }
}

/// For the overlay: XeSS FG's version and the live multiplier while it generates.
pub(crate) fn status() -> Option<(String, u32)> {
    if mfg_standalone() {
        if let Some(live) = read_mfg_live_status() {
            return (live.standalone && live.generating && live.active_frames > 1).then(|| {
                let label = if live.dynamic { "MFG-Unlocker Dynamic" } else { "MFG-Unlocker" };
                (label.to_owned(), live.active_frames)
            });
        }
        let mult = LIVE_MULTIPLIER.load(Relaxed);
        return (mult > 1).then(|| ("MFG-Unlocker".to_owned(), mult));
    }
    let each = SHOWN_EACH.load(Relaxed);
    (each > 1).then(|| (VERSION.get().cloned().unwrap_or_default(), each))
}

/// If XeSS FG was clamped below the requested multiplier (Intel caps non-Intel
/// GPUs at 2x), returns `(requested, active)`.
pub(crate) fn capped() -> Option<(u32, u32)> {
    let cap = CAPPED_TO.load(Relaxed);
    (cap > 0 && asked() > cap).then(|| (asked(), cap))
}

fn resolve_xess_dir() -> Result<std::path::PathBuf, String> {
    if let Ok(p) = std::env::var("LARP_XESS_PATH") {
        let trimmed = p.trim();
        if !trimmed.is_empty() {
            return Ok(std::path::PathBuf::from(trimmed));
        }
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(parent) = exe.parent()
    {
        for candidate in [parent.join("xess"), parent.to_path_buf()] {
            if candidate.join("libxess_fg.dll").is_file() && candidate.join("libxell.dll").is_file() {
                return Ok(candidate);
            }
        }
    }
    Err("LARP_XESS_PATH unset (and libxess_fg.dll/libxell.dll not found beside exe or in xess\\)".to_owned())
}

/// Copies `libxess_fg.dll` and `libxell.dll` from `xess_dir` into
/// `<mfg_dir>\RTXMFG-XeSS\` if missing or different in size, so Universal
/// MFG-Unlocker's XeMFG standalone D3D12 host finds the verified XeSS 3.0.2
/// pair automatically.
fn stage_mfg_xess_runtime(xess_dir: &std::path::Path, mfg_dll: &std::path::Path) -> Result<std::path::PathBuf, String> {
    let mfg_dir = mfg_dll
        .parent()
        .ok_or_else(|| format!("invalid MFG-Unlocker path: {}", mfg_dll.display()))?;
    let target_dir = mfg_dir.join("RTXMFG-XeSS");
    std::fs::create_dir_all(&target_dir)
        .map_err(|e| format!("could not create {}: {e}", target_dir.display()))?;
    for name in ["libxess_fg.dll", "libxell.dll"] {
        let src = xess_dir.join(name);
        if !src.is_file() {
            return Err(format!("missing {} in {}", name, xess_dir.display()));
        }
        let dst = target_dir.join(name);
        let needs_copy = match (std::fs::metadata(&src), std::fs::metadata(&dst)) {
            (Ok(s), Ok(d)) => s.len() != d.len(),
            _ => true,
        };
        if needs_copy {
            std::fs::copy(&src, &dst)
                .map_err(|e| format!("could not copy {} to {}: {e}", src.display(), dst.display()))?;
        }
    }
    Ok(target_dir)
}

/// Updates an `RTXMFG-Universal.json` control file so MFG-Unlocker's XeMFG
/// standalone host is enabled (with `frames`) or disabled, while preserving
/// unrelated user settings.
fn update_mfg_control_json(text: &str, enabled: bool, frames: u32) -> String {
    let flag = u32::from(enabled);
    let clamped = frames.clamp(2, 6);
    let trimmed = text.trim();
    if trimmed.is_empty() || !trimmed.starts_with('{') || !trimmed.ends_with('}') {
        return format!(
            "{{\"followGame\":false,\"multiplier\":{clamped},\"mode\":\"fixed\",\"xemfgStandalone\":{flag},\"xemfgFrames\":{clamped}}}\r\n"
        );
    }
    let mut out = trimmed.to_owned();
    let set_uint = |json: &mut String, key: &str, val: u32| {
        let needle = format!("\"{key}\"");
        if let Some(pos) = json.find(&needle) {
            let after_key = pos + needle.len();
            if let Some(colon_rel) = json[after_key..].find(':') {
                let mut val_start = after_key + colon_rel + 1;
                let bytes = json.as_bytes();
                while val_start < bytes.len() && bytes[val_start].is_ascii_whitespace() {
                    val_start += 1;
                }
                let mut val_end = val_start;
                while val_end < bytes.len()
                    && !matches!(bytes[val_end], b',' | b'}' | b'\r' | b'\n')
                {
                    val_end += 1;
                }
                while val_end > val_start && bytes[val_end - 1].is_ascii_whitespace() {
                    val_end -= 1;
                }
                json.replace_range(val_start..val_end, &val.to_string());
                return;
            }
        }
        if let Some(close) = json.rfind('}') {
            let prefix = json[..close].trim_end();
            let sep = if prefix.ends_with('{') || prefix.ends_with(',') { "" } else { "," };
            json.insert_str(close, &format!("{sep}\"{key}\":{val}"));
        }
    };
    // `TryParseControl` in MFG-Unlocker requires `multiplier` to exist.
    if enabled || !out.contains("\"multiplier\"") {
        set_uint(&mut out, "multiplier", clamped);
    }
    set_uint(&mut out, "xemfgStandalone", flag);
    if enabled {
        set_uint(&mut out, "xemfgFrames", clamped);
        if out.contains("\"xemfgDynamic\"") {
            set_uint(&mut out, "xemfgDynamic", 0);
        }
    }
    out.push_str("\r\n");
    out
}

/// Disables `xemfgStandalone` in an existing `RTXMFG-Universal.json` beside the
/// executable when launching with MFG-Unlocker for a non-XeSS-MFG path (such as
/// NVIDIA DLSS FG), so a previous XeSS 3x/4x run does not hijack the swap chain.
pub(crate) fn clear_mfg_standalone_if_unused() {
    if mfg_standalone() {
        return;
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(exe_dir) = exe.parent()
    {
        let json_path = exe_dir.join("RTXMFG-Universal.json");
        if let Ok(existing) = std::fs::read_to_string(&json_path)
            && existing.contains("\"xemfgStandalone\"")
        {
            let updated = update_mfg_control_json(&existing, false, 2);
            if updated != existing {
                let _ = std::fs::write(&json_path, updated);
            }
        }
    }
}

/// Stages `RTXMFG-XeSS\`, configures `RTXMFG-Universal.json` beside the
/// executable, and loads Universal MFG-Unlocker so its XeMFG standalone host
/// can take over the plain D3D12 swap chain for 3x/4x XeSS Multi-Frame
/// Generation on AMD and NVIDIA GPUs.
pub(crate) fn prepare_mfg_unlocker() -> bool {
    static PREPARE: OnceLock<bool> = OnceLock::new();
    *PREPARE.get_or_init(|| {
        let mult = asked();
        if !(2..=6).contains(&mult) {
            return false;
        }
        let Some(mfg_env) = std::env::var_os("LARP_MFG_UNLOCKER").filter(|p| !p.is_empty()) else {
            return false;
        };
        let mfg_path = match std::path::absolute(&mfg_env) {
            Ok(p) => p,
            Err(error) => {
                tracing::warn!(?mfg_env, %error, "XeSS MFG: could not resolve LARP_MFG_UNLOCKER");
                return false;
            }
        };
        let xess_dir = match resolve_xess_dir() {
            Ok(dir) => dir,
            Err(why) => {
                tracing::warn!(why, "XeSS MFG: could not locate libxess_fg.dll/libxell.dll for MFG-Unlocker");
                return false;
            }
        };
        if let Err(why) = stage_mfg_xess_runtime(&xess_dir, &mfg_path) {
            tracing::warn!(why, "XeSS MFG: could not stage RTXMFG-XeSS runtime for MFG-Unlocker");
            return false;
        }
        if let Ok(exe) = std::env::current_exe()
            && let Some(exe_dir) = exe.parent()
        {
            let json_path = exe_dir.join("RTXMFG-Universal.json");
            let existing = std::fs::read_to_string(&json_path).unwrap_or_default();
            let updated = update_mfg_control_json(&existing, true, mult);
            if let Err(error) = std::fs::write(&json_path, updated) {
                tracing::warn!(path = %json_path.display(), %error, "XeSS MFG: could not write RTXMFG-Universal.json");
                return false;
            }
        }
        crate::streamline::load_mfg_unlocker();
        if !crate::streamline::mfg_unlocker_loaded() {
            return false;
        }
        LIVE_MULTIPLIER.store(mult, Relaxed);
        MFG_STANDALONE.store(true, Release);
        tracing::info!(
            multiplier = mult,
            path = %mfg_path.display(),
            "XeSS frame generation: Universal MFG-Unlocker armed for {}x XeMFG standalone",
            mult,
        );
        true
    })
}

fn load() -> Result<Api, String> {
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW};
    let dir = resolve_xess_dir()?;
    let dir = dir.to_string_lossy();
    let open = |name: &str| -> Result<_, String> {
        let path = format!(r"{}\{name}", dir.trim_end_matches(['\\', '/']));
        let wide: Vec<u16> = path.encode_utf16().chain([0]).collect();
        // SAFETY: a terminated path.
        let module = unsafe { LoadLibraryExW(wide.as_ptr(), null_mut(), LOAD_WITH_ALTERED_SEARCH_PATH) };
        if module.is_null() { Err(format!("no {path}")) } else { Ok(module) }
    };
    let xell = open("libxell.dll")?;
    let fg = open("libxess_fg.dll")?;
    let find = |m, name: &CStr| -> Result<usize, String> {
        // SAFETY: a loaded module and a terminated name.
        unsafe { GetProcAddress(m, name.as_ptr().cast()) }.map(|f| f as usize).ok_or_else(|| format!("no {}", name.to_string_lossy()))
    };
    macro_rules! f {
        ($m:expr, $n:literal) => {
            // SAFETY: the SDK's export of the field's signature.
            unsafe { std::mem::transmute::<usize, _>(find($m, $n)?) }
        };
    }
    let mut v = Version::default();
    let get_version: unsafe extern "C" fn(*mut Version) -> i32 = f!(fg, c"xefgSwapChainGetVersion");
    // SAFETY: room for the answer.
    if unsafe { get_version(&mut v) } == SUCCESS {
        let _ = VERSION.set(format!("{}.{}.{}", v.major, v.minor, v.patch));
    }
    Ok(Api {
        create: f!(fg, c"xefgSwapChainD3D12CreateContext"),
        set_logging: f!(fg, c"xefgSwapChainSetLoggingCallback"),
        set_latency: f!(fg, c"xefgSwapChainSetLatencyReduction"),
        init_from_desc: f!(fg, c"xefgSwapChainD3D12InitFromSwapChainDesc"),
        swap_chain_ptr: f!(fg, c"xefgSwapChainD3D12GetSwapChainPtr"),
        properties: f!(fg, c"xefgSwapChainGetProperties"),
        set_interpolated: f!(fg, c"xefgSwapChainSetNumInterpolatedFrames"),
        set_enabled: f!(fg, c"xefgSwapChainSetEnabled"),
        tag_resource: f!(fg, c"xefgSwapChainD3D12TagFrameResource"),
        tag_constants: f!(fg, c"xefgSwapChainTagFrameConstants"),
        set_present_id: f!(fg, c"xefgSwapChainSetPresentId"),
        last_status: f!(fg, c"xefgSwapChainGetLastPresentStatus"),
        xell_create: f!(xell, c"xellD3D12CreateContext"),
        xell_sleep_mode: f!(xell, c"xellSetSleepMode"),
        xell_sleep: f!(xell, c"xellSleep"),
        xell_marker: f!(xell, c"xellAddMarkerData"),
    })
}

fn api() -> Option<&'static Api> {
    match API.get_or_init(load) {
        Ok(api) => Some(api),
        Err(why) => {
            static SAID: AtomicBool = AtomicBool::new(false);
            if !SAID.swap(true, Relaxed) {
                tracing::warn!(why, "XeSS frame generation: not loaded; frames are presented as they are");
            }
            None
        }
    }
}

unsafe extern "C" fn log(message: *const c_char, level: u32, _: *mut c_void) {
    if message.is_null() {
        return;
    }
    // SAFETY: the SDK passes a terminated message for the call.
    let text = unsafe { CStr::from_ptr(message) }.to_string_lossy();
    if level >= 3 {
        tracing::warn!(%text, "XeSS frame generation");
    } else {
        tracing::info!(%text, "XeSS frame generation");
    }
}

/// The running context: XeSS FG's and XeLL's, the present id both carry, the flags it was made with.
struct Running {
    fg: Handle,
    xell: Handle,
    id: u32,
    flags: u32,
    enabled: bool,
    tagged: bool,
    /// The frame id last given to `xellSleep`.
    slept: Option<u32>,
    meter: Meter,
}

/// What a log line every 5 s says of the presents through Intel's swap chain: the times between them, the pictures
/// shown, XeLL's waits, and the frames generation paused for (no inputs, or switched off and on again).
struct Meter {
    start: std::time::Instant,
    last: Option<std::time::Instant>,
    presents: u32,
    shown: u64,
    longest_ms: f32,
    over_50: u32,
    over_100: u32,
    untagged: u32,
    pauses: u32,
    sleep_ms: f64,
    sleep_longest_ms: f32,
}

impl Meter {
    fn new() -> Meter {
        Meter {
            start: std::time::Instant::now(),
            last: None,
            presents: 0,
            shown: 0,
            longest_ms: 0.0,
            over_50: 0,
            over_100: 0,
            untagged: 0,
            pauses: 0,
            sleep_ms: 0.0,
            sleep_longest_ms: 0.0,
        }
    }

    fn presented(&mut self, shown: u32) {
        let now = std::time::Instant::now();
        if let Some(last) = self.last {
            let ms = now.duration_since(last).as_secs_f32() * 1000.0;
            self.longest_ms = self.longest_ms.max(ms);
            self.over_50 += u32::from(ms > 50.0);
            self.over_100 += u32::from(ms > 100.0);
        }
        self.last = Some(now);
        self.presents += 1;
        self.shown += u64::from(shown.max(1));
        let secs = now.duration_since(self.start).as_secs_f64();
        if secs >= 5.0 {
            tracing::info!(
                "XeSS frame generation: {:.1} presents a second, {:.1} pictures shown; between presents longest {:.1} ms, {} over 50 ms, {} over 100 ms; {} without inputs, {} paused; XeLL waited {:.1} ms a present, longest {:.1}",
                f64::from(self.presents) / secs,
                self.shown as f64 / secs,
                self.longest_ms,
                self.over_50,
                self.over_100,
                self.untagged,
                self.pauses,
                self.sleep_ms / f64::from(self.presents.max(1)),
                self.sleep_longest_ms,
            );
            let last = self.last;
            *self = Meter::new();
            self.last = last;
        }
    }
}

// SAFETY: used under the presenter's lock, one thread at a time.
unsafe impl Send for Running {}

static RUNNING: Mutex<Option<Running>> = Mutex::new(None);

fn held() -> std::sync::MutexGuard<'static, Option<Running>> {
    RUNNING.lock().unwrap_or_else(|e| e.into_inner())
}

/// Intel's proxy swap chain for `hwnd` in place of a plain one, when XeSS FG is asked for; `None` (asked for or
/// not) leaves the plain one to the caller. Depth inverted, motion vectors at render size without jitter: the
/// title's; a frame of another kind is presented without generation.
pub(crate) fn swap_chain(
    factory: &IDXGIFactory2,
    device: &ID3D12Device,
    queue: &ID3D12CommandQueue,
    hwnd: HWND,
    desc: &DXGI_SWAP_CHAIN_DESC1,
) -> Option<IDXGISwapChain3> {
    if !on() || mfg_standalone() {
        return None;
    }
    let api = api()?;
    let mut xell = null_mut();
    // SAFETY: the host device and room for the handle.
    if unsafe { (api.xell_create)(device.as_raw(), &mut xell) } != SUCCESS || xell.is_null() {
        tracing::warn!("XeSS frame generation: XeLL could not be made; presenting without it");
        return None;
    }
    // SAFETY: a made XeLL context. Latency reduction on (`bLowLatencyMode`, bit 0): Intel's swap chain generates
    // nothing while it is off ("Frame generation will be disabled if XeLL is not initialized and enabled",
    // xess_fg_developer_guide); each frame id is first given to `xellSleep` ([`sleep`]).
    unsafe { (api.xell_sleep_mode)(xell, &SleepParams { minimum_interval_us: 0, bits: 1 }) };
    let mut fg = null_mut();
    // SAFETY: as above.
    if unsafe { (api.create)(device.as_raw(), &mut fg) } != SUCCESS || fg.is_null() {
        tracing::warn!("XeSS frame generation: not supported on this device; presenting without it");
        return None;
    }
    let flags = INIT_INVERTED_DEPTH;
    let params = InitParams {
        application_swap_chain: null_mut(),
        init_flags: flags,
        // The most the card offers (a fixed number past it is refused: "invalid argument" off Intel cards, which
        // offer one); the multiplier asked is set below within it.
        max_interpolated_frames: u32::MAX,
        creation_node_mask: 0,
        visible_node_mask: 0,
        temp_buffer_heap: null_mut(),
        buffer_heap_offset: 0,
        temp_texture_heap: null_mut(),
        texture_heap_offset: 0,
        pipeline_library: null_mut(),
        ui_mode: UI_MODE_BACKBUFFER_HUDLESS,
    };
    let mut chain = null_mut();
    // SAFETY: live handles; the description, factory and queue outlive the call.
    let code = unsafe {
        (api.set_logging)(fg, LOG_WARNING, log, null_mut());
        (api.set_latency)(fg, xell);
        let code = (api.init_from_desc)(fg, hwnd, desc, null(), queue.as_raw(), factory.as_raw(), &params);
        if code == SUCCESS { (api.swap_chain_ptr)(fg, &IDXGISwapChain4::IID, &mut chain) } else { code }
    };
    if code != SUCCESS || chain.is_null() {
        tracing::warn!(code, "XeSS frame generation: its swap chain could not be made; presenting without it");
        return None;
    }
    let mut props = Properties::default();
    // SAFETY: a made context and room for the answer.
    unsafe { (api.properties)(fg, &mut props) };
    let interpolated = (asked() - 1).min(props.max_supported_interpolations.max(1));
    let most = props.max_supported_interpolations.saturating_add(1);
    let actual = interpolated.saturating_add(1);
    if asked() > most {
        CAPPED_TO.store(actual, Relaxed);
        tracing::warn!(
            asked = asked(),
            most,
            mfg_unlocker = crate::streamline::mfg_unlocker_loaded(),
            "XeSS frame generation: requested {}x, but Intel libxess_fg caps non-Intel GPUs at {}x without Universal MFG-Unlocker; running at {}x",
            asked(),
            most,
            actual,
        );
    } else {
        CAPPED_TO.store(0, Relaxed);
    }
    // SAFETY: as above.
    unsafe { (api.set_interpolated)(fg, interpolated) };
    // SAFETY: the SDK hands out an IDXGISwapChain4 with a reference for us.
    let swap_chain: IDXGISwapChain3 = match unsafe { IDXGISwapChain4::from_raw(chain) }.cast() {
        Ok(sc) => sc,
        Err(e) => {
            tracing::warn!(error = %e, "XeSS frame generation: swap chain did not cast to IDXGISwapChain3; presenting without it");
            return None;
        }
    };
    tracing::info!(
        version = VERSION.get().map_or("?", String::as_str),
        asked = asked(),
        most = props.max_supported_interpolations.saturating_add(1),
        multiplier = interpolated.saturating_add(1),
        "XeSS frame generation: its swap chain presents"
    );
    *held() = Some(Running { fg, xell, id: 0, flags, enabled: false, tagged: false, slept: None, meter: Meter::new() });
    SHOWN_EACH.store(0, Relaxed);
    PRESENTS.store(true, Release);
    Some(swap_chain)
}

fn flat(m: [[f32; 4]; 4]) -> [f32; 16] {
    let mut out = [0.0; 16];
    for (i, row) in m.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(row);
    }
    out
}

const IDENTITY: [f32; 16] = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];

/// Tags the frame about to be presented, on `list` (the one that copies it into the back buffer): its depth and
/// motion vectors, `hudless` (the picture before the interface planes, in `hudless_state`, `size`) and constants.
/// Without inputs (no dispatch of the layer's upscaler this frame) generation pauses.
///
/// Returns the depth and motion vector copies tagged: the caller holds them on the list until it has run. Intel's
/// swap chain records its reads of them into `list` (valid only now), and the copies' other holders (the layer's
/// slot, the title's list that wrote them) may let go of them before this list runs: a new pair is made when the
/// title's textures change size, and the title's list is reset once it has landed, while this one may still wait
/// on the card. Without this hold the card could read freed memory.
#[must_use]
pub(crate) fn tag(
    list: &ID3D12GraphicsCommandList,
    hudless: &ID3D12Resource,
    hudless_state: D3D12_RESOURCE_STATES,
    size: [u32; 2],
) -> Option<[ID3D12Resource; 2]> {
    let mut running = held();
    let r = running.as_mut()?;
    let api = api()?;
    let id = r.id;
    sleep(api, r);
    // SAFETY: a live XeLL context; markers of the frame's id.
    unsafe {
        for marker in [XELL_SIMULATION_START, XELL_SIMULATION_END, XELL_RENDERSUBMIT_START] {
            (api.xell_marker)(r.xell, id, marker);
        }
    }
    r.tagged = false;
    let Some(input) = crate::dlssfg::take_for_xefg() else {
        r.meter.untagged += 1;
        set_enabled(api, r, false);
        return None;
    };
    let want = (if input.depth_inverted { INIT_INVERTED_DEPTH } else { 0 })
        | (if input.vectors_jittered { INIT_JITTERED_MV } else { 0 })
        | (if input.vectors_at_output { INIT_HIGH_RES_MV } else { 0 });
    if want != r.flags {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            tracing::warn!(made = r.flags, frame = want, "XeSS frame generation: the frame's motion vectors or depth are of another kind; presented as they are (said once)");
        }
        set_enabled(api, r, false);
        return None;
    }
    let tag = |kind: u32, res: &ID3D12Resource, size: [u32; 2], state: D3D12_RESOURCE_STATES| ResourceData {
        kind,
        validity: RV_ONLY_NOW,
        base: [0, 0],
        size,
        resource: res.as_raw(),
        incoming_state: state.0,
    };
    let rest = crate::dlssfg::XEFG_INPUT_STATE;
    let (view, projection) = input.camera.map_or((IDENTITY, IDENTITY), |(v, p)| (flat(v), flat(p)));
    let constants = FrameConstants {
        view,
        projection,
        jitter: input.jitter,
        motion_scale: input.vectors_scale,
        reset_history: u32::from(input.reset || !r.enabled),
        frame_render_time: 0.0,
    };
    let raw = list.as_raw();
    // SAFETY: a live context and an open list; the resources live until the list has run (the frame's copies are
    // kept by the next frame's dispatch only after this present).
    let code = unsafe {
        let mut code = (api.tag_resource)(r.fg, raw, id, &tag(RES_DEPTH, &input.depth, input.vectors_size, rest));
        if code == SUCCESS {
            code = (api.tag_resource)(r.fg, raw, id, &tag(RES_MOTION_VECTOR, &input.vectors, input.vectors_size, rest));
        }
        if code == SUCCESS {
            code = (api.tag_resource)(r.fg, raw, id, &tag(RES_HUDLESS_COLOR, hudless, size, hudless_state));
        }
        if code == SUCCESS {
            code = (api.tag_constants)(r.fg, id, &constants);
        }
        code
    };
    if code != SUCCESS {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            tracing::warn!(code, "XeSS frame generation: a frame could not be tagged; presented as it is (said once)");
        }
        set_enabled(api, r, false);
        // Some may have been tagged (recorded into the list) before the failure.
        return Some([input.depth, input.vectors]);
    }
    r.tagged = true;
    set_enabled(api, r, true);
    Some([input.depth, input.vectors])
}

/// XeLL's wait before the frame of `r.id`, once per id: the first XeLL call with a new id while latency reduction is on.
fn sleep(api: &Api, r: &mut Running) {
    if r.slept != Some(r.id) {
        let started = std::time::Instant::now();
        // SAFETY: a live XeLL context.
        unsafe { (api.xell_sleep)(r.xell, r.id) };
        let ms = started.elapsed().as_secs_f32() * 1000.0;
        r.meter.sleep_ms += f64::from(ms);
        r.meter.sleep_longest_ms = r.meter.sleep_longest_ms.max(ms);
        r.slept = Some(r.id);
    }
}

fn set_enabled(api: &Api, r: &mut Running, on: bool) {
    if r.enabled != on {
        // SAFETY: a live context.
        unsafe { (api.set_enabled)(r.fg, u32::from(on)) };
        r.enabled = on;
        if !on {
            r.meter.pauses += 1;
            SHOWN_EACH.store(0, Relaxed);
        }
    }
}

/// Right before the present call: the frame's id handed to the swap chain.
pub(crate) fn before_present() {
    let running = held();
    // Not running: nothing to load (the loader's "not loaded" line is for a run that asked).
    let Some(r) = running.as_ref() else { return };
    let Some(api) = api() else { return };
    // SAFETY: live contexts.
    unsafe {
        (api.xell_marker)(r.xell, r.id, XELL_RENDERSUBMIT_END);
        (api.set_present_id)(r.fg, r.id);
        (api.xell_marker)(r.xell, r.id, XELL_PRESENT_START);
    }
}

/// Right after the present call: what the present showed.
pub(crate) fn after_present() {
    let mut running = held();
    let Some(r) = running.as_mut() else { return };
    let Some(api) = api() else { return };
    let mut status = PresentStatus::default();
    // SAFETY: live contexts and room for the answer.
    unsafe {
        (api.xell_marker)(r.xell, r.id, XELL_PRESENT_END);
        (api.last_status)(r.fg, &mut status);
    }
    r.id = r.id.wrapping_add(1);
    r.meter.presented(status.frames_presented);
    // The next frame starts here on the presenting thread: XeLL's wait for it.
    sleep(api, r);
    if r.enabled && status.frame_gen_result < 0 {
        // Said for the first few: generation is enabled again at the next tagged frame, so a lasting failure would
        // otherwise say it every other frame.
        static SAID: AtomicU32 = AtomicU32::new(0);
        if SAID.fetch_add(1, Relaxed) < 20 {
            tracing::warn!(result = status.frame_gen_result, "XeSS frame generation: generating failed; paused for this frame");
        }
        set_enabled(api, r, false);
        return;
    }
    if status.frames_presented > 1 {
        if GENERATED.fetch_add(u64::from(status.frames_presented - 1), Relaxed) == 0 {
            tracing::info!(shown = status.frames_presented, "XeSS frame generation: generating");
        }
        SHOWN_EACH.store(status.frames_presented, Relaxed);
    }
}

/// Static-vtable COM adapter around an Agility SDK `ID3D12GraphicsCommandList`.
///
/// Agility SDK 1.620+ places per-device command-list vtables in `MEM_PRIVATE`
/// heap memory. Universal MFG-Unlocker's `single_overlay::native::Unwrap` checks
/// that the incoming `IUnknown` vtable resides in `MEM_IMAGE` (`PinInterface`)
/// before calling `QueryInterface(IID_ID3D12GraphicsCommandList)`. Providing a
/// `MEM_IMAGE` vtable whose `QueryInterface` hands back the real native list
/// (while forwarding direct vtable calls to `inner`) lets MFG-Unlocker unwrap
/// the native command list cleanly under Agility SDK.
#[repr(C)]
pub(crate) struct XemfgListAdapter {
    vtable: *const [*const c_void; 112],
    inner: *mut c_void,
    refs: AtomicU32,
}

// SAFETY: holds only an immutable static vtable pointer and a raw COM command
// list pointer whose lifetime is bound to the owning `HostList` via `list.hold`.
unsafe impl Send for XemfgListAdapter {}
unsafe impl Sync for XemfgListAdapter {}

impl XemfgListAdapter {
    pub(crate) fn boxed(inner: *mut c_void) -> Box<Self> {
        Box::new(Self {
            vtable: &XEMFG_LIST_VTABLE_STORAGE.0,
            inner,
            refs: AtomicU32::new(1),
        })
    }

    pub(crate) fn as_raw(&mut self) -> *mut c_void {
        std::ptr::from_mut(self).cast()
    }
}

const IID_IUNKNOWN: GUID = GUID::from_u128(0x00000000_0000_0000_c000_000000000046);
const IID_STREAMLINE_BASE: GUID = GUID::from_u128(0xadec44e2_61f0_45c3_ad9f_1b37379284ff);
const IID_RESHADE_UNWRAPPED: GUID = GUID::from_u128(0x7f2c9a11_3b4e_4d6a_812f_5e9cd37a1b42);
const IID_SPECIALK_UNWRAPPED: GUID = GUID::from_u128(0xe8a33b4a_1405_424c_ae88_0d3e9d46c914);

unsafe extern "system" fn xemfg_list_qi(
    this: *mut c_void,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> i32 {
    const E_POINTER: i32 = -2147467261i32; // 0x80004003
    const E_NOINTERFACE: i32 = -2147467262i32; // 0x80004002
    if ppv.is_null() {
        return E_POINTER;
    }
    // SAFETY: valid out-pointer per COM contract.
    unsafe { *ppv = null_mut() };
    if this.is_null() || riid.is_null() {
        return E_POINTER;
    }
    // SAFETY: `this` points to a live `XemfgListAdapter`; `riid` is non-null.
    let adapter = unsafe { &mut *this.cast::<XemfgListAdapter>() };
    let iid = unsafe { *riid };
    if iid == IID_IUNKNOWN {
        adapter.refs.fetch_add(1, Relaxed);
        unsafe { *ppv = this };
        return 0;
    }
    if iid == IID_STREAMLINE_BASE || iid == IID_RESHADE_UNWRAPPED || iid == IID_SPECIALK_UNWRAPPED {
        return E_NOINTERFACE;
    }
    // Delegate all D3D12 interfaces (ID3D12CommandList, ID3D12GraphicsCommandList*, etc.)
    // directly to the underlying native command list so callers receive the real list.
    // SAFETY: `adapter.inner` is a live COM `ID3D12GraphicsCommandList`.
    unsafe {
        let inner_vtbl = *(adapter.inner as *const *const usize);
        let inner_qi: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32 =
            std::mem::transmute(*inner_vtbl);
        inner_qi(adapter.inner, riid, ppv)
    }
}

unsafe extern "system" fn xemfg_list_add_ref(this: *mut c_void) -> u32 {
    // SAFETY: `this` is a live `XemfgListAdapter`.
    let adapter = unsafe { &*this.cast::<XemfgListAdapter>() };
    adapter.refs.fetch_add(1, Relaxed) + 1
}

unsafe extern "system" fn xemfg_list_release(this: *mut c_void) -> u32 {
    // SAFETY: `this` is a live `XemfgListAdapter`.
    let adapter = unsafe { &*this.cast::<XemfgListAdapter>() };
    adapter.refs.fetch_sub(1, Relaxed).saturating_sub(1)
}

macro_rules! define_list_thunks {
    ($($idx:literal => $name:ident),+ $(,)?) => {
        $(
            #[unsafe(naked)]
            unsafe extern "system" fn $name() {
                std::arch::naked_asm!(
                    "mov rcx, qword ptr [rcx + 8]",
                    "mov rax, qword ptr [rcx]",
                    concat!("jmp qword ptr [rax + ", stringify!($idx), " * 8]"),
                );
            }
        )+

        // SAFETY: immutable static COM vtable in `.rdata` (`MEM_IMAGE`).
        #[repr(transparent)]
        struct SyncVtable([*const c_void; 112]);
        unsafe impl Sync for SyncVtable {}

        static XEMFG_LIST_VTABLE_STORAGE: SyncVtable = SyncVtable([
            xemfg_list_qi as *const c_void,
            xemfg_list_add_ref as *const c_void,
            xemfg_list_release as *const c_void,
            $($name as *const c_void),+
        ]);
    };
}

define_list_thunks!(
    3 => thunk_3, 4 => thunk_4, 5 => thunk_5, 6 => thunk_6, 7 => thunk_7,
    8 => thunk_8, 9 => thunk_9, 10 => thunk_10, 11 => thunk_11, 12 => thunk_12,
    13 => thunk_13, 14 => thunk_14, 15 => thunk_15, 16 => thunk_16, 17 => thunk_17,
    18 => thunk_18, 19 => thunk_19, 20 => thunk_20, 21 => thunk_21, 22 => thunk_22,
    23 => thunk_23, 24 => thunk_24, 25 => thunk_25, 26 => thunk_26, 27 => thunk_27,
    28 => thunk_28, 29 => thunk_29, 30 => thunk_30, 31 => thunk_31, 32 => thunk_32,
    33 => thunk_33, 34 => thunk_34, 35 => thunk_35, 36 => thunk_36, 37 => thunk_37,
    38 => thunk_38, 39 => thunk_39, 40 => thunk_40, 41 => thunk_41, 42 => thunk_42,
    43 => thunk_43, 44 => thunk_44, 45 => thunk_45, 46 => thunk_46, 47 => thunk_47,
    48 => thunk_48, 49 => thunk_49, 50 => thunk_50, 51 => thunk_51, 52 => thunk_52,
    53 => thunk_53, 54 => thunk_54, 55 => thunk_55, 56 => thunk_56, 57 => thunk_57,
    58 => thunk_58, 59 => thunk_59, 60 => thunk_60, 61 => thunk_61, 62 => thunk_62,
    63 => thunk_63, 64 => thunk_64, 65 => thunk_65, 66 => thunk_66, 67 => thunk_67,
    68 => thunk_68, 69 => thunk_69, 70 => thunk_70, 71 => thunk_71, 72 => thunk_72,
    73 => thunk_73, 74 => thunk_74, 75 => thunk_75, 76 => thunk_76, 77 => thunk_77,
    78 => thunk_78, 79 => thunk_79, 80 => thunk_80, 81 => thunk_81, 82 => thunk_82,
    83 => thunk_83, 84 => thunk_84, 85 => thunk_85, 86 => thunk_86, 87 => thunk_87,
    88 => thunk_88, 89 => thunk_89, 90 => thunk_90, 91 => thunk_91, 92 => thunk_92,
    93 => thunk_93, 94 => thunk_94, 95 => thunk_95, 96 => thunk_96, 97 => thunk_97,
    98 => thunk_98, 99 => thunk_99, 100 => thunk_100, 101 => thunk_101, 102 => thunk_102,
    103 => thunk_103, 104 => thunk_104, 105 => thunk_105, 106 => thunk_106, 107 => thunk_107,
    108 => thunk_108, 109 => thunk_109, 110 => thunk_110, 111 => thunk_111,
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wants_mfg_unlocker_for_non_intel_2x_to_6x() {
        assert!(!wants_mfg_unlocker_for(0x1002, 0, true));
        assert!(wants_mfg_unlocker_for(0x1002, 2, true));
        assert!(wants_mfg_unlocker_for(0x1002, 3, true));
        assert!(wants_mfg_unlocker_for(0x1002, 4, true));
        assert!(wants_mfg_unlocker_for(0x1002, 6, true));
        assert!(!wants_mfg_unlocker_for(0x1002, 4, false));
        assert!(wants_mfg_unlocker_for(0x10de, 4, true));
        assert!(!wants_mfg_unlocker_for(0x8086, 4, true));
    }

    #[test]
    fn mfg_status_json_parses_live_frames_and_dynamic_state() {
        let json = r#"{"xemfgStandalone":true,"xemfgSavedFrames":4,"xemfgFrames":4,"xemfgGenerating":true,"xemfgDynamic":false}"#;
        assert_eq!(
            parse_mfg_status_json(json),
            Some(MfgLiveStatus {
                standalone: true,
                generating: true,
                active_frames: 4,
                saved_frames: 4,
                dynamic: false,
            })
        );
        let paused = r#"{"xemfgStandalone":true,"xemfgSavedFrames":6,"xemfgFrames":1,"xemfgGenerating":false,"xemfgDynamic":true}"#;
        assert_eq!(
            parse_mfg_status_json(paused),
            Some(MfgLiveStatus {
                standalone: true,
                generating: false,
                active_frames: 1,
                saved_frames: 6,
                dynamic: true,
            })
        );
    }

    #[test]
    fn mfg_control_json_sets_xemfg_and_preserves_existing_keys() {
        let fresh = update_mfg_control_json("", true, 4);
        assert!(fresh.contains("\"multiplier\":4"), "{fresh}");
        assert!(fresh.contains("\"xemfgStandalone\":1"), "{fresh}");
        assert!(fresh.contains("\"xemfgFrames\":4"), "{fresh}");

        let existing = "{\"followGame\":true,\"multiplier\":2,\"mode\":\"follow\",\"vsyncMode\":1}\r\n";
        let updated = update_mfg_control_json(existing, true, 3);
        assert!(updated.contains("\"vsyncMode\":1"), "{updated}");
        assert!(updated.contains("\"xemfgStandalone\":1"), "{updated}");
        assert!(updated.contains("\"xemfgFrames\":3"), "{updated}");

        let disabled = update_mfg_control_json(&updated, false, 3);
        assert!(disabled.contains("\"vsyncMode\":1"), "{disabled}");
        assert!(disabled.contains("\"xemfgStandalone\":0"), "{disabled}");
    }

    #[test]
    fn stage_mfg_xess_runtime_copies_required_dlls() {
        let base = std::env::temp_dir().join(format!("vodka-xefg-stage-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let xess_dir = base.join("xess");
        let mfg_dir = base.join("mfg");
        std::fs::create_dir_all(&xess_dir).unwrap();
        std::fs::create_dir_all(&mfg_dir).unwrap();
        std::fs::write(xess_dir.join("libxess_fg.dll"), b"fg-bytes").unwrap();
        std::fs::write(xess_dir.join("libxell.dll"), b"ll-bytes").unwrap();
        let mfg_dll = mfg_dir.join("MFGUnlocker.dll");
        std::fs::write(&mfg_dll, b"mfg").unwrap();

        let staged = stage_mfg_xess_runtime(&xess_dir, &mfg_dll).unwrap();
        assert_eq!(staged, mfg_dir.join("RTXMFG-XeSS"));
        assert_eq!(std::fs::read(staged.join("libxess_fg.dll")).unwrap(), b"fg-bytes");
        assert_eq!(std::fs::read(staged.join("libxell.dll")).unwrap(), b"ll-bytes");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Live hardware test on a real D3D12 GPU (e.g. AMD Radeon) with Intel XeSS SDK 3.0.2
    /// and Universal MFG-Unlocker 1.7.3.
    ///
    /// Run with:
    /// ```powershell
    /// $env:LARP_XESS_PATH = '...\xess'
    /// $env:LARP_XESS_FG = '4'
    /// $env:LARP_MFG_UNLOCKER = '...\mfg\MFGUnlocker.dll' # omit to test stock 2x cap
    /// cargo test --locked --lib -p larp-gpu xefg::tests::live_gpu_xefg_mfg_probe -- --ignored --nocapture
    /// ```
    #[test]
    #[ignore = "requires a real D3D12 GPU and downloaded XeSS SDK (and optionally MFGUnlocker.dll)"]
    fn live_gpu_xefg_mfg_probe() {
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
        use windows::Win32::Graphics::Direct3D12::{
            D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_COMMAND_QUEUE_DESC, D3D12CreateDevice,
        };
        use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};
        use windows::Win32::Graphics::Dxgi::{
            CreateDXGIFactory2, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_CREATE_FACTORY_FLAGS,
            DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE, DXGI_SWAP_EFFECT_FLIP_DISCARD,
            DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIAdapter1, IDXGIFactory4, IDXGIFactory6,
        };
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, WS_OVERLAPPEDWINDOW,
        };
        use windows::core::w;

        assert!(on(), "set LARP_XESS_FG=2..4 before running this test");

        // Match host.rs: load MFG-Unlocker before D3D12CreateDevice when configured.
        crate::streamline::load_mfg_unlocker();

        unsafe {
            let factory4: IDXGIFactory4 =
                CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).expect("CreateDXGIFactory2");
            let factory6 = factory4.cast::<IDXGIFactory6>().expect("IDXGIFactory6");
            let mut chosen = None;
            for i in 0.. {
                let Ok(adapter) = factory6
                    .EnumAdapterByGpuPreference::<IDXGIAdapter1>(i, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE)
                else {
                    break;
                };
                let desc = adapter.GetDesc1().expect("GetDesc1");
                if (desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) == 0 {
                    chosen = Some((adapter, desc));
                    break;
                }
            }
            let (adapter, adapter_desc) = chosen.expect("no hardware DXGI adapter");
            let gpu_name = String::from_utf16_lossy(&adapter_desc.Description);
            eprintln!(
                "GPU: {} (vendor={:#06x}, device={:#06x})",
                gpu_name.trim_end_matches('\0'),
                adapter_desc.VendorId,
                adapter_desc.DeviceId
            );

            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device)
                .expect("D3D12CreateDevice");
            let device = device.expect("device");
            let queue: ID3D12CommandQueue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                    Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                    ..Default::default()
                })
                .expect("CreateCommandQueue");

            let hwnd = CreateWindowExW(
                Default::default(),
                w!("STATIC"),
                w!("VODKA XeSS MFG Test"),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                1280,
                720,
                None,
                None,
                None,
                None,
            )
            .expect("CreateWindowExW");

            let factory2: IDXGIFactory2 = factory4.cast().expect("IDXGIFactory2");
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: 1280,
                Height: 720,
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 3,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                ..Default::default()
            };

            let sc = swap_chain(&factory2, &device, &queue, hwnd, &desc);
            assert!(sc.is_some(), "xefg::swap_chain returned None");
            assert!(presents(), "xefg::presents() should be true");

            let mfg_loaded = crate::streamline::mfg_unlocker_loaded();
            eprintln!(
                "xefg initialized: version={:?}, asked={}, mfg_loaded={}, capped={:?}",
                VERSION.get(),
                asked(),
                mfg_loaded,
                capped()
            );

            if mfg_loaded && asked() >= 3 {
                assert_eq!(
                    capped(),
                    None,
                    "Expected MFG-Unlocker to unlock {}x XeSS FG without capping!",
                    asked()
                );
            } else if !mfg_loaded && adapter_desc.VendorId != 0x8086 && asked() >= 3 {
                assert_eq!(
                    capped(),
                    Some((asked(), 2)),
                    "Expected stock libxess_fg to cap non-Intel GPU at 2x"
                );
            }

            let _ = DestroyWindow(hwnd);
        }
    }

    /// Live hardware test for Universal MFG-Unlocker's XeMFG standalone takeover
    /// on a real AMD (or NVIDIA) D3D12 GPU via [`prepare_mfg_unlocker`].
    #[test]
    #[ignore = "requires a real D3D12 GPU, MFGUnlocker.dll, and XeSS SDK"]
    fn live_gpu_amd_xemfg_standalone_probe() {
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
        use windows::Win32::Graphics::Direct3D12::{
            D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_COMMAND_QUEUE_DESC, D3D12CreateDevice,
        };
        use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};
        use windows::Win32::Graphics::Dxgi::{
            CreateDXGIFactory2, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_CREATE_FACTORY_FLAGS,
            DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE, DXGI_SWAP_EFFECT_FLIP_DISCARD,
            DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIAdapter1, IDXGIFactory4, IDXGIFactory6,
        };
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, WS_OVERLAPPEDWINDOW,
        };
        use windows::core::w;

        assert!(asked() >= 3, "set LARP_XESS_FG=3 or 4 before running this test");
        assert!(
            prepare_mfg_unlocker(),
            "prepare_mfg_unlocker() failed; set LARP_XESS_PATH and LARP_MFG_UNLOCKER"
        );
        assert!(mfg_standalone(), "mfg_standalone() should be true");
        // Give MFG-Unlocker's background worker a moment to read RTXMFG-Universal.json
        // and arm its XeMFG standalone D3D12 host before CreateSwapChainForHwnd.
        std::thread::sleep(std::time::Duration::from_millis(500));

        unsafe {
            let factory4: IDXGIFactory4 =
                CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).expect("CreateDXGIFactory2");
            let factory6 = factory4.cast::<IDXGIFactory6>().expect("IDXGIFactory6");
            let mut chosen = None;
            for i in 0.. {
                let Ok(adapter) = factory6
                    .EnumAdapterByGpuPreference::<IDXGIAdapter1>(i, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE)
                else {
                    break;
                };
                let desc = adapter.GetDesc1().expect("GetDesc1");
                if (desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) == 0 {
                    chosen = Some((adapter, desc));
                    break;
                }
            }
            let (adapter, adapter_desc) = chosen.expect("no hardware DXGI adapter");
            let gpu_name = String::from_utf16_lossy(&adapter_desc.Description);
            eprintln!(
                "GPU: {} (vendor={:#06x}, device={:#06x})",
                gpu_name.trim_end_matches('\0'),
                adapter_desc.VendorId,
                adapter_desc.DeviceId
            );

            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device)
                .expect("D3D12CreateDevice");
            let device = device.expect("device");
            let queue: ID3D12CommandQueue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                    Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                    ..Default::default()
                })
                .expect("CreateCommandQueue");

            let hwnd = CreateWindowExW(
                Default::default(),
                w!("STATIC"),
                w!("VODKA AMD XeMFG Standalone Test"),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                1280,
                720,
                None,
                None,
                None,
                None,
            )
            .expect("CreateWindowExW");

            let factory2: IDXGIFactory2 = factory4.cast().expect("IDXGIFactory2");
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: 1280,
                Height: 720,
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 3,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                ..Default::default()
            };

            // When MFG-Unlocker XeMFG standalone is active, xefg::swap_chain must yield
            // to the plain CreateSwapChainForHwnd call so MFG-Unlocker takes it over.
            assert!(
                swap_chain(&factory2, &device, &queue, hwnd, &desc).is_none(),
                "xefg::swap_chain must return None when mfg_standalone() is active"
            );

            let swap_chain: IDXGISwapChain3 = factory2
                .CreateSwapChainForHwnd(&queue, hwnd, &desc, None, None)
                .expect("CreateSwapChainForHwnd")
                .cast()
                .expect("IDXGISwapChain3");

            // Load libxess.dll and dispatch real XeSS Super Resolution frames so
            // MFG-Unlocker's HookXess captures depth + motion vectors and actually
            // generates 3x/4x frames on the AMD GPU.
            use windows::Win32::Graphics::Direct3D12::{
                D3D12_COMMAND_LIST_TYPE_DIRECT as LIST_DIRECT, D3D12_FENCE_FLAG_NONE,
                D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT,
                D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_FLAG_NONE,
                D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS, ID3D12CommandAllocator, ID3D12Fence,
            };
            use windows::Win32::Graphics::Dxgi::Common::{
                DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_R16G16_FLOAT, DXGI_FORMAT_R32_FLOAT,
            };
            use windows_sys::Win32::System::LibraryLoader::{
                GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW,
            };

            let xess_dir = resolve_xess_dir().expect("xess dir");
            let xess_dll_path = format!("{}\\libxess.dll", xess_dir.display());
            let xess_wide: Vec<u16> = xess_dll_path.encode_utf16().chain([0]).collect();
            let xess_mod = LoadLibraryExW(xess_wide.as_ptr(), null_mut(), LOAD_WITH_ALTERED_SEARCH_PATH);
            assert!(!xess_mod.is_null(), "LoadLibraryExW libxess.dll failed");

            // Give MFG-Unlocker's worker a brief moment to discover and hook libxess.dll.
            std::thread::sleep(std::time::Duration::from_millis(600));

            #[repr(C)]
            struct XessInitParams {
                output: [u32; 2],
                quality: i32,
                flags: u32,
                creation_node_mask: u32,
                visible_node_mask: u32,
                temp_buffer_heap: *mut c_void,
                buffer_heap_offset: u64,
                temp_texture_heap: *mut c_void,
                texture_heap_offset: u64,
                pipeline_library: *mut c_void,
            }
            #[repr(C)]
            struct XessExecParams {
                color: *mut c_void,
                velocity: *mut c_void,
                depth: *mut c_void,
                exposure_scale: *mut c_void,
                responsive_mask: *mut c_void,
                output: *mut c_void,
                jitter: [f32; 2],
                exposure: f32,
                reset_history: u32,
                input: [u32; 2],
                color_base: [u32; 2],
                velocity_base: [u32; 2],
                depth_base: [u32; 2],
                responsive_mask_base: [u32; 2],
                reserved0: [u32; 2],
                output_base: [u32; 2],
                descriptor_heap: *mut c_void,
                descriptor_heap_offset: u32,
            }

            let xess_create: unsafe extern "C" fn(*mut c_void, *mut Handle) -> i32 =
                std::mem::transmute(GetProcAddress(xess_mod, c"xessD3D12CreateContext".as_ptr().cast()).unwrap());
            let xess_init: unsafe extern "C" fn(Handle, *const XessInitParams) -> i32 =
                std::mem::transmute(GetProcAddress(xess_mod, c"xessD3D12Init".as_ptr().cast()).unwrap());
            let xess_exec: unsafe extern "C" fn(Handle, *mut c_void, *const XessExecParams) -> i32 =
                std::mem::transmute(GetProcAddress(xess_mod, c"xessD3D12Execute".as_ptr().cast()).unwrap());

            let mut xess_ctx = null_mut();
            assert_eq!(xess_create(device.as_raw(), &mut xess_ctx), 0);
            let init_params = XessInitParams {
                output: [1280, 720],
                quality: 102, // Quality
                flags: 1 << 1, // INVERTED_DEPTH
                creation_node_mask: 0,
                visible_node_mask: 0,
                temp_buffer_heap: null_mut(),
                buffer_heap_offset: 0,
                temp_texture_heap: null_mut(),
                texture_heap_offset: 0,
                pipeline_library: null_mut(),
            };
            assert_eq!(xess_init(xess_ctx, &init_params), 0);

            let make_tex = |w: u32, h: u32, fmt, flags, state| -> ID3D12Resource {
                let mut res: Option<ID3D12Resource> = None;
                let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
                let rdesc = D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                    Width: u64::from(w),
                    Height: h,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    Format: fmt,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Flags: flags,
                    ..Default::default()
                };
                device
                    .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &rdesc, state, None, &mut res)
                    .expect("CreateCommittedResource");
                res.unwrap()
            };

            let color = make_tex(854, 480, DXGI_FORMAT_R16G16B16A16_FLOAT, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE);
            let velocity = make_tex(854, 480, DXGI_FORMAT_R16G16_FLOAT, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE);
            let depth = make_tex(854, 480, DXGI_FORMAT_R32_FLOAT, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE);
            let output = make_tex(1280, 720, DXGI_FORMAT_R16G16B16A16_FLOAT, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);

            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(LIST_DIRECT).expect("allocator");
            let cmd_list: ID3D12GraphicsCommandList = device.CreateCommandList(0, LIST_DIRECT, &allocator, None).expect("list");
            let _ = cmd_list.Close();
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("fence");

            for frame in 1u64..=12 {
                allocator.Reset().expect("reset alloc");
                cmd_list.Reset(&allocator, None).expect("reset list");
                let exec_params = XessExecParams {
                    color: color.as_raw(),
                    velocity: velocity.as_raw(),
                    depth: depth.as_raw(),
                    exposure_scale: null_mut(),
                    responsive_mask: null_mut(),
                    output: output.as_raw(),
                    jitter: [0.0, 0.0],
                    exposure: 1.0,
                    reset_history: u32::from(frame == 1),
                    input: [854, 480],
                    color_base: [0, 0],
                    velocity_base: [0, 0],
                    depth_base: [0, 0],
                    responsive_mask_base: [0, 0],
                    reserved0: [0, 0],
                    output_base: [0, 0],
                    descriptor_heap: null_mut(),
                    descriptor_heap_offset: 0,
                };
                assert_eq!(xess_exec(xess_ctx, cmd_list.as_raw(), &exec_params), 0);
                cmd_list.Close().expect("close list");
                let lists = [Some(cmd_list.cast().unwrap())];
                queue.ExecuteCommandLists(&lists);
                let _ = swap_chain.Present(0, windows::Win32::Graphics::Dxgi::DXGI_PRESENT(0));
                queue.Signal(&fence, frame).expect("signal");
                while fence.GetCompletedValue() < frame {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
            }
            assert_eq!(status(), Some(("MFG-Unlocker".to_owned(), asked())));
            std::thread::sleep(std::time::Duration::from_millis(300));
            let _ = DestroyWindow(hwnd);
        }
    }

    /// Live hardware test reproducing VODKA's exact startup sequence with FSR
    /// (`ffx::prepare` -> `api.create` -> `api.dispatch` + `Present`) on AMD GPU.
    #[test]
    #[ignore = "requires a real D3D12 GPU, MFGUnlocker.dll, XeSS SDK, and FSR SDK"]
    fn live_gpu_amd_fsr_xemfg_standalone_probe() {
        use windows::Win32::Graphics::Direct3D12::{
            D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_FENCE_FLAG_NONE, D3D12_HEAP_FLAG_NONE,
            D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT,
            D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            D3D12_RESOURCE_FLAG_NONE,
            ID3D12CommandAllocator, ID3D12Fence,
        };
        use windows::Win32::Graphics::Dxgi::Common::{
            DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_R16G16_FLOAT, DXGI_FORMAT_R32_FLOAT,
            DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC,
        };
        use windows::Win32::Graphics::Dxgi::{
            CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, DXGI_SWAP_EFFECT_FLIP_DISCARD,
            DXGI_USAGE_RENDER_TARGET_OUTPUT,
        };
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, WS_OVERLAPPEDWINDOW,
        };
        use windows::core::w;

        assert!(asked() >= 3, "set LARP_XESS_FG=3 or 4 before running this test");

        // Exact order of `vodka.exe` startup:
        // 1. crate::host::host() creates D3D12 device (and runs prepare_mfg_unlocker())
        let host = crate::host::host().expect("host device");
        assert!(mfg_standalone(), "host() must arm mfg_standalone()");
        // 2. crate::fsr::prepare() loads amd_fidelityfx_loader_dx12.dll and caches ffx::api()
        let fsr_line = crate::fsr::prepare().expect("fsr::prepare()");
        eprintln!("fsr::prepare -> {fsr_line}");
        let api = crate::ffx::api().expect("ffx::api()");

        unsafe {
            let hwnd = CreateWindowExW(
                Default::default(),
                w!("STATIC"),
                w!("VODKA AMD FSR + XeMFG Standalone Test"),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                1280,
                720,
                None,
                None,
                None,
                None,
            )
            .expect("CreateWindowExW");

            let factory2: IDXGIFactory2 =
                CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).expect("CreateDXGIFactory2");
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: 1280,
                Height: 720,
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 3,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                ..Default::default()
            };
            let queue: ID3D12CommandQueue = host
                .device
                .CreateCommandQueue(&windows::Win32::Graphics::Direct3D12::D3D12_COMMAND_QUEUE_DESC {
                    Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                    ..Default::default()
                })
                .expect("CreateCommandQueue");
            let swap_chain: IDXGISwapChain3 = factory2
                .CreateSwapChainForHwnd(&queue, hwnd, &desc, None, None)
                .expect("CreateSwapChainForHwnd")
                .cast()
                .expect("IDXGISwapChain3");

            #[repr(C)]
            struct CreateUpscale {
                header: crate::ffx::Header,
                flags: u32,
                max_render: [u32; 2],
                max_upscale: [u32; 2],
                message: *const c_void,
            }
            #[repr(C)]
            struct DispatchUpscale {
                header: crate::ffx::Header,
                command_list: *mut c_void,
                resources: [crate::ffx::Resource; 7],
                jitter: [f32; 2],
                vectors_scale: [f32; 2],
                render: [u32; 2],
                upscale: [u32; 2],
                sharpen: u8,
                sharpness: f32,
                frame_ms: f32,
                pre_exposure: f32,
                reset: u8,
                planes: [f32; 2],
                fov: f32,
                meters: f32,
                flags: u32,
            }

            let mut backend = crate::ffx::backend().expect("ffx backend");
            let mut create = CreateUpscale {
                header: crate::ffx::Header {
                    kind: crate::ffx::CREATE_UPSCALE,
                    next: &mut backend.header,
                },
                flags: 0x29, // HDR | DEPTH_INVERTED | AUTO_EXPOSURE (same as game)
                max_render: [854, 480],
                max_upscale: [1280, 720],
                message: null(),
            };
            let mut ffx_ctx: crate::ffx::Context = null_mut();
            assert_eq!((api.create)(&mut ffx_ctx, &mut create.header, null()), crate::ffx::OK);

            use windows::Win32::Graphics::Direct3D12::{
                D3D12_BARRIER_LAYOUT_SHADER_RESOURCE, D3D12_BARRIER_LAYOUT_UNORDERED_ACCESS,
                D3D12_RESOURCE_DESC1, ID3D12Device10,
            };
            let device10: ID3D12Device10 = host.device.cast().expect("ID3D12Device10");
            let make_eb_tex = |w: u32, h: u32, fmt, flags, layout| -> ID3D12Resource {
                let mut res: Option<ID3D12Resource> = None;
                let heap = D3D12_HEAP_PROPERTIES {
                    Type: D3D12_HEAP_TYPE_DEFAULT,
                    ..Default::default()
                };
                let rdesc = D3D12_RESOURCE_DESC1 {
                    Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                    Width: u64::from(w),
                    Height: h,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    Format: fmt,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Flags: flags,
                    ..Default::default()
                };
                device10
                    .CreateCommittedResource3(
                        &heap,
                        D3D12_HEAP_FLAG_NONE,
                        &rdesc,
                        layout,
                        None,
                        None,
                        None,
                        &mut res,
                    )
                    .expect("CreateCommittedResource3");
                res.unwrap()
            };

            let color = make_eb_tex(854, 480, DXGI_FORMAT_R16G16B16A16_FLOAT, D3D12_RESOURCE_FLAG_NONE, D3D12_BARRIER_LAYOUT_SHADER_RESOURCE);
            let depth = make_eb_tex(854, 480, DXGI_FORMAT_R32_FLOAT, D3D12_RESOURCE_FLAG_NONE, D3D12_BARRIER_LAYOUT_SHADER_RESOURCE);
            let velocity = make_eb_tex(854, 480, DXGI_FORMAT_R16G16_FLOAT, D3D12_RESOURCE_FLAG_NONE, D3D12_BARRIER_LAYOUT_SHADER_RESOURCE);
            let output = make_eb_tex(
                1280,
                720,
                DXGI_FORMAT_R16G16B16A16_FLOAT,
                D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                D3D12_BARRIER_LAYOUT_UNORDERED_ACCESS,
            );

            // Simulate a combined 3-bit title read mask (COMPUTE_READ | PIXEL_READ | COPY_SRC = 0x1C)
            // normalized through the same rule as fsr.rs!
            let combined_title_state = (1 << 2) | (1 << 3) | (1 << 4);
            let norm_state = crate::ffx::STATE_PIXEL_COMPUTE_READ;
            assert_eq!(combined_title_state, 0x1C);

            let allocator: ID3D12CommandAllocator = host
                .device
                .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
                .expect("allocator");
            let cmd_list: ID3D12GraphicsCommandList = host
                .device
                .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)
                .expect("list");
            let _ = cmd_list.Close();
            let fence: ID3D12Fence = host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("fence");

            for frame in 1u64..=12 {
                allocator.Reset().expect("reset alloc");
                cmd_list.Reset(&allocator, None).expect("reset list");
                let mut resources = [crate::ffx::Resource::NONE; 7];
                resources[0] = crate::ffx::resource(&color, norm_state);
                resources[1] = crate::ffx::resource(&depth, norm_state);
                resources[2] = crate::ffx::resource(&velocity, norm_state);
                resources[6] = crate::ffx::resource(&output, crate::ffx::STATE_UNORDERED_ACCESS);
                let mut wrapped = XemfgListAdapter::boxed(cmd_list.as_raw());
                let dispatch = DispatchUpscale {
                    header: crate::ffx::Header::new(crate::ffx::DISPATCH_UPSCALE),
                    command_list: wrapped.as_raw(),
                    resources,
                    jitter: [0.0, 0.0],
                    vectors_scale: [-854.0, -480.0],
                    render: [854, 480],
                    upscale: [1280, 720],
                    sharpen: 0,
                    sharpness: 0.0,
                    frame_ms: 16.6,
                    pre_exposure: 1.0,
                    reset: u8::from(frame == 1),
                    planes: [10000.0, 0.1],
                    fov: 1.0,
                    meters: 1.0,
                    flags: 0,
                };
                assert_eq!((api.dispatch)(&mut ffx_ctx, &dispatch.header), crate::ffx::OK);
                cmd_list.Close().expect("close list");
                let lists = [Some(cmd_list.cast().unwrap())];
                queue.ExecuteCommandLists(&lists);
                let _ = swap_chain.Present(0, windows::Win32::Graphics::Dxgi::DXGI_PRESENT(0));
                queue.Signal(&fence, frame).expect("signal");
                while fence.GetCompletedValue() < frame {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                drop(wrapped);
                std::thread::sleep(std::time::Duration::from_millis(100));
            }

            let live = read_mfg_live_status().expect("shared memory live status");
            assert!(live.standalone && live.generating, "live={live:?}");
            assert_eq!(live.active_frames, asked());
            assert_eq!(status(), Some(("MFG-Unlocker".to_owned(), asked())));

            // Switch live via F10 path (`dlssfg::ask(5)` -> 6x) and pump frames (~1.2s)
            // to confirm F9 `status()` and shared-memory status update to 6x in-place!
            crate::dlssfg::ask(5);
            std::thread::sleep(std::time::Duration::from_millis(250));
            for frame in 13u64..=25 {
                allocator.Reset().expect("reset alloc");
                cmd_list.Reset(&allocator, None).expect("reset list");
                let mut resources = [crate::ffx::Resource::NONE; 7];
                resources[0] = crate::ffx::resource(&color, norm_state);
                resources[1] = crate::ffx::resource(&depth, norm_state);
                resources[2] = crate::ffx::resource(&velocity, norm_state);
                resources[6] = crate::ffx::resource(&output, crate::ffx::STATE_UNORDERED_ACCESS);
                let mut wrapped = XemfgListAdapter::boxed(cmd_list.as_raw());
                let dispatch = DispatchUpscale {
                    header: crate::ffx::Header::new(crate::ffx::DISPATCH_UPSCALE),
                    command_list: wrapped.as_raw(),
                    resources,
                    jitter: [0.0, 0.0],
                    vectors_scale: [-854.0, -480.0],
                    render: [854, 480],
                    upscale: [1280, 720],
                    sharpen: 0,
                    sharpness: 0.0,
                    frame_ms: 16.6,
                    pre_exposure: 1.0,
                    reset: 0,
                    planes: [10000.0, 0.1],
                    fov: 1.0,
                    meters: 1.0,
                    flags: 0,
                };
                assert_eq!((api.dispatch)(&mut ffx_ctx, &dispatch.header), crate::ffx::OK);
                cmd_list.Close().expect("close list");
                let lists = [Some(cmd_list.cast().unwrap())];
                queue.ExecuteCommandLists(&lists);
                let _ = swap_chain.Present(0, windows::Win32::Graphics::Dxgi::DXGI_PRESENT(0));
                queue.Signal(&fence, frame).expect("signal");
                while fence.GetCompletedValue() < frame {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                drop(wrapped);
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            assert_eq!(mfg_configured_multiplier(), Some(6));
            assert_eq!(status(), Some(("MFG-Unlocker".to_owned(), 6)));

            let _ = (api.destroy)(&mut ffx_ctx, null());
            std::thread::sleep(std::time::Duration::from_millis(300));
            let _ = DestroyWindow(hwnd);
        }
    }
}
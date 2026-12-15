//! The mouse turns the camera through the game's own camera requests, not a pretend stick.
//!
//! **Movement in.** On Windows, a dedicated `HWND_MESSAGE` thread registers raw mouse input
//! (`RIDEV_INPUTSINK`) and drains `WM_INPUT` with `GetRawInputData` (resolved from user32, or
//! win32u) into an atomic `(dx, dy)` accumulator, decoupled from the game window's message pump
//! and compatible with hosts that start their own raw-input thread. The game window subclass
//! remains as an automatic fallback if raw mouse input arrives there instead. Only relative
//! movement counts. The host must not also turn the mouse into a controller stick.
//!
//! **Camera out.** The gameplay camera director's "relative heading / pitch" (camera vs. the
//! player or vehicle it follows), radians, as the script commands for the gameplay camera's
//! relative heading and pitch use them:
//! * `0x14422C810` / `0x14422C950`: read heading / pitch (the natives behind handlers
//!   `0x143CD1F00` / `0x143CD1F60`), from the camera's frame;
//! * `0x14422CE20` / `0x14422CFC0`: request heading / pitch `(angle, rate, flag)`, as the native
//!   at `0x143CE3DB0` does with `(angle, 0, 0)`; the director applies the request on its next update.
//!
//! Each frame with movement: heading += -dx * k, pitch += -dy * k (k from the sensitivities; zoomed
//! aim scales by the field of view). The log reports per second what was asked and what the camera
//! did, so a request the game ignores shows at once.
//!
//! While the weapon wheel is held, the mouse instead points into the wheel (the wheel's stick
//! actions, as the pad's right stick would).

use core::sync::atomic::{AtomicU64, Ordering};

/// Two `i32` mouse counters packed into one `AtomicU64` so `(dx, dy)` are always accumulated and
/// drained as an indivisible pair without diagonal tearing.
pub(crate) struct AtomicPair(AtomicU64);

impl AtomicPair {
    pub const fn new() -> Self {
        Self(AtomicU64::new(0))
    }

    #[inline]
    fn pack(dx: i32, dy: i32) -> u64 {
        u64::from(dx as u32) | (u64::from(dy as u32) << 32)
    }

    #[inline]
    fn unpack(bits: u64) -> (i32, i32) {
        (bits as u32 as i32, (bits >> 32) as u32 as i32)
    }

    pub fn add(&self, dx: i32, dy: i32) {
        if dx == 0 && dy == 0 {
            return;
        }
        let mut cur = self.0.load(Ordering::Relaxed);
        loop {
            let (cx, cy) = Self::unpack(cur);
            let next = Self::pack(cx.wrapping_add(dx), cy.wrapping_add(dy));
            match self.0.compare_exchange_weak(cur, next, Ordering::Release, Ordering::Relaxed) {
                Ok(_) => return,
                Err(actual) => cur = actual,
            }
        }
    }

    pub fn set(&self, dx: i32, dy: i32) {
        self.0.store(Self::pack(dx, dy), Ordering::Release);
    }

    pub fn peek(&self) -> (i32, i32) {
        Self::unpack(self.0.load(Ordering::Acquire))
    }

    pub fn take(&self) -> (i32, i32) {
        Self::unpack(self.0.swap(0, Ordering::AcqRel))
    }

    pub fn clear(&self) {
        self.0.store(0, Ordering::Relaxed);
    }
}

/// Whether a secondary camera look block should reuse the latched mouse delta from the primary
/// camera in the same engine tick (or within 1.5 ms when `engine_ms` is unavailable).
#[inline]
pub(crate) fn share_latched(last_block: usize, block: usize, dt_us: u64, last_ms: u32, engine_ms: u32) -> bool {
    if last_block == 0 || block == last_block {
        return false;
    }
    dt_us < 1_500 || (engine_ms != 0 && engine_ms == last_ms && dt_us < 50_000)
}

#[cfg(not(test))]
pub use imp::*;

#[cfg(not(test))]
mod imp {
use super::{AtomicPair, share_latched};
use core::ffi::c_void;
use core::sync::atomic::{AtomicBool, AtomicI32, AtomicIsize, AtomicU32, AtomicU64, AtomicU8, AtomicUsize, Ordering};

const HEADING_GET: usize = 0x0422_C810;
const PITCH_GET: usize = 0x0422_C950;
const HEADING_SET: usize = 0x0422_CE20;
const PITCH_SET: usize = 0x0422_CFC0;
const PROLOGUES: [(usize, [u8; 9]); 4] = [
    (HEADING_GET, [0x56, 0x57, 0x48, 0x81, 0xEC, 0x88, 0x00, 0x00, 0x00]),
    (PITCH_GET, [0x56, 0x48, 0x83, 0xEC, 0x60, 0xC5, 0x78, 0x29, 0x4C]),
    (HEADING_SET, [0x53, 0x48, 0x83, 0xEC, 0x40, 0xC5, 0xF8, 0x29, 0x7C]),
    (PITCH_SET, [0x53, 0x48, 0x83, 0xEC, 0x40, 0xC5, 0xF8, 0x29, 0x7C]),
];

/// Radians per mouse count at sensitivity 1 (0.04 degrees: about 32 degrees per inch at 800 dpi).
pub const RADIANS_PER_COUNT: f32 = 0.0007;
const PITCH_LIMIT: f32 = 1.45;
/// The game's frame counter (`0x14A95835C`): camera requests are stamped with it and count only
/// for that frame (`0x140347F40` checks the stamps).
const FRAME_COUNTER: usize = 0x0A95_835C;

/// The game's frame number.
///
/// # Safety
/// The mapped supported image at `base`.
pub unsafe fn frame(base: usize) -> u32 {
    core::ptr::read_volatile((base + FRAME_COUNTER) as *const u32)
}

static RAW_DELTA: AtomicPair = AtomicPair::new();
static RAW_EVENTS: AtomicI32 = AtomicI32::new(0);
/// Diagnostics: WM_INPUT messages seen, reads that failed (and the last return), absolute events.
pub static SEEN: AtomicI32 = AtomicI32::new(0);
pub static FAILED: AtomicI32 = AtomicI32::new(0);
pub static LAST_FAIL: AtomicI32 = AtomicI32::new(0);
pub static ABSOLUTE: AtomicI32 = AtomicI32::new(0);
static GET_RAW: AtomicUsize = AtomicUsize::new(0);

/// Dedicated `HWND_MESSAGE` raw-input thread state:
/// 0 = not started, 1 = starting, 2 = active, 3 = failed (main-window fallback).
static RAW_THREAD_STATE: AtomicU8 = AtomicU8::new(0);
static RAW_THREAD_HWND: AtomicIsize = AtomicIsize::new(0);
static RAW_FOCUSED: AtomicBool = AtomicBool::new(false);
static RAW_THREAD_EVENTS: AtomicI32 = AtomicI32::new(0);
static REREGISTER_ATTEMPTS: AtomicU32 = AtomicU32::new(0);
static LAST_REREGISTER_MS: AtomicU64 = AtomicU64::new(0);
const WM_APP_REREGISTER: u32 = host::os::WM_APP + 1;

pub const WM_INPUT: u32 = 0x00FF;
const RID_INPUT: u32 = 0x1000_0003;
const RIM_TYPEMOUSE: u32 = 0;
const MOUSE_MOVE_ABSOLUTE: u16 = 1;

/// Updates whether the game window currently has input focus. Clears buffered mouse counts on
/// focus loss so movement while Alt-Tabbed never leaks back into the game.
pub fn set_focused(focused: bool) {
    let was = RAW_FOCUSED.swap(focused, Ordering::Relaxed);
    if was && !focused {
        RAW_DELTA.clear();
    }
}

/// Returns `(state, thread_events)` where state is 0=idle, 1=starting, 2=active, 3=fallback.
pub fn raw_thread_status() -> (u8, i32) {
    (RAW_THREAD_STATE.load(Ordering::Acquire), RAW_THREAD_EVENTS.load(Ordering::Relaxed))
}

unsafe extern "system" fn raw_wndproc(hwnd: host::os::Hwnd, msg: u32, wparam: usize, lparam: isize) -> isize {
    if msg == WM_INPUT {
        if RAW_FOCUSED.load(Ordering::Relaxed) {
            on_raw_input(lparam);
            RAW_THREAD_EVENTS.fetch_add(1, Ordering::Relaxed);
        }
        // Win32 requires DefWindowProcW on WM_INPUT so the system releases the input buffer.
        return host::os::def_window_proc(hwnd, msg, wparam, lparam);
    }
    if msg == WM_APP_REREGISTER {
        let _ = host::os::register_raw_mouse_input(hwnd, host::os::RIDEV_INPUTSINK);
        return 0;
    }
    host::os::def_window_proc(hwnd, msg, wparam, lparam)
}

/// Static NUL-terminated UTF-16 class name: "TruekeysRawMouseInput".
const RAW_CLASS_NAME: [u16; 22] = [
    b'T' as u16, b'r' as u16, b'u' as u16, b'e' as u16, b'k' as u16, b'e' as u16, b'y' as u16, b's' as u16,
    b'R' as u16, b'a' as u16, b'w' as u16, b'M' as u16, b'o' as u16, b'u' as u16, b's' as u16, b'e' as u16,
    b'I' as u16, b'n' as u16, b'p' as u16, b'u' as u16, b't' as u16, 0,
];

unsafe extern "system" fn raw_input_thread_main(_param: usize) -> u32 {
    let _ = host::os::set_current_thread_priority(host::os::THREAD_PRIORITY_ABOVE_NORMAL);
    let h_instance = host::os::current_module_handle();
    let wc = host::os::WndClassExW {
        cb_size: core::mem::size_of::<host::os::WndClassExW>() as u32,
        style: 0,
        lpfn_wnd_proc: raw_wndproc,
        cb_cls_extra: 0,
        cb_wnd_extra: 0,
        h_instance,
        h_icon: 0,
        h_cursor: 0,
        hbr_background: 0,
        lpsz_menu_name: core::ptr::null(),
        lpsz_class_name: RAW_CLASS_NAME.as_ptr(),
        h_icon_sm: 0,
    };
    if host::os::register_class_ex_w(&wc) == 0 && host::os::last_error() != host::os::ERROR_CLASS_ALREADY_EXISTS {
        RAW_THREAD_STATE.store(3, Ordering::Release);
        return 1;
    }
    let hwnd = host::os::create_message_window(RAW_CLASS_NAME.as_ptr(), h_instance);
    if hwnd.is_null() {
        RAW_THREAD_STATE.store(3, Ordering::Release);
        return 2;
    }
    if !host::os::register_raw_mouse_input(hwnd, host::os::RIDEV_INPUTSINK) {
        RAW_THREAD_STATE.store(3, Ordering::Release);
        return 3;
    }
    RAW_THREAD_HWND.store(hwnd as isize, Ordering::Release);
    RAW_THREAD_STATE.store(2, Ordering::Release);
    let mut msg = host::os::Msg {
        hwnd: core::ptr::null_mut(),
        message: 0,
        wparam: 0,
        lparam: 0,
        time: 0,
        pt_x: 0,
        pt_y: 0,
    };
    while host::os::get_message_w(&mut msg, hwnd) > 0 {
        host::os::dispatch_message_w(&msg);
    }
    RAW_THREAD_HWND.store(0, Ordering::Release);
    RAW_THREAD_STATE.store(3, Ordering::Release);
    0
}

/// Spawns the dedicated `HWND_MESSAGE` raw-input thread once so mouse `WM_INPUT` is drained
/// without waiting for the game window's message pump and works on hosts that start their own
/// raw-input thread (VODKA, bandaid, LarpCeption).
pub fn start_raw_input_thread() {
    if host::native::on() || GET_RAW.load(Ordering::Acquire) == 0 {
        return;
    }
    if RAW_THREAD_STATE.compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire).is_err() {
        return;
    }
    if !host::os::spawn_thread(raw_input_thread_main, 0) {
        RAW_THREAD_STATE.store(3, Ordering::Release);
    }
}

/// Called from the game window subclass if `WM_INPUT` arrives on the main window instead of the
/// dedicated thread (fallback, or if a host re-registered raw mouse input on the game window).
/// Processes the event immediately and asks the dedicated thread to reclaim raw input (rate-limited).
pub fn on_main_window_raw_input(lparam: isize) {
    on_raw_input(lparam);
    if RAW_THREAD_STATE.load(Ordering::Acquire) == 2 && RAW_FOCUSED.load(Ordering::Relaxed) {
        let now = host::sys::now_ms();
        let prev = LAST_REREGISTER_MS.load(Ordering::Relaxed);
        let attempts = REREGISTER_ATTEMPTS.load(Ordering::Relaxed);
        if attempts < 4 && now.saturating_sub(prev) >= 1000 {
            if LAST_REREGISTER_MS.compare_exchange(prev, now, Ordering::AcqRel, Ordering::Relaxed).is_ok() {
                REREGISTER_ATTEMPTS.fetch_add(1, Ordering::Relaxed);
                let raw_hwnd = RAW_THREAD_HWND.load(Ordering::Acquire) as host::os::Hwnd;
                if !raw_hwnd.is_null() {
                    let _ = host::os::post_message_w(raw_hwnd, WM_APP_REREGISTER, 0, 0);
                }
            }
        }
    }
}

/// Finds `GetRawInputData`. Returns how (for the log).
pub fn resolve_raw_input() -> &'static str {
    if host::native::on() {
        return "from the display server (native host)";
    }
    // The real system modules already loaded in the process (the host's own user32), found
    // through the PEB; the game's own LoadLibrary may go through the host.
    let try_module = |dll: &str, name: &str| -> Option<usize> {
        // SAFETY: walks the loader's module list and a mapped module's export table.
        unsafe {
            let base = host::os::find_module(dll)?;
            host::os::find_export(base, name).map(|f| f as usize)
        }
    };
    let f = try_module("user32.dll", "GetRawInputData")
        .map(|f| (f, "user32 GetRawInputData"))
        .or_else(|| try_module("win32u.dll", "NtUserGetRawInputData").map(|f| (f, "win32u NtUserGetRawInputData")));
    match f {
        Some((addr, how)) => {
            GET_RAW.store(addr, Ordering::Release);
            how
        }
        None => "GetRawInputData not found: no mouse camera",
    }
}

/// Called from the window subclass for `WM_INPUT` (before the host's own handler).
pub fn on_raw_input(lparam: isize) {
    SEEN.fetch_add(1, Ordering::Relaxed);
    let f = GET_RAW.load(Ordering::Acquire);
    if f == 0 {
        return;
    }
    let get: unsafe extern "system" fn(isize, u32, *mut c_void, *mut u32, u32) -> u32 =
        // SAFETY: GetRawInputData's documented signature.
        unsafe { core::mem::transmute(f) };
    let mut buf = [0u64; 8];
    let mut size = 64u32;
    // SAFETY: room for 64 bytes (a mouse RAWINPUT is 48); the header is 24 bytes on x64.
    let got = unsafe { get(lparam, RID_INPUT, buf.as_mut_ptr().cast(), &mut size, 24) };
    if got == u32::MAX || got < 48 {
        FAILED.fetch_add(1, Ordering::Relaxed);
        LAST_FAIL.store(got as i32, Ordering::Relaxed);
        return;
    }
    let b = buf.as_ptr().cast::<u8>();
    // SAFETY: within the 64-byte buffer the system filled.
    unsafe {
        if b.cast::<u32>().read() != RIM_TYPEMOUSE {
            return;
        }
        let flags = b.add(24).cast::<u16>().read_unaligned();
        // usButtonFlags: the downs (RI_MOUSE_*_DOWN), latched for the step (host::os::note_press).
        let buttons = b.add(28).cast::<u16>().read_unaligned();
        for (down, vk) in [(0x0001, 1), (0x0004, 2), (0x0010, 4), (0x0040, 5), (0x0100, 6)] {
            if buttons & down != 0 {
                host::os::note_press(vk);
            }
        }
        if flags & MOUSE_MOVE_ABSOLUTE != 0 {
            ABSOLUTE.fetch_add(1, Ordering::Relaxed);
            return;
        }
        let (dx, dy) = (b.add(36).cast::<i32>().read_unaligned(), b.add(40).cast::<i32>().read_unaligned());
        add_counts(dx, dy);
    }
    RAW_EVENTS.fetch_add(1, Ordering::Relaxed);
}

/// Mouse movement, in counts.
pub fn add_counts(dx: i32, dy: i32) {
    RAW_DELTA.add(dx, dy);
    if dx != 0 || dy != 0 {
        note_mouse_move();
    }
}

/// Mouse counts since the last call.
pub fn take() -> (i32, i32) {
    RAW_DELTA.take()
}

pub fn raw_events() -> i32 {
    RAW_EVENTS.load(Ordering::Relaxed)
}

/// Whether the four camera functions are the stock ones.
pub fn check(base: usize) -> bool {
    PROLOGUES.iter().all(|(rva, bytes)| {
        // SAFETY: inside the mapped game image's code.
        let have = unsafe { core::slice::from_raw_parts((base + rva) as *const u8, bytes.len()) };
        have == bytes
    })
}

/// The camera's heading and pitch relative to what it follows, radians.
///
/// # Safety
/// The game thread (as a script native would run), after [`check`].
pub unsafe fn relative(base: usize) -> (f32, f32) {
    let h: unsafe extern "system" fn() -> f32 = core::mem::transmute(base + HEADING_GET);
    let p: unsafe extern "system" fn() -> f32 = core::mem::transmute(base + PITCH_GET);
    (h(), p())
}

fn wrap(a: f32) -> f32 {
    let two_pi = core::f32::consts::TAU;
    let mut a = a;
    let mut n = 0;
    while a > core::f32::consts::PI && n < 8 {
        a -= two_pi;
        n += 1;
    }
    while a < -core::f32::consts::PI && n < 16 {
        a += two_pi;
        n += 1;
    }
    a
}

/// Asks the camera for heading / pitch (radians, relative). Returns what was asked.
///
/// # Safety
/// As [`relative`].
pub unsafe fn turn(base: usize, heading: f32, pitch: f32, dh: f32, dp: f32) -> (f32, f32) {
    let set_h: unsafe extern "system" fn(f32, f32, u32) = core::mem::transmute(base + HEADING_SET);
    let set_p: unsafe extern "system" fn(f32, f32, u32) = core::mem::transmute(base + PITCH_SET);
    let h = wrap(heading + dh);
    let p = (pitch + dp).clamp(-PITCH_LIMIT, PITCH_LIMIT);
    if dh != 0.0 {
        set_h(h, 0.0, 0);
    }
    if dp != 0.0 {
        set_p(p, 0.0, 0);
    }
    (h, p)
}

/// Shortest signed angle from `a` to `b`.
pub fn diff(a: f32, b: f32) -> f32 {
    wrap(b - a)
}

// --- Native look --------------------------------------------------------------------------
//
// `0x140E4E3D0(block, flag)` fills a camera's look input block with this frame's heading / pitch
// deltas, radians (`+0x00` / `+0x04`, already scaled by the block's zoom factors `+0x30` /
// `+0x34`); its two callers are the consumer cameras (first person / free cam at 0x143220CD3,
// the orbit aim rig at 0x14420A142). After it returns, the mouse counts since the last block are
// added straight into those deltas, so the camera turns by exactly the mouse inside its own
// update: no request a frame later, nothing relative to the player to go stale, no stick curve.
// Two blocks in one frame (a camera blend) get the same movement. `+0x8C/+0x90/+0x94` mark the
// block as having look input now (the engine's ms clock at 0x14ABBEF40).

const LOOK_PULL: u32 = 0x00E4_E3D0;
const LOOK_PULL_CALLS: [u32; 2] = [0x0322_0CD3, 0x0420_A142];
const ENGINE_TIME_MS: usize = 0x0ABB_EF40;

/// Set by the mod's step: the native look may use the mouse now (not in menus or the wheel).
pub static NATIVE_ON: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
/// Radians per count (f32 bits), sensitivities included; and y inverted.
pub static NATIVE_SCALE: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
pub static NATIVE_INVERT: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
/// Vertical turn speed relative to horizontal (f32 bits; `[mouse] vertical_sensitivity`).
pub static NATIVE_Y_FACTOR: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0x3F80_0000);
/// `[mouse] no_coast`: after each look update, the look block's stick-ramp node (`block + 0x340`,
/// its accumulators `+0x84 / +0x88 / +0x8C`, from Night6767's notes) is zeroed, so a stick-shaped
/// look input can't keep turning after the input stops. The mouse itself is added after that ramp,
/// so it doesn't coast either way; this is for hosts that also feed the stick.
pub static NO_COAST: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
/// The look block filled last (for the F11 dump).
pub static LAST_BLOCK: AtomicUsize = AtomicUsize::new(0);
static LOOK_BASE: AtomicUsize = AtomicUsize::new(0);
/// The last block given movement: (block, when us, engine ms, dx, dy).
static LATCH_BLOCK: AtomicUsize = AtomicUsize::new(0);
static LATCH_US: AtomicU64 = AtomicU64::new(0);
static LATCH_ENGINE_MS: AtomicU32 = AtomicU32::new(0);
static LATCH_DELTA: AtomicPair = AtomicPair::new();
/// Report: blocks seen, counts used, radians added (f32 bits, x1000 as i32 to keep it atomic).
pub static LOOK_CALLS_SEEN: AtomicI32 = AtomicI32::new(0);
pub static LOOK_DX: AtomicI32 = AtomicI32::new(0);
pub static LOOK_DY: AtomicI32 = AtomicI32::new(0);
pub static LOOK_MRAD_H: AtomicI32 = AtomicI32::new(0);
pub static LOOK_MRAD_P: AtomicI32 = AtomicI32::new(0);

/// The look function's first 18 bytes as the supported build has them (whole instructions, none
/// relative to where they sit: register pushes, the stack frame, two vmovaps to the stack).
const LOOK_HEAD: [u8; 18] = [0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x58, 0xC5, 0x78, 0x29, 0x44, 0x24, 0x40];
/// The bytes after them, checked so a hook longer than the copied head is noticed.
const LOOK_NEXT: [u8; 6] = [0xC5, 0xF8, 0x29, 0x7C, 0x24, 0x30];
/// The stock look function reached past any hook on its entry: the head copied, then a jump back
/// to the rest (0 = not made). A host's own mouse camera hooked there (larp's direct camera) would
/// otherwise add its turn to the plug-in's; through this it doesn't while the plug-in is on.
static BYPASS: AtomicUsize = AtomicUsize::new(0);
/// The step: go past hooks now (the plug-in on with camera = native); else the hooked entry, so the
/// host's camera works again with the plug-in off.
pub static BYPASS_ON: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Makes the bypass. Returns what the look function's entry holds: Ok(true) another hook (now
/// bypassed), Ok(false) the stock code; Err if the bytes after the head aren't the build's.
pub fn make_bypass(base: usize) -> Result<bool, &'static str> {
    let entry = base + LOOK_PULL as usize;
    // SAFETY: the supported build's code, mapped.
    let (head, next) = unsafe {
        (core::slice::from_raw_parts(entry as *const u8, LOOK_HEAD.len()), core::slice::from_raw_parts((entry + LOOK_HEAD.len()) as *const u8, LOOK_NEXT.len()))
    };
    if next != LOOK_NEXT {
        return Err("the look function differs past its first 18 bytes");
    }
    let hooked = head != LOOK_HEAD;
    let alloc = host::win::VIRTUAL_ALLOC.get();
    if alloc == 0 {
        return Err("no VirtualAlloc");
    }
    // SAFETY: VirtualAlloc(NULL, 4096, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE), written, then made
    // execute-read (no page stays writable and executable; anti-virus scanners flag that). Without
    // VirtualProtect, or if it refuses, the page is made as before: execute-read-write. The page is
    // ours and never freed (a camera may be inside it).
    unsafe {
        let valloc = core::mem::transmute::<usize, extern "system" fn(usize, usize, u32, u32) -> usize>(alloc);
        let vp = host::win::VIRTUAL_PROTECT.get();
        let mut p = if vp != 0 { valloc(0, 4096, 0x3000, 0x04) } else { 0 };
        let mut sealed = p != 0;
        if p == 0 {
            p = valloc(0, 4096, 0x3000, 0x40);
        }
        if p == 0 {
            return Err("VirtualAlloc failed");
        }
        let code = p as *mut u8;
        core::ptr::copy_nonoverlapping(LOOK_HEAD.as_ptr(), code, LOOK_HEAD.len());
        let jmp = code.add(LOOK_HEAD.len());
        core::ptr::copy_nonoverlapping([0xFFu8, 0x25, 0, 0, 0, 0].as_ptr(), jmp, 6);
        (jmp.add(6) as *mut u64).write_unaligned((entry + LOOK_HEAD.len()) as u64);
        if sealed {
            let protect: extern "system" fn(usize, usize, u32, *mut u32) -> i32 = core::mem::transmute(vp);
            let mut old = 0u32;
            // PAGE_EXECUTE_READ; else PAGE_EXECUTE_READWRITE, as the page used to be.
            sealed = protect(p, 4096, 0x20, &mut old) != 0 || protect(p, 4096, 0x40, &mut old) != 0;
            if !sealed {
                return Err("VirtualProtect refused the bypass page");
            }
        }
        let (fic, gcp) = (host::win::FLUSH_INSTRUCTION_CACHE.get(), host::win::GET_CURRENT_PROCESS.get());
        if fic != 0 && gcp != 0 {
            let process: extern "system" fn() -> usize = core::mem::transmute(gcp);
            let flush: extern "system" fn(usize, usize, usize) -> i32 = core::mem::transmute(fic);
            flush(process(), p, LOOK_HEAD.len() + 14);
        }
        BYPASS.store(p, Ordering::Release);
    }
    Ok(hooked)
}

unsafe extern "system" fn look_pull(block: usize, flag: usize) -> u64 {
    let base = LOOK_BASE.load(Ordering::Relaxed);
    let bypass = BYPASS.load(Ordering::Acquire);
    let to = if bypass != 0 && BYPASS_ON.load(Ordering::Relaxed) { bypass } else { base + LOOK_PULL as usize };
    let orig: unsafe extern "system" fn(usize, usize) -> u64 = core::mem::transmute(to);
    let r = orig(block, flag);
    if block < 0x10000 || block & 3 != 0 {
        return r;
    }
    // The mod's step, when the pad update doesn't run it: it gathers the mouse counts taken below.
    crate::hooks::fallback_frame();
    LOOK_CALLS_SEEN.fetch_add(1, Ordering::Relaxed);
    LAST_BLOCK.store(block, Ordering::Relaxed);
    if NO_COAST.load(Ordering::Relaxed) {
        // Only when all three read as plain numbers (the layout is as noted).
        let ramp = (block + 0x340 + 0x84) as *mut f32;
        let v = [ramp.read_unaligned(), ramp.add(1).read_unaligned(), ramp.add(2).read_unaligned()];
        if v.iter().all(|x| x.is_finite() && x.abs() < 1.0e6) {
            for i in 0..3 {
                ramp.add(i).write_unaligned(0.0);
            }
        }
    }
    // Off (menus, the weapon wheel's pointer): the mod's step has the mouse.
    if !NATIVE_ON.load(Ordering::Relaxed) {
        return r;
    }
    let now = host::sys::now_us();
    let engine_ms = core::ptr::read_volatile((base + ENGINE_TIME_MS) as *const u32);
    let last_us = LATCH_US.load(Ordering::Relaxed);
    let last_block = LATCH_BLOCK.load(Ordering::Relaxed);
    let last_ms = LATCH_ENGINE_MS.load(Ordering::Relaxed);
    let dt = now.saturating_sub(last_us);
    let (dx, dy) = if share_latched(last_block, block, dt, last_ms, engine_ms) {
        LATCH_DELTA.peek()
    } else {
        // Counts gathered while no camera asked (a pause, a cutscene) are dropped, not turned
        // into a jump.
        let (dx, dy) = take();
        let (dx, dy) = if dt > 250_000 { (0, 0) } else { (dx, dy) };
        LATCH_BLOCK.store(block, Ordering::Relaxed);
        LATCH_US.store(now, Ordering::Relaxed);
        LATCH_ENGINE_MS.store(engine_ms, Ordering::Relaxed);
        LATCH_DELTA.set(dx, dy);
        LOOK_DX.fetch_add(dx, Ordering::Relaxed);
        LOOK_DY.fetch_add(dy, Ordering::Relaxed);
        (dx, dy)
    };
    if dx == 0 && dy == 0 {
        return r;
    }
    let scale = f32::from_bits(NATIVE_SCALE.load(Ordering::Relaxed));
    let b = block as *mut u8;
    let zoom = |o: usize| {
        let z = b.add(o).cast::<f32>().read_unaligned();
        if z.is_finite() && (0.02..=2.0).contains(&z) { z } else { 1.0 }
    };
    let ydir = if NATIVE_INVERT.load(Ordering::Relaxed) { 1.0 } else { -1.0 };
    let dh = -(dx as f32) * scale * zoom(0x30);
    let dp = ydir * dy as f32 * scale * zoom(0x34) * f32::from_bits(NATIVE_Y_FACTOR.load(Ordering::Relaxed));
    for (o, d) in [(0usize, dh), (4, dp)] {
        let p = b.add(o).cast::<f32>();
        let cur = p.read_unaligned();
        p.write_unaligned(if cur.is_finite() { cur + d } else { d });
    }
    b.add(0x8C).cast::<f32>().write_unaligned(1.0);
    b.add(0x90).cast::<u32>().write_unaligned(engine_ms);
    b.add(0x94).write(1);
    LOOK_MRAD_H.fetch_add((dh * 1000.0) as i32, Ordering::Relaxed);
    LOOK_MRAD_P.fetch_add((dp * 1000.0) as i32, Ordering::Relaxed);
    r
}

/// The look call sites (redirected through [`look_pull`]).
pub fn look_sites() -> [host::hooks::CallSite; 2] {
    LOOK_PULL_CALLS.map(|call_rva| host::hooks::CallSite { call_rva, original_rva: LOOK_PULL, replacement: look_pull as *const c_void })
}

pub fn set_look_base(base: usize) {
    LOOK_BASE.store(base, Ordering::Release);
}


// --- Vehicle camera auto-center ------------------------------------------------------------
//
// The vehicle follow camera calls its auto-center update at 0x1407C5EE1 (`call 0x140B69900`,
// `rcx` = the auto-center, `dl` = a flag; the result is not used). With `dl` = 0 the update
// springs the camera's heading / pitch back behind the vehicle. `[mouse] vehicle_auto_center`:
// * on: the game's own behaviour;
// * off: in a vehicle the camera stays where the mouse left it;
// * auto: as off for AUTO_CENTER_IDLE_US after the last mouse movement, then the game's.
//
// The auto-center's layout in the supported build: `+0xD8` / `+0xE0` point at the heading / pitch
// it follows, `+0xE8` points at its output (heading, pitch, 0, 0) and `+0xF0` holds a copy;
// four damped springs (0x1C bytes: value, velocity, .., target, .., weight) at `+0x48`, `+0x64`
// (offsets, rest 0), `+0x80` (heading), `+0x9C` (pitch); `+0x178` a blend weight.

const AUTO_CENTER_CALL: u32 = 0x007C_5EE1;
const AUTO_CENTER: u32 = 0x00B6_9900;
/// The auto-center update's first bytes (push rsi/rdi/rbx; sub rsp,0x20; mov rax,[rcx+0xD8]).
const AUTO_CENTER_HEAD: [u8; 14] = [0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x20, 0x48, 0x8B, 0x81, 0xD8, 0x00, 0x00, 0x00];
const AUTO_CENTER_IDLE_US: u64 = 1_500_000;

/// `[mouse] vehicle_auto_center` as the step sets it: 0 on (the game's), 1 off, 2 auto.
pub static AUTO_CENTER_MODE: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);
/// Set by the step: the plug-in is on and the player sits in a vehicle.
pub static IN_VEHICLE: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
/// When the mouse last moved (us; set in [`on_raw_input`]).
static LAST_MOVE_US: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
/// Report: auto-center updates held.
pub static AUTO_CENTER_HELD: AtomicI32 = AtomicI32::new(0);
static AC_BASE: AtomicUsize = AtomicUsize::new(0);

fn note_mouse_move() {
    LAST_MOVE_US.store(host::sys::now_us(), Ordering::Relaxed);
}

fn hold_auto_center() -> bool {
    if !IN_VEHICLE.load(Ordering::Relaxed) {
        return false;
    }
    match AUTO_CENTER_MODE.load(Ordering::Relaxed) {
        1 => true,
        2 => {
            let last = LAST_MOVE_US.load(Ordering::Relaxed);
            last != 0 && host::sys::now_us().saturating_sub(last) < AUTO_CENTER_IDLE_US
        }
        _ => false,
    }
}

fn plain_ptr(p: usize) -> bool {
    p >= 0x1_0000 && p >> 47 == 0 && p & 3 == 0
}

/// Settles a damped spring at `v` (value and target `v`, no velocity, full weight).
unsafe fn settle(spring: *mut u8, v: f32) {
    spring.cast::<f32>().write_unaligned(v);
    spring.add(0x04).cast::<f32>().write_unaligned(0.0);
    spring.add(0x10).cast::<f32>().write_unaligned(v);
    spring.add(0x18).cast::<f32>().write_unaligned(1.0);
}

unsafe extern "system" fn auto_center(ac: usize, flag: u32) -> u64 {
    let base = AC_BASE.load(Ordering::Relaxed);
    let orig: unsafe extern "system" fn(usize, u32) -> u64 = core::mem::transmute(base + AUTO_CENTER as usize);
    // What the camera follows now (before the update moves it back).
    let keep = if flag & 0xFF == 0 && plain_ptr(ac) && hold_auto_center() {
        let (hp, pp) = (((ac + 0xD8) as *const usize).read_unaligned(), ((ac + 0xE0) as *const usize).read_unaligned());
        if plain_ptr(hp) && plain_ptr(pp) {
            let (h, p) = ((hp as *const f32).read_unaligned(), (pp as *const f32).read_unaligned());
            (h.is_finite() && p.is_finite()).then_some((h, p))
        } else {
            None
        }
    } else {
        None
    };
    let r = orig(ac, flag);
    if let Some((h, p)) = keep {
        let out = [h, p, 0.0f32, 0.0];
        let op = ((ac + 0xE8) as *const usize).read_unaligned();
        if plain_ptr(op) {
            (op as *mut [f32; 4]).write_unaligned(out);
        }
        let a = ac as *mut u8;
        a.add(0xF0).cast::<[f32; 4]>().write_unaligned(out);
        settle(a.add(0x48), 0.0);
        settle(a.add(0x64), 0.0);
        settle(a.add(0x80), h);
        settle(a.add(0x9C), p);
        a.add(0x178).cast::<f32>().write_unaligned(0.0);
        AUTO_CENTER_HELD.fetch_add(1, Ordering::Relaxed);
    }
    r
}

/// Whether the auto-center update is the supported build's.
pub fn auto_center_matches(base: usize) -> bool {
    // SAFETY: inside the mapped game image's code.
    let have = unsafe { core::slice::from_raw_parts((base + AUTO_CENTER as usize) as *const u8, AUTO_CENTER_HEAD.len()) };
    have == AUTO_CENTER_HEAD
}

/// The auto-center call site (redirected through [`auto_center`]).
pub fn auto_center_sites(base: usize) -> [host::hooks::CallSite; 1] {
    AC_BASE.store(base, Ordering::Release);
    [host::hooks::CallSite { call_rva: AUTO_CENTER_CALL, original_rva: AUTO_CENTER, replacement: auto_center as *const c_void }]
}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_pair_accumulates_and_drains_signed_deltas_without_carry_leak() {
        let pair = AtomicPair::new();
        pair.add(-1, 5);
        pair.add(-2, -10);
        pair.add(100, 3);
        assert_eq!(pair.peek(), (97, -2));
        assert_eq!(pair.take(), (97, -2));
        assert_eq!(pair.take(), (0, 0));

        pair.set(-42, 17);
        assert_eq!(pair.peek(), (-42, 17));
        pair.clear();
        assert_eq!(pair.peek(), (0, 0));
    }

    #[test]
    fn share_latched_reuses_delta_across_blending_cameras_in_same_engine_tick() {
        // Primary camera or no prior block: never shares.
        assert!(!share_latched(0, 0x1000, 100, 500, 500));
        assert!(!share_latched(0x1000, 0x1000, 100, 500, 500));
        // Secondary block within 1.5 ms always shares even without engine_ms.
        assert!(share_latched(0x1000, 0x2000, 1_499, 0, 0));
        assert!(!share_latched(0x1000, 0x2000, 1_500, 0, 0));
        // Secondary block beyond 1.5 ms shares when still in the same engine tick (< 50 ms).
        assert!(share_latched(0x1000, 0x2000, 12_000, 1000, 1000));
        assert!(!share_latched(0x1000, 0x2000, 50_000, 1000, 1000));
        assert!(!share_latched(0x1000, 0x2000, 12_000, 1000, 1016));
    }
}

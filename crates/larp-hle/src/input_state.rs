//! The state the native input modules share: each module writes its own here
//! and reads the others' here, so no module reads another's internals.
//!
//! The modules then depend on each other one way only (`crate::keymap` <
//! `crate::contextprobe` < `crate::menucursor` < `crate::menumappings`), and
//! the actions that would close a loop are called by the mapper's tick
//! (`crate::nativekbm`), in the order the title's update needs them.
//!
//! - The device (`crate::nativekbm`): attached to the mapper, its update
//!   ours, the tick placed, the mapper's lock.
//! - The window's mouse (written on the window's thread by [`note_message`]):
//!   the cursor over the client area, the buttons, the wheel, the focus.
//! - The player's state (`crate::playerstate`): its bits and their names.
//!
//! Nothing here reads the title's memory or calls the title.

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering};

use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::UI::WindowsAndMessaging as wm;

// ---------------------------------------------------------------------------
// The device (`crate::nativekbm`).
// ---------------------------------------------------------------------------

/// The keyboard+mouse device is in one of the mapper's slots.
static ATTACHED: AtomicBool = AtomicBool::new(false);
/// The device's update is ours (`LARP_NATIVE_KBM_MOUSE`).
static UPDATE_OURS: AtomicBool = AtomicBool::new(false);
/// The tick is in the mapper's update.
static TICK_IN: AtomicBool = AtomicBool::new(false);
/// The title's lock and unlock functions and the mapper's lock (0: unknown).
static LOCK_FN: AtomicUsize = AtomicUsize::new(0);
static UNLOCK_FN: AtomicUsize = AtomicUsize::new(0);
static MAPPER_LOCK: AtomicUsize = AtomicUsize::new(0);

/// The keyboard+mouse device is in one of the mapper's slots (its keys
/// reach the mapper: `crate::keymap`).
pub(crate) fn keyboard_attached() -> bool {
    ATTACHED.load(Ordering::Relaxed)
}

pub(crate) fn set_keyboard_attached(on: bool) {
    ATTACHED.store(on, Ordering::Release);
}

/// The device delivers the mouse to the mapper itself
/// (`LARP_NATIVE_KBM_MOUSE`, attached): `crate::menumappings` sends none.
pub(crate) fn delivers_mouse() -> bool {
    UPDATE_OURS.load(Ordering::Relaxed) && ATTACHED.load(Ordering::Relaxed)
}

/// The device's update is ours from now on.
pub(crate) fn set_update_ours() {
    UPDATE_OURS.store(true, Ordering::Relaxed);
}

pub(crate) fn update_ours() -> bool {
    UPDATE_OURS.load(Ordering::Relaxed)
}

/// The tick is in the mapper's update (`crate::keymap::apply` runs there).
pub(crate) fn tick_placed() -> bool {
    TICK_IN.load(Ordering::Acquire)
}

pub(crate) fn set_tick_placed() {
    TICK_IN.store(true, Ordering::Release);
}

type LockFn = unsafe extern "C" fn(usize);

/// The title's lock functions and the mapper's lock, once their bytes were
/// compared (`crate::nativekbm::install_tick`).
pub(crate) fn set_mapper_lock(lock: usize, unlock: usize, mapper_lock: usize) {
    LOCK_FN.store(lock, Ordering::Relaxed);
    UNLOCK_FN.store(unlock, Ordering::Relaxed);
    MAPPER_LOCK.store(mapper_lock, Ordering::Release);
}

/// Runs `f` with the mapper's lock held (the title's lock functions; the
/// lock is recursive, and the tick runs where the title takes it next);
/// `None`: the lock is not known (no tick).
pub(crate) fn with_mapper_lock<R>(f: impl FnOnce() -> R) -> Option<R> {
    let at = MAPPER_LOCK.load(Ordering::Acquire);
    if at == 0 {
        return None;
    }
    // SAFETY: the title's lock functions, whose bytes were compared before
    // `set_mapper_lock`.
    let (lock, unlock) = unsafe {
        (
            std::mem::transmute::<usize, LockFn>(LOCK_FN.load(Ordering::Relaxed)),
            std::mem::transmute::<usize, LockFn>(UNLOCK_FN.load(Ordering::Relaxed)),
        )
    };
    // SAFETY: the title's mapper lock, taken and given back on this thread.
    unsafe { lock(at) };
    let r = f();
    // SAFETY: as above.
    unsafe { unlock(at) };
    Some(r)
}

// ---------------------------------------------------------------------------
// The window's mouse (its thread writes it, [`note_message`]).
// ---------------------------------------------------------------------------

pub(crate) const BUTTON_LEFT: u8 = 1 << 0;
pub(crate) const BUTTON_RIGHT: u8 = 1 << 1;
pub(crate) const BUTTON_MIDDLE: u8 = 1 << 2;
pub(crate) const BUTTON_X1: u8 = 1 << 3;
pub(crate) const BUTTON_X2: u8 = 1 << 4;
/// One wheel notch (`WHEEL_DELTA`).
const WHEEL_NOTCH: i32 = 120;

/// The window's mouse is kept here (a module asked [`track_mouse`]).
static TRACKING: AtomicBool = AtomicBool::new(false);
/// The title's window (its messages come through [`note_message`]), 0 before.
static TITLE_WINDOW: AtomicUsize = AtomicUsize::new(0);
/// The Windows cursor over the client area, as a share of it.
static CURSOR_NX: AtomicU32 = AtomicU32::new(0x3f00_0000);
static CURSOR_NY: AtomicU32 = AtomicU32::new(0x3f00_0000);
static HAVE_POSITION: AtomicBool = AtomicBool::new(false);
static FOCUSED: AtomicBool = AtomicBool::new(true);
/// Buttons down now, and buttons that went down for the mapper (`mouse_now`).
static BUTTONS_DOWN: AtomicU8 = AtomicU8::new(0);
/// The buttons that went down for the mapper's per-update look ([`mouse_now`]).
static BUTTONS_PRESSED_MAPPINGS: AtomicU8 = AtomicU8::new(0);
/// Wheel notches not handed out yet, and the rest of a partial notch.
static WHEEL_UP: AtomicU32 = AtomicU32::new(0);
static WHEEL_DOWN: AtomicU32 = AtomicU32::new(0);
static WHEEL_REST: AtomicI32 = AtomicI32::new(0);
/// Button presses and releases the window got (the delivery check of
/// `crate::nativekbm`).
static BUTTON_CHANGES: AtomicU64 = AtomicU64::new(0);

/// Keeps the window's mouse (position, buttons, wheel) from now on.
pub(crate) fn track_mouse() {
    TRACKING.store(true, Ordering::Release);
}

/// Takes the count of button presses and releases since the last call.
pub(crate) fn take_button_changes() -> u64 {
    BUTTON_CHANGES.swap(0, Ordering::Relaxed)
}

/// Why the title's own values were kept for a read of the mouse.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Kept {
    Captured = 1,
    MapOpen = 2,
    F10Menu = 3,
    NoFocus = 4,
    NoPosition = 5,
}

/// Whether the mouse's own values go to the title now, or why not.
pub(crate) fn ours_now() -> Result<(), Kept> {
    if crate::kbm_bridge::mouse_captured() {
        return Err(Kept::Captured);
    }
    if crate::kbm_bridge::mouse_on_vodka_ui() {
        return Err(Kept::MapOpen);
    }
    if crate::settings::is_open() {
        return Err(Kept::F10Menu);
    }
    if !FOCUSED.load(Ordering::Relaxed) {
        return Err(Kept::NoFocus);
    }
    if !HAVE_POSITION.load(Ordering::Relaxed) {
        return Err(Kept::NoPosition);
    }
    Ok(())
}

/// The Windows cursor over the client area, as a share of it.
pub(crate) fn cursor_norm() -> [f32; 2] {
    [
        f32::from_bits(CURSOR_NX.load(Ordering::Relaxed)),
        f32::from_bits(CURSOR_NY.load(Ordering::Relaxed)),
    ]
}

/// The mouse as the mapper gets it (`crate::nativekbm`'s update,
/// `crate::menumappings`' events).
#[derive(Clone, Copy, Debug)]
pub(crate) struct MouseNow {
    /// The Windows cursor over the client area, as a share of it.
    pub position: [f32; 2],
    /// Buttons down now, and buttons that went down since the last look.
    pub down: u8,
    pub pressed: u8,
    /// `None`: the mouse is the title's now (let go, focus, no map, no `F10` menu).
    pub why_not: Option<Kept>,
}

/// The mouse now (takes the presses since the last look).
pub(crate) fn mouse_now() -> MouseNow {
    MouseNow {
        position: cursor_norm(),
        down: BUTTONS_DOWN.load(Ordering::Relaxed),
        pressed: BUTTONS_PRESSED_MAPPINGS.swap(0, Ordering::Relaxed),
        why_not: ours_now().err(),
    }
}

/// Takes one wheel notch up (or down), if any is waiting.
pub(crate) fn take_notch(up: bool) -> bool {
    let counter = if up { &WHEEL_UP } else { &WHEEL_DOWN };
    counter
        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1))
        .is_ok()
}

/// Drops the waiting wheel notches (the mouse is not the title's now).
pub(crate) fn clear_notches() {
    WHEEL_UP.store(0, Ordering::Relaxed);
    WHEEL_DOWN.store(0, Ordering::Relaxed);
    WHEEL_REST.store(0, Ordering::Relaxed);
}

fn client_norm(hwnd: HWND, x: i32, y: i32) -> Option<[f32; 2]> {
    let mut rect = RECT::default();
    // SAFETY: a plain query on a live window.
    if unsafe { wm::GetClientRect(hwnd, &mut rect) } == 0 {
        return None;
    }
    let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
    (w > 0 && h > 0).then(|| {
        [
            (x as f32 / w as f32).clamp(0.0, 1.0),
            (y as f32 / h as f32).clamp(0.0, 1.0),
        ]
    })
}

/// The window's messages (its thread), before `gameinput::mouse` sees them:
/// the position, the buttons, the wheel and the focus, once a module keeps
/// the mouse ([`track_mouse`]).
pub(crate) fn note_message(hwnd: HWND, message: u32, wparam: usize, lparam: isize) {
    if !TRACKING.load(Ordering::Relaxed) {
        return;
    }
    TITLE_WINDOW.store(hwnd as usize, Ordering::Relaxed);
    let (x, y) = (
        (lparam & 0xffff) as i16 as i32,
        ((lparam >> 16) & 0xffff) as i16 as i32,
    );
    let press = |button: u8| {
        BUTTON_CHANGES.fetch_add(1, Ordering::Relaxed);
        BUTTONS_DOWN.fetch_or(button, Ordering::Relaxed);
        BUTTONS_PRESSED_MAPPINGS.fetch_or(button, Ordering::Relaxed);
    };
    let release = |button: u8| {
        BUTTON_CHANGES.fetch_add(1, Ordering::Relaxed);
        BUTTONS_DOWN.fetch_and(!button, Ordering::Relaxed);
    };
    match message {
        wm::WM_MOUSEMOVE
        | wm::WM_LBUTTONDOWN
        | wm::WM_LBUTTONUP
        | wm::WM_RBUTTONDOWN
        | wm::WM_RBUTTONUP
        | wm::WM_MBUTTONDOWN
        | wm::WM_MBUTTONUP
        | wm::WM_XBUTTONDOWN
        | wm::WM_XBUTTONUP => {
            if let Some([nx, ny]) = client_norm(hwnd, x, y) {
                CURSOR_NX.store(nx.to_bits(), Ordering::Relaxed);
                CURSOR_NY.store(ny.to_bits(), Ordering::Relaxed);
                HAVE_POSITION.store(true, Ordering::Relaxed);
            }
            FOCUSED.store(true, Ordering::Relaxed);
            match message {
                wm::WM_LBUTTONDOWN => press(BUTTON_LEFT),
                wm::WM_LBUTTONUP => release(BUTTON_LEFT),
                wm::WM_RBUTTONDOWN => press(BUTTON_RIGHT),
                wm::WM_RBUTTONUP => release(BUTTON_RIGHT),
                wm::WM_MBUTTONDOWN => press(BUTTON_MIDDLE),
                wm::WM_MBUTTONUP => release(BUTTON_MIDDLE),
                wm::WM_XBUTTONDOWN | wm::WM_XBUTTONUP => {
                    let button = match (wparam >> 16) & 0xffff {
                        1 => BUTTON_X1,
                        2 => BUTTON_X2,
                        _ => 0,
                    };
                    if button != 0 {
                        if message == wm::WM_XBUTTONDOWN {
                            press(button);
                        } else {
                            release(button);
                        }
                    }
                }
                _ => {}
            }
        }
        wm::WM_MOUSEWHEEL => {
            // `lparam` is in screen coordinates here: the position is not taken.
            let delta = i32::from(((wparam >> 16) & 0xffff) as u16 as i16);
            let total = WHEEL_REST.fetch_add(delta, Ordering::Relaxed) + delta;
            let notches = total / WHEEL_NOTCH;
            if notches != 0 {
                WHEEL_REST.fetch_sub(notches * WHEEL_NOTCH, Ordering::Relaxed);
                let counter = if notches > 0 { &WHEEL_UP } else { &WHEEL_DOWN };
                counter.fetch_add(notches.unsigned_abs().min(8), Ordering::Relaxed);
            }
        }
        wm::WM_SETFOCUS => FOCUSED.store(true, Ordering::Relaxed),
        wm::WM_KILLFOCUS => lost_focus(),
        wm::WM_ACTIVATE => {
            if wparam & 0xffff == 0 {
                lost_focus();
            } else {
                FOCUSED.store(true, Ordering::Relaxed);
            }
        }
        _ => {}
    }
}

/// No button-up messages are coming.
fn lost_focus() {
    FOCUSED.store(false, Ordering::Relaxed);
    BUTTONS_DOWN.store(0, Ordering::Relaxed);
    BUTTONS_PRESSED_MAPPINGS.store(0, Ordering::Relaxed);
    clear_notches();
}

// ---------------------------------------------------------------------------
// The player's state (`crate::playerstate`).
// ---------------------------------------------------------------------------

/// The last state's bits (0: off or not read yet).
static PLAYER_BITS: AtomicU32 = AtomicU32::new(0);

/// In play: no front end, pause or map, and a local player.
pub const PLAY: u32 = 1 << 0;
/// A weapon chosen for the main hand (A), and it is one (not unarmed).
pub const ARMED: u32 = 1 << 1;
/// The second item of the main hand (B) is a weapon.
pub const HELD: u32 = 1 << 2;
/// A hand holds a weapon now (component 0x4b).
pub const IN_HAND: u32 = 1 << 3;
pub const DRIVEBY: u32 = 1 << 4;
pub const AIMING: u32 = 1 << 5;
pub const SWIMMING: u32 = 1 << 6;
pub const UNDERWATER: u32 = 1 << 7;
pub const FALLING: u32 = 1 << 8;
pub const CLIMBING: u32 = 1 << 9;
pub const DIVING: u32 = 1 << 10;
pub const SHOOTING: u32 = 1 << 11;
pub const RAGDOLL: u32 = 1 << 12;

const STATE_NAMES: [(u32, &str); 13] = [
    (PLAY, "play"),
    (ARMED, "armed"),
    (HELD, "held"),
    (IN_HAND, "in_hand"),
    (DRIVEBY, "driveby"),
    (AIMING, "aiming"),
    (SWIMMING, "swimming"),
    (UNDERWATER, "underwater"),
    (FALLING, "falling"),
    (CLIMBING, "climbing"),
    (DIVING, "diving"),
    (SHOOTING, "shooting"),
    (RAGDOLL, "ragdoll"),
];

/// The player's state bits as `crate::playerstate` read them last (0: off
/// or not read yet).
pub fn player_bits() -> u32 {
    PLAYER_BITS.load(Ordering::Relaxed)
}

pub(crate) fn set_player_bits(bits: u32) {
    PLAYER_BITS.store(bits, Ordering::Relaxed);
}

/// The bits' names, `|`-joined (`-` for none).
pub fn bits_text(bits: u32) -> String {
    let names: Vec<&str> = STATE_NAMES
        .iter()
        .filter(|(b, _)| bits & b != 0)
        .map(|(_, n)| *n)
        .collect();
    if names.is_empty() {
        "-".to_owned()
    } else {
        names.join("|")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With no native input switch on (none is set in the tests, nor on
    /// main) no module keeps the window's mouse: its messages leave nothing
    /// here and `gameinput::mouse` sees them as before.
    #[test]
    fn nothing_is_kept_without_a_native_switch() {
        assert!(!TRACKING.load(Ordering::Relaxed));
        note_message(std::ptr::null_mut(), wm::WM_LBUTTONDOWN, 0, 0);
        note_message(std::ptr::null_mut(), wm::WM_MOUSEWHEEL, 120 << 16, 0);
        assert_eq!(BUTTONS_DOWN.load(Ordering::Relaxed), 0);
        assert!(!take_notch(true));
        assert_eq!(take_button_changes(), 0);
    }
}

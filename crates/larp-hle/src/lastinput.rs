//! The title's "last input" (the device in use) follows the keyboard and
//! mouse again, as the engine's PC version's `IS_USING_KEYBOARD_AND_MOUSE`: the last device
//! with real input wins (build
//! 1.0.2.1, RVAs from the preferred base `0x140000000`). On with the engine's
//! keyboard+mouse device (`LARP_NATIVE_KBM=1`, `crate::nativekbm`);
//! `LARP_LAST_INPUT=0` leaves the title's alone.
//!
//! Read from the 1.0.2.1 binary for this module:
//! - `[0x9ab14c0]` is the input system's last input `{param << 8 | device}`.
//!   The console build writes it once (`0x439e080`: `0xf000ff`, no source,
//!   no device) and never again: no code stores to it per event (all the
//!   other references read it: `0x2232ff0`, `0x41c5af0`, `0xee8e30`...). The
//!   PC branch that kept it up to date is gone.
//! - Every frame `0x2232ff0` (the mapper's update, under its lock) copies the
//!   device in use `[0xab7b114]` to `[0xab7b118]`, then `[0x9ab14c0]` to
//!   `[0xab7b114]`, and `0x4a90f0` puts the previous one back when the new
//!   one is not valid (`0x52b36c0`: device byte < 0x20 with an entry in the
//!   device list `0x9ab14c8`, and a source other than `0xf000`).
//! - The only other writer: `0x2232bb0` (attaching the user's pad) calls
//!   `0x5935350`, which sets `[0xab7b114]` to `{PAD_LUP << 8 | pad}` when it
//!   is not valid. So the device in use is the pad from the start, for good:
//!   `0x85ea30` (the title's icon set, the "controller" event), the
//!   keyboard picture of the Controls screen and the mouse rows all read it.
//!
//! What this module does (the code bytes of 1.0.2.1 compared first; another
//! build gets no hook and a warning):
//! - A detour on the mapper's listener `0x41c94d0(mapper, event)` (every
//!   device's events, `{u32 param << 8 | device, u32 flags (4 pressed),
//!   u32, f32 value}`): after the title's own handling, a real input (a key
//!   or button pressed, the mouse moved or turned, a stick or trigger past
//!   half way) from a device of the list writes its `{param << 8 | device}`
//!   to `[0x9ab14c0]`, which the title's next update makes the device in use
//!   (as the PC build's own update did). A pad input counts only when a host
//!   pad (XInput or PlayStation) pressed something in the last 0.3 s
//!   (`gameinput::host_pad_recent`): whatever else reaches the pad's slot is
//!   ours, not the player's pad (the keyboard pressing a connected pad, the
//!   map's clicks, the start screen's press), even with the stand-in's key
//!   binds off (step N5, `crate::keymap::pad_keys_off`).
//!   The pad stays attached (the player's identity), nothing else changes.
//! - No host pad at start (XInput or PlayStation): once the keyboard+mouse
//!   device is attached, `[0x9ab14c0]` is set to it (`{CURSOR_X << 8 |
//!   device}`) while it still holds the title's "none": the game starts on
//!   the keyboard and mouse, as the engine's PC version without a pad.
//!
//! Only the title's own `u32` at `0x9ab14c0` (in `.data`; its initialiser
//! and the copy that reads it are compared) is written; the event is read.
//! GPL-3.0, like the other input modules (Darner's mouse handling, TrustNo1).

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::LazyLock;

use crate::inputnames::param_label;

const PREFERRED: usize = 0x1_4000_0000;

/// The mapper's listener (`rcx` = mapper, `rdx` = event), detoured.
const LISTENER: usize = 0x041c_94d0;
/// `push rsi; push rdi; push rbx; sub rsp, 0x20`.
const LISTENER_PROLOGUE: [u8; 7] = [0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20];
const LISTENER_CODE: [u8; 0x20] = [
    0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20, 0x48, 0x8d, 0x71, 0x08, 0x48, 0x89, 0xcb, 0x48, 0x89,
    0xd7, 0x48, 0x89, 0xf1, 0xe8, 0x57, 0xb6, 0xe3, 0xfb, 0x8b, 0x83, 0xc0, 0x26, 0x00, 0x00, 0x85,
];
/// The input system's last input (written once by the title).
const LAST_INPUT: usize = 0x09ab_14c0;
/// `mov [rip -> 0x9ab14c0], edi` in `0x439e080` (the only write: `0xf000ff`).
const LAST_INPUT_INIT: usize = 0x0439_e0ba;
const LAST_INPUT_INIT_CODE: [u8; 6] = [0x89, 0x3d, 0x00, 0x34, 0x71, 0x05];
/// `0x2232ff0`: `mov ecx, [0x9ab14c0]; mov [0xab7b118], eax; mov [0xab7b114], ecx`.
const COPY: usize = 0x0223_3021;
const COPY_CODE: [u8; 0x12] = [
    0x8b, 0x0d, 0x99, 0xe4, 0x87, 0x07, 0x89, 0x05, 0xeb, 0x80, 0x94, 0x08, 0x89, 0x0d, 0xe1, 0x80, 0x94, 0x08,
];
/// The device in use the title copies it to.
const IN_USE: usize = 0x0ab7_b114;
/// The device list (32 pointers) and the keyboard+mouse device.
const DEVICES: usize = 0x09ab_14c8;
const KBM_DEVICE: usize = 0x09ab_1bc0;
/// The title's "no input": no source, no device.
const NONE: u32 = 0x00f0_00ff;
const PRESSED: u32 = 4;
const CURSOR_X: u32 = 0x2000;
const PAST_HALF: f32 = 0.5;

static BASE: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// The host had a pad (XInput or PlayStation) when the hook was placed.
static HOST_PAD: AtomicBool = AtomicBool::new(false);
/// The keyboard start is done (or not wanted).
static STARTED: AtomicBool = AtomicBool::new(false);
/// What we wrote last, and counts for the log.
static WRITTEN: AtomicU32 = AtomicU32::new(0);
static WRITES: AtomicU64 = AtomicU64::new(0);
static ECHOES: AtomicU64 = AtomicU64::new(0);

static WANTED: LazyLock<bool> = LazyLock::new(|| {
    // Upstream's Input mode Gamepad: the pad is the only device (`crate::input_gates::pad_only`).
    !crate::input_gates::pad_only()
        && larp_core::switch::tri("LARP_LAST_INPUT").unwrap_or_else(crate::nativekbm::requested)
});

fn base() -> usize {
    BASE.load(Ordering::Acquire)
}

fn read_u32(rva: usize) -> u32 {
    // SAFETY: an RVA inside the mapped image (checked at install).
    unsafe { ((base() + rva) as *const u32).read_volatile() }
}

/// The device list holds an entry at `device` (as `0x52b36c0` checks).
fn listed(device: u32) -> bool {
    if device >= 0x20 {
        return false;
    }
    // SAFETY: the 32 pointers of the device list, inside the image.
    unsafe { ((base() + DEVICES + device as usize * 8) as *const usize).read_volatile() != 0 }
}

static KBM_AS_PAD: LazyLock<bool> =
    LazyLock::new(|| larp_core::switch::on("LARP_NATIVE_KBM_AS_PAD"));
/// The keyboard+mouse device's place once found (`u32::MAX`: not yet).
static KBM_INDEX: AtomicU32 = AtomicU32::new(u32::MAX);

/// The device in use as this module keeps it (`[0x9ab14c0]`, which the
/// title's next update copies to `[0xab7b114]`), once it wrote one: the
/// readers of the device in use (the prompts, the Controls tab, the
/// keyboard picture) take it rather than `[0xab7b114]`, which the stand-in
/// pad's stick (the keyboard's `W A S D`) turns to the pad for a moment
/// between two updates, hundreds of times while walking. `None`: the hook
/// is off or nothing written yet (the title's `[0xab7b114]` then).
pub(crate) fn steady_in_use() -> Option<u32> {
    if !ACTIVE.load(Ordering::Relaxed) {
        return None;
    }
    let last = read_u32(LAST_INPUT);
    (last != NONE && listed(last & 0xff)).then_some(last)
}

/// The pad's place in the device list, learnt from its own events (a pad
/// source, `0x3000..=0x3013`, from a listed device other than the
/// keyboard+mouse) or from the device in use holding a pad source
/// (`u32::MAX`: not yet).
static PAD_DEVICE: AtomicU32 = AtomicU32::new(u32::MAX);

/// A pad source (`PAD_LUP` `0x3000` to `PAD_RY` `0x3013`).
fn pad_param(param: u32) -> bool {
    (0x3000..=0x3013).contains(&param)
}

/// Notes `value`'s device as the pad's when its source is a pad's.
fn learn_pad(value: u32) {
    let device = value & 0xff;
    if pad_param((value >> 8) & 0xffff) && listed(device) && keyboard_device() != Some(device) {
        PAD_DEVICE.store(device, Ordering::Relaxed);
    }
}

/// The pad's place in the device list, once known.
fn pad_device() -> Option<u32> {
    if PAD_DEVICE.load(Ordering::Relaxed) == u32::MAX {
        learn_pad(read_u32(IN_USE));
    }
    Some(PAD_DEVICE.load(Ordering::Relaxed)).filter(|&d| d != u32::MAX)
}

/// The value that makes the pad the device in use while the mouse is on
/// VODKA's menus or map (`None`: it is already, or the pad is not known).
fn pad_for_vodka_ui(last_input: u32, pad: Option<u32>) -> Option<u32> {
    let pad = pad?;
    ((last_input & 0xff) != pad || !pad_param((last_input >> 8) & 0xffff)).then_some((0x3000 << 8) | pad)
}

/// The mouse moved, clicked or turned on VODKA's menus or map: there its
/// clicks and wheel are the stand-in pad's (`menumouse`: A, B, the d-pad),
/// which the title takes only from the device in use. So the pad becomes
/// the device in use (as the official build, where the pad always is);
/// the next key, or the mouse back in the world, makes it the
/// keyboard+mouse again ([`listener_hook`]).
pub(crate) fn mouse_on_vodka_ui() {
    if !ACTIVE.load(Ordering::Relaxed) {
        return;
    }
    if let Some(value) = pad_for_vodka_ui(read_u32(LAST_INPUT), pad_device()) {
        write(value, "the mouse on VODKA's menus or map (its clicks are the stand-in pad's, taken from the device in use only)");
    }
}

/// The keyboard+mouse device's place in the device list.
fn keyboard_device() -> Option<u32> {
    let known = KBM_INDEX.load(Ordering::Relaxed);
    if known != u32::MAX {
        return Some(known);
    }
    let kbm = base() + KBM_DEVICE;
    let found = (0..0x20u32).find(|&i| {
        // SAFETY: as in `listed`.
        unsafe { ((base() + DEVICES + i as usize * 8) as *const usize).read_volatile() == kbm }
    })?;
    KBM_INDEX.store(found, Ordering::Relaxed);
    Some(found)
}

const fn _pad_unused_stand_in() {}

/// A real input: a key or button pressed, the mouse moved or turned, a
/// stick or trigger past half way. `None`: not one (released, at rest, the
/// cursor's accept/valid states).
fn real(param: u32, flags: u32, value: f32) -> Option<&'static str> {
    match param {
        0..=0xff => (flags & PRESSED != 0).then_some("keyboard+mouse"),
        0x1000..=0x1007 => (flags & PRESSED != 0).then_some("keyboard+mouse"),
        0x1008..=0x100b => (value != 0.0).then_some("keyboard+mouse"),
        0x2000 | 0x2001 => Some("keyboard+mouse"),
        0x3000..=0x3013 => (flags & PRESSED != 0 || value.abs() >= PAST_HALF).then_some("pad"),
        _ => None,
    }
}

fn write(value: u32, why: &'static str) {
    // SAFETY: the title's own `u32` (its initialiser and its reader compared
    // at install); a plain aligned store, as the PC build's update made.
    unsafe { ((base() + LAST_INPUT) as *mut u32).write_volatile(value) };
    WRITES.fetch_add(1, Ordering::Relaxed);
    if WRITTEN.swap(value, Ordering::Relaxed) & 0xf0_00ff != value & 0xf0_00ff {
        tracing::info!(
            last_input = format_args!("{value:#010x}"),
            source = %param_label(value >> 8),
            device = value & 0xff,
            why,
            in_use_before = format_args!("{:#010x}", read_u32(IN_USE)),
            echoes_ignored = ECHOES.load(Ordering::Relaxed),
            frame = larp_gpu::frame::current(),
            "last input: the title's device in use follows real input ([0x9ab14c0] -> [0xab7b114] next update)"
        );
    }
}

/// The start: the keyboard+mouse device once attached, while the title's
/// last input is still its "none", unless a host pad has just been used.
/// A host pad merely connected (an idle XInput pad, a receiver, a virtual
/// pad) does not keep the pad: the title draws the first screen's prompts
/// once, at its build, and does not ask again when the device in use changes
/// on that screen. A real press of the pad switches to it as before
/// ([`listener_hook`]).
pub(crate) fn start_on_keyboard() {
    if !ACTIVE.load(Ordering::Relaxed) || STARTED.load(Ordering::Relaxed) {
        return;
    }
    if start_keeps_pad(HOST_PAD.load(Ordering::Relaxed), crate::modules::gameinput::host_pad_recent()) {
        STARTED.store(true, Ordering::Relaxed);
        tracing::info!(
            frame = larp_gpu::frame::current(),
            "last input: the start stays the title's pad (a host pad pressed something in the last 0.3 s)"
        );
        return;
    }
    if !crate::input_state::keyboard_attached() {
        return;
    }
    let Some(device) = keyboard_device() else {
        return;
    };
    if STARTED.swap(true, Ordering::Relaxed) {
        return;
    }
    if read_u32(LAST_INPUT) == NONE {
        let why = if HOST_PAD.load(Ordering::Relaxed) {
            "a host pad is connected but not in use at start: the keyboard and mouse (as the engine's PC version until the pad is pressed)"
        } else {
            "no host pad at start: the keyboard and mouse (as the engine's PC version without a pad)"
        };
        write((CURSOR_X << 8) | device, why);
    }
}

/// The start keeps the title's pad only when a host pad is connected and
/// pressed something in the last 0.3 s (connected alone is not "in use").
fn start_keeps_pad(host_pad_connected: bool, host_pad_recent: bool) -> bool {
    host_pad_connected && host_pad_recent
}

type ListenerFn = unsafe extern "C" fn(usize, *const u32);

/// In place of `0x41c94d0`: the title's, then the last input.
unsafe extern "C" fn listener_hook(mapper: usize, event: *const u32) {
    // SAFETY: the detour stored the copy before the hook could be reached;
    // the title's arguments.
    unsafe { std::mem::transmute::<usize, ListenerFn>(ORIGINAL.load(Ordering::Acquire))(mapper, event) };
    if event.is_null() {
        return;
    }
    let _timed = crate::memcheck::timed(crate::memcheck::Hook::LastInput);
    // SAFETY: the event the senders build (`0x43a1890`, `0xa75a50`): four
    // `u32`s, read only.
    let (source, flags, value) = unsafe { (event.read_unaligned(), event.add(1).read_unaligned(), f32::from_bits(event.add(3).read_unaligned())) };
    let param = source >> 8;
    start_on_keyboard();
    if pad_param(param) && PAD_DEVICE.load(Ordering::Relaxed) == u32::MAX {
        learn_pad(source);
    }
    let Some(kind) = real(param, flags, value) else {
        return;
    };
    // On VODKA's menus and map the mouse is VODKA's (`menumouse`, through
    // the stand-in pad): the device's own mouse and cursor events there
    // (the title's cursor) are not the player's switch to the keyboard.
    if kind == "keyboard+mouse" && param >= 0x1000 && crate::kbm_bridge::mouse_on_vodka_ui() {
        return;
    }
    // A key or the mouse is the keyboard+mouse device's input, whichever
    // device byte its sender stamped (`crate::menumappings` sends the mouse
    // with the pad's), unless `LARP_NATIVE_KBM_AS_PAD=1` asks the pad's.
    let source = match (kind, keyboard_device()) {
        ("keyboard+mouse", Some(kbm)) if !*KBM_AS_PAD => (param << 8) | kbm,
        _ => source,
    };
    if !listed(source & 0xff) || read_u32(LAST_INPUT) == source {
        return;
    }
    if !counts(kind, crate::modules::gameinput::host_pad_recent()) {
        ECHOES.fetch_add(1, Ordering::Relaxed);
        return;
    }
    write(source, if kind == "pad" { "a pad button or stick" } else { "a key, a mouse button, the wheel or the mouse moved" });
}

/// Whether a real input of `kind` makes its device the one in use: a key or
/// the mouse always; a pad's only while a host pad is pressing something
/// (a pad merely connected, which the keyboard also presses, is not in use).
fn counts(kind: &str, host_pad_recent: bool) -> bool {
    kind != "pad" || host_pad_recent
}

fn image_size(base: usize) -> usize {
    // SAFETY: a mapped image keeps its headers.
    unsafe {
        let nt = base + ((base + 0x3c) as *const u32).read_unaligned() as usize;
        ((nt + 0x50) as *const u32).read_unaligned() as usize
    }
}

fn bytes_match(base: usize, rva: usize, expected: &[u8]) -> bool {
    if rva.saturating_add(expected.len()) > image_size(base) {
        return false;
    }
    // SAFETY: inside the mapped image, whose headers gave its size.
    unsafe { std::slice::from_raw_parts((base + rva) as *const u8, expected.len()) == expected }
}

/// Places the hook (with `LARP_NATIVE_KBM=1`, unless `LARP_LAST_INPUT=0`)
/// when the code is build 1.0.2.1's. After `crate::menumappings` and
/// `crate::nativekbm` (which compare the listener's bytes).
///
/// # Safety
/// `base` is the mapped title image and no title thread runs yet.
pub unsafe fn install(base: usize) {
    if !*WANTED {
        return;
    }
    let checks: [(&str, usize, &[u8]); 3] = [
        ("41c94d0 (mapper listener)", LISTENER, &LISTENER_CODE),
        ("439e0ba (the last input's initialiser)", LAST_INPUT_INIT, &LAST_INPUT_INIT_CODE),
        ("2233021 (the copy to the device in use)", COPY, &COPY_CODE),
    ];
    if let Some(&(what, rva, _)) = checks.iter().find(|&&(_, rva, code)| !bytes_match(base, rva, code)) {
        tracing::warn!(
            at = format_args!("{:#x}", PREFERRED + rva),
            function = what,
            "last input: not build 1.0.2.1's code: the device in use stays the title's"
        );
        return;
    }
    if [LAST_INPUT + 4, IN_USE + 4, DEVICES + 0x100, KBM_DEVICE + 8].iter().any(|&end| end > image_size(base)) {
        tracing::warn!("last input: the image is too small for build 1.0.2.1: no hook");
        return;
    }
    BASE.store(base, Ordering::Release);
    let host_pad = crate::modules::gameinput::xinput_pad_present() || crate::modules::gameinput::playstation_pad_present();
    HOST_PAD.store(host_pad, Ordering::Relaxed);
    // SAFETY: the caller's promise; whole instructions without branches or
    // RIP-relative operands, at the function's entry.
    if let Err(e) = unsafe { larp_loader::detour(base + LISTENER, &LISTENER_PROLOGUE, &[], listener_hook as *const () as usize, &ORIGINAL) } {
        tracing::warn!(error = %e, "last input: hook not placed: the device in use stays the title's");
        return;
    }
    ACTIVE.store(true, Ordering::Release);
    tracing::info!(
        listener = format_args!("{:#x}", PREFERRED + LISTENER),
        host_pad,
        start = if host_pad { "the keyboard and mouse once the device is attached, unless the host pad is pressed by then (a host pad is connected)" } else { "the keyboard and mouse once the device is attached" },
        "last input: hook placed: the last device with real input becomes the title's device in use ([0x9ab14c0])"
    );
}

#[cfg(test)]
mod tests {
    use super::{real, start_keeps_pad};

    #[test]
    fn a_pad_input_counts_only_while_a_host_pad_is_pressing_something() {
        assert!(super::counts("keyboard+mouse", false));
        assert!(super::counts("pad", true));
        // The keyboard's W on a connected but idle pad (its stick at -1).
        assert!(!super::counts("pad", false));
    }

    /// A connected host pad keeps the pad at start only if it was just used.
    #[test]
    fn a_connected_idle_host_pad_starts_on_the_keyboard() {
        assert!(!start_keeps_pad(false, false));
        assert!(!start_keeps_pad(true, false));
        assert!(start_keeps_pad(true, true));
        assert!(!start_keeps_pad(false, true));
    }

    /// The mouse on VODKA's menus or map makes the pad the device in use
    /// once (`PAD_LUP` with the pad's device byte), and not again while it is.
    #[test]
    fn the_mouse_on_vodka_menus_makes_the_pad_in_use() {
        use super::pad_for_vodka_ui;
        // The keyboard (KEY_M, device 0) in use, the pad is device 1.
        assert_eq!(pad_for_vodka_ui(0x0000_4d00, Some(1)), Some(0x0030_0001));
        // The cursor (CURSOR_Y) in use: still the keyboard+mouse.
        assert_eq!(pad_for_vodka_ui(0x0020_0100, Some(1)), Some(0x0030_0001));
        // The pad in use already (PAD_LY, PAD_LUP): nothing to write.
        assert_eq!(pad_for_vodka_ui(0x0030_1101, Some(1)), None);
        assert_eq!(pad_for_vodka_ui(0x0030_0001, Some(1)), None);
        // The pad not known yet: nothing.
        assert_eq!(pad_for_vodka_ui(0x0000_4d00, None), None);
        // The title's "none" at start.
        assert_eq!(pad_for_vodka_ui(0x00f0_00ff, Some(1)), Some(0x0030_0001));
    }

    #[test]
    fn presses_moves_and_sticks_past_half_way_are_real_input() {
        assert_eq!(real(0x52, 7, 1.0), Some("keyboard+mouse"));
        assert_eq!(real(0x52, 11, 0.0), None);
        assert_eq!(real(0x1001, 7, 1.0), Some("keyboard+mouse"));
        assert_eq!(real(0x100a, 3, 0.0), None);
        assert_eq!(real(0x100a, 3, 0.01), Some("keyboard+mouse"));
        assert_eq!(real(0x2000, 3, 0.4), Some("keyboard+mouse"));
        assert_eq!(real(0x2003, 3, 1.0), None);
        assert_eq!(real(0x3006, 7, 1.0), Some("pad"));
        assert_eq!(real(0x3011, 3, 0.2), None);
        assert_eq!(real(0x3011, 3, -0.8), Some("pad"));
        assert_eq!(real(0xf000, 7, 1.0), None);
    }
}

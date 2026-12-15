//! The world map with keyboard and mouse, natively: the mouse moves the map's own cursor, W A S D
//! and a left-button drag pan the map, the wheel zooms about the cursor; through the map's own
//! functions on the map's own thread. No pad input.
//!
//! The map's update (0x142322EA0) asks its widget holder for the map camera at 0x142322EC3
//! (`call 0x142324020`, holder in rcx, the input handler in rsi; null when the widget is no map
//! camera). That call is redirected: after the camera comes back, what the controls queued is
//! applied to it. The camera's functions and fields used (build 1.0.2.1):
//! - 0x1422DAAC0 `(camera, &[f32; 4])`: adds the vector's x, y to the camera's target (+0x300);
//! - 0x1422DAF20 `(camera, factor, &[f32; 4] aligned)`: zooms by `factor` (times its zoom, +0x314)
//!   about a point of the screen (0..1, 0..1);
//! - 0x1422C9BE0 `(camera)`: the camera's follow-up after its target moved;
//! - 0x142324120 `(handler, 1)`: the handler's "moved by the player" flag;
//! - 0x1422DDFC0 `(manager)`: the map manager's (pointer at 0x1474FC260) idle timer back to 0;
//! - 0x1423246D0 `(handler, &[f32; 2])`: puts the map's cursor at a point of the screen (0..1);
//!   the update calls it at 0x142323392 with the screen's centre every frame (a pad's cursor), which
//!   is redirected to the mouse's point once the mouse moved on the map;
//! - 0x1422DA8C0 `(viewport, &[f32; 4] aligned, plane z, &mut [f32; 4])`: the map point under a point
//!   of the screen (0..1), on the camera's ground plane (+0x308) through its viewport (+0x1C0); a
//!   drag moves the target by (point under the old spot - point under the new one), so the point
//!   grabbed stays under the cursor;
//! - 0x1423240C0 `(handler, on)`: the cursor shown (handler +0x159); 0x142324060 `(handler)`: the
//!   cursor set up before its first use;
//! - 0x1422DA980 `(camera, 0, 1)`: leaves an interior's view (back to the world map); not while the
//!   manager's `+0x486` holds the map in it;
//! - +0x1C0 the camera's viewport (null: not drawn), +0x238 its heading in degrees, +0x314 its
//!   zoom, +0x350 / +0x478 an eased move toward a target in progress, +0x3CC an interior's view,
//!   +0x450 still opening, +0x48B the cursor's snapping (2: free).

// Test builds leave the hook out (no game); its pieces are only used there.
#![cfg_attr(test, allow(dead_code))]

use core::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};

#[cfg(not(test))]
use host::hooks::CallSite;

const CAMERA_CALL: u32 = 0x0232_2EC3;
const CAMERA_GET: u32 = 0x0232_4020;
const ADD_TARGET: usize = 0x022D_AAC0;
const ZOOM_ABOUT: usize = 0x022D_AF20;
const AFTER_MOVE: usize = 0x022C_9BE0;
const MARK_MOVED: usize = 0x0232_4120;
const IDLE_RESET: usize = 0x022D_DFC0;
const MANAGER: usize = 0x074F_C260;
const SET_CURSOR: usize = 0x0232_46D0;
const CENTRE_CALL: u32 = 0x0232_3392;
const CURSOR_SHOWN: usize = 0x0232_40C0;
const CURSOR_SETUP: usize = 0x0232_4060;
const SCREEN_TO_MAP: usize = 0x022D_A8C0;
const LEAVE_INTERIOR: usize = 0x022D_A980;

/// The first bytes of each function called, as the supported build has them: checked before the
/// hook goes in, so another build (or another mod's patch) leaves the map alone.
const PROLOGUES: [(usize, &[u8]); 10] = [
    (LEAVE_INTERIOR, &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x20, 0x48]),
    (SCREEN_TO_MAP, &[0x56, 0x48, 0x83, 0xEC, 0x30, 0x48, 0x89, 0xCE]),
    (SET_CURSOR, &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x50, 0xC5]),
    (CURSOR_SHOWN, &[0x48, 0x81, 0xC1, 0x59, 0x01, 0x00, 0x00, 0x45]),
    (CURSOR_SETUP, &[0x56, 0x57, 0x48, 0x83, 0xEC, 0x48, 0x48, 0x89]),
    (ADD_TARGET, &[0x56, 0x48, 0x83, 0xEC, 0x60, 0xC5, 0x78, 0x29]),
    (ZOOM_ABOUT, &[0x48, 0x83, 0xEC, 0x28, 0x48, 0x83, 0xB9, 0xC0, 0x01, 0x00, 0x00, 0x00]),
    (AFTER_MOVE, &[0x56, 0x48, 0x83, 0xEC, 0x40]),
    (MARK_MOVED, &[0x38, 0x91, 0x5B, 0x01, 0x00, 0x00]),
    (IDLE_RESET, &[0xC7, 0x81, 0xB8, 0x04, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xC3]),
];

static BASE: AtomicUsize = AtomicUsize::new(0);
/// The input handler at the last camera fetch (the update's rsi).
static HANDLER: AtomicUsize = AtomicUsize::new(0);
/// When the map's camera was last fetched for an open, drawn map (ms; 0 never).
static SEEN_MS: AtomicU64 = AtomicU64::new(0);
/// Queued pan, in screen pixels the view moves (+x right, +y down), f32 bits.
static PAN_X: AtomicU32 = AtomicU32::new(0);
static PAN_Y: AtomicU32 = AtomicU32::new(0);
/// World units per screen pixel at zoom 1.
const SCALE: f32 = 2.5;
/// Wheel notches still to zoom (+ in, - out; f32 bits): the map update eases them in over a few
/// frames ([`zoom_step`]) rather than one jump per notch.
static ZOOM_PENDING: AtomicU32 = AtomicU32::new(0);
/// A wheel notch out came since the last map update (in an interior's view it backs out).
static ZOOM_OUT: AtomicU32 = AtomicU32::new(0);
/// When the map update last eased the zoom (ms; 0: not yet).
static ZOOM_AT: AtomicU64 = AtomicU64::new(0);
/// The mouse's point on the map (0..1 each way), f32 bits; and whether the mouse moved since the
/// map opened (until then the map keeps its own centred cursor).
static CURSOR_X: AtomicU32 = AtomicU32::new(0x3F00_0000); // 0.5
static CURSOR_Y: AtomicU32 = AtomicU32::new(0x3F00_0000);
static CURSOR_ON: AtomicU32 = AtomicU32::new(0);
/// A drag queued since the last map update: from where the cursor was (the first spot) to where
/// it is now (screen 0..1, f32 bits); DRAG_ON 1 while one is queued.
static DRAG_ON: AtomicU32 = AtomicU32::new(0);
static DRAG_FROM_X: AtomicU32 = AtomicU32::new(0);
static DRAG_FROM_Y: AtomicU32 = AtomicU32::new(0);
static DRAG_TO_X: AtomicU32 = AtomicU32::new(0);
static DRAG_TO_Y: AtomicU32 = AtomicU32::new(0);
/// `map_drag_invert`: a drag moves the map the other way.
pub static DRAG_INVERT: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
/// Pans / zooms applied (for the log).
pub static APPLIED: AtomicU32 = AtomicU32::new(0);

/// Each wheel notch zooms by 1.25: its natural log (the factor of a part of a notch is e^(part * it)).
const NOTCH_LN: f32 = 0.223_143_55;
/// The zoom still to come eases in with this time constant (ms): about 95% of a notch within 3x.
const ZOOM_EASE_MS: f32 = 60.0;

pub fn set_base(base: usize) {
    BASE.store(base, Ordering::Release);
}

/// Whether the supported build's map functions are all where they should be.
pub fn functions_match(base: usize, size: usize) -> bool {
    PROLOGUES.iter().all(|&(rva, bytes)| {
        rva + bytes.len() <= size
            // SAFETY: inside the mapped image (checked above).
            && unsafe { core::slice::from_raw_parts((base + rva) as *const u8, bytes.len()) } == bytes
    })
}

#[cfg(not(test))]
pub fn sites() -> alloc::vec::Vec<CallSite> {
    alloc::vec![
        CallSite { call_rva: CAMERA_CALL, original_rva: CAMERA_GET, replacement: camera_stub as *const core::ffi::c_void },
        CallSite { call_rva: CENTRE_CALL, original_rva: SET_CURSOR as u32, replacement: centre_cursor as *const core::ffi::c_void },
    ]
}

/// Whether the map was open and drawn within the last `within_ms`.
pub fn open(now_ms: u64, within_ms: u64) -> bool {
    let seen = SEEN_MS.load(Ordering::Relaxed);
    seen != 0 && now_ms.saturating_sub(seen) <= within_ms
}

fn add_f32(slot: &AtomicU32, v: f32) {
    let _ = slot.fetch_update(Ordering::AcqRel, Ordering::Acquire, |bits| Some((f32::from_bits(bits) + v).to_bits()));
}

/// Moves the view by (`x`, `y`) screen pixels (+x right, +y down) at the next map update.
pub fn pan(x: f32, y: f32) {
    if x.is_finite() && y.is_finite() {
        add_f32(&PAN_X, x);
        add_f32(&PAN_Y, y);
    }
}

/// Zooms by `notches` wheel notches (+ in; a fraction for a high-resolution wheel), eased in by the
/// next map updates.
pub fn zoom(notches: f32) {
    if !notches.is_finite() || notches == 0.0 {
        return;
    }
    if notches < 0.0 {
        ZOOM_OUT.store(1, Ordering::Release);
    }
    let _ = ZOOM_PENDING.fetch_update(Ordering::AcqRel, Ordering::Acquire, |bits| {
        Some((f32::from_bits(bits) + notches).clamp(-12.0, 12.0).to_bits())
    });
}

/// The part of `pending` notches to zoom now, `dt_ms` after the last step: an ease-out with
/// [`ZOOM_EASE_MS`]; a remainder under a hundredth of a notch goes at once.
pub fn zoom_step(pending: f32, dt_ms: u64) -> f32 {
    if !pending.is_finite() {
        return 0.0;
    }
    if pending.abs() < 0.01 {
        return pending;
    }
    pending * (dt_ms as f32 / ZOOM_EASE_MS).clamp(0.0, 1.0)
}

/// e^x without libm for the zoom factor (|x| up to a few): halved until small, a short series,
/// then squared back.
pub fn exp(x: f32) -> f32 {
    if !x.is_finite() {
        return 1.0;
    }
    let (mut y, mut halvings) = (x, 0);
    while y.abs() > 0.125 && halvings < 16 {
        y *= 0.5;
        halvings += 1;
    }
    let mut e = 1.0 + y * (1.0 + y / 2.0 * (1.0 + y / 3.0 * (1.0 + y / 4.0 * (1.0 + y / 5.0))));
    for _ in 0..halvings {
        e *= e;
    }
    e
}

/// Moves the mouse's cursor on the map by a share of the screen (+x right, +y down).
pub fn move_cursor(dx: f32, dy: f32) {
    if !dx.is_finite() || !dy.is_finite() {
        return;
    }
    let step = |slot: &AtomicU32, d: f32| {
        let _ = slot.fetch_update(Ordering::AcqRel, Ordering::Acquire, |b| Some((f32::from_bits(b) + d).clamp(0.0, 1.0).to_bits()));
    };
    step(&CURSOR_X, dx);
    step(&CURSOR_Y, dy);
    CURSOR_ON.store(1, Ordering::Release);
}

/// Drags the map with the cursor: the cursor moves by a share of the screen and the map point under
/// it goes along (+x right, +y down).
pub fn drag_cursor(dx: f32, dy: f32) {
    let (fx, fy) = (CURSOR_X.load(Ordering::Acquire), CURSOR_Y.load(Ordering::Acquire));
    move_cursor(dx, dy);
    if DRAG_ON.load(Ordering::Acquire) == 0 {
        DRAG_FROM_X.store(fx, Ordering::Relaxed);
        DRAG_FROM_Y.store(fy, Ordering::Relaxed);
    }
    DRAG_TO_X.store(CURSOR_X.load(Ordering::Relaxed), Ordering::Relaxed);
    DRAG_TO_Y.store(CURSOR_Y.load(Ordering::Relaxed), Ordering::Relaxed);
    DRAG_ON.store(1, Ordering::Release);
}

/// The mouse's cursor on the map to (`x`, `y`) (share of the screen), as a move or a drag.
pub fn cursor_to(x: f32, y: f32, drag: bool) {
    let (cx, cy) = (f32::from_bits(CURSOR_X.load(Ordering::Acquire)), f32::from_bits(CURSOR_Y.load(Ordering::Acquire)));
    if drag { drag_cursor(x - cx, y - cy) } else { move_cursor(x - cx, y - cy) }
}

/// The map just opened: its own centred cursor until the mouse moves.
pub fn reset_cursor() {
    CURSOR_X.store(0.5f32.to_bits(), Ordering::Relaxed);
    CURSOR_Y.store(0.5f32.to_bits(), Ordering::Relaxed);
    CURSOR_ON.store(0, Ordering::Release);
}

fn cursor() -> Option<Vec4> {
    (CURSOR_ON.load(Ordering::Acquire) != 0).then(|| {
        Vec4([f32::from_bits(CURSOR_X.load(Ordering::Relaxed)), f32::from_bits(CURSOR_Y.load(Ordering::Relaxed)), 0.0, 0.0])
    })
}

/// Drops what is queued (the map closed).
pub fn clear() {
    reset_cursor();
    DRAG_ON.store(0, Ordering::Release);
    PAN_X.store(0, Ordering::Relaxed);
    PAN_Y.store(0, Ordering::Relaxed);
    ZOOM_PENDING.store(0, Ordering::Relaxed);
    ZOOM_OUT.store(0, Ordering::Relaxed);
    ZOOM_AT.store(0, Ordering::Relaxed);
}

/// A view move of (`right`, `down`) screen pixels as a change of the camera's target: screen right
/// is world +x and screen up world +y with the map facing north, turned by the map's heading, and
/// smaller the more the map is zoomed in.
pub fn world_delta(right: f32, down: f32, heading_deg: f32, zoom: f32, scale: f32) -> (f32, f32) {
    let zoom = if zoom.is_finite() && zoom > 0.05 { zoom } else { 1.0 };
    let k = scale / zoom;
    let (east, north) = (right * k, -down * k);
    let a = if heading_deg.is_finite() { heading_deg.to_radians() } else { 0.0 };
    let (s, c) = sin_cos(a);
    (east * c - north * s, north * c + east * s)
}

/// Sine and cosine without libm: the angle brought into -pi/2..pi/2, then Taylor series (about 1e-7
/// there, plenty for turning a pan).
pub(crate) fn sin_cos(a: f32) -> (f32, f32) {
    const PI: f32 = core::f32::consts::PI;
    // Whole turns off (truncation, no fmod), then into -pi..pi.
    let turns = (a / (2.0 * PI)) as i32;
    let mut x = a - turns as f32 * (2.0 * PI);
    if x > PI {
        x -= 2.0 * PI;
    } else if x < -PI {
        x += 2.0 * PI;
    }
    // Into -pi/2..pi/2: sin(pi - x) = sin x, cos(pi - x) = -cos x.
    let mut flip = 1.0;
    if x > PI / 2.0 {
        x = PI - x;
        flip = -1.0;
    } else if x < -PI / 2.0 {
        x = -PI - x;
        flip = -1.0;
    }
    let x2 = x * x;
    let sin = x * (1.0 - x2 / 6.0 * (1.0 - x2 / 20.0 * (1.0 - x2 / 42.0 * (1.0 - x2 / 72.0 * (1.0 - x2 / 110.0)))));
    let cos = 1.0 - x2 / 2.0 * (1.0 - x2 / 12.0 * (1.0 - x2 / 30.0 * (1.0 - x2 / 56.0 * (1.0 - x2 / 90.0 * (1.0 - x2 / 132.0)))));
    (sin, cos * flip)
}

#[repr(C, align(16))]
struct Vec4([f32; 4]);

/// Entered from the map update's `call` to the camera getter: notes the handler (rsi), then on
/// to [`camera_fetched`] with the getter's argument.
#[cfg(not(test))]
#[unsafe(naked)]
unsafe extern "system" fn camera_stub(_holder: usize) -> usize {
    core::arch::naked_asm!("mov [rip + {h}], rsi", "jmp {f}", h = sym HANDLER, f = sym camera_fetched);
}

#[cfg(not(test))]
unsafe extern "system" fn camera_fetched(holder: usize) -> usize {
    let base = BASE.load(Ordering::Acquire);
    let get: unsafe extern "system" fn(usize) -> usize = core::mem::transmute(base + CAMERA_GET as usize);
    let camera = get(holder);
    if camera < 0x10000 || camera & 0xF != 0 {
        return camera;
    }
    let viewport = ((camera + 0x1C0) as *const usize).read_unaligned();
    let opening = ((camera + 0x450) as *const u32).read_unaligned() != 0;
    if viewport == 0 {
        return camera;
    }
    SEEN_MS.store(host::sys::now_ms().max(1), Ordering::Relaxed);
    if opening {
        return camera;
    }
    let x = f32::from_bits(PAN_X.swap(0, Ordering::AcqRel));
    let y = f32::from_bits(PAN_Y.swap(0, Ordering::AcqRel));
    let now = host::sys::now_ms();
    let last = ZOOM_AT.swap(now, Ordering::AcqRel);
    let dt = if last == 0 { 16 } else { now.saturating_sub(last).min(100) };
    let mut step = 0.0f32;
    let _ = ZOOM_PENDING.fetch_update(Ordering::AcqRel, Ordering::Acquire, |bits| {
        let pending = f32::from_bits(bits);
        step = zoom_step(pending, dt);
        Some((pending - step).to_bits())
    });
    let backing_out = ZOOM_OUT.swap(0, Ordering::AcqRel) != 0;
    let mut moved = false;
    if DRAG_ON.swap(0, Ordering::AcqRel) != 0 {
        let at = |x: &AtomicU32, y: &AtomicU32| Vec4([f32::from_bits(x.load(Ordering::Relaxed)), f32::from_bits(y.load(Ordering::Relaxed)), 0.0, 0.0]);
        let (from, to) = (at(&DRAG_FROM_X, &DRAG_FROM_Y), at(&DRAG_TO_X, &DRAG_TO_Y));
        if let Some((dx, dy)) = map_shift(base, camera, &from, &to) {
            let (dx, dy) = if DRAG_INVERT.load(Ordering::Relaxed) { (-dx, -dy) } else { (dx, dy) };
            stop_easing(camera);
            let v = Vec4([dx, dy, 0.0, 0.0]);
            let add: unsafe extern "system" fn(usize, *const Vec4) -> u8 = core::mem::transmute(base + ADD_TARGET);
            add(camera, &v);
            moved = true;
        }
    }
    if x != 0.0 || y != 0.0 {
        let heading = ((camera + 0x238) as *const f32).read_unaligned();
        let zoom = ((camera + 0x314) as *const f32).read_unaligned();
        let (dx, dy) = world_delta(x, y, heading, zoom, SCALE);
        if dx.is_finite() && dy.is_finite() {
            stop_easing(camera);
            let v = Vec4([dx, dy, 0.0, 0.0]);
            let add: unsafe extern "system" fn(usize, *const Vec4) -> u8 = core::mem::transmute(base + ADD_TARGET);
            add(camera, &v);
            moved = true;
        }
    }
    let handler = HANDLER.load(Ordering::Relaxed);
    let handler_ok = handler > 0x10000 && handler & 7 == 0;
    if let (Some(at), true) = (cursor(), handler_ok) {
        // The mouse's cursor: set up and shown, free (not snapping to blips), at the mouse's point.
        if ((handler + 0x159) as *const u8).read() == 0 {
            let setup: unsafe extern "system" fn(usize) = core::mem::transmute(base + CURSOR_SETUP);
            setup(handler);
        }
        let shown: unsafe extern "system" fn(usize, u8) = core::mem::transmute(base + CURSOR_SHOWN);
        shown(handler, 1);
        ((camera + 0x48B) as *mut u8).write(2);
        let set: unsafe extern "system" fn(usize, *const Vec4) = core::mem::transmute(base + SET_CURSOR);
        set(handler, &at);
    }
    let interior = ((camera + 0x3CC) as *const u8).read() != 0;
    if backing_out && interior {
        // Wheel down in an interior's view: back out to the world map, as the pad does.
        let manager = ((base + MANAGER) as *const usize).read_unaligned();
        let held = manager > 0x10000 && manager & 7 == 0 && ((manager + 0x486) as *const u8).read() != 0;
        if !held {
            let leave: unsafe extern "system" fn(usize, u8, u8) = core::mem::transmute(base + LEAVE_INTERIOR);
            leave(camera, 0, 1);
            if handler_ok {
                let shown: unsafe extern "system" fn(usize, u8) = core::mem::transmute(base + CURSOR_SHOWN);
                shown(handler, 1);
            }
            moved = true;
        }
    }
    if interior {
        // The interior's view has its own zoom: nothing queued carries over.
        ZOOM_PENDING.store(0, Ordering::Relaxed);
    } else if step != 0.0 {
        stop_easing(camera);
        let factor = exp(step * NOTCH_LN);
        let about = cursor().unwrap_or(Vec4([0.5, 0.5, 0.0, 0.0]));
        let zoom_about: unsafe extern "system" fn(usize, f32, *const Vec4) -> u8 = core::mem::transmute(base + ZOOM_ABOUT);
        zoom_about(camera, factor, &about);
        moved = true;
    }
    if moved {
        ((camera + 0x48B) as *mut u8).write(2);
        let after: unsafe extern "system" fn(usize) = core::mem::transmute(base + AFTER_MOVE);
        after(camera);
        let manager = ((base + MANAGER) as *const usize).read_unaligned();
        if manager > 0x10000 && manager & 7 == 0 {
            let reset: unsafe extern "system" fn(usize) = core::mem::transmute(base + IDLE_RESET);
            reset(manager);
        }
        if handler_ok {
            let mark: unsafe extern "system" fn(usize, u8) = core::mem::transmute(base + MARK_MOVED);
            mark(handler, 1);
        }
        APPLIED.fetch_add(1, Ordering::Relaxed);
    }
    camera
}

/// How far the target moves so the map point under `from` ends up under `to`: (map point under
/// `from`) - (map point under `to`). None if the game can't tell (no viewport, off the map).
#[cfg(not(test))]
unsafe fn map_shift(base: usize, camera: usize, from: &Vec4, to: &Vec4) -> Option<(f32, f32)> {
    let viewport = ((camera + 0x1C0) as *const usize).read_unaligned();
    let plane = ((camera + 0x308) as *const f32).read_unaligned();
    if viewport < 0x10000 || !plane.is_finite() {
        return None;
    }
    let to_map: unsafe extern "system" fn(usize, *const Vec4, f32, *mut Vec4) -> u8 = core::mem::transmute(base + SCREEN_TO_MAP);
    let (mut a, mut b) = (Vec4([f32::NAN; 4]), Vec4([f32::NAN; 4]));
    if to_map(viewport, from, plane, &mut a) == 0 || to_map(viewport, to, plane, &mut b) == 0 {
        return None;
    }
    let (dx, dy) = (a.0[0] - b.0[0], a.0[1] - b.0[1]);
    (dx.is_finite() && dy.is_finite() && dx.abs() + dy.abs() < 20_000.0).then_some((dx, dy))
}

/// The update's per-frame "cursor to the centre" (the pad's cursor): to the mouse's point instead,
/// once the mouse moved on the map.
#[cfg(not(test))]
unsafe extern "system" fn centre_cursor(handler: usize, point: *const Vec4) {
    let base = BASE.load(Ordering::Acquire);
    let set: unsafe extern "system" fn(usize, *const Vec4) = core::mem::transmute(base + SET_CURSOR);
    match cursor() {
        Some(at) => set(handler, &at),
        None => set(handler, point),
    }
}

/// Ends an eased move the map is making toward a target, so the player's move isn't undone.
unsafe fn stop_easing(camera: usize) {
    if ((camera + 0x350) as *const u32).read_unaligned() != 0 {
        ((camera + 0x350) as *mut u32).write_unaligned(0);
        ((camera + 0x478) as *mut u32).write_unaligned(0);
    }
}

/// Keyboard pan begins at a quarter of full speed and reaches it after 150 ms.
pub fn keyboard_pan_step(x: i32, y: i32, elapsed_ms: u64, dt_ms: u64, speed: f32) -> (f32, f32) {
    let ramp = (elapsed_ms as f32 / 150.0).clamp(0.0, 1.0);
    let diagonal = if x != 0 && y != 0 { core::f32::consts::FRAC_1_SQRT_2 } else { 1.0 };
    let distance = speed * dt_ms as f32 / 1000.0 * (0.25 + 0.75 * ramp) * diagonal;
    (x as f32 * distance, y as f32 * distance)
}

#[cfg(test)]
mod tests {
    use super::world_delta;

    #[test]
    fn map_zoom_eases_a_notch_in_over_a_few_frames() {
        let mut pending = 1.0f32;
        let mut done = 0.0f32;
        for _ in 0..3 {
            let step = super::zoom_step(pending, 16);
            assert!(step > 0.0 && step < pending, "a frame zooms part of the notch: {step}");
            pending -= step;
            done += step;
        }
        for _ in 0..30 {
            let step = super::zoom_step(pending, 16);
            pending -= step;
            done += step;
        }
        assert!((done - 1.0).abs() < 1e-3 && pending.abs() < 1e-3, "the whole notch zooms: {done}");
        assert_eq!(super::zoom_step(-0.005, 16), -0.005, "a crumb goes at once");
        assert_eq!(super::zoom_step(2.0, 500), 2.0, "after a long gap all of it goes");
        assert_eq!(super::zoom_step(f32::NAN, 16), 0.0);
    }

    #[test]
    fn exp_matches_std_for_zoom_factors() {
        for i in -60..=60 {
            let x = i as f32 * 0.05;
            assert!((super::exp(x) - x.exp()).abs() / x.exp() < 1e-5, "{x}");
        }
        assert!((super::exp(super::NOTCH_LN) - 1.25).abs() < 1e-5, "a notch still zooms by 1.25");
    }

    #[test]
    fn map_pan_ramps_without_a_diagonal_speed_bonus() {
        assert_eq!(super::keyboard_pan_step(1, 0, 0, 20, 300.0), (1.5, 0.0));
        assert_eq!(super::keyboard_pan_step(1, 0, 150, 20, 300.0), (6.0, 0.0));
        let (x, y) = super::keyboard_pan_step(1, -1, 150, 20, 300.0);
        assert!((x.hypot(y) - 6.0).abs() < 0.001);
        assert_eq!(super::keyboard_pan_step(0, 0, 150, 20, 300.0), (0.0, 0.0));
    }

    #[test]
    fn north_up_map_moves_with_the_screen() {
        let (x, y) = world_delta(10.0, 0.0, 0.0, 1.0, 1.0);
        assert!((x - 10.0).abs() < 1e-4 && y.abs() < 1e-4);
        let (x, y) = world_delta(0.0, 10.0, 0.0, 2.0, 1.0);
        assert!(x.abs() < 1e-4 && (y + 5.0).abs() < 1e-4, "down is south, halved at zoom 2");
    }

    #[test]
    fn sin_cos_is_close() {
        for i in -40..=40 {
            let a = i as f32 * 0.17;
            let (s, c) = super::sin_cos(a);
            assert!((s - a.sin()).abs() < 1e-4 && (c - a.cos()).abs() < 1e-4, "{a}");
        }
    }

    #[test]
    fn heading_turns_the_move() {
        let (x, y) = world_delta(10.0, 0.0, 90.0, 1.0, 1.0);
        assert!(x.abs() < 1e-3 && (y - 10.0).abs() < 1e-3, "{x} {y}");
    }
}

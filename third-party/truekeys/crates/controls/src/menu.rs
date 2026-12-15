//! The mouse in menus: the menu item under the pointer gets the focus, as the pad's D-pad would
//! move it there (research and first version by Night6767, after the hover of another
//! community project; rewritten for truekeys).
//!
//! Where it runs:
//! - The UI system's message handler (`0x14583F9B0`, slot `+0x20` of the vtable at `0x14619E180`)
//!   is pointed at [`ui_message`], which only notes each UI system (`this`) it sees.
//! - The menus' per-frame input job (`0x140CAB350 (job)`, called at `0x140CAB155` and
//!   `0x1422B32D9`) is redirected through [`ui_frame`]: the hover walk runs there, on the UI's own
//!   thread, before the job.
//!
//! The walk: a UI system's screen stack (`+0x5C` depth, `+0x60` entries; entry `+0x2C` count,
//! `+0x30` focus wrappers `{object, u8 kind: 0 controller, 1 manager}`) -> each screen's focus tree
//! (controller: children `+0x60` / count `+0x68`, list flag `+0x1A8`; manager: `+0x58` / `+0x60`,
//! `+0x198`), node `+0x30 -> +0x10` its widget. Widgets: `+0x70` parent, `+0x148` flags (0x400
//! hidden), `+0x155` visible, `+0x16C` / `+0x170` children. The smallest focusable widget or list
//! row under the pointer gets the focus through the game's own setters. Every structure is read
//! through [`crate::peek`] (no faults); a game helper is only called on objects whose vtable lies
//! in the game image, and after the checks the first version needed (parent chains, the `+0x78`
//! lists `is_focusable` walks).
//!
//! The pointer: the Windows cursor when the host shows it over the game, else a pointer of the
//! plug-in's own that the mouse moves (the highlight shows where it is).

use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, AtomicU8, AtomicUsize, Ordering};

use crate::peek::{obj, ptr, r16, r32, r64, r8, rel as h_rel};

const UI_VTABLE_SLOT: usize = 0x0619_E1A0;
const UI_MESSAGE: usize = 0x0583_F9B0;
const UI_VTABLE: usize = 0x0619_E180;
const UI_FRAME: u32 = 0x00CA_B350;
const UI_FRAME_CALLS: [u32; 2] = [0x00CA_B155, 0x022B_32D9];
const GET_BOUNDS: usize = 0x0108_ABF0;
const IS_FOCUSABLE_CTRL: usize = 0x0232_F250;
const IS_FOCUSABLE_MGR: usize = 0x02A2_95F0;
const DYN_LIST: usize = 0x008E_84E0;
const LIST_ITEM_ID: usize = 0x02A2_BC50;
const CTRL_PROCESS_FOCUS: usize = 0x0232_E580;
const CTRL_SET_TARGET: usize = 0x0232_F300;
const MGR_PROCESS_FOCUS: usize = 0x02A2_8670;
const MGR_SET_TARGET: usize = 0x02A2_8820;
/// The highlight every selectable row has as a child (cards nest it 2 deep), and the phone's icons.
const ROW_HIGHLIGHT: usize = 0x061A_0F90;
const ICON_HIGHLIGHT: usize = 0x061A_7660;

const PROLOGUES: [(usize, [u8; 8]); 11] = [
    (UI_MESSAGE, [0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53]),
    (UI_FRAME as usize, [0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x48, 0x89]),
    (GET_BOUNDS, [0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x40, 0x48]),
    (IS_FOCUSABLE_CTRL, [0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x48, 0x8D]),
    (IS_FOCUSABLE_MGR, [0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x48, 0x8D]),
    (DYN_LIST, [0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x48, 0x8D]),
    (LIST_ITEM_ID, [0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x89, 0xD6]),
    (CTRL_PROCESS_FOCUS, [0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57]),
    (CTRL_SET_TARGET, [0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54]),
    (MGR_PROCESS_FOCUS, [0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53]),
    (MGR_SET_TARGET, [0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57]),
];

/// A menu has held still this long before the pointer moves its focus (screens being built).
const STEADY_MS: u64 = 120;
/// ... and has been open this long.
const MIN_OPEN_MS: u64 = 150;
/// After a wheel notch the hover waits until the pointer moves this far (share of the window).
const WHEEL_LOCK_MOVE: f32 = 0.012;

static BASE: AtomicUsize = AtomicUsize::new(0);
static INSTALLED: AtomicBool = AtomicBool::new(false);
/// Set by the step: a menu is up (not the map), the plug-in is on, the game's window in front.
static MENU_ON: AtomicBool = AtomicBool::new(false);
/// The pointer (0..1 each way, f32 bits).
static PX: AtomicU32 = AtomicU32::new(0x3F00_0000);
static PY: AtomicU32 = AtomicU32::new(0x3F00_0000);
/// Out to the step: the pointer is over something focusable / the hover is working this menu.
static ON_ITEM: AtomicBool = AtomicBool::new(false);
static ACTIVE: AtomicBool = AtomicBool::new(false);
static BUSY: AtomicBool = AtomicBool::new(false);
/// A wheel notch moved the selection with the pointer here (f32 bits; LOCKED 0 none).
static LOCKED: AtomicBool = AtomicBool::new(false);
static LOCK_X: AtomicU32 = AtomicU32::new(0);
static LOCK_Y: AtomicU32 = AtomicU32::new(0);
/// F11 asks for a dump of the focus trees (generation; taken by the next walk).
static DUMP_ASK: AtomicU32 = AtomicU32::new(0);
static DUMP_DONE: AtomicU32 = AtomicU32::new(0);
static DUMPS: AtomicU32 = AtomicU32::new(0);
/// The UI systems seen by the message handler (up to 16).
static SYSTEMS: [AtomicUsize; 16] = [const { AtomicUsize::new(0) }; 16];
static FREE_SINCE: AtomicU64 = AtomicU64::new(0);
/// Per UI system: screens signature, since when (ms), the pointer last walked.
static SIG: [AtomicU64; 16] = [const { AtomicU64::new(0) }; 16];
static SIG_SINCE: [AtomicU64; 16] = [const { AtomicU64::new(0) }; 16];
static LAST_PTR: [AtomicU64; 16] = [const { AtomicU64::new(u64::MAX) }; 16];
/// The list and item last asked for (not asked again).
static LAST_LIST: AtomicUsize = AtomicUsize::new(0);
static LAST_ITEM: AtomicU32 = AtomicU32::new(u32::MAX);
pub static WALKS: AtomicU64 = AtomicU64::new(0);
pub static FOCUS_MOVES: AtomicU64 = AtomicU64::new(0);

/// Whether the UI functions are the supported build's.
pub fn functions_match(base: usize, size: usize) -> bool {
    UI_VTABLE_SLOT + 8 <= size
        && PROLOGUES.iter().all(|&(rva, b)| {
            rva + b.len() <= size
                // SAFETY: inside the mapped image.
                && unsafe { core::slice::from_raw_parts((base + rva) as *const u8, b.len()) } == b
        })
        // SAFETY: as above.
        && unsafe { ((base + UI_VTABLE_SLOT) as *const usize).read_unaligned() } == base + UI_MESSAGE
}

pub fn sites() -> Vec<host::hooks::CallSite> {
    UI_FRAME_CALLS
        .iter()
        .map(|&call_rva| host::hooks::CallSite { call_rva, original_rva: UI_FRAME, replacement: ui_frame as *const core::ffi::c_void })
        .collect()
}

/// Points the UI system's message handler slot at [`ui_message`] (after the frame job's sites are in).
pub fn install_handler(base: usize) -> bool {
    BASE.store(base, Ordering::Release);
    let to = (ui_message as *const () as usize).to_le_bytes();
    // SAFETY: the vtable slot checked by functions_match; the old value is the stock handler.
    let ok = unsafe { host::hook::write(base + UI_VTABLE_SLOT, &to) };
    INSTALLED.store(ok, Ordering::Release);
    ok
}

pub fn installed() -> bool {
    INSTALLED.load(Ordering::Acquire)
}

/// The step's view: a menu is up, and where the pointer is.
pub fn set_pointer(on: bool, x: f32, y: f32) {
    let (x, y) = (x.clamp(0.0, 1.0), y.clamp(0.0, 1.0));
    PX.store(x.to_bits(), Ordering::Relaxed);
    PY.store(y.to_bits(), Ordering::Relaxed);
    if on && !MENU_ON.load(Ordering::Relaxed) {
        FREE_SINCE.store(host::sys::now_ms().max(1), Ordering::Relaxed);
        // The focus moves only once the pointer moves (not to wherever it rests as the menu
        // opens); until a walk finds it over empty space, a click picks the selected item.
        let key = (u64::from(x.to_bits()) << 32) | u64::from(y.to_bits());
        for p in &LAST_PTR {
            p.store(key, Ordering::Relaxed);
        }
        ON_ITEM.store(true, Ordering::Relaxed);
    }
    MENU_ON.store(on, Ordering::Release);
    if !on {
        ON_ITEM.store(false, Ordering::Relaxed);
        ACTIVE.store(false, Ordering::Relaxed);
        LOCKED.store(false, Ordering::Relaxed);
        ON_CONTROL.store(false, Ordering::Relaxed);
        DRAG.store(DRAG_NONE, Ordering::Relaxed);
        LR_STEPS.store(0, Ordering::Relaxed);
    }
}

/// The step's view of the left button while a menu is up (Settings arrows, sliders, scrollbar).
pub fn set_button(down: bool) {
    BUTTON.store(down, Ordering::Relaxed);
}

/// The left button belongs to a Settings control (`<` / `>`, a slider bar, the scrollbar) rather
/// than to accept: the step keeps it from pressing Enter.
pub fn on_control() -> bool {
    installed() && (ON_CONTROL.load(Ordering::Relaxed) || DRAG.load(Ordering::Relaxed) != DRAG_NONE)
}

/// Left / right steps the Settings controls asked for (negative: left). The step presses the native
/// Left / Right keys for them, one at a time.
pub fn take_lr() -> i32 {
    LR_STEPS.swap(0, Ordering::Relaxed)
}

/// A click in the menu should go through: the hover isn't working this menu, or the pointer is
/// over something it can focus.
pub fn click_allowed() -> bool {
    !installed() || !ACTIVE.load(Ordering::Relaxed) || ON_ITEM.load(Ordering::Relaxed)
}

/// The wheel moved the selection: the hover keeps off until the pointer moves away from here.
pub fn wheel_moved() {
    // The selection was picked on purpose: a click takes it wherever the pointer is.
    ON_ITEM.store(true, Ordering::Relaxed);
    LOCK_X.store(PX.load(Ordering::Relaxed), Ordering::Relaxed);
    LOCK_Y.store(PY.load(Ordering::Relaxed), Ordering::Relaxed);
    LOCKED.store(true, Ordering::Release);
}

pub fn ask_dump() {
    DUMP_ASK.fetch_add(1, Ordering::Relaxed);
}

/// Dumps written so far (the step logs new ones).
pub fn dumps() -> u32 {
    DUMPS.load(Ordering::Relaxed)
}

unsafe extern "system" fn ui_message(this: usize, a: usize, b: usize, c: usize) -> usize {
    let base = BASE.load(Ordering::Acquire);
    if ptr(this) && r64(this) == base + UI_VTABLE && !SYSTEMS.iter().any(|s| s.load(Ordering::Relaxed) == this) {
        if let Some(free) = SYSTEMS.iter().find(|s| s.load(Ordering::Relaxed) == 0) {
            let _ = free.compare_exchange(0, this, Ordering::AcqRel, Ordering::Relaxed);
        } else {
            // Full: the oldest goes (gone ones are dropped by the walk).
            SYSTEMS[0].store(this, Ordering::Relaxed);
        }
    }
    let f: unsafe extern "system" fn(usize, usize, usize, usize) -> usize = core::mem::transmute(base + UI_MESSAGE);
    f(this, a, b, c)
}

unsafe extern "system" fn ui_frame(job: usize) {
    let base = BASE.load(Ordering::Acquire);
    if installed() && !BUSY.swap(true, Ordering::Acquire) {
        frame(base);
        BUSY.store(false, Ordering::Release);
    }
    let f: unsafe extern "system" fn(usize) = core::mem::transmute(base + UI_FRAME as usize);
    f(job);
}

/// A UI system's screen stack, top first: (screen count, focus wrappers).
fn stack(ui: usize) -> Vec<(usize, usize)> {
    let depth = r32(ui + 0x5C) as usize;
    let at = r64(ui + 0x60);
    let mut out = Vec::new();
    if depth == 0 || depth > 64 || !ptr(at) {
        return out;
    }
    for k in (0..depth).rev() {
        let e = r64(at + 8 * k);
        if !ptr(e) {
            continue;
        }
        let (n, screens) = (r32(e + 0x2C) as usize, r64(e + 0x30));
        if (1..=64).contains(&n) && ptr(screens) {
            out.push((n, screens));
        }
    }
    out
}

fn frame(base: usize) {
    let ask = DUMP_ASK.load(Ordering::Relaxed);
    let dump = ask != DUMP_DONE.load(Ordering::Relaxed);
    if !MENU_ON.load(Ordering::Acquire) && !dump {
        return;
    }
    let now = host::sys::now_ms();
    let (px, py) = (f32::from_bits(PX.load(Ordering::Relaxed)), f32::from_bits(PY.load(Ordering::Relaxed)));
    let mut any = false;
    let mut settings = false;
    for (i, slot) in SYSTEMS.iter().enumerate() {
        let ui = slot.load(Ordering::Relaxed);
        if ui == 0 {
            continue;
        }
        if !ptr(ui) || r64(ui) != base + UI_VTABLE {
            slot.store(0, Ordering::Relaxed);
            continue;
        }
        let entries = stack(ui);
        if entries.is_empty() {
            continue;
        }
        if dump {
            write_dump(base, ui, &entries, px, py);
        }
        if MENU_ON.load(Ordering::Relaxed) {
            any |= walk(base, i, &entries, now, px, py);
            settings |= settings_controls(base, &entries, now, px, py);
        }
    }
    if dump {
        DUMP_DONE.store(ask, Ordering::Relaxed);
    }
    if !settings {
        ON_CONTROL.store(false, Ordering::Relaxed);
        DRAG.store(DRAG_NONE, Ordering::Relaxed);
    }
    PREV_BUTTON.store(BUTTON.load(Ordering::Relaxed), Ordering::Relaxed);
    ACTIVE.store(any, Ordering::Relaxed);
}

fn widget_of(holder: usize) -> Option<usize> {
    if !ptr(holder) {
        return None;
    }
    let w = r64(holder + 0x10);
    ptr(w).then_some(w)
}

fn visible(base: usize, w: usize) -> bool {
    obj(base, w) && r32(w + 0x148) & 0x400 == 0 && r8(w + 0x155) == 1
}

const HUD_PAUSE_MENU: u32 = 0x01C4_6AD2;
const HUD_FILE_PICKER: u32 = 0xB166_58E1;
const SYSTEM_PAUSE: usize = 0x0744_6278;

pub fn system_paused(base: usize) -> bool {
    r8(base + SYSTEM_PAUSE) == 1
}

pub fn pause_menu_open(base: usize) -> bool {
    system_paused(base) && hud_visible(base, HUD_PAUSE_MENU)
}

pub fn file_picker_screen(base: usize) -> Option<crate::menu_confirm::ConfirmScreen> {
    use crate::menu_confirm::ConfirmScreen;
    if !system_paused(base) || !hud_visible(base, HUD_FILE_PICKER) {
        return None;
    }
    let mut dialog = None;
    for system in &SYSTEMS {
        let ui = system.load(Ordering::Acquire);
        if !ptr(ui) || r64(ui) != base + UI_VTABLE {
            continue;
        }
        for (count, screens) in stack(ui) {
            for i in 0..count {
                let wrapper = r64(screens + 8 * i);
                if !ptr(wrapper) || r8(wrapper + 8) != 0 {
                    continue;
                }
                let node = r64(wrapper);
                if !obj(base, node) || r64(node) != base + 0x061B_9F10 {
                    continue;
                }
                let Some(widget) = widget_of(r64(node + 0x30)) else { continue };
                if r64(widget) != base + 0x0631_1FE0 || r32(widget + 0x16C) != 1 {
                    continue;
                }
                let children = r64(widget + 0x170);
                if !ptr(children) {
                    continue;
                }
                let list = r64(children);
                if !obj(base, list) || r64(list) != base + 0x0631_AD00 {
                    continue;
                }
                // Load has only the occupied slots, while save has the full list.
                let rows = r32(list + 0x16C);
                if !(1..=15).contains(&rows) || r32(node + 0x1A8) != rows {
                    continue;
                }
                match ConfirmScreen::file_picker(visible(base, widget), focus_active(node)) {
                    Some(ConfirmScreen::FileSlots) => return Some(ConfirmScreen::FileSlots),
                    Some(ConfirmScreen::FileDialog) => dialog = Some(ConfirmScreen::FileDialog),
                    _ => {}
                }
            }
        }
    }
    dialog
}

// Food, drinks and workout weights share a picker. Its list flags and the
// number of rows are item data and can change as new items come into view.
pub fn item_picker_open(base: usize) -> bool {
    for system in &SYSTEMS {
        let ui = system.load(Ordering::Acquire);
        if !ptr(ui) || r64(ui) != base + UI_VTABLE {
            continue;
        }
        let entries = stack(ui);
        let [(1, screens)] = entries.as_slice() else { continue };
        let wrapper = r64(*screens);
        if !ptr(wrapper) || r8(wrapper + 8) != 0 {
            continue;
        }
        let node = r64(wrapper);
        let (_, count_at, list_at, _) = layout(false);
        if !obj(base, node) || r64(node) != base + 0x061B_9F10 || !focus_active(node)
            || r16(node + count_at) != 0 || r32(node + list_at) == 0
        {
            continue;
        }
        let Some(root) = widget_of(r64(node + 0x30)) else { continue };
        if !picker_widget_visible(base, root) || r64(root) != base + 0x0631_1FE0 || r32(root + 0x16C) != 1 {
            continue;
        }
        let children = r64(root + 0x170);
        let list = if ptr(children) { r64(children) } else { 0 };
        if picker_widget_visible(base, list) && r64(list) == base + 0x0631_B060 {
            return true;
        }
    }
    false
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum AtmScreen {
    Operation,
    Amount,
}

/// Identifies the focused ATM screen from its layout and controls.
pub fn atm_screen(base: usize) -> Option<AtmScreen> {
    for system in &SYSTEMS {
        let ui = system.load(Ordering::Acquire);
        if !ptr(ui) || r64(ui) != base + UI_VTABLE {
            continue;
        }
        let entries = stack(ui);
        let [(1, screens)] = entries.as_slice() else { continue };
        let wrapper = r64(*screens);
        if !ptr(wrapper) || r8(wrapper + 8) != 0 {
            continue;
        }
        let node = r64(wrapper);
        if !obj(base, node) || r64(node) != base + 0x061B_9F10 || !focus_active(node) {
            continue;
        }
        let Some(root) = widget_of(r64(node + 0x30)) else { continue };
        if !visible(base, root) || r64(root) != base + 0x0631_00A0 || r32(root + 0x16C) != 6 {
            continue;
        }
        let children = r64(root + 0x170);
        if !ptr(children) {
            continue;
        }
        let operation = r64(children + 16);
        let panel = r64(children + 24);
        if !visible(base, operation) || !visible(base, panel) || r64(panel) != base + 0x0631_0470 {
            continue;
        }
        match r64(operation).checked_sub(base) {
            Some(0x0631_0470) if r32(node + 0x1A8) == 4
                && (2..6).all(|i| {
                    let button = r64(children + 8 * i);
                    obj(base, button) && r64(button) == base + 0x0631_0470
                }) => return Some(AtmScreen::Operation),
            Some(0x0631_AD00) if r32(node + 0x1A8) == 3 && r32(panel + 0x16C) == 2 => {
                let panel_children = r64(panel + 0x170);
                if !ptr(panel_children) { continue; }
                let amount_panel = r64(panel_children + 8);
                if !visible(base, amount_panel) || r64(amount_panel) != base + 0x0631_00A0
                    || r32(amount_panel + 0x16C) != 7
                {
                    continue;
                }
                let controls = r64(amount_panel + 0x170);
                if ptr(controls) && [3, 6].into_iter().all(|i| {
                    let arrow = r64(controls + 8 * i);
                    visible(base, arrow) && r64(arrow) == base + 0x0619_DBA0
                }) {
                    return Some(AtmScreen::Amount);
                }
            }
            _ => {}
        }
    }
    None
}

fn picker_widget_visible(base: usize, widget: usize) -> bool {
    obj(base, widget) && crate::picker::widget_visible(r32(widget + 0x148), r8(widget + 0x155))
}

fn focus_active(node: usize) -> bool {
    ptr(node) && {
        let p = r64(node + 0x48);
        ptr(p) && r8(p + 0x20) != 0
    }
}

fn top_root(mut w: usize) -> usize {
    for _ in 0..16 {
        let parent = r64(w + 0x70);
        if !ptr(parent) || parent == w {
            break;
        }
        w = parent;
    }
    w
}

/// Whether the game's bounds function may be called on `w`: it calls each parent's vtable `+0x18`
/// up the `+0x70` chain, so every parent must be an object of the image.
fn bounds_safe(base: usize, w: usize) -> bool {
    if !obj(base, w) {
        return false;
    }
    let mut p = r64(w + 0x70);
    for _ in 0..32 {
        if p == 0 {
            return true;
        }
        if !obj(base, p) {
            return false;
        }
        let next = r64(p + 0x70);
        if next == p {
            return true;
        }
        p = next;
    }
    false
}

#[repr(C, align(16))]
struct Rect([f32; 4]);

fn bounds(base: usize, w: usize) -> Option<[f32; 4]> {
    if !bounds_safe(base, w) {
        return None;
    }
    let mut r = Rect([0.0; 4]);
    // SAFETY: the game's bounds function (prologue checked) on a widget whose chain was checked.
    unsafe {
        let f: unsafe extern "system" fn(usize, *mut Rect) = core::mem::transmute(base + GET_BOUNDS);
        f(w, &mut r);
    }
    (r.0.iter().all(|v| v.is_finite()) && r.0[2] > 1e-4 && r.0[3] > 1e-4).then_some(r.0)
}

fn contains(r: [f32; 4], px: f32, py: f32) -> Option<f32> {
    let [x, y, w, h] = r;
    const EPS: f32 = 0.001;
    (px >= x - EPS && px <= x + w + EPS && py >= y - EPS && py <= y + h + EPS).then_some(w * h)
}

/// `r` entirely inside `clip` (1 px slack; no clip: yes). A row only partly in its list's view made
/// the game scroll under a still pointer.
fn inside(r: [f32; 4], clip: Option<[f32; 4]>) -> bool {
    let Some([cx, cy, cw, ch]) = clip else { return true };
    let [x, y, w, h] = r;
    x >= cx - 1.0 && y >= cy - 1.0 && x + w <= cx + cw + 1.0 && y + h <= cy + ch + 1.0
}

/// Hoverable inside `clip`: wholly inside, or (big cards of a carousel or grid) at least 40% visible
/// with the pointer inside the clip.
fn visible_in_clip(r: [f32; 4], clip: Option<[f32; 4]>, px: f32, py: f32) -> bool {
    if inside(r, clip) {
        return true;
    }
    let Some(c) = clip else { return true };
    if contains(c, px, py).is_none() {
        return false;
    }
    let [x, y, w, h] = r;
    if w < 300.0 || h < 300.0 {
        return false;
    }
    let ox = (x + w).min(c[0] + c[2]) - x.max(c[0]);
    let oy = (y + h).min(c[1] + c[3]) - y.max(c[1]);
    ox > 0.0 && oy > 0.0 && ox * oy >= 0.40 * (w * h)
}

fn has_highlight(base: usize, w: usize, depth: usize) -> bool {
    let count = r32(w + 0x16C) as usize;
    let arr = r64(w + 0x170);
    if count == 0 || count > 64 || !ptr(arr) {
        return false;
    }
    (0..count).any(|i| {
        let c = r64(arr + 8 * i);
        if !ptr(c) {
            return false;
        }
        let vt = r64(c);
        vt == base + ROW_HIGHLIGHT || (depth == 0 && vt == base + ICON_HIGHLIGHT) || (depth < 2 && has_highlight(base, c, depth + 1))
    })
}

fn dyn_list(base: usize, w: usize) -> bool {
    // SAFETY: the game's helper (prologue checked) on a visible widget of the image.
    unsafe { core::mem::transmute::<usize, unsafe extern "system" fn(usize) -> usize>(base + DYN_LIST)(w) != 0 }
}

fn item_id(base: usize, list: usize, i: i32) -> i32 {
    // SAFETY: as dyn_list.
    unsafe { core::mem::transmute::<usize, unsafe extern "system" fn(usize, i32) -> i32>(base + LIST_ITEM_ID)(list, i) }
}

/// The list row under the point (the game's item id, area, partly clipped), nested lists included.
fn list_item(base: usize, w: usize, px: f32, py: f32, depth: usize, clip: Option<[f32; 4]>) -> Option<(i32, f32, bool)> {
    if depth > 5 || !visible(base, w) {
        return None;
    }
    let count = r32(w + 0x16C) as i32;
    let arr = r64(w + 0x170);
    if !(1..=512).contains(&count) || !ptr(arr) {
        return None;
    }
    let is_list = dyn_list(base, w);
    let mut best: Option<(i32, f32, bool)> = None;
    for i in 0..count {
        let c = r64(arr + 8 * i as usize);
        if !visible(base, c) {
            continue;
        }
        if let Some(found) = list_item(base, c, px, py, depth + 1, clip) {
            if best.is_none_or(|b| found.1 < b.1) {
                best = Some(found);
            }
        }
        if is_list && has_highlight(base, c, 0) {
            if let Some(r) = bounds(base, c).filter(|r| visible_in_clip(*r, clip, px, py)) {
                if let Some(area) = contains(r, px, py) {
                    if best.is_none_or(|b| area < b.1) {
                        let id = item_id(base, w, i);
                        if id != -1 {
                            best = Some((id, area, !inside(r, clip)));
                        }
                    }
                }
            }
        }
    }
    best
}

/// The visible direct row of `w` under the point, by index (lists whose controller can't be asked),
/// through single-child scroll containers (carousels of cards).
fn row_under(base: usize, mut w: usize, px: f32, py: f32) -> Option<(i32, f32, bool)> {
    let clip = bounds(base, w);
    if !visible(base, w) {
        return None;
    }
    for _ in 0..2 {
        let arr = r64(w + 0x170);
        if r32(w + 0x16C) == 1 && ptr(arr) {
            let only = r64(arr);
            if visible(base, only) && r32(only + 0x16C) > 1 {
                w = only;
                continue;
            }
        }
        break;
    }
    let count = r32(w + 0x16C) as i32;
    let arr = r64(w + 0x170);
    if !(1..=512).contains(&count) || !ptr(arr) {
        return None;
    }
    let mut best: Option<(i32, f32, bool)> = None;
    for i in 0..count {
        let c = r64(arr + 8 * i as usize);
        if !visible(base, c) || !has_highlight(base, c, 0) {
            continue;
        }
        if let Some(r) = bounds(base, c).filter(|r| visible_in_clip(*r, clip, px, py)) {
            if let Some(area) = contains(r, px, py) {
                if best.is_none_or(|b| area < b.1) {
                    best = Some((i, area, !inside(r, clip)));
                }
            }
        }
    }
    best
}

/// Whether `is_focusable` may be called on `node`: it calls the vtable `+0x18` of every entry of
/// the list at `+0x78` ({entries, u16 count}) unchecked, and some nodes hold other values there.
fn focusable_safe(base: usize, node: usize) -> bool {
    let list = r64(node + 0x78);
    if list == 0 {
        return true;
    }
    if !ptr(list) {
        return false;
    }
    let entries = r64(list);
    let count = r16(list + 8) as usize;
    if count == 0 {
        return true;
    }
    count <= 64 && ptr(entries) && (0..count).all(|i| {
        let e = r64(entries + 8 * i);
        e == 0 || obj(base, e)
    })
}

#[derive(Clone, Copy)]
enum Act {
    Widget { root: usize, widget: usize, mgr: bool },
    Item { root: usize, list: usize, list_widget: usize, id: i32, mgr: bool },
}

struct Pick {
    area: f32,
    clipped: bool,
    act: Act,
}

fn consider(best: &mut Option<Pick>, area: f32, clipped: bool, act: Act) {
    if area > 0.0 && best.as_ref().is_none_or(|b| area < b.area) {
        *best = Some(Pick { area, clipped, act });
    }
}

fn layout(mgr: bool) -> (usize, usize, usize, usize) {
    if mgr { (0x58, 0x60, 0x198, IS_FOCUSABLE_MGR) } else { (0x60, 0x68, 0x1A8, IS_FOCUSABLE_CTRL) }
}

fn is_focusable(base: usize, f: usize, node: usize) -> bool {
    // SAFETY: the game's is_focusable (prologue checked), on a node that passed focusable_safe.
    unsafe { core::mem::transmute::<usize, unsafe extern "system" fn(usize) -> u8>(base + f)(node) != 0 }
}

#[allow(clippy::too_many_arguments)]
fn tree(base: usize, root: usize, node: usize, mgr: bool, px: f32, py: f32, depth: usize, best: &mut Option<Pick>) {
    if depth > 6 || !obj(base, node) || !focus_active(node) {
        return;
    }
    let (kids_at, count_at, list_at, focusable) = layout(mgr);
    let count = r16(node + count_at) as usize;
    let kids = r64(node + kids_at);
    if count > 0 && count <= 256 && ptr(kids) {
        for i in 0..count {
            let child = r64(kids + 8 * i);
            if !obj(base, child) || !focus_active(child) {
                continue;
            }
            let Some(cw) = widget_of(r64(child + 0x30)) else { continue };
            if !visible(base, cw) {
                continue;
            }
            let sub = r16(child + count_at);
            if sub > 0 {
                tree(base, root, child, mgr, px, py, depth + 1, best);
            }
            if !focusable_safe(base, child) || !is_focusable(base, focusable, child) {
                continue;
            }
            if r32(child + list_at) != 0 {
                if let Some((id, area, clipped)) = list_item(base, cw, px, py, 0, bounds(base, cw)) {
                    consider(best, area, clipped, Act::Item { root, list: child, list_widget: cw, id, mgr });
                }
            } else if sub == 0 {
                if let Some(area) = bounds(base, cw).and_then(|r| contains(r, px, py)) {
                    consider(best, area, false, Act::Widget { root, widget: cw, mgr });
                }
            }
        }
    } else if r32(node + list_at) != 0 {
        if let Some(nw) = widget_of(r64(node + 0x30)) {
            let safe = focusable_safe(base, node);
            let listed = if safe && is_focusable(base, focusable, node) { list_item(base, nw, px, py, 0, bounds(base, nw)) } else { None };
            match listed {
                Some((id, area, clipped)) => consider(best, area, clipped, Act::Item { root, list: node, list_widget: nw, id, mgr }),
                // A list whose controller can't be asked (the pause menu's): the game's ids of
                // nested rows first, else the direct row under the pointer by index.
                None if !safe => {
                    let found = list_item(base, nw, px, py, 0, bounds(base, nw)).or_else(|| row_under(base, nw, px, py));
                    if let Some((id, area, clipped)) = found {
                        consider(best, area, clipped, Act::Item { root, list: node, list_widget: nw, id, mgr });
                    }
                }
                None => {}
            }
        }
    }
}

#[repr(C)]
struct Target {
    widget: usize,
    slot: i32,
    sub: i32,
    id0: i32,
    id1: i32,
}

/// One UI system's turn: moves the focus to what's under the pointer, when the menu holds still and
/// the pointer moved. Returns whether this menu is one the hover works (for click gating).
fn walk(base: usize, i: usize, entries: &[(usize, usize)], now: u64, nx: f32, ny: f32) -> bool {
    let count: usize = entries.iter().map(|e| e.0).sum();
    let sig = entries.iter().fold(0u64, |a, &(c, sc)| {
        let first = if ptr(sc) { r64(sc) } else { 0 };
        let o = if ptr(first) { r64(first) } else { 0 };
        a.rotate_left(7) ^ (c as u64) ^ (sc as u64).rotate_left(17) ^ (first as u64).rotate_left(29) ^ (o as u64).rotate_left(41)
    });
    if SIG[i].swap(sig, Ordering::Relaxed) != sig {
        SIG_SINCE[i].store(now, Ordering::Relaxed);
    }
    let steady = now.saturating_sub(SIG_SINCE[i].load(Ordering::Relaxed)) >= STEADY_MS;
    let open = now.saturating_sub(FREE_SINCE.load(Ordering::Relaxed)) >= MIN_OPEN_MS;
    if !steady || !open || !(1..=256).contains(&count) {
        return false;
    }
    let key = (u64::from(nx.to_bits()) << 32) | u64::from(ny.to_bits());
    if LAST_PTR[i].swap(key, Ordering::Relaxed) == key {
        return true;
    }
    if LOCKED.load(Ordering::Acquire) {
        let (lx, ly) = (f32::from_bits(LOCK_X.load(Ordering::Relaxed)), f32::from_bits(LOCK_Y.load(Ordering::Relaxed)));
        if (nx - lx).abs() < WHEEL_LOCK_MOVE && (ny - ly).abs() < WHEEL_LOCK_MOVE {
            return true;
        }
        LOCKED.store(false, Ordering::Relaxed);
    }
    WALKS.fetch_add(1, Ordering::Relaxed);
    let mut best: Option<Pick> = None;
    for &(n, screens) in entries {
        for s in 0..n {
            let wrapper = r64(screens + 8 * s);
            if !ptr(wrapper) {
                continue;
            }
            let kind = r8(wrapper + 8);
            let o = r64(wrapper);
            if kind > 1 || !obj(base, o) || !focus_active(o) {
                continue;
            }
            let Some(root_w) = widget_of(r64(o + 0x30)) else { continue };
            if !visible(base, root_w) {
                continue;
            }
            let (px, py) = match bounds(base, top_root(root_w)) {
                Some([rx, ry, rw, rh]) => (rx + nx * rw, ry + ny * rh),
                None => (nx, ny),
            };
            tree(base, o, o, kind == 1, px, py, 0, &mut best);
        }
    }
    let Some(Pick { act, clipped, .. }) = best else {
        ON_ITEM.store(false, Ordering::Relaxed);
        return true;
    };
    ON_ITEM.store(true, Ordering::Relaxed);
    // An edge card only partly in view: the game scrolls it in; hold still until the pointer moves,
    // or the carousel runs on to its end.
    if clipped {
        LOCK_X.store(nx.to_bits(), Ordering::Relaxed);
        LOCK_Y.store(ny.to_bits(), Ordering::Relaxed);
        LOCKED.store(true, Ordering::Release);
    }
    let target = |w: usize| Target { widget: w, slot: -1, sub: -1, id0: -1, id1: -1 };
    // SAFETY: the game's focus setters (prologues checked), on the tree's own objects.
    unsafe {
        let set_ctrl: unsafe extern "system" fn(usize, *const Target, u32) = core::mem::transmute(base + CTRL_SET_TARGET);
        let set_mgr: unsafe extern "system" fn(usize, *const Target, u32) = core::mem::transmute(base + MGR_SET_TARGET);
        let focus_ctrl: unsafe extern "system" fn(usize, u32, u8) = core::mem::transmute(base + CTRL_PROCESS_FOCUS);
        let focus_mgr: unsafe extern "system" fn(usize, u32, u8) = core::mem::transmute(base + MGR_PROCESS_FOCUS);
        let set = |root: usize, w: usize, mgr: bool| {
            let t = target(w);
            if mgr { set_mgr(root, &t, 2) } else { set_ctrl(root, &t, 3) }
        };
        match act {
            Act::Widget { root, widget, mgr } => {
                set(root, widget, mgr);
                FOCUS_MOVES.fetch_add(1, Ordering::Relaxed);
            }
            Act::Item { root, list, list_widget, id, mgr } => {
                if list != root {
                    set(root, list_widget, mgr);
                }
                // The list's current item (+0x19C controller / +0x190 manager) and its request
                // (+0x180 / +0x178, then -1): written, then the game's ProcessFocus takes it.
                let (cur, req) = if mgr { (0x190, 0x178) } else { (0x19C, 0x180) };
                let repeat = LAST_LIST.swap(list, Ordering::Relaxed) == list && LAST_ITEM.swap(id as u32, Ordering::Relaxed) == id as u32;
                if !repeat {
                    LAST_ITEM.store(id as u32, Ordering::Relaxed);
                }
                if !repeat && r32(list + cur) as i32 != id {
                    ((list + req) as *mut u32).write_unaligned(id as u32);
                    ((list + req + 4) as *mut u32).write_unaligned(u32::MAX);
                    if mgr { focus_mgr(list, 2, 1) } else { focus_ctrl(list, 3, 1) }
                    FOCUS_MOVES.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
    }
    true
}

// --- Settings: the rows' < > arrows, 1-10 slider bars and the list's scrollbar --------------------
//
// The Settings screen is a controller (vtable 0x1461B9F10) whose widget is a scroll viewport holding
// one dyn list (0x14631B060); the list's rows each hold a value cluster (0x14631AD00) whose children
// [3] and [4] are the `<` and `>` arrows (0x146310470). A click on an arrow (held: repeats) or a drag
// along a slider bar becomes native Left / Right presses for the focused row, the keys the game
// itself reads (FRONTEND_LEFT / GAME_MENU_DECREASE_SLIDER and the right ones). A press on the strip
// right of the list, or a drag down it, moves the focus to that share of the list's items (the
// controller's +0x1A8 holds all of them, not only the rows built), which scrolls them into view.
// The focus moves through the same request + ProcessFocus as the hover. No hooks of its own.

const SETTINGS_CTRL: usize = 0x061B_9F10;
const SETTINGS_DYN_LIST: usize = 0x0631_B060;
const SETTINGS_CLUSTER: usize = 0x0631_AD00;
const SETTINGS_ARROW: usize = 0x0631_0470;
/// A held arrow repeats after this long, then every ARROW_REPEAT_MS.
const ARROW_FIRST_MS: u64 = 280;
const ARROW_REPEAT_MS: u64 = 145;
/// The scrollbar strip: from just left of the list's right edge to this far right (share of the
/// window's width).
const TRACK_LEFT: f32 = 0.004;
const TRACK_RIGHT: f32 = 0.022;

const DRAG_NONE: u8 = 0;
const DRAG_ARROW: u8 = 1;
const DRAG_SLIDER: u8 = 2;
const DRAG_TRACK: u8 = 3;

/// The left button (from the step), and as the last frame saw it.
static BUTTON: AtomicBool = AtomicBool::new(false);
static PREV_BUTTON: AtomicBool = AtomicBool::new(false);
/// The pointer is over a Settings control (the left button goes to it).
static ON_CONTROL: AtomicBool = AtomicBool::new(false);
/// The pointer position the last hit test ran for.
static CONTROL_PTR: AtomicU64 = AtomicU64::new(u64::MAX);
/// Left / right steps for the step to press (negative: left).
static LR_STEPS: AtomicI32 = AtomicI32::new(0);
/// What the held left button is doing: DRAG_*; an arrow's direction and next repeat; a slider's
/// anchor x and pixels per step (f32 bits).
static DRAG: AtomicU8 = AtomicU8::new(DRAG_NONE);
static DRAG_DIR: AtomicI32 = AtomicI32::new(0);
static DRAG_NEXT: AtomicU64 = AtomicU64::new(0);
static SLIDER_X: AtomicU32 = AtomicU32::new(0);
static SLIDER_STEP: AtomicU32 = AtomicU32::new(0);

#[derive(Clone, Copy)]
struct SettingsList {
    ctrl: usize,
    root: usize,
    inner: usize,
}

#[derive(Clone, Copy)]
enum Hit {
    /// `<` (-1) or `>` (+1).
    Arrow(i32),
    /// The value / slider bar, this wide (pixels).
    Slider(f32),
}

/// The Settings list's dyn list: the viewport's only child, or the widget itself.
fn settings_inner(base: usize, root: usize) -> Option<usize> {
    if !visible(base, root) {
        return None;
    }
    let count = r32(root + 0x16C) as i32;
    let arr = r64(root + 0x170);
    if count == 1 && ptr(arr) {
        let only = r64(arr);
        if visible(base, only) && r64(only) == base + SETTINGS_DYN_LIST && (2..=512).contains(&(r32(only + 0x16C) as i32)) {
            return Some(only);
        }
    }
    (r64(root) == base + SETTINGS_DYN_LIST && (2..=512).contains(&count)).then_some(root)
}

/// The Settings controller on the screen stack, if it has the focus.
fn settings_list(base: usize, entries: &[(usize, usize)]) -> Option<SettingsList> {
    for &(n, screens) in entries {
        for s in 0..n {
            let wrapper = r64(screens + 8 * s);
            if !ptr(wrapper) || r8(wrapper + 8) != 0 {
                continue;
            }
            let ctrl = r64(wrapper);
            if !obj(base, ctrl) || r64(ctrl) != base + SETTINGS_CTRL || !focus_active(ctrl) {
                continue;
            }
            let Some(root) = widget_of(r64(ctrl + 0x30)) else { continue };
            if let Some(inner) = settings_inner(base, root) {
                return Some(SettingsList { ctrl, root, inner });
            }
        }
    }
    None
}

/// The list's selectable rows (widget, item id), section headers left out.
fn settings_rows(base: usize, inner: usize) -> Vec<(usize, i32)> {
    let count = r32(inner + 0x16C) as i32;
    let arr = r64(inner + 0x170);
    let mut rows = Vec::new();
    if !(1..=512).contains(&count) || !ptr(arr) {
        return rows;
    }
    let is_list = dyn_list(base, inner);
    for i in 0..count {
        let c = r64(arr + 8 * i as usize);
        if !visible(base, c) || !has_highlight(base, c, 0) {
            continue;
        }
        let id = if is_list { item_id(base, inner, i) } else { i };
        if id >= 0 {
            rows.push((c, id));
        }
    }
    rows
}

/// A row's `<` / `>` arrow or its value / slider bar under the point.
fn row_hit(base: usize, w: usize, px: f32, py: f32, depth: usize) -> Option<Hit> {
    if depth > 3 || !visible(base, w) {
        return None;
    }
    let count = r32(w + 0x16C) as usize;
    let arr = r64(w + 0x170);
    if count == 0 || count > 16 || !ptr(arr) {
        return None;
    }
    if r64(w) == base + SETTINGS_CLUSTER && count >= 5 {
        let mut left_x = None;
        for (idx, dir) in [(3usize, -1i32), (4, 1)] {
            let arrow = r64(arr + 8 * idx);
            if visible(base, arrow) && r64(arrow) == base + SETTINGS_ARROW {
                if let Some(r) = bounds(base, arrow) {
                    if idx == 3 {
                        left_x = Some(r[0]);
                    }
                    if contains(r, px, py).is_some() {
                        return Some(Hit::Arrow(dir));
                    }
                }
            }
        }
        // Left of `<` inside the cluster: the value / slider bar.
        if let Some([cx, cy, cw, ch]) = bounds(base, w) {
            let bar_end = left_x.unwrap_or(cx + cw);
            if px >= cx - 120.0 && px < bar_end && py >= cy && py <= cy + ch {
                return Some(Hit::Slider((bar_end - cx).max(160.0)));
            }
        }
    }
    for i in 0..count {
        if let Some(hit) = row_hit(base, r64(arr + 8 * i), px, py, depth + 1) {
            return Some(hit);
        }
    }
    // A bare 1-10 bar with no arrows: the row's child [2], wide (on/off boxes are 64 x 64).
    if depth == 0 && count >= 3 {
        let bar = r64(arr + 16);
        if visible(base, bar) {
            if let Some(r) = bounds(base, bar) {
                if r[2] >= 180.0 && contains(r, px, py).is_some() {
                    return Some(Hit::Slider(r[2]));
                }
            }
        }
    }
    None
}

/// The scrollbar strip, as shares of the window: (x0, x1, y0, y1).
fn track(base: usize, root: usize) -> Option<(f32, f32, f32, f32)> {
    let [rx, ry, rw, rh] = bounds(base, root)?;
    let [tx, ty, tw, th] = bounds(base, top_root(root))?;
    if tw <= 1.0 || th <= 1.0 || rw <= 1.0 || rh <= 1.0 {
        return None;
    }
    let right = (rx + rw - tx) / tw;
    Some((right - TRACK_LEFT, right + TRACK_RIGHT, (ry - ty) / th, (ry + rh - ty) / th))
}

/// Asks the Settings controller to focus item `id` (it scrolls the item into view).
fn focus_item(base: usize, ctrl: usize, id: i32) {
    if r32(ctrl + 0x19C) as i32 == id {
        return;
    }
    LAST_LIST.store(ctrl, Ordering::Relaxed);
    LAST_ITEM.store(id as u32, Ordering::Relaxed);
    // SAFETY: the controller's request fields, then the game's ProcessFocus (prologue checked), as
    // the hover does.
    unsafe {
        ((ctrl + 0x180) as *mut u32).write_unaligned(id as u32);
        ((ctrl + 0x184) as *mut u32).write_unaligned(u32::MAX);
        let focus_ctrl: unsafe extern "system" fn(usize, u32, u8) = core::mem::transmute(base + CTRL_PROCESS_FOCUS);
        focus_ctrl(ctrl, 3, 1);
    }
    FOCUS_MOVES.fetch_add(1, Ordering::Relaxed);
}

/// The scrollbar at height `ny`: the focus goes to that share of all the list's items. Rows outside
/// the built window: the window's nearest edge row, so the list moves toward it each frame and stops
/// once it is built (no running on, as a middle-click scroll would).
fn scroll_to(base: usize, list: SettingsList, y0: f32, y1: f32, ny: f32) {
    let rows = settings_rows(base, list.inner);
    if rows.len() < 2 || y1 <= y0 {
        return;
    }
    let (first, last) = (rows[0].1, rows[rows.len() - 1].1);
    let all = r32(list.ctrl + 0x1A8) as i32;
    let total = if (2..=512).contains(&all) { all } else { (last + 1).max(rows.len() as i32) };
    let t = ((ny - y0) / (y1 - y0)).clamp(0.0, 1.0);
    let want = ((t * (total - 1) as f32 + 0.5) as i32).clamp(0, total - 1);
    let id = if want <= first {
        first
    } else if want >= last {
        last
    } else {
        rows.iter().map(|r| r.1).min_by_key(|id| (id - want).abs()).unwrap_or(want)
    };
    focus_item(base, list.ctrl, id);
}

/// One frame of the Settings controls. Returns whether the Settings list is up.
fn settings_controls(base: usize, entries: &[(usize, usize)], now: u64, nx: f32, ny: f32) -> bool {
    let Some(list) = settings_list(base, entries) else { return false };
    let button = BUTTON.load(Ordering::Relaxed);
    let pressed = button && !PREV_BUTTON.load(Ordering::Relaxed);
    if !button {
        DRAG.store(DRAG_NONE, Ordering::Relaxed);
    }
    let (px, py) = match bounds(base, top_root(list.root)) {
        Some([rx, ry, rw, rh]) => (rx + nx * rw, ry + ny * rh),
        None => (nx, ny),
    };
    let strip = track(base, list.root);
    let on_track = strip.is_some_and(|(x0, x1, y0, y1)| nx >= x0 && nx <= x1 && ny >= y0 && ny <= y1);
    // What is under the pointer: only looked up when it moved, or on a press.
    let key = (u64::from(nx.to_bits()) << 32) | u64::from(ny.to_bits());
    let moved = CONTROL_PTR.swap(key, Ordering::Relaxed) != key;
    let mut hit: Option<(Hit, i32)> = None;
    if !on_track && (moved || pressed) && DRAG.load(Ordering::Relaxed) == DRAG_NONE {
        let clip = bounds(base, list.root);
        for (row, id) in settings_rows(base, list.inner) {
            let Some(r) = bounds(base, row) else { continue };
            if !visible_in_clip(r, clip, px, py) || contains(r, px, py).is_none() {
                continue;
            }
            hit = row_hit(base, row, px, py, 0).map(|h| (h, id));
            break;
        }
    }
    if DRAG.load(Ordering::Relaxed) == DRAG_NONE && (moved || pressed) {
        ON_CONTROL.store(on_track || hit.is_some(), Ordering::Relaxed);
    }
    if pressed {
        if on_track {
            DRAG.store(DRAG_TRACK, Ordering::Relaxed);
        } else if let Some((h, id)) = hit {
            focus_item(base, list.ctrl, id);
            match h {
                Hit::Arrow(dir) => {
                    LR_STEPS.fetch_add(dir, Ordering::Relaxed);
                    DRAG_DIR.store(dir, Ordering::Relaxed);
                    DRAG_NEXT.store(now + ARROW_FIRST_MS, Ordering::Relaxed);
                    DRAG.store(DRAG_ARROW, Ordering::Relaxed);
                }
                Hit::Slider(width) => {
                    SLIDER_X.store(px.to_bits(), Ordering::Relaxed);
                    SLIDER_STEP.store((width / 10.0).clamp(18.0, 48.0).to_bits(), Ordering::Relaxed);
                    DRAG.store(DRAG_SLIDER, Ordering::Relaxed);
                }
            }
        }
    }
    if !button {
        return true;
    }
    match DRAG.load(Ordering::Relaxed) {
        DRAG_ARROW if now >= DRAG_NEXT.load(Ordering::Relaxed) => {
            LR_STEPS.fetch_add(DRAG_DIR.load(Ordering::Relaxed), Ordering::Relaxed);
            DRAG_NEXT.store(now + ARROW_REPEAT_MS, Ordering::Relaxed);
        }
        DRAG_SLIDER => {
            let anchor = f32::from_bits(SLIDER_X.load(Ordering::Relaxed));
            let step = f32::from_bits(SLIDER_STEP.load(Ordering::Relaxed));
            let steps = ((px - anchor) / step) as i32;
            if steps != 0 {
                SLIDER_X.store((anchor + steps as f32 * step).to_bits(), Ordering::Relaxed);
                LR_STEPS.fetch_add(steps, Ordering::Relaxed);
            }
        }
        DRAG_TRACK => {
            if let Some((_, _, y0, y1)) = strip {
                scroll_to(base, list, y0, y1, ny);
            }
            // The rows move under a still pointer: the hover waits until it moves away.
            wheel_moved();
        }
        _ => {}
    }
    true
}

// --- F11: the focus trees, to truekeys-menu-tree-<n>.txt -------------------------------------------

const DUMP_LINES: usize = 6000;

fn d_widget(base: usize, w: usize, px: f32, py: f32) -> String {
    if !ptr(w) {
        return alloc::format!("widget {w:#x} (not a pointer)");
    }
    let flags = r32(w + 0x148);
    let b = bounds(base, w);
    alloc::format!(
        "widget {w:#x} vt {} flags148 {flags:#x}{} b153 {} b155 {} visible {} bounds {} {}",
        h_rel(base, r64(w)),
        if flags & 0x400 != 0 { " (hidden)" } else { "" },
        r8(w + 0x153),
        r8(w + 0x155),
        visible(base, w),
        b.map_or(String::from("none"), |[x, y, bw, bh]| alloc::format!("[{x:.1},{y:.1} {bw:.1}x{bh:.1}]")),
        if b.and_then(|r| contains(r, px, py)).is_some() { "<== POINTER" } else { "" }
    )
}

fn d_list(base: usize, w: usize, px: f32, py: f32, depth: usize, out: &mut Vec<String>) {
    if depth > 5 || out.len() >= DUMP_LINES || !obj(base, w) {
        return;
    }
    let count = r32(w + 0x16C) as i32;
    let arr = r64(w + 0x170);
    if !(1..=512).contains(&count) || !ptr(arr) {
        return;
    }
    let is_list = dyn_list(base, w);
    let pad = "  ".repeat(depth + 3);
    out.push(alloc::format!("{pad}children of {w:#x}: {count} (dyn list: {is_list})"));
    for i in 0..count {
        if out.len() >= DUMP_LINES {
            return;
        }
        let c = r64(arr + 8 * i as usize);
        let id = if is_list && obj(base, c) { alloc::format!(" id0 {}", item_id(base, w, i)) } else { String::new() };
        out.push(alloc::format!("{pad}  [{i}]{id} {}", d_widget(base, c, px, py)));
        d_list(base, c, px, py, depth + 1, out);
    }
}

fn d_node(base: usize, node: usize, mgr: bool, px: f32, py: f32, depth: usize, out: &mut Vec<String>) {
    if depth > 8 || out.len() >= DUMP_LINES {
        return;
    }
    let pad = "  ".repeat(depth + 2);
    if !obj(base, node) {
        out.push(alloc::format!("{pad}node {node:#x}: not an object"));
        return;
    }
    let (kids_at, count_at, list_at, focusable) = layout(mgr);
    let safe = focusable_safe(base, node);
    let f = if safe { alloc::format!("{}", is_focusable(base, focusable, node)) } else { String::from("not asked (unsafe +0x78 list)") };
    let w = widget_of(r64(node + 0x30)).unwrap_or(0);
    let cur = if mgr { r32(node + 0x190) as i32 } else { r32(node + 0x19C) as i32 };
    let count = r16(node + count_at) as usize;
    out.push(alloc::format!(
        "{pad}{} node {node:#x} vt {} active {} children {count} list_flag {:#x} focusable {f} current_item {cur}",
        if mgr { "MGR" } else { "CTRL" },
        h_rel(base, r64(node)),
        focus_active(node),
        r32(node + list_at)
    ));
    out.push(alloc::format!("{pad}  {}", d_widget(base, w, px, py)));
    if r32(node + list_at) != 0 && w != 0 {
        d_list(base, w, px, py, 0, out);
    }
    let kids = r64(node + kids_at);
    if count > 0 && count <= 256 && ptr(kids) {
        for i in 0..count {
            d_node(base, r64(kids + 8 * i), mgr, px, py, depth + 1, out);
        }
    }
}

fn write_dump(base: usize, ui: usize, entries: &[(usize, usize)], nx: f32, ny: f32) {
    let n = DUMPS.fetch_add(1, Ordering::Relaxed) + 1;
    let mut out: Vec<String> = Vec::new();
    out.push(alloc::format!("menu focus trees: UI system {ui:#x} vt {}, pointer {nx:.4},{ny:.4}, {} stack entries", h_rel(base, r64(ui)), entries.len()));
    for (k, &(count, screens)) in entries.iter().enumerate() {
        out.push(alloc::format!("== stack entry {k} (top first): {count} screens at {screens:#x}"));
        for s in 0..count {
            let wrapper = r64(screens + 8 * s);
            let kind = r8(wrapper + 8);
            let o = r64(wrapper);
            let root = widget_of(r64(o + 0x30)).unwrap_or(0);
            let top = if root != 0 { top_root(root) } else { 0 };
            let tb = bounds(base, top);
            let (px, py) = match tb {
                Some([rx, ry, rw, rh]) => (rx + nx * rw, ry + ny * rh),
                None => (nx, ny),
            };
            out.push(alloc::format!("  screen {s}: kind {kind} object {o:#x} vt {} pointer at {px:.1},{py:.1}", h_rel(base, r64(o))));
            out.push(alloc::format!("    root {}", d_widget(base, root, px, py)));
            if kind <= 1 {
                d_node(base, o, kind == 1, px, py, 0, &mut out);
            }
        }
    }
    if out.len() >= DUMP_LINES {
        out.push(String::from("... cut"));
    }
    let mut text = out.join("\n");
    text.push('\n');
    let path = host::sys::WidePath::join(&[&host::sys::exe_dir()], &alloc::format!("truekeys-menu-tree-{n}.txt"));
    host::sys::write_file_atomic(&path, text.as_bytes());
}

// The shop component in the supported build's HUD table.
const HUD_MANAGER: usize = 0x0999_ABD8;
const HUD_STANDARD_STATE: usize = 0x04DF_8430;
const HUD_SHOP: u32 = 0x4CE0_2008;

fn hud_visible(base: usize, hash: u32) -> bool {
    let manager = r64(base + HUD_MANAGER);
    if !ptr(manager) {
        return false;
    }
    let entries = r64(manager + 0x20);
    let count = usize::from(r16(manager + 0x28));
    if !ptr(entries) || !(1..=4096).contains(&count) {
        return false;
    }
    let mut low = 0;
    let mut high = count;
    while low < high {
        let middle = low + (high - low) / 2;
        let entry = entries + middle * 16;
        match r32(entry).cmp(&hash) {
            core::cmp::Ordering::Less => low = middle + 1,
            core::cmp::Ordering::Greater => high = middle,
            core::cmp::Ordering::Equal => {
                let component = r64(entry + 8);
                if !ptr(component) {
                    return false;
                }
                let vtable = r64(component);
                return ptr(vtable) && r64(vtable + 0x28) == base + HUD_STANDARD_STATE
                    && r8(component + 0x3A) == 2 && r16(component + 0x38) == 0
                    && r32(component + 0x34) & 3 != 1;
            }
        }
    }
    false
}

pub fn shop_open(base: usize) -> bool {
    hud_visible(base, HUD_SHOP)
}

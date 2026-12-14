//! Surgical native RAGE control-system bridge for retail `b99f876b` (build `1.0.2.1`).
//!
//! Keeps our proven pad-emulation layer (`gameinput::mnk`), 1:1 `look_pull` mouse
//! aiming (`mouselook`), Darner map/menu mouse, `VehicleAutoCenter`, and full
//! Xbox/PS5 controller coexistence completely intact, while hooking the title's
//! per-frame input update (`0x142232ff0`) for two targeted purposes:
//!
//! 1. **Instant (0 ms) read-only active-context minigame detection:** inspects
//!    active mappings (`+0x41 == 1`) under Right Stick sources (`0x3012`/`0x3013`)
//!    for lockpick/hotwire/fishing/rotate right-stick controls, replacing the
//!    250 ms idle heuristic with immediate frame-0 activation.
//! 2. **PC-only & conflict-free native actions** (when `NativeActions = 1`):
//!    subscribes the control system (`0x41c9310(0)`) to the KBM device
//!    (`0x9ab1bc0`) and wires only the surgical PC actions console pad emulation
//!    cannot express cleanly:
//!    - `WheelDown` / `WheelUp` on foot -> `INPUT_NEXT_WEAPON` / `INPUT_PREV_WEAPON`
//!      (PC-only created mappings via `0x1405630`, anchored to `INPUT_JUMP`)
//!    - `WheelDown` / `WheelUp` in Weapon Wheel -> `INPUT_HUD_QUICK_SELECT_NEXT/PREV_ITEM`
//!    - `Headlights` (`H`) -> `INPUT_VEH_HEADLIGHT_NEXT` (tap without ducking)
//!    - `QuickThrow` (`G`) -> `INPUT_QUICK_THROW_AIM`, `INPUT_DETONATE`, `INPUT_SCOPED_DETONATE`
//!    - `SwitchShoulder` (`X`) -> `INPUT_SWITCH_SHOULDER`
//!    - `Dive` (`Ctrl`) -> `INPUT_DIVE`
//!    - `VehicleAim` (`Mouse2`) -> `INPUT_VEH_CAR_AIM`, `INPUT_VEH_BOAT_AIM`
//!
//! Every mapping patch clones its own source set (and per-entry `states` array for
//! `CLASS_PLAIN`) via the game's allocator (`0x4d9c140`) without mutating shared
//! sets, without allocating unused `results` buffers, and without per-frame
//! `ReadProcessMemory` syscalls.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use larp_loader::callhook::{self, Regs};
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

use crate::modules::gameinput::mnk;
use crate::vehicle::Seat;

/// The build these RVAs belong to (preferred base `0x140000000`).
pub const BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";

// ---------------------------------------------------------------------------
// Verified RVAs and function prologues for build 1.0.2.1
// ---------------------------------------------------------------------------

const INPUT_UPDATE: usize = 0x0223_2ff0;
const INPUT_UPDATE_PROLOGUE: [u8; 6] = [0x56, 0x57, 0x48, 0x83, 0xec, 0x48];

const SUBSCRIBE: usize = 0x041c_9310;
const SUBSCRIBE_PROLOGUE: [u8; 8] = [0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20, 0x80];

const LOCK_FN: usize = 0x0000_4b40;
const LOCK_FN_PROLOGUE: [u8; 6] = [0x41, 0x57, 0x41, 0x56, 0x56, 0x57];

const UNLOCK_FN: usize = 0x04d9_dab0;
const UNLOCK_FN_PROLOGUE: [u8; 6] = [0x48, 0x8b, 0x01, 0xff, 0x49, 0x10];

const GAME_ALLOC: usize = 0x04d9_c140;
const GAME_ALLOC_PROLOGUE: [u8; 6] = [0x48, 0x89, 0xc8, 0x48, 0x89, 0xd1];

const MAP_FIND_INSERT: usize = 0x0509_1ff0;
const MAP_FIND_INSERT_PROLOGUE: [u8; 6] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x54];

const LIST_APPEND: usize = 0x001d_69d0;
const LIST_APPEND_PROLOGUE: [u8; 6] = [0x41, 0x57, 0x41, 0x56, 0x56, 0x57];

const MAPPING_CTOR: usize = 0x0140_5630;
const MAPPING_CTOR_PROLOGUE: [u8; 6] = [0x41, 0x56, 0x56, 0x57, 0x53, 0x48];

const MAPPING_SET_ACTIVE: usize = 0x001d_6990;
const MAPPING_SET_ACTIVE_PROLOGUE: [u8; 6] = [0x88, 0x51, 0x41, 0x8b, 0x41, 0x1c];

const KBM_SET_SOURCE: usize = 0x00a7_5a50;
const KBM_SET_SOURCE_PROLOGUE: [u8; 7] = [0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x70];

/// Control system globals (RVAs from image base).
const SYSTEM_LOCK: usize = 0x0ab7_7b98;
const CONTROLS_COUNT: usize = 0x0ab7_7bd4;
const CONTROL_SIZE: usize = 0x160;
/// Offset of the per-frame control state flags byte inside each `0x160`-byte control entry.
/// Bit 1 (`0x02`) is set by `0x1401d66b0` (`or byte [rcx+0x158], 2`) when enabled and cleared
/// by `0x1401d6790` (`and byte [rcx+0x158], 0xfd`) when disabled (e.g. `DISABLE_CONTROL_ACTION`).
const CONTROL_FLAGS_OFFSET: u64 = 0x158;
const CONTROL_ENABLED_BIT: u8 = 0x02;
const SOURCES_CAP: usize = 0x0ab7_7e80;
const SUB_SLOTS: usize = 0x0ab7_a0c0;
const KBM_DEVICE: usize = 0x09ab_1bc0;

/// Mapping class vtable RVAs.
const CLASS_PLAIN: u64 = 0x065b_4c80;
const CLASS_STEPS: u64 = 0x065b_4e00;
const CLASS_THRESHOLD: u64 = 0x065b_4f20;

/// Sentinel for "no second source" in a 12-byte mapping source entry.
const NO_SOURCE: u32 = 0xf000;

/// Pad stick sources (`0x3010..=0x3013`).
const LEFT_X: u32 = 0x3010;
const LEFT_Y: u32 = 0x3011;
const RIGHT_X: u32 = 0x3012;
const RIGHT_Y: u32 = 0x3013;
const LEFT_TRIGGER: u32 = 0x3009;
const RIGHT_TRIGGER: u32 = 0x300c;
const HASH_SCRIPT_LT: u32 = joaat("INPUT_SCRIPT_LT");
const HASH_SCRIPT_RT: u32 = joaat("INPUT_SCRIPT_RT");

/// Button copy sources (`0x1020..=0x1028`) and analog combo sources (`0x2200..=0x2208`).
/// Never overlaps `0x1040`/`0x1041` (cursor buttons).
const BUTTON_SRC_BASE: u32 = 0x1020;
const COMBO_SRC_BASE: u32 = 0x2200;

/// How often (in input-update frames, ~60 Hz) to scan for newly created context mappings.
const SCAN_CADENCE: u64 = 30;
/// Frames between reads of the Right Stick's active controls for [`RS_LOG_FILE`].
const RS_LOG_CADENCE: u64 = 15;
/// Frames between scans for `kbm-controls.log` (`crate::kbm_dump`).
const KBM_DUMP_CADENCE: u64 = 10;

// ---------------------------------------------------------------------------
// Control hashes (`joaat` of lowercase `INPUT_*` names)
// ---------------------------------------------------------------------------

const HASH_NEXT_WEAPON: u32 = 0xfd0f_0c2c;
const HASH_PREV_WEAPON: u32 = 0xcc10_75a7;
const HASH_JUMP: u32 = 0xd9d0_e1c0;
/// A control with an active mapping while the phone is up (home screen and apps).
const HASH_PHONE_OPEN: u32 = 0x8f87_bfd6;
/// A control with an active mapping only on the phone's home screen (icon menu).
const HASH_PHONE_HOME: u32 = 0x5e2d_66cd;

/// [`phone_state`] values.
pub(crate) const PHONE_CLOSED: u8 = 0;
pub(crate) const PHONE_HOME: u8 = 1;
pub(crate) const PHONE_APP: u8 = 2;
const HASH_HUD_QUICK_SELECT_NEXT_ITEM: u32 = 0x1dfc_62af;
const HASH_HUD_QUICK_SELECT_PREV_ITEM: u32 = 0x038a_c8cf;
const HASH_VEH_HEADLIGHT_NEXT: u32 = 0xde54_e22b;
const HASH_QUICK_THROW_AIM: u32 = 0x2bec_bdec;
const HASH_DETONATE: u32 = 0x7384_6677;
const HASH_SCOPED_DETONATE: u32 = 0xf2b5_002a;
const HASH_SWITCH_SHOULDER: u32 = 0x827e_9ee8;
const HASH_DIVE: u32 = 0x0605_2d11;
const HASH_VEH_CAR_AIM: u32 = 0x6777_b840;
const HASH_VEH_BOAT_AIM: u32 = 0x92f5_f01e;

// The radio station list also suppresses normal camera look.
const RADIO_STICK_HASH: u32 = 0x69cf_4b1f;

// Offsets into the title's 0x3000..0x300f pad sources. A binding names the
// action on Classic, not a mandatory controller preset. Follow the game's
// *current* assignment and leave unrecognised, disabled or chord-only actions alone.
const FOOT: &[(u32, u8)] = &[
    (joaat("INPUT_SPRINT"), 6),       // A
    (joaat("INPUT_RELOAD"), 5),       // B
    (joaat("INPUT_JUMP"), 7),         // X
    (joaat("INPUT_DUCK"), 10),        // L3
    (joaat("INPUT_COVER"), 11),       // RB
    (joaat("INPUT_AIM"), 9),          // LT
    (joaat("INPUT_ATTACK"), 12),      // RT
    (joaat("INPUT_ENTER"), 4),        // Y
    (joaat("INPUT_LOOK_BEHIND"), 13), // R3
];
const DRIVING: &[(u32, u8)] = &[
    (joaat("INPUT_VEH_HORN"), 10),
    (joaat("INPUT_VEH_HANDBRAKE"), 6),
    (joaat("INPUT_VEH_EXIT"), 4),
    (joaat("INPUT_VEH_ACCELERATE"), 12),
    (joaat("INPUT_VEH_BRAKE"), 9),
    (joaat("INPUT_VEH_ATTACK"), 11),
];
const CAR: &[(u32, u8)] = &[
    (joaat("INPUT_VEH_CAR_ACCELERATE"), 12),
    (joaat("INPUT_VEH_CAR_BRAKE"), 9),
    (joaat("INPUT_VEH_CAR_ATTACK"), 11),
];
const BOAT: &[(u32, u8)] = &[
    (joaat("INPUT_VEH_BOAT_ACCELERATE"), 12),
    (joaat("INPUT_VEH_BOAT_BRAKE"), 9),
    (joaat("INPUT_VEH_BOAT_ATTACK"), 11),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LayoutTarget {
    source: u8,
    specific: bool,
}

fn layout_target(seat: Option<Seat>, hash: u32) -> Option<LayoutTarget> {
    let (common, specific) = match seat? {
        Seat::None => (FOOT, &[][..]),
        Seat::Driver => (DRIVING, CAR),
        Seat::BoatDriver => (DRIVING, BOAT),
        _ => return None,
    };
    let find = |table: &[(u32, u8)], specific| {
        table.iter().find(|&&(h, _)| h == hash)
            .map(|&(_, source)| LayoutTarget { source, specific })
    };
    find(specific, true).or_else(|| find(common, false))
}

/// Minigame right-stick actions that require a steady positional 360-degree stick
/// (dual-stick and single-stick lockpicking, car slimjim/hotwire, safe cracking,
/// fishing reel, rotate-right-stick minigames).
const MINIGAME_RIGHT_STICK_HASHES: &[u32] = &[
    joaat("INPUT_LOCKPICK_RIGHT_LR"),
    joaat("INPUT_LOCKPICK_RIGHT_UD"),
    joaat("INPUT_LOCKPICK_LR"),
    joaat("INPUT_LOCKPICK_UD"),
    joaat("INPUT_LOCKPICK_X"),
    joaat("INPUT_LOCKPICK_Y"),
    joaat("INPUT_LOCKPICK_AXIS_X"),
    joaat("INPUT_LOCKPICK_AXIS_Y"),
    joaat("INPUT_LOCKPICK_ROTATE_X"),
    joaat("INPUT_LOCKPICK_ROTATE_Y"),
    joaat("INPUT_SLIMJIM_LR"),
    joaat("INPUT_SLIMJIM_UD"),
    joaat("INPUT_SLIMJIM_RIGHT_LR"),
    joaat("INPUT_SLIMJIM_RIGHT_UD"),
    joaat("INPUT_SLIMJIM_X"),
    joaat("INPUT_SLIMJIM_Y"),
    joaat("INPUT_VEH_LOCKPICK_LR"),
    joaat("INPUT_VEH_LOCKPICK_UD"),
    joaat("INPUT_VEH_LOCKPICK_RIGHT_LR"),
    joaat("INPUT_VEH_LOCKPICK_RIGHT_UD"),
    joaat("INPUT_VEH_SLIMJIM_LR"),
    joaat("INPUT_VEH_SLIMJIM_UD"),
    joaat("INPUT_VEH_HOTWIRE_LR"),
    joaat("INPUT_VEH_HOTWIRE_UD"),
    joaat("INPUT_VEH_HOTWIRE_RIGHT_LR"),
    joaat("INPUT_VEH_HOTWIRE_RIGHT_UD"),
    joaat("INPUT_VEHICLE_LOCKPICK_LR"),
    joaat("INPUT_VEHICLE_LOCKPICK_UD"),
    joaat("INPUT_CARJACK_LR"),
    joaat("INPUT_CARJACK_UD"),
    joaat("INPUT_HIJACK_LR"),
    joaat("INPUT_HIJACK_UD"),
    joaat("INPUT_DOOR_LOCKPICK_LR"),
    joaat("INPUT_DOOR_LOCKPICK_UD"),
    joaat("INPUT_HOTWIRE_RIGHT_LR"),
    joaat("INPUT_HOTWIRE_RIGHT_UD"),
    joaat("INPUT_HOTWIRE_LR"),
    joaat("INPUT_HOTWIRE_UD"),
    joaat("INPUT_SAFE_CRACK_LR"),
    joaat("INPUT_SAFE_CRACK_UD"),
    joaat("INPUT_SAFE_DIAL_LR"),
    joaat("INPUT_SAFE_DIAL_UD"),
    joaat("INPUT_MINIGAME_FISHING_RIGHT_AXIS_X"),
    joaat("INPUT_MINIGAME_FISHING_RIGHT_AXIS_Y"),
    joaat("INPUT_MINIGAME_ROTATE_RIGHT_STICK_X"),
    joaat("INPUT_MINIGAME_ROTATE_RIGHT_STICK_Y"),
    joaat("INPUT_MINIGAME_RIGHT_AXIS_X"),
    joaat("INPUT_MINIGAME_RIGHT_AXIS_Y"),
    joaat("INPUT_MINIGAME_RIGHT_LR"),
    joaat("INPUT_MINIGAME_RIGHT_UD"),
    joaat("INPUT_MINIGAME_RIGHT_STICK_X"),
    joaat("INPUT_MINIGAME_RIGHT_STICK_Y"),
    joaat("INPUT_MINIGAME_RIGHT_X"),
    joaat("INPUT_MINIGAME_RIGHT_Y"),
    joaat("INPUT_MINIGAME_STICK_LR"),
    joaat("INPUT_MINIGAME_STICK_UD"),
    // The van's slim jim break-in and the on-foot car trunk / door lockpick (pink
    // reticle), names unknown: they disable `INPUT_LOOK_LR` / `INPUT_LOOK_UD` but leave
    // `INPUT_LOOK_*_ONLY` enabled, so the camera-look fallback below misses them.
    0x8ca2_e22a,
    0xbba2_a415,
];

/// Normal world camera-look right-stick actions. When NONE of these are enabled
/// (`mapping + 0x41 == 1` AND `[control + 0x158] & 2 != 0`) while another right-stick
/// control IS enabled, the game has suppressed camera look (e.g. via `DISABLE_CONTROL_ACTION`
/// in clone-car-key / slimjim / single-stick minigames) and handed the right stick to a
/// minigame, so mouse routes automatically to the positional 360° right stick without holding Alt.
/// Frontend menus and the weapon wheel are already gated separately in `mnk.rs`.
const CAMERA_LOOK_RIGHT_STICK_HASHES: &[u32] = &[
    joaat("INPUT_LOOK_LR"),
    joaat("INPUT_LOOK_UD"),
    joaat("INPUT_LOOK_UP_ONLY"),
    joaat("INPUT_LOOK_DOWN_ONLY"),
    joaat("INPUT_LOOK_LEFT_ONLY"),
    joaat("INPUT_LOOK_RIGHT_ONLY"),
    joaat("INPUT_VEH_LOOK_LR"),
    joaat("INPUT_VEH_LOOK_UD"),
    joaat("INPUT_VEH_GUN_LR"),
    joaat("INPUT_VEH_GUN_UD"),
    joaat("INPUT_VEH_TURRET_LR"),
    joaat("INPUT_VEH_TURRET_UD"),
    joaat("INPUT_VEH_SUB_TURN_LR"),
    joaat("INPUT_VEH_SUB_PITCH_UD"),
    joaat("INPUT_AIM_LOOK_LR"),
    joaat("INPUT_AIM_LOOK_UD"),
];

/// Guessed names of the pool (billiards) table's right-stick aim controls.
/// Harmless when the title has no such control; the real ones go in
/// `rs-minigame.txt` once `rs-controls.log` shows them.
const POOL_GUESS_HASHES: [u32; 12] = [
    joaat("INPUT_MINIGAME_POOL_AIM_LR"),
    joaat("INPUT_MINIGAME_POOL_AIM_UD"),
    joaat("INPUT_MINIGAME_POOL_AIM_X"),
    joaat("INPUT_MINIGAME_POOL_AIM_Y"),
    joaat("INPUT_MINIGAME_POOL_RIGHT_AXIS_X"),
    joaat("INPUT_MINIGAME_POOL_RIGHT_AXIS_Y"),
    joaat("INPUT_MINIGAME_POOL_CUE_LR"),
    joaat("INPUT_MINIGAME_POOL_CUE_UD"),
    joaat("INPUT_POOL_AIM_LR"),
    joaat("INPUT_POOL_AIM_UD"),
    joaat("INPUT_MINIGAME_BILLIARDS_AIM_LR"),
    joaat("INPUT_MINIGAME_BILLIARDS_AIM_UD"),
];

/// The file beside `vodka.exe` with more right-stick minigame controls:
/// one hex `joaat` hash per line (`0x` optional), `#` starts a comment.
const EXTRA_HASHES_FILE: &str = "rs-minigame.txt";
/// The file beside `vodka.exe` that lists the controls on the Right Stick
/// each time the set changes (to find a minigame's controls).
const RS_LOG_FILE: &str = "rs-controls.log";
/// Lines written to [`RS_LOG_FILE`] per run at most.
const RS_LOG_MAX_LINES: u32 = 3000;

fn exe_dir_file(name: &str) -> Option<std::path::PathBuf> {
    std::env::current_exe().ok()?.parent().map(|d| d.join(name))
}

/// The file beside `vodka.exe` with Right Stick controls of ordinary play
/// (camera, menus) that must not turn on the generic minigame rule; a line
/// `generic=0` turns the generic rule off.
const CAMERA_HASHES_FILE: &str = "rs-camera.txt";

/// Right Stick controls seen in ordinary play (on foot, driving, melee,
/// menus, map, radial menu), from `rs-controls.log`.
const NORMAL_RS_HASHES: &[u32] = &[
    0x00c2_7653, 0x08f8_bc6d, 0x16d7_3e1d, 0x23ae_34a2, 0x27a5_ebc0, 0x2b98_1f4f, 0x3909_48dc, 0x3d23_549a,
    0x4530_2126, 0x4685_aa33, 0x4825_60ee, 0x4aa1_560e, 0x5a0d_179f, 0x60c6_5eb4, 0x642d_e054, 0x6bc9_04fc,
    0x7a90_93de, 0x8457_4ae8, 0x8ed9_2e16, 0x91b0_43f1, 0xa1eb_1353, 0xa6b7_69e9, 0xa987_235f, 0xaaa3_b5de,
    0xb6f3_e4fe, 0xba60_039f, 0xc065_1d40, 0xc3f3_5f77, 0xcf0b_92e6, 0xd085_019c, 0xd204_7988, 0xd234_fbfa,
    0xdebd_7ef6, 0xe456_28f2, 0xeb41_30df, 0xefcf_e6b7, 0xf1f9_cd26, 0xf6ff_a20a,
];

/// `INPUT_LOOK_LR`, `INPUT_LOOK_UD`, `INPUT_SCRIPT_RIGHT_AXIS_X`, `INPUT_SCRIPT_RIGHT_AXIS_Y`:
/// a Right Stick with only these is read by a script (pool cue aim), not the camera.
const LOOK_ONLY_HASHES: [u32; 4] = [0xa987_235f, 0xd204_7988, 0xa6b7_69e9, 0x27a5_ebc0];

/// A hash file's contents: hex `joaat` hashes, and whether `generic=0` is set.
#[derive(Debug, Default, PartialEq, Eq)]
struct HashFile {
    hashes: Vec<u32>,
    /// Per line: its hash and the `!0x...` hashes that must not be on the Right Stick with it.
    rules: Vec<(u32, Vec<u32>)>,
    generic_off: bool,
    /// `minigame=0`: the mouse never turns into the Right Stick by itself.
    minigame_off: bool,
}

/// Reads `name` beside `vodka.exe` (empty when missing).
fn read_hash_file(name: &str) -> HashFile {
    let Some(text) = exe_dir_file(name).and_then(|p| std::fs::read_to_string(p).ok()) else {
        return HashFile::default();
    };
    let f = parse_hash_file(&text);
    tracing::info!(count = f.hashes.len(), generic_off = f.generic_off, "native actions: right-stick controls from {name}");
    f
}

/// [`EXTRA_HASHES_FILE`], read once.
fn extra_minigame_file() -> &'static HashFile {
    static EXTRA: OnceLock<HashFile> = OnceLock::new();
    EXTRA.get_or_init(|| read_hash_file(EXTRA_HASHES_FILE))
}

fn extra_minigame_hashes() -> &'static [u32] {
    &extra_minigame_file().hashes
}

/// A rule of [`EXTRA_HASHES_FILE`] holds: its hash is on the Right Stick and none of its `!` hashes is.
fn file_rules_match(rules: &[(u32, Vec<u32>)], rs: &[u32]) -> bool {
    rules.iter().any(|(h, not)| rs.contains(h) && !not.iter().any(|n| rs.contains(n)))
}

/// [`CAMERA_HASHES_FILE`], read once.
fn camera_file() -> &'static HashFile {
    static CAMERA: OnceLock<HashFile> = OnceLock::new();
    CAMERA.get_or_init(|| read_hash_file(CAMERA_HASHES_FILE))
}

fn parse_hex(t: &str) -> Option<u32> {
    let t = t.replace('_', "");
    let t = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")).unwrap_or(&t);
    u32::from_str_radix(t, 16).ok()
}

/// One hash per line, then optional `!hash` tokens (not on the stick with it);
/// `generic=0` alone on a line; `#` starts a comment.
fn parse_hash_file(text: &str) -> HashFile {
    let mut out = HashFile::default();
    for l in text.lines() {
        let line = l.split('#').next().unwrap_or("").trim();
        let flat = line.replace([' ', '\t'], "");
        if flat.eq_ignore_ascii_case("generic=0") {
            out.generic_off = true;
            continue;
        }
        if flat.eq_ignore_ascii_case("minigame=0") {
            out.minigame_off = true;
            continue;
        }
        let mut tokens = line.split_whitespace();
        let Some(h) = tokens.next().and_then(parse_hex) else {
            continue;
        };
        let not: Vec<u32> = tokens.filter_map(|t| t.strip_prefix('!')).filter_map(parse_hex).collect();
        out.hashes.push(h);
        out.rules.push((h, not));
    }
    out
}

#[cfg(test)]
fn parse_hash_list(text: &str) -> Vec<u32> {
    parse_hash_file(text).hashes
}

fn is_normal_rs_hash(h: u32, extra_camera: &[u32]) -> bool {
    NORMAL_RS_HASHES.contains(&h) || extra_camera.contains(&h)
}

/// A minigame's Right Stick without a known control: a control outside
/// ordinary play, or only the look/script axes (a script reads the stick).
fn generic_minigame_with(rs: &[u32], extra_camera: &[u32]) -> bool {
    if rs.is_empty() {
        return false;
    }
    let unknown = rs.iter().any(|&h| !is_normal_rs_hash(h, extra_camera));
    let look_only = rs.iter().all(|h| LOOK_ONLY_HASHES.contains(h));
    unknown || look_only
}

/// False with `minigame=0` in [`CAMERA_HASHES_FILE`]: no minigame (built-in,
/// `rs-minigame.txt`, generic or the idle-camera guess) turns the mouse into
/// the Right Stick; holding `RightStickMouse` still does.
pub(crate) fn auto_stick_enabled() -> bool {
    !camera_file().minigame_off
}

/// [`generic_minigame_with`] unless `generic=0` is in [`CAMERA_HASHES_FILE`].
fn generic_minigame(rs: &[u32]) -> bool {
    let cam = camera_file();
    !cam.generic_off && generic_minigame_with(rs, &cam.hashes)
}

/// Built-in minigame controls (checked through `minigame_ctls`); those of
/// [`EXTRA_HASHES_FILE`] are checked as rules on the Right Stick's set.
fn is_minigame_right_stick_hash(h: u32) -> bool {
    MINIGAME_RIGHT_STICK_HASHES.contains(&h) || POOL_GUESS_HASHES.contains(&h)
}

/// Appends the Right Stick's active controls to [`RS_LOG_FILE`] when they change.
fn log_rs_controls(minigame: bool, generic: bool, hashes: Vec<u32>) {
    static LAST: Mutex<Option<(bool, bool, Vec<u32>)>> = Mutex::new(None);
    static LINES: AtomicU32 = AtomicU32::new(0);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if last.as_ref().is_some_and(|(m, g, h)| *m == minigame && *g == generic && *h == hashes) {
        return;
    }
    if LINES.fetch_add(1, Ordering::Relaxed) >= RS_LOG_MAX_LINES {
        return;
    }
    let list: Vec<String> = hashes
        .iter()
        .map(|h| {
            let tag = if MINIGAME_RIGHT_STICK_HASHES.contains(h) || POOL_GUESS_HASHES.contains(h) || extra_minigame_hashes().contains(h) {
                "*"
            } else if !is_normal_rs_hash(*h, &camera_file().hashes) {
                "?"
            } else {
                ""
            };
            format!("0x{h:08x}{tag}")
        })
        .collect();
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let line = format!(
        "{secs} minigame={} generic={} rs: {}\n",
        u8::from(minigame),
        u8::from(generic),
        list.join(" ")
    );
    *last = Some((minigame, generic, hashes));
    drop(last);
    if let Some(path) = exe_dir_file(RS_LOG_FILE)
        && let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path)
    {
        use std::io::Write;
        let _ = f.write_all(line.as_bytes());
    }
}

/// Logical action slots.
const SLOT_WHEEL_NEXT_FOOT: usize = 0;
const SLOT_WHEEL_PREV_FOOT: usize = 1;
const SLOT_WHEEL_NEXT_HUD: usize = 2;
const SLOT_WHEEL_PREV_HUD: usize = 3;
const SLOT_HEADLIGHTS: usize = 4;
const SLOT_QUICK_THROW: usize = 5;
const SLOT_SWITCH_SHOULDER: usize = 6;
const SLOT_DIVE: usize = 7;
const SLOT_VEHICLE_AIM: usize = 8;
const SLOT_COUNT: usize = 9;

/// Existing-mapping actions to patch: `(control_hash, slot, label)`.
const PATCH_TARGETS: [(u32, usize, &str); 9] = [
    (HASH_HUD_QUICK_SELECT_NEXT_ITEM, SLOT_WHEEL_NEXT_HUD, "INPUT_HUD_QUICK_SELECT_NEXT_ITEM"),
    (HASH_HUD_QUICK_SELECT_PREV_ITEM, SLOT_WHEEL_PREV_HUD, "INPUT_HUD_QUICK_SELECT_PREV_ITEM"),
    (HASH_VEH_HEADLIGHT_NEXT, SLOT_HEADLIGHTS, "INPUT_VEH_HEADLIGHT_NEXT"),
    (HASH_QUICK_THROW_AIM, SLOT_QUICK_THROW, "INPUT_QUICK_THROW_AIM"),
    (HASH_DETONATE, SLOT_QUICK_THROW, "INPUT_DETONATE"),
    (HASH_SCOPED_DETONATE, SLOT_QUICK_THROW, "INPUT_SCOPED_DETONATE"),
    (HASH_SWITCH_SHOULDER, SLOT_SWITCH_SHOULDER, "INPUT_SWITCH_SHOULDER"),
    (HASH_DIVE, SLOT_DIVE, "INPUT_DIVE"),
    (HASH_VEH_CAR_AIM, SLOT_VEHICLE_AIM, "INPUT_VEH_CAR_AIM"),
];

/// Boat aim shares `SLOT_VEHICLE_AIM` with car aim.
const EXTRA_VEHICLE_AIM_HASH: u32 = HASH_VEH_BOAT_AIM;

/// PC-only controls with no console mapping: created via `MAPPING_CTOR` and kept
/// active alongside `INPUT_JUMP`.
const CREATED_TARGETS: [(u32, usize, &str); 2] = [
    (HASH_NEXT_WEAPON, SLOT_WHEEL_NEXT_FOOT, "INPUT_NEXT_WEAPON"),
    (HASH_PREV_WEAPON, SLOT_WHEEL_PREV_FOOT, "INPUT_PREV_WEAPON"),
];

/// Rockstar Jenkins one-at-a-time hash (ASCII-lowercased).
pub const fn joaat(name: &str) -> u32 {
    let bytes = name.as_bytes();
    let mut h: u32 = 0;
    let mut i = 0;
    while i < bytes.len() {
        let mut b = bytes[i];
        if b >= b'A' && b <= b'Z' {
            b += 32;
        }
        h = h.wrapping_add(b as u32);
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
        i += 1;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15)
}

/// Test of the title's own keyboard: slots whose mapping reads the key's
/// virtual-key source (`0x00..=0xff`, fed by the title's KBM device from our
/// GameInput keyboard and mouse) instead of a slot source we feed.
/// Experimental: off unless `LARP_NATIVE_KEYS=1`.
fn native_vk(slot: usize) -> Option<u32> {
    static ON: OnceLock<bool> = OnceLock::new();
    if !*ON.get_or_init(|| std::env::var("LARP_NATIVE_KEYS").map_or(false, |v| v.trim() == "1")) {
        return None;
    }
    let cfg = mnk::native_action_settings()?;
    let vk = match slot {
        SLOT_QUICK_THROW => cfg.quick_throw,
        SLOT_SWITCH_SHOULDER => cfg.switch_shoulder,
        _ => 0,
    };
    (vk != 0).then_some(u32::from(vk))
}

const fn button_src(slot: usize) -> u32 {
    BUTTON_SRC_BASE + slot as u32
}

const fn combo_src(slot: usize) -> u32 {
    COMBO_SRC_BASE + slot as u32
}

fn is_stick(src: u32) -> bool {
    matches!(src, LEFT_X | LEFT_Y | RIGHT_X | RIGHT_Y)
}

fn ptr_ok(at: u64) -> bool {
    at >= 0x1_0000 && (at >> 47) == 0 && (at & 3) == 0
}

fn slot_for_hash(hash: u32) -> Option<usize> {
    if hash == EXTRA_VEHICLE_AIM_HASH {
        return Some(SLOT_VEHICLE_AIM);
    }
    PATCH_TARGETS
        .iter()
        .find(|&&(h, _, _)| h == hash)
        .map(|&(_, slot, _)| slot)
}

fn label_for_hash(hash: u32) -> &'static str {
    if hash == EXTRA_VEHICLE_AIM_HASH {
        return "INPUT_VEH_BOAT_AIM";
    }
    PATCH_TARGETS
        .iter()
        .find(|&&(h, _, _)| h == hash)
        .map_or("INPUT_?", |&(_, _, lbl)| lbl)
}

// ---------------------------------------------------------------------------
// Scroll-wheel pulse timer (100 ms press + 60 ms release gap)
// ---------------------------------------------------------------------------

const WHEEL_DELTA: i32 = 120;
const WHEEL_HOLD_MS: u64 = 100;
const WHEEL_GAP_MS: u64 = 60;
/// Notches waiting behind the one pressed, at most: a fast spin plays no long tail.
const WHEEL_QUEUE_MAX: usize = 2;
/// A notch that waited longer than this is dropped (two press-and-gap cycles, with slack).
const WHEEL_STALE_MS: u64 = 2 * (WHEEL_HOLD_MS + WHEEL_GAP_MS) + 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WheelDir {
    Up,
    Down,
}

#[derive(Default)]
struct WheelPulse {
    rest: i32,
    /// Notches waiting, with when each came (ms).
    queue: VecDeque<(WheelDir, u64)>,
    active: Option<(WheelDir, u64)>,
    free_at: u64,
}

impl WheelPulse {
    fn scroll(&mut self, delta: i32, now_ms: u64) {
        if delta == 0 {
            return;
        }
        // Reversing scroll direction drops fractional remainder and opposite-direction backlog.
        if self.rest != 0 && (delta < 0) != (self.rest < 0) {
            self.rest = 0;
        }
        let dir = if delta > 0 { WheelDir::Up } else { WheelDir::Down };
        if self.queue.front().is_some_and(|&(queued, _)| queued != dir) {
            self.queue.clear();
        }
        self.rest = self.rest.saturating_add(delta);
        let notches = (self.rest / WHEEL_DELTA).unsigned_abs() as usize;
        self.rest %= WHEEL_DELTA;
        for _ in 0..notches {
            if self.queue.len() < WHEEL_QUEUE_MAX {
                self.queue.push_back((dir, now_ms));
            }
        }
    }

    fn clear(&mut self) {
        self.rest = 0;
        self.queue.clear();
        self.active = None;
        self.free_at = 0;
    }

    fn poll_for(&mut self, now_ms: u64, cfg: mnk::NativeActionSettings) -> Option<WheelDir> {
        // Forget claimed notches so leaving the pilot seat cannot replay them.
        if cfg.reserve_wheel_up || cfg.reserve_wheel_down {
            let reserved = |dir| match dir {
                WheelDir::Up => cfg.reserve_wheel_up,
                WheelDir::Down => cfg.reserve_wheel_down,
            };
            if (self.rest > 0 && cfg.reserve_wheel_up) || (self.rest < 0 && cfg.reserve_wheel_down) {
                self.rest = 0;
            }
            if self.active.is_some_and(|(dir, _)| reserved(dir)) {
                self.active = None;
            }
            self.queue.retain(|&(dir, _)| !reserved(dir));
        }
        self.poll(now_ms)
    }

    fn poll(&mut self, now_ms: u64) -> Option<WheelDir> {
        if let Some((dir, until)) = self.active {
            if now_ms < until {
                return Some(dir);
            }
            self.active = None;
            self.free_at = until + WHEEL_GAP_MS;
        }
        while self.queue.front().is_some_and(|&(_, at)| now_ms.saturating_sub(at) > WHEEL_STALE_MS) {
            self.queue.pop_front();
        }
        if now_ms >= self.free_at
            && let Some((dir, _)) = self.queue.pop_front()
        {
            self.active = Some((dir, now_ms + WHEEL_HOLD_MS));
            return Some(dir);
        }
        None
    }
}

fn wheel_pulse() -> std::sync::MutexGuard<'static, WheelPulse> {
    static PULSE: OnceLock<Mutex<WheelPulse>> = OnceLock::new();
    PULSE
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

fn now_ms() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// Records an in-world `WM_MOUSEWHEEL` delta for native weapon / Weapon Wheel cycling.
pub(crate) fn note_wheel(delta: i32) {
    if BASE.load(Ordering::Acquire) == 0 || delta == 0 {
        return;
    }
    // With the phone up, the wheel scrolls the phone (`mnk`), never switches weapons.
    if phone_state() != PHONE_CLOSED && mnk::phone_wheel_enabled() {
        return;
    }
    if mnk::native_action_settings().is_some_and(|cfg| cfg.enabled && cfg.wheel_weapon_switch) {
        wheel_pulse().scroll(delta, now_ms());
    }
}

/// Clears any pending native wheel pulses (called on UI transition, F10 open, or focus loss).
pub(crate) fn clear_wheel() {
    if BASE.load(Ordering::Acquire) != 0 {
        wheel_pulse().clear();
    }
}

// ---------------------------------------------------------------------------
// Runtime state
// ---------------------------------------------------------------------------

static BASE: AtomicUsize = AtomicUsize::new(0);
static KBM_SUBSCRIBED: AtomicBool = AtomicBool::new(false);
static SCRIPT_TRIGGERS: AtomicBool = AtomicBool::new(false);
/// The scripted trigger pair is the safe drill's: one of [`drill_signature`]'s
/// controls was active on LT / RT / the left stick since the pair came up.
static SCRIPT_DRILL: AtomicBool = AtomicBool::new(false);

/// Controls seen only with the safe drill's scripted LT + RT (diagnostic log
/// of 12 Dec, at every drill start): a second LT control on `0x3009` and the
/// drill's own left-stick X / Y. A gym workout raises the same LT + RT pair.
/// Empty: every scripted pair counts as the drill (as 0.7.0).
pub(crate) const DEFAULT_DRILL_SIGNATURE: [u32; 3] = [0x296a_fcea, 0xb291_5fe0, 0x597c_337f];

fn drill_signature_store() -> &'static Mutex<Vec<u32>> {
    static SIGNATURE: OnceLock<Mutex<Vec<u32>>> = OnceLock::new();
    SIGNATURE.get_or_init(|| Mutex::new(DEFAULT_DRILL_SIGNATURE.to_vec()))
}

/// `SoftTriggersDrill` from bindings.ini.
pub(crate) fn set_drill_signature(hashes: &[u32]) {
    let mut s = drill_signature_store().lock().unwrap_or_else(|e| e.into_inner());
    if s.as_slice() != hashes {
        *s = hashes.to_vec();
    }
}

fn drill_signature() -> Vec<u32> {
    drill_signature_store().lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// The engine rev minigame (Wyman's motel): the player sits at the wheel with
/// only the gas (`INPUT_VEH_ACCELERATE`) of the driving controls on and no
/// steering on the left stick; the gauge wants a part-pressed throttle.
static REV_THROTTLE: AtomicBool = AtomicBool::new(false);

/// `SoftThrottle`'s default: `INPUT_VEH_ACCELERATE`. Empty: never.
pub(crate) const DEFAULT_REV_SIGNATURE: [u32; 1] = [0x5b9f_d4e2];

fn rev_signature_store() -> &'static Mutex<Vec<u32>> {
    static SIGNATURE: OnceLock<Mutex<Vec<u32>>> = OnceLock::new();
    SIGNATURE.get_or_init(|| Mutex::new(DEFAULT_REV_SIGNATURE.to_vec()))
}

/// `SoftThrottle` from bindings.ini.
pub(crate) fn set_rev_signature(hashes: &[u32]) {
    let mut s = rev_signature_store().lock().unwrap_or_else(|e| e.into_inner());
    if s.as_slice() != hashes {
        *s = hashes.to_vec();
    }
}

/// The rev minigame is on now ([`REV_THROTTLE`]).
pub(crate) fn rev_throttle_active() -> bool {
    REV_THROTTLE.load(Ordering::Acquire)
}

/// Driving, a `signature` control is on RT and nothing steers (normal
/// driving always has the left stick X on; the rev minigame has none).
fn rev_throttle_with(driving: bool, active: &[(u32, u32)], signature: &[u32]) -> bool {
    driving
        && !signature.is_empty()
        && active.iter().any(|&(key, h)| key == RIGHT_TRIGGER && signature.contains(&h))
        && !active.iter().any(|&(key, _)| key == LEFT_X)
}

/// The scripted trigger pair is up and it is the drill's ([`SCRIPT_DRILL`]).
pub(crate) fn drill_triggers_active() -> bool {
    SCRIPT_TRIGGERS.load(Ordering::Acquire) && SCRIPT_DRILL.load(Ordering::Acquire)
}
static STICK_CONTEXT: AtomicU8 = AtomicU8::new(StickContext::Idle as u8);
static PHONE_STATE: AtomicU8 = AtomicU8::new(PHONE_CLOSED);
static FRAME_COUNT: AtomicU64 = AtomicU64::new(0);
static FORCE_RESCAN: AtomicBool = AtomicBool::new(false);
static SLOT_USES_BUTTON: [AtomicBool; SLOT_COUNT] = [const { AtomicBool::new(false) }; SLOT_COUNT];
static SLOT_USES_COMBO: [AtomicBool; SLOT_COUNT] = [const { AtomicBool::new(false) }; SLOT_COUNT];
static SLOT_BTN_STATE: [AtomicU32; SLOT_COUNT] = [const { AtomicU32::new(0) }; SLOT_COUNT];
static SLOT_COMBO_STATE: [AtomicU32; SLOT_COUNT] = [const { AtomicU32::new(0) }; SLOT_COUNT];
static LAYOUT: AtomicU64 = AtomicU64::new(0);

/// Created PC-only mapping entry `(control_hash, slot, mapping_ptr)`.
struct CreatedMap {
    hash: u32,
    slot: usize,
    mapping: u64,
    label: &'static str,
}

/// Mutable state owned exclusively by the `input_update` thread (guarded by `Mutex`
/// for Rust soundness, never contended in practice).
#[derive(Default)]
struct EngineState {
    /// Cached control indices populated once controls exist.
    controls_ptr: u64,
    layout_seat: Option<Seat>,
    logged_layouts: [Option<PadLayout>; 3],
    minigame_ctls: Vec<u16>,
    camera_look_ctls: Vec<u16>,
    jump_ctl: Option<u16>,
    /// Indices of the phone controls (`HASH_PHONE_OPEN`, `HASH_PHONE_HOME`).
    phone_open_ctl: Option<u16>,
    phone_home_ctl: Option<u16>,
    // Indexed by control id, refreshed only when the array or seat changes.
    layout_targets: Vec<Option<LayoutTarget>>,
    wanted: Vec<bool>,
    target_indices: Vec<usize>,
    /// Mapping address -> our patched `new_set` pointer, so each mapping is patched once
    /// and a recycled heap address with a fresh game set is safely detected and re-patched.
    patched: HashMap<u64, u64>,
    /// Actions we've already logged once on first patch.
    logged_hashes: Vec<u32>,
    /// Active `RIGHT_X`/`RIGHT_Y` control hashes already logged once this run (diagnostic).
    seen_right_stick_hashes: Vec<u32>,
    /// Created PC-only mappings (`INPUT_NEXT_WEAPON`, `INPUT_PREV_WEAPON`).
    created: Vec<CreatedMap>,
    /// Whether all KBM source records (`0x1020..`, `0x2200..`) have been pre-registered.
    sources_registered: bool,
    /// Separate `CLASS_PLAIN` mappings that give a stick control the mouse's
    /// axis, one per (control, source).
    mouse_created: Vec<MouseMap>,
    mouse_sources_registered: bool,
    /// (control, source) pairs already logged as skipped.
    mouse_skipped: Vec<(u16, u32)>,
}

/// A mapping we created so control `ctl` reads mouse source `src`, cloned
/// from the pad mapping `anchor` (owner `ctx`) on the right stick. When the
/// anchor leaves the control's mappings, its set was rebuilt: this entry is
/// forgotten (never touched again) and a new one made.
struct MouseMap {
    ctl: u16,
    src: u32,
    anchor: u64,
    ctx: u64,
    mapping: u64,
}

fn engine_state() -> std::sync::MutexGuard<'static, EngineState> {
    static STATE: OnceLock<Mutex<EngineState>> = OnceLock::new();
    STATE
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum StickContext {
    Idle,
    Inferred,
    Minigame,
    Radio,
}

impl StickContext {
    // Preserve the single-stick fallback on foot. In a vehicle the radio
    // keeps cycling stations if the mouse holds a positional stick angle.
    fn resolve(code: u8, seat: impl FnOnce() -> crate::vehicle::Seat) -> Self {
        match code {
            c if c == Self::Inferred as u8 => Self::Inferred,
            c if c == Self::Minigame as u8 => Self::Minigame,
            c if c == Self::Radio as u8 => {
                if seat() == crate::vehicle::Seat::None { Self::Minigame } else { Self::Radio }
            }
            _ => Self::Idle,
        }
    }
}

/// True while the right stick belongs to a minigame (before the on-foot radio fallback).
pub(crate) fn minigame_right_stick_active() -> bool {
    STICK_CONTEXT.load(Ordering::Acquire) == StickContext::Minigame as u8
}

pub(crate) fn right_stick_context(seat: impl FnOnce() -> crate::vehicle::Seat) -> StickContext {
    StickContext::resolve(STICK_CONTEXT.load(Ordering::Acquire), seat)
}

/// One coherent snapshot for the polling thread. Each nibble stores the
/// difference (XOR) from the binding's source, so zero is identity. Sources
/// 14 and 15 (View and Menu) are never remapped. Tag the high byte to avoid
/// applying a foot layout during the transition into a vehicle or vice versa.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PadLayout(u64);

impl PadLayout {
    fn tag(seat: Seat) -> u64 {
        (seat as u64 + 1) << 56
    }

    fn for_seat(packed: u64, seat: Seat) -> Self {
        if packed >> 56 == Self::tag(seat) >> 56 {
            Self(packed ^ Self::tag(seat))
        } else {
            Self::default()
        }
    }

    pub(crate) fn source(self, from: u8) -> u8 {
        from ^ ((self.0 >> (4 * from)) & 15) as u8
    }

    fn set(&mut self, from: u8, to: u8) {
        debug_assert!(from < 14 && to < 16);
        let shift = 4 * from;
        self.0 = (self.0 & !(15 << shift)) | (u64::from(from ^ to) << shift);
    }

    /// Keys written for `usual` (the player's own layout, pressed literally)
    /// while the title uses `live`: each source of `usual` goes where `live`
    /// put the same action. Identity when the two agree.
    pub(crate) fn relative(live: Self, usual: Self) -> Self {
        let mut result = Self::default();
        for action in 0..14u8 {
            let pressed = usual.source(action);
            let now = live.source(action);
            if pressed < 14 && now < 16 {
                result.set(pressed, now);
            }
        }
        result
    }

    #[cfg(test)]
    pub(crate) fn with_routes(routes: &[(u8, u8)]) -> Self {
        let mut result = Self::default();
        for &(from, to) in routes {
            result.set(from, to);
        }
        result
    }
}

pub(crate) fn pad_layout(seat: Seat) -> PadLayout {
    PadLayout::for_seat(LAYOUT.load(Ordering::Acquire), seat)
}

/// The on-foot layout read outside scripted moments: the player's own
/// (`AutoPadLayout = 0` names its buttons literally).
static USUAL_FOOT_LAYOUT: AtomicU64 = AtomicU64::new(0);

/// `AutoPadLayout = 0` on foot: literal keys, except while a scripted scene
/// (a walk-and-talk, the scripted LT + RT pair) puts the title on another
/// layout for a while; then the keys follow it from the player's usual one,
/// so Shift still sprints and Space still jumps.
pub(crate) fn literal_foot_layout() -> PadLayout {
    if !SCRIPT_TRIGGERS.load(Ordering::Acquire) {
        return PadLayout::default();
    }
    PadLayout::relative(pad_layout(Seat::None), PadLayout(USUAL_FOOT_LAYOUT.load(Ordering::Acquire)))
}

pub(crate) fn shoulder_bound() -> bool {
    KBM_SUBSCRIBED.load(Ordering::Acquire)
        && (SLOT_USES_BUTTON[SLOT_SWITCH_SHOULDER].load(Ordering::Acquire)
            || SLOT_USES_COMBO[SLOT_SWITCH_SHOULDER].load(Ordering::Acquire))
}

/// Installs the surgical native-action and active-context hook when `mnk` is active
/// and the loaded image matches retail build `1.0.2.1` (`b99f876b`). Call before the
/// title starts running.
pub fn install_for(blake3_hex: &str, base: usize) {
    let Some(cfg) = mnk::native_action_settings() else {
        return;
    };
    if !blake3_hex.eq_ignore_ascii_case(BUILD) {
        tracing::info!("native actions: off (no hooks for this build)");
        return;
    }
    // SAFETY: mapped image of `BUILD` before any title thread runs.
    let checks: &[(&str, usize, &[u8])] = &[
        ("INPUT_UPDATE", INPUT_UPDATE, &INPUT_UPDATE_PROLOGUE),
        ("SUBSCRIBE", SUBSCRIBE, &SUBSCRIBE_PROLOGUE),
        ("LOCK_FN", LOCK_FN, &LOCK_FN_PROLOGUE),
        ("UNLOCK_FN", UNLOCK_FN, &UNLOCK_FN_PROLOGUE),
        ("GAME_ALLOC", GAME_ALLOC, &GAME_ALLOC_PROLOGUE),
        ("MAP_FIND_INSERT", MAP_FIND_INSERT, &MAP_FIND_INSERT_PROLOGUE),
        ("LIST_APPEND", LIST_APPEND, &LIST_APPEND_PROLOGUE),
        ("MAPPING_CTOR", MAPPING_CTOR, &MAPPING_CTOR_PROLOGUE),
        ("MAPPING_SET_ACTIVE", MAPPING_SET_ACTIVE, &MAPPING_SET_ACTIVE_PROLOGUE),
        ("KBM_SET_SOURCE", KBM_SET_SOURCE, &KBM_SET_SOURCE_PROLOGUE),
    ];
    for &(name, rva, expected) in checks {
        let actual = unsafe { std::slice::from_raw_parts((base + rva) as *const u8, expected.len()) };
        if actual != expected {
            tracing::warn!(
                func = name,
                rva = format_args!("{rva:#x}"),
                "native actions: prologue mismatch; not installed"
            );
            return;
        }
    }
    BASE.store(base, Ordering::Release);
    // SAFETY: prologue verified above; `INPUT_UPDATE` runs on the title's input-update thread.
    match unsafe { callhook::hook_entry(base + INPUT_UPDATE, &INPUT_UPDATE_PROLOGUE, input_update) } {
        Ok(()) => {
            tracing::info!(
                native_actions = cfg.enabled,
                wheel_weapon_switch = cfg.wheel_weapon_switch,
                "native actions: hooked input update (instant minigame context + surgical PC actions)"
            );
        }
        Err(e) => {
            BASE.store(0, Ordering::Release);
            tracing::warn!(error = %e, "native actions: failed to hook input update; off");
        }
    }
}

// ---------------------------------------------------------------------------
// Input-update hook (runs on the game's own input-update thread)
// ---------------------------------------------------------------------------

unsafe extern "C" fn input_update(_regs: *mut Regs) {
    let base = BASE.load(Ordering::Acquire);
    if base == 0 {
        return;
    }
    let _ = std::panic::catch_unwind(|| {
        let cfg = mnk::native_action_settings().unwrap_or_default();
        let frame = FRAME_COUNT.fetch_add(1, Ordering::Relaxed);
        let in_world = crate::vehicle::in_world() && crate::mouselook::menu_or_paused().is_none();
        let seat = if in_world { crate::vehicle::seat() } else { Seat::None };
        let on_foot = in_world && seat == Seat::None;
        let layout_seat = (on_foot || (crate::vehicle::keyboard_driving()
            && matches!(seat, Seat::Driver | Seat::BoatDriver))).then_some(seat);
        let vehicle_aim_seat = (cfg.enabled
            && crate::vehicle::keyboard_driving()
            && matches!(seat, Seat::Driver | Seat::BoatDriver | Seat::Passenger))
            .then_some(seat);

        if cfg.enabled {
            // SAFETY: verified RVAs for this build on the title's input-update thread.
            unsafe { subscribe_keyboard(base) };
        }

        // SAFETY: plain reads of the title's device table (32 pointer slots).
        unsafe { log_devtable_once(base, frame) };

        let subscribed = KBM_SUBSCRIBED.load(Ordering::Acquire);
        let due_scan = FORCE_RESCAN.swap(false, Ordering::AcqRel) || frame % SCAN_CADENCE == 0;

        let mut rs_diag: Option<(bool, bool, Vec<u32>)> = None;
        let mut kbm_dump_text: Option<String> = None;
        // SAFETY: acquires the control system's own lock around control/source-map reads & patches.
        unsafe {
            let lock: extern "win64" fn(usize) = std::mem::transmute(base + LOCK_FN);
            let unlock: extern "win64" fn(usize) = std::mem::transmute(base + UNLOCK_FN);
            lock(base + SYSTEM_LOCK);
            let mut st = engine_state();
            let changed = update_control_indices(base as u64, &mut st, layout_seat);
            let phone = read_phone_state(base as u64, &st);
            let was_phone = PHONE_STATE.swap(phone, Ordering::Release);
            if phone != was_phone {
                let name = |s: u8| match s {
                    PHONE_HOME => "home",
                    PHONE_APP => "app",
                    _ => "closed",
                };
                tracing::info!(from = name(was_phone), to = name(phone), "native actions: phone state changed");
            }
            let rev_signature = rev_signature_store().lock().unwrap_or_else(|e| e.into_inner()).clone();
            let rev = seat == Seat::Driver
                && !rev_signature.is_empty()
                && rev_throttle_with(true, &active_hashes_on(base as u64, &[RIGHT_TRIGGER, LEFT_X]), &rev_signature);
            if REV_THROTTLE.swap(rev, Ordering::Release) != rev {
                tracing::info!(active = rev, "native actions: rev minigame (SoftThrottle: gas on, no steering) switched");
            }
            let rs = rs_active_hashes(base as u64);
            let script_look = script_look_only_with(&rs);
            SCRIPT_LOOK_ONLY.store(script_look, Ordering::Release);
            MOUSE_AXES_LIVE.store(mouse_axes_live_with(&rs, script_look, minigame_axis_hash), Ordering::Release);
            let generic = generic_minigame(&rs);
            let scan = scan_minigame_active(base as u64, &st.minigame_ctls, &st.camera_look_ctls);
            let (scan_ctx, matched_ctl) = scan.stick;
            let triggers = on_foot && scan.trigger_pair;
            // Latched for the whole pair: the drill's own controls may come and go.
            let drill = triggers && (scan.drill || SCRIPT_DRILL.load(Ordering::Acquire));
            let was_drill = SCRIPT_DRILL.swap(drill, Ordering::Release);
            if SCRIPT_TRIGGERS.swap(triggers, Ordering::Release) != triggers || (triggers && was_drill != drill) {
                tracing::info!(
                    active = triggers,
                    drill,
                    "native actions: trigger minigame context switched (drill = a SoftTriggersDrill control is active; otherwise e.g. a gym workout, plain triggers)"
                );
            }
            if due_scan {
                log_new_right_stick_controls(base as u64, &mut st.seen_right_stick_hashes);
            }
            // A positional minigame control (lockpick, hotwire, fishing, rotate) always
            // takes the steady 360-degree stick: a delta axis cannot hold an angle.
            // Where the mouse axes carry the control (pool cue, script look), the
            // known-control and missing-camera-look guesses yield to them.
            // `minigame=0` turns off only the generic / file rules and the guess,
            // not this engine-flag check.
            let positional = rs.iter().any(|h| MINIGAME_RIGHT_STICK_HASHES.contains(h));
            let axes_take = mouse_axes_enabled() && MOUSE_AXES_LIVE.load(Ordering::Acquire);
            let mg = (scan_ctx == StickContext::Minigame && (positional || !axes_take))
                || (auto_stick_enabled()
                    && (generic || file_rules_match(&extra_minigame_file().rules, &rs)));
            // Upstream's radio station list (camera look off, radio control on) stays
            // `Radio` unless a minigame rule above claims the stick.
            let context = if mg {
                StickContext::Minigame
            } else if scan_ctx == StickContext::Radio {
                StickContext::Radio
            } else if scan_ctx == StickContext::Inferred && !axes_take && auto_stick_enabled() {
                StickContext::Inferred
            } else {
                StickContext::Idle
            };
            let context_changed = context as u8 != STICK_CONTEXT.swap(context as u8, Ordering::Release);
            if context_changed {
                let matched_hash = matched_ctl.and_then(|ctl| {
                    controls_header(base as u64).and_then(|(count, cptr)| {
                        (usize::from(ctl) < count).then(|| control_hash(cptr, usize::from(ctl)))
                    })
                });
                tracing::info!(
                    active = context == StickContext::Minigame,
                    ?context,
                    generic,
                    control_hash = format_args!("{:#010x}", matched_hash.unwrap_or(0)),
                    "native actions: right-stick minigame context switched"
                );
            }
            if crate::kbm_dump::diag_enabled() && (frame.is_multiple_of(RS_LOG_CADENCE) || context_changed) {
                rs_diag = Some((mg, generic, rs));
            }
            if crate::kbm_dump::diag_enabled() && frame.is_multiple_of(KBM_DUMP_CADENCE) {
                let ctx = format!(
                    "{:?}/phone{}/ui{:?}/mg{}",
                    crate::vehicle::seat(),
                    phone,
                    crate::mouselook::ui_mode(),
                    u8::from(mg)
                );
                kbm_dump_text = crate::kbm_dump::scan(base as u64, CONTROLS_COUNT, SOURCES_CAP, ctx);
            }
            let patch_native = cfg.enabled && subscribed;
            if changed {
                LAYOUT.store(0, Ordering::Release);
            }
            if (due_scan || changed) && (layout_seat.is_some() || patch_native) {
                if let Some((count, cptr)) = controls_header(base as u64) {
                    let candidates = collect_target_mappings(base as u64, count, cptr, &st);
                    if let Some(seat) = layout_seat {
                        let layout = read_layout(base as u64, count, cptr, &st, &candidates);
                        let packed = PadLayout::tag(seat) | layout.0;
                        LAYOUT.store(packed, Ordering::Release);
                        if seat == Seat::None && !SCRIPT_TRIGGERS.load(Ordering::Acquire) {
                            USUAL_FOOT_LAYOUT.store(layout.0, Ordering::Release);
                        }
                        let slot = match seat {
                            Seat::Driver => 1,
                            Seat::BoatDriver => 2,
                            _ => 0,
                        };
                        if st.logged_layouts[slot] != Some(layout) {
                            st.logged_layouts[slot] = Some(layout);
                            tracing::info!(
                                ?seat, sprint_or_handbrake = layout.source(6),
                                jump = layout.source(7), crouch_or_horn = layout.source(10),
                                reload = layout.source(5), "keyboard controls: active pad sources"
                            );
                        }
                    }
                    if patch_native {
                        bind_actions(base, &mut st, count, cptr, &candidates);
                    }
                } else {
                    LAYOUT.store(0, Ordering::Release);
                }
            }
            if patch_native && due_scan {
                bind_mouse_axes(base, &mut st);
            }
            if patch_native {
                sync_created_mappings(base, &st);
                sync_mouse_mappings(base, &st);
            }
            drop(st);
            unlock(base + SYSTEM_LOCK);
        }
        if let Some(text) = kbm_dump_text {
            crate::kbm_dump::write(&text);
        }
        if let Some((mg, generic, hashes)) = rs_diag {
            log_rs_controls(mg, generic, hashes);
        }

        if subscribed {
            let cfg = if seat == Seat::AircraftPilot {
                mnk::pilot_native_actions(cfg, vk_down)
            } else {
                cfg
            };
            // SAFETY: verified `KBM_SET_SOURCE` & `KBM_DEVICE` on input-update thread.
            unsafe { feed_slots(base, cfg, in_world, vehicle_aim_seat.is_some()) };
            // SAFETY: as above.
            unsafe { feed_mouse_axes(base, cfg) };
        }
    });
}

/// The title's device table (32 slots). A KBM event's header low byte is the
/// device's slot, and the control system drops a value whose slot is empty.
const DEVTABLE: usize = 0x09ab_14c8;

/// Logs `devtable[0..3]` once, as soon as a slot is filled (or after ~600
/// frames): is the KBM device (`KBM_DEVICE`) in slot 0?
unsafe fn log_devtable_once(base: usize, frame: u64) {
    static LOGGED: AtomicBool = AtomicBool::new(false);
    if LOGGED.load(Ordering::Relaxed) {
        return;
    }
    let slots: [u64; 3] = std::array::from_fn(|i| unsafe { ((base + DEVTABLE + i * 8) as *const u64).read_volatile() });
    if slots.iter().all(|&s| s == 0) && frame < 600 {
        return;
    }
    LOGGED.store(true, Ordering::Relaxed);
    let kbm = (base + KBM_DEVICE) as u64;
    tracing::info!(
        dev0 = format_args!("{:#x}", slots[0]),
        dev1 = format_args!("{:#x}", slots[1]),
        dev2 = format_args!("{:#x}", slots[2]),
        kbm_device = format_args!("{kbm:#x}"),
        kbm_slot = slots.iter().position(|&s| s == kbm).map_or(-1, |i| i as i32),
        kbm_in_slot0 = slots[0] == kbm,
        frame,
        "native actions: device table"
    );
}

/// True iff control `idx` has any of its own mappings active (`+0x41 == 1`),
/// read from the control's mapping list (`obj+4` count, `obj+8` pointer).
/// Read-only; runs under `SYSTEM_LOCK`.
unsafe fn control_active(cptr: u64, count: usize, idx: Option<u16>) -> bool {
    let Some(idx) = idx.map(usize::from).filter(|&i| i < count) else {
        return false;
    };
    let obj = cptr + (idx * CONTROL_SIZE) as u64;
    let n = unsafe { ((obj + 4) as *const u32).read_unaligned() } as usize;
    let mptr = unsafe { ((obj + 8) as *const u64).read_unaligned() };
    if n == 0 || n > 64 || !ptr_ok(mptr) {
        return false;
    }
    (0..n).any(|k| {
        let m = unsafe { ((mptr + (k * 8) as u64) as *const u64).read_unaligned() };
        ptr_ok(m) && unsafe { ((m + 0x41) as *const u8).read() } == 1
    })
}

/// The phone's state from its controls' active mappings: [`PHONE_CLOSED`],
/// [`PHONE_HOME`] (the icon menu) or [`PHONE_APP`]. Runs under `SYSTEM_LOCK`.
unsafe fn read_phone_state(base: u64, st: &EngineState) -> u8 {
    let Some((count, cptr)) = (unsafe { controls_header(base) }) else {
        return PHONE_CLOSED;
    };
    if !unsafe { control_active(cptr, count, st.phone_open_ctl) } {
        PHONE_CLOSED
    } else if unsafe { control_active(cptr, count, st.phone_home_ctl) } {
        PHONE_HOME
    } else {
        PHONE_APP
    }
}

/// The phone's state as of the last input update: `0` closed, `1` home
/// screen (icon menu), `2` inside an app. `0` while the hook is off.
pub(crate) fn phone_state() -> u8 {
    if BASE.load(Ordering::Acquire) == 0 {
        return PHONE_CLOSED;
    }
    PHONE_STATE.load(Ordering::Acquire)
}

/// Subscribes the title's control system to KBM device index `0` once a pad (`1..0x20`)
/// is present in one of the 8 subscription slots.
unsafe fn subscribe_keyboard(base: usize) {
    let slots: [u8; 8] = std::array::from_fn(|n| unsafe {
        ((base + SUB_SLOTS + n * 0x30 + 0x28) as *const u8).read_volatile()
    });
    let pad = slots.iter().any(|s| (1..0x20).contains(s));
    if pad && slots.contains(&0) {
        if !KBM_SUBSCRIBED.swap(true, Ordering::AcqRel) {
            FORCE_RESCAN.store(true, Ordering::Release);
            tracing::info!(slots = ?slots, "native actions: KBM device subscribed to control system");
        }
        return;
    }
    if KBM_SUBSCRIBED.swap(false, Ordering::AcqRel) {
        reset_slot_states();
        tracing::info!(slots = ?slots, "native actions: KBM subscription reset by game; re-subscribing");
    }
    if !pad {
        return;
    }
    // SAFETY: verified `SUBSCRIBE` prologue; idempotent in the engine.
    let sub: extern "win64" fn(u8) = unsafe { std::mem::transmute(base + SUBSCRIBE) };
    sub(0);
}

fn reset_slot_states() {
    for s in &SLOT_BTN_STATE {
        s.store(0, Ordering::Relaxed);
    }
    for s in &SLOT_COMBO_STATE {
        s.store(0, Ordering::Relaxed);
    }
}

// ---------------------------------------------------------------------------
// Read-only control-index cache & instant minigame context reader
// ---------------------------------------------------------------------------

/// Reads `(count, ptr)` of the title's controls array (`CONTROLS_COUNT`).
unsafe fn controls_header(base: u64) -> Option<(usize, u64)> {
    let hdr = (base as usize + CONTROLS_COUNT) as *const u8;
    let count = unsafe { hdr.cast::<u32>().read_unaligned() } as usize;
    let cptr = unsafe { hdr.add(4).cast::<u64>().read_unaligned() };
    if count == 0 || count >= 100_000 || !ptr_ok(cptr) {
        return None;
    }
    Some((count, cptr))
}

unsafe fn control_hash(cptr: u64, idx: usize) -> u32 {
    unsafe { ((cptr + (idx * CONTROL_SIZE) as u64 + 0x128) as *const u32).read_unaligned() }
}

unsafe fn control_enabled(cptr: u64, count: usize, ctl: u16) -> bool {
    if cptr == 0 || usize::from(ctl) >= count {
        return true;
    }
    let flags = unsafe {
        ((cptr + (usize::from(ctl) * CONTROL_SIZE) as u64 + CONTROL_FLAGS_OFFSET) as *const u8)
            .read()
    };
    (flags & CONTROL_ENABLED_BIT) != 0
}

/// Slot and layout membership is constant while the control table and context
/// stay the same. Only mapping activation needs to be polled after that.
unsafe fn update_control_indices(base: u64, st: &mut EngineState, seat: Option<Seat>) -> bool {
    let (count, cptr) = unsafe { controls_header(base) }.unwrap_or_default();
    if st.controls_ptr == cptr && st.wanted.len() == count && st.layout_seat == seat {
        return false;
    }
    st.controls_ptr = cptr;
    st.layout_seat = seat;
    st.layout_targets.clear();
    st.wanted.clear();
    st.target_indices.clear();
    st.minigame_ctls.clear();
    st.camera_look_ctls.clear();
    st.jump_ctl = None;
    st.phone_open_ctl = None;
    st.phone_home_ctl = None;
    for i in 0..count {
        let h = unsafe { control_hash(cptr, i) };
        if h == HASH_JUMP {
            st.jump_ctl = u16::try_from(i).ok();
        }
        if h == HASH_PHONE_OPEN {
            st.phone_open_ctl = u16::try_from(i).ok();
        }
        if h == HASH_PHONE_HOME {
            st.phone_home_ctl = u16::try_from(i).ok();
        }
        let target = layout_target(seat, h);
        let wanted = target.is_some() || slot_for_hash(h).is_some();
        st.layout_targets.push(target);
        st.wanted.push(wanted);
        if wanted {
            st.target_indices.push(i);
        }
        if is_minigame_right_stick_hash(h)
            && let Ok(idx) = u16::try_from(i)
        {
            if !MINIGAME_RIGHT_STICK_HASHES.contains(&h) {
                tracing::info!(hash = format_args!("{h:#010x}"), "native actions: extra right-stick minigame control found");
            }
            st.minigame_ctls.push(idx);
        }
        if CAMERA_LOOK_RIGHT_STICK_HASHES.contains(&h)
            && let Ok(idx) = u16::try_from(i)
        {
            st.camera_look_ctls.push(idx);
        }
    }
    true
}

/// Reads the currently active single-button alternatives for a mapping. A source
/// paired with another source or a stick direction cannot stand in for a key.
/// Inactive records are absent. An active but unusable set contributes no button.
unsafe fn active_pad_sources(base: u64, m: u64, enabled: bool) -> Option<u16> {
    if unsafe { ((m + 0x41) as *const u8).read() } != 1 {
        return None;
    }
    if !enabled {
        return Some(0);
    }
    let class = unsafe { (m as *const u64).read_unaligned() }.wrapping_sub(base);
    if !matches!(class, CLASS_PLAIN | CLASS_STEPS | CLASS_THRESHOLD) {
        return Some(0);
    }
    let set = unsafe { ((m + 0x10) as *const u64).read_unaligned() };
    if !ptr_ok(set) {
        return Some(0);
    }
    let count = unsafe { ((set + 4) as *const u32).read_unaligned() } as usize;
    let entries = unsafe { ((set + 8) as *const u64).read_unaligned() };
    let capacity = unsafe { (set as *const u32).read_unaligned() } as usize;
    if count == 0 || count > 32 || count > capacity || !ptr_ok(entries) {
        return Some(0);
    }

    let mut sources = 0;
    for entry in 0..count {
        let addr = entries + (entry * 12) as u64;
        let source = unsafe { (addr as *const u32).read_unaligned() };
        let second = unsafe { ((addr + 4) as *const u32).read_unaligned() };
        if (0x3000..0x3010).contains(&source) && second == NO_SOURCE {
            sources |= 1 << (source - 0x3000);
        }
    }
    Some(sources)
}

fn choose_pad_source(sources: u16, preferred: u8) -> Option<u8> {
    if sources & (1 << preferred) != 0 {
        Some(preferred)
    } else if sources.is_power_of_two() {
        Some(sources.trailing_zeros() as u8)
    } else {
        None
    }
}

#[derive(Default)]
struct LayoutMasks {
    common: [u16; 14],
    specific: [u16; 14],
}

impl LayoutMasks {
    fn include(&mut self, target: LayoutTarget, mask: u16) {
        let masks = if target.specific { &mut self.specific } else { &mut self.common };
        masks[usize::from(target.source)] |= mask;
    }

    fn resolve(&self, seat: Option<Seat>) -> PadLayout {
        let foot = seat == Some(Seat::None);
        // Standard moves sprint A -> LS, crouch LS -> B and jump X -> A.
        // X is the only remaining destination for reload, even if the scene
        // exposes only a chord, a disabled record or several alternatives.
        // Never override a readable assignment that excludes X.
        let standard = foot && self.common[6] == 1 << 10
            && self.common[10] == 1 << 5 && self.common[7] == 1 << 6;
        let mut layout = PadLayout::default();
        for (from, (&common, &specific)) in self.common.iter().zip(&self.specific).enumerate() {
            let mask = if specific != 0 { specific } else { common };
            if standard && from == 5 && (mask == 0 || mask & (1 << 7) != 0) {
                layout.set(5, 7);
            } else if let Some(to) = choose_pad_source(mask, from as u8) {
                layout.set(from as u8, to);
            } else if foot && mask != 0 {
                return PadLayout::default();
            }
        }
        // Include literal sources too. A permutation of all 16 inputs is
        // both collision-free and invertible for the prompt renderer.
        if foot {
            let destinations = (0..16).fold(0u16, |bits, from| bits | (1 << layout.source(from)));
            if destinations != u16::MAX {
                return PadLayout::default();
            }
        }
        layout
    }
}

/// Read only. The game's save and physical controller mappings stay intact.
unsafe fn read_layout(base: u64, count: usize, cptr: u64, st: &EngineState, candidates: &[u64]) -> PadLayout {
    let mut masks = LayoutMasks::default();
    for &mapping in candidates {
        let ctl = unsafe { ((mapping + 0x18) as *const u16).read_unaligned() };
        if let Some(&Some(target)) = st.layout_targets.get(usize::from(ctl))
            && let Some(mask) = unsafe { active_pad_sources(base, mapping, control_enabled(cptr, count, ctl)) }
        {
            masks.include(target, mask);
        }
    }
    masks.resolve(st.layout_seat)
}

struct MinigameScan {
    stick: (StickContext, Option<u16>),
    trigger_pair: bool,
    /// A [`drill_signature`] control is active on LT / RT / the left stick.
    drill: bool,
}

impl MinigameScan {
    const IDLE: Self = Self { stick: (StickContext::Idle, None), trigger_pair: false, drill: false };
}

/// Return the active right-stick context, control index and scripted trigger pair. A known
/// minigame takes priority over the radio, which takes priority over the guess
/// based on missing camera look. A minigame is detected when either:
/// 1. Any active mapping (`+0x41 == 1`) under `RIGHT_X` (`0x3012`) or `RIGHT_Y` (`0x3013`)
///    belongs to `minigame_ctls`, OR
/// 2. At least one right-stick mapping is active while NO normal camera/look/frontend
///    mapping (`camera_look_ctls`) is active — catching single-right-stick minigames
///    (e.g. car door slimjim/lockpick) even when their `INPUT_*` name is unknown.
///
/// Split into a pure slice/pointer helper [`scan_minigame_active_in_map`] so unit tests
/// can validate the exact source-map and mapping offsets against a synthetic arena.
unsafe fn scan_minigame_active(
    base: u64,
    minigame_ctls: &[u16],
    camera_look_ctls: &[u16],
) -> MinigameScan {
    let (controls_count, controls_ptr) = unsafe { controls_header(base) }.unwrap_or((0, 0));
    let hdr = (base as usize + SOURCES_CAP) as *const u8;
    let groups = (unsafe { hdr.cast::<u32>().read_unaligned() } & 0x0fff_ffff) as usize;
    let gptr = unsafe { hdr.add(8).cast::<u64>().read_unaligned() };
    unsafe {
        scan_minigame_active_in_map(
            groups,
            gptr,
            controls_count,
            controls_ptr,
            minigame_ctls,
            camera_look_ctls,
        )
    }
}

/// The hashes of the controls with an active mapping (`+0x41 == 1`) under
/// `RIGHT_X` / `RIGHT_Y`, sorted. Read-only; runs under `SYSTEM_LOCK`.
unsafe fn rs_active_hashes(base: u64) -> Vec<u32> {
    let mut out: Vec<u32> = unsafe { active_hashes_on(base, &[RIGHT_X, RIGHT_Y]) }.into_iter().map(|(_, h)| h).collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// Active (`+0x41 == 1`) control hashes bound to `keys`, with their source.
unsafe fn active_hashes_on(base: u64, keys: &[u32]) -> Vec<(u32, u32)> {
    let mut out = Vec::new();
    let Some((count, cptr)) = (unsafe { controls_header(base) }) else {
        return out;
    };
    let hdr = (base as usize + SOURCES_CAP) as *const u8;
    let groups = (unsafe { hdr.cast::<u32>().read_unaligned() } & 0x0fff_ffff) as usize;
    let gptr = unsafe { hdr.add(8).cast::<u64>().read_unaligned() };
    if groups == 0 || groups >= 4096 || !ptr_ok(gptr) {
        return out;
    }
    for g in 0..groups {
        let blk = gptr + (g * 0x790) as u64;
        for j in 0..16u64 {
            let ctrl = unsafe { ((blk + j) as *const u8).read() };
            if ctrl >= 0x80 {
                continue;
            }
            let rec = blk + 0x10 + j * 0x78;
            let key = unsafe { (rec as *const u32).read_unaligned() };
            if !keys.contains(&key) {
                continue;
            }
            for (cnt_off, ptr_off) in [(0x0cu64, 0x10u64), (0x1cu64, 0x20u64)] {
                let n = unsafe { ((rec + cnt_off) as *const u32).read_unaligned() } as usize;
                let p = unsafe { ((rec + ptr_off) as *const u64).read_unaligned() };
                if n == 0 || n > 256 || !ptr_ok(p) {
                    continue;
                }
                for q in 0..n {
                    let m = unsafe { ((p + (q * 8) as u64) as *const u64).read_unaligned() };
                    if !ptr_ok(m) {
                        continue;
                    }
                    let ctl = usize::from(unsafe { ((m + 0x18) as *const u16).read_unaligned() });
                    let active = unsafe { ((m + 0x41) as *const u8).read() };
                    if active == 1 && ctl < count {
                        let h = unsafe { control_hash(cptr, ctl) };
                        if !out.contains(&(key, h)) {
                            out.push((key, h));
                        }
                    }
                }
            }
        }
    }
    out
}

unsafe fn scan_minigame_active_in_map(
    groups: usize,
    gptr: u64,
    controls_count: usize,
    controls_ptr: u64,
    minigame_ctls: &[u16],
    camera_look_ctls: &[u16],
) -> MinigameScan {
    if groups == 0 || groups >= 4096 || !ptr_ok(gptr) {
        return MinigameScan::IDLE;
    }
    // Trigger hashes come directly from the control table, independently of the stick caches.
    let scan_sticks = !minigame_ctls.is_empty() || !camera_look_ctls.is_empty();
    if !scan_sticks && (controls_count == 0 || !ptr_ok(controls_ptr)) {
        return MinigameScan::IDLE;
    }
    let mut script_lt = false;
    let mut script_rt = false;
    let mut drill = false;
    let signature = drill_signature();
    let mut known = None;
    let mut any_camera_look = false;
    let mut radio = None;
    let mut first_active_non_camera: Option<u16> = None;
    'groups: for g in 0..groups {
        let blk = gptr + (g * 0x790) as u64;
        for j in 0..16u64 {
            let ctrl = unsafe { ((blk + j) as *const u8).read() };
            if ctrl >= 0x80 {
                continue;
            }
            let rec = blk + 0x10 + j * 0x78;
            let key = unsafe { (rec as *const u32).read_unaligned() };
            match key {
                LEFT_TRIGGER | RIGHT_TRIGGER => {}
                LEFT_X | LEFT_Y if !signature.is_empty() => {}
                RIGHT_X | RIGHT_Y if scan_sticks => {}
                _ => continue,
            }
            for (cnt_off, ptr_off) in [(0x0cu64, 0x10u64), (0x1cu64, 0x20u64)] {
                let n = unsafe { ((rec + cnt_off) as *const u32).read_unaligned() } as usize;
                let p = unsafe { ((rec + ptr_off) as *const u64).read_unaligned() };
                if n == 0 || n > 256 || !ptr_ok(p) {
                    continue;
                }
                for q in 0..n {
                    let m = unsafe { ((p + (q * 8) as u64) as *const u64).read_unaligned() };
                    if !ptr_ok(m) {
                        continue;
                    }
                    let ctl = unsafe { ((m + 0x18) as *const u16).read_unaligned() };
                    let active = unsafe { ((m + 0x41) as *const u8).read() };
                    if active != 1 {
                        continue;
                    }
                    if !unsafe { control_enabled(controls_ptr, controls_count, ctl) } {
                        continue;
                    }
                    // The drill exposes both scripted triggers. A single scripted
                    // prompt must still respond immediately to a digital press.
                    if matches!(key, LEFT_TRIGGER | RIGHT_TRIGGER | LEFT_X | LEFT_Y) {
                        if controls_ptr != 0 && usize::from(ctl) < controls_count {
                            let hash = unsafe { control_hash(controls_ptr, usize::from(ctl)) };
                            script_lt |= key == LEFT_TRIGGER && hash == HASH_SCRIPT_LT;
                            script_rt |= key == RIGHT_TRIGGER && hash == HASH_SCRIPT_RT;
                            drill |= signature.contains(&hash);
                            if !scan_sticks && script_lt && script_rt && (drill || signature.is_empty()) {
                                break 'groups;
                            }
                        }
                        continue;
                    }
                    if minigame_ctls.contains(&ctl) {
                        // Finish the same scan in case trigger records follow.
                        known.get_or_insert(ctl);
                        continue;
                    }
                    if camera_look_ctls.contains(&ctl) {
                        any_camera_look = true;
                    } else if !any_camera_look && radio.is_none() {
                        first_active_non_camera.get_or_insert(ctl);
                        if controls_ptr != 0 && usize::from(ctl) < controls_count
                            && unsafe { control_hash(controls_ptr, usize::from(ctl)) } == RADIO_STICK_HASH
                        {
                            radio = Some(ctl);
                        }
                    }
                }
            }
        }
    }
    let stick = if known.is_some() {
        (StickContext::Minigame, known)
    } else if any_camera_look || camera_look_ctls.is_empty() {
        (StickContext::Idle, None)
    } else if radio.is_some() {
        (StickContext::Radio, radio)
    } else if first_active_non_camera.is_some() {
        (StickContext::Inferred, first_active_non_camera)
    } else {
        (StickContext::Idle, None)
    };
    MinigameScan { stick, trigger_pair: script_lt && script_rt, drill: drill || signature.is_empty() }
}

/// Logs each distinct active (`+0x41 == 1`) control hash bound to `RIGHT_X`/`RIGHT_Y`
/// once per session so any new minigame right-stick control is immediately identifiable
/// in `launcher.log`.
unsafe fn log_new_right_stick_controls(base: u64, seen: &mut Vec<u32>) {
    if seen.len() >= 64 {
        return;
    }
    let Some((count, cptr)) = (unsafe { controls_header(base) }) else {
        return;
    };
    let hdr = (base as usize + SOURCES_CAP) as *const u8;
    let groups = (unsafe { hdr.cast::<u32>().read_unaligned() } & 0x0fff_ffff) as usize;
    let gptr = unsafe { hdr.add(8).cast::<u64>().read_unaligned() };
    if groups == 0 || groups >= 4096 || !ptr_ok(gptr) {
        return;
    }
    for g in 0..groups {
        let blk = gptr + (g * 0x790) as u64;
        for j in 0..16u64 {
            let ctrl = unsafe { ((blk + j) as *const u8).read() };
            if ctrl >= 0x80 {
                continue;
            }
            let rec = blk + 0x10 + j * 0x78;
            let key = unsafe { (rec as *const u32).read_unaligned() };
            if key != RIGHT_X && key != RIGHT_Y {
                continue;
            }
            for (cnt_off, ptr_off) in [(0x0cu64, 0x10u64), (0x1cu64, 0x20u64)] {
                let n = unsafe { ((rec + cnt_off) as *const u32).read_unaligned() } as usize;
                let p = unsafe { ((rec + ptr_off) as *const u64).read_unaligned() };
                if n == 0 || n > 256 || !ptr_ok(p) {
                    continue;
                }
                for q in 0..n {
                    let m = unsafe { ((p + (q * 8) as u64) as *const u64).read_unaligned() };
                    if !ptr_ok(m) {
                        continue;
                    }
                    let active = unsafe { ((m + 0x41) as *const u8).read() };
                    if active != 1 {
                        continue;
                    }
                    let ctl = usize::from(unsafe { ((m + 0x18) as *const u16).read_unaligned() });
                    if ctl >= count {
                        continue;
                    }
                    let h = unsafe { control_hash(cptr, ctl) };
                    if !seen.contains(&h) {
                        seen.push(h);
                        tracing::debug!(
                            axis = if key == RIGHT_X { "RIGHT_X" } else { "RIGHT_Y" },
                            ctl,
                            hash = format_args!("{h:#010x}"),
                            "native actions: observed active right-stick control"
                        );
                        if seen.len() >= 64 {
                            return;
                        }
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Surgical mapping patcher & PC-only created mappings (held under SYSTEM_LOCK)
// ---------------------------------------------------------------------------

unsafe fn record_value(
    find_insert: extern "win64" fn(usize, *mut u8, *const u32) -> usize,
    base: usize,
    key: u32,
) -> Option<u64> {
    let mut out = [0u8; 0x40];
    find_insert(base + SOURCES_CAP, out.as_mut_ptr(), &key);
    let gbase = u64::from_le_bytes(out[0..8].try_into().ok()?);
    let idx = u64::from(u32::from_le_bytes(out[0xc..0x10].try_into().ok()?));
    if !ptr_ok(gbase) {
        return None;
    }
    let val = gbase + (idx >> 4) * 0x790 + (idx & 0xf) * 0x78 + 0x18;
    if !ptr_ok(val - 8) {
        return None;
    }
    let stored = unsafe { ((val - 8) as *const u32).read_unaligned() };
    (stored == key).then_some(val)
}

unsafe fn list_has(list: u64, m: u64) -> bool {
    if !ptr_ok(list) {
        return true; // unreadable: never append
    }
    let n = unsafe { ((list + 4) as *const u32).read_unaligned() } as usize;
    let p = unsafe { ((list + 8) as *const u64).read_unaligned() };
    if n == 0 {
        return false;
    }
    if n > 4096 || !ptr_ok(p) {
        return true;
    }
    for q in 0..n {
        if unsafe { ((p + (q * 8) as u64) as *const u64).read_unaligned() } == m {
            return true;
        }
    }
    false
}

/// Collects candidate mapping pointers from target controls' own lists AND from
/// pad-source records (`0x3000..=0x3013`), including the current gameplay layout.
unsafe fn collect_target_mappings(base: u64, count: usize, cptr: u64, st: &EngineState) -> Vec<u64> {
    let mut out: Vec<u64> = Vec::with_capacity(64);
    let mut push_unique = |m: u64| {
        if ptr_ok(m) && !out.contains(&m) {
            out.push(m);
        }
    };

    // 1. Direct control lists. The target index cache was built under this lock.
    for &i in &st.target_indices {
        if i >= count {
            continue;
        }
        let obj = cptr + (i * CONTROL_SIZE) as u64;
        let n = unsafe { ((obj + 4) as *const u32).read_unaligned() } as usize;
        let mptr = unsafe { ((obj + 8) as *const u64).read_unaligned() };
        if n == 0 || n > 16 || !ptr_ok(mptr) {
            continue;
        }
        for k in 0..n {
            push_unique(unsafe { ((mptr + (k * 8) as u64) as *const u64).read_unaligned() });
        }
    }

    // 2. Context mappings listed under pad sources (0x3000..=0x3013).
    let hdr = (base as usize + SOURCES_CAP) as *const u8;
    let groups = (unsafe { hdr.cast::<u32>().read_unaligned() } & 0x0fff_ffff) as usize;
    let gptr = unsafe { hdr.add(8).cast::<u64>().read_unaligned() };
    if groups > 0 && groups < 4096 && ptr_ok(gptr) {
        for g in 0..groups {
            let blk = gptr + (g * 0x790) as u64;
            for j in 0..16u64 {
                let ctrl = unsafe { ((blk + j) as *const u8).read() };
                if ctrl >= 0x80 {
                    continue;
                }
                let rec = blk + 0x10 + j * 0x78;
                let key = unsafe { (rec as *const u32).read_unaligned() };
                if !(0x3000..=0x3013).contains(&key) {
                    continue;
                }
                for (cnt_off, ptr_off) in [(0x0cu64, 0x10u64), (0x1cu64, 0x20u64)] {
                    let n = unsafe { ((rec + cnt_off) as *const u32).read_unaligned() } as usize;
                    let p = unsafe { ((rec + ptr_off) as *const u64).read_unaligned() };
                    if n == 0 || n > 256 || !ptr_ok(p) {
                        continue;
                    }
                    for q in 0..n {
                        let m = unsafe { ((p + (q * 8) as u64) as *const u64).read_unaligned() };
                        if !ptr_ok(m) {
                            continue;
                        }
                        let ctl = unsafe { ((m + 0x18) as *const u16).read_unaligned() };
                        let idx = usize::from(ctl);
                        if idx >= count {
                            continue;
                        }
                        if st.wanted.get(idx) == Some(&true) {
                            push_unique(m);
                        }
                    }
                }
            }
        }
    }
    out
}

/// Mirrors an already-active mapping `m` (`+0x41 == 1`) onto `new_src`'s record list A/B
/// wherever `m` is currently listed under any of its original pad sources (`0x3000..=0x3013`).
unsafe fn mirror_active_listing(
    find_insert: extern "win64" fn(usize, *mut u8, *const u32) -> usize,
    append: extern "win64" fn(usize, usize, usize),
    base: usize,
    m: u64,
    orig_entries: &[(u32, u32, u32)],
    new_src: u32,
) {
    let Some(kval) = (unsafe { record_value(find_insert, base, new_src) }) else {
        return;
    };
    for &(pad_src, _, _) in orig_entries {
        if !(0x3000..=0x3013).contains(&pad_src) {
            continue;
        }
        let Some(pval) = (unsafe { record_value(find_insert, base, pad_src) }) else {
            continue;
        };
        for which in 0..2u64 {
            let p_list = pval + which * 0x10;
            let k_list = kval + which * 0x10;
            if unsafe { list_has(p_list, m) && !list_has(k_list, m) } {
                append(kval as usize, k_list as usize, m as usize);
            }
        }
    }
}

/// Patches existing mappings for our surgical PC actions and creates mappings for the
/// two PC-only weapon-cycle controls (`INPUT_NEXT_WEAPON` / `INPUT_PREV_WEAPON`).
unsafe fn bind_actions(base: usize, st: &mut EngineState, count: usize, cptr: u64, cands: &[u64]) {
    let alloc: extern "win64" fn(usize, usize) -> usize = unsafe { std::mem::transmute(base + GAME_ALLOC) };
    let find_insert: extern "win64" fn(usize, *mut u8, *const u32) -> usize =
        unsafe { std::mem::transmute(base + MAP_FIND_INSERT) };
    let append: extern "win64" fn(usize, usize, usize) = unsafe { std::mem::transmute(base + LIST_APPEND) };

    // Register every KBM source record before using the source map to patch mappings.
    if !st.sources_registered {
        for slot in 0..SLOT_COUNT {
            for key in [button_src(slot), combo_src(slot)] {
                let mut out = [0u8; 0x40];
                find_insert(base + SOURCES_CAP, out.as_mut_ptr(), &key);
            }
        }
        st.sources_registered = true;
    }

    // 1. Patch existing mappings for our dedicated PC actions.
    let mut newly_patched = 0u32;
    for &m in cands {
        let ctl = usize::from(unsafe { ((m + 0x18) as *const u16).read_unaligned() });
        if ctl >= count {
            continue;
        }
        let hash = unsafe { control_hash(cptr, ctl) };
        let Some(slot) = slot_for_hash(hash) else {
            continue;
        };
        let cur_set = unsafe { ((m + 0x10) as *const u64).read_unaligned() };
        if !ptr_ok(cur_set) {
            continue;
        }
        if st.patched.get(&m) == Some(&cur_set) {
            continue;
        }

        let cap = unsafe { (cur_set as *const u32).read_unaligned() } as usize;
        let cnt = unsafe { ((cur_set + 4) as *const u32).read_unaligned() } as usize;
        let eptr = unsafe { ((cur_set + 8) as *const u64).read_unaligned() };
        if cnt == 0 || cnt > 32 || cap < cnt || !ptr_ok(eptr) {
            continue;
        }
        let mut entries: Vec<(u32, u32, u32)> = Vec::with_capacity(cnt);
        for j in 0..cnt {
            let at = eptr + (j * 12) as u64;
            let a = unsafe { (at as *const u32).read_unaligned() };
            let b = unsafe { ((at + 4) as *const u32).read_unaligned() };
            let c = unsafe { ((at + 8) as *const u32).read_unaligned() };
            entries.push((a, b, c));
        }

        let vt = unsafe { (m as *const u64).read_unaligned() }.wrapping_sub(base as u64);
        let active = unsafe { ((m + 0x41) as *const u8).read() } == 1;

        match vt {
            CLASS_PLAIN => {
                let bsrc = native_vk(slot).unwrap_or_else(|| button_src(slot));
                if entries.iter().any(|e| e.0 == bsrc || e.1 == bsrc) {
                    st.patched.insert(m, cur_set);
                    SLOT_USES_BUTTON[slot].store(true, Ordering::Release);
                    continue;
                }
                let st_cnt = unsafe { ((m + 0x4c) as *const u32).read_unaligned() } as usize;
                let st_ptr = unsafe { ((m + 0x50) as *const u64).read_unaligned() };
                let rs_cnt = unsafe { ((m + 0x2c) as *const u32).read_unaligned() } as usize;
                let owner = unsafe { ((m + 0x08) as *const u64).read_unaligned() };
                if st_cnt != cnt || st_cnt > 32 || rs_cnt != cnt || !ptr_ok(st_ptr) || !ptr_ok(owner) {
                    continue;
                }
                let fresh = u64::from(unsafe { ((owner + 0x10) as *const u32).read_unaligned() });
                let total = cnt + 1;
                let pad_mode = entries
                    .iter()
                    .find(|e| e.0 >= 0x3000 && !is_stick(e.0))
                    .map_or(0, |e| e.2);

                let states = alloc(8, total * 8);
                let new_set = alloc(8, 0x10 + total * 12);
                if states == 0 || new_set == 0 {
                    continue;
                }
                // SAFETY: fresh game-heap allocations; written under SYSTEM_LOCK on the
                // input-update thread. State array updated with Release fence before set ptr
                // so entry count never exceeds state array length. Result array (+0x28) is
                // intentionally left untouched (no leak, no broken button state).
                unsafe {
                    std::ptr::copy_nonoverlapping(st_ptr as *const u8, states as *mut u8, st_cnt * 8);
                    ((states + st_cnt * 8) as *mut u64).write_unaligned(fresh);

                    let hdr = new_set as *mut u32;
                    hdr.write_unaligned(total as u32);
                    hdr.add(1).write_unaligned(total as u32);
                    ((new_set + 8) as *mut u64).write_unaligned((new_set + 0x10) as u64);
                    let ents = new_set + 0x10;
                    std::ptr::copy_nonoverlapping(eptr as *const u8, ents as *mut u8, cnt * 12);
                    let extra = (ents + cnt * 12) as *mut u32;
                    extra.write_unaligned(bsrc);
                    extra.add(1).write_unaligned(NO_SOURCE);
                    extra.add(2).write_unaligned(pad_mode);

                    std::sync::atomic::fence(Ordering::Release);
                    ((m + 0x50) as *mut u64).write_volatile(states as u64);
                    ((m + 0x48) as *mut u32).write_volatile(total as u32);
                    ((m + 0x4c) as *mut u32).write_volatile(total as u32);
                    std::sync::atomic::fence(Ordering::Release);
                    ((m + 0x10) as *mut u64).write_volatile(new_set as u64);
                }
                if active {
                    unsafe { mirror_active_listing(find_insert, append, base, m, &entries, bsrc) };
                }
                SLOT_USES_BUTTON[slot].store(true, Ordering::Release);
                st.patched.insert(m, new_set as u64);
                newly_patched += 1;
                if !st.logged_hashes.contains(&hash) {
                    st.logged_hashes.push(hash);
                    tracing::info!(
                        action = label_for_hash(hash),
                        source = format_args!("{bsrc:#x}"),
                        kind = "plain",
                        active,
                        "native actions: bound action"
                    );
                }
            }
            CLASS_STEPS | CLASS_THRESHOLD => {
                let csrc = combo_src(slot);
                if entries.iter().any(|e| e.1 == csrc) {
                    st.patched.insert(m, cur_set);
                    SLOT_USES_COMBO[slot].store(true, Ordering::Release);
                    continue;
                }
                let mut changed = false;
                let mut new_entries = entries.clone();
                for entry in &mut new_entries {
                    if entry.1 == NO_SOURCE && entry.0 >= 0x3000 && !is_stick(entry.0) {
                        entry.1 = csrc;
                        changed = true;
                    }
                }
                if !changed {
                    continue;
                }
                let new_set = alloc(8, 0x10 + cnt * 12);
                if new_set == 0 {
                    continue;
                }
                // SAFETY: same entry count so mapping's internal stage/threshold arrays stay valid.
                unsafe {
                    let hdr = new_set as *mut u32;
                    hdr.write_unaligned(cnt as u32);
                    hdr.add(1).write_unaligned(cnt as u32);
                    ((new_set + 8) as *mut u64).write_unaligned((new_set + 0x10) as u64);
                    for (j, &(a, b, c)) in new_entries.iter().enumerate() {
                        let at = (new_set + 0x10 + j * 12) as *mut u32;
                        at.write_unaligned(a);
                        at.add(1).write_unaligned(b);
                        at.add(2).write_unaligned(c);
                    }
                    std::sync::atomic::fence(Ordering::Release);
                    ((m + 0x10) as *mut u64).write_volatile(new_set as u64);
                }
                if active {
                    unsafe { mirror_active_listing(find_insert, append, base, m, &entries, csrc) };
                }
                SLOT_USES_COMBO[slot].store(true, Ordering::Release);
                st.patched.insert(m, new_set as u64);
                newly_patched += 1;
                if !st.logged_hashes.contains(&hash) {
                    st.logged_hashes.push(hash);
                    tracing::info!(
                        action = label_for_hash(hash),
                        source = format_args!("{csrc:#x}"),
                        kind = if vt == CLASS_STEPS { "steps" } else { "threshold" },
                        active,
                        "native actions: bound action"
                    );
                }
            }
            _ => {}
        }
    }

    // 2. Create mappings once for PC-only controls (`INPUT_NEXT_WEAPON` / `INPUT_PREV_WEAPON`)
    //    anchored to `INPUT_JUMP`'s context.
    if st.created.len() < CREATED_TARGETS.len()
        && let Some(jump_ctl) = st.jump_ctl
    {
        let mut anchor: Option<(u64, u8)> = None;
        for &m in cands {
            let ctl = unsafe { ((m + 0x18) as *const u16).read_unaligned() };
            if ctl != jump_ctl {
                continue;
            }
            let owner = unsafe { ((m + 0x08) as *const u64).read_unaligned() };
            let stamp = unsafe { ((m + 0x1a) as *const u8).read() };
            let active = unsafe { ((m + 0x41) as *const u8).read() } == 1;
            if ptr_ok(owner) && (anchor.is_none() || active) {
                anchor = Some((owner, stamp));
                if active {
                    break;
                }
            }
        }
        if let Some((ctx, stamp)) = anchor {
            let ctor: extern "win64" fn(usize, usize, *const u8) -> usize =
                unsafe { std::mem::transmute(base + MAPPING_CTOR) };
            for &(hash, slot, label) in &CREATED_TARGETS {
                if st.created.iter().any(|c| c.hash == hash) {
                    continue;
                }
                let Some(ctl) = (0..count).find(|&i| unsafe { control_hash(cptr, i) } == hash) else {
                    continue;
                };
                // Only create when the console build left the control without mappings.
                let existing = unsafe { ((cptr + (ctl * CONTROL_SIZE) as u64 + 4) as *const u32).read_unaligned() };
                if existing != 0 {
                    continue;
                }
                let src = button_src(slot);
                let set = alloc(8, 0x10 + 12);
                if set == 0 {
                    continue;
                }
                unsafe {
                    let h = set as *mut u32;
                    h.write_unaligned(1);
                    h.add(1).write_unaligned(1);
                    ((set + 8) as *mut u64).write_unaligned((set + 0x10) as u64);
                    let e = (set + 0x10) as *mut u32;
                    e.write_unaligned(src);
                    e.add(1).write_unaligned(NO_SOURCE);
                    e.add(2).write_unaligned(0);
                }
                let id = [ctl as u8, (ctl >> 8) as u8, stamp, 0];
                let m = ctor(ctx as usize, set, id.as_ptr()) as u64;
                if ptr_ok(m) {
                    SLOT_USES_BUTTON[slot].store(true, Ordering::Release);
                    st.created.push(CreatedMap {
                        hash,
                        slot,
                        mapping: m,
                        label,
                    });
                    tracing::info!(
                        action = label,
                        ctl = format_args!("{ctl:#x}"),
                        source = format_args!("{src:#x}"),
                        mapping = format_args!("{m:#x}"),
                        "native actions: created PC-only mapping anchored to INPUT_JUMP"
                    );
                }
            }
        }
    }

    if newly_patched > 0 {
        tracing::debug!(newly_patched, total = st.patched.len(), "native actions: mapping scan updated");
    }
}

/// Keeps created PC-only mappings (`INPUT_NEXT_WEAPON` / `INPUT_PREV_WEAPON`) active
/// whenever `INPUT_JUMP` is active, and listed under their button source while active.
unsafe fn sync_created_mappings(base: usize, st: &EngineState) {
    if st.created.is_empty() {
        return;
    }
    let Some(jump_ctl) = st.jump_ctl else {
        return;
    };
    let Some((count, cptr)) = (unsafe { controls_header(base as u64) }) else {
        return;
    };
    let jump_idx = usize::from(jump_ctl);
    if jump_idx >= count {
        return;
    }

    // Check INPUT_JUMP's own mapping list first (fast path); if none there is active,
    // also inspect active pad-source records in case an active context mapping lives only there.
    let mut jump_active = false;
    let obj = cptr + (jump_idx * CONTROL_SIZE) as u64;
    let n = unsafe { ((obj + 4) as *const u32).read_unaligned() } as usize;
    let mptr = unsafe { ((obj + 8) as *const u64).read_unaligned() };
    if n > 0 && n <= 16 && ptr_ok(mptr) {
        for k in 0..n {
            let m = unsafe { ((mptr + (k * 8) as u64) as *const u64).read_unaligned() };
            if ptr_ok(m) && unsafe { ((m + 0x41) as *const u8).read() } == 1 {
                jump_active = true;
                break;
            }
        }
    }
    if !jump_active {
        let hdr = (base + SOURCES_CAP) as *const u8;
        let groups = (unsafe { hdr.cast::<u32>().read_unaligned() } & 0x0fff_ffff) as usize;
        let gptr = unsafe { hdr.add(8).cast::<u64>().read_unaligned() };
        if groups > 0 && groups < 4096 && ptr_ok(gptr) {
            'outer: for g in 0..groups {
                let blk = gptr + (g * 0x790) as u64;
                for j in 0..16u64 {
                    if unsafe { ((blk + j) as *const u8).read() } >= 0x80 {
                        continue;
                    }
                    let rec = blk + 0x10 + j * 0x78;
                    let key = unsafe { (rec as *const u32).read_unaligned() };
                    if !(0x3000..=0x3013).contains(&key) {
                        continue;
                    }
                    for (cnt_off, ptr_off) in [(0x0cu64, 0x10u64), (0x1cu64, 0x20u64)] {
                        let ln = unsafe { ((rec + cnt_off) as *const u32).read_unaligned() } as usize;
                        let lp = unsafe { ((rec + ptr_off) as *const u64).read_unaligned() };
                        if ln == 0 || ln > 256 || !ptr_ok(lp) {
                            continue;
                        }
                        for q in 0..ln {
                            let m = unsafe { ((lp + (q * 8) as u64) as *const u64).read_unaligned() };
                            if ptr_ok(m)
                                && unsafe { ((m + 0x18) as *const u16).read_unaligned() } == jump_ctl
                                && unsafe { ((m + 0x41) as *const u8).read() } == 1
                            {
                                jump_active = true;
                                break 'outer;
                            }
                        }
                    }
                }
            }
        }
    }

    let set_active: extern "win64" fn(usize, u8) = unsafe { std::mem::transmute(base + MAPPING_SET_ACTIVE) };
    let find_insert: extern "win64" fn(usize, *mut u8, *const u32) -> usize =
        unsafe { std::mem::transmute(base + MAP_FIND_INSERT) };
    let append: extern "win64" fn(usize, usize, usize) = unsafe { std::mem::transmute(base + LIST_APPEND) };

    for cm in &st.created {
        if !ptr_ok(cm.mapping) {
            continue;
        }
        let active = unsafe { ((cm.mapping + 0x41) as *const u8).read() } == 1;
        if active != jump_active {
            set_active(cm.mapping as usize, u8::from(jump_active));
            tracing::trace!(action = cm.label, active = jump_active, "native actions: synced created mapping");
        }
        if jump_active {
            let src = button_src(cm.slot);
            if let Some(val) = unsafe { record_value(find_insert, base, src) }
                && unsafe { !list_has(val, cm.mapping) }
            {
                append(val as usize, val as usize, cm.mapping as usize);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Per-frame source feeder (sends KBM events ONLY on state changes)
// ---------------------------------------------------------------------------

fn our_window_in_front() -> bool {
    // SAFETY: plain Win32 queries.
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return false;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        pid == GetCurrentProcessId()
    }
}

fn vk_down(vk: u8) -> bool {
    match vk {
        0 => false,
        0x79 | 0x1b if mnk::closing_key(vk, mnk::CLOSING_INPUTS.load(Ordering::Acquire)) => false,
        _ if mnk::is_mouse_button(vk) => mnk::mouse_button_held(vk, 0),
        // Generic Shift / Ctrl / Alt match either left or right side.
        0x10 => unsafe { GetAsyncKeyState(0xA0) < 0 || GetAsyncKeyState(0xA1) < 0 },
        0x11 => unsafe { GetAsyncKeyState(0xA2) < 0 || GetAsyncKeyState(0xA3) < 0 },
        0x12 => unsafe { GetAsyncKeyState(0xA4) < 0 || GetAsyncKeyState(0xA5) < 0 },
        _ => unsafe { GetAsyncKeyState(i32::from(vk)) < 0 },
    }
}

/// `vk` is an Alt and Tab or Enter is down with it (Alt+Tab, Alt+Enter):
/// a window shortcut, not the action.
fn alt_chord(vk: u8) -> bool {
    matches!(vk, 0x12 | 0xA4 | 0xA5) && (vk_down(0x09) || vk_down(0x0D))
}

/// `vk` is an Alt and the player drives: there Alt is the vehicle menu
/// (`VehicleMenu`), not the shoulder swap.
fn alt_driving(vk: u8) -> bool {
    matches!(vk, 0x12 | 0xA4 | 0xA5)
        && matches!(crate::vehicle::seat(), crate::vehicle::Seat::Driver | crate::vehicle::Seat::BoatDriver)
}

// ---------------------------------------------------------------------------
// Mouse axes straight into minigame stick controls (pool cue, lockpick, ...)
// ---------------------------------------------------------------------------

/// Our sources for the mouse's motion, fed through `KBM_SET_SOURCE` with
/// -1..1 (a full axis each). Each feeds separate mappings we create
/// (`bind_mouse_axes`); a source entry is positional (entry `i` writes slot
/// `i` of the control), so it is never appended to a pad mapping.
const MOUSE_X_SRC: u32 = 0x2210;
const MOUSE_Y_SRC: u32 = 0x2211;
/// Low byte of an entry's param word: bit 1 full axis, bit 0 negate.
const PARAM_FULL_BIT: u32 = 2;
/// Entry state mode: fires on |v| > 0 (a full analog axis).
const STATE_ANY_NONZERO: u32 = 6;

/// Whether minigame stick controls read the mouse (experimental: `LARP_MOUSE_AXES=1`).
fn mouse_axes_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_MOUSE_AXES").map_or(false, |v| v.trim() == "1"))
}

/// Mouse counts per frame for a full stick (`LARP_MOUSE_AXIS_COUNTS`, default 12).
fn mouse_axis_counts() -> f32 {
    static V: OnceLock<f32> = OnceLock::new();
    *V.get_or_init(|| {
        std::env::var("LARP_MOUSE_AXIS_COUNTS")
            .ok()
            .and_then(|v| v.trim().parse::<f32>().ok())
            .filter(|v| *v > 0.0)
            .unwrap_or(12.0)
    })
}

/// A minigame's own right-stick control (pool cue, lockpick, fishing...).
fn minigame_axis_hash(h: u32) -> bool {
    !MINIGAME_RIGHT_STICK_HASHES.contains(&h)
        && (is_minigame_right_stick_hash(h) || extra_minigame_hashes().contains(&h))
}

/// Whether the mouse feeds the stick now ([`MOUSE_AXES_LIVE`]). The script
/// axes (`INPUT_SCRIPT_RIGHT_AXIS_X` / `_Y`, listed in rs-minigame.txt for the
/// underwater cable) count only without `INPUT_LOOK_LR` / `_UD` beside them:
/// with the look on the stick too they are a story scene's camera, which the
/// 1:1 look turns (fed as a stick as well, it turned the wrong way).
fn mouse_axes_live_with(rs: &[u32], script_look: bool, axis: impl Fn(u32) -> bool) -> bool {
    let look = rs.iter().any(|&h| h == 0xa987_235f || h == 0xd204_7988);
    script_look || rs.iter().any(|&h| axis(h) && !(look && (h == 0xa6b7_69e9 || h == 0x27a5_ebc0)))
}

/// Controls given the mouse's axis sources: the minigames' own, and
/// `INPUT_LOOK_LR` / `INPUT_LOOK_UD`, which the pool table reads for the cue
/// (fed only while a minigame control is on the stick, [`MOUSE_AXES_LIVE`],
/// so the free camera keeps its 1:1 look alone).
fn mouse_axis_hash(h: u32) -> bool {
    minigame_axis_hash(h) || h == 0xa987_235f || h == 0xd204_7988
}

/// A minigame control has an active mapping on the right stick (set each input update).
static MOUSE_AXES_LIVE: AtomicBool = AtomicBool::new(false);

/// The Right Stick holds only the horizontal look (`INPUT_LOOK_LR` /
/// `INPUT_SCRIPT_RIGHT_AXIS_X`): a script camera (the pool table before the
/// cue) reads it, not the gameplay look, so the 1:1 mouse look must not run.
/// The same with only a pool minigame's own axes (the cue's aim): the 1:1
/// pitch would tilt the script camera.
static SCRIPT_LOOK_ONLY: AtomicBool = AtomicBool::new(false);

fn script_look_only_with(rs: &[u32]) -> bool {
    !rs.is_empty() && rs.iter().all(|&h| h == 0xa987_235f || h == 0xa6b7_69e9 || minigame_axis_hash(h))
}

/// See [`SCRIPT_LOOK_ONLY`]; read by `mouselook`'s look hook.
pub(crate) fn script_look_only() -> bool {
    SCRIPT_LOOK_ONLY.load(Ordering::Acquire) && mouse_axes_enabled()
}

/// The mouse source for a right-stick pad source.
fn mouse_src_for(pad_src: u32) -> Option<u32> {
    match pad_src {
        RIGHT_X => Some(MOUSE_X_SRC),
        RIGHT_Y => Some(MOUSE_Y_SRC),
        _ => None,
    }
}

/// A pad mapping of a mouse-axis control with a right-stick entry.
struct PadAxis {
    mapping: u64,
    ctl: u16,
    owner: u64,
    stamp: u8,
    active: bool,
    /// The right-stick entries: (mouse source, param word, the entry's state mode).
    axes: Vec<(u32, u32, u32)>,
    /// Number of entries in the mapping.
    entries: usize,
}

/// The `CLASS_PLAIN` mappings of the mouse-axis controls that read the right
/// stick: from the controls' own lists and the `RIGHT_X` / `RIGHT_Y` records.
/// Read-only apart from `record_value`'s find-or-insert; under `SYSTEM_LOCK`.
unsafe fn pad_axis_mappings(
    base: usize,
    find_insert: extern "win64" fn(usize, *mut u8, *const u32) -> usize,
    count: usize,
    cptr: u64,
) -> Vec<PadAxis> {
    let mut cands: Vec<u64> = Vec::new();
    for i in 0..count {
        if !mouse_axis_hash(unsafe { control_hash(cptr, i) }) {
            continue;
        }
        let obj = cptr + (i * CONTROL_SIZE) as u64;
        let n = unsafe { ((obj + 4) as *const u32).read_unaligned() } as usize;
        let mptr = unsafe { ((obj + 8) as *const u64).read_unaligned() };
        if n == 0 || n > 16 || !ptr_ok(mptr) {
            continue;
        }
        for k in 0..n {
            let m = unsafe { ((mptr + (k * 8) as u64) as *const u64).read_unaligned() };
            if ptr_ok(m) && !cands.contains(&m) {
                cands.push(m);
            }
        }
    }
    for key in [RIGHT_X, RIGHT_Y] {
        let Some(val) = (unsafe { record_value(find_insert, base, key) }) else {
            continue;
        };
        for which in 0..2u64 {
            // `val` is the record + 8 (`record_value`): each list is cap, count, pointer.
            let list = val + which * 0x10;
            let cnt = unsafe { ((list + 4) as *const u32).read_unaligned() } as usize;
            let p = unsafe { ((list + 8) as *const u64).read_unaligned() };
            if cnt == 0 || cnt > 256 || !ptr_ok(p) {
                continue;
            }
            for q in 0..cnt {
                let m = unsafe { ((p + (q * 8) as u64) as *const u64).read_unaligned() };
                if !ptr_ok(m) {
                    continue;
                }
                let ctl = usize::from(unsafe { ((m + 0x18) as *const u16).read_unaligned() });
                if ctl < count && mouse_axis_hash(unsafe { control_hash(cptr, ctl) }) && !cands.contains(&m) {
                    cands.push(m);
                }
            }
        }
    }

    let mut out = Vec::new();
    for m in cands {
        let vt = unsafe { (m as *const u64).read_unaligned() }.wrapping_sub(base as u64);
        if vt != CLASS_PLAIN {
            continue;
        }
        let set = unsafe { ((m + 0x10) as *const u64).read_unaligned() };
        if !ptr_ok(set) {
            continue;
        }
        let cap = unsafe { (set as *const u32).read_unaligned() } as usize;
        let cnt = unsafe { ((set + 4) as *const u32).read_unaligned() } as usize;
        let eptr = unsafe { ((set + 8) as *const u64).read_unaligned() };
        if cnt == 0 || cnt > 32 || cap < cnt || !ptr_ok(eptr) {
            continue;
        }
        let st_cnt = unsafe { ((m + 0x4c) as *const u32).read_unaligned() } as usize;
        let st_ptr = unsafe { ((m + 0x50) as *const u64).read_unaligned() };
        let states_ok = st_cnt == cnt && ptr_ok(st_ptr);
        let mut axes = Vec::new();
        for j in 0..cnt {
            let at = eptr + (j * 12) as u64;
            let a = unsafe { (at as *const u32).read_unaligned() };
            let b = unsafe { ((at + 4) as *const u32).read_unaligned() };
            let c = unsafe { ((at + 8) as *const u32).read_unaligned() };
            if b != NO_SOURCE {
                continue;
            }
            let Some(src) = mouse_src_for(a) else {
                continue;
            };
            let mode = if states_ok { unsafe { ((st_ptr + (j * 8) as u64) as *const u32).read_unaligned() } } else { 0 };
            if !axes.iter().any(|&(s, _, _)| s == src) {
                axes.push((src, c, mode));
            }
        }
        if axes.is_empty() {
            continue;
        }
        out.push(PadAxis {
            mapping: m,
            ctl: unsafe { ((m + 0x18) as *const u16).read_unaligned() },
            owner: unsafe { ((m + 0x08) as *const u64).read_unaligned() },
            stamp: unsafe { ((m + 0x1a) as *const u8).read() },
            active: unsafe { ((m + 0x41) as *const u8).read() } == 1,
            axes,
            entries: cnt,
        });
    }
    out
}

/// Gives each mouse-axis control with a right-stick X / Y pad mapping a
/// separate `CLASS_PLAIN` mapping per mouse source (`MAPPING_CTOR`, as the
/// PC-only weapon-cycle mappings): one entry `{src, 0xf000, pad param}`, the
/// same control index, state mode 6 for a full axis. The control takes the
/// larger |value| of the pad's and ours per slot. Runs under `SYSTEM_LOCK`.
unsafe fn bind_mouse_axes(base: usize, st: &mut EngineState) {
    let alloc: extern "win64" fn(usize, usize) -> usize = unsafe { std::mem::transmute(base + GAME_ALLOC) };
    let find_insert: extern "win64" fn(usize, *mut u8, *const u32) -> usize =
        unsafe { std::mem::transmute(base + MAP_FIND_INSERT) };
    if !st.mouse_sources_registered {
        for key in [MOUSE_X_SRC, MOUSE_Y_SRC] {
            let mut out = [0u8; 0x40];
            find_insert(base + SOURCES_CAP, out.as_mut_ptr(), &key);
        }
        st.mouse_sources_registered = true;
    }
    if !mouse_axes_enabled() {
        return;
    }
    let Some((count, cptr)) = (unsafe { controls_header(base as u64) }) else {
        return;
    };
    let pads = unsafe { pad_axis_mappings(base, find_insert, count, cptr) };

    // A control's mapping set was rebuilt: its anchor is gone (or has a new
    // owner). Forget ours without touching it (it may be freed with its context).
    st.mouse_created.retain(|mm| {
        let alive = pads.iter().any(|p| p.mapping == mm.anchor && p.owner == mm.ctx && p.ctl == mm.ctl);
        if !alive {
            tracing::info!(
                ctl = format_args!("{:#x}", mm.ctl),
                source = format_args!("{:#x}", mm.src),
                "native actions: mouse axis mapping's control was rebuilt; re-creating"
            );
        }
        alive
    });

    let ctor: extern "win64" fn(usize, usize, *const u8) -> usize =
        unsafe { std::mem::transmute(base + MAPPING_CTOR) };
    // One mapping per (control, source), anchored to an active pad mapping when there is one.
    let mut wanted: Vec<(u16, u32)> = Vec::new();
    for p in &pads {
        for &(src, _, _) in &p.axes {
            if !wanted.contains(&(p.ctl, src)) {
                wanted.push((p.ctl, src));
            }
        }
    }
    for (ctl, src) in wanted {
        if st.mouse_created.iter().any(|mm| mm.ctl == ctl && mm.src == src) {
            continue;
        }
        let pick = |active_only: bool| {
            pads.iter()
                .filter(|p| p.ctl == ctl && ptr_ok(p.owner) && (!active_only || p.active))
                .find_map(|p| p.axes.iter().find(|a| a.0 == src).map(|&(_, param, mode)| (p, param, mode)))
        };
        let Some((pad, param, pad_mode)) = pick(true).or_else(|| pick(false)) else {
            continue;
        };
        // A full axis fires on |v| > 0; a half axis keeps the pad entry's own mode.
        let mode = if param & PARAM_FULL_BIT != 0 || pad_mode == 0 { STATE_ANY_NONZERO } else { pad_mode };
        let set = alloc(8, 0x10 + 12);
        if set == 0 {
            continue;
        }
        // SAFETY: fresh game-heap allocation, handed to the title's own ctor.
        unsafe {
            let h = set as *mut u32;
            h.write_unaligned(1);
            h.add(1).write_unaligned(1);
            ((set + 8) as *mut u64).write_unaligned((set + 0x10) as u64);
            let e = (set + 0x10) as *mut u32;
            e.write_unaligned(src);
            e.add(1).write_unaligned(NO_SOURCE);
            e.add(2).write_unaligned(param);
        }
        let id = [ctl as u8, (ctl >> 8) as u8, pad.stamp, 0];
        let m = ctor(pad.owner as usize, set, id.as_ptr()) as u64;
        if !ptr_ok(m) {
            continue;
        }
        // SAFETY: the mapping the ctor just built; one entry, so one state and one result.
        let (st_cnt, rs_cnt) = unsafe {
            let st_cnt = ((m + 0x4c) as *const u32).read_unaligned();
            let st_ptr = ((m + 0x50) as *const u64).read_unaligned();
            if st_cnt == 1 && ptr_ok(st_ptr) {
                (st_ptr as *mut u32).write_unaligned(mode);
            }
            (st_cnt, ((m + 0x2c) as *const u32).read_unaligned())
        };
        let hash = unsafe { control_hash(cptr, usize::from(ctl)) };
        if st_cnt != 1 || rs_cnt != 1 {
            tracing::warn!(
                hash = format_args!("{hash:#010x}"),
                states = st_cnt,
                results = rs_cnt,
                "native actions: created mouse axis mapping has an unexpected shape"
            );
        }
        st.mouse_created.push(MouseMap { ctl, src, anchor: pad.mapping, ctx: pad.owner, mapping: m });
        tracing::info!(
            hash = format_args!("{hash:#010x}"),
            ctl = format_args!("{ctl:#x}"),
            source = format_args!("{src:#x}"),
            param = format_args!("{param:#x}"),
            mode,
            pad_entries = pad.entries,
            mapping = format_args!("{m:#x}"),
            "native actions: created mouse axis mapping for stick control"
        );
        if pad.entries > 1 && !st.mouse_skipped.contains(&(ctl, src)) {
            st.mouse_skipped.push((ctl, src));
            tracing::info!(
                hash = format_args!("{hash:#010x}"),
                "native actions: pad mapping has several entries; the mouse writes slot 0 only"
            );
        }
    }
}

/// Keeps each created mouse-axis mapping active exactly while a pad mapping
/// of its control on the right stick is active, and listed under its mouse
/// source while active. Every frame, under `SYSTEM_LOCK`.
unsafe fn sync_mouse_mappings(base: usize, st: &EngineState) {
    if st.mouse_created.is_empty() {
        return;
    }
    let Some((count, cptr)) = (unsafe { controls_header(base as u64) }) else {
        return;
    };
    let find_insert: extern "win64" fn(usize, *mut u8, *const u32) -> usize =
        unsafe { std::mem::transmute(base + MAP_FIND_INSERT) };
    let set_active: extern "win64" fn(usize, u8) = unsafe { std::mem::transmute(base + MAPPING_SET_ACTIVE) };
    let append: extern "win64" fn(usize, usize, usize) = unsafe { std::mem::transmute(base + LIST_APPEND) };
    let pads = unsafe { pad_axis_mappings(base, find_insert, count, cptr) };
    for mm in &st.mouse_created {
        // Only touch ours while its anchor (and so its context) still lives.
        if !pads.iter().any(|p| p.mapping == mm.anchor && p.owner == mm.ctx && p.ctl == mm.ctl) {
            continue;
        }
        let want = pads
            .iter()
            .any(|p| p.ctl == mm.ctl && p.active && p.axes.iter().any(|a| a.0 == mm.src));
        let active = unsafe { ((mm.mapping + 0x41) as *const u8).read() } == 1;
        if active != want {
            set_active(mm.mapping as usize, u8::from(want));
            tracing::trace!(
                ctl = format_args!("{:#x}", mm.ctl),
                source = format_args!("{:#x}", mm.src),
                active = want,
                "native actions: synced mouse axis mapping"
            );
        }
        if want
            && let Some(val) = unsafe { record_value(find_insert, base, mm.src) }
            && unsafe { !list_has(val, mm.mapping) }
        {
            append(val as usize, val as usize, mm.mapping as usize);
        }
    }
}

/// Feeds the mouse's motion since the last frame into `MOUSE_X_SRC` /
/// `MOUSE_Y_SRC` as a full stick deflection, -1..1 (counts / `mouse_axis_counts`).
unsafe fn feed_mouse_axes(base: usize, cfg: mnk::NativeActionSettings) {
    static LAST: Mutex<Option<[i64; 2]>> = Mutex::new(None);
    static SENT: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];
    // With the axes off nothing reads these sources, so they are still fed,
    // always, for `kbm-controls.log` to show their records.
    let bound = mouse_axes_enabled();
    let [x, y, _, _] = crate::mouselook::native_mouse_totals();
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let (dx, dy) = match *last {
        Some([lx, ly]) => (x - lx, y - ly),
        None => (0, 0),
    };
    *last = Some([x, y]);
    drop(last);
    let live = cfg.enabled
        && (!bound || MOUSE_AXES_LIVE.load(Ordering::Acquire))
        && our_window_in_front()
        && !mnk::menu_open()
        && !mnk::user_unlocked();
    let scale = mouse_axis_counts();
    let values = if live {
        [(dx as f32 / scale).clamp(-1.0, 1.0), (-(dy as f32) / scale).clamp(-1.0, 1.0)]
    } else {
        [0.0, 0.0]
    };
    let set: extern "win64" fn(usize, *mut f32, u32, *const u32, f32) =
        unsafe { std::mem::transmute(base + KBM_SET_SOURCE) };
    for (k, src) in [MOUSE_X_SRC, MOUSE_Y_SRC].into_iter().enumerate() {
        let mut state = f32::from_bits(SENT[k].load(Ordering::Relaxed));
        if state != values[k] {
            let flags: u32 = 3;
            set(base + KBM_DEVICE, &mut state, src, &flags, values[k]);
            SENT[k].store(values[k].to_bits(), Ordering::Relaxed);
        }
    }
}

unsafe fn feed_slots(base: usize, cfg: mnk::NativeActionSettings, in_world: bool, vehicle_seated: bool) {
    let in_world = in_world
        && cfg.enabled
        && our_window_in_front()
        && !mnk::menu_open()
        && !larp_gpu::pipeline::holding_input();
    let unlocked = mnk::user_unlocked();
    let radial = in_world && crate::mouselook::radial_wheel_active();
    let cinematic = in_world && crate::vehicle::is_cinematic_camera_active();

    // While aiming, the wheel is the weapon zoom (`mnk`), not a weapon switch.
    // With the phone up (`PhoneWheel`), the wheel scrolls the phone instead.
    let phone_wheel = phone_state() != PHONE_CLOSED && mnk::phone_wheel_enabled();
    let wheel_dir = if in_world
        && cfg.wheel_weapon_switch
        && !unlocked
        && !mnk::wheel_zoom_active()
        && !phone_wheel
    {
        wheel_pulse().poll_for(now_ms(), cfg)
    } else {
        wheel_pulse().clear();
        None
    };

    let vehicle_aim_allowed = in_world
        && vehicle_seated
        && !unlocked
        && !radial
        && !cinematic
        && !mnk::force_on_foot_mode()
        && right_stick_context(crate::vehicle::seat) != StickContext::Minigame
        // On a motorbike / moped `BikeBoost` takes its key (LS), not the drive-by aim.
        && !(crate::vehicle::motorbike() && mnk::bike_boost_vk() == cfg.vehicle_aim);

    let aim_presses = mnk::take_aim_presses();
    let vehicle_aim = vehicle_aim_allowed
        && if mnk::is_mouse_button(cfg.vehicle_aim) {
            mnk::mouse_button_held(cfg.vehicle_aim, aim_presses)
        } else {
            vk_down(cfg.vehicle_aim)
        };
    let desired: [bool; SLOT_COUNT] = [
        wheel_dir == Some(WheelDir::Down) && !radial, // SLOT_WHEEL_NEXT_FOOT
        wheel_dir == Some(WheelDir::Up) && !radial,   // SLOT_WHEEL_PREV_FOOT
        wheel_dir == Some(WheelDir::Down) && radial,  // SLOT_WHEEL_NEXT_HUD
        wheel_dir == Some(WheelDir::Up) && radial,    // SLOT_WHEEL_PREV_HUD
        in_world && vk_down(cfg.headlights),          // SLOT_HEADLIGHTS
        in_world && vk_down(cfg.quick_throw),         // SLOT_QUICK_THROW
        in_world && [cfg.switch_shoulder, cfg.switch_shoulder_2].into_iter().any(|vk| vk_down(vk) && !alt_chord(vk) && !alt_driving(vk)), // SLOT_SWITCH_SHOULDER
        in_world && vk_down(cfg.dive),                // SLOT_DIVE
        vehicle_aim,                                 // SLOT_VEHICLE_AIM
    ];

    // SAFETY: verified `KBM_SET_SOURCE` prologue and `KBM_DEVICE` address.
    let set: extern "win64" fn(usize, *mut f32, u32, *const u32, f32) =
        unsafe { std::mem::transmute(base + KBM_SET_SOURCE) };

    for (slot, &down) in desired.iter().enumerate() {
        let value = if down { 1.0f32 } else { 0.0f32 };

        if SLOT_USES_BUTTON[slot].load(Ordering::Acquire) && native_vk(slot).is_none() {
            let mut state = f32::from_bits(SLOT_BTN_STATE[slot].load(Ordering::Relaxed));
            if state != value {
                let flags: u32 = if down { 7 } else { 0xb };
                set(base + KBM_DEVICE, &mut state, button_src(slot), &flags, value);
                SLOT_BTN_STATE[slot].store(value.to_bits(), Ordering::Relaxed);
            }
        }
        if SLOT_USES_COMBO[slot].load(Ordering::Acquire) {
            let mut state = f32::from_bits(SLOT_COMBO_STATE[slot].load(Ordering::Relaxed));
            if state != value {
                let flags: u32 = 3;
                set(base + KBM_DEVICE, &mut state, combo_src(slot), &flags, value);
                SLOT_COMBO_STATE[slot].store(value.to_bits(), Ordering::Relaxed);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_scan_uses_active_single_pad_inputs_and_prefers_the_original_button() {
        #[repr(C)]
        struct Sources {
            capacity: u32,
            count: u32,
            entries: u64,
        }

        let entries: [[u32; 3]; 4] = [
            [0x3007, NO_SOURCE, 0], // Xbox X
            [0x3006, 0x300a, 0],   // A + L3 chord
            [RIGHT_X, NO_SOURCE, 0],
            [0x1020, NO_SOURCE, 0], // native KBM source
        ];
        let sources = Sources {
            capacity: 4,
            count: 4,
            entries: entries.as_ptr() as u64,
        };
        let base = 0x1_4000_0000;
        let mut mapping = [0u64; 9];
        mapping[0] = base + CLASS_PLAIN;
        mapping[2] = std::ptr::addr_of!(sources) as u64;
        let address = mapping.as_ptr() as u64;
        assert_eq!(unsafe { active_pad_sources(base, address, true) }, None);
        mapping[8] = 1 << 8; // active flag at +0x41
        let mask = unsafe { active_pad_sources(base, mapping.as_ptr() as u64, true) }.unwrap();
        assert_eq!(mask, 1 << 7);
        assert_eq!(choose_pad_source(mask, 5), Some(7));
        assert_eq!(choose_pad_source(mask | (1 << 5), 5), Some(5));
        assert_eq!(choose_pad_source(mask | (1 << 6), 5), None);
    }

    fn standard_without_reload() -> LayoutMasks {
        let mut masks = LayoutMasks::default();
        for (from, to) in [(6, 10), (10, 5), (7, 6)] {
            masks.include(LayoutTarget { source: from, specific: false }, 1 << to);
        }
        masks
    }

    #[test]
    fn standard_interaction_keeps_reload_and_crouch_distinct_when_reload_is_absent() {
        let layout = standard_without_reload().resolve(Some(Seat::None));
        assert_eq!([7, 5, 10, 6].map(|from| layout.source(from)), [6, 7, 5, 10]);
        let caps = larp_game::prompts::KeyCapLayout::foot(|from| layout.source(from));
        assert_eq!(caps.foot_label(7), Some(5), "X shows the reload key");
        assert_eq!(caps.foot_label(5), Some(10), "B shows the crouch key");
        assert_eq!(caps.foot_label(6), Some(7), "A shows the jump key");
    }

    #[test]
    fn standard_interaction_completes_unusable_reload_records() {
        let base = 0x1_4000_0000;
        let foot = Some(Seat::None);
        let st = EngineState {
            layout_seat: foot,
            layout_targets: ["INPUT_SPRINT", "INPUT_DUCK", "INPUT_JUMP", "INPUT_RELOAD"]
                .map(|name| layout_target(foot, joaat(name))).to_vec(),
            ..Default::default()
        };
        let mut controls = [[0u8; CONTROL_SIZE]; 4];
        let entries = [
            [0x300a, NO_SOURCE, 0],
            [0x3005, NO_SOURCE, 0],
            [0x3006, NO_SOURCE, 0],
            [0x3004, 0x3006, 0],
        ];
        let sets = entries.each_ref().map(|entry| [1u64 | (1 << 32), entry.as_ptr() as u64]);
        let mut mappings = [[0u64; 9]; 4];
        for (i, mapping) in mappings.iter_mut().enumerate() {
            controls[i][CONTROL_FLAGS_OFFSET as usize] = CONTROL_ENABLED_BIT;
            mapping[0] = base + CLASS_PLAIN;
            mapping[2] = sets[i].as_ptr() as u64;
            mapping[3] = i as u64;
            mapping[8] = 1 << 8;
        }
        let scan = |controls: &[[u8; CONTROL_SIZE]; 4], mappings: &[[u64; 9]; 4]| {
            let candidates = mappings.each_ref().map(|mapping| mapping.as_ptr() as u64);
            unsafe { read_layout(base, controls.len(), controls.as_ptr() as u64, &st, &candidates) }
        };
        let standard = PadLayout::with_routes(&[(6, 10), (10, 5), (7, 6), (5, 7)]);
        assert_eq!(scan(&controls, &mappings), standard, "active chord");
        controls[3][CONTROL_FLAGS_OFFSET as usize] = 0;
        assert_eq!(scan(&controls, &mappings), standard, "active but disabled");
        controls[3][CONTROL_FLAGS_OFFSET as usize] = CONTROL_ENABLED_BIT;
        mappings[3][2] = 0;
        assert_eq!(scan(&controls, &mappings), standard, "unreadable source set");
        mappings[3][8] = 0;
        assert_eq!(scan(&controls, &mappings), standard, "no active reload");
    }

    #[test]
    fn standard_interaction_respects_other_assignments_and_contexts() {
        let foot = Some(Seat::None);
        for seat in [None, Some(Seat::Driver), Some(Seat::BoatDriver)] {
            assert_eq!(standard_without_reload().resolve(seat).source(5), 5);
        }
        let classic = PadLayout::default();
        let standard = PadLayout::with_routes(&[(6, 10), (10, 5), (7, 6), (5, 7)]);
        let mut masks = LayoutMasks::default();
        for &(_, source) in FOOT {
            masks.common[source as usize] = 1 << source;
        }
        assert_eq!(masks.resolve(foot), classic);
        for (source, mask, expected) in [
            (5, 0, standard),
            (5, 1 << 7, standard),
            (5, (1 << 7) | (1 << 6), standard), // only X is free
            (5, 1 << 5, classic),
            (5, 1 << 4, classic),
            (5, (1 << 4) | (1 << 6), classic),
            (11, 1 << 7, classic), // cover claims X
            (9, 1 << 8, classic),  // collides with literal LB
            (6, 1 << 4, classic),  // ambiguous sprint
            (4, (1 << 9) | (1 << 11), classic), // unrelated ambiguity
        ] {
            let mut masks = standard_without_reload();
            masks.include(LayoutTarget { source, specific: false }, mask);
            assert_eq!(masks.resolve(foot), expected, "source {source}, mask {mask:#x}");
        }
        for missing in [6, 7, 10] {
            let mut masks = standard_without_reload();
            masks.common[missing] = 0;
            assert_eq!(masks.resolve(foot), classic);
        }
    }

    #[test]
    fn every_primary_assignment_preserves_all_literal_and_remapped_destinations() {
        let mut masks = LayoutMasks::default();
        for mut combination in 0..5usize.pow(4) {
            for from in [5, 6, 7, 10] {
                masks.common[from] = [0, 1 << 5, 1 << 6, 1 << 7, 1 << 10][combination % 5];
                combination /= 5;
            }
            let layout = masks.resolve(Some(Seat::None));
            let mut actual = std::array::from_fn::<_, 16, _>(|from| layout.source(from as u8));
            actual.sort_unstable();
            assert_eq!(actual, std::array::from_fn(|i| i as u8));
        }
    }

    #[test]
    fn vehicle_layout_prefers_its_own_controls_and_never_leaks_into_foot_input() {
        let car = Some(Seat::Driver);
        let boat = Some(Seat::BoatDriver);
        let common = layout_target(car, joaat("INPUT_VEH_ACCELERATE")).unwrap();
        let specific = layout_target(car, joaat("INPUT_VEH_CAR_ACCELERATE")).unwrap();
        assert_eq!(layout_target(boat, joaat("INPUT_VEH_CAR_ACCELERATE")), None);
        assert_eq!(layout_target(car, joaat("INPUT_SPRINT")), None);
        assert_eq!(layout_target(None, joaat("INPUT_VEH_HORN")), None);
        let mut masks = LayoutMasks::default();
        masks.include(common, 1 << 5);
        assert_eq!(masks.resolve(car).source(12), 5);
        masks.include(specific, 1 << 7);
        masks.include(layout_target(car, joaat("INPUT_VEH_HORN")).unwrap(), 1 << 6);
        let active = masks.resolve(car);
        assert_eq!((active.source(12), active.source(10)), (7, 6));
        let packed = PadLayout::tag(Seat::Driver) | active.0;
        assert_eq!(PadLayout::for_seat(packed, Seat::Driver), active);
        assert_eq!(PadLayout::for_seat(packed, Seat::None), PadLayout::default());
        assert_eq!(PadLayout::for_seat(packed, Seat::BoatDriver), PadLayout::default());
        masks.include(specific, 1 << 8);
        assert_eq!(masks.resolve(car).source(12), 12, "ambiguous assignments stay literal");
    }

    #[test]
    fn generic_minigame_flags_script_read_right_stick_only() {
        const A: [u32; 24] = [
            0x00c2_7653, 0x08f8_bc6d, 0x23ae_34a2, 0x3909_48dc, 0x3d23_549a, 0x5a0d_179f, 0x6bc9_04fc, 0x7a90_93de,
            0x8457_4ae8, 0x8ed9_2e16, 0xa1eb_1353, 0xa987_235f, 0xaaa3_b5de, 0xba60_039f, 0xc065_1d40, 0xc3f3_5f77,
            0xcf0b_92e6, 0xd085_019c, 0xd204_7988, 0xd234_fbfa, 0xe456_28f2, 0xeb41_30df, 0xefcf_e6b7, 0xf6ff_a20a,
        ];
        const B: [u32; 23] = [
            0x08f8_bc6d, 0x16d7_3e1d, 0x23ae_34a2, 0x2b98_1f4f, 0x3909_48dc, 0x4825_60ee, 0x4aa1_560e, 0x642d_e054,
            0x6bc9_04fc, 0x7a90_93de, 0x8457_4ae8, 0x8ed9_2e16, 0xa1eb_1353, 0xa987_235f, 0xb6f3_e4fe, 0xba60_039f,
            0xc065_1d40, 0xc3f3_5f77, 0xd204_7988, 0xd234_fbfa, 0xdebd_7ef6, 0xefcf_e6b7, 0xf1f9_cd26,
        ];
        assert!(!generic_minigame_with(&[], &[]));
        assert!(!generic_minigame_with(&A, &[]));
        assert!(!generic_minigame_with(&B, &[]));
        assert!(generic_minigame_with(&[0xa987_235f, 0xd204_7988], &[]));
        assert!(generic_minigame_with(&[0xa987_235f, 0xd204_7988, 0xeafa_d9ba], &[]));
        assert!(!generic_minigame_with(&[0x4685_aa33, 0x60c6_5eb4, 0xa987_235f, 0xd204_7988], &[]));
        // rs-camera.txt can mark an unknown control as ordinary play.
        assert!(!generic_minigame_with(&[0x3d23_549a, 0xeafa_d9ba], &[0xeafa_d9ba]));
        let f = parse_hash_file("# camera\ngeneric=0\n0xEAFAD9BA\n");
        assert!(f.generic_off);
        assert_eq!(f.hashes, vec![0xeafa_d9ba]);
        // rs-minigame.txt rules: the hash on the stick, none of its `!` hashes.
        let r = parse_hash_file("# pool\n0xeafad9ba !0xa987235f  # aim only\n0x1234\n");
        assert_eq!(r.rules, vec![(0xeafa_d9ba, vec![0xa987_235f]), (0x1234, vec![])]);
        const P: [u32; 15] = [
            0x23ae_34a2, 0x7a90_93de, 0x8457_4ae8, 0x8ed9_2e16, 0xaaa3_b5de, 0xba60_039f, 0xc065_1d40, 0xcf0b_92e6,
            0xd085_019c, 0xd204_7988, 0xd234_fbfa, 0xe456_28f2, 0xeafa_d9ba, 0xeb41_30df, 0xefcf_e6b7,
        ];
        assert!(file_rules_match(&r.rules, &P));
        assert!(!file_rules_match(&r.rules, &[0xa987_235f, 0xd204_7988, 0xeafa_d9ba]));
        assert!(!file_rules_match(&r.rules, &[0xa987_235f, 0xd204_7988]));
        assert!(file_rules_match(&r.rules, &[0x1234]));
        assert!(!parse_hash_file("generic=1\n").generic_off);
    }

    #[test]
    fn joaat_matches_known_title_controls() {
        assert_eq!(joaat("INPUT_NEXT_WEAPON"), HASH_NEXT_WEAPON);
        assert_eq!(joaat("INPUT_PREV_WEAPON"), HASH_PREV_WEAPON);
        assert_eq!(joaat("INPUT_JUMP"), HASH_JUMP);
        assert_eq!(joaat("INPUT_HUD_QUICK_SELECT_NEXT_ITEM"), HASH_HUD_QUICK_SELECT_NEXT_ITEM);
        assert_eq!(joaat("INPUT_HUD_QUICK_SELECT_PREV_ITEM"), HASH_HUD_QUICK_SELECT_PREV_ITEM);
        assert_eq!(joaat("INPUT_VEH_HEADLIGHT_NEXT"), HASH_VEH_HEADLIGHT_NEXT);
        assert_eq!(joaat("INPUT_QUICK_THROW_AIM"), HASH_QUICK_THROW_AIM);
        assert_eq!(joaat("INPUT_DETONATE"), HASH_DETONATE);
        assert_eq!(joaat("INPUT_SCOPED_DETONATE"), HASH_SCOPED_DETONATE);
        assert_eq!(joaat("INPUT_SWITCH_SHOULDER"), HASH_SWITCH_SHOULDER);
        assert_eq!(joaat("INPUT_DIVE"), HASH_DIVE);
        assert_eq!(joaat("INPUT_VEH_CAR_AIM"), HASH_VEH_CAR_AIM);
        assert_eq!(joaat("INPUT_VEH_BOAT_AIM"), HASH_VEH_BOAT_AIM);
        assert!(MINIGAME_RIGHT_STICK_HASHES.contains(&0xbd20_44f6)); // INPUT_LOCKPICK_RIGHT_LR
        assert!(MINIGAME_RIGHT_STICK_HASHES.contains(&0x1aaa_e62a)); // INPUT_LOCKPICK_RIGHT_UD
        assert!(MINIGAME_RIGHT_STICK_HASHES.contains(&0x4fd4_e558)); // INPUT_MINIGAME_FISHING_RIGHT_AXIS_X
        assert!(MINIGAME_RIGHT_STICK_HASHES.contains(&0x95f2_f193)); // INPUT_MINIGAME_FISHING_RIGHT_AXIS_Y
        assert!(MINIGAME_RIGHT_STICK_HASHES.contains(&0x39ce_21f8)); // INPUT_MINIGAME_ROTATE_RIGHT_STICK_X
        assert!(MINIGAME_RIGHT_STICK_HASHES.contains(&0x4b91_c57f)); // INPUT_MINIGAME_ROTATE_RIGHT_STICK_Y
        assert!(MINIGAME_RIGHT_STICK_HASHES.contains(&0x8ca2_e22a)); // van slim jim break-in, X
        assert!(MINIGAME_RIGHT_STICK_HASHES.contains(&0xbba2_a415)); // van slim jim break-in, Y
        assert_eq!(
            parse_hash_list("# pool\n0x1234ABCD  # aim\n\nDEAD_BEEF\nzz\n"),
            vec![0x1234_abcd, 0xdead_beef]
        );
        // Case-insensitive parity.
        assert_eq!(joaat("input_next_weapon"), joaat("INPUT_NEXT_WEAPON"));
    }

    #[test]
    fn reserved_scroll_does_not_leak_or_block_the_other_direction() {
        for (delta, expected) in [(120, WheelDir::Down), (-120, WheelDir::Up)] {
            let cfg = mnk::NativeActionSettings {
                reserve_wheel_up: delta > 0,
                reserve_wheel_down: delta < 0,
                ..Default::default()
            };
            let mut p = WheelPulse::default();
            p.scroll(2 * delta + delta / 2, 1000);
            assert!(p.poll(1000).is_some());
            assert_eq!(p.poll_for(1001, cfg), None);
            assert_eq!(p.rest, 0);
            assert_eq!(p.poll(1002), None);
            p.scroll(-delta, 1002);
            assert_eq!(p.poll_for(1003, cfg), Some(expected));
        }
    }

    #[test]
    fn wheel_pulse_holds_100ms_with_60ms_gap() {
        let mut p = WheelPulse::default();
        // Two downward notches queued.
        p.scroll(-240, 1000);
        assert_eq!(p.poll(1000), Some(WheelDir::Down));
        assert_eq!(p.poll(1050), Some(WheelDir::Down));
        assert_eq!(p.poll(1099), Some(WheelDir::Down));
        // Released at 1100 ms; stays in 60 ms gap until 1160 ms.
        assert_eq!(p.poll(1100), None);
        assert_eq!(p.poll(1159), None);
        // Second notch starts at 1160 ms and holds for 100 ms.
        assert_eq!(p.poll(1160), Some(WheelDir::Down));
        assert_eq!(p.poll(1259), Some(WheelDir::Down));
        assert_eq!(p.poll(1260), None);

        // Direction reversal clears opposite-direction backlog.
        p.scroll(-360, 1400);
        p.scroll(120, 1400);
        assert_eq!(p.poll(1400), Some(WheelDir::Up));
        assert_eq!(p.poll(1600), None);
    }

    #[test]
    fn wheel_pulse_keeps_no_long_backlog() {
        let mut p = WheelPulse::default();
        // Ten notches at once: two wait, the rest are dropped.
        p.scroll(-1200, 0);
        assert_eq!(p.queue.len(), WHEEL_QUEUE_MAX);
        let mut presses = 0;
        let mut was = None;
        for ms in 0..2000 {
            let now = p.poll(ms);
            if now.is_some() && was.is_none() {
                presses += 1;
            }
            was = now;
        }
        assert_eq!(presses, 2);
        // A notch that waited too long (here: behind a long press) is dropped.
        let mut p = WheelPulse::default();
        p.scroll(120, 5000);
        assert_eq!(p.poll(5000 + WHEEL_STALE_MS + 1), None);
        // `minigame=0` is read beside `generic=0`.
        let f = parse_hash_file("generic=0\nminigame = 0\n");
        assert!(f.generic_off && f.minigame_off);
        assert!(!parse_hash_file("minigame=1\n").minigame_off);
    }

    #[test]
    fn active_context_reader_detects_lockpick_mapping() {
        #[repr(C, align(8))]
        struct FakeMapping {
            bytes: [u8; 0x60],
        }
        #[repr(C, align(8))]
        struct FakeGroup {
            bytes: [u8; 0x790],
        }

        let mut mapping = FakeMapping { bytes: [0; 0x60] };
        let lockpick_ctl: u16 = 0x003d;
        mapping.bytes[0x18..0x1a].copy_from_slice(&lockpick_ctl.to_le_bytes());
        mapping.bytes[0x41] = 0; // initially inactive

        let list_entries: [u64; 1] = [std::ptr::addr_of!(mapping) as u64];

        let mut group = FakeGroup { bytes: [0xff; 0x790] };
        // Slot 2 occupied (< 0x80) with key = RIGHT_X (0x3012), list A pointing at `list_entries`.
        group.bytes[2] = 0x01;
        let rec_off = 0x10 + 2 * 0x78;
        group.bytes[rec_off..rec_off + 4].copy_from_slice(&RIGHT_X.to_le_bytes());
        group.bytes[rec_off + 0x0c..rec_off + 0x10].copy_from_slice(&1u32.to_le_bytes());
        group.bytes[rec_off + 0x10..rec_off + 0x18]
            .copy_from_slice(&(list_entries.as_ptr() as u64).to_le_bytes());
        group.bytes[rec_off + 0x1c..rec_off + 0x20].copy_from_slice(&0u32.to_le_bytes());

        let gptr = std::ptr::addr_of!(group) as u64;
        let minigame_ctls = [lockpick_ctl, 0x01a5];
        let camera_ctls = [0x0007u16];

        // Inactive mapping -> false.
        assert_eq!(
            unsafe { scan_minigame_active_in_map(1, gptr, 0, 0, &minigame_ctls, &camera_ctls).stick },
            (StickContext::Idle, None)
        );

        // Activate known minigame mapping (+0x41 = 1) -> detected immediately.
        mapping.bytes[0x41] = 1;
        assert_eq!(
            unsafe { scan_minigame_active_in_map(1, gptr, 0, 0, &minigame_ctls, &camera_ctls).stick },
            (StickContext::Minigame, Some(lockpick_ctl))
        );

        // Normal camera look control active -> false (normal gameplay).
        let camera_ctl: u16 = 0x0007;
        mapping.bytes[0x18..0x1a].copy_from_slice(&camera_ctl.to_le_bytes());
        assert_eq!(
            unsafe { scan_minigame_active_in_map(1, gptr, 0, 0, &minigame_ctls, &camera_ctls).stick },
            (StickContext::Idle, None)
        );

        // Unknown single-stick minigame active while camera look is inactive -> detected!
        let single_stick_ctl: u16 = 0x02bb;
        mapping.bytes[0x18..0x1a].copy_from_slice(&single_stick_ctl.to_le_bytes());
        assert_eq!(
            unsafe { scan_minigame_active_in_map(1, gptr, 0, 0, &minigame_ctls, &camera_ctls).stick },
            (StickContext::Inferred, Some(single_stick_ctl))
        );

        // Camera look mapping stays active (+0x41 == 1), but script disables it via
        // `DISABLE_CONTROL_ACTION` (clearing bit 1 of `[control + 0x158]`) while a
        // script right-stick control remains enabled -> detected immediately!
        #[derive(Clone)]
        #[repr(C, align(8))]
        struct FakeControl {
            bytes: [u8; CONTROL_SIZE],
        }
        let mut controls = vec![FakeControl { bytes: [0; CONTROL_SIZE] }; 16];
        let cam_ctl: u16 = 3;
        let script_rs_ctl: u16 = 5;
        controls[usize::from(cam_ctl)].bytes[CONTROL_FLAGS_OFFSET as usize] = CONTROL_ENABLED_BIT;
        controls[usize::from(script_rs_ctl)].bytes[CONTROL_FLAGS_OFFSET as usize] = CONTROL_ENABLED_BIT;

        let mut cam_map = FakeMapping { bytes: [0; 0x60] };
        cam_map.bytes[0x18..0x1a].copy_from_slice(&cam_ctl.to_le_bytes());
        cam_map.bytes[0x41] = 1;
        let mut script_map = FakeMapping { bytes: [0; 0x60] };
        script_map.bytes[0x18..0x1a].copy_from_slice(&script_rs_ctl.to_le_bytes());
        script_map.bytes[0x41] = 1;

        let both_entries: [u64; 2] = [
            std::ptr::addr_of!(cam_map) as u64,
            std::ptr::addr_of!(script_map) as u64,
        ];
        group.bytes[rec_off + 0x0c..rec_off + 0x10].copy_from_slice(&2u32.to_le_bytes());
        group.bytes[rec_off + 0x10..rec_off + 0x18]
            .copy_from_slice(&(both_entries.as_ptr() as u64).to_le_bytes());

        let cptr = controls.as_ptr() as u64;
        // Both enabled -> normal camera look (not minigame).
        assert_eq!(
            unsafe {
                scan_minigame_active_in_map(1, gptr, controls.len(), cptr, &minigame_ctls, &[cam_ctl]).stick
            },
            (StickContext::Idle, None)
        );
        // Script disables camera look (`[control + 0x158] &= ~2`) -> minigame activates immediately!
        controls[usize::from(cam_ctl)].bytes[CONTROL_FLAGS_OFFSET as usize] = 0;
        assert_eq!(
            unsafe {
                scan_minigame_active_in_map(1, gptr, controls.len(), cptr, &minigame_ctls, &[cam_ctl]).stick
            },
            (StickContext::Inferred, Some(script_rs_ctl))
        );

        controls[usize::from(script_rs_ctl)].bytes[0x128..0x12c]
            .copy_from_slice(&0x69cf_4b1fu32.to_le_bytes());
        let scan = |known: &[u16]| unsafe {
            scan_minigame_active_in_map(1, gptr, controls.len(), cptr, known, &[cam_ctl]).stick
        };
        assert_eq!(scan(&minigame_ctls), (StickContext::Radio, Some(script_rs_ctl)));
        assert_eq!(scan(&[script_rs_ctl]), (StickContext::Minigame, Some(script_rs_ctl)));

        // An unrelated mapping preceding the radio must not hide it. A known
        // minigame still wins, and an enabled camera cancels the fallback.
        controls[usize::from(cam_ctl)].bytes[CONTROL_FLAGS_OFFSET as usize] = CONTROL_ENABLED_BIT;
        let scan_both = |known: &[u16], camera: &[u16]| unsafe {
            scan_minigame_active_in_map(1, gptr, controls.len(), cptr, known, camera).stick
        };
        assert_eq!(scan_both(&[], &[7]), (StickContext::Radio, Some(script_rs_ctl)));
        assert_eq!(scan_both(&[cam_ctl], &[7]), (StickContext::Minigame, Some(cam_ctl)));
        assert_eq!(scan_both(&[], &[cam_ctl]), (StickContext::Idle, None));
        assert_eq!(scan_both(&[], &[]), (StickContext::Idle, None));
    }

    #[test]
    fn drill_triggers_without_stick_caches() {
        #[repr(align(8))]
        struct Aligned<T>(T);
        // Only the two headers and the gap between them need backing storage.
        const MAP: usize = SOURCES_CAP - CONTROLS_COUNT;
        let scan = |count: u32, lt_enabled: bool, rt_active: bool, keys: [u32; 2]| {
            let mut headers = [0u8; MAP + 16];
            let mut controls = Aligned([[0u8; CONTROL_SIZE]; 2]);
            let mut mappings = Aligned([[0u8; 0x60]; 2]);
            let mut entries = [0u64; 2];
            let mut group = Aligned([0xffu8; 0x790]);
            for (i, hash) in [HASH_SCRIPT_LT, HASH_SCRIPT_RT].into_iter().enumerate() {
                controls.0[i][0x128..0x12c].copy_from_slice(&hash.to_le_bytes());
                if i != 0 || lt_enabled {
                    controls.0[i][CONTROL_FLAGS_OFFSET as usize] = CONTROL_ENABLED_BIT;
                }
                mappings.0[i][0x18..0x1a].copy_from_slice(&(i as u16).to_le_bytes());
                mappings.0[i][0x41] = u8::from(i != 1 || rt_active);
                entries[i] = mappings.0[i].as_ptr() as u64;
                group.0[i] = 1;
                let rec = 0x10 + i * 0x78;
                group.0[rec..rec + 4].copy_from_slice(&keys[i].to_le_bytes());
                // Put LT in list A and RT in list B.
                let list = rec + 0x0c + i * 0x10;
                group.0[list..list + 4].copy_from_slice(&1u32.to_le_bytes());
                let entry = std::ptr::addr_of!(entries[i]) as u64;
                group.0[list + 4..list + 12].copy_from_slice(&entry.to_le_bytes());
            }
            headers[..4].copy_from_slice(&count.to_le_bytes());
            headers[4..12].copy_from_slice(&(controls.0.as_ptr() as u64).to_le_bytes());
            headers[MAP..MAP + 4].copy_from_slice(&1u32.to_le_bytes());
            headers[MAP + 8..MAP + 16].copy_from_slice(&(group.0.as_ptr() as u64).to_le_bytes());
            let base = headers.as_ptr() as u64 - CONTROLS_COUNT as u64;
            // SAFETY: both header RVAs point into headers and all referenced arrays stay live.
            let result = unsafe { scan_minigame_active(base, &[], &[]) };
            assert_eq!(result.stick, (StickContext::Idle, None));
            result.trigger_pair
        };
        let triggers = [0x3009, 0x300c];
        assert!(scan(2, true, true, triggers));
        assert!(!scan(2, false, true, triggers));
        assert!(!scan(2, true, false, triggers));
        assert!(!scan(2, true, true, [0x300c, 0x3009]));
        assert!(!scan(1, true, true, triggers)); // RT index out of bounds
        assert!(!scan(0, true, true, triggers)); // no control table
    }

    #[test]
    fn trigger_minigame_requires_both_enabled_matching_sources() {
        assert_eq!(HASH_SCRIPT_LT, 0x2b31_4a1e);
        assert_eq!(HASH_SCRIPT_RT, 0x26e9_cd17);
        #[repr(align(8))]
        struct Aligned<T>(T);
        let scan = |lt_enabled: bool, rt_active: bool, rt_hash: u32| {
            let mut controls = [[0u8; CONTROL_SIZE]; 3];
            let mut mappings = Aligned([[0u8; 0x60]; 3]);
            let mut entries = [0u64; 3];
            let mut group = Aligned([0xffu8; 0x790]);
            let sources = [(RIGHT_X, 0u32), (LEFT_TRIGGER, HASH_SCRIPT_LT), (RIGHT_TRIGGER, rt_hash)];
            for (i, (key, hash)) in sources.into_iter().enumerate() {
                if i != 1 || lt_enabled {
                    controls[i][CONTROL_FLAGS_OFFSET as usize] = CONTROL_ENABLED_BIT;
                }
                controls[i][0x128..0x12c].copy_from_slice(&hash.to_le_bytes());
                mappings.0[i][0x18..0x1a].copy_from_slice(&(i as u16).to_le_bytes());
                mappings.0[i][0x41] = u8::from(i != 2 || rt_active);
                entries[i] = mappings.0[i].as_ptr() as u64;
                group.0[i] = 1;
                let rec = 0x10 + i * 0x78;
                group.0[rec..rec + 4].copy_from_slice(&key.to_le_bytes());
                group.0[rec + 0x0c..rec + 0x10].copy_from_slice(&1u32.to_le_bytes());
                let list = std::ptr::addr_of!(entries[i]) as u64;
                group.0[rec + 0x10..rec + 0x18].copy_from_slice(&list.to_le_bytes());
            }
            // SAFETY: the group, lists, mappings and controls above stay live during the scan.
            unsafe { scan_minigame_active_in_map(1, group.0.as_ptr() as u64, 3, controls.as_ptr() as u64, &[0], &[]) }
        };
        let both = scan(true, true, HASH_SCRIPT_RT);
        assert_eq!(both.stick, (StickContext::Minigame, Some(0)));
        assert!(both.trigger_pair);
        assert!(!scan(false, true, HASH_SCRIPT_RT).trigger_pair);
        assert!(!scan(true, false, HASH_SCRIPT_RT).trigger_pair);
        assert!(!scan(true, true, HASH_SCRIPT_LT).trigger_pair);
        // No drill control (a gym workout): the pair is up, but it is not the drill.
        assert!(!both.drill);
    }

    #[test]
    fn the_rev_minigame_is_gas_without_steering() {
        let sig = DEFAULT_REV_SIGNATURE;
        let gas = (RIGHT_TRIGGER, 0x5b9f_d4e2);
        // Motel, 13 Dec: at the wheel, the gas and its pair on RT, no left stick.
        assert!(rev_throttle_with(true, &[gas, (RIGHT_TRIGGER, 0xb9f5_44b0)], &sig));
        // Normal driving steers on the left stick X.
        assert!(!rev_throttle_with(true, &[gas, (LEFT_X, 0x4d8f_b4c1)], &sig));
        // The gas off between the minigame's pushes, on foot, or `SoftThrottle = none`.
        assert!(!rev_throttle_with(true, &[(RIGHT_TRIGGER, 0xb9f5_44b0)], &sig));
        assert!(!rev_throttle_with(false, &[gas], &sig));
        assert!(!rev_throttle_with(true, &[gas], &[]));
    }

    #[test]
    fn script_axes_drive_the_mouse_on_the_cable_but_not_in_a_story_scene() {
        // rs-minigame.txt lists INPUT_SCRIPT_RIGHT_AXIS_X for the underwater cable.
        let listed = |h: u32| h == 0xa6b7_69e9 || h == 0xeafa_d9ba;
        // The cable (diag logs): only the script axes on the stick.
        assert!(mouse_axes_live_with(&[0x27a5_ebc0, 0xa6b7_69e9], false, listed));
        // A walk-and-talk / office scene: the same axes with the look; the 1:1 look turns it.
        assert!(!mouse_axes_live_with(&[0x27a5_ebc0, 0xa6b7_69e9, 0xa987_235f, 0xd204_7988], false, listed));
        // A minigame's own control still takes the mouse beside the look (pool cue).
        assert!(mouse_axes_live_with(&[0xeafa_d9ba, 0xa987_235f], false, listed));
        assert!(mouse_axes_live_with(&[0xa987_235f], true, listed));
        assert!(!mouse_axes_live_with(&[0xa987_235f, 0xd204_7988], false, listed));
    }

    #[test]
    fn literal_keys_follow_a_scenes_temporary_layout_from_the_usual_one() {
        // The player's layout (log of 13 Dec): sprint (A) on LS, jump (X) on A,
        // crouch (LS) on B, reload (B) on X; a walk-and-talk scene goes stock.
        let usual = PadLayout::with_routes(&[(6, 10), (7, 6), (10, 5), (5, 7)]);
        let scene = PadLayout::default();
        let keys = PadLayout::relative(scene, usual);
        // Shift (LS, sprint) now presses A, Space (A, jump) X, C (B, crouch) LS, R (X, reload) B.
        assert_eq!([keys.source(10), keys.source(6), keys.source(5), keys.source(7)], [6, 7, 10, 5]);
        // Untouched buttons and the usual layout itself stay literal.
        assert_eq!(keys.source(0), 0);
        assert_eq!(PadLayout::relative(usual, usual), PadLayout::default());
        // A first scene before any usual layout was read: follow the scene.
        let other = PadLayout::with_routes(&[(6, 7), (7, 6)]);
        assert_eq!(PadLayout::relative(other, PadLayout::default()), other);
    }

    #[test]
    fn the_drill_is_the_scripted_pair_with_its_own_left_stick() {
        #[repr(align(8))]
        struct Aligned<T>(T);
        let scan = |stick_hash: u32| {
            let mut controls = [[0u8; CONTROL_SIZE]; 3];
            let mut mappings = Aligned([[0u8; 0x60]; 3]);
            let mut entries = [0u64; 3];
            let mut group = Aligned([0xffu8; 0x790]);
            let sources = [(LEFT_TRIGGER, HASH_SCRIPT_LT), (RIGHT_TRIGGER, HASH_SCRIPT_RT), (LEFT_X, stick_hash)];
            for (i, (key, hash)) in sources.into_iter().enumerate() {
                controls[i][CONTROL_FLAGS_OFFSET as usize] = CONTROL_ENABLED_BIT;
                controls[i][0x128..0x12c].copy_from_slice(&hash.to_le_bytes());
                mappings.0[i][0x18..0x1a].copy_from_slice(&(i as u16).to_le_bytes());
                mappings.0[i][0x41] = 1;
                entries[i] = mappings.0[i].as_ptr() as u64;
                group.0[i] = 1;
                let rec = 0x10 + i * 0x78;
                group.0[rec..rec + 4].copy_from_slice(&key.to_le_bytes());
                group.0[rec + 0x0c..rec + 0x10].copy_from_slice(&1u32.to_le_bytes());
                let list = std::ptr::addr_of!(entries[i]) as u64;
                group.0[rec + 0x10..rec + 0x18].copy_from_slice(&list.to_le_bytes());
            }
            // SAFETY: the group, lists, mappings and controls above stay live during the scan.
            unsafe { scan_minigame_active_in_map(1, group.0.as_ptr() as u64, 3, controls.as_ptr() as u64, &[], &[]) }
        };
        let drill = scan(DEFAULT_DRILL_SIGNATURE[1]);
        assert!(drill.trigger_pair && drill.drill);
        let gym = scan(0x1234_5678);
        assert!(gym.trigger_pair && !gym.drill);
    }

    #[test]
    fn radio_context_only_suppresses_stick_in_a_vehicle() {
        use crate::vehicle::Seat;
        use StickContext::*;
        assert_eq!(StickContext::resolve(Radio as u8, || Seat::None), Minigame);
        for seat in [Seat::Driver, Seat::BoatDriver, Seat::AircraftPilot, Seat::Passenger] {
            assert_eq!(StickContext::resolve(Radio as u8, || seat), Radio);
        }
        assert_eq!(StickContext::resolve(Minigame as u8, || unreachable!()), Minigame);
        assert_eq!(StickContext::resolve(Idle as u8, || unreachable!()), Idle);
    }
}

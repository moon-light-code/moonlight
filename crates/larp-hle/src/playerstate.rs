//! The local player's state (weapon chosen / in hand, drive-by, aiming,
//! swimming, falling...), build 1.0.2.1 only (the image's BLAKE3 hash and
//! the bytes of the 22 functions of the title whose fields it reads are
//! checked at install). Read at each mapper update when the key table has a
//! route by state (`crate::keymap::state_routes_wanted`: `state:armed` /
//! `!state:armed` in column 15 (route)) or `LARP_PLAYER_STATE_PROBE=1`,
//! which is only the change log.
//!
//! Why: on the pad, "interact" (`INPUT_INTERACT_LOCKON_VEH`, d-pad up) and
//! "aim from the vehicle" (`INPUT_VEH_AIM`..., LB) are two buttons; on the
//! mouse both want the right button. The title's input contexts do not tell
//! armed from unarmed, its weapon component does
//!.
//!
//! What it reads (every read through `crate::memcheck`, never a raw one; a
//! refused read leaves the field empty), from `LOCAL_PLAYER` and the peds'
//! component table that `crate::vehicle` reads too:
//! - component 0x19 (the weapon equipped per attach point; `IS_PED_ARMED`
//!   `0x4aa7ff0`, `GET_CURRENT_PED_WEAPON` `0x213ccd0`): `[c19+0x88]` the
//!   item chosen for the main hand ("A": hash `[A+0x28]`, object handle
//!   `[A+0x18]`, the weapon's info `[[[A+0x20]+0x28]+0x10]` whose
//!   `[+0x351] & 0x80` means "not a weapon"), `[c19+0x90]` the second item
//!   ("B", `0x213c790`);
//! - component 0x4b `+0x1410`: what each hand holds (slots 0 and 1, the
//!   HUD's tracker `0xc170c0`);
//! - component 0x46: the drive-by task (type 0xBF, `IS_PED_DOING_DRIVEBY`
//!   `0x4be7e70`); component 0x33: free aiming (`0x4515a10`);
//! - component 0x25 `+0xe40..`: falling, climbing, evasive dive, shooting;
//!   0x32 swimming; the per-type registry's slot `+0x7b` under water; 0x38
//!   ragdoll.
//!
//! [`classify`] (pure) turns the raw numbers into bits; the mapper's tick
//! (`crate::nativekbm`'s `tick_hook`) reads them once per update and logs
//! a line at each change (state or weapon hashes), at most
//! [`MAX_LINES_PER_SECOND`] a second (the next line counts what it skipped).
//!
//! The routes by state (proven in a test run: `armed` on at the weapon
//! wheel's choice in the car, off when it is put away): [`bits`] gives
//! `crate::keymap::route_param` the state at the press. The rule:
//! armed, the right button ALWAYS aims (the state route wins over the
//! prompt routes); unarmed, it interacts.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex};

/// The first 16 hex digits of build 1.0.2.1's BLAKE3 hash.
const BUILD_1_0_2_1: &str = "b99f876b74d4a77f";
const PREFERRED: usize = 0x1_4000_0000;

/// `LARP_PLAYER_STATE_PROBE=1`: the change log.
static ON: LazyLock<bool> =
    LazyLock::new(|| larp_core::switch::on("LARP_PLAYER_STATE_PROBE"));
/// The image, once checked (0: the state is not read).
static BASE: AtomicUsize = AtomicUsize::new(0);

/// `joaat("weapon_unarmed")`: the weapon of a ped with nothing chosen.
pub const WEAPON_UNARMED: u32 = 0xA271_9263;

// The bits of [`classify`] (`crate::input_state`, where `crate::keymap`
// reads them too).
use crate::input_state::{
    AIMING, ARMED, CLIMBING, DIVING, DRIVEBY, FALLING, HELD, IN_HAND, PLAY, RAGDOLL, SHOOTING, SWIMMING, UNDERWATER, bits_text,
};

/// At most this many change lines a second.
pub const MAX_LINES_PER_SECOND: u32 = 10;

// The title's globals (RVAs, build 1.0.2.1; the same as `crate::vehicle`).
const UI_FRONTEND_ACTIVE: usize = 0x0984_8c01;
const USER_PAUSE: usize = 0x0abb_e2e0;
const MENU_PAUSE: usize = 0x0abb_e2e1;
const SYS_PAUSE: usize = 0x0744_6278;
const LOCAL_PLAYER: usize = 0x0ab5_6e38;
const PED_COMP_STRIDE: usize = 0x0abb_eecc;
const PED_COMP_MAP: usize = 0x0abb_eed8;
const PED_COMP_POOLS: usize = 0x0abb_eee8;
const GLOBAL_COMP_REGISTRY: usize = 0x0abb_f3b0;
const GLOBAL_COMP_REG_STRIDE: usize = 0x238;

const INVALID_HANDLE_IDX: u32 = 0x0001_ffff;
const ENTITY_TYPE_PED: u8 = 3;

// The ped's components read here (the ids of the title's getters).
const COMP_WEAPON: usize = 0x19;
const COMP_MOVE: usize = 0x25;
const COMP_SWIM: usize = 0x32;
const COMP_PLAYER: usize = 0x33;
const COMP_RAGDOLL: usize = 0x38;
const COMP_TASKS: usize = 0x46;
const COMP_HANDS: usize = 0x4b;
/// The registry's byte of the "in water" component's slot (`0x4dd1230`).
const REG_WATER_SLOT_OFF: u64 = 0x7b;
/// The drive-by task's type (`0x4be7e70`).
const TASK_DRIVEBY: u16 = 0xbf;
/// The task list of component 0x46: `u32` entries at `+0x350` (the type
/// the high half), the count at `+0x3b8`: room for 26.
const TASKS_AT: u64 = 0x350;
const TASKS_MAX: usize = 26;

/// The title's code the reads rely on: (what, RVA, bytes in hex). Every one
/// must match before the probe is placed.
const CHECKS: [(&str, usize, &str); 22] = [
    (
        "50e1520 (component 0x19 getter)",
        0x050e_1520,
        "89c82500003e003d00000600753a81e1ffff01000faf0d91d9ad05488b0596d9ad0583c1190fb70448483dffff00007417488b0d90d9ad05480faf819801000048038190010000c331c0c3",
    ),
    (
        "213c790 (B = [c19+0x90], hash [B+0x28])",
        0x0213_c790,
        "564883ec2031f64885c9741c8b899c000000e8794dfa024885c0740c488b80900000004885c0750889f04883c4205ec38b7028ebf3",
    ),
    (
        "4aa7ff0 (IS_PED_ARMED: A = [c19+0x88], info [+0x351] & 0x80)",
        0x04aa_7ff0,
        "41565657534883ec284885c90f84920100008b899c00000089d6e8119563004885c00f847c010000488b88880000004885c90f846c010000488b41204885c00f845f0100004c8b70284d85f60f8452010000498b5e10f6835103000080",
    ),
    (
        "4f3a1d0 (component 0x4b getter)",
        0x04f3_a1d0,
        "89c82500003e003d00000600753a81e1ffff01000faf0de14cc805488b05e64cc80583c14b0fb70448483dffff00007417488b0de04cc805480faf81b8040000480381b0040000c331c0c3",
    ),
    (
        "5097680 (attach slot: byte map +0x88, array +0x78)",
        0x0509_7680,
        "83fa11771b89d00fb6840188000000483dff0000007409488b4978488b04c1c331c0c3",
    ),
    (
        "c173e0 (hash at +0x20)",
        0x00c1_73e0,
        "4883ec28e8170000004889c131c04885c975054883c428c38b4120ebf6",
    ),
    (
        "c17400 (+0x28)",
        0x00c1_7400,
        "4883ec28e8170000004885c0750731c04883c428c3488b4028ebf5",
    ),
    (
        "c17420 (+0x20, else +0x70)",
        0x00c1_7420,
        "4883ec28e8570248044885c0750731c04883c428c34889c1488b40204885c075ef488b4170ebe9",
    ),
    (
        "4be7e70 (IS_PED_DOING_DRIVEBY: task 0xbf)",
        0x04be_7e70,
        "4883ec284885c9741a8b899c000000e86c921b004885c0740a4883b8c003000000780931c989c84883c428c3486390b80300004885d27eeb48ffca4531c0420fb78c8052030000c1e11081f90000bf000f94c174d04d8d48014c39c24d89c875ddebc2",
    ),
    (
        "4da10f0 (component 0x46 getter)",
        0x04da_10f0,
        "89c82500003e003d00000600753a81e1ffff01000faf0dc1dde105488b05c6dde10583c1460fb70448483dffff00007417488b0dc0dde105480faf816804000048038160040000c331c0c3",
    ),
    (
        "4515a10 (IS_PLAYER_FREE_AIMING: [c33+0x10b0] +0x15fa)",
        0x0451_5a10,
        "4883ec28e817a9f9fb4885c074248b889c000000e8170b89004885c07414488b80b01000004885c074088a80fa150000eb0231c024014883c428c3",
    ),
    (
        "4da6540 (component 0x33 getter)",
        0x04da_6540,
        "89c82500003e003d00000600753a81e1ffff01000faf0d7189e105488b057689e10583c1330fb70448483dffff00007417488b0d7089e105480faf813803000048038130030000c331c0c3",
    ),
    (
        "2144e40 (IS_PED_FALLING: +0xe5b & 0x40)",
        0x0214_4e40,
        "4883ec284885c974208b899c000000e80ccae5024885c074108a805b0e00002440c0e8064883c428c331c0ebf7",
    ),
    (
        "2144f00 (IS_PED_DIVING: +0xe59 & 0x80)",
        0x0214_4f00,
        "4883ec284885c974198b899c000000e84cc9e5024885c07409f680590e000080750731c04883c428c3b001ebf7",
    ),
    (
        "3e2250 (climbing: +0xe45 & 4)",
        0x003e_2250,
        "4883ec28e807f6bb044885c074108a80450e00002404c0e8024883c428c331c0ebf7",
    ),
    (
        "4fa1860 (component 0x25 getter)",
        0x04fa_1860,
        "89c82500003e003d00000600753a81e1ffff01000faf0d51d6c105488b0556d6c10583c1250fb70448483dffff00007417488b0d50d6c105480faf815802000048038150020000c331c0c3",
    ),
    (
        "dcf180 (swimming: [c32+0x234] & 0x40)",
        0x00dc_f180,
        "4883ec28e8874b09044885c074108a80340200002440c0e8064883c428c331c0ebf7",
    ),
    (
        "2144910 (under water: +0x44 == 1.0)",
        0x0214_4910,
        "4883ec284885c9742a8b899c000000e80cc9c8024885c0741ac5fa1005a725e803c5fac2404400c5f97ec083e0014883c428c331c0ebf7",
    ),
    (
        "4dd1230 (per-type registry, slot +0x7b)",
        0x04dd_1230,
        "b811050000488d1574e1de05c4e278f7c14c69c038020000418b44101485c074414c01c2440fb6427b4181f8ff000000743081e1ffff01004c8b4a200fafc14401c0410fb70441483dffff00007413488b4a3041c1e0044a0faf4401084a030401c331c0c3",
    ),
    (
        "2144a90 (IS_PED_RAGDOLL: [c38+0x4ac] & 0xf == 6)",
        0x0214_4a90,
        "4883ec38488b01488b4908488944242848894c24304885c0742d488d4c2428e88c9812034885c0741e8b889c000000e8fcd6fa024885c0740e8b80ac04000083e00f83f806740731c04883c438c3b001ebf7",
    ),
    (
        "50f21c0 (component 0x38 getter)",
        0x050f_21c0,
        "89c82500003e003d00000600753a81e1ffff01000faf0df1ccac05488b05f6ccac0583c1380fb70448483dffff00007417488b0df0ccac05480faf818803000048038180030000c331c0c3",
    ),
    (
        "4e63d10 (component 0x32 getter)",
        0x04e6_3d10,
        "89c82500003e003d00000600753a81e1ffff01000faf0da1b1d505488b05a6b1d50583c1320fb70448483dffff00007417488b0da0b1d505480faf812803000048038120030000c331c0c3",
    ),
];

fn hex_bytes(text: &str) -> Vec<u8> {
    (0..text.len() / 2)
        .filter_map(|i| u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).ok())
        .collect()
}

/// The image's bytes at `rva` are `expected` (read through `memcheck`).
///
/// # Safety
/// `base` is the mapped image (the bytes are inside it).
unsafe fn bytes_match(base: usize, rva: usize, expected: &[u8]) -> bool {
    // SAFETY: the caller's.
    unsafe {
        let mut got = vec![0u8; expected.len()];
        crate::memcheck::read_bytes(base + rva, &mut got) && got == expected
    }
}

/// The probe is on (placed).
pub(crate) fn active() -> bool {
    BASE.load(Ordering::Relaxed) != 0
}

/// Reads the state from now on when the key table routes a key by it or
/// `LARP_PLAYER_STATE_PROBE=1` (the log), the image is build 1.0.2.1
/// (`blake3_hex`) and the code it relies on is that build's.
///
/// # Safety
/// `base` is the mapped title image and no title thread runs yet.
pub unsafe fn install(blake3_hex: &str, base: usize) {
    let routes = crate::keymap::state_routes_wanted();
    if !*ON && !routes {
        return;
    }
    let off = if routes {
        "the routes by state hold as unarmed (the right button interacts in the car)"
    } else {
        "LARP_PLAYER_STATE_PROBE ignored"
    };
    if !blake3_hex.to_ascii_lowercase().starts_with(BUILD_1_0_2_1) {
        tracing::warn!("player state: not build 1.0.2.1: the state is not read ({off})");
        return;
    }
    if let Some(&(what, rva, _)) = CHECKS
        .iter()
        // SAFETY: `base` is the mapped image (the caller's promise); the bytes are inside it.
        .find(|&&(_, rva, code)| !unsafe { bytes_match(base, rva, &hex_bytes(code)) })
    {
        tracing::warn!(
            at = format_args!("{:#x}", PREFERRED + rva),
            function = what,
            "player state: not build 1.0.2.1's code: the state is not read ({off})"
        );
        return;
    }
    // SAFETY: the caller's promise.
    if !unsafe { crate::nativekbm::install_tick(base) } {
        tracing::warn!(
            "player state: no tick in the mapper's update: the state is not read ({off})"
        );
        return;
    }
    BASE.store(base, Ordering::Release);
    tracing::info!(
        checked = CHECKS.len(),
        routes,
        log = *ON,
        "player state: read at each mapper update (routes = the key table routes a key by it; log = LARP_PLAYER_STATE_PROBE=1: a line at each change, at most {MAX_LINES_PER_SECOND} a second)"
    );
}

// ---------------------------------------------------------------------------
// The raw reads.
// ---------------------------------------------------------------------------

/// What the reads gave, plain numbers (0 / `None`: not there or refused).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Raw {
    pub in_play: bool,
    /// The item chosen for the main hand (A), its hash, its weapon object's
    /// handle and its info's byte `+0x351`.
    pub sel_item: u64,
    pub sel_hash: u32,
    pub sel_obj: u32,
    pub sel_info_351: Option<u8>,
    /// The main hand's second item (B) and its hash.
    pub held_item: u64,
    pub held_hash: u32,
    /// What each hand holds (component 0x4b, slots 0 and 1).
    pub hand: [u32; 2],
    pub driveby: bool,
    pub free_aim: Option<u8>,
    /// Component 0x25's bytes `+0xe40..+0xe60`.
    pub move_e40: Option<[u8; 0x20]>,
    pub swim_234: Option<u8>,
    pub water_44: Option<f32>,
    pub ragdoll_4ac: Option<u32>,
}

fn is_weapon(hash: u32) -> bool {
    hash != 0 && hash != WEAPON_UNARMED
}

/// The state's bits from the raw reads (pure).
pub fn classify(r: &Raw) -> u32 {
    if !r.in_play {
        return 0;
    }
    let mut bits = PLAY;
    let set = |bits: &mut u32, bit: u32, on: bool| {
        if on {
            *bits |= bit;
        }
    };
    set(
        &mut bits,
        ARMED,
        r.sel_item != 0 && is_weapon(r.sel_hash) && r.sel_info_351.is_none_or(|b| b & 0x80 == 0),
    );
    set(&mut bits, HELD, r.held_item != 0 && is_weapon(r.held_hash));
    set(
        &mut bits,
        IN_HAND,
        is_weapon(r.hand[0]) || is_weapon(r.hand[1]),
    );
    set(&mut bits, DRIVEBY, r.driveby);
    set(&mut bits, AIMING, r.free_aim.is_some_and(|b| b & 1 != 0));
    set(
        &mut bits,
        SWIMMING,
        r.swim_234.is_some_and(|b| b & 0x40 != 0),
    );
    set(&mut bits, UNDERWATER, r.water_44 == Some(1.0));
    if let Some(m) = r.move_e40 {
        set(&mut bits, FALLING, m[0x1b] & 0x40 != 0);
        set(&mut bits, CLIMBING, m[0x05] & 0x04 != 0);
        set(&mut bits, DIVING, m[0x19] & 0x80 != 0);
        set(&mut bits, SHOOTING, m[0x18] & 0x02 != 0);
    }
    set(
        &mut bits,
        RAGDOLL,
        r.ragdoll_4ac.is_some_and(|v| v & 0xf == 6),
    );
    bits
}

fn ptr_ok(at: u64) -> bool {
    at >= 0x1_0000 && (at >> 47) == 0 && (at & 3) == 0
}

fn ptr_ok_u16(at: u64) -> bool {
    at >= 0x1_0000 && (at >> 47) == 0 && (at & 1) == 0
}

/// Reads refused by `crate::memcheck` (memory not readable).
static REFUSED: AtomicU64 = AtomicU64::new(0);
static REFUSED_NEXT_LOG_MS: AtomicU64 = AtomicU64::new(0);

fn now_ms() -> u64 {
    static START: LazyLock<std::time::Instant> = LazyLock::new(std::time::Instant::now);
    START.elapsed().as_millis() as u64
}

/// `T` at `at` through `crate::memcheck`; refused = `None` and a line at
/// most every 10 s.
///
/// # Safety
/// `at` is title memory: a global of the image, or an address read from the title's own structures (`crate::memcheck::read`'s contract).
unsafe fn rd<T: crate::memcheck::Plain>(at: u64, what: &'static str) -> Option<T> {
    // SAFETY: the caller's.
    unsafe {
        let value = usize::try_from(at)
            .ok()
            .and_then(|at| crate::memcheck::read::<T>(at));
        if value.is_none() {
            let refused = REFUSED.fetch_add(1, Ordering::Relaxed) + 1;
            let now = now_ms();
            let next = REFUSED_NEXT_LOG_MS.load(Ordering::Relaxed);
            if now >= next
                && REFUSED_NEXT_LOG_MS
                    .compare_exchange(next, now + 10_000, Ordering::Relaxed, Ordering::Relaxed)
                    .is_ok()
            {
                tracing::warn!(
                    what,
                    at = format_args!("{at:#x}"),
                    refused_in_run = refused,
                    "player state: a read was refused (memory not readable): that field is empty this update (at most one line every 10 s)"
                );
            }
        }
        value
    }
}

/// A pointer-shaped value at `at`.
///
/// # Safety
/// As [`rd`].
unsafe fn rd_ptr(at: u64, what: &'static str) -> Option<u64> {
    // SAFETY: the caller's.
    unsafe {
        rd::<u64>(at, what).filter(|&p| ptr_ok(p))
    }
}

/// The component of entity `ent_idx` in a component table (`map` of u16
/// slots by `stride`, `pools` of `{base, element size}`).
///
/// # Safety
/// `map` and `pools` are a component table of the title (read from its globals).
unsafe fn ecs_slot_ptr(
    ent_idx: usize,
    stride: usize,
    map: u64,
    pools: u64,
    comp_id: usize,
) -> Option<u64> {
    // SAFETY: the caller's.
    unsafe {
        if ent_idx == INVALID_HANDLE_IDX as usize
            || !(1..=512).contains(&stride)
            || comp_id >= stride
            || !ptr_ok_u16(map)
            || !ptr_ok(pools)
        {
            return None;
        }
        let slot = rd::<u16>(
            map.checked_add(((ent_idx * stride + comp_id) * 2) as u64)?,
            "component slot",
        )?;
        if slot == 0xffff {
            return None;
        }
        let pool_base = rd::<u64>(pools + (comp_id * 16) as u64, "component pool")?;
        let elem_size = rd::<u64>(pools + (comp_id * 16 + 8) as u64, "component size")?;
        if !ptr_ok(pool_base) || !(1..=0x4_0000).contains(&elem_size) {
            return None;
        }
        let comp = pool_base.checked_add(u64::from(slot).checked_mul(elem_size)?)?;
        ptr_ok(comp).then_some(comp)
    }
}

/// The peds' component table: (stride, map, pools).
///
/// # Safety
/// `base` is the 1.0.2.1 image.
unsafe fn ped_table(base: u64) -> Option<(usize, u64, u64)> {
    // SAFETY: the caller's.
    unsafe {
        let stride = rd::<u32>(base + PED_COMP_STRIDE as u64, "ped component stride")? as usize;
        let map = rd::<u64>(base + PED_COMP_MAP as u64, "ped component map")?;
        let pools = rd::<u64>(base + PED_COMP_POOLS as u64, "ped component pools")?;
        Some((stride, map, pools))
    }
}

/// The ped `handle`'s component `comp_id` from its table.
///
/// # Safety
/// `table` is the title's ped component table ([`ped_table`]).
unsafe fn ped_comp(table: (usize, u64, u64), handle: u32, comp_id: usize) -> Option<u64> {
    // SAFETY: the caller's.
    unsafe {
        if (handle & 0x003e_0000) != 0x0006_0000 {
            return None;
        }
        ecs_slot_ptr(
            (handle & INVALID_HANDLE_IDX) as usize,
            table.0,
            table.1,
            table.2,
            comp_id,
        )
    }
}

/// The "in water" component of entity `handle` (the per-type registry).
///
/// # Safety
/// `base` is the 1.0.2.1 image.
unsafe fn water_comp(base: u64, handle: u32) -> Option<u64> {
    // SAFETY: the caller's.
    unsafe {
        let type_idx = ((handle >> 17) & 0x1f) as u64;
        let reg = base + GLOBAL_COMP_REGISTRY as u64 + type_idx * GLOBAL_COMP_REG_STRIDE as u64;
        let stride = rd::<u32>(reg + 0x14, "registry stride")? as usize;
        let slot = rd::<u8>(reg + REG_WATER_SLOT_OFF, "registry water slot")?;
        if slot == 0xff {
            return None;
        }
        let map = rd::<u64>(reg + 0x20, "registry map")?;
        let pools = rd::<u64>(reg + 0x30, "registry pools")?;
        ecs_slot_ptr(
            (handle & INVALID_HANDLE_IDX) as usize,
            stride,
            map,
            pools,
            slot as usize,
        )
    }
}

/// Item `item`'s (A or B) hash at `+0x28`.
///
/// # Safety
/// `item` is a weapon item the title's structures point at.
unsafe fn item_hash(item: u64) -> u32 {
    // SAFETY: the caller's.
    unsafe {
        if ptr_ok(item) {
            rd::<u32>(item + 0x28, "weapon item hash").unwrap_or(0)
        } else {
            0
        }
    }
}

/// The hash a hand holds: attach slot `slot` of `S = c4b + 0x1410`
/// (`0xc173e0` → `0xc17400` → `0xc17420` → `0x5097680`); 0 when empty.
///
/// # Safety
/// `attach` is the title's attach component of the local player.
unsafe fn hand_hash(attach: u64, slot: u64) -> u32 {
    // SAFETY: the caller's.
    unsafe {
        let walk = || -> Option<u32> {
            let idx = rd::<u8>(attach + 0x88 + slot, "attach slot index")?;
            if idx == 0xff {
                return None;
            }
            let array = rd_ptr(attach + 0x78, "attach slot array")?;
            let entry = rd_ptr(array + u64::from(idx) * 8, "attach slot entry")?;
            let obj = rd_ptr(entry + 0x20, "attach slot object")
                .or_else(|| rd_ptr(entry + 0x70, "attach slot object (alt)"))?;
            let data = rd_ptr(obj + 0x28, "attach slot weapon data")?;
            rd::<u32>(data + 0x20, "attach slot hash")
        };
        walk().unwrap_or(0)
    }
}

/// The drive-by task in component 0x46's list (`0x4be7e70`).
///
/// # Safety
/// `c46` is the local player's task component.
unsafe fn has_driveby(c46: u64) -> bool {
    // SAFETY: the caller's.
    unsafe {
        let check = || -> Option<bool> {
            let summary = rd::<i64>(c46 + 0x3c0, "task summary")?;
            let n = rd::<i32>(c46 + 0x3b8, "task count")?;
            if summary >= 0 || n < 1 {
                return Some(false);
            }
            let list = rd::<[u32; TASKS_MAX]>(c46 + TASKS_AT, "task list")?;
            Some(
                list.iter()
                    .take((n as usize).min(TASKS_MAX))
                    .any(|&t| (t >> 16) as u16 == TASK_DRIVEBY),
            )
        };
        check().unwrap_or(false)
    }
}

/// The title is in play: no front end, pause or map, and a local player.
///
/// # Safety
/// `base` is the 1.0.2.1 image.
unsafe fn in_play(base: u64) -> bool {
    // SAFETY: the caller's.
    unsafe {
        if crate::kbm_bridge::mouse_on_vodka_ui() {
            return false;
        }
        let zero = |rva: usize, what: &'static str| rd::<u8>(base + rva as u64, what) == Some(0);
        zero(UI_FRONTEND_ACTIVE, "front end flag")
            && zero(USER_PAUSE, "user pause flag")
            && zero(MENU_PAUSE, "menu pause flag")
            && zero(SYS_PAUSE, "system pause flag")
    }
}

/// Every read of the state, `base` the checked 1.0.2.1 image.
///
/// # Safety
/// `base` is the 1.0.2.1 image.
unsafe fn read_raw(base: usize) -> Raw {
    // SAFETY: the caller's.
    unsafe {
        let base = base as u64;
        let mut r = Raw::default();
        if !in_play(base) {
            return r;
        }
        let Some(player) = rd_ptr(base + LOCAL_PLAYER as u64, "local player") else {
            return r;
        };
        if rd::<u8>(player + 0x30, "player type") != Some(ENTITY_TYPE_PED) {
            return r;
        }
        let Some(handle) = rd::<u32>(player + 0x9c, "player handle") else {
            return r;
        };
        r.in_play = true;
        let Some(table) = ped_table(base) else {
            return r;
        };
        let comp = |id: usize| ped_comp(table, handle, id);
        if let Some(c19) = comp(COMP_WEAPON) {
            if let Some(a) = rd_ptr(c19 + 0x88, "weapon chosen (A)") {
                r.sel_item = a;
                r.sel_hash = item_hash(a);
                r.sel_obj = rd::<u32>(a + 0x18, "weapon object handle").unwrap_or(INVALID_HANDLE_IDX);
                r.sel_info_351 = rd_ptr(a + 0x20, "weapon item object")
                    .and_then(|x| rd_ptr(x + 0x28, "weapon data"))
                    .and_then(|w| rd_ptr(w + 0x10, "weapon info"))
                    .and_then(|info| rd::<u8>(info + 0x351, "weapon info flags"));
            }
            if let Some(b) = rd_ptr(c19 + 0x90, "weapon item (B)") {
                r.held_item = b;
                r.held_hash = item_hash(b);
            }
        }
        if let Some(c4b) = comp(COMP_HANDS) {
            let attach = c4b + 0x1410;
            r.hand = [hand_hash(attach, 0), hand_hash(attach, 1)];
        }
        r.driveby = comp(COMP_TASKS).is_some_and(|c| has_driveby(c));
        r.free_aim = comp(COMP_PLAYER)
            .and_then(|c33| rd_ptr(c33 + 0x10b0, "player aim state"))
            .and_then(|pi| rd::<u8>(pi + 0x15fa, "free aiming"));
        r.move_e40 = comp(COMP_MOVE).and_then(|c25| rd::<[u8; 0x20]>(c25 + 0xe40, "movement flags"));
        r.swim_234 = comp(COMP_SWIM).and_then(|c32| rd::<u8>(c32 + 0x234, "swimming flags"));
        r.water_44 = water_comp(base, handle).and_then(|c| rd::<f32>(c + 0x44, "under water"));
        r.ragdoll_4ac = comp(COMP_RAGDOLL).and_then(|c38| rd::<u32>(c38 + 0x4ac, "ragdoll state"));
        r
    }
}

// ---------------------------------------------------------------------------
// The tick and the log.
// ---------------------------------------------------------------------------

/// What a change line is about: the bits and the weapon hashes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Snapshot {
    bits: u32,
    sel: u32,
    held: u32,
    hand: [u32; 2],
}

impl Snapshot {
    fn of(r: &Raw) -> Snapshot {
        Snapshot {
            bits: classify(r),
            sel: r.sel_hash,
            held: r.held_hash,
            hand: r.hand,
        }
    }
}

/// The change log's limit: lines in the current second.
#[derive(Default)]
struct Limiter {
    window: u64,
    lines: u32,
}

impl Limiter {
    /// A line may go now (`now_ms`); counts it.
    fn allow(&mut self, now_ms: u64) -> bool {
        let window = now_ms / 1000;
        if window != self.window {
            self.window = window;
            self.lines = 0;
        }
        if self.lines >= MAX_LINES_PER_SECOND {
            return false;
        }
        self.lines += 1;
        true
    }
}

/// The last state seen and logged, and the changes seen since the last line.
#[derive(Default)]
struct Tracker {
    seen: Option<Snapshot>,
    logged: Option<Snapshot>,
    changes: u64,
    limiter: Limiter,
}

impl Tracker {
    /// The state read now: `Some(changes not logged)` when a line goes now.
    /// A state held back by the limit goes at the first update the limit
    /// allows, if it is still not the one logged last.
    fn step(&mut self, now: Snapshot, now_ms: u64) -> Option<u64> {
        if self.seen != Some(now) {
            self.seen = Some(now);
            self.changes += 1;
        }
        if self.logged == Some(now) || !self.limiter.allow(now_ms) {
            return None;
        }
        self.logged = Some(now);
        Some(std::mem::take(&mut self.changes).saturating_sub(1))
    }
}

static TRACKER: LazyLock<Mutex<Tracker>> = LazyLock::new(|| Mutex::new(Tracker::default()));

fn hash_text(hash: u32) -> String {
    match hash {
        0 => "-".to_owned(),
        WEAPON_UNARMED => "UNARMED".to_owned(),
        h => format!("{h:#010x}"),
    }
}

/// Once per mapper update (`crate::nativekbm`'s tick): reads the state,
/// keeps its bits, logs a change.
pub(crate) fn tick() {
    let base = BASE.load(Ordering::Acquire);
    if base == 0 {
        return;
    }
    let raw = unsafe { read_raw(base) };
    let now = Snapshot::of(&raw);
    crate::input_state::set_player_bits(now.bits);
    if !*ON {
        return;
    }
    let Some(skipped) = TRACKER
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .step(now, now_ms())
    else {
        return;
    };
    tracing::info!(
        state = %bits_text(now.bits),
        sel = %hash_text(now.sel),
        held = %hash_text(now.held),
        hand0 = %hash_text(now.hand[0]),
        hand1 = %hash_text(now.hand[1]),
        sel_obj = format_args!("{:#x}", raw.sel_obj),
        sel_info_351 = %raw.sel_info_351.map_or_else(|| "-".to_owned(), |b| format!("{b:#04x}")),
        free_aim = %raw.free_aim.map_or_else(|| "-".to_owned(), |b| format!("{b:#04x}")),
        skipped_changes = skipped,
        refused_reads = REFUSED.load(Ordering::Relaxed),
        frame = larp_gpu::frame::current(),
        "player state: changed (sel = weapon chosen [c19+0x88], held = [c19+0x90], hand0/1 = what each hand holds [c4b+0x1410])"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    const PISTOL: u32 = 0x1B06_D571;

    fn armed_raw() -> Raw {
        Raw {
            in_play: true,
            sel_item: 0x1_0000_1000,
            sel_hash: PISTOL,
            sel_info_351: Some(0),
            ..Raw::default()
        }
    }

    /// The probe's check list decodes to the bytes it names (an odd hex
    /// digit or a typo would make a shorter check that passes on anything).
    #[test]
    fn checks_are_whole_bytes() {
        for (what, _, code) in CHECKS.iter() {
            assert_eq!(code.len() % 2, 0, "{what}");
            assert_eq!(hex_bytes(code).len() * 2, code.len(), "{what}");
            // The shortest checks are whole functions: `0xc17400` (0x1b
            // bytes) and `0xc173e0` (0x1d), each up to its last `jmp` back.
            assert!(code.len() >= 0x1b * 2, "{what}");
        }
    }

    /// Out of play nothing is set, whatever was read.
    #[test]
    fn out_of_play_is_nothing() {
        let mut r = armed_raw();
        r.in_play = false;
        r.driveby = true;
        assert_eq!(classify(&r), 0);
        assert_eq!(classify(&Raw::default()), 0);
    }

    /// Armed: a chosen item with a weapon's hash; unarmed by no item, by the
    /// unarmed hash, by a zero hash and by the info's "not a weapon" bit.
    #[test]
    fn armed_and_the_three_unarmed_forms() {
        let r = armed_raw();
        assert_eq!(classify(&r), PLAY | ARMED);
        assert_eq!(classify(&Raw { sel_item: 0, ..r }), PLAY);
        assert_eq!(
            classify(&Raw {
                sel_hash: WEAPON_UNARMED,
                ..r
            }),
            PLAY
        );
        assert_eq!(classify(&Raw { sel_hash: 0, ..r }), PLAY);
        assert_eq!(
            classify(&Raw {
                sel_info_351: Some(0x80),
                ..r
            }),
            PLAY
        );
        // The info not readable: the hash decides.
        assert_eq!(
            classify(&Raw {
                sel_info_351: None,
                ..r
            }),
            PLAY | ARMED
        );
        assert_eq!(
            classify(&Raw {
                sel_info_351: Some(0x7f),
                ..r
            }),
            PLAY | ARMED
        );
    }

    /// B and the hands: each its own bit; an unarmed hash is no weapon.
    #[test]
    fn held_and_hands() {
        let base = Raw {
            in_play: true,
            ..Raw::default()
        };
        assert_eq!(
            classify(&Raw {
                held_item: 0x1_0000_2000,
                held_hash: PISTOL,
                ..base
            }),
            PLAY | HELD
        );
        assert_eq!(
            classify(&Raw {
                held_item: 0x1_0000_2000,
                held_hash: WEAPON_UNARMED,
                ..base
            }),
            PLAY
        );
        assert_eq!(
            classify(&Raw {
                held_item: 0,
                held_hash: PISTOL,
                ..base
            }),
            PLAY
        );
        assert_eq!(
            classify(&Raw {
                hand: [0, PISTOL],
                ..base
            }),
            PLAY | IN_HAND
        );
        assert_eq!(
            classify(&Raw {
                hand: [WEAPON_UNARMED, 0],
                ..base
            }),
            PLAY
        );
    }

    /// The movement bytes, water, aim and ragdoll.
    #[test]
    fn movement_and_body() {
        let base = Raw {
            in_play: true,
            ..Raw::default()
        };
        let mut m = [0u8; 0x20];
        m[0x1b] = 0x40;
        m[0x05] = 0x04;
        m[0x19] = 0x80;
        m[0x18] = 0x02;
        assert_eq!(
            classify(&Raw {
                move_e40: Some(m),
                ..base
            }),
            PLAY | FALLING | CLIMBING | DIVING | SHOOTING
        );
        // Other bits of the same bytes are not these states.
        let mut other = [0u8; 0x20];
        other[0x1b] = !0x40;
        other[0x05] = !0x04;
        other[0x19] = 0x7f;
        other[0x18] = !0x02;
        assert_eq!(
            classify(&Raw {
                move_e40: Some(other),
                ..base
            }),
            PLAY
        );
        assert_eq!(
            classify(&Raw {
                swim_234: Some(0x40),
                ..base
            }),
            PLAY | SWIMMING
        );
        assert_eq!(
            classify(&Raw {
                swim_234: Some(0xbf),
                ..base
            }),
            PLAY
        );
        assert_eq!(
            classify(&Raw {
                water_44: Some(1.0),
                ..base
            }),
            PLAY | UNDERWATER
        );
        assert_eq!(
            classify(&Raw {
                water_44: Some(0.5),
                ..base
            }),
            PLAY
        );
        assert_eq!(
            classify(&Raw {
                free_aim: Some(1),
                ..base
            }),
            PLAY | AIMING
        );
        assert_eq!(
            classify(&Raw {
                free_aim: Some(2),
                ..base
            }),
            PLAY
        );
        assert_eq!(
            classify(&Raw {
                ragdoll_4ac: Some(0x36),
                ..base
            }),
            PLAY | RAGDOLL
        );
        assert_eq!(
            classify(&Raw {
                ragdoll_4ac: Some(0x5),
                ..base
            }),
            PLAY
        );
        assert_eq!(
            classify(&Raw {
                driveby: true,
                ..base
            }),
            PLAY | DRIVEBY
        );
    }

    #[test]
    fn bits_text_names_them() {
        assert_eq!(bits_text(0), "-");
        assert_eq!(bits_text(PLAY | ARMED | DRIVEBY), "play|armed|driveby");
    }

    /// A line per change, none for the same state, at most
    /// `MAX_LINES_PER_SECOND` a second; what the limit held back goes in the
    /// next second with the count of the changes it skipped.
    #[test]
    fn a_line_per_change_within_the_limit() {
        let snap = |bits| Snapshot {
            bits,
            ..Snapshot::default()
        };
        let mut t = Tracker::default();
        assert_eq!(t.step(snap(PLAY), 1_000), Some(0));
        assert_eq!(t.step(snap(PLAY), 1_010), None);
        let lines = (0..30u32)
            .filter(|i| {
                t.step(snap(PLAY | (i % 2 + 1) << 1), 1_020 + u64::from(*i))
                    .is_some()
            })
            .count();
        assert_eq!(lines, MAX_LINES_PER_SECOND as usize - 1);
        // The held-back state goes at the next second, with what it skipped.
        let skipped = t.step(snap(PLAY | ARMED | HELD), 2_000);
        assert!(skipped.is_some_and(|n| n > 0));
        assert_eq!(t.step(snap(PLAY | ARMED | HELD), 2_001), None);
    }

    /// At most `MAX_LINES_PER_SECOND` lines a second, a new second starts
    /// afresh.
    #[test]
    fn the_limit_is_ten_a_second() {
        let mut l = Limiter::default();
        let allowed = (0..50).filter(|i| l.allow(5_000 + i)).count();
        assert_eq!(allowed, MAX_LINES_PER_SECOND as usize);
        assert!(l.allow(6_000));
    }

    /// A fake title object: 16-byte aligned, as the title's.
    #[repr(C, align(16))]
    struct Block([u8; 0x400]);

    fn block() -> Box<Block> {
        Box::new(Block([0; 0x400]))
    }

    fn at(b: &Block) -> u64 {
        b as *const Block as u64
    }

    fn put<const N: usize>(b: &mut Block, off: usize, v: [u8; N]) {
        b.0[off..off + N].copy_from_slice(&v);
    }

    /// A reserved, never committed page: pointer-shaped and not readable.
    fn reserved_page() -> u64 {
        use windows_sys::Win32::System::Memory::{MEM_RESERVE, PAGE_READWRITE, VirtualAlloc};
        // SAFETY: a fresh reservation of ours, never committed nor freed.
        let p =
            unsafe { VirtualAlloc(std::ptr::null(), 0x1_0000, MEM_RESERVE, PAGE_READWRITE) } as u64;
        assert_ne!(p, 0);
        p
    }

    /// A hand's walk on readable fakes (the slot map, the array, the entry's
    /// object at `+0x20` or `+0x70`, the weapon data's hash) and refused on
    /// memory that is not readable.
    #[test]
    fn the_hand_walk_reads_through_memcheck() {
        // SAFETY: the test's own boxes and pages, not written during the reads.
        unsafe {
            let mut data = block();
            put(&mut data, 0x20, PISTOL.to_le_bytes());
            let mut obj = block();
            put(&mut obj, 0x28, at(&data).to_le_bytes());
            let mut entry = block();
            put(&mut entry, 0x20, at(&obj).to_le_bytes());
            let mut array = block();
            put(&mut array, 2 * 8, at(&entry).to_le_bytes());
            let mut attach = block();
            put(&mut attach, 0x78, at(&array).to_le_bytes());
            attach.0[0x88] = 2;
            attach.0[0x89] = 0xff;
            assert_eq!(hand_hash(at(&attach), 0), PISTOL);
            assert_eq!(hand_hash(at(&attach), 1), 0);
            // The object at +0x70 when +0x20 is empty.
            put(&mut entry, 0x20, 0u64.to_le_bytes());
            put(&mut entry, 0x70, at(&obj).to_le_bytes());
            assert_eq!(hand_hash(at(&attach), 0), PISTOL);
            // Not readable: empty, never a raw read.
            let page = reserved_page();
            put(&mut entry, 0x70, (page + 0x100).to_le_bytes());
            assert_eq!(hand_hash(at(&attach), 0), 0);
            assert_eq!(hand_hash(page, 0), 0);
            assert_eq!(item_hash(page + 0x40), 0);
            assert_eq!(item_hash(0), 0);
        }
    }

    /// The drive-by task: the summary's sign bit, the count, a type 0xbf in
    /// the high half of an entry within the count.
    #[test]
    fn the_driveby_list() {
        // SAFETY: the test's own boxes and pages, not written during the reads.
        unsafe {
            let mut c46 = block();
            put(&mut c46, 0x3c0, i64::MIN.to_le_bytes());
            put(&mut c46, 0x3b8, 3i32.to_le_bytes());
            put(&mut c46, 0x350 + 4, 0x0002_0000u32.to_le_bytes());
            put(&mut c46, 0x350 + 8, 0x00bf_0000u32.to_le_bytes());
            assert!(has_driveby(at(&c46)));
            // Past the count: not seen.
            put(&mut c46, 0x3b8, 2i32.to_le_bytes());
            assert!(!has_driveby(at(&c46)));
            // The summary says none.
            put(&mut c46, 0x3b8, 3i32.to_le_bytes());
            put(&mut c46, 0x3c0, 4i64.to_le_bytes());
            assert!(!has_driveby(at(&c46)));
            assert!(!has_driveby(reserved_page()));
        }
    }

    /// The component table walk and the per-type registry refuse what is
    /// not readable.
    #[test]
    fn the_tables_are_checked() {
        // SAFETY: the test's own boxes and pages, not written during the reads.
        unsafe {
            let page = reserved_page();
            assert_eq!(ecs_slot_ptr(1, 2, page, page + 0x100, 1), None);
            assert_eq!(ped_comp((0x50, page, page), 0x0006_0001, 0x19), None);
            // Not a ped's handle.
            assert_eq!(
                ped_comp((0x50, 0x1_0000, 0x1_0000), 0x0004_0001, 0x19),
                None
            );
            assert_eq!(rd::<u64>(page, "test"), None);
        }
    }
}

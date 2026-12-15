//! Title hooks and main-thread dispatcher for the F10 Cheats tab
//! (`larp_game::hooks::Cheats`, `larp_hle::cheats`).
//!
//! Hot detours (`can_take_damage`, `apply_stat_bar_delta`, `is_infinite_stamina`,
//! `set_wanted_level`, `mark_cheat_used`) perform only lock-free atomic checks
//! against cached entity/bar pointers refreshed once per frame on the title's
//! main update thread (`tick`). Queued actions (built-in cheats, wanted clear,
//! vehicle repair, bar refills, clock freeze) execute exclusively inside `tick`
//! after the frame's job graph has completed.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use larp_game::hooks::Cheats;
use larp_hle::cheats::{PendingOp, Toggle};

struct At {
    c: Cheats,
    base: usize,
}

static AT: OnceLock<At> = OnceLock::new();

// Original trampolines populated by `larp_loader::detour`.
static ORIG_CAN_TAKE_DAMAGE: AtomicUsize = AtomicUsize::new(0);
static ORIG_APPLY_STAT_BAR_DELTA: AtomicUsize = AtomicUsize::new(0);
static ORIG_IS_INFINITE_STAMINA: AtomicUsize = AtomicUsize::new(0);
static ORIG_SET_WANTED_LEVEL: AtomicUsize = AtomicUsize::new(0);
static ORIG_MARK_CHEAT_USED: AtomicUsize = AtomicUsize::new(0);

// Cached local player entity & stat bar pointers refreshed each in-game tick.
static PLAYER_PED: AtomicUsize = AtomicUsize::new(0);
static PLAYER_VEH: AtomicUsize = AtomicUsize::new(0);
static PLAYER_HEALTH_BAR: AtomicUsize = AtomicUsize::new(0);
static PLAYER_FOCUS_BAR: AtomicUsize = AtomicUsize::new(0);
static PLAYER_VEH_HEALTH_BAR: AtomicUsize = AtomicUsize::new(0);

/// # Safety
/// `addr` must be readable for `T`.
unsafe fn read_unaligned<T: Copy>(addr: usize) -> T {
    unsafe { (addr as *const T).read_unaligned() }
}

impl At {
    fn ptr(&self, rva: usize) -> usize {
        self.base + rva
    }

    unsafe fn execute_cheat(&self, cheat_id: i32) {
        let f: extern "system" fn(*const i32) =
            unsafe { std::mem::transmute(self.ptr(self.c.calls.execute_cheat)) };
        f(&raw const cheat_id);
    }

    unsafe fn set_wanted_helper(&self, ped: usize, level: i32) {
        let f: extern "system" fn(usize, i32) =
            unsafe { std::mem::transmute(self.ptr(self.c.calls.set_wanted_helper)) };
        f(ped, level);
    }

    unsafe fn vehicle_repair(&self, vehicle: usize) {
        let f: extern "system" fn(usize) =
            unsafe { std::mem::transmute(self.ptr(self.c.calls.vehicle_repair)) };
        f(vehicle);
    }

    unsafe fn get_health_comp(&self, entity_id: u32) -> usize {
        let f: extern "system" fn(u32) -> usize =
            unsafe { std::mem::transmute(self.ptr(self.c.calls.get_health_comp)) };
        f(entity_id)
    }

    unsafe fn get_ped_focus_comp(&self, ped_id: u32) -> usize {
        let f: extern "system" fn(u32) -> usize =
            unsafe { std::mem::transmute(self.ptr(self.c.calls.get_ped_focus_comp)) };
        f(ped_id)
    }

    unsafe fn refill_stat_bar(&self, bar: usize) {
        let f: extern "system" fn(usize) =
            unsafe { std::mem::transmute(self.ptr(self.c.calls.refill_stat_bar)) };
        f(bar);
    }

    unsafe fn pause_clock(&self, paused: bool) {
        let f: extern "system" fn(u8) =
            unsafe { std::mem::transmute(self.ptr(self.c.calls.pause_clock)) };
        f(u8::from(paused));
    }

    /// Resolves `entity -> id -> CEntityHealthComponent -> inner -> CStatBar*`.
    unsafe fn health_bar_of(&self, entity: usize) -> usize {
        if entity == 0 {
            return 0;
        }
        let g = &self.c.globals;
        let entity_id = unsafe { read_unaligned::<u32>(entity + g.entity_id_at) };
        let comp = unsafe { self.get_health_comp(entity_id) };
        if comp == 0 {
            return 0;
        }
        let inner = unsafe { read_unaligned::<usize>(comp + g.health_comp_inner_at) };
        if inner == 0 {
            return 0;
        }
        unsafe { read_unaligned::<usize>(inner + g.health_inner_bar_at) }
    }
}

extern "system" fn can_take_damage_detour(health_inner: usize) -> u8 {
    if health_inner != 0
        && let Some(at) = AT.get()
    {
        let god = larp_hle::cheats::get(Toggle::GodMode);
        let veh_god = larp_hle::cheats::get(Toggle::VehicleGodMode);
        if god || veh_god {
            // SAFETY: `can_entity_take_damage` reads the owning entity pointer at
            // `health_inner + health_inner_owner_at` unconditionally when non-null.
            let owner = unsafe { read_unaligned::<usize>(health_inner + at.c.globals.health_inner_owner_at) } & !0xF;
            if owner != 0 {
                if god && owner == PLAYER_PED.load(Ordering::Acquire) {
                    return 0;
                }
                if veh_god && owner == PLAYER_VEH.load(Ordering::Acquire) {
                    return 0;
                }
            }
        }
    }
    let orig: extern "system" fn(usize) -> u8 =
        unsafe { std::mem::transmute(ORIG_CAN_TAKE_DAMAGE.load(Ordering::Acquire)) };
    orig(health_inner)
}

extern "system" fn apply_stat_bar_delta_detour(bar: usize, delta: f32, flags: u32) {
    if bar != 0 && delta < 0.0 {
        if larp_hle::cheats::get(Toggle::GodMode) && bar == PLAYER_HEALTH_BAR.load(Ordering::Acquire) {
            return;
        }
        if larp_hle::cheats::get(Toggle::InfiniteFocus) && bar == PLAYER_FOCUS_BAR.load(Ordering::Acquire) {
            return;
        }
        if larp_hle::cheats::get(Toggle::VehicleGodMode) && bar == PLAYER_VEH_HEALTH_BAR.load(Ordering::Acquire) {
            return;
        }
    }
    let orig: extern "system" fn(usize, f32, u32) =
        unsafe { std::mem::transmute(ORIG_APPLY_STAT_BAR_DELTA.load(Ordering::Acquire)) };
    orig(bar, delta, flags);
}

extern "system" fn is_infinite_stamina_detour(ped_tagged: usize) -> u8 {
    if larp_hle::cheats::get(Toggle::InfiniteStamina) {
        let ped = ped_tagged & !0xF;
        if ped != 0 && ped == PLAYER_PED.load(Ordering::Acquire) {
            return 1;
        }
    }
    let orig: extern "system" fn(usize) -> u8 =
        unsafe { std::mem::transmute(ORIG_IS_INFINITE_STAMINA.load(Ordering::Acquire)) };
    orig(ped_tagged)
}

extern "system" fn set_wanted_level_detour(ped: usize, level: i32, a3: u8, a4: u8, a5: u8) {
    let ped_addr = ped & !0xF;
    let level = if larp_hle::cheats::get(Toggle::NeverWanted)
        && level > 0
        && ped_addr != 0
        && ped_addr == PLAYER_PED.load(Ordering::Acquire)
    {
        0
    } else {
        level
    };
    let orig: extern "system" fn(usize, i32, u8, u8, u8) =
        unsafe { std::mem::transmute(ORIG_SET_WANTED_LEVEL.load(Ordering::Acquire)) };
    orig(ped, level, a3, a4, a5);
}

extern "system" fn mark_cheat_used_detour() {
    if larp_hle::cheats::get(Toggle::KeepSaving) {
        return;
    }
    let orig: extern "system" fn() =
        unsafe { std::mem::transmute(ORIG_MARK_CHEAT_USED.load(Ordering::Acquire)) };
    orig();
}

/// Installs the title's cheat detours in the image at `base`, if this build has
/// verified entries in `larp_game::hooks::Hooks::cheats`. Call before the title runs.
pub fn install(blake3_hex: &str, base: usize) {
    let Some(c) = larp_game::hooks::hooks(blake3_hex).and_then(|h| h.cheats) else {
        tracing::debug!("hook: none for this build (cheats): F10 Cheats tab is inactive");
        larp_hle::cheats::mark_hooked(false);
        return;
    };

    let detours: [(&str, larp_game::hooks::Function, usize, &AtomicUsize); 5] = [
        ("can_entity_take_damage", c.can_take_damage, can_take_damage_detour as *const () as usize, &ORIG_CAN_TAKE_DAMAGE),
        ("apply_stat_bar_delta", c.apply_stat_bar_delta, apply_stat_bar_delta_detour as *const () as usize, &ORIG_APPLY_STAT_BAR_DELTA),
        ("is_infinite_stamina", c.is_infinite_stamina, is_infinite_stamina_detour as *const () as usize, &ORIG_IS_INFINITE_STAMINA),
        ("set_wanted_level", c.set_wanted_level, set_wanted_level_detour as *const () as usize, &ORIG_SET_WANTED_LEVEL),
        ("mark_cheat_used", c.mark_cheat_used, mark_cheat_used_detour as *const () as usize, &ORIG_MARK_CHEAT_USED),
    ];

    // Verify every prologue before placing any detour so hooks are installed atomically.
    for (name, f, _, _) in detours {
        // SAFETY: mapped image for this exact hash, before title threads start.
        let actual = unsafe { std::slice::from_raw_parts((base + f.rva) as *const u8, f.entry.len()) };
        if actual != f.entry {
            tracing::warn!("hook: {name} at title+{:#x} did not match signature; skipping cheat hooks", f.rva);
            larp_hle::cheats::mark_hooked(false);
            return;
        }
    }

    if AT.set(At { c, base }).is_err() {
        tracing::warn!("hook: cheats already initialized");
        return;
    }

    let mut placed = 0usize;
    for (name, f, hook, orig) in detours {
        // SAFETY: exact verified prologue in mapped image `base`, before title execution starts.
        match unsafe { larp_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, orig) } {
            Ok(()) => {
                tracing::debug!("hook: {name} at title+{:#x} (cheats)", f.rva);
                placed += 1;
            }
            Err(e) => tracing::warn!("hook: {name} at title+{:#x} not placed: {e} (cheats)", f.rva),
        }
    }

    let ok = placed == detours.len();
    larp_hle::cheats::mark_hooked(ok);
    if ok {
        tracing::info!("hook: F10 Cheats hooks installed ({placed} detours)");
    } else {
        tracing::warn!("hook: F10 Cheats hooks incomplete ({placed} of {}); tab marked inactive", detours.len());
    }
}

/// Runs once per in-game frame on the title's main update thread (from
/// `hooks::ingame_ticking`) to refresh cached local-player pointers and drain
/// queued cheat actions safely.
pub fn tick() {
    let Some(at) = AT.get() else { return };
    if !larp_hle::cheats::is_hooked() {
        return;
    }

    // Stay completely idle (no global reads or title component calls) while no
    // gameplay cheats are active and no one-shot actions are queued.
    if larp_hle::cheats::active_count() == 0 && !larp_hle::cheats::has_pending() {
        if PLAYER_PED.load(Ordering::Relaxed) != 0 || PLAYER_VEH.load(Ordering::Relaxed) != 0 {
            PLAYER_PED.store(0, Ordering::Release);
            PLAYER_VEH.store(0, Ordering::Release);
            PLAYER_HEALTH_BAR.store(0, Ordering::Release);
            PLAYER_FOCUS_BAR.store(0, Ordering::Release);
            PLAYER_VEH_HEALTH_BAR.store(0, Ordering::Release);
        }
        return;
    }

    // SAFETY: called on the title's main update thread during in-game ticks;
    // every pointer dereference is null-checked.
    unsafe {
        let g = &at.c.globals;
        let ped = read_unaligned::<usize>(at.ptr(g.local_player_ped)) & !0xF;
        let veh = read_unaligned::<usize>(at.ptr(g.local_player_vehicle)) & !0xF;
        PLAYER_PED.store(ped, Ordering::Release);
        PLAYER_VEH.store(veh, Ordering::Release);

        let health_bar = at.health_bar_of(ped);
        PLAYER_HEALTH_BAR.store(health_bar, Ordering::Release);

        let focus_bar = if ped != 0 {
            let ped_id = read_unaligned::<u32>(ped + g.entity_id_at);
            let focus_comp = at.get_ped_focus_comp(ped_id);
            if focus_comp != 0 { focus_comp + g.focus_comp_bar_at } else { 0 }
        } else {
            0
        };
        PLAYER_FOCUS_BAR.store(focus_bar, Ordering::Release);

        let veh_health_bar = at.health_bar_of(veh);
        PLAYER_VEH_HEALTH_BAR.store(veh_health_bar, Ordering::Release);

        // Execute at most one queued cheat operation per tick, and only when the
        // player ped is spawned in the world (except clock pause, which is global).
        let Some(op) = larp_hle::cheats::take_pending() else {
            return;
        };
        match op {
            PendingOp::PauseClock(paused) => at.pause_clock(paused),
            PendingOp::ExecuteCheat(id) => {
                if ped != 0 {
                    at.execute_cheat(id);
                }
            }
            PendingOp::ClearWanted => {
                if ped != 0 {
                    at.set_wanted_helper(ped, 0);
                }
            }
            PendingOp::RepairVehicle => {
                if veh != 0 {
                    at.vehicle_repair(veh);
                }
            }
            PendingOp::RefillHealth => {
                if health_bar != 0 {
                    at.refill_stat_bar(health_bar);
                }
            }
            PendingOp::RefillFocus => {
                if focus_bar != 0 {
                    at.refill_stat_bar(focus_bar);
                }
            }
        }
    }
}

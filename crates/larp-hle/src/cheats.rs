//! In-game cheat toggles and built-in cheat actions exposed in the F10 overlay's
//! Cheats tab (`crate::settings::menu`), wired to title hooks by `apps/larp/src/cheats.rs`.
//!
//! All state here is thread-safe: the F10 menu toggles flags or enqueues actions
//! from the input/overlay thread, hot detours read atomic flags directly with no
//! allocations or locks, and queued actions execute on the title's own main
//! update thread during `frame_game_state_ingame_tick_q`.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

/// Live ON/OFF cheat toggles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Toggle {
    GodMode,
    VehicleGodMode,
    NeverWanted,
    InfiniteStamina,
    InfiniteFocus,
    FreezeTime,
    KeepSaving,
}

/// One-shot built-in cheat actions dispatched on the title's main update thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    FullHealRepair,
    ClearWanted,
    RaiseWanted,
    LowerWanted,
    RepairVehicle,
    CycleWeather,
    /// Built-in vehicle spawner ID (`7, 8, 9, 10, 11, 13, 14, 15`).
    SpawnVehicle(i32),
    ResetAll,
}

/// Internal main-thread operation drained by `apps/larp/src/cheats.rs::tick`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PendingOp {
    ExecuteCheat(i32),
    ClearWanted,
    RepairVehicle,
    RefillHealth,
    RefillFocus,
    PauseClock(bool),
}

/// Kind of entry shown in the F10 Cheats tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheatKind {
    Toggle(Toggle),
    Action(Action),
}

/// Static metadata for one row in the F10 Cheats tab.
#[derive(Clone, Copy, Debug)]
pub struct CheatEntry {
    pub label: &'static str,
    pub about: &'static str,
    pub kind: CheatKind,
}

/// Ordered list of rows displayed in the F10 Cheats tab.
pub const CHEATS: &[CheatEntry] = &[
    CheatEntry {
        label: "God mode",
        about: "Blocks incoming player damage and health drain. Refills health when enabled.",
        kind: CheatKind::Toggle(Toggle::GodMode),
    },
    CheatEntry {
        label: "Vehicle invincibility",
        about: "Prevents damage to the vehicle you are currently driving or riding in.",
        kind: CheatKind::Toggle(Toggle::VehicleGodMode),
    },
    CheatEntry {
        label: "Never wanted",
        about: "Clears your wanted level and blocks new wanted stars while enabled.",
        kind: CheatKind::Toggle(Toggle::NeverWanted),
    },
    CheatEntry {
        label: "Infinite stamina",
        about: "Uses the title's infinite stamina path so sprinting and swimming never drain.",
        kind: CheatKind::Toggle(Toggle::InfiniteStamina),
    },
    CheatEntry {
        label: "Infinite focus",
        about: "Prevents focus / special ability bar drain and refills it when enabled.",
        kind: CheatKind::Toggle(Toggle::InfiniteFocus),
    },
    CheatEntry {
        label: "Freeze time of day",
        about: "Pauses or resumes the in-game world clock.",
        kind: CheatKind::Toggle(Toggle::FreezeTime),
    },
    CheatEntry {
        label: "Keep saving enabled",
        about: "Prevents built-in cheats from marking the session and blocking saves.",
        kind: CheatKind::Toggle(Toggle::KeepSaving),
    },
    CheatEntry {
        label: "Full health, armor & repair",
        about: "Runs the built-in heal cheat: refills health, armor, stamina, focus, and vehicle.",
        kind: CheatKind::Action(Action::FullHealRepair),
    },
    CheatEntry {
        label: "Clear wanted level",
        about: "Immediately removes all active wanted stars.",
        kind: CheatKind::Action(Action::ClearWanted),
    },
    CheatEntry {
        label: "Raise wanted level (+1)",
        about: "Runs the built-in cheat to add one wanted star.",
        kind: CheatKind::Action(Action::RaiseWanted),
    },
    CheatEntry {
        label: "Lower wanted level (-1)",
        about: "Runs the built-in cheat to remove one wanted star.",
        kind: CheatKind::Action(Action::LowerWanted),
    },
    CheatEntry {
        label: "Repair current vehicle",
        about: "Instantly repairs the vehicle you are currently in.",
        kind: CheatKind::Action(Action::RepairVehicle),
    },
    CheatEntry {
        label: "Cycle weather",
        about: "Runs the built-in cheat to step to the next weather state.",
        kind: CheatKind::Action(Action::CycleWeather),
    },
    CheatEntry {
        label: "Spawn cheat vehicle #1",
        about: "Runs built-in vehicle spawn cheat #1 near the player (requires open space).",
        kind: CheatKind::Action(Action::SpawnVehicle(7)),
    },
    CheatEntry {
        label: "Spawn cheat vehicle #2",
        about: "Runs built-in vehicle spawn cheat #2 near the player.",
        kind: CheatKind::Action(Action::SpawnVehicle(8)),
    },
    CheatEntry {
        label: "Spawn cheat vehicle #3",
        about: "Runs built-in vehicle spawn cheat #3 near the player.",
        kind: CheatKind::Action(Action::SpawnVehicle(9)),
    },
    CheatEntry {
        label: "Spawn cheat vehicle #4",
        about: "Runs built-in vehicle spawn cheat #4 near the player (requires open space).",
        kind: CheatKind::Action(Action::SpawnVehicle(10)),
    },
    CheatEntry {
        label: "Spawn cheat vehicle #5",
        about: "Runs built-in vehicle spawn cheat #5 near the player.",
        kind: CheatKind::Action(Action::SpawnVehicle(11)),
    },
    CheatEntry {
        label: "Spawn cheat vehicle #6",
        about: "Runs built-in vehicle spawn cheat #6 near the player.",
        kind: CheatKind::Action(Action::SpawnVehicle(13)),
    },
    CheatEntry {
        label: "Spawn cheat vehicle #7",
        about: "Runs built-in vehicle spawn cheat #7 near the player.",
        kind: CheatKind::Action(Action::SpawnVehicle(14)),
    },
    CheatEntry {
        label: "Spawn cheat vehicle #8",
        about: "Runs built-in vehicle spawn cheat #8 near the player.",
        kind: CheatKind::Action(Action::SpawnVehicle(15)),
    },
    CheatEntry {
        label: "Disable all active cheats",
        about: "Turns off all active cheat toggles and resumes the world clock.",
        kind: CheatKind::Action(Action::ResetAll),
    },
];

static HOOKED: AtomicBool = AtomicBool::new(false);
static GOD_MODE: AtomicBool = AtomicBool::new(false);
static VEHICLE_GOD_MODE: AtomicBool = AtomicBool::new(false);
static NEVER_WANTED: AtomicBool = AtomicBool::new(false);
static INFINITE_STAMINA: AtomicBool = AtomicBool::new(false);
static INFINITE_FOCUS: AtomicBool = AtomicBool::new(false);
static FREEZE_TIME: AtomicBool = AtomicBool::new(false);
static KEEP_SAVING: AtomicBool = AtomicBool::new(false);

static PENDING: Mutex<VecDeque<PendingOp>> = Mutex::new(VecDeque::new());
static HAS_PENDING: AtomicBool = AtomicBool::new(false);
const MAX_PENDING: usize = 32;

/// Records whether the title's cheat hooks were installed for this build.
pub fn mark_hooked(ready: bool) {
    HOOKED.store(ready, Ordering::Release);
}

/// Whether the title's cheat hooks are active in this run.
pub fn is_hooked() -> bool {
    HOOKED.load(Ordering::Acquire)
}

fn flag(t: Toggle) -> &'static AtomicBool {
    match t {
        Toggle::GodMode => &GOD_MODE,
        Toggle::VehicleGodMode => &VEHICLE_GOD_MODE,
        Toggle::NeverWanted => &NEVER_WANTED,
        Toggle::InfiniteStamina => &INFINITE_STAMINA,
        Toggle::InfiniteFocus => &INFINITE_FOCUS,
        Toggle::FreezeTime => &FREEZE_TIME,
        Toggle::KeepSaving => &KEEP_SAVING,
    }
}

/// Reads the current ON/OFF state of a cheat toggle.
pub fn get(t: Toggle) -> bool {
    flag(t).load(Ordering::Acquire)
}

/// Sets a cheat toggle and queues any corresponding main-thread sync action.
pub fn set(t: Toggle, on: bool) {
    flag(t).store(on, Ordering::Release);
    match t {
        Toggle::GodMode if on => push_pending(PendingOp::RefillHealth),
        Toggle::NeverWanted if on => push_pending(PendingOp::ClearWanted),
        Toggle::InfiniteFocus if on => push_pending(PendingOp::RefillFocus),
        Toggle::FreezeTime => push_pending(PendingOp::PauseClock(on)),
        _ => {}
    }
}

/// Flips a cheat toggle and returns its new state.
pub fn toggle(t: Toggle) -> bool {
    let next = !get(t);
    set(t, next);
    next
}

/// Enqueues a one-shot cheat action (or resets all toggles for `Action::ResetAll`).
pub fn trigger(action: Action) {
    match action {
        Action::FullHealRepair => push_pending(PendingOp::ExecuteCheat(2)),
        Action::ClearWanted => push_pending(PendingOp::ClearWanted),
        Action::RaiseWanted => push_pending(PendingOp::ExecuteCheat(3)),
        Action::LowerWanted => push_pending(PendingOp::ExecuteCheat(4)),
        Action::RepairVehicle => push_pending(PendingOp::RepairVehicle),
        Action::CycleWeather => push_pending(PendingOp::ExecuteCheat(6)),
        Action::SpawnVehicle(id) => push_pending(PendingOp::ExecuteCheat(id)),
        Action::ResetAll => {
            let was_frozen = get(Toggle::FreezeTime);
            GOD_MODE.store(false, Ordering::Release);
            VEHICLE_GOD_MODE.store(false, Ordering::Release);
            NEVER_WANTED.store(false, Ordering::Release);
            INFINITE_STAMINA.store(false, Ordering::Release);
            INFINITE_FOCUS.store(false, Ordering::Release);
            FREEZE_TIME.store(false, Ordering::Release);
            KEEP_SAVING.store(false, Ordering::Release);
            if was_frozen {
                push_pending(PendingOp::PauseClock(false));
            }
        }
    }
}

/// Count of currently active gameplay cheat toggles (excludes `KeepSaving`).
pub fn active_count() -> usize {
    [
        Toggle::GodMode,
        Toggle::VehicleGodMode,
        Toggle::NeverWanted,
        Toggle::InfiniteStamina,
        Toggle::InfiniteFocus,
        Toggle::FreezeTime,
    ]
    .into_iter()
    .filter(|&t| get(t))
    .count()
}

fn push_pending(op: PendingOp) {
    let mut q = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    if q.len() >= MAX_PENDING {
        q.pop_front();
    }
    q.push_back(op);
    HAS_PENDING.store(true, Ordering::Release);
}

/// Lock-free check for whether any main-thread cheat operation is queued.
pub fn has_pending() -> bool {
    HAS_PENDING.load(Ordering::Acquire)
}

/// Pops one queued main-thread cheat operation, if any.
pub fn take_pending() -> Option<PendingOp> {
    let mut q = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    let op = q.pop_front();
    if q.is_empty() {
        HAS_PENDING.store(false, Ordering::Release);
    }
    op
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggles_and_actions_queue_expected_ops() {
        while take_pending().is_some() {}
        trigger(Action::ResetAll);
        while take_pending().is_some() {}

        assert!(!get(Toggle::KeepSaving));
        assert!(!get(Toggle::GodMode));
        assert_eq!(active_count(), 0);
        assert!(!has_pending());

        assert!(toggle(Toggle::KeepSaving));
        assert!(get(Toggle::KeepSaving));
        assert_eq!(active_count(), 0);

        assert!(toggle(Toggle::GodMode));
        assert!(has_pending());
        assert_eq!(take_pending(), Some(PendingOp::RefillHealth));
        assert!(!has_pending());
        assert!(toggle(Toggle::NeverWanted));
        assert_eq!(take_pending(), Some(PendingOp::ClearWanted));
        assert!(toggle(Toggle::FreezeTime));
        assert_eq!(take_pending(), Some(PendingOp::PauseClock(true)));
        assert_eq!(active_count(), 3);

        trigger(Action::FullHealRepair);
        assert_eq!(take_pending(), Some(PendingOp::ExecuteCheat(2)));
        trigger(Action::SpawnVehicle(8));
        assert_eq!(take_pending(), Some(PendingOp::ExecuteCheat(8)));

        trigger(Action::ResetAll);
        assert_eq!(active_count(), 0);
        assert!(!get(Toggle::KeepSaving));
        assert_eq!(take_pending(), Some(PendingOp::PauseClock(false)));
        assert!(!has_pending());
    }
}

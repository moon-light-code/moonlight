//! Our part of every entry the title calls (the detours and the row
//! slots) runs under `catch_unwind`: a panic unwinding out of an
//! `extern "system"` function would end the process. On a panic the entry
//! gives its harmless answer, one line says so, and the native menu passes
//! everything to the title for the rest of the run (its state may be half
//! updated): no tab is added at the next open, no row is listed, and the
//! adopt rule stops (`larp_hle::settings::stop_adopting`), since the
//! menu's copies are no longer kept in step. A detour's original is called
//! by the detour itself, outside the guard, so it runs exactly once and in
//! the same place whatever our part does.
//!
//! Also the native menu's on switch: our parts run only once every detour
//! is placed (`activate`), so a partial install leaves the title alone.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// Whether our parts run, and whether a panic stopped them.
pub(crate) struct Guard {
    active: AtomicBool,
    tripped: AtomicBool,
    /// Lines said about a panic (one at most).
    said: AtomicU32,
}

/// The native menu's.
pub(crate) static GUARD: Guard = Guard::new();

impl Guard {
    pub const fn new() -> Guard {
        Guard {
            active: AtomicBool::new(false),
            tripped: AtomicBool::new(false),
            said: AtomicU32::new(0),
        }
    }

    /// Every detour is placed: our parts run from now on.
    pub fn activate(&self) {
        self.active.store(true, Ordering::Release);
    }

    /// Whether our parts run: active, and no panic yet.
    pub fn on(&self) -> bool {
        self.active.load(Ordering::Acquire) && !self.tripped.load(Ordering::Acquire)
    }

    #[cfg(test)]
    pub fn said(&self) -> u32 {
        self.said.load(Ordering::Acquire)
    }

    /// Our part of entry `entry`: `ours`, unless the guard is off; on a
    /// panic in it, `fallback` (and the guard is off for the run, said
    /// once). `fallback` is also the answer while the guard is off.
    pub fn run<R>(&self, entry: &str, fallback: R, ours: impl FnOnce() -> R) -> R {
        if !self.on() {
            return fallback;
        }
        match catch_unwind(AssertUnwindSafe(ours)) {
            Ok(answer) => answer,
            Err(panic) => {
                self.trip(entry, &panic);
                fallback
            }
        }
    }

    /// As [`Guard::run`], also while the guard is off: for the decisions a
    /// detour takes whatever state the native menu is in (whether the tab
    /// shown is ours, so that the title's own restore or radio press never
    /// reaches rows of ours, also after a panic). A panic here gives
    /// `fallback` and turns the guard off as in `run`.
    pub fn always<R>(&self, entry: &str, fallback: R, ours: impl FnOnce() -> R) -> R {
        match catch_unwind(AssertUnwindSafe(ours)) {
            Ok(answer) => answer,
            Err(panic) => {
                self.trip(entry, &panic);
                fallback
            }
        }
    }

    fn trip(&self, entry: &str, panic: &(dyn std::any::Any + Send)) {
        if self.tripped.swap(true, Ordering::AcqRel) {
            return;
        }
        self.said.fetch_add(1, Ordering::AcqRel);
        let what = panic
            .downcast_ref::<&str>()
            .map(|s| (*s).to_owned())
            .or_else(|| panic.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "no message".to_owned());
        larp_hle::settings::stop_adopting();
        tracing::error!(
            "native menu: off: a panic in {entry} ({what}); the game's settings menu is left to the game for the rest of this run"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// A detour's shape: our part under the guard, the original after it.
    fn detour(guard: &Guard, calls: &RefCell<Vec<&'static str>>, panics: bool) -> u32 {
        let ours = guard.run("a test entry", 0, || {
            calls.borrow_mut().push("ours");
            if panics {
                panic!("a test panic");
            }
            7
        });
        calls.borrow_mut().push("original");
        ours
    }

    #[test]
    fn a_panic_gives_the_fallback_once_and_the_original_still_runs() {
        let guard = Guard::new();
        let calls = RefCell::new(Vec::new());
        // Before the install is whole: our part does not run.
        assert_eq!(detour(&guard, &calls, false), 0);
        assert_eq!(*calls.borrow(), ["original"]);
        guard.activate();
        calls.borrow_mut().clear();
        assert_eq!(detour(&guard, &calls, false), 7);
        assert_eq!(*calls.borrow(), ["ours", "original"]);
        calls.borrow_mut().clear();
        // A panic: the fallback, the original after it, one line.
        assert_eq!(detour(&guard, &calls, true), 0);
        assert_eq!(*calls.borrow(), ["ours", "original"]);
        assert_eq!(guard.said(), 1);
        assert!(!guard.on());
        // From then on our part is not run; the original still is, once.
        calls.borrow_mut().clear();
        for _ in 0..3 {
            assert_eq!(detour(&guard, &calls, true), 0);
        }
        assert_eq!(*calls.borrow(), ["original"; 3]);
        assert_eq!(guard.said(), 1, "said once");
    }

    #[test]
    fn a_panic_with_a_formatted_message_is_said_too() {
        let guard = Guard::new();
        guard.activate();
        let n = 3;
        let v: u8 = guard.run("an entry", 1, || panic!("index {n} out of range"));
        assert_eq!((v, guard.said(), guard.on()), (1, 1, false));
    }
}

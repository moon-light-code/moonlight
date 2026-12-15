//! Keyboard and pad together: the host (VODKA) tells TrueKeys when the pad is
//! the device in use, so TrueKeys leaves the pad's controls and prompts alone.
//! A no-op for a standalone TrueKeys, which never sets it.

use core::sync::atomic::{AtomicBool, Ordering};

static PAD_IN_USE: AtomicBool = AtomicBool::new(false);

/// Set by the host whenever the device used last changes.
pub fn set_pad_in_use(on: bool) {
    PAD_IN_USE.store(on, Ordering::Relaxed);
}

/// Whether the pad is the device in use.
pub fn pad_in_use() -> bool {
    PAD_IN_USE.load(Ordering::Relaxed)
}

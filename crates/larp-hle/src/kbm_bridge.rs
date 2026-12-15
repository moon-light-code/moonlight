//! The bridge between the opt-in native input modules (`nativekbm`,
//! `keymap`, `lastinput`) and VODKA's own mouse and keyboard
//! (`gameinput::mnk`, `mouselook`, `gameinput::menumouse`).
//!
//! VODKA owns the 1:1 mouse look (`mouselook`), the cursor/map mouse
//! (`menumouse`), and cursor capture. With `LARP_NATIVE_KBM=1`:
//! - The keys: the title's own keyboard+mouse device (`nativekbm`), by
//!   action (`keymap`); VODKA's stand-in pad yields mapped keys while
//!   `keymap::pad_keys_off()` holds (`gameinput::mnk::sample`).
//! - The mouse in the world: the device's buttons and wheel, by action;
//!   camera look stays VODKA's (`mouselook`).
//! - The mouse on the title's menus and map: VODKA's (`menumouse`); the
//!   device sends no button, wheel, or cursor there ([`mouse_on_vodka_ui`]),
//!   so no click or notch counts twice.

use crate::modules::gameinput::menumouse::UiMode;

/// The mouse is held by VODKA's look (hidden, captured in the window).
pub fn mouse_captured() -> bool {
    crate::mouselook::captured()
}

/// The mouse is currently owned by VODKA's menus or map (`menumouse`), so the
/// native device must not forward buttons, wheel notches, or cursor events.
pub fn mouse_on_vodka_ui() -> bool {
    crate::mouselook::ui_mode() != UiMode::None
}

/// The F10 menu has the input.
pub fn f10_open() -> bool {
    crate::modules::gameinput::f10_open()
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_fork_paths_answer_from_here() {
        // No hook placed in a test: nothing is captured, no menu or map is open.
        assert!(!super::mouse_captured());
        assert!(!super::mouse_on_vodka_ui());
    }
}

//! The in-world item picker uses the native confirmation key even on foot.

pub fn widget_visible(flags: u32, enabled: u8) -> bool {
    // An enabled picker may briefly set both flags while it redraws.
    enabled == 1 && (flags & 0x400 == 0 || flags & 0x800 != 0)
}

#[derive(Default)]
pub struct Confirm {
    space_down: bool,
    confirming: bool,
}

impl Confirm {
    pub fn fresh_press(&self, space: bool) -> bool {
        space && !self.space_down
    }

    pub fn update(&mut self, space: bool, alias_available: bool, still_open: impl FnOnce() -> bool) -> bool {
        self.confirming = space && alias_available && (self.fresh_press(space) || self.confirming) && still_open();
        self.space_down = space;
        self.confirming
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picker_survives_redraw_but_rejects_disabled_or_hidden_widgets() {
        for flags in [0x80, 0xC80, 0xE80, 0x8000, 0x8C00] {
            assert!(widget_visible(flags, 1));
            assert!(!widget_visible(flags, 0));
        }
        assert!(!widget_visible(0x480, 1));
    }

    #[test]
    fn closing_a_picker_releases_confirmation_until_the_next_press() {
        let mut confirm = Confirm::default();
        assert!(!confirm.update(true, false, || panic!("the alias is unavailable")));
        assert!(!confirm.update(true, true, || panic!("Space was already held")));
        assert!(!confirm.update(false, true, || false));
        assert!(confirm.update(true, true, || true));
        assert!(confirm.update(true, true, || true));
        assert!(!confirm.update(true, true, || false));
        assert!(!confirm.update(true, true, || panic!("the picker reopened with Space held")));
    }
}

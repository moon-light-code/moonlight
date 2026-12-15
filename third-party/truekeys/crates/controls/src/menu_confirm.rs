#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ConfirmScreen {
    FileSlots,
    FileDialog,
}

impl ConfirmScreen {
    pub fn file_picker(visible: bool, focused: bool) -> Option<Self> {
        match (visible, focused) {
            (true, true) => Some(Self::FileSlots),
            // The overwrite dialog hides the list; the load dialog leaves it visible.
            (_, false) => Some(Self::FileDialog),
            _ => None,
        }
    }

    pub fn file_hint_action(self) -> &'static str {
        match self {
            Self::FileSlots => "FRONTEND_ACCEPT",
            Self::FileDialog => "FEED_MESSAGE_ACCEPT",
        }
    }
}

#[derive(Default)]
pub struct MenuConfirm {
    held: bool,
    pulse: Option<(ConfirmScreen, u64)>,
}

impl MenuConfirm {
    pub fn update(
        &mut self,
        now: u64,
        space_down: bool,
        screen: impl FnOnce() -> Option<ConfirmScreen>,
    ) -> bool {
        let pressed = space_down && !self.held;
        self.held = space_down;
        self.pulse = self.pulse.filter(|&(_, until)| now < until);
        if !pressed && self.pulse.is_none() {
            return false;
        }
        let current = screen();
        self.pulse = if pressed {
            current.map(|screen| (screen, now + 65))
        } else {
            self.pulse.filter(|&(screen, _)| Some(screen) == current)
        };
        self.pulse.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::{ConfirmScreen, ConfirmScreen::*, MenuConfirm};

    #[test]
    fn each_file_screen_overrides_only_its_own_confirmation() {
        assert_eq!(FileSlots.file_hint_action(), "FRONTEND_ACCEPT");
        assert_eq!(
            FileDialog.file_hint_action(),
            "FEED_MESSAGE_ACCEPT"
        );
    }

    #[test]
    fn both_dialogs_take_focus_from_the_file_list() {
        assert!(ConfirmScreen::file_picker(true, true) == Some(FileSlots));
        assert!(ConfirmScreen::file_picker(false, false) == Some(FileDialog));
        assert!(ConfirmScreen::file_picker(true, false) == Some(FileDialog));
        assert!(ConfirmScreen::file_picker(false, true).is_none());
    }

    #[test]
    fn opening_the_overwrite_dialog_requires_a_second_press() {
        let mut confirm = MenuConfirm::default();
        assert!(confirm.update(100, true, || Some(FileSlots)));
        assert!(confirm.update(120, true, || Some(FileSlots)));
        assert!(!confirm.update(135, true, || Some(FileDialog)));
        assert!(!confirm.update(220, true, || Some(FileDialog)));
        assert!(!confirm.update(240, false, || Some(FileDialog)));
        assert!(confirm.update(250, true, || Some(FileDialog)));
        assert!(!confirm.update(267, true, || None));
    }

    #[test]
    fn an_existing_space_hold_cannot_start_a_save() {
        let mut confirm = MenuConfirm::default();
        assert!(!confirm.update(100, true, || None));
        assert!(!confirm.update(130, true, || panic!("idle should not probe the UI")));
        assert!(!confirm.update(150, false, || None));
        assert!(confirm.update(165, true, || Some(FileSlots)));
        assert!(!confirm.update(235, true, || panic!("an expired tap must stay released")));
    }
}

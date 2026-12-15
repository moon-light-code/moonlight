//! The radio menu's episode list (On Demand: View episodes), told by what the game reads. The menu
//! reads its stick directions and station steps all the time; "view episodes" and the track skip
//! only while the list is closed. Open: the `[radio_episodes]` section goes in front of `[radio]`.

const STICK_UP: usize = 0x31B; // HUD_QUICK_SELECT_STICK_UP
const SELECTION_NEXT: usize = 0x33D; // HUD_QUICK_SELECT_AUDIO_SELECTION_NEXT
const USE_PRIMARY: usize = 0x30A; // HUD_QUICK_SELECT_QUICK_USE_PRIMARY
const TRACK_SKIP: usize = 0x34F; // HUD_QUICK_SELECT_AUDIO_TRACK_SKIP

pub fn watches_action(id: usize) -> bool {
    matches!(id, STICK_UP | SELECTION_NEXT | USE_PRIMARY | TRACK_SKIP)
}

/// Whether the episode list is open (`read`: the game read this action lately).
pub fn episodes_open(read: impl Fn(usize) -> bool) -> bool {
    read(STICK_UP) && read(SELECTION_NEXT) && !read(USE_PRIMARY) && !read(TRACK_SKIP)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_is_told_by_the_reads() {
        // As logged: the menu, the list open in it, no menu, the weapon wheel.
        assert!(!episodes_open(|_| true));
        assert!(episodes_open(|id| id == STICK_UP || id == SELECTION_NEXT));
        assert!(!episodes_open(|_| false));
        assert!(!episodes_open(|id| id == USE_PRIMARY));
    }
}

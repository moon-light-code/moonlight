//! A call on the phone, told from browsing it by what the game reads.
//!
//! The phone shows in both. Browsed, it is a menu: the game reads GAME_MENU_ACCEPT and neither
//! sprint nor attack. In a call the player walks and looks round as without the phone: those are read
//! and the menu's accept isn't. (As a call or an app starts or ends, the game reads nearly
//! everything for a moment.)

const GAME_MENU_ACCEPT: usize = 0x1A9;
/// SPRINT, ATTACK, VEH_ATTACK: none is read while the phone is browsed, on foot or in a vehicle.
const PLAY: [usize; 3] = [0x30, 0x33, 0xA3];

pub fn watches_action(id: usize) -> bool {
    id == GAME_MENU_ACCEPT || PLAY.contains(&id)
}

/// How long the phone shows before the reads tell: as it comes up, the last ones are from before it.
const WATCH_MS: u64 = 400;
/// How many frames back a read counts: to start a call, and to keep one (longer, so that it isn't
/// dropped by a short gap).
const START: u32 = 6;
const KEEP: u32 = 20;

#[derive(Default)]
pub struct PhoneCall {
    shown_ms: Option<u64>,
    on: bool,
}

impl PhoneCall {
    /// One frame: whether the phone shows, and whether the game read an action within so many
    /// frames. Returns whether a call is on.
    pub fn step(&mut self, now: u64, shown: bool, read: impl Fn(usize, u32) -> bool) -> bool {
        if !shown {
            *self = Self::default();
            return false;
        }
        let since = *self.shown_ms.get_or_insert(now);
        let plays = |frames| PLAY.iter().any(|&id| read(id, frames));
        self.on = if self.on {
            plays(KEEP)
        } else {
            now.saturating_sub(since) >= WATCH_MS && plays(START) && !read(GAME_MENU_ACCEPT, START)
        };
        self.on
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPRINT: usize = PLAY[0];
    const VEH_ATTACK: usize = PLAY[2];

    fn reads(ids: &'static [usize]) -> impl Fn(usize, u32) -> bool {
        move |id, _| ids.contains(&id)
    }

    fn shown_for_a_while() -> PhoneCall {
        let mut call = PhoneCall::default();
        assert!(!call.step(1000, true, reads(&[GAME_MENU_ACCEPT])));
        call
    }

    #[test]
    fn every_read_it_asks_for_is_watched() {
        PhoneCall { shown_ms: Some(0), on: false }.step(5000, true, |id, _| {
            assert!(watches_action(id));
            id != GAME_MENU_ACCEPT
        });
    }

    #[test]
    fn browsing_is_no_call() {
        let mut call = shown_for_a_while();
        assert!(!call.step(5000, true, reads(&[GAME_MENU_ACCEPT])));
        assert!(!call.step(5016, true, |_, _| true), "an app opens: nearly everything at once");
        assert!(!call.step(5032, true, reads(&[])), "an app with nothing to accept");
    }

    #[test]
    fn a_call_is_told_on_foot_and_in_a_vehicle() {
        for play in [&[SPRINT], &[VEH_ATTACK]] {
            let mut call = shown_for_a_while();
            assert!(call.step(5000, true, reads(play)));
            assert!(call.step(5016, true, |_, _| true), "nearly everything at once, in the call");
            assert!(!call.step(5032, true, reads(&[GAME_MENU_ACCEPT])), "back to browsing");
        }
    }

    #[test]
    fn a_short_gap_keeps_the_call() {
        let mut call = shown_for_a_while();
        let read_ago = |ago: u32| move |id: usize, frames: u32| id == SPRINT && ago <= frames;
        assert!(call.step(5000, true, read_ago(0)));
        assert!(call.step(5200, true, read_ago(KEEP)));
        assert!(!call.step(5216, true, read_ago(KEEP + 1)));
        assert!(!call.step(5232, true, read_ago(START + 1)), "a new one needs a fresher read");
    }

    #[test]
    fn reads_from_before_the_phone_do_not_count() {
        let mut call = PhoneCall::default();
        assert!(!call.step(1000, true, reads(&[SPRINT])));
        assert!(!call.step(1000 + WATCH_MS - 1, true, reads(&[SPRINT])));
        assert!(call.step(1000 + WATCH_MS, true, reads(&[SPRINT])));
        assert!(!call.step(2000, false, reads(&[SPRINT])), "put away");
        assert!(!call.step(2016, true, reads(&[SPRINT])), "out again: it starts over");
    }
}

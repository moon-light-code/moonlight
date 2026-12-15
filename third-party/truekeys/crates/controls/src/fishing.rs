//! Reproduce the fishing minigame's native analog inputs from the scroll wheel.

use core::f32::consts::{FRAC_PI_2, FRAC_PI_6, PI, TAU};

// The two right-stick actions are active after cast and during the catch. The
// third action is the same vertical axis with its negative half removed.
pub const REEL_HORIZONTAL: usize = 0x292;
pub const REEL_VERTICAL: usize = 0x293;
#[cfg(not(test))]
pub const REEL_DOWN: usize = 0x294;

const RESET_CAST: usize = 0x28c;
const HOOK: usize = 0x28f;
const LEAN_LEFT: usize = 0x295;
const LEAN_RIGHT: usize = 0x296;

pub fn watches_action(id: usize) -> bool {
    matches!(id, RESET_CAST | HOOK | REEL_HORIZONTAL | REEL_VERTICAL | LEAN_LEFT | LEAN_RIGHT)
}

const HOOK_ATTEMPT_MS: u64 = 6_000;
const FIGHT_CONFIRM_MS: u64 = 400;

// In the fishing trace, the cast reads Hook. After a successful hook, both
// lean actions and both reel axes stay in use while Hook goes quiet.
#[derive(Clone, Copy)]
pub struct FishingReads {
    round: bool,
    hook: bool,
    lean: bool,
}

impl FishingReads {
    pub fn from_recent(mut read: impl FnMut(usize) -> bool) -> Self {
        Self {
            round: read(RESET_CAST) && read(REEL_HORIZONTAL) && read(REEL_VERTICAL),
            hook: read(HOOK),
            lean: read(LEAN_LEFT) && read(LEAN_RIGHT),
        }
    }
}

#[derive(Default)]
pub struct FishingPhase {
    saw_cast: bool,
    hook_attempt_at: Option<u64>,
    fight_since: Option<u64>,
    fighting: bool,
}

impl FishingPhase {
    pub fn update(&mut self, now: u64, reads: FishingReads, hook_pressed: bool) -> bool {
        if !reads.round {
            *self = Self::default();
            return false;
        }
        self.saw_cast |= reads.hook;
        if self.saw_cast && hook_pressed {
            self.hook_attempt_at = Some(now);
        }
        if reads.hook || !reads.lean {
            self.fight_since = None;
            self.fighting = false;
        } else if !self.fighting && self.hook_attempt_at.is_some_and(|at| now.saturating_sub(at) <= HOOK_ATTEMPT_MS) {
            let since = *self.fight_since.get_or_insert(now);
            self.fighting = now.saturating_sub(since) >= FIGHT_CONFIRM_MS;
        }
        self.fighting
    }
}

// Both rates spread each detent over about 100 ms. A smaller rotation at
// the same duration gives gentler lure movements. Wheel down reels in.
const WHEEL_UNITS_PER_DETENT: f32 = 120.0;
const DETENT_DURATION_MS: f32 = 100.0;
const MAX_FRAME_ROTATION: f32 = 0.45;
const NEUTRAL_DELAY_MS: u64 = 150;

#[derive(Default)]
pub struct FishingWheel {
    angle: f32,
    remaining: f32,
    last_tick: Option<u64>,
    last_move: Option<u64>,
}

impl FishingWheel {
    pub fn update(&mut self, now: u64, wheel_delta: i32, faster: bool) -> Option<(f32, f32)> {
        let angle_per_detent = if faster { FRAC_PI_2 } else { FRAC_PI_6 };
        self.remaining = (self.remaining - wheel_delta as f32 * angle_per_detent / WHEEL_UNITS_PER_DETENT)
            .clamp(-PI, PI);
        let dt = self.last_tick.replace(now).map_or(16, |then| now.saturating_sub(then));
        if self.remaining != 0.0 {
            let limit = (dt as f32 * angle_per_detent / DETENT_DURATION_MS).min(MAX_FRAME_ROTATION);
            let step = self.remaining.clamp(-limit, limit);
            self.angle += step;
            if self.angle >= TAU {
                self.angle -= TAU;
            } else if self.angle < 0.0 {
                self.angle += TAU;
            }
            self.remaining -= step;
            self.last_move = Some(now);
        }
        if self.last_move.is_none_or(|last| now.saturating_sub(last) >= NEUTRAL_DELAY_MS) {
            return None;
        }
        let (sin, cos) = crate::worldmap::sin_cos(self.angle);
        Some((cos, sin))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reads(actions: &[usize]) -> FishingReads {
        FishingReads::from_recent(|id| watches_action(id) && actions.contains(&id))
    }

    const CAST: &[usize] = &[RESET_CAST, HOOK, REEL_HORIZONTAL, REEL_VERTICAL];
    const FIGHT: &[usize] = &[RESET_CAST, REEL_HORIZONTAL, REEL_VERTICAL, LEAN_LEFT, LEAN_RIGHT];

    #[test]
    fn promotes_after_a_sustained_transition_and_resets_after_the_catch() {
        let mut phase = FishingPhase::default();
        assert!(!phase.update(1_000, reads(CAST), false));
        assert!(!phase.update(2_000, reads(CAST), true));
        assert!(!phase.update(2_700, reads(FIGHT), false));
        assert!(!phase.update(3_099, reads(FIGHT), false));
        assert!(phase.update(3_100, reads(FIGHT), false));
        assert!(phase.update(20_000, reads(FIGHT), false));
        assert!(!phase.update(29_000, reads(&[REEL_HORIZONTAL, REEL_VERTICAL, LEAN_LEFT, LEAN_RIGHT]), false));
        assert!(!phase.update(29_500, reads(FIGHT), false));
    }

    #[test]
    fn misses_and_a_single_lean_do_not_switch_to_fast_reeling() {
        let mut phase = FishingPhase::default();
        assert!(!phase.update(1_000, reads(CAST), true));
        assert!(!phase.update(1_800, reads(FIGHT), false));
        assert!(!phase.update(2_050, reads(CAST), false));
        assert!(!phase.update(2_900, reads(&[RESET_CAST, REEL_HORIZONTAL, REEL_VERTICAL, LEAN_LEFT]), false));
        assert!(!phase.update(7_500, reads(FIGHT), false));
        assert!(!phase.update(8_000, reads(FIGHT), false));
    }

    #[test]
    fn requires_a_cast_and_an_attempt_before_a_fight() {
        let mut phase = FishingPhase::default();
        assert!(!phase.update(2_000, reads(FIGHT), true));
        assert!(!phase.update(2_500, reads(FIGHT), false));
        assert!(!phase.update(3_000, reads(CAST), false));
        assert!(!phase.update(4_000, reads(FIGHT), false));
        assert!(!phase.update(5_000, reads(FIGHT), false));
    }

    #[test]
    fn one_detent_uses_the_selected_angle_and_line_direction() {
        for (faster, expected_x, expected_y) in [(false, 0.866_025_4, 0.5), (true, 0.0, 1.0)] {
            for delta in [120, -120] {
                let mut wheel = FishingWheel::default();
                let first = wheel.update(0, delta, faster).unwrap();
                assert!(first.0 > 0.8 && first.1 * (delta as f32) < 0.0);
                assert!(first.1.abs() < expected_y);
                let mut axes = first;
                for now in (16..=128).step_by(16) {
                    axes = wheel.update(now, 0, faster).unwrap();
                    assert!((axes.0 * axes.0 + axes.1 * axes.1 - 1.0).abs() < 0.001);
                }
                assert!((axes.0 - expected_x).abs() < 0.001);
                assert!((axes.1 + expected_y * delta.signum() as f32).abs() < 0.001);
            }
        }
    }

    #[test]
    fn the_axes_return_to_neutral_and_the_angle_is_retained() {
        let mut wheel = FishingWheel::default();
        assert_eq!(wheel.update(0, 0, true), None);
        wheel.update(16, 120, true);
        for now in (32..=144).step_by(16) {
            wheel.update(now, 0, true);
        }
        assert_eq!(wheel.update(400, 0, true), None);
        let (x, y) = wheel.update(416, 120, true).unwrap();
        assert!(x < 0.0 && y < 0.0);
    }

    #[test]
    fn fast_scrolling_does_not_queue_more_than_half_a_turn() {
        let mut wheel = FishingWheel::default();
        wheel.update(0, i32::MAX, true);
        assert!(wheel.remaining < 0.0 && wheel.remaining > -PI);
        for now in (16..=224).step_by(16) {
            wheel.update(now, 0, true);
        }
        assert_eq!(wheel.remaining, 0.0);
        assert!((wheel.angle - PI).abs() < 0.001);
    }
}

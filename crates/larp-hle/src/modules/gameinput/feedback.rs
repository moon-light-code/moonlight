//! The title scales its own effects. At zero it can still submit nonzero
//! GameInput levels, trigger effects and PadHaptics audio. Mute all three,
//! without applying a second gain curve at any other slider position.
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::LazyLock;

use super::{haptics, playstation};

// Bit 0 stays free for the request marker Motors packs. Bit 1 mutes while a
// keyboard or mouse was the last input (`set_input_muted`), bit 2 while the
// title's strength is zero. The higher bits count every change so even a
// mute/unmute between worker ticks cannot replay a held effect.
static GENERATION: AtomicU32 = AtomicU32::new(0);

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct Feedback(u32);

impl Feedback {
    pub(super) fn current() -> Self {
        Self(GENERATION.load(Ordering::Acquire))
    }

    pub(super) fn enabled(self) -> bool {
        self.0 & 0b110 == 0
    }

    pub(super) fn allows(self) -> bool {
        self.enabled() && self == Self::current()
    }

    /// The same mutes, one change counted.
    fn bumped(self, low_bits: u32) -> Self {
        Self(((self.0 >> 3).wrapping_add(1) << 3) | (low_bits & 0b111))
    }

    fn with_strength(self, strength: u32) -> Self {
        // The title's mute is bit 2 alone: a strength written under an input
        // mute still lands, and the zero survives the unmute.
        if strength <= 10 && (strength != 0) != (self.0 & 0b100 == 0) {
            self.bumped((self.0 & !0b100) | ((strength == 0) as u32) << 2)
        } else {
            self
        }
    }

    /// Bit 1: keyboard or mouse input mutes feedback; a pad's input unmutes
    /// it. The higher bits still change, so a held request cannot replay.
    fn with_input_muted(self, muted: bool) -> Self {
        if (self.0 & 0b010 != 0) == muted {
            return self;
        }
        self.bumped((self.0 & !0b010) | (muted as u32) << 1)
    }

    pub(super) fn motors(self, low: u16, high: u16) -> Motors {
        if !self.enabled() {
            return Motors::default();
        }
        // Even generation leaves bit 32 available as a pending flag.
        Motors((u64::from(self.0 | 1) << 32) | (u64::from(low) << 16) | u64::from(high))
    }
}

/// Feedback follows the device last used: the menu's choice first, then
/// the launcher's `LARP_VIBRATION_FOLLOWS_INPUT`, else on while the
/// default proves itself.
fn follows_input() -> bool {
    static ENV: LazyLock<Option<bool>> = LazyLock::new(|| {
        larp_core::switch::word_in(
            "LARP_VIBRATION_FOLLOWS_INPUT",
            std::env::var_os("LARP_VIBRATION_FOLLOWS_INPUT").as_deref(),
            &["0", "off", "false", "no", "1", "on", "true", "yes"],
        )
        .map(|w| matches!(w, "1" | "on" | "true" | "yes"))
    });
    crate::settings::vibration_follows_input().or(*ENV).unwrap_or(true)
}

/// `update` recomputes from the value last seen, so concurrent strength and
/// input writers cannot lose each other's bit.
fn update(update: impl Fn(Feedback) -> Feedback) -> (Feedback, Feedback) {
    let mut previous = Feedback::current();
    loop {
        let next = update(previous);
        if next == previous {
            return (previous, next);
        }
        match GENERATION.compare_exchange_weak(
            previous.0,
            next.0,
            Ordering::Release,
            Ordering::Acquire,
        ) {
            Ok(_) => return (previous, next),
            Err(seen) => previous = Feedback(seen),
        }
    }
}

/// `note_input` keeps this: keyboard or mouse input mutes every pad, a pad's
/// input unmutes them — while the setting allows it, so turning it off
/// unmutes at once. The edge clears held trigger effects and queued
/// haptic audio, as the strength slider's own zero does.
pub(super) fn set_input_muted(muted: bool) {
    let muted = muted && follows_input();
    let (previous, next) = update(|state| state.with_input_muted(muted));
    if previous != next && muted {
        playstation::clear_triggers();
        haptics::clear_pending();
    }
}

/// Only the title's settings manager publishes this value. Hardware I/O
/// stays on the output threads, even when the title stops issuing requests.
pub(crate) fn set_feedback_strength(strength: u32) {
    let (previous, next) = update(|state| state.with_strength(strength));
    if previous != next {
        if !next.enabled() {
            playstation::clear_triggers();
            haptics::clear_pending();
        }
        tracing::info!(
            strength,
            muted = !next.enabled(),
            "controller feedback: applied in-game Vibration & Haptics Strength"
        );
    }
}

/// Latest motor request. Zero is an empty mailbox, distinct from an
/// explicit stop. A stale request resolves to a stop at the output device.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct Motors(pub(super) u64);

impl Motors {
    pub(super) fn speeds(self) -> (u16, u16) {
        self.at(Feedback::current())
    }

    fn at(self, now: Feedback) -> (u16, u16) {
        if now.enabled() && (self.0 >> 32) as u32 == (now.0 | 1) {
            ((self.0 >> 16) as u16, self.0 as u16)
        } else {
            (0, 0)
        }
    }

    pub(super) fn needs_send(self, previous: &mut Feedback, now: Feedback) -> bool {
        let changed = *previous != now;
        *previous = now;
        changed || self.0 != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nonzero_strength_preserves_title_levels_and_invalid_values_do_nothing() {
        let initial = Feedback::default();
        let request = initial.motors(0x9876, 0xabcd);
        for strength in 1..=10 {
            assert_eq!(
                request.at(initial.with_strength(strength)),
                (0x9876, 0xabcd)
            );
        }
        let muted = initial.with_strength(0);
        assert_eq!(muted.with_strength(0), muted);
        assert_eq!(muted.with_strength(11), muted);
        assert_eq!(initial.with_strength(u32::MAX), initial);
    }

    #[test]
    fn queued_and_held_requests_cannot_replay_after_mute() {
        let initial = Feedback::default();
        let request = initial.motors(1, u16::MAX);
        let muted = initial.with_strength(0);
        let resumed = muted.with_strength(1);
        assert_eq!(request.at(muted), (0, 0));
        assert_eq!(request.at(resumed), (0, 0));
        assert_eq!(muted.motors(1, 1).at(resumed), (0, 0));
        assert_eq!(resumed.motors(1, 2).at(resumed), (1, 2));
    }

    #[test]
    fn worker_sends_one_stop_even_without_another_title_request() {
        let mut seen = Feedback::default();
        let muted = seen.with_strength(0);
        let empty = Motors::default();
        assert!(empty.needs_send(&mut seen, muted));
        assert_eq!(empty.at(muted), (0, 0));
        assert!(!empty.needs_send(&mut seen, muted));
        let resumed = muted.with_strength(10);
        assert!(empty.needs_send(&mut seen, resumed));
        assert!(resumed.motors(0, 0).needs_send(&mut seen, resumed));
    }

    #[test]
    fn input_mute_silences_output_and_a_title_zero_survives_it() {
        let enabled = Feedback::default();
        let muted = enabled.with_input_muted(true);
        assert!(!muted.enabled());
        // A request sent before the switch resolves to a stop at the device,
        // and the mute's edge alone asks the worker for one send.
        let held = enabled.motors(0x4000, 0x8000);
        assert_eq!(held.at(muted), (0, 0));
        let mut seen = enabled;
        assert!(Motors::default().needs_send(&mut seen, muted));
        // Requests under the mute carry no levels and cannot replay after it.
        assert_eq!(muted.motors(0x4000, 0x8000).0, 0);
        // The title's own zero, written under the mute, survives the unmute.
        assert!(!muted.with_strength(0).with_input_muted(false).enabled());
        // While the title still wants feedback, the unmute re-enables at once.
        assert!(muted.with_input_muted(false).enabled());
    }
}

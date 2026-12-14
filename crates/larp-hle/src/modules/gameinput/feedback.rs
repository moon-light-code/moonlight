//! The title scales its own effects. At zero it can still submit nonzero
//! GameInput levels, trigger effects and PadHaptics audio. Mute all three,
//! without applying a second gain curve at any other slider position.
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};

use super::{haptics, playstation};

// Even generations are audible. Invalidate requests on each edge so even
// a mute/unmute between worker ticks cannot replay a held effect.
static GENERATION: AtomicU32 = AtomicU32::new(0);

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct Feedback(u32);

impl Feedback {
    pub(super) fn current() -> Self {
        Self(GENERATION.load(Ordering::Acquire))
    }

    pub(super) fn enabled(self) -> bool {
        self.0 & 1 == 0
    }

    pub(super) fn allows(self) -> bool {
        self.enabled() && self == Self::current()
    }

    fn with_strength(self, strength: u32) -> Self {
        if strength <= 10 && (strength != 0) != self.enabled() {
            Self(self.0.wrapping_add(1))
        } else {
            self
        }
    }

    pub(super) fn motors(self, low: u16, high: u16) -> Motors {
        if !self.enabled() {
            return Motors::default();
        }
        // Even generation leaves bit 32 available as a pending flag.
        Motors((u64::from(self.0 | 1) << 32) | (u64::from(low) << 16) | u64::from(high))
    }
}

/// Only the title's settings manager publishes this value. Hardware I/O
/// stays on the output threads, even when the title stops issuing requests.
pub(crate) fn set_feedback_strength(strength: u32) {
    let previous = Feedback::current();
    let next = previous.with_strength(strength);
    if previous != next {
        GENERATION.store(next.0, Ordering::Release);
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

/// Optional DualSense motor rumble tuning (`LARP_DS_RUMBLE_GAIN`,
/// `LARP_DS_MIRROR_MOTORS`).
///
/// Light surface effects such as walking through grass leave the heavy
/// (low-frequency) motor at 0 (e.g. `(0, 2559)`), which feels faint on
/// DualSense. `LARP_DS_RUMBLE_GAIN` (clamped to `1..=8`, default `1`) scales
/// both motors, and `LARP_DS_MIRROR_MOTORS=1` (default `0`) mirrors the light
/// motor onto the heavy motor (`low = low.max(high)`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct DualSenseRumbleTuning {
    pub(super) gain: f32,
    pub(super) mirror_motors: bool,
}

impl Default for DualSenseRumbleTuning {
    fn default() -> Self {
        Self {
            gain: 1.0,
            mirror_motors: false,
        }
    }
}

impl DualSenseRumbleTuning {
    pub(super) fn parse_gain(raw: Option<&str>) -> f32 {
        raw.and_then(|s| s.trim().parse::<f32>().ok())
            .filter(|v| v.is_finite() && *v > 0.0)
            .map_or(1.0, |v| v.clamp(1.0, 8.0))
    }

    pub(super) fn parse_mirror_motors(raw: Option<&str>) -> bool {
        raw.is_some_and(|s| {
            let trimmed = s.trim();
            trimmed == "1"
                || trimmed.eq_ignore_ascii_case("on")
                || trimmed.eq_ignore_ascii_case("true")
                || trimmed.eq_ignore_ascii_case("yes")
        })
    }

    #[cfg(windows)]
    pub(super) fn current() -> Self {
        static TUNING: OnceLock<DualSenseRumbleTuning> = OnceLock::new();
        *TUNING.get_or_init(|| {
            let tuning = Self {
                gain: Self::parse_gain(std::env::var("LARP_DS_RUMBLE_GAIN").ok().as_deref()),
                mirror_motors: Self::parse_mirror_motors(
                    std::env::var("LARP_DS_MIRROR_MOTORS").ok().as_deref(),
                ),
            };
            if tuning != Self::default() {
                tracing::info!(
                    gain = tuning.gain,
                    mirror_motors = tuning.mirror_motors,
                    "dualsense rumble: applying motor tuning (LARP_DS_RUMBLE_GAIN / LARP_DS_MIRROR_MOTORS)"
                );
            }
            tuning
        })
    }

    pub(super) fn apply(self, low: u16, high: u16) -> (u16, u16) {
        if low == 0 && high == 0 {
            return (0, 0);
        }
        let scale = |v: u16| -> u16 {
            if v == 0 {
                0
            } else {
                (f32::from(v) * self.gain)
                    .round()
                    .clamp(0.0, f32::from(u16::MAX)) as u16
            }
        };
        let mut low = scale(low);
        let high = scale(high);
        if self.mirror_motors {
            low = low.max(high);
        }
        (low, high)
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
    fn dualsense_rumble_tuning_scales_clamps_and_mirrors_motors() {
        let default = DualSenseRumbleTuning::default();
        assert_eq!(default.apply(0, 2559), (0, 2559));
        assert_eq!(default.apply(0, 0), (0, 0));

        // Issue #1087 grass case: (heavy=0, light=2559) with gain=5.
        let gain_only = DualSenseRumbleTuning { gain: 5.0, mirror_motors: false };
        assert_eq!(gain_only.apply(0, 2559), (0, 12795));

        let mirrored = DualSenseRumbleTuning { gain: 5.0, mirror_motors: true };
        assert_eq!(mirrored.apply(0, 2559), (12795, 12795));
        // Mirroring never weakens a stronger heavy motor and clamps cleanly to u16::MAX.
        assert_eq!(mirrored.apply(20000, 1000), (u16::MAX, 5000));
        assert_eq!(mirrored.apply(0, 0), (0, 0));

        // Mirror-only (gain = 1.0) and fractional gain rounding.
        let mirror_only = DualSenseRumbleTuning { gain: 1.0, mirror_motors: true };
        assert_eq!(mirror_only.apply(0, 2559), (2559, 2559));
        let fractional = DualSenseRumbleTuning { gain: 1.5, mirror_motors: false };
        assert_eq!(fractional.apply(3, 2559), (5, 3839));

        assert_eq!(DualSenseRumbleTuning::parse_gain(None), 1.0);
        assert_eq!(DualSenseRumbleTuning::parse_gain(Some("5")), 5.0);
        assert_eq!(DualSenseRumbleTuning::parse_gain(Some(" 2.5 ")), 2.5);
        assert_eq!(DualSenseRumbleTuning::parse_gain(Some("0.5")), 1.0);
        assert_eq!(DualSenseRumbleTuning::parse_gain(Some("12")), 8.0);
        assert_eq!(DualSenseRumbleTuning::parse_gain(Some("0")), 1.0);
        assert_eq!(DualSenseRumbleTuning::parse_gain(Some("-5")), 1.0);
        assert_eq!(DualSenseRumbleTuning::parse_gain(Some("NaN")), 1.0);
        assert_eq!(DualSenseRumbleTuning::parse_gain(Some("inf")), 1.0);
        assert_eq!(DualSenseRumbleTuning::parse_gain(Some("-inf")), 1.0);
        assert_eq!(DualSenseRumbleTuning::parse_gain(Some("invalid")), 1.0);
        assert!(!DualSenseRumbleTuning::parse_mirror_motors(None));
        assert!(!DualSenseRumbleTuning::parse_mirror_motors(Some("0")));
        assert!(!DualSenseRumbleTuning::parse_mirror_motors(Some("off")));
        assert!(!DualSenseRumbleTuning::parse_mirror_motors(Some("false")));
        assert!(DualSenseRumbleTuning::parse_mirror_motors(Some("1")));
        assert!(DualSenseRumbleTuning::parse_mirror_motors(Some("on")));
        assert!(DualSenseRumbleTuning::parse_mirror_motors(Some("YES")));
        assert!(DualSenseRumbleTuning::parse_mirror_motors(Some(" true ")));
    }
}

const PHONE_NAV_DISTANCE: i32 = 36;
const PHONE_NAV_PULSE_MS: u64 = 65;
const PHONE_NAV_REPEAT_MS: u64 = 120;

/// Turns relative motion into discrete presses of the phone's existing navigation keys.
#[derive(Default)]
pub struct PhoneNavigation {
    motion: (i32, i32),
    last_motion_ms: Option<u64>,
    active_key: Option<(u16, u64)>,
    next_step_ms: u64,
}

impl PhoneNavigation {
    pub fn update(
        &mut self,
        now: u64,
        dx: i32,
        dy: i32,
        sensitivity: f32,
        confirming_or_scrolling: bool,
    ) -> Option<u16> {
        if confirming_or_scrolling {
            self.motion = (0, 0);
            self.last_motion_ms = None;
            self.active_key = None;
            return None;
        }
        if self
            .last_motion_ms
            .is_some_and(|last| now.saturating_sub(last) >= PHONE_NAV_REPEAT_MS)
        {
            self.motion = (0, 0);
        }
        // Accumulate raw counts so fine movements are not rounded away at low sensitivity.
        let distance = (PHONE_NAV_DISTANCE as f32 / sensitivity.max(0.05) + 0.5) as i32;
        if (dx, dy) != (0, 0) {
            self.last_motion_ms = Some(now);
            let limit = distance * 4;
            let clamp = |sum: i32, change| sum.saturating_add(change).clamp(-limit, limit);
            self.motion = (clamp(self.motion.0, dx), clamp(self.motion.1, dy));
        }
        if now >= self.next_step_ms {
            let (x, y) = self.motion;
            let direction = if x.abs() >= distance && x.abs() >= y.abs() {
                Some(if x < 0 { 0x25 } else { 0x27 })
            } else if y.abs() >= distance {
                Some(if y < 0 { 0x26 } else { 0x28 })
            } else {
                None
            };
            if let Some(key) = direction {
                self.motion = (0, 0);
                self.active_key = Some((key, now + PHONE_NAV_PULSE_MS));
                self.next_step_ms = now + PHONE_NAV_REPEAT_MS;
            }
        }
        self.active_key
            .filter(|&(_, until)| now < until)
            .map(|(key, _)| key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phone_motion_accumulates_and_emits_one_navigation_press_per_step() {
        let mut nav = PhoneNavigation::default();
        assert_eq!(nav.update(0, 10, 0, 1.0, false), None);
        assert_eq!(nav.update(16, 26, 0, 1.0, false), Some(0x27));
        assert_eq!(nav.update(70, 0, 0, 1.0, false), Some(0x27));
        assert_eq!(nav.update(90, 0, 0, 1.0, false), None);
        assert_eq!(nav.update(150, 0, 0, 1.0, false), None);
        assert_eq!(nav.update(151, -10, -70, 1.0, false), Some(0x26));
    }

    #[test]
    fn confirming_or_scrolling_preserves_the_current_phone_selection() {
        let mut nav = PhoneNavigation::default();
        assert_eq!(nav.update(100, 0, 36, 1.0, false), Some(0x28));
        assert_eq!(nav.update(115, 500, -500, 1.0, true), None);
        assert_eq!(nav.update(250, 0, 0, 1.0, false), None);
        assert_eq!(nav.update(260, 20, 0, 1.0, false), None);
        assert_eq!(nav.update(500, 20, 0, 1.0, false), None);
    }

    #[test]
    fn a_third_of_the_sensitivity_takes_three_times_the_mouse_motion() {
        let mut nav = PhoneNavigation::default();
        assert_eq!(nav.update(0, 36, 0, 0.33, false), None);
        assert_eq!(nav.update(16, 36, 0, 0.33, false), None);
        assert_eq!(nav.update(32, 36, 0, 0.33, false), None);
        assert_eq!(nav.update(48, 1, 0, 0.33, false), Some(0x27));
    }
}

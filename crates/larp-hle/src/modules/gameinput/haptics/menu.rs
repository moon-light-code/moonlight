//! Shape discrete USB menu feedback at 48 kHz. The title can send a motor
//! request and an authored stereo effect for the same cursor movement.

use super::RATE;

const MS: usize = RATE as usize / 1000;
const WAIT: usize = 6 * MS; // Allow the next 256-frame mixer block to arrive.
const WIDTH: usize = 8 * MS;
const PROTECT: usize = 40 * MS;
// Full-scale fallback tap, tuned at a rumble mix of 0.65 (0.42 * 0.65).
const PEAK: f32 = 0.273;

#[derive(Default)]
pub(super) struct Tap {
    held: bool,
    pending: usize,
    strength: f32,
    recent: usize,
}

impl Tap {
    /// The first `got` frames contain PadHaptics. Advance on silence as well,
    /// without queuing a whole endpoint buffer ahead of the next effect.
    pub(super) fn render(
        &mut self,
        frames: &mut [[f32; 2]],
        got: usize,
        level: f32,
        gain: f32,
    ) -> usize {
        if frames[..got].iter().flatten().any(|v| v.abs() > 0.0005) {
            self.recent = PROTECT;
            self.pending = 0;
        }
        // Hysteresis keeps a held or fluctuating motor request from buzzing.
        if level < 0.01 {
            self.held = false;
        } else if level >= 0.025 && !self.held {
            self.held = true;
            if self.recent == 0 {
                self.pending = WAIT + WIDTH;
                self.strength = PEAK * level.sqrt();
            }
        }

        let n = got.max(self.pending.max(self.recent).min(frames.len()).min(3 * MS));
        frames[got..n].fill([0.0; 2]);
        self.recent = self.recent.saturating_sub(n);
        for frame in &mut frames[..n] {
            // Normalize t(1 - t²)² at its peak t = 1/sqrt(5). Its two
            // lobes have equal area and zero slope at the outer edges.
            let pulse = if (1..=WIDTH).contains(&self.pending) {
                let t = (2.0 * self.pending as f32 - 1.0) / WIDTH as f32 - 1.0;
                self.strength * 3.493856 * t * (1.0 - t * t).powi(2)
            } else {
                0.0
            };
            self.pending = self.pending.saturating_sub(1);
            // Honor attenuation. Boosting gameplay textures should not make
            // menu clicks louder. Use the soft knee from scratchyone's
            // larpcity/larp#1909 independently on each actuator.
            *frame = frame.map(|v| {
                let x = v * gain.min(1.0) + pulse;
                if x.abs() <= 0.75 {
                    x
                } else {
                    (0.75 + 0.25 * ((x.abs() - 0.75) / 0.25).tanh()).copysign(x)
                }
            });
        }
        n
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_held_menu_request_produces_one_balanced_tap_until_released() {
        let mut tap = Tap::default();
        for _ in 0..2 {
            let mut samples = Vec::new();
            for _ in 0..40 {
                let mut block = [[1.0; 2]; 113];
                let n = tap.render(&mut block, 0, 0.15623713, 3.16);
                samples.extend_from_slice(&block[..n]);
            }
            assert_eq!(samples.len(), 288 + 384);
            assert!(samples[..288].iter().all(|s| *s == [0.0; 2]));
            assert!(samples.iter().all(|s| s[0] == s[1]));
            assert!(samples.iter().map(|s| s[0]).sum::<f32>().abs() < 0.0001);
            let peak = samples.iter().map(|s| s[0].abs()).fold(0.0, f32::max);
            assert!((0.107..0.109).contains(&peak));
            assert_eq!(tap.render(&mut [[0.0; 2]; 32], 0, 0.0, 1.0), 0);
        }
    }

    #[test]
    fn a_late_authored_effect_cuts_off_the_fallback_and_limits_peaks() {
        let mut tap = Tap::default();
        let mut frames = [[0.0; 2]; 144];
        for _ in 0..3 {
            assert_eq!(tap.render(&mut frames, 0, 1.0, 1.0), 144);
        }
        assert!(frames.iter().any(|s| s[0].abs() > 0.25));
        frames[0] = [1.5, -1.5];
        tap.render(&mut frames, 1, 0.0, 10.0);
        assert!(frames[0][0] > 0.75 && frames[0][0] <= 1.0);
        assert_eq!(frames[0][0], -frames[0][1]);
        assert_eq!(frames[1..], [[0.0; 2]; 143]);
    }

    #[test]
    fn stereo_in_the_next_block_cancels_the_tap_and_caps_gain() {
        let mut tap = Tap::default();
        let mut block = [[0.0; 2]; 256];
        assert_eq!(tap.render(&mut block, 256, 0.5, 3.16), 256);
        assert_eq!(block, [[0.0; 2]; 256]);
        block[0] = [0.24, -0.5];
        tap.render(&mut block, 256, 0.5, 3.16);
        assert_eq!(block[0], [0.24, -0.5]);
        assert_eq!(block[1..], [[0.0; 2]; 255]);
        tap.render(&mut block, 256, 0.0, 0.5);
        assert_eq!(block[0], [0.12, -0.25]);
        for _ in 0..16 {
            tap.render(&mut block, 0, 0.6, 1.0);
            assert_eq!(block, [[0.0; 2]; 256]);
        }
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! Integrate DualSense rotation per HID report, independently of gamepad polls.
//! The camera consumes radians. Only builds without native look use the stick.
//! Report layouts and calibration reference: libsdl-org/SDL release-3.4.20,
//! src/joystick/hidapi/SDL_hidapi_ps5.c. No secondary device or mouse events.

use std::time::{Duration, Instant};

const MAX_AGE: Duration = Duration::from_millis(50);
const START_L2: f32 = 0.15;
const STOP_L2: f32 = 0.10;
const STICK_NOISE_DPS: f32 = 0.8;
const COUNTS_PER_DPS: f32 = 16.0;
const SENSOR_HZ: f32 = 3_000_000.0;
const MAX_STEP: Duration = Duration::from_millis(12);
const FULL_SCALE_DPS: f32 = 120.0;
const STICK_DEADZONE: f32 = 0.20;

#[derive(Clone, Copy)]
struct Axis {
    bias: f32,
    scale: f32,
}

fn signed(bytes: &[u8], at: usize) -> f32 {
    f32::from(i16::from_le_bytes([bytes[at], bytes[at + 1]]))
}

impl Axis {
    fn from_feature(data: &[u8], axis: usize) -> Self {
        // Feature 0x05 provides signed offsets, paired calibration readings
        // and the angular speeds used for both ends of each axis.
        if data.len() >= 23 && data[0] == 0x05 {
            let bias = signed(data, 1 + axis * 2);
            let start = 7 + axis * 4;
            let span = signed(data, start) - signed(data, start + 2);
            let speed = signed(data, 19) + signed(data, 21);
            if span > 0.0 && bias.abs() <= 1024.0 {
                let scale = speed / span;
                if (0.5 / COUNTS_PER_DPS..=1.5 / COUNTS_PER_DPS).contains(&scale) {
                    return Self { bias, scale };
                }
            }
        }
        Self { bias: 0.0, scale: 1.0 / COUNTS_PER_DPS }
    }

    fn rate(self, raw: f32) -> f32 {
        (raw - self.bias) * self.scale
    }
}

#[derive(Clone, Copy)]
pub struct Motion {
    at: Instant,
    x: f32,
    y: f32,
    radians: [f32; 2],
}

impl Motion {
    // Replace the fallback stick velocity, but sum *all* angular increments
    // until the camera drains them. None means release/lost sensor, not rest.
    pub fn record(slot: &mut Option<Self>, next: Option<Self>) {
        *slot = next.map(|mut current| {
            if let Some(previous) = slot.as_ref()
                && current.at.saturating_duration_since(previous.at) < MAX_AGE
            {
                current.radians[0] += previous.radians[0];
                current.radians[1] += previous.radians[1];
            }
            current
        });
    }

    pub fn drain(&mut self, now: Instant) -> [f32; 2] {
        let angle = std::mem::take(&mut self.radians);
        if now.saturating_duration_since(self.at) < MAX_AGE { angle } else { [0.0; 2] }
    }

    // Apply to a fresh copy on every game poll. A stalled HID reader must
    // never keep turning the camera or accumulate input between polls.
    pub fn blend(self, now: Instant, x: &mut f32, y: &mut f32) {
        if now.saturating_duration_since(self.at) < MAX_AGE {
            *x = (*x + self.x).clamp(-1.0, 1.0);
            *y = (*y + self.y).clamp(-1.0, 1.0);
        }
    }
}

pub struct Tracker {
    pitch: Axis,
    yaw: Axis,
    gain_x: f32,
    gain_y: f32,
    smoothing_ms: f32,
    last: Option<Instant>,
    sensor_tick: u32,
    native: bool,
    filtered: (f32, f32),
}

impl Tracker {
    pub fn from_env(feature: &[u8]) -> Option<Self> {
        if std::env::var("LARP_DS_GYRO").as_deref() != Ok("1") {
            return None;
        }
        let gain = |key: &str| {
            std::env::var(key).ok().and_then(|v| v.parse::<i32>().ok())
                .unwrap_or(100).clamp(1, 300) as f32 / 100.0
        };
        let invert = std::env::var("LARP_DS_GYRO_INVERT_Y").as_deref() == Ok("1");
        let smoothing_ms = match std::env::var("LARP_DS_GYRO_SMOOTHING").as_deref() {
            Ok("off") => 0.0,
            Ok("medium") => 16.0,
            Ok("high") => 32.0,
            _ => 8.0,
        };
        Some(Self::new(
            feature,
            gain("LARP_DS_GYRO_X"),
            gain("LARP_DS_GYRO_Y") * if invert { -1.0 } else { 1.0 },
            smoothing_ms,
        ))
    }

    pub(crate) fn new(feature: &[u8], gain_x: f32, gain_y: f32, smoothing_ms: f32) -> Self {
        Self {
            pitch: Axis::from_feature(feature, 0),
            yaw: Axis::from_feature(feature, 1),
            gain_x,
            gain_y,
            smoothing_ms,
            last: None,
            sensor_tick: 0,
            native: false,
            filtered: (0.0, 0.0),
        }
    }

    pub fn use_native_look(&mut self) {
        self.native = true;
    }

    pub fn sample(&mut self, data: &[u8], bluetooth: bool, l2: f32, now: Instant) -> Option<Motion> {
        // Short Bluetooth reports contain buttons but no sensors.
        let offset = match (bluetooth, data.first().copied(), data.len()) {
            (false, Some(0x01), 64..) => 16,
            (true, Some(0x31), 78..) => 17,
            _ => {
                self.last = None;
                return None;
            }
        };
        let elapsed = self.last.map(|t| now.saturating_duration_since(t))
            .filter(|dt| *dt < MAX_AGE);
        let threshold = if elapsed.is_some() { STOP_L2 } else { START_L2 };
        if l2 < threshold {
            self.last = None;
            return None;
        }
        // The pad clock continues even if Windows batches several HID reads.
        // 0x01 USB and 0x31 Bluetooth both put it 12 bytes after pitch.
        let t = offset + 12;
        let tick = u32::from_le_bytes([data[t], data[t+1], data[t+2], data[t+3]]);
        let ticks = tick.wrapping_sub(self.sensor_tick);
        let dt = elapsed.map(|host| {
            if ticks == 0 && tick != 0 {
                Duration::ZERO // duplicate report
            } else if (1..=36_000).contains(&ticks) {
                Duration::from_secs_f32(ticks as f32 / SENSOR_HZ)
            } else {
                host.min(MAX_STEP)
            }
        });
        self.sensor_tick = tick;
        self.last = Some(now);
        // Positive sensor Y turns left. GameInput expects right and up positive.
        let mut x = -self.yaw.rate(signed(data, offset + 2));
        let mut y = self.pitch.rate(signed(data, offset));
        if self.native {
            // Ignore one count at rest, fading to full response at two. Apply this
            // before smoothing so a brief correction spread across several
            // reports keeps its angle, even if each filtered rate is tiny.
            let fraction = ((x.hypot(y) * COUNTS_PER_DPS - 1.125) / 0.875).clamp(0.0, 1.0);
            let weight = fraction * fraction * (3.0 - 2.0 * fraction);
            x *= weight;
            y *= weight;
        }
        // The first L2 report has no elapsed time. Seeding the filter with
        // a squeeze impulse here would replay it for the smoothing interval.
        if self.native && dt.is_none() {
            self.filtered = (0.0, 0.0);
        } else if let Some(dt) = dt.filter(|_| self.smoothing_ms > 0.0) {
            let alpha = 1.0 - (-dt.as_secs_f32() * 1000.0 / self.smoothing_ms).exp();
            self.filtered.0 += alpha * (x - self.filtered.0);
            self.filtered.1 += alpha * (y - self.filtered.1);
            // End the decay at rest so floating-point residue cannot keep
            // marking the camera as active after the controller stops.
            if self.native && x == 0.0 && y == 0.0
                && self.filtered.0.abs().max(self.filtered.1.abs()) < 1e-6
            {
                self.filtered = (0.0, 0.0);
            }
        } else {
            self.filtered = (x, y);
        }
        let (x, y) = self.filtered;
        if self.native {
            let scale = dt.unwrap_or_default().as_secs_f32() * (std::f32::consts::PI / 180.0);
            return Some(Motion {
                at: now,
                x: 0.0,
                y: 0.0,
                radians: [x * self.gain_x * scale, y * self.gain_y * scale],
            });
        }
        let speed = x.hypot(y);
        if speed <= STICK_NOISE_DPS {
            return None;
        }
        // Remove sensor noise before scaling. Cross the game's radial stick
        // deadzone once, even when moving on a diagonal.
        let scale = (speed - STICK_NOISE_DPS) / speed / FULL_SCALE_DPS;
        let (x, y) = (x * self.gain_x * scale, y * self.gain_y * scale);
        let radius = x.hypot(y);
        let factor = (STICK_DEADZONE + (1.0 - STICK_DEADZONE) * radius.min(1.0)) / radius;
        Some(Motion { at: now, x: x * factor, y: y * factor, radians: [0.0; 2] })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usb(pitch: i16, yaw: i16) -> [u8; 64] {
        let mut data = [0; 64];
        data[0] = 1;
        data[16..18].copy_from_slice(&pitch.to_le_bytes());
        data[18..20].copy_from_slice(&yaw.to_le_bytes());
        data
    }

    #[test]
    fn short_rotation_between_polls_survives_a_rest_report_and_drains_once() {
        let mut pad = Tracker::new(&[], 2.5, -1.0, 0.0);
        pad.use_native_look();
        let now = Instant::now();
        let mut pending = None;
        for (tick, pitch, yaw) in [(0_u32, 0, 0), (3000, 16, -10), (6000, 0, 0)] {
            let mut data = usb(pitch, yaw);
            data[28..32].copy_from_slice(&tick.to_le_bytes());
            Motion::record(&mut pending, pad.sample(&data, false, 1.0, now));
        }
        let mut motion = pending.unwrap();
        let (mut x, mut y) = (0.1, -0.3);
        motion.blend(now, &mut x, &mut y);
        assert_eq!((x, y), (0.1, -0.3));
        let [dx, dy] = motion.drain(now);
        assert!((dx.to_degrees() - 0.0015625).abs() < 1e-6);
        assert!((dy.to_degrees() + 0.001).abs() < 1e-6);
        assert_eq!(motion.drain(now), [0.0; 2]);
    }

    #[test]
    fn native_angle_is_independent_of_report_and_camera_rates() {
        for step in [1_u32, 4, 8] {
            for frame in [8_u32, 16, 32] {
                let mut pad = Tracker::new(&[], 2.5, 1.0, 0.0);
                pad.use_native_look();
                let mut pending = None;
                let start = Instant::now();
                let mut degrees = 0.0_f32;
                for ms in (0_u32..=320).step_by(step as usize) {
                    let mut data = usb(0, -160);
                    let tick = (u32::MAX - 6000).wrapping_add(ms * 3000);
                    data[28..32].copy_from_slice(&tick.to_le_bytes());
                    let now = start + Duration::from_millis(u64::from(ms));
                    Motion::record(&mut pending, pad.sample(&data, false, 1.0, now));
                    if ms % frame == 0 {
                        degrees += pending.as_mut().unwrap().drain(now)[0].to_degrees();
                    }
                }
                assert!((degrees - 8.0).abs() < 0.0001);
            }
        }
    }

    #[test]
    fn native_usb_rejects_one_count_and_preserves_two_in_either_direction() {
        let mut pad = Tracker::new(&[], 1.0, 1.0, 0.0);
        pad.use_native_look();
        let now = Instant::now();
        let mut first = pad.sample(&usb(0, -2), false, 1.0, now).unwrap();
        assert_eq!(first.drain(now), [0.0; 2]);
        for (i, yaw) in [0, -1, -2, 2, -4, -10].into_iter().enumerate() {
            let at = now + Duration::from_millis(4 * (i as u64 + 1));
            let mut motion = pad.sample(&usb(0, yaw), false, 1.0, at).unwrap();
            let degrees = motion.drain(at)[0].to_degrees();
            if yaw == -1 {
                assert_eq!(degrees, 0.0);
            } else {
                let expected = -f32::from(yaw) / 16.0 * 0.004;
                assert!((degrees - expected).abs() < 1e-8);
            }
        }
    }

    #[test]
    fn native_l2_squeeze_does_not_seed_high_smoothing() {
        let mut pad = Tracker::new(&[], 1.0, 1.0, 32.0);
        pad.use_native_look();
        let start = Instant::now();
        for ms in (0..=64).step_by(4) {
            let at = start + Duration::from_millis(ms);
            let report = usb(if ms == 0 { 160 } else { 1 }, 0);
            let mut motion = pad.sample(&report, false, 1.0, at).unwrap();
            assert_eq!(motion.drain(at), [0.0; 2]);
        }
        let at = start + Duration::from_millis(68);
        let mut motion = pad.sample(&usb(2, 0), false, 1.0, at).unwrap();
        assert!(motion.drain(at)[1] > 0.0);
    }

    #[test]
    fn native_low_smoothing_keeps_a_brief_correction_between_frames() {
        for step in [1_u32, 4] {
            let mut pad = Tracker::new(&[], 2.5, 2.5, 8.0);
            pad.use_native_look();
            let start = Instant::now();
            let mut pending = None;
            let mut total = 0.0;
            for ms in (0_u32..=128).step_by(step as usize) {
                // A 4 ms pitch correction followed by rest, with alternating
                // one-count yaw noise outside the correction.
                let mut data = match ms {
                    1..=4 => usb(2, 0),
                    5..=12 if ms % (2 * step) == 0 => usb(0, 1),
                    5..=12 => usb(0, -1),
                    _ => usb(0, 0),
                };
                data[28..32].copy_from_slice(&(ms * 3000).to_le_bytes());
                let now = start + Duration::from_millis(u64::from(ms));
                Motion::record(&mut pending, pad.sample(&data, false, 1.0, now));
                if ms % 32 == 0 {
                    let [dx, dy] = pending.as_mut().unwrap().drain(now);
                    if ms == 32 {
                        assert!(dy.to_degrees() > 0.0012);
                    } else if ms == 128 {
                        assert_eq!([dx, dy], [0.0; 2]);
                    }
                    total += dy.to_degrees();
                    assert!(dx.to_degrees().abs() < 0.00001);
                }
            }
            assert!((total - 0.00125).abs() < 1e-7);
        }
    }

    #[test]
    fn release_silence_and_stale_samples_never_replay_motion() {
        let mut pad = Tracker::new(&[], 1.0, 1.0, 0.0);
        pad.use_native_look();
        let now = Instant::now();
        let later = now + Duration::from_millis(4);
        let mut pending = pad.sample(&usb(0, -160), false, 1.0, now);
        Motion::record(&mut pending, pad.sample(&usb(0, -160), false, 1.0, later));
        assert!(pending.unwrap().radians[0] > 0.0);
        assert_eq!(pending.unwrap().drain(later + MAX_AGE), [0.0; 2]);
        Motion::record(&mut pending, pad.sample(&usb(0, -160), false, 0.0, later));
        assert!(pending.is_none());
        let mut rest = pad.sample(&usb(0, -160), false, 1.0, later + MAX_AGE).unwrap();
        assert_eq!(rest.drain(later + MAX_AGE), [0.0; 2]);
    }

    #[test]
    fn usb_l2_hysteresis_and_release_are_per_pad() {
        let now = Instant::now();
        let data = usb(160, -320);
        let mut pad = Tracker::new(&[], 1.0, 1.0, 8.0);
        let mut other = Tracker::new(&[], 1.0, 1.0, 8.0);
        assert!(pad.sample(&data, false, 0.12, now).is_none());
        let motion = pad.sample(&data, false, 0.2, now).unwrap();
        assert!(motion.x > motion.y && motion.y > 0.0);
        assert!(pad.sample(&data, false, 0.12, now).is_some());
        assert!(other.sample(&data, false, 0.0, now).is_none());
        assert!(pad.sample(&data, false, 0.09, now).is_none());
        assert!(pad.sample(&usb(0, 0), false, 1.0, now).is_none());
    }

    #[test]
    fn calibration_corrects_bias_and_invalid_calibration_is_bounded() {
        let mut feature = [0; 41];
        feature[0] = 5;
        for (i, n) in [(1, 80_i16), (3, -120), (7, 1600), (9, -1600),
                       (11, 1600), (13, -1600), (19, 100), (21, 100)] {
            feature[i..i+2].copy_from_slice(&n.to_le_bytes());
        }
        let mut pad = Tracker::new(&feature, 1.0, 1.0, 0.0);
        let now = Instant::now();
        assert!(pad.sample(&usb(82, -121), false, 1.0, now).is_none());
        assert_eq!(pad.pitch.rate(240.0), 10.0);
        feature[7..11].fill(0);
        assert_eq!(Axis::from_feature(&feature, 0).rate(160.0), 10.0);
    }

    #[test]
    fn bluetooth_full_only_and_no_truncated_usb() {
        let now = Instant::now();
        let mut pad = Tracker::new(&[], 1.0, 1.0, 0.0);
        let data = usb(0, -160);
        let mut bt = [0; 78];
        bt[0] = 0x31;
        bt[2..65].copy_from_slice(&data[1..]);
        let usb_motion = pad.sample(&data, false, 1.0, now).unwrap();
        assert_eq!(pad.sample(&bt, true, 1.0, now).unwrap().x, usb_motion.x);
        assert!(pad.sample(&data, true, 1.0, now).is_none());
        assert!(pad.sample(&bt, false, 1.0, now).is_none());
        for len in 0..64 {
            assert!(pad.sample(&data[..len], false, 1.0, now).is_none());
        }
        assert!(pad.sample(&bt[..77], true, 1.0, now).is_none());
    }

    #[test]
    fn gain_inversion_blending_and_expiry() {
        let mut pad = Tracker::new(&[], 2.0, -1.0, 0.0);
        let now = Instant::now();
        let motion = pad.sample(&usb(320, -320), false, 1.0, now).unwrap();
        assert!((motion.x + 2.0 * motion.y).abs() < 0.0001);
        let (mut x, mut y) = (0.95, 0.5);
        motion.blend(now, &mut x, &mut y);
        assert_eq!(x, 1.0);
        assert_eq!(y, 0.5 + motion.y);
        let (mut x, mut y) = (0.25, -0.5);
        motion.blend(now + MAX_AGE, &mut x, &mut y);
        assert_eq!((x, y), (0.25, -0.5));
    }

    #[test]
    fn smoothing_resets_after_silence() {
        let now = Instant::now();
        let mut pad = Tracker::new(&[], 1.0, 1.0, 32.0);
        let first = pad.sample(&usb(0, -800), false, 1.0, now).unwrap();
        let next = now + Duration::from_millis(4);
        let second = pad.sample(&usb(0, 0), false, 1.0, next).unwrap();
        assert!(second.x > 0.0 && second.x < first.x);
        assert!(pad.sample(&usb(0, 0), false, 1.0, next + MAX_AGE).is_none());
    }
}

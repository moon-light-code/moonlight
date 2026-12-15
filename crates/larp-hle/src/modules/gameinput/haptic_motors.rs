//! DualSense haptics audio to host pad motors (pads without a DualSense):
//! continuous mapping with ERM compensation.
//!
//! - Grips: the mono haptics mix is split by frequency; the low band drives
//!   the left (heavy) grip and the high band the right (light) grip. A
//!   first-order rotor model (RenHDrum's Xbox One ERM constants, MIT,
//!   trzz1214/RenHDrum) estimates each rotor's speed and adds a start-up
//!   kick (overdrive) while a rotor is still stationary.
//! - Triggers: the previous continuous mapping, kept: the same side's
//!   stereo envelope plus the title's adaptive-trigger effect at the current
//!   trigger zone, max of the two, scaled down relative to the grips.
//!
//! `LARP_XBOX_HAPTIC=1` turns the translation on (off by default, also the
//! launcher's "Xbox vibration translation" toggle); `LARP_HAPTIC_MOTORS=0`
//! disables only the audio path while it is on.
//! Tuning: `LARP_HAPTIC_MOTOR_GAIN` (master, 1.0), `LARP_HAPTIC_GRIP_GAIN`
//! (default 1.0: extra drive for the two grips), `LARP_HAPTIC_TRIGGER_GAIN`
//! (default 0.5: trims the trigger motors' audio share and effects),
//! `LARP_HAPTIC_TRIGGER_SCALE` (default 0.3: audio share to the same side's
//! trigger), `LARP_HAPTIC_OVERDRIVE` (default 1.5, 1.0 = off),
//! `LARP_HAPTIC_FLOOR_DB` (-90), `LARP_HAPTIC_CEIL_DB` (0),
//! `LARP_HAPTIC_GAMMA` (1.6), `LARP_HAPTIC_SPLIT_HZ` (150) and the envelope
//! times `LARP_HAPTIC_GRIP_{ATTACK,RELEASE}_MS`,
//! `LARP_HAPTIC_TRIGGER_{ATTACK,RELEASE}_MS` (0 = no smoothing).
#![allow(dead_code)]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::Instant;

/// Levels older than this read as zero, so the motors stop if the mixer does.
const STALE_MS: u64 = 200;

/// Rotor time constants in microseconds, ported from RenHDrum (`rotor.rs`):
/// left grip is the heavy rotor, right grip lighter, triggers tiny.
const LG_TAU_UP_US: f32 = 85_000.0;
const LG_TAU_DOWN_US: f32 = 150_000.0;
const RG_TAU_UP_US: f32 = 50_000.0;
const RG_TAU_DOWN_US: f32 = 80_000.0;
const TRIG_TAU_UP_US: f32 = 20_000.0;
const TRIG_TAU_DOWN_US: f32 = 30_000.0;
const TAU_UP_US: [f32; 4] = [LG_TAU_UP_US, RG_TAU_UP_US, TRIG_TAU_UP_US, TRIG_TAU_UP_US];
const TAU_DOWN_US: [f32; 4] = [
    LG_TAU_DOWN_US,
    RG_TAU_DOWN_US,
    TRIG_TAU_DOWN_US,
    TRIG_TAU_DOWN_US,
];

static START: LazyLock<Instant> = LazyLock::new(Instant::now);
static LOGGED: AtomicBool = AtomicBool::new(false);

/// Parses a boolean switch word; `None` means the variable was unset or
/// unrecognized, so the caller's default applies.
fn switch_word(value: Option<&str>) -> Option<bool> {
    match value.map(str::trim) {
        Some("1" | "on" | "true" | "yes") => Some(true),
        Some("0" | "off" | "false" | "no") => Some(false),
        _ => None,
    }
}

fn env_switch(name: &str, default: bool) -> bool {
    switch_word(std::env::var(name).ok().as_deref()).unwrap_or(default)
}

/// Master switch for every DualSense-to-Xbox translation (`LARP_XBOX_HAPTIC`,
/// opt-in: off unless set truthy). When off the host pad only gets the
/// title's own rumble.
static MASTER: LazyLock<bool> = LazyLock::new(|| env_switch("LARP_XBOX_HAPTIC", false));

/// Audio-to-motors path switch while the master switch is on (on by default).
static ENABLED: LazyLock<bool> = LazyLock::new(|| env_switch("LARP_HAPTIC_MOTORS", true));

/// Gain and curve settings, read once.
#[derive(Clone, Copy, Debug)]
pub(super) struct Settings {
    pub gain: f32,
    /// Extra drive for the two grip motors (heavy ERMs need more).
    pub grip_gain: f32,
    /// Trim for the trigger motors (small, fast ERMs feel stronger).
    pub trigger_gain: f32,
    /// Share of the same side's audio envelope sent to the trigger motor.
    pub trigger_scale: f32,
    /// Kick multiplier for a stationary rotor (1.0 = no overdrive).
    pub overdrive: f32,
    pub floor_db: f32,
    pub ceil_db: f32,
    /// Perceptual curve applied to the mapped dB level.
    pub gamma: f32,
    /// Low/high split of the mono mix (left grip = low, right grip = high).
    pub split_hz: f32,
    /// Envelope attack/release times in milliseconds; 0 sends each frame's
    /// level straight through.
    pub grip_attack_ms: f32,
    pub grip_release_ms: f32,
    pub trigger_attack_ms: f32,
    pub trigger_release_ms: f32,
}

static SETTINGS: LazyLock<Settings> = LazyLock::new(|| {
    let number = |name: &str, default: f32| -> f32 {
        std::env::var(name)
            .ok()
            .and_then(|v| v.trim().parse::<f32>().ok())
            .filter(|v| v.is_finite())
            .unwrap_or(default)
    };
    let gain = number("LARP_HAPTIC_MOTOR_GAIN", 1.0).clamp(0.05, 1.0);
    let grip_gain = number("LARP_HAPTIC_GRIP_GAIN", 1.0).clamp(0.05, 1.0);
    let trigger_gain = number("LARP_HAPTIC_TRIGGER_GAIN", 0.5).clamp(0.05, 1.0);
    let trigger_scale = number("LARP_HAPTIC_TRIGGER_SCALE", 0.3).clamp(0.0, 1.0);
    let overdrive = number("LARP_HAPTIC_OVERDRIVE", 1.5).clamp(1.0, 2.5);
    let floor_db = number("LARP_HAPTIC_FLOOR_DB", -90.0).clamp(-90.0, -1.0);
    let ceil_db = number("LARP_HAPTIC_CEIL_DB", 0.0).clamp(floor_db + 1.0, 0.0);
    let gamma = number("LARP_HAPTIC_GAMMA", 1.6).clamp(0.2, 2.0);
    let split_hz = number("LARP_HAPTIC_SPLIT_HZ", 150.0).clamp(40.0, 600.0);
    let ms = |name: &str| number(name, 0.0).clamp(0.0, 500.0);
    Settings {
        gain,
        grip_gain,
        trigger_gain,
        trigger_scale,
        overdrive,
        floor_db,
        ceil_db,
        gamma,
        split_hz,
        grip_attack_ms: ms("LARP_HAPTIC_GRIP_ATTACK_MS"),
        grip_release_ms: ms("LARP_HAPTIC_GRIP_RELEASE_MS"),
        trigger_attack_ms: ms("LARP_HAPTIC_TRIGGER_ATTACK_MS"),
        trigger_release_ms: ms("LARP_HAPTIC_TRIGGER_RELEASE_MS"),
    }
});

/// Whether the master translation switch is on (env, default on).
pub(super) fn master_enabled() -> bool {
    *MASTER
}

/// Whether the audio-to-motors path is on (master switch and env).
pub(super) fn enabled() -> bool {
    master_enabled() && *ENABLED
}

pub(super) fn settings() -> Settings {
    *SETTINGS
}

/// Trim for the trigger motors and trigger effects.
pub(super) fn trigger_gain() -> f32 {
    SETTINGS.trigger_gain
}

fn now_us() -> i64 {
    START.elapsed().as_micros() as i64
}

/// First-order lag model of the four ERM rotors `[LG, RG, LT, RT]`.
#[derive(Clone, Copy, Debug, Default)]
struct RotorModel {
    omega: [f32; 4],
}

impl RotorModel {
    /// Advances the rotor speed estimates by `dt_us` under drive `u` (0..1).
    fn step(&mut self, dt_us: i64, u: [f32; 4]) {
        if dt_us <= 0 {
            return;
        }
        let dt = dt_us as f32;
        for i in 0..4 {
            let target = u[i].clamp(0.0, 1.0);
            let tau = if target >= self.omega[i] {
                TAU_UP_US[i]
            } else {
                TAU_DOWN_US[i]
            };
            // Sub-step if dt exceeds tau/4 so long gaps decay accurately.
            let steps = ((dt / (tau * 0.25)).ceil() as usize).clamp(1, 256);
            let sub_dt = dt / steps as f32;
            let alpha = (sub_dt / tau).clamp(0.0, 1.0);
            for _ in 0..steps {
                self.omega[i] = (self.omega[i] + alpha * (target - self.omega[i])).clamp(0.0, 1.0);
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Engine {
    /// Newest envelope levels `[low grip, high grip, left trigger, right trigger]`.
    input: [f32; 4],
    input_stamp_us: i64,
    rotor: RotorModel,
    last_tick_us: i64,
    /// Last drive sent to the rotor model (post-overdrive).
    last_drive: [f32; 4],
    /// Last four levels `[LG, RG, LT, RT]` as the pad got them.
    last_levels: [u16; 4],
}

impl Default for Engine {
    fn default() -> Self {
        Self {
            input: [0.0; 4],
            input_stamp_us: 0,
            rotor: RotorModel::default(),
            last_tick_us: 0,
            last_drive: [0.0; 4],
            last_levels: [0; 4],
        }
    }
}

static ENGINE: Mutex<Engine> = Mutex::new(Engine {
    input: [0.0; 4],
    input_stamp_us: 0,
    rotor: RotorModel { omega: [0.0; 4] },
    last_tick_us: 0,
    last_drive: [0.0; 4],
    last_levels: [0; 4],
});

fn level(value: f32) -> u16 {
    (value.clamp(0.0, 1.0) * f32::from(u16::MAX)).round() as u16
}

fn log_settings(settings: &Settings) {
    if !LOGGED.swap(true, Ordering::AcqRel) {
        tracing::info!(
            gain = format_args!("{:.2}", settings.gain),
            grip_gain = format_args!("{:.2}", settings.grip_gain),
            trigger_gain = format_args!("{:.2}", settings.trigger_gain),
            trigger_scale = format_args!("{:.2}", settings.trigger_scale),
            overdrive = format_args!("{:.2}", settings.overdrive),
            gamma = format_args!("{:.2}", settings.gamma),
            split_hz = format_args!("{:.0}", settings.split_hz),
            floor_db = format_args!("{:.1}", settings.floor_db),
            ceil_db = format_args!("{:.1}", settings.ceil_db),
            "haptics motors: low/high bands to grips, audio+effects to triggers, rotor overdrive"
        );
    }
}

/// Publishes one mixer frame's four envelope levels: `[low grip, high grip,
/// left trigger audio, right trigger audio]`.
pub(super) fn publish(low_grip: f32, high_grip: f32, trigger_left: f32, trigger_right: f32) {
    if !enabled() {
        return;
    }
    let settings = settings();
    log_settings(&settings);
    let clean = |v: f32| if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
    let mut engine = ENGINE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    engine.input = [
        clean(low_grip),
        clean(high_grip),
        clean(trigger_left),
        clean(trigger_right),
    ];
    engine.input_stamp_us = now_us();
}

/// Grip target drive before rotor compensation.
fn grip_drive(level: f32, gain: f32, grip_gain: f32) -> f32 {
    (level.clamp(0.0, 1.0) * gain * grip_gain).clamp(0.0, 1.0)
}

/// Trigger target drive from the same-side audio envelope.
fn trigger_audio_drive(level: f32, gain: f32, trigger_scale: f32, trigger_gain: f32) -> f32 {
    (level.clamp(0.0, 1.0) * gain * trigger_scale * trigger_gain).clamp(0.0, 1.0)
}

/// Extra start-up kick for a rotor that is not yet at speed: towards
/// `target * overdrive` while stationary, tapering to `target` at speed.
fn overdrive_drive(target: f32, omega: f32, overdrive: f32) -> f32 {
    let target = target.clamp(0.0, 1.0);
    let kick = (target * overdrive.clamp(1.0, 2.5)).clamp(0.0, 1.0);
    let boost = if kick > 1e-4 {
        (1.0 - omega.clamp(0.0, 1.0) / kick).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (target + (kick - target).max(0.0) * boost).clamp(0.0, 1.0)
}

/// Advances the rotor model and returns the newest four motor levels
/// `[left grip, right grip, left trigger, right trigger]`. `fx_drive` is the
/// title's adaptive-trigger effect drive per trigger (already scaled).
/// Called from the host pad thread every tick (~1 ms).
pub(super) fn tick(fx_drive: [f32; 2]) -> [u16; 4] {
    if !master_enabled() {
        return [0; 4];
    }
    let settings = settings();
    log_settings(&settings);
    let now = now_us();
    let mut engine = ENGINE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);

    // 1. Advance the rotor speed estimates with the previous drives.
    if engine.last_tick_us != 0 {
        let dt = now.saturating_sub(engine.last_tick_us);
        let previous = engine.last_drive;
        engine.rotor.step(dt, previous);
    }
    engine.last_tick_us = now;

    // 2. Continuous targets: grips from the low/high bands, triggers from the
    //    same side's audio share and the title's trigger effect (max).
    let fresh = *ENABLED
        && engine.input_stamp_us != 0
        && now.saturating_sub(engine.input_stamp_us) <= (STALE_MS * 1000) as i64;
    let input = if fresh { engine.input } else { [0.0; 4] };
    let grip = |level: f32| grip_drive(level, settings.gain, settings.grip_gain);
    let trigger_audio = |level: f32| {
        trigger_audio_drive(level, settings.gain, settings.trigger_scale, settings.trigger_gain)
    };
    let fx = |value: f32| if value.is_finite() { value.clamp(0.0, 1.0) } else { 0.0 };
    let base = [
        grip(input[0]),
        grip(input[1]),
        trigger_audio(input[2]).max(fx(fx_drive[0])),
        trigger_audio(input[3]).max(fx(fx_drive[1])),
    ];

    // 3. Rotor compensation: a slow rotor gets an extra start-up kick towards
    //    `target * overdrive`; the faster it already spins the less it gets.
    let mut drive = [0.0f32; 4];
    for i in 0..4 {
        drive[i] = overdrive_drive(base[i], engine.rotor.omega[i], settings.overdrive);
    }

    engine.last_drive = drive;
    engine.last_levels = drive.map(level);
    engine.last_levels
}

/// The newest four motor levels `[left grip, right grip, left trigger, right
/// trigger]`, or zeros when disabled or cleared.
pub(super) fn current() -> [u16; 4] {
    if !master_enabled() {
        return [0; 4];
    }
    let engine = ENGINE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    engine.last_levels
}

/// Stops the motors at once (shutdown, mute).
pub(super) fn clear() {
    let mut engine = ENGINE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    *engine = Engine::default();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switches_parse_words_and_default_off_for_the_master() {
        assert_eq!(switch_word(Some("1")), Some(true));
        assert_eq!(switch_word(Some(" on ")), Some(true));
        assert_eq!(switch_word(Some("true")), Some(true));
        assert_eq!(switch_word(Some("yes")), Some(true));
        assert_eq!(switch_word(Some("0")), Some(false));
        assert_eq!(switch_word(Some("off")), Some(false));
        assert_eq!(switch_word(Some("false")), Some(false));
        assert_eq!(switch_word(Some("no")), Some(false));
        assert_eq!(switch_word(Some("maybe")), None);
        assert_eq!(switch_word(None), None);
        // Unset variables take the caller's default: off for the master
        // switch (opt-in), on for the audio path.
        assert!(!env_switch("LARP_TEST_UNSET_MASTER_SWITCH", false));
        assert!(env_switch("LARP_TEST_UNSET_AUDIO_SWITCH", true));
    }

    #[test]
    fn grip_and_trigger_drives_scale_and_clamp() {
        assert_eq!(grip_drive(0.5, 1.0, 1.0), 0.5);
        assert_eq!(grip_drive(0.5, 1.0, 0.5), 0.25);
        assert_eq!(grip_drive(0.8, 1.0, 1.0), 0.8);
        assert_eq!(grip_drive(1.0, 1.0, 1.0), 1.0);
        assert_eq!(grip_drive(-0.5, 1.0, 1.0), 0.0);
        assert_eq!(trigger_audio_drive(1.0, 1.0, 0.3, 0.5), 0.15);
        assert_eq!(trigger_audio_drive(0.5, 1.0, 0.3, 0.5), 0.075);
        assert_eq!(trigger_audio_drive(0.5, 1.0, 0.0, 0.5), 0.0);
    }

    #[test]
    fn overdrive_kicks_only_a_stationary_rotor() {
        // Stationary: target + (kick - target) = target * overdrive, clamped.
        assert!((overdrive_drive(0.5, 0.0, 1.5) - 0.75).abs() < 1e-6);
        // At the kick speed the boost is gone.
        assert!((overdrive_drive(0.5, 0.75, 1.5) - 0.5).abs() < 1e-6);
        // Half way: halfway between target and kick.
        assert!((overdrive_drive(0.5, 0.375, 1.5) - 0.625).abs() < 1e-6);
        // 1.0 overdrive disables the kick entirely.
        assert!((overdrive_drive(0.5, 0.0, 1.0) - 0.5).abs() < 1e-6);
        // Overdrive never exceeds full power and zero stays zero.
        assert!((overdrive_drive(0.9, 0.0, 2.0) - 1.0).abs() < 1e-6);
        assert_eq!(overdrive_drive(0.0, 0.0, 1.5), 0.0);
    }

    #[test]
    fn rotor_heavy_grip_spins_slower_than_trigger_and_coasts_down() {
        let mut rotor = RotorModel::default();
        for _ in 0..5 {
            rotor.step(10_000, [1.0; 4]);
        }
        assert!(rotor.omega[0] < rotor.omega[1]);
        assert!(rotor.omega[1] < rotor.omega[2]);
        for _ in 0..50 {
            rotor.step(10_000, [0.0; 4]);
        }
        for w in rotor.omega {
            assert!(w < 0.05, "expected near zero after 500 ms, got {w}");
        }
    }
}

//! Host pad trigger effects: the title's adaptive-trigger effect objects for
//! L2/R2, kept as per-zone motor strengths for pads without a DualSense.
//! Zones 0-9 are equal parts of trigger travel, strength 0-8 each.
//!
//! `LARP_TRIGGER_FX=0` disables it (on by default in this test build);
//! `LARP_TRIGGER_FX` (default on), `LARP_TRIGGER_FX_GAIN` (default 0.5)
//! scales the drive, and the shared
//! `LARP_HAPTIC_TRIGGER_GAIN` (default 0.5) trims the trigger motors overall.
#![allow(dead_code)]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex};

static ENABLED: LazyLock<bool> = LazyLock::new(|| {
    !matches!(
        std::env::var("LARP_TRIGGER_FX").ok().as_deref().map(str::trim),
        Some("0" | "off" | "false" | "no")
    )
});

static GAIN: LazyLock<f32> = LazyLock::new(|| {
    std::env::var("LARP_TRIGGER_FX_GAIN")
        .ok()
        .and_then(|v| v.trim().parse::<f32>().ok())
        .filter(|v| v.is_finite())
        .unwrap_or(0.5)
        .clamp(0.05, 2.0)
});

static LOGGED: AtomicBool = AtomicBool::new(false);

/// One trigger's effect: per-zone strength and whether it is a vibration
/// effect (vibrations map stronger than resistance effects).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct ZoneSet {
    pub zones: [u8; 10],
    pub vibration: bool,
}

/// Per-trigger effects.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Zones {
    pub left: ZoneSet,
    pub right: ZoneSet,
}

static ZONES: Mutex<Zones> = Mutex::new(Zones {
    left: ZoneSet {
        zones: [0; 10],
        vibration: false,
    },
    right: ZoneSet {
        zones: [0; 10],
        vibration: false,
    },
});

pub(super) fn enabled() -> bool {
    super::haptic_motors::master_enabled() && *ENABLED
}

/// Replaces one trigger's effect (from a new title effect object).
pub(super) fn set(left: bool, zones: [u8; 10], vibration: bool) {
    if !enabled() {
        return;
    }
    let mut current = ZONES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let next = ZoneSet { zones, vibration };
    if left {
        current.left = next;
    } else {
        current.right = next;
    }
    if !LOGGED.swap(true, Ordering::AcqRel) {
        tracing::info!(
            gain = format_args!("{:.2}", *GAIN),
            trigger_gain = format_args!("{:.2}", super::haptic_motors::trigger_gain()),
            left = ?current.left,
            right = ?current.right,
            "trigger fx: title trigger effects to host trigger motors (LARP_TRIGGER_FX, LARP_TRIGGER_FX_GAIN)"
        );
    }
}

/// Drops both triggers' effects (mute, release, shutdown).
pub(super) fn clear() {
    *ZONES.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Zones::default();
}

pub(super) fn snapshot() -> Zones {
    *ZONES.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Motor drive (0..1) for one trigger at normalized travel `position` (0 at
/// rest, 1 fully pressed): zero at rest, else linear in the zone's strength
/// 1-8, scaled down for resistance effects and up for vibration effects.
pub(super) fn drive(zones: &Zones, left: bool, position: f32) -> f32 {
    if !enabled() {
        return 0.0;
    }
    let side = if left { &zones.left } else { &zones.right };
    let gain = *GAIN * super::haptic_motors::trigger_gain();
    zone_drive(side, position, gain)
}

/// Pure zone mapping for one trigger: selected by travel, linear in the
/// zone's 1-8 strength, scaled down for resistance and up for vibration.
fn zone_drive(side: &ZoneSet, position: f32, gain: f32) -> f32 {
    if !position.is_finite() || position <= 0.02 {
        return 0.0;
    }
    let zone = ((position.clamp(0.0, 0.999) * 10.0) as usize).min(9);
    let strength = side.zones[zone];
    if strength == 0 {
        return 0.0;
    }
    let scale = if side.vibration { 0.9 } else { 0.5 };
    (f32::from(strength.min(8)) / 8.0 * scale * gain).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn side(zones: [u8; 10], vibration: bool) -> ZoneSet {
        ZoneSet { zones, vibration }
    }

    #[test]
    fn zones_follow_travel_strength_and_effect_type() {
        let resistance = side([2, 0, 0, 4, 0, 0, 0, 0, 0, 8], false);
        assert_eq!(zone_drive(&resistance, 0.02, 1.0), 0.0);
        assert_eq!(zone_drive(&resistance, f32::NAN, 1.0), 0.0);
        assert_eq!(zone_drive(&resistance, -1.0, 1.0), 0.0);
        // Zone 0 strength 2 at 2/8 of the resistance scale.
        assert!((zone_drive(&resistance, 0.05, 1.0) - 0.125).abs() < 1e-6);
        // Zero-strength zone stays silent even while pressed.
        assert_eq!(zone_drive(&resistance, 0.15, 1.0), 0.0);
        // Zone 3 strength 4 at 4/8 * 0.5.
        assert!((zone_drive(&resistance, 0.35, 1.0) - 0.25).abs() < 1e-6);
        // Zone 9 strength 8 at the full resistance scale; position clamps.
        assert!((zone_drive(&resistance, 0.95, 1.0) - 0.5).abs() < 1e-6);
        assert!((zone_drive(&resistance, 5.0, 1.0) - 0.5).abs() < 1e-6);
        // Vibration effects use the higher 0.9 scale and clamp at full power.
        let vibration = side([8, 8, 0, 0, 0, 0, 0, 0, 0, 0], true);
        assert!((zone_drive(&vibration, 0.05, 1.0) - 0.9).abs() < 1e-6);
        assert_eq!(zone_drive(&vibration, 0.05, 2.0), 1.0);
    }
}

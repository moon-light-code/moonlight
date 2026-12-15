//! Stage-0 feedback probe: read-only logging of what the title sends for
//! controller feedback, with or without a PlayStation pad connected.
//!
//! Opt-in diagnostics: enabled only when `LARP_PAD_PROBE=1` (`on`/`true`/
//! `yes`). Logs at `info`, rate-limited, with the subject `pad probe:`. It
//! changes no behaviour: rumble requests, the title's trigger effect lists
//! and the PadHaptics audio frames are only read and counted.
#![allow(dead_code)]

use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

/// Summary cadence for rumble requests and effect lists.
const PERIOD: Duration = Duration::from_secs(5);
/// While trigger levels are nonzero, the longest gap between two lines.
const TRIGGER_PERIOD: Duration = Duration::from_millis(500);
/// Fastest two trigger-level lines or two trigger-effect lines may follow.
const BURST: Duration = Duration::from_millis(100);
/// Haptics audio summary cadence.
const HAPTICS_PERIOD: Duration = Duration::from_secs(2);
/// The title's mapped image bound, as in `playstation.rs`.
const IMAGE_MAX: usize = 0xb06c200;
/// Samples per channel in a mixer frame, as in `haptics.rs`.
const FRAME: usize = 256;
/// In a mixer group: channel buffer pointers and channel count.
const GROUP_BUFFERS: usize = 0x670;
const GROUP_CHANNELS: usize = 0x7d0;

static ENABLED: LazyLock<bool> = LazyLock::new(|| {
    matches!(
        std::env::var("LARP_PAD_PROBE").ok().as_deref().map(str::trim),
        Some("1" | "on" | "true" | "yes")
    )
});

pub(super) fn enabled() -> bool {
    *ENABLED
}

fn quantize(level: f32) -> u16 {
    (level.clamp(0.0, 1.0) * 50.0).round() as u16
}

struct RumbleState {
    calls: u64,
    trigger_calls: u64,
    max: [f32; 4],
    started: Option<Instant>,
    last_periodic: Option<Instant>,
    last_trigger: Option<Instant>,
    last_trigger_key: (u16, u16),
    last_ds: Option<bool>,
}

static RUMBLE: Mutex<Option<RumbleState>> = Mutex::new(None);

/// Records one `SetRumble(low, high, left_trigger, right_trigger)` request
/// from the title, before any filter or mute is applied.
pub(super) fn rumble(low: f32, high: f32, left_trigger: f32, right_trigger: f32, ds_active: bool) {
    if !enabled() {
        return;
    }
    let now = Instant::now();
    let mut guard = RUMBLE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let state = guard.get_or_insert_with(|| RumbleState {
        calls: 0,
        trigger_calls: 0,
        max: [0.0; 4],
        started: Some(now),
        last_periodic: None,
        last_trigger: None,
        last_trigger_key: (0, 0),
        last_ds: None,
    });
    state.calls += 1;
    for (max, value) in state.max.iter_mut().zip([low, high, left_trigger, right_trigger]) {
        if value.is_finite() && value > *max {
            *max = value;
        }
    }
    let nonzero_trigger = left_trigger > 0.004 || right_trigger > 0.004;
    if nonzero_trigger {
        state.trigger_calls += 1;
    }
    let first = state.calls == 1;
    if first {
        tracing::info!(
            low = format_args!("{low:.3}"),
            high = format_args!("{high:.3}"),
            left_trigger = format_args!("{left_trigger:.3}"),
            right_trigger = format_args!("{right_trigger:.3}"),
            ds_active,
            "pad probe: first rumble request"
        );
    }
    if state.last_ds != Some(ds_active) {
        state.last_ds = Some(ds_active);
        if !first {
            tracing::info!(
                ds_active,
                calls = state.calls,
                "pad probe: rumble path changed (DualSense feedback active or not)"
            );
        }
    }
    if nonzero_trigger {
        let key = (quantize(left_trigger), quantize(right_trigger));
        let changed = key != state.last_trigger_key;
        let fast = state.last_trigger.is_none_or(|t| now.duration_since(t) >= BURST);
        let due = state.last_trigger.is_none_or(|t| now.duration_since(t) >= TRIGGER_PERIOD);
        if (changed && fast) || due {
            tracing::info!(
                low = format_args!("{low:.3}"),
                high = format_args!("{high:.3}"),
                left_trigger = format_args!("{left_trigger:.3}"),
                right_trigger = format_args!("{right_trigger:.3}"),
                ds_active,
                "pad probe: trigger levels nonzero"
            );
            state.last_trigger = Some(now);
            state.last_trigger_key = key;
        }
    }
    if state.last_periodic.is_none_or(|t| now.duration_since(t) >= PERIOD) {
        let over = state.started.map(|s| now.duration_since(s).as_secs_f32()).unwrap_or(0.0);
        tracing::info!(
            over_s = format_args!("{over:.1}"),
            calls = state.calls,
            trigger_nonzero_calls = state.trigger_calls,
            max_low = format_args!("{:.3}", state.max[0]),
            max_high = format_args!("{:.3}", state.max[1]),
            max_left_trigger = format_args!("{:.3}", state.max[2]),
            max_right_trigger = format_args!("{:.3}", state.max[3]),
            ds_active,
            "pad probe: rumble summary"
        );
        state.last_periodic = Some(now);
    }
}

struct EffectsState {
    calls: u64,
    objects: u64,
    targets: [u64; 5],
    parsed_trigger: u64,
    started: Option<Instant>,
    last_periodic: Option<Instant>,
    last_line: Option<Instant>,
    last_ds: Option<bool>,
}

static EFFECTS: Mutex<Option<EffectsState>> = Mutex::new(None);

fn target_name(target: u32) -> &'static str {
    match target {
        0 => "left motor",
        1 => "right motor",
        2 => "L2 trigger",
        3 => "R2 trigger",
        4 => "lightbar",
        _ => "other",
    }
}

/// Reads one effect list the title hands to its pad apply step, whether or
/// not a PlayStation pad is connected. Mirrors the pointer checks of
/// `playstation::capture`; only logs.
///
/// # Safety
/// `base` is the mapped image base and `list` is the title's list pointer
/// as passed to its pad apply function.
#[cfg(windows)]
pub(super) unsafe fn effects(base: usize, list: *const std::ffi::c_void) {
    if !enabled() {
        return;
    }
    let ds_active = super::playstation::enabled();
    let now = Instant::now();
    let in_image = |address: usize, size: usize| {
        address >= base && address.saturating_add(size) <= base.saturating_add(IMAGE_MAX)
    };
    let mut listed = Vec::new();
    let mut objects_seen = 0u64;
    let mut targets = [0u64; 5];
    let mut nonempty_trigger = 0u64;
    if !list.is_null() {
        // SAFETY: the title passes `{ pointer, count }` as its list.
        let objects = unsafe { std::ptr::read_unaligned(list.cast::<*const *const std::ffi::c_void>()) };
        let count = unsafe { std::ptr::read_unaligned((list as *const u8).add(8).cast::<u32>()) };
        if !objects.is_null() && count > 0 && count <= 64 {
            for index in 0..count as usize {
                // SAFETY: checked pointer array.
                let object = unsafe { std::ptr::read_unaligned(objects.add(index)) };
                if object.is_null() {
                    continue;
                }
                // SAFETY: the object starts with its vtable.
                let vtable = unsafe { std::ptr::read_unaligned(object.cast::<usize>()) };
                if !in_image(vtable, 16) {
                    continue;
                }
                // SAFETY: the type getter is the object's second vtable method.
                let getter = unsafe { std::ptr::read_unaligned((vtable as *const usize).add(1)) };
                if !in_image(getter, 1) {
                    continue;
                }
                let getter: unsafe extern "system" fn(*const std::ffi::c_void) -> i32 =
                    unsafe { std::mem::transmute(getter) };
                // SAFETY: a method of this object's vtable.
                let ty = unsafe { getter(object) };
                // SAFETY: target at +8, values from +0x10.
                let target = unsafe { std::ptr::read_unaligned((object as *const u8).add(8).cast::<u32>()) };
                let values = unsafe { std::ptr::read_unaligned((object as *const u8).add(0x10).cast::<[u8; 16]>()) };
                objects_seen += 1;
                if let Some(slot) = targets.get_mut(target as usize) {
                    *slot += 1;
                }
                let trigger_values_nonzero = values.iter().any(|&b| b != 0);
                if (target == 2 || target == 3) && trigger_values_nonzero {
                    nonempty_trigger += 1;
                }
                if listed.len() < 8 {
                    listed.push(format!(
                        "#{index} type={ty} target={target}({}) values={:02x?}",
                        target_name(target),
                        &values[..10]
                    ));
                }
            }
        }
    }
    let mut guard = EFFECTS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let state = guard.get_or_insert_with(|| EffectsState {
        calls: 0,
        objects: 0,
        targets: [0; 5],
        parsed_trigger: 0,
        started: Some(now),
        last_periodic: None,
        last_line: None,
        last_ds: None,
    });
    state.calls += 1;
    state.objects += objects_seen;
    for (all, seen) in state.targets.iter_mut().zip(targets) {
        *all += seen;
    }
    state.parsed_trigger += nonempty_trigger;
    let first = state.calls == 1;
    if first {
        tracing::info!(
            objects = objects_seen,
            listed = ?listed,
            ds_active,
            "pad probe: first effect list"
        );
    }
    if state.last_ds != Some(ds_active) {
        state.last_ds = Some(ds_active);
        if !first {
            tracing::info!(ds_active, calls = state.calls, "pad probe: effect capture path changed");
        }
    }
    if nonempty_trigger > 0 {
        let fast = state.last_line.is_none_or(|t| now.duration_since(t) >= BURST);
        if fast || first {
            tracing::info!(
                calls = state.calls,
                trigger_effects = nonempty_trigger,
                listed = ?listed,
                ds_active,
                "pad probe: trigger effect list nonzero"
            );
            state.last_line = Some(now);
        }
    }
    if state.last_periodic.is_none_or(|t| now.duration_since(t) >= PERIOD) {
        let over = state.started.map(|s| now.duration_since(s).as_secs_f32()).unwrap_or(0.0);
        tracing::info!(
            over_s = format_args!("{over:.1}"),
            calls = state.calls,
            objects = state.objects,
            target_left_motor = state.targets[0],
            target_right_motor = state.targets[1],
            target_l2 = state.targets[2],
            target_r2 = state.targets[3],
            target_lightbar = state.targets[4],
            trigger_effects_nonzero = state.parsed_trigger,
            ds_active,
            "pad probe: effect summary"
        );
        state.last_periodic = Some(now);
    }
}

struct HapticsState {
    frames: u64,
    nonzero: u64,
    peak: f32,
    started: Option<Instant>,
    last_periodic: Option<Instant>,
}

static HAPTICS: Mutex<Option<HapticsState>> = Mutex::new(None);

/// Samples one PadHaptics mixer frame (both channels, before gain) without
/// touching the ring or the player. Logs a summary every couple of seconds.
///
/// # Safety
/// `group` is the title's PadHaptics group during its output step.
pub(super) unsafe fn haptics_frame(group: usize) {
    if !enabled() {
        return;
    }
    // SAFETY: fields of the title's group; its buffers hold FRAME floats each.
    let (channels, left, right) = unsafe {
        let channels = std::ptr::read_volatile((group + GROUP_CHANNELS) as *const u32) as usize;
        let buffers = (group + GROUP_BUFFERS) as *const *const f32;
        if channels == 0 || buffers.is_null() {
            return;
        }
        let left = *buffers;
        let right = if channels >= 2 { *buffers.add(1) } else { left };
        (channels, left, right)
    };
    if left.is_null() || right.is_null() {
        return;
    }
    // SAFETY: the group's two channel buffers, FRAME floats each.
    let (peak_left, peak_right) = unsafe {
        let left = std::slice::from_raw_parts(left, FRAME);
        let right = std::slice::from_raw_parts(right, FRAME);
        let peak = |data: &[f32]| {
            data.iter()
                .filter(|v| v.is_finite())
                .fold(0.0f32, |max, v| max.max(v.abs()))
        };
        (peak(left), peak(right))
    };
    let peak = peak_left.max(peak_right);
    let now = Instant::now();
    let mut guard = HAPTICS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let state = guard.get_or_insert_with(|| HapticsState {
        frames: 0,
        nonzero: 0,
        peak: 0.0,
        started: Some(now),
        last_periodic: None,
    });
    state.frames += 1;
    if peak > 1e-6 {
        state.nonzero += 1;
        state.peak = state.peak.max(peak);
    }
    if state.last_periodic.is_none_or(|t| now.duration_since(t) >= HAPTICS_PERIOD) {
        let over = state.started.map(|s| now.duration_since(s).as_secs_f32()).unwrap_or(0.0);
        let motor = super::haptic_motors::current();
        let scale = f32::from(u16::MAX);
        let fx = super::trigger_effects::snapshot();
        tracing::info!(
            over_s = format_args!("{over:.1}"),
            frames = state.frames,
            nonzero_frames = state.nonzero,
            peak_db = format_args!("{:.1}", 20.0 * state.peak.max(1e-9).log10()),
            channels,
            motor_grip_l = f32::from(motor[0]) / scale,
            motor_grip_r = f32::from(motor[1]) / scale,
            motor_trigger_l = f32::from(motor[2]) / scale,
            motor_trigger_r = f32::from(motor[3]) / scale,
            fx_l2_peak = fx.left.zones.iter().copied().max().unwrap_or(0),
            fx_r2_peak = fx.right.zones.iter().copied().max().unwrap_or(0),
            ds_active = super::playstation::enabled(),
            "pad probe: haptics audio"
        );
        state.frames = 0;
        state.nonzero = 0;
        state.peak = 0.0;
        state.last_periodic = Some(now);
    }
}

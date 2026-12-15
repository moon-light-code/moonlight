//! Steam Controller 2026 input mapping, independent of SDL and Windows.
//!
//! SDL owns device discovery and sampling. This module turns SDL's normalized
//! touchpad and sensor samples into the existing gamepad state, relative camera
//! deltas, and semantic finite haptic events. The SDL thread translates those
//! events into the narrowly allowlisted Triton pad-tick output report.

use std::time::Duration;

use super::{A, B, DOWN, LEFT, LEFT_SHOULDER, LEFT_STICK, MENU, PadState, RIGHT, RIGHT_SHOULDER, RIGHT_STICK, UP, VIEW, X, Y};

const MOUSE_COUNTS_PER_RADIAN: f32 = 1.0 / 0.0015;
const GYRO_MIN_SAMPLE: Duration = Duration::from_micros(3_500);
const GYRO_MAX_GAP: Duration = Duration::from_millis(35);
const TRACKPAD_MAX_STEP: f32 = 0.25;
const DIRECTION_HYSTERESIS: f32 = 0.08;
// Triton 0x82 command gains are limited to -23..=24 dB. These defaults
// follow the observed Steam profile: -3 dB for ticks and -14 dB for clicks.
const HAPTIC_COMMAND_TICK: u8 = 0x01;
const HAPTIC_COMMAND_CLICK: u8 = 0x02;
const HAPTIC_CLICK_GAIN_DB: i8 = -14;
const HAPTIC_RELEASE_GAIN_DB: i8 = -14;
const HAPTIC_SUBTLE_GAIN_DB: i8 = -3;
const SLIDE_HAPTIC_DISTANCE: f32 = 0.006;
const SLIDE_HAPTIC_INTERVAL_TICKS: u64 = 80;

pub(super) fn enabled() -> bool {
    env_bool("LARP_STEAM_CONTROLLER", false)
}

/// Match only the first-stage USB/Puck Triton devices. Bluetooth remains
/// intentionally excluded until its transport and button mapping are validated.
pub(super) fn is_device(vendor: u16, product: u16) -> bool {
    vendor == 0x28DE && matches!(product, 0x1302 | 0x1304 | 0x1305)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LeftMode {
    Dpad,
    Analog,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LeftAlgorithm {
    Hybrid,
    Absolute,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PaddleAction {
    None,
    Gyro,
    Button(u32),
}

impl PaddleAction {
    fn parse(value: Option<String>) -> Self {
        match value.as_deref().unwrap_or("none").trim().to_ascii_lowercase().as_str() {
            "gyro" => Self::Gyro,
            "a" => Self::Button(A),
            "b" => Self::Button(B),
            "x" => Self::Button(X),
            "y" => Self::Button(Y),
            "lb" => Self::Button(LEFT_SHOULDER),
            "rb" => Self::Button(RIGHT_SHOULDER),
            "view" => Self::Button(VIEW),
            "menu" => Self::Button(MENU),
            "ls" => Self::Button(LEFT_STICK),
            "rs" => Self::Button(RIGHT_STICK),
            _ => Self::None,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Settings {
    pub enabled: bool,
    left_enabled: bool,
    left_mode: LeftMode,
    left_algorithm: LeftAlgorithm,
    left_sensitivity: f32,
    left_deadzone: f32,
    right_enabled: bool,
    right_sensitivity: f32,
    haptics_enabled: bool,
    left_haptics_enabled: bool,
    right_haptics_enabled: bool,
    gyro_enabled: bool,
    gyro_sensitivity: f32,
    gyro_deadzone: f32,
    gyro_invert_x: bool,
    gyro_invert_y: bool,
    gyro_on_right_pad: bool,
    gyro_on_right_stick: bool,
    paddles: [PaddleAction; 4],
}

impl Settings {
    pub fn from_env() -> Self {
        Self {
            enabled: enabled(),
            left_enabled: env_bool("LARP_STEAM_LEFT_ENABLED", true),
            left_mode: match env_string("LARP_STEAM_LEFT_MODE").as_deref() {
                Some("analog") => LeftMode::Analog,
                _ => LeftMode::Dpad,
            },
            left_algorithm: match env_string("LARP_STEAM_LEFT_ALGORITHM").as_deref() {
                Some("absolute") => LeftAlgorithm::Absolute,
                _ => LeftAlgorithm::Hybrid,
            },
            left_sensitivity: env_float("LARP_STEAM_LEFT_SENSITIVITY", 1.0, 0.1, 3.0),
            left_deadzone: env_float("LARP_STEAM_LEFT_DEADZONE", 0.10, 0.0, 0.5),
            right_enabled: env_bool("LARP_STEAM_RIGHT_ENABLED", true),
            right_sensitivity: env_float("LARP_STEAM_RIGHT_SENSITIVITY", 1400.0, 100.0, 6000.0),
            haptics_enabled: env_bool("LARP_STEAM_HAPTICS", true),
            left_haptics_enabled: env_bool("LARP_STEAM_LEFT_HAPTICS", true),
            right_haptics_enabled: env_bool("LARP_STEAM_RIGHT_HAPTICS", true),
            gyro_enabled: env_bool("LARP_STEAM_GYRO_ENABLED", true),
            gyro_sensitivity: env_float("LARP_STEAM_GYRO_SENSITIVITY", 1.0, 0.05, 5.0),
            gyro_deadzone: env_float("LARP_STEAM_GYRO_DEADZONE", 0.025, 0.0, 0.5),
            gyro_invert_x: env_bool("LARP_STEAM_GYRO_INVERT_X", false),
            gyro_invert_y: env_bool("LARP_STEAM_GYRO_INVERT_Y", false),
            gyro_on_right_pad: env_bool("LARP_STEAM_GYRO_RIGHT_PAD", true),
            gyro_on_right_stick: env_bool("LARP_STEAM_GYRO_RIGHT_STICK", true),
            paddles: [
                PaddleAction::parse(env_string("LARP_STEAM_PADDLE_LEFT_TOP")),
                PaddleAction::parse(env_string("LARP_STEAM_PADDLE_LEFT_BOTTOM")),
                PaddleAction::parse(env_string("LARP_STEAM_PADDLE_RIGHT_TOP")),
                PaddleAction::parse(env_string("LARP_STEAM_PADDLE_RIGHT_BOTTOM")),
            ],
        }
    }

    pub fn gyro_enabled(&self) -> bool {
        self.enabled && self.gyro_enabled
    }

    pub fn haptics_enabled(&self) -> bool {
        self.enabled && self.haptics_enabled
            && (self.left_haptics_enabled || self.right_haptics_enabled)
    }
}

fn env_string(key: &str) -> Option<String> {
    std::env::var(key).ok()
}

fn env_bool(key: &str, default: bool) -> bool {
    match env_string(key).as_deref().map(str::trim).map(str::to_ascii_lowercase).as_deref() {
        Some("1" | "true" | "yes" | "on") => true,
        Some("0" | "false" | "no" | "off") => false,
        _ => default,
    }
}

fn env_float(key: &str, default: f32, min: f32, max: f32) -> f32 {
    env_string(key)
        .and_then(|value| value.trim().parse::<f32>().ok())
        .filter(|value| value.is_finite())
        .unwrap_or(default)
        .clamp(min, max)
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Touch {
    pub down: bool,
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Input {
    pub left: Touch,
    pub right: Touch,
    pub left_click: bool,
    pub right_stick_touch: bool,
    /// SDL reports radians per second in the controller's sensor axes.
    pub gyro: [f32; 3],
    pub gyro_valid: bool,
    pub gyro_timestamp_ns: u64,
    /// Left upper, left lower, right upper, right lower.
    pub paddles: [bool; 4],
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct HapticEffect {
    pub command: u8,
    pub gain_db: i8,
}

impl HapticEffect {
    const fn tick(gain_db: i8) -> Self {
        Self { command: HAPTIC_COMMAND_TICK, gain_db }
    }

    const fn click(gain_db: i8) -> Self {
        Self { command: HAPTIC_COMMAND_CLICK, gain_db }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Haptics {
    /// Finite effect for the left touchpad; None means no event.
    pub left: Option<HapticEffect>,
    /// Finite effect for the right touchpad; None means no event.
    pub right: Option<HapticEffect>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Output {
    pub pad: PadState,
    pub mouse_delta: [i32; 2],
    pub haptics: Haptics,
}

#[derive(Default)]
struct SlideFeedback {
    touching: bool,
    anchor: [f32; 2],
    last_tick: Option<u64>,
}

impl SlideFeedback {
    /// Emit sparse movement texture only after a real displacement. Initial
    /// contact is a baseline, never a haptic event. Rate-limited opportunities
    /// are discarded rather than queued for a later burst.
    fn update(&mut self, touch: Touch, tick: u64) -> bool {
        if !touch.down || !touch.x.is_finite() || !touch.y.is_finite() {
            self.touching = false;
            return false;
        }
        let position = [touch.x, touch.y];
        if !self.touching {
            self.touching = true;
            self.anchor = position;
            return false;
        }

        let dx = position[0] - self.anchor[0];
        let dy = position[1] - self.anchor[1];
        if dx * dx + dy * dy < SLIDE_HAPTIC_DISTANCE * SLIDE_HAPTIC_DISTANCE {
            return false;
        }

        // Consume this movement even when rate-limited: this prevents a
        // stationary finger from receiving a delayed pulse after the cooldown.
        self.anchor = position;
        if self.last_tick.is_some_and(|last| tick.saturating_sub(last) < SLIDE_HAPTIC_INTERVAL_TICKS) {
            return false;
        }
        self.last_tick = Some(tick);
        true
    }

    fn reset(&mut self) {
        self.touching = false;
        self.anchor = [0.0; 2];
    }
}

#[derive(Default)]
pub(super) struct Processor {
    left_touching: bool,
    left_origin: [f32; 2],
    left_direction: Option<u8>,
    left_clicking: bool,
    last_sector_haptic_tick: Option<u64>,
    left_slide: SlideFeedback,
    right_touching: bool,
    right_previous: [f32; 2],
    right_slide: SlideFeedback,
    tick: u64,
    mouse_fraction: [f32; 2],
    last_gyro_sample_ns: Option<u64>,
}

impl Processor {
    pub fn update(&mut self, input: Input, mut pad: PadState, settings: Settings) -> Output {
        self.tick = self.tick.wrapping_add(1);
        if !settings.enabled {
            return Output { pad, mouse_delta: [0; 2], haptics: Haptics::default() };
        }

        let mut gyro_paddle = false;
        for (down, action) in input.paddles.into_iter().zip(settings.paddles) {
            if !down {
                continue;
            }
            match action {
                PaddleAction::None => {}
                PaddleAction::Gyro => gyro_paddle = true,
                PaddleAction::Button(button) => pad.buttons |= button,
            }
        }

        let mut haptics = Haptics::default();
        if !settings.left_enabled {
            self.left_analog_reset();
            self.left_direction = None;
            self.left_clicking = false;
            self.left_slide.reset();
        } else {
            match settings.left_mode {
                LeftMode::Dpad => {
                    self.left_analog_reset();
                    self.left_slide.reset();
                    let clicking = input.left.down && input.left_click;
                    if settings.haptics_enabled && settings.left_haptics_enabled {
                        if clicking && !self.left_clicking {
                            haptics.left = Some(HapticEffect::click(HAPTIC_CLICK_GAIN_DB));
                        } else if !clicking && self.left_clicking {
                            haptics.left = Some(HapticEffect::click(HAPTIC_RELEASE_GAIN_DB));
                        }
                    }
                    self.left_clicking = clicking;

                    if clicking {
                        if let Some(sector) = direction_sector(
                            input.left.x,
                            input.left.y,
                            settings.left_deadzone.min(0.35),
                            self.left_direction,
                        ) {
                            let sector_changed = self.left_direction.is_some_and(|previous| previous != sector);
                            let sector_haptic_ready = self.last_sector_haptic_tick
                                .is_none_or(|last| self.tick.saturating_sub(last) >= SLIDE_HAPTIC_INTERVAL_TICKS);
                            if sector_changed
                                && sector_haptic_ready
                                && settings.haptics_enabled
                                && settings.left_haptics_enabled
                            {
                                // A sector transition is deliberately much
                                // weaker than the physical click/release, and
                                // secondary ticks share the movement cooldown.
                                haptics.left = Some(HapticEffect::tick(HAPTIC_SUBTLE_GAIN_DB));
                                self.last_sector_haptic_tick = Some(self.tick);
                            }
                            self.left_direction = Some(sector);
                            pad.buttons |= direction_buttons(sector);
                        }
                    } else {
                        self.left_direction = None;
                    }
                }
                LeftMode::Analog => {
                    self.left_direction = None;
                    let clicking = input.left.down && input.left_click;
                    if settings.haptics_enabled && settings.left_haptics_enabled {
                        if clicking && !self.left_clicking {
                            haptics.left = Some(HapticEffect::click(HAPTIC_CLICK_GAIN_DB));
                        } else if !clicking && self.left_clicking {
                            haptics.left = Some(HapticEffect::click(HAPTIC_RELEASE_GAIN_DB));
                        }
                    }
                    self.left_clicking = clicking;
                    if input.left.down {
                        if !self.left_touching {
                            self.left_origin = [input.left.x, input.left.y];
                        }
                        self.left_touching = true;
                        let center = match settings.left_algorithm {
                            LeftAlgorithm::Hybrid => self.left_origin,
                            LeftAlgorithm::Absolute => [0.5, 0.5],
                        };
                        let stick = analog_stick(
                            [input.left.x - center[0], center[1] - input.left.y],
                            settings.left_sensitivity,
                            settings.left_deadzone,
                        );
                        // Keep the physical stick usable: the more deliberate input wins.
                        let physical = [pad.left_x, pad.left_y];
                        if length_sq(stick) >= length_sq(physical) {
                            pad.left_x = stick[0];
                            pad.left_y = stick[1];
                        }
                        if haptics.left.is_none()
                            && settings.haptics_enabled
                            && settings.left_haptics_enabled
                            && self.left_slide.update(input.left, self.tick)
                        {
                            haptics.left = Some(HapticEffect::tick(HAPTIC_SUBTLE_GAIN_DB));
                        }
                    } else {
                        self.left_analog_reset();
                        self.left_slide.reset();
                    }
                }
            }
        }

        let mut mouse = [0.0; 2];
        if settings.right_enabled && input.right.down {
            if self.right_touching {
                let dx = (input.right.x - self.right_previous[0]).clamp(-TRACKPAD_MAX_STEP, TRACKPAD_MAX_STEP);
                let dy = (input.right.y - self.right_previous[1]).clamp(-TRACKPAD_MAX_STEP, TRACKPAD_MAX_STEP);
                mouse = [dx * settings.right_sensitivity, dy * settings.right_sensitivity];
            }
            self.right_touching = true;
            self.right_previous = [input.right.x, input.right.y];
            if settings.haptics_enabled
                && settings.right_haptics_enabled
                && self.right_slide.update(input.right, self.tick)
            {
                haptics.right = Some(HapticEffect::tick(HAPTIC_SUBTLE_GAIN_DB));
            }
        } else {
            self.right_touching = false;
            self.right_previous = [0.0; 2];
            self.right_slide.reset();
        }

        let gyro_active = settings.gyro_enabled
            && ((settings.gyro_on_right_pad && input.right.down)
                || (settings.gyro_on_right_stick && input.right_stick_touch)
                || gyro_paddle);
        let gyro = self.gyro_delta(input, gyro_active, settings);
        mouse[0] += gyro[0];
        mouse[1] += gyro[1];

        Output {
            pad,
            mouse_delta: self.quantize(mouse),
            haptics,
        }
    }

    fn left_analog_reset(&mut self) {
        self.left_touching = false;
        self.left_origin = [0.0; 2];
    }

    fn gyro_delta(&mut self, input: Input, active: bool, settings: Settings) -> [f32; 2] {
        if !active {
            self.last_gyro_sample_ns = None;
            return [0.0; 2];
        }
        if !input.gyro_valid || input.gyro_timestamp_ns == 0
            || input.gyro.iter().any(|v| !v.is_finite())
        {
            // No new sensor event is not the same as a new (zero) sample.
            return [0.0; 2];
        }
        let Some(last) = self.last_gyro_sample_ns else {
            self.last_gyro_sample_ns = Some(input.gyro_timestamp_ns);
            return [0.0; 2];
        };
        if input.gyro_timestamp_ns <= last {
            return [0.0; 2];
        }
        let dt = Duration::from_nanos(input.gyro_timestamp_ns - last);
        self.last_gyro_sample_ns = Some(input.gyro_timestamp_ns);
        if dt < GYRO_MIN_SAMPLE || dt > GYRO_MAX_GAP {
            return [0.0; 2];
        }

        // Sensor axes: SDL Triton maps yaw to Y and pitch to X. Convert the
        // integrated angle to the same relative-count units as the right pad.
        // Triton's positive yaw currently moves the camera in the opposite
        // direction from the right-pad convention. Correct the hardware axis
        // here; the user inversion option remains an additional toggle.
        let mut yaw = -deadzone(input.gyro[1], settings.gyro_deadzone);
        let mut pitch = deadzone(input.gyro[0], settings.gyro_deadzone);
        if settings.gyro_invert_x {
            yaw = -yaw;
        }
        if settings.gyro_invert_y {
            pitch = -pitch;
        }
        let scale = dt.as_secs_f32() * settings.gyro_sensitivity * MOUSE_COUNTS_PER_RADIAN;
        [yaw * scale, -pitch * scale]
    }

    fn quantize(&mut self, delta: [f32; 2]) -> [i32; 2] {
        std::array::from_fn(|axis| {
            let value = if delta[axis].is_finite() { delta[axis] } else { 0.0 };
            let accumulated = value + self.mouse_fraction[axis];
            let whole = accumulated.trunc();
            self.mouse_fraction[axis] = accumulated - whole;
            whole.clamp(i32::MIN as f32, i32::MAX as f32) as i32
        })
    }
}

fn length_sq(v: [f32; 2]) -> f32 {
    v[0] * v[0] + v[1] * v[1]
}

fn deadzone(value: f32, threshold: f32) -> f32 {
    if value.abs() <= threshold {
        0.0
    } else {
        value.signum() * (value.abs() - threshold)
    }
}

fn analog_stick(offset: [f32; 2], sensitivity: f32, deadzone: f32) -> [f32; 2] {
    let mut x = (offset[0] * 2.0 * sensitivity).clamp(-1.0, 1.0);
    let mut y = (offset[1] * 2.0 * sensitivity).clamp(-1.0, 1.0);
    let magnitude = (x * x + y * y).sqrt();
    if magnitude <= deadzone || magnitude == 0.0 {
        return [0.0; 2];
    }
    let normalized = [x / magnitude, y / magnitude];
    let scaled = ((magnitude.min(1.0) - deadzone) / (1.0 - deadzone)).clamp(0.0, 1.0);
    x = normalized[0] * scaled;
    y = normalized[1] * scaled;
    [x, y]
}

fn direction_sector(x: f32, y: f32, deadzone: f32, previous: Option<u8>) -> Option<u8> {
    let dx = x - 0.5;
    let dy = 0.5 - y;
    if !dx.is_finite() || !dy.is_finite() || dx * dx + dy * dy < deadzone * deadzone {
        return None;
    }
    let angle = dy.atan2(dx);
    let sector = ((angle / std::f32::consts::FRAC_PI_4).round() as i32).rem_euclid(8) as u8;
    let Some(previous) = previous else {
        return Some(sector);
    };
    let center = f32::from(previous) * std::f32::consts::FRAC_PI_4;
    let mut difference = (angle - center).abs();
    if difference > std::f32::consts::PI {
        difference = std::f32::consts::TAU - difference;
    }
    if difference <= std::f32::consts::FRAC_PI_8 + DIRECTION_HYSTERESIS {
        Some(previous)
    } else {
        Some(sector)
    }
}

fn direction_buttons(sector: u8) -> u32 {
    match sector % 8 {
        0 => RIGHT,
        1 => UP | RIGHT,
        2 => UP,
        3 => UP | LEFT,
        4 => LEFT,
        5 => DOWN | LEFT,
        6 => DOWN,
        _ => DOWN | RIGHT,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> Settings {
        Settings {
            enabled: true,
            left_enabled: true,
            left_mode: LeftMode::Dpad,
            left_algorithm: LeftAlgorithm::Hybrid,
            left_sensitivity: 1.0,
            left_deadzone: 0.10,
            right_enabled: true,
            right_sensitivity: 1400.0,
            haptics_enabled: true,
            left_haptics_enabled: true,
            right_haptics_enabled: true,
            gyro_enabled: true,
            gyro_sensitivity: 1.0,
            gyro_deadzone: 0.0,
            gyro_invert_x: false,
            gyro_invert_y: false,
            gyro_on_right_pad: true,
            gyro_on_right_stick: true,
            paddles: [PaddleAction::None; 4],
        }
    }

    fn input_at(angle: f32, click: bool) -> Input {
        Input {
            left: Touch {
                down: true,
                x: 0.5 + angle.cos() * 0.4,
                y: 0.5 - angle.sin() * 0.4,
                },
            left_click: click,
            ..Default::default()
        }
    }

    #[test]
    fn dpad_has_all_eight_sectors_and_diagonals() {
        let expected = [RIGHT, UP | RIGHT, UP, UP | LEFT, LEFT, DOWN | LEFT, DOWN, DOWN | RIGHT];
        for (sector, buttons) in expected.into_iter().enumerate() {
            let out = direction_sector(
                0.5 + (sector as f32 * std::f32::consts::FRAC_PI_4).cos() * 0.4,
                0.5 - (sector as f32 * std::f32::consts::FRAC_PI_4).sin() * 0.4,
                0.1,
                None,
            );
            assert_eq!(out.map(direction_buttons), Some(buttons));
        }
    }

    #[test]
    fn dpad_requires_touch_and_physical_click() {
        let mut processor = Processor::default();
        let s = settings();
        let out = processor.update(input_at(0.0, false), PadState::default(), s);
        assert_eq!(out.pad.buttons, 0);
        let mut no_touch = input_at(0.0, true);
        no_touch.left.down = false;
        let out = processor.update(no_touch, PadState::default(), s);
        assert_eq!(out.pad.buttons, 0);
    }

    #[test]
    fn held_dpad_direction_changes_without_sticking_old_direction() {
        let mut processor = Processor::default();
        let s = settings();
        let first = processor.update(input_at(0.0, true), PadState::default(), s);
        assert_eq!(first.pad.buttons, RIGHT);
        let second = processor.update(input_at(std::f32::consts::FRAC_PI_2, true), PadState::default(), s);
        assert_eq!(second.pad.buttons, UP);
        let released = processor.update(input_at(std::f32::consts::FRAC_PI_2, false), PadState::default(), s);
        assert_eq!(released.pad.buttons, 0);
    }

    #[test]
    fn dpad_hysteresis_keeps_small_boundary_motion_in_the_current_sector() {
        let right = direction_sector(0.5 + 0.4 * 0.99, 0.5 - 0.4 * 0.1, 0.1, None);
        let near_boundary = direction_sector(0.5 + 0.4 * 0.95, 0.5 - 0.4 * 0.31, 0.1, right);
        assert_eq!(right, Some(0));
        assert_eq!(near_boundary, Some(0));
    }

    #[test]
    fn hybrid_analog_stick_uses_touch_origin_and_returns_to_neutral() {
        let mut processor = Processor::default();
        let mut s = settings();
        s.left_mode = LeftMode::Analog;
        let mut input = Input { left: Touch { down: true, x: 0.25, y: 0.25 }, ..Default::default() };
        let first = processor.update(input, PadState::default(), s);
        assert_eq!([first.pad.left_x, first.pad.left_y], [0.0, 0.0]);
        // Move half a pad-width from the touch origin to reach full stick deflection.
        input.left.x = 0.75;
        input.left.y = 0.25;
        let moved = processor.update(input, PadState::default(), s);
        assert!(moved.pad.left_x > 0.9);
        let lifted = processor.update(Input::default(), PadState::default(), s);
        assert_eq!([lifted.pad.left_x, lifted.pad.left_y], [0.0, 0.0]);
    }

    #[test]
    fn analog_deadzone_and_diagonal_are_normalized() {
        assert_eq!(analog_stick([0.01, 0.01], 1.0, 0.15), [0.0, 0.0]);
        let diagonal = analog_stick([0.5, 0.5], 2.0, 0.0);
        assert!((length_sq(diagonal) - 1.0).abs() < 0.0001);
    }

    #[test]
    fn relative_right_pad_starts_without_jump_and_stops_on_lift() {
        let mut processor = Processor::default();
        let s = settings();
        let mut input = Input { right: Touch { down: true, x: 0.5, y: 0.5 }, ..Default::default() };
        assert_eq!(processor.update(input, PadState::default(), s).mouse_delta, [0, 0]);
        input.right.x = 0.6;
        let moved = processor.update(input, PadState::default(), s);
        assert_eq!(moved.mouse_delta[0], 140);
        let lifted = processor.update(Input::default(), PadState::default(), s);
        assert_eq!(lifted.mouse_delta, [0, 0]);
    }

    #[test]
    fn generated_haptic_gains_fit_triton_command_range() {
        for gain in [HAPTIC_CLICK_GAIN_DB, HAPTIC_RELEASE_GAIN_DB, HAPTIC_SUBTLE_GAIN_DB] {
            assert!((-23i8..=24).contains(&gain), "out-of-range haptic gain: {gain} dB");
        }
    }

    #[test]
    fn dpad_haptics_fire_on_click_release_and_sector_change_only() {
        let mut processor = Processor::default();
        let s = settings();

        let pressed = processor.update(input_at(0.0, true), PadState::default(), s);
        assert_eq!(pressed.haptics.left, Some(HapticEffect::click(HAPTIC_CLICK_GAIN_DB)));

        let held_same_sector = processor.update(input_at(0.0, true), PadState::default(), s);
        assert_eq!(held_same_sector.haptics.left, None);

        let changed = processor.update(
            input_at(std::f32::consts::FRAC_PI_2, true),
            PadState::default(),
            s,
        );
        assert_eq!(changed.haptics.left, Some(HapticEffect::tick(HAPTIC_SUBTLE_GAIN_DB)));

        let released = processor.update(
            input_at(std::f32::consts::FRAC_PI_2, false),
            PadState::default(),
            s,
        );
        assert_eq!(released.haptics.left, Some(HapticEffect::click(HAPTIC_RELEASE_GAIN_DB)));
    }

    #[test]
    fn dpad_sector_haptics_are_rate_limited_but_direction_input_is_not() {
        let mut processor = Processor::default();
        let s = settings();

        let first = processor.update(input_at(0.0, true), PadState::default(), s);
        assert_eq!(first.pad.buttons, RIGHT);
        assert_eq!(first.haptics.left, Some(HapticEffect::click(HAPTIC_CLICK_GAIN_DB)));

        let second = processor.update(
            input_at(std::f32::consts::FRAC_PI_2, true),
            PadState::default(),
            s,
        );
        assert_eq!(second.pad.buttons, UP);
        assert_eq!(second.haptics.left, Some(HapticEffect::tick(HAPTIC_SUBTLE_GAIN_DB)));

        let third = processor.update(
            input_at(std::f32::consts::PI, true),
            PadState::default(),
            s,
        );
        assert_eq!(third.pad.buttons, LEFT);
        assert_eq!(third.haptics.left, None);

        for _ in 0..SLIDE_HAPTIC_INTERVAL_TICKS {
            let out = processor.update(input_at(std::f32::consts::PI, true), PadState::default(), s);
            assert_eq!(out.haptics.left, None);
        }

        let after_cooldown = processor.update(
            input_at(std::f32::consts::PI * 1.5, true),
            PadState::default(),
            s,
        );
        assert_eq!(after_cooldown.pad.buttons, DOWN);
        assert_eq!(
            after_cooldown.haptics.left,
            Some(HapticEffect::tick(HAPTIC_SUBTLE_GAIN_DB))
        );
    }

    #[test]
    fn analog_and_camera_touchpads_haptic_on_slide_but_not_on_touch() {
        let mut processor = Processor::default();
        let mut s = settings();
        s.left_mode = LeftMode::Analog;
        let mut input = Input {
            left: Touch { down: true, x: 0.5, y: 0.5 },
            right: Touch { down: true, x: 0.5, y: 0.5 },
            ..Default::default()
        };

        let touched = processor.update(input, PadState::default(), s);
        assert_eq!(touched.haptics, Haptics::default());

        input.left.x += 0.02;
        input.right.x += 0.02;
        let moved = processor.update(input, PadState::default(), s);
        assert_eq!(moved.haptics.left, Some(HapticEffect::tick(HAPTIC_SUBTLE_GAIN_DB)));
        assert_eq!(moved.haptics.right, Some(HapticEffect::tick(HAPTIC_SUBTLE_GAIN_DB)));

        let stationary = processor.update(input, PadState::default(), s);
        assert_eq!(stationary.haptics, Haptics::default());
    }

    #[test]
    fn analog_left_pad_click_has_press_and_release_haptics_without_sliding() {
        let mut processor = Processor::default();
        let mut s = settings();
        s.left_mode = LeftMode::Analog;
        let mut input = Input {
            left: Touch { down: true, x: 0.5, y: 0.5 },
            ..Default::default()
        };
        let touched = processor.update(input, PadState::default(), s);
        assert_eq!(touched.haptics.left, None);

        input.left_click = true;
        let pressed = processor.update(input, PadState::default(), s);
        assert_eq!(pressed.haptics.left, Some(HapticEffect::click(HAPTIC_CLICK_GAIN_DB)));

        input.left_click = false;
        let released = processor.update(input, PadState::default(), s);
        assert_eq!(released.haptics.left, Some(HapticEffect::click(HAPTIC_RELEASE_GAIN_DB)));
    }

    #[test]
    fn slide_haptics_are_rate_limited_without_delayed_repeats() {
        let mut processor = Processor::default();
        let mut s = settings();
        s.left_mode = LeftMode::Analog;
        let mut input = Input {
            right: Touch { down: true, x: 0.5, y: 0.5 },
            ..Default::default()
        };
        processor.update(input, PadState::default(), s);
        input.right.x += 0.02;
        assert_eq!(
            processor.update(input, PadState::default(), s).haptics.right,
            Some(HapticEffect::tick(HAPTIC_SUBTLE_GAIN_DB))
        );

        // A second movement inside the cooldown is consumed, not queued.
        input.right.x += 0.02;
        assert_eq!(
            processor.update(input, PadState::default(), s).haptics.right,
            None
        );
        for _ in 0..SLIDE_HAPTIC_INTERVAL_TICKS {
            assert_eq!(
                processor.update(input, PadState::default(), s).haptics.right,
                None
            );
        }

        // A new movement after the cooldown can produce the next finite tick.
        input.right.x += 0.02;
        assert_eq!(
            processor.update(input, PadState::default(), s).haptics.right,
            Some(HapticEffect::tick(HAPTIC_SUBTLE_GAIN_DB))
        );
    }

    #[test]
    fn haptics_can_be_disabled_globally_or_per_pad() {
        let mut processor = Processor::default();
        let mut s = settings();
        s.left_haptics_enabled = false;
        s.right_haptics_enabled = false;
        let mut input = input_at(0.0, true);
        input.right = Touch { down: true, x: 0.5, y: 0.5 };
        let pressed = processor.update(input, PadState::default(), s);
        assert_eq!(pressed.haptics, Haptics::default());

        s.left_haptics_enabled = true;
        s.right_haptics_enabled = true;
        s.haptics_enabled = false;
        let still_disabled = processor.update(input_at(0.0, true), PadState::default(), s);
        assert_eq!(still_disabled.haptics, Haptics::default());
    }

    #[test]
    fn gyro_horizontal_axis_matches_right_pad_direction_and_can_be_inverted() {
        let mut processor = Processor::default();
        let mut s = settings();
        s.gyro_on_right_pad = false;
        s.gyro_on_right_stick = true;
        let mut input = Input {
            right_stick_touch: true,
            gyro: [0.0, 1.0, 0.0],
            gyro_valid: true,
            gyro_timestamp_ns: 1_000_000,
            ..Default::default()
        };
        // First fresh sample establishes the timestamp baseline.
        assert_eq!(processor.update(input, PadState::default(), s).mouse_delta, [0, 0]);
        input.gyro_timestamp_ns = 5_000_000;
        let normal = processor.update(input, PadState::default(), s).mouse_delta;
        assert!(normal[0] < 0, "positive Triton yaw must move opposite to the previous inverted mapping");

        let mut inverted = Processor::default();
        s.gyro_invert_x = true;
        input.gyro_timestamp_ns = 1_000_000;
        inverted.update(input, PadState::default(), s);
        input.gyro_timestamp_ns = 5_000_000;
        let reversed = inverted.update(input, PadState::default(), s).mouse_delta;
        assert!(reversed[0] > 0);
        assert_eq!(normal[1], 0);
        assert_eq!(reversed[1], 0);
    }

    #[test]
    fn gyro_requires_a_gate_and_reactivation_has_no_delta_jump() {
        let mut processor = Processor::default();
        let mut s = settings();
        s.gyro_on_right_pad = false;
        s.gyro_on_right_stick = true;
        let mut input = Input {
            gyro: [0.5, 1.0, 0.0],
            gyro_valid: true,
            gyro_timestamp_ns: 1_000_000,
            ..Default::default()
        };
        let inactive = processor.update(input, PadState::default(), s);
        assert_eq!(inactive.mouse_delta, [0, 0]);
        input.right_stick_touch = true;
        input.gyro_timestamp_ns = 5_000_000;
        let activated = processor.update(input, PadState::default(), s);
        assert_eq!(activated.mouse_delta, [0, 0]);
        input.gyro_timestamp_ns = 9_000_000;
        let moved = processor.update(input, PadState::default(), s);
        assert!(moved.mouse_delta[0] > 0);
        let repeated = processor.update(input, PadState::default(), s);
        assert_eq!(repeated.mouse_delta, [0, 0]);
        input.right_stick_touch = false;
        let released = processor.update(input, PadState::default(), s);
        assert_eq!(released.mouse_delta, [0, 0]);
    }

    #[test]
    fn gyro_activates_on_any_enabled_gate_and_continues_when_one_releases() {
        let mut processor = Processor::default();
        let mut s = settings();
        s.gyro_on_right_pad = true;
        s.gyro_on_right_stick = false;
        s.paddles[0] = PaddleAction::Gyro;
        let mut input = Input {
            right: Touch { down: true, x: 0.5, y: 0.5 },
            gyro: [0.5, 1.0, 0.0],
            gyro_valid: true,
            gyro_timestamp_ns: 1_000_000,
            paddles: [false, false, false, false],
            ..Default::default()
        };
        let first = processor.update(input, PadState::default(), s);
        assert_eq!(first.mouse_delta, [0, 0]);
        input.right.down = false;
        input.paddles[0] = true;
        input.gyro_timestamp_ns = 5_000_000;
        let second = processor.update(input, PadState::default(), s);
        assert!(second.mouse_delta[0] > 0);
    }

    #[test]
    fn gyro_paddles_are_or_gates_and_paddles_can_map_buttons() {
        let mut processor = Processor::default();
        let mut s = settings();
        s.gyro_on_right_pad = false;
        s.gyro_on_right_stick = false;
        s.paddles[0] = PaddleAction::Gyro;
        s.paddles[1] = PaddleAction::Button(A);
        let mut input = Input {
            paddles: [true, true, false, false],
            gyro: [0.5, 1.0, 0.0],
            gyro_valid: true,
            gyro_timestamp_ns: 1_000_000,
            ..Default::default()
        };
        let first = processor.update(input, PadState::default(), s);
        assert_eq!(first.pad.buttons & A, A);
        assert_eq!(first.mouse_delta, [0, 0]);
        input.gyro_timestamp_ns = 5_000_000;
        let next = processor.update(input, PadState::default(), s);
        assert!(next.mouse_delta[0] > 0);
    }

    #[test]
    fn disabled_left_pad_does_not_disable_right_pad() {
        let mut processor = Processor::default();
        let mut s = settings();
        s.left_enabled = false;
        let mut input = Input {
            left: Touch { down: true, x: 0.9, y: 0.5 },
            left_click: true,
            right: Touch { down: true, x: 0.5, y: 0.5 },
            ..Default::default()
        };
        let first = processor.update(input, PadState::default(), s);
        assert_eq!(first.pad.buttons, 0);
        assert_eq!(first.mouse_delta, [0, 0]);
        input.right.x = 0.6;
        let moved = processor.update(input, PadState::default(), s);
        assert_eq!(moved.mouse_delta[0], 140);
    }

    #[test]
    fn only_supported_steam_triton_vid_pid_pairs_are_selected() {
        for product in [0x1302, 0x1304, 0x1305] {
            assert!(is_device(0x28DE, product));
        }
        assert!(!is_device(0x28DE, 0x1303)); // Bluetooth is outside the USB/Puck first stage.
        assert!(!is_device(0x054C, 0x1302));
        assert!(!is_device(0x28DE, 0x1205));
    }

    #[test]
    fn disabled_controller_does_not_change_existing_pad_state() {
        let mut processor = Processor::default();
        let mut s = settings();
        s.enabled = false;
        let base = PadState { buttons: A, left_x: 0.25, ..Default::default() };
        let out = processor.update(Input::default(), base, s);
        assert_eq!(out.pad, base);
        assert_eq!(out.mouse_delta, [0, 0]);
    }
}

//! Four-motor vibration through `Windows.Gaming.Input`: the pad's two grip
//! motors and two trigger motors in one call. SDL's own rumble on this pad
//! refuses the trigger motors (`SDL_RumbleGamepadTriggers` returns false), so
//! this is the output that reaches them.
#![cfg(windows)]

use windows::Gaming::Input::{Gamepad, GamepadVibration};

pub(super) struct Pad(Gamepad);

impl Pad {
    /// Sets all four motors from `[left, right, left trigger, right trigger]`
    /// in 0..=65535. False when the call failed (pad gone or driver refused).
    pub(super) fn set(&self, levels: [u16; 4]) -> bool {
        let f = |value: u16| f64::from(value) / f64::from(u16::MAX);
        self.0
            .SetVibration(GamepadVibration {
                LeftMotor: f(levels[0]),
                RightMotor: f(levels[1]),
                LeftTrigger: f(levels[2]),
                RightTrigger: f(levels[3]),
            })
            .is_ok()
    }
}

/// The pads Windows.Gaming.Input lists now. The first call after startup can
/// be empty while it initializes; callers retry.
pub(super) fn open() -> Vec<Pad> {
    let Ok(pads) = Gamepad::Gamepads() else {
        return Vec::new();
    };
    let Ok(count) = pads.Size() else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(count as usize);
    for index in 0..count.min(4) {
        if let Ok(pad) = pads.GetAt(index) {
            out.push(Pad(pad));
        }
    }
    out
}

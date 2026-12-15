//! Pure trigger state machine, USB reports and four-channel PCM.
//! Timings use elapsed time, independent of HID poll rate or WebView updates.
use super::{Kind, Level};
use anyhow::{Result, bail, ensure};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Drive {
    Active,
    Vibrate,
    Off,
}

#[derive(Debug, Default)]
pub(super) enum Trigger {
    #[default]
    Rest,
    Press,
    Hold(Duration),
    Pulse(Duration),
    Release,
}

#[derive(Debug)]
pub(super) struct Action {
    pub phase: &'static str,
    pub drive: Option<Drive>,
    pub complete: bool,
}

impl Trigger {
    pub fn advance(&mut self, elapsed: Duration, value: u8) -> Result<Action> {
        // A trigger already held when Start was clicked must return to rest.
        // Separate engage and release levels avoid jitter at the threshold.
        let rest = value <= 22;
        if elapsed >= Duration::from_secs(12) {
            bail!(if matches!(self, Self::Release | Self::Rest) {
                "release"
            } else {
                "press"
            });
        }
        let mut drive = None;
        match *self {
            Self::Rest if rest => {
                drive = Some(Drive::Active);
                *self = Self::Press;
            }
            Self::Press if value >= 90 => *self = Self::Hold(elapsed),
            Self::Hold(_) if value < 70 => *self = Self::Press,
            Self::Hold(t) if elapsed.saturating_sub(t) >= Duration::from_millis(400) => {
                drive = Some(Drive::Vibrate);
                *self = Self::Pulse(elapsed);
            }
            Self::Pulse(t) => {
                let ms = elapsed.saturating_sub(t).as_millis();
                if value < 52 && ms < 180 {
                    bail!("early");
                }
                if ms >= 650 || value < 52 {
                    drive = Some(Drive::Off);
                    *self = Self::Release;
                }
            }
            _ => {}
        }
        let phase = match self {
            Self::Rest => "rest",
            Self::Press => "press",
            Self::Hold(_) => "hold",
            Self::Pulse(_) => "pulse",
            Self::Release => "release",
        };
        Ok(Action {
            phase,
            drive,
            complete: matches!(self, Self::Release) && rest,
        })
    }
}

pub(super) fn travel(kind: Kind, bytes: &[u8]) -> Result<u8> {
    // Same USB input layout as gameinput/playstation.rs::report_offsets.
    ensure!(bytes.len() >= 64 && bytes[0] == 1, "hid");
    match kind {
        Kind::L2 => Ok(bytes[5]),
        Kind::R2 => Ok(bytes[6]),
        _ => bail!("hid"),
    }
}

pub(super) fn report(kind: Kind, drive: Drive) -> [u8; 48] {
    let mut data = [0u8; 48];
    data[0] = 0x02;
    match kind {
        // Leave compatible motor emulation off for the two rear audio channels.
        Kind::Left | Kind::Right => {}
        Kind::L2 | Kind::R2 => {
            let (flag, offset) = if kind == Kind::L2 {
                (0x08, 22)
            } else {
                (0x04, 11)
            };
            data[1] = flag;
            if drive == Drive::Off {
                data[offset] = 0x05;
            } else {
                // Same ten-zone encoding as gameinput/ps5_trigger.rs.
                // Moderate resistance after the first fifth of travel, then
                // one short vibration only if the selected trigger is held.
                let vibrate = drive == Drive::Vibrate;
                data[offset] = if vibrate { 0x26 } else { 0x21 };
                data[offset + 1..offset + 3].copy_from_slice(&0x3fcu16.to_le_bytes());
                let force = (2..10).fold(0u32, |v, i| v | (3 << (3 * i)));
                data[offset + 3..offset + 7].copy_from_slice(&force.to_le_bytes());
                if vibrate {
                    data[offset + 9] = 24;
                }
            }
        }
        Kind::Speaker => {
            // Select the built-in speaker briefly, then restore the jack path.
            // Never touch Windows mixer levels or its selected output.
            data[1] = 0x80;
            if drive == Drive::Active {
                data[1] |= 0x20;
                data[2] = 0x80;
                data[6] = 0x58;
                data[8] = 0x30;
                data[38] = 2;
            }
        }
    }
    data
}

const RATE: f32 = 48_000.0;
const WIDTH: u32 = 384; // 8 ms, retained for all existing levels
const MAX_WIDTH: u32 = 576; // 12 ms, still one balanced tap with no tail
const TAPS: [u32; 2] = [10_560, 24_000];
const BEEP: u32 = 8_640;

fn pulse(kind: Kind, frame: u32, tap_width: u32) -> Option<u32> {
    match kind {
        Kind::Left | Kind::Right => TAPS.into_iter().find_map(|at| {
            let age = frame.checked_sub(at)?;
            (age < tap_width).then_some(age)
        }),
        Kind::Speaker => frame.checked_sub(12_000).filter(|age| *age < BEEP),
        _ => None,
    }
}

pub(super) fn illuminated(kind: Kind, frame: u32) -> bool {
    // The 100 ms visual hold is independent of the actuator envelope.
    pulse(kind, frame, 4800).is_some()
}

// Apply the same relative dB steps to our bounded diagnostic signals as
// to the title. The original peak values remain available for comparison.
#[derive(Clone, Copy)]
pub(super) struct Peaks {
    grip: f32,
    speaker: f32,
    width: u32,
}

impl Peaks {
    pub(super) fn new(level: Level) -> Self {
        let relative = |db: i8| 10f32.powf(f32::from(db) / 20.0);
        Self {
            // The short USB test pulse was calibrated to 0.32 at +10 dB.
            grip: (0.32 * relative(level.grip_db() - 10)).min(0.96),
            speaker: (0.072 * relative(level.speaker_db())).min(0.21),
            width: if level == Level::Max {
                MAX_WIDTH
            } else {
                WIDTH
            },
        }
    }
}

pub(super) fn sample(kind: Kind, peaks: Peaks, frame: u32) -> [f32; 4] {
    let Some(age) = pulse(kind, frame, peaks.width) else {
        return [0.0; 4];
    };
    if kind == Kind::Speaker {
        // A single quiet diagnostic beep. No signal on the grip channels.
        let edge = age.min(BEEP - 1 - age) as f32;
        let beep = peaks.speaker
            * (edge / 600.0).min(1.0)
            * (std::f32::consts::TAU * 900.0 * age as f32 / RATE).sin();
        return [beep, beep, 0.0, 0.0];
    }
    // The menu's short, balanced MenuTouch impulse. Two distinct taps on
    // the same actuator, no sustained carrier and no speaker signal.
    let t = 1.0 - (2.0 * age as f32 + 1.0) / peaks.width as f32;
    let tap = peaks.grip * 3.493856 * t * (1.0 - t * t).powi(2);
    if kind == Kind::Left {
        [0.0, 0.0, tap, 0.0]
    } else {
        [0.0, 0.0, 0.0, tap]
    }
}

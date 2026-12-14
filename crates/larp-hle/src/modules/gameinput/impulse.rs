//! Xbox Impulse Triggers (`LARP_XBOX_TRIGGERS`): the title's trigger effects
//! on the trigger motors of an Xbox One or Series pad.
//!
//! The Xbox build makes the same L2 and R2 effects as the PS5 build, then
//! drops them: its pad code (`0x140c16250`) takes targets 0 and 1 only, the
//! body motors, and the levels it hands GameInput's `SetRumble` for the two
//! trigger motors are always 0 (`0x1407a45d4`). The effects are taken where
//! the DualSense's are (`playstation::apply_hook`). These motors shake and
//! cannot push back, so resistance becomes vibration that follows the pull;
//! that mapping is from larpcity/larp#2421, by ReaperOQ.
//!
//! The levels go to Windows' own driver of the pad, in the message XInput
//! sends it ([`SET_STATE`]) with the four bytes more the driver takes the
//! trigger levels in. It reads a message without them as triggers at 0, so
//! while a pad is driven here its body motors are too: XInput's would still
//! the triggers. SDL reports no trigger motors for a pad it reads through
//! XInput (a Series pad over Bluetooth). Windows.Gaming.Input sends all four,
//! but drops them without an error until it has seen the window come to the
//! front, which took it over ten seconds in a test.

use std::ffi::OsString;
use std::fs::File;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::AsRawHandle;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex, TryLockError};
use std::time::{Duration, Instant};

use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::core::GUID;

use super::playstation::{self, Trigger};
use super::ps5_trigger::Intensity;

/// The device interface of every pad XInput reads (`GUID_DEVINTERFACE_XUSB`).
const XUSB: GUID = GUID::from_u128(0xec87f1e3_c13b_4100_b5f7_8b84d54260cb);
/// Sets the pad's motors; the message is [`message`]'s.
const SET_STATE: u32 = 0x8000_A010;

/// How often the pads are looked for while not all are found.
const LOOK: Duration = Duration::from_secs(1);
/// The least time between two writes: the pull changes the levels at every
/// poll, faster than a Bluetooth pad takes reports.
const WRITE: Duration = Duration::from_millis(16);
/// Levels held are sent again this often, as SDL's rumble is.
const RESEND: Duration = Duration::from_secs(1);

/// The motors' levels: body low and high frequency, left and right trigger.
type Levels = [u8; 4];

/// `LARP_XBOX_TRIGGERS`: `weak`, `medium` or `strong`; off without it.
fn intensity() -> Intensity {
    static SETTING: LazyLock<Intensity> = LazyLock::new(|| {
        match larp_core::switch::word("LARP_XBOX_TRIGGERS", &["off", "weak", "medium", "strong"]) {
            None => Intensity::Off,
            word => Intensity::parse(word),
        }
    });
    *SETTING
}

/// Whether the setting is on, whatever pads there are.
pub(super) fn wanted() -> bool {
    intensity() != Intensity::Off
}

/// A pad is driven here now, so the title's effects are to be taken.
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// The process is ending: the motors stay still.
static STOPPED: AtomicBool = AtomicBool::new(false);

pub(super) fn active() -> bool {
    ACTIVE.load(Ordering::Acquire)
}

static MOTORS: Mutex<Motors> = Mutex::new(Motors {
    pads: Vec::new(),
    looked: None,
    counted: (0, 0),
    sent: None,
});

struct Motors {
    /// The pads with trigger motors.
    pads: Vec<Pad>,
    looked: Option<Instant>,
    /// The host's pads and [`Motors::pads`] at the last change, for the log.
    counted: (usize, usize),
    /// The levels set last, and when.
    sent: Option<(Levels, Instant)>,
}

/// Sets all four motors: the `body` speeds the title asked for and what its
/// trigger effects give with the triggers pulled to `pulls`. `host_pads`: how
/// many of the pads that are to rumble may have trigger motors. [`active`]
/// tells whether they are driven here; else they are the source's to rumble.
/// Called by the rumble thread alone.
pub(super) fn drive(host_pads: usize, body: (u16, u16), pulls: [f32; 2]) {
    if !wanted() {
        return;
    }
    let mut motors = super::lock(&MOTORS);
    if STOPPED.load(Ordering::Acquire) {
        return;
    }
    if host_pads != 0 && host_pads != motors.pads.len() && motors.looked.is_none_or(|at| at.elapsed() >= LOOK) {
        motors.look(host_pads);
    }
    // A pad found here cannot be matched to one of the source's slots, so all
    // of them are driven or, when the counts differ, none.
    let drives = host_pads != 0 && host_pads == motors.pads.len();
    if ACTIVE.swap(drives, Ordering::AcqRel) != drives {
        playstation::pads_changed();
        if !drives {
            motors.set([0; 4]);
        }
        motors.sent = None;
    }
    if !drives {
        return;
    }
    let effects = playstation::title_effects(intensity());
    let trigger = |effect, pull| (level(effect, pull) * 255.0).round() as u8;
    let wanted = [
        (body.0 >> 8) as u8,
        (body.1 >> 8) as u8,
        trigger(&effects.left, pulls[0]),
        trigger(&effects.right, pulls[1]),
    ];
    let due = match motors.sent {
        None => true,
        Some((sent, at)) if sent != wanted => at.elapsed() >= WRITE,
        Some((sent, at)) => sent != [0; 4] && at.elapsed() >= RESEND,
    };
    if due {
        motors.set(wanted);
    }
}

/// Stills the motors for good, before the process ends. Safe from any exit
/// path, more than once.
pub(super) fn stop() {
    STOPPED.store(true, Ordering::Release);
    if !wanted() {
        return;
    }
    // The rumble thread holds the lock for a write at most; it may also be
    // the one that is ending the process.
    for _ in 0..50 {
        match MOTORS.try_lock() {
            Ok(mut motors) => return motors.set([0; 4]),
            Err(TryLockError::Poisoned(motors)) => return motors.into_inner().set([0; 4]),
            Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(1)),
        }
    }
}

impl Motors {
    fn set(&mut self, levels: Levels) {
        // A pad that refuses is let go, and the source rumbles again unless
        // the next look finds it back.
        self.pads.retain(|pad| pad.set(levels));
        self.sent = Some((levels, Instant::now()));
    }

    /// Finds the pads with trigger motors.
    fn look(&mut self, host_pads: usize) {
        self.looked = Some(Instant::now());
        self.pads = playstation::device_paths(&XUSB)
            .iter()
            .filter(|path| has_trigger_motors(path))
            .filter_map(|path| Pad::open(path))
            .collect();
        let counted = (host_pads, self.pads.len());
        if std::mem::replace(&mut self.counted, counted) != counted {
            tracing::info!(
                host_pads,
                with_trigger_motors = counted.1,
                driven = host_pads != 0 && host_pads == counted.1,
                "Xbox Impulse Triggers: pads"
            );
        }
    }
}

/// An open pad of Windows' driver.
struct Pad(File);

impl Pad {
    fn open(path: &[u16]) -> Option<Pad> {
        File::options().read(true).write(true).open(OsString::from_wide(path)).ok().map(Pad)
    }

    /// Whether the driver took the levels.
    fn set(&self, levels: Levels) -> bool {
        let message = message(levels);
        // SAFETY: an open device and a message of the size given; nothing is
        // answered but the count.
        unsafe {
            DeviceIoControl(
                self.0.as_raw_handle(),
                SET_STATE,
                message.as_ptr().cast(),
                message.len() as u32,
                null_mut(),
                0,
                &mut 0,
                null_mut(),
            ) != 0
        }
    }
}

/// The driver's message that sets the motors to `levels`.
fn message([low, high, left, right]: Levels) -> [u8; 9] {
    // The pad's index on its device, its light (unused), the body motors; 2:
    // the motors are set; two bytes always 1; the trigger motors.
    [0, 0, low, high, 2, 1, 1, left, right]
}

/// Whether the pad at `path` is an Xbox One or Series one, by the driver that
/// has it, so that no other is opened. Theirs (`xinputhid`) has them as HID
/// devices, whether on USB, the wireless adapter or Bluetooth, and licensed
/// pads of their protocol too. The Xbox 360's (`xusb22`) has its own as USB
/// devices: those pads, others' of that protocol, and the virtual ones that
/// stand for one (ViGEm, so DS4Windows).
fn has_trigger_motors(path: &[u16]) -> bool {
    String::from_utf16_lossy(path).to_ascii_lowercase().starts_with(r"\\?\hid#")
}

/// A trigger motor's level, 0 to 1, for DualSense effect `effect` with the
/// trigger pulled to `pull` (0 to 1).
fn level(effect: &Trigger, pull: f32) -> f32 {
    let at = pull.clamp(0.0, 1.0) * 10.0;
    let active = u16::from_le_bytes([effect[1], effect[2]]);
    let forces = u32::from_le_bytes([effect[3], effect[4], effect[5], effect[6]]);
    // A zone's strength, 0 to 8.
    let zone = |i: usize| match active >> i & 1 {
        0 => 0.0,
        _ => (forces >> (3 * i) & 7) as f32 + 1.0,
    };
    let strength = match effect[0] {
        // Vibration: the zone the trigger is in.
        0x26 => zone((at as usize).min(9)),
        // Resistance: blended between zones, and none at rest.
        0x21 => {
            let at = (at - 0.5).max(0.0);
            let (from, to) = (zone(at as usize), zone((at as usize + 1).min(9)));
            (from + (to - from) * at.fract()) * (at * 2.0).min(1.0)
        }
        // A gun's trigger: between the start and the break, soft at both.
        0x25 => {
            let (start, end) = (active.trailing_zeros() as f32, active.checked_ilog2().unwrap_or(0) as f32);
            ((effect[3] & 7) as f32 + 1.0) * ((at - start).min(end - at) * 2.0).clamp(0.0, 1.0)
        }
        _ => 0.0,
    };
    strength / 8.0
}

#[cfg(test)]
mod tests {
    use super::super::ps5_trigger::{Trigger as Effect, encode};
    use super::*;

    fn at(effect: Effect, pull: f32) -> f32 {
        level(&encode(effect), pull)
    }

    #[test]
    fn vibration_has_the_strength_of_the_zone_the_trigger_is_in() {
        let gun = Effect::Vibration { position: 4, amplitude: 8, frequency: 30 };
        assert_eq!(at(gun, 0.39), 0.0);
        assert_eq!(at(gun, 0.41), 1.0);
        assert_eq!(at(gun, 1.0), 1.0);
        let zones = Effect::MultiVibration { frequency: 45, amplitudes: [0, 0, 0, 0, 0, 4, 0, 0, 0, 8] };
        assert_eq!(at(zones, 0.55), 0.5);
        assert_eq!(at(zones, 0.65), 0.0);
        // The pad's own rule: no frequency, no vibration.
        assert_eq!(at(Effect::Vibration { position: 0, amplitude: 8, frequency: 0 }, 1.0), 0.0);
    }

    #[test]
    fn resistance_is_still_at_rest_and_rises_with_the_pull() {
        // The throttle's notch: one bump at 70 % of the pull.
        let notch = Effect::MultiFeedback([0, 0, 0, 0, 0, 0, 0, 4, 0, 0]);
        assert_eq!(at(notch, 0.0), 0.0);
        assert_eq!(at(notch, 0.5), 0.0);
        assert_eq!(at(notch, 0.75), 0.5);
        assert_eq!(at(notch, 1.0), 0.0);
        let brake = Effect::Feedback { position: 0, strength: 8 };
        assert_eq!(at(brake, 0.04), 0.0);
        assert!((0.1..0.9).contains(&at(brake, 0.07)));
        assert_eq!(at(brake, 1.0), 1.0);
    }

    #[test]
    fn a_weapon_shakes_up_to_the_break_only() {
        let weapon = Effect::Weapon { start: 3, end: 6, strength: 8 };
        assert_eq!(at(weapon, 0.3), 0.0);
        assert_eq!(at(weapon, 0.45), 1.0);
        assert_eq!(at(weapon, 0.6), 0.0);
        assert_eq!(at(weapon, 1.0), 0.0);
    }

    #[test]
    fn a_released_trigger_is_still_wherever_it_is() {
        for pull in [0.0, 0.5, 1.0, 2.0, -1.0] {
            assert_eq!(at(Effect::Off, pull), 0.0);
            assert_eq!(level(&[0; 11], pull), 0.0);
        }
    }

    #[test]
    fn only_the_pads_of_the_xbox_one_driver_have_trigger_motors() {
        let has = |path: &str| has_trigger_motors(&path.encode_utf16().collect::<Vec<_>>());
        // USB and the wireless adapter, whatever the pad; Bluetooth.
        assert!(has(r"\\?\hid#vid_045e&pid_02ff&ig_00#7&0&0&0000#{ec87f1e3-c13b-4100-b5f7-8b84d54260cb}"));
        assert!(has(
            r"\\?\HID#{00001812-0000-1000-8000-00805f9b34fb}&Dev&VID_045e&PID_0b13&REV_0523&0&IG_00#9&0&0&0000#{ec87f1e3-c13b-4100-b5f7-8b84d54260cb}"
        ));
        // An Xbox 360 pad, a virtual one, and another maker's of that protocol.
        assert!(!has(r"\\?\usb#vid_045e&pid_028e#01#{ec87f1e3-c13b-4100-b5f7-8b84d54260cb}"));
        assert!(!has(r"\\?\usb#vid_046d&pid_c21d#0#{ec87f1e3-c13b-4100-b5f7-8b84d54260cb}"));
        assert!(!has(""));
    }

    #[test]
    fn the_message_carries_the_triggers_after_the_body() {
        assert_eq!(message([0x80, 0x40, 0x20, 0x10]), [0, 0, 0x80, 0x40, 2, 1, 1, 0x20, 0x10]);
    }
}

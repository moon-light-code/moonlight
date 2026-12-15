//! Host pads through SDL3's gamepad API: XInput's pads, and those XInput
//! does not see, the DualShock 4 and the DualSense over USB and Bluetooth.
//! `SDL3.dll` is loaded at run time from the folder `LARP_SDL_PATH` names,
//! else from beside the executable; without it, or when SDL's gamepads do
//! not start, the pads come from XInput (`super::host`). The keyboard is
//! read as with XInput (`host::keys`).
//!
//! One thread owns SDL. It starts it, then every [`TICK`] updates the pads,
//! opens those that came and closes those that went, writes each slot's
//! state into a snapshot, and applies the motor speeds the title asked for.
//! [`Sdl::pad`] reads the snapshot and never calls SDL. Pads take the lowest
//! free slot in the order SDL lists them (the order they connected); a slot
//! is free again when its pad goes. A pad beyond the slots gets one when
//! one is free.
//!
//! SDL has no packet number: the thread counts the changes of each pad's
//! state it sees, and that count stands in for XInput's in the counters and
//! the edge lines ([`super::Packets`]): it rises by more than one between
//! two polls when the pad changed more than once between them.
//!
//! SDL's video subsystem is not started, so SDL makes no window to show;
//! its joystick code makes message-only windows, which no enumeration of
//! windows lists.

use std::ffi::{CStr, c_char, c_int, c_void};
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::sync::mpsc::{RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage,
};

use super::{
    A, B, DOWN, KeyState, LEFT, LEFT_SHOULDER, LEFT_STICK, MENU, Motors, PADS, Packets, PadState,
    RIGHT, RIGHT_SHOULDER, RIGHT_STICK, Rumbler, Source, UP, VIEW, X, Y, host, lock,
};

/// The thread's period. XInput is read at each poll (`super::POLL`, 8 ms);
/// a snapshot is at most this much older than SDL's state when a poll
/// reads it.
const TICK: Duration = Duration::from_millis(1);
/// How long the hub's start waits for SDL to start before it gives up on it.
const START_WAIT: Duration = Duration::from_secs(10);
/// SDL runs a rumble for a duration; the title, as XInput, sets a speed
/// that holds until the next. A speed is sent for this long and sent again
/// after [`RUMBLE_RESEND`] (SDL then only moves its end), so it holds until
/// the title changes it, and ends by itself should this thread stop.
const RUMBLE_HOLD_MS: u32 = 2000;
const RUMBLE_RESEND: Duration = Duration::from_secs(1);
/// A trigger at least this far down (of 32767) counts as down in the edge
/// lines: half way, as XInput's 128 of 255.
const TRIGGER_DOWN: i16 = 16384;

const SDL_INIT_GAMEPAD: u32 = 0x2000;
const SDL_SENSOR_GYRO: c_int = 2;
const SDL_EVENT_GAMEPAD_SENSOR_UPDATE: u32 = 0x659;
const SDL_GETEVENT: c_int = 2;

#[repr(C)]
#[derive(Clone, Copy)]
struct GamepadSensorEvent {
    _type: u32,
    _reserved: u32,
    _timestamp: u64,
    which: u32,
    sensor: i32,
    data: [f32; 3],
    sensor_timestamp: u64,
}

#[repr(C, align(8))]
#[derive(Clone, Copy)]
union SdlEvent {
    sensor: GamepadSensorEvent,
    padding: [u8; 128],
}
const SDL_GAMEPAD_BUTTON_RIGHT_PADDLE1: c_int = 16;
const SDL_GAMEPAD_BUTTON_LEFT_PADDLE1: c_int = 17;
const SDL_GAMEPAD_BUTTON_RIGHT_PADDLE2: c_int = 18;
const SDL_GAMEPAD_BUTTON_LEFT_PADDLE2: c_int = 19;
const SDL_GAMEPAD_BUTTON_TOUCHPAD: c_int = 20;
const SDL_GAMEPAD_BUTTON_MISC4: c_int = 23;

/// `SDL_GamepadButton` by position (south: Xbox A, PlayStation cross), and
/// our bit for it. Touchpad click (20) maps to `VIEW` alongside Back (4),
/// matching native PlayStation HID (`super::playstation`). Not given to the
/// title: guide, paddles, misc.
const BUTTONS: [(c_int, u32); 15] = [
    (0, A), // south
    (1, B), // east
    (2, X), // west
    (3, Y), // north
    (4, VIEW),
    (6, MENU), // start
    (7, LEFT_STICK),
    (8, RIGHT_STICK),
    (9, LEFT_SHOULDER),
    (10, RIGHT_SHOULDER),
    (11, UP),
    (12, DOWN),
    (13, LEFT),
    (14, RIGHT),
    (20, VIEW), // touchpad click
];
/// `SDL_GamepadAxis`: left x and y, right x and y, left and right trigger.
const AXES: usize = 6;

/// SDL's hints for a process that is not SDL's app, set before it starts
/// (`SDL_hints.h`).
const HINTS: [(&CStr, &CStr); 3] = [
    // SDL would set the system timer to 1 ms for the process: the title's
    // timing would then differ with SDL3.dll there or not.
    (c"SDL_TIMER_RESOLUTION", c"0"),
    // SDL would turn SIGINT and SIGTERM into a quit event nobody here reads
    // (documented for POSIX; set wherever).
    (c"SDL_NO_SIGNAL_HANDLERS", c"1"),
    // The pads are read whatever window has focus, as XInput reads them;
    // focus is the layer's to judge (the keyboard's).
    (c"SDL_JOYSTICK_ALLOW_BACKGROUND_EVENTS", c"1"),
];

/// Hints that keep SDL away from Sony's pads (its HIDAPI drivers and its
/// gamepad list), so the layer's own HID reader (`playstation.rs`) owns them:
/// only that reader sends the title's adaptive-trigger effects, light bar and
/// PS5 rumble. SDL would otherwise read them first and the HID reader would
/// stand aside (larpcity/larp's docs: "Not with SDL3.dll").
const PS_TO_HID_HINTS: [(&CStr, &CStr); 3] = [
    (c"SDL_JOYSTICK_HIDAPI_PS4", c"0"),
    (c"SDL_JOYSTICK_HIDAPI_PS5", c"0"),
    (
        c"SDL_GAMECONTROLLER_IGNORE_DEVICES",
        c"0x054C/0x05C4,0x054C/0x09CC,0x054C/0x0BA0,0x054C/0x0CE6,0x054C/0x0DF2",
    ),
];

/// An explicit Native preference takes precedence over an inherited
/// LARP_DS_SDL=1. Otherwise keep SDL and disabled-reader overrides.
fn prefer_hid(mode: super::playstation::Mode, sdl_requested: bool) -> bool {
    use super::playstation::Mode;
    match mode {
        Mode::Native => true,
        Mode::Off => false,
        Mode::Auto | Mode::Both => !sdl_requested,
    }
}

fn ps_pads_to_hid() -> bool {
    prefer_hid(
        super::playstation::mode(),
        std::env::var("LARP_DS_SDL").is_ok_and(|v| v.trim() == "1"),
    )
}

type Gamepad = *mut c_void;
type HidDevice = *mut c_void;
type Export = unsafe extern "system" fn() -> isize;

const TRITON_HAPTIC_COMMAND_REPORT_ID: u8 = 0x82;
const TRITON_HAPTIC_COMMAND_REPORT_LEN: usize = 4;

/// The 0x82 command report uses zero-based trackpad indexes, not the 1/2
/// side mask used by other Triton messages (for example the feature report).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TritonTrackpadSide {
    Left,
    Right,
}

impl TritonTrackpadSide {
    const fn report_value(self) -> u8 {
        match self {
            Self::Left => 0,
            Self::Right => 1,
        }
    }
}

fn encode_trackpad_haptic(
    side: TritonTrackpadSide,
    effect: super::steam::HapticEffect,
) -> [u8; TRITON_HAPTIC_COMMAND_REPORT_LEN] {
    [
        TRITON_HAPTIC_COMMAND_REPORT_ID,
        side.report_value(),
        effect.command,
        effect.gain_db as u8,
    ]
}

/// Optional public SDL HIDAPI entry points used for a second, write-only-in-
/// practice handle. The gamepad handle remains owned by SDL's input driver.
#[derive(Clone, Copy)]
struct HidApi {
    get_joystick_path_for_id: unsafe extern "C" fn(u32) -> *const c_char,
    open_path: unsafe extern "C" fn(*const c_char) -> HidDevice,
    write: unsafe extern "C" fn(HidDevice, *const u8, usize) -> c_int,
    close: unsafe extern "C" fn(HidDevice),
}

/// The SDL functions used, with their signatures from SDL 3.4's headers.
macro_rules! api {
    ($($field:ident: $name:literal => $ty:ty,)*) => {
        struct Api {
            $($field: $ty,)*
            hid: Option<HidApi>,
        }

        impl Api {
            fn bind(find: impl Fn(&CStr) -> Result<Export, String>) -> Result<Api, String> {
                // Trackpad haptics are optional: an older or reduced SDL build
                // must not prevent ordinary gamepad input from starting.
                let hid = (|| -> Option<HidApi> {
                    Some(HidApi {
                        get_joystick_path_for_id: unsafe {
                            std::mem::transmute::<Export, unsafe extern "C" fn(u32) -> *const c_char>(
                                find(c"SDL_GetJoystickPathForID").ok()?
                            )
                        },
                        open_path: unsafe {
                            std::mem::transmute::<Export, unsafe extern "C" fn(*const c_char) -> HidDevice>(
                                find(c"SDL_hid_open_path").ok()?
                            )
                        },
                        write: unsafe {
                            std::mem::transmute::<Export, unsafe extern "C" fn(HidDevice, *const u8, usize) -> c_int>(
                                find(c"SDL_hid_write").ok()?
                            )
                        },
                        close: unsafe {
                            std::mem::transmute::<Export, unsafe extern "C" fn(HidDevice)>(
                                find(c"SDL_hid_close").ok()?
                            )
                        },
                    })
                })();
                Ok(Api {
                    $($field: {
                        let f = find($name)?;
                        // SAFETY: SDL's export of that name, of that signature.
                        unsafe { std::mem::transmute::<Export, $ty>(f) }
                    },)*
                    hid,
                })
            }
        }
    };
}

api! {
    get_version: c"SDL_GetVersion" => unsafe extern "C" fn() -> c_int,
    set_main_ready: c"SDL_SetMainReady" => unsafe extern "C" fn(),
    set_hint: c"SDL_SetHint" => unsafe extern "C" fn(*const c_char, *const c_char) -> bool,
    init: c"SDL_Init" => unsafe extern "C" fn(u32) -> bool,
    quit: c"SDL_Quit" => unsafe extern "C" fn(),
    get_error: c"SDL_GetError" => unsafe extern "C" fn() -> *const c_char,
    free: c"SDL_free" => unsafe extern "C" fn(*mut c_void),
    set_joystick_events_enabled: c"SDL_SetJoystickEventsEnabled" => unsafe extern "C" fn(bool),
    set_gamepad_events_enabled: c"SDL_SetGamepadEventsEnabled" => unsafe extern "C" fn(bool),
    set_event_enabled: c"SDL_SetEventEnabled" => unsafe extern "C" fn(u32, bool),
    peep_events: c"SDL_PeepEvents" => unsafe extern "C" fn(*mut SdlEvent, c_int, c_int, u32, u32) -> c_int,
    update_gamepads: c"SDL_UpdateGamepads" => unsafe extern "C" fn(),
    get_gamepads: c"SDL_GetGamepads" => unsafe extern "C" fn(*mut c_int) -> *mut u32,
    open_gamepad: c"SDL_OpenGamepad" => unsafe extern "C" fn(u32) -> Gamepad,
    close_gamepad: c"SDL_CloseGamepad" => unsafe extern "C" fn(Gamepad),
    gamepad_connected: c"SDL_GamepadConnected" => unsafe extern "C" fn(Gamepad) -> bool,
    get_gamepad_name: c"SDL_GetGamepadName" => unsafe extern "C" fn(Gamepad) -> *const c_char,
    get_gamepad_vendor_for_id: c"SDL_GetGamepadVendorForID" => unsafe extern "C" fn(u32) -> u16,
    get_gamepad_product_for_id: c"SDL_GetGamepadProductForID" => unsafe extern "C" fn(u32) -> u16,
    get_gamepad_button: c"SDL_GetGamepadButton" => unsafe extern "C" fn(Gamepad, c_int) -> bool,
    get_gamepad_axis: c"SDL_GetGamepadAxis" => unsafe extern "C" fn(Gamepad, c_int) -> i16,
    get_num_gamepad_touchpads: c"SDL_GetNumGamepadTouchpads" => unsafe extern "C" fn(Gamepad) -> c_int,
    get_gamepad_touchpad_finger: c"SDL_GetGamepadTouchpadFinger" => unsafe extern "C" fn(Gamepad, c_int, c_int, *mut bool, *mut f32, *mut f32, *mut f32) -> bool,
    gamepad_has_sensor: c"SDL_GamepadHasSensor" => unsafe extern "C" fn(Gamepad, c_int) -> bool,
    set_gamepad_sensor_enabled: c"SDL_SetGamepadSensorEnabled" => unsafe extern "C" fn(Gamepad, c_int, bool) -> bool,
    rumble_gamepad: c"SDL_RumbleGamepad" => unsafe extern "C" fn(Gamepad, u16, u16, u32) -> bool,
}

impl Api {
    /// `SDL3.dll` from `LARP_SDL_PATH`'s folder or the executable's, and its
    /// path.
    fn load() -> Result<(Api, PathBuf), String> {
        let folder = match std::env::var_os("LARP_SDL_PATH").filter(|p| !p.is_empty()) {
            Some(folder) => PathBuf::from(folder),
            None => std::env::current_exe()
                .map_err(|e| format!("no SDL3.dll: the executable's folder is not known ({e})"))?
                .parent()
                .map(PathBuf::from)
                .unwrap_or_default(),
        };
        let path = folder.join("SDL3.dll");
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: a terminated path.
        let module = unsafe { LoadLibraryW(wide.as_ptr()) };
        if module.is_null() {
            return Err(format!(
                "SDL3.dll not loaded from {} ({}; LARP_SDL_PATH names its folder)",
                path.display(),
                std::io::Error::last_os_error()
            ));
        }
        let api = Api::bind(|name| {
            // SAFETY: a loaded module and a terminated name.
            unsafe { GetProcAddress(module, name.as_ptr().cast()) }
                .ok_or_else(|| format!("{} has no {}", path.display(), name.to_string_lossy()))
        })?;
        Ok((api, path))
    }

    /// SDL's message for the last error on this thread.
    fn error(&self) -> String {
        // SAFETY: SDL's own string, valid until its next call on this thread.
        unsafe { text((self.get_error)()) }
    }

    /// Open a second HIDAPI handle for the exact collection SDL assigned to
    /// this joystick. On Windows HIDAPI opens with shared read/write access,
    /// so this output handle does not take ownership of SDL's input stream.
    fn open_haptics(&self, id: u32) -> Option<HidDevice> {
        let hid = self.hid?;
        // SAFETY: SDL returns a borrowed path for this live joystick ID.
        let path = unsafe { (hid.get_joystick_path_for_id)(id) };
        if path.is_null() {
            return None;
        }
        // SAFETY: the path is the UTF-8 device path returned by SDL.
        let handle = unsafe { (hid.open_path)(path) };
        (!handle.is_null()).then_some(handle)
    }

    fn close_haptics(&self, handle: HidDevice) {
        if let Some(hid) = self.hid {
            // SAFETY: this is an open handle returned by SDL_hid_open_path.
            unsafe { (hid.close)(handle) };
        }
    }

    /// Triton report 0x82 carries finite pad-local click/tick commands.
    /// Only typed effects emitted by the Steam mapper can reach this writer.
    fn write_trackpad_haptic(
        &self,
        handle: HidDevice,
        side: TritonTrackpadSide,
        effect: super::steam::HapticEffect,
    ) -> Result<usize, c_int> {
        let Some(hid) = self.hid else {
            return Err(-1);
        };
        let report = encode_trackpad_haptic(side, effect);
        // Windows HIDAPI pads short output reports to the descriptor's
        // maximum output-report length. A successful write can therefore
        // return more than this four-byte command; only short/failed writes
        // are errors.
        // SAFETY: an open HIDAPI handle and the fixed-size Triton report.
        let written = unsafe { (hid.write)(handle, report.as_ptr(), report.len()) };
        if hid_write_succeeded(written, report.len()) {
            Ok(written as usize)
        } else {
            Err(written)
        }
    }

    /// Reads one finger from one of Triton's two SDL touchpads.
    fn touchpad(&self, gamepad: Gamepad, index: c_int) -> super::steam::Touch {
        // SAFETY: all SDL access is confined to this thread and the pad is open.
        if unsafe { (self.get_num_gamepad_touchpads)(gamepad) } <= index {
            return super::steam::Touch::default();
        }
        let (mut down, mut x, mut y, mut pressure) = (false, 0.5, 0.5, 0.0);
        // SAFETY: pointers refer to writable locals and finger zero is queried on an open pad.
        let ok = unsafe {
            (self.get_gamepad_touchpad_finger)(
                gamepad, index, 0, &mut down, &mut x, &mut y, &mut pressure,
            )
        };
        if !ok || !x.is_finite() || !y.is_finite() || !pressure.is_finite() {
            return super::steam::Touch::default();
        }
        super::steam::Touch {
            down,
            x: x.clamp(0.0, 1.0),
            y: y.clamp(0.0, 1.0),
        }
    }

    /// Reads only the fresh gyro event for this SDL joystick instance.
    fn sensor_samples(&self) -> [Option<(u32, [f32; 3], u64)>; PADS] {
        let mut events = [SdlEvent { padding: [0; 128] }; 64];
        // SAFETY: PeepEvents writes at most 64 complete SDL_Event unions into
        // this array. the SDL queue is read on the SDL-owning polling thread.
        let count = unsafe {
            (self.peep_events)(
                events.as_mut_ptr(),
                events.len() as c_int,
                SDL_GETEVENT,
                SDL_EVENT_GAMEPAD_SENSOR_UPDATE,
                SDL_EVENT_GAMEPAD_SENSOR_UPDATE,
            )
        };
        let mut samples: [Option<(u32, [f32; 3], u64)>; PADS] = [None; PADS];
        for event in events.iter().take(count.max(0) as usize) {
            // SAFETY: the requested event range contains only sensor updates.
            let event = unsafe { event.sensor };
            if event.sensor == SDL_SENSOR_GYRO
                && event.sensor_timestamp != 0
                && event.data.iter().all(|value| value.is_finite())
            {
                let sample = (event.which, event.data, event.sensor_timestamp);
                let slot = samples
                    .iter()
                    .position(|slot| slot.as_ref().is_some_and(|(which, _, _)| *which == event.which))
                    .or_else(|| samples.iter().position(Option::is_none));
                if let Some(slot) = slot {
                    samples[slot] = Some(sample);
                }
            }
        }
        samples
    }

    /// The current extended state of an opened Steam Controller.
    fn steam_input(&self, gamepad: Gamepad, gyro: Option<([f32; 3], u64)>) -> super::steam::Input {
        let left = self.touchpad(gamepad, 0);
        let right = self.touchpad(gamepad, 1);
        let (gyro_data, gyro_timestamp_ns, gyro_valid) = gyro
            .map(|(data, timestamp)| (data, timestamp, true))
            .unwrap_or(([0.0; 3], 0, false));
        // SDL's Triton mapping exposes: paddle1/2/3/4 = right-upper,
        // left-upper, right-lower, left-lower; TOUCHPAD = left click,
        // MISC2 = right click, MISC4 = right-stick touch.
        let button = |index| unsafe { (self.get_gamepad_button)(gamepad, index) };
        super::steam::Input {
            left,
            right,
            left_click: button(SDL_GAMEPAD_BUTTON_TOUCHPAD),
            right_stick_touch: button(SDL_GAMEPAD_BUTTON_MISC4),
            gyro: gyro_data,
            gyro_valid,
            gyro_timestamp_ns,
            paddles: [
                button(SDL_GAMEPAD_BUTTON_LEFT_PADDLE1),
                button(SDL_GAMEPAD_BUTTON_LEFT_PADDLE2),
                button(SDL_GAMEPAD_BUTTON_RIGHT_PADDLE1),
                button(SDL_GAMEPAD_BUTTON_RIGHT_PADDLE2),
            ],
        }
    }

    /// The pads SDL lists now, in the order they connected; `None` when SDL
    /// fails to say.
    fn gamepads(&self) -> Option<Vec<u32>> {
        let mut count = 0;
        // SAFETY: room for the count.
        let list = unsafe { (self.get_gamepads)(&mut count) };
        if list.is_null() {
            return None;
        }
        // SAFETY: SDL's array of `count` ids, freed with SDL_free.
        let ids = unsafe { std::slice::from_raw_parts(list, count.max(0) as usize) }.to_vec();
        // SAFETY: as above.
        unsafe { (self.free)(list.cast()) };
        Some(ids)
    }
}

fn hid_write_succeeded(written: c_int, requested: usize) -> bool {
    written >= 0 && (written as usize) >= requested
}

#[cfg(test)]
mod haptic_transport_tests {
    use super::*;

    #[test]
    fn windows_hidapi_padded_output_report_counts_as_success() {
        assert!(hid_write_succeeded(4, 4));
        assert!(hid_write_succeeded(10, 4));
        assert!(!hid_write_succeeded(3, 4));
        assert!(!hid_write_succeeded(0, 4));
        assert!(!hid_write_succeeded(-1, 4));
    }

    #[test]
    fn command_report_uses_zero_based_trackpad_indexes() {
        use super::super::steam::HapticEffect;

        assert_eq!(
            encode_trackpad_haptic(
                TritonTrackpadSide::Left,
                HapticEffect { command: 0x01, gain_db: -3 },
            ),
            [0x82, 0x00, 0x01, 0xFD],
        );
        assert_eq!(
            encode_trackpad_haptic(
                TritonTrackpadSide::Right,
                HapticEffect { command: 0x02, gain_db: -14 },
            ),
            [0x82, 0x01, 0x02, 0xF2],
        );
    }
}

/// A C string of SDL's, or "" for none.
///
/// # Safety
/// `s` is null or a terminated string.
unsafe fn text(s: *const c_char) -> String {
    if s.is_null() {
        String::new()
    } else {
        // SAFETY: the caller's.
        unsafe { CStr::from_ptr(s) }.to_string_lossy().into_owned()
    }
}

fn is_playstation_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("dualsense")
        || lower.contains("dualshock")
        || lower.contains("playstation")
        || lower.contains("ps5")
        || lower.contains("ps4")
        || lower.contains("sony")
}

/// A slot's pad as the poll reads it.
#[derive(Clone, Copy)]
struct Snapshot {
    id: u32,
    state: PadState,
    /// What is down, in [`Packets`]' layout.
    down: u32,
    /// The changes of the slot's state the thread has seen.
    changes: u32,
    /// Whether this pad is a PlayStation controller (DualSense / DualShock 4).
    is_playstation: bool,
}

/// Between the thread and the source.
struct Shared {
    pads: Mutex<[Option<Snapshot>; PADS]>,
    /// The motor speeds the title asked for last per slot (low, high) that
    /// the thread has not sent yet.
    rumble: Mutex<[Option<Motors>; PADS]>,
}

/// The source: SDL's pads, the keyboard as with XInput.
pub(super) struct Sdl {
    shared: Arc<Shared>,
    packets: Packets,
}

impl Source for Sdl {
    fn pad(&mut self, slot: usize) -> Option<(PadState, u32)> {
        let Some(pad) = lock(&self.shared.pads)[slot] else {
            self.packets.gone(slot);
            return None;
        };
        self.packets.read(slot, pad.changes, pad.down);
        Some((pad.state, pad.id))
    }

    fn pad_is_playstation(&self, slot: usize) -> bool {
        lock(&self.shared.pads)[slot].is_some_and(|p| p.is_playstation)
    }

    fn keys(&mut self) -> Vec<KeyState> {
        host::keys()
    }

    /// Leaves the speeds for the thread, which owns SDL.
    fn rumbler(&self) -> Rumbler {
        let shared = self.shared.clone();
        Box::new(move |slot, request| lock(&shared.rumble)[slot] = Some(request))
    }
}

/// Starts SDL on a thread of its own and, once its gamepads run and the pads
/// there are open, the source over them; why not, when it does not start.
pub(super) fn start() -> Result<Box<dyn Source>, String> {
    let shared = Arc::new(Shared {
        pads: Mutex::new([None; PADS]),
        rumble: Mutex::new([None; PADS]),
    });
    // Unbuffered: a thread that starts after the wait gave up finds no one
    // to tell, and stops SDL.
    let (ready, started) = std::sync::mpsc::sync_channel(0);
    let theirs = shared.clone();
    std::thread::spawn(move || {
        larp_tracy::thread_name("gameinput: sdl");
        run(ready, &theirs);
    });
    match started.recv_timeout(START_WAIT) {
        Ok(Ok(what)) => {
            tracing::info!("host pads: from {what}");
            Ok(Box::new(Sdl {
                shared,
                packets: Packets::default(),
            }))
        }
        Ok(Err(why)) => Err(why),
        Err(RecvTimeoutError::Timeout) => Err(format!(
            "SDL's gamepads did not start within {} s",
            START_WAIT.as_secs()
        )),
        Err(RecvTimeoutError::Disconnected) => Err("SDL's thread ended before SDL started".into()),
    }
}

/// SDL loaded, its hints set and its gamepads started.
fn sdl() -> Result<(Api, String), String> {
    let (api, path) = Api::load()?;
    // SAFETY: SDL's functions, called on the one thread that calls SDL, with
    // terminated strings.
    unsafe {
        // SDL_Init refuses a process whose entry point is not SDL's without it.
        (api.set_main_ready)();
        for (name, value) in HINTS {
            (api.set_hint)(name.as_ptr(), value.as_ptr());
        }
        if ps_pads_to_hid() {
            for (name, value) in PS_TO_HID_HINTS {
                (api.set_hint)(name.as_ptr(), value.as_ptr());
            }
            tracing::info!("host pads: PlayStation pads left to the HID reader (adaptive triggers, light bar, rumble). LARP_DS_SDL=1 selects SDL in Auto or Both mode only");
        }
        if !(api.init)(SDL_INIT_GAMEPAD) {
            let why = api.error();
            (api.quit)();
            return Err(format!("SDL's gamepads did not start: {why}"));
        }
        // Read pad state directly; only the timestamped gyro event type is enabled.
        (api.set_joystick_events_enabled)(false);
        (api.set_gamepad_events_enabled)(false);
        // Keep only timestamped sensor updates; unrelated SDL events remain
        // disabled so this private polling thread cannot accumulate input events.
        (api.set_event_enabled)(SDL_EVENT_GAMEPAD_SENSOR_UPDATE, true);
    }
    // SAFETY: as above.
    let version = unsafe { (api.get_version)() };
    let what = format!(
        "SDL {}.{}.{} ({})",
        version / 1_000_000,
        version / 1000 % 1000,
        version % 1000,
        path.display()
    );
    Ok((api, what))
}

/// A pad SDL opened, in a slot.
struct Pad {
    id: u32,
    gamepad: Gamepad,
    name: String,
    raw: Raw,
    state: PadState,
    is_steam: bool,
    steam: Option<SteamPad>,
    /// The speeds being held, and when they were last sent.
    rumble: Option<(Motors, Instant)>,
    /// Separate shared-access HID handle used only for finite trackpad haptics.
    haptics: Option<HidDevice>,
}

struct SteamPad {
    processor: super::steam::Processor,
    settings: super::steam::Settings,
    gyro_enabled: bool,
}

/// A pad's state as SDL gives it: our button bits, the axes.
#[derive(Clone, Copy, Default, PartialEq)]
struct Raw {
    buttons: u32,
    axes: [i16; AXES],
}

fn buttons_from(mut pressed: impl FnMut(c_int) -> bool) -> u32 {
    BUTTONS
        .iter()
        .filter(|&&(button, _)| pressed(button))
        .fold(0, |all, (_, bit)| all | bit)
}

fn state_down(state: PadState) -> u32 {
    u32::from(host::xinput_buttons(state.buttons))
        | u32::from(state.left_trigger >= 0.5) << 16
        | u32::from(state.right_trigger >= 0.5) << 17
}

impl Raw {
    fn read(api: &Api, gamepad: Gamepad, is_steam: bool) -> Raw {
        // SAFETY: an open gamepad and SDL's button and axis numbers. SDL maps
        // Triton's left touchpad click to public TOUCHPAD (20); unlike Sony's
        // click it must not become the title's View button.
        unsafe {
            Raw {
                buttons: buttons_from(|button| {
                    (button != SDL_GAMEPAD_BUTTON_TOUCHPAD || !is_steam)
                        && (api.get_gamepad_button)(gamepad, button)
                }),
                axes: std::array::from_fn(|axis| (api.get_gamepad_axis)(gamepad, axis as c_int)),
            }
        }
    }

    /// Raw values, no dead zone, as XInput's (`host::convert`): sticks -1
    /// to 1 with up positive (SDL's y is positive down), triggers 0 to 1.
    fn state(&self) -> PadState {
        let [
            left_x,
            left_y,
            right_x,
            right_y,
            left_trigger,
            right_trigger,
        ] = self.axes.map(f32::from);
        let stick = |v: f32| (v / 32767.0).clamp(-1.0, 1.0);
        let trigger = |v: f32| (v / 32767.0).clamp(0.0, 1.0);
        PadState {
            buttons: self.buttons,
            left_trigger: trigger(left_trigger),
            right_trigger: trigger(right_trigger),
            left_x: stick(left_x),
            left_y: stick(-left_y),
            right_x: stick(right_x),
            right_y: stick(-right_y),
        }
    }

    /// What is down, in [`Packets`]' layout: XInput's button bits, the
    /// triggers past half way above them.
    fn down(&self) -> u32 {
        u32::from(host::xinput_buttons(self.buttons))
            | u32::from(self.axes[4] >= TRIGGER_DOWN) << 16
            | u32::from(self.axes[5] >= TRIGGER_DOWN) << 17
    }
}

/// What the thread keeps across ticks.
struct Thread<'a> {
    api: Api,
    shared: &'a Shared,
    pads: [Option<Pad>; PADS],
    /// Per slot, the changes of its state seen, a pad coming counting as
    /// one: it only rises, whichever pad is in the slot.
    changes: [u32; PADS],
    /// Pads SDL did not open, not tried again while it lists them.
    refused: Vec<u32>,
    /// SDL refused a rumble (said once).
    rumble_refused: bool,
    steam_settings: super::steam::Settings,
}

/// The thread that owns SDL: starts it, tells `ready` how it went, then
/// ticks for as long as the process runs.
fn run(ready: SyncSender<Result<String, String>>, shared: &Shared) {
    let (api, what) = match sdl() {
        Ok(started) => started,
        Err(why) => {
            let _ = ready.send(Err(why));
            return;
        }
    };
    let mut thread = Thread {
        api,
        shared,
        pads: [const { None }; PADS],
        changes: [0; PADS],
        refused: Vec::new(),
        rumble_refused: false,
        steam_settings: super::steam::Settings::from_env(),
    };
    // The first poll sees the pads there are.
    thread.tick();
    if ready.send(Ok(what)).is_err() {
        thread.stop();
        return;
    }
    loop {
        std::thread::sleep(TICK);
        thread.tick();
    }
}

impl Thread<'_> {
    fn tick(&mut self) {
        pump();
        // SAFETY: SDL's call, on its thread.
        unsafe { (self.api.update_gamepads)() };
        self.plug();
        self.read();
        self.rumble();
    }

    /// Closes the pads that went, opens those that came.
    fn plug(&mut self) {
        let Some(listed) = self.api.gamepads() else {
            return;
        };
        for slot in 0..PADS {
            let Some(pad) = &self.pads[slot] else {
                continue;
            };
            // SAFETY: an open gamepad.
            if listed.contains(&pad.id) && unsafe { (self.api.gamepad_connected)(pad.gamepad) } {
                continue;
            }
            tracing::info!(slot, "host pads: disconnected: {}", pad.name);
            let pad = self.pads[slot].take().expect("checked above");
            if let Some(handle) = pad.haptics {
                self.api.close_haptics(handle);
            }
            // SAFETY: an open gamepad, closed once.
            unsafe { (self.api.close_gamepad)(pad.gamepad) };
            lock(&self.shared.pads)[slot] = None;
        }
        self.refused.retain(|id| listed.contains(id));
        for id in listed {
            if self.refused.contains(&id) || self.pads.iter().flatten().any(|p| p.id == id) {
                continue;
            }
            let Some(slot) = self.pads.iter().position(Option::is_none) else {
                return;
            };
            // SAFETY: an id SDL listed.
            let gamepad = unsafe { (self.api.open_gamepad)(id) };
            if gamepad.is_null() {
                tracing::warn!(
                    id,
                    "host pads: SDL did not open a pad, it is left out: {}",
                    self.api.error()
                );
                self.refused.push(id);
                continue;
            }
            // SAFETY: an open gamepad; its name or null.
            let name = unsafe { text((self.api.get_gamepad_name)(gamepad)) };
            let is_playstation = is_playstation_name(&name);
            // SDL's public VID/PID API is stable since SDL 3.2. Identify Triton
            // by hardware IDs, never by its localized/display name.
            let vendor = unsafe { (self.api.get_gamepad_vendor_for_id)(id) };
            let product = unsafe { (self.api.get_gamepad_product_for_id)(id) };
            let is_steam = super::steam::is_device(vendor, product);
            tracing::info!(slot, is_playstation, is_steam, vendor = format_args!("{vendor:#06x}"), product = format_args!("{product:#06x}"), "host pads: connected: {name}");
            let raw = Raw::read(&self.api, gamepad, is_steam);
            let state = raw.state();
            let haptics = if is_steam && self.steam_settings.haptics_enabled() {
                let handle = self.api.open_haptics(id);
                if handle.is_none() {
                    tracing::warn!(slot, "Steam Controller trackpad haptics unavailable: SDL HIDAPI output handle could not be opened");
                }
                handle
            } else {
                None
            };
            let steam = if is_steam && self.steam_settings.enabled {
                let wants_gyro = self.steam_settings.gyro_enabled();
                let has_gyro = wants_gyro && unsafe { (self.api.gamepad_has_sensor)(gamepad, SDL_SENSOR_GYRO) };
                let gyro_enabled = has_gyro && unsafe {
                    (self.api.set_gamepad_sensor_enabled)(gamepad, SDL_SENSOR_GYRO, true)
                };
                if wants_gyro && !gyro_enabled {
                    tracing::warn!(slot, "Steam Controller gyro is unavailable; touchpads and buttons remain enabled");
                }
                Some(SteamPad {
                    processor: super::steam::Processor::default(),
                    settings: self.steam_settings,
                    gyro_enabled,
                })
            } else {
                None
            };
            if is_steam && self.steam_settings.enabled {
                let touchpads = unsafe { (self.api.get_num_gamepad_touchpads)(gamepad) };
                tracing::info!(slot, touchpads, "Steam Controller 2026 extended input enabled");
            }
            self.pads[slot] = Some(Pad {
                id,
                gamepad,
                name,
                raw,
                state,
                is_steam,
                steam,
                rumble: None,
                haptics,
            });
            self.changes[slot] = self.changes[slot].wrapping_add(1);
            lock(&self.shared.pads)[slot] = Some(Snapshot {
                id,
                state,
                down: if is_steam { state_down(state) } else { raw.down() },
                changes: self.changes[slot],
                is_playstation,
            });
        }
    }

    /// The open pads' states into the snapshot.
    fn read(&mut self) {
        // Avoid touching SDL's event queue or reserving the sensor buffer when
        // no enabled Steam pad is currently consuming gyro input.
        let read_gyro = self.pads.iter().flatten().any(|pad| {
            pad.steam.as_ref().is_some_and(|steam| steam.gyro_enabled)
        });
        let sensor_samples = if read_gyro {
            self.api.sensor_samples()
        } else {
            [None; PADS]
        };
        let mut changed = [None; PADS];
        for (slot, pad) in self.pads.iter_mut().enumerate() {
            let Some(pad) = pad else {
                continue;
            };
            let raw = Raw::read(&self.api, pad.gamepad, pad.is_steam);
            let mut state = raw.state();
            let mut down = raw.down();
            if let Some(steam) = &mut pad.steam {
                let sample = if steam.gyro_enabled {
                    sensor_samples
                        .iter()
                        .flatten()
                        .find(|(which, _, _)| *which == pad.id)
                        .map(|(_, data, timestamp)| (*data, *timestamp))
                } else {
                    None
                };
                let input = self.api.steam_input(pad.gamepad, sample);
                let output = steam.processor.update(input, state, steam.settings);
                state = output.pad;
                down = state_down(state);
                if output.mouse_delta != [0, 0] {
                    crate::mouselook::add_controller_delta(output.mouse_delta[0], output.mouse_delta[1]);
                }
                if let (Some(handle), Some(_)) = (pad.haptics, self.api.hid) {
                    let mut failed = false;
                    for (side, effect) in [
                        (TritonTrackpadSide::Left, output.haptics.left),
                        (TritonTrackpadSide::Right, output.haptics.right),
                    ] {
                        let Some(effect) = effect else {
                            continue;
                        };
                        if let Err(written) = self.api.write_trackpad_haptic(handle, side, effect) {
                            tracing::warn!(
                                slot,
                                side = side.report_value(),
                                command = effect.command,
                                gain_db = effect.gain_db,
                                written,
                                "Steam Controller trackpad haptics disabled after an HID output write failed"
                            );
                            failed = true;
                            break;
                        }
                    }
                    if failed {
                        if let Some(handle) = pad.haptics.take() {
                            self.api.close_haptics(handle);
                        }
                        tracing::warn!(slot, "Steam Controller trackpad haptics disabled after an HID output write failed");
                    }
                }
            }
            let state_changed = raw != pad.raw || state != pad.state;
            pad.raw = raw;
            pad.state = state;
            if state_changed {
                self.changes[slot] = self.changes[slot].wrapping_add(1);
                changed[slot] = Some(Snapshot {
                    id: pad.id,
                    state,
                    down,
                    changes: self.changes[slot],
                    is_playstation: is_playstation_name(&pad.name),
                });
            }
        }
        if changed.iter().any(Option::is_some) {
            let mut snapshot = lock(&self.shared.pads);
            for (slot, pad) in changed.into_iter().enumerate() {
                if pad.is_some() {
                    snapshot[slot] = pad;
                }
            }
        }
    }

    /// Sends the speeds the title asked for, and again those held (a request
    /// for an empty slot is dropped, as XInput's fails); 0, 0 stops.
    fn rumble(&mut self) {
        let asked = std::mem::take(&mut *lock(&self.shared.rumble));
        for (slot, pad) in self.pads.iter_mut().enumerate() {
            let Some(pad) = pad else {
                continue;
            };
            let held = pad
                .rumble
                .filter(|(request, sent)| {
                    request.speeds() == (0, 0) || sent.elapsed() >= RUMBLE_RESEND
                })
                .map(|(request, _)| request);
            let Some(request) = asked[slot].or(held) else {
                continue;
            };
            let speeds @ (low, high) = request.speeds();
            let stop = speeds == (0, 0);
            // SAFETY: an open gamepad.
            let sent = unsafe {
                (self.api.rumble_gamepad)(
                    pad.gamepad,
                    low,
                    high,
                    if stop { 0 } else { RUMBLE_HOLD_MS },
                )
            };
            if !sent && !self.rumble_refused {
                self.rumble_refused = true;
                tracing::warn!(
                    slot,
                    "host pads: SDL refused a rumble, the pad stays still: {}",
                    self.api.error()
                );
            }
            pad.rumble = (!stop).then(|| (request, Instant::now()));
        }
    }

    /// Closes the pads and stops SDL.
    fn stop(&mut self) {
        for pad in self.pads.iter_mut().filter_map(Option::take) {
            if let Some(handle) = pad.haptics {
                self.api.close_haptics(handle);
            }
            // SAFETY: an open gamepad, closed once.
            unsafe { (self.api.close_gamepad)(pad.gamepad) };
        }
        // SAFETY: SDL's call, on the thread that started it.
        unsafe { (self.api.quit)() };
    }
}

/// The messages of this thread's windows: any window SDL made on it gets
/// them here, as an app's event loop would give them.
fn pump() {
    // SAFETY: room for a message; a message taken is handed on as is.
    unsafe {
        let mut message: MSG = std::mem::zeroed();
        while PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_native_wins_over_sdl_without_changing_other_modes() {
        use super::super::playstation::Mode;
        for sdl in [false, true] {
            assert!(prefer_hid(Mode::Native, sdl));
            assert!(!prefer_hid(Mode::Off, sdl));
            assert_eq!(prefer_hid(Mode::Auto, sdl), !sdl);
            assert_eq!(prefer_hid(Mode::Both, sdl), !sdl);
        }
    }

    #[test]
    fn touchpad_click_and_back_both_map_to_view() {
        const SDL_GAMEPAD_BUTTON_BACK: c_int = 4;
        const SDL_GAMEPAD_BUTTON_TOUCHPAD: c_int = 20;

        assert_eq!(buttons_from(|b| b == SDL_GAMEPAD_BUTTON_TOUCHPAD), VIEW);
        assert_eq!(buttons_from(|b| b == SDL_GAMEPAD_BUTTON_BACK), VIEW);
        assert_eq!(
            buttons_from(|b| b == SDL_GAMEPAD_BUTTON_TOUCHPAD || b == SDL_GAMEPAD_BUTTON_BACK),
            VIEW
        );

        let raw = Raw {
            buttons: buttons_from(|b| b == SDL_GAMEPAD_BUTTON_TOUCHPAD),
            axes: [0; AXES],
        };
        assert_eq!(raw.state().buttons, VIEW);
        // XINPUT_GAMEPAD_BACK (0x0020) is reflected in edge-line `down()`.
        assert_eq!(raw.down(), 0x0020);
    }

    #[test]
    fn unmapped_sdl_buttons_do_not_leak_bits() {
        // Guide (5), Misc1 (15), Paddles (16..=19), Misc2+ (21..=25).
        assert_eq!(buttons_from(|b| matches!(b, 5 | 15..=19 | 21..=25)), 0);
        assert_eq!(buttons_from(|b| b == 0 || b == 6 || b == 20), A | MENU | VIEW);
    }
}

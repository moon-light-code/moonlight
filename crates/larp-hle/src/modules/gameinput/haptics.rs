//! VODKA integration of larpcity/larp #1909 (scratchyone), #3116 (a-elkaim)
//! and #3351 (RomanFama592). See the controller notes for port revisions.
//!
//! DualSense haptics (`LARP_DS_HAPTICS`, default on when a PlayStation
//! controller is detected; `0` disables): the PS5 build's haptic sounds,
//! played on the controller's actuators. Ported from lobomfz/VIctory-xmem#273
//! (`crates/victory-loader/src/haptics.rs`, f9b5585), Windows only.
//!
//! Sounds meant for the pad's actuators carry effect route 7, which both
//! builds' mixers send to the `PadHaptics` mix group. A mix group is one of
//! the title's software submixes: per channel, a buffer of 256 floats each
//! mixer frame (pointers at group+0x670, channel count at group+0x7d0). The
//! PS5 build hands that stereo submix to its pad's haptics port; the Xbox
//! build makes the same group but gives it no output (no sends, nothing at
//! group+0x7b0), so it reaches no speaker.
//!
//! A hook in front of the mixer's per-group output step (`0x144e59960`, run
//! on the title's mixer thread once per frame for each live group) copies
//! that group's two channels into a ring; a thread of ours plays the ring on
//! channels 3 and 4 (the actuators) of the controller's 4-channel USB audio
//! endpoint, "Speakers (DualSense Wireless Controller)", through WASAPI in
//! shared mode. While USB audio haptics is streaming, `playstation.rs` keeps
//! HID rumble emulation bits cleared (otherwise DualSense hardware mutes USB
//! channels 3–4), and `SetRumbleState(low, high)` is fused directly into the
//! 48 kHz stereo actuator stream via [`RumbleSynth`] with sidechain ducking
//! and a smooth soft-knee limiter (`LARP_HAPTICS_RUMBLE_MIX`, default `0.65`;
//! `0` for `PadHaptics` only).
//!
//! The pad's speaker is a different route. The PS5 build makes a second,
//! mono group named `Pad` right after `PadHaptics` and sends effect route 6
//! to it (its route switch: 6 -> `Pad`, 7 -> `PadHaptics`); that group is
//! what its pad speaker plays: the phone's ring and dial tones and the like.
//! The Xbox build makes no `Pad` group, and its route switch
//! (`0x144de7250`) returns group 0, the main mix, for route 6; before it
//! is even asked, the voice path (`0x144de6730`) rewrites route 6 to 2
//! because the manager says it has no pad speaker. So those sounds play on
//! the TV. To preserve the speaker on stereo and surround systems we make a
//! separate group (by the title's own group constructor, right after `PadHaptics`,
//! as the PS5 build does), keep route 6 in the voice path instead of the
//! rewrite to 2, let route 6 take the voice path's ordinary send (its own
//! branch there makes none), point route 6 of the switch's jump table at it,
//! and play its frames on channels 1 and 2. Route 6 goes to `Pad` only while
//! the controller's endpoint is playing; otherwise (no USB pad, haptics off,
//! `LARP_DS_SPEAKER=0`) it returns 0 as the Xbox build does, and those sounds
//! stay on the TV. `LARP_DS_SPEAKER_GAIN_DB` sets the speaker's gain (default
//! 0 dB).
//!
//! Gain: the title's audio settings give haptics +14 dB on PC with a PS5
//! controller (`Haptics_PC_With_PS5_Controller_Gain`, our case: Windows
//! audio to the controller) and +20 dB on the PS5 (`Haptics_PS5_Gain`); the
//! Xbox build applies neither. The default is +8 dB: in play the group peaks
//! around -5 dBFS, and the soft-knee limiter keeps loud transients clean
//! without hard clipping. `LARP_HAPTICS_GAIN_DB` overrides it.
//! `LARP_HAPTICS_LOG=1` logs the groups' state once, the levels and frame
//! counts every few seconds, and the start, level and end of each sound on
//! the pad speaker: 500-ms windows whose peak is at or above
//! `LARP_HAPTICS_LEVEL_DB` (default -60 dBFS) are one event; two quiet
//! windows end it.
//!
//! With the experimental `LARP_DS_BT_HAPTICS=1`, a Bluetooth pad has no
//! Windows audio endpoint. Its reader takes the ring instead ([`bt_take`]) and sends it as HID
//! reports (`super::bt_haptics`), unless a pad on USB is playing it.

use std::f32::consts::TAU;
#[cfg(windows)]
use std::sync::Condvar;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};

#[cfg(all(windows, feature = "diagnostics"))]
mod cadence;
#[cfg(windows)]
mod speaker_memory;

/// The mixer's per-group output step (title offset) and its first 17 bytes
/// (`push rsi; push rdi; push rbx; sub rsp, 0xa0; mov rsi, [rcx+0x7b0]`, all
/// position independent).
const OUTPUT_STEP: usize = 0x4e5_9960;
const OUTPUT_PROLOGUE: [u8; 17] = [
    0x56, 0x57, 0x53, 0x48, 0x81, 0xec, 0xa0, 0x00, 0x00, 0x00, 0x48, 0x8b, 0xb1, 0xb0, 0x07, 0x00,
    0x00,
];
/// The mix group manager (a pointer, title offset) and the `PadHaptics`
/// group's index (u16, a field of the audio engine object at 0x14aa31d00).
const MANAGER: usize = 0xa92_4088;
const PAD_HAPTICS_ID: usize = 0xaa3_6944;
/// In the manager: group count (u32) and the groups (pointer).
const GROUP_COUNT: usize = 0x14;
const GROUPS: usize = 0x18;
const GROUP_SIZE: usize = 0x820;
/// In a group: channel buffer pointers, channel count, output object,
/// output (send) count.
const GROUP_BUFFERS: usize = 0x670;
const GROUP_CHANNELS: usize = 0x7d0;
const GROUP_OUTPUT: usize = 0x7b0;
const GROUP_SENDS: usize = 0x7cc;
/// In the manager: how many groups its array has room for (u32, 132).
const GROUP_CAPACITY: usize = 0x10;
/// In the manager: the groups the mixer runs without an output (pointers)
/// and their count (i32), which `register_group` appends to.
const REGISTERED: usize = 0x1240;
const REGISTERED_COUNT: usize = 0x12d0;
const REGISTERED_MAX: i32 = ((REGISTERED_COUNT - REGISTERED) / 8) as i32;

/// The pad speaker's group (see the module header).
///
/// `PadHaptics`'s maker ends in a tail call to `register_group(manager,
/// group)`: `jmp 0x1458fbaa0` at this offset, which we point at our own
/// maker of the `Pad` group.
const PAD_HAPTICS_TAIL: usize = 0x5cb_302b;
const PAD_HAPTICS_TAIL_BYTES: [u8; 5] = [0xe9, 0x70, 0x8a, 0xc4, 0xff];
/// `register_group(manager, group)` and its first instructions.
const REGISTER_GROUP: usize = 0x58f_baa0;
const REGISTER_GROUP_PROLOGUE: [u8; 7] = [0x48, 0x63, 0x81, 0xd0, 0x12, 0x00, 0x00];
/// `create_group(manager, name, channels, u8 1, u8 0, i32 -1) -> group` and
/// its first instructions; `PadHaptics` is made with 2 channels, the PS5's
/// `Pad` with 1.
const CREATE_GROUP: usize = 0x180_e380;
const CREATE_GROUP_PROLOGUE: [u8; 12] = [
    0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x38,
];
/// The route switch's jump table (i32 offsets from the table, for routes 2
/// to 14) and the two entries we check: route 6's, the switch's `ret` with
/// group 0, and route 7's, `PadHaptics`.
const ROUTE_TABLE: usize = 0x674_f470;
const ROUTE_FIRST: usize = 2;
const ROUTE_SPEAKER: usize = 6;
const ROUTE_HAPTICS: usize = 7;
const ROUTE_NONE_TARGET: usize = 0x4de_7317;
const ROUTE_HAPTICS_TARGET: usize = 0x4de_7344;
/// Before the lookup, the voice path (`0x144de6730`) rewrites route 6 to 2
/// unless the manager's `has pad speaker` (vtable +0x30) says yes, which on
/// the Xbox build it never does: `mov edi, 2` at this offset, then a jump
/// back to the lookup. We point it at a stub that loads the route from
/// [`route_six_slot`]: 6 while the pad speaker plays, else 2 as before.
const ROUTE_REWRITE: usize = 0x4de_69cf;
const ROUTE_REWRITE_BYTES: [u8; 10] = [0xbf, 0x02, 0x00, 0x00, 0x00, 0xe9, 0xdf, 0xfd, 0xff, 0xff];
/// Where the rewrite's jump goes on.
const ROUTE_REWRITE_NEXT: usize = 0x4de_67b8;
/// After the lookup, the voice path sends route 6 to a branch of its own
/// (`cmp ebp, 6; je 0x144de6fbc` here) that makes no send unless the voice
/// has a flag (`+0x5cc` & 0x10), where the PS5 build sends it like any other
/// route. Route 6 only gets this far while the pad speaker plays (otherwise
/// the rewrite above has made it 2), so the `je` becomes a 6-byte `nop`.
const ROUTE6_BRANCH: usize = 0x4de_6bc0;
const ROUTE6_BRANCH_BYTES: [u8; 6] = [0x0f, 0x84, 0xf6, 0x03, 0x00, 0x00];
const NOP6: [u8; 6] = [0x66, 0x0f, 0x1f, 0x44, 0x00, 0x00];
/// The police radio on the pad speaker (`LARP_DS_POLICE_RADIO`, F10). On
/// PS5 the police radio emitter (Xbox `0xb99f80`; owned by a ped or a
/// vehicle, and heard by the player on foot or in the vehicle) makes its
/// frontend sound (mix group `ScannerFE`) with effect route 6 when the pad
/// speaker is there and the option is on; the Xbox build makes the same
/// sound with the default route. Where the Xbox stores that sound's mix group
/// in its start parameters (`mov word [r12+0x382], ax`, the `ScannerFE` id),
/// a stub of ours does the same and, while the pad speaker plays and the
/// option is on, also puts 6 in their route byte (`+0x394`), as the PS5 does.
/// Route 6 then goes to the `Pad` group, as the phone does. The positional
/// sound (`ScannerPos`) stays in the world, as on PS5.
const RADIO_GROUP_STORE: usize = 0xb9_a3bd;
const RADIO_GROUP_STORE_BYTES: [u8; 9] = [0x66, 0x41, 0x89, 0x84, 0x24, 0x82, 0x03, 0x00, 0x00];
const RADIO_GROUP_STORE_NEXT: usize = RADIO_GROUP_STORE + RADIO_GROUP_STORE_BYTES.len();
/// `mov byte [r12+0x394], 6`: the start parameters' route byte.
const RADIO_ROUTE_STORE: [u8; 9] = [0x41, 0xc6, 0x84, 0x24, 0x94, 0x03, 0x00, 0x00, 0x06];
/// The emitter's update (`fn(emitter, _, owner_is_player: u32, _: u32)`),
/// hooked so that a change of the option restarts a playing radio sound on
/// the new route, as the PS5 does (`0x1910cc` there): the title's own stop
/// (as at `0xb9a142`: the handle at `emitter+0x18`, then `stop(sound, 1,
/// 0x7585d45d)`), after which the update makes the sound again.
const RADIO_UPDATE: usize = 0xb9_9f80;
const RADIO_UPDATE_PROLOGUE: [u8; 19] = [
    0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xec, 0x08,
    0x04, 0x00, 0x00,
];
const RADIO_SOUND_B: usize = 0x18;
const SOUND_OF_HANDLE: usize = 0x4da_31b0;
const SOUND_OF_HANDLE_PROLOGUE: [u8; 5] = [0x44, 0x0f, 0xb6, 0x41, 0x06];
const SOUND_STOP: usize = 0x95_19a0;
const SOUND_STOP_PROLOGUE: [u8; 6] = [0x41, 0x56, 0x56, 0x57, 0x55, 0x53];
const SOUND_STOP_HASH: u32 = 0x7585_d45d;
/// Route 6 can live on the centre alone when the main output is surround.
/// Keep the title's FL, FR, SL, SR, C, LFE layout until we fold it to stereo.
/// See swad231's surround fix in VODKA #518 (55252b6) and #1086.
const PAD_CHANNELS: u32 = 6;

/// Samples per channel in a mixer frame.
const FRAME: usize = 256;
/// The mixer's and the controller's rate.
const RATE: u32 = 48_000;
/// Ring capacity in stereo frames (~85 ms); older audio is dropped beyond it.
const RING: usize = 4096;
/// Most frames kept waiting for the player (~43 ms).
const BACKLOG: usize = 2048;
const DEFAULT_GAIN_DB: f32 = 8.0;
const DEFAULT_RUMBLE_MIX: f32 = 0.65;
const LIMITER_KNEE: f32 = 0.75;
const LIMITER_HEADROOM: f32 = 1.0 - LIMITER_KNEE;

static IMAGE: AtomicUsize = AtomicUsize::new(0);
static TRAMPOLINE: AtomicUsize = AtomicUsize::new(0);
static HOOKED: AtomicBool = AtomicBool::new(false);
static PLAYER_STARTED: AtomicBool = AtomicBool::new(false);
static ACTIVE: AtomicBool = AtomicBool::new(false);
static STREAMING: AtomicBool = AtomicBool::new(false);
static LIVE_DISABLED: AtomicBool = AtomicBool::new(false);
static STOPPING: AtomicBool = AtomicBool::new(false);
static LOG: AtomicBool = AtomicBool::new(false);
static DESCRIBED: AtomicBool = AtomicBool::new(false);
/// Set while the WASAPI player plays on a USB pad's endpoint: Bluetooth
/// pads then leave the ring to it.
static USB_PLAYING: AtomicBool = AtomicBool::new(false);
/// Bluetooth pads taking the ring ([`bt_attach`]): the player, looking for
/// a USB endpoint, then does not empty it.
static BT_SINKS: AtomicUsize = AtomicUsize::new(0);
/// The Bluetooth pad that streams the ring ([`bt_plays`]), by its
/// [`bt_id`]; 0 while none does. One pad takes it all: two taking turns
/// would each get half the frames.
static BT_OWNER: AtomicU64 = AtomicU64::new(0);
static BT_NEXT_ID: AtomicU64 = AtomicU64::new(1);
/// Linear gain, as f32 bits.
static GAIN: AtomicU32 = AtomicU32::new(0);
/// Whether channels 1 and 2 (the pad's speaker) play the `Pad` group.
static SPEAKER: AtomicBool = AtomicBool::new(true);
/// Whether the controller's endpoint is playing: route 6 goes to `Pad` only
/// then.
static PLAYING: AtomicBool = AtomicBool::new(false);
/// The `Pad` group we made (0: none yet), its index, and the manager it
/// belongs to.
static PAD_GROUP: AtomicUsize = AtomicUsize::new(0);
static PAD_ID: AtomicU32 = AtomicU32::new(0);
static PAD_MANAGER: AtomicUsize = AtomicUsize::new(0);
static PAD_DESCRIBED: AtomicBool = AtomicBool::new(false);
/// Route 6 lookups sent to `Pad`, for the log.
static ROUTED: AtomicU32 = AtomicU32::new(0);
/// The u32 in our page the route rewrite's stub loads (0: not hooked).
static ROUTE_SLOT: AtomicUsize = AtomicUsize::new(0);
/// Whether the police radio is asked for, and the u32 in our page the radio
/// stub tests: 1 while it is and the pad speaker plays, else 0.
static RADIO: AtomicBool = AtomicBool::new(true);
static RADIO_SLOT: AtomicUsize = AtomicUsize::new(0);
/// Bumped whenever [`radio_on`] changes; each emitter restarts its radio
/// sound once per value (`RADIO_SEEN`: emitter -> the value it saw).
static RADIO_GEN: AtomicU32 = AtomicU32::new(0);
static RADIO_WAS_ON: AtomicBool = AtomicBool::new(false);
static RADIO_SEEN: Mutex<Vec<(usize, u32)>> = Mutex::new(Vec::new());
/// The hooked update's trampoline, and the title's base (0: not hooked).
static RADIO_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static RADIO_BASE: AtomicUsize = AtomicUsize::new(0);
/// Speaker gain, as f32 bits (linear; 0x3f80_0000 is 1.0).
static SPK_GAIN: AtomicU32 = AtomicU32::new(0x3f80_0000);
/// Synthesized rumble mix level (`0.0..=1.5`), as f32 bits.
static RUMBLE_MIX: AtomicU32 = AtomicU32::new(0);
/// Latest `SetRumbleState` main-motor levels packed as `(low_u16 << 16) | high_u16`.
static RUMBLE_LEVELS: AtomicU32 = AtomicU32::new(0);

static MENU: AtomicBool = AtomicBool::new(false);

// Use the same screen classification as the input router. The outer menu may
// be replaced by a system pause or a modal as soon as the next frame.
fn menu_screen(pad: bool, screen: Option<&str>) -> bool {
    pad && screen.is_some()
}

pub(super) fn observe_menu(pad: bool) {
    let screen = if pad {
        crate::mouselook::menu_or_paused()
    } else {
        None
    };
    let menu = menu_screen(pad, screen);
    if MENU.load(Ordering::Relaxed) != menu {
        MENU.store(menu, Ordering::Relaxed);
        if LOG.load(Ordering::Relaxed) {
            tracing::info!(menu, ?screen, "DualSense: menu haptics");
        }
    }
}

pub(super) fn menu_active() -> bool {
    MENU.load(Ordering::Relaxed)
}

/// Menu effects are discrete. Preserve authored stereo samples. Only a
/// motor-only onset can generate a short, balanced impulse on the grips.
/// The delay allows the next 256-sample mixer block to cancel that fallback.
#[derive(Default)]
pub(super) struct MenuTouch {
    held: bool,
    pending: usize,
    strength: f32,
    recent_pad: usize,
}

impl MenuTouch {
    const WAIT: usize = 288; // 6 ms at 48 kHz
    const WIDTH: usize = 384; // 8 ms, positive and negative lobes

    pub(super) fn begin(&mut self, level: f32, mix: f32, frames: &[[f32; 2]]) {
        if frames.iter().any(|s| s[0].abs().max(s[1].abs()) > 0.0005) {
            self.recent_pad = 1920;
            self.pending = 0;
        }
        if level < 0.01 {
            self.held = false;
        } else if level >= 0.025 && !self.held {
            self.held = true;
            if self.recent_pad == 0 && mix > 0.0 {
                self.pending = Self::WAIT + Self::WIDTH;
                self.strength = (0.42 * level.sqrt() * mix).min(0.32);
                if LOG.load(Ordering::Relaxed) {
                    tracing::info!(level, "DualSense: menu motor onset");
                }
            }
        }
    }

    pub(super) fn active(&self) -> bool {
        self.pending != 0 || self.recent_pad != 0
    }

    pub(super) fn sample(&mut self, pad: [f32; 2], gain: f32) -> [f32; 2] {
        self.recent_pad = self.recent_pad.saturating_sub(1);
        let mut pulse = 0.0;
        if self.pending > 0 {
            if self.pending <= Self::WIDTH {
                // Odd polynomial about the midpoint, zero slope at both
                // ends. No sustained motor carrier or release tail.
                let t = (2.0 * self.pending as f32 - 1.0) / Self::WIDTH as f32 - 1.0;
                pulse = self.strength * 3.493856 * t * (1.0 - t * t).powi(2);
            }
            self.pending -= 1;
        }
        // Preserve the timing of a menu tap, including its immediate stop.
        // Only the extra gain beyond the old Strong preset applies here.
        let extra = extra_grip_scale(gain);
        pad.map(|v| soft_limit((v * gain.min(1.0) + pulse) * extra))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HapticsSetting {
    Off,
    Auto,
    ForceOn,
}

fn parse_haptics_setting(raw: Option<&str>) -> HapticsSetting {
    let Some(val) = raw.map(str::trim) else {
        return HapticsSetting::Auto;
    };
    if val.is_empty() {
        return HapticsSetting::Auto;
    }
    if val == "0"
        || val.eq_ignore_ascii_case("off")
        || val.eq_ignore_ascii_case("false")
        || val.eq_ignore_ascii_case("no")
    {
        return HapticsSetting::Off;
    }
    if val == "1"
        || val.eq_ignore_ascii_case("on")
        || val.eq_ignore_ascii_case("true")
        || val.eq_ignore_ascii_case("yes")
    {
        return HapticsSetting::ForceOn;
    }
    HapticsSetting::Auto
}

fn parse_rumble_mix(raw: Option<&str>) -> f32 {
    let Some(val) = raw.map(str::trim) else {
        return DEFAULT_RUMBLE_MIX;
    };
    if val.is_empty() {
        return DEFAULT_RUMBLE_MIX;
    }
    if val == "0"
        || val.eq_ignore_ascii_case("off")
        || val.eq_ignore_ascii_case("false")
        || val.eq_ignore_ascii_case("no")
    {
        return 0.0;
    }
    val.parse::<f32>()
        .ok()
        .filter(|v| v.is_finite())
        .map_or(DEFAULT_RUMBLE_MIX, |v| v.clamp(0.0, 1.5))
}

#[cfg(windows)]
fn rumble_mix_from_env() -> f32 {
    parse_rumble_mix(std::env::var("LARP_HAPTICS_RUMBLE_MIX").ok().as_deref())
}

/// Whether the USB 4-channel WASAPI DualSense haptics stream is currently active.
/// When true, `playstation.rs` keeps HID rumble emulation flags cleared so
/// DualSense hardware does not mute USB channels 3 and 4.
#[cfg(any(windows, test))]
pub(super) fn is_streaming() -> bool {
    STREAMING.load(Ordering::Acquire) && !LIVE_DISABLED.load(Ordering::Acquire)
}

/// Records the title's latest `SetRumbleState(low, high)` main-motor levels for
/// lock-free waveform fusion into the DualSense audio haptics stream.
pub(super) fn set_rumble(low: f32, high: f32) {
    let pack = |v: f32| {
        if v.is_finite() {
            (v.clamp(0.0, 1.0) * f32::from(u16::MAX)) as u16
        } else {
            0
        }
    };
    let packed = (u32::from(pack(low)) << 16) | u32::from(pack(high));
    RUMBLE_LEVELS.store(packed, Ordering::Relaxed);
}

#[cfg(any(windows, test))]
fn current_rumble() -> (f32, f32) {
    let packed = RUMBLE_LEVELS.load(Ordering::Relaxed);
    let low = f32::from((packed >> 16) as u16) / f32::from(u16::MAX);
    let high = f32::from((packed & 0xFFFF) as u16) / f32::from(u16::MAX);
    (low, high)
}

/// C1-continuous soft-knee limiter: transparent for `|x| <= 0.75`, smoothly
/// saturating asymptotically into `(-1.0, 1.0)` above the knee to prevent
/// flat-top clipping buzz on DualSense VCM actuators.
pub(super) fn soft_limit(x: f32) -> f32 {
    if !x.is_finite() {
        return 0.0;
    }
    let a = x.abs();
    if a <= LIMITER_KNEE {
        x
    } else {
        let y = LIMITER_KNEE + LIMITER_HEADROOM * ((a - LIMITER_KNEE) / LIMITER_HEADROOM).tanh();
        y.copysign(x)
    }
}

/// Authored haptics already get the full gain. Motor-only and menu effects
/// used to be independent of it. Keep the old range identical, then add at
/// most 4 dB to those effects as well. Zero rumble mix always stays silent.
fn extra_grip_scale(gain: f32) -> f32 {
    const STRONG: f32 = 6.309_574; // +16 dB
    const MAX_EXTRA: f32 = 1.584_893_2; // +4 dB
    (gain / STRONG).clamp(1.0, MAX_EXTRA)
}

/// Band-limited stereo VCM waveform synthesizer that fuses `SetRumbleState`
/// scalar levels into the 48 kHz DualSense audio haptics stream, sidechain-ducked
/// when native `PadHaptics` is loud so both play simultaneously without touching
/// the DualSense HID rumble mux.
pub(super) struct RumbleSynth {
    phase_low: f32,
    phase_high: f32,
    phase_high2: f32,
    env_low: f32,
    env_high: f32,
    pad_env: f32,
}

impl RumbleSynth {
    pub(super) fn new() -> Self {
        Self {
            phase_low: 0.0,
            phase_high: 0.0,
            phase_high2: 0.0,
            env_low: 0.0,
            env_high: 0.0,
            pad_env: 0.0,
        }
    }

    pub(super) fn is_active(&self, target_low: f32, target_high: f32, mix: f32) -> bool {
        mix > 0.0
            && (target_low > 0.0
                || target_high > 0.0
                || self.env_low >= 1e-4
                || self.env_high >= 1e-4)
    }

    /// Mixes one stereo 48 kHz `PadHaptics` frame (before `pad_gain`) with
    /// synthesized rumble and applies [`soft_limit`].
    pub(super) fn process_frame(
        &mut self,
        pad: [f32; 2],
        pad_gain: f32,
        target_low: f32,
        target_high: f32,
        mix: f32,
    ) -> [f32; 2] {
        // 1-pole smoothing coefficients at 48 kHz: ~4 ms attack, ~18 ms release.
        const ATTACK: f32 = 0.005_195;
        const RELEASE: f32 = 0.001_157;
        const PAD_ATTACK: f32 = 0.010_363;
        const PAD_RELEASE: f32 = 0.000_417;

        let c_low = if target_low > self.env_low {
            ATTACK
        } else {
            RELEASE
        };
        let c_high = if target_high > self.env_high {
            ATTACK
        } else {
            RELEASE
        };
        self.env_low += (target_low - self.env_low) * c_low;
        self.env_high += (target_high - self.env_high) * c_high;
        if self.env_low < 1e-5 && target_low == 0.0 {
            self.env_low = 0.0;
        }
        if self.env_high < 1e-5 && target_high == 0.0 {
            self.env_high = 0.0;
        }

        let pad_l = pad[0] * pad_gain;
        let pad_r = pad[1] * pad_gain;
        let pad_mag = pad_l.abs().max(pad_r.abs());
        let c_pad = if pad_mag > self.pad_env {
            PAD_ATTACK
        } else {
            PAD_RELEASE
        };
        self.pad_env += (pad_mag - self.pad_env) * c_pad;

        if mix <= 0.0 || (self.env_low < 1e-4 && self.env_high < 1e-4) {
            return [soft_limit(pad_l), soft_limit(pad_r)];
        }

        // Duck synthesized rumble down to 35% when native PadHaptics is already strong
        // so authored PS5 haptic transients remain crisp.
        let duck = 1.0 - 0.65 * (self.pad_env / 0.35).clamp(0.0, 1.0);
        let inv_rate = 1.0 / RATE as f32;

        // Low-frequency actuator carrier (52..68 Hz body + 2nd harmonic).
        let f_low = 52.0 + 16.0 * self.env_low;
        self.phase_low = (self.phase_low + f_low * inv_rate).fract();
        let w_low =
            ((TAU * self.phase_low).sin() + 0.30 * (2.0 * TAU * self.phase_low).sin()) * 0.78;

        // High-frequency actuator carrier (145..185 Hz texture + 1.62x overtone).
        let f_high = 145.0 + 40.0 * self.env_high;
        self.phase_high = (self.phase_high + f_high * inv_rate).fract();
        self.phase_high2 = (self.phase_high2 + (f_high * 1.62) * inv_rate).fract();
        let w_high = ((TAU * self.phase_high).sin() + 0.28 * (TAU * self.phase_high2).sin()) * 0.78;

        let s_low = self.env_low * w_low;
        let s_high = self.env_high * w_high;
        let scale = mix * duck * extra_grip_scale(pad_gain);
        // Left-weighted low motor, right-weighted high motor.
        let synth_l = (s_low * 1.0 + s_high * 0.80) * scale;
        let synth_r = (s_low * 0.85 + s_high * 1.0) * scale;

        [soft_limit(pad_l + synth_l), soft_limit(pad_r + synth_r)]
    }
}

/// Stateful linear resampler for endpoints whose Windows shared-mode mix rate
/// differs from 48 kHz (bypassed when `rate == 48_000`).
pub(super) struct Resampler {
    step: f64,
    pos: f64,
    prev: [f32; 2],
    has_prev: bool,
}

impl Resampler {
    pub(super) fn new(out_rate: u32) -> Self {
        let step = if out_rate == 0 {
            1.0
        } else {
            f64::from(RATE) / f64::from(out_rate)
        };
        Self {
            step,
            pos: 0.0,
            prev: [0.0; 2],
            has_prev: false,
        }
    }

    /// Resamples `input` (at 48 kHz) into `out` (at `out_rate`), returning the
    /// number of output frames written.
    pub(super) fn process(&mut self, input: &[[f32; 2]], out: &mut [[f32; 2]]) -> usize {
        if input.is_empty() || out.is_empty() {
            return 0;
        }
        let mut written = 0;
        while written < out.len() {
            let idx = self.pos.floor() as isize;
            if idx >= input.len() as isize {
                break;
            }
            let frac = (self.pos - idx as f64) as f32;
            let a = if idx < 0 {
                if self.has_prev { self.prev } else { input[0] }
            } else {
                input[idx as usize]
            };
            let next_idx = idx + 1;
            let b = if next_idx < 0 {
                a
            } else if (next_idx as usize) < input.len() {
                input[next_idx as usize]
            } else {
                break;
            };
            out[written] = [a[0] + (b[0] - a[0]) * frac, a[1] + (b[1] - a[1]) * frac];
            written += 1;
            self.pos += self.step;
        }
        self.prev = input[input.len() - 1];
        self.has_prev = true;
        self.pos = (self.pos - input.len() as f64).max(-1.0);
        written
    }
}

/// Stereo frames from the mixer to the player.
struct Ring {
    data: Box<[[f32; 2]]>,
    start: usize,
    len: usize,
    /// For the log: mixer frames seen, frames dropped, peak before gain.
    frames: u64,
    dropped: u64,
    peak: f32,
}

impl Ring {
    fn new(capacity: usize) -> Self {
        Self {
            data: vec![[0.0; 2]; capacity].into_boxed_slice(),
            start: 0,
            len: 0,
            frames: 0,
            dropped: 0,
            peak: 0.0,
        }
    }

    fn push(&mut self, left: &[f32], right: &[f32]) {
        let cap = self.data.len();
        for (&l, &r) in left.iter().zip(right) {
            if self.len == cap {
                self.start = (self.start + 1) % cap;
                self.len -= 1;
                self.dropped += 1;
            }
            self.data[(self.start + self.len) % cap] = [l, r];
            self.len += 1;
            self.peak = self.peak.max(l.abs()).max(r.abs());
        }
        self.frames += 1;
    }

    /// Takes up to `out.len()` frames; returns how many.
    fn pop_into(&mut self, out: &mut [[f32; 2]]) -> usize {
        let n = out.len().min(self.len);
        let cap = self.data.len();
        for (i, o) in out[..n].iter_mut().enumerate() {
            *o = self.data[(self.start + i) % cap];
        }
        self.start = (self.start + n) % cap;
        self.len -= n;
        n
    }

    /// Drops the oldest frames beyond `max`, so latency stays bounded when
    /// the mixer runs a little faster than the controller.
    fn trim(&mut self, max: usize) {
        if self.len > max {
            let extra = self.len - max;
            self.start = (self.start + extra) % self.data.len();
            self.len = max;
            self.dropped += extra as u64;
        }
    }

    fn clear(&mut self) {
        self.start = 0;
        self.len = 0;
    }
}

static RING_STATE: Mutex<Option<Ring>> = Mutex::new(None);

fn lock() -> std::sync::MutexGuard<'static, Option<Ring>> {
    RING_STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// The `Pad` group's frames (its one channel on both sides), for the speaker.
static SPEAKER_RING: Mutex<Option<Ring>> = Mutex::new(None);

fn lock_speaker() -> std::sync::MutexGuard<'static, Option<Ring>> {
    SPEAKER_RING.lock().unwrap_or_else(|e| e.into_inner())
}

fn clear_rings() {
    if let Some(ring) = lock().as_mut() {
        ring.clear();
    }
    if let Some(ring) = lock_speaker().as_mut() {
        ring.clear();
    }
}

/// The extra speaker boost needs headroom for loud phone effects. Above the
/// previous +5 dB range use a smooth knee with a common scale for both
/// channels. A loud side must not change the stereo balance or the grips.
#[cfg(any(windows, test))]
fn speaker_frame(frame: [f32; 2], gain: f32) -> [f32; 2] {
    let scaled = frame.map(|v| v * gain);
    if !scaled.iter().all(|v| v.is_finite()) {
        return [0.0; 2];
    }
    if gain <= 1.778_28 {
        return scaled.map(|v| v.clamp(-1.0, 1.0));
    }
    let peak = scaled[0].abs().max(scaled[1].abs());
    if peak <= LIMITER_KNEE {
        return scaled;
    }
    let over = peak - LIMITER_KNEE;
    let limited = LIMITER_KNEE + LIMITER_HEADROOM * (over / (LIMITER_HEADROOM + over));
    scaled.map(|v| v * (limited / peak))
}

/// Fills `out`, an interleaved buffer of `channels` channels: `haptics`
/// (stereo, before gain) on channels 3 and 4 (the actuators) at `gain` with
/// soft-knee limiting, `speaker` on channels 1 and 2 (the pad's speaker, or a
/// headset plugged into it) at `speaker_gain`. Frames past the end of either
/// are silence, as is every other channel.
#[cfg(test)]
fn interleave(
    haptics: &[[f32; 2]],
    speaker: &[[f32; 2]],
    gain: f32,
    speaker_gain: f32,
    channels: usize,
    out: &mut [f32],
) {
    out.fill(0.0);
    if channels < 4 {
        return;
    }
    for (i, o) in out.chunks_exact_mut(channels).enumerate() {
        if let Some(frame) = speaker.get(i) {
            o[..2].copy_from_slice(&speaker_frame(*frame, speaker_gain));
        }
        if let Some(frame) = haptics.get(i) {
            o[2] = soft_limit(frame[0] * gain);
            o[3] = soft_limit(frame[1] * gain);
        }
    }
}

/// Writes already-limited stereo `haptics` onto channels 3 and 4 and `speaker`
/// (scaled by `speaker_gain`) onto channels 1 and 2 of `out`; every other
/// channel is zero.
#[cfg(windows)]
fn interleave_limited_with_speaker(
    haptics: &[[f32; 2]],
    speaker: &[[f32; 2]],
    speaker_gain: f32,
    channels: usize,
    out: &mut [f32],
) {
    out.fill(0.0);
    if channels < 4 {
        return;
    }
    for (i, o) in out.chunks_exact_mut(channels).enumerate() {
        if let Some(frame) = speaker.get(i) {
            o[..2].copy_from_slice(&speaker_frame(*frame, speaker_gain));
        }
        if let Some(frame) = haptics.get(i) {
            o[2] = frame[0];
            o[3] = frame[1];
        }
    }
}

/// The actuator gain's range in dB, for the variable and the F10 row alike.
const GAIN_DB_RANGE: std::ops::RangeInclusive<f32> = -24.0..=24.0;

/// The linear actuator gain for `db`, clamped to [`GAIN_DB_RANGE`]; `None`
/// for NaN or an infinity.
fn linear_gain(db: f32) -> Option<f32> {
    db.is_finite()
        .then(|| 10f32.powf(db.clamp(*GAIN_DB_RANGE.start(), *GAIN_DB_RANGE.end()) / 20.0))
}

/// The start gain from `LARP_HAPTICS_GAIN_DB`'s text: [`DEFAULT_GAIN_DB`]
/// when it is unset or not a number, and clamped like the F10 row, so a
/// value such as `40` cannot turn every effect into a clipped full-strength
/// buzz.
fn gain_from_text(text: Option<&str>) -> f32 {
    let db = text
        .and_then(|v| v.trim().parse::<f32>().ok())
        .filter(|db| db.is_finite());
    if let Some(db) = db.filter(|db| !GAIN_DB_RANGE.contains(db)) {
        tracing::warn!(db, "LARP_HAPTICS_GAIN_DB is outside -24..+24 dB; clamped");
    }
    db.and_then(linear_gain)
        .unwrap_or_else(|| 10f32.powf(DEFAULT_GAIN_DB / 20.0))
}

fn gain_from_env() -> f32 {
    gain_from_text(std::env::var("LARP_HAPTICS_GAIN_DB").ok().as_deref())
}

/// Linear gain for the pad's speaker channels. Default unity: the submix
/// already peaks near -5 dBFS, so the actuator default (+8 dB) would clip the
/// loudest events on the speaker.
fn speaker_gain_from_text(text: Option<&str>) -> f32 {
    text.and_then(|s| s.trim().parse().ok())
        .and_then(linear_gain)
        .unwrap_or(1.0)
}

fn speaker_gain_from_env() -> f32 {
    speaker_gain_from_text(std::env::var("LARP_DS_SPEAKER_GAIN_DB").ok().as_deref())
}

/// The `PadHaptics` group, once the title has made it.
///
/// # Safety
/// The title's image is mapped at `base`.
unsafe fn pad_haptics_group(base: usize) -> Option<usize> {
    // SAFETY: globals of the mapped image; the manager and its groups are the
    // title's, alive while its mixer runs.
    unsafe {
        let manager = std::ptr::read_volatile((base + MANAGER) as *const usize);
        if manager == 0 {
            return None;
        }
        let id = std::ptr::read_volatile((base + PAD_HAPTICS_ID) as *const u16);
        let count = std::ptr::read_volatile((manager + GROUP_COUNT) as *const u32);
        let groups = std::ptr::read_volatile((manager + GROUPS) as *const usize);
        (id != 0xffff && u32::from(id) < count && groups != 0)
            .then(|| groups + usize::from(id) * GROUP_SIZE)
    }
}

/// In front of the mixer's per-group output step.
unsafe extern "system" fn output_step(group: usize) -> usize {
    #[cfg(all(windows, feature = "diagnostics"))]
    // SAFETY: the displaced prologue reads this live group's output object.
    unsafe {
        cadence::observe(group);
    }
    let feedback = super::Feedback::current();
    if ACTIVE.load(Ordering::Relaxed) {
        let base = IMAGE.load(Ordering::Relaxed);
        // SAFETY: the title's group, on its mixer thread, after the frame's mix and effects.
        unsafe {
            if feedback.enabled() && pad_haptics_group(base) == Some(group) {
                take(
                    group,
                    Capture::Grips(feedback),
                    &RING_STATE,
                    &DESCRIBED,
                    "haptics: first PadHaptics frame",
                );
            } else if group != 0 && PAD_GROUP.load(Ordering::Relaxed) == group {
                take(
                    group,
                    Capture::Speaker,
                    &SPEAKER_RING,
                    &PAD_DESCRIBED,
                    "haptics: first Pad (speaker) frame",
                );
            }
        }
    }
    let original = TRAMPOLINE.load(Ordering::Relaxed);
    // SAFETY: our trampoline executes the displaced prologue and jumps back.
    unsafe {
        std::mem::transmute::<usize, unsafe extern "system" fn(usize) -> usize>(original)(group)
    }
}

// The title's vibration setting must not swallow a phone call.
#[derive(Clone, Copy)]
enum Capture {
    Grips(super::Feedback),
    Speaker,
}

impl Capture {
    fn allowed(self) -> bool {
        match self {
            Self::Grips(feedback) => feedback.allows(),
            Self::Speaker => true,
        }
    }
}

/// Reduce the pad group only. Never fold surround content into the actuators.
/// Stereo already contains the centre. In surround the fifth channel carries
/// it separately. Ignore the LFE channel altogether. No heap allocations here.
fn pad_stereo(channels: [Option<&[f32]>; 5]) -> [[f32; FRAME]; 2] {
    std::array::from_fn(|side| {
        std::array::from_fn(|i| {
            let at = |n: usize| channels[n].map_or(0.0, |c| c[i]);
            at(side) + at(side + 2) + 0.707 * at(4)
        })
    })
}

/// Copies the group's frame into the corresponding ring.
///
/// # Safety
/// `group` is one of the title's groups, during its output step.
unsafe fn take(
    group: usize,
    source: Capture,
    ring: &Mutex<Option<Ring>>,
    described: &AtomicBool,
    what: &str,
) {
    // SAFETY: fields of the title's group; its buffers hold FRAME floats each.
    unsafe {
        let channels = std::ptr::read_volatile((group + GROUP_CHANNELS) as *const u32) as usize;
        let buffers = (group + GROUP_BUFFERS) as *const *const f32;
        if LOG.load(Ordering::Relaxed) && !described.swap(true, Ordering::Relaxed) {
            tracing::info!(
                group = format_args!("{group:#x}"),
                channels,
                output = format_args!(
                    "{:#x}",
                    std::ptr::read_volatile((group + GROUP_OUTPUT) as *const usize)
                ),
                sends = std::ptr::read_volatile((group + GROUP_SENDS) as *const u32),
                "{what}"
            );
        }
        if channels == 0 {
            return;
        }
        let channel = |index: usize| {
            let ptr = *buffers.add(index);
            (!ptr.is_null()).then(|| std::slice::from_raw_parts(ptr, FRAME))
        };
        let stereo;
        let (left, right) = if matches!(source, Capture::Speaker) && channels >= 5 {
            stereo = pad_stereo(std::array::from_fn(channel));
            (&stereo[0][..], &stereo[1][..])
        } else {
            let Some(left) = channel(0) else { return };
            let right = if channels == 1 {
                left
            } else {
                let Some(right) = channel(1) else { return };
                right
            };
            (left, right)
        };
        if let Some(ring) = ring.lock().unwrap_or_else(|e| e.into_inner()).as_mut()
            && source.allowed()
        {
            ring.push(left, right);
        }
    }
}

/// Where `PadHaptics`'s maker tail-calls `register_group(manager, group)`:
/// does that, then makes the `Pad` group as the PS5 build does (once per
/// manager; only when the manager has room for it).
///
/// # Safety
/// Called by the title's audio set-up in place of `register_group`.
unsafe extern "system" fn after_pad_haptics(manager: usize, group: usize) -> usize {
    let base = IMAGE.load(Ordering::Relaxed);
    // SAFETY: the title's function, with the arguments it was going to get.
    let result = unsafe {
        std::mem::transmute::<usize, unsafe extern "system" fn(usize, usize) -> usize>(
            base + REGISTER_GROUP,
        )(manager, group)
    };
    // SAFETY: the title's manager, during its audio set-up.
    unsafe { make_pad_group(base, manager) };
    result
}

/// Makes the `Pad` group and registers it like `PadHaptics`. Stereo, as
/// `PadHaptics` is, though the PS5's is mono: the Xbox build's mixer may not
/// feed a mono group, and the pad speaker is mono either way.
///
/// # Safety
/// `manager` is the title's mix group manager, during its audio set-up.
unsafe fn make_pad_group(base: usize, manager: usize) {
    if manager == 0 || PAD_MANAGER.swap(manager, Ordering::AcqRel) == manager {
        return;
    }
    // SAFETY: fields of the title's manager.
    unsafe {
        let capacity = std::ptr::read_volatile((manager + GROUP_CAPACITY) as *const u32);
        let count = std::ptr::read_volatile((manager + GROUP_COUNT) as *const u32);
        let registered = std::ptr::read_volatile((manager + REGISTERED_COUNT) as *const i32);
        if count >= capacity || !(0..REGISTERED_MAX).contains(&registered) {
            tracing::warn!(
                count,
                capacity,
                registered,
                "haptics: no room for the Pad group; the pad speaker's sounds stay on the TV"
            );
            return;
        }
        let create = std::mem::transmute::<
            usize,
            unsafe extern "system" fn(usize, *const u8, u32, u8, u8, i32) -> usize,
        >(base + CREATE_GROUP);
        let group = create(manager, c"Pad".as_ptr().cast(), PAD_CHANNELS, 1, 0, -1);
        let groups = std::ptr::read_volatile((manager + GROUPS) as *const usize);
        if group == 0
            || groups == 0
            || group < groups
            || !(group - groups).is_multiple_of(GROUP_SIZE)
        {
            tracing::warn!("haptics: the title did not make the Pad group");
            return;
        }
        let register = std::mem::transmute::<usize, unsafe extern "system" fn(usize, usize) -> usize>(
            base + REGISTER_GROUP,
        );
        register(manager, group);
        let id = ((group - groups) / GROUP_SIZE) as u32;
        PAD_ID.store(id, Ordering::Relaxed);
        PAD_GROUP.store(group, Ordering::Release);
        refresh_route_six();
        tracing::info!(
            id,
            group = format_args!("{group:#x}"),
            "haptics: made the Pad group (route 6, the pad speaker's sounds)"
        );
    }
}

/// WASAPI can open before the HID reader, or without one under SDL.
/// Route 6 must stay on the primary mix until a native reader has selected
/// the speaker (or seen a headset on the jack). Never guess between pads.
static PAD_ROUTES: AtomicUsize = AtomicUsize::new(0);

#[derive(Default)]
pub(super) struct PadRoute(bool);

impl PadRoute {
    pub(super) fn confirm(&mut self, ready: bool) {
        if self.0 == ready {
            return;
        }
        self.0 = ready;
        if ready {
            PAD_ROUTES.fetch_add(1, Ordering::AcqRel);
        } else {
            PAD_ROUTES.fetch_sub(1, Ordering::AcqRel);
        }
        refresh_route_six();
    }
}

impl Drop for PadRoute {
    fn drop(&mut self) {
        self.confirm(false);
    }
}

fn speaker_live() -> bool {
    speaker_requested() && PAD_ROUTES.load(Ordering::Acquire) == 1
}

pub(super) fn speaker_requested() -> bool {
    ACTIVE.load(Ordering::Relaxed)
        && PLAYING.load(Ordering::Relaxed)
        && SPEAKER.load(Ordering::Relaxed)
        && PAD_GROUP.load(Ordering::Acquire) != 0
}

/// The route the voice path keeps for route 6: 6 while the pad speaker
/// plays, else 2, the Xbox build's own rewrite.
fn route_six() -> u32 {
    if speaker_live() { 6 } else { 2 }
}

/// Puts [`route_six`] where the rewrite's stub reads it. Called whenever
/// what it depends on may have changed.
fn refresh_route_six() {
    let slot = ROUTE_SLOT.load(Ordering::Acquire);
    if slot != 0 {
        // SAFETY: an aligned u32 in our own page, alive for the process; the
        // title's mixer only reads it.
        unsafe { (*(slot as *const AtomicU32)).store(route_six(), Ordering::Relaxed) };
    }
    let slot = RADIO_SLOT.load(Ordering::Acquire);
    if slot != 0 {
        // SAFETY: as above.
        unsafe { (*(slot as *const AtomicU32)).store(u32::from(radio_on()), Ordering::Relaxed) };
    }
    let on = radio_on();
    if RADIO_WAS_ON.swap(on, Ordering::Relaxed) != on {
        RADIO_GEN.fetch_add(1, Ordering::Relaxed);
    }
}

/// Whether `emitter` has to restart its radio sound for generation `generation`,
/// noting that it has. Keeps at most 64 emitters (the oldest go first).
fn radio_needs_restart(seen: &mut Vec<(usize, u32)>, emitter: usize, generation: u32) -> bool {
    if generation == 0 {
        return false;
    }
    if let Some(entry) = seen.iter_mut().find(|(e, _)| *e == emitter) {
        if entry.1 == generation {
            return false;
        }
        entry.1 = generation;
        return true;
    }
    if seen.len() >= 64 {
        seen.remove(0);
    }
    seen.push((emitter, generation));
    true
}

/// The emitter's update, ours: restarts its radio sound if the option (or
/// the speaker) changed since it last ran, then runs the title's.
extern "system" fn radio_update(emitter: usize, a: usize, b: usize, c: usize) -> usize {
    let generation = RADIO_GEN.load(Ordering::Relaxed);
    let restart = emitter != 0
        && radio_needs_restart(
            &mut RADIO_SEEN.lock().unwrap_or_else(|e| e.into_inner()),
            emitter,
            generation,
        );
    let base = RADIO_BASE.load(Ordering::Acquire);
    if restart && base != 0 {
        // SAFETY: the title's own handle lookup and stop, called as the
        // emitter's update calls them, on the thread running the update.
        unsafe {
            let sound_of: extern "system" fn(usize) -> usize =
                std::mem::transmute(base + SOUND_OF_HANDLE);
            let stop: extern "system" fn(usize, u8, u32) = std::mem::transmute(base + SOUND_STOP);
            let sound = sound_of(emitter + RADIO_SOUND_B);
            if sound != 0 {
                stop(sound, 1, SOUND_STOP_HASH);
                tracing::info!(
                    emitter = format_args!("{emitter:#x}"),
                    "haptics: police radio restarted on its new route"
                );
            }
        }
    }
    // SAFETY: the trampoline to the title's update (set before the hook).
    let original: extern "system" fn(usize, usize, usize, usize) -> usize =
        unsafe { std::mem::transmute(RADIO_ORIGINAL.load(Ordering::Acquire)) };
    original(emitter, a, b, c)
}

/// Whether the police radio's sound is made on route 6 now.
fn radio_on() -> bool {
    RADIO.load(Ordering::Relaxed) && speaker_live()
}

/// `LARP_DS_POLICE_RADIO` / the F10 row: on unless `0`/`off`/`false`/`no`.
fn parse_radio(raw: &str) -> bool {
    let v = raw.trim();
    !(v == "0"
        || v.eq_ignore_ascii_case("off")
        || v.eq_ignore_ascii_case("false")
        || v.eq_ignore_ascii_case("no"))
}

/// Turns the police radio on the pad speaker on or off (F10, at once). The
/// radio's sound takes the new route the next time the title makes it.
#[cfg(test)]
pub(super) fn set_police_radio(on: &str) {
    RADIO.store(parse_radio(on), Ordering::Relaxed);
    refresh_route_six();
}

/// The radio stub, at `at`: the store it replaces, then the route store if
/// the u32 at `flag` is set, then a jump to `back`.
fn radio_stub(at: usize, flag: usize, back: usize) -> Option<[u8; 44]> {
    let disp = i32::try_from(flag as i64 - (at + 19) as i64).ok()?;
    let mut c = [0u8; 44];
    // 0: mov word [r12+0x382], ax
    c[0..9].copy_from_slice(&RADIO_GROUP_STORE_BYTES);
    // 9: test dword ptr [rip+flag], 1; 19: je 30
    c[9..11].copy_from_slice(&[0xf7, 0x05]);
    c[11..15].copy_from_slice(&disp.to_le_bytes());
    c[15..19].copy_from_slice(&1u32.to_le_bytes());
    c[19..21].copy_from_slice(&[0x74, 30 - 21]);
    // 21: mov byte [r12+0x394], 6
    c[21..30].copy_from_slice(&RADIO_ROUTE_STORE);
    // 30: jmp [rip+0]; dq back
    c[30..32].copy_from_slice(&[0xff, 0x25]);
    c[36..44].copy_from_slice(&(back as u64).to_le_bytes());
    Some(c)
}

/// Route 6 of the title's route switch, in place of its `return 0`: the
/// `Pad` group while the controller plays it, else 0 as before. Reached by
/// the switch's `jmp` with the caller's return address on the stack, so it
/// returns to the caller as the switch would.
extern "system" fn speaker_route(_engine: usize, _route: u32, _flag: u32) -> i32 {
    if speaker_live() {
        ROUTED.fetch_add(1, Ordering::Relaxed);
        PAD_ID.load(Ordering::Relaxed) as i32
    } else {
        0
    }
}

/// Starts the WASAPI player thread and enables ring capture once (at startup
/// when a PlayStation pad is present or `LARP_DS_HAPTICS=1`, or later when a
/// PlayStation pad connects after launch).
#[cfg(windows)]
fn start_player() {
    if STOPPING.load(Ordering::Acquire) || PLAYER_STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    *lock() = Some(Ring::new(RING));
    *lock_speaker() = Some(Ring::new(RING));
    ACTIVE.store(true, Ordering::Release);
    if let Err(e) = std::thread::Builder::new()
        .name("larp-haptics".into())
        .spawn(player::run)
    {
        ACTIVE.store(false, Ordering::Release);
        PLAYER_STARTED.store(false, Ordering::Release);
        tracing::warn!(error = %e, "haptics: the player thread did not start");
        return;
    }
    tracing::info!(
        gain_db = format_args!(
            "{:.1}",
            20.0 * f32::from_bits(GAIN.load(Ordering::Relaxed)).log10()
        ),
        speaker = SPEAKER.load(Ordering::Relaxed),
        speaker_gain_db = format_args!(
            "{:.1}",
            20.0 * f32::from_bits(SPK_GAIN.load(Ordering::Relaxed)).log10()
        ),
        police_radio = RADIO.load(Ordering::Relaxed),
        log = LOG.load(Ordering::Relaxed),
        "haptics: PadHaptics goes to the DualSense's actuators, the Pad group (route 6) to its speaker (LARP_DS_HAPTICS, LARP_DS_SPEAKER, LARP_HAPTICS_GAIN_DB, LARP_DS_SPEAKER_GAIN_DB, LARP_HAPTICS_LOG)"
    );
}

#[cfg(windows)]
static WAKE_SEQ: Mutex<u64> = Mutex::new(0);
#[cfg(windows)]
static WAKE: Condvar = Condvar::new();

#[cfg(windows)]
fn wake_seq() -> u64 {
    *WAKE_SEQ
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(windows)]
fn wake_player() {
    let mut seq = WAKE_SEQ
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *seq = seq.wrapping_add(1);
    WAKE.notify_all();
}

#[cfg(windows)]
fn wait_for_retry(since_seq: u64, timeout: std::time::Duration) {
    let guard = WAKE_SEQ
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _ = WAKE.wait_timeout_while(guard, timeout, |seq| {
        *seq == since_seq && !STOPPING.load(Ordering::Acquire)
    });
}

/// Called by [`super::playstation`] when a PlayStation pad connects after
/// launch so USB PadHaptics starts automatically even if the pad was asleep or
/// unplugged at startup, and wakes an already-running player thread immediately
/// on USB replug instead of waiting out the 3-second retry sleep.
#[cfg(windows)]
pub(super) fn on_playstation_connected() {
    if HOOKED.load(Ordering::Acquire)
        && !STOPPING.load(Ordering::Acquire)
        && !LIVE_DISABLED.load(Ordering::Acquire)
    {
        start_player();
        wake_player();
    }
}

/// Whether a Bluetooth pad should stream the ring now: the hook is in,
/// capture is on (`LARP_DS_HAPTICS`, the F10 menu) and the game is not
/// closing.
pub(super) fn bt_enabled() -> bool {
    super::Feedback::current().enabled()
        && HOOKED.load(Ordering::Acquire)
        && ACTIVE.load(Ordering::Acquire)
        && !LIVE_DISABLED.load(Ordering::Acquire)
        && !STOPPING.load(Ordering::Acquire)
}

/// A Bluetooth pad starts taking the ring; [`bt_detach`] when it stops.
pub(super) fn bt_attach() {
    BT_SINKS.fetch_add(1, Ordering::AcqRel);
}

/// The Bluetooth pad `id` stops taking the ring, and gives up the stream
/// if it had it.
pub(super) fn bt_detach(id: u64) {
    let _ = BT_SINKS.fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_sub(1));
    let _ = BT_OWNER.compare_exchange(id, 0, Ordering::AcqRel, Ordering::Acquire);
}

/// A new id for a Bluetooth pad's connection (never 0).
pub(super) fn bt_id() -> u64 {
    BT_NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

/// Whether the Bluetooth pad `id` streams the ring now: [`bt_enabled`], no
/// USB pad is playing it, and no other Bluetooth pad has the stream (the
/// first to ask takes it). A pad that does not stream keeps its own rumble.
pub(super) fn bt_plays(id: u64) -> bool {
    bt_enabled() && !USB_PLAYING.load(Ordering::Acquire) && take_turn(&BT_OWNER, id)
}

/// Whether `id` holds `owner`, taking it when no one does.
fn take_turn(owner: &AtomicU64, id: u64) -> bool {
    match owner.compare_exchange(0, id, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => true,
        Err(held) => held == id,
    }
}

/// Takes up to `out.len()` frames of the submix for a Bluetooth pad (after
/// dropping all but the newest [`BACKLOG`]); none while the USB player
/// plays them.
pub(super) fn bt_take(out: &mut [[f32; 2]]) -> usize {
    if USB_PLAYING.load(Ordering::Acquire) {
        return 0;
    }
    let mut guard = lock();
    let Some(ring) = guard.as_mut() else {
        return 0;
    };
    ring.trim(BACKLOG);
    ring.pop_into(out)
}

/// The haptic sounds' gain (`LARP_HAPTICS_GAIN_DB`, the F10 menu), linear.
pub(super) fn gain() -> f32 {
    f32::from_bits(GAIN.load(Ordering::Relaxed))
}

pub(super) fn rumble_mix() -> f32 {
    f32::from_bits(RUMBLE_MIX.load(Ordering::Relaxed))
}

/// Updates the USB actuator gain live in dB (clamped to `-24..=24` dB).
#[allow(dead_code)] // live F10 setting in LarpCity; VODKA sets it at start
pub(super) fn set_gain_db(db: f32) {
    if let Some(linear) = linear_gain(db) {
        GAIN.store(linear.to_bits(), Ordering::Relaxed);
    }
}

/// Turns the pad speaker on or off, live from the F10 menu (`1` or `0`, as
/// `LARP_DS_SPEAKER`). Off: the speaker's sounds (phone, ...) go to the TV
/// at their next route lookup, as on the Xbox build, and the speaker plays
/// nothing; the police radio, which has no sound off the pad, goes quiet.
#[cfg(test)]
pub(super) fn set_speaker(mode: &str) {
    SPEAKER.store(
        parse_haptics_setting(Some(mode)) != HapticsSetting::Off,
        Ordering::Relaxed,
    );
    refresh_route_six();
}

/// Updates the pad speaker's gain live in dB (clamped to `-24..=24` dB):
/// every sound it plays (phone, police radio, ...).
#[cfg(test)]
pub(super) fn set_speaker_gain_db(db: f32) {
    if !db.is_finite() {
        return;
    }
    let linear = 10f32.powf(db.clamp(-24.0, 24.0) / 20.0);
    SPK_GAIN.store(linear.to_bits(), Ordering::Relaxed);
}

/// Whether the PadHaptics mixer hook is installed (so live toggling is available).
#[cfg(windows)]
#[allow(dead_code)] // live F10 setting in LarpCity; VODKA sets it at start
pub(super) fn is_hooked() -> bool {
    HOOKED.load(Ordering::Acquire)
}

/// Applies a live USB PadHaptics mode (`"0"`, `"1"`, or `"auto"`) from the F10
/// menu. Returns `true` if applied immediately, or `false` if the mixer hook
/// was disabled at startup (requires restart).
#[cfg(windows)]
#[allow(dead_code)] // live F10 setting in LarpCity; VODKA sets it at start
pub(super) fn set_live_mode(mode: &str) -> bool {
    if !HOOKED.load(Ordering::Acquire) || STOPPING.load(Ordering::Acquire) {
        return false;
    }
    match parse_haptics_setting(Some(mode)) {
        HapticsSetting::Off => {
            LIVE_DISABLED.store(true, Ordering::Release);
            ACTIVE.store(false, Ordering::Release);
            clear_rings();
        }
        HapticsSetting::ForceOn => {
            LIVE_DISABLED.store(false, Ordering::Release);
            if PLAYER_STARTED.load(Ordering::Acquire) {
                ACTIVE.store(true, Ordering::Release);
            } else {
                start_player();
            }
        }
        HapticsSetting::Auto => {
            LIVE_DISABLED.store(false, Ordering::Release);
            if super::playstation::present() {
                if PLAYER_STARTED.load(Ordering::Acquire) {
                    ACTIVE.store(true, Ordering::Release);
                } else {
                    start_player();
                }
            } else {
                ACTIVE.store(false, Ordering::Release);
                clear_rings();
            }
        }
    }
    refresh_route_six();
    true
}

/// Drop mixed audio without tearing down the controller or overriding the
/// user's choice of haptics backend.
pub(super) fn clear_pending() {
    RUMBLE_LEVELS.store(0, Ordering::Release);
    if let Some(ring) = lock().as_mut() {
        ring.clear();
    }
}

/// Stops ring capture and signals the WASAPI player thread to stop on exit.
/// Safe and idempotent when called repeatedly or when haptics was never started.
#[cfg(windows)]
pub(super) fn stop() {
    STOPPING.store(true, Ordering::Release);
    ACTIVE.store(false, Ordering::Release);
    STREAMING.store(false, Ordering::Release);
    RUMBLE_LEVELS.store(0, Ordering::Relaxed);
    refresh_route_six();
    clear_rings();
    wake_player();
}

#[cfg(all(windows, test))]
pub(super) fn player_started_for_test() -> bool {
    PLAYER_STARTED.load(Ordering::Acquire)
}

#[cfg(all(windows, test))]
pub(super) fn reset_for_test() {
    STOPPING.store(false, Ordering::Release);
    ACTIVE.store(false, Ordering::Release);
    STREAMING.store(false, Ordering::Release);
    LIVE_DISABLED.store(false, Ordering::Release);
    RUMBLE_LEVELS.store(0, Ordering::Relaxed);
}

#[cfg(windows)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HookDisabledBy {
    Haptics,
    DualSense,
}

// Only Auto consults the HID setting. Explicit haptics can use USB audio
// independently of HID.
#[cfg(windows)]
fn hook_disabled_by(
    setting: HapticsSetting,
    mode: impl FnOnce() -> super::playstation::Mode,
) -> Option<HookDisabledBy> {
    match setting {
        HapticsSetting::Off => Some(HookDisabledBy::Haptics),
        HapticsSetting::Auto if mode() == super::playstation::Mode::Off => {
            Some(HookDisabledBy::DualSense)
        }
        HapticsSetting::Auto | HapticsSetting::ForceOn => None,
    }
}

/// Puts the hook in front of the mixer's output step and starts the player
/// when enabled (on by default when a PlayStation controller is detected or
/// connects later; `LARP_DS_HAPTICS=0` disables it).
///
/// # Safety
/// The image of `size` bytes at `base` stays mapped and nothing of it runs yet.
#[cfg(windows)]
pub(super) unsafe fn apply_asked(base: usize, size: usize) {
    use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE,
        PAGE_READWRITE, VirtualAlloc, VirtualFree, VirtualProtect,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let setting = parse_haptics_setting(std::env::var("LARP_DS_HAPTICS").ok().as_deref());
    match hook_disabled_by(setting, super::playstation::mode) {
        Some(HookDisabledBy::Haptics) => {
            #[cfg(feature = "diagnostics")]
            cadence::on_hook(Err(
                "LARP_DS_HAPTICS=0 disables the mixer hook. Restore Auto for haptics and DualSense, then restart.",
            ));
            tracing::debug!("haptics: disabled by LARP_DS_HAPTICS=0");
            return;
        }
        Some(HookDisabledBy::DualSense) => {
            #[cfg(feature = "diagnostics")]
            cadence::on_hook(Err(
                "LARP_DUALSENSE=0 disables the mixer hook with automatic haptics. Restore Auto for DualSense and restart.",
            ));
            tracing::debug!("haptics: skipped because LARP_DUALSENSE=0");
            return;
        }
        None => {}
    }
    LOG.store(
        super::playstation::env_flag("LARP_HAPTICS_LOG"),
        Ordering::Relaxed,
    );
    if OUTPUT_STEP + OUTPUT_PROLOGUE.len() > size {
        #[cfg(feature = "diagnostics")]
        cadence::on_hook(Err("mixer output step outside the main image"));
        return;
    }
    let at = base + OUTPUT_STEP;
    // SAFETY: inside the mapped image (checked above); nothing runs yet.
    let found = unsafe { std::slice::from_raw_parts(at as *const u8, OUTPUT_PROLOGUE.len()) };
    if found != OUTPUT_PROLOGUE {
        #[cfg(feature = "diagnostics")]
        cadence::on_hook(Err("unexpected mixer output step prologue"));
        tracing::warn!(
            "haptics: not hooked, the mixer's output step is not the expected code (another build?)"
        );
        return;
    }
    let jump = |to: usize| -> [u8; 14] {
        let mut j = [0xff, 0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        j[6..].copy_from_slice(&(to as u64).to_le_bytes());
        j
    };
    // SAFETY: allocate RW first, populate the trampoline, then lock down to RX (W^X).
    let trampoline = unsafe {
        VirtualAlloc(
            std::ptr::null(),
            64,
            MEM_COMMIT | MEM_RESERVE,
            PAGE_READWRITE,
        )
    }
    .cast::<u8>();
    if trampoline.is_null() {
        #[cfg(feature = "diagnostics")]
        cadence::on_hook(Err("mixer trampoline allocation failed"));
        return;
    }
    // SAFETY: our RW page: write the displaced prologue and jump back after it,
    // then transition to RX and flush the instruction cache.
    unsafe {
        std::ptr::copy_nonoverlapping(OUTPUT_PROLOGUE.as_ptr(), trampoline, OUTPUT_PROLOGUE.len());
        let back = jump(at + OUTPUT_PROLOGUE.len());
        std::ptr::copy_nonoverlapping(
            back.as_ptr(),
            trampoline.add(OUTPUT_PROLOGUE.len()),
            back.len(),
        );
        let mut old = 0;
        if VirtualProtect(trampoline.cast(), 64, PAGE_EXECUTE_READ, &mut old) == 0 {
            let _ = VirtualFree(trampoline.cast(), 0, MEM_RELEASE);
            tracing::warn!("haptics: not hooked, trampoline page would not become RX");
            return;
        }
        let _ = FlushInstructionCache(GetCurrentProcess(), trampoline.cast(), 64);
    }
    GAIN.store(gain_from_env().to_bits(), Ordering::Relaxed);
    let speaker = parse_haptics_setting(std::env::var("LARP_DS_SPEAKER").ok().as_deref());
    SPEAKER.store(speaker != HapticsSetting::Off, Ordering::Relaxed);
    SPK_GAIN.store(speaker_gain_from_env().to_bits(), Ordering::Relaxed);
    RUMBLE_MIX.store(rumble_mix_from_env().to_bits(), Ordering::Relaxed);
    TRAMPOLINE.store(trampoline as usize, Ordering::Relaxed);
    IMAGE.store(base, Ordering::Relaxed);
    let mut patch = [0x90u8; OUTPUT_PROLOGUE.len()];
    patch[..14].copy_from_slice(&jump(
        output_step as unsafe extern "system" fn(usize) -> usize as usize,
    ));
    let mut old = 0;
    // SAFETY: the title's function head (checked above), made writable for the write and put back.
    unsafe {
        if VirtualProtect(
            at as *const _,
            patch.len(),
            PAGE_EXECUTE_READWRITE,
            &mut old,
        ) == 0
        {
            TRAMPOLINE.store(0, Ordering::Relaxed);
            let _ = VirtualFree(trampoline.cast(), 0, MEM_RELEASE);
            #[cfg(feature = "diagnostics")]
            cadence::on_hook(Err("mixer output step not writable"));
            tracing::warn!("haptics: not hooked, the mixer's code would not become writable");
            return;
        }
        std::ptr::copy_nonoverlapping(patch.as_ptr(), at as *mut u8, patch.len());
        VirtualProtect(at as *const _, patch.len(), old, &mut old);
        let _ = FlushInstructionCache(GetCurrentProcess(), at as *const _, patch.len());
    }
    // SAFETY: as above: the mapped image, before the title runs.
    if !unsafe { hook_pad_speaker(base, size) } {
        tracing::warn!(
            "haptics: the pad speaker is not hooked (another build?); its sounds stay on the TV"
        );
    }
    HOOKED.store(true, Ordering::Release);
    #[cfg(feature = "diagnostics")]
    cadence::on_hook(Ok(()));
    if setting == HapticsSetting::ForceOn || super::playstation::present() {
        start_player();
    } else {
        tracing::info!(
            "haptics: mixer hook ready in standby (will start automatically when a PlayStation pad connects; LARP_DS_HAPTICS=0 disables)"
        );
    }
}

/// Sends route 6 to the `Pad` group (see the module header): points
/// `PadHaptics`'s tail call at [`after_pad_haptics`] and route 6's jump table
/// entry at [`speaker_route`], through jumps in a page near the image. Every
/// site is checked first; nothing is written unless all match.
///
/// # Safety
/// The image of `size` bytes at `base` stays mapped and nothing of it runs yet.
#[cfg(windows)]
unsafe fn hook_pad_speaker(base: usize, size: usize) -> bool {
    let entry = |route: usize| ROUTE_TABLE + (route - ROUTE_FIRST) * 4;
    let in_image = |at: usize, len: usize| at + len <= size;
    if !in_image(PAD_HAPTICS_TAIL, 5)
        || !in_image(ROUTE_REWRITE, ROUTE_REWRITE_BYTES.len())
        || !in_image(ROUTE6_BRANCH, ROUTE6_BRANCH_BYTES.len())
        || !in_image(RADIO_GROUP_STORE, RADIO_GROUP_STORE_BYTES.len())
        || !in_image(RADIO_UPDATE, RADIO_UPDATE_PROLOGUE.len())
        || !in_image(SOUND_OF_HANDLE, SOUND_OF_HANDLE_PROLOGUE.len())
        || !in_image(SOUND_STOP, SOUND_STOP_PROLOGUE.len())
        || !in_image(REGISTER_GROUP, REGISTER_GROUP_PROLOGUE.len())
        || !in_image(CREATE_GROUP, CREATE_GROUP_PROLOGUE.len())
        || !in_image(entry(ROUTE_HAPTICS), 4)
    {
        return false;
    }
    // SAFETY: inside the mapped image (checked above).
    let bytes = |at: usize, len: usize| unsafe {
        std::slice::from_raw_parts((base + at) as *const u8, len)
    };
    // SAFETY: as above.
    let table =
        |route: usize| unsafe { std::ptr::read_unaligned((base + entry(route)) as *const i32) };
    let points_at = |route: usize, target: usize| {
        (ROUTE_TABLE as i64 + i64::from(table(route))) == target as i64
    };
    if bytes(PAD_HAPTICS_TAIL, 5) != PAD_HAPTICS_TAIL_BYTES
        || bytes(ROUTE_REWRITE, ROUTE_REWRITE_BYTES.len()) != ROUTE_REWRITE_BYTES
        || bytes(ROUTE6_BRANCH, ROUTE6_BRANCH_BYTES.len()) != ROUTE6_BRANCH_BYTES
        || bytes(RADIO_GROUP_STORE, RADIO_GROUP_STORE_BYTES.len()) != RADIO_GROUP_STORE_BYTES
        || bytes(RADIO_UPDATE, RADIO_UPDATE_PROLOGUE.len()) != RADIO_UPDATE_PROLOGUE
        || bytes(SOUND_OF_HANDLE, SOUND_OF_HANDLE_PROLOGUE.len()) != SOUND_OF_HANDLE_PROLOGUE
        || bytes(SOUND_STOP, SOUND_STOP_PROLOGUE.len()) != SOUND_STOP_PROLOGUE
        || bytes(REGISTER_GROUP, REGISTER_GROUP_PROLOGUE.len()) != REGISTER_GROUP_PROLOGUE
        || bytes(CREATE_GROUP, CREATE_GROUP_PROLOGUE.len()) != CREATE_GROUP_PROLOGUE
        || !points_at(ROUTE_SPEAKER, ROUTE_NONE_TARGET)
        || !points_at(ROUTE_HAPTICS, ROUTE_HAPTICS_TARGET)
    {
        return false;
    }
    let Some(pages) = speaker_memory::SpeakerPages::near(base) else {
        return false;
    };
    let page = pages.code();
    // The route and radio flags live on a separate writable, non-executable page.
    let tail_stub = page;
    let route_stub = page + 16;
    let rewrite_stub = page + 32;
    let slot = pages.flags();
    let radio_flag = slot + size_of::<u32>();
    let radio_at = page + 96;
    // Then the update's trampoline (its prologue, then a jump back) and the
    // jump to ours.
    let update_trampoline = page + 160;
    let update_stub = page + 208;
    let jump = |to: usize| -> [u8; 14] {
        let mut j = [0xff, 0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        j[6..].copy_from_slice(&(to as u64).to_le_bytes());
        j
    };
    let rel = |from: usize, to: usize| i32::try_from(to as i64 - from as i64).ok();
    let (Some(tail_rel), Some(route_rel), Some(rewrite_rel), Some(slot_rel)) = (
        rel(base + PAD_HAPTICS_TAIL + 5, tail_stub),
        rel(base + ROUTE_TABLE, route_stub),
        rel(base + ROUTE_REWRITE + 5, rewrite_stub),
        rel(rewrite_stub + 6, slot),
    ) else {
        return false;
    };
    let Some(update_rel) = rel(base + RADIO_UPDATE + 5, update_stub) else {
        return false;
    };
    let (Some(radio), Some(radio_rel)) = (
        radio_stub(radio_at, radio_flag, base + RADIO_GROUP_STORE_NEXT),
        rel(base + RADIO_GROUP_STORE + 5, radio_at),
    ) else {
        return false;
    };
    // SAFETY: the first page fits every stub. The second starts with two aligned u32s.
    unsafe {
        let after =
            jump(after_pad_haptics as unsafe extern "system" fn(usize, usize) -> usize as usize);
        std::ptr::copy_nonoverlapping(after.as_ptr(), tail_stub as *mut u8, after.len());
        let route = jump(speaker_route as extern "system" fn(usize, u32, u32) -> i32 as usize);
        std::ptr::copy_nonoverlapping(route.as_ptr(), route_stub as *mut u8, route.len());
        let mut load = [0x8b, 0x3d, 0, 0, 0, 0];
        load[2..].copy_from_slice(&slot_rel.to_le_bytes());
        std::ptr::copy_nonoverlapping(load.as_ptr(), rewrite_stub as *mut u8, load.len());
        let on = jump(base + ROUTE_REWRITE_NEXT);
        std::ptr::copy_nonoverlapping(on.as_ptr(), (rewrite_stub + 6) as *mut u8, on.len());
        (*(slot as *const AtomicU32)).store(2, Ordering::Relaxed);
        std::ptr::copy_nonoverlapping(radio.as_ptr(), radio_at as *mut u8, radio.len());
        (*(radio_flag as *const AtomicU32)).store(0, Ordering::Relaxed);
        let prologue = RADIO_UPDATE_PROLOGUE;
        std::ptr::copy_nonoverlapping(
            prologue.as_ptr(),
            update_trampoline as *mut u8,
            prologue.len(),
        );
        let back = jump(base + RADIO_UPDATE + prologue.len());
        std::ptr::copy_nonoverlapping(
            back.as_ptr(),
            (update_trampoline + prologue.len()) as *mut u8,
            back.len(),
        );
        let ours =
            jump(radio_update as extern "system" fn(usize, usize, usize, usize) -> usize as usize);
        std::ptr::copy_nonoverlapping(ours.as_ptr(), update_stub as *mut u8, ours.len());
    }
    let mut update_jump = [0xe9, 0, 0, 0, 0];
    update_jump[1..].copy_from_slice(&update_rel.to_le_bytes());
    let radio_enabled = parse_radio(&std::env::var("LARP_DS_POLICE_RADIO").unwrap_or_default());
    // `jmp stub` and a 4-byte `nop` over the 9-byte store.
    let mut radio_jump = [0xe9, 0, 0, 0, 0, 0x0f, 0x1f, 0x40, 0x00];
    radio_jump[1..5].copy_from_slice(&radio_rel.to_le_bytes());
    let mut tail = [0xe9, 0, 0, 0, 0];
    tail[1..].copy_from_slice(&tail_rel.to_le_bytes());
    let mut rewrite = [0xe9, 0, 0, 0, 0];
    rewrite[1..].copy_from_slice(&rewrite_rel.to_le_bytes());
    let sites: [(usize, &[u8]); 6] = [
        (base + PAD_HAPTICS_TAIL, &tail),
        (base + entry(ROUTE_SPEAKER), &route_rel.to_le_bytes()),
        (base + ROUTE6_BRANCH, &NOP6),
        (base + ROUTE_REWRITE, &rewrite),
        (base + RADIO_GROUP_STORE, &radio_jump),
        (base + RADIO_UPDATE, &update_jump),
    ];
    // SAFETY: all six sites were checked above, before the title starts.
    if !unsafe { pages.install(sites) } {
        return false;
    }
    // Only a complete installation leaves process-lifetime pointers to publish.
    RADIO.store(radio_enabled, Ordering::Relaxed);
    RADIO_ORIGINAL.store(update_trampoline, Ordering::Release);
    RADIO_BASE.store(base, Ordering::Release);
    ROUTE_SLOT.store(slot, Ordering::Release);
    RADIO_SLOT.store(radio_flag, Ordering::Release);
    true
}

/// Plays the ring on the controller's audio endpoint.
#[cfg(windows)]
mod player {
    use super::super::Feedback;
    use super::{
        BACKLOG, BT_SINKS, FRAME, GAIN, LIVE_DISABLED, LOG, PLAYING, RATE, ROUTED, RUMBLE_MIX,
        Resampler, RumbleSynth, SPEAKER, SPK_GAIN, STOPPING, STREAMING, USB_PLAYING, clear_rings,
        current_rumble, interleave_limited_with_speaker, lock, lock_speaker,
    };
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};

    use windows::Win32::Foundation::PROPERTYKEY;
    use windows::Win32::Media::Audio::{
        AUDCLNT_SHAREMODE_SHARED, DEVICE_STATE_ACTIVE, IAudioClient, IAudioRenderClient, IMMDevice,
        IMMDeviceEnumerator, MMDeviceEnumerator, eRender,
    };
    use windows::Win32::System::Com::StructuredStorage::PropVariantClear;
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
        STGM_READ,
    };
    use windows::Win32::System::Variant::VT_LPWSTR;
    use windows::core::GUID;

    /// RAII guard so `STREAMING` always clears when playback exits or errors.
    struct StreamingGuard;
    impl StreamingGuard {
        fn enter() -> Self {
            STREAMING.store(true, Ordering::Release);
            Self
        }
    }
    impl Drop for StreamingGuard {
        fn drop(&mut self) {
            STREAMING.store(false, Ordering::Release);
        }
    }

    /// `PKEY_Device_FriendlyName`.
    const FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY {
        fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
        pid: 14,
    };
    /// Buffer asked of WASAPI (100 ns units).
    const BUFFER_HNS: i64 = 400_000;
    /// `WAVE_FORMAT_IEEE_FLOAT` and `WAVE_FORMAT_EXTENSIBLE`.
    const FLOAT_TAG: u16 = 3;
    const EXTENSIBLE_TAG: u16 = 0xfffe;
    /// `KSDATAFORMAT_SUBTYPE_IEEE_FLOAT`.
    const FLOAT_SUBTYPE: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);

    pub fn run() {
        // SAFETY: COM on this thread of ours.
        if let Err(e) = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok() {
            tracing::warn!(error = %e, "haptics: no COM; not played");
            return;
        }
        let mut announced = false;
        while !STOPPING.load(Ordering::Acquire) {
            let before_probe = super::wake_seq();
            // SAFETY: COM calls with parameters built here.
            match unsafe { find() } {
                Ok(Some((device, name))) => {
                    announced = false;
                    // SAFETY: as above.
                    if let Err(e) = unsafe { play(&device, &name) } {
                        if !STOPPING.load(Ordering::Acquire) {
                            tracing::warn!(error = %e, "haptics: playback stopped; looking for the controller again");
                        }
                    }
                }
                Ok(None) if !announced => {
                    tracing::warn!(
                        "haptics: no 4-channel DualSense audio endpoint (connect it by USB); looking again every few seconds"
                    );
                    announced = true;
                }
                Ok(None) => {}
                Err(e) => tracing::warn!(error = %e, "haptics: could not list audio endpoints"),
            }
            // A Bluetooth pad may be taking the haptics ring meanwhile; only
            // clear the haptics ring when no Bluetooth sink is attached.
            if BT_SINKS.load(Ordering::Acquire) == 0 {
                clear_rings();
            } else if let Some(ring) = lock_speaker().as_mut() {
                ring.clear();
            }
            if STOPPING.load(Ordering::Acquire) {
                break;
            }
            super::wait_for_retry(before_probe, Duration::from_secs(3));
        }
    }

    /// Whether an endpoint name is the controller's.
    pub(super) fn is_dualsense(name: &str) -> bool {
        name.contains("DualSense") || name.contains("Wireless Controller")
    }

    /// Picks the first matching DualSense candidate whose probed channel count
    /// is 4, skipping non-DualSense endpoints and any candidate whose probe
    /// fails (e.g. a stale or asleep Bluetooth "Wireless Controller" endpoint).
    pub(super) fn select_endpoint<D, E, I, F>(
        candidates: I,
        mut probe_channels: F,
    ) -> Option<(D, String)>
    where
        I: IntoIterator<Item = (D, String)>,
        F: FnMut(&D, &str) -> Result<u16, E>,
        E: std::fmt::Display,
    {
        for (device, name) in candidates {
            if !is_dualsense(&name) {
                continue;
            }
            match probe_channels(&device, &name) {
                Ok(4) => return Some((device, name)),
                Ok(channels) => {
                    tracing::debug!(
                        name,
                        channels,
                        "haptics: skipping non-4-channel controller endpoint"
                    );
                }
                Err(error) => {
                    tracing::debug!(name, %error, "haptics: skipping unavailable controller endpoint");
                }
            }
        }
        None
    }

    /// The controller's endpoint: a render endpoint by its name, with 4 channels.
    unsafe fn find() -> windows::core::Result<Option<(IMMDevice, String)>> {
        // SAFETY: COM calls with parameters built here; the property and the
        // mix format are read, then freed.
        unsafe {
            let devices: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let list = devices.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
            let count = list.GetCount()?;
            let mut candidates = Vec::with_capacity(count as usize);
            for i in 0..count {
                let Ok(device) = list.Item(i) else {
                    continue;
                };
                let Ok(store) = device.OpenPropertyStore(STGM_READ) else {
                    continue;
                };
                let Ok(mut value) = store.GetValue(&FRIENDLY_NAME) else {
                    continue;
                };
                let inner = &value.Anonymous.Anonymous;
                let name = if inner.vt == VT_LPWSTR && !inner.Anonymous.pwszVal.is_null() {
                    inner.Anonymous.pwszVal.to_string().unwrap_or_default()
                } else {
                    String::new()
                };
                let _ = PropVariantClear(&mut value);
                candidates.push((device, name));
            }
            Ok(select_endpoint(candidates, |device, _| {
                let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
                let format = client.GetMixFormat()?;
                if format.is_null() {
                    return Ok(0);
                }
                let channels = (*format).nChannels;
                CoTaskMemFree(Some(format as *const _));
                Ok::<u16, windows::core::Error>(channels)
            }))
        }
    }

    unsafe fn play(device: &IMMDevice, name: &str) -> windows::core::Result<()> {
        // SAFETY: COM calls with parameters built here; the render buffer is
        // written only between `GetBuffer` and `ReleaseBuffer`.
        unsafe {
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            let format = client.GetMixFormat()?;
            if format.is_null() {
                tracing::warn!(
                    name,
                    "haptics: controller returned null mix format; retrying"
                );
                return Ok(());
            }
            let f = *format;
            let float = f.wFormatTag == FLOAT_TAG
                || (f.wFormatTag == EXTENSIBLE_TAG && f.cbSize >= 22 && {
                    // WAVEFORMATEXTENSIBLE: SubFormat after the 18-byte header and 6 more bytes.
                    let sub = (format as *const u8)
                        .add(24)
                        .cast::<GUID>()
                        .read_unaligned();
                    sub == FLOAT_SUBTYPE
                });
            let channels = usize::from(f.nChannels);
            let rate = f.nSamplesPerSec;
            let bits = f.wBitsPerSample;
            let result =
                client.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, BUFFER_HNS, 0, format, None);
            CoTaskMemFree(Some(format as *const _));
            result?;
            if !(float && bits == 32 || !float && bits == 16) {
                tracing::warn!(
                    bits,
                    float,
                    "haptics: the controller's mix format is not 32-bit float or 16-bit; not played"
                );
                return Ok(());
            }
            if rate != RATE {
                tracing::info!(
                    rate,
                    "haptics: controller mix rate differs from 48 kHz; enabling linear resampler"
                );
            }
            let size = client.GetBufferSize()?;
            let render: IAudioRenderClient = client.GetService()?;
            client.Start()?;
            let mut applied = Feedback::default();
            /// Route 6 goes back to the TV and Bluetooth pads may resume the
            /// ring when USB playback ends, however it ends.
            struct Playing;
            impl Drop for Playing {
                fn drop(&mut self) {
                    PLAYING.store(false, Ordering::Release);
                    USB_PLAYING.store(false, Ordering::Release);
                    super::refresh_route_six();
                }
            }
            PLAYING.store(true, Ordering::Release);
            USB_PLAYING.store(true, Ordering::Release);
            super::refresh_route_six();
            let _playing = Playing;
            let _streaming = StreamingGuard::enter();
            tracing::info!(
                name,
                channels,
                rate,
                bits,
                buffer = size,
                speaker = SPEAKER.load(Ordering::Relaxed),
                rumble_mix =
                    format_args!("{:.2}", f32::from_bits(RUMBLE_MIX.load(Ordering::Relaxed))),
                "haptics: playing PadHaptics + fused rumble on DualSense channels 3 and 4, Pad (speaker) on 1 and 2"
            );
            let target = ((u64::from(rate) * 25 / 1000) as u32)
                .max(FRAME as u32)
                .min(size);
            let in_cap = ((size as f64 * f64::from(RATE) / f64::from(rate.max(1))).ceil() as usize
                + 4)
            .max(size as usize);
            let mut frames = vec![[0f32; 2]; in_cap];
            let mut spoken = vec![[0f32; 2]; in_cap];
            let mut resampled = vec![[0f32; 2]; size as usize];
            let mut spoken_resampled = vec![[0f32; 2]; size as usize];
            let mut mixed = vec![0f32; size as usize * channels];
            let mut synth = RumbleSynth::new();
            let mut menu_touch = super::MenuTouch::default();
            let mut was_menu = false;
            let mut resampler = Resampler::new(rate);
            let mut speaker_resampler = Resampler::new(rate);
            let mut logged = Instant::now();
            let (mut played, mut starved) = (0u64, 0u64);
            // Event edges for LARP_HAPTICS_LOG: the submix split into events,
            // so the log says which in-game moments drive the pad speaker.
            let level_db = std::env::var("LARP_HAPTICS_LEVEL_DB")
                .ok()
                .and_then(|s| s.trim().parse::<f32>().ok())
                .unwrap_or(-60.0);
            let level_thresh = 10f32.powf(level_db / 20.0);
            let mut edge_logged = Instant::now();
            let mut win_peak = 0f32;
            let mut event = false;
            let mut event_since = Instant::now();
            let mut quiet = 0u32;
            while !STOPPING.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(3));
                // Live toggles (F10) change who gets route 6.
                super::refresh_route_six();
                if STOPPING.load(Ordering::Acquire) {
                    break;
                }
                // Reset the dedicated controller stream to discard samples
                // already submitted to WASAPI, including a fast mute/unmute.
                let now = Feedback::current();
                if now != applied {
                    // Flush queued actuator samples on a mute edge. The
                    // speaker still needs this same endpoint while muted.
                    if applied.enabled() {
                        client.Stop()?;
                        client.Reset()?;
                        client.Start()?;
                    }
                    synth = RumbleSynth::new();
                    resampler = Resampler::new(rate);
                    menu_touch = super::MenuTouch::default();
                    speaker_resampler = Resampler::new(rate);
                    applied = now;
                }
                if LIVE_DISABLED.load(Ordering::Acquire) {
                    synth = RumbleSynth::new();
                    continue;
                }
                let padding = client.GetCurrentPadding()?;
                if padding >= target {
                    continue;
                }
                let want = (target - padding) as usize;
                let reset =
                    LOG.load(Ordering::Relaxed) && logged.elapsed() >= Duration::from_secs(5);
                let in_want = if rate == RATE {
                    want.min(frames.len())
                } else {
                    ((want as f64 * f64::from(RATE) / f64::from(rate.max(1))).floor() as usize)
                        .max(1)
                        .min(frames.len())
                };
                // Each ring on its own: a group the title skips (nothing to
                // play) leaves its ring empty, and its channels play silence.
                let take = |ring: &mut Option<super::Ring>, out: &mut [[f32; 2]]| {
                    let ring = ring.as_mut()?;
                    ring.trim(BACKLOG);
                    let got = ring.pop_into(out);
                    let stats = (ring.frames, ring.dropped, ring.peak);
                    if reset {
                        ring.frames = 0;
                        ring.dropped = 0;
                        ring.peak = 0.0;
                    }
                    Some((got, stats))
                };
                let Some((mut got_haptics, stats)) = take(&mut lock(), &mut frames[..in_want])
                else {
                    return Ok(());
                };
                let (got_speaker, speaker_stats) =
                    take(&mut lock_speaker(), &mut spoken[..in_want]).unwrap_or((0, (0, 0, 0.0)));
                if LOG.load(Ordering::Relaxed) {
                    if got_speaker > 0 {
                        let mut peak = 0f32;
                        for &[l, r] in &spoken[..got_speaker] {
                            peak = peak.max(l.abs()).max(r.abs());
                        }
                        win_peak = win_peak.max(peak);
                    }
                    if edge_logged.elapsed() >= Duration::from_millis(500) {
                        let secs = edge_logged.elapsed().as_secs_f32();
                        let peak = std::mem::replace(&mut win_peak, 0f32);
                        edge_logged = Instant::now();
                        if peak >= level_thresh {
                            let peak_db = 20.0 * peak.log10();
                            if !event {
                                event = true;
                                event_since = Instant::now();
                                tracing::info!(peak_db, "haptics: pad speaker sound started");
                            }
                            quiet = 0;
                            tracing::info!(peak_db, window_s = secs, "haptics: pad speaker level");
                        } else if event {
                            quiet += 1;
                            if quiet >= 2 {
                                tracing::info!(
                                    duration_s = event_since.elapsed().as_secs_f32(),
                                    "haptics: pad speaker sound ended"
                                );
                                event = false;
                                quiet = 0;
                            }
                        }
                    }
                }
                let (target_low, target_high) = if applied.enabled() {
                    current_rumble()
                } else {
                    got_haptics = 0;
                    (0.0, 0.0)
                };
                let mix = f32::from_bits(RUMBLE_MIX.load(Ordering::Relaxed));
                let menu = super::menu_active();
                if menu != was_menu {
                    synth = RumbleSynth::new();
                    menu_touch = super::MenuTouch::default();
                    was_menu = menu;
                }
                let active = if menu {
                    menu_touch.begin(target_low.max(target_high), mix, &frames[..got_haptics]);
                    menu_touch.active()
                } else {
                    synth.is_active(target_low, target_high, mix)
                };
                // When PadHaptics is quiet but SetRumbleState is active (or decaying),
                // synthesize a short chunk so rumble stays responsive without adding latency.
                if got_haptics == 0 && active {
                    got_haptics = in_want.min(FRAME);
                    frames[..got_haptics].fill([0.0; 2]);
                }
                let got = got_haptics.max(got_speaker);
                // Nothing to play: let the endpoint run dry (it plays silence)
                // rather than add latency ahead of the next haptic sound.
                if got > 0 && applied == Feedback::current() {
                    if got > got_haptics {
                        frames[got_haptics..got].fill([0.0; 2]);
                    }
                    if got > got_speaker {
                        spoken[got_speaker..got].fill([0.0; 2]);
                    }
                    let gain = f32::from_bits(GAIN.load(Ordering::Relaxed));
                    let speaker_gain = if SPEAKER.load(Ordering::Relaxed) {
                        f32::from_bits(SPK_GAIN.load(Ordering::Relaxed))
                    } else {
                        0.0
                    };
                    for frame in &mut frames[..got] {
                        *frame = if menu {
                            menu_touch.sample(*frame, gain)
                        } else {
                            synth.process_frame(*frame, gain, target_low, target_high, mix)
                        };
                    }
                    let (ready_haptics, ready_speaker): (&[[f32; 2]], &[[f32; 2]]) = if rate == RATE
                    {
                        (&frames[..got], &spoken[..got])
                    } else {
                        let out_n = resampler.process(&frames[..got], &mut resampled[..want]);
                        let spk_n = speaker_resampler
                            .process(&spoken[..got], &mut spoken_resampled[..want]);
                        (&resampled[..out_n], &spoken_resampled[..spk_n.min(out_n)])
                    };
                    if !ready_haptics.is_empty() {
                        let out_frames = ready_haptics.len();
                        let data = render.GetBuffer(out_frames as u32)?;
                        let out = &mut mixed[..out_frames * channels];
                        interleave_limited_with_speaker(
                            ready_haptics,
                            ready_speaker,
                            speaker_gain,
                            channels,
                            out,
                        );
                        if float {
                            std::ptr::copy_nonoverlapping(
                                out.as_ptr(),
                                data.cast::<f32>(),
                                out.len(),
                            );
                        } else {
                            let data =
                                std::slice::from_raw_parts_mut(data.cast::<i16>(), out.len());
                            for (d, &s) in data.iter_mut().zip(out.iter()) {
                                *d = (s * 32767.0) as i16;
                            }
                        }
                        render.ReleaseBuffer(out_frames as u32, 0)?;
                        played += out_frames as u64;
                    }
                } else if padding == 0 {
                    starved += 1;
                }
                if LOG.load(Ordering::Relaxed) && logged.elapsed() >= Duration::from_secs(5) {
                    let secs = logged.elapsed().as_secs_f32();
                    tracing::info!(
                        mixer_frames_per_s = stats.0 as f32 / secs,
                        dropped = stats.1,
                        peak_db = 20.0 * stats.2.max(1e-9).log10(),
                        speaker_frames_per_s = speaker_stats.0 as f32 / secs,
                        speaker_peak_db = 20.0 * speaker_stats.2.max(1e-9).log10(),
                        route6_lookups = ROUTED.swap(0, Ordering::Relaxed),
                        played_per_s = played as f32 / secs,
                        starved,
                        "haptics: levels"
                    );
                    logged = Instant::now();
                    played = 0;
                    starved = 0;
                }
            }
            let _ = client.Stop();
            Ok(())
        }
    }
}

/// Hooks the mixer when `LARP_DS_HAPTICS` is on (default on when a PlayStation
/// controller is detected; `0` disables), once, in the main image.
#[cfg(windows)]
pub(super) fn install() {
    static INSTALLED: AtomicBool = AtomicBool::new(false);
    if INSTALLED.swap(true, Ordering::AcqRel) {
        return;
    }
    let Some(base) = crate::runtime::main_image() else {
        #[cfg(feature = "diagnostics")]
        cadence::on_hook(Err("main image unavailable"));
        return;
    };
    // SAFETY: called while the HLE modules are set up, before the title runs.
    unsafe { apply_asked(base, crate::runtime::image_size(base)) };
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The route tests set the same globals: one at a time.
    static ROUTE_STATE: Mutex<()> = Mutex::new(());

    #[test]
    fn menu_mode_spans_nested_screens_and_ends_on_return_to_world() {
        for screen in [
            "frontend",
            "user_pause",
            "sys_pause",
            "menu_pause",
            "pause_menu",
            "extra_pause",
            "modal",
            "map",
            "shop_menu",
            "no_local_player",
        ] {
            assert!(menu_screen(true, Some(screen)));
            assert!(!menu_screen(false, Some(screen)));
        }
        assert!(!menu_screen(true, None));
    }

    #[test]
    fn max_grip_strength_keeps_old_levels_and_the_menu_tap_duration() {
        for db in [-6.0, 0.0, 6.0, 10.0, 14.0, 16.0] {
            assert_eq!(extra_grip_scale(linear_gain(db).unwrap()), 1.0);
        }
        let max = linear_gain(20.0).unwrap();
        assert!((extra_grip_scale(max) - 1.58489).abs() < 0.0001);
        assert!(extra_grip_scale(linear_gain(24.0).unwrap()) < 1.586);
        let mut strong = MenuTouch::default();
        let mut boosted = MenuTouch::default();
        for tap in [&mut strong, &mut boosted] {
            tap.begin(0.8, DEFAULT_RUMBLE_MIX, &[]);
        }
        let mut active = 0;
        for _ in 0..4800 {
            let old = strong.sample([0.0; 2], linear_gain(16.0).unwrap())[0];
            let new = boosted.sample([0.0; 2], max)[0];
            assert!((new - old * 1.58489).abs() < 0.0001);
            active += usize::from(new != 0.0);
        }
        assert_eq!(active, MenuTouch::WIDTH);
        let stereo = boosted.sample([0.1, -0.2], max);
        assert!(stereo[0] > 0.15 && stereo[1] == -2.0 * stereo[0]);
    }

    #[test]
    fn speaker_gain_is_independent_and_bounded_at_startup() {
        for invalid in [None, Some(""), Some("NaN"), Some("inf"), Some("x")] {
            assert_eq!(speaker_gain_from_text(invalid), 1.0);
        }
        for db in [-100, -6, 0, 3, 5, 9, 100] {
            assert_eq!(
                speaker_gain_from_text(Some(&db.to_string())),
                linear_gain(db as f32).unwrap()
            );
        }
        assert_eq!(speaker_frame([f32::NAN, 0.0], 1.0), [0.0; 2]);
    }

    #[test]
    fn speaker_boost_preserves_quiet_detail_and_limits_loud_stereo_together() {
        let old = linear_gain(5.0).unwrap();
        let max = linear_gain(9.0).unwrap();
        assert_eq!(speaker_frame([0.5, -0.1], old), [0.5 * old, -0.1 * old]);
        assert_eq!(speaker_frame([0.1, -0.2], max), [0.1 * max, -0.2 * max]);
        let mut last = 0.0;
        for n in 1..=1000 {
            let v = n as f32 / 1000.0;
            let [l, r] = speaker_frame([v, -v * 0.5], max);
            assert!(l > last && l < 1.0 && r == -l * 0.5);
            last = l;
        }
        assert_eq!(speaker_frame([f32::NAN, 0.0], max), [0.0; 2]);
    }

    #[test]
    fn menu_tap_has_no_dc_no_tail_and_no_repeat_until_release() {
        let mut touch = MenuTouch::default();
        touch.begin(0.85, DEFAULT_RUMBLE_MIX, &[]);
        let mut sum = 0.0;
        let mut peak = 0.0_f32;
        for n in 0..4800 {
            if n % 144 == 0 {
                touch.begin(0.8, DEFAULT_RUMBLE_MIX, &[]);
            }
            let [l, r] = touch.sample([0.0; 2], 2.51);
            assert_eq!(l, r);
            if !(288..672).contains(&n) {
                assert_eq!(l, 0.0);
            }
            peak = peak.max(l.abs());
            sum += l;
        }
        assert!(sum.abs() < 0.0001 && (0.18..0.32).contains(&peak));
        touch.begin(0.0, DEFAULT_RUMBLE_MIX, &[]);
        touch.begin(0.9, DEFAULT_RUMBLE_MIX, &[]);
        assert!(touch.active());
    }

    #[test]
    fn menu_native_stereo_cancels_motor_fallback_and_respects_zero_mix() {
        let mut touch = MenuTouch::default();
        touch.begin(0.7, DEFAULT_RUMBLE_MIX, &[]);
        for _ in 0..256 {
            assert_eq!(touch.sample([0.0; 2], 2.51), [0.0; 2]);
        }
        let signal = [0.27, -0.12];
        touch.begin(0.7, DEFAULT_RUMBLE_MIX, &[signal]);
        assert_eq!(touch.sample(signal, 2.51), signal);
        for _ in 0..2000 {
            assert_eq!(touch.sample([0.0; 2], 2.51), [0.0; 2]);
        }
        touch.begin(0.0, 0.0, &[]);
        touch.begin(1.0, 0.0, &[]);
        assert!(!touch.active());
    }

    /// Run in a dedicated process only. Uses the production HID reader,
    /// rumble mailbox and WASAPI player. No game or saved profile required.
    #[cfg(windows)]
    #[test]
    #[ignore = "sends two short physical feedback pulses to one wired DualSense"]
    fn usb_bench() {
        use super::super::{Feedback, playstation as ps};
        use std::{thread::sleep, time::Duration};
        if std::env::var("DS5_USB_BENCH").as_deref() != Ok("1") {
            return;
        }
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                ps::clear_triggers();
                stop();
                ps::stop_rumble();
            }
        }
        let _reset = Reset;
        GAIN.store(gain_from_env().to_bits(), Ordering::Relaxed);
        RUMBLE_MIX.store(DEFAULT_RUMBLE_MIX.to_bits(), Ordering::Relaxed);
        start_player();
        let mut pads = Vec::new();
        for _ in 0..150 {
            ps::pads_into(&mut pads);
            if is_streaming() && !pads.is_empty() {
                break;
            }
            sleep(Duration::from_millis(20));
        }
        assert!(is_streaming(), "quad WASAPI failed");
        assert_eq!(pads.len(), 1, "expected one pad reporting over USB");
        let id = pads[0].0;
        let f = Feedback::current();
        println!("USB input received, quad WASAPI active");
        for (low, high, l, r) in [(28000, 0, 0.35, 0.0), (0, 28000, 0.0, 0.35)] {
            ps::set_levels(f, l, r);
            ps::rumble(id, f.motors(low, high));
            sleep(Duration::from_millis(260));
            let levels = current_rumble();
            ps::rumble(id, f.motors(0, 0));
            sleep(Duration::from_millis(170));
            assert_eq!(current_rumble(), (0.0, 0.0));
            assert_eq!((levels.0 > 0.0, levels.1 > 0.0), (low > 0, high > 0));
            println!("pulse {levels:?}, motor stop observed");
        }
        ps::clear_triggers();
        sleep(Duration::from_millis(120));
        let flags = ps::OUTPUT_CHECK.load(Ordering::Acquire);
        println!("Completed USB reports (R2=1 L2=2 R2off=4 L2off=8) {flags}");
        assert_eq!(flags, 15);
    }

    #[test]
    fn title_slider_mutes_all_feedback_and_discards_pending_data() {
        use super::super::{Feedback, playstation};

        // Isolate title settings, the audio ring and the live trigger gate
        // from the other tests. This fixture opens no hardware devices.
        const CHILD: &str = "LARP_TEST_CONTROLLER_FEEDBACK";
        if std::env::var_os(CHILD).is_none() {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    std::thread::current().name().unwrap(),
                    "--nocapture",
                ])
                .env(CHILD, "1")
                .env("LARP_DS_TRIGGERS", "1")
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.success() && stdout.contains("1 passed;"),
                "{stdout}{}",
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }

        let apply = |strength: u32| {
            let mut block = [0u8; larp_game::settings::BLOCK_SIZE];
            block[0x230..0x234].copy_from_slice(&strength.to_le_bytes());
            // SAFETY: complete private settings block, no title initialized.
            unsafe { crate::settings::applying(block.as_mut_ptr()) };
        };
        apply(10);
        let original = Feedback::current();
        let mut sound = Ring::new(8);
        sound.push(&[0.25], &[0.25]);
        *lock_speaker() = Some(sound);
        let motors = original.motors(10, 20);
        assert_eq!(motors.speeds(), (10, 20));
        let mut ring = Ring::new(8);
        ring.push(&[1.0], &[1.0]);
        *lock() = Some(ring);
        playstation::set_live_trigger_intensity("strong");
        playstation::set_levels(original, 1.0, 1.0);
        let active = playstation::triggers();
        assert_ne!(active, playstation::Triggers::default());

        set_rumble(0.8, 0.9);
        apply(0);
        assert_eq!(current_rumble(), (0.0, 0.0));
        assert_eq!(motors.speeds(), (0, 0));
        assert_eq!(lock().as_ref().unwrap().len, 0);
        assert!(!Capture::Grips(original).allowed());
        assert!(!Capture::Grips(Feedback::current()).allowed());
        assert!(Capture::Speaker.allowed());
        assert_eq!(lock_speaker().as_ref().unwrap().len, 1);
        assert_eq!(playstation::triggers(), playstation::Triggers::default());
        playstation::set_levels(Feedback::current(), 1.0, 1.0);
        apply(1);
        // A late event from before the mute must also stay silent.
        playstation::set_levels(original, 1.0, 1.0);
        assert_eq!(playstation::triggers(), playstation::Triggers::default());
        assert_eq!(motors.speeds(), (0, 0));
        let resumed = Feedback::current();
        assert_eq!(resumed.motors(10, 20).speeds(), (10, 20));
        playstation::set_levels(resumed, 1.0, 1.0);
        assert_eq!(playstation::triggers(), active);
    }

    #[test]
    fn pad_group_keeps_centre_only_sounds_and_preserves_stereo_sides() {
        let centre = [0.5; FRAME];
        let left = [0.1; FRAME];
        let right = [-0.2; FRAME];
        let call = pad_stereo([None, None, None, None, Some(&centre)]);
        assert_eq!(call, [[0.3535; FRAME]; 2]);
        let stereo = pad_stereo([Some(&left), Some(&right), None, None, None]);
        assert_eq!(stereo, [left, right]);
        assert_eq!(pad_stereo([None; 5]), [[0.0; FRAME]; 2]);
    }

    #[test]
    fn ring_keeps_order_and_drops_oldest() {
        let mut r = Ring::new(4);
        r.push(&[1.0, 2.0, 3.0], &[-1.0, -2.0, -3.0]);
        r.push(&[4.0, 5.0], &[-4.0, -5.0]);
        assert_eq!(r.dropped, 1);
        assert_eq!(r.frames, 2);
        assert_eq!(r.peak, 5.0);
        let mut out = [[0.0; 2]; 8];
        assert_eq!(r.pop_into(&mut out), 4);
        assert_eq!(
            out[..4],
            [[2.0, -2.0], [3.0, -3.0], [4.0, -4.0], [5.0, -5.0]]
        );
        assert_eq!(r.pop_into(&mut out), 0);
        r.push(&[1.0, 2.0, 3.0], &[0.0; 3]);
        r.trim(1);
        assert_eq!(r.pop_into(&mut out), 1);
        assert_eq!(out[0], [3.0, 0.0]);
    }

    #[test]
    fn interleaves_on_channels_3_and_4() {
        let mut out = [9.0f32; 8];
        interleave(&[[0.1, -0.2], [0.5, 0.9]], &[], 2.0, 1.0, 4, &mut out);
        assert_eq!(out[0], 0.0);
        assert_eq!(out[1], 0.0);
        assert!((out[2] - 0.2).abs() < 1e-6);
        assert!((out[3] + 0.4).abs() < 1e-6);
        assert_eq!(out[4], 0.0);
        assert_eq!(out[5], 0.0);
        // Above the 0.75 soft knee, peaks compress smoothly inside (-1.0, 1.0)
        // while preserving monotonic ordering (0.5*2=1.0 < 0.9*2=1.8).
        assert!(out[6] > 0.75 && out[6] < 1.0);
        assert!(out[7] > out[6] && out[7] < 1.0);
        // Fewer than 4 channels: nothing is played.
        let mut out = [9.0f32; 4];
        interleave(
            &[[0.1, 0.2], [0.3, 0.4]],
            &[[0.1, 0.2]],
            1.0,
            1.0,
            2,
            &mut out,
        );
        assert_eq!(out, [0.0; 4]);
    }

    #[test]
    fn speaker_plays_its_own_group_on_channels_1_and_2() {
        // The speaker's frames, not the haptics', go to channels 1 and 2.
        let mut out = [9.0f32; 8];
        interleave(
            &[[0.1, -0.2], [0.5, 0.9]],
            &[[0.25, 0.25]],
            1.0,
            2.0,
            4,
            &mut out,
        );
        assert_eq!(out[..7], [0.5, 0.5, 0.1, -0.2, 0.0, 0.0, 0.5]);
        assert!(out[7] > 0.75 && out[7] < 1.0);
        // Speaker only: the actuators stay still.
        let mut out = [9.0f32; 8];
        interleave(&[], &[[0.3, 0.3], [-0.6, -0.6]], 8.0, 1.0, 4, &mut out);
        assert_eq!(out, [0.3, 0.3, 0.0, 0.0, -0.6, -0.6, 0.0, 0.0]);
        // A zero speaker gain keeps the speaker silent.
        let mut out = [9.0f32; 4];
        interleave(&[], &[[0.3, 0.3]], 1.0, 0.0, 4, &mut out);
        assert_eq!(out, [0.0; 4]);
    }

    #[test]
    fn route_table_entries_are_the_build_s() {
        // Route 6's entry is the fifth (the table starts at route 2), route
        // 7's the sixth; the register list holds 18 groups.
        assert_eq!(ROUTE_TABLE + (ROUTE_SPEAKER - ROUTE_FIRST) * 4, 0x674_f480);
        assert_eq!(ROUTE_TABLE + (ROUTE_HAPTICS - ROUTE_FIRST) * 4, 0x674_f484);
        assert_eq!(REGISTERED_MAX, 18);
        // The tail call's rel32 lands on register_group.
        let rel = i32::from_le_bytes(PAD_HAPTICS_TAIL_BYTES[1..].try_into().unwrap());
        assert_eq!(
            (PAD_HAPTICS_TAIL as i64 + 5 + i64::from(rel)) as usize,
            REGISTER_GROUP
        );
        // The rewrite's jump (after `mov edi, 2`) goes on to the lookup.
        let rel = i32::from_le_bytes(ROUTE_REWRITE_BYTES[6..].try_into().unwrap());
        assert_eq!(
            (ROUTE_REWRITE as i64 + 10 + i64::from(rel)) as usize,
            ROUTE_REWRITE_NEXT
        );
        // The route 6 branch is a `je` (rel32) to its own block, 0x144de6fbc.
        let rel = i32::from_le_bytes(ROUTE6_BRANCH_BYTES[2..].try_into().unwrap());
        assert_eq!(
            (ROUTE6_BRANCH as i64 + 6 + i64::from(rel)) as usize,
            0x4de_6fbc
        );
        assert_eq!(NOP6.len(), ROUTE6_BRANCH_BYTES.len());
    }

    #[test]
    fn police_radio_setting_parses() {
        assert!(parse_radio(""));
        assert!(parse_radio("1"));
        assert!(parse_radio(" on "));
        assert!(!parse_radio("0"));
        assert!(!parse_radio(" Off"));
        assert!(!parse_radio("false"));
    }

    #[test]
    fn radio_stub_is_laid_out_as_written() {
        let (at, flag, back) = (0x1_0000_0060usize, 0x1_0000_0048usize, 0x1_40b9_a3c6usize);
        let c = radio_stub(at, flag, back).unwrap();
        // The store it replaces, first.
        assert_eq!(c[..9], RADIO_GROUP_STORE_BYTES);
        // The test reads the flag.
        let disp = i32::from_le_bytes(c[11..15].try_into().unwrap()) as i64;
        assert_eq!(at as i64 + 19 + disp, flag as i64);
        // `je` skips exactly the route store, to the jump back.
        assert_eq!((c[19], 21 + c[20] as usize), (0x74, 30));
        assert_eq!(
            c[21..30],
            [0x41, 0xc6, 0x84, 0x24, 0x94, 0x03, 0x00, 0x00, 6]
        );
        assert_eq!(c[30..36], [0xff, 0x25, 0, 0, 0, 0]);
        assert_eq!(
            u64::from_le_bytes(c[36..44].try_into().unwrap()),
            back as u64
        );
        // The title goes on at `mov rax, [rsi+0x20]`, right after the store.
        assert_eq!(RADIO_GROUP_STORE_NEXT, 0xb9_a3c6);
        assert!(radio_stub(0x1_0000_0000, 0x4_0000_0000, back).is_none());
    }

    #[test]
    fn live_speaker_gain_is_linear_and_clamped() {
        let _one = ROUTE_STATE.lock().unwrap_or_else(|e| e.into_inner());
        let gain = || f32::from_bits(SPK_GAIN.load(Ordering::Relaxed));
        set_speaker_gain_db(-6.0);
        assert!((gain() - 0.501).abs() < 0.001);
        set_speaker_gain_db(f32::NAN);
        assert!((gain() - 0.501).abs() < 0.001, "ignored");
        set_speaker_gain_db(100.0);
        assert!((gain() - 15.85).abs() < 0.01, "clamped to +24 dB");
        set_speaker_gain_db(0.0);
        assert_eq!(gain(), 1.0);
    }

    #[test]
    fn pulling_the_pad_out_sends_its_sounds_back_and_plugging_it_in_brings_them() {
        let _one = ROUTE_STATE.lock().unwrap_or_else(|e| e.into_inner());
        let mut path = PadRoute::default();
        path.confirm(true);
        RADIO.store(true, Ordering::Relaxed);
        SPEAKER.store(true, Ordering::Relaxed);
        PAD_GROUP.store(0x1000, Ordering::Release);
        PAD_ID.store(23, Ordering::Relaxed);
        ACTIVE.store(true, Ordering::Release);
        // Playing on the pad (the player's guard sets this and refreshes).
        PLAYING.store(true, Ordering::Release);
        refresh_route_six();
        assert_eq!(
            (route_six(), speaker_route(0, 6, 0), radio_on()),
            (6, 23, true)
        );
        // Pulled out: the endpoint fails, the player's guard drops.
        let generation = RADIO_GEN.load(Ordering::Relaxed);
        PLAYING.store(false, Ordering::Release);
        refresh_route_six();
        assert_eq!(
            (route_six(), speaker_route(0, 6, 0), radio_on()),
            (2, 0, false)
        );
        assert_ne!(
            RADIO_GEN.load(Ordering::Relaxed),
            generation,
            "a playing radio stops"
        );
        // Plugged in again: the player finds the endpoint and plays.
        let generation = RADIO_GEN.load(Ordering::Relaxed);
        PLAYING.store(true, Ordering::Release);
        refresh_route_six();
        assert_eq!(
            (route_six(), speaker_route(0, 6, 0), radio_on()),
            (6, 23, true)
        );
        assert_ne!(
            RADIO_GEN.load(Ordering::Relaxed),
            generation,
            "the radio comes back"
        );
        PLAYING.store(false, Ordering::Release);
        PAD_GROUP.store(0, Ordering::Release);
        ACTIVE.store(false, Ordering::Release);
        refresh_route_six();
    }

    #[test]
    fn turning_the_speaker_off_sends_route_six_to_the_tv() {
        let _one = ROUTE_STATE.lock().unwrap_or_else(|e| e.into_inner());
        let mut path = PadRoute::default();
        path.confirm(true);
        RADIO.store(true, Ordering::Relaxed);
        PAD_GROUP.store(0x1000, Ordering::Release);
        PAD_ID.store(23, Ordering::Relaxed);
        ACTIVE.store(true, Ordering::Release);
        PLAYING.store(true, Ordering::Release);
        set_speaker("1");
        assert_eq!(
            (route_six(), speaker_route(0, 6, 0), radio_on()),
            (6, 23, true)
        );
        let generation = RADIO_GEN.load(Ordering::Relaxed);
        set_speaker("0");
        assert_eq!(
            (route_six(), speaker_route(0, 6, 0), radio_on()),
            (2, 0, false)
        );
        assert_ne!(
            RADIO_GEN.load(Ordering::Relaxed),
            generation,
            "the radio restarts, silent"
        );
        set_speaker("1");
        assert_eq!(route_six(), 6);
        PLAYING.store(false, Ordering::Release);
        PAD_GROUP.store(0, Ordering::Release);
        ACTIVE.store(false, Ordering::Release);
        refresh_route_six();
    }

    #[test]
    fn each_emitter_restarts_once_per_change() {
        let mut seen = Vec::new();
        assert!(
            !radio_needs_restart(&mut seen, 0x10, 0),
            "nothing changed yet"
        );
        assert!(radio_needs_restart(&mut seen, 0x10, 1));
        assert!(!radio_needs_restart(&mut seen, 0x10, 1));
        assert!(radio_needs_restart(&mut seen, 0x20, 1));
        assert!(radio_needs_restart(&mut seen, 0x10, 2));
        assert!(!radio_needs_restart(&mut seen, 0x10, 2));
        for e in 0..100 {
            radio_needs_restart(&mut seen, 0x1000 + e, 2);
        }
        assert_eq!(seen.len(), 64);
    }

    #[test]
    fn police_radio_only_while_the_speaker_plays() {
        let _one = ROUTE_STATE.lock().unwrap_or_else(|e| e.into_inner());
        let mut path = PadRoute::default();
        path.confirm(true);
        RADIO.store(true, Ordering::Relaxed);
        PAD_GROUP.store(0x1000, Ordering::Release);
        ACTIVE.store(true, Ordering::Release);
        SPEAKER.store(true, Ordering::Relaxed);
        PLAYING.store(false, Ordering::Release);
        assert!(!radio_on());
        PLAYING.store(true, Ordering::Release);
        assert!(radio_on());
        refresh_route_six();
        let generation = RADIO_GEN.load(Ordering::Relaxed);
        set_police_radio("0");
        assert!(!radio_on());
        assert_ne!(
            RADIO_GEN.load(Ordering::Relaxed),
            generation,
            "a change restarts the radio"
        );
        set_police_radio("1");
        assert!(radio_on());
        PLAYING.store(false, Ordering::Release);
        PAD_GROUP.store(0, Ordering::Release);
        ACTIVE.store(false, Ordering::Release);
    }

    #[test]
    fn endpoint_alone_does_not_take_sound_from_the_main_mix() {
        let _one = ROUTE_STATE.lock().unwrap_or_else(|e| e.into_inner());
        SPEAKER.store(true, Ordering::Relaxed);
        ACTIVE.store(true, Ordering::Relaxed);
        PLAYING.store(true, Ordering::Release);
        PAD_GROUP.store(0x1000, Ordering::Release);
        assert!(speaker_requested());
        assert_eq!(route_six(), 2, "no HID route yet");
        let mut first = PadRoute::default();
        first.confirm(true);
        first.confirm(true);
        assert_eq!(route_six(), 6);
        let mut second = PadRoute::default();
        second.confirm(true);
        assert_eq!(route_six(), 2, "ambiguous route");
        drop(second);
        assert_eq!(route_six(), 6);
        drop(first);
        assert_eq!(route_six(), 2, "USB unplug before the endpoint disappears");
        PAD_GROUP.store(0, Ordering::Release);
        PLAYING.store(false, Ordering::Release);
        ACTIVE.store(false, Ordering::Release);
    }

    #[test]
    fn route_six_stays_on_the_tv_unless_the_speaker_plays() {
        let _one = ROUTE_STATE.lock().unwrap_or_else(|e| e.into_inner());
        let mut path = PadRoute::default();
        path.confirm(true);
        PAD_GROUP.store(0, Ordering::Release);
        PLAYING.store(true, Ordering::Release);
        ACTIVE.store(true, Ordering::Release);
        assert_eq!(speaker_route(0, 6, 0), 0, "no Pad group yet");
        PAD_GROUP.store(0x1000, Ordering::Release);
        PAD_ID.store(23, Ordering::Relaxed);
        assert_eq!(speaker_route(0, 6, 0), 23);
        assert_eq!(route_six(), 6, "the voice path keeps route 6");
        PLAYING.store(false, Ordering::Release);
        assert_eq!(speaker_route(0, 6, 0), 0, "no endpoint playing");
        assert_eq!(route_six(), 2, "the Xbox build's own rewrite");
        PLAYING.store(true, Ordering::Release);
        SPEAKER.store(false, Ordering::Relaxed);
        assert_eq!(speaker_route(0, 6, 0), 0, "LARP_DS_SPEAKER=0");
        SPEAKER.store(true, Ordering::Relaxed);
        ACTIVE.store(false, Ordering::Release);
        assert_eq!(speaker_route(0, 6, 0), 0, "haptics off");
        PAD_GROUP.store(0, Ordering::Release);
        PLAYING.store(false, Ordering::Release);
    }

    #[test]
    fn soft_limiter_is_linear_inside_knee_and_monotonic_above() {
        assert_eq!(soft_limit(0.0), 0.0);
        assert_eq!(soft_limit(0.75), 0.75);
        assert_eq!(soft_limit(-0.75), -0.75);
        assert_eq!(soft_limit(f32::NAN), 0.0);
        assert_eq!(soft_limit(f32::INFINITY), 0.0);
        let a = soft_limit(0.9);
        let b = soft_limit(1.25);
        let c = soft_limit(1.75);
        let d = soft_limit(4.0);
        assert!(a > 0.75 && a < b && b < c && c < 1.0);
        assert!(d >= c && d <= 1.0);
        assert!((soft_limit(-1.25) + b).abs() < 1e-6);
    }

    #[test]
    fn rumble_synth_fuses_levels_ducks_for_pad_haptics_and_decays_to_idle() {
        let mut synth = RumbleSynth::new();
        assert!(!synth.is_active(0.0, 0.0, DEFAULT_RUMBLE_MIX));
        assert!(synth.is_active(0.6, 0.0, DEFAULT_RUMBLE_MIX));
        assert!(!synth.is_active(0.6, 0.0, 0.0));

        // Sustained low-only rumble should produce left-weighted energy.
        let mut energy_l = 0.0f32;
        let mut energy_r = 0.0f32;
        for _ in 0..2400 {
            let [l, r] = synth.process_frame([0.0, 0.0], 1.0, 0.8, 0.0, 0.65);
            assert!(l.abs() <= 1.0 && r.abs() <= 1.0);
            energy_l += l * l;
            energy_r += r * r;
        }
        assert!(energy_l > energy_r && energy_r > 1.0);

        // Strong PadHaptics engages sidechain ducking on the synthesized rumble.
        let mut quiet_pad = RumbleSynth::new();
        let mut loud_pad = RumbleSynth::new();
        for _ in 0..1000 {
            quiet_pad.process_frame([0.0, 0.0], 1.0, 1.0, 1.0, 0.65);
            loud_pad.process_frame([0.5, 0.5], 1.0, 1.0, 1.0, 0.65);
        }
        let mut q_peak = 0.0f32;
        let mut l_peak = 0.0f32;
        for _ in 0..480 {
            let [ql, qr] = quiet_pad.process_frame([0.0, 0.0], 1.0, 1.0, 1.0, 0.65);
            let [ll, lr] = loud_pad.process_frame([0.0, 0.0], 1.0, 1.0, 1.0, 0.65);
            q_peak = q_peak.max(ql.abs()).max(qr.abs());
            l_peak = l_peak.max(ll.abs()).max(lr.abs());
        }
        assert!(
            l_peak < q_peak * 0.75,
            "expected ducking: loud={l_peak}, quiet={q_peak}"
        );

        // Zeroing target levels decays cleanly back to idle.
        for _ in 0..12_000 {
            synth.process_frame([0.0, 0.0], 1.0, 0.0, 0.0, 0.65);
        }
        assert!(!synth.is_active(0.0, 0.0, 0.65));
    }

    #[test]
    fn resampler_preserves_rate_ratios_and_clamps_short_output() {
        let input: Vec<[f32; 2]> = (0..480)
            .map(|i| {
                let s = (TAU * 100.0 * i as f32 / RATE as f32).sin();
                [s, -s]
            })
            .collect();
        let mut down = Resampler::new(44_100);
        let mut out_44 = vec![[0.0; 2]; 512];
        let n44 = down.process(&input, &mut out_44);
        // 480 frames @ 48 kHz ~= 441 frames @ 44.1 kHz.
        assert!((439..=442).contains(&n44), "got {n44} frames for 44.1 kHz");

        let mut up = Resampler::new(96_000);
        let mut out_96 = vec![[0.0; 2]; 1024];
        let n96 = up.process(&input, &mut out_96);
        assert!((956..=960).contains(&n96), "got {n96} frames for 96 kHz");

        // Even if an output slice is shorter than expected, pos stays bounded >= -1.0.
        let mut short = Resampler::new(44_100);
        let mut tiny = vec![[0.0; 2]; 100];
        assert_eq!(short.process(&input, &mut tiny), 100);
        assert!(short.pos >= -1.0);
    }

    #[test]
    fn set_rumble_packs_clamps_and_handles_non_finite() {
        set_rumble(0.5, 1.0);
        let (low, high) = current_rumble();
        assert!((low - 0.5).abs() < 1e-3 && (high - 1.0).abs() < 1e-4);

        set_rumble(f32::NAN, -0.5);
        assert_eq!(current_rumble(), (0.0, 0.0));
    }

    #[cfg(windows)]
    #[test]
    fn endpoint_names() {
        assert!(player::is_dualsense(
            "Speakers (DualSense Wireless Controller)"
        ));
        assert!(player::is_dualsense(
            "Speakers (DualSense Edge Wireless Controller)"
        ));
        assert!(player::is_dualsense("Speakers (Wireless Controller)"));
        assert!(!player::is_dualsense("Speakers (Realtek(R) Audio)"));
    }

    #[cfg(windows)]
    #[test]
    fn endpoint_selection_skips_failing_and_stereo_endpoints_to_reach_usb_4ch() {
        let candidates = vec![
            (0u32, "Speakers (Realtek(R) Audio)".to_owned()),
            (1u32, "Speakers (Wireless Controller)".to_owned()),
            (2u32, "Headset (Wireless Controller)".to_owned()),
            (3u32, "Speakers (DualSense Wireless Controller)".to_owned()),
        ];
        let picked = player::select_endpoint(candidates, |&id, _| match id {
            1 => Err("AUDCLNT_E_DEVICE_INVALIDATED"),
            2 => Ok(2),
            3 => Ok(4),
            other => panic!("non-DualSense endpoint {other} should not be probed"),
        });
        assert_eq!(
            picked,
            Some((3u32, "Speakers (DualSense Wireless Controller)".to_owned()))
        );

        // When every matching candidate fails or is non-4-channel, returns None cleanly.
        let none = player::select_endpoint(
            vec![
                (10u32, "Speakers (Wireless Controller)".to_owned()),
                (11u32, "Headset (DualSense Wireless Controller)".to_owned()),
            ],
            |&id, _| if id == 10 { Err("unavailable") } else { Ok(2) },
        );
        assert_eq!(none, None);
    }

    #[cfg(windows)]
    #[test]
    fn wake_player_interrupts_reconnect_wait_promptly() {
        use std::time::{Duration, Instant};

        let seq = wake_seq();
        let waker = std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(20));
            wake_player();
        });
        let started = Instant::now();
        wait_for_retry(seq, Duration::from_secs(3));
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "retry wait should wake promptly on USB reconnect or shutdown"
        );
        waker.join().unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn mixer_hook_respects_haptics_and_dualsense_modes() {
        use super::super::playstation::Mode;

        for mode in [Mode::Off, Mode::Auto, Mode::Both, Mode::Native] {
            let blocker = |raw| hook_disabled_by(parse_haptics_setting(raw), || mode);
            assert_eq!(blocker(Some("0")), Some(HookDisabledBy::Haptics));
            assert_eq!(blocker(Some("1")), None);
            for raw in [None, Some("auto")] {
                assert_eq!(
                    blocker(raw),
                    (mode == Mode::Off).then_some(HookDisabledBy::DualSense)
                );
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn explicit_haptics_skips_dualsense_mode_lookup() {
        let mode = || -> super::super::playstation::Mode {
            panic!("only Auto should consult LARP_DUALSENSE")
        };
        assert_eq!(
            hook_disabled_by(HapticsSetting::Off, mode),
            Some(HookDisabledBy::Haptics)
        );
        assert_eq!(hook_disabled_by(HapticsSetting::ForceOn, mode), None);
    }

    #[test]
    fn haptics_env_parser_trims_whitespace() {
        assert_eq!(parse_haptics_setting(None), HapticsSetting::Auto);
        assert_eq!(parse_haptics_setting(Some("")), HapticsSetting::Auto);
        assert_eq!(parse_haptics_setting(Some("   ")), HapticsSetting::Auto);
        assert_eq!(parse_haptics_setting(Some("0")), HapticsSetting::Off);
        // Windows cmd `set LARP_DS_HAPTICS=0 && ...` leaves a trailing space.
        assert_eq!(parse_haptics_setting(Some("0 ")), HapticsSetting::Off);
        assert_eq!(parse_haptics_setting(Some(" off ")), HapticsSetting::Off);
        assert_eq!(parse_haptics_setting(Some("FALSE")), HapticsSetting::Off);
        assert_eq!(parse_haptics_setting(Some("1")), HapticsSetting::ForceOn);
        assert_eq!(parse_haptics_setting(Some("1 ")), HapticsSetting::ForceOn);
        assert_eq!(
            parse_haptics_setting(Some(" true ")),
            HapticsSetting::ForceOn
        );

        assert_eq!(parse_rumble_mix(None), DEFAULT_RUMBLE_MIX);
        assert_eq!(parse_rumble_mix(Some("0")), 0.0);
        assert_eq!(parse_rumble_mix(Some("off ")), 0.0);
        assert_eq!(parse_rumble_mix(Some("1.0")), 1.0);
        assert_eq!(parse_rumble_mix(Some("5.0")), 1.5);
        assert_eq!(parse_rumble_mix(Some("nan")), DEFAULT_RUMBLE_MIX);
    }

    #[test]
    fn live_gain_updates_linear_scale_and_clamps() {
        set_gain_db(0.0);
        assert!((f32::from_bits(GAIN.load(Ordering::Relaxed)) - 1.0).abs() < 1e-5);
        set_gain_db(6.0);
        assert!((f32::from_bits(GAIN.load(Ordering::Relaxed)) - 1.995_262).abs() < 1e-4);
        set_gain_db(100.0);
        let max_scale = 10f32.powf(24.0 / 20.0);
        assert!((f32::from_bits(GAIN.load(Ordering::Relaxed)) - max_scale).abs() < 1e-4);
        set_gain_db(-100.0);
        let min_scale = 10f32.powf(-24.0 / 20.0);
        assert!((f32::from_bits(GAIN.load(Ordering::Relaxed)) - min_scale).abs() < 1e-5);
        set_gain_db(f32::NAN);
        set_gain_db(f32::INFINITY);
        assert!((f32::from_bits(GAIN.load(Ordering::Relaxed)) - min_scale).abs() < 1e-5);
    }

    #[test]
    fn the_start_gain_is_clamped_like_the_live_one() {
        let db = |db: f32| 10f32.powf(db / 20.0);
        let close = |a: f32, b: f32| (a - b).abs() < 1e-4;
        assert!(close(gain_from_text(Some("40")), db(24.0)));
        assert!(close(gain_from_text(Some("-100")), db(-24.0)));
        assert!(close(gain_from_text(Some(" 8 ")), db(8.0)));
        assert!(close(gain_from_text(Some("0")), 1.0));
        for junk in [None, Some(""), Some("x"), Some("NaN"), Some("inf")] {
            assert!(close(gain_from_text(junk), db(DEFAULT_GAIN_DB)), "{junk:?}");
        }
    }

    #[test]
    fn one_bluetooth_pad_takes_the_stream_until_it_lets_go() {
        let owner = AtomicU64::new(0);
        assert!(take_turn(&owner, 7), "the first pad takes it");
        assert!(take_turn(&owner, 7), "and keeps it");
        assert!(!take_turn(&owner, 9), "a second pad does not share it");
        let _ = owner.compare_exchange(7, 0, Ordering::AcqRel, Ordering::Acquire);
        assert!(
            take_turn(&owner, 9),
            "the second takes it once the first lets go"
        );
    }
}

//! DualSense speaker over Bluetooth (`LARP_PADSPEAKER`, on by default; `0`
//! turns it off): the sounds the PS5 build plays on the pad's speaker (police
//! scanner, phone), played there again.
//!
//! The Xbox build makes no pad-speaker mix group, so the sounds are taken
//! from the groups that carry them on this build (`LARP_PADSPEAKER_GROUPS`,
//! group indices, default `117..=124`: the mono voice groups the scanner,
//! GPS and phone-call voices play through), in front of each group's output
//! step, like `PadHaptics`. They also stay on the main mix unless
//! `LARP_PADSPEAKER_MOVE=1`. Those groups run hot (peaks above 0 dBFS before
//! the mix's gain), hence the default gain of -12 dB and a soft clip.
//!
//! Solo (for finding which group carries a sound, only with `LARP_MIXLOG=1`):
//! the live meter (`scripts/channel-meter.pyw`) sends `SOLO` + a group index (i16, -1 off) to
//! UDP 127.0.0.1:47801. While a group is soloed, the main output groups are
//! silenced and only that group plays, on the pad's speaker. `1000 + c`
//! solos channel `c` of group 0 (Bed Channels) alone.
//!
//! The ringtone: the phone's ring plays straight into group 0 (Bed
//! Channels), front left and right, next to the submixes that feed it. Bed
//! minus SFX Mix (2) and Speech (3) on those two channels leaves the sounds
//! put there directly, which is the ring (`LARP_PADSPEAKER_RING=0` drops it;
//! the meter's solo code 2000 plays it alone).
//!
//! The police scanner shares the voice groups with GPS and calls; while
//! ScannerFE (79) carries sound, the voice groups are softened on the pad:
//! `LARP_PADSPEAKER_SCANNER_DB` (default -6) quieter and a wide cut of
//! `LARP_PADSPEAKER_SCANNER_EQ_DB` (default -8) at 1.7 kHz, where the radio
//! voice is harsh on the small speaker.
//!
//! The report's haptic block carries `PadHaptics` (the ringtone and the
//! phone's sounds are there, as on the PS5, where the actuators play them),
//! averaged down to 3 kHz, `LARP_PADSPEAKER_HAPTICS=0` to leave it silent.
//!
//! The pad takes speaker audio over Bluetooth in output report 0x39, as
//! KytyPS5 sends it (KytyPS5/KytyPS5#969, `dualSenseBluetooth.cpp`, after
//! awalol/DS5Dongle): every 64/3000 s, two stereo 480-frame Opus packets of
//! 200 bytes (CBR 160 kb/s) after the haptic block, the input
//! resampled 48 -> 45 kHz first. The pad plays the right channel; the
//! output report (`playstation::SPEAKER_ROUTE`) routes it to the speaker.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU8, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const MAX_GROUPS: usize = 256;
const MAX_SLOTS: usize = 16;
/// Input samples (48 kHz) per report: 64/3000 s.
const IN_PER_REPORT: usize = 1024;
/// Speaker frames per report after resampling to 45 kHz.
const OUT_PER_REPORT: usize = 960;
const OPUS_FRAMES: usize = 480;
const OPUS_BYTES: usize = 200;
const REPORT_BYTES: usize = 547;
const PERIOD: Duration = Duration::from_nanos(64_000_000_000 / 3000);
/// Most input kept waiting per group (~85 ms).
const BACKLOG: usize = 4096;
/// Silence this long and the speaker stops (and is routed off).
const IDLE: Duration = Duration::from_secs(3);
const DEFAULT_GROUPS: &str = "117,118,119,120,121,122,123,124";
const DEFAULT_GAIN_DB: f32 = -12.0;
/// Haptic frames per report (3 kHz): 2 blocks of 32 stereo frames.
const HAPTIC_FRAMES: usize = 64;

static ENABLED: AtomicBool = AtomicBool::new(false);
static MOVE: AtomicBool = AtomicBool::new(false);
/// Group index -> ring slot + 1 (0: not taken).
static SLOT_OF: [AtomicU8; MAX_GROUPS] = [const { AtomicU8::new(0) }; MAX_GROUPS];
static RINGS: Mutex<Vec<VecDeque<f32>>> = Mutex::new(Vec::new());
/// The soloed group's index, -1 for none.
static SOLO: AtomicI32 = AtomicI32::new(-1);
/// The ring the soloed group plays from (after the configured ones).
static SOLO_RING: AtomicUsize = AtomicUsize::new(0);
const SOLO_PORT: u16 = 47801;
/// Solo code for the ringtone (Bed minus its submixes).
const SOLO_RING_CODE: i32 = 2000;
/// Groups subtracted from Bed Channels' front pair.
const BED_SUBMIXES: [usize; 2] = [2, 3];
const SCANNER_GROUP: usize = 79;
/// How long after ScannerFE's last sound the voices stay softened.
const SCANNER_HOLD: Duration = Duration::from_millis(400);
static SCANNER_SEEN: Mutex<Option<Instant>> = Mutex::new(None);
/// Scanner softening: linear gain and the 1.7 kHz cut, as f32 bits.
static SCANNER_GAIN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static SCANNER_EQ: Mutex<Option<Biquad>> = Mutex::new(None);
/// Each voice slot's filter memory.
static SLOT_EQ_STATE: Mutex<[[f32; 4]; MAX_SLOTS]> = Mutex::new([[0.0; 4]; MAX_SLOTS]);

/// RBJ peaking filter, direct form I.
#[derive(Clone, Copy, Debug)]
struct Biquad {
    b: [f32; 3],
    a: [f32; 2],
}

impl Biquad {
    fn peaking(rate: f32, freq: f32, q: f32, gain_db: f32) -> Self {
        let a = 10f32.powf(gain_db / 40.0);
        let w = std::f32::consts::TAU * freq / rate;
        let alpha = w.sin() / (2.0 * q);
        let cos = w.cos();
        let a0 = 1.0 + alpha / a;
        Self {
            b: [
                (1.0 + alpha * a) / a0,
                -2.0 * cos / a0,
                (1.0 - alpha * a) / a0,
            ],
            a: [-2.0 * cos / a0, (1.0 - alpha / a) / a0],
        }
    }

    /// Filters `x` in place; `z` is [x1, x2, y1, y2].
    fn run(&self, x: &mut [f32], z: &mut [f32; 4]) {
        for s in x.iter_mut() {
            let y = self.b[0] * *s + self.b[1] * z[0] + self.b[2] * z[1]
                - self.a[0] * z[2]
                - self.a[1] * z[3];
            z[1] = z[0];
            z[0] = *s;
            z[3] = z[2];
            z[2] = if y.is_finite() { y } else { 0.0 };
            *s = z[2];
        }
    }
}

fn env_db(name: &str, default: f32) -> f32 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.trim().parse::<f32>().ok())
        .filter(|v| v.is_finite())
        .unwrap_or(default)
        .clamp(-40.0, 12.0)
}

fn scanner_active() -> bool {
    SCANNER_SEEN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .is_some_and(|t| t.elapsed() < SCANNER_HOLD)
}

static RING_ON: AtomicBool = AtomicBool::new(false);
/// The ring's ring buffer index.
static RING_SLOT: AtomicUsize = AtomicUsize::new(0);
/// The ring's peak since the meter last read it, f32 bits.
pub(super) static RING_PEAK: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// The submixes' latest front-left/right frames.
static SUBMIX_FRONT: Mutex<[[[f32; super::FRAME]; 2]; 2]> =
    Mutex::new([[[0.0; super::FRAME]; 2]; 2]);
static HAPTICS_ON: AtomicBool = AtomicBool::new(false);
/// `PadHaptics`, stereo at 48 kHz.
static HAPTICS: Mutex<VecDeque<[f32; 2]>> = Mutex::new(VecDeque::new());

fn haptics() -> std::sync::MutexGuard<'static, VecDeque<[f32; 2]>> {
    HAPTICS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn rings() -> std::sync::MutexGuard<'static, Vec<VecDeque<f32>>> {
    RINGS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn flag(name: &str) -> Option<bool> {
    let v = std::env::var(name).ok()?;
    let v = v.trim();
    Some(!(v == "0" || v.eq_ignore_ascii_case("off") || v.eq_ignore_ascii_case("false")))
}

/// Reads the settings and starts the sender; once, after the mixer hook.
pub(super) fn init() {
    if flag("LARP_PADSPEAKER") == Some(false) {
        tracing::info!("padspeaker: off (LARP_PADSPEAKER=0)");
        return;
    }
    let list = std::env::var("LARP_PADSPEAKER_GROUPS").unwrap_or_else(|_| DEFAULT_GROUPS.into());
    let mut slots = 0usize;
    for g in list
        .split(',')
        .filter_map(|s| s.trim().parse::<usize>().ok())
    {
        if g < MAX_GROUPS && slots < MAX_SLOTS && SLOT_OF[g].load(Ordering::Relaxed) == 0 {
            slots += 1;
            SLOT_OF[g].store(slots as u8, Ordering::Relaxed);
        }
    }
    SOLO_RING.store(slots, Ordering::Relaxed);
    RING_SLOT.store(slots + 1, Ordering::Relaxed);
    RING_ON.store(
        flag("LARP_PADSPEAKER_RING") != Some(false),
        Ordering::Relaxed,
    );
    let scanner_db = env_db("LARP_PADSPEAKER_SCANNER_DB", -6.0);
    let scanner_eq_db = env_db("LARP_PADSPEAKER_SCANNER_EQ_DB", -8.0);
    SCANNER_GAIN.store(10f32.powf(scanner_db / 20.0).to_bits(), Ordering::Relaxed);
    *SCANNER_EQ
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) =
        Some(Biquad::peaking(48_000.0, 1_700.0, 0.6, scanner_eq_db));
    tracing::info!(
        scanner_db,
        scanner_eq_db,
        "padspeaker: scanner softening (1.7 kHz cut)"
    );
    *rings() = vec![VecDeque::with_capacity(BACKLOG + 256); slots + 2];
    MOVE.store(
        flag("LARP_PADSPEAKER_MOVE") == Some(true),
        Ordering::Relaxed,
    );
    let gain_db = std::env::var("LARP_PADSPEAKER_GAIN_DB")
        .ok()
        .and_then(|v| v.trim().parse::<f32>().ok())
        .filter(|v| v.is_finite())
        .unwrap_or(DEFAULT_GAIN_DB)
        .clamp(-36.0, 24.0);
    HAPTICS_ON.store(
        flag("LARP_PADSPEAKER_HAPTICS") != Some(false),
        Ordering::Relaxed,
    );
    let gain = 10f32.powf(gain_db / 20.0);
    ENABLED.store(true, Ordering::Release);
    #[cfg(windows)]
    if let Err(e) = std::thread::Builder::new()
        .name("larp-padspeaker".into())
        .spawn(move || sender::run(gain))
    {
        ENABLED.store(false, Ordering::Release);
        tracing::warn!(error = %e, "padspeaker: the sender thread did not start");
        return;
    }
    // Solo is a diagnostic for the live meter: only with `LARP_MIXLOG=1`.
    if std::env::var("LARP_MIXLOG").is_ok_and(|v| v.trim() == "1")
        && let Err(e) = std::thread::Builder::new()
            .name("larp-padspeaker-solo".into())
            .spawn(listen_solo)
    {
        tracing::warn!(error = %e, "padspeaker: the solo listener did not start");
    }
    tracing::info!(
        groups = %list,
        haptics = HAPTICS_ON.load(Ordering::Relaxed),
        moved = MOVE.load(Ordering::Relaxed),
        gain_db,
        "padspeaker: these mix groups go to the DualSense speaker over Bluetooth (LARP_PADSPEAKER, LARP_PADSPEAKER_GROUPS, LARP_PADSPEAKER_MOVE, LARP_PADSPEAKER_GAIN_DB)"
    );
}

/// Takes solo requests from the meter.
fn listen_solo() {
    let socket = match std::net::UdpSocket::bind(("127.0.0.1", SOLO_PORT)) {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!(error = %e, "padspeaker: solo port not bound");
            return;
        }
    };
    let mut buf = [0u8; 16];
    loop {
        let Ok((n, _)) = socket.recv_from(&mut buf) else {
            continue;
        };
        if n < 6 || &buf[..4] != b"SOLO" {
            continue;
        }
        let g = i32::from(i16::from_le_bytes([buf[4], buf[5]]));
        let g = if (0..MAX_GROUPS as i32).contains(&g)
            || (1000..1016).contains(&g)
            || g == SOLO_RING_CODE
        {
            g
        } else {
            -1
        };
        if SOLO.swap(g, Ordering::Relaxed) != g {
            if let Some(r) = rings().get_mut(SOLO_RING.load(Ordering::Relaxed)) {
                r.clear();
            }
            tracing::info!(group = g, "padspeaker: solo (-1: off)");
        }
    }
}

/// The group's frame mixed to mono (its first two channels).
///
/// # Safety
/// `group` is a live group during its output step.
unsafe fn mono_of(group: usize) -> Option<[f32; super::FRAME]> {
    // SAFETY: fields of the title's group; its buffers hold FRAME floats each.
    unsafe {
        let channels =
            std::ptr::read_volatile((group + super::GROUP_CHANNELS) as *const u32) as usize;
        if channels == 0 {
            return None;
        }
        let buffers = (group + super::GROUP_BUFFERS) as *const *const f32;
        let used = channels.min(2);
        let mut mono = [0f32; super::FRAME];
        for c in 0..used {
            let b = *buffers.add(c);
            if b.is_null() {
                return None;
            }
            for (m, &s) in mono
                .iter_mut()
                .zip(std::slice::from_raw_parts(b, super::FRAME))
            {
                *m += s / used as f32;
            }
        }
        Some(mono)
    }
}

/// Channel `c` of the group's frame.
///
/// # Safety
/// `group` is a live group during its output step.
unsafe fn channel_of(group: usize, c: usize) -> Option<[f32; super::FRAME]> {
    // SAFETY: as `mono_of`.
    unsafe {
        let channels =
            std::ptr::read_volatile((group + super::GROUP_CHANNELS) as *const u32) as usize;
        if c >= channels.min(16) {
            return None;
        }
        let b = *((group + super::GROUP_BUFFERS) as *const *const f32).add(c);
        if b.is_null() {
            return None;
        }
        let mut out = [0f32; super::FRAME];
        out.copy_from_slice(std::slice::from_raw_parts(b, super::FRAME));
        Some(out)
    }
}

/// Bed Channels' front pair minus its submixes', mixed to mono.
///
/// # Safety
/// `group` is group 0 during its output step.
unsafe fn ring_of(group: usize) -> Option<[f32; super::FRAME]> {
    // SAFETY: as `channel_of`.
    let (left, right) = unsafe { (channel_of(group, 0)?, channel_of(group, 1)?) };
    let front = SUBMIX_FRONT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut out = [0f32; super::FRAME];
    for (i, o) in out.iter_mut().enumerate() {
        let l = left[i] - front.iter().map(|f| f[0][i]).sum::<f32>();
        let r = right[i] - front.iter().map(|f| f[1][i]).sum::<f32>();
        *o = 0.5 * (l + r);
    }
    Some(out)
}

fn push(ring_index: usize, mono: &[f32]) {
    let mut rings = rings();
    if let Some(ring) = rings.get_mut(ring_index) {
        ring.extend(mono.iter().copied());
        if ring.len() > BACKLOG {
            let extra = ring.len() - BACKLOG;
            ring.drain(..extra);
        }
    }
}

/// Zeroes the group's buffers.
///
/// # Safety
/// `group` is a live group during its output step.
unsafe fn silence(group: usize) {
    // SAFETY: as `mono_of`.
    unsafe {
        let channels =
            std::ptr::read_volatile((group + super::GROUP_CHANNELS) as *const u32) as usize;
        let buffers = (group + super::GROUP_BUFFERS) as *const *mut f32;
        for c in 0..channels.min(16) {
            let b = *buffers.add(c);
            if !b.is_null() {
                std::slice::from_raw_parts_mut(b, super::FRAME).fill(0.0);
            }
        }
    }
}

/// In front of `group`'s output step, on the title's mixer thread.
///
/// # Safety
/// `base` is the mapped title image and `group` a live group.
pub(super) unsafe fn observe(base: usize, group: usize) {
    if !ENABLED.load(Ordering::Relaxed) {
        return;
    }
    // SAFETY: as `pad_haptics_group` and `take` read them.
    unsafe {
        let manager = std::ptr::read_volatile((base + super::MANAGER) as *const usize);
        if manager == 0 {
            return;
        }
        let count = std::ptr::read_volatile((manager + super::GROUP_COUNT) as *const u32) as usize;
        let groups = std::ptr::read_volatile((manager + super::GROUPS) as *const usize);
        if groups == 0 || group < groups || (group - groups) % super::GROUP_SIZE != 0 {
            return;
        }
        let index = (group - groups) / super::GROUP_SIZE;
        if index >= count.min(MAX_GROUPS) {
            return;
        }
        // Submixes' front pair, then the ring out of Bed Channels.
        if let Some(k) = BED_SUBMIXES.iter().position(|&g| g == index) {
            let mut front = SUBMIX_FRONT
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            for c in 0..2 {
                front[k][c] = channel_of(group, c).unwrap_or([0.0; super::FRAME]);
            }
        }
        let ring = if index == 0 { ring_of(group) } else { None };
        if let Some(ring) = &ring {
            let peak = ring.iter().fold(0f32, |m, s| m.max(s.abs()));
            if peak > f32::from_bits(RING_PEAK.load(Ordering::Relaxed)) {
                RING_PEAK.store(peak.to_bits(), Ordering::Relaxed);
            }
        }
        let solo = SOLO.load(Ordering::Relaxed);
        if solo >= 0 {
            if solo == SOLO_RING_CODE {
                if let Some(ring) = &ring {
                    push(SOLO_RING.load(Ordering::Relaxed), ring);
                }
            } else if solo >= 1000 {
                if index == 0 {
                    if let Some(one) = channel_of(group, (solo - 1000) as usize) {
                        push(SOLO_RING.load(Ordering::Relaxed), &one);
                    }
                }
            } else if index == solo as usize {
                if let Some(mono) = mono_of(group) {
                    push(SOLO_RING.load(Ordering::Relaxed), &mono);
                }
            }
            if std::ptr::read_volatile((group + super::GROUP_OUTPUT) as *const usize) != 0 {
                silence(group);
            }
            return;
        }
        if let Some(ring) = &ring {
            if RING_ON.load(Ordering::Relaxed) {
                push(RING_SLOT.load(Ordering::Relaxed), ring);
            }
        }
        if HAPTICS_ON.load(Ordering::Relaxed) && super::pad_haptics_group(base) == Some(group) {
            take_haptics(group);
            return;
        }
        if index == SCANNER_GROUP {
            if mono_of(group).is_some_and(|m| m.iter().any(|s| s.abs() > 1.0e-4)) {
                *SCANNER_SEEN
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Instant::now());
            }
        }
        let slot = SLOT_OF[index].load(Ordering::Relaxed) as usize;
        if slot == 0 {
            return;
        }
        let Some(mut mono) = mono_of(group) else {
            return;
        };
        {
            let mut states = SLOT_EQ_STATE
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let state = &mut states[(slot - 1).min(MAX_SLOTS - 1)];
            if scanner_active() {
                if let Some(eq) = *SCANNER_EQ
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                {
                    eq.run(&mut mono, state);
                }
                let g = f32::from_bits(SCANNER_GAIN.load(Ordering::Relaxed));
                for s in mono.iter_mut() {
                    *s *= g;
                }
            } else {
                *state = [0.0; 4];
            }
        }
        push(slot - 1, &mono);
        if MOVE.load(Ordering::Relaxed) {
            silence(group);
        }
    }
}

/// `PadHaptics`'s frame into [`HAPTICS`].
///
/// # Safety
/// `group` is the live `PadHaptics` group during its output step.
unsafe fn take_haptics(group: usize) {
    // SAFETY: fields of the title's group; its buffers hold FRAME floats each.
    unsafe {
        let channels =
            std::ptr::read_volatile((group + super::GROUP_CHANNELS) as *const u32) as usize;
        if channels == 0 {
            return;
        }
        let buffers = (group + super::GROUP_BUFFERS) as *const *const f32;
        let left = *buffers;
        let right = if channels >= 2 { *buffers.add(1) } else { left };
        if left.is_null() || right.is_null() {
            return;
        }
        let left = std::slice::from_raw_parts(left, super::FRAME);
        let right = std::slice::from_raw_parts(right, super::FRAME);
        let mut ring = haptics();
        ring.extend(left.iter().zip(right).map(|(&l, &r)| [l, r]));
        if ring.len() > BACKLOG {
            let extra = ring.len() - BACKLOG;
            ring.drain(..extra);
        }
    }
}

/// 1024 stereo frames at 48 kHz to 64 at 3 kHz (averages of 16), as the
/// report's signed bytes, left and right interleaved.
fn downsample_haptics(input: &[[f32; 2]], gain: f32, out: &mut [i8; HAPTIC_FRAMES * 2]) {
    out.fill(0);
    for (k, chunk) in input
        .chunks(IN_PER_REPORT / HAPTIC_FRAMES)
        .take(HAPTIC_FRAMES)
        .enumerate()
    {
        let n = chunk.len() as f32;
        for c in 0..2 {
            let v = chunk.iter().map(|f| f[c]).sum::<f32>() / n * gain;
            let v = if v.is_finite() {
                v.clamp(-1.0, 1.0)
            } else {
                0.0
            };
            out[2 * k + c] = (v * 127.0).round() as i8;
        }
    }
}

/// CRC-32 (IEEE) seeded with the HID output header 0xA2, as Sony's
/// Bluetooth output reports carry it.
fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in std::iter::once(&0xA2u8).chain(data) {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
        }
    }
    !crc
}

/// Linear resampling of 1024 input samples to 960.
fn resample(input: &[f32; IN_PER_REPORT], out: &mut [f32; OUT_PER_REPORT]) {
    for (i, o) in out.iter_mut().enumerate() {
        let pos = i as f32 * (IN_PER_REPORT as f32 / OUT_PER_REPORT as f32);
        let k = pos as usize;
        let t = pos - k as f32;
        let a = input[k.min(IN_PER_REPORT - 1)];
        let b = input[(k + 1).min(IN_PER_REPORT - 1)];
        *o = a + (b - a) * t;
    }
}

/// Report 0x39: the haptic block and the speaker's two packets.
fn build_report(
    report: &mut [u8; REPORT_BYTES],
    sequence: u8,
    counter: u8,
    haptic: &[i8; HAPTIC_FRAMES * 2],
    opus: &[[u8; OPUS_BYTES]; 2],
) {
    report.fill(0);
    report[0] = 0x39;
    report[1] = sequence << 4;
    report[2] = 0x91;
    report[3] = 6;
    report[4] = 0x7e;
    report[5..9].fill(48);
    report[9] = counter;
    report[10] = 0xd2;
    report[11] = 64;
    for (dst, &v) in report[12..140].iter_mut().zip(haptic) {
        *dst = v as u8;
    }
    report[140] = 0xd3;
    report[141] = OPUS_BYTES as u8;
    report[142..142 + OPUS_BYTES].copy_from_slice(&opus[0]);
    report[142 + OPUS_BYTES..142 + 2 * OPUS_BYTES].copy_from_slice(&opus[1]);
    let crc = crc32(&report[..REPORT_BYTES - 4]);
    report[REPORT_BYTES - 4..].copy_from_slice(&crc.to_le_bytes());
}

#[cfg(windows)]
mod sender {
    use super::*;
    use opus_pure::{Application, OpusEncoder, RateControl};
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_IO_PENDING, GENERIC_READ, GENERIC_WRITE, GetLastError, HANDLE,
        INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
        WriteFile,
    };
    use windows_sys::Win32::System::IO::{
        CancelIoEx, GetOverlappedResult, GetOverlappedResultEx, OVERLAPPED,
    };
    use windows_sys::Win32::System::Threading::CreateEventW;

    struct Device {
        handle: HANDLE,
        event: HANDLE,
    }

    impl Device {
        fn open(path: &[u16]) -> Option<Self> {
            let mut name = path.to_vec();
            if name.last() != Some(&0) {
                name.push(0);
            }
            // SAFETY: a terminated path; no security attributes or template.
            let handle = unsafe {
                CreateFileW(
                    name.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    std::ptr::null(),
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED,
                    std::ptr::null_mut(),
                )
            };
            if handle == INVALID_HANDLE_VALUE {
                return None;
            }
            // SAFETY: an unnamed manual-reset event.
            let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
            if event.is_null() {
                // SAFETY: just opened.
                unsafe { CloseHandle(handle) };
                return None;
            }
            Some(Self { handle, event })
        }

        /// One report, waiting at most 100 ms for it.
        fn write(&self, report: &[u8]) -> bool {
            // SAFETY: plain data; only the event is set.
            let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
            overlapped.hEvent = self.event;
            let mut put = 0;
            // SAFETY: the report and `overlapped` outlive the write; every way out waits for it.
            let started = unsafe {
                WriteFile(
                    self.handle,
                    report.as_ptr(),
                    report.len() as u32,
                    std::ptr::null_mut(),
                    &mut overlapped,
                )
            };
            // SAFETY: plain query.
            if started == 0 && unsafe { GetLastError() } != ERROR_IO_PENDING {
                return false;
            }
            // SAFETY: the write started above.
            if unsafe { GetOverlappedResultEx(self.handle, &overlapped, &mut put, 100, 0) } != 0 {
                return true;
            }
            // SAFETY: cancel and wait for it to end.
            unsafe {
                CancelIoEx(self.handle, &overlapped);
                GetOverlappedResult(self.handle, &overlapped, &mut put, 1);
            }
            false
        }
    }

    impl Drop for Device {
        fn drop(&mut self) {
            // SAFETY: ours.
            unsafe {
                CloseHandle(self.event);
                CloseHandle(self.handle);
            }
        }
    }

    fn encoder() -> Option<OpusEncoder> {
        let mut e = OpusEncoder::new(48_000, 2, Application::Audio).ok()?;
        e.bitrate_bps = (OPUS_BYTES * 8 * 100) as i32;
        e.rate_control = RateControl::Cbr;
        e.complexity = 0;
        Some(e)
    }

    fn route(on: bool) {
        super::super::super::playstation::SPEAKER_ROUTE.store(on, Ordering::Relaxed);
    }

    pub(super) fn run(gain: f32) {
        let mut device: Option<(Vec<u16>, Device)> = None;
        let mut enc: Option<OpusEncoder> = None;
        let mut input = [0f32; IN_PER_REPORT];
        let mut out = [0f32; OUT_PER_REPORT];
        let mut stereo = vec![0f32; OUT_PER_REPORT * 2];
        let mut opus = [[0u8; OPUS_BYTES]; 2];
        let mut packet = vec![0u8; opus_pure::MAX_PACKET_BYTES];
        let mut report = [0u8; REPORT_BYTES];
        let mut hap_in: Vec<[f32; 2]> = Vec::with_capacity(IN_PER_REPORT);
        let mut haptic = [0i8; HAPTIC_FRAMES * 2];
        let (mut sequence, mut counter) = (0u8, 0u8);
        let mut last_sound: Option<Instant> = None;
        let mut next = Instant::now();
        let mut warned_size = false;
        let mut sent: u64 = 0;
        let mut announced = Instant::now();
        loop {
            next += PERIOD;
            let now = Instant::now();
            if next > now {
                std::thread::sleep(next - now);
            } else if now - next > PERIOD * 4 {
                next = now;
            }
            let path = super::super::super::playstation::BT_DUALSENSE
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone();
            let Some(path) = path else {
                if device.take().is_some() {
                    route(false);
                }
                for r in rings().iter_mut() {
                    r.clear();
                }
                haptics().clear();
                last_sound = None;
                std::thread::sleep(Duration::from_millis(200));
                next = Instant::now();
                continue;
            };
            // Sum every group's next 1024 samples.
            input.fill(0.0);
            let mut loud = false;
            for ring in rings().iter_mut() {
                let n = ring.len().min(IN_PER_REPORT);
                for (i, s) in ring.drain(..n).enumerate() {
                    input[i] += s * gain;
                }
            }
            for s in input.iter_mut() {
                *s = if s.is_finite() { s.tanh() } else { 0.0 };
                loud |= s.abs() > 1.0e-4;
            }
            hap_in.clear();
            {
                let mut ring = haptics();
                let n = ring.len().min(IN_PER_REPORT);
                hap_in.extend(ring.drain(..n));
            }
            hap_in.resize(IN_PER_REPORT, [0.0, 0.0]);
            let hap_gain =
                f32::from_bits(crate::modules::gameinput::haptics::GAIN.load(Ordering::Relaxed));
            downsample_haptics(
                &hap_in,
                if hap_gain > 0.0 { hap_gain } else { 2.5 },
                &mut haptic,
            );
            loud |= haptic.iter().any(|&v| v != 0);
            if loud {
                last_sound = Some(Instant::now());
            }
            let playing = last_sound.is_some_and(|t| t.elapsed() < IDLE);
            if !playing {
                if last_sound.take().is_some() {
                    route(false);
                    enc = None;
                    tracing::info!(reports = sent, "padspeaker: idle, speaker off");
                }
                continue;
            }
            if device.as_ref().is_none_or(|(p, _)| *p != path) {
                device = Device::open(&path).map(|d| (path.clone(), d));
                if device.is_none() {
                    tracing::warn!("padspeaker: could not open the Bluetooth DualSense");
                    std::thread::sleep(Duration::from_secs(1));
                    continue;
                }
                tracing::info!("padspeaker: playing on the Bluetooth DualSense's speaker");
            }
            if enc.is_none() {
                enc = encoder();
                if enc.is_none() {
                    tracing::warn!("padspeaker: no Opus encoder");
                    std::thread::sleep(Duration::from_secs(1));
                    continue;
                }
            }
            route(true);
            resample(&input, &mut out);
            for (i, s) in out.iter().enumerate() {
                stereo[2 * i] = *s;
                stereo[2 * i + 1] = *s;
            }
            let e = enc.as_mut().expect("made above");
            let mut ok = true;
            for (k, dst) in opus.iter_mut().enumerate() {
                let frame = &stereo[k * OPUS_FRAMES * 2..(k + 1) * OPUS_FRAMES * 2];
                match e.encode(frame, OPUS_FRAMES, &mut packet[..OPUS_BYTES]) {
                    Ok(n) => {
                        dst.fill(0);
                        dst[..n.min(OPUS_BYTES)].copy_from_slice(&packet[..n.min(OPUS_BYTES)]);
                        if n != OPUS_BYTES && !warned_size {
                            warned_size = true;
                            tracing::warn!(
                                bytes = n,
                                "padspeaker: an Opus packet was not 200 bytes"
                            );
                        }
                    }
                    Err(err) => {
                        tracing::warn!(%err, "padspeaker: Opus encoding failed");
                        ok = false;
                        break;
                    }
                }
            }
            if !ok {
                enc = None;
                continue;
            }
            counter = counter.wrapping_add(2);
            build_report(&mut report, sequence, counter, &haptic, &opus);
            sequence = (sequence + 1) & 0x0f;
            let (_, dev) = device.as_ref().expect("opened above");
            if dev.write(&report) {
                sent += 1;
                if announced.elapsed() > Duration::from_secs(10) {
                    announced = Instant::now();
                    tracing::info!(reports = sent, "padspeaker: sending");
                }
            } else {
                tracing::warn!("padspeaker: a speaker report did not go out; reopening");
                device = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_layout_and_crc() {
        let mut r = [0u8; REPORT_BYTES];
        let mut haptic = [0i8; HAPTIC_FRAMES * 2];
        haptic[0] = -1;
        haptic[127] = 5;
        build_report(&mut r, 3, 8, &haptic, &[[1; OPUS_BYTES], [2; OPUS_BYTES]]);
        assert_eq!(
            &r[..12],
            &[0x39, 0x30, 0x91, 6, 0x7e, 48, 48, 48, 48, 8, 0xd2, 64]
        );
        assert_eq!((r[12], r[139]), (0xff, 5));
        assert_eq!(&r[140..142], &[0xd3, 200]);
        assert_eq!(r[142], 1);
        assert_eq!(r[342], 2);
        assert_eq!(r[541], 2);
        let crc = crc32(&r[..543]);
        assert_eq!(&r[543..], &crc.to_le_bytes());
    }

    #[test]
    fn haptics_average_down_to_3khz() {
        let mut input = vec![[0.5f32, -0.25]; IN_PER_REPORT];
        input[0] = [1.0, 1.0];
        let mut out = [0i8; HAPTIC_FRAMES * 2];
        downsample_haptics(&input, 1.0, &mut out);
        assert_eq!(out[2], 64);
        assert_eq!(out[3], -32);
        assert_eq!(out[0], 67); // (1 + 15 * 0.5) / 16 = 0.53
    }

    #[test]
    fn scanner_cut_dips_1700_hz_and_passes_low() {
        let eq = Biquad::peaking(48_000.0, 1_700.0, 0.6, -8.0);
        let level = |freq: f32| {
            let mut x: Vec<f32> = (0..48_000)
                .map(|i| (std::f32::consts::TAU * freq * i as f32 / 48_000.0).sin())
                .collect();
            let mut z = [0.0; 4];
            eq.run(&mut x, &mut z);
            20.0 * x[24_000..].iter().fold(0f32, |m, s| m.max(s.abs())).log10()
        };
        assert!((level(1_700.0) + 8.0).abs() < 0.5, "{}", level(1_700.0));
        assert!(level(150.0) > -1.0, "{}", level(150.0));
    }

    #[test]
    fn resample_keeps_a_constant() {
        let input = [0.5f32; IN_PER_REPORT];
        let mut out = [0f32; OUT_PER_REPORT];
        resample(&input, &mut out);
        assert!(out.iter().all(|&s| (s - 0.5).abs() < 1e-6));
    }
}

//! Zero-overhead Discord Rich Presence for `larp` (build 1.0.2.1).
//!
//! Runs on a single lowest-priority background thread (`"larp-discord-rpc"`)
//! that wakes every 3 seconds, reads a handful of static `.data`/`.bss`
//! globals read-only, and sends a Discord IPC `SET_ACTIVITY` payload over
//! `\\.\pipe\discord-ipc-<n>` only when the formatted status actually changes.
//!
//! No game functions are detoured or hooked, no game locks are taken, and
//! nothing is spawned at all unless `LARP_DISCORD_APP_ID` is set and
//! `LARP_DISCORD_RPC` is not disabled (`0` / `off`).

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::vehicle::Seat;

/// Latest valid camera world position published lock-free from the viewport hook
/// as a fallback when `RVA_PLAYER_POS` is unpopulated.
static CAMERA_POS_BITS: [AtomicU32; 3] = [
    AtomicU32::new(0),
    AtomicU32::new(0),
    AtomicU32::new(0),
];
static CAMERA_POS_VALID: AtomicBool = AtomicBool::new(false);

/// Publishes the active camera world position for Discord zone resolution.
///
/// Lock-free (3 relaxed atomic stores); safe to call from the frame/viewport
/// camera source without contending with any game thread.
pub fn note_camera_pos(pos: [f32; 3]) {
    if pos.iter().all(|c| c.is_finite()) && (pos[0].abs() > 1.0 || pos[1].abs() > 1.0) {
        CAMERA_POS_BITS[0].store(pos[0].to_bits(), Ordering::Relaxed);
        CAMERA_POS_BITS[1].store(pos[1].to_bits(), Ordering::Relaxed);
        CAMERA_POS_BITS[2].store(pos[2].to_bits(), Ordering::Relaxed);
        CAMERA_POS_VALID.store(true, Ordering::Release);
    }
}

fn read_camera_pos() -> Option<[f32; 3]> {
    if !CAMERA_POS_VALID.load(Ordering::Acquire) {
        return None;
    }
    let pos = [
        f32::from_bits(CAMERA_POS_BITS[0].load(Ordering::Relaxed)),
        f32::from_bits(CAMERA_POS_BITS[1].load(Ordering::Relaxed)),
        f32::from_bits(CAMERA_POS_BITS[2].load(Ordering::Relaxed)),
    ];
    (pos.iter().all(|c| c.is_finite()) && (pos[0].abs() > 1.0 || pos[1].abs() > 1.0))
        .then_some(pos)
}

/// Build 1.0.2.1 BLAKE3 prefix whose static `.data`/`.bss` RVAs are known.
const BUILD_1_0_2_1: &str = "b99f876b74d4a77f";

// Static `.data`/`.bss` RVAs verified against `game_scarlett_master.exe` (1.0.2.1):
const RVA_GAME_STATE: usize = 0x0744_6510;
#[allow(dead_code)]
const RVA_PLAYER_POS_TS: usize = 0x0744_6530;
const RVA_PLAYER_POS: usize = 0x0744_6540;
const RVA_WANTED_LEVEL: usize = 0x0744_6558;
const RVA_ARREST_STATE: usize = 0x0744_6568;
const RVA_HEALTH_STATE: usize = 0x0744_6578;
const RVA_VEHICLE_NAME_LEN: usize = 0x0744_65A8;
const RVA_VEHICLE_NAME_BUF: usize = 0x0744_65AA;
const RVA_MISSION_HASH: usize = 0x0745_0D54;
const RVA_CLOCK_HOUR: usize = 0x0AB5_CDD0;
const RVA_CLOCK_MIN: usize = 0x0AB5_CDD4;
const RVA_UI_FRONTEND_ACTIVE: usize = 0x0984_8C01;
const RVA_USER_PAUSE: usize = 0x0ABB_E2E0;
const RVA_MENU_PAUSE: usize = 0x0ABB_E2E1;
const RVA_SYS_PAUSE: usize = 0x0744_6278;
const RVA_LOCAL_PLAYER: usize = 0x0AB5_6E38;

const POLL_INTERVAL: Duration = Duration::from_secs(3);
const SLEEP_STEP: Duration = Duration::from_millis(500);
const MIN_IPC_INTERVAL: Duration = Duration::from_secs(5);
const RECONNECT_INTERVAL: Duration = Duration::from_secs(15);
const MAX_DISCORD_FIELD_CHARS: usize = 128;

/// Keeps the Discord Rich Presence worker alive and cleanly closes it on drop.
pub struct Guard {
    stop: Arc<AtomicBool>,
    join: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Guard {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Snapshot {
    compiling: bool,
    compiled: u64,
    compile_total: u64,
    game_state: u32,
    frontend_active: bool,
    paused: bool,
    map_active: bool,
    has_player: bool,
    pos: Option<[f32; 3]>,
    wanted: u8,
    arrested: bool,
    health_state: u32,
    vehicle_name: Option<String>,
    seat: Seat,
    on_mission: bool,
    clock: Option<(u8, u8)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Activity {
    details: String,
    state: String,
    large_text: String,
}

#[derive(Clone, Debug, PartialEq)]
struct ZoneBox {
    name: String,
    min_x: f32,
    max_x: f32,
    min_y: f32,
    max_y: f32,
    builtin: bool,
}

impl ZoneBox {
    fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.min_x && x <= self.max_x && y >= self.min_y && y <= self.max_y
    }

    fn area(&self) -> f64 {
        f64::from((self.max_x - self.min_x).max(0.0))
            * f64::from((self.max_y - self.min_y).max(0.0))
    }
}

struct ZoneResolver {
    zones: Vec<ZoneBox>,
}

impl ZoneResolver {
    fn load() -> Self {
        let mut zones = Vec::new();
        for path in zone_config_candidates() {
            if let Ok(text) = std::fs::read_to_string(&path) {
                let before = zones.len();
                parse_zones_ini(&text, &mut zones);
                tracing::info!(
                    path = %path.display(),
                    count = zones.len() - before,
                    "discord rpc: loaded custom zone boxes"
                );
            }
        }
        zones.extend(builtin_zones());
        Self::from_boxes(zones)
    }

    fn from_boxes(mut zones: Vec<ZoneBox>) -> Self {
        zones.sort_by(|a, b| {
            a.area()
                .total_cmp(&b.area())
                .then_with(|| a.builtin.cmp(&b.builtin))
        });
        Self { zones }
    }

    fn resolve(&self, pos: Option<[f32; 3]>) -> &str {
        let Some([x, y, z]) = pos else {
            return "Leonida";
        };
        if !x.is_finite() || !y.is_finite() || !z.is_finite() {
            return "Leonida";
        }
        if x.abs() < 1.0 && y.abs() < 1.0 && z.abs() < 1.0 {
            return "Leonida";
        }
        self.zones
            .iter()
            .find(|zone| zone.contains(x, y))
            .map_or("Leonida", |zone| zone.name.as_str())
    }
}

fn zone_config_candidates() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(data_dir) = std::env::var_os("LARP_DATA_DIR").filter(|v| !v.is_empty()) {
        paths.push(PathBuf::from(data_dir).join("7952987A").join("zones.ini"));
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(bin_dir) = exe.parent()
    {
        if let Some(root) = bin_dir.parent() {
            paths.push(root.join("zones.ini"));
        }
        paths.push(bin_dir.join("zones.ini"));
    }
    paths.push(Path::new("zones.ini").to_path_buf());
    // Deduplicate while keeping order.
    let mut unique = Vec::with_capacity(paths.len());
    for p in paths {
        if !unique.contains(&p) {
            unique.push(p);
        }
    }
    unique
}

fn parse_zones_ini(text: &str, out: &mut Vec<ZoneBox>) {
    for raw_line in text.lines() {
        let line = raw_line.split([';', '#']).next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let Some((name, coords)) = line.split_once('=') else {
            continue;
        };
        let name = name.trim();
        if name.is_empty() {
            continue;
        }
        let nums: Vec<f32> = coords
            .split(',')
            .filter_map(|part| part.trim().parse::<f32>().ok())
            .collect();
        if nums.len() != 4 || nums.iter().any(|n| !n.is_finite()) {
            continue;
        }
        let (min_x, max_x) = (nums[0].min(nums[1]), nums[0].max(nums[1]));
        let (min_y, max_y) = (nums[2].min(nums[3]), nums[2].max(nums[3]));
        out.push(ZoneBox {
            name: name.to_owned(),
            min_x,
            max_x,
            min_y,
            max_y,
            builtin: false,
        });
    }
}

fn builtin_zones() -> Vec<ZoneBox> {
    let b = |name: &str, min_x: f32, max_x: f32, min_y: f32, max_y: f32| ZoneBox {
        name: name.to_owned(),
        min_x,
        max_x,
        min_y,
        max_y,
        builtin: true,
    };
    vec![
        // Specific Vice City districts / landmarks (smallest boxes match first)
        b("Vice Beach", 1650.0, 2500.0, -1100.0, 1650.0),
        b("Downtown Vice City", 600.0, 1650.0, -700.0, 1150.0),
        b("Little Cuba", -250.0, 600.0, -850.0, 650.0),
        b(
            "Vice City International Airport",
            -450.0,
            750.0,
            -2100.0,
            -850.0,
        ),
        // Broader Leonida regions
        b("Vice City", -550.0, 2650.0, -2200.0, 2200.0),
        b("Leonida Keys", -3600.0, 2500.0, -6800.0, -2200.0),
        b("Grassrivers", -3200.0, -550.0, -2200.0, 500.0),
        b("Port Gellhorn", -7200.0, -2600.0, -1600.0, 3600.0),
        b("Ambrosia", -2600.0, 1600.0, 1800.0, 4500.0),
        b("Mount Kalaga", -4800.0, 2600.0, 4500.0, 8800.0),
    ]
}

fn env_disabled(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| {
        matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "0" | "off" | "false" | "no"
        )
    })
}

fn env_enabled(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| {
        matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "1" | "on" | "true" | "yes"
        )
    })
}

fn valid_app_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if (15..=22).contains(&trimmed.len()) && trimmed.bytes().all(|b| b.is_ascii_digit()) {
        Some(trimmed.to_owned())
    } else {
        None
    }
}

/// Starts the passive Discord Rich Presence background thread if enabled and
/// `LARP_DISCORD_APP_ID` is configured. Returns `None` without spawning any
/// thread if disabled or unconfigured.
pub fn start(blake3_hex: &str, base: usize) -> Option<Guard> {
    if env_disabled("LARP_DISCORD_RPC") {
        tracing::info!("discord rpc: disabled (LARP_DISCORD_RPC=0)");
        return None;
    }
    let raw_id = std::env::var("LARP_DISCORD_APP_ID").unwrap_or_default();
    if raw_id.trim().is_empty() {
        tracing::info!(
            "discord rpc: no Application ID set (set discord_app_id in options.ini or LARP_DISCORD_APP_ID); staying off"
        );
        return None;
    }
    let Some(app_id) = valid_app_id(&raw_id) else {
        tracing::warn!(
            app_id = raw_id.trim(),
            "discord rpc: invalid LARP_DISCORD_APP_ID (expected 15-22 digits); staying off"
        );
        return None;
    };

    let known_build = blake3_hex.to_ascii_lowercase().starts_with(BUILD_1_0_2_1);
    let telemetry_base = if known_build { base } else { 0 };
    if !known_build {
        tracing::info!(
            "discord rpc: build RVAs unavailable for this binary; reporting basic game status only"
        );
    }

    let show_coords = env_enabled("LARP_DISCORD_COORDS");
    let large_image = std::env::var("LARP_DISCORD_LARGE_IMAGE")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());

    let stop = Arc::new(AtomicBool::new(false));
    let stop_worker = Arc::clone(&stop);
    let resolver = ZoneResolver::load();

    let join = match std::thread::Builder::new()
        .name("larp-discord-rpc".into())
        .spawn(move || {
            worker(
                stop_worker,
                app_id,
                large_image,
                telemetry_base,
                show_coords,
                resolver,
            );
        }) {
        Ok(handle) => handle,
        Err(e) => {
            tracing::warn!(error = %e, "discord rpc: failed to spawn worker thread");
            return None;
        }
    };

    tracing::info!(
        show_coords,
        "discord rpc: background Rich Presence started (lowest priority, zero game hooks)"
    );
    Some(Guard {
        stop,
        join: Some(join),
    })
}

fn worker(
    stop: Arc<AtomicBool>,
    app_id: String,
    large_image: Option<String>,
    base: usize,
    show_coords: bool,
    resolver: ZoneResolver,
) {
    set_lowest_thread_priority();

    let start_epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let console_name = crate::console::current().name();
    let pid = std::process::id();

    let mut client: Option<ipc::Client> = None;
    let mut last_connect_try: Option<Instant> = None;
    let mut last_sent: Option<Activity> = None;
    let mut last_send_at: Option<Instant> = None;
    let mut last_zone = String::new();
    let mut logged_first_sample = false;
    let mut nonce: u64 = 1;

    while !stop.load(Ordering::Acquire) {
        if client.is_none() {
            let due = last_connect_try.is_none_or(|t| t.elapsed() >= RECONNECT_INTERVAL);
            if due {
                last_connect_try = Some(Instant::now());
                match ipc::Client::connect(&app_id) {
                    Ok(c) => {
                        tracing::info!("discord rpc: connected to Discord IPC");
                        client = Some(c);
                        last_sent = None;
                    }
                    Err(reason) => {
                        tracing::debug!(reason = %reason, "discord rpc: Discord client not ready");
                    }
                }
            }
        }

        if let Some(c) = client.as_mut() {
            let _ = c.drain();
            let snap = std::panic::catch_unwind(|| sample(base)).unwrap_or_else(|_| Snapshot::fallback());
            if !logged_first_sample && !snap.frontend_active && snap.has_player {
                logged_first_sample = true;
                tracing::info!(
                    game_state = snap.game_state,
                    paused = snap.paused,
                    pos = ?snap.pos,
                    wanted = snap.wanted,
                    vehicle = ?snap.vehicle_name,
                    "discord rpc: first active gameplay sample"
                );
            }
            let zone = resolver.resolve(snap.pos);
            if show_coords && zone != last_zone {
                last_zone.clear();
                last_zone.push_str(zone);
                if let Some([x, y, z]) = snap.pos {
                    tracing::info!(zone, x, y, z, "discord rpc: player zone");
                }
            }

            let activity = format_activity(&snap, zone, console_name, show_coords);
            let changed = last_sent.as_ref() != Some(&activity);
            let throttle_ok = last_send_at.is_none_or(|t| t.elapsed() >= MIN_IPC_INTERVAL);
            if changed && throttle_ok {
                let payload = build_set_activity_payload(
                    pid,
                    nonce,
                    start_epoch,
                    &activity,
                    large_image.as_deref(),
                );
                nonce = nonce.wrapping_add(1);
                match c.send_activity(&payload) {
                    Ok(reply) => {
                        if reply.contains("\"ERROR\"") {
                            tracing::warn!(reply = %reply, "discord rpc: Discord rejected SET_ACTIVITY");
                        } else {
                            tracing::info!(
                                details = %activity.details,
                                state = %activity.state,
                                "discord rpc: updated presence"
                            );
                        }
                        last_sent = Some(activity);
                        last_send_at = Some(Instant::now());
                    }
                    Err(e) => {
                        tracing::debug!(error = %e, "discord rpc: IPC write failed, will reconnect");
                        client = None;
                    }
                }
            }
        }

        sleep_interruptible(&stop, POLL_INTERVAL);
    }

    drop(client);
}

fn sleep_interruptible(stop: &AtomicBool, total: Duration) {
    let mut waited = Duration::ZERO;
    while waited < total && !stop.load(Ordering::Acquire) {
        let step = (total - waited).min(SLEEP_STEP);
        std::thread::sleep(step);
        waited += step;
    }
}

#[cfg(windows)]
fn set_lowest_thread_priority() {
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_LOWEST,
    };
    // SAFETY: `GetCurrentThread` returns a valid pseudo-handle to the current thread.
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST);
    }
}

#[cfg(not(windows))]
fn set_lowest_thread_priority() {}

impl Snapshot {
    fn fallback() -> Self {
        Self {
            compiling: larp_gpu::pipeline::holding_input(),
            compiled: 0,
            compile_total: 0,
            game_state: 3,
            frontend_active: false,
            paused: false,
            map_active: false,
            has_player: false,
            pos: None,
            wanted: 0,
            arrested: false,
            health_state: 0,
            vehicle_name: None,
            seat: Seat::None,
            on_mission: false,
            clock: None,
        }
    }
}

fn sample(base: usize) -> Snapshot {
    let compiling = larp_gpu::pipeline::holding_input();
    let (compiled, compile_total) = if compiling {
        larp_gpu::pipeline::preload_progress()
    } else {
        (0, 0)
    };
    let map_active = crate::mouselook::map_active();
    if base == 0 {
        return Snapshot {
            compiling,
            compiled,
            compile_total,
            game_state: 3,
            frontend_active: false,
            paused: false,
            map_active,
            has_player: true,
            pos: None,
            wanted: 0,
            arrested: false,
            health_state: 0,
            vehicle_name: None,
            seat: Seat::None,
            on_mission: false,
            clock: None,
        };
    }

    // SAFETY: `base` is the live mapped 1.0.2.1 title image (`image` remains
    // mapped until after `Guard` is dropped in `apps/larp/src/run.rs`). All
    // addresses below are static `.data`/`.bss` globals read via volatile reads.
    unsafe {
        let game_state = ((base + RVA_GAME_STATE) as *const u32).read_volatile();
        let frontend_active = ((base + RVA_UI_FRONTEND_ACTIVE) as *const u8).read_volatile() != 0;
        let paused = ((base + RVA_USER_PAUSE) as *const u8).read_volatile() != 0
            || ((base + RVA_MENU_PAUSE) as *const u8).read_volatile() != 0
            || ((base + RVA_SYS_PAUSE) as *const u8).read_volatile() != 0;
        let has_player = ((base + RVA_LOCAL_PLAYER) as *const u64).read_volatile() != 0;

        let coords = ((base + RVA_PLAYER_POS) as *const [f32; 3]).read_volatile();
        let direct_pos = (coords.iter().all(|c| c.is_finite())
            && (coords[0].abs() > 1.0 || coords[1].abs() > 1.0))
            .then_some(coords);
        let pos = direct_pos.or_else(read_camera_pos);

        let wanted_raw = ((base + RVA_WANTED_LEVEL) as *const i32).read_volatile();
        let wanted = wanted_raw.clamp(0, 6) as u8;
        let arrest_state = ((base + RVA_ARREST_STATE) as *const u32).read_volatile();
        let arrested = arrest_state == 1;
        let health_state = ((base + RVA_HEALTH_STATE) as *const u32).read_volatile();

        let veh_len = (((base + RVA_VEHICLE_NAME_LEN) as *const u16).read_volatile() as usize).min(63);
        let vehicle_name = if veh_len > 0 {
            let mut buf = [0u8; 64];
            let src = (base + RVA_VEHICLE_NAME_BUF) as *const u8;
            for (i, slot) in buf.iter_mut().take(veh_len).enumerate() {
                *slot = src.add(i).read_volatile();
            }
            let raw = String::from_utf8_lossy(&buf[..veh_len]);
            format_vehicle_name(&raw)
        } else {
            None
        };

        let mission_hash = ((base + RVA_MISSION_HASH) as *const u32).read_volatile();
        let on_mission = mission_hash != 0;

        let hour = ((base + RVA_CLOCK_HOUR) as *const i32).read_volatile();
        let minute = ((base + RVA_CLOCK_MIN) as *const i32).read_volatile();
        let clock = ((0..=23).contains(&hour) && (0..=59).contains(&minute))
            .then_some((hour as u8, minute as u8));

        let seat = if !matches!(game_state, 1 | 2 | 5 | 6)
            && !frontend_active
            && !paused
            && !map_active
            && has_player
        {
            crate::vehicle::seat_at(base)
        } else {
            Seat::None
        };

        Snapshot {
            compiling,
            compiled,
            compile_total,
            game_state,
            frontend_active,
            paused,
            map_active,
            has_player,
            pos,
            wanted,
            arrested,
            health_state,
            vehicle_name,
            seat,
            on_mission,
            clock,
        }
    }
}

fn format_vehicle_name(raw: &str) -> Option<String> {
    let trimmed = raw.trim_matches(|c: char| c == '\0' || c.is_ascii_whitespace());
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if matches!(lower.as_str(), "none" | "null" | "(null)" | "invalid" | "n/a") {
        return None;
    }
    if !trimmed.contains('_') && trimmed.chars().any(|c| c.is_ascii_lowercase()) {
        // Already mixed-case or camel-like display string (e.g. "Banshee GTS").
        let mut chars = trimmed.chars();
        return chars.next().map(|first| {
            let mut out = String::with_capacity(trimmed.len());
            out.extend(first.to_uppercase());
            out.push_str(chars.as_str());
            out
        });
    }
    // Convert `POLICE_CRUISER` or `cheetah_classic` to Title Case.
    let mut out = String::with_capacity(trimmed.len());
    for word in trimmed.split('_').filter(|w| !w.is_empty()) {
        if !out.is_empty() {
            out.push(' ');
        }
        let mut chars = word.chars();
        if let Some(first) = chars.next() {
            out.extend(first.to_uppercase());
            for ch in chars {
                out.extend(ch.to_lowercase());
            }
        }
    }
    (!out.is_empty()).then_some(out)
}

fn format_wanted(wanted: u8) -> Option<String> {
    if wanted == 0 {
        return None;
    }
    let stars: String = std::iter::repeat_n('★', usize::from(wanted)).collect();
    Some(format!("{stars} Wanted"))
}

fn join_parts(parts: &[Option<String>]) -> String {
    let mut out = String::new();
    for part in parts.iter().flatten() {
        if part.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push_str(" • ");
        }
        out.push_str(part);
    }
    out
}

fn clamp_discord_field(s: String) -> String {
    if s.chars().count() <= MAX_DISCORD_FIELD_CHARS {
        return s;
    }
    let mut out = String::new();
    for ch in s.chars().take(MAX_DISCORD_FIELD_CHARS - 3) {
        out.push(ch);
    }
    out.push_str("...");
    out
}

fn format_activity(
    snap: &Snapshot,
    zone: &str,
    console_name: &str,
    show_coords: bool,
) -> Activity {
    let large_text = format!("Leonida • {console_name}");
    if snap.compiling {
        let state = if snap.compile_total > 0 {
            format!("Starting up ({}/{})", snap.compiled.min(snap.compile_total), snap.compile_total)
        } else {
            "Starting up".to_owned()
        };
        return Activity {
            details: "Compiling Shaders...".to_owned(),
            state: clamp_discord_field(state),
            large_text,
        };
    }

    if snap.frontend_active || !snap.has_player || matches!(snap.game_state, 1 | 2 | 5 | 6) {
        return Activity {
            details: "In Main Menu".to_owned(),
            state: clamp_discord_field(console_name.to_owned()),
            large_text,
        };
    }

    let wanted = format_wanted(snap.wanted);
    let clock = snap.clock.map(|(h, m)| format!("{h:02}:{m:02}"));
    let coords = if show_coords {
        snap.pos
            .map(|[x, y, _]| format!("({:.0}, {:.0})", x, y))
    } else {
        None
    };

    let (details, state) = if snap.map_active {
        (
            format!("Viewing Map — {zone}"),
            join_parts(&[wanted, clock, coords]),
        )
    } else if snap.paused {
        (
            format!("Paused — {zone}"),
            join_parts(&[wanted, clock, coords]),
        )
    } else if snap.arrested {
        (
            format!("Busted — {zone}"),
            join_parts(&[clock, coords]),
        )
    } else if snap.health_state >= 5 {
        (
            format!("Wasted — {zone}"),
            join_parts(&[clock, coords]),
        )
    } else if snap.on_mission {
        match (snap.seat, snap.vehicle_name.as_deref()) {
            (Seat::AircraftPilot, Some(v)) => (
                format!("On a Mission • Flying {v}"),
                join_parts(&[Some(zone.to_owned()), wanted, clock, coords]),
            ),
            (Seat::AircraftPilot, None) => (
                "On a Mission • Flying".to_owned(),
                join_parts(&[Some(zone.to_owned()), wanted, clock, coords]),
            ),
            (Seat::Passenger, Some(v)) => (
                format!("On a Mission • Riding in {v}"),
                join_parts(&[Some(zone.to_owned()), wanted, clock, coords]),
            ),
            (_, Some(v)) => (
                format!("On a Mission • Driving {v}"),
                join_parts(&[Some(zone.to_owned()), wanted, clock, coords]),
            ),
            (Seat::Passenger, None) => (
                format!("On a Mission — {zone}"),
                join_parts(&[Some("Riding as Passenger".to_owned()), wanted, clock, coords]),
            ),
            (Seat::Driver | Seat::BoatDriver, None) => (
                format!("On a Mission — {zone}"),
                join_parts(&[Some("Driving".to_owned()), wanted, clock, coords]),
            ),
            (Seat::None, None) => (
                format!("On a Mission — {zone}"),
                join_parts(&[Some("On Foot".to_owned()), wanted, clock, coords]),
            ),
        }
    } else {
        match (snap.seat, snap.vehicle_name.as_deref()) {
            (Seat::AircraftPilot, Some(v)) => (
                format!("Flying {v}"),
                join_parts(&[Some(zone.to_owned()), wanted, clock, coords]),
            ),
            (Seat::AircraftPilot, None) => (
                "Flying".to_owned(),
                join_parts(&[Some(zone.to_owned()), wanted, clock, coords]),
            ),
            (Seat::Passenger, Some(v)) => (
                format!("Riding in {v}"),
                join_parts(&[Some(zone.to_owned()), wanted, clock, coords]),
            ),
            (Seat::Passenger, None) => (
                "Riding as Passenger".to_owned(),
                join_parts(&[Some(zone.to_owned()), wanted, clock, coords]),
            ),
            (_, Some(v)) => (
                format!("Driving {v}"),
                join_parts(&[Some(zone.to_owned()), wanted, clock, coords]),
            ),
            (Seat::Driver | Seat::BoatDriver, None) => (
                format!("Driving in {zone}"),
                join_parts(&[wanted, clock, coords]),
            ),
            (Seat::None, None) => (
                format!("Exploring {zone}"),
                join_parts(&[Some("On Foot".to_owned()), wanted, clock, coords]),
            ),
        }
    };

    Activity {
        details: clamp_discord_field(details),
        state: clamp_discord_field(if state.is_empty() {
            console_name.to_owned()
        } else {
            state
        }),
        large_text,
    }
}

fn json_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 2);
    out.push('"');
    for ch in input.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn build_set_activity_payload(
    pid: u32,
    nonce: u64,
    start_epoch: u64,
    activity: &Activity,
    large_image: Option<&str>,
) -> String {
    let mut out = String::with_capacity(384);
    if let Some(image) = large_image {
        let _ = write!(
            out,
            "{{\"cmd\":\"SET_ACTIVITY\",\"args\":{{\"pid\":{pid},\"activity\":{{\"details\":{},\"state\":{},\"timestamps\":{{\"start\":{start_epoch}}},\"assets\":{{\"large_image\":{},\"large_text\":{}}}}}}},\"nonce\":\"larp-{pid}-{nonce}\"}}",
            json_escape(&activity.details),
            json_escape(&activity.state),
            json_escape(image),
            json_escape(&activity.large_text),
        );
    } else {
        let _ = write!(
            out,
            "{{\"cmd\":\"SET_ACTIVITY\",\"args\":{{\"pid\":{pid},\"activity\":{{\"details\":{},\"state\":{},\"timestamps\":{{\"start\":{start_epoch}}},\"assets\":{{\"large_text\":{}}}}}}},\"nonce\":\"larp-{pid}-{nonce}\"}}",
            json_escape(&activity.details),
            json_escape(&activity.state),
            json_escape(&activity.large_text),
        );
    }
    out
}

fn encode_frame(opcode: u32, payload: &str) -> Vec<u8> {
    let bytes = payload.as_bytes();
    let len = bytes.len() as u32;
    let mut frame = Vec::with_capacity(8 + bytes.len());
    frame.extend_from_slice(&opcode.to_le_bytes());
    frame.extend_from_slice(&len.to_le_bytes());
    frame.extend_from_slice(bytes);
    frame
}

#[cfg(windows)]
mod ipc {
    use std::time::{Duration, Instant};

    use windows_sys::Win32::Foundation::{
        CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_ATTRIBUTE_NORMAL, OPEN_EXISTING, ReadFile, WriteFile,
    };
    use windows_sys::Win32::System::Pipes::PeekNamedPipe;

    use super::{encode_frame, json_escape};

    const OP_HANDSHAKE: u32 = 0;
    const OP_FRAME: u32 = 1;
    const OP_CLOSE: u32 = 2;

    pub(super) struct Client {
        handle: HANDLE,
    }

    impl Client {
        pub(super) fn connect(app_id: &str) -> Result<Self, String> {
            let mut last_err = String::from("no discord-ipc pipe open");
            for slot in 0..10 {
                let path = format!("\\\\.\\pipe\\discord-ipc-{slot}\0");
                let wide: Vec<u16> = path.encode_utf16().collect();
                // SAFETY: `wide` is NUL-terminated UTF-16.
                let handle = unsafe {
                    CreateFileW(
                        wide.as_ptr(),
                        GENERIC_READ | GENERIC_WRITE,
                        0,
                        std::ptr::null(),
                        OPEN_EXISTING,
                        FILE_ATTRIBUTE_NORMAL,
                        std::ptr::null_mut(),
                    )
                };
                if handle == INVALID_HANDLE_VALUE || handle.is_null() {
                    continue;
                }
                let mut client = Self { handle };
                match client.handshake(app_id) {
                    Ok(()) => return Ok(client),
                    Err(e) => {
                        last_err = e;
                    }
                }
            }
            Err(last_err)
        }

        fn handshake(&mut self, app_id: &str) -> Result<(), String> {
            let payload = format!("{{\"v\":1,\"client_id\":{}}}", json_escape(app_id));
            self.write_frame(OP_HANDSHAKE, &payload)?;

            match self.read_frame(Duration::from_secs(2))? {
                Some(reply) => {
                    if reply.contains("\"ERROR\"") {
                        return Err(format!("Discord rejected handshake: {reply}"));
                    }
                    Ok(())
                }
                None => Err("Discord handshake timed out".to_owned()),
            }
        }

        pub(super) fn send_activity(&mut self, payload: &str) -> Result<String, String> {
            self.drain()?;
            self.write_frame(OP_FRAME, payload)?;
            Ok(self
                .read_frame(Duration::from_millis(500))?
                .unwrap_or_default())
        }

        pub(super) fn drain(&mut self) -> Result<(), String> {
            loop {
                let avail = self.available_bytes()?;
                if avail == 0 {
                    break;
                }
                let to_read = (avail as usize).min(64 * 1024);
                let mut scratch = vec![0u8; to_read];
                let _ = self.read_chunk(&mut scratch)?;
            }
            Ok(())
        }

        fn available_bytes(&self) -> Result<u32, String> {
            let mut avail: u32 = 0;
            // SAFETY: `self.handle` is an open named-pipe handle.
            let ok = unsafe {
                PeekNamedPipe(
                    self.handle,
                    std::ptr::null_mut(),
                    0,
                    std::ptr::null_mut(),
                    &mut avail,
                    std::ptr::null_mut(),
                )
            };
            if ok == 0 {
                Err(format!(
                    "PeekNamedPipe failed ({})",
                    std::io::Error::last_os_error()
                ))
            } else {
                Ok(avail)
            }
        }

        fn read_chunk(&mut self, buf: &mut [u8]) -> Result<usize, String> {
            let mut read: u32 = 0;
            // SAFETY: `buf` is valid for `buf.len()` bytes and `self.handle` is open.
            let ok = unsafe {
                ReadFile(
                    self.handle,
                    buf.as_mut_ptr().cast(),
                    buf.len() as u32,
                    &mut read,
                    std::ptr::null_mut(),
                )
            };
            if ok == 0 {
                Err(format!(
                    "ReadFile failed ({})",
                    std::io::Error::last_os_error()
                ))
            } else {
                Ok(read as usize)
            }
        }

        fn read_exact_until(&mut self, buf: &mut [u8], deadline: Instant) -> Result<bool, String> {
            let mut offset = 0usize;
            while offset < buf.len() {
                let avail = self.available_bytes()?;
                if avail == 0 {
                    if Instant::now() >= deadline {
                        if offset == 0 {
                            return Ok(false);
                        }
                        return Err("timed out waiting for complete Discord IPC frame".to_owned());
                    }
                    std::thread::sleep(Duration::from_millis(15));
                    continue;
                }
                let take = (buf.len() - offset).min(avail as usize);
                let got = self.read_chunk(&mut buf[offset..offset + take])?;
                if got == 0 {
                    return Err("Discord IPC pipe closed while reading frame".to_owned());
                }
                offset += got;
            }
            Ok(true)
        }

        fn read_frame(&mut self, timeout: Duration) -> Result<Option<String>, String> {
            let header_deadline = Instant::now() + timeout;
            let mut hdr = [0u8; 8];
            if !self.read_exact_until(&mut hdr, header_deadline)? {
                return Ok(None);
            }
            let _opcode = u32::from_le_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
            let len = u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]) as usize;
            if len > 64 * 1024 {
                return Err(format!("Discord IPC frame too large ({len} bytes)"));
            }
            if len == 0 {
                return Ok(Some(String::new()));
            }
            let mut payload = vec![0u8; len];
            let payload_deadline = header_deadline.max(Instant::now() + Duration::from_millis(250));
            if !self.read_exact_until(&mut payload, payload_deadline)? {
                return Err("timed out reading Discord IPC payload".to_owned());
            }
            Ok(Some(String::from_utf8_lossy(&payload).into_owned()))
        }

        fn write_frame(&mut self, opcode: u32, payload: &str) -> Result<(), String> {
            let frame = encode_frame(opcode, payload);
            let mut written: u32 = 0;
            // SAFETY: `frame` lives for the call and `self.handle` is open.
            let ok = unsafe {
                WriteFile(
                    self.handle,
                    frame.as_ptr().cast(),
                    frame.len() as u32,
                    &mut written,
                    std::ptr::null_mut(),
                )
            };
            if ok == 0 || written as usize != frame.len() {
                Err(format!(
                    "WriteFile failed ({})",
                    std::io::Error::last_os_error()
                ))
            } else {
                Ok(())
            }
        }
    }

    impl Drop for Client {
        fn drop(&mut self) {
            let _ = self.write_frame(OP_CLOSE, "{}");
            // SAFETY: `self.handle` is owned by `Client`.
            unsafe {
                let _ = CloseHandle(self.handle);
            }
        }
    }
}

#[cfg(not(windows))]
mod ipc {
    pub(super) struct Client;

    impl Client {
        pub(super) fn connect(_app_id: &str) -> Result<Self, String> {
            Err("Discord named-pipe IPC is only implemented on Windows".to_owned())
        }

        pub(super) fn send_activity(&mut self, _payload: &str) -> Result<String, String> {
            Ok(String::new())
        }

        pub(super) fn drain(&mut self) -> Result<(), String> {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_snap() -> Snapshot {
        Snapshot {
            compiling: false,
            compiled: 0,
            compile_total: 0,
            game_state: 3,
            frontend_active: false,
            paused: false,
            map_active: false,
            has_player: true,
            pos: Some([1988.0, 903.0, 12.0]),
            wanted: 0,
            arrested: false,
            health_state: 0,
            vehicle_name: None,
            seat: Seat::None,
            on_mission: false,
            clock: Some((18, 42)),
        }
    }

    #[test]
    fn json_escapes_special_chars_and_preserves_utf8() {
        assert_eq!(
            json_escape("A \"quote\" \\ line\n★"),
            "\"A \\\"quote\\\" \\\\ line\\n★\""
        );
    }

    #[test]
    fn encode_frame_writes_le_header_and_payload() {
        let frame = encode_frame(1, "{\"ok\":true}");
        assert_eq!(&frame[0..4], &1u32.to_le_bytes());
        assert_eq!(&frame[4..8], &11u32.to_le_bytes());
        assert_eq!(&frame[8..], b"{\"ok\":true}");
    }

    #[test]
    fn zone_resolver_prefers_smallest_box_and_custom_overrides() {
        let mut custom = Vec::new();
        parse_zones_ini(
            "; comment\nOcean Drive = 1800, 2100, 700, 1100\nInvalid = 1, 2\n",
            &mut custom,
        );
        custom.extend(builtin_zones());
        let resolver = ZoneResolver::from_boxes(custom);

        assert_eq!(resolver.resolve(Some([1988.0, 903.0, 10.0])), "Ocean Drive");
        assert_eq!(resolver.resolve(Some([2200.0, 900.0, 10.0])), "Vice Beach");
        assert_eq!(
            resolver.resolve(Some([-4500.0, 1200.0, 10.0])),
            "Port Gellhorn"
        );
        assert_eq!(resolver.resolve(Some([0.0, 0.0, 0.0])), "Leonida");
        assert_eq!(resolver.resolve(None), "Leonida");
    }

    #[test]
    fn format_vehicle_name_handles_sentinel_and_snake_case() {
        assert_eq!(format_vehicle_name("None"), None);
        assert_eq!(format_vehicle_name("  \0 "), None);
        assert_eq!(
            format_vehicle_name("POLICE_CRUISER"),
            Some("Police Cruiser".to_owned())
        );
        assert_eq!(
            format_vehicle_name("cheetah_classic"),
            Some("Cheetah Classic".to_owned())
        );
        assert_eq!(
            format_vehicle_name("Banshee GTS"),
            Some("Banshee GTS".to_owned())
        );
    }

    #[test]
    fn format_activity_covers_english_states_and_clamping() {
        let mut s = base_snap();
        s.compiling = true;
        s.compiled = 1234;
        s.compile_total = 5000;
        let compiling = format_activity(&s, "Leonida", "Xbox Series X", false);
        assert_eq!(compiling.details, "Compiling Shaders...");
        assert_eq!(compiling.state, "Starting up (1234/5000)");

        let mut s = base_snap();
        s.frontend_active = true;
        let menu = format_activity(&s, "Vice Beach", "Xbox Series X", false);
        assert_eq!(menu.details, "In Main Menu");
        assert_eq!(menu.state, "Xbox Series X");

        let mut s = base_snap();
        s.seat = Seat::Driver;
        s.vehicle_name = Some("Banshee GTS".to_owned());
        s.wanted = 3;
        let driving = format_activity(&s, "Vice Beach", "Xbox Series X", false);
        assert_eq!(driving.details, "Driving Banshee GTS");
        assert_eq!(driving.state, "Vice Beach • ★★★ Wanted • 18:42");

        let mut s = base_snap();
        s.seat = Seat::AircraftPilot;
        s.vehicle_name = Some("Seabreeze".to_owned());
        s.on_mission = true;
        let mission_fly = format_activity(&s, "Leonida Keys", "Xbox Series X", true);
        assert_eq!(mission_fly.details, "On a Mission • Flying Seabreeze");
        assert_eq!(mission_fly.state, "Leonida Keys • 18:42 • (1988, 903)");

        let mut s = base_snap();
        s.health_state = 6;
        let wasted = format_activity(&s, "Downtown Vice City", "Xbox Series X", false);
        assert_eq!(wasted.details, "Wasted — Downtown Vice City");
        assert_eq!(wasted.state, "18:42");

        let long = "X".repeat(200);
        let mut s = base_snap();
        let clamped = format_activity(&s, &long, "Xbox Series X", false);
        assert_eq!(clamped.details.chars().count(), MAX_DISCORD_FIELD_CHARS);
        assert!(clamped.details.ends_with("..."));
        s.map_active = true;
        let map = format_activity(&s, "Vice Beach", "Xbox Series X", false);
        assert_eq!(map.details, "Viewing Map — Vice Beach");

        // `game_state == 0` with an active player should not be misclassified as Main Menu.
        let mut s = base_snap();
        s.game_state = 0;
        let zero_state = format_activity(&s, "Vice Beach", "Xbox Series X", false);
        assert_eq!(zero_state.details, "Exploring Vice Beach");
    }

    #[test]
    fn set_activity_payload_omits_optional_large_image_when_unset() {
        let activity = Activity {
            details: "Exploring Vice Beach".to_owned(),
            state: "18:42".to_owned(),
            large_text: "Leonida • Xbox Series X".to_owned(),
        };
        let without_img = build_set_activity_payload(1234, 7, 1700000000, &activity, None);
        assert!(without_img.contains("\"cmd\":\"SET_ACTIVITY\""));
        assert!(without_img.contains("\"large_text\":\"Leonida • Xbox Series X\""));
        assert!(!without_img.contains("\"large_image\""));

        let with_img = build_set_activity_payload(1234, 8, 1700000000, &activity, Some("custom_logo"));
        assert!(with_img.contains("\"large_image\":\"custom_logo\""));
    }

    #[test]
    fn camera_pos_fallback_ignores_origin_and_nan() {
        note_camera_pos([0.0, 0.0, 0.0]);
        note_camera_pos([f32::NAN, 100.0, 10.0]);
        note_camera_pos([1988.5, 903.25, 12.0]);
        assert_eq!(read_camera_pos(), Some([1988.5, 903.25, 12.0]));
    }
}

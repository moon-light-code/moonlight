//! Rain fix (`LARP_RAIN_FIX=1`): wet weathers really rain.
//!
//! Ported from Enlil's rain fix (GPL-3.0-or-later), itself after KetcappDev's
//! Larp Universal Rain Fix (MIT, <https://github.com/KetcappDev/Larp-Universal-Rain-Fix>).
//! Only the rain is taken; Enlil's weather and time controls are not.
//!
//! Two parts, both on the title's thread after its dynamic weather update
//! (`Weather::update_dynamic`):
//!
//! - **Presets.** Each weather type names its kind (`[+0x30]`, a pointer to the
//!   kind's name hash) and its precipitation preset (`[+0x28]`, whose float at
//!   `+0x18` is how much it rains). The types the season cycle uses (17 on)
//!   point at regional presets that do not rain, so rain clouds come and
//!   nothing falls. Each wet kind is pointed at the game's own rainy preset of
//!   that kind (base types 7, 8, 10, 11 and 12). A loaded save rebuilds the
//!   table, so it is checked again every few seconds.
//! - **Falling rain.** While a wet weather is on, the rain effect's intensity
//!   override is set to that weather's rain (the blend of the two current
//!   types, at most 1). What was there before (normally -1, unused) goes back
//!   when the weather is dry or a mission or cutscene owns the weather.
//!
//! With the built-in weather fix (`LARP_WEATHER_FIX=1`) the tick runs from its
//! `update_dynamic` hook; otherwise this places its own detour there.
//!
//! The same tick reports the current weather and season under the F10
//! panel's title (`larp_hle::settings::set_world_line`): with the built-in
//! weather fix, with the rain fix, or with `LARP_WEATHER_STATUS=1` alone.

use std::sync::Mutex;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// The title these addresses were traced on (1.0.2.1, as Enlil's).
const IMAGE: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";

const WEATHER_TYPE_COUNT: usize = 0x0AB4_5E80;
const WEATHER_TYPES_PTR: usize = 0x0AB4_5EB8;
const PREV_TYPE_IDX: usize = 0x0AB4_6190;
const NEXT_TYPE_IDX: usize = 0x0AB4_6194;
const INTERP: usize = 0x0AB4_6198;
/// The rain particle effect's intensity: taken from here when 0 or more
/// (-1, the default: unused), else from a weather sample at the camera.
const RAIN_FX_OVERRIDE: usize = 0x09E6_FFD0;

/// A weather type's record.
const TYPE_STRIDE: usize = 0x38;
const TYPE_PRESET: usize = 0x28;
const TYPE_KIND: usize = 0x30;
const PRESET_RAIN: usize = 0x18;
/// The cycle's types start here; below are the base types (by their own name).
const FIRST_CYCLE_TYPE: usize = 17;
const MAX_TYPES: u32 = 512;
const RECHECK: Duration = Duration::from_secs(3);

struct Site {
    base: usize,
    on_mission_flag: usize,
    atmos_preset_mgr_ptr: usize,
    force_type_idx: usize,
    active_cycle_idx: usize,
    active_season_idx: usize,
}

/// How often the F10 line is made again.
const STATUS_EVERY: Duration = Duration::from_millis(250);

/// The seasons by rank (cycle * 2 + half), as the game's tables have them.
const SEASONS: [&str; 8] = ["Winter 1", "Winter 2", "Spring 1", "Spring 2", "Summer 1", "Summer 2", "Autumn 1", "Autumn 2"];

/// Weather names: the game keeps only the joaat hash of each (lowercase)
/// name; a type is named by its kind's hash, a base type by its own.
const NAMES: &[(&str, &str)] = &[
    ("extrasunny", "Extra sunny"), ("sunny", "Sunny"), ("clear", "Clear"), ("clearing", "Clearing"),
    ("haze", "Haze"), ("smog", "Smog"), ("misty", "Misty"), ("mist", "Mist"), ("fog", "Fog"), ("foggy", "Foggy"),
    ("scatteredclouds", "Scattered clouds"), ("scattered_clouds", "Scattered clouds"), ("clouds", "Clouds"), ("cloudy", "Cloudy"),
    ("overcast_light", "Light overcast"), ("overcast", "Overcast"), ("overcastdark", "Dark overcast"),
    ("windy", "Windy"), ("wind", "Wind"), ("dust", "Dust"), ("sandstorm", "Sandstorm"),
    ("drizzle", "Drizzle"), ("shower", "Shower"), ("showers", "Showers"), ("rain", "Rain"),
    ("heavyrain", "Heavy rain"), ("heavy_rain", "Heavy rain"), ("thunder", "Thunder"), ("storm", "Storm"),
    ("thunderstorm", "Thunderstorm"), ("thunder_storm", "Thunderstorm"), ("thunderlightning", "Thunder & lightning"),
    ("tropicalstorm", "Tropical storm"), ("tropical_storm", "Tropical storm"), ("hurricane", "Hurricane"),
    ("hail", "Hail"), ("frost", "Frost"), ("cold", "Cold"), ("snowlight", "Light snow"), ("light_snow", "Light snow"),
    ("snow", "Snow"), ("heavy_snow", "Heavy snow"), ("blizzard", "Blizzard"), ("xmas", "Christmas snow"),
    ("leaves", "Leaves"), ("heatwave", "Heat wave"), ("hot", "Hot"), ("halloween", "Halloween"), ("neutral", "Neutral"),
];

fn joaat(name: &str) -> u32 {
    let mut h: u32 = 0;
    for b in name.bytes() {
        h = h.wrapping_add(u32::from(b.to_ascii_lowercase()));
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15)
}

/// Kinds the game's cycle uses whose names are not known, by their hash, with
/// what they look like in game (seen with the F10 preview tool, build 1.0.2.1).
const SEEN_KINDS: &[(u32, &str)] = &[
    (0xF5A8_7B65, "Pastel sky"),    // sunny, thin clouds, pink-blue sky with a hint of violet (#17)
    (0xD978_B73F, "Partly cloudy"), // blue sky, many clouds, a light breeze (#28)
    (0xE772_2212, "Fair"),          // blue sky, some clouds (#32)
];

fn name_of_hash(hash: u32) -> Option<&'static str> {
    static BY_HASH: OnceLock<std::collections::HashMap<u32, &'static str>> = OnceLock::new();
    BY_HASH
        .get_or_init(|| {
            NAMES.iter().map(|&(key, shown)| (joaat(key), shown)).chain(SEEN_KINDS.iter().copied()).collect()
        })
        .get(&hash)
        .copied()
}

static SITE: OnceLock<Site> = OnceLock::new();
static ORIG_UPDATE_DYNAMIC: AtomicUsize = AtomicUsize::new(0);

#[derive(Default)]
struct State {
    /// The table the patches below belong to.
    table: usize,
    /// (type index, its own preset): what was replaced.
    patched: Vec<(usize, usize)>,
    /// Not this build's layout: nothing more is tried.
    refused: bool,
    last_check: Option<Instant>,
    /// What the falling rain override held before ours (`None`: not ours now).
    fx_saved: Option<f32>,
    fx_mine: f32,
    last_status: Option<Instant>,
    status: String,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn env_on(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| matches!(v.trim(), "1" | "on" | "true"))
}

fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    larp_hle::settings::rain_fix().unwrap_or_else(|| *ON.get_or_init(|| env_on("LARP_RAIN_FIX")))
}

/// Gives the presets this fix replaced back to their weather types (the F10
/// menu turned the fix off), while the table is still the one they belong to.
///
/// # Safety
/// On the title's thread, after its weather update.
unsafe fn restore_presets(site: &Site, state: &mut State) {
    if state.patched.is_empty() {
        return;
    }
    if let Some(types) = unsafe { Types::now(site.base) }
        && types.table == state.table
    {
        for &(i, own) in &state.patched {
            if let Some(r) = types.rec(i) {
                unsafe { put::<usize>(r + TYPE_PRESET, own) };
            }
        }
        tracing::info!(restored = state.patched.len(), "rain fix: off, the weather types have their own presets again");
    }
    state.patched.clear();
}

/// # Safety
/// `addr` must be readable for `T`.
unsafe fn get<T: Copy>(addr: usize) -> T {
    unsafe { (addr as *const T).read_unaligned() }
}

/// # Safety
/// `addr` must be writable for `T`.
unsafe fn put<T>(addr: usize, value: T) {
    unsafe { (addr as *mut T).write_unaligned(value) }
}

/// The base type that rains for a wet kind (its name hash), if it is one.
fn rainy_base(kind: u32) -> Option<usize> {
    Some(match kind {
        0x54A6_9840 => 8,  // rain -> rain
        0x7D71_0BF6 => 10, // heavyrain -> thunderstorm
        0xE726_79D5 => 12, // shower -> shower
        0x995C_7F44 => 7,  // drizzle -> drizzle
        0x7C1C_4A13 => 10, // thunderstorm -> thunderstorm
        0x6515_D1FA => 11, // tropicalstorm -> hurricane
        0xB677_829F => 8,  // thunder -> rain (the game's own thunder is dry)
        0x606D_FA69 => 10, // thunderlightning -> thunderstorm
        _ => return None,
    })
}

const MIN_PLAUSIBLE_PTR: usize = 0x1_0000;
/// Base weather types that carry working rain presets on build 1.0.2.1.
const RAINY_BASE_TYPES: [usize; 5] = [7, 8, 10, 11, 12];

fn plausible_ptr(addr: usize) -> bool {
    addr >= MIN_PLAUSIBLE_PTR
}

fn sanitize_interp(interp: f32) -> f32 {
    if interp.is_finite() { interp.clamp(0.0, 1.0) } else { 0.0 }
}

fn blend_rain(prev: f32, next_idx: i32, next: f32, interp: f32) -> f32 {
    if next_idx < 0 { prev } else { prev * (1.0 - interp) + next * interp }
}

struct Types {
    table: usize,
    count: usize,
}

impl Types {
    /// # Safety
    /// `base` is the mapped title.
    unsafe fn now(base: usize) -> Option<Self> {
        let table = unsafe { get::<usize>(base + WEATHER_TYPES_PTR) };
        let count = unsafe { get::<u32>(base + WEATHER_TYPE_COUNT) }.min(MAX_TYPES) as usize;
        (plausible_ptr(table) && count > FIRST_CYCLE_TYPE).then_some(Self { table, count })
    }

    fn rec(&self, idx: usize) -> Option<usize> {
        (idx < self.count).then(|| self.table + idx * TYPE_STRIDE)
    }

    /// # Safety
    /// The table is live.
    unsafe fn kind(&self, idx: usize) -> u32 {
        let Some(r) = self.rec(idx) else { return 0 };
        let named = unsafe { get::<usize>(r + TYPE_KIND) };
        if plausible_ptr(named) {
            return unsafe { get::<u32>(named) };
        }
        // The base types name no kind: by their own name hash.
        if idx < FIRST_CYCLE_TYPE { unsafe { get::<u32>(r) } } else { 0 }
    }

    /// # Safety
    /// The table is live.
    unsafe fn preset(&self, idx: usize) -> usize {
        self.rec(idx).map_or(0, |r| unsafe { get::<usize>(r + TYPE_PRESET) })
    }

    /// How much a type rains (-1 without a preset).
    ///
    /// # Safety
    /// The table is live.
    unsafe fn rain(&self, idx: usize) -> f32 {
        unsafe { preset_rain(self.preset(idx)) }
    }
}

/// # Safety
/// `preset` is 0 or a live preset.
unsafe fn preset_rain(preset: usize) -> f32 {
    if !plausible_ptr(preset) { -1.0 } else { unsafe { get::<f32>(preset + PRESET_RAIN) } }
}

/// Points each wet type that does not rain at the rainy preset of its kind.
///
/// # Safety
/// On the title's thread, after its weather update.
unsafe fn apply_presets(site: &Site, state: &mut State) {
    let Some(types) = (unsafe { Types::now(site.base) }) else { return };
    if types.table != state.table {
        // A new table (a loaded save): what was kept belongs to the old one.
        state.patched.clear();
        state.table = types.table;
    }
    // Validate all rainy base presets up front so a mismatched table never
    // leaves earlier records half-patched.
    for base_type in RAINY_BASE_TYPES {
        let want = unsafe { types.preset(base_type) };
        if !(unsafe { preset_rain(want) } > 0.0) {
            tracing::warn!(base_type, "rain fix: the base preset does not rain: not this build's layout, nothing changed");
            state.refused = true;
            return;
        }
    }
    let mut changed = 0;
    for i in 0..types.count {
        let Some(base_type) = rainy_base(unsafe { types.kind(i) }) else { continue };
        if unsafe { types.rain(i) } > 0.0 {
            continue;
        }
        let want = unsafe { types.preset(base_type) };
        let Some(r) = types.rec(i) else { continue };
        let prev = unsafe { get::<usize>(r + TYPE_PRESET) };
        if let Some(entry) = state.patched.iter_mut().find(|(idx, _)| *idx == i) {
            entry.1 = prev;
        } else {
            state.patched.push((i, prev));
        }
        unsafe { put::<usize>(r + TYPE_PRESET, want) };
        changed += 1;
    }
    if changed > 0 {
        tracing::info!(changed, "rain fix: rainy weather types given a precipitation preset that rains");
        println!("weather        rain fix: {changed} rainy weather types now rain");
    }
}

/// How wet the weather is now, 0 to 1: the blend of the two current types,
/// each 1 when it is a wet kind or its preset rains. `None` before the table
/// is loaded. For the longer rain (`weather::climate`).
///
/// # Safety
/// On the title's thread; `base` is the mapped title (1.0.2.1).
pub(crate) unsafe fn wet_level(base: usize) -> Option<f32> {
    let types = unsafe { Types::now(base) }?;
    let wet = |idx: i32| {
        usize::try_from(idx).ok().filter(|&i| i < types.count).map_or(0.0, |i| {
            let by_kind = rainy_base(unsafe { types.kind(i) }).is_some();
            if by_kind || unsafe { types.rain(i) } > 0.0 { 1.0 } else { 0.0 }
        })
    };
    let interp = sanitize_interp(unsafe { get::<f32>(base + INTERP) });
    let next_idx = unsafe { get::<i32>(base + NEXT_TYPE_IDX) };
    let prev = wet(unsafe { get::<i32>(base + PREV_TYPE_IDX) });
    let next = wet(next_idx);
    Some(blend_rain(prev, next_idx, next, interp))
}

/// What a weather type looks like, for the F10 weather type choices.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Look {
    Fog,
    Clouds,
    /// Sun, clear sky, light clouds.
    Dry,
    Wet,
    /// The game's own hurricane: left as it is.
    Hurricane,
    Other,
}

fn look_of_kind(kind: u32) -> Look {
    static LOOKS: OnceLock<std::collections::HashMap<u32, Look>> = OnceLock::new();
    let looks = LOOKS.get_or_init(|| {
        let mut m = std::collections::HashMap::new();
        for n in ["fog", "foggy", "mist", "misty"] {
            m.insert(joaat(n), Look::Fog);
        }
        for n in ["clouds", "cloudy", "overcast", "overcast_light", "overcastdark"] {
            m.insert(joaat(n), Look::Clouds);
        }
        for n in ["extrasunny", "sunny", "clear", "clearing", "scatteredclouds", "scattered_clouds"] {
            m.insert(joaat(n), Look::Dry);
        }
        // Fair weather with some clouds: the clouds choice leaves them.
        for &(hash, _) in SEEN_KINDS {
            m.insert(hash, Look::Dry);
        }
        m.insert(joaat("hurricane"), Look::Hurricane);
        m
    });
    if rainy_base(kind).is_some() {
        return Look::Wet;
    }
    looks.get(&kind).copied().unwrap_or(Look::Other)
}

/// The two weathers on now (where the weather comes from and goes to) and
/// their looks. `None` before the table is loaded.
///
/// # Safety
/// As [`wet_level`].
pub(crate) unsafe fn current_looks(base: usize) -> Option<[(i32, Look); 2]> {
    let types = unsafe { Types::now(base) }?;
    let look = |idx: i32| {
        usize::try_from(idx).ok().filter(|&i| i < types.count).map_or(Look::Other, |i| {
            let kind = unsafe { types.kind(i) };
            let look = look_of_kind(kind);
            if look == Look::Other && name_of_hash(kind).is_none() {
                note_unknown(i, kind, unsafe { types.rain(i) });
            }
            look
        })
    };
    let prev = unsafe { get::<i32>(base + PREV_TYPE_IDX) };
    let next = unsafe { get::<i32>(base + NEXT_TYPE_IDX) };
    Some([(prev, look(prev)), (next, look(next))])
}

/// Logs a weather type whose kind has no known name, once per type: the hash
/// is what a name for it can be found from.
fn note_unknown(idx: usize, kind: u32, rain: f32) {
    static SEEN: Mutex<Vec<usize>> = Mutex::new(Vec::new());
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if !seen.contains(&idx) {
        seen.push(idx);
        tracing::info!("weather: type #{idx} has a kind with no known name: {kind:#010x} (rain {rain:.2})");
    }
}

/// One weather type per kind the cycle uses (types 17 on), the kinds without
/// a known name first: (type, kind hash, name). For the F10 preview tool.
///
/// # Safety
/// As [`wet_level`].
pub(crate) unsafe fn kinds_to_preview(base: usize) -> Vec<(usize, u32, Option<&'static str>)> {
    let Some(types) = (unsafe { Types::now(base) }) else { return Vec::new() };
    let mut out: Vec<(usize, u32, Option<&'static str>)> = Vec::new();
    for i in FIRST_CYCLE_TYPE..types.count {
        let kind = unsafe { types.kind(i) };
        if kind != 0 && !out.iter().any(|&(_, k, _)| k == kind) {
            out.push((i, kind, name_of_hash(kind)));
        }
    }
    out.sort_by_key(|&(i, _, name)| (name.is_some(), i));
    out
}

/// How many weather types the table has now (0 before it is loaded).
///
/// # Safety
/// As [`wet_level`].
pub(crate) unsafe fn type_count(base: usize) -> usize {
    unsafe { Types::now(base) }.map_or(0, |t| t.count)
}

/// Puts `to` in place of the current weather `slot` (0: where it comes from,
/// 1: where it goes), as the title itself does for a script's override.
///
/// # Safety
/// As [`wet_level`]; right after the title's weather update.
pub(crate) unsafe fn replace_current(base: usize, slot: usize, to: usize) {
    let addr = base + if slot == 0 { PREV_TYPE_IDX } else { NEXT_TYPE_IDX };
    unsafe { put::<i32>(addr, to as i32) };
}

/// The base weather type of this name (`"hurricane"`), by its own name hash.
///
/// # Safety
/// As [`wet_level`].
pub(crate) unsafe fn base_type_named(base: usize, name: &str) -> Option<usize> {
    let types = unsafe { Types::now(base) }?;
    let want = joaat(name);
    (0..FIRST_CYCLE_TYPE.min(types.count)).find(|&i| unsafe { types.kind(i) } == want)
}

/// How heavy the schedule's rain falls now (0 to 1), `None` when it is dry
/// or a mission or script sets the weather.
///
/// # Safety
/// On the title's thread, after its weather update.
unsafe fn rain_now(site: &Site) -> Option<f32> {
    let mission = unsafe { get::<u8>(site.base + site.on_mission_flag) } != 0 || {
        let mgr = unsafe { get::<usize>(site.base + site.atmos_preset_mgr_ptr) };
        mgr != 0 && unsafe { get::<u32>(mgr + 4) } > 0
    };
    match (mission, unsafe { Types::now(site.base) }) {
        (false, Some(types)) => {
            let interp = sanitize_interp(unsafe { get::<f32>(site.base + INTERP) });
            let rain_of = |idx: i32| {
                usize::try_from(idx).map_or(0.0, |i| {
                    let r = unsafe { types.rain(i) };
                    if r.is_finite() { r.max(0.0) } else { 0.0 }
                })
            };
            let next_idx = unsafe { get::<i32>(site.base + NEXT_TYPE_IDX) };
            let prev = rain_of(unsafe { get::<i32>(site.base + PREV_TYPE_IDX) });
            let next = rain_of(next_idx);
            let wet = blend_rain(prev, next_idx, next, interp);
            (wet > 0.0).then(|| wet.min(1.0))
        }
        _ => None,
    }
}

/// The rain effect follows the wet weather, or is left to the game.
///
/// # Safety
/// On the title's thread, after its weather update.
unsafe fn falling_rain(site: &Site, state: &mut State) {
    let fx = site.base + RAIN_FX_OVERRIDE;
    let want = unsafe { rain_now(site) };
    let now = unsafe { get::<f32>(fx) };
    match (want, state.fx_saved) {
        (Some(w), None) => {
            state.fx_saved = Some(now);
            state.fx_mine = w;
            unsafe { put::<f32>(fx, w) };
            tracing::info!(intensity = w, was = now, "rain fix: falling rain on");
        }
        (Some(w), Some(_)) => {
            // Changed by the game meanwhile: that is what goes back.
            if now != state.fx_mine {
                state.fx_saved = Some(now);
            }
            state.fx_mine = w;
            unsafe { put::<f32>(fx, w) };
        }
        (None, Some(saved)) => {
            if now == state.fx_mine {
                unsafe { put::<f32>(fx, saved) };
            }
            state.fx_saved = None;
            tracing::info!("rain fix: falling rain back to the game's own");
        }
        (None, None) => {}
    }
}

/// Re-checks presets right away and drops saved rain override state after a save load.
pub(crate) fn on_load() {
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(state) = guard.as_mut() {
        state.last_check = None;
        state.fx_saved = None;
        state.last_status = None;
    }
}

/// Applies the rain fix (presets and falling rain), without updating the F10 status line.
pub(crate) fn tick_rain() {
    let Some(site) = SITE.get() else { return };
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let state = guard.get_or_insert_with(State::default);
    let now = Instant::now();
    let rain = enabled();
    if rain && !state.refused {
        if state.last_check.is_none_or(|t| now.saturating_duration_since(t) >= RECHECK) {
            state.last_check = Some(now);
            // SAFETY: the title's thread, after its weather update; this build's addresses.
            unsafe { apply_presets(site, state) };
        }
        if !state.refused {
            // SAFETY: as above.
            unsafe { falling_rain(site, state) };
        }
    }
    if !rain {
        // Turned off in F10: the game's own presets and falling rain again.
        // SAFETY: as above.
        unsafe {
            restore_presets(site, state);
            if state.fx_saved.is_some() {
                let fx = site.base + RAIN_FX_OVERRIDE;
                if get::<f32>(fx) == state.fx_mine {
                    put::<f32>(fx, state.fx_saved.unwrap_or(-1.0));
                }
                state.fx_saved = None;
            }
        }
        state.last_check = None;
    }
}

/// Refreshes the F10 world status line (at most every `STATUS_EVERY`).
pub(crate) fn refresh_status() {
    let Some(site) = SITE.get() else { return };
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let state = guard.get_or_insert_with(State::default);
    let now = Instant::now();
    let rain = enabled();
    if state.last_status.is_none_or(|t| now.saturating_duration_since(t) >= STATUS_EVERY) {
        state.last_status = Some(now);
        // SAFETY: as above.
        let line = unsafe { status_line(site, state, rain) };
        if line != state.status {
            if season_of(&line) != season_of(&state.status) {
                if let Some(season) = season_of(&line) {
                    tracing::info!("weather: season now {season}");
                }
            }
            state.status = line.clone();
            larp_hle::settings::set_world_line(line);
        }
    }
}

/// After the title's dynamic weather update, on its thread. Nothing without
/// [`install`].
pub fn tick() {
    tick_rain();
    refresh_status();
}

/// The season named in a status line, if any.
fn season_of(line: &str) -> Option<&str> {
    let at = line.find("Season: ")? + "Season: ".len();
    let rest = line[at..].split('\n').next().unwrap_or_default();
    Some(rest.split("   ").next().unwrap_or_default())
}

/// What the F10 panel shows: the weather now (and where it is going), the
/// season, and the rain fix's falling rain.
///
/// # Safety
/// On the title's thread, after its weather update.
unsafe fn status_line(site: &Site, state: &State, rain: bool) -> String {
    let Some(types) = (unsafe { Types::now(site.base) }) else {
        return "Weather: waiting for the world (load a save)".to_owned();
    };
    let name = |idx: i32| -> String {
        match usize::try_from(idx) {
            Ok(i) if i < types.count => {
                name_of_hash(unsafe { types.kind(i) }).map_or_else(|| format!("#{i}"), str::to_owned)
            }
            _ => "none".to_owned(),
        }
    };
    let prev = unsafe { get::<i32>(site.base + PREV_TYPE_IDX) };
    let next = unsafe { get::<i32>(site.base + NEXT_TYPE_IDX) };
    let interp = sanitize_interp(unsafe { get::<f32>(site.base + INTERP) });
    let forced = unsafe { get::<i32>(site.base + site.force_type_idx) };
    let mut line = if prev == next || next < 0 || interp >= 0.995 {
        format!("Weather: {}", name(if interp >= 0.995 && next >= 0 { next } else { prev }))
    } else {
        format!("Weather: {} -> {} {:.0}%", name(prev), name(next), interp * 100.0)
    };
    if forced >= 0 {
        line.push_str(&format!(" (held: {})", name(forced)));
    }
    let cycle = unsafe { get::<u32>(site.base + site.active_cycle_idx) };
    let half = unsafe { get::<u32>(site.base + site.active_season_idx) };
    let rank = cycle.saturating_mul(2).saturating_add(half) as usize;
    let season = SEASONS.get(rank).map_or_else(|| format!("rank {rank}"), |s| (*s).to_owned());
    line.push_str(&format!("   Season: {season}"));
    // Second line: the fix's version, the rain fix, and the F10 extras.
    let mut second = crate::weather::fix_version().map(str::to_owned).unwrap_or_default();
    if rain {
        let fix = match state.fx_saved {
            Some(_) => format!("Rain fix: falling {:.2}", state.fx_mine),
            None if state.refused => "Rain fix: not this build".to_owned(),
            None => "Rain fix: dry".to_owned(),
        };
        if !second.is_empty() {
            second.push_str("   ");
        }
        second.push_str(&fix);
    }
    second.push_str(&crate::weather::fix_extras());
    let mut out = pack(&line);
    let rest = pack(second.trim_start());
    if !rest.is_empty() {
        out.push('\n');
        out.push_str(&rest);
    }
    out
}

/// The F10 panel's width for the weather line, in characters.
const LINE_WIDTH: usize = 72;

/// Breaks `text` ("a   b   c") into lines of at most [`LINE_WIDTH`] characters at
/// its three-space gaps, so the F10 panel shows every part instead of cutting the
/// end off.
fn pack(text: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    for part in text.split("   ").filter(|p| !p.is_empty()) {
        match lines.last_mut() {
            Some(last) if last.chars().count() + 3 + part.chars().count() <= LINE_WIDTH => {
                last.push_str("   ");
                last.push_str(part);
            }
            _ => lines.push(part.to_owned()),
        }
    }
    lines.join("\n")
}

extern "system" fn hook_update_dynamic() {
    // SAFETY: the original, saved by the detour before it was enabled.
    let orig: extern "system" fn() = unsafe { std::mem::transmute(ORIG_UPDATE_DYNAMIC.load(Ordering::Acquire)) };
    orig();
    tick();
}

/// Whether `install` armed the rain fix (or status reporting) for build 1.0.2.1.
pub fn installed() -> bool {
    SITE.get().is_some()
}

/// Whether `blake3_hex` matches the supported 1.0.2.1 executable for hardcoded offsets.
pub(crate) fn is_target_build(blake3_hex: &str) -> bool {
    blake3_hex == IMAGE
}

/// Arms the rain fix for the mapped title at `base` when `LARP_RAIN_FIX=1`.
/// With the built-in weather fix installed (`weather_hooked`) its hook calls
/// [`tick`]; otherwise this detours the weather update itself. Call before
/// the title runs, after `weather::install`.
pub fn install(blake3_hex: &str, base: usize, weather_hooked: bool) {
    let rain = enabled();
    if !rain && !weather_hooked && !env_on("LARP_WEATHER_STATUS") {
        return;
    }
    if blake3_hex != IMAGE {
        if rain {
            tracing::warn!("rain fix: not this game build (1.0.2.1 only); left out");
            println!("weather        rain fix left out: not game 1.0.2.1");
        }
        return;
    }
    let Some(w) = larp_game::hooks::hooks(blake3_hex).and_then(|h| h.weather) else {
        tracing::warn!("rain fix: no weather table for this build; left out");
        return;
    };
    let site = Site {
        base,
        on_mission_flag: w.globals.on_mission_flag,
        atmos_preset_mgr_ptr: w.globals.atmos_preset_mgr_ptr,
        force_type_idx: w.globals.force_type_idx,
        active_cycle_idx: w.globals.active_cycle_idx,
        active_season_idx: w.globals.active_season_idx,
    };
    if !weather_hooked {
        let f = w.update_dynamic;
        let target = base + f.rva;
        // SAFETY: the table is for this exact image, mapped at `base`, and no
        // title code runs yet.
        let entry = unsafe { core::slice::from_raw_parts(target as *const u8, f.entry.len()) };
        if entry != f.entry {
            tracing::warn!("rain fix: the weather update is not this build's shape; left out");
            return;
        }
        // SAFETY: as above; the hook calls the saved original.
        if let Err(e) = unsafe {
            larp_loader::detour(target, f.entry, f.rip_relative, hook_update_dynamic as *const () as usize, &ORIG_UPDATE_DYNAMIC)
        } {
            tracing::warn!("rain fix: the weather update was not hooked: {e}; left out");
            return;
        }
    }
    let _ = SITE.set(site);
    if rain {
        tracing::info!(own_hook = !weather_hooked, "rain fix: armed");
        println!("weather        rain fix on (wet weathers rain)");
    }
    tracing::info!(own_hook = !weather_hooked, "weather: current weather and season shown in F10");
}

#[cfg(test)]
mod tests {
    use super::{LINE_WIDTH, Look, blend_rain, joaat, look_of_kind, name_of_hash, pack, rainy_base, sanitize_interp, season_of};

    #[test]
    fn interp_and_missing_next_type_preserve_rain() {
        assert_eq!(sanitize_interp(f32::NAN), 0.0);
        assert_eq!(sanitize_interp(1.5), 1.0);
        assert_eq!(sanitize_interp(-0.2), 0.0);
        assert_eq!(blend_rain(0.75, -1, 0.0, 1.0), 0.75);
        assert_eq!(blend_rain(0.75, 8, 0.25, 0.5), 0.5);
    }

    #[test]
    fn names_come_from_their_hashes() {
        assert_eq!(joaat("sunny"), 0x614A_1F91);
        assert_eq!(joaat("rain"), 0x54A6_9840);
        assert_eq!(name_of_hash(0x7C1C_4A13), Some("Thunderstorm"));
        // Seen in 1.0.2.1's cycle types.
        assert_eq!(name_of_hash(0x7E85_4040), Some("Scattered clouds"));
        assert_eq!(name_of_hash(0x2547_E9AC), Some("Mist"));
        assert_eq!(name_of_hash(0xF5A8_7B65), Some("Pastel sky"), "named from the F10 preview");
    }

    #[test]
    fn the_season_is_read_back_from_a_line() {
        assert_eq!(season_of("Weather: Rain   Season: Spring 1   Rain fix: dry"), Some("Spring 1"));
        assert_eq!(season_of("Weather: Sunny   Season: Winter 2"), Some("Winter 2"));
        assert_eq!(season_of("Weather: waiting"), None);
    }

    #[test]
    fn every_wet_kind_has_a_rainy_base_type() {
        for kind in [0x54A6_9840, 0x7D71_0BF6, 0xE726_79D5, 0x995C_7F44, 0x7C1C_4A13, 0x6515_D1FA, 0xB677_829F, 0x606D_FA69] {
            assert!(rainy_base(kind).is_some_and(|b| (7..=12).contains(&b) && b != 9), "{kind:#x}");
        }
        assert_eq!(rainy_base(0x614A_1F91), None); // Sunny
    }

    #[test]
    fn long_weather_lines_wrap_at_the_gaps() {
        let text = "FloridaWeatherFix v5.0   Rain fix: falling 0.60   Rain x2   Day 150% Night 100%   Fog none   Clouds less   Wet rain all day   Hurricanes on";
        let packed = pack(text);
        assert!(packed.lines().all(|l| l.chars().count() <= LINE_WIDTH), "{packed}");
        assert_eq!(packed.replace('\n', "   "), text, "nothing lost");
        assert_eq!(pack("Weather: Clear   Season: Winter 2"), "Weather: Clear   Season: Winter 2");
        assert_eq!(season_of(&pack("Weather: Partly cloudy -> Thunderstorm 45% (held: Hurricane)   Season: Autumn 1")), Some("Autumn 1"));
    }

    #[test]
    fn weather_kinds_have_their_looks() {
        assert_eq!(look_of_kind(joaat("fog")), Look::Fog);
        assert_eq!(look_of_kind(joaat("misty")), Look::Fog);
        assert_eq!(look_of_kind(joaat("overcastdark")), Look::Clouds);
        assert_eq!(look_of_kind(joaat("extrasunny")), Look::Dry);
        assert_eq!(look_of_kind(joaat("thunder")), Look::Wet);
        assert_eq!(look_of_kind(joaat("hurricane")), Look::Hurricane);
        assert_eq!(look_of_kind(0xD978_B73F), Look::Dry);
        assert_eq!(name_of_hash(0xE772_2212), Some("Fair"));
    }
}

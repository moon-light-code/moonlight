//! FloridaWeatherFix extras from the F10 menu, on the title's thread after its
//! dynamic weather update (`hook_update_dynamic`):
//!
//! - **Day and night length.** The title's clock lasts a game minute for
//!   `ms per game minute / (time-of-day scale * minute scale)` (0x1410344A0).
//!   The minute scale (a float at 0x147F028E0) is set to 1 when a session
//!   starts and nothing else writes it, nor does the weather save hold it.
//!   Here it follows the menu: 1/1.5 for a day half as long again.
//! - **Longer rain.** The dynamic weather is read at the clock plus the
//!   weather time offset. While it is wet, in quiet free roam, the offset is
//!   pulled back so the schedule runs slower (x2: at half speed); while dry
//!   it runs half as fast again until it has caught up. The save always gets
//!   the title's own offset ([`before_save`]), never ours.
//! - **Hurricanes.** On some days of the wet season (rank 5 rarely, rank 6
//!   more often), a hurricane is brought in for a few hours with the title's
//!   own overtime weather (as a script would), and handed back to the
//!   schedule after. Missions and scripts keep their own weather.
//! - **Weather types.** Right after the title's update has picked the two
//!   current weathers, fog and clouds can give way to a clear sky, and in the
//!   wet season dry spells to showers ([`remap_types`]), the way the title
//!   itself puts a script's override there. "Less" and "more" go by the day:
//!   the same weather type keeps or loses its look for the whole in-game day.

use std::sync::Mutex;

use super::{
    At, DateTime, SeasonDayState, WeatherEvalOut, add_shifted_offset, clock_is_valid, get, get_active_preset_count,
    get_f32_atomic, put, put_f32_atomic,
};
use crate::rain::Look;

/// Shown in the F10 weather line.
pub(super) const VERSION: &str = "FloridaWeatherFix v6.0";

/// The clock's minute scale (1: as the title).
const MINUTE_SCALE: usize = 0x07F0_28E0;
/// The day for the day length: 06:00 to 20:00.
const DAY_HOURS: std::ops::Range<i32> = 6..20;

/// How far back the longer rain may hold the weather schedule.
const MAX_DRIFT_SEC: f32 = 4.0 * 3600.0;
/// While dry, how much faster the schedule runs until it has caught up.
const CATCH_UP: f32 = 0.5;
/// Mostly wet: the blend of the two current weathers at least this wet.
const WET_FROM: f32 = 0.5;
/// A clock step longer than this (sleeping, a cutscene, loading) is not
/// counted for the longer rain.
const MAX_STEP_SEC: i32 = 600;

/// Seconds the hurricane takes to come in and to go.
const HURRICANE_FADE_SEC: f32 = 60.0;

#[derive(Default)]
struct Climate {
    /// The minute scale this wrote last (`None`: the title's own).
    scale_mine: Option<f32>,
    last_clock: Option<DateTime>,
    /// How far the weather schedule is held back, in game seconds.
    drift_sec: f32,
    /// The title's own weather time offset (fraction of a day).
    own_offset: Option<f32>,
    /// What this wrote there last.
    offset_mine: Option<f32>,
    /// Non-zero while a weather-clock save hook is serializing `own_offset`.
    save_depth: u32,
    /// The hurricane on now (its weather type), and the day it is for.
    hurricane: Option<(i32, i32)>,
    hurricane_missing_warned: bool,
    /// The preview tool: its list (type, kind, name), where it is, the type it
    /// shows, and the count of F10 changes it has followed.
    preview_list: Vec<(usize, u32, Option<&'static str>)>,
    preview_at: usize,
    preview: Option<i32>,
    preview_steps: Option<u8>,
}

static CLIMATE: Mutex<Option<Climate>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut Climate) -> R) -> R {
    let mut guard = CLIMATE.lock().unwrap_or_else(|e| e.into_inner());
    f(guard.get_or_insert_with(Climate::default))
}

/// What the free roam is doing now (from `hook_update_dynamic`).
pub(super) struct Now {
    pub clk: DateTime,
    /// No mission, cutscene preset, script weather, lock or freeze.
    pub quiet: bool,
    /// A mission or a cutscene preset owns the weather.
    pub mission: bool,
    pub force_type: i32,
    /// The weather an overtime change is going to (-1: none).
    pub over_type: i32,
    pub cur_rank: i32,
}

/// Whether `force_type` is held by this module, a hurricane or the preview tool
/// (the watchdog leaves it: each lets itself go).
pub(super) fn holds(force_type: i32) -> bool {
    force_type >= 0
        && with(|c| c.hurricane.is_some_and(|(ty, _)| ty == force_type) || c.preview == Some(force_type))
}

/// The F10 line's part for these options (empty when all are as the game).
pub(super) fn status() -> String {
    let (day, night) = larp_hle::settings::day_night_length();
    let length = larp_hle::settings::rain_length();
    let mut out = String::new();
    if length > 1.0 {
        out.push_str(&format!("   Rain x{}", trim(length)));
    }
    if (day - 1.0).abs() > 0.001 || (night - 1.0).abs() > 0.001 {
        out.push_str(&format!("   Day {:.0}% Night {:.0}%", day * 100.0, night * 100.0));
    }
    let (fog, clouds, wet) = larp_hle::settings::weather_types();
    let level = |v: u8, a: &'static str, b: &'static str| match v {
        1 => a,
        2 => b,
        _ => "",
    };
    for (name, v, a, b) in [("Fog", fog, "less", "none"), ("Clouds", clouds, "less", "none"), ("Wet rain", wet, "more", "all day")] {
        let l = level(v, a, b);
        if !l.is_empty() {
            out.push_str(&format!("   {name} {l}"));
        }
    }
    let allowed = larp_hle::settings::seasons_allowed();
    if allowed != 0xFF && allowed != 0 {
        const NAMES: [&str; 8] = ["Winter 1", "Winter 2", "Spring 1", "Spring 2", "Summer 1", "Summer 2", "Autumn 1", "Autumn 2"];
        let off: Vec<&str> = (0..8).filter(|r| allowed & (1 << r) == 0).map(|r| NAMES[r]).collect();
        out.push_str(&format!("   Off: {}", off.join(", ")));
    }
    if larp_hle::settings::hurricanes() {
        out.push_str(if with(|c| c.hurricane.is_some()) { "   Hurricane!" } else { "   Hurricanes on" });
    }
    with(|c| {
        if let Some(ty) = c.preview
            && let Some(&(_, kind, name)) = c.preview_list.get(c.preview_at)
        {
            out.push_str(&format!(
                "   Preview {}/{}: #{ty} {}",
                c.preview_at + 1,
                c.preview_list.len(),
                name.map_or_else(|| format!("kind {kind:#010x}"), str::to_owned)
            ));
        }
    });
    out
}

fn trim(v: f32) -> String {
    let s = format!("{v:.1}");
    s.strip_suffix(".0").map_or(s.clone(), str::to_owned)
}

/// After the title's dynamic weather update, on its thread.
///
/// # Safety
/// The weather tables are loaded and `now.clk` is valid.
pub(super) unsafe fn tick(t: &At, now: &Now) {
    // A save (which may run on another thread) has the title's own offset in
    // place until it ends: leave everything be until it is done. `longer_rain`
    // checks again under the lock, so a save starting right now is safe too.
    if with(|c| c.save_depth) > 0 {
        return;
    }
    unsafe {
        day_night(t, now);
        longer_rain(t, now);
        preview(t, now);
        hurricanes(t, now);
    }
}

/// The F10 preview tool: each change shows the next weather kind, held as a
/// script would; off (or a mission) gives the weather back to the schedule.
unsafe fn preview(t: &At, now: &Now) {
    let (on, steps) = larp_hle::settings::weather_preview();
    let mut show: Option<(i32, usize, usize, u32, Option<&'static str>)> = None;
    let mut release = false;
    with(|c| {
        if !on || now.mission {
            if c.preview.take().is_some() {
                release = !now.mission;
                tracing::info!("weather: preview off");
            }
            c.preview_steps = Some(steps);
            return;
        }
        // A choice left on from an earlier session (read from settings.ini) does
        // not start the preview: only a change in this one does.
        if c.preview_steps.is_none() {
            c.preview_steps = Some(steps);
            return;
        }
        if c.preview_steps == Some(steps) && c.preview.is_some() {
            return;
        }
        let first = c.preview.is_none();
        c.preview_steps = Some(steps);
        if c.preview_list.is_empty() || first {
            c.preview_list = unsafe { crate::rain::kinds_to_preview(t.base) };
            c.preview_at = 0;
        } else {
            c.preview_at = (c.preview_at + 1) % c.preview_list.len();
        }
        if let Some(&(ty, kind, name)) = c.preview_list.get(c.preview_at) {
            c.preview = Some(ty as i32);
            show = Some((ty as i32, c.preview_at + 1, c.preview_list.len(), kind, name));
        }
    });
    unsafe {
        if let Some((ty, at, of, kind, name)) = show {
            t.lock_mutex();
            t.start_overtime_weather(ty as u32, 1.0, 1);
            t.unlock_mutex();
            tracing::info!(
                "weather: preview {at}/{of}: type #{ty}, kind {kind:#010x} ({}), {} types in all",
                name.unwrap_or("no known name"),
                crate::rain::type_count(t.base)
            );
        }
        if release {
            back_to_schedule(t, &now.clk, 5.0);
        }
    }
}

/// Hands the weather back to the schedule: an overtime change to what it
/// has now, over `fade_sec`, then the schedule again.
///
/// # Safety
/// On the title's thread, after its weather update.
unsafe fn back_to_schedule(t: &At, clk: &DateTime, fade_sec: f32) -> u32 {
    unsafe {
        let g = &t.w.globals;
        let mut probe = *clk;
        add_shifted_offset(t, &mut probe, get::<i32>(t.g(g.day_offset)), get_f32_atomic(t.g(g.time_offset)));
        let mut sd = SeasonDayState::default();
        let mut out = WeatherEvalOut::default();
        t.eval_dynamic_at_date(&mut probe, &mut sd, &mut out);
        t.lock_mutex();
        t.start_overtime_weather(out.next_type, fade_sec, 0);
        t.unlock_mutex();
        out.next_type
    }
}

/// The minute scale for the day or night length.
unsafe fn day_night(t: &At, now: &Now) {
    if !t.is_1021 {
        return;
    }
    let (day, night) = larp_hle::settings::day_night_length();
    let length = if DAY_HOURS.contains(&now.clk.hour) { day } else { night };
    let want = 1.0 / length.clamp(0.25, 10.0);
    let addr = t.g(MINUTE_SCALE);
    let cur = unsafe { get::<f32>(addr) };
    with(|c| {
        // Only over the title's 1 or our own value: anything else is not ours to change.
        let ours = c.scale_mine.is_some_and(|m| m.to_bits() == cur.to_bits());
        if !(ours || cur == 1.0) {
            c.scale_mine = None;
            return;
        }
        if (want - 1.0).abs() < 1e-6 {
            if ours {
                unsafe { put::<f32>(addr, 1.0) };
                tracing::info!("time: day and night as the game");
            }
            c.scale_mine = None;
        } else if cur.to_bits() != want.to_bits() {
            unsafe { put::<f32>(addr, want) };
            if c.scale_mine.is_none() {
                tracing::info!(day, night, "time: day and night length set");
            }
            c.scale_mine = Some(want);
        }
    });
}

/// Holds the weather schedule back while it is wet (see the module's notes).
unsafe fn longer_rain(t: &At, now: &Now) {
    let g = &t.w.globals;
    let addr = t.g(g.time_offset);
    let length = larp_hle::settings::rain_length();
    let wet = unsafe { crate::rain::wet_level(t.base) }.unwrap_or(0.0);
    with(|c| {
        if c.save_depth > 0 {
            return;
        }
        let cur = unsafe { get_f32_atomic(addr) };
        // Anything other than our last value is the title's (or a script's): take it
        // as the schedule's own, and start over from there.
        if c.offset_mine.is_none_or(|m| m.to_bits() != cur.to_bits()) {
            if c.drift_sec > 0.0 {
                tracing::debug!("weather: longer rain: the time offset was set elsewhere; starting over");
            }
            c.own_offset = Some(cur);
            c.offset_mine = None;
            c.drift_sec = 0.0;
        }
        let step = c.last_clock.map_or(0, |last| unsafe { t.diff_seconds(&last, &now.clk) });
        c.last_clock = Some(now.clk);
        if !(1..=MAX_STEP_SEC).contains(&step) || !now.quiet {
            return;
        }
        let step = step as f32;
        let before = c.drift_sec;
        if length > 1.0 && wet >= WET_FROM {
            c.drift_sec = (c.drift_sec + step * (1.0 - 1.0 / length)).min(MAX_DRIFT_SEC);
        } else if c.drift_sec > 0.0 && wet < WET_FROM {
            c.drift_sec = (c.drift_sec - step * CATCH_UP).max(0.0);
        }
        if c.drift_sec == before {
            return;
        }
        let own = c.own_offset.unwrap_or(cur);
        let want = own - c.drift_sec / 86_400.0;
        unsafe { put_f32_atomic(addr, want) };
        c.offset_mine = Some(want);
        if before == 0.0 {
            tracing::info!(length, "weather: longer rain: holding the rain");
        } else if c.drift_sec == 0.0 {
            tracing::info!("weather: longer rain: the schedule has caught up");
        }
    });
}

/// Before the title writes the weather clock into a save: its own time offset
/// goes in, not ours. Returns what to put back after.
///
/// # Safety
/// Safe across concurrent title/save threads via [`CLIMATE`] and atomic `time_offset` access.
pub(super) unsafe fn before_save(t: &At) -> Option<f32> {
    let addr = t.g(t.w.globals.time_offset);
    with(|c| {
        c.save_depth = c.save_depth.saturating_add(1);
        if c.save_depth != 1 {
            return None;
        }
        let mine = c.offset_mine?;
        let own = c.own_offset?;
        let cur = unsafe { get_f32_atomic(addr) };
        (cur.to_bits() == mine.to_bits()).then(|| {
            unsafe { put_f32_atomic(addr, own) };
            mine
        })
    })
}

/// After the save: ours back (from [`before_save`]).
///
/// # Safety
/// As [`before_save`].
pub(super) unsafe fn after_save(t: &At, mine: Option<f32>) {
    let addr = t.g(t.w.globals.time_offset);
    with(|c| {
        c.save_depth = c.save_depth.saturating_sub(1);
        if c.save_depth != 0 {
            return;
        }
        let Some(mine) = mine else { return };
        if let (Some(active), Some(own)) = (c.offset_mine, c.own_offset)
            && active.to_bits() == mine.to_bits()
            && unsafe { get_f32_atomic(addr) }.to_bits() == own.to_bits()
        {
            unsafe { put_f32_atomic(addr, mine) };
        }
    });
}

/// A save was loaded: its offset and weather are the title's own.
pub(super) fn on_load() {
    with(|c| {
        // `scale_mine` stays: the minute scale is not in the save, ours lives on.
        c.offset_mine = None;
        c.own_offset = None;
        c.drift_sec = 0.0;
        c.last_clock = None;
        c.hurricane = None;
        c.preview = None;
        c.preview_list.clear();
    });
}

/// A coin for "less" and "more": the same for one weather type all day.
fn coin(day: i32, ty: i32, salt: u64) -> bool {
    let mut x = (day as u64) << 32 ^ (ty as u32 as u64) ^ salt;
    x = (x ^ (x >> 33)).wrapping_mul(0xFF51_AFD7_ED55_8CCD);
    x = (x ^ (x >> 33)).wrapping_mul(0xC4CE_B9FE_1A85_EC53);
    (x ^ (x >> 33)) & 1 == 1
}

/// What the F10 weather type choices make of a weather of look `look` (type
/// `ty`) on `day` in season `rank`: the base type to show instead, if any.
fn replacement(look: Look, ty: i32, day: i32, rank: i32, (fog, clouds, wet): (u8, u8, u8)) -> Option<&'static str> {
    let gone = |level: u8, salt| level == 2 || (level == 1 && coin(day, ty, salt));
    let look_now = match look {
        Look::Fog if gone(fog, 0xF06) => Look::Dry,
        Look::Clouds if gone(clouds, 0xC10D) => Look::Dry,
        other => other,
    };
    // Every weather that does not rain, whatever its kind (the wet season's own
    // kinds are not all known by name).
    // Never a hurricane the game's own schedule brings.
    let wet_season = rank == 5 || rank == 6;
    if wet_season && !matches!(look_now, Look::Wet | Look::Hurricane) && gone(wet, 0x5A1) {
        return Some("shower");
    }
    (look_now != look).then_some("clear")
}

/// Right after the title's weather update (before the rain fix reads it):
/// puts the F10 weather type choices on the two current weathers, in quiet
/// free roam only.
///
/// # Safety
/// On the title's thread, right after its dynamic weather update.
pub(super) unsafe fn remap_types(t: &At) {
    let choices = larp_hle::settings::weather_types();
    if choices == (0, 0, 0) {
        return;
    }
    unsafe {
        let g = &t.w.globals;
        let clk = get::<DateTime>(t.g(g.clock));
        let quiet = clock_is_valid(&clk)
            && get::<u8>(t.g(g.on_mission_flag)) == 0
            && get_active_preset_count(t) == 0
            && get::<i32>(t.g(g.force_type_idx)) < 0
            && get::<u8>(t.g(g.freeze_weather)) == 0
            && get::<i32>(t.g(g.over_type_idx)) == -1
            && !(get::<i32>(t.g(g.script_trans_prev)) != -1 && get::<i32>(t.g(g.script_trans_next)) != -1);
        if !quiet {
            return;
        }
        let Some(looks) = crate::rain::current_looks(t.base) else { return };
        let day = t.days_since_year(&clk, 1970);
        let rank = (get::<u32>(t.g(g.active_cycle_idx)) * 2 + get::<u32>(t.g(g.active_season_idx))) as i32;
        for (slot, (ty, look)) in looks.into_iter().enumerate() {
            if ty < 0 {
                continue;
            }
            let Some(name) = replacement(look, ty, day, rank, choices) else { continue };
            if let Some(to) = crate::rain::base_type_named(t.base, name) {
                crate::rain::replace_current(t.base, slot, to);
                note_replaced(slot, ty, name);
            }
        }
    }
}

/// Logs a replacement when it is new for its slot (not every frame).
fn note_replaced(slot: usize, ty: i32, name: &'static str) {
    static LAST: Mutex<[(i32, &str); 2]> = Mutex::new([(-1, ""), (-1, "")]);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if last[slot] != (ty, name) {
        last[slot] = (ty, name);
        tracing::info!("weather: type #{ty} shown as {name} (F10 weather choices)");
    }
}

/// Whether the hurricane day `day` (days since 1970) in season `rank` has a
/// hurricane, and from which hour to which.
fn hurricane_window(day: i32, rank: i32) -> Option<std::ops::Range<i32>> {
    // In 1000: September and October (6) most, July and August (5) less.
    let per_mille = match rank {
        6 => 120,
        5 => 50,
        _ => return None,
    };
    let mut x = (day as u64).wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 31;
    if (x % 1000) as i32 >= per_mille {
        return None;
    }
    let start = 10 + ((x >> 16) % 6) as i32;
    let hours = 4 + ((x >> 24) % 4) as i32;
    Some(start..start + hours)
}

/// Brings a hurricane in on a hurricane day, and hands the weather back after.
unsafe fn hurricanes(t: &At, now: &Now) {
    let on = larp_hle::settings::hurricanes();
    let day = unsafe { t.days_since_year(&now.clk, 1970) };
    let window = hurricane_window(day, now.cur_rank);
    let hour = now.clk.hour;
    let mut release = false;
    let mut start: Option<i32> = None;
    with(|c| {
        if let Some((ty, for_day)) = c.hurricane {
            let still_ours = now.force_type == ty || (now.force_type < 0 && now.over_type == ty);
            if now.mission || !still_ours {
                // A mission or a script took the weather (or it was let go elsewhere).
                c.hurricane = None;
                tracing::info!("weather: hurricane left to the mission or script that took the weather");
                return;
            }
            let still = on && for_day == day && window.as_ref().is_some_and(|w| w.contains(&hour));
            if !still {
                c.hurricane = None;
                release = true;
            }
            return;
        }
        if on && now.quiet && c.preview.is_none() && window.as_ref().is_some_and(|w| w.contains(&hour)) {
            match unsafe { crate::rain::base_type_named(t.base, "hurricane") } {
                Some(ty) => start = Some(ty as i32),
                None => {
                    if !c.hurricane_missing_warned {
                        c.hurricane_missing_warned = true;
                        tracing::warn!("weather: no hurricane weather type in this build; hurricanes left out");
                    }
                }
            }
        }
        if let Some(ty) = start {
            c.hurricane = Some((ty, day));
        }
    });
    unsafe {
        if let Some(ty) = start {
            t.lock_mutex();
            t.start_overtime_weather(ty as u32, HURRICANE_FADE_SEC, 1);
            t.unlock_mutex();
            tracing::info!(
                "weather: hurricane coming in (type #{ty}) until {:02}:00",
                window.as_ref().map_or(0, |w| w.end)
            );
        }
        if release {
            let to = back_to_schedule(t, &now.clk, HURRICANE_FADE_SEC);
            tracing::info!("weather: hurricane passing, back to the schedule (type #{to})");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weather_types_follow_the_choices() {
        let none = (0, 0, 0);
        assert_eq!(replacement(Look::Fog, 30, 100, 1, none), None);
        assert_eq!(replacement(Look::Fog, 30, 100, 1, (2, 0, 0)), Some("clear"));
        assert_eq!(replacement(Look::Clouds, 31, 100, 1, (0, 2, 0)), Some("clear"));
        assert_eq!(replacement(Look::Wet, 32, 100, 5, (2, 2, 2)), None, "rain stays rain");
        // All day rain: only in the wet season, dry and cloudy spells alike.
        assert_eq!(replacement(Look::Dry, 33, 100, 5, (0, 0, 2)), Some("shower"));
        assert_eq!(replacement(Look::Clouds, 34, 100, 6, (0, 0, 2)), Some("shower"));
        assert_eq!(replacement(Look::Fog, 35, 100, 6, (2, 0, 2)), Some("shower"));
        assert_eq!(replacement(Look::Dry, 33, 100, 1, (0, 0, 2)), None, "not in the dry season");
        assert_eq!(replacement(Look::Other, 36, 100, 5, (0, 0, 2)), Some("shower"), "unknown kinds rain too");
        assert_eq!(replacement(Look::Other, 36, 100, 1, (2, 2, 2)), None, "unknown kinds are left otherwise");
        assert_eq!(replacement(Look::Hurricane, 37, 100, 6, (2, 2, 2)), None, "the game's hurricanes stay");
        // Less / more: about half, the same all day.
        let kept = (0..2000).filter(|&d| replacement(Look::Fog, 30, d, 1, (1, 0, 0)).is_none()).count();
        assert!((800..1200).contains(&kept), "{kept}");
        for d in 0..50 {
            assert_eq!(replacement(Look::Fog, 30, d, 1, (1, 0, 0)), replacement(Look::Fog, 30, d, 1, (1, 0, 0)));
        }
    }

    #[test]
    fn hurricanes_are_rare_and_only_in_the_wet_season() {
        for rank in [0, 1, 2, 3, 4, 7] {
            assert!((0..3650).all(|d| hurricane_window(d, rank).is_none()));
        }
        let sept = (0..10_000).filter(|&d| hurricane_window(d, 6).is_some()).count();
        let summer = (0..10_000).filter(|&d| hurricane_window(d, 5).is_some()).count();
        assert!((900..1500).contains(&sept), "{sept}");
        assert!((300..700).contains(&summer), "{summer}");
        for d in 0..10_000 {
            if let Some(w) = hurricane_window(d, 6) {
                assert!(w.start >= 10 && w.end <= 22 && w.end - w.start >= 4, "{w:?}");
                assert_eq!(hurricane_window(d, 6), Some(w), "the same day, the same hurricane");
            }
        }
    }
}

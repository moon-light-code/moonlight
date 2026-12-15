//! The trigger pressure meter's picture, as the meter movie draws it (tools/build_meter_movie.py):
//! one filled polygon set per line, `colour,alpha,M,x,y,x,y,...,M,...` in stage pixels of a
//! 1920 x 1080 stage. Pure: everything here is laid out from the level and the key's name.
//!
//! The panel: across the middle, near the top. A dark box with an accent edge, "TRIGGER
//! PRESSURE" and the level in percent on top, the bar (marks at a quarter, half, three quarters)
//! and how to use it underneath. With the triggers split ([`Split`]) it is two bars side by side,
//! the left trigger's on the left, as the game shows its own gauges (the safe drill).

use alloc::string::String;
use core::fmt::Write;

use crate::meter_font::GLYPHS;

const X: f32 = 680.0;
const Y: f32 = 118.0;
const W: f32 = 560.0;
const H: f32 = 132.0;
const PAD: f32 = 28.0;

const BACK: u32 = 0x101216;
const EDGE: u32 = 0xFABA2C;
const TRACK: u32 = 0x2C303A;
const TEXT: u32 = 0xF0F0F0;
const DIM: u32 = 0xA5AAB4;

/// The split picture: both triggers' levels (0..1, left then right) and the pressure key.
pub fn spec_split(levels: [f32; 2], key: &str) -> String {
    let mut s = String::new();
    let h = H + 14.0;
    rect(&mut s, BACK, 0.86, X, Y, X + W, Y + h);
    rect(&mut s, EDGE, 1.0, X, Y, X + 6.0, Y + h);
    text(&mut s, DIM, 1.0, "TRIGGER PRESSURE", X + PAD, Y + 32.0, 17.0, Align::Left);
    let mut hint = String::from("TAP ");
    hint.push_str(&key_label(key));
    hint.push_str(" TO CLOSE");
    text(&mut s, DIM, 1.0, &hint, X + W - PAD, Y + 32.0, 17.0, Align::Right);
    let each = (W - 2.0 * PAD - GAP) / 2.0;
    for (i, (name, how)) in SIDES.iter().enumerate() {
        let x0 = X + PAD + i as f32 * (each + GAP);
        let level = if levels[i].is_finite() { levels[i].clamp(0.0, 1.0) } else { 1.0 };
        text(&mut s, TEXT, 1.0, name, x0, Y + 74.0, 24.0, Align::Left);
        percent(&mut s, level, x0 + each, Y + 75.0, 30.0);
        bar(&mut s, level, x0, x0 + each, Y + 86.0, Y + 108.0);
        text(&mut s, DIM, 1.0, how, x0, Y + 131.0, 15.0, Align::Left);
    }
    s
}

/// The split picture's columns: the trigger, and the mouse movement that sets it.
const SIDES: [(&str, &str); 2] = [("LEFT", "MOUSE UP / DOWN"), ("RIGHT", "MOUSE SIDEWAYS")];
const GAP: f32 = 36.0;

/// `level` in percent, ending at `x`.
fn percent(s: &mut String, level: f32, x: f32, baseline: f32, size: f32) {
    let mut pct = String::new();
    let _ = write!(pct, "{}%", (level * 100.0 + 0.5) as u32);
    text(s, EDGE, 1.0, &pct, x, baseline, size, Align::Right);
}

/// A bar filled to `level`, with marks at a quarter, half and three quarters.
fn bar(s: &mut String, level: f32, x0: f32, x1: f32, y0: f32, y1: f32) {
    rect(s, TRACK, 1.0, x0, y0, x1, y1);
    let fx = x0 + (x1 - x0) * level;
    if fx > x0 + 0.5 {
        rect(s, EDGE, 1.0, x0, y0, fx, y1);
    }
    for q in [0.25f32, 0.5, 0.75] {
        let x = x0 + (x1 - x0) * q;
        rect(s, BACK, 1.0, x - 1.5, y0, x + 1.5, y1);
    }
}

/// The picture for `level` (0..1) and the pressure key `key` (as the bindings file names it).
/// `both`: the two triggers are held together, so the hint says how to split them.
pub fn spec(level: f32, key: &str, both: bool) -> String {
    let level = if level.is_finite() { level.clamp(0.0, 1.0) } else { 1.0 };
    let mut s = String::new();
    rect(&mut s, BACK, 0.86, X, Y, X + W, Y + H);
    rect(&mut s, EDGE, 1.0, X, Y, X + 6.0, Y + H);
    text(&mut s, TEXT, 1.0, "TRIGGER PRESSURE", X + PAD, Y + 46.0, 26.0, Align::Left);
    percent(&mut s, level, X + W - PAD, Y + 48.0, 34.0);
    bar(&mut s, level, X + PAD, X + W - PAD, Y + 64.0, Y + 88.0);
    let mut hint = String::from(if both { SPLIT_HINT } else { "MOUSE UP / DOWN - TAP " });
    if !both {
        hint.push_str(&key_label(key));
        hint.push_str(" TO OPEN / CLOSE");
    }
    text(&mut s, DIM, 1.0, &hint, X + PAD, Y + 116.0, 17.0, Align::Left);
    s
}

// --- The safe drill's rings --------------------------------------------------------------------

/// When the drill's rings are up: the game asked for a trigger's button while the drill is on
/// (the runtime puts the mouse buttons' pictures in them).
#[derive(Clone, Copy, Default)]
pub struct Rings {
    pub up: bool,
    armed_ms: Option<u64>,
    drill_ms: u64,
}

/// How long after the game asked for a trigger's button that still counts.
pub const HINT_MS: u64 = 1500;
const DRILL_GAP_MS: u64 = 500;

impl Rings {
    /// Whether the drill is worth looking for.
    pub fn watch(&self, now: u64, hint_ms: u64) -> bool {
        self.armed_ms.is_some() || now.saturating_sub(hint_ms) < HINT_MS
    }

    /// One tick: `playing` (on foot: not in a menu), `drill` ([`drill`]), and when the game last
    /// asked for a trigger's button. Returns whether the rings came up or went.
    pub fn step(&mut self, now: u64, playing: bool, drill: bool, hint_ms: u64) -> bool {
        if drill || !playing {
            self.drill_ms = now;
        }
        if now.saturating_sub(self.drill_ms) > DRILL_GAP_MS {
            self.armed_ms = None;
        } else if drill && self.armed_ms.is_none() && now.saturating_sub(hint_ms) < HINT_MS {
            self.armed_ms = Some(hint_ms);
        }
        let was = self.up;
        self.up = playing && self.armed_ms.is_some();
        was != self.up
    }
}

const SPLIT_HINT: &str = "BOTH TRIGGERS - MOVE SIDEWAYS TO SPLIT";

/// A key's name as a player says it, in capitals (LAlt -> ALT).
pub fn key_label(key: &str) -> String {
    let k = match key {
        "" => "Alt",
        "LAlt" | "RAlt" | "LCtrl" | "RCtrl" | "LShift" | "RShift" => &key[1..],
        k => k,
    };
    k.to_uppercase()
}

fn start(s: &mut String, colour: u32, alpha: f32) {
    if !s.is_empty() {
        s.push('\n');
    }
    let _ = write!(s, "{colour},{alpha:.2}");
}

fn point(s: &mut String, x: f32, y: f32) {
    let _ = write!(s, ",{x:.1},{y:.1}");
}

fn rect(s: &mut String, colour: u32, alpha: f32, x0: f32, y0: f32, x1: f32, y1: f32) {
    start(s, colour, alpha);
    s.push_str(",M");
    for (x, y) in [(x0, y0), (x1, y0), (x1, y1), (x0, y1)] {
        point(s, x, y);
    }
}

#[derive(Clone, Copy)]
enum Align {
    Left,
    Right,
}

fn glyph(c: char) -> Option<(i16, &'static [&'static [(i16, i16)]])> {
    GLYPHS.iter().find(|g| g.0 == c).map(|g| (g.1, g.2))
}

const SPACE: f32 = 320.0;
const TRACKING: f32 = 30.0;

/// Width of `t` at `size` pixels per em.
fn width(t: &str, size: f32) -> f32 {
    let units: f32 = t.chars().map(|c| glyph(c).map_or(SPACE, |g| f32::from(g.0)) + TRACKING).sum();
    (units - TRACKING).max(0.0) * size / 1000.0
}

/// `t` (capitals, digits, % + / -; anything else is a space) on `baseline`, one polygon set.
fn text(s: &mut String, colour: u32, alpha: f32, t: &str, x: f32, baseline: f32, size: f32, align: Align) {
    let k = size / 1000.0;
    let mut pen = match align {
        Align::Left => x,
        Align::Right => x - width(t, size),
    };
    start(s, colour, alpha);
    for c in t.chars() {
        match glyph(c) {
            Some((adv, contours)) => {
                for c in contours {
                    s.push_str(",M");
                    for &(gx, gy) in c.iter() {
                        point(s, pen + f32::from(gx) * k, baseline - f32::from(gy) * k);
                    }
                }
                pen += (f32::from(adv) + TRACKING) * k;
            }
            None => pen += (SPACE + TRACKING) * k,
        }
    }
}

/// A press of the pressure key shorter than this, without moving the mouse much, is a tap: it
/// opens the meter (or closes it when it was open). Longer is a hold: the meter is open only while
/// the key is down.
pub const TAP_MS: u64 = 300;
/// Mouse counts (up / down) a press may move and still be a tap.
pub const TAP_SLOP: i32 = 40;

/// The pressure key: tap to open / close the meter, hold to adjust while held.
#[derive(Clone, Copy, Default)]
pub struct Toggle {
    /// Opened by a tap: the meter stays open until the next tap (or a menu / losing focus).
    pub latched: bool,
    down_at: Option<u64>,
    moved: i32,
    was_latched: bool,
}

impl Toggle {
    /// Opens the meter as a tap would, or closes it.
    #[cfg_attr(test, allow(dead_code))]
    pub fn set(&mut self, open: bool) {
        *self = Toggle { latched: open, ..Toggle::default() };
    }

    /// One tick: `key` held now, `live` (in game, focused, no menu), `dy` the mouse counts taken
    /// this tick. Returns whether the meter is open (has the mouse, is on screen).
    pub fn step(&mut self, key: bool, live: bool, now: u64, dy: i32) -> bool {
        if !live {
            *self = Toggle::default();
            return false;
        }
        match (key, self.down_at) {
            (true, None) => {
                self.down_at = Some(now);
                self.moved = 0;
                self.was_latched = self.latched;
            }
            (true, Some(_)) => self.moved = self.moved.saturating_add(dy.abs()),
            (false, Some(at)) => {
                self.down_at = None;
                let tap = now.saturating_sub(at) < TAP_MS && self.moved <= TAP_SLOP;
                self.latched = tap && !self.was_latched;
            }
            (false, None) => {}
        }
        key || self.latched
    }
}

/// The trigger an action is, by its name: 0 the left (`..._LT`), 1 the right (`..._RT`).
pub fn side(action: &str) -> Option<usize> {
    match action {
        a if a.ends_with("_LT") => Some(0),
        a if a.ends_with("_RT") => Some(1),
        _ => None,
    }
}

/// What the game reads all the time at the safe drill: SCRIPT_LT / SCRIPT_RT (the two gauges),
/// SCRIPT_RRIGHT (quit) and SCRIPT_PAD_DOWN...
const DRILL_READS: [usize; 4] = [0x2C3, 0x2C4, 0x2C0, 0x2C8];
/// ...while it reads none of these: CONTEXT_LT / CONTEXT_RT (the gym does), and MOVE_LR / SPRINT
/// (on foot and in cutscenes the game reads nearly everything).
const DRILL_QUIET: [usize; 4] = [0x97, 0x98, 0x41, 0x30];

/// Whether [`drill`] goes by this action.
#[cfg_attr(test, allow(dead_code))]
pub fn watches_action(id: usize) -> bool {
    DRILL_READS.contains(&id) || DRILL_QUIET.contains(&id)
}

/// The safe drill is on, by what the game has read lately.
pub fn drill(read: impl Fn(usize) -> bool) -> bool {
    DRILL_READS.iter().all(|&id| read(id)) && !DRILL_QUIET.iter().any(|&id| read(id))
}

/// Mouse counts sideways, in one go, that split the triggers.
pub const SPLIT_COUNTS: f32 = 80.0;
/// How long a mouse movement counts towards which way the mouse is going.
const RECENT_MS: f32 = 120.0;
/// This many times more one way than the other: the other way is hand wobble and is dropped.
const MOSTLY: f32 = 2.0;

/// Each trigger at its own level, for what reads the two separately (the safe drill: one steady,
/// the other slowly up). At the drill the open meter is split right away, from 0%, until the
/// drill is over. Elsewhere, with both trigger buttons held and the meter open, moving the mouse
/// clearly sideways splits them, from the shared level; then up / down sets the left one and
/// sideways the right one. Up / down alone never splits them, so a gym rep keeps its one level.
/// Split until the meter is closed and both buttons are let go; the shared level (the throttle
/// too) is untouched by it.
#[derive(Clone, Copy, Default)]
pub struct Split {
    pub levels: Option<[f32; 2]>,
    /// Split by the drill rather than by the mouse.
    auto: bool,
    recent: (f32, f32),
    run: f32,
}

/// What a tick of [`Split`] goes by.
#[derive(Clone, Copy, Default)]
pub struct SplitInput {
    /// The meter is open.
    pub open: bool,
    /// The safe drill is on ([`drill`]).
    pub drill: bool,
    /// The left / right trigger's button is held.
    pub held: [bool; 2],
    /// Mouse counts since the last tick (+ right, + down).
    pub mouse: (i32, i32),
    /// The shared level.
    pub shared: f32,
    /// Mouse counts from empty to full.
    pub counts: f32,
    /// Since the last tick.
    pub dt_ms: u64,
}

impl Split {
    /// Split for the drill, both triggers let go: pressing hard from the start jams it.
    pub fn empty(&mut self) {
        *self = Split { levels: Some([0.0; 2]), auto: true, ..Split::default() };
    }

    /// One tick. Returns whether the triggers were split or joined in it.
    pub fn step(&mut self, i: SplitInput) -> bool {
        let was = self.levels.is_some();
        if i.drill && i.open && !was {
            self.empty();
        }
        if !i.drill && i.held == [false; 2] && (self.auto || !i.open) {
            self.levels = None;
            self.auto = false;
        }
        if !i.open {
            self.recent = (0.0, 0.0);
            self.run = 0.0;
            return was != self.levels.is_some();
        }
        let (dx, dy) = (i.mouse.0 as f32, i.mouse.1 as f32);
        let keep = (1.0 - i.dt_ms as f32 / RECENT_MS).clamp(0.0, 1.0);
        self.recent = (self.recent.0 * keep + dx.abs(), self.recent.1 * keep + dy.abs());
        if self.recent.0 + self.recent.1 < 0.5 {
            self.recent = (0.0, 0.0);
        }
        let (ax, ay) = self.recent;
        let sideways = ax > 0.0 && ax >= MOSTLY * ay;
        let upright = ay > 0.0 && ay >= MOSTLY * ax;
        match &mut self.levels {
            Some([left, right]) => {
                if !sideways {
                    *left = (*left - dy / i.counts).clamp(0.0, 1.0);
                }
                if !upright {
                    *right = (*right + dx / i.counts).clamp(0.0, 1.0);
                }
            }
            None if i.held == [true; 2] && sideways => {
                // One way only: shaking the mouse doesn't add up.
                self.run = if self.run * dx < 0.0 { dx } else { self.run + dx };
                if self.run.abs() >= SPLIT_COUNTS {
                    self.run = 0.0;
                    self.levels = Some([i.shared; 2]);
                }
            }
            // Not sideways, or at rest: the next go starts over.
            None => self.run = 0.0,
        }
        was != self.levels.is_some()
    }
}

/// How far the meter must come down from its high point before turning back up counts as the
/// bottom of a rep.
pub const REP_DROP: f32 = 0.15;
/// How far back up from the low point counts as turning around.
pub const REP_TURN: f32 = 0.04;
/// How long the trigger buttons are let go for the game at a turn (a new press after it).
pub const REPRESS_MS: u64 = 120;

/// The bottom of a rep: the meter came down at least REP_DROP and then turned back up by REP_TURN.
/// The held trigger buttons are let go for the game for REPRESS_MS there, so the way up is a new
/// press (the gym counts a rep from a press, and lowers the weight well before 0%).
#[derive(Clone, Copy)]
pub struct Repress {
    peak: f32,
    low: f32,
    until: u64,
}

impl Default for Repress {
    fn default() -> Self {
        Repress { peak: 1.0, low: 1.0, until: 0 }
    }
}

impl Repress {
    /// One tick at `level`: (the trigger buttons are let go right now, i.e. within REPRESS_MS of a
    /// turn; this tick is a turn).
    pub fn step(&mut self, level: f32, now: u64) -> (bool, bool) {
        let mut turned = false;
        if level > self.peak && self.peak - self.low < REP_DROP {
            // Still going up (or never came down far): the high point moves with it.
            self.peak = level;
            self.low = level;
        } else if level < self.low {
            self.low = level;
        } else if self.peak - self.low >= REP_DROP && level - self.low >= REP_TURN {
            turned = true;
            self.until = now + REPRESS_MS;
            self.peak = level;
            self.low = level;
        }
        (now < self.until, turned)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_are_all_there() {
        for c in "TRIGGER PRESSURE MOUSE UP / DOWN - TAP ALT TO OPEN / CLOSE 0123456789% LEFT RIGHT BOTH TRIGGERS - MOVE SIDEWAYS TO SPLIT".chars().filter(|&c| c != ' ') {
            let (adv, contours) = glyph(c).unwrap_or_else(|| panic!("no letter {c}"));
            assert!(adv > 0 && !contours.is_empty(), "{c}");
        }
    }

    #[test]
    fn the_picture() {
        let s = spec(0.64, "LAlt", false);
        let lines: Vec<&str> = s.lines().collect();
        // Box, edge, title, value, track, fill, three marks, hint.
        assert_eq!(lines.len(), 10, "{s}");
        for l in &lines {
            let p: Vec<&str> = l.split(',').collect();
            assert!(p.len() >= 4 && p[2] == "M", "{l}");
            assert!(p[0].parse::<u32>().is_ok() && p[1].parse::<f32>().is_ok(), "{l}");
            // Pairs after each M.
            let mut j = 2;
            while j + 1 < p.len() {
                if p[j] == "M" {
                    j += 3;
                } else {
                    assert!(p[j].parse::<f32>().is_ok() && p[j + 1].parse::<f32>().is_ok(), "{l}");
                    j += 2;
                }
            }
            assert_eq!(j, p.len(), "{l}");
        }
        // The fill reaches 64% of the track.
        let fill: Vec<f32> = lines[5].split(',').skip(3).map(|v| v.parse().unwrap()).collect();
        let track: Vec<f32> = lines[4].split(',').skip(3).map(|v| v.parse().unwrap()).collect();
        let frac = (fill[2] - fill[0]) / (track[2] - track[0]);
        assert!((frac - 0.64).abs() < 0.01, "{frac}");
        // Empty: no fill line.
        assert_eq!(spec(0.0, "LAlt", false).lines().count(), 9);
        assert!(spec(0.0, "LAlt", false).len() < 40_000);
    }

    /// The x range of a picture line's first rectangle.
    fn span(line: &str) -> (f32, f32) {
        let p: Vec<f32> = line.split(',').skip(3).take(4).map(|v| v.parse().unwrap()).collect();
        (p[0], p[2])
    }

    #[test]
    fn the_split_picture() {
        let s = spec_split([0.25, 0.8], "LAlt");
        let lines: Vec<&str> = s.lines().collect();
        // Box, edge, title, hint; per trigger: name, value, track, fill, three marks, how.
        assert_eq!(lines.len(), 4 + 2 * 8, "{s}");
        let frac = |track: usize| {
            let ((t0, t1), (f0, f1)) = (span(lines[track]), span(lines[track + 1]));
            assert_eq!(t0, f0);
            (f1 - f0) / (t1 - t0)
        };
        assert!((frac(6) - 0.25).abs() < 0.01 && (frac(14) - 0.8).abs() < 0.01);
        // Side by side, the left trigger's on the left, inside the box.
        assert!(span(lines[6]).1 + 20.0 < span(lines[14]).0);
        assert!(span(lines[6]).0 >= X + PAD && span(lines[14]).1 <= X + W - PAD + 0.1);
        // Empty: no fill lines. Short enough for the movie.
        assert_eq!(spec_split([0.0, 0.0], "LAlt").lines().count(), 18);
        assert!(spec_split([1.0, 1.0], "LAlt").len() < 40_000);
    }

    /// Ticks of 16 ms with both buttons held and the meter open.
    fn drag(s: &mut Split, shared: f32, ticks: u32, mouse: (i32, i32)) {
        for _ in 0..ticks {
            s.step(SplitInput { open: true, drill: false, held: [true; 2], mouse, shared, counts: 500.0, dt_ms: 16 });
        }
    }

    #[test]
    fn sideways_splits_and_each_way_sets_its_trigger() {
        let mut s = Split::default();
        drag(&mut s, 0.3, 20, (10, 1));
        let [left, right] = s.levels.expect("split");
        assert_eq!(left, 0.3);
        // 200 counts across, SPLIT_COUNTS of them to split: the rest went to the right trigger.
        assert!((right - (0.3 + 120.0 / 500.0)).abs() < 0.03, "{right}");
        // At rest, then slowly up with a wobble: the right one holds still, the left one climbs.
        drag(&mut s, 0.3, 10, (0, 0));
        for i in 0..100 {
            drag(&mut s, 0.3, 1, (if i % 10 == 5 { 1 } else { 0 }, -1));
        }
        let [l2, r2] = s.levels.unwrap();
        assert!((l2 - 0.5).abs() < 0.01 && (r2 - right).abs() < 0.005, "{l2} {r2}");
        // Both stop at the ends.
        drag(&mut s, 0.3, 10, (0, 0));
        drag(&mut s, 0.3, 100, (0, -20));
        drag(&mut s, 0.3, 10, (0, 0));
        drag(&mut s, 0.3, 100, (-20, 0));
        let [l3, r3] = s.levels.unwrap();
        assert!(l3 == 1.0 && r3 == 0.0, "{l3} {r3}");
    }

    #[test]
    fn gym_reps_stay_joined() {
        let mut s = Split::default();
        // Strokes down and up, in an arc, fast and slow.
        for (dx, dy) in [(3, 12), (-4, -14), (1, 3), (-1, -3), (8, 25), (-9, -22), (0, 1), (0, -1)] {
            drag(&mut s, 1.0, 40, (dx, dy));
            drag(&mut s, 1.0, 5, (1, 0));
            assert!(s.levels.is_none(), "{dx} {dy}");
        }
        // Shaking sideways a little doesn't add up.
        for i in 0..60 {
            drag(&mut s, 1.0, 3, (if i % 2 == 0 { 8 } else { -8 }, 0));
        }
        assert!(s.levels.is_none());
        // Sideways with one button (aiming, shooting) or none never splits.
        for held in [[true, false], [false, true], [false, false]] {
            for _ in 0..50 {
                s.step(SplitInput { open: true, drill: false, held, mouse: (30, 0), shared: 1.0, counts: 500.0, dt_ms: 16 });
            }
            assert!(s.levels.is_none());
        }
    }

    #[test]
    fn split_ends_closed_and_let_go() {
        let mut s = Split::default();
        drag(&mut s, 0.5, 20, (10, 0));
        let levels = s.levels;
        assert!(levels.is_some());
        let mut step = |open, held, mouse| s.step(SplitInput { open, drill: false, held, mouse, shared: 0.5, counts: 500.0, dt_ms: 16 });
        // Closed with the buttons held: the levels hold, the mouse is the camera's again.
        assert!(!step(false, [true; 2], (50, 50)));
        // Open again with the buttons up (the drill pulled out): still there.
        assert!(!step(true, [false; 2], (0, 0)));
        // Closed and let go: joined.
        assert!(!step(false, [false, true], (0, 0)));
        assert!(step(false, [false; 2], (0, 0)));
        assert!(s.levels.is_none());
    }

    #[test]
    fn the_drill_splits_the_open_meter() {
        let mut s = Split::default();
        let step = |s: &mut Split, open, drill, held, mouse, shared| {
            s.step(SplitInput { open, drill, held, mouse, shared, counts: 500.0, dt_ms: 16 })
        };
        // Not before the meter is open; then at once, buttons up or down, from 0%.
        assert!(!step(&mut s, false, true, [true; 2], (0, 0), 1.0));
        assert!(step(&mut s, true, true, [false; 2], (0, 0), 1.0));
        assert_eq!(s.levels, Some([0.0, 0.0]));
        // Up / down alone moves only the left one.
        for _ in 0..50 {
            step(&mut s, true, true, [true; 2], (0, -5), 1.0);
        }
        let [left, right] = s.levels.unwrap();
        assert!((left - 0.5).abs() < 0.01 && right == 0.0);
        // Closed, and let go between tries: the levels stay while the drill is on.
        assert!(!step(&mut s, false, true, [true; 2], (9, 9), 1.0));
        assert!(!step(&mut s, true, true, [false; 2], (0, 0), 1.0));
        assert!(s.levels.is_some());
        // Over: joined once the buttons are up, open or not.
        assert!(!step(&mut s, true, false, [true, false], (0, 0), 1.0));
        assert!(step(&mut s, true, false, [false; 2], (0, 0), 1.0));
        assert!(s.levels.is_none());
        // From 0% whatever the shared level is.
        step(&mut s, true, true, [false; 2], (0, 0), 0.3);
        assert_eq!(s.levels, Some([0.0, 0.0]));
    }

    #[test]
    fn rings_come_and_go_with_the_drill() {
        // A prompt for a trigger away from the drill: nothing. The drill before its rings: nothing.
        let mut r = Rings::default();
        assert!(!r.step(10_000, true, false, 9_900) && !r.up);
        assert!(!r.step(20_000, true, true, 9_900) && !r.up);
        // Asked for at the drill: up, and they stay although it is asked only once.
        assert!(r.step(22_000, true, true, 21_990) && r.up);
        assert!(!r.step(40_000, true, true, 21_990) && r.up);
        // A short gap in the reads doesn't matter; a menu hides them, and they come back.
        assert!(!r.step(40_300, true, false, 21_990) && r.up);
        assert!(!r.step(40_320, true, true, 21_990));
        assert!(r.step(41_000, false, false, 21_990) && !r.up);
        assert!(!r.step(60_000, false, false, 21_990));
        assert!(r.step(60_016, true, false, 21_990) && r.up);
        assert!(!r.step(60_200, true, true, 21_990) && r.up);
        // The drill over.
        assert!(r.step(61_000, true, false, 21_990) && !r.up);
        assert!(!r.watch(61_000, 21_990));
    }

    #[test]
    fn the_drill_by_its_reads() {
        // Run logs: the drill; a gym rep; on foot (nearly everything).
        let drill_reads = [0x2C0, 0x2C1, 0x2C2, 0x2C3, 0x2C4, 0x2C8, 0x2BE];
        let gym = [0x97, 0x98, 0x16B, 0x28A, 0x2BE, 0x2C3, 0x2C4];
        assert!(drill(|id| drill_reads.contains(&id)));
        assert!(!drill(|id| gym.contains(&id)));
        assert!(!drill(|_| true) && !drill(|_| false));
        // The ids are the actions meant.
        let names = include_str!("../../../data/actions.tsv");
        for (id, name) in DRILL_READS.iter().chain(&DRILL_QUIET).zip([
            "SCRIPT_LT", "SCRIPT_RT", "SCRIPT_RRIGHT", "SCRIPT_PAD_DOWN", "CONTEXT_LT", "CONTEXT_RT", "MOVE_LR", "SPRINT",
        ]) {
            let line = names.lines().find(|l| l.starts_with(&alloc::format!("{id:#05x}\t"))).unwrap();
            assert!(line.trim_end().ends_with(&alloc::format!("\tINPUT_{name}")), "{line}");
        }
    }

    #[test]
    fn sides_by_name() {
        assert_eq!((side("SCRIPT_LT"), side("CONTEXT_RT"), side("VEH_ACCELERATE")), (Some(0), Some(1), None));
    }

    #[test]
    fn tap_latches_hold_does_not() {
        let mut t = Toggle::default();
        // Tap: open after the release, stays open.
        assert!(t.step(true, true, 0, 0));
        assert!(t.step(false, true, 100, 0));
        assert!(t.step(false, true, 5000, 0));
        // Second tap closes it.
        assert!(t.step(true, true, 6000, 0));
        assert!(!t.step(false, true, 6100, 0));
        // Hold: open while held, closed after.
        assert!(t.step(true, true, 7000, 0));
        assert!(t.step(true, true, 7600, 0));
        assert!(!t.step(false, true, 7700, 0));
        // A short press that moves the mouse is a hold.
        assert!(t.step(true, true, 8000, 0));
        assert!(t.step(true, true, 8100, 200));
        assert!(!t.step(false, true, 8200, 0));
        // A hold while latched closes it too.
        t.step(true, true, 9000, 0);
        assert!(t.step(false, true, 9100, 0));
        t.step(true, true, 9500, 0);
        assert!(!t.step(false, true, 10500, 0));
        // A menu / focus loss closes it.
        t.step(true, true, 11000, 0);
        t.step(false, true, 11100, 0);
        assert!(!t.step(false, false, 11200, 0));
        assert!(!t.step(false, true, 11300, 0));
    }

    #[test]
    fn a_rep_turn_lets_go_briefly() {
        let mut r = Repress::default();
        let mut t = 0;
        let mut step = |r: &mut Repress, level: f32| {
            t += 16;
            r.step(level, t)
        };
        // Down from 100% to 6%: nothing yet.
        for i in 0..=47 {
            assert_eq!(step(&mut r, 1.0 - i as f32 * 0.02), (false, false));
        }
        // Back up past the turn: let go now, for REPRESS_MS.
        assert_eq!(step(&mut r, 0.08), (false, false));
        assert_eq!(step(&mut r, 0.11), (true, true));
        assert_eq!(step(&mut r, 0.14), (true, false));
        for _ in 0..10 {
            step(&mut r, 0.2);
        }
        assert_eq!(step(&mut r, 0.3), (false, false));
        // Small wobbles (less than REP_DROP down) don't count.
        let mut r = Repress::default();
        for l in [0.95, 0.9, 0.92, 0.88, 0.93, 0.9] {
            assert_eq!(step(&mut r, l).1, false, "{l}");
        }
        // Down, up, and on up to the top: one turn, at the bottom.
        let mut r = Repress::default();
        let turns = [0.9, 0.7, 0.5, 0.3, 0.35, 0.6, 0.9, 0.95, 1.0].iter().filter(|&&l| step(&mut r, l).1).count();
        assert_eq!(turns, 1);
    }

    #[test]
    fn key_labels() {
        assert_eq!(key_label("LAlt"), "ALT");
        assert_eq!(key_label("Mouse4"), "MOUSE4");
        assert_eq!(key_label(""), "ALT");
    }

    #[test]
    fn text_stays_in_the_box() {
        assert!(width("MOUSE UP / DOWN - TAP ALT TO OPEN / CLOSE", 17.0) < W - 2.0 * PAD);
        assert!(width("TRIGGER PRESSURE", 26.0) + width("100%", 34.0) + 20.0 < W - 2.0 * PAD);
        assert!(width(SPLIT_HINT, 17.0) < W - 2.0 * PAD);
        assert!(width("TRIGGER PRESSURE", 17.0) + width("TAP MOUSE4 TO CLOSE", 17.0) + 20.0 < W - 2.0 * PAD);
        let each = (W - 2.0 * PAD - GAP) / 2.0;
        for (name, how) in SIDES {
            assert!(width(name, 24.0) + width("100%", 30.0) + 12.0 < each && width(how, 15.0) < each);
        }
    }
}

#[cfg(test)]
mod dump {
    /// `METER_DUMP=<file> cargo test ... dump_spec`: writes a picture spec for a preview.
    #[test]
    fn dump_spec() {
        extern crate std;
        if let Ok(p) = std::env::var("METER_DUMP") {
            std::fs::write(&p, super::spec(0.64, "LAlt", false)).unwrap();
            std::fs::write(std::format!("{p}.both"), super::spec(0.3, "LAlt", true)).unwrap();
            std::fs::write(std::format!("{p}.split"), super::spec_split([0.42, 0.71], "LAlt")).unwrap();
            std::fs::write(std::format!("{p}.full"), super::spec_split([1.0, 0.0], "LAlt")).unwrap();
        }
    }
}

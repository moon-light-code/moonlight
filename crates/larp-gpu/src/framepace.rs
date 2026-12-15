//! The frame pacer, off by default (`frame_pacing`: settings.ini and F10's Frame pacing row;
//! `LARP_FRAME_PACING`): where the title cannot keep its own frame interval, its frames are held to one even
//! interval that the scene does keep.
//!
//! What was measured (a scene of 9,500 draws, the title asking 16.7 ms and a frame taking about 31): with
//! the title's own frame wait (`crate::frame::wait`, the blocking wait for the flip event its submit thread
//! makes before each present) held to 33.3 ms, the times between presents are even to under a millisecond;
//! left alone they swing between 14 and 52 ms. The title's frame is a chain of threads (update, render,
//! submit) and the slow link is not the submit thread: held to 33.3 ms it comes to the wait 16 ms after the
//! frame before went and sleeps the other 17. That sleep is the chain's slack: the threads before the submit
//! thread get a frame ahead and their uneven times no longer reach the present. Held to less than the chain
//! can keep (29 to 31 ms there) the slack is gone, the submit thread comes to the wait 25 ms after the frame
//! before on average but anywhere between 8 and 45, and a quarter of the frames are late.
//!
//! So the submit thread's own time says nothing of the interval the chain can keep. The pacer finds its
//! interval from the only things that do tell: the times between presents while nothing is held (what the
//! chain does unpaced, on average), and whether frames come late while they are held.
//!
//! - Not holding (the start, a menu, a loading screen, any scene the title's own interval paces): the frames
//!   go as with the pacer off. When the median time between them is clearly over the title's interval, the
//!   title's wait is not pacing them: hold, at the mean time and a spread over it ([`engage`]).
//! - Holding: a frame goes one interval after the last one went, or at once when it comes later than that,
//!   and the next interval counts from then: no credit ([`due`]). Two late frames in ten: the interval
//!   rises at once ([`rise`]). No late frame for a while: it falls a little at a time ([`fall`]) until
//!   frames come late, steps back up, and waits longer before it tries again.
//! - Frames that come to the wait in under half their usual time (a menu or the map over the world): let go
//!   at once ([`let_go`]), and measured again unheld.
//!
//! [`arrived`] is asked by `crate::frame::wait` how long to hold the frame, and [`released`] is told when it
//! went. What it costs: each held frame waits before its present (the slack above), and each try at a
//! shorter interval can make a few frames late by a few milliseconds.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU8, AtomicU32, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// What a text of the row or of `LARP_FRAME_PACING` asks for (any case): `on` (also `1`, `true`, `yes`) or
/// `off` (also `0`, `false`, `no`); `None` for any other.
pub fn parse(text: &str) -> Option<bool> {
    match text.trim().to_ascii_lowercase().as_str() {
        "0" | "off" | "false" | "no" => Some(false),
        "1" | "on" | "true" | "yes" => Some(true),
        _ => None,
    }
}

/// What [`ask`] was last given: 0 nothing (the variable is read), 1 off, 2 on.
static ASKED: AtomicU8 = AtomicU8::new(0);

/// The settings' `frame_pacing` (the file's row, the menu's change while the title runs, or the variable's
/// value where one is set). Takes effect at the title's next frame: a frame held at that moment goes at its
/// time (one interval at most, 50 ms), none after it is held, and what the pacer had learnt is dropped, so
/// that turned on again it starts unheld and measures.
pub fn ask(on: bool) {
    let now = 1 + u8::from(on);
    let was = ASKED.swap(now, Relaxed);
    if was == now {
        return;
    }
    *PACER.lock().unwrap_or_else(|p| p.into_inner()) = Pacer::NEW;
    HOLDING_US.store(0, Relaxed);
    if on {
        tracing::info!("frame pacer: on, the title's frame wait is held to an interval the scene keeps");
    } else if was != 0 {
        tracing::info!("frame pacer: off");
    }
}

/// Whether the pacer is on now: what [`ask`] was last given, else (no settings: a test, a tool) the
/// variable's, read once. Asked at every blocking frame wait, so a change of the row takes effect at the
/// next one.
pub fn asked() -> bool {
    match ASKED.load(Relaxed) {
        0 => {
            static ENV: OnceLock<bool> = OnceLock::new();
            *ENV.get_or_init(|| {
                let on = std::env::var("LARP_FRAME_PACING").ok().and_then(|v| parse(&v)).unwrap_or(false);
                if on {
                    tracing::info!("frame pacer: on (LARP_FRAME_PACING), the title's frame wait is held to an interval the scene keeps");
                }
                on
            })
        }
        n => n == 2,
    }
}

/// The interval the frames are held to now, microseconds (0: not holding), for [`status`].
static HOLDING_US: AtomicU32 = AtomicU32::new(0);

/// For the settings menu: how the pacer stands now, empty with nothing to say.
pub fn status() -> String {
    match (asked(), HOLDING_US.load(Relaxed)) {
        (false, _) => String::new(),
        (true, 0) => "Idle: the game is keeping a steady rate on its own.".to_owned(),
        (true, us) => format!("Active: frames evenly spaced at {:.1} ms ({:.1} a second).", f64::from(us) / 1000.0, 1_000_000.0 / f64::from(us)),
    }
}

/// How far over the unpaced frames' mean time the interval starts, in percent: the slack the title's threads
/// are first given. The interval then falls to what they need.
const SPREAD_PERCENT: u32 = 8;
/// How far the interval steps back up when frames come late, in tenths of a percent: about what it stays
/// over the shortest interval the scene keeps.
const MARGIN_MILLI: u32 = 30;
/// The frames a quick release looks at.
const QUICK_FRAMES: usize = 12;

/// The frame times kept (from a frame let go to the next one's coming to the wait), the times between
/// frames let go that holding starts from, the last frames whose lateness raises the interval, and the
/// frames between looks at lowering it.
const NATURAL: usize = 90;
const GAPS: usize = 30;
const RECENT: usize = 10;
const LOOK: u32 = 15;
/// Late frames among the last [`RECENT`] that raise the interval: one is a hitch, two are the scene.
const LATES: usize = 2;
/// Frames with none late before the interval is lowered.
const CALM: u32 = 30;
/// Looks the interval is left alone after holding starts, and after a lowering that made frames late (doubled
/// each time up to the most: the scene's least interval is known then, and asking again costs late frames).
const SETTLE: u32 = 8;
const WAIT: u32 = 10;
const WAIT_MOST: u32 = 40;
/// Frames after a lowering in which late frames are that lowering's doing.
const PROBE: u32 = 60;
/// Never slower than 20 frames a second.
const MOST_US: u32 = 50_000;
/// A time over this is a load or a hitch, not the scene's.
const HITCH_US: u64 = 250_000;
/// A frame this much past its time is late.
const LATE_US: u64 = 1_000;

/// The interval to start holding at, from the times `gaps` between the unheld frames (microseconds, any
/// order) and the title's own interval: none while the median is within 6 % of the title's (its own wait
/// paces the frames: a menu at 60, a cutscene at 30, a loading screen's quick frames among slow ones), else
/// the mean and the spread over it. The mean, as an unpaced chain's times swing about what it keeps; no more
/// than a fifth over the median, so that a few slow frames among quick ones hold little.
fn engage(gaps: &[u32], title_us: u32) -> Option<u32> {
    if gaps.is_empty() {
        return None;
    }
    let mut sorted = gaps.to_vec();
    sorted.sort_unstable();
    let median = f64::from(sorted[sorted.len() / 2]);
    if median <= f64::from(title_us) * 1.06 {
        return None;
    }
    let mean = sorted.iter().map(|&us| f64::from(us)).sum::<f64>() / sorted.len() as f64;
    Some(((mean.min(median * 1.2) * (1.0 + f64::from(SPREAD_PERCENT) / 100.0)) as u32).min(MOST_US))
}

/// The interval after frames came late at `now`: the margin over it, and where most of the last frames were
/// late (the chain cannot keep the interval at all: `starved` is the mean time between them, what it does
/// keep) no less than the spread over that.
fn rise(now: u32, starved: Option<u32>) -> u32 {
    let stepped = f64::from(now) * (1.0 + f64::from(MARGIN_MILLI) / 1000.0);
    let kept = starved.map_or(0.0, |us| f64::from(us) * (1.0 + f64::from(SPREAD_PERCENT) / 100.0));
    (stepped.max(kept) as u32).min(MOST_US)
}

/// The interval lowered from `now` at a look with no late frame, the `falls`th in a row (from 0): half a
/// hundredth for the first four (the least interval the scene keeps may be near), then three times that
/// (the scene got lighter).
fn fall(now: u32, falls: u32) -> u32 {
    (f64::from(now) * if falls < 4 { 0.995 } else { 0.985 }) as u32
}

/// Whether held frames are let go at once: the last [`QUICK_FRAMES`] of the frame times `natural` (oldest
/// first) each took under half the median of those before them. Held frames' own times do not otherwise
/// say what the scene keeps, but frames that light are another scene's (a menu or the map over the world).
fn let_go(natural: &[u32]) -> bool {
    if natural.len() < QUICK_FRAMES * 3 {
        return false;
    }
    let (before, last) = natural.split_at(natural.len() - QUICK_FRAMES);
    let mut sorted = before.to_vec();
    sorted.sort_unstable();
    let slowest = last.iter().copied().max().unwrap_or(0);
    f64::from(slowest) < f64::from(sorted[sorted.len() / 2]) * 0.5
}

/// Whether the interval `interval_us` holds frames while the title's own is `title_us`: only when it is
/// clearly the longer. Where the title's own wait binds, that wait alone paces the frames, as with the pacer off.
fn holds(interval_us: u32, title_us: u32) -> bool {
    f64::from(interval_us) > f64::from(title_us) * 1.02
}

/// A frame comes to the wait `since_us` after the last one was let go, with the interval `interval_us`: how
/// long it is held, and how late it is (one of the two is 0). No credit: a late frame is not held, and the
/// next one's time counts from when the late one goes.
fn due(since_us: u64, interval_us: u32) -> (u64, u64) {
    let interval = u64::from(interval_us);
    (interval.saturating_sub(since_us), since_us.saturating_sub(interval))
}

/// What the log's line says of the frames since the last one.
struct Stats {
    frames: u32,
    held: u32,
    held_us: u64,
    held_most_us: u64,
    late: u32,
    late_most_us: u64,
    natural: Vec<u32>,
    /// Times the interval rose, fell, started holding and let go.
    rose: u32,
    fell: u32,
    started: u32,
    let_go: u32,
    /// The shortest and longest interval held to (0: none).
    least_us: u32,
    most_us: u32,
}

impl Stats {
    const NEW: Stats = Stats {
        frames: 0,
        held: 0,
        held_us: 0,
        held_most_us: 0,
        late: 0,
        late_most_us: 0,
        natural: Vec::new(),
        rose: 0,
        fell: 0,
        started: 0,
        let_go: 0,
        least_us: 0,
        most_us: 0,
    };
}

struct Pacer {
    /// The interval now, microseconds (0: not holding).
    interval_us: u32,
    /// When the last frame was let go: its time on the schedule when it was held, else when it went.
    anchor: Option<Instant>,
    /// The time the frame now held is to go at.
    target: Option<Instant>,
    /// When the last frame really went, and the last times between such, microseconds.
    went: Option<Instant>,
    gaps: VecDeque<u32>,
    /// The last frame times, microseconds from a frame let go to the next one's coming to the wait.
    natural: VecDeque<u32>,
    /// Whether each of the last held frames was late, since the interval last rose.
    recent: VecDeque<bool>,
    /// Frames since the interval was last looked at, since a late one, and since the interval was lowered.
    since_look: u32,
    calm: u32,
    since_fall: u32,
    /// Looks left before the interval may be lowered, how many a lowering that fails costs next, and the
    /// lowerings in a row.
    settle: u32,
    wait: u32,
    falls: u32,
    stats: Stats,
    logged: Option<Instant>,
}

impl Pacer {
    const NEW: Pacer = Pacer {
        interval_us: 0,
        anchor: None,
        target: None,
        went: None,
        gaps: VecDeque::new(),
        natural: VecDeque::new(),
        recent: VecDeque::new(),
        since_look: 0,
        calm: 0,
        since_fall: u32::MAX,
        settle: 0,
        wait: WAIT,
        falls: 0,
        stats: Stats::NEW,
        logged: None,
    };

    /// Holding stops: the frames are measured again unheld.
    fn stop(&mut self) {
        self.interval_us = 0;
        self.gaps.clear();
        self.recent.clear();
        self.since_look = 0;
    }

    /// Not holding, a frame came: holding starts when the frames between looks ask for it.
    fn unheld(&mut self, title_us: u32) {
        self.since_look += 1;
        if self.since_look < LOOK || self.gaps.len() < GAPS {
            return;
        }
        self.since_look = 0;
        if let Some(interval) = engage(self.gaps.make_contiguous(), title_us)
            && holds(interval, title_us)
        {
            self.interval_us = interval;
            self.recent.clear();
            self.calm = 0;
            self.since_fall = u32::MAX;
            self.settle = SETTLE;
            self.wait = WAIT;
            self.falls = 0;
            self.stats.started += 1;
            tracing::debug!(interval_us = interval, "frame pacer: the title's frames are held");
        }
    }

    /// Holding, a frame came, late or not: the interval follows. False when holding stopped.
    fn held(&mut self, late: bool, title_us: u32) -> bool {
        if let_go(self.natural.make_contiguous()) {
            let keep = self.natural.len() - QUICK_FRAMES;
            self.natural.drain(..keep);
            self.stats.let_go += 1;
            tracing::debug!(was_us = self.interval_us, "frame pacer: the frames are much quicker, let go at once");
            self.stop();
            return false;
        }
        if self.recent.len() == RECENT {
            self.recent.pop_front();
        }
        self.recent.push_back(late);
        self.calm = if late { 0 } else { self.calm.saturating_add(1) };
        self.since_fall = self.since_fall.saturating_add(1);
        self.since_look += 1;
        let lates = self.recent.iter().filter(|&&l| l).count();
        if lates >= LATES {
            // Most of the last frames late, and not just after a lowering (which went one step too far, and
            // one step back up answers): the scene got heavier and the chain does not keep the interval at
            // all; the mean time between the frames is what it does keep.
            let probed = self.since_fall <= PROBE;
            let starved = (!probed && self.recent.len() >= 4 && lates * 2 >= self.recent.len() && self.gaps.len() >= self.recent.len()).then(|| {
                let last = self.gaps.iter().rev().take(self.recent.len());
                (last.map(|&us| u64::from(us)).sum::<u64>() / self.recent.len() as u64) as u32
            });
            let was = self.interval_us;
            self.interval_us = rise(was, starved);
            // Late after a lowering: the scene's least interval was passed; the next try waits longer. Late
            // otherwise: the scene got heavier, and what was learnt of it before is gone.
            self.wait = if probed { (self.wait * 2).min(WAIT_MOST) } else { WAIT };
            self.settle = self.wait;
            self.falls = 0;
            self.since_look = 0;
            self.recent.clear();
            self.stats.rose += 1;
            tracing::debug!(interval_us = self.interval_us, was_us = was, ?starved, "frame pacer: frames came late, the interval rose");
        } else if self.since_look >= LOOK {
            self.since_look = 0;
            if self.settle > 0 {
                self.settle -= 1;
            } else if self.calm >= CALM {
                self.interval_us = fall(self.interval_us, self.falls);
                self.falls += 1;
                self.since_fall = 0;
                self.stats.fell += 1;
                if !holds(self.interval_us, title_us) {
                    // Down to the title's own interval: its own wait paces the frames again.
                    self.stop();
                    return false;
                }
            }
        }
        true
    }

    /// The log's line, every five seconds.
    fn line(&mut self, now: Instant, title_us: u32) {
        let Some(logged) = self.logged else {
            self.logged = Some(now);
            return;
        };
        if now.saturating_duration_since(logged) < Duration::from_secs(5) {
            return;
        }
        self.logged = Some(now);
        let mut s = std::mem::replace(&mut self.stats, Stats::NEW);
        if s.frames == 0 {
            return;
        }
        s.natural.sort_unstable();
        let at = |share: f64| s.natural.get(((s.natural.len().max(1) - 1) as f64 * share).round() as usize).map_or(0.0, |&us| f64::from(us) / 1e3);
        tracing::info!(
            "frame pacer: interval {:.2} ms ({}; held to between {:.2} and {:.2} ms; the title's own {:.2} ms) \
             over {} frames: {} held, {:.2} ms on average, the longest {:.2} ms; {} late, the latest by {:.2} ms; the \
             frames' own time median {:.2} ms, 90th percentile {:.2}, longest {:.2}; the interval rose {} times and \
             fell {}, holding started {} times and let go {}; {} looks before it may fall",
            f64::from(self.interval_us) / 1e3,
            if holds(self.interval_us, title_us) { "holding" } else { "not holding" },
            f64::from(s.least_us) / 1e3,
            f64::from(s.most_us) / 1e3,
            f64::from(title_us) / 1e3,
            s.frames,
            s.held,
            s.held_us as f64 / 1e3 / f64::from(s.held.max(1)),
            s.held_most_us as f64 / 1e3,
            s.late,
            s.late_most_us as f64 / 1e3,
            at(0.5),
            at(0.9),
            at(1.0),
            s.rose,
            s.fell,
            s.started,
            s.let_go,
            self.settle,
        );
    }
}

static PACER: Mutex<Pacer> = Mutex::new(Pacer::NEW);

/// A frame of the title's comes to its blocking wait for the flip event before its present, at `now`, with
/// the title's own interval `title`: how long the pacer holds it, or `None` where it does not hold (the
/// title's own wait then paces the frame as with the pacer off). [`released`] is to be told when the
/// frame went.
pub(crate) fn arrived(now: Instant, title: Duration) -> Option<Duration> {
    let title_us = title.as_micros().min(u128::from(u32::MAX)) as u32;
    let mut e = PACER.lock().unwrap_or_else(|p| p.into_inner());
    let held = e.arrived(now, title_us);
    HOLDING_US.store(if held.is_some() { e.interval_us } else { 0 }, Relaxed);
    held
}

impl Pacer {
    /// [`arrived`], of this state.
    fn arrived(&mut self, now: Instant, title_us: u32) -> Option<Duration> {
        let e = self;
        e.stats.frames += 1;
        e.line(now, title_us);
        e.target = None;
        let anchor = e.anchor?;
        let since = now.saturating_duration_since(anchor).as_micros() as u64;
        // A load or a hitch is no frame time and no late frame: it goes at once, and the schedule starts again.
        let hitch = since > HITCH_US;
        if !hitch {
            if e.natural.len() == NATURAL {
                e.natural.pop_front();
            }
            e.natural.push_back(since as u32);
            e.stats.natural.push(since as u32);
        }
        if !holds(e.interval_us, title_us) {
            e.unheld(title_us);
            // Holding starts with the next frame: this one was not measured against the interval.
            return None;
        } else if !hitch {
            let late = due(since, e.interval_us).1 > LATE_US;
            if !e.held(late, title_us) {
                return None;
            }
        }
        let interval = e.interval_us;
        if !holds(interval, title_us) {
            return None;
        }
        e.stats.least_us = if e.stats.least_us == 0 { interval } else { e.stats.least_us.min(interval) };
        e.stats.most_us = e.stats.most_us.max(interval);
        let (hold, late) = due(since, interval);
        if hold > 0 {
            e.stats.held += 1;
            e.stats.held_us += hold;
            e.stats.held_most_us = e.stats.held_most_us.max(hold);
            e.target = Some(anchor + Duration::from_micros(u64::from(interval)));
        } else if late > LATE_US && !hitch {
            e.stats.late += 1;
            e.stats.late_most_us = e.stats.late_most_us.max(late);
        }
        Some(Duration::from_micros(hold))
    }

    /// [`released`], of this state.
    fn released(&mut self, now: Instant) {
        let e = self;
        if let Some(went) = e.went.replace(now) {
            let gap = now.saturating_duration_since(went).as_micros() as u64;
            if gap <= HITCH_US {
                if e.gaps.len() == GAPS {
                    e.gaps.pop_front();
                }
                e.gaps.push_back(gap as u32);
            }
        }
        e.anchor = Some(match e.target.take() {
            Some(target) if now >= target && now - target < Duration::from_millis(2) => target,
            _ => now,
        });
    }
}

/// The frame [`arrived`] was asked about went at `now`: the next one's time counts from here. A held
/// frame counts as gone at its time on the schedule (the wait's few microseconds over do not add up); one
/// that was not held, or whose wait ended early or long after, at `now`.
pub(crate) fn released(now: Instant) {
    PACER.lock().unwrap_or_else(|p| p.into_inner()).released(now);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts() {
        for text in ["on", " ON ", "1", "true", "yes"] {
            assert_eq!(parse(text), Some(true), "{text}");
        }
        for text in ["off", "Off", "0", "false", "no"] {
            assert_eq!(parse(text), Some(false), "{text}");
        }
        for text in ["", "smooth", "even", "2", "60"] {
            assert_eq!(parse(text), None, "{text}");
        }
    }

    #[test]
    fn holding_starts_only_where_the_titles_own_wait_does_not_pace() {
        // An unpaced chain at the title's 16.7 ms: late frames and the queued ones behind them, mean 31 ms.
        // Held at the mean and 8 %, not at the 45 ms of its slow end.
        let swing: Vec<u32> = (0..30).map(|i| [45_000, 17_000, 31_000][i % 3]).collect();
        assert_eq!(engage(&swing, 16_667), Some(33_480));
        // A menu at 60 and a cutscene at 30: the title's own wait paces them.
        assert_eq!(engage(&[16_700; 30], 16_667), None);
        assert_eq!(engage(&[33_400; 30], 33_333), None);
        // A loading screen: frames on the title's interval and a few slow ones.
        let mut load = vec![16_700; 24];
        load.extend([200_000; 6]);
        assert_eq!(engage(&load, 16_667), None);
        // Mostly slow frames with a few very slow ones: no more than a fifth over the median.
        let mut uneven = vec![30_000; 24];
        uneven.extend([200_000; 6]);
        assert_eq!(engage(&uneven, 16_667), Some(38_880));
        // Never slower than 20 frames a second; nothing from no frames.
        assert_eq!(engage(&[90_000; 30], 16_667), Some(50_000));
        assert_eq!(engage(&[], 16_667), None);
    }

    #[test]
    fn the_interval_rises_at_once_and_falls_a_little_a_look() {
        // Late frames: the margin over the interval.
        assert_eq!(rise(32_000, None), 32_960);
        // Most frames late (the scene got heavier): the spread over what the chain keeps, if that is more.
        assert_eq!(rise(32_000, Some(40_000)), 43_200);
        assert_eq!(rise(32_000, Some(29_000)), 32_960);
        assert_eq!(rise(49_500, Some(60_000)), 50_000);
        // No late frame: down half a hundredth a look, three times that from the fifth look in a row.
        assert_eq!(fall(32_000, 0), 31_840);
        assert_eq!(fall(32_000, 3), 31_840);
        assert_eq!(fall(32_000, 4), 31_520);
    }

    #[test]
    fn no_credit_is_given_and_the_titles_own_wait_is_left_alone() {
        // On time: held for the rest of the interval. Late: not held, and late by the rest.
        assert_eq!(due(30_000, 33_000), (3_000, 0));
        assert_eq!(due(33_000, 33_000), (0, 0));
        assert_eq!(due(45_000, 33_000), (0, 12_000));
        // The frame after a late one counts from when the late one went: one that comes 21 ms later is held 12
        // ms, where a schedule with credit let it go at once.
        assert_eq!(due(21_000, 33_000).0, 12_000);
        // The title's own interval binds (a menu at 60, a cutscene at 30): nothing held.
        assert!(!holds(0, 16_667));
        assert!(!holds(16_900, 16_667));
        assert!(!holds(31_000, 33_333));
        assert!(holds(33_800, 16_667));
    }

    #[test]
    fn held_frames_are_let_go_when_they_come_much_quicker() {
        // The world's frames come to the wait after 16 ms; a menu's after 2.
        let mut natural = vec![16_000; 60];
        assert!(!let_go(&natural));
        natural.extend([2_000; 11]);
        assert!(!let_go(&natural));
        natural.push(2_500);
        assert!(let_go(&natural));
        // One of the world's among them, or too few frames to tell: held.
        natural.push(15_000);
        assert!(!let_go(&natural));
        assert!(!let_go(&[2_000; 20]));
        // The world's own swing (13 to 45 ms about a median of 25) is not that.
        let swing: Vec<u32> = (0..90).map(|i| [25_000, 13_000, 45_000, 26_000, 24_000][i % 5]).collect();
        assert!(!let_go(&swing));
    }

    /// The one test that turns the pacer on: the others work on states of their own.
    #[test]
    fn the_row_turns_the_pacer_on_and_off_at_once_and_it_starts_again_unheld() {
        let title = Duration::from_micros(16_667);
        // Frames that come 31 ms after the one before went, each let go when its hold is over; the last hold.
        let frames = |from: &mut Instant, n: usize| {
            let mut last = None;
            for _ in 0..n {
                *from += Duration::from_millis(31);
                last = arrived(*from, title);
                *from += last.unwrap_or_default();
                released(*from);
            }
            last
        };
        let unheld = |p: &Pacer| p.interval_us == 0 && p.anchor.is_none() && p.target.is_none() && p.went.is_none() && p.gaps.is_empty() && p.natural.is_empty() && p.stats.frames == 0 && p.logged.is_none();
        let state = || PACER.lock().unwrap_or_else(|p| p.into_inner());

        ask(true);
        assert!(asked());
        assert_eq!(status(), "Idle: the game is keeping a steady rate on its own.");
        let mut now = Instant::now();
        // Measured unheld first, then held: 8 % over the 31 ms the frames take.
        assert_eq!(frames(&mut now, 20), None);
        assert_eq!(frames(&mut now, 40), Some(Duration::from_micros(2_480)));
        assert_eq!(state().interval_us, 33_480);
        assert!(status().starts_with("Active: frames evenly spaced at 33.5 ms ("), "{}", status());
        // Asked for again: nothing learnt is dropped.
        ask(true);
        assert_eq!(state().interval_us, 33_480);

        // Off, with a frame held at that moment: no frame after it is asked about, and nothing is left.
        now += Duration::from_millis(31);
        assert!(arrived(now, title).is_some());
        ask(false);
        assert!(!asked());
        assert!(unheld(&state()));
        assert_eq!(status(), "");
        // The held frame goes (`crate::frame::wait` tells of it as it was asked about it).
        released(now + Duration::from_millis(2));

        // On again: what that frame left is dropped too; unheld, and measured from nothing.
        ask(true);
        assert!(unheld(&state()));
        assert_eq!(frames(&mut now, 20), None);
        assert_eq!(state().interval_us, 0);
        assert!(frames(&mut now, 40).is_some());
        ask(false);
        assert!(!asked() && unheld(&state()));
    }

    /// Runs `p` over frames that come `natural(i, interval)` after the one before went; the intervals held to.
    fn run(p: &mut Pacer, frames: usize, title_us: u32, natural: impl Fn(usize, u32) -> u32) -> Vec<u32> {
        (0..frames)
            .map(|i| {
                let since = natural(i, p.interval_us);
                if p.natural.len() == NATURAL {
                    p.natural.pop_front();
                }
                p.natural.push_back(since);
                if !holds(p.interval_us, title_us) {
                    p.unheld(title_us);
                } else {
                    p.held(due(u64::from(since), p.interval_us).1 > LATE_US, title_us);
                }
                // The time between frames let go: the interval when held on time, else the frame's own.
                let gap = if holds(p.interval_us, title_us) { since.max(p.interval_us) } else { since.max(title_us) };
                if p.gaps.len() == GAPS {
                    p.gaps.pop_front();
                }
                p.gaps.push_back(gap);
                p.interval_us
            })
            .collect()
    }

    #[test]
    fn the_pacer_finds_the_interval_a_scene_keeps_and_follows_it() {
        // A chain that keeps `keeps`: held to that or more its frames come after half of it, held to less it is
        // starved and they come after that and up to 6 ms more; unheld they swing about it.
        let scene = |keeps: u32| {
            move |i: usize, interval: u32| {
                if interval == 0 {
                    [keeps + 12_000, keeps - 12_000, keeps][i % 3]
                } else if interval >= keeps {
                    keeps / 2
                } else {
                    keeps + [0, 6_000][i % 2]
                }
            }
        };
        let mut p = Pacer::NEW;
        // Holding starts within 45 frames, at 8 % over the mean.
        let held = run(&mut p, 45, 16_667, scene(31_000));
        assert_eq!(held[28], 0);
        assert_eq!(*held.last().unwrap(), 33_480);
        // It settles within 4 % of what the scene keeps and stays, seldom under it.
        let held = run(&mut p, 3_000, 16_667, scene(31_000));
        assert!(held[600..].iter().all(|&us| (30_500..=31_000 * 104 / 100).contains(&us)), "{:?}", &held[600..640]);
        assert!(held[600..].iter().filter(|&&us| us < 31_000).count() < 2_400 / 20);
        // The scene gets heavier (40 ms): up within a second of frames.
        let held = run(&mut p, 30, 16_667, scene(40_000));
        assert!(*held.last().unwrap() >= 40_000, "{held:?}");
        // Lighter again (25 ms): down gradually, there within a minute and a half of frames, held all the way.
        let held = run(&mut p, 2_700, 16_667, scene(25_000));
        assert!(held[..30].iter().all(|&us| us > 39_000));
        assert!((24_500..=26_000).contains(held.last().unwrap()), "{}", held.last().unwrap());
        assert!(held.iter().all(|&us| us != 0));
        // A menu over the world (2 ms frames): let go at once, and not held again.
        let held = run(&mut p, 120, 16_667, |_, _| 2_000);
        assert!(held[QUICK_FRAMES..].iter().all(|&us| us == 0), "{:?}", &held[..20]);
    }
}

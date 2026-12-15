//! `LARP_SPEEDOMETER=1` (or `mph`; `kmh` for km/h): a box in the bottom right
//! corner of the output (an overlay panel, [`crate::overlay`]), shown only
//! while the player is in a vehicle. Off without the switch.
//!
//! `LARP_SPEEDOMETER_LAYOUT=dial` (the default) draws a round dial
//! ([`overlay::Dial`]): a rev counter (numbers in thousands, a red band from
//! the engine's top speed) where the player's gearbox is read, else a speed
//! scale; the gear in a ring at its centre, MAN or AUTO and the speed's units
//! beside it, and the speed always as the large number below. The NOS and
//! fuel levels are rounded bars curved round its left side. `man6` draws the
//! box described next.
//!
//! The box's layout is Manual 6's own box: the gear big on the left, MANUAL or AUTO
//! and the rpm on the right, the speed in the chosen units below, and a rev
//! bar (green, gold from 80 % of the top speed, red from 92 %) along the
//! bottom. The gear and revs are the player's gearbox as `larp_hle`'s
//! `manual_gearbox` reads it ([`crate::gearbox`]); where it reads none
//! (electric cars, bicycles, trains) the gear is a guess from the way the
//! vehicle goes (D, R or P) and the mode and revs are left out. A downshift
//! the gearbox refused turns the gear and the mode red. Under the box, a NOS
//! row once the vehicle aboard has shown NOS, and a fuel or battery row at a
//! car's wheel once its level has changed in the ride.
//!
//! The values are the title's globals, at offsets in its main image found
//! with a live memory scan (VIctory, 2026-11-29; speed checked against the
//! title's own speedometer on the mobility scooter, 2026-11-30). They are
//! for this build of the title; values that cannot be read or a flag other
//! than 1 hide the box. Read through the kernel (`ReadProcessMemory`), so
//! an address that is not mapped never faults.

use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows_sys::Win32::System::Threading::GetCurrentProcess;

use crate::GearboxShown;
use crate::overlay::{self, Band, Panel, Row, Span, Tone};

/// The aboard-a-vehicle byte, as an offset in the title's main image: 1 in a
/// car and in a train's car, 0 on foot.
const ABOARD: usize = 0x856_87f7;
/// The speed of the car or train the player is in (f32, metres a second).
const SPEED: usize = 0x9e2_a960;
/// The velocity (three f32, metres a second, world axes) whose length is
/// [`SPEED`].
const VELOCITY: usize = 0x9e2_a954;
/// A unit vector along which the player's vehicle faces, in the velocity's
/// axes: with the velocity driving forward, against it reversing.
const HEADING: usize = 0x856_8800;
/// The NOS left in the vehicle (f32, 1 full, 0 empty): 0 in cars without
/// NOS. No byte says the car has NOS, so the row shows once this is above 0
/// aboard.
const NOS: usize = 0x74d_fc8c;
/// The fuel or battery left in the vehicle driven (f32, 1 full, 0 empty): it
/// falls only while the car moves and follows the car driven.
const FUEL: usize = 0x74d_fc80;
/// 4 in an electric car, 0 in a gas one (seen 6 in one electric car, so this
/// is a guess that may show a gas row there).
const ENGINE: usize = 0x74d_fc9c;
const ENGINE_ELECTRIC: u8 = 4;
/// 1 while the player is at a car's wheel, 0 on a train: the fuel row shows
/// only at a wheel.
const AT_WHEEL: usize = 0x74e_1760;
/// Faster than any vehicle: a value above it is not a speed.
const MAX_SPEED: f32 = 150.0;
/// The gear shows D when the vehicle goes forward faster than this (metres a
/// second), R when it goes backward faster, else P.
const MOVING: f32 = 0.1;

/// How often the box is read and made anew, at most.
const EVERY: Duration = Duration::from_millis(50);
/// The box's width in characters.
const COLUMNS: u16 = 14;
/// Rev bar's height before scaling.
const BAR: u8 = 8;
const GREEN: [u8; 3] = [92, 222, 130];
const GOLD: [u8; 3] = [255, 196, 92];
const RED: [u8; 3] = [235, 84, 72];
const ORANGE: [u8; 3] = [255, 150, 60];
const BLUE: [u8; 3] = [120, 190, 255];
const WHITE: [u8; 3] = [240, 244, 250];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Units {
    Mph,
    Kmh,
}

impl Units {
    fn per_metre_a_second(self) -> f32 {
        match self {
            Units::Mph => 2.236_936,
            Units::Kmh => 3.6,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Units::Mph => "MPH",
            Units::Kmh => "KM/H",
        }
    }

    /// The dial's scale where the revs are not read: a numbered tick every
    /// 20, the band red from 72 % of the sweep.
    fn scale(self) -> overlay::Scale {
        let top = match self {
            Units::Mph => 160,
            Units::Kmh => 260,
        };
        overlay::Scale { top, step: 20, per: 1, red: 720 }
    }
}

/// The units `LARP_SPEEDOMETER` asks for; none: off.
fn units() -> Option<Units> {
    static SET: OnceLock<Option<Units>> = OnceLock::new();
    *SET.get_or_init(|| {
        let set = std::env::var("LARP_SPEEDOMETER").unwrap_or_default();
        let units = match set.trim().to_ascii_lowercase().as_str() {
            "1" | "mph" => Some(Units::Mph),
            "kmh" => Some(Units::Kmh),
            _ => None,
        };
        if let Some(units) = units {
            tracing::info!(?units, "speedometer on (LARP_SPEEDOMETER): drawn while in a vehicle");
        }
        units
    })
}

/// Which speedometer is drawn (`LARP_SPEEDOMETER_LAYOUT`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Layout {
    Dial,
    Man6,
}

fn layout() -> Layout {
    static SET: OnceLock<Layout> = OnceLock::new();
    *SET.get_or_init(|| {
        let set = std::env::var("LARP_SPEEDOMETER_LAYOUT").unwrap_or_default();
        match set.trim().to_ascii_lowercase().as_str() {
            "" | "dial" => Layout::Dial,
            "man6" => Layout::Man6,
            other => {
                tracing::warn!(value = other, "LARP_SPEEDOMETER_LAYOUT: want dial or man6; dial kept");
                Layout::Dial
            }
        }
    })
}

/// How much of the way to the value read the needle moves at each reading.
const NEEDLE_EASE: f32 = 0.5;

/// `size_of::<T>()` bytes of the title's memory at `at`, if they are there.
fn read<T: Copy + Default>(at: usize) -> Option<T> {
    let mut value = T::default();
    let mut got = 0;
    // SAFETY: reads this process's own memory into `value`; the kernel
    // reports pages that are not there instead of faulting.
    let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), at as *const _, (&raw mut value).cast(), size_of::<T>(), &mut got) };
    (ok != 0 && got == size_of::<T>()).then_some(value)
}

/// A reading that is a plausible speed, metres a second.
fn plausible_speed(reading: f32) -> Option<f32> {
    let speed = reading.abs();
    (speed.is_finite() && speed <= MAX_SPEED).then_some(speed)
}

/// The vehicle's speed in metres a second, when the player is aboard one.
fn vehicle_speed(base: usize) -> Option<f32> {
    if read::<u8>(base + ABOARD)? != 1 {
        return None;
    }
    plausible_speed(read::<f32>(base + SPEED)?)
}

/// The vehicle's speed along the way it faces (metres a second; below 0
/// reversing), or None when it cannot be read.
fn forward_speed(base: usize) -> Option<f32> {
    let v = read::<[f32; 3]>(base + VELOCITY)?;
    let h = read::<[f32; 3]>(base + HEADING)?;
    let d = v[0] * h[0] + v[1] * h[1] + v[2] * h[2];
    d.is_finite().then_some(d)
}

/// The gear letter for a speed along the vehicle's heading, and whether
/// brake/reverse is held: R only going backward with it held (rolling back
/// without it is D, the gear the car is in).
fn gear(forward: Option<f32>, speed: f32, reversing: bool) -> char {
    match forward {
        Some(f) if f < -MOVING && reversing => 'R',
        Some(f) if f.abs() > MOVING => 'D',
        Some(_) => 'P',
        // No heading: D or P from the speed alone.
        None if speed > MOVING => 'D',
        None => 'P',
    }
}

/// The gear's text: the car's own gear when its gearbox is read (R; P
/// standing still in automatic, as the cluster shows it; else the number),
/// else the guess from the way the vehicle goes.
fn gear_text(gearbox: Option<GearboxShown>, forward: Option<f32>, speed: f32, reversing: bool) -> String {
    match gearbox {
        Some(g) if g.gear == 0 => "R".to_owned(),
        Some(g) if !g.manual && speed <= MOVING => "P".to_owned(),
        Some(g) => g.gear.to_string(),
        None => gear(forward, speed, reversing).to_string(),
    }
}

/// How far the revs are to the engine's top speed, 0 to 1; 0 when unknown.
fn rev_share(gearbox: Option<GearboxShown>) -> f32 {
    match gearbox {
        Some(g) if g.redline_rpm > 0 => (g.rpm as f32 / g.redline_rpm as f32).clamp(0.0, 1.0),
        _ => 0.0,
    }
}

/// A share of a track as its 65,535ths.
fn part(share: f32) -> u16 {
    (share.clamp(0.0, 1.0) * f32::from(u16::MAX)).round() as u16
}

/// The rev bar's parts for a share of the top speed: green to 80 %, gold to
/// 92 %, red above.
fn rev_parts(share: f32) -> Vec<(u16, [u8; 3])> {
    let mut parts = vec![(part(share.min(0.8)), GREEN)];
    if share > 0.8 {
        parts.push((part(share.min(0.92) - 0.8), GOLD));
    }
    if share > 0.92 {
        parts.push((part(share - 0.92), RED));
    }
    parts
}

fn text(column: u16, text: impl Into<String>, tone: Tone) -> Span {
    Span { column, text: text.into(), tone }
}

fn row(band: Band, spans: Vec<Span>) -> Row {
    Row { band, spans }
}

/// A row of a level: its label and percent, and a bar under it.
fn level_rows(label: &str, level: f32, colour: [u8; 3]) -> [Row; 2] {
    let percent = (level * 100.0).round() as u32;
    [
        row(Band::Plain, vec![text(0, label, Tone::Rgb(colour)), text(COLUMNS - 4, format!("{percent:>3}%"), Tone::Rgb(WHITE))]),
        row(Band::Meter { parts: vec![(part(level), colour)], mark: None, thick: BAR }, Vec::new()),
    ]
}

/// What the box is made from, read from the title.
#[derive(Clone, Copy, Debug)]
struct Reading {
    /// Metres a second.
    speed: f32,
    forward: Option<f32>,
    gearbox: Option<GearboxShown>,
    reversing: bool,
    /// The NOS level, once the vehicle has shown NOS.
    nos: Option<f32>,
    /// The fuel level and whether the car is electric, at a wheel once the
    /// level has changed in this ride.
    fuel: Option<(f32, bool)>,
}

/// The box for a reading.
fn panel(r: &Reading, units: Units) -> Panel {
    let alert = r.gearbox.is_some_and(|g| g.refused);
    let gear_tone = if alert { Tone::Rgb(RED) } else { Tone::Rgb(WHITE) };
    let mut head = vec![text(0, gear_text(r.gearbox, r.forward, r.speed, r.reversing), gear_tone)];
    if let Some(g) = r.gearbox {
        head.push(text(3, if g.manual { "MANUAL" } else { "AUTO" }, if alert { Tone::Rgb(RED) } else { Tone::Rgb(ORANGE) }));
        head.push(text(COLUMNS - 4, format!("{:>4}", (g.rpm + 5) / 10 * 10), Tone::Value));
    }
    let shown = (r.speed * units.per_metre_a_second()).round() as u32;
    let mut rows = vec![
        row(Band::Head, head),
        row(Band::Head, vec![text(0, format!("{shown:>3}"), Tone::Rgb(WHITE)), text(7, units.label(), Tone::Rgb(GREEN))]),
        row(Band::Meter { parts: rev_parts(rev_share(r.gearbox)), mark: None, thick: BAR }, Vec::new()),
    ];
    if let Some(level) = r.nos {
        rows.extend(level_rows("NOS", level, BLUE));
    }
    if let Some((level, electric)) = r.fuel {
        rows.extend(level_rows(if electric { "CHARGE" } else { "FUEL" }, level, if electric { GREEN } else { GOLD }));
    }
    Panel { columns: COLUMNS, rows }
}

/// The rev counter's scale for an engine whose top speed is `redline` rpm:
/// thousands numbered, a thousand of room above the redline, where the red
/// band begins.
fn rpm_scale(redline: u32) -> overlay::Scale {
    let thousands = redline.div_ceil(1000).max(3) + 1;
    // Past 9000 rpm every other thousand is numbered, or the numbers crowd.
    let (top, step) = if thousands > 9 { (thousands.next_multiple_of(2) * 1000, 2000) } else { (thousands * 1000, 1000) };
    let top = top.min(u32::from(u16::MAX));
    overlay::Scale { top: top as u16, step: step as u16, per: 1000, red: (redline as f32 / top as f32 * 1000.0).round() as u16 }
}

/// What the dial's needle shows and on which scale: the engine's revs where
/// the player's gearbox is read, else the speed in the units (electric cars,
/// bicycles and trains have no gearbox read). The flag says which it is.
fn dial_reading(r: &Reading, units: Units) -> (overlay::Scale, f32, bool) {
    match r.gearbox.filter(|g| g.redline_rpm >= 1000) {
        Some(g) => (rpm_scale(g.redline_rpm), g.rpm as f32, true),
        None => (units.scale(), r.speed * units.per_metre_a_second(), false),
    }
}

/// The dial for a reading, on `scale` with its needle at `needle` (the
/// scale's own units); the speed is always the large number.
fn dial_panel(r: &Reading, units: Units, scale: overlay::Scale, needle: f32) -> Panel {
    let mut gauges = Vec::new();
    if let Some(level) = r.nos {
        gauges.push(overlay::Level { kind: overlay::Kind::Nos, percent: (level * 100.0).round() as u8 });
    }
    if let Some((level, electric)) = r.fuel {
        let kind = if electric { overlay::Kind::Charge } else { overlay::Kind::Fuel };
        gauges.push(overlay::Level { kind, percent: (level * 100.0).round() as u8 });
    }
    let dial = overlay::Dial {
        scale,
        needle: (needle / f32::from(scale.top) * 1000.0).round().clamp(0.0, 1000.0) as u16,
        gear: gear_text(r.gearbox, r.forward, r.speed, r.reversing),
        manual: r.gearbox.map(|g| g.manual),
        speed: (r.speed * units.per_metre_a_second()).round() as u32,
        unit: units.label(),
        alert: r.gearbox.is_some_and(|g| g.refused),
        gauges,
    };
    // The dial and its bars as wide as they are, in the grid's columns.
    let columns = dial.width().div_ceil(12) as u16;
    Panel { columns, rows: vec![row(Band::Dial(dial), Vec::new())] }
}

/// What `LARP_SPEEDOMETER_DEMO=1` shows while the player is on foot, to see the
/// speedometer without a vehicle.
const DEMO: Reading = Reading {
    speed: 25.5,
    forward: Some(25.5),
    gearbox: Some(GearboxShown { gear: 3, manual: true, rpm: 3400, redline_rpm: 7000, refused: false }),
    reversing: false,
    nos: Some(0.64),
    fuel: Some((0.38, false)),
};

fn demo() -> bool {
    static SET: OnceLock<bool> = OnceLock::new();
    *SET.get_or_init(|| std::env::var("LARP_SPEEDOMETER_DEMO").is_ok_and(|v| v.trim() == "1"))
}

/// What is kept from one frame to the next.
#[derive(Default)]
struct State {
    last: Option<Instant>,
    /// The dial's needle, in its scale's units: it eases to the value read.
    needle: f32,
    /// Whether that scale is the revs (else the speed): a change puts the
    /// needle straight at the new value.
    needle_revs: bool,
    /// The gearbox as last read this ride: the reading goes stale while the
    /// game is paused (its physics does not run), and the dial stays on revs.
    gearbox: Option<GearboxShown>,
    /// What is shown now; none: hidden.
    shown: Option<Panel>,
    nos_seen: bool,
    /// The fuel level when this ride began, and whether it has changed since.
    fuel_start: Option<f32>,
    fuel_seen: bool,
}

static STATE: Mutex<State> = Mutex::new(State {
    last: None,
    needle: 0.0,
    needle_revs: false,
    gearbox: None,
    shown: None,
    nos_seen: false,
    fuel_start: None,
    fuel_seen: false,
});

impl State {
    /// What the title says now, if the player is in a vehicle.
    fn read(&mut self, base: usize) -> Option<Reading> {
        let Some(speed) = vehicle_speed(base) else {
            return demo().then_some(DEMO);
        };
        let nos = read::<f32>(base + NOS).filter(|l| l.is_finite()).map_or(0.0, |l| l.clamp(0.0, 1.0));
        self.nos_seen |= nos > 0.0;
        let fuel = (read::<u8>(base + AT_WHEEL) == Some(1))
            .then(|| read::<f32>(base + FUEL))
            .flatten()
            .filter(|l| l.is_finite())
            .map(|l| l.clamp(0.0, 1.0))
            .and_then(|level| {
                let start = *self.fuel_start.get_or_insert(level);
                self.fuel_seen |= (level - start).abs() > 1e-4;
                self.fuel_seen.then_some((level, read::<u8>(base + ENGINE) == Some(ENGINE_ELECTRIC)))
            });
        Some(Reading {
            speed,
            forward: forward_speed(base),
            gearbox: self.gearbox(),
            reversing: crate::brake(),
            nos: self.nos_seen.then_some(nos),
            fuel,
        })
    }

    /// The player's gearbox now, else as last read this ride, with no
    /// downshift refused (that flash is gone).
    fn gearbox(&mut self) -> Option<GearboxShown> {
        match crate::gearbox() {
            Some(g) => {
                self.gearbox = Some(g);
                Some(g)
            }
            None => self.gearbox.map(|g| GearboxShown { refused: false, ..g }),
        }
    }

    /// Out of the vehicle: what a ride found is forgotten.
    fn left(&mut self) {
        self.gearbox = None;
        self.needle = 0.0;
        self.nos_seen = false;
        self.fuel_start = None;
        self.fuel_seen = false;
    }
}

/// One of the title's frames reached the host's present: the box is made
/// anew if it changed.
pub(crate) fn frame() {
    let Some(units) = units() else { return };
    let Some(base) = crate::title_image() else { return };
    let mut state = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    let now = Instant::now();
    if state.last.is_some_and(|at| now.duration_since(at) < EVERY) {
        return;
    }
    state.last = Some(now);
    match state.read(base) {
        Some(reading) => {
            let panel = match layout() {
                Layout::Man6 => panel(&reading, units),
                Layout::Dial => {
                    let (scale, value, revs) = dial_reading(&reading, units);
                    if state.needle_revs != revs {
                        state.needle = value;
                        state.needle_revs = revs;
                    }
                    state.needle += (value - state.needle) * NEEDLE_EASE;
                    dial_panel(&reading, units, scale, state.needle)
                }
            };
            if state.shown.as_ref() != Some(&panel) {
                overlay::show_gauge(panel.clone());
                state.shown = Some(panel);
            }
        }
        None => {
            state.left();
            if state.shown.take().is_some() {
                overlay::hide_gauge();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn box_(gear: u8, manual: bool) -> Option<GearboxShown> {
        Some(GearboxShown { gear, manual, rpm: 3000, redline_rpm: 6000, refused: false })
    }

    #[test]
    fn the_gear_is_the_cars_own_when_its_gearbox_is_read() {
        assert_eq!(gear_text(box_(0, false), Some(1.0), 5.0, false), "R");
        assert_eq!(gear_text(box_(1, false), None, 0.0, false), "P");
        assert_eq!(gear_text(box_(1, true), None, 0.0, false), "1");
        assert_eq!(gear_text(box_(4, false), Some(9.0), 20.0, false), "4");
    }

    #[test]
    fn the_gear_follows_the_way_the_vehicle_goes() {
        assert_eq!(gear(Some(5.0), 5.0, false), 'D');
        assert_eq!(gear(Some(-5.0), 5.0, true), 'R');
        assert_eq!(gear(Some(-5.0), 5.0, false), 'D');
        assert_eq!(gear(Some(0.0), 0.0, false), 'P');
        assert_eq!(gear(None, 3.0, false), 'D');
        assert_eq!(gear(None, 0.0, false), 'P');
    }

    #[test]
    fn only_plausible_readings_are_speeds() {
        assert_eq!(plausible_speed(-4.0), Some(4.0));
        assert_eq!(plausible_speed(f32::NAN), None);
        assert_eq!(plausible_speed(1.0e6), None);
    }

    #[test]
    fn the_rev_bar_is_the_share_of_the_top_speed() {
        assert_eq!(rev_share(None), 0.0);
        assert_eq!(rev_share(box_(1, true)), 0.5);
        let low = rev_parts(0.5);
        assert_eq!(low.len(), 1);
        let high = rev_parts(0.95);
        assert_eq!(high.iter().map(|p| p.1).collect::<Vec<_>>(), [GREEN, GOLD, RED]);
        let total: u32 = high.iter().map(|p| u32::from(p.0)).sum();
        assert!(total.abs_diff(u32::from(part(0.95))) <= 2);
    }

    #[test]
    fn a_refused_downshift_reddens_the_gear() {
        let mut g = box_(3, true).expect("a gearbox");
        g.refused = true;
        let r = Reading { speed: 10.0, forward: Some(10.0), gearbox: Some(g), reversing: false, nos: None, fuel: None };
        let p = panel(&r, Units::Mph);
        assert_eq!(p.rows[0].spans[0].tone, Tone::Rgb(RED));
        assert_eq!(p.rows.len(), 3);
    }

    #[test]
    fn nos_and_fuel_add_rows() {
        let r = Reading { speed: 0.0, forward: None, gearbox: None, reversing: false, nos: Some(0.5), fuel: Some((0.25, true)) };
        let p = panel(&r, Units::Kmh);
        assert_eq!(p.rows.len(), 7);
        assert_eq!(p.rows[3].spans[0].text, "NOS");
        assert_eq!(p.rows[5].spans[0].text, "CHARGE");
    }
}

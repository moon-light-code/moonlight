//! The speedometer's round dial (`LARP_SPEEDOMETER_LAYOUT=dial`), drawn on
//! the processor into the panel's picture: an open arc of ticks with the
//! scale's numbers inside it and a red band at its end, a thin needle, the
//! gear in a ring at the centre with MAN or AUTO on its left and the speed's
//! units on its right, and the speed in large slanted digits below, the
//! leading zeros dim. The NOS and fuel levels are rounded bars curved round
//! the dial's left side, each with an icon and its percent under the dial.
//! The letters are the overlay's own font.
//!
//! The picture has an alpha channel: only what is drawn is opaque, the rest
//! shows the game through it (a faint dark disc keeps the numbers legible).

use super::{CELL_W, font};

/// The dial's square, in the units it is designed in.
const SIZE: f32 = 156.0;
/// The panel's pixels before scaling for one of the designed units: the
/// corner panel is drawn at three quarters of a pixel for each of its own.
const ZOOM: f32 = 4.0 / 3.0;

/// The dial's own height, and the strip under it that the bars' readouts
/// stand in, in the panel's units before scaling.
pub(super) const DIAL_HEIGHT: f32 = SIZE * ZOOM;
const READOUT_H: f32 = 26.0;
/// The dial and the strip, in the panel's units before scaling.
pub(super) const HEIGHT: u32 = ((SIZE + READOUT_H) * ZOOM + 0.5) as u32;
/// A readout (icon, then the percent) and the gap between two, in the
/// designed units.
const READOUT_W: f32 = 41.0;
const READOUT_GAP: f32 = 5.0;
const ICON: f32 = 14.0;

/// The dial's radius, and the bars that curve round its left side: each is
/// `BAR` thick with `BAR_GAP` between it and the dial or the bar inside it,
/// over the sweep from `BAR_FROM` to `BAR_TO` (clockwise from 3 o'clock:
/// bottom left to top left, round ends).
const RADIUS: f32 = SIZE * 0.5 * 0.96;
const BAR: f32 = 5.0;
const BAR_GAP: f32 = 4.0;
const BAR_FROM: f32 = 125.0 * std::f32::consts::PI / 180.0;
const BAR_TO: f32 = 235.0 * std::f32::consts::PI / 180.0;

/// Where the dial's scale starts (degrees clockwise from 3 o'clock) and how
/// far it sweeps: from bottom left over the top to bottom right.
const START: f32 = 135.0 * std::f32::consts::PI / 180.0;
const SWEEP: f32 = 270.0 * std::f32::consts::PI / 180.0;
const TAU: f32 = std::f32::consts::TAU;
/// The ticks between one number and the next, counting the numbered one.
const SUBS: f32 = 5.0;
/// How far the speed's digits and the units lean (a glyph row's width for each row of height).
const SLANT: f32 = 0.2;

/// The dial's scale: 0 to `top`, a numbered tick every `step` (the number is
/// the value over `per`), the band at its end red from `red` (thousandths of
/// the sweep).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Scale {
    pub top: u16,
    pub step: u16,
    pub per: u16,
    pub red: u16,
}

/// What a bar measures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Nos,
    Fuel,
    Charge,
}

/// A bar's level, in percent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Level {
    pub kind: Kind,
    pub percent: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dial {
    pub scale: Scale,
    /// Where the needle stands on the sweep, in thousandths.
    pub needle: u16,
    pub gear: String,
    /// Manual or automatic, when the gearbox is read.
    pub manual: Option<bool>,
    /// The speed, in the units `unit` names.
    pub speed: u32,
    pub unit: &'static str,
    /// A downshift was refused: the gear's ring goes red.
    pub alert: bool,
    /// The bars, the first nearest the dial.
    pub gauges: Vec<Level>,
}

/// The middle of bar `i`'s width, from the dial's centre.
fn bar_radius(i: usize) -> f32 {
    RADIUS + BAR_GAP + BAR / 2.0 + (BAR + BAR_GAP) * i as f32
}

impl Dial {
    /// The width of the dial and the bars round it in the panel's units
    /// before scaling: the bars stand out past the dial's left edge.
    pub fn width(&self) -> u32 {
        let out = match self.gauges.len() {
            0 => 0.0,
            n => {
                let readouts = n as f32 * (READOUT_W + READOUT_GAP) + READOUT_GAP - SIZE / 2.0;
                (bar_radius(n - 1) + BAR / 2.0 - SIZE / 2.0).max(readouts).ceil() + 1.0
            }
        };
        ((SIZE + out) * ZOOM).round() as u32
    }
}

type Rgb = [f32; 3];

const DIM: Rgb = [0.17, 0.19, 0.25];
const TICK: Rgb = [0.82, 0.84, 0.88];
const BAND: Rgb = [0.93, 0.27, 0.35];
const NEEDLE: Rgb = [0.96, 0.97, 0.99];
const GEAR: Rgb = [0.24, 0.90, 0.60];
const GEAR_ALERT: Rgb = [1.0, 0.30, 0.26];
const WHITE: Rgb = [240.0 / 255.0, 244.0 / 255.0, 250.0 / 255.0];
const ZEROS: Rgb = [0.43, 0.45, 0.50];
const LABEL: Rgb = [176.0 / 255.0, 184.0 / 255.0, 198.0 / 255.0];
const MANUAL: Rgb = [1.0, 150.0 / 255.0, 60.0 / 255.0];
const NOS: Rgb = [120.0 / 255.0, 190.0 / 255.0, 1.0];
const FUEL: Rgb = [1.0, 196.0 / 255.0, 92.0 / 255.0];
const CHARGE: Rgb = [110.0 / 255.0, 235.0 / 255.0, 140.0 / 255.0];
const GLASS: Rgb = [0.0, 0.0, 0.0];

fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    std::array::from_fn(|n| a[n] + (b[n] - a[n]) * t)
}

fn smooth(from: f32, to: f32, x: f32) -> f32 {
    let t = ((x - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// 1 inside, 0 outside, a pixel wide edge at `edge` from the shape's middle.
fn inside(dist: f32, edge: f32) -> f32 {
    1.0 - smooth(edge - 0.75, edge + 0.75, dist)
}

/// How far along the scale a direction from the centre is, 0 at its start, 1
/// at its end; a little below 0 just before its start, above 1 past its end.
fn along_scale(dx: f32, dy: f32) -> f32 {
    let mut angle = (dy.atan2(dx) - START).rem_euclid(TAU);
    if angle > TAU - 0.06 {
        angle -= TAU;
    }
    angle / SWEEP
}

/// The panel's picture, drawn on.
struct Canvas<'a> {
    pixels: &'a mut [[u8; 3]],
    /// Each pixel's coverage, 255 where it is wholly the picture's: the
    /// colours are not weighted by it.
    alpha: &'a mut [u8],
    width: i32,
    height: i32,
}

impl Canvas<'_> {
    /// `colour` at coverage `alpha` over the pixel at `(x, y)`.
    fn over(&mut self, x: i32, y: i32, colour: Rgb, alpha: f32) {
        if alpha <= 0.0 || x < 0 || y < 0 || x >= self.width || y >= self.height {
            return;
        }
        let at = (y * self.width + x) as usize;
        let a = alpha.min(1.0);
        let behind = f32::from(self.alpha[at]) / 255.0;
        let out = a + behind * (1.0 - a);
        if out <= 0.0 {
            return;
        }
        let under = &mut self.pixels[at];
        for n in 0..3 {
            let was = f32::from(under[n]) / 255.0;
            under[n] = ((colour[n] * a + was * behind * (1.0 - a)) / out * 255.0).round().clamp(0.0, 255.0) as u8;
        }
        self.alpha[at] = (out * 255.0).round().clamp(0.0, 255.0) as u8;
    }

    /// The rectangle from `(x0, y0)` to `(x1, y1)`, its edges anti-aliased.
    fn rect(&mut self, (x0, y0): (f32, f32), (x1, y1): (f32, f32), colour: Rgb, alpha: f32) {
        for y in y0.floor() as i32..y1.ceil() as i32 {
            let high = (y1.min(y as f32 + 1.0) - y0.max(y as f32)).max(0.0);
            for x in x0.floor() as i32..x1.ceil() as i32 {
                let wide = (x1.min(x as f32 + 1.0) - x0.max(x as f32)).max(0.0);
                self.over(x, y, colour, wide * high * alpha);
            }
        }
    }

    /// The polygon of `points` (even-odd), four samples a pixel each way.
    fn polygon(&mut self, points: &[(f32, f32)], colour: Rgb) {
        let (mut lo, mut hi) = ((f32::MAX, f32::MAX), (f32::MIN, f32::MIN));
        for &(x, y) in points {
            lo = (lo.0.min(x), lo.1.min(y));
            hi = (hi.0.max(x), hi.1.max(y));
        }
        let inside = |px: f32, py: f32| {
            let mut crossings = 0;
            for (i, &(ax, ay)) in points.iter().enumerate() {
                let (bx, by) = points[(i + 1) % points.len()];
                if (ay > py) != (by > py) && px < ax + (py - ay) / (by - ay) * (bx - ax) {
                    crossings += 1;
                }
            }
            crossings % 2 == 1
        };
        for y in lo.1.floor() as i32..hi.1.ceil() as i32 {
            for x in lo.0.floor() as i32..hi.0.ceil() as i32 {
                let mut hit = 0;
                for sy in 0..4 {
                    for sx in 0..4 {
                        hit += u32::from(inside(x as f32 + (sx as f32 + 0.5) / 4.0, y as f32 + (sy as f32 + 0.5) / 4.0));
                    }
                }
                self.over(x, y, colour, hit as f32 / 16.0);
            }
        }
    }

    /// Calls `each` with the pixel, its offset from `centre` and its distance
    /// from it, for the pixels within a pixel and a half of `radius`.
    fn disc(&mut self, (cx, cy): (f32, f32), radius: f32, mut each: impl FnMut(&mut Self, i32, i32, f32, f32, f32)) {
        let reach = radius + 2.0;
        for y in (cy - reach).floor() as i32..=(cy + reach).ceil() as i32 {
            for x in (cx - reach).floor() as i32..=(cx + reach).ceil() as i32 {
                let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
                let r = (dx * dx + dy * dy).sqrt();
                if r <= radius + 1.5 {
                    each(self, x, y, dx, dy, r);
                }
            }
        }
    }

    /// The runs of text one after another, centred on `centre`, their cells'
    /// top at `top`; a pixel of the font is `size` pixels of the picture, and
    /// `slant` leans the letters to the right. A glyph's pixels are laid over
    /// the picture by how much of each of the picture's they cover.
    fn text(&mut self, runs: &[(&str, Rgb)], centre: f32, top: f32, size: f32, slant: f32) {
        let cell = CELL_W as f32 * size;
        let count: usize = runs.iter().map(|(text, _)| text.chars().count()).sum();
        let mut left = centre - cell * count as f32 / 2.0;
        for (text, colour) in runs {
            for c in text.chars() {
                if c != ' ' {
                    self.glyph(font::glyph(c), left + size, top, size, slant, *colour);
                }
                left += cell;
            }
        }
    }

    fn glyph(&mut self, glyph: [[bool; 10]; 18], left: f32, top: f32, size: f32, slant: f32, colour: Rgb) {
        let (wide, tall) = (glyph[0].len() as f32, glyph.len() as f32);
        // A row's baseline: the glyph's fourteenth row; rows above it lean right.
        let lean = |v: f32| slant * (14.0 - v);
        let spread = (slant * 14.0 * size).ceil() as i32 + 1;
        for y in top.floor() as i32..(top + tall * size).ceil() as i32 {
            let (v0, v1) = ((y as f32 - top) / size, (y as f32 + 1.0 - top) / size);
            let shift = lean((v0 + v1) / 2.0);
            for x in left.floor() as i32 - spread..(left + wide * size).ceil() as i32 + spread {
                let (u0, u1) = ((x as f32 - left) / size - shift, (x as f32 + 1.0 - left) / size - shift);
                let mut cover = 0.0f32;
                for (gy, row) in glyph.iter().enumerate().take(v1.ceil().max(0.0) as usize).skip(v0.max(0.0) as usize) {
                    let high = v1.min(gy as f32 + 1.0) - v0.max(gy as f32);
                    for (gx, &set) in row.iter().enumerate().take(u1.ceil().max(0.0) as usize).skip(u0.max(0.0) as usize) {
                        if set {
                            cover += high * (u1.min(gx as f32 + 1.0) - u0.max(gx as f32));
                        }
                    }
                }
                self.over(x, y, colour, cover / ((u1 - u0) * (v1 - v0)));
            }
        }
    }
}

/// Draws `dial` with its top left at `(left, top)` in the picture of
/// `width` x `height` pixels, a unit before scaling being `k` pixels, in a
/// panel `canvas` units wide before scaling; the dial stands at its right end.
pub(super) fn draw(
    pixels: &mut [[u8; 3]],
    alpha: &mut [u8],
    (width, height): (u32, u32),
    (left, top): (f32, f32),
    k: f32,
    canvas: f32,
    dial: &Dial,
) {
    let mut c = Canvas { pixels, alpha, width: width as i32, height: height as i32 };
    let unit = k * ZOOM;
    let dial_x = canvas / ZOOM - SIZE;
    let origin = (left + dial_x * unit, top);
    let centre = (origin.0 + SIZE * unit / 2.0, origin.1 + SIZE * unit / 2.0);
    for (i, level) in dial.gauges.iter().enumerate() {
        bar(&mut c, centre, bar_radius(i) * unit, unit, *level);
        // Its readout under the dial, the first nearest the dial's middle.
        let right = (centre.0 - origin.0) / unit - READOUT_GAP - i as f32 * (READOUT_W + READOUT_GAP);
        readout(&mut c, (origin.0 + (right - READOUT_W) * unit, origin.1 + (SIZE + 4.0) * unit), unit, *level);
    }
    face(&mut c, centre, unit, dial);
}

/// The icon of what a bar measures in the box `ICON` wide and 16 high at
/// `(x, y)`, then its percent.
fn readout(c: &mut Canvas, (x, y): (f32, f32), unit: f32, level: Level) {
    let at = |dx: f32, dy: f32| (x + dx * unit, y + dy * unit);
    match level.kind {
        Kind::Nos => {
            // A bottle: body, neck, cap.
            c.rect(at(3.0, 5.0), at(11.0, 16.0), NOS, 1.0);
            c.rect(at(5.5, 2.0), at(8.5, 5.0), NOS, 1.0);
            c.rect(at(4.5, 0.5), at(9.5, 2.0), NOS, 1.0);
            c.rect(at(5.0, 8.0), at(9.0, 9.2), GLASS, 0.7);
        }
        Kind::Fuel => {
            // A pump: body with its window, base, hose and nozzle.
            c.rect(at(1.0, 0.0), at(9.0, 14.0), FUEL, 1.0);
            c.rect(at(2.5, 2.0), at(7.5, 6.0), GLASS, 0.75);
            c.rect(at(0.0, 14.0), at(10.0, 16.0), FUEL, 1.0);
            c.rect(at(9.0, 3.0), at(11.0, 5.0), FUEL, 1.0);
            c.rect(at(11.0, 3.0), at(13.0, 12.0), FUEL, 1.0);
            c.rect(at(10.0, 10.5), at(14.0, 12.5), FUEL, 1.0);
        }
        Kind::Charge => {
            let points: Vec<(f32, f32)> =
                [(9.0, 0.0), (1.0, 9.0), (6.0, 9.0), (4.0, 16.0), (13.0, 6.0), (8.0, 6.0), (11.0, 0.0)].iter().map(|&(dx, dy)| at(dx, dy)).collect();
            c.polygon(&points, CHARGE);
        }
    }
    let size = 0.5 * unit;
    let text = format!("{}%", level.percent.min(100));
    let wide = text.chars().count() as f32 * CELL_W as f32 * size;
    c.text(&[(&text, WHITE)], x + (ICON + 4.0) * unit + wide / 2.0, y + 3.5 * unit, size, 0.0);
}

/// How far `(dx, dy)` from the arc's centre is from the arc of radius `rc`
/// between angles `from` and `to` (round ended).
fn arc_distance(dx: f32, dy: f32, rc: f32, from: f32, to: f32) -> f32 {
    let angle = dy.atan2(dx).rem_euclid(TAU);
    if angle >= from && angle <= to {
        return ((dx * dx + dy * dy).sqrt() - rc).abs();
    }
    let end = |a: f32| ((dx - rc * a.cos()).powi(2) + (dy - rc * a.sin()).powi(2)).sqrt();
    end(from).min(end(to))
}

/// A level as a rounded bar of radius `rc` round the dial's `centre`, lit
/// from the bottom to the level.
fn bar(c: &mut Canvas, (cx, cy): (f32, f32), rc: f32, unit: f32, level: Level) {
    let half = BAR * unit / 2.0;
    let fill = f32::from(level.percent.min(100)) / 100.0;
    let lit_to = BAR_FROM + (BAR_TO - BAR_FROM) * fill;
    let reach = rc + half + 2.0;
    for y in (cy - reach).floor() as i32..=(cy + reach).ceil() as i32 {
        for x in (cx - reach).floor() as i32..=cx.ceil() as i32 {
            let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
            let angle = dy.atan2(dx).rem_euclid(TAU);
            // Clear of the bar's sweep and its round ends.
            if angle < BAR_FROM - 0.5 || angle > BAR_TO + 0.5 {
                continue;
            }
            let t = ((angle - BAR_FROM) / (BAR_TO - BAR_FROM)).clamp(0.0, 1.0);
            let lit = match level.kind {
                Kind::Nos => mix([0.20, 0.45, 1.0], [0.55, 0.85, 1.0], t),
                _ if t < 0.5 => mix([0.95, 0.20, 0.15], [1.0, 0.75, 0.20], t * 2.0),
                _ => mix([1.0, 0.75, 0.20], [0.30, 0.90, 0.40], t * 2.0 - 1.0),
            };
            c.over(x, y, DIM, inside(arc_distance(dx, dy, rc, BAR_FROM, BAR_TO), half) * 0.65);
            if level.percent > 0 {
                c.over(x, y, lit, inside(arc_distance(dx, dy, rc, BAR_FROM, lit_to), half));
            }
        }
    }
}

/// The dial itself, round `centre`.
fn face(c: &mut Canvas, centre: (f32, f32), unit: f32, dial: &Dial) {
    let radius = RADIUS * unit;
    let ring = radius * 0.97;
    let top = f32::from(dial.scale.top.max(1));
    let steps = (top / f32::from(dial.scale.step.max(1))).max(1.0);
    let red = f32::from(dial.scale.red) / 1000.0;
    // A faint dark disc behind it all, which keeps the numbers legible.
    c.disc(centre, radius, |c, x, y, _, _, r| c.over(x, y, GLASS, inside(r, radius * 0.99) * 0.3));
    // The arc, its band at the end red, and the ticks hanging inside it.
    c.disc(centre, radius, |c, x, y, dx, dy, r| {
        if r < ring - 12.0 * unit {
            return;
        }
        let t = along_scale(dx, dy);
        if !(-0.012..=1.012).contains(&t) {
            return;
        }
        let on_arc = inside((r - ring).abs(), 0.6 * unit);
        c.over(x, y, if t >= red { BAND } else { TICK }, on_arc);
        if t >= red && t <= 1.0 {
            c.over(x, y, BAND, inside((r - ring).abs(), 2.2 * unit));
        }
        let seg = t * steps * SUBS;
        let near = seg.round();
        if near < 0.0 || near > steps * SUBS {
            return;
        }
        let major = near % SUBS < 0.5;
        let (length, half, strength) = if major { (10.0, 0.8, 1.0) } else { (5.0, 0.5, 0.7) };
        let across = (seg - near).abs() * SWEEP / (steps * SUBS) * r;
        let inner = smooth(ring - length * unit - 0.75, ring - length * unit + 0.75, r);
        c.over(x, y, TICK, inside(across, half * unit) * inner * (1.0 - smooth(ring - 0.75, ring + 0.75, r)) * strength);
    });
    // The numbers inside the ticks.
    let label = 0.7 * unit;
    for n in (0..=dial.scale.top).step_by(usize::from(dial.scale.step.max(1))) {
        let angle = START + SWEEP * f32::from(n) / top;
        let at = (centre.0 + angle.cos() * radius * 0.72, centre.1 + angle.sin() * radius * 0.72);
        c.text(&[(&(n / dial.scale.per.max(1)).to_string(), LABEL)], at.0, at.1 - 7.0 * label, label, 0.0);
    }
    // The needle, thin, from the gear's ring out to the ticks.
    let gear_radius = radius * 0.2;
    let angle = START + SWEEP * f32::from(dial.needle.min(1000)) / 1000.0;
    let (dir_x, dir_y) = (angle.cos(), angle.sin());
    let (from, to) = (gear_radius + 2.0 * unit, radius * 0.86);
    c.disc(centre, radius, |c, x, y, dx, dy, _| {
        let along = dx * dir_x + dy * dir_y;
        let across = (dx * dir_y - dy * dir_x).abs();
        if along > from - 1.0 && along < to + 1.0 && across < 3.0 * unit {
            let half = (1.1 + (0.6 - 1.1) * ((along - from) / (to - from)).clamp(0.0, 1.0)) * unit;
            let ends = smooth(from - 0.75, from + 0.75, along) * (1.0 - smooth(to - 0.75, to + 0.75, along));
            c.over(x, y, NEEDLE, inside(across, half) * ends);
        }
    });
    // The gear in its ring, MAN or AUTO on its left, the units on its right.
    let colour = if dial.alert { GEAR_ALERT } else { GEAR };
    c.disc(centre, gear_radius, |c, x, y, _, _, r| c.over(x, y, colour, inside((r - gear_radius).abs(), 1.2 * unit)));
    c.text(&[(&dial.gear, colour)], centre.0, centre.1 - 7.7 * unit, 1.1 * unit, SLANT);
    if let Some(manual) = dial.manual {
        let (text, colour) = if manual { ("MAN", MANUAL) } else { ("AUTO", LABEL) };
        c.text(&[(text, colour)], centre.0 - radius * 0.46, centre.1 - 3.5 * unit, 0.5 * unit, 0.0);
    }
    c.text(&[(dial.unit, LABEL)], centre.0 + radius * 0.46, centre.1 - 3.5 * unit, 0.5 * unit, SLANT);
    // The speed, three digits, the leading zeros dim.
    let digits = format!("{:03}", dial.speed.min(9999));
    let zeros = digits.bytes().take(digits.len() - 1).take_while(|&b| b == b'0').count();
    let (zeros, rest) = digits.split_at(zeros);
    c.text(&[(zeros, ZEROS), (rest, WHITE)], centre.0, centre.1 + 22.0 * unit, 1.6 * unit, SLANT);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dial(needle: u16, gauges: Vec<Level>) -> Dial {
        Dial {
            scale: Scale { top: 8000, step: 1000, per: 1000, red: 860 },
            needle,
            gear: "3".to_owned(),
            manual: Some(true),
            speed: 57,
            unit: "MPH",
            alert: false,
            gauges,
        }
    }

    /// The dial drawn at a scale `k` on the panel's background, opaque: its
    /// size, its pixels and their alpha.
    fn drawn_on(d: &Dial, k: f32, alpha: u8) -> (Vec<[u8; 3]>, Vec<u8>, u32, u32) {
        let (w, h) = (((d.width() as f32 + 24.0) * k).ceil() as u32, ((HEIGHT as f32 + 24.0) * k).ceil() as u32);
        let mut pixels = vec![super::super::palette().bg; (w * h) as usize];
        let mut cover = vec![alpha; (w * h) as usize];
        draw(&mut pixels, &mut cover, (w, h), (12.0 * k, 12.0 * k), k, d.width() as f32, d);
        (pixels, cover, w, h)
    }

    /// Where the dial's centre is in `drawn_on`'s picture at scale `k`, and a
    /// designed unit in pixels.
    fn centre_of(d: &Dial, k: f32) -> ((f32, f32), f32) {
        let unit = k * ZOOM;
        let dial_x = d.width() as f32 / ZOOM - SIZE;
        ((12.0 * k + (dial_x + SIZE / 2.0) * unit, 12.0 * k + SIZE / 2.0 * unit), unit)
    }

    fn drawn(d: &Dial, k: f32) -> (Vec<[u8; 3]>, u32, u32) {
        let (pixels, _, w, h) = drawn_on(d, k, 255);
        (pixels, w, h)
    }

    #[test]
    fn the_dial_leaves_the_corners_alone() {
        let (pixels, w, h) = drawn(&dial(500, Vec::new()), 1.0);
        assert_eq!(pixels[0], super::super::palette().bg);
        assert_eq!(pixels[(w * h) as usize - 1], super::super::palette().bg);
        assert!(pixels.iter().any(|p| *p != super::super::palette().bg));
    }

    #[test]
    fn the_needle_stands_where_the_value_is() {
        // Half way, straight up; a quarter of the way, left and a little up.
        let white_at = |needle: u16, towards: (f32, f32)| {
            let d = dial(needle, Vec::new());
            let (pixels, w, _) = drawn(&d, 2.0);
            let ((cx, cy), unit) = centre_of(&d, 2.0);
            let radius = RADIUS * unit * 0.45;
            let p = pixels[((cy + towards.1 * radius) as u32 * w + (cx + towards.0 * radius) as u32) as usize];
            p.iter().all(|&v| v > 200)
        };
        assert!(white_at(500, (0.0, -1.0)));
        assert!(!white_at(0, (0.0, -1.0)));
        assert!(white_at(250, (-0.924, -0.383)));
    }

    #[test]
    fn the_scale_ends_in_a_red_band() {
        let d = dial(0, Vec::new());
        let (pixels, w, _) = drawn(&d, 2.0);
        let ((cx, cy), unit) = centre_of(&d, 2.0);
        let ring = RADIUS * unit * 0.97;
        // Past the red mark, at the ring: the band; short of it: no red.
        let at = |t: f32| {
            let a = START + SWEEP * t;
            pixels[((cy + a.sin() * ring) as u32 * w + (cx + a.cos() * ring) as u32) as usize]
        };
        assert!(at(0.95)[0] > 200 && at(0.95)[1] < 120);
        assert!(at(0.3)[1] > 150);
    }

    #[test]
    fn bars_stand_out_left_of_the_dial() {
        let two = dial(0, vec![Level { kind: Kind::Nos, percent: 50 }, Level { kind: Kind::Fuel, percent: 25 }]);
        assert!(two.width() > dial(0, Vec::new()).width());
        let (pixels, w, h) = drawn(&two, 2.0);
        // The bars are lit left of where the dial begins, at the dial's height.
        let row = (h / 2 * w) as usize;
        let reach = ((two.width() - dial(0, Vec::new()).width()) as f32 * 2.0) as usize;
        assert!(pixels[row..row + 12 * 2 + reach].iter().any(|p| *p != super::super::palette().bg));
    }

    #[test]
    fn every_scale_draws_without_leaving_the_picture() {
        for k in [0.5, 0.75, 1.0, 1.5, 2.25, 4.0] {
            let d = dial(1000, vec![Level { kind: Kind::Charge, percent: 100 }]);
            let (pixels, w, h) = drawn(&d, k);
            assert_eq!(pixels.len(), (w * h) as usize);
        }
    }

    #[test]
    fn only_what_is_drawn_has_coverage() {
        let d = dial(430, vec![Level { kind: Kind::Nos, percent: 64 }, Level { kind: Kind::Fuel, percent: 38 }]);
        let (_, cover, w, h) = drawn_on(&d, 2.0, 0);
        assert_eq!(cover[0], 0);
        assert_eq!(cover[(w * h) as usize - 1], 0);
        let drawn = cover.iter().filter(|&&a| a > 0).count();
        let solid = cover.iter().filter(|&&a| a == 255).count();
        // Some of it is there, and the corners of the dial's square stay clear.
        assert!(drawn > 2000 && drawn < (w * h) as usize * 3 / 4, "{drawn} of {}", w * h);
        assert!(solid > 500);
    }

    #[test]
    fn each_bar_has_its_icon_and_percent_under_the_dial() {
        let d = dial(0, vec![Level { kind: Kind::Fuel, percent: 38 }]);
        let (_, cover, w, h) = drawn_on(&d, 2.0, 0);
        // The strip under the dial: below its square, left of its middle.
        let below = 12.0 * 2.0 + SIZE * 2.0 * ZOOM;
        let rows = (below as usize + 4)..(h as usize - 2);
        let lit = rows.flat_map(|y| (0..w as usize / 2).map(move |x| (x, y))).filter(|&(x, y)| cover[y * w as usize + x] > 128).count();
        assert!(lit > 100, "{lit}");
    }

    /// `LARP_DIAL_PREVIEW=<file>` (a Windows path) with `--ignored`: writes the
    /// dial as a PPM picture over a stand-in for a road, at the scale
    /// `LARP_DIAL_SCALE` (default 3), to look at.
    #[test]
    #[ignore = "writes a picture to look at"]
    fn preview() {
        let Ok(path) = std::env::var("LARP_DIAL_PREVIEW") else { return };
        let k = std::env::var("LARP_DIAL_SCALE").ok().and_then(|v| v.parse().ok()).unwrap_or(3.0);
        let d = dial(430, vec![Level { kind: Kind::Nos, percent: 64 }, Level { kind: Kind::Fuel, percent: 38 }]);
        let (pixels, cover, w, h) = drawn_on(&d, k, 0);
        // `LARP_DIAL_ALPHA=1`: the dial alone, as a PAM picture with its own alpha.
        if std::env::var_os("LARP_DIAL_ALPHA").is_some_and(|v| v == "1") {
            let mut out = format!("P7\nWIDTH {w}\nHEIGHT {h}\nDEPTH 4\nMAXVAL 255\nTUPLTYPE RGB_ALPHA\nENDHDR\n").into_bytes();
            for (p, a) in pixels.iter().zip(&cover) {
                out.extend([p[0], p[1], p[2], *a]);
            }
            std::fs::write(path, out).expect("the picture is written");
            return;
        }
        let mut out = format!("P6\n{w} {h}\n255\n").into_bytes();
        for (i, (p, a)) in pixels.iter().zip(&cover).enumerate() {
            // Asphalt: grey, grainy, with a crack across it.
            let (x, y) = ((i as u32 % w) as f32, (i as u32 / w) as f32);
            let grain = ((x * 12.9898 + y * 78.233).sin() * 43758.5453).fract().abs() * 22.0;
            let road = 92.0 + grain - if (y - h as f32 * 0.55).abs() < 2.0 * k { 40.0 } else { 0.0 };
            let a = f32::from(*a) / 255.0;
            out.extend(p.iter().map(|&c| (f32::from(c) * a + road * (1.0 - a)).round() as u8));
        }
        std::fs::write(path, out).expect("the picture is written");
    }
}

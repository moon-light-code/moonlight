//! The tracker behind Frame Warp of every picture shown ([`super::each`]):
//! what turn each of a frame's pictures is given, and what it is turned about.
//!
//! The predictor of the frames warped once ([`super::PoseTracker::predict`])
//! gives a frame one turn, at one moment. Here a frame is learned from once
//! ([`Tracker::observe`]) and aimed as many times as it is shown as pictures
//! ([`Tracker::aim`]): the ones frame generation made are drawn with a camera
//! partway from the frame before's, are shown earlier than the title's own,
//! and follow one another closely enough on the screen for a turn that
//! changes at once to be seen. The two read the same input
//! ([`super::PoseTracker::input`]) and share nothing else: neither's state
//! changes what the other does.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};

use super::{
    AxisCalibrator, ConsumedInput, MAX_DEG_BITS, MouseSample, STICK_SCALE, axis, cross3, dot3,
    norm3, observed_camera_delta, orbit_view_within, radial_clamp, stick_curve,
};
use crate::dlssfg::View;

/// The input as it is when a picture is aimed, lent by the one that takes it.
pub(crate) struct Input<'a> {
    pub(super) consumed: ConsumedInput,
    pub(super) live_mouse: (i64, i64),
    pub(super) mouse_history: &'a VecDeque<MouseSample>,
    pub(super) stick_last_ts_ns: u64,
    pub(super) stick: [f32; 2],
    /// The newest camera the render thread has published, and its input.
    pub(super) latest: Option<(View, ConsumedInput)>,
}

impl Input<'_> {
    /// Where the mouse was by `target`: the last count taken by then, or
    /// the earliest still kept.
    fn mouse_by(&self, target: u64) -> (i64, i64) {
        self.mouse_history
            .iter()
            .rev()
            .find(|s| s.ts_ns <= target)
            .or(self.mouse_history.front())
            .map_or(self.live_mouse, |s| (s.x, s.y))
    }

    fn live_mouse_at(&self, target: u64, base: ConsumedInput) -> (i64, i64) {
        self.mouse_history
            .iter()
            .rev()
            .find(|s| s.ts_ns <= target && s.ts_ns > base.mouse_ts)
            .map_or((base.mouse_x, base.mouse_y), |s| (s.x, s.y))
    }
}

/// See the module's comment.
pub(crate) struct Tracker {
    correction: [f64; 2],
    /// The same for the pictures frame generation makes, by their place.
    generated: [[f64; 2]; MOST_GENERATED],
    /// The turn of the picture shown before this one, whichever its place:
    /// where a turn goes on from when it is held ([`held_turn`]).
    pub(crate) shown: [f64; 2],
    orbit: Circled,
    /// The same for a camera that circles a vehicle ([`Ride`]).
    ride: Ride,
    /// The arm the camera swings on, told from frames of any kind ([`Boom`]).
    boom: Boom,
    /// The share of the most a picture is turned by that a camera behind a
    /// figure on foot is given ([`ON_FOOT`] unless set).
    pub(crate) on_foot: f64,
    budget: f64,
    /// What a mouse count turns the camera (yaw from dx, pitch from dy).
    mouse_yaw: AxisCalibrator,
    mouse_pitch: AxisCalibrator,
    /// What a unit of the integrated stick turns it (`sx*dt`, `sy*dt`).
    stick_yaw: AxisCalibrator,
    stick_pitch: AxisCalibrator,
    /// The frame before and its input.
    prev_view: Option<View>,
    prev_consumed: Option<ConsumedInput>,
}

impl Tracker {
    pub(crate) fn new() -> Self {
        Self {
            correction: [0.0; 2],
            generated: [[0.0; 2]; MOST_GENERATED],
            shown: [0.0; 2],
            orbit: Circled::default(),
            ride: Ride::default(),
            boom: Boom::default(),
            on_foot: ON_FOOT,
            budget: 0.7,
            mouse_yaw: AxisCalibrator::new(6.0, 4000.0, 2e-5),
            mouse_pitch: AxisCalibrator::new(6.0, 4000.0, 2e-5),
            stick_yaw: AxisCalibrator::new(0.004, 1.0, 0.25),
            stick_pitch: AxisCalibrator::new(0.004, 1.0, 0.25),
            prev_view: None,
            prev_consumed: None,
        }
    }

    /// A frame of the title's is about to be shown for the first time: what
    /// its camera and inputs say against the frame before, learned once
    /// however many pictures it is shown as. `None` where nothing may be
    /// aimed from it (the first frame, a cut, a reset).
    pub(crate) fn observe(
        &mut self,
        view: &View,
        c: ConsumedInput,
        reset: bool,
    ) -> Option<Observed> {
        let prev = self.prev_view.zip(self.prev_consumed);
        self.prev_view = Some(*view);
        self.prev_consumed = Some(c);
        let (v, p) = prev?;
        let (yaw, pitch, jump) = observed_camera_delta(&v, view);
        let dt = c.frame_ns.saturating_sub(p.frame_ns);
        if reset
            || !c.compatible(p)
            || dt == 0
            || dt > 120_000_000
            || yaw.hypot(pitch) > 0.61
            || jump > 6.0
            || (v.fov - view.fov).abs() > 0.12
            || dot3(axis(&v, 1), axis(view, 1)) < 0.9
        {
            self.orbit = Circled::default();
            self.ride = Ride::default();
            // A camera of the same kind after a cut or a halt swings on the
            // arm it did, until its frames say otherwise.
            self.boom.anew(c.first == p.first && c.vehicle == p.vehicle);
            STARTED_ANEW.fetch_add(1, Ordering::Relaxed);
            self.correction = [0.0; 2];
            self.generated = [[0.0; 2]; MOST_GENERATED];
            self.shown = [0.0; 2];
            for a in [
                &mut self.mouse_yaw,
                &mut self.mouse_pitch,
                &mut self.stick_yaw,
                &mut self.stick_pitch,
            ] {
                a.reset();
            }
            return None;
        }
        let mouse = [
            (c.mouse_x - p.mouse_x) as f64,
            (c.mouse_y - p.mouse_y) as f64,
        ];
        let stick = [
            (c.stick_x - p.stick_x) as f64 / STICK_SCALE,
            (c.stick_y - p.stick_y) as f64 / STICK_SCALE,
        ];
        let observed = [yaw, pitch];
        let error = [yaw - self.correction[0], pitch - self.correction[1]];
        if stick == [0.0; 2] {
            self.mouse_yaw
                .observe_mouse(mouse[0], yaw, c.scale[0], p.scale[0]);
            self.mouse_pitch
                .observe_mouse(mouse[1], pitch, c.scale[1], p.scale[1]);
        }
        if mouse == [0.0; 2] {
            self.stick_yaw.measure(stick[0], yaw);
            self.stick_pitch.measure(stick[1], pitch);
        }
        let input_turn = mouse != [0.0; 2] || stick != [0.0; 2];
        if !c.first && !c.vehicle {
            self.orbit.observe(&v, view, input_turn);
        }
        if !c.first && c.vehicle {
            self.ride.observe(&v, view, input_turn, dt as f64 * 1e-9);
        }
        if !c.first {
            // What the hand's input turned the camera in the frame, as far
            // as it is known what a count or the stick turns it.
            let hand = [
                mouse[0] * c.scale[0] + stick[0] * self.stick_yaw.weighted_scale(),
                mouse[1] * c.scale[1] + stick[1] * self.stick_pitch.weighted_scale(),
            ];
            self.boom.observe(&v, view, hand, dt as f64 * 1e-9);
        }
        // Reduce the spatial budget at longer native frame intervals.
        let seconds = dt as f64 * 1e-9;
        let time_gain = (0.0167 / seconds).clamp(0.45, 1.0);
        self.budget += (time_gain - self.budget) * 0.2;
        Some(Observed {
            view: *view,
            c,
            before: v,
            p,
            dt,
            observed,
            error,
            mouse,
            stick,
        })
    }

    /// The turn for one picture of the frame `seen`, at `now`: the title's
    /// own picture (`Share::OWN`), or one frame generation made on the way
    /// from the frame before, which is drawn with a camera that share of the
    /// way, aimed where the input pointed `share.earlier` before now (it is
    /// shown that much before the title's own), and never before its own
    /// camera's moment. The turn is from the camera the picture was drawn
    /// with ([`Prediction::drawn`]). With `hold`, the turn is held to the
    /// turn of the picture shown before ([`held_turn`]).
    pub(crate) fn aim(
        &mut self,
        input: &Input,
        seen: &Observed,
        now: u64,
        delay: u64,
        share: Share,
        hold: Option<Hold>,
    ) -> Prediction {
        let (view, c, p) = (&seen.view, seen.c, seen.p);
        let own = share.part >= 1.0;
        // Prefer a newer validated viewport if the render thread has advanced.
        // Its consumed watermark replaces the old one for the residual only.
        let newer = input.latest.filter(|(n, b)| {
            let (x, y, d) = observed_camera_delta(view, n);
            own && delay == 0
                && b.compatible(c)
                && b.frame_ns > c.frame_ns
                && b.frame_ns <= now
                && b.frame_ns - c.frame_ns < 55_000_000
                && (n.fov - view.fov).abs() < 0.015
                && (b.mouse_x != c.mouse_x
                    || b.mouse_y != c.mouse_y
                    || b.stick_x != c.stick_x
                    || b.stick_y != c.stick_y)
                && x.hypot(y) < 0.15
                && d < 0.6
                && dot3(axis(n, 1), axis(view, 1)) > 0.99
        });
        let (base, b) = newer.unwrap_or((*view, c));
        let (lx, ly, _) = observed_camera_delta(view, &base);
        // The camera the picture was drawn with. Of the input the title took
        // between the two frames, the part its camera has not had yet is
        // input still to come for it: `ahead` of the whole.
        let drawn = if own {
            *view
        } else {
            partway(&seen.before, view, share.part)
        };
        let ahead = if own { 0.0 } else { 1.0 - share.part };
        // The moment the input is read at.
        let mut read_at = now.saturating_sub(delay);
        let (mx, my) = if own {
            if delay == 0 {
                input.live_mouse
            } else {
                input.live_mouse_at(now.saturating_sub(delay), b)
            }
        } else {
            let its_moment = |before: u64, frame: u64| {
                (before != 0 && frame >= before)
                    .then(|| before + ((frame - before) as f64 * share.part) as u64)
            };
            let floor = its_moment(p.mouse_ts, c.mouse_ts)
                .or_else(|| its_moment(p.frame_ns, c.frame_ns))
                .unwrap_or(c.mouse_ts);
            read_at = now
                .saturating_sub(delay.saturating_add(share.earlier))
                .max(floor);
            input.live_mouse_at(read_at, p)
        };
        let remaining = [
            (mx - b.mouse_x) as f64 + ahead * seen.mouse[0],
            (my - b.mouse_y) as f64 + ahead * seen.mouse[1],
        ];
        let mut pad = [
            (input.consumed.stick_x - b.stick_x) as f64 / STICK_SCALE,
            (input.consumed.stick_y - b.stick_y) as f64 / STICK_SCALE,
        ];
        let elapsed = now.saturating_sub(input.stick_last_ts_ns);
        let held = if input.stick_last_ts_ns != 0 && elapsed < 50_000_000 {
            let (sx, sy) = stick_curve(input.stick[0], input.stick[1]);
            let seconds = elapsed.min(35_000_000) as f64 * 1e-9;
            pad[0] += sx * seconds;
            pad[1] += sy * seconds;
            [sx, sy]
        } else {
            [0.0; 2]
        };
        if !own {
            let earlier = share.earlier as f64 * 1e-9;
            for i in 0..2 {
                pad[i] = rewound(pad[i], held[i], earlier, -ahead * seen.stick[i])
                    + ahead * seen.stick[i];
            }
        }
        let use_mouse = remaining != [0.0; 2]
            || (pad == [0.0; 2]
                && (seen.mouse != [0.0; 2]
                    || (seen.stick == [0.0; 2] && b.mouse_ts >= b.stick_ts)));
        let (axes, units, ts) = if use_mouse {
            ([&self.mouse_yaw, &self.mouse_pitch], remaining, b.mouse_ts)
        } else {
            ([&self.stick_yaw, &self.stick_pitch], pad, b.stick_ts)
        };
        // What the input turned in the time of the last picture: which way
        // the hand is going now ([`held_turn`]).
        let fresh = hold.map(|h| {
            let window = h.apart.clamp(8_000_000, 40_000_000);
            let units = if use_mouse {
                let (ax, ay) = input.mouse_by(read_at.saturating_sub(window));
                [(mx - ax) as f64, (my - ay) as f64]
            } else {
                held.map(|h| h * window as f64 * 1e-9)
            };
            [
                axes[0].weighted_scale() * units[0],
                axes[1].weighted_scale() * units[1],
            ]
        });
        // Only what the input says: a camera that moves by itself (a cut
        // scene, a car's camera swinging round) is shown as frame generation
        // drew it, and so is everything while the input's scale is unknown.
        let mut raw = [lx, ly];
        if ts > 0 && now.saturating_sub(ts) < 100_000_000 {
            for i in 0..2 {
                raw[i] += axes[i].weighted_scale() * units[i];
            }
        }
        // Smooth changes to the correction, never the underlying rendered
        // camera: each place among a frame's pictures against the same place
        // of the frame before.
        let seconds = seen.dt as f64 * 1e-9;
        let response = if c.first {
            0.006
        } else if c.vehicle {
            0.022
        } else {
            0.013
        };
        let alpha = 1.0 - (-seconds / response).exp();
        let profile = if c.first {
            1.0
        } else if c.vehicle {
            0.36
        } else {
            self.on_foot
        };
        let zoom = (view.fov as f64 / 0.95).clamp(0.45, 1.0);
        let limit = (f32::from_bits(MAX_DEG_BITS.load(Ordering::Relaxed)) as f64).to_radians()
            * profile
            * self.budget
            * zoom;
        let goal = radial_clamp(raw, limit);
        let correction = if own {
            &mut self.correction
        } else {
            &mut self.generated[share.place.min(MOST_GENERATED - 1)]
        };
        for i in 0..2 {
            let old = correction[i];
            let weight = if old * goal[i] < 0.0 || goal[i] == 0.0 {
                alpha.max(0.88)
            } else {
                alpha
            };
            correction[i] += (goal[i] - old) * weight;
        }
        let mag = correction[0].hypot(correction[1]);
        if mag > limit {
            *correction = correction.map(|x| x * limit / mag);
        }
        let mut turn = *correction;
        if let (Some(h), Some(fresh)) = (hold, fresh) {
            let pictures = f64::from(h.pictures.max(1));
            let before = self.shown;
            turn = held_turn(
                turn,
                before,
                h.step,
                seen.observed.map(|o| o / pictures),
                std::array::from_fn(|i| {
                    fresh[i] * before[i] < 0.0 && fresh[i].abs() > 2.0 * h.step
                }),
            );
        }
        self.shown = turn;
        let trusted = newer.is_some()
            || [
                &self.mouse_yaw,
                &self.mouse_pitch,
                &self.stick_yaw,
                &self.stick_pitch,
            ]
            .iter()
            .any(|a| a.weighted_scale() != 0.0);
        Prediction {
            turn,
            radius: self.orbit.effective(),
            radius_kept: if c.first {
                0.0
            } else if c.vehicle {
                self.ride.orbit.kept()
            } else {
                self.orbit.kept()
            },
            arm: if c.first { Some(0.0) } else { self.boom.kept },
            arm_frames: self.boom.frames[0],
            trusted,
            age_ms: if ts == 0 {
                0.0
            } else {
                (now.saturating_sub(ts) as f64 * 1e-6).min(100.0)
            },
            observed: seen.observed,
            error: seen.error,
            raw,
            newer: newer.is_some(),
            drawn: Some(drawn),
        }
    }
}

/// The most pictures frame generation makes to a frame that are aimed apart
/// (DLSS-G makes at most five; a place past the last shares its state).
const MOST_GENERATED: usize = 7;

/// What a frame of the title's told the tracker when it was first shown
/// ([`Tracker::observe`]), kept for each picture of it.
#[derive(Clone, Copy)]
pub(crate) struct Observed {
    pub(super) view: View,
    pub(super) c: ConsumedInput,
    /// The frame before and its inputs.
    pub(super) before: View,
    pub(super) p: ConsumedInput,
    /// From the frame before to this one, nanoseconds.
    pub(super) dt: u64,
    pub(super) observed: [f64; 2],
    pub(super) error: [f64; 2],
    /// The input the title took between the two: mouse counts, stick units.
    pub(super) mouse: [f64; 2],
    pub(super) stick: [f64; 2],
}

/// Which of a frame's pictures is aimed ([`Tracker::aim`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Share {
    /// How far its camera is from the frame before's to this frame's: 1 for
    /// the title's own picture, less for one frame generation made.
    pub(crate) part: f64,
    /// Its place among the frame's generated pictures (0 the first shown).
    pub(crate) place: usize,
    /// How long before the title's own picture it is shown, nanoseconds:
    /// that much before now is where its input is read.
    pub(crate) earlier: u64,
}

impl Share {
    /// The title's own picture.
    pub(crate) const OWN: Share = Share {
        part: 1.0,
        place: 0,
        earlier: 0,
    };

    /// Picture `place` (0 the first) of `pictures` a frame is shown as, the
    /// last of them the title's own, where `apart` nanoseconds lie between
    /// two of them on the screen and `gap` between their presents (pictures
    /// presented together are shown evenly apart by the card; pictures
    /// presented at their own times need no earlier aim).
    pub(crate) fn of(place: u32, pictures: u32, apart: u64, gap: u64) -> Share {
        if pictures < 2 || place + 1 >= pictures {
            return Share::OWN;
        }
        let after = u64::from(pictures - 1 - place);
        Share {
            part: f64::from(place + 1) / f64::from(pictures),
            place: place as usize,
            earlier: after * apart.saturating_sub(gap),
        }
    }
}

/// A stick's integral `earlier` seconds before `now`, where it grows by
/// `rate` a second, and not before `floor` (the picture's own moment),
/// whichever way the stick points.
fn rewound(now: f64, rate: f64, earlier: f64, floor: f64) -> f64 {
    let back = now - rate * earlier;
    if rate >= 0.0 {
        back.max(floor.min(now))
    } else {
        back.min(floor.max(now))
    }
}

#[derive(Default)]
pub(crate) struct Prediction {
    pub(super) turn: [f64; 2],
    pub(super) radius: f64,
    /// [`Circled::kept`].
    pub(super) radius_kept: f64,
    /// [`Boom::kept`], and the frames it is told from.
    pub(super) arm: Option<f64>,
    pub(super) arm_frames: f64,
    pub(super) age_ms: f64,
    pub(super) trusted: bool,
    pub(super) observed: [f64; 2],
    pub(super) error: [f64; 2],
    pub(super) raw: [f64; 2],
    pub(super) newer: bool,
    /// The camera the picture was drawn with: the frame's own, or for a
    /// picture frame generation made the one its share of the way there.
    pub(super) drawn: Option<View>,
}

/// How a picture's turn is held to the turn of the picture shown before
/// it ([`held_turn`]).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Hold {
    /// The most a turn changes of itself from one picture to the next, radians.
    pub(crate) step: f64,
    /// From one picture to the next on the screen, nanoseconds.
    pub(crate) apart: u64,
    /// The pictures a frame is shown as.
    pub(crate) pictures: u32,
}

/// `turn`, held to the turn `before` of the picture shown before it, each
/// axis by itself. A picture turned about its camera moves whoever stands
/// in front of the camera with it, so a turn that changes at once is seen
/// as that figure jumping.
///
/// It grows by no more than `step`. It falls, towards nothing and on past
/// it, by no more than `step` and what the camera itself has turned that
/// way since the picture before (`advance`): a camera catching up with the
/// input takes the turn over, and holding that back would turn the picture
/// on after the camera has stopped. Where the input now goes the other way
/// (`opposed`) the camera's turn does not count: the hand has turned round,
/// the camera has yet to, and the turn swings over a step at a time.
pub(crate) fn held_turn(
    turn: [f64; 2],
    before: [f64; 2],
    step: f64,
    advance: [f64; 2],
    opposed: [bool; 2],
) -> [f64; 2] {
    std::array::from_fn(|i| {
        let (t, b) = (turn[i], before[i]);
        if !t.is_finite() || !b.is_finite() {
            return 0.0;
        }
        if b == 0.0 || (t * b > 0.0 && t.abs() >= b.abs()) {
            return t.signum() * t.abs().min(b.abs() + step);
        }
        let taken = if !opposed[i] && advance[i].is_finite() && advance[i] * b > 0.0 {
            advance[i].abs()
        } else {
            0.0
        };
        let most = step + taken;
        if t * b > 0.0 {
            b.signum() * t.abs().max(b.abs() - most)
        } else if most <= b.abs() {
            b.signum() * (b.abs() - most)
        } else {
            // To nothing, and past it as a turn grows.
            -b.signum() * t.abs().min((most - b.abs()).min(step))
        }
    })
}

/// What a camera circles, at rest, as [`super::Orbit`] learns it (position =
/// pivot + radius * camera_back), with the farthest radius taken given and
/// the last one well explained kept.
#[derive(Default)]
struct Circled {
    radius: f64,
    confidence: f64,
    /// The radius as it last was while well explained ([`Circled::kept`]).
    kept: f64,
}

impl Circled {
    fn observe(&mut self, prev: &View, cur: &View, driven: bool) {
        let back = std::array::from_fn(|i| cur.to_world[2][i] - prev.to_world[2][i]);
        let moved = std::array::from_fn(|i| cur.to_world[3][i] - prev.to_world[3][i]);
        self.learn(back, moved, driven, 6.0);
    }

    /// One frame's turn of the camera's back axis and what the camera moved
    /// with it; a radius to `far` metres is taken.
    fn learn(&mut self, back: [f64; 3], moved: [f64; 3], driven: bool, far: f64) {
        let angle_sq = dot3(back, back);
        if !driven || angle_sq < 0.003_f64.powi(2) {
            if dot3(moved, moved) > 0.0004 {
                self.confidence *= 0.65;
            }
            return;
        }
        let r = dot3(moved, back) / angle_sq;
        let residual = std::array::from_fn(|i| moved[i] - r * back[i]);
        if !(0.45..=far).contains(&r) || dot3(residual, residual) > 0.12 * dot3(moved, moved) {
            self.confidence *= 0.55;
        } else if self.confidence < 0.05 {
            self.radius = r;
            self.confidence = 0.1;
        } else if (r - self.radius).abs() > 0.35 * self.radius {
            self.confidence *= 0.5;
        } else {
            self.radius += (r - self.radius) * 0.18;
            self.confidence = (self.confidence + 0.14).min(1.0);
        }
        if self.confidence >= 0.6 {
            self.kept = self.radius;
        }
    }

    /// The radius for a camera that goes on circling what it did: the one
    /// last well explained, through the frames that tell nothing of it (a
    /// camera carried along and not turned, whose radius
    /// [`Circled::effective`] lets go of), until the tracker starts anew.
    /// Before there has been one, [`Circled::effective`].
    fn kept(&self) -> f64 {
        if self.kept > 0.0 {
            self.kept
        } else {
            self.effective()
        }
    }

    fn effective(&self) -> f64 {
        self.radius * ((self.confidence - 0.25) / 0.75).clamp(0.0, 1.0)
    }
}

/// The orbit of a camera that circles something carried along (a vehicle
/// under way): position = pivot + radius * camera_back still, with a pivot
/// that moves and a camera that swings round with the vehicle by itself.
/// What the hand's turn moves the camera by is what is left of a frame's
/// movement, and of its turn, once the movement and the turn of a frame the
/// hand did not turn the camera in are taken away. Those are read from
/// such frames only, with how they change from one to the next: read from a
/// frame the radius is learned from, they would take up whatever the radius
/// is off by and bear the radius out. So the radius is learned in the first
/// frames of a turn of the hand, while they are still known. Not used
/// without frame generation of every picture.
#[derive(Default)]
struct Ride {
    orbit: Circled,
    /// A frame without the hand, as last read, and what it changed by from
    /// the one before, each a second: what the camera moved, metres, and
    /// what its back axis turned.
    carried: Option<[[f64; 3]; 4]>,
    /// Whether the frame before was one read so.
    read_before: bool,
    /// Frames since one was.
    since: u32,
}

impl Ride {
    /// A camera 12 m behind what it circles is taken (a lorry's, a boat's).
    const FAR: f64 = 12.0;
    /// The frames after a reading that it is taken to hold for.
    const KNOWN: u32 = 12;

    fn observe(&mut self, prev: &View, cur: &View, driven: bool, seconds: f64) {
        if seconds.is_nan() || seconds <= 0.0 {
            return;
        }
        let back: [f64; 3] = std::array::from_fn(|i| cur.to_world[2][i] - prev.to_world[2][i]);
        let moved: [f64; 3] = std::array::from_fn(|i| cur.to_world[3][i] - prev.to_world[3][i]);
        if !driven {
            let now = [moved.map(|m| m / seconds), back.map(|b| b / seconds)];
            let change = match self.carried {
                Some([m, _, b, _]) if self.read_before => [
                    std::array::from_fn(|i| (now[0][i] - m[i]) / seconds),
                    std::array::from_fn(|i| (now[1][i] - b[i]) / seconds),
                ],
                Some([_, m, _, b]) => [m, b],
                None => [[0.0; 3]; 2],
            };
            self.carried = Some([now[0], change[0], now[1], change[1]]);
            self.read_before = true;
            self.since = 0;
            return;
        }
        self.read_before = false;
        self.since += 1;
        if self.carried.is_some() && self.since > Self::KNOWN {
            return;
        }
        let [m, m_change, b, b_change] = self.carried.unwrap_or([[0.0; 3]; 4]);
        let ahead = f64::from(self.since) * seconds;
        let own_moved: [f64; 3] =
            std::array::from_fn(|i| moved[i] - (m[i] + m_change[i] * ahead) * seconds);
        let own_back: [f64; 3] =
            std::array::from_fn(|i| back[i] - (b[i] + b_change[i] * ahead) * seconds);
        if dot3(own_back, own_back) < 0.003_f64.powi(2) {
            return;
        }
        self.orbit.learn(own_back, own_moved, true, Self::FAR);
    }
}

/// The length of the arm a camera swings on about what it follows, a figure
/// on foot or a vehicle of any kind under way: position = pivot + length *
/// camera_back, with a pivot that goes its own way. What the camera moves
/// in a frame says nothing of the arm while the pivot moves too ([`Circled`]
/// learns it of a figure standing only, [`Ride`] in the frames after one
/// the hand left alone), so the arm is told from what changes from one
/// frame to the next: what the camera's speed changed by, against what the
/// turning of its back axis changed by. A pivot going on (walked, driven,
/// flown, borne on a swell) changes its speed by next to nothing in a
/// frame, and a hand on the mouse or the stick changes the turning in
/// nearly every one.
///
/// A camera is turned by more than the hand, though, and not all of it
/// about the pivot: shaken, it turns about itself, and told from all its
/// turning the arm would come out short by as much. So both changes are
/// weighed by what the hand's own input changed the turning by, known
/// from the input: what the hand did not do then counts for nothing,
/// either way. The arm is what the speed's change is of the turning's,
/// weighed so, over the last frames, taken when they bear each other out.
/// Not used without frame generation of every picture.
#[derive(Default)]
struct Boom {
    /// The frame before: what the camera moved, what its back axis turned
    /// and what the hand's input turned it, each a second.
    rates: Option<[[f64; 3]; 3]>,
    /// The frames told from, a later one weighing more than the one before
    /// it by [`Boom::FORGET`], kept twice, soon forgotten and long
    /// remembered: how many, and sums over them of the hand's change `w`
    /// and of the speed's change `p` and the turning's change `q` along
    /// it: w², wp, wq, p², pq, q².
    frames: [f64; 2],
    sums: [[f64; 6]; 2],
    /// The arm last borne out, metres: 0 of a camera that turns about
    /// itself, and nothing before any was.
    kept: Option<f64>,
}

impl Boom {
    /// The longest arm taken (an airliner's, a yacht's) and the shortest;
    /// a camera on a shorter one is taken to turn about itself.
    const FAR: f64 = 40.0;
    const NEAR: f64 = 0.3;
    /// Soon forgotten, an arm that changes (a camera drawn in to aim) is
    /// told within a quarter of a second of the hand's turning; long
    /// remembered, one is told that the frames are too far off for a few of
    /// them to tell (a camera shaken hard, an aeroplane looked out of
    /// sideways).
    const FORGET: [f64; 2] = [0.95, 0.99];
    /// The least the hand changes the turning by, radians a second, for a
    /// frame to tell anything, and the sum of its squares that is enough
    /// to tell by.
    const LEAST: f64 = 0.03;
    const ENOUGH: f64 = 0.05;
    /// The least of the hand's turning that the camera's has to show: a
    /// camera that does not do what the hand says tells nothing.
    const FOLLOWED: f64 = 0.3;
    /// The most a pivot's speed is taken to change by, metres a second in
    /// a second: more is a camera thrown about, not swung.
    const SHOVE: f64 = 40.0;
    /// The time between two frames is known to within this share of it, so
    /// what moves at a speed is known less well along its way than across
    /// it: by as much as something at [`Boom::STILL`] metres a second is
    /// known at all.
    const TIMING: f64 = 0.05;
    const STILL: f64 = 0.3;

    /// The tracker starts anew; `keep` if the camera is of the kind it was.
    fn anew(&mut self, keep: bool) {
        *self = Self {
            kept: self.kept.filter(|_| keep),
            ..Self::default()
        };
    }

    /// A frame after `prev`, `seconds` later, in which the hand's input
    /// turned the camera `hand` radians right and up.
    fn observe(&mut self, prev: &View, cur: &View, hand: [f64; 2], seconds: f64) {
        if seconds.is_nan() || seconds <= 0.0 || !hand[0].is_finite() || !hand[1].is_finite() {
            self.rates = None;
            return;
        }
        let back = |v: &View| -> [f64; 3] { std::array::from_fn(|i| v.to_world[2][i]) };
        let moved: [f64; 3] =
            std::array::from_fn(|i| (cur.to_world[3][i] - prev.to_world[3][i]) / seconds);
        let turned: [f64; 3] = std::array::from_fn(|i| (back(cur)[i] - back(prev)[i]) / seconds);
        // What the hand alone turns the back axis.
        let handed = back(&orbit_view_within(prev, hand[0], hand[1], 0.0, 0.0));
        let by_hand: [f64; 3] = std::array::from_fn(|i| (handed[i] - back(prev)[i]) / seconds);
        let Some([moved_before, turned_before, by_hand_before]) =
            self.rates.replace([moved, turned, by_hand])
        else {
            return;
        };
        let mut a: [f64; 3] = std::array::from_fn(|i| moved[i] - moved_before[i]);
        let mut b: [f64; 3] = std::array::from_fn(|i| turned[i] - turned_before[i]);
        let mut z: [f64; 3] = std::array::from_fn(|i| by_hand[i] - by_hand_before[i]);
        // The way the pivot goes, as well as it is known.
        let arm = self.kept.unwrap_or(0.0);
        let going: [f64; 3] = std::array::from_fn(|i| {
            0.5 * (moved[i] + moved_before[i]) - arm * 0.5 * (turned[i] + turned_before[i])
        });
        let speed = dot3(going, going).sqrt();
        if speed > 1e-6 {
            let along = going.map(|g| g / speed);
            let less = 1.0 - 1.0 / (1.0 + (speed * Self::TIMING / Self::STILL).powi(2)).sqrt();
            for v in [&mut a, &mut b, &mut z] {
                let of = dot3(*v, along);
                for i in 0..3 {
                    v[i] -= less * of * along[i];
                }
            }
        }
        let w = dot3(z, z).sqrt();
        if w < Self::LEAST {
            return;
        }
        let (p, q) = (dot3(a, z) / w, dot3(b, z) / w);
        if p.abs() > Self::FAR * (w + q.abs()) + Self::SHOVE * seconds + 0.5 {
            return;
        }
        for kind in 0..2 {
            self.frames[kind] = self.frames[kind] * Self::FORGET[kind] + 1.0;
            for (sum, more) in
                self.sums[kind]
                    .iter_mut()
                    .zip([w * w, w * p, w * q, p * p, p * q, q * q])
            {
                *sum = *sum * Self::FORGET[kind] + more;
            }
        }
        // The few last frames, if they bear an arm out; else the many.
        if let Some(arm) = (0..2).find_map(|kind| self.told_by(kind)) {
            self.kept = Some(arm);
        }
    }

    /// The arm the frames remembered one way bear out, if any: 0 of a
    /// camera that turns about itself.
    fn told_by(&self, kind: usize) -> Option<f64> {
        let (frames, [ww, wp, wq, pp, pq, qq]) = (self.frames[kind], self.sums[kind]);
        if frames < 6.0 || ww < Self::ENOUGH || wq < Self::FOLLOWED * ww {
            return None;
        }
        let arm = wp / wq;
        // What the arm may be off by, of how far the frames are off it.
        let off =
            ((pp - 2.0 * arm * pq + arm * arm * qq).max(0.0) / (frames - 1.0) * ww).sqrt() / wq;
        if off > 0.12 * arm.abs() + 0.1 {
            None
        } else if arm < Self::NEAR {
            Some(0.0)
        } else {
            (arm <= Self::FAR).then_some(arm)
        }
    }
}

/// The share of the most a picture is turned by that a camera behind a
/// figure on foot is given.
pub(crate) const ON_FOOT: f64 = 0.68;

/// How many times the tracker started anew (a cut, a halt, another kind of
/// camera, the title holding the camera).
pub(crate) static STARTED_ANEW: AtomicU64 = AtomicU64::new(0);

/// The camera `part` of the way from `a` to `b`, which are not far apart:
/// what a picture frame generation made between two frames is taken as
/// drawn with (as `chasmlol/reflex2-framewarp-reshade` does). Its projection
/// is `b`'s.
pub(crate) fn partway(a: &View, b: &View, part: f64) -> View {
    let rest = 1.0 - part;
    let mix = |row: usize| -> [f64; 3] {
        std::array::from_fn(|i| a.to_world[row][i] * rest + b.to_world[row][i] * part)
    };
    let back = norm3(mix(2));
    let right = mix(0);
    let along = dot3(right, back);
    let right = norm3(std::array::from_fn(|i| right[i] - back[i] * along));
    let up = cross3(back, right);
    let at = mix(3);
    View {
        to_world: [
            [right[0], right[1], right[2], 0.0],
            [up[0], up[1], up[2], 0.0],
            [back[0], back[1], back[2], 0.0],
            [at[0], at[1], at[2], 1.0],
        ],
        from_world: [
            [right[0], up[0], back[0], 0.0],
            [right[1], up[1], back[1], 0.0],
            [right[2], up[2], back[2], 0.0],
            [-dot3(at, right), -dot3(at, up), -dot3(at, back), 1.0],
        ],
        ..*b
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::test_view;
    use super::super::{CameraTuning, PoseTracker, TRUST_ON, build_target_view, orbit_view};
    use super::*;

    /// The tracker with what lends it the input.
    struct Rig {
        pose: PoseTracker,
        tracker: Tracker,
    }

    impl Rig {
        fn new() -> Self {
            Self {
                pose: PoseTracker::new(CameraTuning::parse(None, None)),
                tracker: Tracker::new(),
            }
        }

        fn push_mouse(&mut self, ts_ns: u64, x: i64, y: i64) {
            self.pose.push_mouse(ts_ns, x, y);
        }

        fn observe(&mut self, view: &View, c: ConsumedInput, reset: bool) -> Option<Observed> {
            self.tracker.observe(view, c, reset)
        }

        fn aim(
            &mut self,
            seen: &Observed,
            now: u64,
            delay: u64,
            share: Share,
            hold: Option<Hold>,
        ) -> Prediction {
            self.tracker
                .aim(&self.pose.input(), seen, now, delay, share, hold)
        }
    }

    /// A camera 5 m behind a vehicle, turned by the hand from time to time
    /// (one way, then the other): the radius learned over `frames` frames
    /// of a vehicle that starts at `speed` m/s, gains `gain` m/s a second
    /// and turns `turning` radians a second, its camera swinging round with
    /// it. With it, what the orbit of a camera on foot makes of the same.
    fn ridden(speed: f64, gain: f64, turning: f64, frames: u32) -> (f64, f64) {
        let (mut ride, mut plain) = (Ride::default(), Circled::default());
        let dt = 1.0 / 60.0;
        let mut pivot = [0.0, 0.0, 1.0];
        let (mut speed, mut heading, mut hand) = (speed, 0.0_f64, 0.0);
        let at = |pivot: [f64; 3], yaw: f64| {
            // A camera at the pivot, turned, then drawn back 5 m along its back axis.
            let mut v = test_view(pivot, yaw, -0.1);
            for i in 0..3 {
                v.to_world[3][i] += 5.0 * v.to_world[2][i];
            }
            v
        };
        let mut v = at(pivot, 0.0);
        for k in 0..frames {
            let driven = k % 30 >= 6;
            if driven {
                hand += if k % 60 < 30 { 0.012 } else { -0.012 };
            }
            speed += gain * dt;
            heading += turning * dt;
            pivot[0] += speed * dt * heading.sin();
            pivot[1] += speed * dt * heading.cos();
            let next = at(pivot, heading + hand);
            ride.observe(&v, &next, driven, dt);
            plain.observe(&v, &next, driven);
            v = next;
        }
        (ride.orbit.kept(), plain.kept())
    }

    #[test]
    fn ride_radius_is_learned_under_way() {
        // At rest it is the plain orbit.
        let (ride, plain) = ridden(0.0, 0.0, 0.0, 120);
        assert!((ride - 5.0).abs() < 1e-6 && (plain - 5.0).abs() < 1e-6);
        // Straight on and speeding up, which the orbit of a camera on foot
        // cannot follow.
        let (ride, plain) = ridden(20.0, 4.0, 0.0, 240);
        assert!((ride - 5.0).abs() < 0.15, "radius {ride}");
        assert_eq!(plain, 0.0);
        // Round a bend 40 m and 100 m across, either way, the camera
        // swinging with the vehicle: the radius, or none, never another.
        for turning in [0.5, -0.5, 0.2, -0.2] {
            let (ride, _) = ridden(20.0, 2.0, turning, 480);
            assert!(
                ride == 0.0 || (ride - 5.0).abs() < 0.4,
                "turning {turning}: radius {ride}"
            );
        }
        let (ride, _) = ridden(20.0, 0.0, 0.2, 480);
        assert!((ride - 5.0).abs() < 0.4, "a steady bend: radius {ride}");
    }

    /// A camera at a time: where its pivot is, what it is turned right and
    /// up by other than the hand (the way its vehicle heads, a shake), and
    /// how long its arm is.
    type Followed = ([f64; 3], [f64; 2], f64);

    /// What the arm of a camera is told to be that follows `path` for
    /// `seconds`, turned by [`hand`] besides while `held` says so and
    /// about itself by `shake` (right and up, radians), far out in the
    /// world, at about 60 frames a second, the time between two known to
    /// within `timing` of it. With it, the arms told on the way.
    fn arms_told(
        seconds: f64,
        timing: f64,
        held: impl Fn(f64) -> bool,
        shake: impl Fn(f64) -> [f64; 2],
        path: impl Fn(f64) -> Followed,
    ) -> (Option<f64>, Vec<f64>) {
        let mut boom = Boom::default();
        let mut by_hand = [0.0; 2];
        let at = |t: f64, by_hand: [f64; 2]| {
            let (pivot, turned, arm) = path(t);
            let (yaw, pitch) = (turned[0] + by_hand[0], turned[1] + by_hand[1]);
            let swung = test_view(pivot, yaw, pitch);
            // As the title keeps it.
            let place = std::array::from_fn(|i| {
                f64::from((swung.to_world[3][i] + arm * swung.to_world[2][i]) as f32)
            });
            let shaken = shake(t);
            test_view(place, yaw + shaken[0], pitch + shaken[1])
        };
        let mut seed = 12345_u32;
        let mut chance = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            f64::from(seed >> 8) / f64::from(1_u32 << 23) - 1.0
        };
        let (mut t, mut v) = (0.0, at(0.0, by_hand));
        let mut told = Vec::new();
        while t < seconds {
            let dt = (1.0 + 0.2 * chance()) / 60.0;
            let turn = if held(t) {
                let (before, after) = (hand(t), hand(t + dt));
                [after.0 - before.0, after.1 - before.1]
            } else {
                [0.0; 2]
            };
            t += dt;
            by_hand = [by_hand[0] + turn[0], by_hand[1] + turn[1]];
            let next = at(t, by_hand);
            boom.observe(&v, &next, turn, dt * (1.0 + timing * chance()));
            told.extend(boom.kept);
            v = next;
        }
        (boom.kept, told)
    }

    fn arm_told(seconds: f64, timing: f64, path: impl Fn(f64) -> Followed) -> Option<f64> {
        arms_told(seconds, timing, |_| true, |_| [0.0; 2], path).0
    }

    /// A hand on the mouse, never still: the turn right and up, radians.
    fn hand(t: f64) -> (f64, f64) {
        (
            0.25 * (2.3 * t).sin() + 0.08 * (7.1 * t).sin() + 0.03 * (17.0 * t).sin(),
            0.06 * (3.1 * t).sin() + 0.02 * (11.0 * t).sin(),
        )
    }

    const OUT: [f64; 3] = [4000.0, -2500.0, 30.0];
    const LEVEL: [f64; 2] = [0.0, -0.1];

    #[test]
    fn the_arm_is_told_of_a_figure_standing_and_running() {
        let stood = arm_told(4.0, 0.0, |_| (OUT, LEVEL, 2.5));
        assert!(stood.is_some_and(|a| (a - 2.5).abs() < 0.05), "{stood:?}");
        // Running, never still, the camera turned all the while: what the
        // orbit of a camera on foot learns nothing from.
        let run = |t: f64| {
            [
                OUT[0] + 0.2 * (1.3 * t).sin(),
                OUT[1] + 6.0 * t + 0.3 * (3.0 * t).sin(),
                OUT[2] + 0.03 * (12.0 * t).sin(),
            ]
        };
        for timing in [0.0, 0.05] {
            let ran = arm_told(4.0, timing, |t| (run(t), LEVEL, 2.5));
            assert!(
                ran.is_some_and(|a| (a - 2.5).abs() < 0.15),
                "{timing}: {ran:?}"
            );
        }
        let mut plain = Circled::default();
        let mut v = test_view(run(0.0), 0.0, -0.1);
        for k in 1..240 {
            let t = f64::from(k) / 60.0;
            let (yaw, pitch) = hand(t);
            let mut next = test_view(run(t), yaw, pitch - 0.1);
            for i in 0..3 {
                next.to_world[3][i] += 2.5 * next.to_world[2][i];
            }
            plain.observe(&v, &next, true);
            v = next;
        }
        assert_eq!(plain.kept(), 0.0);
        // The camera drawn in, as when the figure aims: the arm follows.
        let aimed = arm_told(6.0, 0.0, |t| {
            (run(t), LEVEL, 3.0 - 2.1 * ((t - 2.0) / 0.4).clamp(0.0, 1.0))
        });
        assert!(aimed.is_some_and(|a| (a - 0.9).abs() < 0.1), "{aimed:?}");
        // A camera that turns about itself as it goes: no arm, and known so.
        let itself = arm_told(4.0, 0.0, |t| (run(t), LEVEL, 0.0));
        assert_eq!(itself, Some(0.0));
    }

    #[test]
    fn the_arm_is_told_of_every_kind_of_vehicle_under_way() {
        // A car at 30 m/s and gaining, round a bend 120 m across, its
        // camera swinging round with it and turned by the hand besides.
        for (timing, turning) in [(0.0, 0.5), (0.05, 0.5), (0.05, -0.5), (0.05, 0.0)] {
            let car = arm_told(5.0, timing, |t: f64| {
                let heading: f64 = turning * t;
                let pivot = if turning == 0.0 {
                    [OUT[0], OUT[1] + 30.0 * t + 2.0 * t * t, OUT[2]]
                } else {
                    let across = 30.0 / turning;
                    [
                        OUT[0] + across * (1.0 - heading.cos()),
                        OUT[1] + across * heading.sin(),
                        OUT[2],
                    ]
                };
                (pivot, [heading, -0.1], 7.0)
            });
            assert!(
                car.is_some_and(|a| (a - 7.0).abs() < 0.5),
                "a car, {timing} {turning}: {car:?}"
            );
        }
        // A boat at 15 m/s on a swell, heaving and pitching with it.
        let boat = arm_told(6.0, 0.05, |t| {
            (
                [OUT[0], OUT[1] + 15.0 * t, 0.3 * (5.0 * t).sin()],
                [0.02 * (2.0 * t).sin(), -0.1 + 0.03 * (5.0 * t).sin()],
                9.0,
            )
        });
        assert!(
            boat.is_some_and(|a| (a - 9.0).abs() < 0.7),
            "a boat: {boat:?}"
        );
        // An aeroplane at 90 m/s, climbing and banking round, looked along
        // and looked out of sideways: its arm, or none; never another.
        for aside in [0.0, 1.57] {
            let plane = arm_told(8.0, 0.05, |t: f64| {
                let heading: f64 = 0.1 * t;
                (
                    [
                        OUT[0] + 900.0 * (1.0 - heading.cos()),
                        OUT[1] + 900.0 * heading.sin(),
                        OUT[2] + 400.0 + 8.0 * t,
                    ],
                    [heading + aside, -0.1],
                    16.0,
                )
            });
            assert!(
                plane.is_none_or(|a| (a - 16.0).abs() < 1.6),
                "an aeroplane, {aside}: {plane:?}"
            );
            if aside == 0.0 {
                assert!(plane.is_some(), "an aeroplane looked along: no arm");
            }
        }
        // A camera thrown about once (struck, or cut) is not told from.
        let struck = arm_told(5.0, 0.0, |t| {
            let thrown = if (2.0..2.02).contains(&t) { 1.5 } else { 0.0 };
            ([OUT[0] + thrown, OUT[1] + 30.0 * t, OUT[2]], LEVEL, 7.0)
        });
        assert!(
            struck.is_some_and(|a| (a - 7.0).abs() < 0.5),
            "struck: {struck:?}"
        );
        // A camera on the bonnet, turned about itself: no arm, and known so.
        let bonnet = arm_told(4.0, 0.05, |t| {
            ([OUT[0], OUT[1] + 30.0 * t, OUT[2]], LEVEL, 0.0)
        });
        assert_eq!(bonnet, Some(0.0));
    }

    #[test]
    fn a_camera_shaken_is_not_taken_to_turn_about_itself() {
        // On its way at 30 m/s, shaken about itself some twenty times a
        // second: as hard as the hand changes its turning from one frame
        // to the next (0.03 degrees either way), four times as hard, and
        // twenty times.
        let on_its_way = |t: f64| -> Followed { ([OUT[0], OUT[1] + 30.0 * t, OUT[2]], LEVEL, 7.0) };
        for hard in [0.0005, 0.002, 0.01] {
            let shake = |t: f64| {
                [
                    hard * (131.0 * t).sin() + 0.75 * hard * (77.0 * t).cos(),
                    hard * (113.0 * t).sin(),
                ]
            };
            // With the hand on it all the while: its arm, or none, at
            // every frame one was told at; never another.
            let (_, told) = arms_told(8.0, 0.05, |_| true, shake, on_its_way);
            let off = told.iter().map(|a| (a - 7.0).abs()).fold(0.0, f64::max);
            assert!(off < 1.4, "shaken {hard}: told {off} m off on the way");
            // Shaken as hard as the hand turns it, the arm is told; harder,
            // the frames are too far off each other to tell one by (a
            // camera shaken so all the while has none: a limit).
            if hard < 0.002 {
                assert!(
                    told.len() > 300,
                    "shaken {hard}: told at {} frames",
                    told.len()
                );
            }
            // The hand taken off after two seconds, the shake going on: the
            // arm told while it was on, to the end.
            let (arm, told) = arms_told(8.0, 0.05, |t| t < 2.0, shake, on_its_way);
            if hard < 0.002 {
                assert!(
                    arm.is_some_and(|a| (a - 7.0).abs() < 1.0),
                    "{hard}: {arm:?}"
                );
            }
            assert!(told.iter().all(|a| (a - 7.0).abs() < 1.4), "{hard}");
        }
        // An arm told before the shake began is the arm through it, the
        // hand on the camera or off it.
        for held_to in [2.0, 8.0] {
            let (arm, told) = arms_told(
                8.0,
                0.05,
                |t| t < held_to,
                |t| {
                    if t < 1.0 {
                        [0.0; 2]
                    } else {
                        [0.01 * (131.0 * t).sin(), 0.01 * (113.0 * t).sin()]
                    }
                },
                on_its_way,
            );
            assert!(
                arm.is_some_and(|a| (a - 7.0).abs() < 1.0),
                "{held_to}: {arm:?}"
            );
            assert!(told.len() > 400 && told.iter().all(|a| (a - 7.0).abs() < 1.4));
        }
    }

    /// A camera 9 m behind a boat at 15 m/s, turned by a mouse it follows
    /// 1:1 and never left alone: what the tracker says of each frame over
    /// `frames`, `kind` setting what kind of camera a frame is of.
    fn boated(
        t: &mut Rig,
        frames: std::ops::Range<u64>,
        kind: impl Fn(u64, &mut ConsumedInput) -> bool,
    ) -> Vec<Prediction> {
        const FRAME: u64 = 16_666_000;
        let scale = 0.001;
        frames
            .filter_map(|k| {
                let frame_ns = k * FRAME;
                let seconds = frame_ns as f64 * 1e-9;
                let (yaw, _) = hand(seconds);
                let mut c = ConsumedInput {
                    vehicle: true,
                    frame_ns,
                    mouse_ts: frame_ns - 1_000_000,
                    mouse_x: (yaw / scale).round() as i64,
                    scale: [scale, -scale],
                    ..Default::default()
                };
                let reset = kind(k, &mut c);
                let mut view = test_view(
                    [OUT[0], OUT[1] + 15.0 * seconds, OUT[2]],
                    scale * c.mouse_x as f64,
                    -0.1,
                );
                for i in 0..3 {
                    view.to_world[3][i] += 9.0 * view.to_world[2][i];
                }
                t.push_mouse(frame_ns, c.mouse_x, 0);
                let seen = t.observe(&view, c, reset)?;
                Some(t.aim(&seen, frame_ns + 5_000_000, 0, Share::OWN, None))
            })
            .collect()
    }

    #[test]
    fn the_tracker_tells_the_arm_of_a_boat_and_keeps_it_while_the_camera_is_the_same_kind() {
        let mut t = Rig::new();
        let under_way = boated(&mut t, 1..120, |_, _| false);
        let last = under_way.last().unwrap();
        assert!(
            last.arm.is_some_and(|a| (a - 9.0).abs() < 0.6),
            "{:?}",
            last.arm
        );
        // Told within a quarter of a second of the first frame.
        let first = under_way.iter().position(|p| p.arm.is_some());
        assert!(first.is_some_and(|i| i < 15), "{first:?}");
        // The title holds the camera for a frame (or the picture is cut):
        // the tracker starts anew, the arm is the boat's still.
        let held = boated(&mut t, 120..123, |k, _| k == 120);
        assert!(
            held.iter()
                .all(|p| p.arm.is_some_and(|a| (a - 9.0).abs() < 0.6))
        );
        // Out of the boat: nothing is known of the camera on foot.
        let on_foot = boated(&mut t, 123..126, |_, c| {
            c.vehicle = false;
            false
        });
        assert!(on_foot.iter().all(|p| p.arm.is_none()));
        // The first person turns about itself, whatever was told before.
        let first_person = boated(&mut t, 126..129, |_, c| {
            c.first = true;
            false
        });
        assert!(first_person.iter().all(|p| p.arm == Some(0.0)));
    }

    #[test]
    fn a_camera_on_foot_is_given_the_share_of_the_turn_it_is_set() {
        let most = |on_foot: Option<f64>| {
            let mut t = Rig::new();
            if let Some(share) = on_foot {
                t.tracker.on_foot = share;
            }
            const FRAME: u64 = 16_666_000;
            let scale = 0.001;
            (1..90u64)
                .filter_map(|k| {
                    let frame_ns = k * FRAME;
                    // A mouse turned steadily, fast.
                    let c = ConsumedInput {
                        frame_ns,
                        mouse_ts: frame_ns - 1_000_000,
                        mouse_x: (k * 40) as i64,
                        scale: [scale, -scale],
                        ..Default::default()
                    };
                    let view = test_view([0.0; 3], scale * c.mouse_x as f64, 0.0);
                    let now = frame_ns + 20_000_000;
                    t.push_mouse(now, c.mouse_x + 48, 0);
                    let seen = t.observe(&view, c, false)?;
                    Some(t.aim(&seen, now, 0, Share::OWN, None).turn[0].abs())
                })
                .fold(0.0, f64::max)
        };
        let (own, as_a_vehicle) = (most(None), most(Some(0.36)));
        assert!(own > 0.0 && (own - most(Some(ON_FOOT))).abs() < 1e-12);
        assert!(
            (as_a_vehicle / own - 0.36 / ON_FOOT).abs() < 0.02,
            "{as_a_vehicle} of {own}"
        );
    }

    #[test]
    fn the_arm_is_kept_over_a_cut_of_the_same_kind_of_camera() {
        let mut boom = Boom {
            kept: Some(7.0),
            frames: [9.0; 2],
            ..Boom::default()
        };
        boom.anew(true);
        assert_eq!((boom.kept, boom.frames), (Some(7.0), [0.0; 2]));
        boom.anew(false);
        assert_eq!(boom.kept, None);
    }

    #[test]
    fn orbit_radius_is_kept_while_the_camera_is_carried_along() {
        let mut orbit = Circled::default();
        let mut v = test_view([0.0, -3.0, 1.0], 0.0, 0.0);
        assert_eq!(orbit.kept(), 0.0);
        for _ in 0..12 {
            let next = orbit_view(&v, 0.01, 0.003, 3.0);
            orbit.observe(&v, &next, true);
            v = next;
        }
        assert!((orbit.kept() - 3.0).abs() < 1e-8);
        // Walked on without a turn: nothing is learned and the radius is let go of.
        for _ in 0..12 {
            let mut next = v;
            next.to_world[3][0] += 0.03;
            orbit.observe(&v, &next, false);
            v = next;
        }
        assert!(orbit.effective() < 0.1, "effective {}", orbit.effective());
        assert!((orbit.kept() - 3.0).abs() < 1e-8);
        // The turn the tracker allows at 60 frames a second, about a pivot
        // 4 m off: the pivot stays within 15 cm of camera travel, not within 5.
        let turn = 1.29_f64.to_radians();
        let pivot = |v: &View, i: usize| v.to_world[3][i] - 4.0 * v.to_world[2][i];
        let (near, far) = (
            orbit_view(&v, turn, 0.0, 4.0),
            orbit_view_within(&v, turn, 0.0, 4.0, 0.15),
        );
        assert!((0..3).all(|i| (pivot(&v, i) - pivot(&far, i)).abs() < 1e-9));
        assert!((0..3).any(|i| (pivot(&v, i) - pivot(&near, i)).abs() > 0.01));
        assert_eq!(Circled::default().kept(), 0.0);
    }

    #[test]
    fn partway_camera_lies_between_and_stays_a_camera() {
        let a = test_view([1.0, 2.0, 3.0], 0.0, 0.0);
        let mut b = build_target_view(&a, 0.04, 0.02);
        b.to_world[3] = [1.3, 2.0, 3.1, 1.0];
        let mid = partway(&a, &b, 0.5);
        let (yaw, pitch, moved) = observed_camera_delta(&a, &mid);
        assert!(
            (yaw - 0.02).abs() < 1e-5 && (pitch - 0.01).abs() < 1e-5,
            "yaw={yaw} pitch={pitch}"
        );
        assert!((moved - 0.5 * (0.09f64 + 0.01).sqrt()).abs() < 1e-9);
        for i in 0..3 {
            for j in 0..3 {
                let want = if i == j { 1.0 } else { 0.0 };
                assert!((dot3(axis(&mid, i), axis(&mid, j)) - want).abs() < 1e-12);
            }
            // The way back is the inverse: the camera's place goes to the origin.
            let back: f64 = (0..3)
                .map(|k| mid.to_world[3][k] * mid.from_world[k][i])
                .sum::<f64>()
                + mid.from_world[3][i];
            assert!(back.abs() < 1e-12);
        }
        // Right-handed as the title's: up is back cross right.
        assert!(dot3(cross3(axis(&mid, 2), axis(&mid, 0)), axis(&mid, 1)) > 0.999_999);
        let whole = partway(&a, &b, 1.0);
        for i in 0..4 {
            for j in 0..4 {
                assert!((whole.to_world[i][j] - b.to_world[i][j]).abs() < 1e-12);
            }
        }
    }

    #[test]
    fn a_frames_pictures_have_their_shares() {
        let apart = 5_500_000;
        assert_eq!(Share::of(0, 1, apart, 0), Share::OWN);
        assert_eq!(Share::of(2, 3, apart, 0), Share::OWN);
        // Past the count: nothing known of it, taken as the title's own.
        assert_eq!(Share::of(3, 3, apart, 0), Share::OWN);
        let first = Share::of(0, 3, apart, 0);
        assert!(
            (first.part - 1.0 / 3.0).abs() < 1e-12
                && first.place == 0
                && first.earlier == 2 * apart
        );
        let second = Share::of(1, 3, apart, 0);
        assert!(
            (second.part - 2.0 / 3.0).abs() < 1e-12 && second.place == 1 && second.earlier == apart
        );
        // Presented at their own times: aimed at their own now.
        assert_eq!(Share::of(0, 2, apart, apart).earlier, 0);
        assert_eq!(Share::of(0, 2, apart, apart + 1).earlier, 0);
        assert_eq!(Share::of(0, 2, apart, 500_000).earlier, 5_000_000);
    }

    #[test]
    fn a_stick_is_not_rewound_past_the_pictures_moment() {
        assert!((rewound(0.010, 0.5, 0.008, -0.004) - 0.006).abs() < 1e-12);
        assert!((rewound(0.002, 0.5, 0.008, -0.001) + 0.001).abs() < 1e-12);
        assert!((rewound(-0.010, -0.5, 0.008, 0.004) + 0.006).abs() < 1e-12);
        assert!((rewound(-0.002, -0.5, 0.008, 0.001) - 0.001).abs() < 1e-12);
        // A stick at rest is where it is.
        assert_eq!(rewound(0.003, 0.0, 0.008, -0.004), 0.003);
    }

    /// A mouse moved at a steady rate, a first-person camera that follows
    /// it, 16 ms frames presented 10 ms after their camera was taken, each
    /// as two pictures 8 ms apart on the screen and presented together.
    #[test]
    fn generated_picture_is_aimed_as_far_as_the_titles_own_in_steady_motion() {
        const MS: u64 = 1_000_000;
        let scale = 0.001;
        let mut t = Rig::new();
        let mut pushed = 0u64;
        let mut last = (Prediction::default(), Prediction::default());
        for k in 1..40u64 {
            let frame_ns = k * 16 * MS;
            let mouse_ts = frame_ns - MS;
            let now = frame_ns + 10 * MS;
            // One count a millisecond, each at its millisecond.
            while pushed * MS < now {
                pushed += 1;
                t.push_mouse(pushed * MS, pushed as i64, 0);
            }
            let counts = (mouse_ts / MS) as i64;
            let c = ConsumedInput {
                first: true,
                frame_ns,
                mouse_ts,
                mouse_x: counts,
                scale: [scale, -scale],
                ..Default::default()
            };
            let view = test_view([0.0; 3], scale * counts as f64, 0.0);
            let Some(seen) = t.observe(&view, c, false) else {
                continue;
            };
            let made = t.aim(&seen, now, 0, Share::of(0, 2, 8 * MS, 0), None);
            let own = t.aim(&seen, now, 0, Share::of(1, 2, 8 * MS, 0), None);
            last = (made, own);
        }
        let (made, own) = last;
        // The title's own: the 11 counts since its camera's.
        assert!((own.raw[0] - 0.011).abs() < 1e-6, "own raw {:?}", own.raw);
        // The made one: half a frame's turn to the frame's camera, and the 3
        // counts the mouse had gone on by 8 ms before now.
        assert!(
            (made.raw[0] - 0.011).abs() < 1e-6,
            "made raw {:?}",
            made.raw
        );
        assert!((made.turn[0] - own.turn[0]).abs() < 1e-4 && own.turn[0] > 0.009);
        assert!(made.trusted && own.trusted);
        let (drawn, frame) = (made.drawn.unwrap(), own.drawn.unwrap());
        let (yaw, pitch, _) = observed_camera_delta(&drawn, &frame);
        assert!(
            (yaw - 0.008).abs() < 1e-6 && pitch.abs() < 1e-9,
            "yaw={yaw}"
        );
        // And what each picture shows is where the mouse pointed at its
        // moment on the screen: 8 ms of turn apart.
        let shown = |p: &Prediction| {
            observed_camera_delta(
                &test_view([0.0; 3], 0.0, 0.0),
                &orbit_view(&p.drawn.unwrap(), p.raw[0], p.raw[1], 0.0),
            )
            .0
        };
        assert!((shown(&own) - shown(&made) - 0.008).abs() < 1e-6);
    }

    #[test]
    fn generated_picture_is_not_aimed_before_its_own_moment() {
        const MS: u64 = 1_000_000;
        let scale = 0.001;
        let mut t = Rig::new();
        let mut made = Prediction::default();
        for k in 1..30u64 {
            let frame_ns = k * 16 * MS;
            let mouse_ts = frame_ns - MS;
            // 8 ms before this now lies before the picture's own moment (9 ms
            // before the frame's input was taken, half the way from the frame before's).
            let now = frame_ns - 4 * MS;
            for ms in (k - 1) * 16..k * 16 {
                t.push_mouse((ms + 1) * MS, ms as i64 + 1, 0);
            }
            let counts = (mouse_ts / MS) as i64;
            let c = ConsumedInput {
                first: true,
                frame_ns,
                mouse_ts,
                mouse_x: counts,
                scale: [scale, -scale],
                ..Default::default()
            };
            let view = test_view([0.0; 3], scale * counts as f64, 0.0);
            let Some(seen) = t.observe(&view, c, false) else {
                continue;
            };
            made = t.aim(&seen, now, 0, Share::of(0, 2, 8 * MS, 0), None);
        }
        // Read at its own moment, half the way between the two frames'
        // inputs: it is shown as drawn, not turned back.
        assert!(made.raw[0].abs() < 1e-6, "raw {:?}", made.raw);
    }

    #[test]
    fn a_turn_is_held_to_the_one_before() {
        let step = 0.002;
        let (still, no) = ([0.0; 2], [false; 2]);
        let h = |t, b, adv, opp| held_turn(t, b, step, adv, opp);
        // It grows a step at a time, from nothing and from a turn the same way.
        assert_eq!(h([0.010, -0.010], [0.0; 2], still, no), [0.002, -0.002]);
        assert_eq!(
            h([0.010, -0.010], [0.004, -0.004], still, no),
            [0.006, -0.006]
        );
        assert_eq!(h([0.005, 0.0], [0.004, 0.0], still, no), [0.005, 0.0]);
        // It falls a step at a time while the camera stands,
        assert_eq!(h([0.0, 0.003], [0.010, 0.004], still, no), [0.008, 0.003]);
        assert_eq!(
            h([-0.010, 0.010], [0.010, -0.001], still, no),
            [0.008, 0.001]
        );
        // by what the camera has turned that way as well,
        assert_eq!(
            h([0.0, 0.0], [0.010, -0.010], [0.020, -0.004], no),
            [0.0, -0.004]
        );
        assert_eq!(
            h([0.0, 0.0], [0.010, -0.010], [-0.020, 0.004], no),
            [0.008, -0.008]
        );
        // past nothing by a step at most,
        assert_eq!(
            h([-0.010, 0.0005], [0.010, -0.010], [0.020, -0.020], no),
            [-0.002, 0.0005]
        );
        // and by a step alone while the input goes the other way.
        assert_eq!(
            h(
                [-0.010, 0.0],
                [0.010, -0.010],
                [0.020, -0.020],
                [true, false]
            ),
            [0.008, 0.0]
        );
        assert_eq!(h([f64::NAN, 0.001], [0.0; 2], still, no), [0.0, 0.001]);
    }

    /// A mouse turned one way at a steady rate and then at once the other,
    /// a first-person camera that follows it 1:1, 60 frames a second shown
    /// as two pictures each. Gives, for each picture shown, the turn applied
    /// and the camera's yaw with it.
    fn reversal(hold: Option<Hold>, stop: bool) -> Vec<(f64, f64)> {
        const US: u64 = 1_000;
        let scale = 0.001;
        let frame = 16_666 * US;
        let mut t = Rig::new();
        let mut out = Vec::new();
        // Counts: one a millisecond one way to 600 ms, then the other (or none).
        let count_at = |ns: u64| -> i64 {
            let ms = (ns / 1_000_000) as i64;
            if ms <= 600 {
                ms
            } else if stop {
                600
            } else {
                1200 - ms
            }
        };
        let mut pushed_ms = 0u64;
        for k in 1..70u64 {
            let frame_ns = k * frame;
            let mouse_ts = frame_ns - 1_000 * US;
            let c = ConsumedInput {
                first: true,
                frame_ns,
                mouse_ts,
                mouse_x: count_at(mouse_ts),
                scale: [scale, -scale],
                ..Default::default()
            };
            let view = test_view([0.0; 3], scale * c.mouse_x as f64, 0.0);
            // Shown 20 ms after its input was taken, the made picture first
            // and the title's own half a frame later.
            let mut seen = None;
            for place in 0..2u32 {
                let now = frame_ns + 20_000 * US + u64::from(place) * frame / 2;
                while pushed_ms * 1_000_000 < now {
                    pushed_ms += 1;
                    t.push_mouse(pushed_ms * 1_000_000, count_at(pushed_ms * 1_000_000), 0);
                }
                if place == 0 {
                    seen = t.observe(&view, c, false);
                }
                let Some(seen) = seen else {
                    continue;
                };
                let p = t.aim(
                    &seen,
                    now,
                    0,
                    Share::of(place, 2, frame / 2, frame / 2),
                    hold,
                );
                let yaw =
                    observed_camera_delta(&test_view([0.0; 3], 0.0, 0.0), &p.drawn.unwrap()).0;
                out.push((p.turn[0], yaw + p.turn[0]));
            }
        }
        out
    }

    #[test]
    fn a_turn_swings_over_step_by_step_when_the_mouse_turns_round() {
        let step = 6.0_f64.to_radians() / 120.0;
        let hold = Hold {
            step,
            apart: 8_333_000,
            pictures: 2,
        };
        let jump = |v: &[(f64, f64)]| {
            v.windows(2)
                .map(|w| (w[1].0 - w[0].0).abs())
                .fold(0.0, f64::max)
        };
        let free = reversal(None, false);
        let held = reversal(Some(hold), false);
        let lead = free.iter().map(|p| p.0).fold(0.0, f64::max);
        assert!(lead > 10.0 * step, "the turn asked for: {lead}");
        // Not held, the turn goes over in a few pictures, half of the
        // turn asked for and more between two of them.
        assert!(jump(&free) > 0.5 * lead, "free {free:?}");
        // Held, by a step a picture once the mouse is seen to have turned
        // round (the picture after), and it gets there.
        let over = held
            .windows(2)
            .filter(|w| (w[1].0 - w[0].0).abs() > step + 1e-12)
            .count();
        assert!(over <= 1, "held {held:?}");
        assert!(jump(&held) < 0.3 * jump(&free), "held {held:?}");
        let (last_free, last_held) = (free.last().unwrap().0, held.last().unwrap().0);
        assert!(last_free < -0.9 * lead, "free ends at {last_free}");
        assert!(
            (last_held - last_free).abs() < 1e-9,
            "held ends at {last_held}"
        );
    }

    #[test]
    fn a_held_turn_is_given_up_as_the_camera_arrives() {
        let step = 6.0_f64.to_radians() / 120.0;
        let hold = Hold {
            step,
            apart: 8_333_000,
            pictures: 2,
        };
        let held = reversal(Some(hold), true);
        // The mouse stops at 600 counts: the picture gets there and stays,
        // as it does not held, never back by more than a step.
        let free = reversal(None, true);
        assert_eq!(held[60..], free[60..]);
        let end = 0.600;
        let most = held.iter().map(|p| p.1).fold(0.0, f64::max);
        assert!(most <= end + 2.0 * step, "shown as far as {most}: {held:?}");
        for w in held.windows(2) {
            assert!(w[1].1 - w[0].1 >= -step - 1e-9, "back: {held:?}");
        }
        let last = held.last().unwrap();
        assert!(
            last.0.abs() < 1e-9 && (last.1 - end).abs() < 1e-9,
            "{last:?}"
        );
    }

    /// A stick pushed over while the camera has not yet answered, two
    /// pictures to a frame: with its growth held, the turn rises evenly
    /// from picture to picture to where it would have jumped, and no
    /// further.
    #[test]
    fn a_held_turn_rises_evenly_over_the_pictures() {
        const MS: u64 = 1_000_000;
        let mut jumped = Rig::new();
        let mut held = Rig::new();
        let step = 0.002;
        let (mut free, mut eased) = (Vec::new(), Vec::new());
        for k in 1..14u64 {
            let frame_ns = k * 33 * MS;
            let now = frame_ns + 30 * MS;
            // From the fifth frame on, a stick the title has taken while its
            // camera stands still, and more of it not yet taken.
            let pushed = k.saturating_sub(4) as i64 * 20_000;
            let ahead = if k >= 5 { 60_000 } else { 0 };
            let c = ConsumedInput {
                frame_ns,
                stick_ts: frame_ns - MS,
                stick_x: pushed,
                scale: [1.0, 1.0],
                ..Default::default()
            };
            let view = test_view([0.0; 3], 0.0, 0.0);
            let hold = Hold {
                step,
                apart: 16 * MS,
                pictures: 2,
            };
            for (t, out, grow) in [
                (&mut jumped, &mut free, None),
                (&mut held, &mut eased, Some(hold)),
            ] {
                t.pose.consumed.stick_x = pushed + ahead;
                let Some(seen) = t.observe(&view, c, false) else {
                    continue;
                };
                // A stick's scale known, whatever the still camera taught.
                t.tracker.stick_yaw.per_unit = 0.5;
                t.tracker.stick_yaw.known = true;
                t.tracker.stick_yaw.trust = TRUST_ON;
                t.tracker.stick_yaw.eased = 1.0;
                for place in 0..2 {
                    let share = Share::of(place, 2, 16 * MS, 16 * MS);
                    out.push(t.aim(&seen, now, 0, share, grow).turn[0]);
                }
            }
        }
        let top = free.iter().cloned().fold(0.0, f64::max);
        assert!(top > 4.0 * step, "the turn asked for: {top}");
        // Not held: most of the way in the first frame it is asked for.
        let first = free.iter().position(|t| *t > 0.0).unwrap();
        assert!(free[first + 1] > 0.6 * top, "free {free:?}");
        // Held: a step a picture until it is there, never more.
        let first = eased.iter().position(|t| *t > 0.0).unwrap();
        assert!((eased[first] - step).abs() < 1e-12, "held {eased:?}");
        for (i, pair) in eased[first..].windows(2).enumerate() {
            let rise = pair[1] - pair[0];
            assert!(rise <= step + 1e-12, "picture {i}: {eased:?}");
            if pair[1] < 0.9 * top {
                assert!((rise - step).abs() < 1e-9, "picture {i}: {eased:?}");
            }
        }
        assert!((eased.last().unwrap() - free.last().unwrap()).abs() < 1e-9);
    }
}

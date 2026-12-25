//! Where moving parts first and last meet between two solves of their mates.
//!
//! This is the one search behind guarded drags and motions. A drag stops at the first place it
//! finds; a motion plays on and asks where the parts part again.
//!
//! It is conservative advancement (Mirtich, *Impulse-based Dynamic Simulation of Rigid Body
//! Systems*, 1996), with the motion bound taken along a direction for each pair of triangles as
//! in C2A (Tang, Kim and Manocha, *C2A: Controlled Conservative Advancement for Continuous
//! Collision Detection of Polygonal Models*, 2009). A [`Course`] says where every part is at a
//! time. Over a [`Stretch`] of it one part is looked at from the other, so parts that move
//! together do not move at all, and each corner of a triangle runs inside the hull of three
//! points: those of the parabola through its places at the stretch's start, middle and end. Two
//! triangles stay apart over the stretch when some direction keeps their hulls apart. A part
//! that slides along another, or turns in its hole, is so followed in steps as long as its path
//! is straight, however close it is. A stretch that shows no such direction is halved, until it
//! is too short to matter: there the parts meet.
//!
//! How near is meeting is a [`Gap`]. Parts that were apart meet when their meshes can no
//! longer show them apart. Parts that touch from the start, as mated ones do, may slide and
//! turn on each other; they meet when one is in the other by more than their meshes leave open.
//! That shows where their surfaces cross, or in a point behind a face of one that is also
//! within the other.

use std::rc::Rc;

use glam::{DMat3, DVec3};

use super::geometry::{Bounds, Solid, nearest};
use super::{LocalMesh, certified};
use crate::path::OccurrencePath;
use crate::placement::Placement;
use std::sync::Arc;

/// The most anything turns over a stretch, in radians: 15 degrees, over which a parabola is
/// within a hundredth of a percent of the radius of any turn.
const TURN: f64 = std::f64::consts::PI / 12.0;
/// A stretch over which a pair moves less than this, in millimetres, is not halved for space.
const FINE: f64 = 2e-6;
/// Relative movement that is only rounding, in millimetres.
const STILL: f64 = 1e-8;
/// How often a stretch may be halved.
const HALVINGS: u32 = 48;

/// A part that takes part, with its certified mesh in its own frame.
pub(super) struct Part {
    pub path: OccurrencePath,
    pub label: String,
    /// The rigid sub-assembly it is in, or itself: parts with one mover never meet.
    pub mover: OccurrencePath,
    pub mesh: Arc<LocalMesh>,
}

impl Part {
    pub fn solid(&self) -> &Solid {
        self.mesh.solid()
    }

    /// The label and the display reference of the face triangle `t` is on.
    pub fn face(&self, t: u32) -> super::motion::MotionFace {
        let f = self.solid().face(t) as usize;
        super::motion::MotionFace {
            path: self.path.clone(),
            face: self.mesh.faces[f].1.clone(),
            reference: self.mesh.face_names[f].clone(),
        }
    }
}

/// Where every part is at one time of a course.
pub(super) struct Sample<S> {
    pub time: f64,
    pub poses: Vec<Placement>,
    /// What counts turns, in radians: a pose shows a turn only to within a whole one.
    pub turns: Vec<f64>,
    pub state: S,
}

/// Parts moving over time, as their mates take them.
pub(super) trait Course {
    /// What a place is reached from.
    type State;
    /// The longest stretch of time that still counts as one moment.
    const MOMENT: f64;
    /// Where everything is at `time`, coming from `from`.
    fn at(&mut self, from: &Sample<Self::State>, time: f64) -> Result<Rc<Sample<Self::State>>, String>;
}

/// A part of a course, by three places on it.
pub(super) struct Stretch<S> {
    pub from: Rc<Sample<S>>,
    pub mid: Rc<Sample<S>>,
    pub to: Rc<Sample<S>>,
}

impl<S> Clone for Stretch<S> {
    fn clone(&self) -> Self {
        Stretch { from: self.from.clone(), mid: self.mid.clone(), to: self.to.clone() }
    }
}

impl<S> Stretch<S> {
    pub fn of<C: Course<State = S>>(course: &mut C, from: &Rc<Sample<S>>, to: f64) -> Result<Self, String> {
        let mid = course.at(from, 0.5 * (from.time + to))?;
        let to = course.at(&mid, to)?;
        Ok(Stretch { from: from.clone(), mid, to })
    }

    /// Whether nothing turns so far that three places do not say how it went.
    pub fn is_short(&self) -> bool {
        let half = 0.5 * TURN;
        [(&self.from, &self.mid), (&self.mid, &self.to)].into_iter().all(|(a, b)| {
            a.turns.len() == b.turns.len()
                && a.turns.iter().zip(&b.turns).all(|(a, b)| (a - b).abs() <= half)
                && a.poses.iter().zip(&b.poses).all(|(a, b)| turned(a, b) <= half)
        })
    }

    /// The course from `from` to `to` in stretches that are short.
    pub fn short<C: Course<State = S>>(
        course: &mut C,
        from: &Rc<Sample<S>>,
        to: f64,
    ) -> Result<Vec<Stretch<S>>, String> {
        let (mut out, mut ends, mut from) = (Vec::new(), vec![(to, HALVINGS)], from.clone());
        while let Some((to, left)) = ends.pop() {
            let whole = Stretch::of(course, &from, to)?;
            if whole.is_short() {
                from = whole.to.clone();
                out.push(whole);
            } else if left == 0 {
                return Err(TOO_FAST.into());
            } else {
                ends.extend([(to, left - 1), (whole.mid.time, left - 1)]);
            }
        }
        Ok(out)
    }
}

const TOO_FAST: &str = "the parts turn too fast to follow";

/// How far `b` is turned from `a`, the short way, in radians.
fn turned(a: &Placement, b: &Placement) -> f64 {
    let chord = (a.rotation - b.rotation).length().min((a.rotation + b.rotation).length());
    4.0 * libm::asin((0.5 * chord).min(1.0))
}

/// An affine map: a placement, or a sum of some.
#[derive(Clone, Copy, Debug)]
struct Map {
    turn: DMat3,
    shift: DVec3,
}

impl Map {
    /// `b` as seen from `a`.
    fn seen(a: &Placement, b: &Placement) -> Map {
        let back = a.matrix().transpose();
        Map { turn: back * b.matrix(), shift: back * (b.translation - a.translation) }
    }

    fn sum(terms: &[(f64, Map)]) -> Map {
        let zero = Map { turn: DMat3::ZERO, shift: DVec3::ZERO };
        terms.iter().fold(zero, |s, (k, m)| Map { turn: s.turn + m.turn * *k, shift: s.shift + m.shift * *k })
    }

    fn apply(&self, p: DVec3) -> DVec3 {
        self.turn * p + self.shift
    }

    /// For a placement: the point it takes to `p`.
    fn back(&self, p: DVec3) -> DVec3 {
        self.turn.transpose() * (p - self.shift)
    }

    /// The most it takes any point of the ball about `centre` away from the origin.
    fn reach(&self, centre: DVec3, radius: f64) -> f64 {
        let frobenius = self.turn.to_cols_array().iter().map(|v| v * v).sum::<f64>().sqrt();
        self.apply(centre).length() + frobenius * radius
    }

    fn of_box(&self, b: &Bounds) -> Bounds {
        let (centre, half) = (self.apply((b.min + b.max) * 0.5), (b.max - b.min) * 0.5);
        let spread =
            self.turn.x_axis.abs() * half.x + self.turn.y_axis.abs() * half.y + self.turn.z_axis.abs() * half.z;
        Bounds { min: centre - spread, max: centre + spread }
    }
}

/// How near two parts come before they count as meeting.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Gap {
    /// Nearer than this, in millimetres, as far as their meshes can show.
    Within(f64),
    /// Into each other by more than their meshes leave open.
    Into,
}

/// A pair to watch, by the indices of its parts.
#[derive(Clone, Copy, Debug)]
pub(super) struct Watch {
    pub pair: [usize; 2],
    pub gap: Gap,
}

/// Two triangles that meet, by part.
#[derive(Clone, Copy, Debug)]
pub(super) struct Meeting {
    pub triangles: [u32; 2],
    /// How far they are from as far apart as the gap asks.
    short_by: f64,
}

/// One part's movement as seen from the other, over a stretch.
pub(super) struct Through {
    /// Its places at the start, middle and end.
    at: [Map; 3],
    /// The points whose hull each corner stays in, as maps.
    hull: [Map; 3],
    /// How far the middle is from halfway between the ends.
    bend: Map,
    gone: [Map; 2],
}

impl Through {
    pub fn of<S>([i, j]: [usize; 2], s: &Stretch<S>) -> Through {
        Through::seen([&s.from, &s.mid, &s.to].map(|x| Map::seen(&x.poses[i], &x.poses[j])))
    }

    /// Standing where the parts are at `sample`.
    pub fn standing<S>([i, j]: [usize; 2], sample: &Sample<S>) -> Through {
        Through::seen([Map::seen(&sample.poses[i], &sample.poses[j]); 3])
    }

    fn seen(at: [Map; 3]) -> Through {
        let [a, m, b] = at;
        Through {
            at,
            hull: [a, Map::sum(&[(2.0, m), (-0.5, a), (-0.5, b)]), b],
            bend: Map::sum(&[(1.0, m), (-0.5, a), (-0.5, b)]),
            gone: [Map::sum(&[(1.0, m), (-1.0, a)]), Map::sum(&[(1.0, b), (-1.0, m)])],
        }
    }

    /// How far any point of the ball goes, in millimetres.
    fn path(&self, centre: DVec3, radius: f64) -> f64 {
        self.gone.iter().map(|g| g.reach(centre, radius)).sum()
    }

    /// How far a point of the ball may be from its parabola, in any direction ([`BEND`]).
    fn off(&self, centre: DVec3, radius: f64) -> f64 {
        BEND * self.bend.reach(centre, radius) + GONE * self.path(centre, radius)
    }

    /// Where the corners of a triangle go.
    fn corners(&self, triangle: [DVec3; 3]) -> Corners {
        let moved = |m: &Map| triangle.map(|p| m.apply(p));
        Corners {
            hull: self.hull.each_ref().map(moved),
            middle: moved(&self.at[1]),
            bend: moved(&self.bend),
            gone: self.gone.each_ref().map(moved),
        }
    }

    /// How far any point of `solid` goes.
    pub fn travel(&self, solid: &Solid) -> f64 {
        let (centre, radius) = ball(&solid.bounds);
        self.path(centre, radius)
    }

    /// Whether `solid` does not move at all, but for rounding.
    pub fn is_still(&self, solid: &Solid) -> bool {
        self.travel(solid) <= STILL
    }

    /// Everywhere the box goes.
    fn sweep(&self, b: &Bounds) -> Bounds {
        let (centre, radius) = ball(b);
        let all = self.hull.iter().map(|m| m.of_box(b)).reduce(Bounds::union).expect("three places");
        all.grown(self.off(centre, radius))
    }

    /// Two triangles of `a` and `b`, the one that moves, that no direction shows to stay as far
    /// apart as `gap` asks. The first found, or with `worst` the ones furthest from it.
    pub fn meeting(&self, a: &Part, b: &Part, gap: Gap, worst: bool) -> Option<Meeting> {
        let (fine_a, fine_b) = (&a.mesh.fine, &b.mesh.fine);
        let (a, b) = (a.solid(), b.solid());
        if a.nodes.is_empty() || b.nodes.is_empty() {
            return None;
        }
        let far = |m: &Map| m.shift.abs().max_element();
        let rounding =
            a.rounding + b.rounding + super::geometry::ROUNDING * self.at.iter().map(far).fold(0.0, f64::max);
        let widest = match gap {
            Gap::Within(mm) => mm + a.slack() + b.slack() + rounding,
            Gap::Into => 0.0,
        };
        let mut found: Option<Meeting> = None;
        let mut stack = vec![(0u32, 0u32)];
        while let Some((i, j)) = stack.pop() {
            let (na, nb) = (&a.nodes[i as usize], &b.nodes[j as usize]);
            if na.bounds.distance(&self.sweep(&nb.bounds)) > widest {
                continue;
            }
            match (na.count == 0, nb.count == 0) {
                (true, true) => {
                    stack.extend([(na.left, nb.left), (na.left, nb.right), (na.right, nb.left), (na.right, nb.right)])
                }
                (true, false) => stack.extend([(na.left, j), (na.right, j)]),
                (false, true) => stack.extend([(i, nb.left), (i, nb.right)]),
                (false, false) => {
                    for &tb in b.leaf(nb) {
                        let corners = self.corners(b.triangle(tb));
                        let (centre, radius) = ball(&b.boxes[tb as usize]);
                        let swept = Bounds::of(corners.hull.as_flattened()).grown(self.off(centre, radius));
                        for &ta in a.leaf(na) {
                            let asked = match gap {
                                Gap::Within(_) => widest,
                                Gap::Into => -(fine_a[ta as usize] + fine_b[tb as usize]),
                            };
                            if a.boxes[ta as usize].distance(&swept) > asked.max(0.0) {
                                continue;
                            }
                            let apart = corners.split(&a.triangle(ta), asked);
                            if apart >= asked {
                                continue;
                            }
                            let short_by = asked - apart;
                            if found.is_none_or(|m| short_by > m.short_by) {
                                found = Some(Meeting { triangles: [ta, tb], short_by });
                            }
                            if !worst {
                                return found;
                            }
                        }
                    }
                }
            }
        }
        found
    }
}

fn ball(b: &Bounds) -> (DVec3, f64) {
    ((b.min + b.max) * 0.5, (b.max - b.min).length() * 0.5)
}

/// A parabola through three places of a smooth path is off by its third order. For a turn that
/// is along the way gone, by less than a thousandth of it over a turn of [`TURN`]; these take
/// that and a share of the second order, each in the direction asked about.
const GONE: f64 = 1e-3;
const BEND: f64 = 0.05;

/// Where the corners of a moving triangle go over a stretch.
struct Corners {
    hull: [[DVec3; 3]; 3],
    middle: [DVec3; 3],
    bend: [DVec3; 3],
    gone: [[DVec3; 3]; 2],
}

impl Corners {
    /// How far some direction keeps the triangle `x` from this one all the way; less than zero, by
    /// how much they are into each other. Stops at a direction that gives `enough`. Any direction is
    /// a proof, so which are tried decides only how soon one is found: the normals, the nearest
    /// points and the edges' cross products, which are all a pair of triangles can need, taken from
    /// where this one is halfway.
    fn split(&self, x: &[DVec3; 3], enough: f64) -> f64 {
        let middle = &self.middle;
        let most = |points: &[DVec3; 3], n: DVec3| points.iter().map(|p| n.dot(*p).abs()).fold(0.0, f64::max);
        let mut best = f64::NEG_INFINITY;
        let mut tries = |n: DVec3| {
            let length = n.length();
            if !(length > 0.0 && length.is_finite()) {
                return false;
            }
            let n = n / length;
            let range = |points: &[DVec3]| {
                points
                    .iter()
                    .map(|p| n.dot(*p))
                    .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| (lo.min(v), hi.max(v)))
            };
            let ((xlo, xhi), (ylo, yhi)) = (range(x), range(self.hull.as_flattened()));
            let off = BEND * most(&self.bend, n) + GONE * self.gone.iter().map(|g| most(g, n)).sum::<f64>();
            best = f64::max(best, (ylo - xhi).max(xlo - yhi) - off);
            best >= enough
        };
        let edges = |t: &[DVec3; 3]| [t[1] - t[0], t[2] - t[1], t[0] - t[2]];
        let (ex, ey) = (edges(x), edges(middle));
        let (nx, ny) = (ex[0].cross(ex[1]), ey[0].cross(ey[1]));
        let (p, q) = nearest(x, middle);
        let across = ex.iter().flat_map(|u| ey.iter().map(|v| u.cross(*v)));
        let beside = ex.iter().map(|u| u.cross(nx)).chain(ey.iter().map(|v| v.cross(ny)));
        let _ = [nx, ny, q - p].into_iter().chain(across).chain(beside).any(&mut tries);
        best
    }
}

/// Whether the parts are into each other where they stand at `sample`, and how: as first seen,
/// or with `worst` where they are deepest.
pub(super) fn inside<S>(parts: &[Part], pair: [usize; 2], sample: &Sample<S>, worst: bool) -> Option<How> {
    Through::standing(pair, sample).how(parts, pair, Gap::Into, Side::Start, worst)
}

/// How two parts are seen to meet.
#[derive(Clone, Copy, Debug)]
pub(super) enum How {
    /// These faces' triangles, by part.
    Crossing([u32; 2]),
    /// A point of the material behind triangle `triangle` of the pair's part `of` is in the
    /// other's as well.
    Within { of: usize, triangle: u32 },
}

impl Through {
    /// How the pair meets over the stretch, if it does. `side` is the end the search comes from:
    /// surfaces are followed all the way, and at the other end each part's own material is
    /// looked for in the other. Faces that lie on each other as they go through, as those of two
    /// bars of one section do that meet end to end, cross nowhere: only what is behind them
    /// says that they did.
    fn how(&self, parts: &[Part], pair: [usize; 2], gap: Gap, side: Side, worst: bool) -> Option<How> {
        let [a, b] = pair.map(|i| &parts[i]);
        if let Some(meeting) = self.meeting(a, b, gap, worst) {
            return Some(How::Crossing(meeting.triangles));
        }
        if gap != Gap::Into {
            return None;
        }
        let there = match side {
            Side::Start => self.at[2],
            Side::End => self.at[0],
        };
        if a.solid().bounds.distance(&there.of_box(&b.solid().bounds)) > 0.0 {
            return None;
        }
        let shared = |of: usize, part: &Part, other: &Part, place: &dyn Fn(DVec3) -> DVec3| {
            let (solid, slack) = (other.solid(), other.solid().slack());
            let deep = |p: DVec3| {
                solid.bounds.holds(p)
                    && solid.surface_distance(p, 2.0 * slack) > slack
                    && solid.contains(p) == Some(true)
            };
            let found = part.mesh.cores().iter().find(|core| deep(place(core.point)));
            found.map(|core| How::Within { of, triangle: core.triangle })
        };
        shared(1, b, a, &|p| there.apply(p)).or_else(|| shared(0, a, b, &|p| there.back(p)))
    }
}

/// Where the middle of triangle `triangle` of the pair's part `of` is against the other part.
pub(super) struct Middle<'a> {
    other: &'a Part,
    at: DVec3,
}

impl<'a> Middle<'a> {
    pub fn of<S>(parts: &'a [Part], pair: [usize; 2], (of, triangle): (usize, u32), sample: &Sample<S>) -> Middle<'a> {
        let (part, other) = (&parts[pair[of]], &parts[pair[1 - of]]);
        let seen = Map::seen(&sample.poses[pair[1 - of]], &sample.poses[pair[of]]);
        let middle = part.solid().triangle(triangle).into_iter().sum::<DVec3>() / 3.0;
        Middle { other, at: seen.apply(middle) }
    }

    /// Whether it is outside the other part, at least `by` from it.
    pub fn is_outside(&self, by: f64) -> bool {
        let solid = self.other.solid();
        solid.contains(self.at) == Some(false) && (by == 0.0 || solid.surface_distance(self.at, 2.0 * by) >= by)
    }

    /// The triangle of the other part nearest to it.
    pub fn nearest(&self) -> Option<u32> {
        self.other.solid().closest(self.at)
    }
}

/// How far apart two triangles are where the parts stand at `sample`, at least.
pub(super) fn faces_apart<S>(parts: &[Part], pair: [usize; 2], triangles: [u32; 2], sample: &Sample<S>) -> bool {
    let [a, b] = pair.map(|i| &parts[i]);
    let [ta, tb] = triangles;
    let seen = Map::seen(&sample.poses[pair[0]], &sample.poses[pair[1]]);
    let fine = a.mesh.fine[ta as usize] + b.mesh.fine[tb as usize];
    let (x, y) = (a.solid().triangle(ta), b.solid().triangle(tb).map(|p| seen.apply(p)));
    certified::triangles(&x, &y, 1e-9, 2.0 * fine).lo >= fine
}

/// Which end of a course is looked at first.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Side {
    Start,
    End,
}

/// What a search over a stretch found.
pub(super) enum Found<S> {
    /// None of the pairs meets. Where the stretch ends.
    Clear(Rc<Sample<S>>),
    /// A pair meets in this stretch, too short to halve: up to its start, or from its end on
    /// when the search came from there, none did.
    Met { stretch: Stretch<S>, watch: Watch, how: How },
}

/// The first place on `stretch` where a pair of `watched` meets, or coming from its end the last.
pub(super) fn search<C: Course>(
    course: &mut C,
    parts: &[Part],
    watched: &[Watch],
    stretch: Stretch<C::State>,
    side: Side,
) -> Result<Found<C::State>, String> {
    halved(course, parts, watched, stretch, side, HALVINGS)
}

fn halved<C: Course>(
    course: &mut C,
    parts: &[Part],
    watched: &[Watch],
    stretch: Stretch<C::State>,
    side: Side,
    left: u32,
) -> Result<Found<C::State>, String> {
    if stretch.is_short() {
        let mut clear = true;
        for watch in watched {
            let through = Through::of(watch.pair, &stretch);
            let moving = parts[watch.pair[1]].solid();
            if through.is_still(moving) || through.how(parts, watch.pair, watch.gap, side, false).is_none() {
                continue;
            }
            clear = false;
            let moment = stretch.to.time - stretch.from.time <= C::MOMENT;
            if left == 0 || (moment && through.travel(moving) <= FINE) {
                let how = through.how(parts, watch.pair, watch.gap, side, true).expect("found above");
                return Ok(Found::Met { stretch, watch: *watch, how });
            }
        }
        if clear {
            return Ok(Found::Clear(stretch.to));
        }
    } else if left == 0 {
        return Err(TOO_FAST.into());
    }
    let Stretch { from, mid, to } = stretch;
    match side {
        Side::Start => {
            let first = Stretch::of(course, &from, mid.time)?;
            match halved(course, parts, watched, first, side, left - 1)? {
                Found::Clear(mid) => {
                    let second = Stretch::of(course, &mid, to.time)?;
                    halved(course, parts, watched, second, side, left - 1)
                }
                met => Ok(met),
            }
        }
        Side::End => {
            let second = Stretch::of(course, &mid, to.time)?;
            match halved(course, parts, watched, second, side, left - 1)? {
                Found::Clear(end) => {
                    let first = Stretch::of(course, &from, mid.time)?;
                    match halved(course, parts, watched, first, side, left - 1)? {
                        Found::Clear(_) => Ok(Found::Clear(end)),
                        met => Ok(met),
                    }
                }
                met => Ok(met),
            }
        }
    }
}

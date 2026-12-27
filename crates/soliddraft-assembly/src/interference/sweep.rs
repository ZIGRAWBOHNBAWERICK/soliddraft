//! Where moving parts first and last meet between two solves of their mates.
//!
//! This is the one search behind guarded drags and motions. A drag stops at the first place it
//! finds; a motion plays on and asks when the parts part again.
//!
//! It is conservative advancement (Mirtich, *Impulse-based Dynamic Simulation of Rigid Body
//! Systems*, 1996), with the motion bound taken along a direction as in C2A (Tang, Kim and
//! Manocha, *C2A: Controlled Conservative Advancement for Continuous Collision Detection of
//! Polygonal Models*, 2009). A [`Course`] says where every part is at a time. Over a [`Stretch`] of
//! it one part is looked at from the other, so parts that move together do not move at all, and
//! each point runs inside the hull of three: those of the parabola through its places at the
//! stretch's start, middle and end. A part that slides along another, or turns in its hole, is so
//! followed in steps as long as its path is straight, however close it is. A stretch that is not
//! shown to be clear is halved, until it is too short to matter: there the parts are looked at
//! where they stand.
//!
//! How near is meeting is a [`Gap`]. Parts that were apart meet when their meshes can no
//! longer show them apart. Parts that touch from the start, as mated ones do, may slide and
//! turn on each other; they meet when they are into each other ([`super::depth`]), and what is left
//! open of the space they could share goes from a stretch to its halves. Parts that are into each
//! other from the start may only come out: what they share may not grow, as either of them sees it.

use std::rc::Rc;
use std::sync::Arc;

use glam::{DMat3, DVec3};

use super::depth::{self, Level, Look, Moves, STANDING, Shape};
use super::geometry::{Bounds, Solid, nearest};
use super::{LocalMesh, certified};
use crate::mates::Foot;
use crate::path::OccurrencePath;
use crate::placement::Placement;

/// The most anything turns over a stretch, in radians: 15 degrees, over which a parabola is
/// within a hundredth of a percent of the radius of any turn.
const TURN: f64 = std::f64::consts::PI / 12.0;
/// A stretch over which a pair moves less than this, in millimetres, is not halved for space: a
/// hundredth of the smallest overlap that counts.
const FINE: f64 = 4e-4;
/// The same for parts that were into each other from the start. Where they go in farther is not
/// asked more closely: over a way this short they stop unless it is shown that they do not.
const COARSE: f64 = 5e-3;
/// Relative movement that is only rounding, in millimetres.
const STILL: f64 = 1e-8;
/// How exactly the mates' solver places a part, in millimetres.
const SOLVED: f64 = 1e-6;
/// How often a stretch may be halved.
const HALVINGS: u32 = 48;
/// The boxes looked at over a stretch before it is halved, and over one that is not halved again.
const BOXES: usize = 1_500;
const THOROUGH: usize = 20_000;
/// Two parts may be apart for this long, in seconds, without its being seen.
pub(super) const BLINK: f64 = 1e-3;

/// A body that takes part, with its certified mesh in its part's frame. The search is told of closed
/// solids, a point of which is always behind one of its own faces, and bodies of one part that touch
/// or share space are not one: so a part of several bodies is one of these for each.
pub(super) struct Part {
    pub path: OccurrencePath,
    pub label: String,
    /// The rigid sub-assembly it is in, or itself: parts with one mover never meet.
    pub mover: OccurrencePath,
    pub mesh: Arc<LocalMesh>,
    /// Which of the mesh's bodies it is.
    pub body: usize,
}

impl Part {
    pub fn solid(&self) -> &Solid {
        &self.mesh.solids()[self.body]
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
    /// Where on its outline each Path and Cam mate has its point.
    pub feet: Vec<Foot>,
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

/// A part of a course, by five places on it: three to go by and two to see that the mates went
/// that way.
pub(super) struct Stretch<S> {
    pub from: Rc<Sample<S>>,
    early: Rc<Sample<S>>,
    pub mid: Rc<Sample<S>>,
    late: Rc<Sample<S>>,
    pub to: Rc<Sample<S>>,
}

impl<S> Clone for Stretch<S> {
    fn clone(&self) -> Self {
        let [from, early, mid, late, to] = self.places().map(Rc::clone);
        Stretch { from, early, mid, late, to }
    }
}

impl<S> Stretch<S> {
    pub fn of<C: Course<State = S>>(course: &mut C, from: &Rc<Sample<S>>, to: f64) -> Result<Self, String> {
        let share = |k: f64| from.time + (to - from.time) * k;
        let early = course.at(from, share(0.25))?;
        let mid = course.at(&early, share(0.5))?;
        let late = course.at(&mid, share(0.75))?;
        let to = course.at(&late, to)?;
        Ok(Stretch { from: from.clone(), early, mid, late, to })
    }

    /// From one place straight to another, when only the two matter.
    pub fn between(from: &Rc<Sample<S>>, to: &Rc<Sample<S>>) -> Self {
        let [early, mid, late, end] = [to; 4].map(Rc::clone);
        Stretch { from: from.clone(), early, mid, late, to: end }
    }

    fn places(&self) -> [&Rc<Sample<S>>; 5] {
        [&self.from, &self.early, &self.mid, &self.late, &self.to]
    }

    fn first_half<C: Course<State = S>>(&self, course: &mut C) -> Result<Self, String> {
        let early = course.at(&self.from, 0.5 * (self.from.time + self.early.time))?;
        let late = course.at(&self.early, 0.5 * (self.early.time + self.mid.time))?;
        Ok(Stretch { from: self.from.clone(), early, mid: self.early.clone(), late, to: self.mid.clone() })
    }

    fn second_half<C: Course<State = S>>(&self, course: &mut C) -> Result<Self, String> {
        let early = course.at(&self.mid, 0.5 * (self.mid.time + self.late.time))?;
        let late = course.at(&self.late, 0.5 * (self.late.time + self.to.time))?;
        Ok(Stretch { from: self.mid.clone(), early, mid: self.late.clone(), late, to: self.to.clone() })
    }

    /// Whether nothing turns so far, or goes so far round an outline, that its places do not say
    /// how it went. No piece of an outline is passed unseen: from one place to the next a point is
    /// on the same piece or on the one beside it.
    fn is_short(&self) -> bool {
        let half = 0.5 * TURN;
        self.places().windows(2).all(|w| {
            let (a, b) = (w[0], w[1]);
            a.turns.len() == b.turns.len()
                && a.turns.iter().zip(&b.turns).all(|(a, b)| (a - b).abs() <= half)
                && a.poses.iter().zip(&b.poses).all(|(a, b)| turned(a, b) <= half)
                && a.feet.len() == b.feet.len()
                && a.feet.iter().zip(&b.feet).all(|(a, b)| a.leads_to(b))
        })
    }

    /// The course from `from` to `to` in stretches that are short.
    pub fn short<C: Course<State = S>>(
        course: &mut C,
        from: &Rc<Sample<S>>,
        to: f64,
    ) -> Result<Vec<Stretch<S>>, String> {
        let (mut out, mut left) = (Vec::new(), vec![(Stretch::of(course, from, to)?, HALVINGS)]);
        while let Some((whole, halvings)) = left.pop() {
            if whole.is_short() {
                out.push(whole);
            } else if halvings == 0 {
                return Err(TOO_FAST.into());
            } else {
                left.extend([(whole.second_half(course)?, halvings - 1), (whole.first_half(course)?, halvings - 1)]);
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
pub(super) struct Map {
    turn: DMat3,
    shift: DVec3,
}

impl Map {
    /// Leaves everything where it is.
    pub const STAY: Map = Map { turn: DMat3::IDENTITY, shift: DVec3::ZERO };

    /// `b` as seen from `a`.
    pub fn seen(a: &Placement, b: &Placement) -> Map {
        let back = a.matrix().transpose();
        Map { turn: back * b.matrix(), shift: back * (b.translation - a.translation) }
    }

    pub fn sum(terms: &[(f64, Map)]) -> Map {
        let zero = Map { turn: DMat3::ZERO, shift: DVec3::ZERO };
        terms.iter().fold(zero, |s, (k, m)| Map { turn: s.turn + m.turn * *k, shift: s.shift + m.shift * *k })
    }

    pub fn apply(&self, p: DVec3) -> DVec3 {
        self.turn * p + self.shift
    }

    pub fn rotate(&self, v: DVec3) -> DVec3 {
        self.turn * v
    }

    /// For a placement: the way back.
    pub fn inverse(&self) -> Map {
        let turn = self.turn.transpose();
        Map { turn, shift: -(turn * self.shift) }
    }

    /// First `inner`, then this.
    fn after(&self, inner: &Map) -> Map {
        Map { turn: self.turn * inner.turn, shift: self.turn * inner.shift + self.shift }
    }

    /// The most it takes any point of the box along the unit vector `n`, either way.
    pub fn along(&self, n: DVec3, b: &Bounds) -> f64 {
        let pull = self.turn.transpose() * n;
        let (centre, half) = ((b.min + b.max) * 0.5, (b.max - b.min) * 0.5);
        (n.dot(self.shift) + pull.dot(centre)).abs() + pull.abs().dot(half)
    }

    /// The most it takes any point of the ball about `centre` away from the origin.
    fn reach(&self, centre: DVec3, radius: f64) -> f64 {
        let frobenius = self.turn.to_cols_array().iter().map(|v| v * v).sum::<f64>().sqrt();
        self.apply(centre).length() + frobenius * radius
    }

    pub fn of_box(&self, b: &Bounds) -> Bounds {
        let (centre, half) = (self.apply((b.min + b.max) * 0.5), (b.max - b.min) * 0.5);
        let spread =
            self.turn.x_axis.abs() * half.x + self.turn.y_axis.abs() * half.y + self.turn.z_axis.abs() * half.z;
        Bounds { min: centre - spread, max: centre + spread }
    }
}

/// How near two parts come before they count as meeting.
#[derive(Clone, Copy, Debug)]
pub(super) enum Gap {
    /// Nearer than this, in millimetres, as far as their meshes can show.
    Within(f64),
    /// Into each other.
    Into,
    /// Into each other beyond where they were into each other already: as the pair's part `eye`
    /// sees it, the other shares material with it that it did not when it was at `from`. Two parts
    /// may move as long as either sees nothing new: a block sunk into its bed finds the same layer
    /// of itself in the bed wherever it slides, and a pin that is pulled out of a tight hole
    /// leaves the same wall behind.
    More { eye: usize, from: Map },
}

/// A pair to watch, by the indices of its parts.
#[derive(Clone, Copy, Debug)]
pub(super) struct Watch {
    pub pair: [usize; 2],
    pub gap: Gap,
}

impl Watch {
    /// The pair with the one that looks first.
    fn seen(&self) -> [usize; 2] {
        let [a, b] = self.pair;
        if matches!(self.gap, Gap::More { eye: 1, .. }) { [b, a] } else { [a, b] }
    }

    /// How the pair meets where it stands at `sample`, if it does: by the triangles that do.
    fn standing<S>(&self, parts: &[Part], sample: &Sample<S>) -> Option<[u32; 2]> {
        let [i, j] = self.seen();
        let (a, b) = (parts[i].solid(), parts[j].solid());
        let at = Map::seen(&sample.poses[i], &sample.poses[j]);
        match self.gap {
            Gap::Within(_) => Through::standing([i, j], sample).meeting(a, b, self.gap, true),
            Gap::Into => into(parts, self.pair, sample, Level::Clash),
            Gap::More { eye, from } => {
                let shapes = newly(a, b, at, None, from);
                let Look::At(p, _) = depth::look(&shapes, depth::everywhere(&shapes), Level::Clash, STANDING) else {
                    return None;
                };
                let found = depth::faces_about(a, b, at, p)?;
                Some(if eye == 1 { [found[1], found[0]] } else { found })
            }
        }
    }
}

/// Part `a`, `b` as it moves, and all that `b` left free where it was at `from`. The two throughs are
/// `b` as `a` sees it and `a` as `b` does.
fn newly<'s>(a: &'s Solid, b: &'s Solid, at: Map, moves: Option<[&Through; 2]>, from: Map) -> [Shape<'s>; 3] {
    let seen = moves.map(|[_, back]| back.seen_back());
    [
        Shape { seen, ..Shape::standing(a, Map::STAY) },
        Shape { moves: moves.map(|[on, _]| on.moves()), ..Shape::standing(b, at) },
        Shape { hollow: true, seen, ..Shape::standing(b, from) },
    ]
}

/// Whether two parts are into each other where they stand at `sample`, by as much as `level`
/// says, and the triangles that bound what they share.
pub(super) fn into<S>(parts: &[Part], [i, j]: [usize; 2], sample: &Sample<S>, level: Level) -> Option<[u32; 2]> {
    let (a, b) = (parts[i].solid(), parts[j].solid());
    let at = Map::seen(&sample.poses[i], &sample.poses[j]);
    depth::shared(a, b, at, level).and_then(|p| depth::faces_about(a, b, at, p))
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
    /// How far the places between are from the parabola through the three.
    missed: [Map; 2],
}

impl Through {
    pub fn of<S>([i, j]: [usize; 2], s: &Stretch<S>) -> Through {
        let [from, early, mid, late, to] = s.places().map(|x| Map::seen(&x.poses[i], &x.poses[j]));
        let missed = [
            Map::sum(&[(1.0, early), (-0.375, from), (-0.75, mid), (0.125, to)]),
            Map::sum(&[(1.0, late), (0.125, from), (-0.75, mid), (-0.375, to)]),
        ];
        Through { missed, ..Through::seen([from, mid, to]) }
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
            missed: [Map::sum(&[]); 2],
        }
    }

    /// How far any point of the ball goes, in millimetres.
    fn path(&self, centre: DVec3, radius: f64) -> f64 {
        self.gone.iter().map(|g| g.reach(centre, radius)).sum()
    }

    /// How far a point of the ball may be from its parabola, in any direction ([`BEND`]).
    fn off(&self, centre: DVec3, radius: f64) -> f64 {
        off(self.bend.reach(centre, radius), self.path(centre, radius))
    }

    /// Whether `solid` went the way the three places say, as far as the two between them show.
    /// There is no bound on how the mates take a part from one place to the next, where a drag
    /// comes to a limit or a path turns a corner, so it is asked; a stretch that did not is halved.
    fn is_true(&self, solid: &Solid) -> bool {
        let (centre, radius) = ball(&solid.bounds);
        let off = self.off(centre, radius);
        self.missed.iter().all(|m| m.reach(centre, radius) <= off)
    }

    /// Where the part's points go from where they are halfway, asked by where that is.
    fn moves(&self) -> Moves {
        let back = self.at[1].inverse();
        self.moved(|m| m.after(&back))
    }

    /// How the other part's points go as this one sees them, in the other's frame: this is how the
    /// other moves in this one's.
    fn seen_back(&self) -> Moves {
        let there = Map { shift: DVec3::ZERO, ..self.at[1].inverse() };
        self.moved(|m| there.after(&m))
    }

    fn moved(&self, seen: impl Fn(Map) -> Map) -> Moves {
        let [before, after] = self.gone;
        Moves::new([Map::sum(&[(-1.0, before)]), self.bend, after].map(seen))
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

    /// What is left to look at of the pair over the stretch, the second of `watch` being the one
    /// that moves and `back` how the first moves as that one sees it: nothing when it does not meet.
    fn left(&self, back: &Through, [a, b]: [&Solid; 2], gap: Gap, boxes: Option<Vec<Bounds>>, thorough: bool) -> Look {
        let look = |shapes: &[Shape]| {
            let boxes = boxes.clone().unwrap_or_else(|| depth::everywhere(shapes));
            depth::look(shapes, boxes, Level::Clash, if thorough { THOROUGH } else { BOXES })
        };
        match gap {
            Gap::Within(_) => self.meeting(a, b, gap, false).map_or(Look::Clear, |_| Look::Open(Vec::new())),
            Gap::Into => {
                let [first, second, _] = newly(a, b, self.at[1], Some([self, back]), Map::STAY);
                look(&[first, second])
            }
            Gap::More { from, .. } => look(&newly(a, b, self.at[1], Some([self, back]), from)),
        }
    }

    /// Two triangles of `a` and `b`, the one that moves, that no direction shows to stay as far
    /// apart as `gap` asks. The first found, or with `worst` the ones furthest from it.
    pub fn meeting(&self, a: &Solid, b: &Solid, gap: Gap, worst: bool) -> Option<[u32; 2]> {
        let Gap::Within(mm) = gap else { return None };
        if a.nodes.is_empty() || b.nodes.is_empty() {
            return None;
        }
        let far = |m: &Map| m.shift.abs().max_element();
        let rounding =
            a.rounding + b.rounding + super::geometry::ROUNDING * self.at.iter().map(far).fold(0.0, f64::max);
        let widest = mm + a.slack() + b.slack() + rounding;
        let mut found: Option<([u32; 2], f64)> = None;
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
                            if a.boxes[ta as usize].distance(&swept) > widest {
                                continue;
                            }
                            let apart = corners.split(&a.triangle(ta), widest);
                            if apart >= widest {
                                continue;
                            }
                            if found.is_none_or(|(_, least)| apart < least) {
                                found = Some(([ta, tb], apart));
                            }
                            if !worst {
                                return found.map(|(triangles, _)| triangles);
                            }
                        }
                    }
                }
            }
        }
        found.map(|(triangles, _)| triangles)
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

/// How far a point may be from its parabola along a direction in which that bends so far from
/// straight and goes so far.
pub(super) fn off(bend: f64, gone: f64) -> f64 {
    BEND * bend + GONE * gone + SOLVED
}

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
            let off = BEND * most(&self.bend, n) + GONE * self.gone.iter().map(|g| most(g, n)).sum::<f64>() + SOLVED;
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

/// Whether the faces two triangles are on are proven apart where the parts stand at `sample`, by
/// more than their meshes leave open.
pub(super) fn faces_apart<S>(parts: &[Part], pair: [usize; 2], triangles: [u32; 2], sample: &Sample<S>) -> bool {
    let [a, b] = pair.map(|i| parts[i].solid());
    let [fa, fb] = [a.face(triangles[0]), b.face(triangles[1])];
    let seen = Map::seen(&sample.poses[pair[0]], &sample.poses[pair[1]]);
    let widest = a.coarsest() + b.coarsest();
    let mut stack = vec![(0u32, 0u32)];
    while let Some((i, j)) = stack.pop() {
        let (na, nb) = (&a.nodes[i as usize], &b.nodes[j as usize]);
        if na.bounds.distance(&seen.of_box(&nb.bounds)) > widest {
            continue;
        }
        match (na.count == 0, nb.count == 0) {
            (true, _) => stack.extend([(na.left, j), (na.right, j)]),
            (false, true) => stack.extend([(i, nb.left), (i, nb.right)]),
            (false, false) => {
                for &tb in b.leaf(nb).iter().filter(|t| b.face(**t) == fb) {
                    let y = b.triangle(tb).map(|p| seen.apply(p));
                    for &ta in a.leaf(na).iter().filter(|t| a.face(**t) == fa) {
                        let fine = a.fine(ta) + b.fine(tb);
                        if certified::triangles(&a.triangle(ta), &y, 1e-9, 2.0 * fine).lo < fine {
                            return false;
                        }
                    }
                }
            }
        }
    }
    true
}

/// What a search over a stretch found.
pub(super) enum Found<S> {
    /// None of the pairs meets. Where the stretch ends.
    Clear(Rc<Sample<S>>),
    /// A pair meets in this stretch, too short to halve, by these triangles: none did up to its
    /// start, and at its end it does.
    Met { stretch: Stretch<S>, watch: Watch, triangles: [u32; 2] },
}

/// The first place on `stretch` where a pair of `watched` meets. A pair watched in two ways, as
/// each of its parts sees it, meets where the second of them says so.
pub(super) fn search<C: Course>(
    course: &mut C,
    parts: &[Part],
    watched: &[Watch],
    stretch: Stretch<C::State>,
) -> Result<Found<C::State>, String> {
    let work: Vec<Work> = (0..watched.len()).map(|which| Work { which, boxes: None }).collect();
    halved(course, parts, watched, &work, stretch, HALVINGS, &mut vec![false; watched.len()])
}

/// A pair still to be looked at, by its place among those watched, and where.
struct Work {
    which: usize,
    /// None: everywhere.
    boxes: Option<Vec<Bounds>>,
}

fn halved<C: Course>(
    course: &mut C,
    parts: &[Part],
    watched: &[Watch],
    work: &[Work],
    stretch: Stretch<C::State>,
    left: u32,
    over: &mut [bool],
) -> Result<Found<C::State>, String> {
    let mut open: Vec<Work> = Vec::new();
    if stretch.is_short() {
        let moment = stretch.to.time - stretch.from.time <= C::MOMENT;
        for Work { which, boxes } in work {
            let watch = &watched[*which];
            if over[*which] {
                continue;
            }
            let [i, j] = watch.seen();
            let (still, moving) = (parts[i].solid(), parts[j].solid());
            let through = Through::of([i, j], &stretch);
            if through.is_still(moving) {
                continue;
            }
            let more = matches!(watch.gap, Gap::More { .. });
            let travel = through.travel(moving);
            let last = left == 0 || (moment && travel <= if more { COARSE } else { FINE });
            let boxes = if through.is_true(moving) {
                let back = Through::of([j, i], &stretch);
                match through.left(&back, [still, moving], watch.gap, boxes.clone(), last && more) {
                    Look::Clear => continue,
                    Look::Open(boxes) | Look::At(_, boxes) => Some(boxes),
                }
            } else {
                boxes.clone()
            };
            if !last {
                open.push(Work { which: *which, boxes });
                continue;
            }
            let stands = watch.standing(parts, &stretch.to);
            let near = || {
                let place = boxes.as_ref().filter(|_| more)?.first()?;
                let found = depth::faces_about(still, moving, through.at[1], (place.min + place.max) * 0.5)?;
                Some(if i == watch.pair[0] { found } else { [found[1], found[0]] })
            };
            let Some(triangles) = stands.or_else(near) else { continue };
            over[*which] = true;
            let other = |(k, w): (usize, &Watch)| k != *which && w.pair == watch.pair && !over[k];
            if !watched.iter().enumerate().any(other) {
                return Ok(Found::Met { stretch, watch: *watch, triangles });
            }
        }
        if open.is_empty() {
            return Ok(Found::Clear(stretch.to));
        }
    } else if left == 0 {
        return Err(TOO_FAST.into());
    } else {
        open.extend(work.iter().map(|w| Work { which: w.which, boxes: w.boxes.clone() }));
    }
    let first = stretch.first_half(course)?;
    match halved(course, parts, watched, &open, first, left - 1, over)? {
        Found::Clear(_) => {
            let second = stretch.second_half(course)?;
            halved(course, parts, watched, &open, second, left - 1, over)
        }
        met => Ok(met),
    }
}

/// A place where two parts are into each other and one just after where they are not.
pub(super) type Parting<S> = [Rc<Sample<S>>; 2];

/// The first time on `stretch` that two parts that are into each other are seen not to be any more:
/// a place where they are and one just after where they are not.
///
/// A ball inside both parts halfway is still inside them as long as the part that moves has gone
/// no farther there than the ball has room. Where no ball shows it, the parts are looked at
/// [`BLINK`] apart. `ball` is where one was seen last.
pub(super) fn parting<C: Course>(
    course: &mut C,
    parts: &[Part],
    pair: [usize; 2],
    stretch: &Stretch<C::State>,
    left: u32,
    ball: &mut Option<DVec3>,
) -> Result<Option<Parting<C::State>>, String> {
    let [a, b] = pair.map(|i| parts[i].solid());
    // A ball the parts share at a place: the last one when it still fits.
    let shared = |at: Map, ball: &mut Option<DVec3>| {
        let kept = ball.filter(|p| depth::room(a, b, at, *p, Level::Lasting) > 0.0);
        *ball = kept.or_else(|| depth::shared(a, b, at, Level::Lasting));
        *ball
    };
    if stretch.is_short() {
        let through = Through::of(pair, stretch);
        if through.is_still(b) {
            return Ok(None);
        }
        let at = through.at[1];
        if through.is_true(b)
            && let Some(p) = shared(at, ball)
        {
            let stays = |p: DVec3, room: f64| {
                let there = Bounds { min: p, max: p };
                let gone = [DVec3::X, DVec3::Y, DVec3::Z].map(|n| through.moves().along(n, &there));
                DVec3::from_array(gone).length() <= room
            };
            if stays(p, depth::room(a, b, at, p, Level::Lasting)) {
                return Ok(None);
            }
            // Worth looking for a larger one before the halves are.
            if stretch.to.time - stretch.from.time > 8.0 * BLINK {
                let (p, room) = depth::deepest(a, b, at, p, Level::Lasting);
                *ball = Some(p);
                if stays(p, room) {
                    return Ok(None);
                }
            }
        }
        if left == 0 || stretch.to.time - stretch.from.time <= BLINK || through.travel(b) <= FINE {
            let at = Map::seen(&stretch.to.poses[pair[0]], &stretch.to.poses[pair[1]]);
            return Ok(shared(at, ball).is_none().then(|| [stretch.from.clone(), stretch.to.clone()]));
        }
    } else if left == 0 {
        return Err(TOO_FAST.into());
    }
    let first = stretch.first_half(course)?;
    match parting(course, parts, pair, &first, left - 1, ball)? {
        None => {
            let second = stretch.second_half(course)?;
            parting(course, parts, pair, &second, left - 1, ball)
        }
        found => Ok(found),
    }
}

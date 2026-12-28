//! Lasting numbers for the sides that a body's steps sweep from their profiles, for a body with
//! no document to name them.
//!
//! A profile lists its loops and their segments, and the kernel says which of them made a face by
//! where they are in that list. A place in a list says nothing once the list is edited: with one
//! hole taken out, the next has its place. So each segment gets a number when it is first seen,
//! which goes with it from then on and is never given to another.
//!
//! What goes with what is read from the shapes, not from the list. A hole is the one it was when
//! it is just the same, when it has another size about the same centre or corners, or when it
//! moved with its size and every hole that did keeps its turn in the list and its side of the
//! others. A segment of an outline is the one it was when it is just the same, when it lies
//! along the same line or circle, or when it is the only one between two such that runs the same
//! way. Where that leaves more than one answer there is none, and the segment gets a new number.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{Loop, Plane, Point2, Profile, Segment};

/// How far apart two coordinates in millimetres, or two ratios, can be and mean the same.
const SAME: f64 = 1e-6;
/// The least cosine between two directions that are the same.
const SAME_WAY: f64 = 1.0 - 1e-6;
const HERE: Point2 = Point2::new(0.0, 0.0);

/// The numbers of the sides each step of a body sweeps, with the profiles they were given in.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MadeSides {
    /// The number the next new side gets.
    next: u32,
    /// The profiles, by the step that sweeps each. A step that is gone keeps its own, for when
    /// it comes back.
    swept: BTreeMap<String, SweptProfile>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct SweptProfile {
    plane: Plane,
    /// The outer loop first.
    loops: Vec<NumberedLoop>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct NumberedLoop {
    segments: Loop,
    /// One for each segment.
    numbers: Vec<u32>,
}

impl MadeSides {
    /// Whether no step has been numbered.
    pub fn is_empty(&self) -> bool {
        self.swept.is_empty()
    }

    /// Takes `profile` as what `step` sweeps now. A segment that is one of those it swept
    /// before keeps its number, and every other gets a new one.
    pub fn take(&mut self, step: &str, profile: &Profile) {
        let kept = self.swept.get(step).map(|before| before.numbers_in(profile)).unwrap_or_default();
        let next = &mut self.next;
        let loops = profile.loops().enumerate().map(|(l, segments)| {
            let numbers = (0..segments.0.len()).map(|s| {
                kept.get(l).and_then(|numbers| numbers.get(s).copied().flatten()).unwrap_or_else(|| {
                    *next += 1;
                    *next
                })
            });
            NumberedLoop { numbers: numbers.collect(), segments: segments.clone() }
        });
        let swept = SweptProfile { plane: profile.plane, loops: loops.collect() };
        self.swept.insert(step.to_owned(), swept);
    }

    /// The name of the side that `step` sweeps from segment `segment` of loop `loop_index`, as
    /// they are listed now.
    pub fn name(&self, step: &str, loop_index: usize, segment: usize) -> Option<String> {
        let number = self.swept.get(step)?.loops.get(loop_index)?.numbers.get(segment)?;
        Some(format!("{step}/side {number}"))
    }
}

/// For each loop and segment of a new listing, the loop and segment of the old one it is.
type Matches = Vec<Vec<Option<(usize, usize)>>>;

impl SweptProfile {
    /// The number of each segment of `now` that is one of these.
    fn numbers_in(&self, now: &Profile) -> Vec<Vec<Option<u32>>> {
        let old: Vec<Ring> = self.loops.iter().map(|l| Ring::new(&l.segments, |p| p, false)).collect();
        let new: Vec<Ring> = now.loops().map(|l| Ring::new(l, |p| p, false)).collect();
        let mut found = matches(&old, &new);
        // On another plane the same coordinates are another place. A sketch that is just as it
        // was has moved with its plane, and one whose places are just as they were is drawn from
        // another origin. Otherwise the coordinates and the places must agree.
        if !same_plane(&self.plane, &now.plane) && !same_loops(&old, &new) {
            let (plane, facing) = (&self.plane, self.plane.normal.dot(now.plane.normal));
            let there = |p: Point2| {
                let at = now.plane.to_world(p) - plane.origin;
                Point2::new(at.dot(plane.x_dir), at.dot(plane.y_dir()))
            };
            let placed: Vec<Ring> = now.loops().map(|l| Ring::new(l, there, facing < 0.0)).collect();
            let there = matches(&old, &placed);
            let level = facing.abs() >= SAME_WAY;
            if level && same_loops(&old, &placed) {
                found = there;
            } else {
                for (own, there) in found.iter_mut().flatten().zip(there.into_iter().flatten()) {
                    if !level || *own != there {
                        *own = None;
                    }
                }
            }
        }
        let number = |(l, s): (usize, usize)| self.loops[l].numbers.get(s).copied();
        found.into_iter().map(|one| one.into_iter().map(|at| at.and_then(number)).collect()).collect()
    }
}

fn same_plane(a: &Plane, b: &Plane) -> bool {
    a.origin.distance(b.origin) <= SAME && a.normal.dot(b.normal) >= SAME_WAY && a.x_dir.dot(b.x_dir) >= SAME_WAY
}

/// Whether two profiles are the same shape, however each lists it.
fn same_loops(old: &[Ring], new: &[Ring]) -> bool {
    let (Some((outer, holes)), Some((now, new_holes))) = (old.split_first(), new.split_first()) else { return false };
    holes.len() == new_holes.len()
        && outer.is(now, HERE)
        && new_holes.iter().all(|hole| holes.iter().any(|old| old.is(hole, HERE)))
}

fn matches(old: &[Ring], new: &[Ring]) -> Matches {
    let loops = matching_loops(old, new);
    let pair = |(ring, from): (&Ring, Option<usize>)| {
        let mut out = vec![None; ring.sides.len()];
        if let Some(from) = from {
            for (i, side) in matching_sides(&old[from], ring).into_iter().enumerate() {
                out[ring.listed[i]] = side.map(|k| (from, old[from].listed[k]));
            }
        }
        out
    };
    new.iter().zip(loops).map(pair).collect()
}

/// For each new loop, the old one it is. The outer loop is always the outer loop.
fn matching_loops(old: &[Ring], new: &[Ring]) -> Vec<Option<usize>> {
    let mut found = vec![None; new.len()];
    if old.is_empty() || new.is_empty() {
        return found;
    }
    found[0] = Some(0);
    let mut left: Vec<usize> = (1..old.len()).collect();
    for n in 1..new.len() {
        if let Some(k) = left.iter().position(|&o| old[o].is(&new[n], HERE)) {
            found[n] = Some(left.remove(k));
        }
    }
    let mut open: Vec<usize> = (1..new.len()).filter(|&n| found[n].is_none()).collect();

    // Another size in the same place. Not when the listing has the holes the other way round,
    // or when this one is as another was: then nothing says which of them moved.
    let placed: Vec<(usize, usize)> = open
        .iter()
        .flat_map(|&n| left.iter().map(move |&o| (n, o)))
        .filter(|&(n, o)| old[o].is_about(&new[n]))
        .collect();
    let in_order = placed.windows(2).all(|pair| pair[0].1 < pair[1].1);
    for &(n, o) in placed.iter().filter(|_| in_order) {
        let alone = placed.iter().filter(|p| p.0 == n || p.1 == o).count() == 1;
        let swapped = left.iter().any(|&x| x != o && old[x].is_moved(&new[n]))
            || open.iter().any(|&x| x != n && old[o].is_moved(&new[x]));
        if alone && !swapped {
            found[n] = Some(o);
        }
    }
    open.retain(|&n| found[n].is_none());
    left.retain(|o| !found.contains(&Some(*o)));

    // Moved, each with its size: in the order they are listed, and each on the same side of the
    // others as before.
    let pairs: Vec<(usize, usize)> = open.iter().copied().zip(left.iter().copied()).collect();
    let side = |a: f64, b: f64| if (a - b).abs() <= SAME { 0 } else { (b - a).signum() as i32 };
    let sides = |a: &Ring, b: &Ring| {
        let (a, b) = (a.middle(), b.middle());
        (side(a.u, b.u), side(a.v, b.v))
    };
    let moved = open.len() == left.len()
        && pairs.iter().all(|&(n, o)| old[o].is_moved(&new[n]))
        && pairs
            .iter()
            .enumerate()
            .all(|(i, a)| pairs[i + 1..].iter().all(|b| sides(&old[a.1], &old[b.1]) == sides(&new[a.0], &new[b.0])));
    for (n, o) in pairs.into_iter().filter(|_| moved) {
        found[n] = Some(o);
    }
    found
}

/// For each side of the loop `new`, the side of `old` it is.
fn matching_sides(old: &Ring, new: &Ring) -> Vec<Option<usize>> {
    let (m, n) = (old.sides.len(), new.sides.len());
    let mut found: Vec<Option<usize>> = vec![None; n];
    if old.is_round() || new.is_round() {
        if old.is_round() && new.is_round() && old.sides[0].kind == new.sides[0].kind {
            found[0] = Some(0);
        }
        return found;
    }
    for i in 0..n {
        let same = |k: &usize| old.sides[*k].is(&new.sides[i], HERE) && !found.contains(&Some(*k));
        let same = (0..m).find(same);
        found[i] = same;
    }
    let same = found.clone();
    let open: Vec<usize> = (0..n).filter(|&i| found[i].is_none()).collect();
    let left: Vec<usize> = (0..m).filter(|k| !found.contains(&Some(*k))).collect();
    for (i, k) in only_pairs(&open, &left, |i, k| old.sides[k].is_along(&new.sides[i])) {
        found[i] = Some(k);
    }
    // Round an outline its sides keep their turn.
    let turns: Vec<usize> = found.iter().copied().flatten().collect();
    if (0..turns.len()).filter(|&i| turns[i] > turns[(i + 1) % turns.len()]).count() > 1 {
        return same;
    }
    let known: Vec<(usize, usize)> = found.iter().enumerate().filter_map(|(i, k)| Some((i, (*k)?))).collect();
    let alike = |i: usize, k: usize| old.sides[k].runs_as(&new.sides[i]);
    if known.is_empty() {
        // Every side has moved: only an outline of the same shape says which is which.
        let fits = |by: &usize| (0..n).all(|i| alike(i, (i + by) % m));
        let turns: Vec<usize> = if m == n { (0..m).filter(fits).collect() } else { Vec::new() };
        if let [by] = turns[..] {
            found = (0..n).map(|i| Some((i + by) % m)).collect();
        }
        return found;
    }
    for (at, &(i, k)) in known.iter().enumerate() {
        let (j, l) = known[(at + 1) % known.len()];
        let open: Vec<usize> = (1..=(j + n - i - 1) % n).map(|step| (i + step) % n).collect();
        let left: Vec<usize> = (1..=(l + m - k - 1) % m).map(|step| (k + step) % m).collect();
        if open.len() == left.len() && open.iter().zip(&left).all(|(&i, &k)| alike(i, k)) {
            for (i, k) in open.into_iter().zip(left) {
                found[i] = Some(k);
            }
            continue;
        }
        let pairs = only_pairs(&open, &left, alike);
        let turn = |k: usize| left.iter().position(|x| *x == k);
        if pairs.windows(2).all(|pair| turn(pair[0].1) < turn(pair[1].1)) {
            for (i, k) in pairs {
                found[i] = Some(k);
            }
        }
    }
    found
}

/// The pairs that `fit` where neither fits any other.
fn only_pairs(open: &[usize], left: &[usize], fit: impl Fn(usize, usize) -> bool) -> Vec<(usize, usize)> {
    let pairs: Vec<(usize, usize)> =
        open.iter().flat_map(|&i| left.iter().map(move |&k| (i, k))).filter(|&(i, k)| fit(i, k)).collect();
    let alone = |&(i, k): &(usize, usize)| pairs.iter().filter(|p| p.0 == i || p.1 == k).count() == 1;
    pairs.iter().copied().filter(alone).collect()
}

/// A loop, always taken anticlockwise.
struct Ring {
    sides: Vec<Side>,
    /// Where each side is in the listing.
    listed: Vec<usize>,
}

impl Ring {
    /// The loop with each point moved by `place`, which turns the plane over when `mirrored`.
    fn new(segments: &Loop, place: impl Fn(Point2) -> Point2, mirrored: bool) -> Ring {
        let mut sides: Vec<Side> = segments.0.iter().map(|s| Side::new(s, &place, mirrored)).collect();
        let mut listed: Vec<usize> = (0..sides.len()).collect();
        let round: Vec<Point2> = sides.iter().flat_map(|side| [side.ends[0], side.middle]).collect();
        let area: f64 = (0..round.len()).map(|i| cross(round[i], round[(i + 1) % round.len()])).sum();
        if area < 0.0 {
            sides = sides.into_iter().rev().map(Side::reversed).collect();
            listed.reverse();
        }
        Ring { sides, listed }
    }

    fn is_round(&self) -> bool {
        matches!(self.sides[..], [Side { kind: Kind::Circle | Kind::Ellipse, .. }])
    }

    /// A point that moves with the loop, wherever its listing starts.
    fn middle(&self) -> Point2 {
        let share = 0.5 / self.sides.len() as f64;
        self.sides.iter().fold(HERE, |sum, side| add(sum, scaled(add(side.ends[0], side.middle), share)))
    }

    /// Whether `other` is this loop moved by `by`.
    fn is(&self, other: &Ring, by: Point2) -> bool {
        let n = self.sides.len();
        n == other.sides.len() && (0..n).any(|turn| (0..n).all(|i| self.sides[(i + turn) % n].is(&other.sides[i], by)))
    }

    /// Whether `other` is this loop, here or elsewhere.
    fn is_moved(&self, other: &Ring) -> bool {
        self.is(other, sub(other.middle(), self.middle()))
    }

    /// Whether `other` has the same centre, or one of the same corners.
    fn is_about(&self, other: &Ring) -> bool {
        let corner = |side: &Side| other.sides.iter().any(|to| near(side.ends[0], to.ends[0]));
        self.is_round() == other.is_round() && self.sides.iter().any(corner)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Line,
    Arc,
    EllipticArc,
    Quadratic,
    Cubic,
    Circle,
    Ellipse,
}

/// One segment of a loop.
#[derive(Clone, Copy, Debug)]
struct Side {
    kind: Kind,
    /// Its ends; the centre of a full circle or ellipse.
    ends: [Point2; 2],
    /// The middle of its curve; the centre of a full circle or ellipse.
    middle: Point2,
    /// What else shapes it: a centre and the end of an axis, or the controls.
    shape: [Point2; 2],
    /// A circle's radius, or an ellipse's ratio.
    size: f64,
    /// The ways it leaves its start and reaches its end.
    ways: [Point2; 2],
    /// An arc runs anticlockwise.
    left: bool,
}

impl Side {
    fn new(segment: &Segment, place: impl Fn(Point2) -> Point2, mirrored: bool) -> Side {
        let round = |kind, center: Point2, tip: Point2, size| {
            let center = place(center);
            Side {
                kind,
                ends: [center; 2],
                middle: center,
                shape: [center, place(tip)],
                size,
                ways: [HERE; 2],
                left: false,
            }
        };
        // An arc from `from` to `to` of the ellipse about `c` with the axes `a` and `b`.
        let arc = |kind, c: Point2, a: Point2, ratio: f64, from: Point2, to: Point2, left: bool| {
            let b = scaled(perp(a), ratio);
            let angle = |p: Point2| (dot(sub(p, c), b) / dot(b, b)).atan2(dot(sub(p, c), a) / dot(a, a));
            let (start, turn) = (angle(from), if left { 1.0 } else { -1.0 });
            let sweep = ((angle(to) - start) * turn).rem_euclid(std::f64::consts::TAU);
            let at = |t: f64| add(c, add(scaled(a, t.cos()), scaled(b, t.sin())));
            let way = |t: f64| unit(scaled(sub(scaled(b, t.cos()), scaled(a, t.sin())), turn));
            Side {
                kind,
                ends: [from, to],
                middle: at(start + turn * sweep / 2.0),
                shape: [c, if kind == Kind::Arc { c } else { add(c, a) }],
                size: ratio,
                ways: [way(start), way(start + turn * sweep)],
                left,
            }
        };
        match *segment {
            Segment::Line { from, to } => {
                let (from, to) = (place(from), place(to));
                let (middle, way) = (scaled(add(from, to), 0.5), unit(sub(to, from)));
                let (ends, ways) = ([from, to], [way; 2]);
                Side { kind: Kind::Line, ends, middle, shape: [middle; 2], size: 0.0, ways, left: false }
            }
            Segment::Arc { center, from, to, clockwise } => {
                let (center, from, to) = (place(center), place(from), place(to));
                arc(Kind::Arc, center, sub(from, center), 1.0, from, to, clockwise == mirrored)
            }
            Segment::EllipticArc { center, axis, ratio, from, to, clockwise } => {
                let (tip, center) = (place(add(center, axis)), place(center));
                let axis = sub(tip, center);
                arc(Kind::EllipticArc, center, axis, ratio, place(from), place(to), clockwise == mirrored)
            }
            Segment::Bezier { from, controls, to } => {
                let (from, to) = (place(from), place(to));
                let (first, last) = match controls.as_slice() {
                    [one] => (place(*one), place(*one)),
                    [first, .., last] => (place(*first), place(*last)),
                    [] => (from, to),
                };
                let (kind, middle) = if controls.as_slice().len() == 1 {
                    (Kind::Quadratic, scaled(add(add(from, to), scaled(first, 2.0)), 0.25))
                } else {
                    (Kind::Cubic, scaled(add(add(from, to), scaled(add(first, last), 3.0)), 0.125))
                };
                let ways = [unit(sub(first, from)), unit(sub(to, last))];
                Side { kind, ends: [from, to], middle, shape: [first, last], size: 0.0, ways, left: false }
            }
            Segment::Circle { center, radius } => round(Kind::Circle, center, center, radius),
            Segment::Ellipse { center, axis, ratio } => round(Kind::Ellipse, center, add(center, axis), ratio),
        }
    }

    fn reversed(self) -> Side {
        let ([start, end], [leaving, reaching], [first, last]) = (self.ends, self.ways, self.shape);
        let curved = matches!(self.kind, Kind::Arc | Kind::EllipticArc);
        Side {
            ends: [end, start],
            ways: [scaled(reaching, -1.0), scaled(leaving, -1.0)],
            shape: if curved { self.shape } else { [last, first] },
            left: self.left != curved,
            ..self
        }
    }

    /// Whether `other` is this side moved by `by`.
    fn is(&self, other: &Side, by: Point2) -> bool {
        let at = |p: Point2, q: Point2| near(add(p, by), q);
        self.kind == other.kind
            && self.left == other.left
            && (self.size - other.size).abs() <= SAME
            && at(self.middle, other.middle)
            && (0..2).all(|i| at(self.ends[i], other.ends[i]) && at(self.shape[i], other.shape[i]))
    }

    /// Whether `other` is on the same line and faces the same way, or on the same circle.
    fn is_along(&self, other: &Side) -> bool {
        match (self.kind, other.kind) {
            (Kind::Line, Kind::Line) => {
                self.runs_as(other) && cross(self.ways[0], sub(other.middle, self.middle)).abs() <= SAME
            }
            (Kind::Arc, Kind::Arc) => {
                let radius = |side: &Side| length(sub(side.ends[0], side.shape[0]));
                self.left == other.left
                    && near(self.shape[0], other.shape[0])
                    && (radius(self) - radius(other)).abs() <= SAME
            }
            _ => false,
        }
    }

    /// Whether `other` is as this one where only sizes and places have changed: of the same kind,
    /// leaving and arriving the same ways.
    fn runs_as(&self, other: &Side) -> bool {
        self.kind == other.kind
            && self.left == other.left
            && (0..2).all(|i| dot(self.ways[i], other.ways[i]) >= SAME_WAY)
    }
}

fn add(a: Point2, b: Point2) -> Point2 {
    Point2::new(a.u + b.u, a.v + b.v)
}

fn sub(a: Point2, b: Point2) -> Point2 {
    Point2::new(a.u - b.u, a.v - b.v)
}

fn scaled(a: Point2, by: f64) -> Point2 {
    Point2::new(a.u * by, a.v * by)
}

fn dot(a: Point2, b: Point2) -> f64 {
    a.u * b.u + a.v * b.v
}

fn cross(a: Point2, b: Point2) -> f64 {
    a.u * b.v - a.v * b.u
}

fn perp(a: Point2) -> Point2 {
    Point2::new(-a.v, a.u)
}

fn length(a: Point2) -> f64 {
    a.u.hypot(a.v)
}

fn unit(a: Point2) -> Point2 {
    let length = length(a);
    if length > 0.0 { scaled(a, 1.0 / length) } else { HERE }
}

fn near(a: Point2, b: Point2) -> bool {
    length(sub(a, b)) <= SAME
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Vec3;

    fn outline(points: &[[f64; 2]]) -> Loop {
        let at = |i: usize| Point2::from(points[i % points.len()]);
        Loop((0..points.len()).map(|i| Segment::Line { from: at(i), to: at(i + 1) }).collect())
    }

    fn hole(u: f64, radius: f64) -> Loop {
        Loop(vec![Segment::Circle { center: Point2::new(u, 20.0), radius }])
    }

    const PLATE: [[f64; 2]; 4] = [[0.0, 0.0], [100.0, 0.0], [100.0, 40.0], [0.0, 40.0]];

    fn plate(outer: &[[f64; 2]], holes: &[(f64, f64)]) -> Profile {
        let holes = holes.iter().map(|(u, radius)| hole(*u, *radius)).collect();
        Profile { plane: Plane::XY, outer: outline(outer), holes }
    }

    /// Where each segment of `after` was listed in `before`: a loop and a segment, or nothing for
    /// a new one.
    fn kept(before: &Profile, after: &Profile) -> Vec<Vec<Option<(usize, usize)>>> {
        let mut sides = MadeSides::default();
        sides.take("plate", before);
        let old = sides.clone();
        sides.take("plate", after);
        let listed = |p: &Profile| -> Vec<(usize, usize)> {
            p.loops().enumerate().flat_map(|(l, one)| (0..one.0.len()).map(move |s| (l, s))).collect()
        };
        let was = |(l, s): (usize, usize)| {
            let name = sides.name("plate", l, s);
            listed(before).into_iter().find(|(l, s)| old.name("plate", *l, *s) == name)
        };
        after.loops().enumerate().map(|(l, one)| (0..one.0.len()).map(|s| was((l, s))).collect()).collect()
    }

    /// The old place of each hole, in the order they are listed now.
    fn holes(before: &[(f64, f64)], after: &[(f64, f64)]) -> Vec<Option<usize>> {
        let found = kept(&plate(&PLATE, before), &plate(&PLATE, after));
        found[1..].iter().map(|one| one[0].map(|(l, _)| l - 1)).collect()
    }

    /// The old place of each side of the outline, in the order they are listed now.
    fn sides(before: &[[f64; 2]], after: &[[f64; 2]]) -> Vec<Option<usize>> {
        kept(&plate(before, &[]), &plate(after, &[]))[0].iter().map(|at| at.map(|(_, s)| s)).collect()
    }

    #[test]
    fn a_hole_is_known_by_what_it_is_and_not_by_where_it_is_listed() {
        let (a, b, c) = ((20.0, 4.0), (70.0, 6.0), (45.0, 4.0));
        assert_eq!(holes(&[a, b], &[b, a]), [Some(1), Some(0)]);
        assert_eq!(holes(&[a, b], &[b]), [Some(1)]);
        assert_eq!(holes(&[a, b], &[c, a, b]), [None, Some(0), Some(1)]);
        // One moves, all get another size, or all move the same way.
        assert_eq!(holes(&[a, b], &[(30.0, 4.0), b]), [Some(0), Some(1)]);
        assert_eq!(holes(&[a, b], &[(20.0, 5.0), (70.0, 8.0)]), [Some(0), Some(1)]);
        assert_eq!(holes(&[a, c], &[(25.0, 4.0), (60.0, 4.0)]), [Some(0), Some(1)]);
    }

    #[test]
    fn a_hole_that_could_be_either_is_neither() {
        // They passed each other, or were listed the other way round and moved.
        assert_eq!(holes(&[(20.0, 4.0), (70.0, 4.0)], &[(80.0, 4.0), (30.0, 4.0)]), [None, None]);
        // They changed places, or sizes and the order they are listed in.
        assert_eq!(holes(&[(20.0, 4.0), (70.0, 6.0)], &[(70.0, 4.0), (20.0, 6.0)]), [None, None]);
        assert_eq!(holes(&[(20.0, 4.0), (70.0, 6.0)], &[(20.0, 6.0), (70.0, 4.0)]), [None, None]);
        // One of two like holes went and the other moved.
        assert_eq!(holes(&[(20.0, 4.0), (70.0, 4.0)], &[(60.0, 4.0)]), [None]);
    }

    #[test]
    fn a_side_is_known_by_its_line_and_its_neighbours() {
        let chamfered = [[0.0, 0.0], [90.0, 0.0], [100.0, 10.0], [100.0, 40.0], [0.0, 40.0]];
        assert_eq!(sides(&PLATE, &chamfered), [Some(0), None, Some(1), Some(2), Some(3)]);
        assert_eq!(sides(&chamfered, &PLATE), [Some(0), Some(2), Some(3), Some(4)]);
        // Longer, listed clockwise from another corner.
        let longer = [[160.0, 40.0], [160.0, 0.0], [0.0, 0.0], [0.0, 40.0]];
        assert_eq!(sides(&PLATE, &longer), [Some(1), Some(0), Some(3), Some(2)]);
        // Every side moves.
        let centred = [[-9.0, -9.0], [109.0, -9.0], [109.0, 49.0], [-9.0, 49.0]];
        assert_eq!(sides(&PLATE, &centred), [Some(0), Some(1), Some(2), Some(3)]);
        // A notch puts the side after it at the place of one that is parallel to it.
        let notched = [[0.0, 0.0], [60.0, 0.0], [60.0, 10.0], [100.0, 10.0], [100.0, 40.0], [0.0, 40.0]];
        assert_eq!(sides(&PLATE, &notched), [Some(0), None, None, Some(1), Some(2), Some(3)]);
        // The end becomes a step with neither half where it was: which is it?
        let stepped = [[0.0, 0.0], [90.0, 0.0], [90.0, 20.0], [80.0, 20.0], [80.0, 40.0], [0.0, 40.0]];
        assert_eq!(sides(&PLATE, &stepped), [Some(0), None, None, None, Some(2), Some(3)]);
    }

    #[test]
    fn arcs_keep_their_place_round_an_outline() {
        // A plate with two corners rounded.
        let rounded = |width: f64, r: f64| {
            let p = Point2::new;
            let arc = |center, from, to| Segment::Arc { center, from, to, clockwise: false };
            let outer = Loop(vec![
                Segment::Line { from: p(0.0, 0.0), to: p(width - r, 0.0) },
                arc(p(width - r, r), p(width - r, 0.0), p(width, r)),
                Segment::Line { from: p(width, r), to: p(width, 40.0 - r) },
                arc(p(width - r, 40.0 - r), p(width, 40.0 - r), p(width - r, 40.0)),
                Segment::Line { from: p(width - r, 40.0), to: p(0.0, 40.0) },
                Segment::Line { from: p(0.0, 40.0), to: p(0.0, 0.0) },
            ]);
            Profile { plane: Plane::XY, outer, holes: Vec::new() }
        };
        let all: Vec<_> = (0..6).map(|s| Some((0, s))).collect();
        assert_eq!(kept(&rounded(100.0, 5.0), &rounded(160.0, 8.0)), std::slice::from_ref(&all));
        let square = [Some((0, 0)), Some((0, 2)), Some((0, 4)), Some((0, 5))];
        assert_eq!(kept(&rounded(100.0, 5.0), &plate(&PLATE, &[])), [square]);
    }

    #[test]
    fn a_sketch_on_another_plane_is_read_by_its_places_too() {
        let before = plate(&PLATE, &[(20.0, 4.0), (70.0, 4.0)]);
        let moved =
            |profile: Profile, u: f64| Profile { plane: Plane::XY.with_origin(Vec3::new(u, 0.0, 0.0)), ..profile };
        // The plane alone moves by what lies between the holes.
        let along = kept(&before, &moved(before.clone(), 50.0));
        assert_eq!([along[1][0], along[2][0]], [Some((1, 0)), Some((2, 0))]);
        // The same plate drawn from another origin: a hole now has the other's coordinates.
        let drawn = |left: f64| {
            let outer = [[left, 0.0], [50.0, 0.0], [50.0, 40.0], [left, 40.0]];
            kept(&before, &moved(plate(&outer, &[(-30.0, 4.0), (20.0, 4.0)]), 50.0))
        };
        assert_eq!([drawn(-50.0)[1][0], drawn(-50.0)[2][0]], [Some((1, 0)), Some((2, 0))]);
        // Longer too, it could as well have moved with its holes.
        assert_eq!([drawn(-60.0)[1][0], drawn(-60.0)[2][0]], [None, None]);
    }

    #[test]
    fn a_number_is_never_given_again() {
        let mut sides = MadeSides::default();
        let with = |holes: &[(f64, f64)]| plate(&PLATE, holes);
        sides.take("plate", &with(&[(20.0, 4.0), (70.0, 6.0)]));
        let first = sides.name("plate", 1, 0);
        sides.take("plate", &with(&[(70.0, 6.0)]));
        sides.take("plate", &with(&[(70.0, 6.0), (30.0, 5.0)]));
        let text = serde_json::to_string(&sides).unwrap();
        assert_eq!(serde_json::from_str::<MadeSides>(&text).unwrap(), sides);
        let now: Vec<_> = (1..3).map(|l| sides.name("plate", l, 0)).collect();
        assert!(first.is_some() && !now.contains(&first), "{first:?} in {now:?}");
    }
}

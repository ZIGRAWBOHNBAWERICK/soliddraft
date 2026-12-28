//! Bounded rigid motions. Exact groups keep the original solver and serialization.

mod heading;
mod interval;
mod native;
mod outline;
mod pull;
mod rate;
mod track;
use super::bodies::Ties;
use super::given::Fraction;
use super::solver::{
    self, Along, Body, Constraint, FreeMotion, LocalAxis, LocalPlane, LocalPoint, Mirrored, Slide, SlotMode, WidthMode,
};
use super::{MateRefusal, RefusalCode, sparse};
use crate::placement::Placement;
use glam::{DQuat, DVec3};
pub(crate) use heading::{Heading, Went};
pub(crate) use interval::Interval;
use interval::{Number, radians};
pub(super) use native::{mechanical_value, native_constraint, projection, square_shafts, turns_at};
use num_traits::Zero;
pub(crate) use outline::Foot;
pub(super) use outline::outline_side;
pub(super) use pull::pulled;
use rate::Rate;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
pub(super) use track::{dragged, followed, taken_along};

pub(super) fn hinge_angle(reads: &[super::command::Read; 2], poses: &BTreeMap<Body, Placement>, near: f64) -> f64 {
    native::joint_angle(reads, poses, near)
}

const MM: f64 = 1e-9;
const RAD: f64 = 1e-9;
const ITERATIONS: usize = 120;
/// The same for a pose that is only passed. A step that takes longer to put back is tried shorter.
const PASSING_ITERATIONS: usize = 40;

/// What a solve holds: the mates between movers, or between parts tied to them.
#[derive(Clone, Copy)]
pub(crate) struct Mated<'a> {
    pub constraints: &'a [Constraint],
    /// The parts of rigid sub-assemblies that `constraints` still name: those whose
    /// geometry has no exact place in their mover's frame.
    pub ties: &'a Ties,
    /// The movers that are flexible sub-assemblies' frames.
    pub frames: &'a BTreeSet<Body>,
    /// The mates read without where their planes lie, by name: whether they hold cannot be told.
    pub untold: &'a BTreeSet<String>,
    /// Whether a refusal is worth a search for the mates that cannot hold together.
    pub explain: bool,
}

/// No mate, for those that are all read whole.
pub(super) static NONE_UNTOLD: BTreeSet<String> = BTreeSet::new();

impl<'a> Mated<'a> {
    #[cfg(test)]
    pub fn free(constraints: &'a [Constraint]) -> Mated<'a> {
        static NONE: (Ties, BTreeSet<Body>) = (Ties(BTreeMap::new()), BTreeSet::new());
        Mated { constraints, ties: &NONE.0, frames: &NONE.1, untold: &NONE_UNTOLD, explain: true }
    }

    /// The same with other constraints.
    fn with<'b>(&self, constraints: &'b [Constraint]) -> Mated<'b>
    where
        'a: 'b,
    {
        Mated { constraints, ..*self }
    }

    /// The movers a constraint reads.
    fn moves(&self, c: &'a Constraint) -> BTreeSet<&'a Body> {
        reads(c).into_iter().map(|b| self.ties.mover(b)).collect()
    }
}

/// The bodies a constraint reads.
pub(super) fn reads(c: &Constraint) -> Vec<&Body> {
    match c {
        Constraint::Origin { body, .. } => vec![body],
        _ => c.tied(),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum DistanceEntity {
    Point(LocalPoint),
    Axis(LocalAxis),
}
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Relation {
    Rotation {
        body: Body,
        rotation: DQuat,
    },
    /// `b` stays where it is in `a`'s frame. Unlike a lock it is a pose read back from two
    /// placements, so it holds within the bound here and not as fractions.
    Together {
        a: Body,
        b: Body,
        relative: Placement,
    },
    Native {
        reads: Arc<[super::command::Read]>,
        rule: Box<super::bodies::Rule>,
    },
    Angle {
        a: Body,
        b: Body,
        reference: Body,
        directions: [[i8; 3]; 3],
        min: f64,
        max: f64,
        limit: bool,
    },
    Separation {
        a: Body,
        b: Body,
        ends: Box<[DistanceEntity; 2]>,
        distance: Fraction,
        parallel: Option<i8>,
    },
}
impl Relation {
    pub fn bodies(&self) -> Vec<&Body> {
        match self {
            Self::Rotation { body, .. } => vec![body],
            Self::Together { a, b, .. } => vec![a, b],
            Self::Native { reads, rule } => {
                let mut bodies: Vec<_> = reads.iter().map(|r| &r.body).collect();
                if let super::bodies::Rule::Mechanical { reference: Some(body), .. } = rule.as_ref() {
                    bodies.push(body);
                }
                if let super::bodies::Rule::Coupler { references, .. } = rule.as_ref() {
                    bodies.extend(references.iter().flatten());
                }
                bodies
            }
            Self::Angle { a, b, reference, .. } => vec![a, b, reference],
            Self::Separation { a, b, .. } => vec![a, b],
        }
    }
}

/// Counts the turns of every coupled joint among `cs` at `poses`, which hold the tied parts
/// too: poses the mates were found to hold at, never a wish ([`turns_at`]).
pub(super) fn count_turns(cs: &mut [Constraint], poses: &BTreeMap<Body, Placement>) {
    for c in cs {
        if let Constraint::Motion { relation, .. } = c
            && let Relation::Native { reads, rule } = relation.as_mut()
            && matches!(rule.as_ref(), super::bodies::Rule::Mechanical { .. })
        {
            let turns = turns_at(reads, rule, poses);
            if let super::bodies::Rule::Mechanical { angles, .. } = rule.as_mut() {
                *angles = turns;
            }
        }
    }
}

/// A residual enclosure at the stored binary64 pose. Bounds are absolute, per scalar row.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BoundedProof {
    /// Mate whose equations were checked.
    pub mate: String,
    /// Always `bounded`; never an exact claim.
    pub certainty: &'static str,
    /// Maximum certified positional residual, in millimetres.
    pub residual_mm: f64,
    /// Conservative angular error bound, in radians.
    pub residual_angle: f64,
    /// Allowed positional residual, in millimetres.
    pub bound_mm: f64,
    /// Allowed angular error, in radians.
    pub bound_angle: f64,
}

type V<N> = [N; 3];
fn add<N: Number>(a: V<N>, b: V<N>) -> V<N> {
    std::array::from_fn(|k| a[k] + b[k])
}
fn neg<N: Number>(a: V<N>) -> V<N> {
    a.map(|x| -x)
}
fn sub<N: Number>(a: V<N>, b: V<N>) -> V<N> {
    add(a, neg(b))
}
fn mul<N: Number>(a: V<N>, b: N) -> V<N> {
    a.map(|x| x * b)
}
fn dot<N: Number>(a: V<N>, b: V<N>) -> N {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross<N: Number>(a: V<N>, b: V<N>) -> V<N> {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn norm<N: Number>(a: V<N>) -> N {
    dot(a, a).sqrt()
}
fn unit<N: Number>(a: V<N>) -> V<N> {
    mul(a, N::f(1.0) / norm(a))
}
fn direction<N: Number>(a: [i8; 3]) -> V<N> {
    a.map(|x| N::f(x as f64))
}
fn local<N: Number>(a: &LocalPoint) -> V<N> {
    a.each_ref().map(N::q)
}
/// A placement in the arithmetic a residual is evaluated in.
#[derive(Clone, Copy)]
struct Pose<N> {
    turn: DQuat,
    /// Two over the square of the turn's length.
    scale: N,
    /// Whether the turns of the motions a rate is by are its own.
    turns: bool,
    at: V<N>,
}
impl<N: Number> Pose<N> {
    fn of(p: &Placement) -> Pose<N> {
        let [x, y, z, w] = p.rotation.to_array().map(N::f);
        let scale = N::f(2.0) / (x * x + y * y + z * z + w * w);
        Pose { turn: p.rotation, scale, turns: false, at: p.translation.to_array().map(N::f) }
    }
}
/// Where the bodies a residual reads are.
trait Places<N: Number> {
    fn pose(&self, body: &Body) -> Pose<N>;
}
impl<N: Number> Places<N> for BTreeMap<Body, Placement> {
    fn pose(&self, body: &Body) -> Pose<N> {
        Pose::of(&self[body])
    }
}
/// Every body in its own frame.
struct Own;
impl<N: Number> Places<N> for Own {
    fn pose(&self, _: &Body) -> Pose<N> {
        Pose::of(&Placement::IDENTITY)
    }
}
/// Some constraints with the bodies they read numbered: the movers in their order, then the parts
/// tied to them. A solve evaluates the same constraints at many poses, which then are plain lists.
struct Laid<'a> {
    constraints: &'a [Constraint],
    movers: Vec<&'a Body>,
    /// The tied parts, each with its mover and where it sits in that.
    ties: Vec<(&'a Body, usize, Placement)>,
    /// What each constraint reads.
    reads: Vec<Vec<(&'a Body, usize)>>,
}
impl<'a> Laid<'a> {
    fn new(movers: impl IntoIterator<Item = &'a Body>, mated: &Mated<'a>) -> Laid<'a> {
        let movers: Vec<&Body> = movers.into_iter().collect();
        let mut number: BTreeMap<&Body, usize> = movers.iter().copied().zip(0..).collect();
        let tied = mated.ties.0.iter().filter_map(|(part, (mover, at))| Some((part, *number.get(mover)?, *at)));
        let ties: Vec<_> = tied.collect();
        number.extend(ties.iter().map(|(part, ..)| *part).zip(movers.len()..));
        let reads = mated.constraints.iter().map(|c| reads(c).into_iter().map(|b| (b, number[b])).collect());
        Laid { constraints: mated.constraints, movers, ties, reads: reads.collect() }
    }

    /// The poses of all of them where `poses` has the movers.
    fn placed(&self, poses: &BTreeMap<Body, Placement>) -> Vec<Placement> {
        self.with_ties(self.movers.iter().map(|b| poses[*b]).collect())
    }

    fn with_ties(&self, mut at: Vec<Placement>) -> Vec<Placement> {
        for (_, mover, relative) in &self.ties {
            at.push(at[*mover].compose(relative));
        }
        at
    }

    /// `at` by name.
    fn named(&self, at: &[Placement]) -> BTreeMap<Body, Placement> {
        let names = self.movers.iter().copied().chain(self.ties.iter().map(|(part, ..)| *part));
        names.cloned().zip(at.iter().copied()).collect()
    }

    fn mover(&self, number: usize) -> usize {
        number.checked_sub(self.movers.len()).map_or(number, |tied| self.ties[tied].1)
    }

    fn values(&self, at: &[Placement]) -> Vec<f64> {
        let each = self.constraints.iter().zip(&self.reads);
        each.flat_map(|(c, reads)| residual::<f64>(c, &Here { reads, at }, false)).map(|r| r.value).collect()
    }

    /// The rates of every residual row, by the motions of the movers.
    fn rates(&self, at: &[Placement], rank: bool) -> Vec<sparse::Row> {
        let mut rows: Vec<sparse::Row> = Vec::new();
        for (c, reads) in self.constraints.iter().zip(&self.reads) {
            let first = rows.len();
            let mut moves: Vec<usize> = reads.iter().map(|(_, number)| self.mover(*number)).collect();
            moves.sort_unstable();
            moves.dedup();
            for mover in moves {
                let moving = Moving { laid: self, reads, at, mover };
                let rates = if searched(c) { moving.stepped(c, rank) } else { moving.carried(c, rank) };
                rows.resize(first + rates.len(), sparse::Row::new());
                for (row, by) in rows[first..].iter_mut().zip(rates) {
                    let by = by.into_iter().zip(mover * sparse::MOTIONS..).filter(|(rate, _)| *rate != 0.0);
                    row.extend(by.map(|(rate, column)| (column, rate)));
                }
            }
        }
        rows
    }

    /// `at` with every mover gone on by its part of `step`.
    fn advanced(&self, at: &[Placement], step: &[f64]) -> Vec<Placement> {
        let moved = at.iter().zip(step.as_chunks::<{ sparse::MOTIONS }>().0).map(|(p, s)| {
            let turn = DQuat::from_xyzw(s[3] * 0.5, s[4] * 0.5, s[5] * 0.5, 1.0).normalize();
            Placement::new((turn * p.rotation).normalize(), p.translation + DVec3::new(s[0], s[1], s[2]))
        });
        self.with_ties(moved.collect())
    }
}
/// Where the bodies one constraint reads are, by number.
struct Here<'a> {
    reads: &'a [(&'a Body, usize)],
    at: &'a [Placement],
}
fn number_of(reads: &[(&Body, usize)], body: &Body) -> usize {
    // The very names the constraint holds, as a rule.
    let found = reads.iter().find(|(b, _)| std::ptr::eq(*b, body)).or_else(|| reads.iter().find(|(b, _)| *b == body));
    found.expect("a body the constraint reads").1
}
impl<N: Number> Places<N> for Here<'_> {
    fn pose(&self, body: &Body) -> Pose<N> {
        Pose::of(&self.at[number_of(self.reads, body)])
    }
}
/// The same with the rates at which one mover's motions carry it and the parts tied to it. It turns
/// about its own origin.
struct Moving<'a> {
    laid: &'a Laid<'a>,
    reads: &'a [(&'a Body, usize)],
    at: &'a [Placement],
    mover: usize,
}
impl Places<Rate> for Moving<'_> {
    fn pose(&self, body: &Body) -> Pose<Rate> {
        let number = number_of(self.reads, body);
        let p = &self.at[number];
        let mut pose = Pose::<Rate>::of(p);
        if self.laid.mover(number) != self.mover {
            return pose;
        }
        pose.turns = true;
        let arm = p.translation - self.at[self.mover].translation;
        for (i, (at, swung)) in pose.at.iter_mut().zip(rate::swung(arm.to_array())).enumerate() {
            at.by = swung;
            at.by[i] = 1.0;
        }
        pose
    }
}
impl Moving<'_> {
    /// The rates of `c`, as its residual carries them.
    fn carried(&self, c: &Constraint, rank: bool) -> Vec<[f64; sparse::MOTIONS]> {
        residual::<Rate>(c, self, rank).into_iter().map(|row| row.value.by).collect()
    }

    /// The rates of `c`, from its values a little to either side.
    fn stepped(&self, c: &Constraint, rank: bool) -> Vec<[f64; sparse::MOTIONS]> {
        let here: Vec<(&Body, usize)> = self.reads.iter().map(|(body, _)| *body).zip(0..).collect();
        let mut near: Vec<Placement> = self.reads.iter().map(|(_, number)| self.at[*number]).collect();
        let mut out: Vec<[f64; sparse::MOTIONS]> = Vec::new();
        for k in 0..sparse::MOTIONS {
            let h = match rank {
                true => 1e-3,
                false if k < 3 => 1e-4,
                false => 1e-5,
            };
            let mut side = |h: f64| -> Vec<Row<f64>> {
                let moved = perturbed(&self.at[self.mover], k, h);
                for (p, (_, number)) in near.iter_mut().zip(self.reads) {
                    if *number == self.mover {
                        *p = moved;
                    } else if self.laid.mover(*number) == self.mover {
                        *p = moved.compose(&self.laid.ties[number - self.laid.movers.len()].2);
                    }
                }
                residual::<f64>(c, &Here { reads: &here, at: &near }, rank)
            };
            let mut slope = |h: f64| -> Vec<f64> {
                side(h).into_iter().zip(side(-h)).map(|(p, m)| (p.value - m.value) / (2.0 * h)).collect()
            };
            let mut rates = slope(h);
            if rank {
                // Counting freedoms tells a rate from rounding, which short steps enlarge
                // hundreds of millimetres from the origin. Longer ones need the next order.
                rates.iter_mut().zip(slope(2.0 * h)).for_each(|(near, far)| *near = (4.0 * *near - far) / 3.0);
            }
            out.resize(rates.len(), [0.0; sparse::MOTIONS]);
            out.iter_mut().zip(rates).for_each(|(row, rate)| row[k] = rate);
        }
        out
    }
}
fn rotate<N: Number>(p: &Pose<N>, v: V<N>) -> V<N> {
    N::rotate(p, v)
}
fn point<N: Number>(p: &Pose<N>, v: &LocalPoint) -> V<N> {
    add(rotate(p, local(v)), p.at)
}
fn plane<N: Number>(p: &Pose<N>, v: &LocalPlane) -> (V<N>, N) {
    let n = rotate(p, direction(v.normal));
    (n, N::q(&v.offset) + dot(n, p.at))
}
fn axis<N: Number>(p: &Pose<N>, v: &LocalAxis) -> (V<N>, V<N>) {
    (rotate(p, direction(v.direction)), point(p, &v.through))
}
fn mirror<N: Number>(v: V<N>, n: V<N>) -> V<N> {
    sub(v, mul(n, N::f(2.0) * dot(v, n)))
}
fn reflected<N: Number>(v: V<N>, n: V<N>, offset: N) -> V<N> {
    sub(v, mul(n, N::f(2.0) * (dot(v, n) - offset)))
}

#[derive(Clone, Copy)]
struct Row<N: Number> {
    value: N,
    angular: bool,
}
fn scalar<N: Number>(out: &mut Vec<Row<N>>, v: N, angular: bool) {
    out.push(Row { value: v, angular });
}
fn vector<N: Number>(out: &mut Vec<Row<N>>, v: V<N>, angular: bool) {
    for c in v {
        scalar(out, c, angular);
    }
}
fn range<N: Number>(out: &mut Vec<Row<N>>, v: N, lo: N, hi: N, angular: bool, rank: bool) {
    if rank {
        return;
    }
    // Both violations are evaluated, including during interval certification.
    let positive = |x: N| x.positive();
    scalar(out, positive(lo - v), angular);
    scalar(out, positive(v - hi), angular);
}
fn aligned<N: Number>(out: &mut Vec<Row<N>>, a: V<N>, b: V<N>, sign: i8) {
    if sign == 0 {
        scalar(out, dot(a, b), true);
    } else {
        vector(out, sub(b, mul(a, N::f(sign as f64))), true);
    }
}
fn on_axis<N: Number>(out: &mut Vec<Row<N>>, n: V<N>, a: V<N>, b: V<N>) {
    vector(out, cross(sub(b, a), n), false);
}
fn turn<N: Number>(out: &mut Vec<Row<N>>, a: &Pose<N>, b: &Pose<N>, relative: DQuat) {
    let rel = Pose::of(&Placement { rotation: relative, translation: DVec3::ZERO });
    for v in [[1, 0, 0], [0, 1, 0]] {
        vector(out, sub(rotate(b, direction(v)), rotate(a, rotate(&rel, direction(v)))), true);
    }
}
/// `b` at `relative` in `a`'s frame.
fn together<N: Number>(out: &mut Vec<Row<N>>, a: &Pose<N>, b: &Pose<N>, relative: &Placement) {
    let target = add(a.at, rotate(a, relative.translation.to_array().map(N::f)));
    vector(out, sub(b.at, target), false);
    turn(out, a, b, relative.rotation);
}
fn slide<N: Number>(s: &Slide, poses: &impl Places<N>) -> N {
    let p = poses.pose(&s.body);
    let n = rotate(&p, direction(s.direction));
    let from = s.from.as_ref().map_or_else(|| s.frame.each_ref().map(N::q), |b| poses.pose(b).at);
    N::q(&s.offset) + dot(n, sub(p.at, from))
}
fn width<N: Number>(out: &mut Vec<Row<N>>, a: (V<N>, N, N), b: (V<N>, N, N), mode: &WidthMode, rank: bool) {
    let (na, oa, ga) = a;
    let (nb, ob, tb) = b;
    let sign = if dot(na, nb).middle() < 0.0 { -1.0 } else { 1.0 };
    let b = ob * N::f(sign);
    let t = tb * N::f(sign);
    let first_low = oa.middle() < ga.middle();
    let (glo, ghi) = if first_low { (oa, ga) } else { (ga, oa) };
    let (tlo, thi) = if b.middle() < t.middle() { (b, t) } else { (t, b) };
    let play = (ghi - glo) - (thi - tlo);
    let gap = tlo - glo;
    // From the first face of the groove, wherever its normal looks, or from the second.
    let from = |flipped: bool| if first_low == flipped { play - gap } else { gap };
    match mode {
        WidthMode::Free => range(out, gap, N::f(0.0), play, false, rank),
        WidthMode::Centered => scalar(out, gap - play / N::f(2.0), false),
        WidthMode::Gap { distance, flipped } => scalar(out, from(*flipped) - N::f(*distance), false),
        WidthMode::Share { fraction, flipped } => scalar(out, from(*flipped) - play * N::q(fraction), false),
    }
}
fn distance<N: Number>(ends: &[DistanceEntity; 2], a: &Pose<N>, b: &Pose<N>) -> N {
    let read = |e: &DistanceEntity, p: &Pose<N>| match e {
        DistanceEntity::Point(v) => (point(p, v), None),
        DistanceEntity::Axis(v) => {
            let (n, x) = axis(p, v);
            (x, Some(n))
        }
    };
    let ((p, u), (q, v)) = (read(&ends[0], a), read(&ends[1], b));
    let d = sub(q, p);
    match (u, v) {
        (None, None) => norm(d),
        (Some(n), None) | (None, Some(n)) => norm(cross(d, n)),
        (Some(u), Some(v)) => {
            let n = cross(u, v);
            if norm(n).middle() < 1e-7 {
                norm(cross(d, u))
            } else {
                let signed = dot(d, unit(n));
                if signed.middle() < 0.0 { -signed } else { signed }
            }
        }
    }
}

fn residual<N: Number>(c: &Constraint, poses: &impl Places<N>, rank: bool) -> Vec<Row<N>> {
    let mut out = Vec::new();
    let at = |body: &Body| poses.pose(body);
    match c {
        Constraint::Origin { body, axes, at: place, .. } => {
            let (p, place) = (at(body), Pose::of(place));
            vector(&mut out, sub(p.at, place.at), false);
            if *axes {
                turn(&mut out, &place, &p, DQuat::IDENTITY);
            }
        }
        Constraint::Lock { a, b, relative, .. } => together(&mut out, &at(a), &at(b), relative),
        Constraint::Turn { a, b, relative, .. } => turn(&mut out, &at(a), &at(b), *relative),
        Constraint::Parallel { a, b, plane_a, plane_b, sign, along, .. } => {
            let (na, oa) = plane::<N>(&at(a), plane_a);
            let (nb, ob) = plane::<N>(&at(b), plane_b);
            aligned(&mut out, na, nb, *sign);
            let gap = ob * N::f(*sign as f64) - oa;
            match along {
                Some(Along::Distance(d)) => scalar(&mut out, gap - N::f(*d), false),
                Some(Along::Range(lo, hi)) => range(&mut out, gap, N::f(*lo), N::f(*hi), false, rank),
                Some(Along::Width { groove, tab, mode }) => {
                    let (gn, go) = plane::<N>(&at(a), groove);
                    let (tn, to) = plane::<N>(&at(b), tab);
                    let ga = go * N::f(if dot(gn, na).middle() < 0.0 { -1.0 } else { 1.0 });
                    let tb = to * N::f(if dot(tn, nb).middle() < 0.0 { -1.0 } else { 1.0 });
                    width(&mut out, (na, oa, ga), (nb, ob, tb), mode, rank);
                }
                None => {}
            }
        }
        Constraint::Perpendicular { a, b, plane_a, plane_b, .. } => {
            let (na, _) = plane::<N>(&at(a), plane_a);
            let (nb, _) = plane::<N>(&at(b), plane_b);
            scalar(&mut out, dot(na, nb), true);
        }
        Constraint::Axes { a, b, axis_a, axis_b, sign, coaxial, .. } => {
            let (na, pa) = axis::<N>(&at(a), axis_a);
            let (nb, pb) = axis::<N>(&at(b), axis_b);
            aligned(&mut out, na, nb, *sign);
            if *coaxial {
                on_axis(&mut out, na, pa, pb);
            }
        }
        Constraint::OnAxis { a, b, axis: ax, point: p, .. } => {
            let (n, x) = axis::<N>(&at(a), ax);
            on_axis(&mut out, n, x, point(&at(b), p));
        }
        Constraint::Points { a, b, point_a, point_b, .. } => {
            vector(&mut out, sub(point(&at(b), point_b), point(&at(a), point_a)), false)
        }
        Constraint::FromPlane { a, b, plane: p, point: v, direction: dir, gap, upto, .. } => {
            let (n, o) = plane::<N>(&at(a), p);
            let d = dot(n, point(&at(b), v)) - o;
            if let Some(dir) = dir {
                scalar(&mut out, dot(n, rotate(&at(b), direction(*dir))), true);
            }
            if let Some(hi) = upto {
                range(&mut out, d, N::q(gap), N::q(hi), false, rank);
            } else {
                scalar(&mut out, d - N::q(gap), false);
            }
        }
        Constraint::Coupler { a, b, ratio, reverse, offset, .. } => {
            let sign = if *reverse { 1.0 } else { -1.0 };
            scalar(
                &mut out,
                N::q(&ratio[0]) * slide(b, poses) + N::f(sign) * N::q(&ratio[1]) * slide(a, poses) - N::q(offset),
                false,
            );
        }
        Constraint::Symmetric { a, b, s, plane: p, ends, sign, .. } => {
            let (n, o) = plane::<N>(&at(s), p);
            match ends {
                Mirrored::Points(p, q) => {
                    vector(&mut out, sub(point(&at(b), q), reflected(point(&at(a), p), n, o)), false)
                }
                Mirrored::Axes(p, q) => {
                    let (na, pa) = axis::<N>(&at(a), p);
                    let (nb, pb) = axis::<N>(&at(b), q);
                    aligned(&mut out, mirror(na, n), nb, *sign);
                    on_axis(&mut out, nb, reflected(pa, n, o), pb);
                }
                Mirrored::Planes(p, q) => {
                    let (na, oa) = plane::<N>(&at(a), p);
                    let (nb, ob) = plane::<N>(&at(b), q);
                    let image = mirror(na, n);
                    aligned(&mut out, image, nb, *sign);
                    let on = reflected(mul(na, oa), n, o);
                    scalar(&mut out, dot(image, on) - ob * N::f(*sign as f64), false);
                }
            }
        }
        Constraint::Slot { a, b, slot, axis: pin, sign, mode, .. } => {
            let pa = at(a);
            let pb = at(b);
            let n = rotate(&pa, direction(slot.depth));
            let start = point(&pa, &slot.ends[0]);
            let end = point(&pa, &slot.ends[1]);
            let run = sub(end, start);
            let length = norm(run);
            let run = unit(run);
            let (pn, p) = axis::<N>(&pb, pin);
            aligned(&mut out, n, pn, *sign);
            let delta = sub(p, start);
            scalar(&mut out, dot(delta, cross(n, run)), false);
            let along = dot(delta, run);
            match mode {
                SlotMode::Free => range(&mut out, along, N::f(0.0), length, false, rank),
                SlotMode::Centre => scalar(&mut out, along - length / N::f(2.0), false),
                SlotMode::Distance { distance, flipped } => scalar(
                    &mut out,
                    if *flipped { length - along - N::q(distance) } else { along - N::q(distance) },
                    false,
                ),
                SlotMode::Share { fraction, flipped } => scalar(
                    &mut out,
                    if *flipped { length - along - length * N::q(fraction) } else { along - length * N::q(fraction) },
                    false,
                ),
            }
        }
        Constraint::Spin { a, b, normal, edges, .. } => {
            let n = rotate(&at(a), direction(*normal));
            if let Some((ea, eb)) = edges {
                let mut best = None;
                for u in ea {
                    for v in eb {
                        let u = unit(rotate(&at(a), u.to_array().map(N::f)));
                        let v = unit(rotate(&at(b), v.to_array().map(N::f)));
                        let r = dot(cross(u, v), n);
                        if best.is_none_or(|x: N| r.middle().abs() < x.middle().abs()) {
                            best = Some(r);
                        }
                    }
                }
                scalar(&mut out, best.unwrap_or(N::f(f64::NAN)), true);
            } else {
                scalar(&mut out, N::f(0.0), true);
            }
        }
        Constraint::Motion { relation, .. } => match relation.as_ref() {
            Relation::Rotation { body, rotation } => {
                turn(&mut out, &Pose::of(&Placement::IDENTITY), &at(body), *rotation)
            }
            Relation::Together { a, b, relative } => together(&mut out, &at(a), &at(b), relative),
            Relation::Native { reads, rule } => native::residual(&mut out, reads, rule, poses, rank),
            Relation::Separation { a, b, ends, distance: d, parallel } => {
                if let [DistanceEntity::Axis(u), DistanceEntity::Axis(v)] = ends.as_ref() {
                    let (un, up) = axis::<N>(&at(a), u);
                    let (vn, vp) = axis::<N>(&at(b), v);
                    if parallel.is_some() || norm(cross(un, vn)).middle() < 1e-7 {
                        let sign = parallel.unwrap_or_else(|| if dot(un, vn).middle() < 0.0 { -1 } else { 1 });
                        aligned(&mut out, un, vn, sign);
                        if d.is_zero() {
                            on_axis(&mut out, un, up, vp);
                        } else {
                            scalar(&mut out, norm(cross(sub(vp, up), un)) - N::q(d), false);
                        }
                    } else if d.is_zero() {
                        scalar(&mut out, dot(sub(vp, up), unit(cross(un, vn))), false);
                    } else {
                        scalar(&mut out, distance::<N>(ends, &at(a), &at(b)) - N::q(d), false);
                    }
                } else if d.is_zero() {
                    // A norm has no centered derivative at zero. These equivalent
                    // equations retain the coincidence constraints in the rank too.
                    match ends.as_ref() {
                        [DistanceEntity::Point(p), DistanceEntity::Point(q)] => {
                            vector(&mut out, sub(point(&at(b), q), point(&at(a), p)), false);
                        }
                        [DistanceEntity::Axis(u), DistanceEntity::Point(q)] => {
                            let (n, p) = axis::<N>(&at(a), u);
                            on_axis(&mut out, n, p, point(&at(b), q));
                        }
                        [DistanceEntity::Point(p), DistanceEntity::Axis(v)] => {
                            let (n, q) = axis::<N>(&at(b), v);
                            on_axis(&mut out, n, q, point(&at(a), p));
                        }
                        [DistanceEntity::Axis(_), DistanceEntity::Axis(_)] => unreachable!("handled above"),
                    }
                } else {
                    scalar(&mut out, distance::<N>(ends, &at(a), &at(b)) - N::q(d), false);
                }
            }
            Relation::Angle { a, b, reference, directions, min, max, limit } => {
                let n: V<N> = rotate(&at(reference), direction(directions[2]));
                let projected = |p: &Pose<N>, d| {
                    let v = rotate(p, direction(d));
                    unit(sub(v, mul(n, dot(v, n))))
                };
                let u = projected(&at(a), directions[0]);
                let v = projected(&at(b), directions[1]);
                let sine = dot(n, cross(u, v));
                let cosine = dot(u, v);
                if *limit {
                    range(
                        &mut out,
                        sine.atan2(cosine, ((*min + *max) * 0.5).to_radians()),
                        radians(*min),
                        radians(*max),
                        true,
                        rank,
                    );
                } else {
                    let (s, c) = radians::<N>(*min).sin_cos();
                    scalar(&mut out, sine - s, true);
                    scalar(&mut out, cosine - c, true);
                }
            }
        },
    }
    out
}

fn planes_ready_for_exact(bodies: &BTreeMap<Body, Placement>, cs: &[Constraint]) -> bool {
    let on_axis = |body: &Body, n: [i8; 3]| {
        let v = bodies[body].rotation * DVec3::from_array(n.map(|x| x as f64));
        let candidate = if v.x.abs() > 0.5 && v.y.abs() < 1e-12 && v.z.abs() < 1e-12 {
            DVec3::X * v.x.signum()
        } else if v.y.abs() > 0.5 && v.x.abs() < 1e-12 && v.z.abs() < 1e-12 {
            DVec3::Y * v.y.signum()
        } else if v.z.abs() > 0.5 && v.x.abs() < 1e-12 && v.y.abs() < 1e-12 {
            DVec3::Z * v.z.signum()
        } else {
            return false;
        };
        v.distance(candidate) < 1e-12
    };
    cs.iter().all(|c| match c {
        Constraint::Origin { axes, at, .. } => !*axes || solver::cube_of(at.rotation).is_some(),
        Constraint::Parallel { a, b, plane_a, plane_b, along, .. } => {
            on_axis(a, plane_a.normal)
                && on_axis(b, plane_b.normal)
                && match along {
                    Some(Along::Width { groove, tab, .. }) => on_axis(a, groove.normal) && on_axis(b, tab.normal),
                    _ => true,
                }
        }
        Constraint::Perpendicular { a, b, plane_a, plane_b, .. } => {
            on_axis(a, plane_a.normal) && on_axis(b, plane_b.normal)
        }
        _ => false,
    })
}

pub(super) fn needs_motion(bodies: &BTreeMap<Body, Placement>, mated: &Mated) -> bool {
    let cs = mated.constraints;
    // A part still tied to its mover sits in it off the axes.
    let tied = !mated.ties.0.is_empty() && cs.iter().any(|c| reads(c).iter().any(|b| mated.ties.0.contains_key(*b)));
    tied || cs.iter().any(|c| match c {
        Constraint::Motion { .. } => true,
        Constraint::Lock { relative, .. } => solver::cube_of(relative.rotation).is_none(),
        Constraint::Turn { relative, .. } => solver::cube_of(*relative).is_none(),
        Constraint::Origin { axes: true, at, .. } => solver::cube_of(at.rotation).is_none(),
        _ => false,
    }) || (bodies.values().any(|p| solver::cube_of(p.rotation).is_none()) && !planes_ready_for_exact(bodies, cs))
}
/// Some of the movers, with the constraints between them by index.
pub(super) type Part = (BTreeMap<Body, Placement>, Vec<usize>);

/// Joins sets of bodies.
struct Joined<'a>(BTreeMap<&'a Body, &'a Body>);
impl<'a> Joined<'a> {
    fn root(&self, mut b: &'a Body) -> &'a Body {
        while self.0[b] != b {
            b = self.0[b];
        }
        b
    }
    fn join(&mut self, a: &'a Body, b: &'a Body) {
        let (a, b) = (self.root(a), self.root(b));
        // The first body stands for its set, so sets come out in the bodies' order.
        self.0.insert(a.max(b), a.min(b));
    }
}

/// The movers that share no constraint with each other, apart. With `split` a body its own
/// Origin mate holds whole joins nothing either: what hangs on it from two sides is two
/// problems, each with that body and its Origin mates in it.
pub(super) fn parts(bodies: &BTreeMap<Body, Placement>, mated: &Mated, split: bool) -> Vec<Part> {
    let cs = mated.constraints;
    let held: BTreeSet<&Body> = cs
        .iter()
        .filter_map(|c| match c {
            Constraint::Origin { body, axes: true, .. } if split => Some(body),
            _ => None,
        })
        .collect();
    let mut joined = Joined(bodies.keys().map(|b| (b, b)).collect());
    let moves: Vec<Vec<&Body>> = cs
        .iter()
        .map(|c| reads(c).into_iter().map(|b| mated.ties.mover(b)).collect::<BTreeSet<_>>().into_iter().collect())
        .collect();
    let loose: Vec<Vec<&Body>> =
        moves.iter().map(|m| m.iter().copied().filter(|b| !held.contains(b)).collect()).collect();
    // Bodies as `bodies` names them, so every reference lives as long.
    let known = |b: &Body| bodies.get_key_value(b).expect("a mated body").0;
    for m in &loose {
        if let [first, rest @ ..] = &m[..] {
            rest.iter().for_each(|b| joined.join(known(first), known(b)));
        }
    }
    let mut out: BTreeMap<&Body, (BTreeSet<&Body>, Vec<usize>)> =
        bodies.keys().map(|b| (joined.root(b), Default::default())).collect();
    for b in bodies.keys() {
        out.get_mut(joined.root(b)).expect("a set").0.insert(b);
    }
    let mut origins: BTreeMap<&Body, Vec<usize>> = BTreeMap::new();
    for (i, m) in moves.iter().enumerate() {
        if matches!(&cs[i], Constraint::Origin { body, .. } if held.contains(body)) {
            origins.entry(m[0]).or_default().push(i);
        }
        let at = loose[i].first().or(m.first()).copied();
        let Some(at) = at else { continue };
        let set = out.get_mut(joined.root(known(at))).expect("a set");
        set.0.extend(m.iter().map(|b| known(b)));
        set.1.push(i);
    }
    out.into_values()
        .map(|(b, mut c)| {
            c.extend(b.iter().filter_map(|b| origins.get(*b)).flatten());
            c.sort_unstable();
            c.dedup();
            (b.into_iter().map(|b| (b.clone(), bodies[b])).collect(), c)
        })
        .collect()
}
fn chosen(cs: &[Constraint], which: &[usize]) -> Vec<Constraint> {
    which.iter().map(|i| cs[*i].clone()).collect()
}
fn refused(cs: &[Constraint], code: RefusalCode, message: &str) -> MateRefusal {
    let mates: BTreeSet<String> = cs.iter().map(|c| c.mate().to_owned()).collect();
    MateRefusal { mates: mates.into_iter().collect(), ..MateRefusal::new(code, message) }
}
fn values(bodies: &BTreeMap<Body, Placement>, cs: &[Constraint], rank: bool) -> Vec<f64> {
    cs.iter().flat_map(|c| residual::<f64>(c, bodies, rank)).map(|r| r.value).collect()
}
fn perturbed(p: &Placement, k: usize, h: f64) -> Placement {
    let mut p = *p;
    if k < 3 {
        p.translation[k] += h;
    } else {
        let mut v = [0.0; 3];
        v[k - 3] = h * 0.5;
        let q = DQuat::from_xyzw(v[0], v[1], v[2], 1.0).normalize();
        p.rotation = (q * p.rotation).normalize();
    }
    p
}
/// The rates of every residual row at `poses`, by the motions of the movers in their order.
pub(super) fn jacobian(poses: &BTreeMap<Body, Placement>, mated: &Mated, rank: bool) -> Vec<sparse::Row> {
    let laid = Laid::new(poses.keys(), mated);
    laid.rates(&laid.placed(poses), rank)
}
/// Whether a residual rests on a search, for the point of an outline nearest another. Its rate is
/// not among those of the arithmetic, which starts from where the search ended.
fn searched(c: &Constraint) -> bool {
    let Constraint::Motion { relation, .. } = c else { return false };
    let Relation::Native { rule, .. } = relation.as_ref() else { return false };
    matches!(rule.as_ref(), super::bodies::Rule::Path { .. } | super::bodies::Rule::Cam { .. })
}
/// A square matrix broken down by elimination, to solve for any right side.
struct Dense {
    /// The rows after it, each with the factors it was cleared by before its diagonal.
    a: Vec<Vec<f64>>,
    /// The row each step took as its own.
    pivots: Vec<usize>,
}

impl Dense {
    fn new(mut a: Vec<Vec<f64>>) -> Option<Dense> {
        let n = a.len();
        let mut pivots = Vec::with_capacity(n);
        for k in 0..n {
            let pivot = (k..n).max_by(|i, j| a[*i][k].abs().total_cmp(&a[*j][k].abs()))?;
            if !a[pivot][k].is_finite() || a[pivot][k].abs() < 1e-20 {
                return None;
            }
            a.swap(k, pivot);
            pivots.push(pivot);
            let (above, below) = a.split_at_mut(k + 1);
            let top = &above[k];
            for row in below {
                let factor = row[k] / top[k];
                for (value, pivot) in row[k + 1..].iter_mut().zip(&top[k + 1..]) {
                    *value -= factor * pivot;
                }
                row[k] = factor;
            }
        }
        Some(Dense { a, pivots })
    }

    fn solve(&self, mut b: Vec<f64>) -> Vec<f64> {
        let n = b.len();
        for (k, pivot) in self.pivots.iter().enumerate() {
            b.swap(k, *pivot);
        }
        for k in 0..n {
            let taken = b[k];
            for (row, value) in self.a.iter().zip(&mut b).skip(k + 1) {
                *value -= row[k] * taken;
            }
        }
        let mut x = vec![0.0; n];
        for i in (0..n).rev() {
            x[i] = (b[i] - (i + 1..n).map(|j| self.a[i][j] * x[j]).sum::<f64>()) / self.a[i][i];
        }
        x
    }
}

fn norm_squared(v: &[f64]) -> f64 {
    v.iter().map(|x| x * x).sum()
}
fn shortest_arc(from: DVec3, to: DVec3) -> DQuat {
    let from = from.normalize();
    let to = to.normalize();
    let dot = from.dot(to);
    if dot < -1.0 + 1e-14 {
        let axis = if from.x.abs() < 0.8 { from.cross(DVec3::X) } else { from.cross(DVec3::Y) }.normalize();
        DQuat::from_xyzw(axis.x, axis.y, axis.z, 0.0)
    } else {
        let axis = from.cross(to);
        DQuat::from_xyzw(axis.x, axis.y, axis.z, 1.0 + dot).normalize()
    }
}
/// `poses` turned and moved to about where each constraint asks, one after another. Holds
/// the tied parts too: turning one turns its mover, and everything else on it.
fn seed(poses: &BTreeMap<Body, Placement>, mated: &Mated) -> BTreeMap<Body, Placement> {
    let (cs, ties) = (mated.constraints, mated.ties);
    let mut out = poses.clone();
    let mut held: BTreeMap<Body, DQuat> = cs
        .iter()
        .filter_map(|c| match c {
            Constraint::Origin { body, axes: true, at, .. } => Some((body.clone(), at.rotation)),
            _ => None,
        })
        .collect();
    loop {
        let before = held.len();
        for c in cs {
            let (a, b, relative) = match c {
                Constraint::Lock { a, b, relative, .. } => (a, b, relative.rotation),
                Constraint::Turn { a, b, relative, .. } => (a, b, *relative),
                Constraint::Motion { relation, .. } => match relation.as_ref() {
                    Relation::Together { a, b, relative } => (a, b, relative.rotation),
                    _ => continue,
                },
                _ => continue,
            };
            if let Some(rotation) = held.get(a).copied()
                && !held.contains_key(b)
            {
                held.insert(b.clone(), Placement::new(rotation * relative, DVec3::ZERO).rotation);
            } else if let Some(rotation) = held.get(b).copied()
                && !held.contains_key(a)
            {
                held.insert(a.clone(), Placement::new(rotation * relative.inverse(), DVec3::ZERO).rotation);
            }
        }
        if held.len() == before {
            break;
        }
    }
    // A tied part is held when its mover is.
    let with_parts = |mut fixed: BTreeSet<Body>| {
        fixed.extend(ties.0.iter().filter(|(_, (m, _))| fixed.contains(m)).map(|(p, _)| p.clone()).collect::<Vec<_>>());
        fixed
    };
    let fixed_rotation = with_parts(held.keys().cloned().collect());
    let fixed_position: BTreeSet<Body> = cs
        .iter()
        .filter_map(|c| match c {
            Constraint::Origin { body, .. } => Some(body.clone()),
            _ => None,
        })
        .collect();
    let fixed_position = with_parts(fixed_position);
    for c in cs {
        if let Constraint::Origin { body, axes, at, .. } = c {
            let p = out.get_mut(body).expect("known body");
            p.translation = at.translation;
            if *axes {
                p.rotation = at.rotation;
            }
        }
    }
    for (body, rotation) in held {
        out.get_mut(&body).expect("known held body").rotation = rotation;
    }
    ties.spread(&mut out);
    // Puts a tied part's mover where the part went, and the mover's other parts with it.
    let settle = |out: &mut BTreeMap<Body, Placement>, before: &BTreeMap<Body, Placement>, c: &Constraint| {
        for part in reads(c) {
            if let Some((mover, relative)) = ties.0.get(part)
                && out[part] != before[part]
            {
                let at = out[part].compose(&relative.inverse());
                out.insert(mover.clone(), at);
                ties.spread(out);
            }
        }
    };
    // Resolve an antipodal slot axis before the signed-angle seed chooses its spin.
    for c in cs {
        let before = if ties.0.is_empty() { BTreeMap::new() } else { out.clone() };
        if let Constraint::Slot { a, b, slot, axis, sign, .. } = c
            && !fixed_rotation.contains(b)
        {
            let target = out[a].rotation * DVec3::from_array(slot.depth.map(|x| x as f64)) * (*sign as f64);
            let current = out[b].rotation * DVec3::from_array(axis.direction.map(|x| x as f64));
            let p = out.get_mut(b).expect("known body");
            p.rotation = crate::placement::canonical((shortest_arc(current, target) * p.rotation).normalize());
            if !ties.0.is_empty() {
                settle(&mut out, &before, c);
                ties.spread(&mut out);
            }
        }
    }
    for c in cs {
        let before = if ties.0.is_empty() { BTreeMap::new() } else { out.clone() };
        match c {
            Constraint::Parallel { a, b, plane_a, plane_b, sign, .. } => {
                if !fixed_rotation.contains(b) {
                    let target = out[a].rotation * DVec3::from_array(plane_a.normal.map(|x| x as f64)) * (*sign as f64);
                    let current = out[b].rotation * DVec3::from_array(plane_b.normal.map(|x| x as f64));
                    let p = out.get_mut(b).expect("known body");
                    p.rotation = crate::placement::canonical((shortest_arc(current, target) * p.rotation).normalize());
                }
            }
            Constraint::Axes { a, b, axis_a, axis_b, sign, .. } if *sign != 0 => {
                if !fixed_rotation.contains(b) {
                    let target =
                        out[a].rotation * DVec3::from_array(axis_a.direction.map(|x| x as f64)) * (*sign as f64);
                    let current = out[b].rotation * DVec3::from_array(axis_b.direction.map(|x| x as f64));
                    let p = out.get_mut(b).expect("known body");
                    p.rotation = crate::placement::canonical((shortest_arc(current, target) * p.rotation).normalize());
                }
            }
            Constraint::Motion { relation, .. } => match relation.as_ref() {
                Relation::Rotation { .. } | Relation::Together { .. } => {}
                Relation::Angle { a, b, reference, directions, min, max, limit } => {
                    let n = out[reference].rotation * DVec3::from_array(directions[2].map(|x| x as f64));
                    let project = |v: DVec3| (v - n * v.dot(n)).normalize();
                    let u = project(out[a].rotation * DVec3::from_array(directions[0].map(|x| x as f64)));
                    let v = project(out[b].rotation * DVec3::from_array(directions[1].map(|x| x as f64)));
                    let near = if *limit { ((*min + *max) * 0.5).to_radians() } else { 0.0 };
                    let current = <f64 as Number>::atan2(n.dot(u.cross(v)), u.dot(v), near);
                    let target =
                        if *limit { current.clamp(min.to_radians(), max.to_radians()) } else { min.to_radians() };
                    let (body, sign) = if !fixed_rotation.contains(b) {
                        (b, 1.0)
                    } else if !fixed_rotation.contains(a) {
                        (a, -1.0)
                    } else {
                        continue;
                    };
                    let half = sign * (target - current) * 0.5;
                    let s = libm::sin(half);
                    let q = DQuat::from_xyzw(n.x * s, n.y * s, n.z * s, libm::cos(half));
                    if q.is_finite() {
                        let p = out.get_mut(body).expect("known body");
                        p.rotation = crate::placement::canonical((q * p.rotation).normalize());
                    }
                }
                Relation::Separation { a, b, ends, distance, parallel } => {
                    if let Some(sign) = parallel
                        && let [DistanceEntity::Axis(u), DistanceEntity::Axis(v)] = ends.as_ref()
                        && !fixed_rotation.contains(b)
                    {
                        let un = out[a].rotation * DVec3::from_array(u.direction.map(|x| x as f64));
                        let vn = out[b].rotation * DVec3::from_array(v.direction.map(|x| x as f64));
                        let sign = *sign as f64;
                        let p = out.get_mut(b).expect("known body");
                        p.rotation =
                            crate::placement::canonical((shortest_arc(vn, un * sign) * p.rotation).normalize());
                    }
                    let read = |e: &DistanceEntity, p: &Placement| match e {
                        DistanceEntity::Point(v) => (DVec3::from_array(point::<f64>(&Pose::of(p), v)), None),
                        DistanceEntity::Axis(v) => {
                            let (n, p) = axis::<f64>(&Pose::of(p), v);
                            (DVec3::from_array(p), Some(DVec3::from_array(n)))
                        }
                    };
                    let ((p, u), (q, v)) = (read(&ends[0], &out[a]), read(&ends[1], &out[b]));
                    let mut delta = q - p;
                    match (u, v) {
                        (Some(u), Some(v)) if u.cross(v).length() > 1e-7 => {
                            let n = u.cross(v).normalize();
                            delta = n * delta.dot(n);
                        }
                        (Some(n), _) | (_, Some(n)) => delta -= n * delta.dot(n),
                        _ => {}
                    }
                    let mut direction = delta.try_normalize().unwrap_or_else(|| {
                        u.map_or(DVec3::X, |n| {
                            if n.x.abs() < 0.8 { n.cross(DVec3::X).normalize() } else { n.cross(DVec3::Y).normalize() }
                        })
                    });
                    let correction = solver::nearest(distance) - delta.length();
                    let body = if !fixed_position.contains(b) {
                        b
                    } else if !fixed_position.contains(a) {
                        direction = -direction;
                        a
                    } else {
                        continue;
                    };
                    out.get_mut(body).expect("known body").translation += direction * correction;
                }
                Relation::Native { reads, rule } => {
                    native::seed_hinge(reads, rule, &mut out, &fixed_rotation);
                    native::seed_cone(reads, rule, &mut out, &fixed_rotation);
                }
            },
            _ => {}
        }
        if !ties.0.is_empty() {
            settle(&mut out, &before, c);
            // A seed moves movers too, and their parts go with them.
            ties.spread(&mut out);
        }
    }
    out
}

/// A certified pose near `bodies`: `bodies` itself when it already holds.
fn numeric(bodies: &BTreeMap<Body, Placement>, mated: &Mated) -> Result<BTreeMap<Body, Placement>, MateRefusal> {
    if certify(bodies, mated).is_ok() {
        return Ok(bodies.clone());
    }
    let mut poses = bodies.clone();
    mated.ties.spread(&mut poses);
    let start = seed(&poses, mated);
    relax(bodies, start, mated).map_err(|(refusal, _)| refusal)
}

/// Damped least squares from `poses`, which holds the tied parts too, to a certified pose.
/// A failure gives the nearest pose it reached.
fn relax(
    bodies: &BTreeMap<Body, Placement>,
    poses: BTreeMap<Body, Placement>,
    mated: &Mated,
) -> Result<BTreeMap<Body, Placement>, (MateRefusal, BTreeMap<Body, Placement>)> {
    Relaxing { pattern: Pattern::of(bodies, mated), held: None, damped: 0.0, passing: false }
        .relax(bodies, poses, mated)
}

/// The least a step is damped by: well over the rounding of what it is added to, so that what the
/// mates leave free can still be told from it.
const LEAST_DAMPING: f64 = 1e-12;
/// What damps the first step from a pose the mates may be far from holding at.
const DAMPING: f64 = 1e-6;
/// The same from a pose near one where they hold. A long chain hardly resists being bent as a whole,
/// and more than this would hide that.
const NEAR_DAMPING: f64 = 1e-10;
/// How much of what is missed, squared, a step has to leave no more than for the breakdown it was
/// taken with to serve another.
const SERVES: f64 = 1e-2;
/// Millimetres or radians of a step too short to change how the mates are broken down.
const SLIGHT: f64 = 1e-3;

/// Relaxes poses under the same mates. Those a drag passes on its way lie near each other, so the
/// rates of the mates change little from one to the next, and breaking them down is most of the
/// work: there a breakdown is kept for as long as a step with it takes off nine tenths of what is
/// missed, the simplified Newton method (Deuflhard, *Newton Methods for Nonlinear Problems*,
/// chapter 2).
struct Relaxing {
    pattern: Pattern,
    held: Option<LeastSquares>,
    /// What damps that.
    damped: f64,
    /// Whether the pose is only passed on the way. One that is kept is certified.
    passing: bool,
}

impl Relaxing {
    /// Whether the poses `at`, which miss by `r`, will do.
    fn holds(&self, laid: &Laid, at: &[Placement], r: &[f64]) -> bool {
        if self.passing {
            return r.iter().all(|x| x.abs() < 0.1 * MM.min(RAD));
        }
        certify_spread(&laid.named(at), laid.constraints).is_ok()
    }

    fn relax(
        &mut self,
        bodies: &BTreeMap<Body, Placement>,
        poses: BTreeMap<Body, Placement>,
        mated: &Mated,
    ) -> Result<BTreeMap<Body, Placement>, (MateRefusal, BTreeMap<Body, Placement>)> {
        let cs = mated.constraints;
        let laid = Laid::new(bodies.keys(), mated);
        let mut at = laid.placed(&poses);
        let movers = |at: &[Placement]| laid.movers.iter().copied().cloned().zip(at.iter().copied()).collect();
        let mut origins = BTreeMap::new();
        for c in cs {
            if let Constraint::Origin { body, axes, .. } = c {
                *origins.entry(body).or_insert(false) |= axes;
            }
        }
        let movable: Vec<bool> = bodies
            .keys()
            .flat_map(|body| (0..6).map(|k| origins.get(body).is_none_or(|axes| k >= 3 && !axes)))
            .collect();
        let mut damping = if self.passing { NEAR_DAMPING } else { DAMPING };
        let mut r = laid.values(&at);
        for _ in 0..if self.passing { PASSING_ITERATIONS } else { ITERATIONS } {
            if r.iter().any(|x| !x.is_finite()) {
                let poses = laid.named(&at);
                let refusal = cs.iter().find_map(|c| locked(c, &poses)).unwrap_or_else(|| {
                    refused(
                        cs,
                        RefusalCode::Uncertified,
                        "a reference direction is singular or a residual cannot be enclosed",
                    )
                });
                return Err((refusal, poses));
            }
            // A pose that is only passed is there once it holds. Far from the origin its numbers say no more.
            if (self.passing || r.iter().all(|x| x.abs() < 1e-12)) && self.holds(&laid, &at, &r) {
                return Ok(movers(&at));
            }
            let fresh = self.held.is_none();
            if fresh {
                let mut j = laid.rates(&at, false);
                // Origin coordinates are fixed data, rather than soft equations in the step.
                for row in &mut j {
                    row.retain(|(column, _)| movable[*column]);
                }
                self.held = LeastSquares::new(&self.pattern, Arc::new(j), damping);
                self.damped = damping;
            }
            let Some(mut step) = self.held.as_ref().and_then(|held| held.solve(&r)) else {
                // Too near singular for what damps it.
                self.held = None;
                damping *= 10.0;
                if damping > 1e12 {
                    break;
                }
                continue;
            };
            let largest =
                step.as_chunks::<6>().0.iter().map(|s| DVec3::new(s[3], s[4], s[5]).length()).fold(0.0, f64::max);
            if largest > 0.5 {
                for s in &mut step {
                    *s *= 0.5 / largest;
                }
            }
            let next = laid.advanced(&at, &step);
            let next_r = laid.values(&next);
            let (missed, misses) = (norm_squared(&r), norm_squared(&next_r));
            let nearer = misses < missed;
            // Broken down again at the same place it would be the same.
            let same = nearer && self.damped <= LEAST_DAMPING && step.iter().all(|s| s.abs() < SLIGHT);
            if !(self.passing && (same || misses <= SERVES * missed)) {
                self.held = None;
            }
            if nearer {
                (at, r) = (next, next_r);
            }
            if fresh {
                if !nearer && self.holds(&laid, &at, &r) {
                    // As near as the numbers of a pose say.
                    return Ok(movers(&at));
                }
                let less = if self.passing { 0.01 } else { 0.2 };
                damping = if nearer { (damping * less).max(LEAST_DAMPING) } else { (damping * 10.0).max(DAMPING) };
            }
            // As good as it gets: a shorter step is put back sooner than this one.
            let stuck = self.passing && fresh && self.damped <= LEAST_DAMPING && misses > 0.8 * missed;
            if damping > 1e12 || stuck {
                break;
            }
        }
        self.held = None;
        let poses = laid.named(&at);
        match certify_spread(&poses, cs) {
            Ok(_) => Ok(movers(&at)),
            Err(r) => Err((refused(cs, r.code, &r.message), poses)),
        }
    }
}

/// Up to this many movers a step is solved by plain elimination.
const DENSE: usize = 16;

/// Which movers mates tie, as a breakdown of their rows goes by it.
#[derive(Clone)]
struct Pattern {
    movers: usize,
    /// None for few movers.
    plan: Option<Arc<sparse::Plan>>,
}

impl Pattern {
    fn of(bodies: &BTreeMap<Body, Placement>, mated: &Mated) -> Pattern {
        let plan = || {
            let at: BTreeMap<&Body, usize> = bodies.keys().zip(0..).collect();
            let tied = mated.constraints.iter().map(|c| mated.moves(c).into_iter().map(|b| at[b]).collect());
            Arc::new(sparse::Plan::new(bodies.len(), tied))
        };
        Pattern { movers: bodies.len(), plan: (bodies.len() > DENSE).then(plan) }
    }
}

/// Rows broken down once, for the least motions that take any residuals off them.
struct LeastSquares {
    rows: Arc<Vec<sparse::Row>>,
    width: usize,
    normal: Normal,
}

enum Normal {
    Dense(Dense),
    Sparse(sparse::Normal),
}

impl LeastSquares {
    fn new(pattern: &Pattern, rows: Arc<Vec<sparse::Row>>, damping: f64) -> Option<LeastSquares> {
        let width = pattern.movers * sparse::MOTIONS;
        let normal = match &pattern.plan {
            None => Normal::Dense(Dense::new(dense(width, &rows, damping))?),
            Some(plan) => Normal::Sparse(sparse::Normal::new(plan, &rows, damping)?),
        };
        Some(LeastSquares { rows, width, normal })
    }

    /// The least motion of the movers that takes `r` off the rows.
    fn solve(&self, r: &[f64]) -> Option<Vec<f64>> {
        let mut right = vec![0.0; self.width];
        for (row, r) in self.rows.iter().zip(r) {
            for &(i, v) in row {
                right[i] -= v * r;
            }
        }
        match &self.normal {
            Normal::Dense(normal) => Some(normal.solve(right)),
            Normal::Sparse(normal) => normal.solve(&right),
        }
    }
}

/// `JᵀJ + damping I` for the rows `j` of J.
fn dense(n: usize, j: &[sparse::Row], damping: f64) -> Vec<Vec<f64>> {
    let mut a = vec![vec![0.0; n]; n];
    for row in j {
        for (at, &(i, v)) in row.iter().enumerate() {
            for &(k, w) in &row[..=at] {
                a[i.max(k)][i.min(k)] += v * w;
            }
        }
    }
    for i in 0..n {
        let (before, after) = a.split_at_mut(i);
        let row = &mut after[0];
        for (k, previous) in before.iter_mut().enumerate() {
            previous[i] = row[k];
        }
        row[i] += damping;
    }
    a
}

/// Which mates keep `mated` from holding, and by how much: a smallest set that has no pose
/// near `bodies`, for a refusal to name.
fn explained(bodies: &BTreeMap<Body, Placement>, mated: &Mated, refusal: MateRefusal) -> MateRefusal {
    // The solves worth making for the names, fewer the longer each takes.
    let most = (1000 / bodies.len().max(1)).clamp(8, 64);
    let mut names: Vec<&str> = mated.constraints.iter().map(Constraint::mate).collect();
    names.sort_unstable();
    names.dedup();
    if refusal.code != RefusalCode::Uncertified || names.len() < 2 {
        return refusal;
    }
    let mut keep = mated.constraints.to_vec();
    let mut tries = 0;
    let _ = solver::drop_spare(&names, |dropped| {
        let trial: Vec<Constraint> = keep.iter().filter(|c| !dropped.contains(&c.mate())).cloned().collect();
        tries += 1;
        let fails = tries <= most && !trial.is_empty() && numeric(bodies, &mated.with(&trial)).is_err();
        if fails {
            keep = trial;
        }
        Ok(fails)
    });
    let kept = mated.with(&keep);
    let mut start = bodies.clone();
    mated.ties.spread(&mut start);
    let Err((_, nearest)) = relax(bodies, seed(&start, &kept), &kept) else { return refusal };
    let (mut apart, mut turned) = (0.0_f64, 0.0_f64);
    for row in keep.iter().flat_map(|c| residual::<f64>(c, &nearest, false)).filter(|r| r.value.is_finite()) {
        let side = if row.angular { &mut turned } else { &mut apart };
        *side = side.max(row.value.abs());
    }
    let named = refused(&keep, RefusalCode::Uncertified, "");
    let degrees = turned.min(1.0).asin().to_degrees();
    let miss = match (apart > MM, turned > RAD) {
        (true, true) => format!("the nearest pose misses by {apart:.4} mm and {degrees:.4}°"),
        (false, true) => format!("the nearest pose misses by {degrees:.4}°"),
        _ => format!("the nearest pose misses by {apart:.4} mm"),
    };
    let verb = if named.mates.len() == 1 { "cannot hold" } else { "cannot all hold" };
    let message = format!("{} {verb} from where the parts are; {miss}", named.mates.join(", "));
    MateRefusal { message, ..named }
}
/// A named reason why `c` cannot hold at `poses`, ahead of the generic residual refusals.
fn locked(c: &Constraint, poses: &BTreeMap<Body, Placement>) -> Option<MateRefusal> {
    let Constraint::Motion { relation, .. } = c else { return None };
    let Relation::Native { reads, rule } = relation.as_ref() else { return None };
    square_shafts(reads, rule, poses).map(|why| refused(std::slice::from_ref(c), RefusalCode::Invalid, why))
}
fn certify(bodies: &BTreeMap<Body, Placement>, mated: &Mated) -> Result<Vec<BoundedProof>, MateRefusal> {
    if mated.ties.0.is_empty() {
        return certify_spread(bodies, mated.constraints);
    }
    let mut poses = bodies.clone();
    mated.ties.spread(&mut poses);
    certify_spread(&poses, mated.constraints)
}
/// Whether every constraint holds at `bodies` as it is.
pub(super) fn holds(bodies: &BTreeMap<Body, Placement>, mated: &Mated) -> bool {
    certify(bodies, mated).is_ok()
}
/// Said of a mate that does not hold.
const MISSED: &str = "the stored placement could not be placed within 1e-9 mm and 1e-9 angular residual; the accepted assembly is unchanged";
/// The proofs that `mated`, a group in the bounded tier or not, holds at `bodies`. The exact tier puts
/// parts on fractions, and says so itself: there is nothing to report. Their placements are stored
/// rounded, though, so far from the origin a mate can miss by more than the bound and hold. One that
/// is certainly off does not.
fn checked(bodies: &BTreeMap<Body, Placement>, mated: &Mated, bounded: bool) -> Result<Vec<BoundedProof>, MateRefusal> {
    if bounded {
        return certify(bodies, mated);
    }
    for c in mated.constraints.iter().filter(|c| !mated.untold.contains(c.mate())) {
        let off = |r: &Row<Interval>| !r.value.finite() || r.value.abs_min() > if r.angular { RAD } else { MM };
        if residual::<Interval>(c, bodies, false).iter().any(off) {
            return Err(refused(std::slice::from_ref(c), RefusalCode::Uncertified, MISSED));
        }
    }
    Ok(Vec::new())
}
/// The mates that do not hold at `bodies`, by name.
pub(super) fn broken(bodies: &BTreeMap<Body, Placement>, mated: &Mated) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for (b, which) in parts(bodies, mated, false) {
        let cs = chosen(mated.constraints, &which);
        let bounded = needs_motion(&b, &mated.with(&cs));
        let mut by_mate: BTreeMap<String, Vec<Constraint>> = BTreeMap::new();
        for c in cs {
            by_mate.entry(c.mate().to_owned()).or_default().push(c);
        }
        out.extend(
            by_mate.into_iter().filter(|(_, cs)| checked(&b, &mated.with(cs), bounded).is_err()).map(|(m, _)| m),
        );
    }
    out
}
/// `poses` holds the tied parts too.
fn certify_spread(poses: &BTreeMap<Body, Placement>, cs: &[Constraint]) -> Result<Vec<BoundedProof>, MateRefusal> {
    let mut proofs: BTreeMap<String, BoundedProof> = BTreeMap::new();
    for c in cs {
        let p = proofs.entry(c.mate().into()).or_insert_with(|| BoundedProof {
            mate: c.mate().into(),
            certainty: "bounded",
            residual_mm: 0.0,
            residual_angle: 0.0,
            bound_mm: MM,
            bound_angle: RAD,
        });
        if let Some(refusal) = locked(c, poses) {
            return Err(refusal);
        }
        for r in residual::<Interval>(c, poses, false) {
            let bound = if r.angular { RAD } else { MM };
            if !r.value.finite() || r.value.abs_max() > bound {
                return Err(refused(std::slice::from_ref(c), RefusalCode::Uncertified, MISSED));
            }
            let squared = (r.value.abs_max() * r.value.abs_max()).next_up();
            if r.angular {
                p.residual_angle = (p.residual_angle + squared).next_up();
            } else {
                p.residual_mm = (p.residual_mm + squared).next_up();
            }
        }
    }
    for p in proofs.values_mut() {
        p.residual_mm = p.residual_mm.sqrt().next_up();
        p.residual_angle = (2.0 * p.residual_angle.sqrt().next_up()).next_up();
        if p.residual_mm > MM || p.residual_angle > RAD {
            return Err(MateRefusal {
                mates: vec![p.mate.clone()],
                ..MateRefusal::new(RefusalCode::Uncertified, "aggregate residual exceeds 1e-9 mm or 1e-9 radians")
            });
        }
    }
    Ok(proofs.into_values().collect())
}

/// Solves movers that share no constraint apart, and exactly where their turns allow it.
fn exact(bodies: &BTreeMap<Body, Placement>, mated: &Mated) -> Result<BTreeMap<Body, Placement>, MateRefusal> {
    let mut out = BTreeMap::new();
    for (b, which) in parts(bodies, mated, true) {
        out.extend(solver::solve_exact(&b, &chosen(mated.constraints, &which), mated.explain)?);
    }
    Ok(out)
}

/// Whether the exact tier was asked for a turn that is only next to one it takes, and that it could not
/// straighten. The bounded tier then takes the group as it does any other turn.
fn next_to_exact(refusal: &MateRefusal) -> bool {
    refusal.code == RefusalCode::UnsupportedPlacement
}

/// Solves each group as `one` does, in the bounded tier, or exactly where it can.
fn grouped(
    bodies: &BTreeMap<Body, Placement>,
    mated: &Mated,
    mut one: impl FnMut(&BTreeMap<Body, Placement>, &Mated, &[usize]) -> Result<BTreeMap<Body, Placement>, MateRefusal>,
) -> Result<BTreeMap<Body, Placement>, MateRefusal> {
    // Calling the exact path unchanged matters for canonical bytes and exact refusals.
    if !needs_motion(bodies, mated) {
        match exact(bodies, mated) {
            Err(refusal) if next_to_exact(&refusal) => {}
            done => return done,
        }
    }
    let mut out = BTreeMap::new();
    for (b, group) in parts(bodies, mated, false) {
        let cs = chosen(mated.constraints, &group);
        let own = mated.with(&cs);
        if !needs_motion(&b, &own) {
            match exact(&b, &own) {
                Err(refusal) if next_to_exact(&refusal) => {}
                done => {
                    out.extend(done?);
                    continue;
                }
            }
        }
        let mut placed = b.clone();
        for (c, which) in parts(&b, &own, true) {
            let cs = chosen(&cs, &which);
            let which: Vec<usize> = which.iter().map(|i| group[*i]).collect();
            placed.extend(one(&c, &own.with(&cs), &which)?);
        }
        let straight = (!needs_motion(&placed, &own)).then(|| exact(&placed, &own));
        out.extend(match straight {
            Some(Err(refusal)) if !next_to_exact(&refusal) => return Err(refusal),
            Some(Ok(straight)) => straight,
            _ => placed,
        });
    }
    Ok(out)
}

pub(super) fn solve(
    bodies: &BTreeMap<Body, Placement>,
    mated: &Mated,
) -> Result<BTreeMap<Body, Placement>, MateRefusal> {
    grouped(bodies, mated, |b, own, _| {
        numeric(b, own).map_err(|r| if mated.explain { explained(b, own, r) } else { r })
    })
}
/// `bodies`, where the mates hold, with what the bounded tier solves as near as its numbers come.
pub(super) fn refined(bodies: &BTreeMap<Body, Placement>, mated: &Mated) -> Option<BTreeMap<Body, Placement>> {
    let finer = grouped(bodies, mated, |b, own, _| {
        let mut poses = b.clone();
        own.ties.spread(&mut poses);
        Ok(relax(b, poses, own).unwrap_or_else(|_| b.clone()))
    });
    finer.ok().filter(|finer| holds(finer, mated))
}
/// Movers whose mates bear on nothing else, and what was found of them.
struct Found {
    bodies: BTreeMap<Body, Placement>,
    constraints: Vec<Constraint>,
    ties: Ties,
    frames: BTreeSet<Body>,
    /// Whether the group they are in is solved in the bounded tier.
    bounded: bool,
    freedoms: (usize, Vec<FreeMotion>),
    proofs: Option<Vec<BoundedProof>>,
}

/// What the last status found, by the movers it was found of: those that share no mate with
/// the others, and apart what hangs from two sides on a body held whole, as every machine on
/// one bed does. Nothing outside bears on their freedoms or their proofs, so where the poses
/// and mates are as they were the answers are too: an edit pays for the mechanism it changes,
/// not for the assembly.
#[derive(Default)]
pub(crate) struct Groups(BTreeMap<Vec<Body>, Found>);

/// The groups of `bodies`, each with its sides, whose freedoms `groups` then holds.
fn counted(
    bodies: &BTreeMap<Body, Placement>,
    mated: &Mated,
    groups: &mut Groups,
) -> Result<Vec<Vec<Vec<Body>>>, MateRefusal> {
    let mut order: Vec<Vec<Vec<Body>>> = Vec::new();
    for (b, group) in parts(bodies, mated, false) {
        let cs = chosen(mated.constraints, &group);
        let own = mated.with(&cs);
        let bounded = needs_motion(&b, &own);
        let mut sides = Vec::new();
        for (b, which) in parts(&b, &own, true) {
            let constraints = chosen(&cs, &which);
            let read: BTreeSet<&Body> = constraints.iter().flat_map(reads).collect();
            let ties = mated.ties.0.iter().filter(|(part, _)| read.contains(part));
            let ties = Ties(ties.map(|(part, tie)| (part.clone(), tie.clone())).collect());
            let frames: BTreeSet<Body> = mated.frames.iter().filter(|f| b.contains_key(*f)).cloned().collect();
            let name: Vec<Body> = b.keys().cloned().collect();
            sides.push(name.clone());
            let same = |f: &Found| {
                f.bounded == bounded
                    && f.bodies == b
                    && f.constraints == constraints
                    && f.ties == ties
                    && f.frames == frames
            };
            if groups.0.get(&name).is_some_and(same) {
                continue;
            }
            let own = Mated { constraints: &constraints, ties: &ties, frames: &frames, ..*mated };
            let exact = (!bounded).then(|| solver::freedoms_exact(&b, &constraints, &frames));
            let freedoms = match exact {
                Some(Err(refusal)) if !next_to_exact(&refusal) => return Err(refusal),
                Some(Ok(freedoms)) => freedoms,
                _ => freedoms_bounded(&b, &own)?,
            };
            groups.0.insert(name, Found { bodies: b, constraints, ties, frames, bounded, freedoms, proofs: None });
        }
        order.push(sides);
    }
    let named: BTreeSet<&Vec<Body>> = order.iter().flatten().collect();
    groups.0.retain(|name, _| named.contains(name));
    Ok(order)
}

/// Refuses `bodies` where the freedoms the mates leave cannot be told.
pub(super) fn countable(
    bodies: &BTreeMap<Body, Placement>,
    mated: &Mated,
    groups: &mut Groups,
) -> Result<(), MateRefusal> {
    counted(bodies, mated, groups).map(drop)
}

/// The freedoms of `bodies` alone, how many and which.
#[cfg(test)]
pub(super) fn freedoms(
    bodies: &BTreeMap<Body, Placement>,
    mated: &Mated,
) -> Result<(usize, Vec<FreeMotion>), MateRefusal> {
    let mut groups = Groups::default();
    let mut free = Vec::new();
    let mut count = 0;
    for name in counted(bodies, mated, &mut groups)?.iter().flatten() {
        count += groups.0[name].freedoms.0;
        free.extend(groups.0[name].freedoms.1.iter().cloned());
    }
    free.sort_by_cached_key(|f| f.path.clone().unwrap_or_else(|| f.component.into()));
    Ok((count, free))
}

/// The freedoms of `bodies`, how many and which, and the bounded mates' proofs. Refuses where a mate
/// does not hold.
pub(super) fn status(
    bodies: &BTreeMap<Body, Placement>,
    mated: &Mated,
    groups: &mut Groups,
) -> Result<(usize, Vec<FreeMotion>, Vec<BoundedProof>), MateRefusal> {
    let order = counted(bodies, mated, groups)?;
    let (mut count, mut free, mut proofs) = (0, Vec::new(), Vec::new());
    for sides in &order {
        // By mate over the whole group: the one that holds a body whole is on all its sides.
        let mut proven: BTreeMap<String, BoundedProof> = BTreeMap::new();
        for name in sides {
            let f = groups.0.get_mut(name).expect("found above");
            if f.proofs.is_none() {
                let own = Mated { constraints: &f.constraints, ties: &f.ties, frames: &f.frames, ..*mated };
                f.proofs = Some(checked(&f.bodies, &own, f.bounded)?);
            }
            count += f.freedoms.0;
            free.extend(f.freedoms.1.iter().cloned());
            proven.extend(f.proofs.iter().flatten().map(|p| (p.mate.clone(), p.clone())));
        }
        proofs.extend(proven.into_values());
    }
    free.sort_by_cached_key(|f| f.path.clone().unwrap_or_else(|| f.component.into()));
    Ok((count, free, proofs))
}

/// Proves that the mates hold at `bodies`, without asking for freedoms: a mechanism
/// passes places, such as a dead centre, where those cannot be counted.
pub(super) fn proved(bodies: &BTreeMap<Body, Placement>, mated: &Mated) -> Result<(), MateRefusal> {
    for (b, which) in parts(bodies, mated, false) {
        let cs = chosen(mated.constraints, &which);
        let own = mated.with(&cs);
        checked(&b, &own, needs_motion(&b, &own))?;
    }
    Ok(())
}

/// The movers a wish for `body` can bear on, with the mates between them. Everything else is
/// solved the same with the wish or without it.
pub(super) fn around(
    bodies: &BTreeMap<Body, Placement>,
    mated: &Mated,
    body: &Body,
) -> (BTreeMap<Body, Placement>, Vec<Constraint>) {
    let apart = !needs_motion(bodies, mated);
    let part = parts(bodies, mated, apart).into_iter().find(|(b, _)| b.contains_key(body));
    part.map(|(b, which)| (b, chosen(mated.constraints, &which))).unwrap_or_default()
}
fn sure_rank(rows: &[sparse::Row], bodies: usize) -> Option<usize> {
    let scaled: Vec<sparse::Row> = rows
        .iter()
        .filter_map(|r| {
            let scale = r.iter().fold(0.0_f64, |m, (_, v)| m.max(v.abs()));
            (scale > 1e-7).then(|| r.iter().map(|(c, v)| (*c, v / scale)).collect())
        })
        .collect();
    sparse::sure_rank(&scaled, bodies, [1e-9, 1e-6])
}
fn freedoms_bounded(
    bodies: &BTreeMap<Body, Placement>,
    mated: &Mated,
) -> Result<(usize, Vec<FreeMotion>), MateRefusal> {
    let j = jacobian(bodies, mated, true);
    let cs = mated.constraints;
    if j.iter().flatten().any(|(_, v)| !v.is_finite()) {
        return Err(refused(cs, RefusalCode::UncertainRank, "the constraint Jacobian is singular or nonfinite"));
    }
    let Some(rank) = sure_rank(&j, bodies.len()) else {
        return Err(refused(cs, RefusalCode::UncertainRank, "the constraint rank is uncertain near a singular pose"));
    };
    let moving: BTreeSet<usize> = j.iter().flatten().filter(|(_, v)| v.abs() >= 1e-7).map(|(c, _)| *c).collect();
    let free = solver::free_motions(bodies, mated.frames, |column| !moving.contains(&column));
    Ok((bodies.len() * 6 - rank - solver::unseen(&j, bodies, mated.frames, 1e-6), free))
}

pub(super) fn rational_direction(rotation: DQuat, normal: [i8; 3]) -> [num_rational::BigRational; 3] {
    use num_rational::BigRational;
    let [x, y, z, w] = rotation.to_array().map(|v| solver::exact(v).expect("finite placement"));
    let one = BigRational::from_integer(1.into());
    let two = BigRational::from_integer(2.into());
    let norm = &x * &x + &y * &y + &z * &z + &w * &w;
    let m = [
        [
            one.clone() - &two * (&y * &y + &z * &z) / &norm,
            &two * (&x * &y - &z * &w) / &norm,
            &two * (&x * &z + &y * &w) / &norm,
        ],
        [
            &two * (&x * &y + &z * &w) / &norm,
            one.clone() - &two * (&x * &x + &z * &z) / &norm,
            &two * (&y * &z - &x * &w) / &norm,
        ],
        [
            &two * (&x * &z - &y * &w) / &norm,
            &two * (&y * &z + &x * &w) / &norm,
            one - &two * (&x * &x + &y * &y) / &norm,
        ],
    ];
    m.map(|row| row.into_iter().zip(normal).map(|(x, n)| x * BigRational::from_integer(n.into())).sum())
}

pub(super) fn measure_gap(
    a: &LocalPlane,
    b: &LocalPlane,
    poses: &[Placement; 2],
) -> Result<(f64, f64, f64), MateRefusal> {
    let [p, q] = poses.each_ref().map(Pose::of);
    let (n, o) = plane::<Interval>(&p, a);
    let (m, _) = plane::<Interval>(&q, b);
    if cross(n, m).into_iter().any(|x| !x.finite() || x.abs_max() > RAD / 4.0) {
        return Err(MateRefusal::new(
            RefusalCode::NotParallel,
            "supporting planes are not parallel within 1e-9 radians",
        ));
    }
    let local_point = b.normal.map(|k| (num_rational::BigRational::from_integer(k.into()) * &b.offset).into());
    let gap = dot(n, point::<Interval>(&q, &local_point)) - o;
    if !gap.finite() {
        return Err(MateRefusal::new(RefusalCode::Uncertified, "the plane distance has no finite enclosure"));
    }
    Ok((gap.middle(), gap.lo, gap.hi))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mates::solver::{freedoms, solve};
    use crate::path::{ComponentId, Step};
    fn certificates(at: &BTreeMap<Body, Placement>, cs: &[Constraint]) -> Result<Vec<BoundedProof>, MateRefusal> {
        super::status(at, &Mated::free(cs), &mut Groups::default()).map(|(_, _, proofs)| proofs)
    }
    fn body(i: u32) -> Body {
        crate::path::OccurrencePath(vec![Step::component(ComponentId(i))])
    }
    fn q(v: i64) -> Fraction {
        num_rational::BigRational::from_integer(v.into()).into()
    }
    fn p() -> LocalPoint {
        [q(0), q(0), q(0)]
    }
    fn poses() -> BTreeMap<Body, Placement> {
        BTreeMap::from([(body(1), Placement::IDENTITY), (body(2), Placement::IDENTITY)])
    }
    fn origin() -> Constraint {
        Constraint::Origin { mate: "O".into(), body: body(1), axes: true, at: Placement::IDENTITY }
    }
    fn angle(degrees: f64) -> Constraint {
        Constraint::Motion {
            mate: "Angle".into(),
            relation: Box::new(Relation::Angle {
                a: body(1),
                b: body(2),
                reference: body(1),
                directions: [[1, 0, 0], [1, 0, 0], [0, 0, 1]],
                min: degrees,
                max: degrees,
                limit: false,
            }),
        }
    }
    #[test]
    fn signed_angle_and_antipodal_slot_axis_solve_together() {
        let mut at = poses();
        at.get_mut(&body(2)).unwrap().translation = DVec3::new(40.0, 7.0, 30.0);
        let cs = [
            origin(),
            angle(30.0),
            Constraint::Slot {
                mate: "SL".into(),
                a: body(1),
                b: body(2),
                slot: solver::LocalSlot { depth: [0, 0, -1], ends: [[q(10), q(0), q(0)], [q(30), q(0), q(0)]] },
                axis: LocalAxis { direction: [0, 0, 1], through: p() },
                sign: 1,
                mode: SlotMode::Free,
            },
        ];
        let out = solve(&at, &cs).unwrap();
        certificates(&out, &cs).unwrap();
        assert!((out[&body(2)].rotation * DVec3::Z + DVec3::Z).length() < 1e-10);
        let mut locked = cs.to_vec();
        locked.push(Constraint::Turn { mate: "SL".into(), a: body(1), b: body(2), relative: out[&body(2)].rotation });
        assert_eq!(solve(&out, &locked).unwrap(), out);
        solve(&at, &locked).unwrap();
    }

    #[test]
    fn signed_angles_have_labelled_outward_bounds() {
        for degrees in [-180.0, -120.0, -30.0, 0.0, 30.0, 90.0, 120.0, 180.0] {
            let cs = [origin(), angle(degrees)];
            let out = solve(&poses(), &cs).unwrap();
            let n = out[&body(2)].rotation * DVec3::X;
            assert!(
                (libm::atan2(n.y, n.x).to_degrees() - degrees).abs() < 1e-7
                    || (degrees.abs() == 180.0 && (libm::atan2(n.y, n.x).to_degrees().abs() - 180.0).abs() < 1e-7),
                "{degrees}: {n:?}"
            );
            let proof = certificates(&out, &cs).unwrap();
            assert_eq!(proof[0].certainty, "bounded");
            assert!(proof.iter().all(|p| p.residual_mm <= p.bound_mm && p.residual_angle <= p.bound_angle));
            assert_eq!(freedoms(&out, &cs).unwrap().0, 5);
            assert_eq!(out, solve(&out, &cs).unwrap());
        }
    }
    #[test]
    fn limits_snap_to_the_nearest_stop_and_leave_the_turn_free() {
        for (start, min, max, target) in [
            (-90.0_f64, -30.0, 45.0, -30.0_f64),
            (90.0, -30.0, 45.0, 45.0),
            (10.0, -30.0, 45.0, 10.0),
            (180.0, 90.0, 180.0, 180.0),
            (-180.0, -180.0, -90.0, -180.0),
            (170.0, -180.0, -90.0, -180.0),
            (-170.0, 90.0, 180.0, 180.0),
        ] {
            let mut at = poses();
            at.get_mut(&body(2)).unwrap().rotation = DQuat::from_rotation_z(start.to_radians());
            let c = Constraint::Motion {
                mate: "Limit".into(),
                relation: Box::new(Relation::Angle {
                    a: body(1),
                    b: body(2),
                    reference: body(1),
                    directions: [[1, 0, 0], [1, 0, 0], [0, 0, 1]],
                    min,
                    max,
                    limit: true,
                }),
            };
            let cs = [origin(), c];
            let out = solve(&at, &cs).unwrap();
            let n = out[&body(2)].rotation * DVec3::X;
            assert!((libm::atan2(n.y, n.x).to_degrees().abs() - target.abs()).abs() < 1e-7);
            assert_eq!(freedoms(&out, &cs).unwrap().0, 6);
        }
    }
    #[test]
    fn a_reference_parallel_to_a_direction_is_refused_by_name() {
        let c = Constraint::Motion {
            mate: "bad reference".into(),
            relation: Box::new(Relation::Angle {
                a: body(1),
                b: body(2),
                reference: body(1),
                directions: [[0, 0, 1], [1, 0, 0], [0, 0, 1]],
                min: -30.0,
                max: 30.0,
                limit: true,
            }),
        };
        let error = solve(&poses(), &[origin(), c]).unwrap_err();
        assert_eq!(error.code, RefusalCode::Uncertified);
        assert!(error.mates.contains(&"bad reference".into()));
    }
    #[test]
    fn zero_distances_keep_rank_for_local_and_enclosed_supports() {
        use super::super::{
            bodies::Rule,
            command::{Local, Read},
            given::Enclosed,
        };
        use soliddraft_kernel_api::{EnclosedSupport, ExactRational, SupportBounds};
        let enclosed = |n: i8| {
            let v = ExactRational { numerator: n.to_string(), denominator: "1".into() };
            SupportBounds { lo: v.clone(), hi: v }
        };
        let mut observed = Vec::new();
        for native in [false, true] {
            for axes in [false, true] {
                for distance in [0.0, 1e-8, 10.0] {
                    let mut at = poses();
                    at.get_mut(&body(2)).unwrap().translation.x = distance;
                    let relation = if native {
                        let reads = [1, 2].map(|i| Read {
                            body: body(i),
                            radius: None,
                            slope: None,
                            local: Local::Native(Box::new(Enclosed::from(&if axes {
                                EnclosedSupport::Axis {
                                    direction: [0, 0, 1].map(enclosed),
                                    through: [0, 0, 0].map(enclosed),
                                    radius_squared: None,
                                    outward: None,
                                    slope: None,
                                }
                            } else {
                                EnclosedSupport::Point {
                                    at: [0, 0, 0].map(enclosed),
                                    radius_squared: None,
                                    outward: None,
                                }
                            }))),
                        });
                        Relation::Native {
                            reads: reads.to_vec().into(),
                            rule: Box::new(Rule::Parallel { sign: 1, distance: Some(distance), coincident: false }),
                        }
                    } else {
                        let end = if axes {
                            DistanceEntity::Axis(LocalAxis { direction: [0, 0, 1], through: p() })
                        } else {
                            DistanceEntity::Point(p())
                        };
                        Relation::Separation {
                            a: body(1),
                            b: body(2),
                            ends: Box::new([end.clone(), end]),
                            distance: solver::exact(distance).unwrap().into(),
                            parallel: axes.then_some(1),
                        }
                    };
                    let cs = [
                        origin(),
                        Constraint::Turn {
                            mate: "Orientation".into(),
                            a: body(1),
                            b: body(2),
                            relative: DQuat::IDENTITY,
                        },
                        Constraint::Motion { mate: "D".into(), relation: Box::new(relation) },
                    ];
                    certificates(&at, &cs).unwrap();
                    let dof = freedoms(&at, &cs).unwrap().0;
                    let expected = if distance > 0.0 { 2 } else { usize::from(axes) };
                    observed.push((native, axes, distance, dof, expected));
                }
            }
        }
        assert!(observed.iter().all(|(_, _, _, actual, expected)| actual == expected), "{observed:?}");
    }

    #[test]
    fn point_distance_is_euclidean_and_certified() {
        let mut at = poses();
        at.get_mut(&body(2)).unwrap().translation = DVec3::new(3.0, 4.0, 0.0);
        let cs = [
            origin(),
            Constraint::Motion {
                mate: "D".into(),
                relation: Box::new(Relation::Separation {
                    a: body(1),
                    b: body(2),
                    ends: Box::new([DistanceEntity::Point(p()), DistanceEntity::Point(p())]),
                    distance: q(10),
                    parallel: None,
                }),
            },
        ];
        let out = solve(&at, &cs).unwrap();
        assert!((out[&body(2)].translation.length() - 10.0).abs() < MM);
        assert_eq!(freedoms(&out, &cs).unwrap().0, 5);
    }
    #[test]
    fn independent_exact_group_keeps_the_old_answer() {
        let mut at = poses();
        at.insert(body(3), Placement::new(DQuat::IDENTITY, DVec3::new(0.0, 0.0, 17.0)));
        let exact = Constraint::Origin { mate: "exact".into(), body: body(3), axes: true, at: at[&body(3)] };
        let cs = [origin(), angle(30.0), exact.clone()];
        let out = solve(&at, &cs).unwrap();
        let baseline = solver::solve_exact(&BTreeMap::from([(body(3), at[&body(3)])]), &[exact], true).unwrap();
        assert_eq!(out[&body(3)], baseline[&body(3)]);
        assert!(certificates(&out, &cs).unwrap().iter().all(|p| p.mate != "exact"));
    }
    #[test]
    fn internal_tangent_radius_subtraction_keeps_its_exact_target() {
        let whole = |v: i64| num_rational::BigRational::from_integer(v.into());
        let large = whole(1_000_000_000_000);
        let radius = &large + whole(1) / whole(3);
        let rounded_gap = solver::nearest(&radius) - solver::nearest(&large);
        let distance = Fraction::from(radius - large);
        let c = Constraint::Motion {
            mate: "T".into(),
            relation: Box::new(Relation::Separation {
                a: body(1),
                b: body(2),
                ends: Box::new([DistanceEntity::Point(p()), DistanceEntity::Point(p())]),
                distance: distance.clone(),
                parallel: None,
            }),
        };
        let cs = [origin(), c];
        let mut at = poses();
        at.get_mut(&body(2)).unwrap().translation = DVec3::X * rounded_gap;
        assert_eq!(certificates(&at, &cs).unwrap_err().code, RefusalCode::Uncertified);
        at.get_mut(&body(2)).unwrap().translation = DVec3::X * solver::nearest(&distance);
        certificates(&at, &cs).unwrap();
    }
    #[test]
    fn certificate_rejects_a_rounded_claim() {
        let cs = [origin(), angle(30.0)];
        let mut out = solve(&poses(), &cs).unwrap();
        out.get_mut(&body(2)).unwrap().rotation = DQuat::from_rotation_z(30.0001_f64.to_radians());
        assert_eq!(certificates(&out, &cs).unwrap_err().code, RefusalCode::Uncertified);
    }
}

#[cfg(test)]
mod family_tests {
    use super::*;
    use crate::mates::solver::{freedoms, solve};
    use crate::path::{ComponentId, OccurrencePath, Step};
    fn certificates(at: &BTreeMap<Body, Placement>, cs: &[Constraint]) -> Result<Vec<BoundedProof>, MateRefusal> {
        super::status(at, &Mated::free(cs), &mut Groups::default()).map(|(_, _, proofs)| proofs)
    }
    use num_rational::BigRational;
    fn body(i: u32) -> Body {
        OccurrencePath(vec![Step::component(ComponentId(i))])
    }
    fn q(i: i64) -> Fraction {
        BigRational::from_integer(i.into()).into()
    }
    fn quarter() -> Fraction {
        BigRational::new(1.into(), 4.into()).into()
    }
    fn p(x: i64, y: i64, z: i64) -> LocalPoint {
        [q(x), q(y), q(z)]
    }
    fn plane(n: [i8; 3], o: i64) -> LocalPlane {
        LocalPlane { normal: n, offset: q(o) }
    }
    fn axis(n: [i8; 3]) -> LocalAxis {
        LocalAxis { direction: n, through: p(0, 0, 0) }
    }
    fn parallel(name: &str, along: Option<Along>) -> Constraint {
        Constraint::Parallel {
            mate: name.into(),
            a: body(1),
            b: body(2),
            plane_a: plane([0, 0, 1], 0),
            plane_b: plane([0, 0, 1], 0),
            sign: 1,
            along,
        }
    }
    fn check(name: &str, mut cs: Vec<Constraint>) {
        let frame = Placement::new(DQuat::from_xyzw(1.0, 2.0, 3.0, 4.0).normalize(), DVec3::new(13.0, -8.0, 5.0));
        let at = BTreeMap::from([
            (body(1), frame),
            (body(2), frame.compose(&Placement::new(DQuat::IDENTITY, DVec3::new(3.0, 4.0, 9.0)))),
            (body(3), frame.compose(&Placement::new(DQuat::IDENTITY, DVec3::new(-10.0, 0.0, 0.0)))),
        ]);
        cs.insert(0, Constraint::Origin { mate: "O".into(), body: body(1), axes: true, at: frame });
        let out = solve(&at, &cs).unwrap_or_else(|e| panic!("{name}: {e}"));
        let proof = certificates(&out, &cs).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(proof.iter().any(|p| p.mate == name), "{name}: {proof:?}");
        freedoms(&out, &cs).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(out, solve(&out, &cs).unwrap(), "{name}: warm start changed a certified pose");
        // The rates a residual carries are the slopes of its values.
        let none = Mated::free(&cs);
        let laid = Laid::new(at.keys(), &none);
        for (poses, rank) in [(&at, false), (&out, true)] {
            let at = laid.placed(poses);
            for (c, reads) in cs.iter().zip(&laid.reads) {
                for (_, mover) in reads {
                    let moving = Moving { laid: &laid, reads, at: &at, mover: *mover };
                    let (carried, slopes) = (moving.carried(c, rank), moving.stepped(c, rank));
                    assert_eq!(carried.len(), slopes.len(), "{name}");
                    for (rates, slopes) in carried.iter().zip(slopes) {
                        let off = rates.iter().zip(slopes).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max);
                        // Where a residual takes the nearest of several edges its slopes are rough.
                        assert!(off < 1e-3, "{name}: {rates:?} against {slopes:?}");
                    }
                }
            }
        }
    }
    /// A Width measures from the groove face it names first, whichever way that face looks: the exact
    /// solver and the bounded one put the tab in one place.
    #[test]
    fn a_width_is_the_same_square_to_the_axes_and_turned() {
        let turned = Placement::new(DQuat::from_xyzw(1.0, 2.0, 3.0, 4.0).normalize(), DVec3::new(13.0, -8.0, 5.0));
        // The groove from z = 0 to 20 with its normals in or out, and its faces in either order.
        let faces = |out: i64| [plane([0, 0, out as i8], 0), plane([0, 0, -out as i8], -20 * out)];
        for (out, first) in [(1, 0), (1, 1), (-1, 0), (-1, 1)] {
            for flipped in [false, true] {
                for mode in
                    [WidthMode::Gap { distance: 2.0, flipped }, WidthMode::Share { fraction: quarter(), flipped }]
                {
                    let groove = faces(out);
                    let [plane_a, other] = [groove[first].clone(), groove[1 - first].clone()];
                    let along = Along::Width { groove: other, tab: plane([0, 0, -1], -4), mode: mode.clone() };
                    let width = Constraint::Parallel {
                        mate: "width".into(),
                        a: body(1),
                        b: body(2),
                        sign: plane_a.normal[2],
                        plane_a,
                        plane_b: plane([0, 0, 1], 0),
                        along: Some(along),
                    };
                    let z = [Placement::IDENTITY, turned].map(|frame| {
                        let hold = Constraint::Origin { mate: "O".into(), body: body(1), axes: true, at: frame };
                        let near = frame.compose(&Placement::translation(DVec3::new(3.0, 4.0, 9.0)));
                        let out = solve(&BTreeMap::from([(body(1), frame), (body(2), near)]), &[hold, width.clone()]);
                        frame.inverse().compose(&out.unwrap()[&body(2)]).translation.z
                    });
                    // The tab is 4 high, so the play is 16 and a quarter of it 4.
                    let gap = if matches!(mode, WidthMode::Gap { .. }) { 2.0 } else { 4.0 };
                    let wanted = if (first == 0) != flipped { gap } else { 16.0 - gap };
                    assert!(z.iter().all(|z| (z - wanted).abs() < 1e-8), "{out} {first} {mode:?}: {z:?}, not {wanted}");
                }
            }
        }
    }
    #[test]
    fn all_existing_families_solve_in_a_rotated_frame() {
        check("distance", vec![parallel("distance", Some(Along::Distance(5.0)))]);
        check("coincident", vec![parallel("coincident", Some(Along::Distance(0.0)))]);
        check("parallel", vec![parallel("parallel", None)]);
        check(
            "perpendicular",
            vec![Constraint::Perpendicular {
                mate: "perpendicular".into(),
                a: body(1),
                b: body(2),
                plane_a: plane([0, 0, 1], 0),
                plane_b: plane([1, 0, 0], 0),
            }],
        );
        for mode in [
            WidthMode::Free,
            WidthMode::Centered,
            WidthMode::Gap { distance: 2.0, flipped: false },
            WidthMode::Share { fraction: quarter(), flipped: true },
        ] {
            check(
                "width",
                vec![parallel(
                    "width",
                    Some(Along::Width { groove: plane([0, 0, -1], -20), tab: plane([0, 0, -1], -4), mode }),
                )],
            );
        }
        check(
            "lock",
            vec![Constraint::Lock {
                mate: "lock".into(),
                a: body(1),
                b: body(2),
                relative: Placement::new(DQuat::IDENTITY, DVec3::new(0.0, 2.0, 0.0)),
            }],
        );
        let concentric = |name: &str| Constraint::Axes {
            mate: name.into(),
            a: body(1),
            b: body(2),
            axis_a: axis([0, 0, 1]),
            axis_b: axis([0, 0, 1]),
            sign: 1,
            coaxial: true,
        };
        check("concentric", vec![concentric("concentric")]);
        check(
            "locked concentric",
            vec![
                concentric("locked concentric"),
                Constraint::Turn {
                    mate: "locked concentric".into(),
                    a: body(1),
                    b: body(2),
                    relative: DQuat::IDENTITY,
                },
            ],
        );
        for direction in [None, Some([1, 0, 0])] {
            check(
                "tangent",
                vec![Constraint::FromPlane {
                    mate: "tangent".into(),
                    a: body(1),
                    b: body(2),
                    plane: plane([0, 0, 1], 0),
                    point: p(0, 0, 0),
                    direction,
                    gap: q(5),
                    upto: None,
                    says: "tangent".into(),
                }],
            );
        }
        check("hinge", vec![concentric("hinge"), parallel("hinge", Some(Along::Distance(0.0)))]);
        check(
            "point coincident",
            vec![Constraint::Points {
                mate: "point coincident".into(),
                a: body(1),
                b: body(2),
                point_a: p(0, 0, 0),
                point_b: p(0, 0, 0),
            }],
        );
        check(
            "point on axis",
            vec![Constraint::OnAxis {
                mate: "point on axis".into(),
                a: body(1),
                axis: axis([0, 0, 1]),
                b: body(2),
                point: p(0, 0, 0),
            }],
        );
        for ends in [
            Mirrored::Points(p(0, 0, 0), p(0, 0, 0)),
            Mirrored::Axes(axis([0, 0, 1]), axis([0, 0, 1])),
            Mirrored::Planes(plane([0, 0, 1], 0), plane([0, 0, 1], 0)),
        ] {
            check(
                "symmetric",
                vec![Constraint::Symmetric {
                    mate: "symmetric".into(),
                    a: body(1),
                    b: body(2),
                    s: body(3),
                    plane: plane([1, 0, 0], 0),
                    ends,
                    sign: 1,
                }],
            );
        }
        let slide = |i| Slide { body: body(i), direction: [1, 0, 0], offset: q(0), from: None, frame: p(13, -8, 5) };
        check(
            "coupler",
            vec![Constraint::Coupler {
                mate: "coupler".into(),
                a: slide(1),
                b: slide(2),
                ratio: [q(1), q(2)],
                reverse: false,
                offset: q(6),
            }],
        );
        check("limit", vec![parallel("limit", Some(Along::Range(2.0, 5.0)))]);
        check(
            "profile",
            vec![
                parallel("profile", Some(Along::Distance(5.0))),
                Constraint::OnAxis {
                    mate: "profile".into(),
                    a: body(1),
                    axis: axis([0, 0, 1]),
                    b: body(2),
                    point: p(0, 0, 0),
                },
                Constraint::Spin {
                    mate: "profile".into(),
                    a: body(1),
                    b: body(2),
                    normal: [0, 0, 1],
                    edges: Some((vec![DVec3::X, DVec3::Y], vec![DVec3::X, DVec3::Y])),
                },
            ],
        );
        for mode in [
            SlotMode::Free,
            SlotMode::Centre,
            SlotMode::Distance { distance: q(4), flipped: false },
            SlotMode::Share { fraction: quarter(), flipped: true },
        ] {
            check(
                "slot",
                vec![Constraint::Slot {
                    mate: "slot".into(),
                    a: body(1),
                    slot: solver::LocalSlot { depth: [0, 0, 1], ends: [p(-10, 0, 0), p(10, 0, 0)] },
                    b: body(2),
                    axis: axis([0, 0, 1]),
                    sign: 1,
                    mode,
                }],
            );
        }
    }
}

//! Where two placed bodies stand against each other, exactly.
//!
//! A placement is kept in binary64. A lid 12.3 mm up on its box, or a shaft that leans in its hole,
//! is therefore off its seat by the last digits of those numbers: a solid as wide as the seat and
//! 1e-15 mm thick, which is material both share or a gap between them. Neither is meant, and which
//! of the two it is says nothing. The mates themselves are solved to 1e-9 mm and 1e-9 radians.
//!
//! So the pair is looked at from the first body, where a lean they share is gone, and the second is
//! put where the faces that lie on each other to within that allowance do so exactly: planes on one
//! plane, round faces about one axis, cones and rings at one height. It moves by no more than the
//! allowance ([`ALLOWED`] of the largest coordinate), which the check states with its answer. What
//! is then asked of the two solids is answered exactly.

use catallax_numbers::{Decider, Rational, Real, Refusal};
use catallax_shapes::{Isometry, Pose, RPoint3, RVector3, Rotation, Surface, Vector3};
use catallax_topology::{BodyId, Model};
use soliddraft_kernel_api::{KernelError, KernelResult, PlacedBody};

/// How far a placement may be from what is meant by it, as a share of the largest coordinate and in
/// radians: what the mates are solved to.
const ALLOWED: f64 = 1e-9;

/// A flat face's plane, `normal . x = offset`.
#[derive(Clone, PartialEq)]
struct Flat {
    normal: RVector3,
    offset: Rational,
}

/// What a round face is about: a line, and the point on it that says how far along, for a cone's
/// apex or the middle of a ring or a ball. A ball has no line of its own.
#[derive(Clone, PartialEq)]
struct Round {
    axis: Option<RVector3>,
    point: RPoint3,
    held: bool,
}

/// The faces of one body that another can lie on.
#[derive(Default)]
struct Seats {
    flats: Vec<Flat>,
    rounds: Vec<Round>,
}

impl Seats {
    fn of(model: &Model, body: BodyId) -> Seats {
        let mut seats = Seats::default();
        for face in model.faces_of_body(body) {
            let line = |axis: &Vector3, point: &catallax_shapes::Point3, held| {
                Some(Round { axis: Some(axis.as_rational()?), point: point.as_rational()?, held })
            };
            let round = match model.geom().surface(model.face(face).surface) {
                Surface::Plane(plane) => {
                    if let (Some(normal), Some(origin)) = (plane.normal.as_rational(), plane.origin.as_rational()) {
                        let offset = normal.dot(&at(&origin));
                        let flat = Flat { normal, offset };
                        if !seats.flats.contains(&flat) {
                            seats.flats.push(flat);
                        }
                    }
                    None
                }
                Surface::Cylinder(c) => line(&c.axis, &c.origin, false),
                Surface::Cone(c) => line(&c.axis, &c.apex, true),
                Surface::Torus(t) => line(&t.axis, &t.center, true),
                Surface::Sphere(s) => s.center.as_rational().map(|point| Round { axis: None, point, held: true }),
                _ => None,
            };
            if let Some(round) = round.filter(|round| !seats.rounds.contains(round)) {
                seats.rounds.push(round);
            }
        }
        seats
    }

    /// The largest coordinate its faces are given by.
    fn extent(&self) -> f64 {
        let far = |v: &RVector3| [&v.x, &v.y, &v.z].map(|c| c.to_f64_nearest().abs()).into_iter().fold(0.0, f64::max);
        let flats = self.flats.iter().map(|f| f.offset.to_f64_nearest().abs() / length(&f.normal));
        flats.chain(self.rounds.iter().map(|r| far(&at(&r.point)))).fold(0.0, f64::max)
    }
}

/// The way from the origin to a point.
fn at(p: &RPoint3) -> RVector3 {
    p.minus(&RPoint3::origin())
}

fn length(v: &RVector3) -> f64 {
    v.norm_squared().to_f64_nearest().sqrt()
}

/// The number with the fewest digits within `by` of `value`.
fn plain(value: &Rational, by: f64) -> Rational {
    let by = Rational::from_f64_exact(by).unwrap_or_else(Rational::zero);
    let (low, high) = (value - &by, value + &by);
    if low <= Rational::zero() && high >= Rational::zero() {
        return Rational::zero();
    }
    if high < Rational::zero() { -simplest(-high, -low) } else { simplest(low, high) }
}

/// The rational with the smallest denominator from `low` to `high`, both positive: the continued
/// fraction the two share, as far as they share it.
fn simplest(low: Rational, high: Rational) -> Rational {
    let whole = Rational::from_integer(low.floor());
    let next = &whole + &Rational::one();
    if whole == low {
        return whole;
    }
    if next <= high {
        return next;
    }
    // Neither is whole, so what is left of both has a reciprocal.
    let upside = |v: &Rational| (v - &whole).recip().expect("not whole");
    let rest = simplest(upside(&high), upside(&low));
    &whole + &rest.recip().expect("more than one")
}

/// A quaternion, w first.
#[derive(Clone)]
struct Turn([Rational; 4]);

impl Turn {
    fn of(rotation: [f64; 4]) -> KernelResult<Turn> {
        let [x, y, z, w] = rotation.map(exact);
        let turn = Turn([w?, x?, y?, z?]);
        if turn.0.iter().all(Rational::is_zero) {
            return Err(KernelError::InvalidInput("A placement needs a nonzero rotation".into()));
        }
        Ok(turn)
    }

    fn back(&self) -> Turn {
        let [w, x, y, z] = self.0.clone();
        Turn([w, -x, -y, -z])
    }

    /// This turn after `first`.
    fn after(&self, first: &Turn) -> Turn {
        let ([a, b, c, d], [e, f, g, h]) = (&self.0, &first.0);
        let sum = |p: [(&Rational, &Rational, bool); 4]| {
            p.into_iter().fold(Rational::zero(), |sum, (x, y, minus)| if minus { sum - x * y } else { sum + x * y })
        };
        Turn([
            sum([(a, e, false), (b, f, true), (c, g, true), (d, h, true)]),
            sum([(a, f, false), (b, e, false), (c, h, false), (d, g, true)]),
            sum([(a, g, false), (b, h, true), (c, e, false), (d, f, false)]),
            sum([(a, h, false), (b, g, false), (c, f, true), (d, e, false)]),
        ])
    }

    /// The same turn to within the allowance, in the plainest numbers. Quarter and third turns,
    /// and turns about an axis of the body, come out exact.
    fn plain(&self) -> Turn {
        let largest = self.0.iter().max_by(|a, b| a.abs().cmp(&b.abs())).expect("four numbers").clone();
        Turn(self.0.each_ref().map(|v| plain(&(v / &largest), ALLOWED)))
    }

    fn rotation(&self) -> KernelResult<Rotation> {
        let [w, x, y, z] = self.0.clone();
        Rotation::from_quaternion(w, x, y, z).map_err(refused)
    }
}

fn exact(n: f64) -> KernelResult<Rational> {
    Rational::from_f64_exact(n).ok_or_else(|| KernelError::InvalidInput("A placement must be finite".into()))
}

fn refused(r: Refusal) -> KernelError {
    KernelError::QueryFailed { query: "body_relation".into(), code: 0, message: format!("{}: {}", r.code, r.detail) }
}

/// A direction, with its unit vector in binary64: of many pairs few are one line, and that says so.
struct Line {
    exact: RVector3,
    unit: [f64; 3],
}

impl Line {
    fn of(exact: RVector3) -> Line {
        let size = length(&exact);
        let unit = [&exact.x, &exact.y, &exact.z].map(|v| v.to_f64_nearest() / size);
        Line { exact, unit }
    }

    /// Whether the two are one line, turned by no more than the allowance.
    fn along(&self, other: &Line) -> bool {
        let ([a, b, c], [d, e, f]) = (self.unit, other.unit);
        let cross = [b * f - c * e, c * d - a * f, a * e - b * d];
        cross.iter().all(|v| v.abs() < 1e-7)
            && length(&self.exact.cross(&other.exact)) <= 4.0 * ALLOWED * length(&self.exact) * length(&other.exact)
    }
}

/// The directions of the faces, turned.
struct Lines {
    flats: Vec<Line>,
    /// None for a ball.
    rounds: Vec<Option<Line>>,
}

impl Lines {
    fn of(seats: &Seats, turn: &Rotation) -> KernelResult<Lines> {
        let turned = |v: &RVector3| turned(turn, v).map(Line::of);
        Ok(Lines {
            flats: seats.flats.iter().map(|flat| turned(&flat.normal)).collect::<KernelResult<_>>()?,
            rounds: seats
                .rounds
                .iter()
                .map(|r| r.axis.as_ref().map(turned).transpose())
                .collect::<KernelResult<_>>()?,
        })
    }
}

/// A rational vector turned by a rational turn.
fn turned(turn: &Rotation, v: &RVector3) -> KernelResult<RVector3> {
    let turned = turn.apply(&v.to_real());
    turned.as_rational().ok_or_else(|| KernelError::InvalidInput("A placement must be a rotation".into()))
}

/// The turn nearest `turn` that takes `from` exactly onto the line of `to`: the shortest way from one
/// to the other, after a turn about `from` in plain numbers. Where the two lengths have no rational
/// ratio, neither has the turn.
fn onto(turn: &Turn, from: &RVector3, to: &RVector3, dec: &mut Decider) -> KernelResult<Rotation> {
    let aimed = turned(&turn.rotation()?, from)?;
    let to = if aimed.dot(to) < Rational::zero() { to.scaled(&Rational::from_i64(-1)) } else { to.clone() };
    // Half way between them, from the same start: |from||to| + from.to, from x to.
    let lengths = Real::from(&from.norm_squared() * &to.norm_squared()).sqrt();
    let lengths = dec.rational_value(&lengths).map_err(refused)?.map(Real::from).unwrap_or(lengths);
    let cross = from.cross(&to);
    let [x, y, z] = [&cross.x, &cross.y, &cross.z].map(|v| Real::from(v.clone()));
    let mut short = [&lengths + &Real::from(from.dot(&to)), x, y, z];
    if cross.is_zero() && from.dot(&to) < Rational::zero() {
        // The other way round: half a turn about anything square to them.
        let least = [&from.x, &from.y, &from.z].map(Rational::abs);
        let i = (0..3).min_by(|a, b| least[*a].cmp(&least[*b])).expect("three numbers");
        let unit = |k: usize| if i == k { Rational::one() } else { Rational::zero() };
        let square = from.cross(&RVector3::new(unit(0), unit(1), unit(2)));
        short = [Real::zero(), square.x.into(), square.y.into(), square.z.into()];
    }
    // What is left of the turn is about `from`: s + k from.
    let near = short.each_ref().map(|v| Rational::from_f64_exact(v.to_f64()).unwrap_or_else(Rational::zero));
    let rest = Turn(near).back().after(turn);
    let [s, x, y, z] = rest.0;
    let k = &RVector3::new(x, y, z).dot(from) / &from.norm_squared();
    let size = length(from);
    let about = if s.abs().to_f64_nearest() >= k.abs().to_f64_nearest() * size {
        [Rational::one(), plain(&(&k / &s), ALLOWED / size)]
    } else {
        [plain(&(&s / &k), ALLOWED * size), Rational::one()]
    };
    let [s, k] = about.map(Real::from);
    let v = from.to_real().scaled(&k);
    let [a, b, c, d] = short;
    let w = &(&(&a * &s) - &(&b * &v.x)) - &(&(&c * &v.y) + &(&d * &v.z));
    let x = &(&(&a * &v.x) + &(&b * &s)) + &(&(&c * &v.z) - &(&d * &v.y));
    let y = &(&(&a * &v.y) - &(&b * &v.z)) + &(&(&c * &s) + &(&d * &v.x));
    let z = &(&(&a * &v.z) + &(&b * &v.y)) - &(&(&c * &v.x) - &(&d * &s));
    Rotation::from_real_quaternion(w, x, y, z, dec).map_err(refused)
}

/// The second body's translation as the seats fix it, one direction after the other.
struct Shift {
    by: Vector3,
    /// Directions it may not move in any more, square to each other.
    fixed: Vec<RVector3>,
    /// How far it may still be moved.
    left: f64,
}

impl Shift {
    /// Has `direction . by` be `value`, when that takes no more than is allowed and moves nothing
    /// that is fixed.
    fn hold(&mut self, direction: &RVector3, value: &Real) {
        let mut free = direction.clone();
        for f in &self.fixed {
            free = free.minus(&f.scaled(&(&free.dot(f) / &f.norm_squared())));
        }
        if free.is_zero() {
            return;
        }
        let off = value - &self.by.dot(&direction.to_real());
        let far = off.to_f64().abs() / length(&free);
        if far > self.left {
            return;
        }
        self.left -= far;
        let norm = Real::from(free.norm_squared());
        self.by = self.by.plus(&free.to_real().scaled(&(&off / &norm)));
        self.fixed.push(free);
    }
}

/// The exact motion of the second body as the first one sees it.
pub(super) fn seated(
    model: &Model,
    bodies: [BodyId; 2],
    placed: [PlacedBody; 2],
    dec: &mut Decider,
) -> KernelResult<Isometry> {
    let [a, b] = placed;
    let first = Turn::of(a.rotation)?;
    let turn = first.back().after(&Turn::of(b.rotation)?).plain();
    let way = |i: usize| Ok::<_, KernelError>(exact(b.translation[i])? - exact(a.translation[i])?);
    let way = turned(&first.back().rotation()?, &RVector3::new(way(0)?, way(1)?, way(2)?))?;
    let [on, by] = bodies.map(|body| Seats::of(model, body));
    let extent = [on.extent(), by.extent(), length(&way)].into_iter().fold(1.0, f64::max);
    let allowed = ALLOWED * extent;
    let way = RVector3::new(plain(&way.x, allowed), plain(&way.y, allowed), plain(&way.z, allowed));

    let mut rotation = turn.rotation()?;
    let (here, there) = (Lines::of(&on, &Rotation::identity())?, Lines::of(&by, &rotation)?);
    let near = 8.0 * allowed;

    // The planes and the lines that are one, as near as the placement says.
    let mut lie: Vec<(&RVector3, &RVector3)> = Vec::new();
    for (p, to) in on.flats.iter().zip(&here.flats) {
        for (q, from) in by.flats.iter().zip(&there.flats).filter(|(_, from)| to.along(from)) {
            // A point of the second plane, against the first.
            let foot = from.exact.scaled(&(&q.offset / &q.normal.norm_squared())).plus(&way);
            let off = (&foot.dot(&p.normal) - &p.offset).to_f64_nearest().abs();
            if off <= near * length(&p.normal) {
                lie.push((&q.normal, &p.normal));
            }
        }
    }
    for (p, to) in on.rounds.iter().zip(&here.rounds) {
        for (q, from) in by.rounds.iter().zip(&there.rounds) {
            if let (Some(axis), Some(other), Some(to), Some(from)) = (&p.axis, &q.axis, to, from)
                && to.along(from)
            {
                let off = turned(&rotation, &at(&q.point))?.plus(&way).minus(&at(&p.point));
                if length(&off.cross(axis)) <= near * length(axis) {
                    lie.push((other, axis));
                }
            }
        }
    }
    let square = |rotation: &Rotation, (from, to): &(&RVector3, &RVector3)| {
        let cross = rotation.apply(&from.to_real()).cross(&to.to_real());
        cross.as_rational().is_some_and(|cross| cross.is_zero())
    };
    if let Some((from, to)) = lie.iter().find(|pair| !square(&rotation, pair)) {
        rotation = onto(&turn, from, to, dec)?;
    }

    let mut shift = Shift { by: way.to_real(), fixed: Vec::new(), left: near };
    let parallel = |from: &RVector3, to: &RVector3, dec: &mut Decider| -> KernelResult<bool> {
        let cross = rotation.apply_real(&from.to_real()).cross(&to.to_real());
        let same = |v: &Real, dec: &mut Decider| match dec.sign(v) {
            catallax_numbers::Outcome::ProvenCoincident(_) => true,
            _ => v.rational_ref().is_some_and(Rational::is_zero),
        };
        Ok([&cross.x, &cross.y, &cross.z].into_iter().all(|v| same(v, dec)))
    };
    let origin = |p: &RPoint3| rotation.apply_real(&at(p).to_real());
    for (p, to) in on.flats.iter().zip(&here.flats) {
        for (q, from) in by.flats.iter().zip(&there.flats) {
            if to.along(from) && parallel(&q.normal, &p.normal, dec)? {
                let foot = q.normal.scaled(&(&q.offset / &q.normal.norm_squared()));
                let foot = rotation.apply_real(&foot.to_real());
                shift.hold(&p.normal, &(&Real::from(p.offset.clone()) - &foot.dot(&p.normal.to_real())));
            }
        }
    }
    for (p, to) in on.rounds.iter().zip(&here.rounds) {
        for (q, from) in by.rounds.iter().zip(&there.rounds) {
            let one_line = to.as_ref().zip(from.as_ref()).is_some_and(|(to, from)| to.along(from));
            if !(one_line || p.held && q.held) {
                continue;
            }
            let off = at(&p.point).to_real().minus(&origin(&q.point));
            let gap = off.minus(&shift.by);
            let units = [[1, 0, 0], [0, 1, 0], [0, 0, 1]].map(|u| {
                let [x, y, z] = u.map(Rational::from_i64);
                RVector3::new(x, y, z)
            });
            let far = gap.norm_squared().to_f64().max(0.0).sqrt();
            if p.held && q.held && far <= near {
                units.iter().for_each(|u| shift.hold(u, &off.dot(&u.to_real())));
            } else if let (true, Some(axis), Some(other)) = (one_line, &p.axis, &q.axis)
                && parallel(other, axis, dec)?
            {
                // Square to the axis they are one line; along it they may be anywhere.
                for u in units.iter().map(|u| u.cross(axis)).filter(|u| !u.is_zero()) {
                    shift.hold(&u, &off.dot(&u.to_real()));
                }
            }
        }
    }
    Pose::new(rotation, shift.by, dec).map(|pose| Isometry::from(&pose)).map_err(refused)
}

#[cfg(test)]
mod tests {
    use super::super::body_relation::operands;
    use super::*;
    use soliddraft_kernel_api::contract;

    type Q = [f64; 4];

    fn unit(q: Q) -> Q {
        let n = q.iter().map(|v| v * v).sum::<f64>().sqrt();
        q.map(|v| v / n)
    }

    /// `p` after `q`, x first, in binary64.
    fn after([a, b, c, d]: Q, [e, f, g, h]: Q) -> Q {
        [
            d * e + a * h + b * g - c * f,
            d * f - a * g + b * h + c * e,
            d * g + a * f - b * e + c * h,
            d * h - a * e - b * f - c * g,
        ]
    }

    fn turned(q: Q, [x, y, z]: [f64; 3]) -> [f64; 3] {
        let [a, b, c, d] = q;
        let [x, y, z, _] = after(after(q, [x, y, z, 0.0]), [-a, -b, -c, d]);
        [x, y, z]
    }

    /// A block on another, 10 mm high, both leaning as `lean` says and the upper one turned on the
    /// lower. Where the lower one sees it is exact, however binary64 has rounded the two.
    #[test]
    fn a_seat_is_exact_however_the_placement_is_rounded() {
        let k = crate::CatallaxKernel::new();
        let body = contract::block(&k);
        let ops = operands(&k, body, body).unwrap();
        let seen = |lean: Q, turn: Q, height: f64| {
            let lean = unit(lean);
            let at = |v| {
                let [x, y, z] = turned(lean, v);
                [x + 0.1, y + 0.2, z + 0.3]
            };
            let a = PlacedBody { body, translation: at([0.0; 3]), rotation: lean };
            let b = PlacedBody { body, translation: at([7.3, 0.0, height]), rotation: after(lean, unit(turn)) };
            seated(&ops.model, ops.bodies, [a, b], &mut Decider::default()).unwrap()
        };
        let (still, spin) = ([0.0, 0.0, 0.0, 1.0], [0.0, 0.0, 0.31, 0.95]);
        for (lean, turn) in
            [(still, still), (still, spin), ([0.34, 0.0, 0.0, 0.94], still), ([0.34, -0.21, 0.6, 0.7], spin)]
        {
            for height in [10.0, 10.0_f64.next_up(), 10.0 - 3e-9] {
                let moved = seen(lean, turn, height);
                assert_eq!(moved.translation.z.as_rational(), Some(Rational::from_i64(10)), "{lean:?} {turn:?}");
                let up =
                    moved.apply_vector(&RVector3::new(Rational::zero(), Rational::zero(), Rational::one()).to_real());
                let flat = |v: &Real| v.as_rational().is_some_and(|v| v.is_zero());
                assert!(flat(&up.x) && flat(&up.y), "{lean:?} {turn:?}");
            }
            // A gap that is meant stays.
            let apart = seen(lean, turn, 10.0001).translation.z.to_f64();
            assert!((apart - 10.0001).abs() < 1e-7, "{apart}");
        }
    }

    /// Where a slanted face's length is no rational number, the turn onto it is still exact.
    #[test]
    fn a_turn_onto_a_slanted_face_is_exact() {
        let mut dec = Decider::default();
        let vector = |x, y, z| RVector3::new(Rational::from_i64(x), Rational::from_i64(y), Rational::from_i64(z));
        let (from, to) = (vector(0, 0, 1), vector(1, 1, 3));
        let half = (3.0 / 11.0_f64.sqrt()).acos() / 2.0;
        let across = std::f64::consts::FRAC_1_SQRT_2 * half.sin();
        let turn = Turn::of([-across, across, 0.0, half.cos()]).unwrap().plain();
        let rotation = onto(&turn, &from, &to, &mut dec).unwrap();
        let cross = rotation.apply_real(&from.to_real()).cross(&to.to_real());
        for v in [&cross.x, &cross.y, &cross.z] {
            assert!(v.to_f64().abs() < 1e-15);
            assert!(matches!(dec.sign(v), catallax_numbers::Outcome::ProvenCoincident(_)), "{v:?}");
        }
        assert!(rotation.apply_real(&from.to_real()).dot(&to.to_real()).to_f64() > 3.3);
    }
}

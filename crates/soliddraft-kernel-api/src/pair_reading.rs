//! What lies between any two measured things: distance, its parts along the axes, the
//! distance between centres and the angle.
//!
//! One method answers every pair, in a part, across the placed parts of an assembly and on
//! a drawing. Each thing is given as samples (triangles, or an edge's segments) with how far
//! they may be from the thing itself, and as the plane, axis, line or circle it lies on when
//! it has one. The samples always give a distance and its error. The carriers sharpen it where
//! their nearest points are shown to lie on the two things. A kernel's exact answer replaces
//! it, once the samples show that answer to be possible.
//!
//! Every number leaves through [`Trust::number`], which knows how well both shapes stand for
//! their things. No other place decides what a number may claim.

use crate::{Certainty, EdgeId, FaceId, Kernel, KernelResult, Measurement, PlacedBody, PointProof, Vec3, VertexId};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// A thing on a body that can be measured.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MeasuredEntity {
    /// A whole trimmed face.
    Face(FaceId),
    /// A whole trimmed edge.
    Edge(EdgeId),
    /// A corner.
    Vertex(VertexId),
}

/// One end of an exact pair request, where its body stands.
#[derive(Clone, Copy, Debug)]
pub struct PlacedEntity {
    /// The body and its placement.
    pub at: PlacedBody,
    /// The thing on it.
    pub entity: MeasuredEntity,
}

/// What a kernel answers exactly between two things. A field is `None` where it has no
/// exact answer, or where the pair has no such quantity.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExactPair {
    /// The shortest distance.
    pub distance: Option<Measurement>,
    /// The query can miss two surfaces that cross, as those of two bodies may. A distance
    /// above zero then counts only when the samples show the things apart.
    pub may_cross: bool,
    /// The distance between centres.
    pub centre: Option<Measurement>,
    /// The acute angle, in degrees.
    pub angle: Option<Measurement>,
}

/// What a thing lies on. Directions are unit vectors.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Form {
    /// A plane.
    Plane {
        /// A point of it.
        point: Vec3,
        /// Its normal.
        normal: Vec3,
    },
    /// A circular cylinder.
    Cylinder {
        /// A point of the axis.
        point: Vec3,
        /// The axis.
        direction: Vec3,
        /// The radius.
        radius: f64,
    },
    /// A circular cone.
    Cone {
        /// The tip.
        apex: Vec3,
        /// The axis.
        direction: Vec3,
    },
    /// A sphere.
    Sphere {
        /// The centre.
        centre: Vec3,
        /// The radius.
        radius: f64,
    },
    /// A straight line.
    Line {
        /// A point of it.
        point: Vec3,
        /// Its direction.
        direction: Vec3,
    },
    /// A circle.
    Circle {
        /// The centre.
        centre: Vec3,
        /// The normal of its plane.
        normal: Vec3,
        /// The radius.
        radius: f64,
    },
    /// A point.
    Point(Vec3),
    /// Anything else.
    Other,
}

/// How well a shape is known to stand for its thing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Trust {
    /// It is within its stated errors: a kernel proved them.
    Proven,
    /// It is expected to be within its stated errors.
    Expected,
    /// It is a picture of the thing, and nothing states how far off it is.
    Drawn,
}

impl Trust {
    /// A number read from shapes trusted this far, between `lo` and `hi`. What is only
    /// expected is an estimate, and one read off a picture claims no error, which a
    /// [`Measurement`] says with equal ends.
    pub fn number(self, value: f64, lo: f64, hi: f64) -> Measurement {
        let (lo, hi) = (lo.min(value), hi.max(value));
        match self {
            Trust::Proven => Measurement { value, lo, hi, certainty: Certainty::Bounded },
            Trust::Expected => Measurement { value, lo, hi, certainty: Certainty::Approximate },
            Trust::Drawn => Measurement { value, lo: value, hi: value, certainty: Certainty::Approximate },
        }
    }
}

/// A thing to measure.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MeasuredShape {
    /// A face's triangles, or an edge's segments and a corner as flattened triangles.
    pub samples: Vec<[Vec3; 3]>,
    /// How far the samples may be from the thing, in millimetres.
    pub within: f64,
    /// How far the thing may be from its form, in millimetres.
    pub tolerance: f64,
    /// Whether those two are proven, expected or not known.
    pub trust: Trust,
    /// What it lies on.
    pub form: Form,
    /// Where it was picked, so a distance that is the same all along is shown there.
    pub near: Option<Vec3>,
}

/// What lies between two things.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PairReading {
    /// The shortest distance, in millimetres.
    pub distance: Measurement,
    /// The two points it was read between.
    pub ends: [Vec3; 2],
    /// The distance along x, y and z between those points.
    pub along: [Measurement; 3],
    /// The distance between the centres, or from one centre, when at least one is round.
    pub centre: Option<Measurement>,
    /// Whether both are round.
    pub both_round: bool,
    /// `centre` is between two lines that are not parallel: the axes, or an axis and a straight
    /// edge, without end. They are nearest where neither thing need be.
    pub askew: bool,
    /// The acute angle in degrees, when both have a direction.
    pub angle: Option<Measurement>,
}

/// A thing as it is measured: its shape where it stands, and where the kernel holds it when
/// one does.
#[derive(Clone)]
pub struct MeasuredThing<'a> {
    /// Its shape, placed.
    pub shape: MeasuredShape,
    /// The kernel and the entity the shape was read from.
    pub source: Option<(&'a dyn Kernel, PlacedEntity)>,
}

impl<'a> MeasuredThing<'a> {
    /// The thing `entity` names, as `kernel` holds it.
    pub fn of(kernel: &'a dyn Kernel, entity: PlacedEntity) -> KernelResult<Self> {
        let shape = kernel.measured_shape(entity.at.body, entity.entity, false)?;
        Ok(Self { shape: shape.placed(entity.at.rotation, entity.at.translation), source: Some((kernel, entity)) })
    }

    /// The same on finer samples, where the kernel can make them.
    fn finer(&self) -> Option<MeasuredShape> {
        let (kernel, entity) = self.source?;
        let shape = kernel.measured_shape(entity.at.body, entity.entity, true).ok()?;
        let near = self.shape.near;
        Some(MeasuredShape { near, ..shape.placed(entity.at.rotation, entity.at.translation) })
    }
}

/// A distance known more closely than this is not worth finer samples.
const CLOSE_MM: f64 = 5e-4;

impl PairReading {
    /// Whether a kernel that holds both things could still settle the distance: their shapes
    /// are proven and leave it open. A kernel has nothing to add to a body it only estimates.
    pub fn is_open(&self) -> bool {
        self.distance.certainty == Certainty::Bounded && self.distance.hi - self.distance.lo > CLOSE_MM
    }
}

/// Reads two things: with the kernel's exact answers when it holds both, on finer samples
/// where those leave the distance open. `None` when one of them has no samples at all.
pub fn read_things(a: &MeasuredThing, b: &MeasuredThing) -> Option<PairReading> {
    let exact = match (a.source, b.source) {
        (Some((ka, pa)), Some((kb, pb))) if std::ptr::addr_eq(ka, kb) => ka.exact_pair(pa, pb).ok(),
        _ => None,
    };
    let reading = read_pair(&a.shape, &b.shape, exact.as_ref())?;
    let width = |r: &PairReading| r.distance.hi - r.distance.lo;
    if width(&reading) <= CLOSE_MM {
        return Some(reading);
    }
    let (fine_a, fine_b) = (a.finer(), b.finer());
    if fine_a.is_none() && fine_b.is_none() {
        return Some(reading);
    }
    let (fine_a, fine_b) = (fine_a.as_ref().unwrap_or(&a.shape), fine_b.as_ref().unwrap_or(&b.shape));
    let finer = read_pair(fine_a, fine_b, exact.as_ref()).unwrap_or(reading.clone());
    Some(if width(&finer) < width(&reading) { finer } else { reading })
}

/// How closely a circular edge is followed.
const ARC_MM: f64 = 1e-5;

/// The spacing of doubles, with room for the few steps a distance takes.
const ROUNDING: f64 = 1e-13;
/// How closely an angle is given, in degrees: less turns nothing on a part a kilometre long.
const TURN_DEG: f64 = 1e-7;
/// Two directions this close, in radians, count as one: mates and files state them no closer,
/// and it moves the end of a metre of shaft by a tenth of a micrometre, less than is shown.
const ALIGNED: f64 = 1e-7;

impl Form {
    fn moved(self, turn: impl Fn(Vec3) -> Vec3, shift: Vec3) -> Form {
        let at = |p: Vec3| turn(p) + shift;
        match self {
            Form::Plane { point, normal } => Form::Plane { point: at(point), normal: turn(normal) },
            Form::Cylinder { point, direction, radius } => {
                Form::Cylinder { point: at(point), direction: turn(direction), radius }
            }
            Form::Cone { apex, direction } => Form::Cone { apex: at(apex), direction: turn(direction) },
            Form::Sphere { centre, radius } => Form::Sphere { centre: at(centre), radius },
            Form::Line { point, direction } => Form::Line { point: at(point), direction: turn(direction) },
            Form::Circle { centre, normal, radius } => {
                Form::Circle { centre: at(centre), normal: turn(normal), radius }
            }
            Form::Point(p) => Form::Point(at(p)),
            Form::Other => Form::Other,
        }
    }

    /// The nearest point of the form to `p`.
    pub fn nearest(self, p: Vec3) -> Option<Vec3> {
        Some(match self {
            Form::Plane { point, normal } => p - normal * (p - point).dot(normal),
            Form::Line { point, direction } => point + direction * (p - point).dot(direction),
            Form::Cylinder { point, direction, radius } => {
                let foot = point + direction * (p - point).dot(direction);
                foot + (p - foot).normalized()? * radius
            }
            Form::Sphere { centre, radius } => centre + (p - centre).normalized()? * radius,
            Form::Circle { centre, normal, radius } => {
                let out = p - centre;
                centre + (out - normal * out.dot(normal)).normalized()? * radius
            }
            Form::Point(at) => at,
            Form::Cone { .. } | Form::Other => return None,
        })
    }

    /// A direction and whether it is a normal rather than an axis.
    fn direction(self) -> Option<(Vec3, bool)> {
        match self {
            Form::Plane { normal, .. } | Form::Circle { normal, .. } => Some((normal, true)),
            Form::Cylinder { direction, .. } | Form::Cone { direction, .. } | Form::Line { direction, .. } => {
                Some((direction, false))
            }
            Form::Sphere { .. } | Form::Point(_) | Form::Other => None,
        }
    }

    /// Whether it has a centre or an axis of its own.
    pub fn is_round(self) -> bool {
        matches!(self, Form::Cylinder { .. } | Form::Cone { .. } | Form::Sphere { .. } | Form::Circle { .. })
    }

    /// The radius of a round thing.
    pub fn radius(self) -> Option<f64> {
        match self {
            Form::Cylinder { radius, .. } | Form::Sphere { radius, .. } | Form::Circle { radius, .. } => Some(radius),
            _ => None,
        }
    }
}

impl PointProof {
    /// The point as a shape to measure from, off by no more than its coordinates are.
    pub fn shape(&self) -> MeasuredShape {
        let wide = self.coordinates.map(|c| (c.hi - c.value).max(c.value - c.lo));
        let tolerance = Vec3::from(wide).length();
        let trust = match self.coordinates.iter().any(|c| c.certainty == Certainty::Approximate) {
            false => Trust::Proven,
            true if tolerance > 0.0 => Trust::Expected,
            true => Trust::Drawn,
        };
        MeasuredShape { tolerance, trust, ..MeasuredShape::point(self.coordinates.map(|c| c.value).into()) }
    }
}

impl MeasuredShape {
    /// A corner or a picked point.
    pub fn point(at: Vec3) -> Self {
        Self {
            samples: vec![[at; 3]],
            within: 0.0,
            tolerance: 0.0,
            trust: Trust::Proven,
            form: Form::Point(at),
            near: Some(at),
        }
    }

    /// A straight edge between two points. `None` when they are one.
    pub fn line(a: Vec3, b: Vec3) -> Option<Self> {
        let form = Form::Line { point: a, direction: (b - a).normalized()? };
        Some(Self { samples: Self::segments(&[a, b]), form, near: None, ..Self::point(a) })
    }

    /// A circular edge about `normal`, from `from` to `to` degrees of the direction `x`,
    /// followed to [`ARC_MM`].
    pub fn arc(centre: Vec3, normal: Vec3, x: Vec3, radius: f64, from: f64, to: f64) -> Self {
        let sweep = (to - from).to_radians();
        let step = 2.0 * (1.0 - (ARC_MM / radius).min(0.5)).acos();
        let count = (sweep.abs() / step).ceil().clamp(4.0, 20_000.0);
        let y = normal.cross(x);
        let points: Vec<_> = (0..=count as u32)
            .map(|i| {
                let turn = from.to_radians() + sweep * f64::from(i) / count;
                centre + (x * turn.cos() + y * turn.sin()) * radius
            })
            .collect();
        Self {
            samples: Self::segments(&points),
            within: radius * (1.0 - (sweep / count / 2.0).cos()) + radius * 1e-14,
            form: Form::Circle { centre, normal, radius },
            near: None,
            ..Self::point(centre)
        }
    }

    /// A run of straight segments, as an edge is sampled.
    pub fn segments(points: &[Vec3]) -> Vec<[Vec3; 3]> {
        points.windows(2).map(|p| [p[0], p[1], p[1]]).collect()
    }

    /// The same shape placed: turned by the quaternion [x, y, z, w], then moved.
    #[must_use]
    pub fn placed(&self, rotation: [f64; 4], translation: [f64; 3]) -> Self {
        let [x, y, z, w] = rotation;
        let length = (x * x + y * y + z * z + w * w).sqrt();
        let (axis, w) = (Vec3::new(x, y, z) * (1.0 / length), w / length);
        let turn = |v: Vec3| {
            let t = axis.cross(v) * 2.0;
            v + t * w + axis.cross(t)
        };
        let shift = Vec3::from(translation);
        let at = |p: Vec3| turn(p) + shift;
        Self {
            samples: self.samples.iter().map(|t| t.map(at)).collect(),
            form: self.form.moved(turn, shift),
            near: self.near.map(at),
            ..*self
        }
    }

    /// How far the farthest of `points` is from the samples. `None` when there are none.
    pub fn farthest(&self, points: &[Vec3]) -> Option<f64> {
        let tree = Tree::new(&self.samples)?;
        let far = |p: &Vec3| Some(Tree::new(&[[*p; 3]])?.nearest(&tree).0);
        points.iter().map(far).try_fold(0.0_f64, |worst, d| Some(worst.max(d?)))
    }

    /// The largest coordinate, which sets how finely doubles tell points apart.
    fn extent(&self) -> f64 {
        self.samples.iter().flatten().fold(0.0, |far, p| far.max(p.length()))
    }

    /// The box around it.
    fn bounds(&self) -> (Vec3, Vec3) {
        let first = self.samples[0][0];
        let corners = self.samples.iter().flatten();
        corners.fold((first, first), |(low, high), p| (each(low, *p, f64::min), each(high, *p, f64::max)))
    }

    /// The diagonal of the box around it.
    fn span(&self) -> f64 {
        let (low, high) = self.bounds();
        low.distance(high)
    }

    /// How far its form's direction may be turned, in radians: what its tolerance allows over
    /// its own size.
    fn turn(&self) -> f64 {
        if self.tolerance == 0.0 || self.form.direction().is_none() {
            return 0.0;
        }
        (2.0 * self.tolerance / self.span()).min(std::f64::consts::FRAC_PI_2)
    }

    /// Where the samples end: the sides of its triangles no other shares, or the open ends of
    /// a run of segments.
    pub fn rim(&self) -> Vec<[Vec3; 2]> {
        let key = |p: Vec3| [p.x, p.y, p.z].map(|c| (c * 1e5).round() as i64);
        let mut met: HashMap<[[i64; 3]; 2], (u32, [Vec3; 2])> = HashMap::new();
        let mut meet = |side: [Vec3; 2]| {
            let mut ends = side.map(key);
            ends.sort_unstable();
            met.entry(ends).or_insert((0, side)).0 += 1;
        };
        for [a, b, c] in &self.samples {
            if b == c {
                meet([*a; 2]);
                meet([*b; 2]);
            } else {
                [[*a, *b], [*b, *c], [*c, *a]]
                    .into_iter()
                    .filter(|side| key(side[0]) != key(side[1]))
                    .for_each(&mut meet);
            }
        }
        met.into_values().filter(|(count, _)| *count == 1).map(|(_, side)| side).collect()
    }

    /// Whether a point of the form lies on the thing itself. The samples may stray from the
    /// thing sideways too, so a point closer to where they end than that is not shown to.
    fn holds(&self, tree: &Tree, p: Vec3, rounding: f64) -> bool {
        let off = self.within + self.tolerance + rounding * 8.0;
        if !tree.reaches(p, off) {
            return false;
        }
        // Flat samples with straight sides end where the thing does, if its own body is exact.
        if self.within + self.tolerance <= rounding {
            return true;
        }
        let rim: Vec<Triangle> = self.rim().into_iter().map(|[a, b]| [a, b, b]).collect();
        Tree::new(&rim).is_none_or(|rim| !rim.reaches(p, off))
    }
}

/// Reads two things, with the kernel's exact answers where it has them. `None` when one of
/// them has no samples at all.
pub fn read_pair(a: &MeasuredShape, b: &MeasuredShape, exact: Option<&ExactPair>) -> Option<PairReading> {
    let (ta, tb) = (Tree::new(&a.samples)?, Tree::new(&b.samples)?);
    let rounding = ROUNDING * (1.0 + a.extent() + b.extent());
    let trust = a.trust.max(b.trust);
    let (sampled, witness) = ta.nearest(&tb);
    // The samples of a body that is not exact stray from its carriers by its tolerance too.
    let tolerance = a.tolerance + b.tolerance + rounding;
    let stray = a.within + b.within + tolerance;
    let (mut lo, mut hi) = ((sampled - stray).max(0.0), sampled + stray);

    // The carriers give the points themselves, where the samples only come near them.
    let size = |c: &Carried| c.ends[0].distance(c.ends[1]);
    let mut carried = carrier_ends(a, b, witness);
    carried.retain(|c| {
        let [p, q] = c.ends;
        (lo - rounding..=hi + rounding).contains(&size(c)) && a.holds(&ta, p, rounding) && b.holds(&tb, q, rounding)
    });
    let least = carried.iter().map(size).fold(f64::INFINITY, f64::min);
    let carried = carried.into_iter().find(|c| size(c) <= least + rounding);
    let ends = carried.as_ref().map_or(witness, |c| c.ends);
    let mut value = sampled;
    if let Some(c) = &carried {
        value = size(c);
        // No distance is longer than the one between a pair of points on the things, and none
        // is shorter than the least between the carriers they lie on.
        hi = hi.min(value + tolerance);
        if c.nearest {
            lo = lo.max(value - tolerance);
        }
    }
    value = if value <= rounding { 0.0 } else { value.clamp(lo.min(value), hi) };

    let settled = exact.and_then(|e| {
        let d = e.distance?;
        let possible = d.lo <= hi + rounding && d.hi >= lo - rounding;
        (possible && (!e.may_cross || lo > 0.0 || d.hi == 0.0)).then_some(d)
    });
    let distance = settled.unwrap_or_else(|| trust.number(value, lo, hi));
    let centre = centre_distance(a, b);

    Some(PairReading {
        distance,
        ends,
        along: along(a, b, ends, distance.value, {
            // How far the distance between these ends may be from the least one.
            let miss = settled.map_or(hi - lo, |d| (ends[0].distance(ends[1]) - d.value).abs() + (d.hi - d.lo));
            (miss, carried.is_some_and(|c| c.nearest), rounding)
        }),
        askew: centre.is_some_and(|c| c.askew),
        centre: centre.map(|Centre { value, error, .. }| {
            let error = error + rounding * 16.0;
            // The kernel takes axes a rounding step off parallel for crossing ones. Its answer
            // counts where it is the same.
            let known = exact.and_then(|e| e.centre).filter(|m| m.lo <= value + error && m.hi >= value - error);
            known.unwrap_or_else(|| trust.number(value, (value - error).max(0.0), value + error))
        }),
        both_round: a.form.is_round() && b.form.is_round(),
        angle: a.form.direction().zip(b.form.direction()).map(|((u, normal), (v, other))| {
            let between = u.cross(v).length().atan2(u.dot(v).abs()).to_degrees();
            let value = if normal == other { between } else { 90.0 - between };
            let error = TURN_DEG + (a.turn() + b.turn()).to_degrees();
            let known = exact.and_then(|e| e.angle).filter(|m| m.lo <= value + error && m.hi >= value - error);
            known.unwrap_or_else(|| trust.number(value, (value - error).max(0.0), value + error))
        }),
    })
}

/// The steps along x, y and z between two ends whose distance is within `miss` of the least
/// one. `nearest` says they are where the two carriers are nearest.
fn along(
    a: &MeasuredShape,
    b: &MeasuredShape,
    ends: [Vec3; 2],
    distance: f64,
    (miss, nearest, rounding): (f64, bool, f64),
) -> [Measurement; 3] {
    let trust = a.trust.max(b.trust);
    let flat = |s: &MeasuredShape| matches!(s.form, Form::Plane { .. });
    // The nearest way to a plane is along its normal. Between things that curve no tighter
    // than r the ends lie within sqrt(2 (d + r) m) sideways of the true ones.
    let (sideways, trust) = if miss <= rounding * 4.0 {
        (miss, trust)
    } else if nearest && (flat(a) || flat(b)) {
        (miss + distance * (a.turn() + b.turn()), trust)
    } else {
        let tight = |s: &MeasuredShape| match s.form {
            Form::Point(_) | Form::Line { .. } => Some(0.0),
            form => form.radius(),
        };
        let size = [a, b].iter().map(|s| tight(s).unwrap_or_else(|| s.span())).fold(distance, f64::max);
        // How a thing without a radius curves is not known, only its size.
        let known = tight(a).is_some() && tight(b).is_some();
        ((2.0 * (size + miss) * miss).sqrt(), if known { trust } else { trust.max(Trust::Expected) })
    };
    let error = sideways + rounding;
    let step = ends[1] - ends[0];
    [step.x, step.y, step.z].map(|v| {
        let v = if v.abs() <= rounding { 0.0 } else { v.abs() };
        trust.number(v, (v - error).max(0.0), v + error)
    })
}

/// What a centre is measured from or to.
enum Core {
    Point(Vec3),
    /// An axis or a straight edge.
    Line(Vec3, Vec3),
    Plane(Vec3, Vec3),
}

/// The distance between two centres.
#[derive(Clone, Copy)]
struct Centre {
    value: f64,
    error: f64,
    /// It is between two lines that are not parallel.
    askew: bool,
}

/// The distance between centres, or from the one centre there is. Two axes are parallel or not
/// by the angle between them and how well each direction is known. Parallel ones are as far
/// apart as the perpendicular gap, give or take the angle over their length. Others are as far
/// apart as the two lines, wherever those are nearest.
fn centre_distance(a: &MeasuredShape, b: &MeasuredShape) -> Option<Centre> {
    if !a.form.is_round() && !b.form.is_round() {
        return None;
    }
    let core = |form: Form| {
        Some(match form {
            Form::Point(p) | Form::Sphere { centre: p, .. } | Form::Circle { centre: p, .. } => Core::Point(p),
            Form::Cylinder { point, direction, .. }
            | Form::Line { point, direction }
            | Form::Cone { apex: point, direction } => Core::Line(point, direction),
            Form::Plane { point, normal } => Core::Plane(point, normal),
            Form::Other => return None,
        })
    };
    // The middle of the stretch of an axis its own thing lies along.
    let middle = |s: &MeasuredShape, o: Vec3, d: Vec3| {
        let along = s.samples.iter().flatten().map(|p| (*p - o).dot(d));
        let (from, to) = along.fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), t| (lo.min(t), hi.max(t)));
        o + d * ((from + to) / 2.0)
    };
    // From one end of either thing to the other: no direction is followed further.
    let [(low_a, high_a), (low_b, high_b)] = [a.bounds(), b.bounds()];
    let reach = each(low_a, low_b, f64::min).distance(each(high_a, high_b, f64::max));
    let (tolerance, turn) = (a.tolerance + b.tolerance, a.turn() + b.turn());
    let straight = |value: f64, turned: f64| Some(Centre { value, error: tolerance + turned * reach, askew: false });
    match (core(a.form)?, core(b.form)?) {
        (Core::Point(p), Core::Point(q)) => straight(p.distance(q), 0.0),
        (Core::Point(p), Core::Line(o, d)) | (Core::Line(o, d), Core::Point(p)) => {
            straight((p - o).cross(d).length(), turn)
        }
        (Core::Point(p), Core::Plane(o, n)) | (Core::Plane(o, n), Core::Point(p)) => {
            straight((p - o).dot(n).abs(), turn)
        }
        (Core::Line(o, d), Core::Line(p, e)) => {
            let across = d.cross(e);
            let angle = across.length();
            if angle <= ALIGNED + turn {
                let (from, to) = (middle(a, o, d), middle(b, p, e));
                return straight((to - from).cross(d).length(), angle + turn);
            }
            // How far along the lines they are nearest is how far their directions are followed.
            let away = reach.max((p - o).length() / angle);
            let value = (p - o).dot(across).abs() / angle;
            Some(Centre { value, error: tolerance + (turn + ROUNDING) * away, askew: true })
        }
        (Core::Line(o, d), Core::Plane(p, n)) => {
            let lean = d.dot(n).abs();
            (lean <= ALIGNED + turn).then(|| straight((middle(a, o, d) - p).dot(n).abs(), lean + turn))?
        }
        (Core::Plane(p, n), Core::Line(o, d)) => {
            let lean = d.dot(n).abs();
            (lean <= ALIGNED + turn).then(|| straight((middle(b, o, d) - p).dot(n).abs(), lean + turn))?
        }
        (Core::Plane(..), Core::Plane(..)) => None,
    }
}

/// A pair of points on two carriers.
struct Carried {
    ends: [Vec3; 2],
    /// The carriers come no nearer to each other anywhere.
    nearest: bool,
}

/// Whether two carriers come no nearer than at `p` and `q`, where each is the other's nearest
/// point: one is a point, both bulge towards each other or are flat, or one cylinder runs
/// inside the other along the same way.
fn none_nearer(a: Form, b: Form, [p, q]: [Vec3; 2], rounding: f64) -> bool {
    let bulges = |form: Form, other: Vec3| match form {
        Form::Plane { .. } | Form::Line { .. } | Form::Point(_) => true,
        Form::Sphere { centre, radius } => other.distance(centre) >= radius - rounding,
        Form::Cylinder { point, direction, radius } => (other - point).cross(direction).length() >= radius - rounding,
        Form::Cone { .. } | Form::Circle { .. } | Form::Other => false,
    };
    let inside = || {
        let (Form::Cylinder { point, direction, radius }, Form::Cylinder { point: o, direction: d, radius: r }) =
            (a, b)
        else {
            return false;
        };
        let reach = (p - point).length() + (q - o).length();
        let gap = (radius - r).abs() - (o - point).cross(direction).length();
        direction.cross(d).length() * reach <= rounding && p.distance(q) <= gap + rounding * 16.0
    };
    matches!(a, Form::Point(_)) || matches!(b, Form::Point(_)) || (bulges(a, q) && bulges(b, p)) || inside()
}

/// Pairs of points on the two carriers that may be the nearest, best first: from where the
/// things were picked, then from the samples' own nearest points.
fn carrier_ends(a: &MeasuredShape, b: &MeasuredShape, witness: [Vec3; 2]) -> Vec<Carried> {
    // The samples are often nearest at a rim, where the carriers' points are not shown to be on
    // the things. So the middle of where the two lie side by side is tried as well, and the
    // witness slid there along an axis.
    let [(low_a, high_a), (low_b, high_b)] = [a.bounds(), b.bounds()];
    let middle = (each(low_a, low_b, f64::max) + each(high_a, high_b, f64::min)) * 0.5;
    let slid = [a.form, b.form].map(|form| {
        let (axis, _) = form.direction().filter(|(_, normal)| !normal)?;
        Some(witness[1] + axis * (middle - witness[1]).dot(axis))
    });
    // Two round things are nearest on the way between their centres, and one inside the other
    // is slow to find by projecting.
    let centre = |form: Form| match form {
        Form::Cylinder { point, direction, .. } => Some(point + direction * (middle - point).dot(direction)),
        Form::Sphere { centre, .. } | Form::Circle { centre, .. } => Some(centre),
        _ => None,
    };
    let between = centre(a.form).zip(centre(b.form)).zip(b.form.radius()).and_then(|((from, to), radius)| {
        let way = (to - from).normalized()? * radius;
        Some([to - way, to + way])
    });
    let between = between.map_or([None; 2], |[one, other]| [Some(one), Some(other)]);
    let starts = [b.near, a.near, Some(witness[1]), slid[0], slid[1], Some(middle)].into_iter().chain(between);
    let mut found: Vec<Carried> = Vec::new();
    for start in starts.flatten() {
        // Projecting to and fro settles where the two carriers are nearest. Between parallel
        // ones it stays beside the start.
        let mut q = start;
        let (mut settled, mut met) = (false, false);
        for _ in 0..200 {
            let Some(next) = a.form.nearest(q).and_then(|p| b.form.nearest(p)) else { break };
            let moved = next.distance(q);
            (q, met) = (next, true);
            if moved <= ROUNDING * (1.0 + q.length()) {
                settled = true;
                break;
            }
        }
        // The last step settles the first end against the second.
        if let Some(p) = a.form.nearest(q).filter(|_| met) {
            let rounding = ROUNDING * 16.0 * (1.0 + p.length() + q.length());
            found.push(Carried { ends: [p, q], nearest: settled && none_nearer(a.form, b.form, [p, q], rounding) });
        }
        // Two round things that share an axis are nearest along any radius.
        let radial = |form: Form| match form {
            Form::Cylinder { point, direction, .. } => Some(point + direction * (start - point).dot(direction)),
            Form::Sphere { centre, .. } => Some(centre),
            _ => None,
        };
        if let Some(axis) = radial(a.form).or_else(|| radial(b.form))
            && let (Some(p), Some(q)) = (a.form.nearest(start), b.form.nearest(start))
            && (p - axis).cross(q - axis).length() <= ROUNDING * (1.0 + axis.length() + start.length()).powi(2)
        {
            let rounding = ROUNDING * 16.0 * (1.0 + p.length() + q.length());
            found.push(Carried { ends: [p, q], nearest: none_nearer(a.form, b.form, [p, q], rounding) });
        }
    }
    found
}

type Triangle = [Vec3; 3];

fn each(a: Vec3, b: Vec3, pick: fn(f64, f64) -> f64) -> Vec3 {
    Vec3::new(pick(a.x, b.x), pick(a.y, b.y), pick(a.z, b.z))
}

/// Boxes around a shape's samples, halved until few are left in each.
struct Tree<'a> {
    samples: &'a [Triangle],
    order: Vec<u32>,
    nodes: Vec<Node>,
}

struct Node {
    low: Vec3,
    high: Vec3,
    /// The samples it holds, in `order`.
    from: u32,
    to: u32,
    /// Its two halves, or 0 for a leaf.
    halves: [u32; 2],
}

const LEAF: u32 = 4;

impl<'a> Tree<'a> {
    fn new(samples: &'a [Triangle]) -> Option<Self> {
        if samples.is_empty() || samples.iter().flatten().any(|p| !p.is_finite()) {
            return None;
        }
        let mut tree = Tree { samples, order: (0..samples.len() as u32).collect(), nodes: Vec::new() };
        tree.build(0, samples.len() as u32);
        Some(tree)
    }

    fn build(&mut self, from: u32, to: u32) -> u32 {
        let held = &self.order[from as usize..to as usize];
        let corners = held.iter().flat_map(|i| self.samples[*i as usize]);
        let first = self.samples[held[0] as usize][0];
        let (low, high) =
            corners.fold((first, first), |(low, high), p| (each(low, p, f64::min), each(high, p, f64::max)));
        let index = self.nodes.len();
        self.nodes.push(Node { low, high, from, to, halves: [0; 2] });
        if to - from > LEAF {
            let size = high - low;
            let axis = |p: Vec3| {
                if size.x >= size.y && size.x >= size.z {
                    p.x
                } else if size.y >= size.z {
                    p.y
                } else {
                    p.z
                }
            };
            let samples = self.samples;
            let middle = |i: &u32| samples[*i as usize].iter().map(|p| axis(*p)).sum::<f64>();
            let half = (to - from) / 2;
            self.order[from as usize..to as usize]
                .select_nth_unstable_by(half as usize, |i, j| middle(i).total_cmp(&middle(j)));
            let halves = [self.build(from, from + half), self.build(from + half, to)];
            self.nodes[index].halves = halves;
        }
        index as u32
    }

    /// The smallest distance between two sets of samples and where it is.
    fn nearest(&self, other: &Tree) -> (f64, [Vec3; 2]) {
        let start = [self.samples[0][0], other.samples[0][0]];
        let mut best = (start[0].distance(start[1]), start);
        self.descend(0, other, 0, &mut best);
        best
    }

    fn descend(&self, i: u32, other: &Tree, j: u32, best: &mut (f64, [Vec3; 2])) {
        let (a, b) = (&self.nodes[i as usize], &other.nodes[j as usize]);
        if gap(a, b) >= best.0 {
            return;
        }
        let split_a = a.halves != [0; 2] && (b.halves == [0; 2] || a.to - a.from >= b.to - b.from);
        if split_a || b.halves != [0; 2] {
            let mut pairs = if split_a { a.halves.map(|half| (half, j)) } else { b.halves.map(|half| (i, half)) };
            pairs.sort_by(|x, y| {
                let near = |(i, j): &(u32, u32)| gap(&self.nodes[*i as usize], &other.nodes[*j as usize]);
                near(x).total_cmp(&near(y))
            });
            for (i, j) in pairs {
                self.descend(i, other, j, best);
            }
            return;
        }
        for s in &self.order[a.from as usize..a.to as usize] {
            for t in &other.order[b.from as usize..b.to as usize] {
                triangles(&self.samples[*s as usize], &other.samples[*t as usize], best);
            }
        }
    }

    /// Whether a sample lies within `reach` of `p`.
    fn reaches(&self, p: Vec3, reach: f64) -> bool {
        let point = [[p; 3]];
        Tree::new(&point).is_some_and(|point| self.nearest(&point).0 <= reach)
    }
}

fn gap(a: &Node, b: &Node) -> f64 {
    each(each(b.low - a.high, a.low - b.high, f64::max), Vec3::ZERO, f64::max).length()
}

/// Improves `best` with the distance between two triangles: from a corner of one to the
/// other's inside, between two sides, or nothing where a side passes through.
fn triangles(a: &Triangle, b: &Triangle, best: &mut (f64, [Vec3; 2])) {
    let sides = |t: &Triangle| [[t[0], t[1]], [t[1], t[2]], [t[2], t[0]]];
    let mut offer = |p: Vec3, q: Vec3| {
        let d = p.distance(q);
        if d < best.0 {
            *best = (d, [p, q]);
        }
    };
    for s in sides(a) {
        for t in sides(b) {
            let [p, q] = segments(s, t);
            offer(p, q);
        }
    }
    for (corners, face, swapped) in [(a, b, false), (b, a, true)] {
        let Some(normal) = (face[1] - face[0]).cross(face[2] - face[0]).normalized() else { continue };
        let holds = |p: Vec3| sides(face).iter().all(|[s, e]| (*e - *s).cross(p - *s).dot(normal) >= 0.0);
        let height = |p: Vec3| (p - face[0]).dot(normal);
        for corner in corners {
            let foot = *corner - normal * height(*corner);
            if holds(foot) {
                if swapped { offer(foot, *corner) } else { offer(*corner, foot) }
            }
        }
        for [s, e] in sides(corners) {
            let (from, to) = (height(s), height(e));
            if from * to < 0.0 {
                let through = s + (e - s) * (from / (from - to));
                if holds(through) {
                    offer(through, through);
                }
            }
        }
    }
}

/// The nearest points of two segments (Ericson, Real-Time Collision Detection, 5.1.9).
fn segments([p1, q1]: [Vec3; 2], [p2, q2]: [Vec3; 2]) -> [Vec3; 2] {
    let (d1, d2, r) = (q1 - p1, q2 - p2, p1 - p2);
    let (a, e, f) = (d1.dot(d1), d2.dot(d2), d2.dot(r));
    let (b, c) = (d1.dot(d2), d1.dot(r));
    let ratio = |x: f64, y: f64| if y > 0.0 { (x / y).clamp(0.0, 1.0) } else { 0.0 };
    let denominator = a * e - b * b;
    let mut s = if denominator > 1e-14 * a * e { ((b * f - c * e) / denominator).clamp(0.0, 1.0) } else { 0.0 };
    let t = ratio(b * s + f, e);
    s = ratio(b * t - c, a);
    // One more pass settles the pair when a clamp moved it.
    let t = ratio(b * s + f, e);
    [p1 + d1 * s, p2 + d2 * t]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(x: f64, y: f64, z: f64) -> Vec3 {
        Vec3::new(x, y, z)
    }

    /// A flat square of side 4 at height z, with its corner at x.
    fn square(x: f64, z: f64) -> MeasuredShape {
        let [a, b, c, d] = [v(x, 0., z), v(x + 4., 0., z), v(x + 4., 4., z), v(x, 4., z)];
        MeasuredShape {
            samples: vec![[a, b, c], [a, c, d]],
            within: 0.0,
            tolerance: 0.0,
            trust: Trust::Proven,
            form: Form::Plane { point: a, normal: Vec3::Z },
            near: None,
        }
    }

    /// A cylinder along z from 0 to 10, drawn with `sides` flat sides.
    fn cylinder(x: f64, radius: f64, sides: u32) -> MeasuredShape {
        let at = |i: u32, z: f64| {
            let turn = f64::from(i) / f64::from(sides) * std::f64::consts::TAU;
            v(x + radius * turn.cos(), radius * turn.sin(), z)
        };
        let samples = (0..sides)
            .flat_map(|i| [[at(i, 0.), at(i + 1, 0.), at(i + 1, 10.)], [at(i, 0.), at(i + 1, 10.), at(i, 10.)]])
            .collect();
        MeasuredShape {
            samples,
            within: radius * (1.0 - (std::f64::consts::PI / f64::from(sides)).cos()),
            tolerance: 0.0,
            trust: Trust::Proven,
            form: Form::Cylinder { point: v(x, 0., 0.), direction: Vec3::Z, radius },
            near: None,
        }
    }

    fn encloses(m: Measurement, value: f64, width: f64) {
        assert!(m.lo <= value && value <= m.hi && m.hi - m.lo <= width, "{m:?} is not {value} within {width}");
    }

    #[test]
    fn faces_over_beside_and_through_each_other() {
        let over = read_pair(&square(0., 0.), &square(1., 2.), None).unwrap();
        encloses(over.distance, 2.0, 1e-9);
        assert_eq!(over.along.map(|m| m.value), [0.0, 0.0, 2.0]);
        encloses(over.angle.unwrap(), 0.0, 1e-6);
        assert!(over.centre.is_none(), "flat faces have no centre");
        // Beside: nearest at their rims, not between their planes.
        let beside = read_pair(&square(0., 0.), &square(7., 4.), None).unwrap();
        encloses(beside.distance, 5.0, 1e-9);
        assert_eq!((beside.along[0].value, beside.along[2].value), (3.0, 4.0));
        // Through: no side touches a side, and the distance is still nothing.
        let mut wall = square(0., 0.);
        wall.samples = vec![[v(2., 1., -3.), v(2., 3., -3.), v(2., 2., 3.)]];
        wall.form = Form::Other;
        assert_eq!(read_pair(&square(0., 0.), &wall, None).unwrap().distance.value, 0.0);
    }

    #[test]
    fn round_things_give_their_true_gap_and_their_centres() {
        let (a, b) = (cylinder(0., 3., 24), cylinder(20., 4., 31));
        let r = read_pair(&a, &b, None).unwrap();
        assert!((r.distance.value - 13.0).abs() < 1e-9, "{r:?}");
        encloses(r.distance, 13.0, 1e-9);
        assert!(!r.is_open(), "the carriers settle it: {r:?}");
        encloses(r.centre.unwrap(), 20.0, 1e-6);
        assert!(r.both_round);
        assert!((r.along[0].value - 13.0).abs() < 1e-6 && r.along[1].value < 1e-6, "{r:?}");
        // One inside the other, on one axis: the same gap all round.
        let r = read_pair(&cylinder(0., 3., 24), &cylinder(0., 5., 24), None).unwrap();
        assert!((r.distance.value - 2.0).abs() < 1e-9, "{r:?}");
        encloses(r.centre.unwrap(), 0.0, 1e-6);
        // A bore and a face beside it: from its wall and from its centre.
        let mut face = square(0., 0.);
        face.samples = vec![[v(9., -9., -9.), v(9., 9., -9.), v(9., 0., 30.)]];
        face.form = Form::Plane { point: v(9., 0., 0.), normal: Vec3::X };
        let r = read_pair(&a, &face, None).unwrap();
        assert!((r.distance.value - 6.0).abs() < 1e-9, "{r:?}");
        encloses(r.centre.unwrap(), 9.0, 1e-6);
        assert!(!r.both_round);
        encloses(r.angle.unwrap(), 0.0, 1e-6);
    }

    #[test]
    fn an_exact_answer_counts_only_when_the_samples_allow_it() {
        let exact = |value: f64, may_cross| ExactPair {
            distance: Some(Measurement { value, lo: value, hi: value, certainty: Certainty::Exact }),
            may_cross,
            ..Default::default()
        };
        let (a, b) = (cylinder(0., 3., 24), cylinder(20., 4., 24));
        let read = |e: &ExactPair| read_pair(&a, &b, Some(e)).unwrap().distance;
        assert_eq!(read(&exact(13.0, true)).certainty, Certainty::Exact);
        assert_eq!(read(&exact(17.0, false)).certainty, Certainty::Bounded, "17 is not between these");
        // Two crossing cylinders: the query's stationary pairs miss the crossing.
        let c = cylinder(5., 3., 24);
        let crossing = read_pair(&a, &c, Some(&exact(0.01, true))).unwrap().distance;
        assert_eq!((crossing.value, crossing.certainty), (0.0, Certainty::Bounded));
        assert_eq!(read_pair(&a, &c, Some(&exact(0.0, true))).unwrap().distance.certainty, Certainty::Exact);
    }

    #[test]
    fn an_estimate_says_so_and_carries_its_error() {
        let mut a = cylinder(0., 3., 24);
        (a.trust, a.tolerance) = (Trust::Expected, 0.02);
        let r = read_pair(&a, &cylinder(20., 4., 24), None).unwrap();
        assert_eq!(r.distance.certainty, Certainty::Approximate);
        encloses(r.distance, 13.0, 0.041);
        assert_eq!(r.centre.unwrap().certainty, Certainty::Approximate);
    }

    #[test]
    fn a_corner_off_its_plane_does_not_shorten_the_distance() {
        // The upper square has a corner 0.1 low, as a file may state it within its tolerance.
        let mut low = square(0., 6.);
        low.samples[0][1].z = 5.9;
        (low.trust, low.tolerance) = (Trust::Expected, 0.1);
        let r = read_pair(&square(0., 0.), &low, None).unwrap();
        assert!((r.distance.value - 6.0).abs() < 1e-9, "{r:?}");
        encloses(r.distance, 6.0, 0.21);
        assert_eq!(r.distance.certainty, Certainty::Approximate);
    }

    /// The gap between two endless lines, one through `o` along `d`, the other through `p` along `e`.
    fn between_lines(o: Vec3, d: Vec3, p: Vec3, e: Vec3) -> f64 {
        let across = d.cross(e);
        (p - o).dot(across).abs() / across.length()
    }

    /// Two shafts side by side, one placed a rounding step or a hair off parallel, as mates and
    /// composed turns leave them. Endless axes would meet far away; the shafts are 20 apart.
    #[test]
    fn axes_no_one_can_tell_from_parallel_are_as_far_apart_as_the_shafts() {
        let shaft = cylinder(0., 3., 24);
        // The kernel's own answer is between endless axes.
        let endless = Measurement { value: 0.0, lo: 0.0, hi: 0.0, certainty: Certainty::Exact };
        let kernel = ExactPair { centre: Some(endless), ..Default::default() };
        for turn in [[0., 0., 0., 1.], [1e-16, 0., 0., 1.], [0., 1e-16, 0., 1.], [0., -3e-8, 0., 1.]] {
            for along in [0.0, 100.0] {
                let other = shaft.placed(turn, [20., 0., along]);
                for exact in [None, Some(&kernel)] {
                    let r = read_pair(&shaft, &other, exact).unwrap();
                    encloses(r.centre.unwrap(), 20.0, 3e-5);
                    assert!((r.centre.unwrap().value - 20.0).abs() < 1e-5 && !r.askew, "{turn:?}: {r:?}");
                }
            }
        }
        // A direction known only roughly may be parallel at an angle that shows.
        let mut loose = shaft.placed([0., 5e-5, 0., 1.], [20., 0., 0.]);
        (loose.trust, loose.tolerance) = (Trust::Expected, 1e-3);
        let r = read_pair(&shaft, &loose, None).unwrap();
        assert!(!r.askew && r.centre.unwrap().hi - 20.0 > 1e-3 && r.angle.unwrap().hi > 1e-3, "{r:?}");
        encloses(r.centre.unwrap(), 20.0, 0.02);
    }

    /// Axes that are not parallel: the gap between the lines, however long either shaft is, and
    /// never one of the gaps on the way there.
    #[test]
    fn askew_axes_give_the_gap_between_the_lines_whatever_the_lengths() {
        let degree = 1_f64.to_radians();
        // Tilted about the y axis towards the first, and with its foot 5 to the side.
        let turn = [0.0, -(degree / 2.0).sin(), 0.0, (degree / 2.0).cos()];
        let tilted = v(-degree.sin(), 0., degree.cos());
        for (long, other) in [(1.0, 1.0), (1.0, 20.0), (20.0, 1.0), (10.0, 10.0)] {
            for aside in [0.0, 5.0] {
                let stretch = |s: &MeasuredShape, by: f64| {
                    let samples = s.samples.iter().map(|t| t.map(|p| v(p.x, p.y, p.z * by))).collect();
                    MeasuredShape { samples, ..s.clone() }
                };
                let a = stretch(&cylinder(0., 3., 24), long);
                let b = stretch(&cylinder(0., 4., 24), other).placed(turn, [20., aside, 0.]);
                let truth = between_lines(Vec3::ZERO, Vec3::Z, v(20., aside, 0.), tilted);
                assert!((truth - aside).abs() < 1e-12, "the lines pass {aside} apart: {truth}");
                let r = read_pair(&a, &b, None).unwrap();
                assert!(r.askew, "one degree is not parallel");
                encloses(r.centre.unwrap(), aside, 1e-6);
            }
        }
        // Square to each other, passing 7 apart beside the second shaft.
        let half = std::f64::consts::FRAC_1_SQRT_2;
        let shaft = cylinder(0., 3., 24);
        let across = read_pair(&shaft, &shaft.placed([0., half, 0., half], [30., 7., 5.]), None).unwrap();
        encloses(across.centre.unwrap(), 7.0, 1e-9);
        assert!(across.askew && across.both_round);
        // An edge at 45 degrees whose line passes 5 from the axis, and one whose line meets it.
        for aside in [5.0, 0.0] {
            let edge = MeasuredShape::line(v(20., -aside, 0.), v(30., -aside, 10.)).unwrap();
            let r = read_pair(&shaft, &edge, None).unwrap();
            encloses(r.centre.unwrap(), aside, 1e-9);
            assert!(r.askew && !r.both_round, "{r:?}");
        }
    }

    /// A shaft beside a wall it leans on: no one distance, unless the lean cannot be told.
    #[test]
    fn an_axis_that_leans_on_a_plane_has_no_distance_from_it() {
        let mut wall = square(0., 0.);
        wall.samples = vec![[v(9., -9., -9.), v(9., 9., -9.), v(9., 0., 30.)]];
        wall.form = Form::Plane { point: v(9., 0., 0.), normal: Vec3::X };
        let shaft = cylinder(0., 3., 24);
        let at = |turn: f64| read_pair(&shaft.placed([0., turn, 0., 1.], [0.; 3]), &wall, None).unwrap().centre;
        encloses(at(0.0).unwrap(), 9.0, 1e-9);
        encloses(at(1e-9).unwrap(), 9.0, 1e-6);
        assert!(at(1e-3).is_none());
    }

    /// A corner beside a face in its plane, or a little above it: the nearest point of the plane
    /// is off the face, by less than the face's samples may be off.
    #[test]
    fn a_point_just_past_a_rim_is_not_on_the_face() {
        // By how closely it is drawn, and by its body's own tolerance, as an import's flat face
        // with straight sides.
        let faces = [(Trust::Proven, 0.01, 0.0), (Trust::Expected, 0.01, 0.0), (Trust::Expected, 0.0, 0.01)];
        for (trust, within, tolerance) in faces {
            for (gap, above) in [(0.009, 0.0), (0.005, 0.0), (0.009, 0.002), (0.0, 0.002), (0.5, 0.0)] {
                let face = MeasuredShape { within, tolerance, trust, ..square(0., 0.) };
                let truth = f64::hypot(gap, above);
                let r = read_pair(&MeasuredShape::point(v(4. + gap, 2., above)), &face, None).unwrap();
                let d = r.distance;
                assert!(d.lo <= truth && truth <= d.hi, "{gap} {above}: {d:?} leaves {truth} out");
                // The face itself may end that much sooner.
                let furthest = f64::hypot(gap + 0.01, above);
                assert!(d.hi >= furthest - 1e-3, "{gap} {above}: {d:?} claims more than the samples show");
                assert_eq!(d.certainty == Certainty::Approximate, trust == Trust::Expected);
                assert_eq!(r.is_open(), trust == Trust::Proven);
                // A kernel's answer in that range still counts.
                let exact = Measurement { value: truth, lo: truth, hi: truth, certainty: Certainty::Exact };
                let exact = ExactPair { distance: Some(exact), ..Default::default() };
                let point = MeasuredShape::point(v(4. + gap, 2., above));
                assert_eq!(read_pair(&point, &face, Some(&exact)).unwrap().distance.value, truth);
            }
            // Well inside the rim the plane gives the distance to the last digit.
            let face = MeasuredShape { within, tolerance, trust, ..square(0., 0.) };
            let r = read_pair(&MeasuredShape::point(v(2., 2., 5.)), &face, None).unwrap();
            encloses(r.distance, 5.0, 2.0 * tolerance + 1e-9);
        }
    }

    /// A pin of radius 2.9 in a bore of radius 3, 0.04 off its axis: 0.06 is left at one side.
    #[test]
    fn a_pin_in_a_bore_gives_the_clearance() {
        for trust in [Trust::Proven, Trust::Expected] {
            let mut bore = cylinder(0., 3., 90);
            (bore.trust, bore.tolerance) = (trust, if trust == Trust::Proven { 0.0 } else { 1e-6 });
            let r = read_pair(&bore, &cylinder(0.04, 2.9, 90), None).unwrap();
            assert!((r.distance.value - 0.06).abs() < 1e-9, "{r:?}");
            encloses(r.distance, 0.06, 1e-5);
            encloses(r.centre.unwrap(), 0.04, 1e-5);
        }
    }

    /// What is only drawn gives numbers that claim no error at all.
    #[test]
    fn a_picture_claims_no_error() {
        let drawn = MeasuredShape { trust: Trust::Drawn, form: Form::Other, ..square(0., 2.) };
        let r = read_pair(&square(0., 0.), &drawn, None).unwrap();
        for m in std::iter::once(r.distance).chain(r.along) {
            assert_eq!((m.certainty, m.lo, m.hi), (Certainty::Approximate, m.value, m.value), "{r:?}");
        }
        assert_eq!(r.distance.value, 2.0);
        assert!(!r.is_open());
    }

    #[test]
    fn a_shape_ends_at_its_rim() {
        let ends = |s: &MeasuredShape| s.rim().iter().map(|[a, b]| a.distance(*b)).collect::<Vec<_>>();
        assert_eq!(ends(&square(0., 0.)), [4.0; 4]);
        assert_eq!(ends(&MeasuredShape::line(v(0., 0., 0.), v(3., 0., 0.)).unwrap()), [0.0; 2]);
        assert!(ends(&MeasuredShape::arc(Vec3::ZERO, Vec3::Z, Vec3::X, 3.0, 0.0, 360.0)).is_empty());
        assert_eq!(ends(&MeasuredShape::arc(Vec3::ZERO, Vec3::Z, Vec3::X, 3.0, 0.0, 90.0)).len(), 2);
    }

    #[test]
    fn corners_and_placements() {
        let r = read_pair(&MeasuredShape::point(v(1., 2., 3.)), &MeasuredShape::point(v(4., 6., 15.)), None).unwrap();
        encloses(r.distance, 13.0, 1e-9);
        assert_eq!(r.along.map(|m| m.value), [3.0, 4.0, 12.0]);
        assert!(r.angle.is_none() && r.centre.is_none());
        // A quarter turn about y, then up by 10: the square stands on x = 0.
        let half = std::f64::consts::FRAC_1_SQRT_2;
        let turned = square(0., 0.).placed([0., half, 0., half], [0., 0., 10.]);
        let Form::Plane { normal, .. } = turned.form else { panic!("still a plane") };
        assert!((normal - Vec3::X).length() < 1e-12, "{normal:?}");
        let r = read_pair(&turned, &square(5., 20.), None).unwrap();
        encloses(r.angle.unwrap(), 90.0, 1e-6);
        encloses(r.distance, (25.0_f64 + 100.0).sqrt(), 1e-9);
    }

    #[test]
    fn many_samples_agree_with_trying_every_pair() {
        let mut seed = 7_u64;
        let mut next = || {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (seed >> 40) as f64 / f64::from(1_u32 << 24)
        };
        let mut cloud = |shift: f64| -> Vec<Triangle> {
            (0..60)
                .map(|_| {
                    let c = v(next() * 10. + shift, next() * 10., next() * 10.);
                    [c, c + v(next(), next(), next()), c + v(next(), next(), next())]
                })
                .collect()
        };
        for shift in [0.0, 12.0, 30.0] {
            let (a, b) = (cloud(0.0), cloud(shift));
            let mut all = (f64::INFINITY, [Vec3::ZERO; 2]);
            for s in &a {
                for t in &b {
                    triangles(s, t, &mut all);
                }
            }
            assert_eq!(Tree::new(&a).unwrap().nearest(&Tree::new(&b).unwrap()).0, all.0);
        }
    }
}

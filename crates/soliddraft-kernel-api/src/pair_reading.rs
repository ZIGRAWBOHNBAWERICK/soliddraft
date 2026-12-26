//! What lies between any two measured things: distance, its parts along the axes, the
//! distance between centres and the angle.
//!
//! One method answers every pair, in a part, across the placed parts of an assembly and on
//! a drawing. Each thing is given as samples (triangles, or an edge's segments) with how far
//! they may be from the thing itself, and as the plane, axis, line or circle it lies on when
//! it has one. The samples always give a distance and its error. The carriers sharpen it.
//! A kernel's exact answer replaces it, once the samples show that answer to be possible.

use crate::{Certainty, EdgeId, FaceId, Kernel, KernelResult, Measurement, PlacedBody, Vec3, VertexId};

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
#[derive(Clone, Copy, Debug, PartialEq)]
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

/// A thing to measure.
#[derive(Clone, Debug, PartialEq)]
pub struct MeasuredShape {
    /// A face's triangles, or an edge's segments and a corner as flattened triangles.
    pub samples: Vec<[Vec3; 3]>,
    /// How far the samples may be from the thing, in millimetres.
    pub within: f64,
    /// How far the thing may be from its form, in millimetres.
    pub tolerance: f64,
    /// Whether `within` is proven rather than expected.
    pub proven: bool,
    /// What it lies on.
    pub form: Form,
    /// Where it was picked, so a distance that is the same all along is shown there.
    pub near: Option<Vec3>,
}

/// What lies between two things.
#[derive(Clone, Debug, PartialEq)]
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

/// Reads two things: with the kernel's exact answers when it holds both, on finer samples
/// where those leave the distance open. `None` when one of them has no samples at all.
pub fn read_things(a: &MeasuredThing, b: &MeasuredThing) -> Option<PairReading> {
    let exact = match (a.source, b.source) {
        (Some((ka, pa)), Some((kb, pb))) if std::ptr::addr_eq(ka, kb) => ka.exact_pair(pa, pb).ok(),
        _ => None,
    };
    let reading = read_pair(&a.shape, &b.shape, exact.as_ref())?;
    if reading.distance.hi - reading.distance.lo <= CLOSE_MM {
        return Some(reading);
    }
    let (fine_a, fine_b) = (a.finer(), b.finer());
    if fine_a.is_none() && fine_b.is_none() {
        return Some(reading);
    }
    let (fine_a, fine_b) = (fine_a.as_ref().unwrap_or(&a.shape), fine_b.as_ref().unwrap_or(&b.shape));
    let finer = read_pair(fine_a, fine_b, exact.as_ref()).unwrap_or(reading.clone());
    let width = |r: &PairReading| r.distance.hi - r.distance.lo;
    Some(if width(&finer) < width(&reading) { finer } else { reading })
}

/// How closely a circular edge is followed.
const ARC_MM: f64 = 1e-5;

/// The spacing of doubles, with room for the few steps a distance takes.
const ROUNDING: f64 = 1e-13;
/// Directions this close are parallel: a file states them to its last digit.
const PARALLEL: f64 = 1e-7;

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

impl MeasuredShape {
    /// A corner or a picked point.
    pub fn point(at: Vec3) -> Self {
        Self {
            samples: vec![[at; 3]],
            within: 0.0,
            tolerance: 0.0,
            proven: true,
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
}

/// Reads two things, with the kernel's exact answers where it has them. `None` when one of
/// them has no samples at all.
pub fn read_pair(a: &MeasuredShape, b: &MeasuredShape, exact: Option<&ExactPair>) -> Option<PairReading> {
    let (ta, tb) = (Tree::new(&a.samples)?, Tree::new(&b.samples)?);
    let rounding = ROUNDING * (1.0 + a.extent() + b.extent());
    let (sampled, witness) = ta.nearest(&tb);
    // The samples of a body that is not exact stray from its carriers by its tolerance too.
    let off = |shape: &MeasuredShape| shape.within + shape.tolerance;
    let stray = off(a) + off(b) + rounding;
    let (lo, mut hi) = ((sampled - stray).max(0.0), sampled + stray);
    let proven = a.proven && b.proven;

    // The carriers give the points themselves, where the samples only come near them.
    let on = |tree: &Tree, shape: &MeasuredShape, p: Vec3| tree.reaches(p, off(shape) + rounding * 8.0);
    let sharpened = carrier_ends(a, b, witness).into_iter().find(|[p, q]| {
        let d = p.distance(*q);
        d >= lo - rounding && d <= hi + rounding && on(&ta, a, *p) && on(&tb, b, *q)
    });
    let ends = sharpened.unwrap_or(witness);
    let mut value = if sharpened.is_some() { ends[0].distance(ends[1]) } else { sampled };
    let tolerance = a.tolerance + b.tolerance + rounding;
    if sharpened.is_some() {
        // A pair of points on the things: no distance between them is longer than theirs.
        hi = hi.min(value + tolerance);
    }
    value = if value <= rounding { 0.0 } else { value.clamp(lo.min(value), hi) };

    let settled = exact.and_then(|e| {
        let d = e.distance?;
        let possible = d.lo <= hi + rounding && d.hi >= lo - rounding;
        (possible && (!e.may_cross || lo > 0.0 || d.hi == 0.0)).then_some(d)
    });
    let distance = settled.unwrap_or(if proven {
        Measurement { value, lo, hi, certainty: Certainty::Bounded }
    } else {
        let error = if sharpened.is_some() { tolerance } else { stray };
        about(value, error)
    });

    // How far the true ends may lie from these, sideways of the line between them: a miss of
    // m in a distance d between things that curve no tighter than r is sqrt(2 (d + r) m).
    let miss = match settled {
        Some(d) => (ends[0].distance(ends[1]) - d.value).abs() + (d.hi - d.lo),
        None if sharpened.is_some() => tolerance,
        None => distance.hi - distance.lo,
    };
    let size = [a, b].iter().filter_map(|s| s.form.radius()).fold(distance.value, f64::max);
    let sideways = if miss <= rounding * 4.0 { miss } else { (2.0 * (size + miss) * miss).sqrt() } + rounding;
    let step = ends[1] - ends[0];
    let along = [step.x, step.y, step.z].map(|v| {
        let v = v.abs();
        Measurement {
            value: if v <= rounding { 0.0 } else { v },
            lo: (v - sideways).max(0.0),
            hi: v + sideways,
            certainty: if distance.certainty == Certainty::Approximate {
                Certainty::Approximate
            } else {
                Certainty::Bounded
            },
        }
    });

    let grade = |value: f64, error: f64| {
        if proven && tolerance <= rounding {
            Measurement { value, lo: (value - error).max(0.0), hi: value + error, certainty: Certainty::Bounded }
        } else {
            about(value, error)
        }
    };
    let both_round = a.form.is_round() && b.form.is_round();
    let centre = (a.form.is_round() || b.form.is_round())
        .then(|| {
            exact.and_then(|e| e.centre).or_else(|| {
                let d = centre_distance(a.form, b.form)?;
                // Directions taken as parallel may part by that much over the parts' size.
                Some(grade(d, tolerance + rounding * 16.0 + PARALLEL * (a.extent() + b.extent()) * 1e-2))
            })
        })
        .flatten();
    let angle = exact.and_then(|e| e.angle).or_else(|| {
        let ((u, normal), (v, other)) = (a.form.direction()?, b.form.direction()?);
        let between = u.cross(v).length().atan2(u.dot(v).abs()).to_degrees();
        // Below this a turn moves nothing on a part a kilometre long.
        Some(grade(if normal == other { between } else { 90.0 - between }, 1e-7))
    });
    Some(PairReading { distance, ends, along, centre, both_round, angle })
}

/// An estimate with its error either side.
fn about(value: f64, error: f64) -> Measurement {
    Measurement { value, lo: (value - error).max(0.0), hi: value + error, certainty: Certainty::Approximate }
}

/// The distance between an axis, centre, line or plane and another, when they have one.
fn centre_distance(a: Form, b: Form) -> Option<f64> {
    enum Core {
        Point(Vec3),
        Line(Vec3, Vec3),
        Plane(Vec3, Vec3),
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
    Some(match (core(a)?, core(b)?) {
        (Core::Point(p), Core::Point(q)) => p.distance(q),
        (Core::Point(p), Core::Line(o, d)) | (Core::Line(o, d), Core::Point(p)) => (p - o).cross(d).length(),
        (Core::Point(p), Core::Plane(o, n)) | (Core::Plane(o, n), Core::Point(p)) => (p - o).dot(n).abs(),
        (Core::Line(o, d), Core::Line(p, e)) => {
            let across = d.cross(e);
            match across.normalized().filter(|_| across.length() > PARALLEL) {
                Some(across) => (p - o).dot(across).abs(),
                None => (p - o).cross(d).length(),
            }
        }
        (Core::Line(o, d), Core::Plane(p, n)) | (Core::Plane(p, n), Core::Line(o, d)) => {
            if d.dot(n).abs() > PARALLEL {
                return None;
            }
            (o - p).dot(n).abs()
        }
        (Core::Plane(o, n), Core::Plane(p, m)) => {
            if n.cross(m).length() > PARALLEL {
                return None;
            }
            (p - o).dot(n).abs()
        }
    })
}

/// Pairs of points on the two carriers that may be the nearest, best first: from where the
/// things were picked, then from the samples' own nearest points.
fn carrier_ends(a: &MeasuredShape, b: &MeasuredShape, witness: [Vec3; 2]) -> Vec<[Vec3; 2]> {
    let starts = [b.near, a.near, Some(witness[1])];
    let mut found: Vec<[Vec3; 2]> = Vec::new();
    for start in starts.into_iter().flatten() {
        // Projecting to and fro settles where the two carriers are nearest. Between parallel
        // ones it stays beside the start.
        let mut q = start;
        let mut ends = None;
        for _ in 0..200 {
            let (Some(p), Some(next)) = (a.form.nearest(q), a.form.nearest(q).and_then(|p| b.form.nearest(p))) else {
                break;
            };
            let moved = next.distance(q);
            q = next;
            ends = Some([p, q]);
            if moved <= ROUNDING * (1.0 + q.length()) {
                break;
            }
        }
        // The last step settles the first end against the second.
        found.extend(ends.and_then(|[_, q]| Some([a.form.nearest(q)?, q])));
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
            found.push([p, q]);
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
            proven: true,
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
            proven: true,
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
        assert!(r.distance.lo > 12.8 && r.distance.hi < 13.0 + 1e-9, "only the lower bound is loose: {r:?}");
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
        (a.proven, a.tolerance) = (false, 0.02);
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
        (low.proven, low.tolerance) = (false, 0.1);
        let r = read_pair(&square(0., 0.), &low, None).unwrap();
        assert!((r.distance.value - 6.0).abs() < 1e-9, "{r:?}");
        encloses(r.distance, 6.0, 0.21);
        assert_eq!(r.distance.certainty, Certainty::Approximate);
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

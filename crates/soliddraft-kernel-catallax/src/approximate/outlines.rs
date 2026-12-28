//! Mass properties of a built body from its faces and their outlines.
//!
//! Volume, first and second moments and area are integrals over the faces, by the divergence
//! theorem. Each is taken in the face's own two parameters, and Green's theorem carries it to
//! the outline: along one parameter from a fixed line to the outline, then along the outline.
//! Between the knots of a spline both are polynomials, which Gauss's rule integrates exactly
//! up to its degree. No point is searched for and no triangle is needed.
//!
//! Over a closed body the face normals integrate to nothing. A body where they do not has an
//! outline this reading does not follow, and gets no answer here.

use std::collections::BTreeMap;
use std::f64::consts::TAU;

use catallax_mesh::float::{
    DisplayDescription, DisplayFace, DisplayFrame, DisplayOptions, DisplaySpline, DisplaySurface,
    describe_numerical_body,
};
use catallax_numbers::{Decider, Refusal};

use super::cover::{Faces, Measured};
use super::*;

/// How far an outline may stray from its edge between two samples, in millimetres.
const CHORD: f64 = 1e-4;

/// Gauss's rule of six points on -1 to 1: exact for polynomials up to degree eleven, which
/// covers volume and centre on a bicubic face.
const GAUSS: [(f64, f64); 6] = [
    (-0.932_469_514_203_152, 0.171_324_492_379_170_4),
    (-0.661_209_386_466_264_5, 0.360_761_573_048_138_6),
    (-0.238_619_186_083_196_9, 0.467_913_934_572_691),
    (0.238_619_186_083_196_9, 0.467_913_934_572_691),
    (0.661_209_386_466_264_5, 0.360_761_573_048_138_6),
    (0.932_469_514_203_152, 0.171_324_492_379_170_4),
];

/// What is integrated over a face: the normal, the flux whose sum is the volume, those of the
/// first and second moments, the area and its first moment, and the parameters' own area.
const SUMS: usize = 18;
type Sums = [f64; SUMS];

fn add(to: &mut Sums, from: &Sums, times: f64) {
    for (to, from) in to.iter_mut().zip(from) {
        *to += from * times;
    }
}

/// One coordinate net of a spline, contracted along the outer parameter.
struct Net<'a> {
    spline: &'a DisplaySpline,
    /// The parameter the inner integral runs along.
    inner: usize,
    /// Weighted controls along the inner parameter, and their slope in the outer one.
    row: Vec<[f64; 4]>,
    slope: Vec<[f64; 4]>,
}

/// The basis functions of a spline that are not zero at `t`, their slopes, and the first's
/// place (Piegl and Tiller, The NURBS Book, A2.2).
fn basis(knots: &[f64], degree: usize, count: usize, t: f64) -> (usize, Vec<f64>, Vec<f64>) {
    // The end of the spline belongs to its last span.
    let span = (degree..count).rev().find(|&i| knots[i] < knots[i + 1] && knots[i] <= t).unwrap_or(degree);
    let mut value = vec![0.0; degree + 1];
    let mut lower = vec![0.0; degree + 1];
    value[0] = 1.0;
    for j in 1..=degree {
        if j == degree {
            lower.clone_from(&value);
        }
        let mut saved = 0.0;
        for r in 0..j {
            let (right, left) = (knots[span + r + 1], knots[span + 1 + r - j]);
            let share = value[r] / (right - left);
            value[r] = saved + (right - t) * share;
            saved = (t - left) * share;
        }
        value[j] = saved;
    }
    let first = span - degree;
    let slope = (0..=degree)
        .map(|r| {
            let part = |r: usize, from: usize| {
                let wide = knots[from + degree] - knots[from];
                if wide > 0.0 { lower[r] / wide } else { 0.0 }
            };
            let rising = if r > 0 { part(r - 1, first + r) } else { 0.0 };
            let falling = if r < degree { part(r, first + r + 1) } else { 0.0 };
            degree as f64 * (rising - falling)
        })
        .collect();
    (first, value, slope)
}

impl Net<'_> {
    fn axis(&self, axis: usize) -> (&[f64], usize, usize) {
        (&self.spline.knots[axis], self.spline.degree[axis], self.spline.size[axis])
    }

    fn hold(&mut self, outer: f64) {
        let (knots, degree, count) = self.axis(1 - self.inner);
        let (first, value, slope) = basis(knots, degree, count, outer);
        let wide = self.spline.size[0];
        let control = |inner: usize, outer: usize| {
            let at = if self.inner == 0 { outer * wide + inner } else { inner * wide + outer };
            let weight = self.spline.weights.as_ref().map_or(1.0, |weights| weights[at]);
            let [x, y, z] = self.spline.points[at];
            [x * weight, y * weight, z * weight, weight]
        };
        let blend = |inner: usize, by: &[f64]| {
            let mut sum = [0.0; 4];
            for (j, by) in by.iter().enumerate() {
                for (sum, c) in sum.iter_mut().zip(control(inner, first + j)) {
                    *sum += by * c;
                }
            }
            sum
        };
        let count = self.spline.size[self.inner];
        self.row = (0..count).map(|i| blend(i, &value)).collect();
        self.slope = (0..count).map(|i| blend(i, &slope)).collect();
    }

    /// The point, its slope along the inner parameter and its slope along the outer one.
    fn at(&self, inner: f64) -> [Vec3; 3] {
        let (knots, degree, count) = self.axis(self.inner);
        let (first, value, slope) = basis(knots, degree, count, inner);
        let blend = |by: &[f64], row: &[[f64; 4]]| {
            let mut sum = [0.0; 4];
            for (by, control) in by.iter().zip(&row[first..]) {
                for (sum, c) in sum.iter_mut().zip(control) {
                    *sum += by * c;
                }
            }
            (Vec3::new(sum[0], sum[1], sum[2]), sum[3])
        };
        let (point, weight) = blend(&value, &self.row);
        let point = point * (1.0 / weight);
        let along = |(sum, by): (Vec3, f64)| (sum - point * by) * (1.0 / weight);
        [point, along(blend(&slope, &self.row)), along(blend(&value, &self.slope))]
    }
}

/// A face's surface, read along lines of its inner parameter.
enum Carrier<'a> {
    Net(Net<'a>),
    /// A plane or a surface turned about an axis, with its inner parameter and the line held.
    Turned {
        surface: &'a DisplaySurface,
        inner: usize,
        outer: f64,
    },
}

impl<'a> Carrier<'a> {
    fn new(surface: &'a DisplaySurface, inner: usize) -> Option<Self> {
        match surface {
            DisplaySurface::BSpline(spline) => {
                Some(Self::Net(Net { spline, inner, row: Vec::new(), slope: Vec::new() }))
            }
            // Samples of a surface that has no formula here.
            DisplaySurface::Grid(_) => None,
            _ => Some(Self::Turned { surface, inner, outer: 0.0 }),
        }
    }

    fn hold(&mut self, at: f64) {
        match self {
            Self::Net(net) => net.hold(at),
            Self::Turned { outer, .. } => *outer = at,
        }
    }

    /// The point, and its slopes along u and v.
    fn at(&self, at: f64) -> [Vec3; 3] {
        match self {
            Self::Net(net) => {
                let [point, inner, outer] = net.at(at);
                if net.inner == 0 { [point, inner, outer] } else { [point, outer, inner] }
            }
            Self::Turned { surface, inner, outer } => {
                let [u, v] = if *inner == 0 { [at, *outer] } else { [*outer, at] };
                turned(surface, u, v)
            }
        }
    }
}

/// A plane or turned surface by its formula: the point, and its slopes along u and v.
fn turned(surface: &DisplaySurface, u: f64, v: f64) -> [Vec3; 3] {
    let axes = |frame: &DisplayFrame| [frame.origin, frame.x, frame.y, frame.z].map(Vec3::from);
    let (sin, cos) = (u * TAU).sin_cos();
    let (rise, run) = (v * TAU).sin_cos();
    let ring = |x: Vec3, y: Vec3| (x * cos + y * sin, (y * cos - x * sin) * TAU);
    match surface {
        DisplaySurface::Plane(frame) => {
            let [origin, x, y, _] = axes(frame);
            [origin + x * u + y * v, x, y]
        }
        DisplaySurface::Cylinder { frame, radius } => {
            let [origin, x, y, z] = axes(frame);
            let (out, round) = ring(x, y);
            [origin + out * *radius + z * v, round * *radius, z]
        }
        DisplaySurface::EllipticCylinder { frame, radii: [a, b] } => {
            let [origin, x, y, z] = axes(frame);
            let (out, round) = ring(x * *a, y * *b);
            [origin + out + z * v, round, z]
        }
        DisplaySurface::Cone { frame, slope } => {
            let [apex, x, y, z] = axes(frame);
            let (out, round) = ring(x, y);
            [apex + (out * *slope + z) * v, round * (*slope * v), out * *slope + z]
        }
        DisplaySurface::Sphere { frame, radius } => {
            let [centre, x, y, z] = axes(frame);
            let (out, round) = ring(x, y);
            [centre + (out * run + z * rise) * *radius, round * (run * radius), (z * run - out * rise) * (TAU * radius)]
        }
        DisplaySurface::Torus { frame, major, minor } => {
            let [centre, x, y, z] = axes(frame);
            let (out, round) = ring(x, y);
            let far = major + minor * run;
            [centre + out * far + z * (minor * rise), round * far, (z * run - out * rise) * (TAU * minor)]
        }
        DisplaySurface::BSpline(_) | DisplaySurface::Grid(_) => [Vec3::ZERO; 3],
    }
}

/// The places inside `low` to `high` where a surface stops being one smooth piece along an
/// axis: a spline's knots, and every eighth of a turn.
fn breaks(surface: &DisplaySurface, axis: usize) -> Breaks<'_> {
    match (surface, axis) {
        (DisplaySurface::BSpline(spline), _) => Breaks::Knots(&spline.knots[axis]),
        (DisplaySurface::Plane(_) | DisplaySurface::Grid(_), _) => Breaks::None,
        (DisplaySurface::Sphere { .. } | DisplaySurface::Torus { .. }, _) | (_, 0) => Breaks::Eighths,
        _ => Breaks::None,
    }
}

enum Breaks<'a> {
    Knots(&'a [f64]),
    Eighths,
    None,
}

impl Breaks<'_> {
    /// Those strictly between two values, rising.
    fn between(&self, low: f64, high: f64) -> Vec<f64> {
        match self {
            Self::Knots(knots) => {
                let mut inside: Vec<f64> = knots.iter().copied().filter(|k| *k > low && *k < high).collect();
                inside.dedup();
                inside
            }
            Self::Eighths => {
                let first = (low * 8.0).floor() as i64 + 1;
                (first..).map(|k| k as f64 / 8.0).take_while(|k| *k < high).collect()
            }
            Self::None => Vec::new(),
        }
    }
}

/// The face's outline as closed walks in its parameters, or none when a walk ends elsewhere
/// than it began for another reason than going round a period.
fn walks(face: &DisplayFace<String>) -> Vec<Vec<[f64; 2]>> {
    let same = |a: f64, b: f64, axis: usize| {
        let [low, high] = face.bounds[axis];
        (a - b).abs() <= 1e-7 * (high - low).abs().max(1e-9)
    };
    let mut walks = Vec::new();
    for outline in &face.loops {
        let mut walk: Vec<[f64; 2]> = Vec::new();
        for edge in &outline.uses {
            // The next edge may be told on another turn of a period. The walk stays on its own.
            let mut by = [0.0; 2];
            if let (Some(last), Some(next)) = (walk.last(), edge.samples.first()) {
                for axis in 0..2 {
                    let gap = last[axis] - next.uv[axis];
                    if let Some(period) = face.periods[axis] {
                        let turns = (gap / period).round() * period;
                        if turns != 0.0 && same(turns, gap, axis) {
                            by[axis] = turns;
                        }
                    }
                }
            }
            walk.extend(edge.samples.iter().map(|sample| [sample.uv[0] + by[0], sample.uv[1] + by[1]]));
        }
        // Samples in one line are one step.
        let mut straight: Vec<[f64; 2]> = Vec::with_capacity(walk.len());
        for at in walk {
            if let [.., a, b] = straight[..] {
                let (p, q) = ([b[0] - a[0], b[1] - a[1]], [at[0] - b[0], at[1] - b[1]]);
                let size = (p[0].abs() + p[1].abs()) * (q[0].abs() + q[1].abs());
                if (p[0] * q[1] - p[1] * q[0]).abs() <= 1e-12 * size && p[0] * q[0] + p[1] * q[1] >= 0.0 {
                    straight.pop();
                }
            }
            straight.push(at);
        }
        walks.push(straight);
    }
    walks
}

/// The sums over one face, about `middle`, or none when its surface or outline is not one
/// this reads. `spent` counts the points looked at.
fn over(face: &DisplayFace<String>, middle: Vec3, spent: &mut u64) -> Option<Sums> {
    let mut walks = walks(face);
    // How far each walk ends from where it began, by axis. One that goes round a period can be
    // summed across the other parameter, where the walks together come back.
    let mut open = [false; 2];
    let mut total = [0.0; 2];
    for walk in &mut walks {
        let (first, last) = (*walk.first()?, *walk.last()?);
        let round = [0, 1].map(|axis| {
            let gap = last[axis] - first[axis];
            total[axis] += gap;
            face.periods[axis].is_some_and(|period| {
                let turns = (gap / period).round();
                turns != 0.0 && (gap - turns * period).abs() <= 1e-6 * period
            })
        });
        open = [open[0] || round[0], open[1] || round[1]];
        if round == [false; 2] {
            walk.push(first);
        }
    }
    let inner = match open {
        [false, _] => 0,
        [true, false] => 1,
        [true, true] => return None,
    };
    let outer = 1 - inner;
    if open[outer] && total[outer].abs() > 1e-6 {
        return None;
    }
    let from = walks.iter().flatten().map(|at| at[inner]).fold(f64::INFINITY, f64::min);
    if !from.is_finite() {
        return None;
    }
    if let DisplaySurface::BSpline(spline) = &face.surface {
        // A spline is only known between its ends.
        for axis in 0..2 {
            let (low, high) = (*spline.knots[axis].first()?, *spline.knots[axis].last()?);
            let slack = 1e-7 * (high - low);
            if walks.iter().flatten().any(|at| at[axis] < low - slack || at[axis] > high + slack) {
                return None;
            }
        }
    }
    let mut carrier = Carrier::new(&face.surface, inner)?;
    let (along, across) = (breaks(&face.surface, inner), breaks(&face.surface, outer));
    let mut sums = [0.0; SUMS];
    for step in walks.iter().flat_map(|walk| walk.windows(2)) {
        let (a, b) = (step[0], step[1]);
        let far = b[outer] - a[outer];
        if far == 0.0 {
            continue;
        }
        let share = |axis: usize, places: Vec<f64>| {
            let (a, wide) = (a[axis], b[axis] - a[axis]);
            places.into_iter().map(move |place| (place - a) / wide)
        };
        let mut cuts: Vec<f64> = share(outer, across.between(a[outer].min(b[outer]), a[outer].max(b[outer])))
            .chain(share(inner, along.between(a[inner].min(b[inner]), a[inner].max(b[inner]))))
            .filter(|t| *t > 0.0 && *t < 1.0)
            .chain([0.0, 1.0])
            .collect();
        cuts.sort_by(f64::total_cmp);
        for piece in cuts.windows(2) {
            let (centre, half) = ((piece[0] + piece[1]) / 2.0, (piece[1] - piece[0]) / 2.0);
            for (node, weight) in GAUSS {
                let t = centre + half * node;
                let at = [0, 1].map(|axis| a[axis] + (b[axis] - a[axis]) * t);
                let times = weight * half * far;
                if at[inner] > from && times != 0.0 {
                    carrier.hold(at[outer]);
                    let line = line(&carrier, &along, from, at[inner], middle, spent);
                    add(&mut sums, &line, times);
                }
            }
        }
    }
    // Which way round the outline runs: about its inside, and with the face or against it.
    let inside = if sums[SUMS - 1] < 0.0 { -1.0 } else { 1.0 };
    let facing = if face.reversed { -inside } else { inside };
    for (k, sum) in sums.iter_mut().enumerate() {
        *sum *= if k < 13 { facing } else { inside };
    }
    (sums[SUMS - 1] > 0.0 && sums.iter().all(|sum| sum.is_finite())).then_some(sums)
}

/// The integrals along one line of the inner parameter.
fn line(carrier: &Carrier<'_>, breaks: &Breaks<'_>, from: f64, to: f64, middle: Vec3, spent: &mut u64) -> Sums {
    let mut sums = [0.0; SUMS];
    let mut start = from;
    for end in breaks.between(from, to).into_iter().chain([to]) {
        let (centre, half) = ((start + end) / 2.0, (end - start) / 2.0);
        for (node, weight) in GAUSS {
            let [point, along_u, along_v] = carrier.at(centre + half * node);
            let (p, n) = (point - middle, along_u.cross(along_v));
            let (x, m) = ([p.x, p.y, p.z], [n.x, n.y, n.z]);
            let size = n.length();
            let mut here = [0.0; SUMS];
            here[..3].copy_from_slice(&m);
            here[3] = p.dot(n) / 3.0;
            for i in 0..3 {
                here[4 + i] = x[i] * x[i] * m[i] / 2.0;
                here[14 + i] = x[i] * size;
            }
            for (k, (i, j)) in SECOND.into_iter().enumerate() {
                here[7 + k] = if i == j { x[i].powi(3) * m[i] / 3.0 } else { x[i] * x[i] * x[j] * m[i] / 2.0 };
            }
            here[13] = size;
            here[17] = 1.0;
            add(&mut sums, &here, weight * half);
        }
        *spent += GAUSS.len() as u64;
        start = end;
    }
    sums
}

/// A built body measured on its own faces, or none where this cannot read one of them.
pub(super) fn measure(body: &NumericalBody, dec: &mut Decider) -> Result<Option<Measured>, Refusal> {
    let options = DisplayOptions { chord_tolerance: CHORD, ..DisplayOptions::default() };
    let Ok(described) = describe_numerical_body(body, &options) else { return Ok(None) };
    sum(&described, body.options().tolerance_mm.to_f64_nearest(), dec)
}

fn sum(
    described: &DisplayDescription<String, String>,
    tolerance: f64,
    dec: &mut Decider,
) -> Result<Option<Measured>, Refusal> {
    let outline = || described.edges.iter().flat_map(|edge| edge.points.iter().copied().map(Vec3::from));
    let around = bounds(outline(), 0.0);
    let middle = (around.min + around.max) * 0.5;
    let origin = Vec3::from(described.origin);
    let mut whole = [0.0; SUMS];
    let mut faces = BTreeMap::new();
    for face in &described.faces {
        let mut spent = 0;
        let Some(sums) = over(face, middle, &mut spent) else { return Ok(None) };
        dec.charge_work(spent)?;
        add(&mut whole, &sums, 1.0);
        let moment = Vec3::new(sums[14], sums[15], sums[16]);
        faces.insert(face.face.clone(), (sums[13], origin + middle + moment * (1.0 / sums[13])));
    }
    let (volume, area) = (whole[3], whole[13]);
    let length: f64 = described
        .edges
        .iter()
        .flat_map(|edge| edge.points.windows(2))
        .map(|pair| Vec3::from(pair[0]).distance(Vec3::from(pair[1])))
        .sum();
    // Neighbours follow their edge to within the chord, so what is left of the normals is a
    // sliver along the edges at most.
    let left = Vec3::new(whole[0], whole[1], whole[2]).length();
    if !(volume > 0.0 && left <= 1e-9 * area + length * (CHORD + tolerance)) {
        return Ok(None);
    }
    let reach = (around.max - around.min).length() * 0.5;
    let mut moments = Moments::about(origin + middle);
    moments.volume = volume;
    moments.first = Vec3::new(whole[4], whole[5], whole[6]);
    moments.second.copy_from_slice(&whole[7..13]);
    moments.area = area;
    let Ok(mut mass) = moments.properties() else { return Ok(None) };
    // The faces are within the body's tolerance of the shape asked for, and a curved outline
    // leaves out a sliver two thirds as wide as the chord at most.
    let error = left * reach + area * tolerance + length * CHORD * (2.0 / 3.0) * reach;
    mass.volume = mass.volume.marked(MassEstimate { volume_error: Some(error / volume) });
    Ok(Some(Measured { mass, faces: Faces::Measured(faces), settled: true }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(got: f64, wanted: f64, within: f64, what: &str) {
        assert!((got - wanted).abs() <= within, "{what}: {got}, not {wanted}");
    }

    /// A block with a round boss on it, a 2 mm round where they meet and four rounded sides:
    /// planes with curved outlines and holes, cylinders and a torus that go all the way round.
    /// The exact body has the same numbers.
    #[test]
    fn a_built_body_has_the_numbers_of_the_exact_one() {
        let k = crate::CatallaxKernel::new();
        let rise = |height: f64| Extrude { distance: height, direction: None };
        let sketch =
            |name: &str, profile: Profile| k.create_body_from_profile(&OpTag::new(name), &profile).unwrap().body;
        let block = sketch("p", Profile::rectangle(Plane::XY, Point2::new(20.0, 15.0), 40.0, 30.0));
        let block = k.extrude(&OpTag::new("block"), block, &rise(10.0)).unwrap().body;
        let top = Plane::XY.with_origin(Vec3::new(20.0, 15.0, 10.0));
        let boss = sketch("q", Profile::circle(top, Point2::new(0.0, 0.0), 8.0));
        let boss = k.extrude(&OpTag::new("boss"), boss, &rise(12.0)).unwrap().body;
        let joined = k.boolean(&OpTag::new("joined"), BooleanOp::Union, block, boss).unwrap();
        let meets = joined.record.edges.created.clone();
        let rounded = k.fillet(&OpTag::new("meets"), joined.body, &meets, 2.0).unwrap().body;
        let upright = k.topology(rounded).unwrap().edges;
        let upright: Vec<EdgeId> = upright.iter().filter(|e| (e.midpoint.z - 5.0).abs() < 1e-9).map(|e| e.id).collect();
        assert_eq!(upright.len(), 4);
        let rounded = k.fillet(&OpTag::new("sides"), rounded, &upright, 3.0).unwrap().body;
        let exact = k.mass_properties(rounded).unwrap();

        let solid = k.solid(rounded).unwrap();
        let built = solid.app.checkpoint.built();
        let options = catallax_app::NumericalOptions::default();
        let mut dec = Decider::default();
        let (definition, trims) = catallax_features::numerical_embedding::definition_from_exact_model(
            &built.model,
            built.result,
            "boss".into(),
            &options.tolerance_mm,
            &mut dec,
        )
        .unwrap();
        let body = catallax_topology::numerical::build_with_native_trims(definition, trims, options, &mut dec).unwrap();
        let measured = measure(&body, &mut dec).unwrap().expect("every face is of a known kind");
        let mass = measured.mass;
        close(mass.volume.without_mark(), exact.volume.without_mark(), 5e-6 * exact.volume.without_mark(), "volume");
        close(mass.area, exact.area, 5e-6 * exact.area, "area");
        assert!(mass.centroid.distance(exact.centroid) < 1e-4, "{:?} {:?}", mass.centroid, exact.centroid);
        let share = mass.estimate().and_then(|estimate| estimate.volume_error).unwrap();
        close(
            mass.volume.without_mark(),
            exact.volume.without_mark(),
            share * mass.volume.without_mark(),
            "the stated error covers it",
        );
        let (got, wanted) = (mass.inertia.unwrap(), exact.inertia.unwrap());
        for (i, j) in [(0, 0), (1, 1), (2, 2), (0, 1), (1, 2), (0, 2)] {
            close(got[i][j], wanted[i][j], 1e-5 * wanted[0][0], "inertia");
        }
        let Faces::Measured(faces) = measured.faces else { panic!("measured face by face") };
        close(faces.values().map(|(area, _)| area).sum(), mass.area, 1e-9 * mass.area, "the faces' areas");
    }

    /// One outline once round a pole does not tell on which side of it the face lies, so such a
    /// face is left to the walk over the display.
    #[test]
    fn an_outline_once_round_a_pole_is_not_read() {
        use catallax_mesh::float::{DisplayEdgeUse, DisplayFrame, DisplayLoop, DisplayTrimSample};
        let frame = DisplayFrame { origin: [0.0; 3], x: [1.0, 0.0, 0.0], y: [0.0, 1.0, 0.0], z: [0.0, 0.0, 1.0] };
        let tilted = |step: usize| {
            let turn = step as f64 / 32.0;
            DisplayTrimSample { point: step, uv: [turn, 0.1 + 0.03 * (turn * TAU).cos()] }
        };
        let around = DisplayEdgeUse { edge: 0, samples: (0..=32).map(tilted).collect() };
        let cap = DisplayFace {
            face: "cap".to_owned(),
            reversed: false,
            surface: DisplaySurface::Sphere { frame, radius: 10.0 },
            bounds: [[0.0, 1.0], [-0.25, 0.25]],
            periods: [Some(1.0), None],
            loops: vec![DisplayLoop { uses: vec![around], vertex: None }],
        };
        assert!(over(&cap, Vec3::ZERO, &mut 0).is_none());
    }

    /// The palm stone of the freeform plan, six spline faces. Its volume was worked out there
    /// by another program, and the stone is the same on both sides of every axis.
    #[test]
    fn a_freeform_body_has_the_volume_worked_out_for_it() {
        let [x, y, z] = [65.515, 39.309, 33.353];
        let points =
            [[-x, -y, z], [x, -y, z], [x, y, z], [-x, y, z], [-x, -y, -z], [-x, y, -z], [x, y, -z], [x, -y, -z]];
        let cage = Cage::from_json(
            &serde_json::json!({
                "form": 1,
                "points": points.map(|p| p.map(|v| v.to_string())),
                "point_ids": [1, 2, 3, 4, 5, 6, 7, 8],
                "faces": [[0, 1, 2, 3], [4, 5, 6, 7], [4, 7, 1, 0], [5, 3, 2, 6], [7, 6, 2, 1], [4, 0, 3, 5]],
                "face_ids": [9, 10, 11, 12, 13, 14],
                "next_id": 15,
                "mirror": [],
            })
            .to_string(),
        )
        .unwrap();
        let kernel = crate::CatallaxKernel::new();
        let stone = kernel.form_solid(&OpTag::new("stone"), &cage).unwrap().body;
        let mass = kernel.mass_properties(stone).unwrap();
        close(mass.volume.without_mark(), 225_057.16, 0.02, "volume");
        assert!(mass.centroid.length() < 1e-6, "{:?}", mass.centroid);
        let share = mass.estimate().and_then(|estimate| estimate.volume_error).unwrap();
        assert!(share < 1e-4, "{share}");
    }
}

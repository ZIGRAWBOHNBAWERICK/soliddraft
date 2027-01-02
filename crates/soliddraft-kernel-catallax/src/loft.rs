//! Exact loft recipes and plain messages for Catallax's typed refusals.

use catallax_numbers::Rational;
use catallax_recipe::{ElementId, LoftSection, Number, Operation};
use catallax_shapes::{Curve, PointDef, Surface};
use catallax_topology::{Loop, Sense};
use serde_json::{Value, json};
use soliddraft_kernel_api::drawing::Curve3;
use soliddraft_kernel_api::*;

/// A flat face of a body known only within a tolerance, as a sketch profile on the
/// face's plane. Straight edges stay lines and arcs stay arcs. Any other curve stays a
/// curve, as Bezier pieces within `FOLLOWED_MM` of it.
///
/// A file gives the curves of a boundary in the direction each was written in, so they
/// are put end to end here, turned round where needed, and closed where the file left
/// their ends apart by no more than its tolerance.
pub(super) fn held_face_profile(face: &FaceInfo, loops: Vec<Vec<Curve3>>) -> KernelResult<Profile> {
    let refuse = || {
        KernelError::InvalidInput(
            "Loft can use only a flat face here. Pick a flat face or use a closed sketch for this profile".into(),
        )
    };
    let unreadable = || {
        KernelError::InvalidInput(
            "Loft could not read the outline of this face. Use a closed sketch for this profile".into(),
        )
    };
    if face.surface != SurfaceKind::Plane {
        return Err(refuse());
    }
    let normal = face.normal.and_then(Vec3::normalized).ok_or_else(refuse)?;
    let origin = face.centroid;
    let axis = [Vec3::X, Vec3::Y, Vec3::Z]
        .into_iter()
        .min_by(|a, b| normal.dot(*a).abs().total_cmp(&normal.dot(*b).abs()))
        .expect("three axes");
    let x_dir = (axis - normal * axis.dot(normal)).normalized().ok_or_else(refuse)?;
    let plane = Plane { origin, normal, x_dir };
    let y_dir = plane.y_dir();
    let flat = |p: Vec3| {
        let d = p - origin;
        Point2::new(d.dot(x_dir), d.dot(y_dir))
    };
    // The widest gap between two curves of one boundary that is taken for closed.
    let reach = match &face.accuracy {
        FaceAccuracy::Approximate { tolerance_mm } => (2.0 * tolerance_mm).max(WIDEST_JOIN_MM),
        FaceAccuracy::Fitted { max_deviation_mm } => (2.0 * max_deviation_mm).max(WIDEST_JOIN_MM),
        FaceAccuracy::Exact | FaceAccuracy::Unknown => WIDEST_JOIN_MM,
    };
    let mut profile_loops = Vec::new();
    for chain in loops {
        // A sketch runs its outline counter-clockwise about its normal, and its holes
        // the other way; a loft pairs the two profiles point for point along them.
        let mut chain = end_to_end(chain);
        if (turning(&chain, &flat) < 0.0) == profile_loops.is_empty() {
            chain.reverse();
            chain = chain.iter().map(Curve3::reversed).collect();
        }
        let mut segments = Vec::new();
        for curve in chain {
            flat_segments(&curve, normal, &flat, &mut segments);
        }
        if segments.is_empty() {
            continue;
        }
        close(&mut segments, reach).ok_or_else(unreadable)?;
        profile_loops.push(soliddraft_kernel_api::Loop(segments));
    }
    let mut loops = profile_loops.into_iter();
    let outer = loops.next().ok_or_else(unreadable)?;
    let profile = Profile { plane, outer, holes: loops.collect() };
    profile.check().map_err(|error| {
        log::warn!("Loft from a face: {error}");
        unreadable()
    })?;
    Ok(profile)
}

/// How far a Bezier piece of a face outline may be from the curve it follows.
const FOLLOWED_MM: f64 = 1e-6;

/// The widest gap between the ends of two curves of a boundary that is closed whatever
/// the body's tolerance says.
const WIDEST_JOIN_MM: f64 = 0.05;

/// The curves of one boundary, each starting where the one before it ends.
fn end_to_end(mut curves: Vec<Curve3>) -> Vec<Curve3> {
    if curves.len() < 2 {
        return curves;
    }
    let mut first = curves.remove(0);
    let nearest = |p: Vec3, curves: &[Curve3]| {
        curves.iter().map(|c| p.distance(c.start()).min(p.distance(c.end()))).fold(f64::INFINITY, f64::min)
    };
    if nearest(first.start(), &curves) < nearest(first.end(), &curves) {
        first = first.reversed();
    }
    let mut chain = vec![first];
    while !curves.is_empty() {
        let end = chain[chain.len() - 1].end();
        let (at, turned) = curves
            .iter()
            .enumerate()
            .flat_map(|(i, c)| [(i, false, end.distance(c.start())), (i, true, end.distance(c.end()))])
            .min_by(|a, b| a.2.total_cmp(&b.2))
            .map(|(i, turned, _)| (i, turned))
            .expect("a curve is left");
        let next = curves.remove(at);
        chain.push(if turned { next.reversed() } else { next });
    }
    chain
}

/// Twice the area a boundary goes round on the face's plane, positive where it runs
/// counter-clockwise.
fn turning(chain: &[Curve3], flat: &dyn Fn(Vec3) -> Point2) -> f64 {
    let points: Vec<Point2> =
        chain.iter().flat_map(|curve| (0..16).map(|step| flat(curve.point_at(f64::from(step) / 16.0)))).collect();
    let next = points.iter().cycle().skip(1);
    points.iter().zip(next).map(|(a, b)| a.u * b.v - b.u * a.v).sum()
}

/// One curve of a boundary as segments on the face's plane.
fn flat_segments(curve: &Curve3, normal: Vec3, flat: &dyn Fn(Vec3) -> Point2, segments: &mut Vec<Segment>) {
    let apart = |a: Point2, b: Point2| (a.u - b.u).hypot(a.v - b.v) > PROFILE_JOIN_TOLERANCE;
    let line = |from: Vec3, to: Vec3, segments: &mut Vec<Segment>| {
        let (from, to) = (flat(from), flat(to));
        if apart(from, to) {
            segments.push(Segment::Line { from, to });
        }
    };
    match curve {
        Curve3::Line { a, b } => line(*a, *b, segments),
        Curve3::Polyline { points } => {
            for pair in points.windows(2) {
                line(pair[0], pair[1], segments);
            }
        }
        Curve3::Circle { center, radius, .. } => {
            segments.push(Segment::Circle { center: flat(*center), radius: *radius });
        }
        Curve3::Arc { center, normal: about, radius, start_deg, end_deg, .. } => {
            if (end_deg - start_deg).abs() >= 360.0 - 1e-9 {
                segments.push(Segment::Circle { center: flat(*center), radius: *radius });
                return;
            }
            let (from, to) = (flat(curve.start()), flat(curve.end()));
            if apart(from, to) {
                let clockwise = (about.dot(normal) < 0.0) != (end_deg < start_deg);
                segments.push(Segment::Arc { center: flat(*center), from, to, clockwise });
            }
        }
        Curve3::Nurbs { degree, knots, points, weights } => {
            // A spline that is a straight line or an arc is one.
            let simple = curve.simplified(FOLLOWED_MM);
            if !matches!(simple, Curve3::Nurbs { .. }) && !curve.is_closed(PROFILE_JOIN_TOLERANCE) {
                flat_segments(&simple, normal, flat, segments);
                return;
            }
            // Between two knots a spline is one smooth piece.
            let (degree, last) = (*degree as usize, points.len());
            let domain = knots.get(degree).zip(knots.get(last)).map_or((0.0, 1.0), |(a, b)| (*a, *b));
            let width = domain.1 - domain.0;
            let mut breaks: Vec<f64> = vec![0.0];
            breaks.extend(knots.iter().filter(|k| **k > domain.0 && **k < domain.1).map(|k| (k - domain.0) / width));
            breaks.push(1.0);
            breaks.dedup_by(|a, b| (*a - *b).abs() <= 1e-9);
            // A curve of one straight piece between its knots needs no controls.
            let straight = degree == 1 && weights.windows(2).all(|w| w[0] == w[1]);
            for pair in breaks.windows(2) {
                if straight {
                    line(curve.point_at(pair[0]), curve.point_at(pair[1]), segments);
                } else {
                    bezier_pieces(curve, [pair[0], pair[1]], 0, flat, segments);
                }
            }
        }
    }
}

/// The stretch of `curve` between two parameters as cubic Bezier pieces within
/// `FOLLOWED_MM` of it. A cubic polynomial stretch comes back as it is.
fn bezier_pieces(
    curve: &Curve3,
    [a, b]: [f64; 2],
    depth: u32,
    flat: &dyn Fn(Vec3) -> Point2,
    segments: &mut Vec<Segment>,
) {
    let width = b - a;
    let h = width * 1e-5;
    let [from, to] = [a, b].map(|t| curve.point_at(t));
    // The curve's rate at each end, read from inside the stretch.
    let leaves = (curve.point_at(a + h) * 4.0 - from * 3.0 - curve.point_at(a + 2.0 * h)) * (0.5 / h);
    let arrives = (to * 3.0 - curve.point_at(b - h) * 4.0 + curve.point_at(b - 2.0 * h)) * (0.5 / h);
    let controls = [from + leaves * (width / 3.0), to - arrives * (width / 3.0)];
    let bezier = |s: f64| {
        let r = 1.0 - s;
        from * (r * r * r) + controls[0] * (3.0 * r * r * s) + controls[1] * (3.0 * r * s * s) + to * (s * s * s)
    };
    // A closed stretch is parted whatever it follows: a segment has two ends.
    let follows = from.distance(to) > PROFILE_JOIN_TOLERANCE
        && [0.2, 0.4, 0.6, 0.8].into_iter().all(|s| bezier(s).distance(curve.point_at(a + s * width)) <= FOLLOWED_MM);
    if follows || depth >= 10 {
        let [from, first, second, to] = [from, controls[0], controls[1], to].map(flat);
        segments.push(Segment::Bezier { from, controls: BezierControls::Cubic([first, second]), to });
    } else {
        let middle = 0.5 * (a + b);
        bezier_pieces(curve, [a, middle], depth + 1, flat, segments);
        bezier_pieces(curve, [middle, b], depth + 1, flat, segments);
    }
}

/// Makes each segment start where the one before it ends, or gives `None` where two
/// ends are farther apart than `reach`. An arc keeps both of its new ends on one circle.
fn close(segments: &mut [Segment], reach: f64) -> Option<()> {
    let count = segments.len();
    if matches!(segments, [Segment::Circle { .. }]) {
        return Some(());
    }
    for i in 0..count {
        let next = (i + 1) % count;
        let (end, start) = (segments[i].end(), segments[next].start());
        let gap = (end.u - start.u).hypot(end.v - start.v);
        if gap == 0.0 {
            continue;
        }
        if gap > reach {
            return None;
        }
        // An arc's own end is on its circle; a line or a Bezier piece follows it.
        let joint = match (&segments[i], &segments[next]) {
            (Segment::Arc { .. }, Segment::Line { .. } | Segment::Bezier { .. }) => end,
            (Segment::Line { .. } | Segment::Bezier { .. }, Segment::Arc { .. }) => start,
            _ => Point2::new(0.5 * (end.u + start.u), 0.5 * (end.v + start.v)),
        };
        move_end(&mut segments[i], joint, false);
        move_end(&mut segments[next], joint, true);
    }
    Some(())
}

/// Moves one end of a segment, with the control beside it.
fn move_end(segment: &mut Segment, to_place: Point2, at_start: bool) {
    let shifted = |p: &mut Point2, by: Point2| *p = Point2::new(p.u + by.u, p.v + by.v);
    match segment {
        Segment::Line { from, to } => *(if at_start { from } else { to }) = to_place,
        Segment::Bezier { from, controls, to } => {
            let end = if at_start { from } else { to };
            let by = Point2::new(to_place.u - end.u, to_place.v - end.v);
            *end = to_place;
            match controls {
                BezierControls::Quadratic([only]) => shifted(only, by),
                BezierControls::Cubic(both) => shifted(&mut both[usize::from(!at_start)], by),
            }
        }
        Segment::Arc { center, from, to, .. } => {
            *(if at_start { &mut *from } else { &mut *to }) = to_place;
            // The centre nearest the old one that is as far from both ends.
            let middle = Point2::new(0.5 * (from.u + to.u), 0.5 * (from.v + to.v));
            let (du, dv) = (to.u - from.u, to.v - from.v);
            let length = du.hypot(dv);
            if length > 0.0 {
                let across = Point2::new(-dv / length, du / length);
                let along = (center.u - middle.u) * across.u + (center.v - middle.v) * across.v;
                *center = Point2::new(middle.u + across.u * along, middle.v + across.v * along);
            }
        }
        Segment::Circle { .. } | Segment::Ellipse { .. } | Segment::EllipticArc { .. } => {}
    }
}

use crate::Solid;

pub(super) fn refusal(code: &str) -> KernelError {
    let message = match code {
        "recipe.loft-sections" | "loft.sections" => "Loft needs at least two profiles in order",
        "loft.rail" | "loft.rail-kind" | "sweep.numerical-definition" => {
            "Make each guide one line, spline or arc of less than a half turn"
        }
        "loft.rails-unsupported" => "Use sixteen guides or fewer",
        "loft.rails-meet" => "Start each guide at a different point of the first profile",
        "loft.rails-in-line" => "Three or more guides cross a profile along one straight line. Move one of them off it",
        "loft.rails-too-close" => "Two guides are too close together. Move them apart",
        code if code.starts_with("loft.rail") => "Make each guide meet every profile in order",
        "recipe.loft-starts" | "recipe.loft-loops" | "loft.incompatible-sections" | "loft.incompatible-nesting" => {
            "Loft profiles need matching closed regions and holes in the same order"
        }
        "loft.admissibility-unproven" => {
            "Loft could not form a solid from these profiles without crossing or folding. Try simpler profiles or change their order"
        }
        "loft.legacy-parameterization" => "This loft uses an older definition. Create the loft again",
        "application.work-limit" | "numbers.resource-limit" => {
            "Loft could not finish checking these profiles. Try fewer or simpler profiles"
        }
        _ => "Loft could not build a solid from these profiles. Try simpler profiles or change their order",
    };
    KernelError::InvalidInput(message.into())
}

/// Chooses correspondence starts from the converted sketches, never from display edges.
///
/// Catallax's section matching proposal keeps the starts of the first section it is given
/// and starts every other loop where its points best match those, so a profile drawn or read
/// from a face starting at another corner lofts straight instead of twisting. It is given the
/// section of the fewest pieces first: a circle has one start, and a face of several corners
/// can be turned to meet it, where the other way round the sides twist until they cross.
///
/// Guides decide instead where they meet the profiles at corners: see [`follow_guides`].
pub(super) fn operation(
    profiles: &[String],
    shape: LoftShape,
    recipe: &catallax_recipe::Recipe,
    rails: Vec<catallax_recipe::StepId>,
    guides: &[Sweep],
) -> KernelResult<Operation> {
    let ids = profiles
        .iter()
        .map(|s| catallax_recipe::StepId::new(s.clone()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| refusal("loft.incompatible-sections"))?;
    let pieces = |id: &catallax_recipe::StepId| {
        profile_corners(recipe, id).map_or(usize::MAX, |loops| loops.iter().map(|lp| lp.ids.len()).sum())
    };
    let fewest = (0..ids.len()).min_by_key(|&at| pieces(&ids[at])).unwrap_or(0);
    let mut matched = ids.clone();
    if fewest > 0 {
        matched.swap(0, fewest);
    }
    let proposal =
        catallax_features::loft_proposal::propose(recipe, &matched, &mut catallax_numbers::Decider::default())
            .map_err(|_| refusal("loft.incompatible-sections"))?;
    let mut sections = proposal.sections;
    if fewest > 0 {
        sections.swap(0, fewest);
    }
    follow_guides(&mut sections, recipe, guides);
    let mut op = json!({"op":"loft","sections":sections,"shape":shape});
    if !rails.is_empty() {
        op["rails"] = json!(rails);
    }
    serde_json::from_value(op).map_err(|_| refusal("loft.incompatible-sections"))
}

/// How far, in millimetres, a profile's corner may lie from a guide and still be the
/// corner it passes through. Corners of one profile lie much further apart.
const ON_GUIDE_MM: f64 = 1e-3;

/// Points sampled along each piece of a guide, to find the corners it passes.
const GUIDE_SAMPLES: usize = 256;

type P = [f64; 3];

/// One loop of a profile: its segments' ids, and the corner each segment starts at.
struct Corners {
    ids: Vec<String>,
    at: Vec<P>,
}

/// A recipe number, written as a decimal or a fraction, as a float.
fn number(value: &Value) -> Option<f64> {
    match value {
        Value::String(text) => match text.split_once('/') {
            Some((p, q)) => Some(p.trim().parse::<f64>().ok()? / q.trim().parse::<f64>().ok()?),
            None => text.trim().parse().ok(),
        },
        other => other.as_f64(),
    }
}

/// The corners of each loop of a profile sketch, in model millimetres. A loop with a
/// closed curve, such as a full circle, has none.
fn profile_corners(recipe: &catallax_recipe::Recipe, profile: &catallax_recipe::StepId) -> Option<Vec<Corners>> {
    let step = recipe.step(profile)?;
    let sketch = serde_json::to_value(&step.op).ok()?;
    let rotation: Vec<f64> = sketch["plane"]["rotation"].as_array()?.iter().map(number).collect::<Option<_>>()?;
    let origin: Vec<f64> = sketch["plane"]["translation"].as_array()?.iter().map(number).collect::<Option<_>>()?;
    let [w, x, y, z] = rotation[..] else { return None };
    let [ox, oy, oz] = origin[..] else { return None };
    let n = (w * w + x * x + y * y + z * z).sqrt();
    let (w, x, y, z) = (w / n, x / n, y / n, z / n);
    // The plane's local x and y axes in the model.
    let u = [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y + w * z), 2.0 * (x * z - w * y)];
    let v = [2.0 * (x * y - w * z), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z + w * x)];
    let place = |p: &Value| -> Option<P> {
        let (a, b) = (number(&p[0])?, number(&p[1])?);
        Some([ox + a * u[0] + b * v[0], oy + a * u[1] + b * v[1], oz + a * u[2] + b * v[2]])
    };
    let mut loops = Vec::new();
    for segments in sketch["loops"].as_array()? {
        let segments = segments.as_array()?;
        let ends: Option<Vec<P>> = segments.iter().map(|s| place(&s["to"])).collect();
        let ids: Option<Vec<String>> = segments.iter().map(|s| s["id"].as_str().map(str::to_owned)).collect();
        let (Some(ends), Some(ids)) = (ends, ids) else {
            loops.push(Corners { ids: Vec::new(), at: Vec::new() });
            continue;
        };
        // Each segment starts where the one before it ends.
        let at = (0..ends.len()).map(|i| ends[(i + ends.len() - 1) % ends.len()]).collect();
        loops.push(Corners { ids, at });
    }
    Some(loops)
}

/// How far `point` lies from the polyline through `line`.
fn distance_to(point: P, line: &[P]) -> f64 {
    let sub = |a: P, b: P| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let dot = |a: P, b: P| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    line.windows(2)
        .map(|pair| {
            let (a, b) = (pair[0], pair[1]);
            let (ab, ap) = (sub(b, a), sub(point, a));
            let t = if dot(ab, ab) > 0.0 { (dot(ap, ab) / dot(ab, ab)).clamp(0.0, 1.0) } else { 0.0 };
            let d = sub(ap, [ab[0] * t, ab[1] * t, ab[2] * t]);
            dot(d, d).sqrt()
        })
        .fold(f64::INFINITY, f64::min)
}

/// Starts each later loop where the guides say. A guide that starts at a corner of the
/// first profile passes through the corresponding corner of every later one, so a later
/// loop that the guide meets at a corner starts as many corners before it as the first
/// loop's start is before the guide's start. Two guides through opposite corners of
/// squares a quarter turn apart so turn the loft with them. Where no guide meets
/// corners of both loops, the proposal's start stays; guides that disagree are left to
/// Catallax, which refuses them.
fn follow_guides(sections: &mut [LoftSection], recipe: &catallax_recipe::Recipe, guides: &[Sweep]) {
    let corners: Vec<Option<Vec<Corners>>> = sections.iter().map(|s| profile_corners(recipe, &s.profile)).collect();
    let Some(first) = &corners[0] else { return };
    let loop_of = |loops: &[Corners], start: &ElementId| {
        loops.iter().enumerate().find_map(|(i, l)| Some((i, l.ids.iter().position(|id| id == start.as_str())?)))
    };
    let mut decided = vec![vec![false; sections[0].start.len()]; sections.len()];
    // The first section keeps its starts: only later ones move.
    let first_starts = sections[0].start.clone();
    for guide in guides {
        let line = guide.points(GUIDE_SAMPLES);
        for (place, first_start) in first_starts.iter().enumerate() {
            let Some((l0, s0)) = loop_of(first, first_start) else { continue };
            let lp = &first[l0];
            let Some(k0) = lp.at.iter().position(|p| distance_to(*p, &[guide.start, guide.start]) <= ON_GUIDE_MM)
            else {
                continue;
            };
            let n = lp.at.len();
            let behind = (k0 + n - s0) % n;
            for (i, section) in sections.iter_mut().enumerate().skip(1) {
                let Some(loops) = &corners[i] else { continue };
                let Some(start) = section.start.get(place) else { continue };
                let Some((m, _)) = loop_of(loops, start) else { continue };
                let target = &loops[m];
                let on: Vec<usize> =
                    (0..target.at.len()).filter(|c| distance_to(target.at[*c], &line) <= ON_GUIDE_MM).collect();
                if decided[i][place] || target.at.len() != n || on.len() != 1 {
                    continue;
                }
                let Ok(id) = ElementId::new(target.ids[(on[0] + n - behind) % n].clone()) else { continue };
                section.start[place] = id;
                decided[i][place] = true;
            }
        }
    }
}

/// Retains rational boundaries of lines, arcs and full circles without using a display mesh.
pub(super) fn face_profile(solid: &Solid, body: BodyId, face: FaceId) -> KernelResult<Value> {
    let unsupported = || {
        KernelError::InvalidInput(
            "Loft cannot read an exact profile of lines and arcs from this face. Use a closed sketch for this profile"
                .into(),
        )
    };
    let id = solid
        .ids
        .faces
        .iter()
        .find_map(|(native, app)| (*app == face).then_some(*native))
        .ok_or(KernelError::UnknownFace { body, face })?;
    let model = &solid.app.checkpoint.built().model;
    let f = model.face(id);
    let Surface::Plane(plane) = model.geom().surface(f.surface) else { return Err(unsupported()) };
    let normal = &plane.normal;
    let squared = normal.dot(normal);
    let length = crate::native::sqrt(squared.rational_ref().ok_or_else(unsupported)?).ok_or_else(unsupported)?;
    let [nx, ny, nz] = normal.rational_components().ok_or_else(unsupported)?;
    let quaternion = if nx.is_zero() && ny.is_zero() && nz.sign() == catallax_numbers::Sign::Negative {
        [Rational::zero(), Rational::one(), Rational::zero(), Rational::zero()]
    } else {
        [&length + nz, -ny.clone(), nx.clone(), Rational::zero()]
    };
    let [w, x, y, z] = quaternion.clone();
    let rotation = catallax_shapes::Rotation::from_quaternion(w, x, y, z).map_err(|_| unsupported())?;
    let inverse = rotation.inverse();
    let translation = [&plane.origin.x, &plane.origin.y, &plane.origin.z].map(|v| v.rational_ref().cloned());
    let [Some(tx), Some(ty), Some(tz)] = translation else { return Err(unsupported()) };
    let translation = [tx, ty, tz].map(Number::new);
    let rotation = quaternion.map(Number::new);
    let project = |p: &catallax_shapes::Point3| -> KernelResult<Value> {
        let local = inverse.apply(&p.minus(&plane.origin));
        let [x, y, z] = local.rational_components().ok_or_else(unsupported)?;
        if !z.is_zero() {
            return Err(unsupported());
        }
        Ok(json!([Number::new(x.clone()), Number::new(y.clone())]))
    };
    let mut loops = Vec::new();
    for (li, boundary) in f.loops.iter().enumerate() {
        let Loop::Coedges(coedges) = model.loop_(*boundary) else { return Err(unsupported()) };
        let mut segments = Vec::new();
        for (si, coedge) in coedges.iter().enumerate() {
            let c = model.coedge(*coedge);
            let e = model.edge(c.edge);
            let name = format!("l{li}s{si}");
            match model.geom().curve(e.curve) {
                Curve::Line(_) => {
                    let end = if c.sense == Sense::Same { e.end } else { e.start }.ok_or_else(unsupported)?;
                    let PointDef::Explicit(point) = model.geom().point(model.vertex(end).point) else {
                        return Err(unsupported());
                    };
                    segments.push(json!({"kind":"line","id":name,"to":project(point)?}));
                }
                Curve::Circle(circle) if e.start.is_none() && e.end.is_none() => {
                    let radius = crate::native::sqrt(circle.radius_sq.rational_ref().ok_or_else(unsupported)?)
                        .ok_or_else(unsupported)?;
                    let radius = Number::new(radius);
                    segments.push(json!({"kind":"circle","id":name,"centre":project(&circle.center)?,"radius":radius}));
                }
                // An arc runs counter-clockwise about its circle's normal when the coedge
                // follows the circle's own direction, and the sketch turns about the face's.
                Curve::Circle(circle) => {
                    let end = if c.sense == Sense::Same { e.end } else { e.start }.ok_or_else(unsupported)?;
                    let PointDef::Explicit(point) = model.geom().point(model.vertex(end).point) else {
                        return Err(unsupported());
                    };
                    let facing = circle.normal.dot(normal);
                    let facing = facing.rational_ref().ok_or_else(unsupported)?.sign();
                    if facing == catallax_numbers::Sign::Zero {
                        return Err(unsupported());
                    }
                    let natural = (e.sense == Sense::Same) == (c.sense == Sense::Same);
                    let turn = if natural == (facing == catallax_numbers::Sign::Positive) { "ccw" } else { "cw" };
                    segments.push(json!({
                        "kind":"arc","id":name,"centre":project(&circle.center)?,"to":project(point)?,"turn":turn
                    }));
                }
                _ => return Err(unsupported()),
            }
        }
        loops.push(segments);
    }
    if loops.is_empty() {
        return Err(unsupported());
    }
    Ok(json!({"op":"sketch","plane":{"rotation":rotation,"translation":translation},"loops":loops}))
}

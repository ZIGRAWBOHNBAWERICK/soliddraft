//! Exact loft recipes and plain messages for Catallax's typed refusals.

use catallax_numbers::Rational;
use catallax_recipe::{ElementId, LoftSection, Number, Operation};
use catallax_shapes::{Curve, PointDef, Surface};
use catallax_topology::{Loop, Sense};
use serde_json::{Value, json};
use soliddraft_kernel_api::drawing::Curve3;
use soliddraft_kernel_api::*;

/// A flat face of a body known only within a tolerance, as a sketch profile on the
/// face's plane. Straight edges stay lines; arcs, circles and sampled splines follow.
pub(super) fn held_face_profile(face: &FaceInfo, loops: Vec<Vec<Curve3>>) -> KernelResult<Profile> {
    let refuse = || {
        KernelError::InvalidInput(
            "Loft can use only a flat face here. Pick a flat face or use a closed sketch for this profile".into(),
        )
    };
    let normal = face.normal.ok_or_else(refuse)?;
    let normal = normal.normalized().ok_or_else(refuse)?;
    let origin = face.centroid;
    let axis = [Vec3::X, Vec3::Y, Vec3::Z]
        .into_iter()
        .min_by(|a, b| normal.dot(*a).abs().total_cmp(&normal.dot(*b).abs()))
        .expect("three axes");
    let x_dir = (axis - normal * axis.dot(normal)).normalized().ok_or_else(refuse)?;
    let plane = Plane { origin, normal, x_dir };
    let y_dir = plane.y_dir();
    let to2 = |p: Vec3| {
        let d = p - origin;
        Point2::new(d.dot(x_dir), d.dot(y_dir))
    };
    let apart = |a: Point2, b: Point2| ((a.u - b.u).powi(2) + (a.v - b.v).powi(2)).sqrt();
    let mut profile_loops: Vec<soliddraft_kernel_api::Loop> = Vec::new();
    for chain in loops {
        let mut segments = Vec::new();
        for curve in chain {
            match curve {
                Curve3::Line { a, b } => {
                    let (from, to) = (to2(a), to2(b));
                    if apart(from, to) > 1e-9 {
                        segments.push(Segment::Line { from, to });
                    }
                }
                Curve3::Arc { center, normal: arc_normal, x_axis, radius, start_deg, end_deg } => {
                    let angle = |deg: f64| deg.to_radians();
                    let at = |deg: f64| {
                        center
                            + x_axis * (radius * angle(deg).cos())
                            + arc_normal.cross(x_axis) * (radius * angle(deg).sin())
                    };
                    let (from, to) = (to2(at(start_deg)), to2(at(end_deg)));
                    if apart(from, to) > 1e-9 {
                        segments.push(Segment::Arc {
                            center: to2(center),
                            from,
                            to,
                            clockwise: arc_normal.dot(normal) < 0.0,
                        });
                    }
                }
                Curve3::Circle { center, radius, .. } => {
                    segments.push(Segment::Circle { center: to2(center), radius });
                }
                Curve3::Polyline { points } => {
                    for pair in points.windows(2) {
                        let (from, to) = (to2(pair[0]), to2(pair[1]));
                        if apart(from, to) > 1e-9 {
                            segments.push(Segment::Line { from, to });
                        }
                    }
                }
                Curve3::Nurbs { degree, knots, points, weights } => {
                    let samples = sample_nurbs(degree, &knots, &points, &weights);
                    for pair in samples.windows(2) {
                        let (from, to) = (to2(pair[0]), to2(pair[1]));
                        if apart(from, to) > 1e-9 {
                            segments.push(Segment::Line { from, to });
                        }
                    }
                }
            }
        }
        if !segments.is_empty() {
            profile_loops.push(soliddraft_kernel_api::Loop(segments));
        }
    }
    let mut loops = profile_loops.into_iter();
    let outer = loops.next().ok_or_else(refuse)?;
    let profile = Profile { plane, outer, holes: loops.collect() };
    profile.check().map_err(|error| KernelError::InvalidInput(format!("Loft could not use this face: {error}")))?;
    Ok(profile)
}

/// Samples a rational or polynomial B-spline curve in model space.
fn sample_nurbs(degree: u32, knots: &[f64], points: &[Vec3], weights: &[f64]) -> Vec<Vec3> {
    if points.len() <= 1 {
        return points.to_vec();
    }
    let Some(&start) = knots.get(degree as usize) else { return points.to_vec() };
    let Some(&end) = knots.get(points.len()) else { return points.to_vec() };
    if !(end > start) || !end.is_finite() || !start.is_finite() {
        return points.to_vec();
    }
    let mut spots = vec![start];
    let mut internal: Vec<f64> =
        knots.iter().copied().filter(|&knot| knot > start && knot < end && knot.is_finite()).collect();
    internal.sort_by(f64::total_cmp);
    internal.dedup_by(|a, b| (*a - *b).abs() <= 1e-12);
    let steps = if degree <= 1 { 1 } else { 8 };
    for &knot in &internal {
        spots.push(knot);
    }
    spots.push(end);
    let mut sampled = Vec::new();
    for pair in spots.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        for step in 0..steps {
            let u = a + (b - a) * f64::from(step) / f64::from(steps);
            sampled.push(nurbs_at(degree, knots, points, weights, u));
        }
    }
    sampled.push(nurbs_at(degree, knots, points, weights, end));
    sampled
}

fn nurbs_at(degree: u32, knots: &[f64], points: &[Vec3], weights: &[f64], u: f64) -> Vec3 {
    let last = points.len().saturating_sub(1);
    if last == 0 {
        return points[0];
    }
    let mut span = degree as usize;
    while span < last && u >= knots.get(span + 1).copied().unwrap_or(f64::INFINITY) {
        span += 1;
    }
    let weight = |i: usize| weights.get(i).copied().unwrap_or(1.0);
    let homogeneous = |i: usize| {
        let w = weight(i);
        [points[i].x * w, points[i].y * w, points[i].z * w, w]
    };
    let first = span.saturating_sub(degree as usize);
    let mut work: Vec<[f64; 4]> = (first..=span).map(homogeneous).collect();
    for level in 1..=degree as usize {
        for j in (level..work.len()).rev() {
            let i = first + j - level;
            let low = knots.get(i).copied().unwrap_or(0.0);
            let high = knots.get(i + degree as usize - level + 1).copied().unwrap_or(0.0);
            let alpha = if (high - low).abs() > 1e-15 { (u - low) / (high - low) } else { 0.0 };
            let prev = work[j - 1];
            let own = work[j];
            work[j] = std::array::from_fn(|k| prev[k] * (1.0 - alpha) + own[k] * alpha);
        }
        work.remove(0);
    }
    let [x, y, z, w] = work.last().copied().unwrap_or([0.0; 4]);
    if w.abs() <= 1e-15 { Vec3::new(x, y, z) } else { Vec3::new(x / w, y / w, z / w) }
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
/// Catallax's section matching proposal keeps the first section's starts and starts each
/// later loop where its points best match the first section's, so a profile drawn or read
/// from a face starting at another corner lofts straight instead of twisting.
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
    let proposal = catallax_features::loft_proposal::propose(recipe, &ids, &mut catallax_numbers::Decider::default())
        .map_err(|_| refusal("loft.incompatible-sections"))?;
    let mut sections = proposal.sections;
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

//! Entity and pair proofs, and the shapes pairs are read on where there is no proof.

use catallax_measure::{Accuracy, EdgePairRequest, Enclosure, PairEntity, PairRequest, distance::PreparedFace};
use catallax_mesh::MeshOptions;
use catallax_numbers::Rational;
use catallax_shapes::{Curve, Point3, distance::Options};
use catallax_topology::Model;
use soliddraft_kernel_api::*;

use crate::{CatallaxKernel, Solid, numerical, query_error};

fn enclosure(e: &Enclosure) -> Measurement {
    let value = crate::convert::midpoint(e);
    if e.lo == e.hi {
        return Measurement { value, lo: value, hi: value, certainty: Certainty::Exact };
    }
    let mut lo = e.lo.to_f64_nearest();
    let mut hi = e.hi.to_f64_nearest();
    if Rational::from_f64_exact(lo).is_some_and(|r| r > e.lo) {
        lo = lo.next_down();
    }
    if Rational::from_f64_exact(hi).is_some_and(|r| r < e.hi) {
        hi = hi.next_up();
    }
    Measurement { value, lo, hi, certainty: Certainty::Bounded }
}

fn native_edge(solid: &Solid, body: BodyId, edge: EdgeId) -> KernelResult<catallax_topology::EdgeId> {
    solid
        .ids
        .edges
        .iter()
        .find_map(|(id, e)| (*e == edge).then_some(*id))
        .ok_or(KernelError::UnknownEdge { body, edge })
}

fn native_face(solid: &Solid, body: BodyId, face: FaceId) -> KernelResult<catallax_topology::FaceId> {
    solid
        .ids
        .faces
        .iter()
        .find_map(|(id, f)| (*f == face).then_some(*id))
        .ok_or(KernelError::UnknownFace { body, face })
}

/// A domain this adapter refuses before asking Catallax, with a stable code.
fn refuse(code: &str, detail: String) -> KernelError {
    KernelError::Unsupported(format!("{code}: {detail}"))
}

/// A proof with accuracy marks, or without a converged upper bound, is not a number.
fn incomplete(query: &str, detail: impl std::fmt::Debug) -> KernelError {
    refuse("measure.bounds-incomplete", format!("{query} bounds are incomplete: {detail:?}"))
}

pub(super) fn edge_length(k: &CatallaxKernel, body: BodyId, edge: EdgeId) -> KernelResult<Measurement> {
    let solid = k.solid(body)?;
    let id = native_edge(&solid, body, edge)?;
    let answer = numerical("edge_length", |dec| {
        catallax_measure::edge_length(&solid.app.checkpoint.built().model, id, &Accuracy::default(), dec)
    })
    .map_err(|e| query_error("edge_length", e))?;
    if !answer.marks.is_empty() {
        return Err(KernelError::Unsupported(format!("edge_length answer has accuracy marks: {:?}", answer.marks)));
    }
    Ok(enclosure(&answer.value))
}

pub(super) fn face_area(k: &CatallaxKernel, body: BodyId, face: FaceId) -> KernelResult<Measurement> {
    let solid = k.solid(body)?;
    let id = native_face(&solid, body, face)?;
    let answer = numerical("face_area", |dec| {
        catallax_measure::face_area(&solid.app.checkpoint.built().model, id, &Accuracy::default(), dec)
    })
    .map_err(|e| query_error("face_area", e))?;
    if !answer.marks.is_empty() {
        return Err(KernelError::Unsupported(format!("face_area answer has accuracy marks: {:?}", answer.marks)));
    }
    Ok(enclosure(&answer.value))
}

/// The native arc-length midpoint of a finite straight edge. A closed curve's midpoint
/// depends on its seam, so curved edges are refused rather than given an arbitrary point.
pub(super) fn edge_midpoint(k: &CatallaxKernel, body: BodyId, edge: EdgeId) -> KernelResult<PointProof> {
    let solid = k.solid(body)?;
    let id = native_edge(&solid, body, edge)?;
    let model = &solid.app.checkpoint.built().model;
    let e = model.edge(id);
    let (Curve::Line(_), Some(start), Some(end)) = (model.geom().curve(e.curve), e.start, e.end) else {
        return Err(refuse("measure.unsupported-curve", format!("{edge} is not a finite straight edge")));
    };
    let position = |v| model.geom().position(model.vertex(v).point).as_rational();
    if start == end || position(start).is_some_and(|a| Some(a) == position(end)) {
        return Err(refuse("measure.degenerate-edge", format!("{edge} has zero length")));
    }
    let answer =
        numerical("edge_midpoint", |dec| catallax_measure::edge_midpoint(model, id, &Accuracy::default(), dec))
            .map_err(|e| query_error("edge_midpoint", e))?;
    if !answer.marks.is_empty() {
        return Err(incomplete("edge_midpoint", answer.marks));
    }
    Ok(PointProof { coordinates: answer.value.each_ref().map(enclosure) })
}

/// The width asked of an exact answer. A wider one is left to the samples.
fn accuracy() -> Accuracy {
    Accuracy { relative: Rational::parse("1e-12").unwrap(), absolute: Rational::parse("1e-12").unwrap() }
}

/// One scalar between two entities of `body`. A midpoint distance has its own request; the
/// others come from the reading every pair has.
pub(super) fn measure_pair(
    k: &CatallaxKernel,
    body: BodyId,
    a: PairEndpoint,
    b: PairEndpoint,
    quantity: PairQuantity,
) -> KernelResult<Measurement> {
    let whole = |end: PairEndpoint| match end {
        PairEndpoint::Edge(edge) => Some(MeasuredEntity::Edge(edge)),
        PairEndpoint::Face(face) => Some(MeasuredEntity::Face(face)),
        PairEndpoint::EdgeMidpoint(_) => None,
    };
    match (quantity, a, b, whole(a), whole(b)) {
        (PairQuantity::PointDistance, PairEndpoint::EdgeMidpoint(x), PairEndpoint::EdgeMidpoint(y), ..) => {
            midpoint_distance(k, body, x, y)
        }
        (PairQuantity::MinimumDistance | PairQuantity::DirectionAngle, _, _, Some(a), Some(b)) => {
            let at = PlacedBody { body, translation: [0.0; 3], rotation: [0.0, 0.0, 0.0, 1.0] };
            let thing = |entity| MeasuredThing::of(k, PlacedEntity { at, entity });
            let reading = read_things(&thing(a)?, &thing(b)?)
                .ok_or_else(|| refuse("measure.no-shape", "one of the two has nothing to measure".into()))?;
            if quantity == PairQuantity::MinimumDistance {
                return Ok(reading.distance);
            }
            reading.angle.ok_or_else(|| no_angle(k, body, [a, b]))
        }
        _ => Err(refuse(
            "measure.unsupported-pair",
            format!("{} is not supported between {a:?} and {b:?}", quantity.name()),
        )),
    }
}

/// Why a pair has no angle: its direction could not be worked out in what the caller may
/// spend, or one of the two has none.
fn no_angle(k: &CatallaxKernel, body: BodyId, pair: [MeasuredEntity; 2]) -> KernelError {
    let curves = pair.into_iter().filter_map(|entity| match entity {
        MeasuredEntity::Edge(edge) => k.edge_curve(body, edge).err(),
        _ => None,
    });
    let query = || {
        let solid = k.solid(body).ok()?;
        let built = solid.app.checkpoint.built();
        let own = |entity| native(&solid, body, entity, &built.model, built.result).ok();
        let (Native::Entity(x), Native::Entity(y)) = (own(pair[0])?, own(pair[1])?) else { return None };
        let request = PairRequest::AngleDegrees;
        let refusal = numerical("entity_pair", |dec| {
            catallax_measure::entity_pair(&built.model, x, y, request, &accuracy(), dec)
        })
        .err()?;
        (refusal.code == "numbers.operation-budget").then(|| query_error("entity_pair", refusal))
    };
    curves
        .chain(std::iter::once_with(query).flatten())
        .next()
        .unwrap_or_else(|| refuse("measure.angle-domain", "one of the two has no direction".into()))
}

fn midpoint_distance(k: &CatallaxKernel, body: BodyId, x: EdgeId, y: EdgeId) -> KernelResult<Measurement> {
    if k.approximate(body)?.is_some() {
        let at = |edge| k.edge_midpoint(body, edge).map(|p| p.shape());
        let reading = read_pair(&at(x)?, &at(y)?, None);
        return reading.map(|r| r.distance).ok_or_else(|| refuse("measure.no-shape", "a middle is not a point".into()));
    }
    let solid = k.solid(body)?;
    let (x, y) = (native_edge(&solid, body, x)?, native_edge(&solid, body, y)?);
    let model = &solid.app.checkpoint.built().model;
    let answer = numerical("edge_pair", |dec| {
        catallax_measure::edge_pair(model, x, y, EdgePairRequest::MidpointDistance, &Accuracy::default(), dec)
    })
    .map_err(|e| query_error("edge_pair", e))?;
    if !answer.marks.is_empty() {
        return Err(incomplete("edge_pair", answer.marks));
    }
    Ok(enclosure(&answer.value))
}

/// An entity of a model, or a corner by its position.
#[derive(Clone)]
enum Native {
    Entity(PairEntity),
    Corner(Point3),
}

/// The entity in `body` of `model`, a copy of the solid's own body. Copies keep the order of
/// a body's faces, edges and corners, and each face its origins, which are compared here.
fn native(
    solid: &Solid,
    id: BodyId,
    entity: MeasuredEntity,
    model: &Model,
    body: catallax_topology::BodyId,
) -> KernelResult<Native> {
    let built = solid.app.checkpoint.built();
    let (own, result) = (&built.model, built.result);
    let changed = || refuse("measure.copy-order", format!("the copy of {id} is not in its order"));
    let (faces, copies) = (own.faces_of_body(result), model.faces_of_body(body));
    if faces.len() != copies.len()
        || !faces.iter().zip(&copies).all(|(f, c)| own.face_origins(*f) == model.face_origins(*c))
    {
        return Err(changed());
    }
    fn place<T: PartialEq + Copy>(of: &[T], wanted: T, copies: &[T]) -> Option<T> {
        let at = of.iter().position(|x| *x == wanted).filter(|_| of.len() == copies.len())?;
        copies.get(at).copied()
    }
    Ok(match entity {
        MeasuredEntity::Face(face) => {
            let face = native_face(solid, id, face)?;
            Native::Entity(PairEntity::Face(place(&faces, face, &copies).ok_or_else(changed)?))
        }
        MeasuredEntity::Edge(edge) => {
            let edge = native_edge(solid, id, edge)?;
            let copy = place(&own.edges_of_body(result), edge, &model.edges_of_body(body));
            Native::Entity(PairEntity::Edge(copy.ok_or_else(changed)?))
        }
        MeasuredEntity::Vertex(vertex) => {
            let found = solid.ids.vertices.iter().find_map(|(n, v)| (*v == vertex).then_some(*n));
            let vertex = found.ok_or_else(|| KernelError::InvalidInput(format!("{id} has no vertex {vertex}")))?;
            let copy = place(&own.vertices_of_body(result), vertex, &model.vertices_of_body(body));
            Native::Corner(model.geom().position(model.vertex(copy.ok_or_else(changed)?).point))
        }
    })
}

/// The exact answers between two things where their bodies stand.
pub(super) fn exact_pair(k: &CatallaxKernel, a: PlacedEntity, b: PlacedEntity) -> KernelResult<ExactPair> {
    let (first, second) = (k.solid(a.at.body)?, k.solid(b.at.body)?);
    if k.field(a.at.body)?.is_some() || k.field(b.at.body)?.is_some() {
        return Err(KernelError::cannot("The faces of a lattice have no exact distance", "pick faces of another body"));
    }
    let together = a.at.body == b.at.body && a.at.translation == b.at.translation && a.at.rotation == b.at.rotation;
    let (mut model, bodies) = if together {
        let built = first.app.checkpoint.built();
        (built.model.clone(), [built.result; 2])
    } else {
        crate::body_relation::placed_bodies(k, a.at, b.at)?
    };
    let x = native(&first, a.at.body, a.entity, &model, bodies[0])?;
    let y = native(&second, b.at.body, b.entity, &model, bodies[1])?;
    let ask = |request| {
        let (Native::Entity(x), Native::Entity(y)) = (&x, &y) else { return None };
        let query = |dec: &mut _| catallax_measure::entity_pair(&model, *x, *y, request, &accuracy(), dec);
        let answer = numerical("entity_pair", query).ok()?;
        // A marked answer missed the accuracy asked for, or stands on a tolerance.
        answer.marks.is_empty().then(|| enclosure(&answer.value))
    };
    let (centre, angle) = (ask(PairRequest::CentreDistance), ask(PairRequest::AngleDegrees));
    let distance = ask(PairRequest::MinimumDistance).or_else(|| corner_distance(&mut model, &x, &y));
    Ok(ExactPair { distance, may_cross: !together, centre, angle })
}

/// The distance from a corner to a corner or a face.
fn corner_distance(model: &mut Model, x: &Native, y: &Native) -> Option<Measurement> {
    match (x, y) {
        (Native::Corner(p), Native::Corner(q)) => {
            let square = p.minus(q).norm_squared();
            let width = Rational::parse("1e-15").unwrap();
            let run = |dec: &mut catallax_numbers::Decider| {
                let root = match dec.rational_value(&square)? {
                    Some(n) if n.is_zero() => {
                        return Ok(catallax_numbers::Answer::exact(Enclosure { lo: n.clone(), hi: n }));
                    }
                    _ => dec.enclose(&square.sqrt(), &width)?,
                };
                Ok(catallax_numbers::Answer::exact(Enclosure { lo: root.lo(), hi: root.hi() }))
            };
            numerical("corner_distance", run).ok().map(|answer| enclosure(&answer.value))
        }
        (Native::Corner(p), Native::Entity(PairEntity::Face(face)))
        | (Native::Entity(PairEntity::Face(face)), Native::Corner(p)) => {
            let options = Options { width: Rational::parse("1e-9").unwrap(), ..Options::default() };
            let bounds = numerical("point_to_face", |dec| {
                let face = PreparedFace::new(model, *face, dec)?;
                face.point_to_face(model, p, &options, dec).map(catallax_numbers::Answer::exact)
            })
            .ok()?
            .value;
            let hi = bounds.upper.filter(|_| bounds.converged)?;
            Some(enclosure(&Enclosure { lo: bounds.lower, hi }))
        }
        _ => None,
    }
}

/// The chord of finer samples, and the triangles past which a body is not sampled that finely.
const FINE_CHORD: (i64, i64) = (1, 1000);
const FINE_TRIANGLES: usize = 20_000;

/// A face, edge or corner of an exact body, on its certified mesh.
pub(super) fn measured_shape(
    k: &CatallaxKernel,
    body: BodyId,
    entity: MeasuredEntity,
    fine: bool,
) -> KernelResult<MeasuredShape> {
    let solid = k.solid(body)?;
    let model = &solid.app.checkpoint.built().model;
    let edge = match entity {
        MeasuredEntity::Vertex(vertex) => {
            let found = solid.ids.vertices.iter().find_map(|(n, v)| (*v == vertex).then_some(*n));
            let native = found.ok_or_else(|| KernelError::InvalidInput(format!("{body} has no vertex {vertex}")))?;
            let p = model.geom().position(model.vertex(native).point);
            return Ok(MeasuredShape::point(crate::convert::position(&p).map_err(|e| query_error("corner", e))?));
        }
        MeasuredEntity::Edge(edge) => {
            if let Ok(curve) = k.edge_curve(body, edge)
                && let Some(shape) = curve_shape(&curve)
            {
                return Ok(shape);
            }
            Some(native_edge(&solid, body, edge)?)
        }
        MeasuredEntity::Face(_) => None,
    };
    let mut options = MeshOptions::default();
    if fine {
        if solid.display(&options, "measured_shape")?.triangles.len() > FINE_TRIANGLES {
            return Err(KernelError::Unsupported("finer samples of a body this large".into()));
        }
        options.chord_tolerance = Rational::from_ratio(FINE_CHORD.0, FINE_CHORD.1).unwrap();
    }
    let certified = solid.display(&options, "measured_shape");
    let preview = match &certified {
        Ok(_) => None,
        // Certifying a mesh can take more than a query may spend. The one the screen draws
        // serves, and claims no bound.
        Err(refused) => Some((solid.preview(&options, "measured_shape")?, refused.clone())),
    };
    let chord = options.chord_tolerance.to_f64_nearest();
    let run = |positions: &[[f64; 3]], vertices: &[usize]| -> Vec<[Vec3; 3]> {
        MeasuredShape::segments(&vertices.iter().map(|v| Vec3::from(positions[*v])).collect::<Vec<_>>())
    };
    let shape = |samples: Vec<[Vec3; 3]>, within: f64, form| MeasuredShape {
        samples,
        within,
        tolerance: 0.0,
        // The screen's mesh is made to the same chord, and nothing certifies it.
        trust: if certified.is_ok() { Trust::Proven } else { Trust::Expected },
        form,
        near: None,
    };
    if let Some(edge) = edge {
        let (samples, within) = match (&certified, &preview) {
            (Ok(mesh), _) => {
                let found = mesh.edges.iter().find(|e| e.edge == edge);
                found.map(|e| (run(&mesh.positions, &e.vertices), e.max_chord_error.to_f64_nearest().next_up()))
            }
            (Err(_), Some((mesh, _))) => mesh.as_ref().as_ref().and_then(|mesh| {
                Some((run(&mesh.positions, &mesh.edges.iter().find(|e| e.edge == edge)?.vertices), chord))
            }),
            _ => None,
        }
        .ok_or_else(|| refuse("measure.no-shape", "the edge is not drawn".into()))?;
        return Ok(shape(samples, within, Form::Other));
    }
    let MeasuredEntity::Face(face) = entity else { unreachable!("edges and corners returned above") };
    let native = native_face(&solid, body, face)?;
    let corners = |positions: &[[f64; 3]], v: &[usize; 3]| v.map(|v| Vec3::from(positions[v]));
    let (samples, within): (Vec<_>, f64) = match (&certified, &preview) {
        (Ok(mesh), _) => {
            let own = mesh.triangles.iter().filter(|t| t.face == native);
            // A flat face is off only along its rim, so the rim's chords count too.
            let rim: Vec<_> = model
                .face(native)
                .loops
                .iter()
                .filter_map(|l| match model.loop_(*l) {
                    catallax_topology::Loop::Coedges(coedges) => Some(coedges),
                    catallax_topology::Loop::Vertex(_) => None,
                })
                .flatten()
                .map(|c| model.coedge(*c).edge)
                .collect();
            let chords = mesh.faces.iter().filter(|f| f.face == native).map(|f| &f.max_chord_error);
            let chords = chords.chain(mesh.edges.iter().filter(|e| rim.contains(&e.edge)).map(|e| &e.max_chord_error));
            let within = chords.max().map_or(chord, |e| e.to_f64_nearest().next_up());
            (own.map(|t| corners(&mesh.positions, &t.vertices)).collect(), within)
        }
        (Err(_), Some((mesh, refused))) => {
            let mesh = mesh.as_ref().as_ref().ok_or_else(|| refused.clone())?;
            let own = mesh.triangles.iter().filter(|t| t.face == native);
            (own.map(|t| corners(&mesh.positions, &t.vertices)).collect(), chord)
        }
        _ => unreachable!("a refused mesh has a preview or an error"),
    };
    if samples.is_empty() {
        return Err(refuse("measure.no-shape", "the face is not drawn".into()));
    }
    let form = crate::convert::face_form(model.geom().surface(model.face(native).surface))
        .map_err(|e| query_error("face_form", e))?;
    Ok(shape(samples, within, form))
}

/// A line or circle followed closely; other curves are taken from the mesh.
fn curve_shape(curve: &drawing::Curve3) -> Option<MeasuredShape> {
    Some(match curve {
        drawing::Curve3::Line { a, b } => MeasuredShape::line(*a, *b)?,
        drawing::Curve3::Arc { center, normal, x_axis, radius, start_deg, end_deg } => {
            MeasuredShape::arc(*center, *normal, *x_axis, *radius, *start_deg, *end_deg)
        }
        drawing::Curve3::Circle { center, normal, radius } => {
            let aside = if normal.x.abs() < 0.9 { Vec3::X } else { Vec3::Y };
            MeasuredShape::arc(*center, *normal, normal.cross(aside).normalized()?, *radius, 0.0, 360.0)
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enclosures_round_outward() {
        let lo = Rational::from_ratio(1, 3).unwrap();
        let hi = &lo + &Rational::parse("1e-40").unwrap();
        let m = enclosure(&Enclosure { lo: lo.clone(), hi: hi.clone() });
        assert!(Rational::from_f64_exact(m.lo).unwrap() <= lo);
        assert!(Rational::from_f64_exact(m.hi).unwrap() >= hi);
        assert!(m.lo < m.hi);
        let exact = Rational::from_ratio(381, 5).unwrap();
        assert_eq!(
            enclosure(&Enclosure { lo: exact.clone(), hi: exact }),
            Measurement { value: 76.2, lo: 76.2, hi: 76.2, certainty: Certainty::Exact }
        );
    }

    /// V2 batch 2 K3's work rows. Without an allowance a pair is refused with the native work
    /// code or read from its samples, and the bounds it gives hold the true value. Every pair on the holed block answers under the 20M application allowance.
    #[test]
    fn pair_queries_are_true_without_work_and_answer_under_the_app_allowance() {
        use PairEndpoint::{Edge, EdgeMidpoint, Face};
        let k = CatallaxKernel::new();
        let body = contract::holed_block(&k, 15.0);
        let t = k.topology(body).unwrap();
        let line = |y: f64, z: f64| {
            t.edges.iter().find(|e| e.length > 39.0 && (e.midpoint - Vec3::new(0.0, y, z)).length() < 0.01).unwrap().id
        };
        let cap = |z: f64| {
            t.faces.iter().find(|f| f.surface == SurfaceKind::Plane && (f.centroid.z - z).abs() < 1e-3).unwrap().id
        };
        let (e0, e1, f0, f1) = (line(-15.0, 0.0), line(15.0, 15.0), cap(0.0), cap(15.0));
        let requests = [
            (Edge(e0), Edge(e1), PairQuantity::MinimumDistance, 1125.0_f64.sqrt()),
            (EdgeMidpoint(e0), EdgeMidpoint(e1), PairQuantity::PointDistance, 1125.0_f64.sqrt()),
            (Edge(e0), Edge(e1), PairQuantity::DirectionAngle, 0.0),
            (Face(f0), Face(f1), PairQuantity::MinimumDistance, 15.0),
        ];
        for (a, b, q, value) in requests {
            let (starved, _) = catallax_numbers::with_operation_budget(0, || measure_pair(&k, body, a, b, q));
            match starved {
                Ok(m) => assert!(m.lo <= value && value <= m.hi, "{q:?}: {m:?} is not {value}"),
                Err(refusal) => {
                    assert!(refusal.to_string().contains("numbers.operation-budget"), "{q:?}: {refusal}")
                }
            }
            let (answered, work) =
                catallax_numbers::with_operation_budget(20_000_000, || measure_pair(&k, body, a, b, q));
            assert!(answered.is_ok() && !work.exhausted, "{q:?}: {answered:?}");
        }
        // A rational line's midpoint is the mean of its ends: no numerical work to refuse.
        let (midpoint, work) = catallax_numbers::with_operation_budget(0, || edge_midpoint(&k, body, e0));
        assert!(midpoint.is_ok() && work.used == 0 && !work.exhausted, "{midpoint:?} {work:?}");
    }
}

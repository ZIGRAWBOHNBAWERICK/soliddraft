//! The separate pieces of an exact body, how far each reaches along a direction and which one
//! holds a piece of another body.
//!
//! A piece reaches furthest on an edge of it or where a sphere or a torus bulges out between
//! its edges. Edges are read from their own curves. A bulge is a point of the surface that
//! can be written down, and the trimmed face says whether it holds it.

use catallax_boolean::Containment;
use catallax_numbers::{Answer, Decider, Outcome, Rational, Real, Refusal};
use catallax_shapes::{Point3, Surface, Vector3};
use catallax_topology::{Body, Model};
use soliddraft_kernel_api::{BodyId, KernelError, KernelResult, Vec3};

use crate::CatallaxKernel;
use crate::convert::nearest;

/// The outer shells' faces, one list for each piece of material.
fn outsides(model: &Model, body: catallax_topology::BodyId) -> Vec<Vec<catallax_topology::FaceId>> {
    let shells = model.body(body).lumps.iter().filter_map(|lump| model.lump(*lump).shells.first());
    shells.map(|shell| model.shell(*shell).faces.clone()).collect()
}

pub(super) fn count(kernel: &CatallaxKernel, body: BodyId) -> KernelResult<usize> {
    let solid = kernel.solid(body)?;
    let built = solid.app.checkpoint.built();
    Ok(built.model.body(built.result).lumps.len())
}

pub(super) fn ends(kernel: &CatallaxKernel, body: BodyId, direction: Vec3) -> KernelResult<Vec<[Vec3; 2]>> {
    let solid = kernel.solid(body)?;
    let built = solid.app.checkpoint.built();
    let mut scratch: Option<Model> = None;
    let mut out = Vec::new();
    for faces in outsides(&built.model, built.result) {
        let mut found: Option<[Vec3; 2]> = None;
        let mut take = |[low, high]: [Vec3; 2]| {
            let ends = found.get_or_insert([low, high]);
            if low.dot(direction) < ends[0].dot(direction) {
                ends[0] = low;
            }
            if high.dot(direction) > ends[1].dot(direction) {
                ends[1] = high;
            }
        };
        for cat in faces {
            for edge in crate::drawing_queries::face_drawing_loops(
                crate::drawing_queries::solid_view(solid.as_ref()),
                body,
                solid.ids.faces[&cat],
                false,
            )?
            .iter()
            .flatten()
            {
                edge.curve.extremes(|p| p.dot(direction)).into_iter().for_each(&mut take);
            }
            let surface = built.model.geom().surface(built.model.face(cat).surface);
            let bulges = bulges(surface, direction)
                .ok_or_else(|| KernelError::InvalidInput("the direction of a reach has no length".into()))?;
            for point in bulges {
                let held = crate::numerical("piece_ends", |dec: &mut Decider| {
                    let model = scratch.get_or_insert_with(|| built.model.clone());
                    catallax_boolean::face_contains(model, cat, &point, dec).map(Answer::exact)
                });
                let held = match held {
                    // The trimming of a cone may not be decided at its apex, where its chart
                    // ends. Then its edges alone say how far it reaches.
                    Err(_) if matches!(surface, Surface::Cone(_)) => false,
                    held => held.map_err(|e| crate::query_error("piece_ends", e))?.value,
                };
                if held {
                    let at = place(&point).map_err(|e| crate::query_error("piece_ends", e))?;
                    take([at, at]);
                }
            }
        }
        out.push(found.ok_or_else(|| {
            KernelError::cannot("How far this body reaches could not be measured", "use another body")
        })?);
    }
    Ok(out)
}

pub(super) fn holding(kernel: &CatallaxKernel, body: BodyId, inner: BodyId) -> KernelResult<Vec<Option<usize>>> {
    let (outer, inner) = (kernel.solid(body)?, kernel.solid(inner)?);
    let (outer, inner) = (outer.app.checkpoint.built(), inner.app.checkpoint.built());
    let (mut around, mut within) = (outer.model.clone(), inner.model.clone());
    let whole = around.body(outer.result).clone();
    let hosts: Vec<catallax_topology::BodyId> =
        whole.lumps.iter().map(|lump| around.add_body(Body { lumps: vec![*lump], ..whole.clone() })).collect();
    let mut out = Vec::new();
    for faces in outsides(&inner.model, inner.result) {
        // A face of the inner piece may lie in a face of the outer body. Its point is on the
        // boundary there and settles nothing, so the next face is asked.
        out.push(faces.into_iter().find_map(|face| {
            let point = crate::numerical("pieces_holding", |dec| catallax_boolean::face_point(&mut within, face, dec));
            let point = point.ok()?.value;
            hosts.iter().position(|host| {
                let inside = crate::numerical("pieces_holding", |dec| {
                    let place = catallax_boolean::classify_point(&mut around, *host, &point, dec);
                    Ok(Answer::exact(matches!(place, Outcome::Proven(Containment::Inside))))
                });
                inside.is_ok_and(|inside| inside.value)
            })
        }));
    }
    Ok(out)
}

fn place(p: &Point3) -> Result<Vec3, Refusal> {
    Ok(Vec3::new(nearest(&p.x)?, nearest(&p.y)?, nearest(&p.z)?))
}

/// The points of a whole surface that lie furthest each way along `direction` between its
/// edges. A plane and a cylinder have none, since they run straight to their edges, and a
/// cone runs straight to its edges or its apex.
fn bulges(surface: &Surface, direction: Vec3) -> Option<Vec<Point3>> {
    let exact = |v: f64| Rational::from_f64_exact(v).map(Real::from);
    let along = Vector3::new(exact(direction.x)?, exact(direction.y)?, exact(direction.z)?);
    let unit = |v: &Vector3| v.scaled(&(&Real::from(1) / &v.norm_squared().sqrt()));
    let both = |p: &Point3, v: &Vector3| [p.plus(v), p.plus(&v.scaled(&Real::from(-1)))];
    Some(match surface {
        Surface::Cone(c) => vec![c.apex.clone()],
        Surface::Sphere(s) => both(&s.center, &unit(&along).scaled(&s.radius)).to_vec(),
        Surface::Torus(_) | Surface::TorusSheet(_) => {
            let (centre, axis, major, minor, start) = match surface {
                Surface::Torus(t) => (&t.center, &t.axis, &t.major, &t.minor, &t.ref_dir),
                Surface::TorusSheet(t) => (&t.center, &t.axis, &t.major, &t.minor, &t.ref_dir),
                _ => unreachable!("matched above"),
            };
            let axis = unit(axis);
            let level = along.minus(&axis.scaled(&along.dot(&axis)));
            // Along its own axis a torus is highest on a whole circle, and any point of it does.
            let flat = place(&Point3::new(level.x.clone(), level.y.clone(), level.z.clone())).ok()?;
            let out = if flat.length() <= 1e-9 * direction.length() { unit(start) } else { unit(&level) };
            let tube = unit(&along).scaled(minor);
            both(centre, &out.scaled(major)).iter().flat_map(|core| both(core, &tube)).collect()
        }
        _ => Vec::new(),
    })
}

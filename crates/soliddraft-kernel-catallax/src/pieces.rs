//! The separate pieces of an exact body and how far each reaches along a direction.
//!
//! A piece reaches furthest on an edge of it or where a sphere or a torus bulges out between
//! its edges. Edges are read from their own curves. A bulge is a point of the surface that
//! can be written down, and the trimmed face says whether it holds it.

use catallax_numbers::{Decider, Rational, Real, Refusal};
use catallax_shapes::{Point3, Surface, Vector3};
use catallax_topology::Model;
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

pub(super) fn spans(kernel: &CatallaxKernel, body: BodyId, direction: Vec3) -> KernelResult<Vec<(f64, f64)>> {
    let solid = kernel.solid(body)?;
    let built = solid.app.checkpoint.built();
    let mut scratch: Option<Model> = None;
    let mut out = Vec::new();
    for faces in outsides(&built.model, built.result) {
        let mut span = (f64::INFINITY, f64::NEG_INFINITY);
        let mut take = |(low, high): (f64, f64)| span = (span.0.min(low), span.1.max(high));
        for cat in faces {
            for edge in crate::drawing_queries::face_drawing_loops(solid.as_ref(), body, solid.ids.faces[&cat])?
                .iter()
                .flatten()
            {
                edge.curve.range(|p| p.dot(direction)).into_iter().for_each(&mut take);
            }
            let surface = built.model.geom().surface(built.model.face(cat).surface);
            let bulges = bulges(surface, direction)
                .ok_or_else(|| KernelError::InvalidInput("the direction of a reach has no length".into()))?;
            for point in bulges {
                let held = crate::numerical("piece_spans", |dec: &mut Decider| {
                    let model = scratch.get_or_insert_with(|| built.model.clone());
                    catallax_boolean::face_contains(model, cat, &point, dec).map(catallax_numbers::Answer::exact)
                });
                if held.map_err(|e| crate::query_error("piece_spans", e))?.value {
                    let at = place(&point).map_err(|e| crate::query_error("piece_spans", e))?.dot(direction);
                    take((at, at));
                }
            }
        }
        if span.0 <= span.1 {
            out.push(span);
        }
    }
    Ok(out)
}

fn place(p: &Point3) -> Result<Vec3, Refusal> {
    Ok(Vec3::new(nearest(&p.x)?, nearest(&p.y)?, nearest(&p.z)?))
}

/// The points of a whole surface that lie furthest each way along `direction` between its
/// edges. A plane, a cylinder and a cone have none, since they run straight to their edges.
fn bulges(surface: &Surface, direction: Vec3) -> Option<Vec<Point3>> {
    let exact = |v: f64| Rational::from_f64_exact(v).map(Real::from);
    let along = Vector3::new(exact(direction.x)?, exact(direction.y)?, exact(direction.z)?);
    let unit = |v: &Vector3| v.scaled(&(&Real::from(1) / &v.norm_squared().sqrt()));
    let both = |p: &Point3, v: &Vector3| [p.plus(v), p.plus(&v.scaled(&Real::from(-1)))];
    Some(match surface {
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

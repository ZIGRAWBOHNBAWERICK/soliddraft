//! How far the faces of an exact body lean from a pull direction, read from the surfaces
//! themselves.
//!
//! A plane, and a cylinder or cone about the pull, lean the same all over, so their
//! definition answers alone. On the other analytic surfaces the normal is worked out from
//! the definition at any point. Such a face leans least on its boundary: between its edges
//! the lean turns only where the face is square to the pull, and passes through nothing
//! where it looks from one side to the other. So the edges are read along their curves with
//! their turning points, and the display only shows whether a face looks both ways. A face
//! with a fitted edge, or on a spline surface, says that its slope is an estimate.

use catallax_shapes::{Surface, Vector3};
use catallax_topology::Sense;
use soliddraft_kernel_api::slopes::FaceSlope;
use soliddraft_kernel_api::{BodyId, FaceId, KernelError, KernelResult, Vec3};

use crate::CatallaxKernel;
use crate::convert::{nearest, outward_plane};

/// Two directions are one below this sine: a rounding of the pull, not a lean.
const PARALLEL: f64 = 1e-12;

/// The part of a surface's unit normal along the pull.
enum Lean {
    /// The same all over the surface.
    Even(f64),
    /// By the point. A surface made of straight lines turns only from line to line, and
    /// every line reaches an edge, so its edges answer alone.
    At { sine: Box<dyn Fn(Vec3) -> Option<f64>>, straight: bool },
    /// Only the display answers.
    Display,
}

fn direction(v: &Vector3) -> Result<Option<Vec3>, catallax_numbers::Refusal> {
    Ok(Vec3::new(nearest(&v.x)?, nearest(&v.y)?, nearest(&v.z)?).normalized())
}

fn lean(surface: &Surface, sense: Sense, pull: Vec3) -> Result<Lean, catallax_numbers::Refusal> {
    let place = |p: &catallax_shapes::Point3| -> Result<Vec3, catallax_numbers::Refusal> {
        Ok(Vec3::new(nearest(&p.x)?, nearest(&p.y)?, nearest(&p.z)?))
    };
    // From the axis straight out to a point.
    let outward = |p: Vec3, origin: Vec3, axis: Vec3| {
        let d = p - origin;
        (d - axis * d.dot(axis)).normalized()
    };
    let straight = matches!(surface, Surface::Cylinder(_) | Surface::Cone(_) | Surface::EllipticCylinder(_));
    let at = |sine: Box<dyn Fn(Vec3) -> Option<f64>>| Ok(Lean::At { sine, straight });
    match surface {
        Surface::Plane(_) => {
            let normal = outward_plane(surface, sense, 0.0)?.1;
            // The sense is in the normal already.
            Ok(normal.map_or(Lean::Display, |n| Lean::Even(n.dot(pull))))
        }
        Surface::Cylinder(c) => {
            let (Some(axis), origin) = (direction(&c.axis)?, place(&c.origin)?) else { return Ok(Lean::Display) };
            if axis.cross(pull).length() <= PARALLEL {
                return Ok(Lean::Even(0.0));
            }
            at(Box::new(move |p| Some(outward(p, origin, axis)?.dot(pull))))
        }
        Surface::Cone(c) => {
            let (Some(axis), apex) = (direction(&c.axis)?, place(&c.apex)?) else { return Ok(Lean::Display) };
            // The radius grows by `slope` along the axis, so the wall looks out and back.
            let slope = nearest(&c.slope)?;
            let length = slope.hypot(1.0);
            let back = -slope / length * axis.dot(pull);
            if axis.cross(pull).length() <= PARALLEL {
                return Ok(Lean::Even(back));
            }
            at(Box::new(move |p| Some(outward(p, apex, axis)?.dot(pull) / length + back)))
        }
        Surface::Sphere(s) => {
            let centre = place(&s.center)?;
            at(Box::new(move |p| Some((p - centre).normalized()?.dot(pull))))
        }
        Surface::Torus(_) | Surface::TorusSheet(_) => {
            let (centre, axis, major) = match surface {
                Surface::Torus(t) => (&t.center, &t.axis, &t.major),
                Surface::TorusSheet(t) => (&t.center, &t.axis, &t.major),
                _ => unreachable!("matched above"),
            };
            let (Some(axis), centre, major) = (direction(axis)?, place(centre)?, nearest(major)?) else {
                return Ok(Lean::Display);
            };
            at(Box::new(move |p| {
                let core = centre + outward(p, centre, axis)? * major;
                Some((p - core).normalized()?.dot(pull))
            }))
        }
        Surface::EllipticCylinder(c) => {
            let (Some(axis), Some(long), origin) = (direction(&c.axis)?, direction(&c.major_dir)?, place(&c.origin)?)
            else {
                return Ok(Lean::Display);
            };
            if axis.cross(pull).length() <= PARALLEL {
                return Ok(Lean::Even(0.0));
            }
            let short = axis.cross(long);
            let (a, b) = (nearest(&c.major_sq)?, nearest(&c.minor_sq)?);
            at(Box::new(move |p| {
                let d = p - origin;
                Some((long * (d.dot(long) / a) + short * (d.dot(short) / b)).normalized()?.dot(pull))
            }))
        }
        _ => Ok(Lean::Display),
    }
}

pub(super) fn face_slopes(kernel: &CatallaxKernel, body: BodyId, pull: Vec3) -> KernelResult<Vec<FaceSlope>> {
    use catallax_numbers::OperationResult;
    let pull = pull.normalized().ok_or_else(|| KernelError::InvalidInput("the pull direction has no length".into()))?;
    let solid = kernel.solid(body)?;
    let built = solid.app.checkpoint.built();
    let model = &built.model;
    let mut out = Vec::new();
    let mut varying: Vec<(catallax_topology::FaceId, FaceId, Lean, f64)> = Vec::new();
    for cat in model.faces_of_body(built.result) {
        let (face, id) = (model.face(cat), solid.ids.faces[&cat]);
        // Curved surfaces are defined looking out from their axis or centre.
        let sign = if face.sense == Sense::Same { 1.0 } else { -1.0 };
        let surface = model.geom().surface(face.surface);
        match lean(surface, face.sense, pull).map_err(|e| crate::query_error("face_slopes", e))? {
            Lean::Even(sine) => {
                let sine = if matches!(surface, Surface::Plane(_)) { sine } else { sine * sign };
                out.extend(FaceSlope::of(id, [sine], true));
            }
            lean => varying.push((cat, id, lean, sign)),
        }
    }
    if varying.is_empty() {
        return Ok(out);
    }
    let rendering = varying
        .iter()
        .any(|(_, _, lean, _)| !matches!(lean, Lean::At { straight: true, .. }))
        .then(|| solid.rendering())
        .transpose()?;
    let mesh = match rendering.as_deref() {
        None => None,
        Some(OperationResult::Proven(answer)) => Some(&answer.value.geometry),
        Some(OperationResult::Bounded(answer)) => Some(&answer.value().geometry),
        Some(OperationResult::Refused(refusal)) => return Err(crate::query_error("face_slopes", refusal.clone())),
    };
    for (cat, id, lean, sign) in varying {
        let facets = mesh.into_iter().flat_map(|mesh| {
            let own = mesh.triangles.iter().filter(move |t| t.face == cat);
            own.map(|t| t.vertices.map(|v| Vec3::from(mesh.positions[v])))
        });
        out.extend(match lean {
            Lean::At { sine, straight } => {
                let sine = |p: Vec3| sine(p).map_or(f64::NAN, |s| s * sign);
                let edges = crate::drawing_queries::face_drawing_loops(
                    crate::drawing_queries::solid_view(solid.as_ref()),
                    body,
                    id,
                    false,
                )?;
                let mut sines: Vec<f64> = Vec::new();
                for edge in edges.iter().flatten() {
                    sines.extend(edge.curve.extremes(sine).into_iter().flatten().map(sine));
                }
                if !straight {
                    sines.extend(facets.flatten().map(sine));
                }
                FaceSlope::of(id, sines, edges.iter().flatten().all(|edge| !edge.approximate))
            }
            // Facets are wound to look out of the body.
            _ => {
                let sines = facets.filter_map(|[a, b, c]| Some((b - a).cross(c - a).normalized()?.dot(pull)));
                FaceSlope::of(id, sines, false)
            }
        });
    }
    out.sort_by_key(|slope| slope.face);
    Ok(out)
}

//! Exact loft recipes and plain messages for Catallax's typed refusals.

use catallax_numbers::Rational;
use catallax_recipe::{Number, Operation};
use catallax_shapes::{Curve, PointDef, Surface};
use catallax_topology::{Loop, Sense};
use serde_json::{Value, json};
use soliddraft_kernel_api::*;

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
pub(super) fn operation(
    profiles: &[String],
    shape: LoftShape,
    recipe: &catallax_recipe::Recipe,
    rails: Vec<catallax_recipe::StepId>,
) -> KernelResult<Operation> {
    let ids = profiles
        .iter()
        .map(|s| catallax_recipe::StepId::new(s.clone()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| refusal("loft.incompatible-sections"))?;
    let proposal = catallax_features::loft_proposal::propose(recipe, &ids, &mut catallax_numbers::Decider::default())
        .map_err(|_| refusal("loft.incompatible-sections"))?;
    let mut op = json!({"op":"loft","sections":proposal.sections,"shape":shape});
    if !rails.is_empty() {
        op["rails"] = json!(rails);
    }
    serde_json::from_value(op).map_err(|_| refusal("loft.incompatible-sections"))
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

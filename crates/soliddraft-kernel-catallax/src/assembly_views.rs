//! Catallax's view of several placed solids that hide each other. Each solid stays in the
//! model its own session built: the view takes them by reference with their placements.

use catallax_app::views::{self, PartDefinition, PartInstance, StrokeSource, Visibility};
use catallax_numbers::{Answer, Refusal, current_operation_work};
use soliddraft_kernel_api::drawing::{CurveSource, ViewCurve, ViewSpec};
use soliddraft_kernel_api::{AssemblyViewCurves, InstanceCurves, Interrupt, KernelError, KernelResult, PlacedSolid};

use crate::approximate::OwnedModelBody;
use crate::drawing_queries::{APPROXIMATE_BODY, check_exact_tolerance, curve3, direction, seam_face, view_marks};
use crate::request::QUERY_WORK;
use crate::{RequestPolicy, numerical};

/// The hidden-line view of `parts`. Tangent edges are left out unless
/// `spec.smooth_edges`, seams unless `spec.seams`.
pub(super) fn view(parts: &[PlacedSolid], spec: &ViewSpec) -> KernelResult<AssemblyViewCurves> {
    // Each placed part is given what a drawing of it alone would get.
    view_within(parts, spec, QUERY_WORK)
}

/// [`view`] with `part_work` units for each placed part, held as one allowance.
fn view_within(parts: &[PlacedSolid], spec: &ViewSpec, part_work: u64) -> KernelResult<AssemblyViewCurves> {
    if spec.frame().is_none() {
        return Err(KernelError::InvalidInput("view direction is zero or parallel to up".into()));
    }
    check_exact_tolerance(spec)?;
    let mut solids: Vec<&OwnedModelBody> = Vec::new();
    let mut firsts: Vec<&PlacedSolid> = Vec::new();
    let mut instances = Vec::with_capacity(parts.len());
    for part in parts {
        let definition = match firsts.iter().position(|first| first.solid.same(&part.solid)) {
            Some(k) => k,
            None => {
                let solid = part.solid.0.downcast_ref::<OwnedModelBody>().ok_or_else(|| {
                    KernelError::InvalidInput("a part of the view was built by another backend".into())
                })?;
                firsts.push(part);
                solids.push(solid);
                solids.len() - 1
            }
        };
        let placement = crate::body_relation::isometry(part.rotation, part.translation)?;
        instances.push(PartInstance { definition, placement });
    }
    let definitions: Vec<PartDefinition> =
        solids.iter().map(|solid| PartDefinition { model: &solid.model, body: solid.body }).collect();
    let toward = direction(spec.direction)?;
    // Held as one allowance so that a cancel reaches it: inside an allowance the parts
    // share it.
    let limit = part_work * instances.len() as u64;
    let (answer, _) = RequestPolicy::Limited(limit).run(|| {
        numerical("assembly_view", |dec| {
            let view =
                views::assembly_view(&definitions, &instances, &toward, part_work, dec).map_err(|q| q.refusal)?;
            let drawn = views::assembly_drawing(&view.value, dec)?;
            let mut marks = view.marks;
            marks.extend(&drawn.marks);
            // A step that runs out gives its work back, which only `refunded` records, and
            // the lines it did not reach stay undecided. The last charge it was refused
            // is not counted, hence the margin.
            let work = current_operation_work();
            let short = work.used.saturating_add(work.refunded) >= limit - limit / 20;
            Ok(Answer::with_marks((view.value, drawn.value, short), marks))
        })
    });
    // A cancel spends the allowance, which leaves strokes undecided instead of refusing.
    if Interrupt::current().is_some_and(|interrupt| interrupt.stopped()) {
        return Err(crate::query_error("assembly_view", Refusal::new("numbers.cancelled", "the view was cancelled")));
    }
    let answer = answer.map_err(|refusal| crate::query_error("assembly_view", refusal))?;
    let (view, drawn, short) = answer.value;
    // A refused part has its edges alone here, undecided and without its outline.
    let mut out: Vec<InstanceCurves> = view
        .instances
        .iter()
        .map(|instance| InstanceCurves { curves: instance.refused.is_none().then(Vec::new) })
        .collect();
    // Lines the work did not reach may be decided by a view of the part alone.
    for placed in view.strokes.iter().filter(|s| short && s.stroke.visibility == Visibility::Uncertain) {
        out[placed.instance].curves = None;
    }
    for (placed, curve) in view.strokes.iter().zip(drawn) {
        let stroke = &placed.stroke;
        if (stroke.smooth && !spec.smooth_edges) || (stroke.seam && !spec.seams) {
            continue;
        }
        let view_body = solids[instances[placed.instance].definition];
        let instance = &mut out[placed.instance];
        let Ok(curve) = curve else {
            instance.curves = None;
            continue;
        };
        let Some(curves) = instance.curves.as_mut() else { continue };
        let source = match stroke.source {
            StrokeSource::Edge(edge) if stroke.seam => seam_face(&view_body.model, edge)
                .ok()
                .and_then(|face| view_body.faces.get(&face).copied())
                .map_or(CurveSource::Unknown, CurveSource::Seam),
            StrokeSource::Edge(edge) => {
                view_body.edges.get(&edge).copied().map_or(CurveSource::Unknown, CurveSource::Edge)
            }
            StrokeSource::Contour(face) => {
                view_body.faces.get(&face).copied().map_or(CurveSource::Unknown, CurveSource::Silhouette)
            }
        };
        curves.push(ViewCurve {
            curve: curve3(&curve.curve),
            source,
            visible: stroke.visibility != Visibility::Hidden,
            uncertain: stroke.visibility == Visibility::Uncertain,
            smooth: stroke.smooth,
            approximate: curve.fit.is_some() || stroke.visibility == Visibility::Uncertain || view_body.approximate,
        });
    }
    let mut approximate = view_marks(&answer.marks);
    if solids.iter().any(|solid| solid.approximate) && !approximate.iter().any(|code| code == APPROXIMATE_BODY) {
        approximate.push(APPROXIMATE_BODY.into());
    }
    Ok(AssemblyViewCurves { instances: out, approximate })
}

#[cfg(test)]
mod tests {
    use soliddraft_kernel_api::drawing::StandardView;
    use soliddraft_kernel_api::{Extrude, Kernel, OpTag, Plane, Point2, Profile};

    use super::*;
    use crate::CatallaxKernel;

    /// Two blocks, one half behind the other, at every allowance from far too little to
    /// enough: a block the work did not reach is left to its own view, never handed back
    /// with undecided lines, which would draw it see-through.
    #[test]
    fn a_part_the_work_did_not_reach_is_left_to_its_own_view() {
        let kernel = CatallaxKernel::new();
        let profile = Profile::rectangle(Plane::XY, Point2::new(0.0, 0.0), 40.0, 20.0);
        let base = kernel.create_body_from_profile(&OpTag::new("profile"), &profile).unwrap();
        let extrude = Extrude { distance: 10.0, direction: None };
        let body = kernel.extrude(&OpTag::new("block"), base.body, &extrude).unwrap().body;
        let solid = kernel.view_solid(body).unwrap().expect("an exact solid");
        let at = |translation| PlacedSolid { solid: solid.clone(), translation, rotation: [0.0, 0.0, 0.0, 1.0] };
        let parts = [at([0.0; 3]), at([20.0, 30.0, 5.0])];
        let spec = ViewSpec::standard(StandardView::Front);

        let (mut left_out, mut work) = (0, 1_000);
        while work < QUERY_WORK {
            if let Ok(view) = view_within(&parts, &spec, work) {
                for instance in view.instances {
                    match instance.curves {
                        Some(curves) => assert!(curves.iter().all(|c| !c.uncertain), "see-through at {work}"),
                        None => left_out += 1,
                    }
                }
            }
            work += work / 8;
        }
        assert!(left_out > 0, "no allowance was too little for a part and enough for the view");
        let full = view_within(&parts, &spec, QUERY_WORK).unwrap();
        assert!(full.instances.iter().all(|i| i.curves.is_some()));
    }
}

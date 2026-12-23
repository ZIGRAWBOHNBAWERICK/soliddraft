//! Catallax's view of several placed solids that hide each other. Each solid stays in the
//! model its own session built: the view takes them by reference with their placements.

use catallax_app::views::{self, PartDefinition, PartInstance, StrokeSource, Visibility};
use catallax_numbers::{Answer, Refusal, current_operation_work};
use soliddraft_kernel_api::drawing::{CurveSource, ViewCurve, ViewSpec};
use soliddraft_kernel_api::{AssemblyViewCurves, InstanceCurves, Interrupt, KernelError, KernelResult, PlacedSolid};

use crate::drawing_queries::{check_exact_tolerance, curve3, direction, edge_id, face_id, seam_face, view_marks};
use crate::request::QUERY_WORK;
use crate::{RequestPolicy, Solid, numerical};

/// Catallax's code for a part or a line the request had no work left for.
const WORK_LIMIT: &str = "application.work-limit";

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
    let mut solids: Vec<&Solid> = Vec::new();
    let mut firsts: Vec<&PlacedSolid> = Vec::new();
    let mut instances = Vec::with_capacity(parts.len());
    for part in parts {
        let definition = match firsts.iter().position(|first| first.solid.same(&part.solid)) {
            Some(k) => k,
            None => {
                let solid = part.solid.0.downcast_ref::<Solid>().ok_or_else(|| {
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
    let definitions: Vec<PartDefinition> = solids
        .iter()
        .map(|solid| {
            let built = solid.app.checkpoint.built();
            PartDefinition { model: &built.model, body: built.result }
        })
        .collect();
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
    let mut out: Vec<InstanceCurves> = view
        .instances
        .iter()
        .map(|instance| InstanceCurves { curves: Some(Vec::new()), incomplete: instance.refused.is_some() })
        .collect();
    // An undecided line is drawn as visible, so a part the work did not reach would show
    // see-through: it is left to a view of its own and named.
    let undecided = view.strokes.iter().filter(|s| short && s.stroke.visibility == Visibility::Uncertain);
    let refused = view.instances.iter().enumerate();
    let refused = refused.filter(|(_, i)| i.refused.as_ref().is_some_and(|r| r.code == WORK_LIMIT));
    for i in undecided.map(|s| s.instance).chain(refused.map(|(i, _)| i)) {
        out[i] = InstanceCurves { curves: None, incomplete: true };
    }
    for (placed, curve) in view.strokes.iter().zip(drawn) {
        let stroke = &placed.stroke;
        if (stroke.smooth && !spec.smooth_edges) || (stroke.seam && !spec.seams) {
            continue;
        }
        let solid = solids[instances[placed.instance].definition];
        let instance = &mut out[placed.instance];
        let Ok(curve) = curve else {
            instance.curves = None;
            continue;
        };
        let Some(curves) = instance.curves.as_mut() else { continue };
        let source = match stroke.source {
            StrokeSource::Edge(edge) if stroke.seam => {
                CurveSource::Seam(face_id(solid, seam_face(&solid.app.checkpoint.built().model, edge)?)?)
            }
            StrokeSource::Edge(edge) => CurveSource::Edge(edge_id(solid, edge)?),
            StrokeSource::Contour(face) => CurveSource::Silhouette(face_id(solid, face)?),
        };
        curves.push(ViewCurve {
            curve: curve3(&curve.curve),
            source,
            visible: stroke.visibility != Visibility::Hidden,
            uncertain: stroke.visibility == Visibility::Uncertain,
            smooth: stroke.smooth,
            approximate: curve.fit.is_some() || stroke.visibility == Visibility::Uncertain,
        });
    }
    Ok(AssemblyViewCurves { instances: out, approximate: view_marks(&answer.marks) })
}

#[cfg(test)]
mod tests {
    use soliddraft_kernel_api::drawing::StandardView;
    use soliddraft_kernel_api::{Extrude, Kernel, OpTag, Plane, Point2, Profile};

    use super::*;
    use crate::CatallaxKernel;

    /// Two blocks, one half behind the other, at every allowance from far too little to
    /// enough: a block the work did not reach is left to its own view and named, never
    /// handed back with undecided lines, which would draw it see-through.
    #[test]
    fn a_part_the_work_did_not_reach_is_left_to_its_own_view_and_named() {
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
                        None => {
                            assert!(instance.incomplete, "left out unnamed at {work}");
                            left_out += 1;
                        }
                    }
                }
            }
            work += work / 8;
        }
        assert!(left_out > 0, "no allowance was too little for a part and enough for the view");
        let full = view_within(&parts, &spec, QUERY_WORK).unwrap();
        assert!(full.instances.iter().all(|i| i.curves.is_some() && !i.incomplete));
    }
}

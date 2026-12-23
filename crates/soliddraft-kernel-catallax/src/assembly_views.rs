//! Catallax's view of several placed solids that hide each other. Each solid stays in the
//! model its own session built: the view takes them by reference with their placements.

use catallax_app::views::{self, PartDefinition, PartInstance, StrokeSource, Visibility};
use catallax_numbers::{Answer, Refusal};
use soliddraft_kernel_api::drawing::{CurveSource, ViewCurve, ViewSpec};
use soliddraft_kernel_api::{AssemblyViewCurves, InstanceCurves, Interrupt, KernelError, KernelResult, PlacedSolid};

use crate::drawing_queries::{check_exact_tolerance, curve3, direction, edge_id, face_id, seam_face, view_marks};
use crate::{RequestPolicy, Solid, numerical};

/// The work a part's own view, and an instance behind the others, is each held to.
const PART_WORK: u64 = catallax_app::TARGET_BUILD_WORK;

/// The hidden-line view of `parts`. Tangent edges are left out unless
/// `spec.smooth_edges`, seams unless `spec.seams`.
pub(super) fn view(parts: &[PlacedSolid], spec: &ViewSpec) -> KernelResult<AssemblyViewCurves> {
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
    // All the work the view's own scheme could spend, held as one allowance so that a
    // cancel reaches it: inside an allowance the parts share it.
    let limit = 2 * PART_WORK * instances.len() as u64;
    let (answer, _) = RequestPolicy::Limited(limit).run(|| {
        numerical("assembly_view", |dec| {
            let view =
                views::assembly_view(&definitions, &instances, &toward, PART_WORK, dec).map_err(|q| q.refusal)?;
            let drawn = views::assembly_drawing(&view.value, dec)?;
            let mut marks = view.marks;
            marks.extend(&drawn.marks);
            Ok(Answer::with_marks((view.value, drawn.value), marks))
        })
    });
    // A cancel spends the allowance, which leaves strokes undecided instead of refusing.
    if Interrupt::current().is_some_and(|interrupt| interrupt.stopped()) {
        return Err(crate::query_error("assembly_view", Refusal::new("numbers.cancelled", "the view was cancelled")));
    }
    let answer = answer.map_err(|refusal| crate::query_error("assembly_view", refusal))?;
    let (view, drawn) = answer.value;
    let mut out: Vec<InstanceCurves> = view
        .instances
        .iter()
        .map(|instance| InstanceCurves { curves: Some(Vec::new()), incomplete: instance.refused.is_some() })
        .collect();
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

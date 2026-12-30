//! A profile swept up to a chosen face, or to the next one. Up to a chosen face it goes on as well
//! on a body known only within a tolerance, or on a file's exact body where the exact step has no
//! answer. Up to the next face needs an exact body.

use serde_json::json;
use soliddraft_kernel_api::*;

use crate::{CatallaxKernel, Way, native};

pub(crate) fn extrude(
    kernel: &CatallaxKernel,
    tag: &OpTag,
    profile: BodyId,
    target: BodyId,
    direction: Option<Vec3>,
    limit: &ExtrudeLimit,
) -> KernelResult<OpResult> {
    if kernel.state()?.get(profile)?.solid.is_some() {
        return Err(KernelError::InvalidInput("extrude_to needs a profile".into()));
    }
    let exact = direction.map(|d| native::vector(d, "sweep direction")).transpose()?;
    let run = |way| {
        let face = match limit {
            ExtrudeLimit::UpToNext => None,
            ExtrudeLimit::UpToFace { face } => {
                let names = kernel.face_edit_refs(target, &[*face], way)?;
                let Ok([name]) = <[_; 1]>::try_from(names) else {
                    return Err(KernelError::cannot(
                        "This face is one of several pieces of a cut face",
                        "pick a face that is in one piece",
                    ));
                };
                Some(name)
            }
        };
        let state = kernel.state()?;
        let (target_step, profile_step) = (state.step(target)?, state.step(profile)?);
        let native = match face {
            None => {
                state.feature_solid(target)?;
                catallax_recipe::Operation::ExtrudeNext {
                    target: target_step,
                    profile: profile_step,
                    direction: exact.clone(),
                }
            }
            Some(limit) => catallax_recipe::Operation::ExtrudeTo {
                target: target_step,
                profile: profile_step,
                direction: exact.clone(),
                limit,
            },
        };
        let sweep = json!({"profile": state.get(profile)?.result, "direction": direction});
        let base = state.get(target)?.result.clone();
        let step = json!({"op":"native","base":base,"native":native,"sweep":sweep});
        // The swept solid's history starts at the profile: the target is only read.
        kernel.operation_reading(state, tag, OpKind::ExtrudeTo, &[profile], &[target], &[], step, way)
    };
    match limit {
        ExtrudeLimit::UpToNext => run(Way::Recipe),
        ExtrudeLimit::UpToFace { .. } => kernel.either_way(&[target], false, run).map_err(|refused| match refused {
            // A place on the body too thin or too close for the sweep to be told from it.
            KernelError::Failed { message, .. } if message.starts_with("tolerant.") => KernelError::cannot(
                "The extrusion could not be built up to that face",
                "move the sketch a little, pick another face or give it a depth",
            ),
            other => other,
        }),
    }
}

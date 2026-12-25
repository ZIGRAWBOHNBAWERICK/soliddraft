//! The B-rep prims of a scene made into parts.
//!
//! A prim's arrays are in the file's units and axes and its node may scale them, where a part is
//! in millimetres and placed rigidly. The scale goes into the part and the rest places it. A
//! node that stretches, shears or mirrors its solid has no such split and is named.

use std::collections::BTreeMap;
use std::sync::Arc;

use glam::{DMat3, DMat4, DQuat};
use soliddraft_assembly::{StepSolid, solid_from_step};
use soliddraft_kernel_api::{Kernel, KernelError, SceneBrep};

use crate::assemble::appearance;
use crate::shown::shown;
use crate::{BrepArray, ImportError, Scene, ScenePart};

/// How far a frame may be from a turn and one scale, as a part of the scale.
const RIGID: f64 = 1e-6;

/// The scale and the rigid place in `to_root`. `None` when it does anything else.
fn split(to_root: &DMat4) -> Option<(f64, DMat4)> {
    let linear = DMat3::from_mat4(*to_root);
    let scale = linear.determinant().cbrt();
    if !(scale.is_finite() && scale > 0.0) {
        return None;
    }
    let turn = linear * (1.0 / scale);
    if !(turn.transpose() * turn).abs_diff_eq(DMat3::IDENTITY, RIGID) {
        return None;
    }
    let place = DMat4::from_rotation_translation(DQuat::from_mat3(&turn).normalize(), to_root.w_axis.truncate());
    Some((scale, place))
}

pub(crate) fn make(
    scene: &mut Scene,
    kernel: &Arc<dyn Kernel>,
    go: &dyn Fn(usize, usize, &str) -> bool,
) -> Result<(), ImportError> {
    let breps = std::mem::take(&mut scene.breps);
    if breps.is_empty() {
        return Ok(());
    }
    let looks: Vec<_> = shown(scene).iter().enumerate().map(|(i, m)| appearance(i, m)).collect();
    let mut left: Vec<String> = Vec::new();
    let mut plain: Vec<String> = Vec::new();
    for (done, brep) in breps.iter().enumerate() {
        if !go(done, breps.len(), &brep.name) {
            return Err(ImportError("Nothing was imported".into()));
        }
        let mut say = |why: String| left.push(format!("{} ({why})", brep.source));
        let Some((scale, to_root)) = split(&brep.to_root) else {
            say("its frame stretches, shears or mirrors it".into());
            continue;
        };
        let solids = kernel.solids_from_brep(&SceneBrep { arrays: &brep.arrays, millimetres_per_unit: scale });
        let solids = match solids {
            Ok(solids) => solids,
            Err(e) => {
                say(match e {
                    KernelError::InvalidInput(why) => why,
                    other => other.to_string(),
                });
                continue;
            }
        };
        if solids.is_empty() {
            say("it holds no solid".into());
        }
        let several = solids.len() > 1;
        for (n, solid) in solids.into_iter().enumerate() {
            let which = if several { format!("solid {}: ", n + 1) } else { String::new() };
            let solid = match solid {
                Ok(solid) => solid,
                Err(why) => {
                    say(format!("{which}{why}"));
                    continue;
                }
            };
            for what in &solid.skipped {
                say(format!("{which}{what}"));
            }
            let name = if n == 0 { brep.name.clone() } else { format!("{} {}", brep.name, n + 1) };
            let colour = brep.material.map(|m| looks[m].clone());
            let faces: BTreeMap<_, _> = solid
                .faces
                .iter()
                .filter_map(|(key, face)| Some((key.clone(), looks[*brep.face_materials.get(face)?].clone())))
                .collect();
            let material = brep.material.filter(|_| faces.is_empty());
            match solid_from_step(kernel, &name, solid.step, colour, &faces) {
                Ok(StepSolid { bytes, whole, unpainted }) => {
                    if !whole {
                        say(format!("{which}some of it could not be built"));
                    }
                    if unpainted > 0 {
                        let faces = if unpainted == 1 { "face" } else { "faces" };
                        plain.push(format!("{} ({which}{unpainted} {faces})", brep.source));
                    }
                    scene.parts.push(ScenePart { node: brep.node, name, bytes, to_root, material });
                }
                Err(why) => say(format!("{which}{}", why.trim_end_matches('.'))),
            }
        }
    }
    let textured = breps.iter().filter(|b| uses_images(scene, b)).map(|b| b.source.clone()).collect::<Vec<_>>();
    scene.note_each("solids show their textures' average colour; the images are not imported", &textured);
    scene.note_each("solids, or pieces of them, that are left out", &left);
    scene.note_each("solids with faces that could not take their own colour", &plain);
    // A prim that gave no part leaves its node with nothing to show.
    scene.prune();
    Ok(())
}

fn uses_images(scene: &Scene, brep: &BrepArray) -> bool {
    let mut used = brep.material.iter().chain(brep.face_materials.values());
    used.any(|m| !scene.materials[*m].textures.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::DVec3;

    #[test]
    fn a_frame_splits_into_a_scale_and_a_place() {
        let turn = DQuat::from_rotation_y(0.3);
        let at = DVec3::new(4.0, -2.0, 9.0);
        let (scale, place) = split(&DMat4::from_scale_rotation_translation(DVec3::splat(10.0), turn, at)).unwrap();
        assert!((scale - 10.0).abs() < 1e-12);
        assert!(place.abs_diff_eq(DMat4::from_rotation_translation(turn, at), 1e-12));
        assert!(split(&DMat4::from_scale(DVec3::new(1.0, 1.0, -1.0))).is_none(), "a mirror");
        assert!(split(&DMat4::from_scale(DVec3::new(1.0, 2.0, 1.0))).is_none(), "a stretch");
    }
}

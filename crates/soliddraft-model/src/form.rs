//! The freeform feature: a control cage, and the smooth solid it makes.
//!
//! The feature keeps only the cage ([`Cage`], which is legal by construction); the kernel
//! makes the surface again on every rebuild, so an edit of the cage carries the cuts and
//! rounds below it along.
//!
//! **Names.** Each face of the solid is named by the lasting number of its cage face, and by
//! how many pieces loops had cut off that face. A name made before a loop finds every piece
//! descended from the face since, as the name of any split face does, and a name made after it
//! on the piece that kept the number finds that piece alone. The kernel is told nothing of
//! this: it knows the cage's faces as they are now.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use soliddraft_kernel_api::{BooleanOp, Cage, FaceRole, KernelError, OpResult, OpTag, Origin};

use crate::Document;
use crate::evaluate::{Built, feature_error};
use crate::feature::Feature;
use crate::reference::{Generator, NamedFace};

/// A freeform solid. On a body that already has one it joins it, as a boss does.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FormFeature {
    /// The control cage, in the part's own axes.
    pub cage: Cage,
}

impl Document {
    pub(crate) fn build_form(
        &self,
        f: &Feature,
        form: &FormFeature,
        current: Option<soliddraft_kernel_api::BodyId>,
    ) -> Built {
        let kernel = &self.kernel;
        let made = match kernel.form_solid(&OpTag::new(format!("{}.form", f.id)), &form.cage) {
            Ok(made) => made,
            Err(error) => return Built::failed(current, feature_error(error)),
        };
        let names = names(&made, &form.cage);
        let result = match current {
            None => Ok(made),
            Some(body) => {
                let tag = OpTag::new(format!("{}.union", f.id));
                let joined = kernel.boolean(&tag, BooleanOp::Union, body, made.body);
                let _ = kernel.release(made.body);
                joined.map_err(|error| match error {
                    KernelError::InvalidInput(message) => KernelError::InvalidInput(message),
                    _ => KernelError::cannot("This shape cannot be joined to the part", "make it in a part of its own"),
                })
            }
        };
        self.finish(result, current, |_| names)
    }
}

/// The names of the faces `made` gave the cage, the name of each face as it is now first: it
/// is the one a new pick takes.
fn names(made: &OpResult, cage: &Cage) -> Vec<NamedFace> {
    let origins: BTreeMap<u32, Origin> = made
        .record
        .face_roles
        .iter()
        .filter_map(|o| match o.role {
            FaceRole::Form { face } => Some((face, Origin { tag: made.record.tag.clone(), role: o.role.clone() })),
            _ => None,
        })
        .collect();
    // The pieces cut off each face, in the order they were cut: their numbers only rise.
    let mut cut: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
    for &[face, from] in cage.split_from() {
        cut.entry(from).or_default().insert(face);
    }
    let name = |origin: &Origin, face: u32, pieces: usize| {
        NamedFace::new(origin.clone(), Generator::Form { face }, pieces as u32)
    };
    let mut names: Vec<NamedFace> =
        origins.iter().map(|(&face, origin)| name(origin, face, cut.get(&face).map_or(0, BTreeSet::len))).collect();
    for (&face, pieces) in &cut {
        // The name from before the piece at `before` was cut finds it, the pieces cut after
        // it, what was cut from those, and what kept the number.
        for before in 0..pieces.len() {
            let mut family = vec![face];
            let mut todo: Vec<u32> = pieces.iter().skip(before).copied().collect();
            while let Some(piece) = todo.pop() {
                family.push(piece);
                todo.extend(cut.get(&piece).into_iter().flatten().copied());
            }
            names.extend(family.iter().filter_map(|of| origins.get(of)).map(|origin| name(origin, face, before)));
        }
    }
    names
}

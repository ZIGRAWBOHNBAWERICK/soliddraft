//! The freeform feature: a control cage, and the smooth solid it makes.
//!
//! The feature keeps only the cage ([`Cage`], which is legal by construction); the kernel makes the surface again on every
//! rebuild, so an edit of the cage carries the cuts and rounds below it along. Each face of
//! the solid is named by the lasting number of its cage face, which stays with that face when
//! a point moves or a loop is added beside it.

use serde::{Deserialize, Serialize};
use soliddraft_kernel_api::{BooleanOp, Cage, FaceRole, KernelError, OpTag, Origin};

use crate::Document;
use crate::evaluate::{Built, feature_error, number};
use crate::feature::Feature;
use crate::reference::Generator;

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
        let faces = made.record.face_roles.iter().enumerate();
        let names = number(
            faces
                .filter_map(|(rank, o)| {
                    let FaceRole::Form { face } = o.role else { return None };
                    let origin = Origin { tag: made.record.tag.clone(), role: o.role.clone() };
                    Some((origin, Generator::Form { face }, rank))
                })
                .collect(),
        );
        let result = match current {
            None => Ok(made),
            Some(body) => {
                let tag = OpTag::new(format!("{}.union", f.id));
                let joined = kernel.boolean(&tag, BooleanOp::Union, body, made.body);
                let _ = kernel.release(made.body);
                joined.map_err(|error| match error {
                    KernelError::InvalidInput(message) => KernelError::InvalidInput(message),
                    _ => KernelError::InvalidInput("This shape cannot be joined to the part yet. Coming soon".into()),
                })
            }
        };
        self.finish(result, current, |_| names)
    }
}

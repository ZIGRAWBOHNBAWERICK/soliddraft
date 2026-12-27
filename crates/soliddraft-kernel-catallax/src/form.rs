//! Freeform solids from a control cage: what passes between the application and Catallax's
//! form, which makes one bicubic face for each face of the cage.

use serde_json::{Value, json};
use soliddraft_kernel_api::*;

use crate::{CatallaxKernel, Error};

/// The spline face of each cage face, quickly and in floating point.
pub(super) fn surface(cage: &Cage) -> KernelResult<Vec<FormPatch>> {
    let surface = catallax_features::form::form_surface(&engine_cage(cage)?)
        .map_err(|fault| KernelError::InvalidInput(sentence(&fault.detail)))?;
    Ok(surface
        .faces
        .iter()
        .filter_map(|face| {
            Some(FormPatch {
                face: u32::try_from(face.id).ok()?,
                knots_u: face.knots.clone(),
                knots_v: face.knots.clone(),
                points: face
                    .controls
                    .chunks(face.count)
                    .map(|row| row.iter().map(|&[x, y, z]| Vec3::new(x, y, z)).collect())
                    .collect(),
            })
        })
        .collect())
}

/// The cage's checked solid: the recipe step `form`.
pub(super) fn solid(kernel: &CatallaxKernel, tag: &OpTag, cage: &Cage) -> KernelResult<OpResult> {
    let native = catallax_recipe::Operation::Form { cage: engine_cage(cage)? };
    let step = json!({ "op": "native_body", "native": native, "sweep": Value::Null });
    let state = kernel.state()?;
    kernel.operation(state, tag, OpKind::Form, &[], step)
}

/// Why the cage's solid was refused, naming the faces and points by their numbers.
pub(super) fn refusal(error: &Error) -> KernelError {
    let why = match error {
        Error::Build(catallax_features::BuildError::Geometry { refusal, .. }) if refusal.code.starts_with("form.") => {
            sentence(&refusal.detail)
        }
        _ => "This shape could not be built.".to_owned(),
    };
    KernelError::InvalidInput(why)
}

fn sentence(detail: &str) -> String {
    let mut chars = detail.chars();
    let first = chars.next().map(char::to_uppercase);
    first.into_iter().flatten().chain(chars).chain(['.']).collect()
}

/// The cage as Catallax reads it. The record of what loops cut from what is the
/// application's own: the engine knows the cage as it is now.
fn engine_cage(cage: &Cage) -> KernelResult<catallax_recipe::Cage> {
    let mut written = serde_json::to_value(cage).expect("a cage always writes");
    if let Some(fields) = written.as_object_mut() {
        fields.remove("split_from");
    }
    serde_json::from_value(written).map_err(|_| KernelError::InvalidInput("The cage could not be read.".into()))
}

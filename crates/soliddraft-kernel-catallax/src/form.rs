//! Freeform solids from a control cage: what passes between the application and Catallax's
//! form, which makes one bicubic face for each face of the cage.

use std::sync::{Mutex, PoisonError};

use catallax_numbers::Decider;
use catallax_shapes::form::{FormCage, FormFace, FormLayout};
use serde_json::{Value, json};
use soliddraft_kernel_api::*;

use crate::{CatallaxKernel, Error};

/// How the smooth faces of a cage are made, which only its faces decide.
struct Layout {
    faces: Vec<[u32; 4]>,
    layout: FormLayout,
}

/// The last cage's layout. A pull moves points and leaves the faces, so every picture of it
/// after the first needs only the new places.
#[derive(Default)]
pub(super) struct Recent(Mutex<Option<Layout>>);

/// The spline face of each cage face, quickly and in floating point.
pub(super) fn surface(recent: &Recent, cage: &Cage) -> KernelResult<Vec<FormPatch>> {
    let mut held = recent.0.lock().unwrap_or_else(PoisonError::into_inner);
    let layout = match held.take().filter(|kept| kept.faces == cage.faces()) {
        Some(kept) => kept,
        None => Layout { faces: cage.faces().to_vec(), layout: FormLayout::new(&checked(cage)?) },
    };
    let surface = held.insert(layout).layout.surface(&places(cage));
    let patch = |(face, id): (FormFace, &u32)| FormPatch {
        face: *id,
        knots_u: face.knots.clone(),
        knots_v: face.knots,
        points: face
            .controls
            .chunks(face.count)
            .map(|row| row.iter().map(|&[x, y, z]| Vec3::new(x, y, z)).collect())
            .collect(),
    };
    Ok(surface.faces.into_iter().zip(cage.face_ids()).map(patch).collect())
}

/// The cage faces whose smooth faces pass through each other, or the one that folds.
pub(super) fn crossing(cage: &Cage) -> KernelResult<Vec<u32>> {
    let own = checked(cage)?;
    let surface = FormLayout::new(&own).surface(&places(cage));
    let found = catallax_features::form::form_crossing(&own, &surface, &mut Decider::default())
        .map_err(|refusal| KernelError::InvalidInput(sentence(&refusal.detail)))?;
    let faces = found.map(|fault| fault.faces).unwrap_or_default();
    Ok(faces.into_iter().filter_map(|face| u32::try_from(face).ok()).collect())
}

fn checked(cage: &Cage) -> KernelResult<FormCage> {
    catallax_features::form::form_cage(&engine_cage(cage)?)
        .map_err(|fault| KernelError::InvalidInput(sentence(&fault.detail)))
}

fn places(cage: &Cage) -> Vec<[f64; 3]> {
    cage.points().iter().map(|point| point.map(soliddraft_form::Num::to_f64)).collect()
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

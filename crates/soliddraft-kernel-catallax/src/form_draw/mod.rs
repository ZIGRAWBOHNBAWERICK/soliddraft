//! Development copy of the kernel's own form surface, until the pin has it. Not for merging.
#![allow(dead_code, unused, missing_docs, clippy::all)]
mod cage;
mod faces;
mod refine;

pub use cage::{CageFault, CageMirror, FormCage};
pub use faces::{FormFace, FormLayout};

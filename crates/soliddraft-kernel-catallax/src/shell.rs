//! Converts a shell request into an origin-named Catallax operation.
//!
//! The caller names the selected faces against the body the step reads. This module
//! neither measures geometry nor changes the body arena; construction and proof
//! remain with the existing native-operation application path.

use catallax_recipe::{FaceRef, Number, Operation, StepId};
use soliddraft_kernel_api::{KernelError, KernelResult};

/// Preserve the names of the open faces and the application's round-trip decimal.
/// No open face requests a closed shell, as in the kernel API.
pub(crate) fn operation(body: StepId, open: Vec<FaceRef>, thickness: f64) -> KernelResult<Operation> {
    Ok(Operation::Shell { body, open, thickness: wall(thickness)? })
}

/// Opens every face with the one reference `{}`, never a list of the faces' origins, so
/// the selection means the same after any earlier feature changes which faces exist.
pub(crate) fn all_faces(body: StepId, thickness: f64) -> KernelResult<Operation> {
    Ok(Operation::Shell { body, open: vec![FaceRef::all()], thickness: wall(thickness)? })
}

fn wall(thickness: f64) -> KernelResult<Number> {
    if !thickness.is_finite() || thickness <= 0.0 {
        return Err(KernelError::InvalidInput("shell thickness must be finite and positive".into()));
    }
    Number::parse(&thickness.to_string()).map_err(|e| KernelError::InvalidInput(format!("shell thickness: {e}")))
}

//! One view of several placed solids that hide each other, as an assembly drawing needs.

use std::any::Any;
use std::sync::Arc;

use crate::drawing::ViewCurve;

/// A body's exact solid, held apart from the kernel that built it, so one view can take
/// the parts of several kernels of one backend. Two handles that share their data are one
/// part: the backend does that part's work once.
#[derive(Clone)]
pub struct ViewSolid(pub Arc<dyn Any + Send + Sync>);

impl ViewSolid {
    /// Whether the two handles are the same solid.
    pub fn same(&self, other: &ViewSolid) -> bool {
        std::ptr::addr_eq(Arc::as_ptr(&self.0), Arc::as_ptr(&other.0))
    }
}

/// A solid and where the assembly places it.
#[derive(Clone)]
pub struct PlacedSolid {
    /// The solid, in its own frame.
    pub solid: ViewSolid,
    /// Translation in millimetres, after the rotation.
    pub translation: [f64; 3],
    /// Nonzero rotation quaternion [x, y, z, w].
    pub rotation: [f64; 4],
}

/// What one placed solid shows in a view of them all.
#[derive(Clone, Debug, Default)]
pub struct InstanceCurves {
    /// Its curves in the assembly's frame, sourced by its own edge and face ids. `None`
    /// when a line of it has no drawing curve or the view had no work left for it: draw
    /// the part from a view of its own, so that no line is lost or shown see-through.
    /// It still hides the others.
    pub curves: Option<Vec<ViewCurve>>,
    /// The part's lines could not all be worked out: what is drawn of it is marked
    /// approximate, and the user is told the part is incomplete.
    pub incomplete: bool,
}

/// A view of several placed solids.
#[derive(Clone, Debug, Default)]
pub struct AssemblyViewCurves {
    /// One entry per placed solid, in the order given.
    pub instances: Vec<InstanceCurves>,
    /// The codes that mark the whole view approximate.
    pub approximate: Vec<String>,
}

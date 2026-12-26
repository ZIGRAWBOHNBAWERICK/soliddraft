//! Freeform shapes: the faces that follow a control cage.
//!
//! The cage itself, its file form, its rules and its tools are [`soliddraft_form`]'s. A kernel
//! turns a cage into a smooth body, one bicubic face for each face of the cage.
//! [`Kernel::form_surface`](crate::Kernel::form_surface) gives those faces quickly, in
//! floating point, for drawing and picking; [`Kernel::form_solid`](crate::Kernel::form_solid)
//! builds the checked solid. Parts save the cage, never the surface.

use serde::{Deserialize, Serialize};

use crate::Vec3;

/// One face of a cage's surface: a bicubic B-spline, in ordinary floating point.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FormPatch {
    /// The lasting number of the cage face.
    pub face: u32,
    /// The knots along u, from the face's first point to its second.
    pub knots_u: Vec<f64>,
    /// The knots along v.
    pub knots_v: Vec<f64>,
    /// The control points: `points[i][j]`, `i` along u and `j` along v. The normal
    /// `du x dv` points out of the body.
    pub points: Vec<Vec<Vec3>>,
}

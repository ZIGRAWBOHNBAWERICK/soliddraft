//! The geometry-kernel interface SolidDraft owns.
//!
//! The app talks to a kernel only through the [`Kernel`] trait. A backend owns every
//! body and hands out opaque [`BodyId`] handles; no kernel type crosses the trait.
//!
//! The contract every backend keeps:
//!
//! - **Operations do not mutate.** Each operation reads its input bodies and returns a
//!   new body. Inputs stay valid and unchanged, so a failed operation always leaves the
//!   previous body as it was. Callers release bodies they no longer need.
//! - **Every operation returns `Result`.** A kernel's own success status is not trusted
//!   on its own: a backend validates each result before returning it and reports an
//!   invalid one as [`KernelError::InvalidResult`].
//! - **Every operation is recorded.** [`Kernel::history`] returns, for a body, the
//!   records of all operations that produced it, keyed by the caller's [`OpTag`], with
//!   the faces, edges and vertices each one created, modified, deleted or split, and the
//!   role of every face it created (a cap, a side swept from a given profile segment, a
//!   blend of a given edge).
//! - **Faces carry their origins.** [`FaceInfo::origins`] lists the operations and roles
//!   that made each face, kept through splits and merges. Persistent references resolve
//!   by them.
//!
//! Units are millimetres and degrees.

#[cfg(feature = "comparisons")]
pub mod comparisons;
#[cfg(feature = "contract")]
pub mod contract;
#[cfg(feature = "counting")]
pub mod counting;
pub mod drawing;
pub mod measure;
mod pair_reading;
pub mod pmi;
pub mod recognition;
mod step_structure;
pub use assembly_measure::{
    Axis, EnclosedSupport, ExactAxis, ExactAxisPlane, ExactPoint, ExactRadius, ExactRational, ExactSlope, ExactSupport,
    SupportBounds, SupportEntity, SupportSource,
};
pub use measure::{Certainty, Measurement, PairEndpoint, PairQuantity, PointProof};
pub use pair_reading::{
    ExactPair, Form, MeasuredEntity, MeasuredShape, MeasuredThing, PairReading, PlacedEntity, Trust, read_pair,
    read_things,
};
mod amount;
mod assembly_measure;
mod assembly_view;
pub use amount::Amount;
mod body_relation;
pub use assembly_view::{AssemblyViewCurves, InstanceCurves, PlacedSolid, ViewSolid};
pub use body_relation::{
    BodyContactFaces, BodyDistance, BodyQueryRefusal, BodyRelation, CONTACT_MM, OverlapVolume, PlacedBody,
};
mod checks;
mod edit;
mod face_levels;
mod field;
mod form;
mod geometry;
mod gpu_preview;
mod history;
mod ids;
mod iges;
mod import;
mod interrupt;
mod lookup;
mod made;
mod made_sides;
mod profile;
pub mod scan;
mod scene_solid;
pub mod slopes;
mod sweep;

pub use checks::{IndependentCheck, IndependentStep, PrintMesh, PrintReport};
pub use edit::{ConstructionEdit, ConstructionFace, ConstructionMesh, ProofWork, ScalarEdit, ScalarParameter};
pub use face_levels::{FaceLevel, FaceLevelPoints};
pub use field::{
    DistanceGrade, ExactRange, ExchangedMoments, FieldMass, FieldMassAccuracy, Grade, GradeAxis, GradeFaces, GradeKind,
    GradedField, LinearGrade, PointGrade, ProxyMoments, RadialGrade, StandInExport, StandInReport,
};
pub use form::{FormPatch, form_bounds};
pub use geometry::{Aabb, DimensionSide, Plane, Point2, Vec3, dimension_side};
pub use gpu_preview::GpuPreview;
pub use history::{EntityChanges, FaceOrigin, FaceRole, HistoryRecord, HolePart, OpKind, Origin, Split};
pub use ids::{BodyId, EdgeId, FaceId, OpTag, VertexId};
pub use iges::{IgesExport, IgesOptions, IgesReport};
pub use import::{
    FaceTolerance, FileReplacement, FileReplacementRequest, ImportFormat, ImportPose, ImportStepRequest,
    ImportStepResult, ImportedBody, RepairDerivative, RepairRecord, RepairSource, ReplacedImport, SharedJson,
};
pub use interrupt::{Interrupt, Registration, Stopper};
pub use lookup::Lookup;
pub use made::{MadeEdge, MadeFace, MadeNames};
pub use made_sides::MadeSides;
pub use profile::{BezierControls, Loop, PROFILE_JOIN_TOLERANCE, Profile, ProfileError, Segment};
pub use scene_solid::{
    BrepSolid, BrepValues, FittedFaces, MeshSolid, ReplacedTriangles, SceneBrep, SceneMesh, SolidSource, StayedFlat,
};
pub use soliddraft_form::Cage;
pub use step_structure::{StepComponent, StepContent, StepDefinition, StepProblem, StepStructure};
pub use sweep::{ArcTurn, PathOffset, PathSegment, Sweep, SweepOrientation};

/// Body edits use stable tool keys and face references in a document and resolved
/// handles at evaluation.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum ShapeEdit<T = u32, F = FaceId> {
    /// Divide at a plane and keep one side.
    Split {
        /// Point on the plane, in mm.
        point: [f64; 3],
        /// Points toward the positive side.
        normal: [f64; 3],
        /// Keep the positive side instead of the negative side.
        keep_above: bool,
    },
    /// Divide faces at their intersections with another body.
    Imprint {
        /// Separate tool body.
        tool: T,
    },
    /// Divide at the sheet a path sweeps along a direction, both ways, and keep one side.
    SplitBySheet {
        /// The path, in model coordinates.
        path: Sweep,
        /// The direction the path sweeps along.
        direction: [f64; 3],
        /// Keep the side the sheet's normal points to: the path's tangent crossed with the
        /// direction.
        keep_above: bool,
    },
    /// Divide faces along a path: where its curves lie on the body, or, with a direction,
    /// where the sheet the path sweeps along it, both ways, meets the chosen faces.
    ImprintPath {
        /// The path, in model coordinates.
        path: Sweep,
        /// Projects the path along this direction.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        direction: Option<[f64; 3]>,
        /// The faces a projection divides; every face it meets when empty.
        #[serde(default = "Vec::new", skip_serializing_if = "Vec::is_empty")]
        faces: Vec<F>,
    },
    /// A sheet of patches spanning a closed path of lines and arcs. It is a body of its own,
    /// built by [`Kernel::fill`], never an edit of another body.
    Fill {
        /// The closed path, in model coordinates.
        path: Sweep,
    },
    /// Leave one face out of the body and fill it again from its edges.
    FillFace {
        /// The face: one loop of four line or arc edges. None until one is picked.
        #[serde(skip_serializing_if = "Option::is_none")]
        face: Option<F>,
    },
    /// Extend the carrier of a single spline sheet.
    ExtendSurface {
        /// Extend in V instead of U.
        along_v: bool,
        /// New boundary parameter outside the current range.
        target: f64,
    },
    /// Twist about a directed axis.
    Twist {
        /// Point on the axis, in mm.
        point: [f64; 3],
        /// Axis direction.
        axis: [f64; 3],
        /// Signed rotation in degrees over the reference length.
        angle: f64,
        /// Reference length in mm.
        length: f64,
    },
    /// Bend toward the given direction.
    Bend {
        /// Point on the axis, in mm.
        point: [f64; 3],
        /// Axis direction.
        axis: [f64; 3],
        /// Direction perpendicular to the axis.
        toward: [f64; 3],
        /// Neutral radius in mm.
        radius: f64,
    },
}

impl<T, F> ShapeEdit<T, F> {
    /// Operation recorded in the model history.
    pub fn kind(&self) -> OpKind {
        match self {
            Self::Split { .. } | Self::SplitBySheet { .. } => OpKind::Split,
            Self::Imprint { .. } | Self::ImprintPath { .. } => OpKind::Imprint,
            Self::ExtendSurface { .. } => OpKind::ExtendSurface,
            Self::Fill { .. } | Self::FillFace { .. } => OpKind::Fill,
            Self::Bend { .. } => OpKind::Bend,
            Self::Twist { .. } => OpKind::Twist,
        }
    }

    /// Feature name shown in the history and editor.
    pub fn label(&self) -> &'static str {
        match self {
            Self::Split { .. } | Self::SplitBySheet { .. } => "Split",
            Self::Imprint { .. } | Self::ImprintPath { .. } => "Imprint",
            Self::ExtendSurface { .. } => "Extend surface",
            Self::Fill { .. } | Self::FillFace { .. } => "Fill",
            Self::Bend { .. } => "Bend",
            Self::Twist { .. } => "Twist",
        }
    }

    /// Resolve an imprint's tool in the model state immediately before this step.
    pub fn resolve(self, lookup: impl FnOnce(T) -> Option<BodyId>) -> Option<ShapeEdit<BodyId, F>> {
        Some(match self {
            Self::Split { point, normal, keep_above } => ShapeEdit::Split { point, normal, keep_above },
            Self::Imprint { tool } => ShapeEdit::Imprint { tool: lookup(tool)? },
            Self::SplitBySheet { path, direction, keep_above } => {
                ShapeEdit::SplitBySheet { path, direction, keep_above }
            }
            Self::ImprintPath { path, direction, faces } => ShapeEdit::ImprintPath { path, direction, faces },
            Self::ExtendSurface { along_v, target } => ShapeEdit::ExtendSurface { along_v, target },
            Self::Fill { path } => ShapeEdit::Fill { path },
            Self::FillFace { face } => ShapeEdit::FillFace { face },
            Self::Twist { point, axis, angle, length } => ShapeEdit::Twist { point, axis, angle, length },
            Self::Bend { point, axis, toward, radius } => ShapeEdit::Bend { point, axis, toward, radius },
        })
    }

    /// Resolve the faces an edit chooses, one at a time. Every face that fails is
    /// reported, with its index, so each can be repaired.
    pub fn try_map_faces<G, E>(
        self,
        mut face: impl FnMut(F) -> Result<G, E>,
    ) -> Result<ShapeEdit<T, G>, Vec<(usize, E)>> {
        Ok(match self {
            Self::ImprintPath { path, direction, faces } => {
                let mut mapped = Vec::with_capacity(faces.len());
                let mut failed = Vec::new();
                for (index, f) in faces.into_iter().enumerate() {
                    match face(f) {
                        Ok(g) => mapped.push(g),
                        Err(error) => failed.push((index, error)),
                    }
                }
                if !failed.is_empty() {
                    return Err(failed);
                }
                ShapeEdit::ImprintPath { path, direction, faces: mapped }
            }
            Self::Split { point, normal, keep_above } => ShapeEdit::Split { point, normal, keep_above },
            Self::Imprint { tool } => ShapeEdit::Imprint { tool },
            Self::SplitBySheet { path, direction, keep_above } => {
                ShapeEdit::SplitBySheet { path, direction, keep_above }
            }
            Self::ExtendSurface { along_v, target } => ShapeEdit::ExtendSurface { along_v, target },
            Self::Fill { path } => ShapeEdit::Fill { path },
            Self::FillFace { face: f } => {
                ShapeEdit::FillFace { face: f.map(&mut face).transpose().map_err(|error| vec![(0, error)])? }
            }
            Self::Twist { point, axis, angle, length } => ShapeEdit::Twist { point, axis, angle, length },
            Self::Bend { point, axis, toward, radius } => ShapeEdit::Bend { point, axis, toward, radius },
        })
    }

    /// The faces this edit chooses.
    pub fn faces(&self) -> &[F] {
        match self {
            Self::ImprintPath { faces, .. } => faces,
            Self::FillFace { face } => face.as_slice(),
            _ => &[],
        }
    }
}

use std::sync::{Arc, OnceLock};

use serde::{Deserialize, Serialize};

/// Which boolean to run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BooleanOp {
    /// Material in either body.
    Union,
    /// Material in the target but not in the tool.
    Subtract,
    /// Material in both bodies.
    Intersect,
}

impl BooleanOp {
    /// The history kind of this boolean.
    pub fn kind(self) -> OpKind {
        match self {
            BooleanOp::Union => OpKind::Union,
            BooleanOp::Subtract => OpKind::Subtract,
            BooleanOp::Intersect => OpKind::Intersect,
        }
    }
}

/// Radius law or section for an edge fillet.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FilletStyle {
    /// A circular section of constant radius.
    #[default]
    Circular,
    /// Interpolate the two radii by arc length, starting at the lower X/Y/Z endpoint.
    Variable {
        /// The radius at the other end, in millimetres.
        end_radius: f64,
        /// Start at the higher endpoint instead.
        reverse: bool,
    },
    /// A section that matches the support curvature at both rails.
    CurvatureContinuous,
    /// Curvature-continuous corner patches.
    CurvatureContinuousCorner,
    /// Curvature-continuous corner patches with a custom setback.
    CurvatureContinuousSetback {
        /// Distance along each edge from the corner, in millimetres.
        setback: f64,
        /// What to do when an edge is too short for the setback.
        #[serde(default, skip_serializing_if = "SetbackFit::is_keep")]
        fit: SetbackFit,
    },
}

/// How a setback corner fits an edge shorter than its setback.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SetbackFit {
    /// Keep every setback; an edge that is too short refuses.
    #[default]
    Keep,
    /// Shorten every transition to the shortest run that fits.
    Reduce,
    /// Shorten only the transitions that do not fit, each to its own run.
    Taper,
}

impl SetbackFit {
    /// Whether this is the default, which saved parts leave out.
    pub fn is_keep(&self) -> bool {
        matches!(self, Self::Keep)
    }
}

impl FilletStyle {
    /// Whether this is the legacy default profile.
    pub fn is_circular(&self) -> bool {
        matches!(self, Self::Circular)
    }
}

/// A right-handed turn of an imported face about a model-space line.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct FaceTurn {
    /// A point on the axis, in millimetres.
    pub origin: Vec3,
    /// The axis direction.
    pub axis: Vec3,
    /// Signed angle in degrees.
    pub degrees: f64,
}

/// A direct edit to a picked face of an imported solid.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FaceEdit {
    /// Remove the face and extend its neighbouring faces.
    Delete,
    /// Remove the connected cylindrical round.
    DeleteRound,
    /// Close the cavity containing the selected wall.
    DeleteHole,
    /// Reconstruct the face after an optional turn and a translation.
    Move {
        /// Translation applied after the turn, in millimetres.
        translation: Vec3,
        /// Optional rotation.
        turn: Option<FaceTurn>,
    },
    /// Slide the face along its outward normal.
    Offset {
        /// Signed displacement in millimetres.
        distance: f64,
    },
    /// Rebuild against the support of a second face on the body.
    Replace {
        /// The face providing the replacement surface.
        support: FaceId,
    },
    /// Rebuild a planar face on another plane.
    ReplacePlane {
        /// A point on the new plane, in millimetres.
        origin: Vec3,
        /// The new plane's normal; either sense gives the same face.
        normal: Vec3,
    },
}

/// Parameters of a linear extrusion of a profile body.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Extrude {
    /// Distance to sweep, greater than zero.
    pub distance: f64,
    /// Unit sweep direction. `None` uses the profile plane's normal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direction: Option<Vec3>,
}

/// A sketch's exact supporting face and signed normal offset.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FaceSupport {
    /// Body carrying the face.
    pub body: BodyId,
    /// Planar face whose outward normal defines the sketch normal.
    pub face: FaceId,
    /// Signed offset in millimetres.
    pub offset: f64,
}

/// Where a profile goes from its plane: onto a face parallel to it, and then along the normal,
/// across the plane and round.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProfilePlace {
    /// A planar face parallel to the plane, which the profile is moved straight onto.
    pub face: Option<(BodyId, FaceId)>,
    /// How far on from there, along the plane's normal, in millimetres.
    pub offset: f64,
    /// Where the profile's origin goes, in the plane's coordinates.
    pub at: Point2,
    /// The turn about that point: the cosine and the sine of half the angle, counter-clockwise
    /// about the normal, both of them times any one number. Decimals here are an exact turn.
    pub turn: (f64, f64),
}

impl Default for ProfilePlace {
    fn default() -> Self {
        ProfilePlace { face: None, offset: 0.0, at: Point2::new(0.0, 0.0), turn: (1.0, 0.0) }
    }
}

impl ProfilePlace {
    /// The profile's plane there, in doubles, with the face `onto` millimetres from the plane.
    pub fn plane(&self, plane: &Plane, onto: f64) -> Plane {
        let (w, z) = self.turn;
        let square = w * w + z * z;
        let (c, s) = ((w * w - z * z) / square, 2.0 * w * z / square);
        Plane {
            origin: plane.to_world(self.at) + plane.normal * (onto + self.offset),
            normal: plane.normal,
            x_dir: plane.x_dir * c + plane.y_dir() * s,
        }
    }
}

/// A number as the program that made it meant it. Binary arithmetic leaves 118 degrees as
/// 117.99999999999999 and a whole turn as 360.00000000000006, and an exact reading after that
/// takes another number: a listed choice is missed, a limit is passed, and an angle whose
/// sine is cheap to write stands beside the one that was meant. A value within round-off of a
/// decimal of twelve digits is that decimal; any other value is left as it is.
pub fn as_meant(value: f64) -> f64 {
    let short: f64 = format!("{value:.11e}").parse().unwrap_or(value);
    if (short - value).abs() <= value.abs() * 1e-13 { short } else { value }
}

/// Parameters of a revolution of a profile body about an axis.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Revolve {
    /// A point on the axis.
    pub axis_origin: Vec3,
    /// Unit axis direction. Positive angles turn counter-clockwise about it.
    pub axis_direction: Vec3,
    /// Sweep angle in degrees, in (0, 360].
    pub angle_deg: f64,
}

/// Where one hole starts and which way it drills.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct HolePlacement {
    /// The point on the hole's axis where depth zero is, usually on the entry face.
    pub point: Vec3,
    /// The drilling direction, into the material.
    pub direction: Vec3,
    /// The same placement as authored on a planar face. A backend with exact numbers
    /// builds from it, because `point` has passed through the face's binary64 frame.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_face: Option<FacePoint>,
}

/// A point in the sketch frame of a planar face of the body being drilled, or of the body
/// `of` names.
///
/// That frame has its origin at the world origin projected onto the face. Its X axis is the
/// world Z axis crossed with the face's outward normal, or the world X axis projected onto
/// a horizontal face, and its Y axis is the normal crossed with X.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct FacePoint {
    /// The face.
    pub face: FaceId,
    /// Along the frame's X axis, mm.
    pub u: f64,
    /// Along the frame's Y axis, mm.
    pub v: f64,
    /// How far into the face, against its outward normal, the placement's depth zero lies,
    /// mm: where a later stage of a stepped hole starts.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub depth: f64,
    /// The body whose face this is, when it is not the body being drilled: a stage of a
    /// stepped hole is placed from the face the hole started on, which an earlier stage
    /// has since cut.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub of: Option<BodyId>,
}

impl FacePoint {
    /// A point on a face of the body being drilled.
    pub fn new(face: FaceId, u: f64, v: f64) -> Self {
        FacePoint { face, u, v, depth: 0.0, of: None }
    }
}

/// How deep a hole's main wall goes.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HoleDepth {
    /// To this depth below the placement point.
    Blind {
        /// Depth in millimetres, greater than zero.
        depth: f64,
    },
    /// Through everything along the drilling direction.
    Through,
}

/// The bottom of a blind hole.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HoleTip {
    /// A flat floor.
    Flat,
    /// A drill-point cone.
    Cone {
        /// Full angle in degrees, in (0, 180); 118 for a standard drill.
        angle_deg: f64,
    },
}

/// A counterbore or countersink at a hole's entry.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HoleHead {
    /// A wider cylinder at the entry.
    Counterbore {
        /// Diameter, more than the hole's.
        diameter: f64,
        /// Depth below the placement point.
        depth: f64,
    },
    /// A cone at the entry.
    Countersink {
        /// Diameter at depth zero, more than the hole's.
        diameter: f64,
        /// Full angle in degrees, in (0, 180); 82, 90 and 100 are standard.
        angle_deg: f64,
    },
}

/// Parameters of a set of holes drilled into a solid.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Hole {
    /// One entry per hole.
    pub placements: Vec<HolePlacement>,
    /// Diameter of the main wall.
    pub diameter: f64,
    /// Depth of the main wall.
    pub depth: HoleDepth,
    /// The bottom of a blind hole.
    pub tip: HoleTip,
    /// A counterbore or countersink at the entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<HoleHead>,
}

/// The copy number of grid cell (i, j) is `i + GRID_STRIDE * j`. A row keeps its numbers
/// when the grid gains or loses rows or columns, and a one-row grid numbers its copies as
/// a linear pattern does.
pub const GRID_STRIDE: u32 = 1000;

/// The grid cell (i, j) of a pattern copy number.
pub fn grid_cell(instance: u32) -> [u32; 2] {
    [instance % GRID_STRIDE, instance / GRID_STRIDE]
}

/// How a copy is named to the user: its number along a row, or "i,j" off the first row.
pub fn copy_label(instance: u32) -> String {
    match grid_cell(instance) {
        [i, 0] => i.to_string(),
        [i, j] => format!("{i},{j}"),
    }
}

/// Where a pattern's copies go. Copy `k` runs from 0, the body itself.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PatternLayout {
    /// Copy `k` is translated by `k` times `step`.
    Linear {
        /// The translation between neighbouring copies.
        step: Vec3,
        /// Number of copies, including the body itself.
        count: u32,
    },
    /// Copy `k` is turned by `k` times `angle_deg` about the axis.
    Circular {
        /// A point on the axis.
        axis_origin: Vec3,
        /// The axis direction; positive angles turn counter-clockwise about it.
        axis_direction: Vec3,
        /// Number of copies, including the body itself.
        count: u32,
        /// The angle between neighbouring copies, in degrees.
        angle_deg: f64,
    },
    /// Copies on a grid. Cell (i, j) moves by `i` times `step` plus `j` times
    /// `second_step` and is copy number `i + GRID_STRIDE * j`. Cell (0, 0) is the body
    /// itself.
    Grid {
        /// The translation between neighbouring copies along the first direction.
        step: Vec3,
        /// Number of columns along the first direction, including the original's.
        count: u32,
        /// The translation between neighbouring rows.
        second_step: Vec3,
        /// Number of rows, including the original's.
        second_count: u32,
        /// Cells left out, as (i, j).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        skipped: Vec<[u32; 2]>,
    },
    /// Copy 1 is reflected in a plane. Only features are copied this way; a whole body
    /// is mirrored by [`Kernel::mirror`].
    Mirror {
        /// A point on the mirror plane.
        plane_origin: Vec3,
        /// The mirror plane's normal.
        plane_normal: Vec3,
    },
}

impl PatternLayout {
    /// Each copy's number and grid cell, the original left out, in the order copies are
    /// made: along the first direction, then row by row.
    pub fn copies(&self) -> Vec<(u32, [u32; 2])> {
        match self {
            Self::Linear { count, .. } | Self::Circular { count, .. } => (1..*count).map(|k| (k, [k, 0])).collect(),
            Self::Mirror { .. } => vec![(1, [1, 0])],
            Self::Grid { count, second_count, skipped, .. } => (0..*second_count)
                .flat_map(|j| (0..*count).map(move |i| [i, j]))
                .filter(|cell| *cell != [0, 0] && !skipped.contains(cell))
                .map(|[i, j]| (i + GRID_STRIDE * j, [i, j]))
                .collect(),
        }
    }
}

/// Which side of selected faces receives the thickened material.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThickenSide {
    /// Along the outward face normals.
    #[default]
    Front,
    /// Against the outward face normals.
    Back,
}

/// What a wrap does to its face.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WrapMode {
    /// Raises the wrapped region off the face.
    #[default]
    Emboss,
    /// Sinks the wrapped region into the body.
    Deboss,
    /// Divides the face along the wrapped outline.
    Scribe,
}

impl WrapMode {
    /// The name people read.
    pub fn label(self) -> &'static str {
        match self {
            WrapMode::Emboss => "Emboss",
            WrapMode::Deboss => "Deboss",
            WrapMode::Scribe => "Scribe",
        }
    }
}

/// A sketch region laid onto one face of a body by arc length.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Wrap {
    /// Emboss, deboss or scribe.
    pub mode: WrapMode,
    /// How far an emboss rises or a deboss sinks, in mm. A scribe has none.
    pub height: f64,
}

fn graded_thickness_unavailable() -> KernelError {
    KernelError::Unsupported("Field-driven thickness is unavailable here.".into())
}

/// A solid made from selected faces at a constant thickness.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Thicken {
    /// Faces of the input body to thicken.
    pub faces: Vec<FaceId>,
    /// Positive thickness in millimetres.
    pub thickness: f64,
    /// Where the material lies relative to the selected faces.
    pub side: ThickenSide,
}

/// Parameters of a reflection of a solid in a plane.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Mirror {
    /// A point on the mirror plane.
    pub plane_origin: Vec3,
    /// The mirror plane's normal.
    pub plane_normal: Vec3,
    /// Unites the reflection with the original when true.
    pub keep_original: bool,
}

/// Parameters of a draft: faces tilted away from a pull direction about a neutral plane.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Draft {
    /// The direction the part leaves its mould in.
    pub pull: Vec3,
    /// A point on the neutral plane, where drafted faces keep their place.
    pub neutral_origin: Vec3,
    /// The neutral plane's normal.
    pub neutral_normal: Vec3,
    /// Draft angle in degrees, in (-90, 90).
    pub angle_deg: f64,
}

/// The supported lattice cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LatticeCell {
    /// Axis-aligned cubic beams.
    Cubic,
    /// Beams from the cell centre to its eight corners.
    BodyCentred,
    /// Beams from each face centre to its four corners.
    FaceCentred,
    /// Face-centred beams with links between neighbouring face centres.
    Octet,
}

impl LatticeCell {
    /// Cells available in the lattice editor.
    pub const ALL: [Self; 4] = [Self::Cubic, Self::BodyCentred, Self::FaceCentred, Self::Octet];

    /// The name shown in the editor.
    pub fn label(self) -> &'static str {
        match self {
            Self::Cubic => "Cubic",
            Self::BodyCentred => "Body centred",
            Self::FaceCentred => "Face centred",
            Self::Octet => "Octet",
        }
    }
}

/// A terminal field is fixed to the part origin and axes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldFrame {
    /// The part frame, with a lattice node at its origin.
    #[default]
    Part,
}

/// The supported gyroid kind.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GyroidKind {
    /// The material where the gyroid function is at most the level.
    #[default]
    Network,
}

/// A certified, labelled field file and its proof report.
#[derive(Clone, Debug)]
pub struct FieldExport {
    /// The labelled binary STL.
    pub bytes: Vec<u8>,
    /// The proof attached to those bytes.
    pub report: FieldReport,
}

/// Proof and approximation metadata of a field mesh.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FieldReport {
    /// The label format in the file's header, `catallax-print-stl/1`.
    pub label: String,
    /// Field meshes approximate the native field.
    pub approximate: bool,
    /// Native export route.
    pub route: String,
    /// Exact rational requested accuracy in millimetres.
    pub requested_accuracy_mm: String,
    /// Exact rational smallest detail the stage keeps, in millimetres.
    pub minimum_detail_mm: String,
    /// Proven two-sided bound, including file rounding.
    pub deviation_bound_mm: f64,
    /// Closed, oppositely paired surface.
    pub closed: bool,
    /// Free of self-intersection by its conforming construction.
    pub non_self_intersecting: bool,
    /// One connected component.
    pub connected: bool,
    /// Number of components.
    pub components: usize,
    /// Written triangles.
    pub triangles: usize,
    /// Shared vertices.
    pub vertices: usize,
    /// Candidate-grid and certificate cells the export may visit, across all attempts.
    pub max_cells: usize,
    /// Vertices the mesh may have.
    pub max_vertices: usize,
    /// Deterministic work units the export used.
    pub work: u64,
    /// SHA-256 of the labelled file.
    pub sha256: String,
}

/// Parameters of the final lattice stage.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Lattice {
    /// Cell type.
    pub cell: LatticeCell,
    /// Cubic cell edge length in millimetres.
    pub cell_size_mm: f64,
    /// Beam radius in millimetres, read at each point; it controls density.
    pub radius_mm: Grade,
    /// Fixed part frame.
    pub frame: FieldFrame,
    /// Accuracy the lattice is proven to, in millimetres.
    pub accuracy_mm: f64,
    /// The smallest detail the lattice keeps, in millimetres.
    pub min_detail_mm: f64,
}

/// Parameters of the final gyroid stage.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Gyroid {
    /// Gyroid kind.
    pub kind: GyroidKind,
    /// Length of one period in millimetres.
    pub period_mm: f64,
    /// Dimensionless level of the gyroid function, which may be negative. It is not a
    /// wall thickness.
    pub level: Grade,
    /// Fixed part frame.
    pub frame: FieldFrame,
    /// Accuracy the gyroid is proven to, in millimetres.
    pub accuracy_mm: f64,
    /// The smallest detail the gyroid keeps, in millimetres.
    pub min_detail_mm: f64,
}

/// Where an extrusion stops when it is not a fixed distance.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ExtrudeLimit {
    /// At the first place the sweep crosses the target's boundary.
    UpToNext,
    /// At the first hit on a face of the target.
    UpToFace {
        /// A face of the target body.
        face: FaceId,
    },
}

/// Tessellation quality. Zero disables a control.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct TessellationParams {
    /// Maximum distance between the mesh and the surface, in millimetres.
    pub chord_height: f64,
    /// Maximum angle between tangents along a curve, in degrees.
    pub curve_angle_deg: f64,
    /// Maximum angle between normals across a triangle, in degrees.
    pub surface_angle_deg: f64,
    /// Target triangle edge length, in millimetres.
    pub max_edge_length: f64,
    /// Largest ratio of a triangle's longest edge to its shortest height. Files and
    /// requests from before this control was added leave it out, which disables it.
    #[serde(default)]
    pub max_aspect_ratio: f64,
}

impl Default for TessellationParams {
    /// 15 degrees for the surface angle: at the SMLib default of 25, triangles next to
    /// circular fillets can wind against their face normal (SMLib known issue).
    fn default() -> Self {
        TessellationParams {
            chord_height: 0.0,
            curve_angle_deg: 15.0,
            surface_angle_deg: 15.0,
            max_edge_length: 0.0,
            max_aspect_ratio: 0.0,
        }
    }
}

/// A measured display result, distinct from a certified mesh or an unmeasured preview.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DisplayBound {
    /// Named native rendering case.
    pub kind: String,
    /// Versioned rule selected before evaluation.
    pub rule: String,
    /// Preset maximum deviation in millimetres.
    pub level_mm: f64,
    /// Whole-surface deviation including screen-coordinate rounding, in millimetres.
    pub measured_mm: f64,
    /// Native measurement method over the complete surface scope.
    pub method: String,
    /// Immutable retained definition, revision and covered entities.
    pub definition: String,
}

impl DisplayBound {
    /// Rejects missing evidence or a measured deviation outside the preset rule.
    pub fn validate(&self) -> Result<(), String> {
        if self.kind != "spline display mesh"
            || self.rule.trim().is_empty()
            || self.method.trim().is_empty()
            || self.definition.trim().is_empty()
            || self.level_mm != 0.01
            || !self.measured_mm.is_finite()
            || self.measured_mm < 0.0
            || self.measured_mm > self.level_mm
        {
            return Err("The spline display needs a measured deviation within its stated 0.01 mm bound and a retained definition".into());
        }
        Ok(())
    }
}

/// The mesh to write for a body that is not exact.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SampledMesh {
    /// The triangles.
    pub mesh: Mesh,
    /// The greatest distance found between the mesh and the body's faces and edges, in
    /// millimetres, at points of every triangle. No bound is proven. `None` where some
    /// face could not be measured.
    pub stray_mm: Option<f64>,
    /// The faces at which the drawing of a solid does not close, or the first
    /// [`Self::OPEN_NAMED`] of them. `None` where it closes, and for a body that is no solid.
    pub open: Option<Vec<FaceId>>,
}

impl SampledMesh {
    /// The most faces that [`Self::open`] names.
    pub const OPEN_NAMED: usize = 8;
}

/// A triangle mesh of a body, with each triangle labelled by the face it came from.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Mesh {
    /// Vertex positions.
    pub positions: Vec<[f32; 3]>,
    /// Unit vertex normals, one per position.
    pub normals: Vec<[f32; 3]>,
    /// Three indices into `positions` per triangle, counter-clockwise seen from outside.
    pub indices: Vec<u32>,
    /// The source face of each triangle.
    pub triangle_faces: Vec<FaceId>,
    /// Requested controls this backend cannot guarantee. The mesh still meets its supported controls.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unavailable_controls: Vec<String>,
    /// True for rendering without proof. A measured bound, when present, stays distinct
    /// from a certificate. This geometry is never exported or published as proven.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unproved: bool,
    /// Native measured display evidence. This geometry remains unproved and is never exported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounded: Option<DisplayBound>,
}

impl Mesh {
    /// Number of triangles.
    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }
}

/// Whether a body encloses volume.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BodyKind {
    /// A closed solid.
    Solid,
    /// Faces that do not enclose volume, such as a profile region.
    Sheet,
}

/// How closely a body's geometry is known.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BodyAccuracy {
    /// Exact geometry, checked by the kernel.
    #[default]
    Exact,
    /// Built within a stated tolerance, with no exact proof. Its display, measurements
    /// and mass properties are estimates.
    Approximate {
        /// The tolerance the kernel stated before building, in millimetres, as a decimal.
        tolerance_mm: String,
    },
    /// Imported with sampled local tolerances, without a whole-body error certificate.
    Tolerant,
}

/// The geometric type of a face's surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SurfaceKind {
    /// A plane.
    Plane,
    /// A circular cylinder.
    Cylinder,
    /// A circular cone.
    Cone,
    /// A sphere.
    Sphere,
    /// A torus.
    Torus,
    /// A NURBS or B-spline surface.
    Spline,
    /// Any other surface, such as an offset or swept surface.
    Other,
}

/// The geometric type of an edge's curve.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CurveKind {
    /// A straight line.
    Line,
    /// A circle or circular arc held as an analytic circle.
    Circle,
    /// An ellipse or elliptical arc.
    Ellipse,
    /// A NURBS or B-spline curve. Arcs a backend builds as rational splines land here.
    Spline,
    /// Any other curve, such as an intersection curve.
    Other,
}

/// How a face's carrier relates to its retained geometric definition. This is
/// independent of tessellation quality, measurement accuracy and export rounding.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FaceAccuracy {
    /// No approximation of the face's retained surface definition.
    Exact,
    /// A checked fit, with a conservative upper bound in millimetres.
    Fitted {
        /// Maximum distance to the retained surface definition, rounded up.
        max_deviation_mm: f64,
    },
    /// The backend supplies no carrier accuracy, for example a field preview.
    #[default]
    Unknown,
    /// Part of a body built within a stated tolerance, with no exact proof.
    Approximate {
        /// The tolerance stated before the build, in millimetres.
        tolerance_mm: f64,
    },
}

/// One face of a body.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FaceInfo {
    /// Id that follows the face through history.
    pub id: FaceId,
    /// Surface type.
    pub surface: SurfaceKind,
    /// Carrier accuracy reported by the backend.
    #[serde(default)]
    pub accuracy: FaceAccuracy,
    /// Area within the trim boundary.
    pub area: f64,
    /// Area centroid.
    pub centroid: Vec3,
    /// Bounding box.
    pub bbox: Aabb,
    /// Edges on the face's boundary.
    pub edges: Vec<EdgeId>,
    /// For a planar face, the unit normal pointing out of the material (for a sheet, the
    /// side its profile plane's normal points to). `None` for curved faces.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normal: Option<Vec3>,
    /// The operations that made the face, in a stable order: its persistent identity.
    /// Empty when the backend reports no origins for it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub origins: Vec<Origin>,
}

/// A face of a body that its display leaves out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UndrawnFace {
    /// The face.
    pub face: FaceId,
    /// Its boundary encloses nothing, so there is nothing of it to draw.
    pub empty: bool,
    /// What the backend says stopped it, for a report on the kernel and not for a user.
    pub why: String,
}

/// What a reference reads of a face, taken from the exact model with no display mesh.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FaceCarrier {
    /// As [`FaceInfo::id`].
    pub id: FaceId,
    /// As [`FaceInfo::surface`].
    pub surface: SurfaceKind,
    /// As [`FaceInfo::normal`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normal: Option<Vec3>,
    /// A point of a planar face's supporting plane, not necessarily on the trimmed face.
    /// `None` for curved faces.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_plane: Option<Vec3>,
    /// The axis and radius of a face on a circular cylinder. `None` for every other
    /// face.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub axis: Option<FaceAxis>,
    /// As [`FaceInfo::origins`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub origins: Vec<Origin>,
}

/// The circular cylinder a face lies on, as nearest doubles to the exact model's values.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct FaceAxis {
    /// A point of the axis.
    pub point: Vec3,
    /// The axis's unit direction.
    pub direction: Vec3,
    /// The cylinder's radius in millimetres.
    pub radius: f64,
}

/// One edge of a body.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EdgeInfo {
    /// Id that follows the edge through history.
    pub id: EdgeId,
    /// Curve type.
    #[serde(default = "default_curve")]
    pub curve: CurveKind,
    /// Arc length.
    pub length: f64,
    /// The point at the middle of the edge's parameter range.
    pub midpoint: Vec3,
    /// Bounding box.
    pub bbox: Aabb,
    /// Faces that use the edge: two on a closed solid. A seam lists its face twice.
    pub faces: Vec<FaceId>,
    /// Canonical construction origins of the two incident faces, when the backend
    /// supplies them. These survive face merging; their order need not match `faces`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub construction_origins: Option<[Origin; 2]>,
    /// Start and end vertex; one vertex for a closed edge such as a full circle.
    #[serde(default)]
    pub vertices: Vec<VertexId>,
}

fn default_curve() -> CurveKind {
    CurveKind::Other
}

/// One vertex of a body.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VertexInfo {
    /// Id that follows the vertex through history.
    pub id: VertexId,
    /// Position.
    pub position: Vec3,
    /// Edges that end at the vertex.
    pub edges: Vec<EdgeId>,
}

/// The faces, edges and vertices of a body.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Topology {
    /// Solid or sheet.
    pub kind: BodyKind,
    /// Faces in backend order.
    pub faces: Vec<FaceInfo>,
    /// Edges in backend order.
    pub edges: Vec<EdgeInfo>,
    /// Number of vertices, the length of `vertices`.
    pub vertex_count: usize,
    /// Vertices in backend order.
    #[serde(default)]
    pub vertices: Vec<VertexInfo>,
    /// Bounding box of the whole body.
    pub bbox: Aabb,
    /// Chord tolerance when centroids, bounds and edge measures describe the display mesh.
    /// Absent when these are kernel geometric queries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_chord_height: Option<f64>,
    /// Where everything is in the lists. Whoever changes the lists of a topology that has been
    /// asked for something puts a new one here.
    #[serde(skip)]
    pub index: TopologyIndex,
}

/// Where the faces, edges and vertices of a [`Topology`] are by id, its faces by where they came
/// from and its edges by the faces they bound. Each is worked out the first time it is asked for.
/// A clone works out its own, since its lists may change. What is not in a table is not in the
/// body: nothing is searched for, so a table must be as new as its list.
#[derive(Default)]
pub struct TopologyIndex(Places);

impl Clone for TopologyIndex {
    fn clone(&self) -> Self {
        TopologyIndex::default()
    }
}

#[derive(Default)]
struct Places {
    faces: Table,
    edges: Table,
    vertices: Table,
    origins: Table,
    bounds: Table,
}

/// Where the items of one list are by a key, and how many items it had then.
#[derive(Default)]
struct Table(OnceLock<(Lookup, usize)>);

impl Table {
    fn of<T, K: std::hash::Hash, L: Iterator<Item = (K, usize)>>(
        &self,
        items: &[T],
        keys: impl FnOnce() -> L,
    ) -> &Lookup {
        let (places, count) = self.0.get_or_init(|| (Lookup::new(keys()), items.len()));
        debug_assert_eq!(*count, items.len(), "a topology that changed needs a new index");
        places
    }
}

/// It says nothing the lists do not.
impl PartialEq for TopologyIndex {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl std::fmt::Debug for TopologyIndex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TopologyIndex")
    }
}

impl Topology {
    /// How many groups of faces there are that no edge joins to another.
    pub fn face_groups(&self) -> usize {
        fn first(group: &[usize], mut i: usize) -> usize {
            while group[i] != i {
                i = group[i];
            }
            i
        }
        let mut group: Vec<usize> = (0..self.faces.len()).collect();
        let mut owner = std::collections::BTreeMap::new();
        for (i, face) in self.faces.iter().enumerate() {
            for edge in &face.edges {
                let (a, b) = (first(&group, i), first(&group, *owner.entry(*edge).or_insert(i)));
                group[a] = b;
            }
        }
        (0..group.len()).filter(|i| group[*i] == *i).count()
    }

    /// The face with this id.
    pub fn face(&self, id: FaceId) -> Option<&FaceInfo> {
        by_id(&self.faces, &self.index.0.faces, id, |face| face.id)
    }

    /// The edge with this id.
    pub fn edge(&self, id: EdgeId) -> Option<&EdgeInfo> {
        by_id(&self.edges, &self.index.0.edges, id, |edge| edge.id)
    }

    /// The vertex with this id.
    pub fn vertex(&self, id: VertexId) -> Option<&VertexInfo> {
        by_id(&self.vertices, &self.index.0.vertices, id, |vertex| vertex.id)
    }

    /// The faces that carry an origin, with their places in [`faces`](Self::faces), in that order.
    pub fn faces_from<'a>(&'a self, origin: &Origin) -> impl Iterator<Item = (usize, &'a FaceInfo)> {
        let places = self.index.0.origins.of(&self.faces, || {
            let origins = |(place, face): (usize, &'a FaceInfo)| face.origins.iter().map(move |origin| (origin, place));
            self.faces.iter().enumerate().flat_map(origins)
        });
        let faces = places.places(origin).filter_map(|place| Some((place, self.faces.get(place)?)));
        faces.filter(move |(_, face)| face.origins.contains(origin))
    }

    /// The edges that bound a face, with their places in [`edges`](Self::edges), in that order.
    pub fn edges_on(&self, face: FaceId) -> impl Iterator<Item = (usize, &EdgeInfo)> {
        let places = self.index.0.bounds.of(&self.edges, || {
            let edges = self.edges.iter().enumerate();
            edges.flat_map(|(place, edge)| edge.faces.iter().map(move |face| (*face, place)))
        });
        let edges = places.places(&face).filter_map(|place| Some((place, self.edges.get(place)?)));
        edges.filter(move |(_, edge)| edge.faces.contains(&face))
    }
}

/// The item of `items` with this id.
fn by_id<'a, T, I: Copy + Eq + std::hash::Hash>(
    items: &'a [T],
    places: &Table,
    id: I,
    of: impl Fn(&T) -> I,
) -> Option<&'a T> {
    let places = places.of(items, || items.iter().enumerate().map(|(place, item)| (of(item), place)));
    places.places(&id).filter_map(|place| items.get(place)).find(|item| of(item) == id)
}

/// An edge sampled along its exact curve, for drawing and picking.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EdgePolyline {
    /// The edge.
    pub edge: EdgeId,
    /// Points on the curve from the edge's start vertex to its end vertex. A closed edge
    /// repeats its first point at the end.
    pub points: Vec<Vec3>,
}

/// Mass properties at unit density.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "MassFields", into = "MassFields")]
pub struct MassProperties {
    /// Enclosed volume, in cubic millimetres. Zero for a sheet. When it is an estimate, as on
    /// a body whose geometry is approximate, every number here is one.
    pub volume: Amount,
    /// Total surface area, in square millimetres.
    pub area: f64,
    /// Centre of mass. For a sheet, the area centroid.
    pub centroid: Vec3,
    /// Inertia tensor about the centroid, along world axes, at unit density.
    /// Absent when the backend cannot yet compute inertia.
    pub inertia: Option<[[f64; 3]; 3]>,
}

/// How [`MassProperties`] is written out: `volume` is a plain number, and `estimate` stands
/// beside it when it is one. Scripts, checks and saved files read these names.
#[derive(Serialize, Deserialize)]
struct MassFields {
    volume: f64,
    area: f64,
    centroid: Vec3,
    #[serde(default)]
    inertia: Option<[[f64; 3]; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    estimate: Option<MassEstimate>,
}

impl From<MassFields> for MassProperties {
    fn from(fields: MassFields) -> Self {
        let MassFields { volume, area, centroid, inertia, estimate } = fields;
        Self { volume: Amount::new(volume, estimate), area, centroid, inertia }
    }
}

impl From<MassProperties> for MassFields {
    fn from(mass: MassProperties) -> Self {
        let MassProperties { volume, area, centroid, inertia } = mass;
        let (volume, estimate) = (volume.without_mark(), volume.estimate());
        Self { volume, area, centroid, inertia, estimate }
    }
}

impl MassProperties {
    /// Set when every number here is an estimate. Whatever shows one of them says so.
    pub fn estimate(&self) -> Option<MassEstimate> {
        self.volume.estimate()
    }
}

/// How far estimated mass properties may be off.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MassEstimate {
    /// The volume's likely error as a share of the volume. `None` when it is not known.
    pub volume_error: Option<f64>,
}

impl MassEstimate {
    /// "estimate", with the volume's likely error rounded up when it is known. Volume and
    /// mass are off by the same share.
    pub fn words(&self) -> String {
        self.within().map_or("estimate".into(), |within| format!("estimate, {within}"))
    }

    /// The volume's likely error in words, "within about 0.8%", when it is known.
    pub fn within(&self) -> Option<String> {
        self.volume_error.map(|share| format!("within about {}%", percent_up(share)))
    }

    /// The estimate for a total: these shares of these amounts. The error is unknown when
    /// any part's is. `None` when no part is an estimate.
    pub fn total(parts: impl IntoIterator<Item = (f64, Option<MassEstimate>)>) -> Option<MassEstimate> {
        let (mut whole, mut off, mut any) = (0.0, Some(0.0), false);
        for (amount, estimate) in parts {
            whole += amount;
            if let Some(estimate) = estimate {
                any = true;
                off = off.zip(estimate.volume_error).map(|(off, share)| off + share * amount);
            }
        }
        any.then(|| MassEstimate { volume_error: off.filter(|_| whole > 0.0).map(|off| off / whole) })
    }
}

/// A share as a percentage, rounded up to one digit and never below 0.01.
fn percent_up(share: f64) -> f64 {
    let percent = (share * 100.0).max(0.01);
    let digits = -percent.log10().floor() as i32;
    let scale = 10f64.powi(digits);
    // A hair under the next digit is that digit's own rounding.
    let up = (percent * scale - 1e-9).ceil();
    if digits > 0 { up / scale } else { up * 10f64.powi(-digits) }
}

/// The result of [`Kernel::validate`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Validation {
    /// True when the body passed every check for its kind.
    pub valid: bool,
    /// Solid or sheet.
    pub kind: BodyKind,
    /// True when the body is a closed, manifold solid.
    pub manifold_solid: bool,
    /// What failed, in words. Empty when `valid`.
    pub issues: Vec<String>,
}

/// A whole-edge distance bound in millimetres. `None` means the kernel could not prove it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct EdgeProof {
    /// The backend's retained identity for the edge.
    pub edge: EdgeId,
    /// An outward upper bound, absent when the edge could not be proved.
    pub bound_mm: Option<f64>,
}

/// Results and costs for a bounded proof of one body's edges.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EdgeProofRun {
    /// Results for the edges the kernel visited.
    pub edges: Vec<EdgeProof>,
    /// Work charged against the requested limit.
    pub work_used: u64,
    /// Sum of CPU time across the proof workers, where the platform can measure it.
    pub cpu_ns: Option<u64>,
    /// Peak number of threads used by the proof.
    pub threads_used: usize,
}

/// How far an edge of a body that is not exact was found to be from the faces that meet at
/// it, in millimetres.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct EdgeGap {
    /// The edge.
    pub edge: EdgeId,
    /// The largest distance found. `None` where a face could not be read.
    pub gap_mm: Option<f64>,
    /// Where on the edge that is.
    pub at: Vec3,
}

/// Why the faces of a body do not quite meet where they are farthest apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GapCause {
    /// The edge is off this face, and on the others or nearer to them.
    Face(FaceId),
    /// The edge is off every face it joins.
    Edge,
    /// A corner at an end of the edge is not where the faces meet.
    Corner,
    /// The file left the faces apart, and opening it closed the gap.
    Closed,
}

/// How well the faces of a body that is not exact meet, over all its edges.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BodyFit {
    /// The largest distance found between an edge and a face it joins, in millimetres. `None`
    /// where no edge could be measured.
    pub gap_mm: Option<f64>,
    /// The edge it is at.
    pub edge: Option<EdgeId>,
    /// The faces that edge joins.
    pub faces: Vec<FaceId>,
    /// Why they do not meet there.
    pub cause: Option<GapCause>,
    /// Where on the edge it is, for a gap over what the file states.
    pub at: Option<Vec3>,
    /// Edges that could not be measured.
    pub unmeasured: usize,
    /// How far off the file the body came from says its points may be, in millimetres.
    pub file_mm: Option<f64>,
}

impl BodyFit {
    /// Whether the faces are farther apart than the file says they may be. A
    /// thousandth of a nanometre is rounding.
    pub fn above_file(&self) -> bool {
        self.gap_mm.zip(self.file_mm).is_some_and(|(gap, file)| gap > file + 1e-9)
    }
}

/// What a STEP export writes and how closely it must follow the exact body.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StepOptions {
    /// Product name written into the file.
    pub product_name: String,
    /// Largest distance, in millimetres, the written geometry may lie from the exact
    /// body, including decimal rounding and fitted curves. Greater than zero.
    pub tolerance: f64,
}

impl Default for StepOptions {
    /// 0.0000001 mm, Catallax's default export tolerance.
    fn default() -> Self {
        StepOptions { product_name: "part".into(), tolerance: 1e-7 }
    }
}

fn is_zero(value: &f64) -> bool {
    *value == 0.0
}

/// What a STEP export wrote and how far it is from the exact body.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StepReport {
    /// Proven upper bound, in millimetres, on the distance between the written geometry
    /// and the body, as a decimal rounded up.
    pub max_deviation: String,
    /// The same bound as the nearest `f64` not below it.
    pub max_deviation_mm: f64,
    /// Proven upper bound, in millimetres, on how far the body's fitted surfaces are from
    /// their exact definitions. It adds to `max_deviation_mm`, and the requested tolerance
    /// does not govern it. Zero for a body with no fitted surface.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub fit_mm: f64,
    /// True when `max_deviation` meets the requested tolerance. Always false for an
    /// [`ApproximateStep`], whose deviation is not established.
    pub within_tolerance: bool,
    /// Solids written.
    pub solids: usize,
    /// Faces written.
    pub faces: usize,
    /// Edges written, including edges STEP needs that the body lacks.
    pub edges: usize,
    /// Vertices written, including vertices STEP needs that the body lacks.
    pub vertices: usize,
    /// Intersection curves written as fitted splines.
    pub fitted_curves: usize,
    /// Vertices added because STEP needs them, such as on closed edges and at poles.
    pub added_vertices: usize,
    /// Edges added because STEP needs them, such as seams of faces without a boundary.
    pub added_edges: usize,
    /// Faces of the exact body that export-only repairs left out of the file, such as a
    /// planar step too narrow for a STEP reader. The exact body keeps them.
    pub removed_faces: usize,
    /// Edges of the exact body that those repairs left out of the file.
    pub removed_edges: usize,
    /// Warnings the backend attached to the export, in words. Empty for a clean export.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    /// What is known of a file written from a body built within a stated tolerance.
    /// `None` for an exact body.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approximate: Option<ApproximateStep>,
    /// A retained tolerant import, without a certified whole-body deviation.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tolerant: bool,
}

/// A STEP file of a body built within a stated tolerance. The distance between the file
/// and the body is not established, so the report's `max_deviation` reads
/// [`NOT_ESTABLISHED`], `max_deviation_mm` and `fit_mm` are zero, and `within_tolerance`
/// is false: no requested tolerance is shown to hold.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ApproximateStep {
    /// The tolerance the body was built within, in millimetres.
    pub tolerance_mm: f64,
    /// The largest rounding of one written length, in millimetres, rounded up. It bounds
    /// no distance between the file's geometry and the body.
    pub max_length_rounding_mm: f64,
}

/// [`StepReport::max_deviation`] of a file whose distance from its body is not established.
pub const NOT_ESTABLISHED: &str = "not established";

/// A STEP AP242 file and its report.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StepExport {
    /// The file's text.
    pub text: String,
    /// What was written and its proven deviation.
    pub report: StepReport,
    /// What was written of each saved view, for an export with manufacturing information.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub views: Vec<pmi::StepViewWritten>,
    /// The entity numbers each of [`pmi::PmiForStep::faces_wanted`] was written as. A face
    /// the file does not hold is left out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub faces: Vec<(FaceId, Vec<u64>)>,
}

/// Which backend is answering.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackendInfo {
    /// Short backend name, currently "catallax".
    pub name: String,
    /// The backend's kernel version, such as an upstream commit.
    pub version: String,
}

/// The outcome of a successful operation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OpResult {
    /// The new body.
    pub body: BodyId,
    /// What the operation did; also the last entry of `history(body)`.
    pub record: HistoryRecord,
}

/// Why a feature that reads a body whose shape is known only within a tolerance is refused,
/// where the backend has no way on for it from such a body. The interface shows these words as
/// they are.
pub const AFTER_APPROXIMATE_BODY: &str = "This feature cannot follow the one that leaves this shape known only within \
     a tolerance, so add it before that one in the history.";

/// The reason a backend gives, as [`KernelError::Unsupported`], when an operation would leave
/// no material at all.
pub const NOTHING_LEFT: &str = "this would leave nothing of the part";

/// The sentence a user reads when something cannot be done: `what` cannot be done, and what
/// to do `instead`, as in "A thin wall cannot follow a spline, so draw the path with lines and
/// arcs." Every refusal of a shape, a size or a choice is written with this, so none can leave
/// out either half.
///
/// `what` gives a cause only where the code that writes it knows the cause: from the kernel's
/// own reason, or from the request itself. A place that several causes reach says what could
/// not be done and nothing about why, since a wrong cause sends the user to change the wrong
/// thing.
pub fn cannot(what: impl std::fmt::Display, instead: impl std::fmt::Display) -> String {
    format!("{what}, so {instead}.")
}

/// Why a kernel call failed. A failed call never changes an existing body.
#[derive(Clone, Debug, PartialEq, thiserror::Error, Serialize, Deserialize)]
#[serde(tag = "error", content = "detail", rename_all = "snake_case")]
pub enum KernelError {
    /// The handle is not, or no longer, owned by this kernel.
    #[error("unknown body {0}")]
    UnknownBody(BodyId),
    /// A face id is not on the given body.
    #[error("face {face} is not on {body}")]
    UnknownFace {
        /// The body searched.
        body: BodyId,
        /// The missing face.
        face: FaceId,
    },
    /// An edge id is not on the given body.
    #[error("edge {edge} is not on {body}")]
    UnknownEdge {
        /// The body searched.
        body: BodyId,
        /// The missing edge.
        edge: EdgeId,
    },
    /// The profile failed its structural check.
    #[error("bad profile: {0}")]
    Profile(#[from] ProfileError),
    /// An argument is out of range or does not fit the operation.
    #[error("{0}")]
    InvalidInput(String),
    /// The kernel reported a failure.
    #[error("{op} failed in the kernel (status {code}): {message}")]
    Failed {
        /// The operation.
        op: OpKind,
        /// The kernel's status code.
        code: i64,
        /// The kernel's or backend's explanation.
        message: String,
    },
    /// The kernel reported success, but the result failed validation.
    #[error("{op} reported success but produced an invalid body: {}", issues.join("; "))]
    InvalidResult {
        /// The operation.
        op: OpKind,
        /// What the validation found.
        issues: Vec<String>,
    },
    /// A query, such as tessellation or mass properties, failed.
    #[error("{query} failed (status {code}): {message}")]
    QueryFailed {
        /// Which query.
        query: String,
        /// The kernel's status code.
        code: i64,
        /// The kernel's or backend's explanation.
        message: String,
    },
    /// The named spline rendering request exhausted its unchanged work allowance.
    #[error(
        "Spline display limit (SD-DISPLAY-01): The 0.01 mm surface check stopped after {used} work units. The application limit is {limit} units. The existing part is retained"
    )]
    DisplayLimit {
        /// Work consumed before the refused reservation.
        used: u64,
        /// The application's request allowance.
        limit: u64,
    },
    /// A fillet whose radius would carry it into faces of the body other than the two
    /// beside each picked edge, or that is too large to touch two faces at once. The
    /// application names `faces` for the user.
    #[error("fillet failed in the kernel: {message}")]
    FilletReaches {
        /// Faces of the input body the fillet would run into, or with `between` the two
        /// faces it cannot fit between.
        faces: Vec<FaceId>,
        /// The radius is too large for a ball to touch `faces` at once, rather than the
        /// fillet running into them.
        between: bool,
        /// The largest radius in millimetres that fits, when the kernel found one.
        radius_limit_mm: Option<f64>,
        /// The kernel's own explanation, for diagnostics.
        message: String,
    },
    /// The backend does not implement this operation or input.
    #[error("{0}")]
    Unsupported(String),
    /// The backend cannot run, for example because its kernel thread stopped.
    #[error("kernel unavailable: {0}")]
    Unavailable(String),
    /// A refusal with a stable code carried beside its human explanation.
    #[error("{code}: {message}")]
    Refused {
        /// The stable refusal code.
        code: String,
        /// The explanation.
        message: String,
    },
}

impl KernelError {
    /// A refusal with a stable code beside its explanation.
    pub fn refused(code: impl Into<String>, message: impl Into<String>) -> KernelError {
        KernelError::Refused { code: code.into(), message: message.into() }
    }

    /// The stable refusal code, where this error carries one.
    pub fn code(&self) -> Option<&str> {
        match self {
            KernelError::Refused { code, .. } => Some(code),
            _ => None,
        }
    }

    /// A request the backend has no construction for, in the user's words: see [`cannot`].
    pub fn cannot(what: impl std::fmt::Display, instead: impl std::fmt::Display) -> KernelError {
        KernelError::Unsupported(cannot(what, instead))
    }

    /// An operation this backend does not offer at all.
    fn not_offered(what: &str) -> KernelError {
        KernelError::cannot(format!("{what} is not available here"), "use another command")
    }
}

/// Shorthand for kernel results.
pub type KernelResult<T> = Result<T, KernelError>;

/// The operations and queries SolidDraft needs from a geometry kernel.
///
/// Implementations are thread-safe; a backend that needs a single kernel thread
/// serialises calls internally.
pub trait Kernel: Send + Sync {
    /// Reads an open mesh or point cloud without turning it into a solid.
    fn scan_reference(&self, _source: &scan::ScanSource) -> KernelResult<scan::ScanReference> {
        Err(KernelError::not_offered("Reading a scan"))
    }

    /// Fits supported analytic surfaces, retaining both sampled deviation maps.
    fn fit_scan(&self, _source: &scan::ScanSource) -> KernelResult<scan::FittedScan> {
        Err(KernelError::not_offered("Fitting a scan"))
    }

    /// Rebuilds the exact saved recipe without fitting the source again.
    fn build_scan_fit(&self, _tag: &OpTag, _source: &scan::ScanSource, _fit: &scan::ScanFit) -> KernelResult<OpResult> {
        Err(KernelError::not_offered("Fitting a scan"))
    }

    /// Compares two solids at their accepted assembly placements without changing either.
    /// Refused quantities remain independent of successful answers.
    /// Clearance uses its shortest round-trip decimal, like authored lengths. Solids touch when what
    /// they share, or what separates them, is nowhere thicker than `contact` millimetres where they
    /// meet; see [`CONTACT_MM`]. The placements are taken exactly as given.
    fn body_relation(
        &self,
        _a: PlacedBody,
        _b: PlacedBody,
        _clearance: Option<f64>,
        _contact: f64,
    ) -> KernelResult<BodyRelation> {
        Err(KernelError::Unsupported("Exact checks between placed parts are unavailable".into()))
    }

    /// Which backend this is.
    fn backend(&self) -> BackendInfo;

    /// A user-facing limitation of the current body, if any.
    fn body_notice(&self, _body: BodyId) -> Option<&'static str> {
        None
    }

    /// Registers a closed profile for an extrusion or revolution.
    /// Catallax defers profile geometry
    /// until a sweep and reports sheet queries as unsupported.
    fn create_body_from_profile(&self, tag: &OpTag, profile: &Profile) -> KernelResult<OpResult>;

    /// A profile on a planar face's own plane, `support.offset` along its outward normal,
    /// for the operations that sweep a profile body. `profile.plane` is the face's sketch
    /// frame. A backend whose bodies hold planes that doubles cannot state places the
    /// profile on the plane itself, so what is swept from it meets the face without a gap.
    /// The default draws it on `profile.plane` as given.
    fn create_profile_on_face(&self, tag: &OpTag, profile: &Profile, _support: FaceSupport) -> KernelResult<OpResult> {
        self.create_body_from_profile(tag, profile)
    }

    /// A profile moved off its plane to a [`ProfilePlace`]. A backend with exact numbers moves
    /// it exactly, so what is drawn on one plane and stands at different heights stays in line,
    /// and what stands on a face meets it without a gap. The default moves it in doubles.
    fn create_profile_moved(&self, tag: &OpTag, profile: &Profile, to: &ProfilePlace) -> KernelResult<OpResult> {
        let onto = match to.face {
            Some((body, face)) => {
                let topology = self.topology(body)?;
                let on = topology.face(face).ok_or(KernelError::UnknownFace { body, face })?.centroid;
                (on - profile.plane.origin).dot(profile.plane.normal)
            }
            None => 0.0,
        };
        self.create_body_from_profile(tag, &Profile { plane: to.plane(&profile.plane, onto), ..profile.clone() })
    }

    /// Signed distance along the sketch normal, with sharp side intersections.
    /// A positive angle in degrees narrows material away from the sketch.
    fn extrude_tapered(&self, _tag: &OpTag, _profile: BodyId, _distance: f64, _angle: f64) -> KernelResult<OpResult> {
        Err(KernelError::not_offered("A tapered extrusion"))
    }

    /// Sweeps a profile body along a straight line into a solid.
    fn extrude(&self, tag: &OpTag, profile: BodyId, params: &Extrude) -> KernelResult<OpResult>;

    /// Sweeps profile-local coordinates from the exact supporting face, preserving its plane.
    /// The profile's X direction sets the in-plane orientation. Distance is signed along the outward normal.
    fn extrude_on_face(
        &self,
        _tag: &OpTag,
        _profile: &Profile,
        _support: FaceSupport,
        _distance: f64,
    ) -> KernelResult<OpResult> {
        Err(KernelError::Unsupported("Exact face-mounted extrusion is unavailable".into()))
    }

    /// Turns a profile body about an axis into a solid.
    fn revolve(&self, tag: &OpTag, profile: BodyId, params: &Revolve) -> KernelResult<OpResult>;
    /// Retains the exact boundary of a planar face as a profile for a later operation.
    fn create_profile_from_face(&self, _tag: &OpTag, _body: BodyId, _face: FaceId) -> KernelResult<OpResult> {
        Err(KernelError::cannot("This face cannot be used as a loft profile", "sketch the profile"))
    }

    /// Joins ordered profile bodies with exact ruled or smooth side faces.
    fn loft(&self, _tag: &OpTag, _profiles: &[BodyId], _shape: LoftShape) -> KernelResult<OpResult> {
        Err(KernelError::not_offered("Loft"))
    }

    /// Builds a loft that follows guide paths between the sections.
    fn guided_loft(
        &self,
        tag: &OpTag,
        profiles: &[BodyId],
        shape: LoftShape,
        rails: &[Sweep],
    ) -> KernelResult<OpResult> {
        if rails.is_empty() {
            self.loft(tag, profiles, shape)
        } else {
            Err(KernelError::not_offered("A loft with guides"))
        }
    }

    /// Sweeps a closed profile along a path, including screw motion.
    fn sweep(&self, _tag: &OpTag, _profile: BodyId, _params: &Sweep) -> KernelResult<OpResult> {
        Err(KernelError::not_offered("Sweep"))
    }

    /// Sweeps a closed profile along `path` while a `guide` path turns it, or
    /// `twist_deg` adds a signed rotation about the path spread evenly along it.
    /// Without either it is [`Kernel::sweep`].
    fn guided_sweep(
        &self,
        tag: &OpTag,
        profile: BodyId,
        path: &Sweep,
        guide: Option<&Sweep>,
        twist_deg: f64,
    ) -> KernelResult<OpResult> {
        if guide.is_none() && twist_deg == 0.0 {
            self.sweep(tag, profile, path)
        } else {
            Err(KernelError::not_offered("A sweep with a guide or a twist"))
        }
    }

    /// Combines two solids. Both inputs stay as they are.
    fn boolean(&self, tag: &OpTag, op: BooleanOp, target: BodyId, tool: BodyId) -> KernelResult<OpResult>;

    /// Rounds the given edges with a circular cross section of `radius`.
    fn fillet(&self, tag: &OpTag, body: BodyId, edges: &[EdgeId], radius: f64) -> KernelResult<OpResult>;

    /// Rounds edges with the chosen radius law or section.
    fn fillet_with_style(
        &self,
        tag: &OpTag,
        body: BodyId,
        edges: &[EdgeId],
        radius: f64,
        style: FilletStyle,
    ) -> KernelResult<OpResult> {
        if style.is_circular() {
            self.fillet(tag, body, edges, radius)
        } else {
            Err(KernelError::not_offered("This fillet style"))
        }
    }

    /// Bevels the given edges with a flat cross section `distance` wide.
    fn chamfer(&self, tag: &OpTag, body: BodyId, edges: &[EdgeId], distance: f64) -> KernelResult<OpResult>;

    /// Bevels edges with independent setbacks on the two adjacent faces. `None`
    /// uses the first distance on both faces, as in [`Kernel::chamfer`].
    fn chamfer_distances(
        &self,
        tag: &OpTag,
        body: BodyId,
        edges: &[EdgeId],
        distance: f64,
        other_distance: Option<f64>,
    ) -> KernelResult<OpResult> {
        if other_distance.is_some_and(|other| other != distance) {
            return Err(KernelError::InvalidInput("two-distance chamfer is unavailable".into()));
        }
        self.chamfer(tag, body, edges, distance)
    }

    /// Edits one face on an imported STEP body and returns the healed solid.
    fn edit_imported_face(
        &self,
        _tag: &OpTag,
        _body: BodyId,
        _face: FaceId,
        _edit: FaceEdit,
    ) -> KernelResult<OpResult> {
        Err(KernelError::not_offered("Editing an imported face"))
    }

    /// Hollows a solid to wall `thickness`, leaving `open_faces` open.
    fn shell(&self, tag: &OpTag, body: BodyId, open_faces: &[FaceId], thickness: f64) -> KernelResult<OpResult>;

    /// Whether the backend offers linear wall thickness for this operation and body.
    /// This query does not build geometry.
    /// Individual grades and face selections still need to pass the operation's proof.
    fn graded_thickness_available(&self, _op: OpKind, _body: BodyId) -> bool {
        false
    }

    /// Hollows a solid at a constant or part-axis linear thickness.
    fn shell_with_grade(
        &self,
        tag: &OpTag,
        body: BodyId,
        open_faces: &[FaceId],
        thickness: Grade,
    ) -> KernelResult<OpResult> {
        let thickness = thickness.constant().ok_or_else(graded_thickness_unavailable)?;
        self.shell(tag, body, open_faces, thickness)
    }

    /// Opens every face of `body`, an explicit choice rather than a list of picked faces.
    /// Nothing remains, so a success has no result body, and the part carries on without
    /// one. A refusal leaves `body` as it was.
    fn shell_all_faces(&self, _body: BodyId, _thickness: f64) -> KernelResult<()> {
        Err(KernelError::not_offered("Opening every face"))
    }

    /// Edits the target, keeping any separate tool body available.
    fn edit_shape(&self, _tag: &OpTag, _body: BodyId, _edit: ShapeEdit<BodyId>) -> KernelResult<OpResult> {
        Err(KernelError::not_offered("This edit"))
    }

    /// Lays the `profile` region onto `face` of `body` by arc length: a plane face, or a
    /// whole band of a cylinder.
    fn wrap(
        &self,
        _tag: &OpTag,
        _body: BodyId,
        _profile: BodyId,
        _face: FaceId,
        _params: &Wrap,
    ) -> KernelResult<OpResult> {
        Err(KernelError::not_offered("Wrap"))
    }

    /// A new sheet body of patches spanning `boundary`, a closed path of lines and arcs.
    fn fill(&self, _tag: &OpTag, _boundary: &Sweep) -> KernelResult<OpResult> {
        Err(KernelError::not_offered("Fill"))
    }

    /// Offsets the body's boundary by a signed distance. Positive grows the body.
    fn offset(&self, _tag: &OpTag, _body: BodyId, _distance: f64) -> KernelResult<OpResult> {
        Err(KernelError::not_offered("Offset"))
    }

    /// Makes a solid from the selected faces at a constant thickness.
    fn thicken(&self, _tag: &OpTag, _body: BodyId, _params: &Thicken) -> KernelResult<OpResult> {
        Err(KernelError::not_offered("Thicken"))
    }

    /// Makes a solid from selected faces at a constant or part-axis linear thickness.
    fn thicken_with_grade(
        &self,
        tag: &OpTag,
        body: BodyId,
        faces: Vec<FaceId>,
        thickness: Grade,
        side: ThickenSide,
    ) -> KernelResult<OpResult> {
        let thickness = thickness.constant().ok_or_else(graded_thickness_unavailable)?;
        self.thicken(tag, body, &Thicken { faces, thickness, side })
    }

    /// Repeats only the operation graph between a feature's input and result.
    fn pattern_feature(
        &self,
        _tag: &OpTag,
        _body: BodyId,
        _source: BodyId,
        _before: Option<BodyId>,
        _layout: &PatternLayout,
    ) -> KernelResult<OpResult> {
        Err(KernelError::not_offered("A feature pattern"))
    }

    /// Sweeps a profile along a straight line until it meets `target` as `limit` says,
    /// and returns the swept solid alone; the caller joins or cuts it. `direction`
    /// `None` uses the profile plane's normal.
    fn extrude_to(
        &self,
        tag: &OpTag,
        profile: BodyId,
        target: BodyId,
        direction: Option<Vec3>,
        limit: &ExtrudeLimit,
    ) -> KernelResult<OpResult> {
        let _ = (tag, profile, target, direction, limit);
        Err(KernelError::not_offered("An extrusion up to a face"))
    }

    /// Sweeps a profile from where its lines along `direction` first cross `start`, a
    /// face of `target` that may be curved, to that face moved `distance` along the
    /// direction; a negative distance goes the other way from the same start. Returns
    /// the swept solid alone; the caller joins or cuts it. `direction` `None` uses the
    /// profile plane's normal.
    fn extrude_from(
        &self,
        tag: &OpTag,
        profile: BodyId,
        target: BodyId,
        direction: Option<Vec3>,
        start: FaceId,
        distance: f64,
    ) -> KernelResult<OpResult> {
        let _ = (tag, profile, target, direction, start, distance);
        Err(KernelError::not_offered("An extrusion from a face"))
    }

    /// Drills holes into a solid and returns the drilled solid.
    fn hole(&self, tag: &OpTag, body: BodyId, params: &Hole) -> KernelResult<OpResult> {
        let _ = (tag, body, params);
        Err(KernelError::not_offered("Hole"))
    }

    /// Copies a solid along a layout and unites the copies with it.
    fn pattern(&self, tag: &OpTag, body: BodyId, layout: &PatternLayout) -> KernelResult<OpResult> {
        let _ = (tag, body, layout);
        Err(KernelError::not_offered("Pattern"))
    }

    /// Reflects a solid in a plane, keeping or dropping the original.
    fn mirror(&self, tag: &OpTag, body: BodyId, params: &Mirror) -> KernelResult<OpResult> {
        let _ = (tag, body, params);
        Err(KernelError::not_offered("Mirror"))
    }

    /// Tilts faces of a solid away from a pull direction about a neutral plane.
    fn draft(&self, tag: &OpTag, body: BodyId, faces: &[FaceId], params: &Draft) -> KernelResult<OpResult> {
        let _ = (tag, body, faces, params);
        Err(KernelError::not_offered("Draft"))
    }

    /// The smooth faces a cage makes, one for each cage face, for drawing and picking. It
    /// builds nothing and is quick enough to call as a point is dragged.
    fn form_surface(&self, cage: &Cage) -> KernelResult<Vec<FormPatch>> {
        let _ = cage;
        Err(KernelError::not_offered("A freeform shape"))
    }

    /// The cage faces whose smooth faces pass through each other, or the one that folds over
    /// itself, by lasting number. None when the shape is whole. [`Kernel::form_solid`]
    /// refuses a cage that has any.
    fn form_crossing(&self, cage: &Cage) -> KernelResult<Vec<u32>> {
        let _ = cage;
        Ok(Vec::new())
    }

    /// The solid a cage makes, checked. Its faces take [`FaceRole::Form`] with the cage face
    /// each comes from. A cage whose surface passes through itself is refused.
    fn form_solid(&self, tag: &OpTag, cage: &Cage) -> KernelResult<OpResult> {
        let _ = (tag, cage);
        Err(KernelError::not_offered("A freeform shape"))
    }

    /// Whether this body can be used as the source of a terminal field.
    fn supports_field_source(&self, body: BodyId) -> bool {
        let _ = body;
        true
    }

    /// Compiles a terminal lattice and its unproved display. Labelled export certifies
    /// closedness, connectivity and the requested two-sided distance bound.
    fn lattice(&self, tag: &OpTag, body: BodyId, params: &Lattice) -> KernelResult<OpResult> {
        let _ = (tag, body, params);
        Err(KernelError::not_offered("Lattice"))
    }

    /// Compiles a terminal gyroid and its unproved display. Labelled export certifies
    /// closedness, connectivity and the requested two-sided distance bound.
    fn gyroid(&self, tag: &OpTag, body: BodyId, params: &Gyroid) -> KernelResult<OpResult> {
        let _ = (tag, body, params);
        Err(KernelError::not_offered("Gyroid"))
    }

    /// Whether this kernel builds a terminal field driven by this kind of grade: `Ok`
    /// when it does, otherwise the refusal it gives every such grade. The editor offers
    /// only the kinds a kernel accepts, so a control that always refuses is never shown.
    fn field_grade(&self, field: GradedField, kind: GradeKind) -> KernelResult<()> {
        let _ = field;
        match kind {
            GradeKind::Constant | GradeKind::Linear => Ok(()),
            other => Err(KernelError::Unsupported(format!("{} grades", other.name()))),
        }
    }

    /// Certifies an active field and writes its labelled STL.
    fn export_field_stl(&self, body: BodyId) -> KernelResult<FieldExport> {
        let _ = body;
        Err(KernelError::Unsupported("labelled field export".into()))
    }

    /// Proves unit-density moments of an active field's own definition to `accuracy`.
    /// Only an explicit request computes them; no preview or mesh contributes.
    fn field_mass(&self, body: BodyId, accuracy: &FieldMassAccuracy) -> KernelResult<FieldMass> {
        let _ = (body, accuracy);
        Err(KernelError::Unsupported("field mass".into()))
    }

    /// Writes an active field's explicit mass stand-in STEP: its source envelope as a
    /// massless surface and unit-density proxy solids within the field's enclosures.
    fn export_field_stand_in(&self, body: BodyId, accuracy: &FieldMassAccuracy) -> KernelResult<StandInExport> {
        let _ = (body, accuracy);
        Err(KernelError::Unsupported("field mass stand-in".into()))
    }

    /// Independently constructs every recipe prefix with both representations.
    fn independent_check(&self, body: BodyId) -> KernelResult<IndependentCheck> {
        let _ = body;
        Err(KernelError::Unsupported("independent part check".into()))
    }

    /// Qualified print geometry and its certificate, when the backend supports it.
    fn print_mesh(&self, body: BodyId, params: &TessellationParams) -> KernelResult<Option<PrintMesh>> {
        let _ = (body, params);
        Ok(None)
    }

    /// The mesh to write or compare a body that is not exact by, imported or built here,
    /// made as close to its faces as `params.chord_height` asks where they allow, with how far
    /// it was found to stray from them. `None` for an exact body, whose
    /// [`tessellate`](Self::tessellate) keeps to its chord, and for a field.
    fn sampled_mesh(&self, body: BodyId, params: &TessellationParams) -> KernelResult<Option<SampledMesh>> {
        let _ = (body, params);
        Ok(None)
    }

    /// Exports a field at an explicit accuracy without changing its saved settings.
    fn export_field_stl_at(&self, body: BodyId, accuracy_mm: f64) -> KernelResult<FieldExport> {
        let _ = (body, accuracy_mm);
        Err(KernelError::Unsupported("field export at an explicit accuracy".into()))
    }

    /// Triangulates a body within its supported controls. The screen uses [`preview`](Self::preview).
    fn tessellate(&self, body: BodyId, params: &TessellationParams) -> KernelResult<Mesh>;

    /// Triangulates a body once per entry of `levels`, in order, as one call. Each mesh
    /// is the one [`tessellate`](Self::tessellate) gives for that entry. A backend reads
    /// the body once for all of them; over a transport it is one round trip. The default
    /// calls `tessellate` per entry.
    fn tessellate_levels(&self, body: BodyId, levels: &[TessellationParams]) -> KernelResult<Vec<Mesh>> {
        levels.iter().map(|p| self.tessellate(body, p)).collect()
    }

    /// Samples every edge of a body along its exact curve, one polyline per edge in
    /// topology order. `params.curve_angle_deg` bounds the turn between samples and
    /// `params.chord_height`, when set, the distance from chord to curve.
    fn tessellate_edges(&self, body: BodyId, params: &TessellationParams) -> KernelResult<Vec<EdgePolyline>>;

    /// The screen result under a backend's named rendering rule. Its stated level may
    /// differ from viewport refinement controls; exports use certified tessellation.
    /// Backends without a named rule retain their existing preview behavior.
    fn rendering(&self, body: BodyId, params: &TessellationParams) -> KernelResult<Mesh> {
        self.preview(body, params)
    }

    /// Physical picking edges of the named rendering result, or the ordinary preview.
    fn rendering_edges(&self, body: BodyId, params: &TessellationParams) -> KernelResult<Vec<EdgePolyline>> {
        self.preview_edges(body, params)
    }

    /// Measured rendering evidence for this immutable body, never an export certificate.
    fn display_bound(&self, _body: BodyId) -> KernelResult<Option<DisplayBound>> {
        Ok(None)
    }

    /// A display mesh for the screen: the viewport and drawing views. A backend may
    /// return unproved rendering, with a measured bound or no claimed deviation.
    /// Exports and proven results use [`tessellate`](Self::tessellate).
    /// The default returns `tessellate`.
    fn preview(&self, body: BodyId, params: &TessellationParams) -> KernelResult<Mesh> {
        self.tessellate(body, params)
    }

    /// Runs one feature build and reports deterministic work units, when supported.
    /// Nested calls keep the caller's allowance. This excludes display and export work.
    fn measure_work(&self, run: &mut dyn FnMut()) -> KernelResult<Option<u64>> {
        run();
        Ok(None)
    }

    /// Offers the previous result of this feature as a checkpoint during `run`.
    /// `input` is the rebuilt body immediately before the feature, if any.
    /// The previous result is not an operation input and must not change geometry or names.
    fn with_rebuild_source(&self, _body: BodyId, _input: Option<BodyId>, run: &mut dyn FnMut()) {
        run();
    }

    /// Prepares exact-proof work when no early representation is requested.
    /// Nested rebuild operations receive the synchronous rebuild's allowances.
    fn reserve_proof_work(&self) -> KernelResult<Box<dyn ProofWork>> {
        Err(KernelError::Unsupported("reserved background work is unavailable in this backend".into()))
    }

    /// Builds a definition-native display before rebuilding the exact model.
    /// Edits name existing operation tags in `body`. Construction has its own
    /// reserved allowance and exact proof keeps the synchronous rebuild's
    /// allowances. No provisional face id is an exact handle.
    /// The default explicitly refuses this early representation.
    fn construction_edit(
        &self,
        _body: BodyId,
        _edits: &[ScalarEdit],
        _params: &TessellationParams,
    ) -> KernelResult<ConstructionEdit> {
        Err(KernelError::Unsupported("definition-native construction preview is unavailable in this backend".into()))
    }

    /// [`preview`](Self::preview) once per entry of `levels`, in order, as one call, the
    /// way [`tessellate_levels`](Self::tessellate_levels) is for `tessellate`. The
    /// default calls `preview` per entry.
    fn preview_levels(&self, body: BodyId, levels: &[TessellationParams]) -> KernelResult<Vec<Mesh>> {
        levels.iter().map(|p| self.preview(body, p)).collect()
    }

    /// Edge polylines matching [`preview`](Self::preview), with no claimed bounds. The
    /// default returns [`tessellate_edges`](Self::tessellate_edges).
    fn preview_edges(&self, body: BodyId, params: &TessellationParams) -> KernelResult<Vec<EdgePolyline>> {
        self.tessellate_edges(body, params)
    }

    /// The body's input for a GPU preview at `params`, in place of
    /// [`preview`](Self::preview) on a machine with a usable GPU. `None` when the
    /// backend has no float description of the body, such as a field body; the screen
    /// then keeps `preview`. Reading it does no exact arithmetic and meshes nothing.
    /// The default has none.
    fn gpu_preview(&self, _body: BodyId, _params: &TessellationParams) -> KernelResult<Option<GpuPreview>> {
        Ok(None)
    }

    /// The screen's checked display, which replaces a GPU preview once it is ready:
    /// a mesh within the requested controls, or the backend's measured display where
    /// that is its checked form. Never unproved sampling where a checked mesh exists.
    /// The default returns [`tessellate`](Self::tessellate).
    fn checked_rendering(&self, body: BodyId, params: &TessellationParams) -> KernelResult<Mesh> {
        self.tessellate(body, params)
    }

    /// [`checked_rendering`](Self::checked_rendering) once per entry of `levels`, in order.
    fn checked_rendering_levels(&self, body: BodyId, levels: &[TessellationParams]) -> KernelResult<Vec<Mesh>> {
        levels.iter().map(|p| self.checked_rendering(body, p)).collect()
    }

    /// Edge polylines matching [`checked_rendering`](Self::checked_rendering). The default
    /// returns [`tessellate_edges`](Self::tessellate_edges).
    fn checked_rendering_edges(&self, body: BodyId, params: &TessellationParams) -> KernelResult<Vec<EdgePolyline>> {
        self.tessellate_edges(body, params)
    }

    /// How many points each face of `body` has at each of its three nested display
    /// levels at `params`, in topology order, before any mesh is made. A caller with a
    /// display budget reads them to see what a choice of levels costs. `None` when the
    /// backend plans no nested levels for this body; the screen then keeps whole-body
    /// levels. The default has none.
    fn face_level_points(
        &self,
        _body: BodyId,
        _params: &TessellationParams,
    ) -> KernelResult<Option<Vec<FaceLevelPoints>>> {
        Ok(None)
    }

    /// Plans the nested levels of `body` at `params` once, hands the counts
    /// [`face_level_points`](Self::face_level_points) gives to `choose`, and returns the
    /// display mesh with each face at the level `choose` answered for it, in the order
    /// of the counts. The plan is made before `choose` runs and no vertex or index
    /// buffer is, so a budget decides on exact counts before it spends memory, and
    /// `choose` may answer `None` to have no mesh made at all. Each face of the mesh has
    /// exactly the points counted for its level. With every face at [`FaceLevel::Fine`]
    /// the mesh is the one [`tessellate`](Self::tessellate) gives; any other choice is a
    /// screen mesh like [`preview`](Self::preview), never exported. `None` when `choose`
    /// declined, and, without calling `choose`, where `face_level_points` is `None`.
    fn face_level_mesh(
        &self,
        _body: BodyId,
        _params: &TessellationParams,
        _choose: &mut dyn FnMut(&[FaceLevelPoints]) -> Option<Vec<FaceLevel>>,
    ) -> KernelResult<Option<Mesh>> {
        Ok(None)
    }

    /// Where the ray from `origin` along `direction` first meets `face` of `body`, for a
    /// pick on a GPU preview, which keeps no triangles on the CPU. `None` when the ray
    /// misses the face. The default answers `None`.
    fn face_ray_point(
        &self,
        _body: BodyId,
        _face: FaceId,
        _origin: Vec3,
        _direction: Vec3,
    ) -> KernelResult<Option<Vec3>> {
        Ok(None)
    }

    /// Whether a body is a closed solid or open faces, without computing its topology or
    /// reading its exact geometry, so a label can ask it every frame.
    fn body_kind(&self, body: BodyId) -> KernelResult<BodyKind> {
        let _ = body;
        Ok(BodyKind::Solid)
    }

    /// Whether [`topology`](Self::topology) answers from what is already worked out or handed
    /// over. When it does not, a question the exact model can settle, such as which face has a
    /// name, costs less through [`face_carriers`](Self::face_carriers).
    fn topology_ready(&self, body: BodyId) -> KernelResult<bool> {
        let _ = body;
        Ok(true)
    }

    /// Whether a body is exact or built within a stated tolerance, without computing
    /// anything, so a label can ask it every frame.
    fn body_accuracy(&self, body: BodyId) -> KernelResult<BodyAccuracy> {
        let _ = body;
        Ok(BodyAccuracy::Exact)
    }

    /// Bounds the distance from each complete edge curve to its incident surfaces.
    /// The work limit is shared across the body's edges. Edges left unproved when the
    /// budget runs out may be omitted. Stop promptly when `interrupt` is stopped.
    fn prove_edges(&self, body: BodyId, work_limit: u64, interrupt: &Interrupt) -> KernelResult<EdgeProofRun> {
        let _ = (body, work_limit, interrupt);
        Err(KernelError::not_offered("Edge precision"))
    }

    /// How well the faces of a body that is not exact meet, as it was found when the body was
    /// made or opened. It starts no measurement. `None` for an exact body, and where nothing
    /// was measured.
    fn body_fit(&self, body: BodyId) -> KernelResult<Option<BodyFit>> {
        let _ = body;
        Ok(None)
    }

    /// How well the faces of a body that is not exact meet, measured along each edge, in
    /// topology order. An exact body has nothing to measure, and the default none.
    fn edge_gaps(&self, body: BodyId) -> KernelResult<Vec<EdgeGap>> {
        let _ = body;
        Ok(Vec::new())
    }

    /// Volume, area, centroid and inertia.
    fn mass_properties(&self, body: BodyId) -> KernelResult<MassProperties>;

    /// Already computed properties of this immutable body, without starting a query.
    /// Unmeasured bodies and backends without a retained result return `None`.
    fn cached_mass_properties(&self, _body: BodyId) -> Option<MassProperties> {
        None
    }

    /// Checks a body. Never trusts the status of the operation that made it.
    fn validate(&self, body: BodyId) -> KernelResult<Validation>;

    /// Faces and edges with their ids and basic geometry. Rebuilds and displays read it,
    /// so a backend may estimate centroids, boxes, lengths and midpoints from its display.
    fn topology(&self, body: BodyId) -> KernelResult<Topology>;

    /// [`topology`](Self::topology) to read and not to keep. A backend that holds it gives the one
    /// it holds, so a question about one face of a large body copies nothing.
    fn shared_topology(&self, body: BodyId) -> KernelResult<Arc<Topology>> {
        self.topology(body).map(Arc::new)
    }

    /// The faces of a body in no promised order, without building its display mesh. A
    /// rebuild follows a reference through an intermediate body with this, and reads
    /// [`topology`](Self::topology) for whatever these facts cannot answer. A backend
    /// with no cheaper answer refuses, and callers read `topology`.
    fn face_carriers(&self, _body: BodyId) -> KernelResult<Vec<FaceCarrier>> {
        Err(KernelError::Unsupported("exact face carriers".into()))
    }

    /// How far every face of a body leans from `pull`, a unit direction. The default reads
    /// planar faces from their normals and the rest from the display.
    fn face_slopes(&self, body: BodyId, pull: Vec3) -> KernelResult<Vec<slopes::FaceSlope>> {
        let topology = self.topology(body)?;
        let mesh = self.rendering(body, &TessellationParams::default())?;
        Ok(slopes::of_display(&topology, &mesh, pull))
    }

    /// How many separate pieces of material a body has. The default counts the groups of faces
    /// that edges join, so it counts a closed cavity too.
    fn pieces(&self, body: BodyId) -> KernelResult<usize> {
        Ok(self.topology(body)?.face_groups())
    }

    /// For each separate piece of an exact body, its points that lie least and furthest along
    /// `direction`, read from its surfaces and edge curves.
    fn piece_ends(&self, _body: BodyId, _direction: Vec3) -> KernelResult<Vec<[Vec3; 2]>> {
        Err(KernelError::not_offered("Measuring how far a piece reaches"))
    }

    /// For each separate piece of the exact body `inner`, which piece of `body` it lies in, in
    /// the order of [`piece_ends`](Self::piece_ends). `None` for one no point of which was
    /// found inside a piece.
    fn pieces_holding(&self, _body: BodyId, _inner: BodyId) -> KernelResult<Vec<Option<usize>>> {
        Err(KernelError::not_offered("Finding which piece holds another"))
    }

    /// [`topology`](Self::topology) with the backend's proven centroids, boxes, edge
    /// lengths and midpoints, where it has them. Only an explicit measurement asks for
    /// it. The default returns `topology`.
    fn measured_topology(&self, body: BodyId) -> KernelResult<Topology> {
        self.topology(body)
    }

    /// Proven length of one trimmed edge. Display estimates cannot answer this query.
    fn edge_length(&self, _body: BodyId, _edge: EdgeId) -> KernelResult<Measurement> {
        Err(KernelError::Unsupported("exact edge length".into()))
    }

    /// Proven area of one trimmed face.
    fn face_area(&self, _body: BodyId, _face: FaceId) -> KernelResult<Measurement> {
        Err(KernelError::Unsupported("exact face area".into()))
    }

    /// An approximate body's face: estimates of its area and area centroid, or why there
    /// are none. `None` for an exact body, whose topology gives the face's own.
    fn estimated_face(&self, _body: BodyId, _face: FaceId) -> KernelResult<Option<(f64, Vec3)>> {
        Ok(None)
    }

    /// The faces of a body that its display leaves out. An exact body has none.
    fn undrawn_faces(&self, _body: BodyId) -> KernelResult<Vec<UndrawnFace>> {
        Ok(Vec::new())
    }

    /// Proven arc-length midpoint of one edge. Display polylines and pick rays cannot
    /// answer this query.
    fn edge_midpoint(&self, _body: BodyId, _edge: EdgeId) -> KernelResult<PointProof> {
        Err(KernelError::Unsupported("exact edge midpoint".into()))
    }

    /// A face, edge or corner as it is measured, in the body's own frame. `fine` asks for
    /// samples about ten times closer, which the backend may refuse for a large body.
    fn measured_shape(&self, _body: BodyId, _entity: MeasuredEntity, _fine: bool) -> KernelResult<MeasuredShape> {
        Err(KernelError::Unsupported("measured shapes".into()))
    }

    /// The exact answers between two things where their bodies stand. A quantity the backend
    /// cannot prove is left out, never estimated.
    fn exact_pair(&self, _a: PlacedEntity, _b: PlacedEntity) -> KernelResult<ExactPair> {
        Err(KernelError::Unsupported("exact pair measurement".into()))
    }

    /// One scalar between two entities of one body, in its part frame: proven where the
    /// backend can, otherwise an estimate that says so and holds its error.
    fn measure_pair(
        &self,
        _body: BodyId,
        _a: PairEndpoint,
        _b: PairEndpoint,
        _quantity: PairQuantity,
    ) -> KernelResult<Measurement> {
        Err(KernelError::Unsupported("exact pair measurement".into()))
    }

    /// The exact plane a face lies on, for assembly mates: an axis-aligned plane with a
    /// rational offset, read from the kernel's own definition. Any other face is refused.
    fn face_support_plane(&self, _body: BodyId, _face: FaceId) -> KernelResult<ExactAxisPlane> {
        Err(KernelError::Unsupported("exact support plane".into()))
    }

    /// What a face, edge or vertex supports, for assembly mates: a plane, an axis or a
    /// point, read exactly from the kernel's own definition. Directions must lie on world
    /// axes and coordinates must be rational; anything else is refused. The default reads
    /// planar faces through [`face_support_plane`](Self::face_support_plane) and refuses
    /// the rest.
    fn entity_support(&self, body: BodyId, entity: SupportEntity) -> KernelResult<ExactSupport> {
        match entity {
            SupportEntity::Face(face) => self.face_support_plane(body, face).map(ExactSupport::Plane),
            _ => Err(KernelError::Unsupported("exact axes and points".into())),
        }
    }

    /// Encloses native analytic definitions for bounded assembly mates. The exact query
    /// above keeps its exact-or-refused contract.
    fn entity_support_enclosed(&self, body: BodyId, entity: SupportEntity) -> KernelResult<EnclosedSupport> {
        let _ = (body, entity);
        Err(KernelError::Unsupported("enclosed analytic support".into()))
    }

    /// The records of every operation that produced `body`, oldest first.
    fn history(&self, body: BodyId) -> KernelResult<Vec<HistoryRecord>>;

    /// Frees a body. Its handle becomes unknown.
    fn release(&self, body: BodyId) -> KernelResult<()>;

    /// About how many bytes the backend keeps for `body`, for callers that budget the
    /// bodies they keep. An estimate, not a measurement. The default reports
    /// `Unsupported`.
    fn retained_bytes(&self, body: BodyId) -> KernelResult<u64> {
        let _ = body;
        Err(KernelError::not_offered("Memory use"))
    }

    // Drawing queries. Each has a default that reports `Unsupported`, so a backend can
    // add them one at a time; [`drawing::mesh_hlr`] gives any backend approximate views.

    /// The curves a parallel view of `body` shows, each marked visible or hidden and
    /// tagged with the edge or face it comes from.
    fn view_curves(&self, body: BodyId, spec: &drawing::ViewSpec) -> KernelResult<drawing::ViewCurves> {
        let _ = (body, spec);
        Err(KernelError::not_offered("A drawing view"))
    }

    /// `body`'s exact solid for a view of several parts, or `None` when it has none, as
    /// an approximate body, a lattice or a sheet.
    fn view_solid(&self, _body: BodyId) -> KernelResult<Option<ViewSolid>> {
        Ok(None)
    }

    /// The hidden-line view of placed solids that hide each other. The solids come from
    /// [`Kernel::view_solid`] of this backend, from this session or another.
    fn assembly_view(&self, _parts: &[PlacedSolid], _spec: &drawing::ViewSpec) -> KernelResult<AssemblyViewCurves> {
        Err(KernelError::not_offered("An assembly view"))
    }

    /// The outline of `body` seen from `direction` (towards the eye), without
    /// visibility: the silhouettes of curved faces, tagged with their face, and any
    /// edges the backend finds on the outline, tagged with the edge.
    fn silhouette_curves(&self, body: BodyId, direction: Vec3) -> KernelResult<Vec<drawing::ViewCurve>> {
        let _ = (body, direction);
        Err(KernelError::not_offered("An outline"))
    }

    /// Where `plane` cuts `body`, each curve tagged with the face it lies on. All are
    /// marked visible.
    fn section_curves(&self, body: BodyId, plane: &Plane) -> KernelResult<Vec<drawing::ViewCurve>> {
        let _ = (body, plane);
        Err(KernelError::not_offered("A section"))
    }

    /// A section view: `body` cut by the plane through `spec.origin` facing the eye,
    /// seen from the cut side, with the regions where the plane meets material. Every
    /// id in the result is an entity of `body`.
    ///
    /// The default subtracts a half-space box with [`boolean`](Self::boolean) and reads
    /// the cut body with [`view_curves`](Self::view_curves), [`topology`](Self::topology)
    /// and [`face_loops`](Self::face_loops); see [`drawing::section::by_half_space`].
    fn section_view(&self, body: BodyId, spec: &drawing::SectionSpec) -> KernelResult<drawing::SectionView> {
        drawing::section::by_half_space(self, body, spec)
    }

    /// The face of `edge` that a chamfer with two distances sets back by its first one.
    fn chamfer_first_face(&self, body: BodyId, edge: EdgeId) -> KernelResult<FaceId> {
        let _ = (body, edge);
        Err(KernelError::not_offered("A chamfer's first face"))
    }

    /// The exact geometry of an edge, from its start to its end.
    fn edge_curve(&self, body: BodyId, edge: EdgeId) -> KernelResult<drawing::Curve3> {
        let _ = (body, edge);
        Err(KernelError::not_offered("An edge curve"))
    }

    /// The edge geometry and whether it was fitted.
    fn edge_drawing(&self, body: BodyId, edge: EdgeId) -> KernelResult<drawing::ViewCurve> {
        self.edge_curve(body, edge).map(|curve| drawing::ViewCurve::new(curve, drawing::CurveSource::Edge(edge), true))
    }

    /// The boundary loops of a face, outer loop first, each a chain of exact edge curves
    /// in loop order.
    fn face_loops(&self, body: BodyId, face: FaceId) -> KernelResult<Vec<Vec<drawing::Curve3>>> {
        let _ = (body, face);
        Err(KernelError::not_offered("A face outline"))
    }

    /// Boundary loops with approximation status on each curve.
    fn face_drawing_loops(&self, body: BodyId, face: FaceId) -> KernelResult<Vec<Vec<drawing::ViewCurve>>> {
        self.face_loops(body, face).map(|loops| {
            loops
                .into_iter()
                .map(|chain| {
                    chain
                        .into_iter()
                        .map(|curve| drawing::ViewCurve::new(curve, drawing::CurveSource::Unknown, true))
                        .collect()
                })
                .collect()
        })
    }

    /// `curve` as lines and circular arcs within `tolerance`, in order, for exporters
    /// that cannot carry splines.
    fn lines_and_arcs(&self, curve: &drawing::Curve3, tolerance: f64) -> KernelResult<Vec<drawing::Curve3>> {
        let _ = (curve, tolerance);
        Err(KernelError::not_offered("A curve as lines and arcs"))
    }

    // Exchange.

    /// Reads one body of a STEP file: exact where that takes little or was asked for, and
    /// otherwise within a stated tolerance. The default reports `Unsupported`.
    fn import_step(&self, tag: &OpTag, request: &ImportStepRequest<'_>) -> KernelResult<ImportStepResult> {
        let _ = (tag, request);
        Err(KernelError::not_offered("STEP import"))
    }

    /// Stable entity keys in the original STEP or IGES bytes, before repair.
    fn source_solids(&self, format: ImportFormat, source: &[u8]) -> KernelResult<Vec<String>> {
        let _ = (format, source);
        Err(KernelError::Unsupported("source solid selection".into()))
    }

    /// `source_solids` for a caller that goes on to import each one: the same keys, without
    /// reading the geometry first.
    fn source_solid_names(&self, format: ImportFormat, source: &[u8]) -> KernelResult<Vec<String>> {
        self.source_solids(format, source)
    }

    /// The names the file itself gives its bodies, by the keys of
    /// [`source_solids`](Self::source_solids). A body the file leaves unnamed has no entry.
    fn source_body_labels(
        &self,
        format: ImportFormat,
        source: &[u8],
    ) -> KernelResult<std::collections::BTreeMap<String, String>> {
        let _ = (format, source);
        Ok(Default::default())
    }

    /// Reads the file of an import that is about to be built, as the import will, and keeps the
    /// read for it. A build may do less work than the first import of the file could, so the
    /// caller asks for this before the build's allowance starts.
    fn read_import(&self, format: ImportFormat, request: &ImportStepRequest<'_>) -> KernelResult<()> {
        self.source_solids(format, request.source).map(drop)
    }

    /// Every sample the reader took to admit the file `sha256`, placed by `pose`. It is many
    /// times the size of the file, so an import's record leaves it out and it is written only
    /// when someone asks for it. `None` where the reader keeps none.
    fn import_evidence(&self, sha256: &str, pose: Option<&ImportPose>) -> Option<serde_json::Value> {
        let _ = (sha256, pose);
        None
    }

    /// Matches every import of one file to a replacement file by complete face definitions, so a
    /// changed file whose entity numbers alone moved keeps its solids and faces, and a mesh whose
    /// triangles come in another order its faces. It builds nothing into the part.
    fn replace_import_file(&self, request: &FileReplacementRequest<'_>) -> KernelResult<FileReplacement> {
        let _ = request;
        Err(KernelError::Unsupported("import file replacement".into()))
    }

    /// Keeps every body this kernel builds from now on, for [`Kernel::hand_over`].
    fn keep_builds(&self) -> KernelResult<()> {
        Err(KernelError::Unsupported("build hand-over".into()))
    }

    /// The builds kept since [`Kernel::keep_builds`], as bytes another kernel instance
    /// of the same version can be offered, and stops keeping them.
    fn hand_over(&self) -> KernelResult<Vec<u8>> {
        Err(KernelError::Unsupported("build hand-over".into()))
    }

    /// Offers builds another kernel handed over: a later build of the same definition
    /// takes the offered body, with its names and evidence, instead of evaluating it.
    /// `source` names the kernel instance that handed them over, since each numbers its
    /// entities from its own start: ids are matched only between builds of one source.
    /// Returns how many builds were offered.
    fn offer_builds(&self, source: u64, bytes: &[u8]) -> KernelResult<usize> {
        let _ = (source, bytes);
        Err(KernelError::Unsupported("build hand-over".into()))
    }

    /// Reads at most `at_most` offered builds that no build has taken yet, so a caller can
    /// spread the reading over several frames before the builds that take them. Returns
    /// how many offers are still unread.
    fn read_offers(&self, at_most: usize) -> KernelResult<usize> {
        let _ = at_most;
        Ok(0)
    }

    /// Whether `body` was adopted from another kernel without reading its exact geometry,
    /// which the next query that needs it reads first. A caller that can show it is busy
    /// reads it with [`Kernel::read_exact`] before such a query.
    fn exact_unread(&self, body: BodyId) -> KernelResult<bool> {
        let _ = body;
        Ok(false)
    }

    /// Reads the exact geometry of a body adopted without it; nothing for any other body.
    fn read_exact(&self, body: BodyId) -> KernelResult<()> {
        let _ = body;
        Ok(())
    }

    /// Builds or replays the explicitly selected source format and its repair decisions.
    fn import_source(
        &self,
        format: ImportFormat,
        tag: &OpTag,
        request: &ImportStepRequest<'_>,
    ) -> KernelResult<ImportStepResult> {
        match format {
            ImportFormat::Step => self.import_step(tag, request),
            ImportFormat::Iges => Err(KernelError::Unsupported("IGES import".into())),
            ImportFormat::Mesh => Err(KernelError::Unsupported("mesh solid import".into())),
        }
    }

    /// Writes exact supported surfaces as IGES 5.3, refusing unsupported definitions
    /// and bounds above the requested tolerance before returning any file.
    fn export_iges(&self, bodies: &[BodyId], options: &IgesOptions) -> KernelResult<IgesExport> {
        let _ = (bodies, options);
        Err(KernelError::not_offered("IGES export"))
    }

    /// The bodies among `bodies` that nobody has edited since their file was opened, written
    /// together as that file has them, and which those are. One that cannot be written by
    /// itself stays as the file had it. `None` where no body is such.
    fn export_step_as_opened(&self, bodies: &[BodyId]) -> KernelResult<Option<(Vec<BodyId>, StepExport)>> {
        let _ = bodies;
        Ok(None)
    }

    /// Writes a solid as a STEP AP242 file, with a proven bound on the distance between
    /// the written and the exact geometry. A bound over `options.tolerance` is reported,
    /// not hidden: the report says so and carries the backend's warning.
    fn export_step(&self, body: BodyId, options: &StepOptions) -> KernelResult<StepExport> {
        let _ = (body, options);
        Err(KernelError::not_offered("STEP export"))
    }

    /// The holes, hole patterns, bosses and slots of a body, read off its faces. It
    /// works the same on a body the app built and on an imported one.
    fn recognise(&self, body: BodyId) -> KernelResult<recognition::Recognised> {
        let _ = body;
        Err(KernelError::Unsupported("recognise".into()))
    }

    /// The nominal value in millimetres of every dimension of `pmi`, measured on the
    /// body: one entry per item, holding one value for a size, a distance, a width, a
    /// chamfer's reference setback or an edge break's larger setback, a basic angle in
    /// degrees, the length, the width and the end radius for a slot, and nothing for
    /// any other item. A hole gives its pilot diameter.
    /// A dimension that does not fit its faces, such as a diameter on a plane, fails the
    /// call with [`KernelError::InvalidInput`] naming the item.
    fn pmi_nominals(&self, body: BodyId, pmi: &pmi::Pmi<FaceId>) -> KernelResult<Vec<Vec<f64>>> {
        let _ = (body, pmi);
        Err(KernelError::not_offered("A size from the model"))
    }

    /// Writes a solid as [`Kernel::export_step`] does, with its manufacturing
    /// information as AP242 PMI on the faces it applies to. Every dimension's nominal
    /// value is the one [`pmi::PmiForStep::stated`] gives for it, or else is measured on the
    /// body; `nominal` fields are not read. A hole's head sizes and drill depth are the ones
    /// [`pmi::PmiForStep::holes`] gives for it.
    fn export_step_with_pmi(
        &self,
        body: BodyId,
        options: &StepOptions,
        pmi: &pmi::PmiForStep,
    ) -> KernelResult<StepExport> {
        let _ = (body, options, pmi);
        Err(KernelError::not_offered("STEP export with tolerances"))
    }

    /// Turns a closed triangle mesh into a solid whose faces are planes, cylinders, cones,
    /// spheres and tori where they fit within the mesh's tolerance, and flat facets where none
    /// does. Refuses a mesh that bounds no solid, saying why.
    fn solid_from_mesh(&self, mesh: &SceneMesh<'_>) -> KernelResult<MeshSolid> {
        let _ = mesh;
        Err(KernelError::not_offered("A solid from a mesh"))
    }

    /// The solids of a USD `BrepArray` prim: one answer, or the reason there is none, for
    /// each boundary representation in it. Refuses a prim whose arrays do not fit together.
    fn solids_from_brep(&self, brep: &SceneBrep<'_>) -> KernelResult<Vec<Result<BrepSolid, String>>> {
        let _ = brep;
        Err(KernelError::not_offered("A solid from faces"))
    }

    /// The parts and assemblies of a STEP file and where each is placed, without reading
    /// any geometry. A file of one part has that part as its root.
    fn read_step_structure(&self, source: &[u8]) -> KernelResult<StepStructure> {
        let _ = source;
        Err(KernelError::not_offered("STEP assembly import"))
    }

    /// Writes a structure as one AP242 file with one copy of each part. Every part
    /// supplies a STEP file of its own.
    fn write_step_structure(&self, structure: &StepStructure) -> KernelResult<Vec<u8>> {
        let _ = structure;
        Err(KernelError::not_offered("STEP assembly export"))
    }

    /// The manufacturing information a STEP file ties to each of `products`, product
    /// definitions as [`StepStructure::products`] names them, in the same order. Faces are
    /// named by their entity in the file, such as `#17`.
    fn read_step_product_pmi(&self, source: &[u8], products: &[u64]) -> KernelResult<Vec<pmi::StepPmi>> {
        let _ = (source, products);
        Err(KernelError::Unsupported("STEP assembly notes are not read by this kernel".into()))
    }

    /// Reads the manufacturing information of a STEP file. Faces are named by the keys
    /// [`FaceRole::Imported`] gives the faces of the same file's import. Items the
    /// backend cannot represent are listed, never guessed.
    fn read_step_pmi(&self, source: &[u8]) -> KernelResult<pmi::StepPmi> {
        let _ = source;
        Err(KernelError::not_offered("Reading tolerances from STEP"))
    }

    /// Makes `edits` to the manufacturing information of a STEP file in the file's own
    /// records and returns the new bytes. Every other record stays as it was written:
    /// the geometry, an assembly, colours, other annotations and records no reader here
    /// knows. No edits give back the same bytes. An edit that could leave a record
    /// stating the old value fails with [`KernelError::InvalidInput`] and the reason,
    /// and nothing is returned.
    fn patch_step_pmi(&self, source: &[u8], edits: &[pmi::StepPmiEdit]) -> KernelResult<Vec<u8>> {
        let _ = (source, edits);
        Err(KernelError::not_offered("Writing tolerances to STEP"))
    }
}

/// How the sides of a loft pass through its ordered profiles.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoftShape {
    /// Straight between each consecutive pair of profiles.
    #[default]
    Ruled,
    /// A smooth curve through every profile.
    Smooth,
}

#[cfg(test)]
mod as_meant_tests {
    use super::as_meant;

    #[test]
    fn a_number_keeps_every_digit_somebody_meant() {
        let worked: f64 = 118.0 * std::f64::consts::PI / 180.0 / (std::f64::consts::PI / 180.0);
        assert_eq!([as_meant(worked), as_meant(0.1 + 0.2), as_meant(-90.00000000000001)], [118.0, 0.3, -90.0]);
        for meant in [0.0, 117.5, 1.0 / 3.0, 360.0 / 7.0, 90.0000001, 1e-17] {
            assert_eq!(as_meant(meant), meant);
        }
    }
}

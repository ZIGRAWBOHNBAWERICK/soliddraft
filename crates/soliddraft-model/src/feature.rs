//! Features: the steps of a part, in tree order.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use soliddraft_kernel_api::{Decision, FilletStyle, Grade, HoleDepth, HoleHead, HoleTip, Plane, Vec3, question_index};
use soliddraft_sketch::{P2, Sketch};

use crate::context::ContextFace;
use crate::reference::{EdgeRef, FaceRef, Generator, VertexRef};

/// Id of a feature. It never changes and is never reused within a document. It is saved as a
/// number, or by name inside [`with_feature_names`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FeatureId(pub u32);

thread_local! {
    static NAMES: std::cell::RefCell<Option<Vec<(FeatureId, String)>>> = const { std::cell::RefCell::new(None) };
}

/// The one key of a feature written by name: `{"feature_named": "Sketch1"}`.
const FEATURE_NAMED: &str = "feature_named";

/// Runs `task` with every feature id written and read by its name, wherever a definition
/// holds one. A definition then means the same in a part that numbers its features
/// differently.
pub fn with_feature_names<T>(names: Vec<(FeatureId, String)>, task: impl FnOnce() -> T) -> T {
    struct Before(Option<Vec<(FeatureId, String)>>);
    impl Drop for Before {
        fn drop(&mut self) {
            NAMES.set(self.0.take());
        }
    }
    let _before = Before(NAMES.replace(Some(names)));
    task()
}

impl Serialize for FeatureId {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let name = NAMES.with_borrow(|names| {
            names.as_ref().and_then(|names| names.iter().find(|(id, _)| id == self).map(|(_, name)| name.clone()))
        });
        match name {
            Some(name) => serializer.collect_map([(FEATURE_NAMED, name)]),
            None => serializer.serialize_u32(self.0),
        }
    }
}

impl<'de> Deserialize<'de> for FeatureId {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        if NAMES.with_borrow(Option::is_none) {
            return u32::deserialize(deserializer).map(FeatureId);
        }
        let value = serde_json::Value::deserialize(deserializer)?;
        let Some(name) = value.get(FEATURE_NAMED).and_then(serde_json::Value::as_str) else {
            let id = value.as_u64().and_then(|id| u32::try_from(id).ok());
            return id.map(FeatureId).ok_or_else(|| D::Error::custom("a feature is given by name"));
        };
        let found = NAMES.with_borrow(|names| {
            names.as_ref().and_then(|names| names.iter().find(|(_, other)| other == name).map(|(id, _)| *id))
        });
        found.ok_or_else(|| D::Error::custom(format!("no feature named `{name}`")))
    }
}

impl fmt::Display for FeatureId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "F{}", self.0)
    }
}

/// One step of the part.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Feature {
    /// Stable body identity. Zero is the original body in older files.
    #[serde(default, skip_serializing_if = "body_is_zero")]
    pub body: u32,
    /// Stable id.
    pub id: FeatureId,
    /// The name the tree shows, such as "Boss-Extrude1".
    pub name: String,
    /// What the feature does.
    pub kind: FeatureKind,
    /// A suppressed feature stays in the tree but is not built.
    #[serde(default, skip_serializing_if = "is_false")]
    pub suppressed: bool,
    /// The assistant proposed the feature and the user applied it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub via_assistant: bool,
}

fn body_is_zero(body: &u32) -> bool {
    *body == 0
}

fn is_false(b: &bool) -> bool {
    !*b
}

fn is_zero(v: &f64) -> bool {
    *v == 0.0
}

/// A body edit as a document saves it: tool bodies by key, faces by persistent name.
pub type ShapeEdit = soliddraft_kernel_api::ShapeEdit<u32, FaceRef>;

/// What a feature does.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FeatureKind {
    /// Split by a plane or a sheet, imprint, surface extension or deformation.
    Shape(ShapeEdit),
    /// Combines the target body with another body.
    Combine {
        /// Boolean operation.
        operation: soliddraft_kernel_api::BooleanOp,
        /// Stable identity of the tool body, consumed on success.
        tool: u32,
    },
    /// A reusable offset plane with a persistent source.
    ReferencePlane(SketchPlane),
    /// A 2D sketch on a plane.
    Sketch(SketchFeature),
    /// A boss or cut swept from a sketch's closed regions.
    Extrude(ExtrudeFeature),
    /// A sketch swept around a model-space axis.
    Revolve(RevolveFeature),
    /// A polygon sketch swept along a chain of lines and arcs.
    Sweep(SweepFeature),
    /// Joins two or more ordered sketch or face profiles.
    Loft(LoftFeature),
    /// Rounds edges.
    Fillet(BlendFeature),
    /// Bevels edges.
    Chamfer(BlendFeature),
    /// Drills holes into a planar face of the part.
    Hole(HoleFeature),
    /// Marks the thread of a shaft. The shaft keeps its plain cylinder.
    Thread(crate::thread::ShaftThread),
    /// Cuts a slot or a straight-section recess along a straight run.
    Slot(crate::slot::SlotFeature),
    /// Starts a sheet metal part and holds its sheet settings.
    BaseFlange(crate::sheet_metal::BaseFlangeFeature),
    /// Folds a flange from a straight edge of the sheet.
    EdgeFlange(crate::sheet_metal::EdgeFlangeFeature),
    /// The parting plane of a moulded part, with its draft and wall.
    Parting(crate::plastic::PartingFeature),
    /// A thin drafted wall that stiffens the part.
    Rib(crate::plastic::RibFeature),
    /// Drafted posts, each with or without a screw hole.
    Boss(crate::plastic::BossFeature),
    /// A drafted edge that locates another part, or the groove for one.
    Lip(crate::plastic::LipFeature),
    /// Snap hooks, or the windows they catch in.
    Snap(crate::plastic::SnapFeature),
    /// Repeats a feature or copies the body along a line or around an axis.
    Pattern(PatternFeature),
    /// Reflects the part's body in a plane.
    Mirror(MirrorFeature),
    /// Tilts faces of the part away from a pull direction.
    Draft(DraftFeature),
    /// Reconstructs adjacent boundaries after editing an imported STEP face.
    DirectFace(DirectFaceFeature),
    /// Moves the complete body boundary by a signed distance.
    Offset(OffsetFeature),
    /// Makes a solid from selected faces at a constant thickness.
    Thicken(ThickenFeature),
    /// Hollows the body, leaving the selected faces open.
    Shell(ShellFeature),
    /// Lays a sketch region onto one face of the body by arc length.
    Wrap(WrapFeature),
    /// A body read from an external STEP file, with the answers to its repair questions.
    ImportStep(ImportStepFeature),
    /// A scan reference, optionally fitted to a clean part.
    Scan(ScanFeature),
    /// Turns the finished body into a lattice. It is always the last feature.
    Lattice(LatticeFeature),
    /// Turns the finished body into a network gyroid. It is always the last feature.
    Gyroid(GyroidFeature),
    /// A freeform solid made from a control cage.
    Form(crate::form::FormFeature),
}

impl FeatureKind {
    /// The tree's base name for the kind, numbered to make a feature name.
    pub fn base_name(&self) -> &'static str {
        match self {
            FeatureKind::Shape(edit) => edit.label(),
            FeatureKind::Combine { .. } => "Combine",
            FeatureKind::ReferencePlane(_) => "Plane",
            FeatureKind::Sketch(_) => "Sketch",
            FeatureKind::Revolve(r) if r.operation == ExtrudeOp::Cut => "Cut-Revolve",
            FeatureKind::Revolve(_) => "Revolve",
            FeatureKind::Sweep(_) => "Sweep",
            FeatureKind::Loft(_) => "Loft",
            FeatureKind::Extrude(e) if e.operation == ExtrudeOp::Cut => "Cut-Extrude",
            FeatureKind::Extrude(_) => "Boss-Extrude",
            FeatureKind::Fillet(_) => "Fillet",
            FeatureKind::Chamfer(_) => "Chamfer",
            FeatureKind::Hole(_) => "Hole",
            FeatureKind::Thread(_) => "Thread",
            FeatureKind::Slot(_) => "Slot",
            FeatureKind::BaseFlange(_) => "Base-Flange",
            FeatureKind::EdgeFlange(_) => "Edge-Flange",
            FeatureKind::Parting(_) => "Parting-Plane",
            FeatureKind::Rib(_) => "Rib",
            FeatureKind::Boss(_) => "Boss",
            FeatureKind::Lip(lip) if lip.groove => "Groove",
            FeatureKind::Lip(_) => "Lip",
            FeatureKind::Snap(snap) if snap.window => "Snap-Window",
            FeatureKind::Snap(_) => "Snap-Hook",
            FeatureKind::Pattern(p) => match p.layout {
                PatternSpec::Linear { .. } => "LPattern",
                PatternSpec::Circular { .. } => "CirPattern",
            },
            FeatureKind::Mirror(_) => "Mirror",
            FeatureKind::Draft(_) => "Draft",
            FeatureKind::DirectFace(d) => d.edit.name(),
            FeatureKind::Offset(_) => "Offset",
            FeatureKind::Thicken(_) => "Thicken",
            FeatureKind::Shell(_) => "Shell",
            FeatureKind::Wrap(_) => "Wrap",
            FeatureKind::ImportStep(_) => "Import",
            FeatureKind::Scan(_) => "Scan",
            FeatureKind::Lattice(_) => "Lattice",
            FeatureKind::Gyroid(_) => "Gyroid",
            FeatureKind::Form(_) => "Form",
        }
    }

    /// True for a terminal field, which no CAD feature may follow.
    pub fn is_terminal_field(&self) -> bool {
        matches!(self, FeatureKind::Lattice(_) | FeatureKind::Gyroid(_))
    }

    /// True when an edit may turn this kind into `other`. A terminal field stays the
    /// same field; it never becomes another field or a CAD feature.
    pub(crate) fn same_stage(&self, other: &FeatureKind) -> bool {
        !(self.is_terminal_field() || other.is_terminal_field())
            || std::mem::discriminant(self) == std::mem::discriminant(other)
    }

    /// What a plane that others can lie on is taken from, or `None` for every other feature.
    pub fn plane_source(&self) -> Option<&SketchPlane> {
        match self {
            FeatureKind::ReferencePlane(source)
            | FeatureKind::Parting(crate::plastic::PartingFeature { plane: source, .. }) => Some(source),
            _ => None,
        }
    }

    /// Whether it is a plane that others can lie on. It never changes a body.
    pub fn is_plane(&self) -> bool {
        self.plane_source().is_some()
    }

    /// Whether this feature has local geometry that can be repeated on the current body.
    pub fn can_pattern_feature(&self) -> bool {
        matches!(
            self,
            Self::Extrude(_)
                | Self::Revolve(_)
                | Self::Sweep(_)
                | Self::Hole(_)
                | Self::Fillet(_)
                | Self::Chamfer(_)
                | Self::Draft(_)
        )
    }

    /// Whether a mirror can copy this feature by itself. A draft goes with its faces.
    pub fn can_mirror_feature(&self) -> bool {
        self.can_pattern_feature() && !matches!(self, Self::Draft(_))
    }

    /// Whether this feature takes material away and adds none.
    pub(crate) fn removes_material(&self) -> bool {
        match self {
            Self::Hole(_) | Self::Slot(_) => true,
            Self::Extrude(e) => e.operation == ExtrudeOp::Cut,
            Self::Revolve(r) => r.operation == ExtrudeOp::Cut,
            _ => false,
        }
    }

    /// Whether this feature is a boss: it joins a swept shape to the body.
    pub(crate) fn adds_material(&self) -> bool {
        match self {
            Self::Extrude(e) => e.operation == ExtrudeOp::Boss,
            Self::Revolve(r) => r.operation == ExtrudeOp::Boss,
            Self::Sweep(_) => true,
            _ => false,
        }
    }

    /// The features this one reads: its sketch, and the features that made the faces
    /// and edges it references. [`crate::inputs`] declares them.
    pub fn dependencies(&self) -> Vec<FeatureId> {
        crate::inputs::features_read(self)
    }
}

/// A face and its edit, saved by persistent face name.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DirectFaceFeature {
    /// The face to change; empty until picked in the editor.
    pub face: Option<FaceRef>,
    /// How the selected face and its neighbours change.
    pub edit: DirectFaceOperation,
}

/// The saved options for a direct edit on an imported solid.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DirectFaceOperation {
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
        turn: Option<soliddraft_kernel_api::FaceTurn>,
    },
    /// Slide the face along its outward normal.
    Offset {
        /// Signed displacement in millimetres.
        distance: f64,
    },
    /// Rebuild against the surface of a second face on the body, or against a plane.
    Replace {
        /// The replacement face, by persistent name.
        support: Option<FaceRef>,
        /// A reference plane to rebuild the face on. When set, it replaces `support`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        plane: Option<PlaneRef>,
    },
}

impl DirectFaceOperation {
    /// The command and feature name.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Delete => "Delete Face",
            Self::DeleteRound => "Delete Round",
            Self::DeleteHole => "Delete Hole",
            Self::Move { .. } => "Move Face",
            Self::Offset { .. } => "Offset Face",
            Self::Replace { .. } => "Replace Face",
        }
    }
}

/// A boss or cut swept around an exact axis through the kernel's revolution operation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RevolveFeature {
    /// The closed meridian sketch.
    pub sketch: FeatureId,
    /// Point on the axis, in model millimetres.
    pub axis_origin: [f64; 3],
    /// Nonzero axis direction, in model coordinates.
    pub axis_direction: [f64; 3],
    /// Sweep angle in degrees, greater than zero and at most 360.
    pub angle_deg: f64,
    /// Adds the turned shape or takes it out of the part's body. Saved only for a cut.
    #[serde(default, skip_serializing_if = "ExtrudeOp::is_boss")]
    pub operation: ExtrudeOp,
}

/// A closed sketch swept along a saved path of lines, arcs, a spline or a helix.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SweepFeature {
    /// The closed sketch.
    pub sketch: FeatureId,
    /// The saved path, including its segment identity.
    pub path: soliddraft_kernel_api::Sweep,
    /// A second path that turns the profile: at each point along the path the profile
    /// keeps facing the guide at the same fraction of its length. `None` turns the
    /// profile as the path's orientation says. Parts saved without one keep their bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guide: Option<soliddraft_kernel_api::Sweep>,
    /// A signed rotation about the path in degrees, spread evenly along it and added to
    /// the profile's turn. Zero adds none and is not saved.
    #[serde(default, skip_serializing_if = "no_twist")]
    pub twist_deg: f64,
}

fn no_twist(degrees: &f64) -> bool {
    *degrees == 0.0
}

impl SweepFeature {
    /// A sweep along `path` with no guide and no twist.
    pub fn along(sketch: FeatureId, path: soliddraft_kernel_api::Sweep) -> Self {
        Self { sketch, path, guide: None, twist_deg: 0.0 }
    }

    /// Whether a guide or a twist turns the profile beyond the path's orientation.
    pub fn turned(&self) -> bool {
        self.guide.is_some() || self.twist_deg != 0.0
    }
}

/// A persistent source for one loft profile.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "source", rename_all = "snake_case", deny_unknown_fields)]
pub enum LoftProfile {
    /// One closed sketch region, including its holes.
    Sketch {
        /// The sketch's stable identity.
        feature: FeatureId,
    },
    /// The exact boundary of a planar face.
    Face {
        /// The persistent face name.
        face: FaceRef,
    },
}

impl LoftProfile {
    /// The feature read by this profile.
    pub fn feature(&self) -> FeatureId {
        match self {
            Self::Sketch { feature } => *feature,
            Self::Face { face } => face.feature,
        }
    }
}

/// An ordered loft through sketches or planar faces.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoftFeature {
    /// Profiles in the order the loft follows.
    pub profiles: Vec<LoftProfile>,
    /// Straight or smooth sides between profiles.
    pub shape: soliddraft_kernel_api::LoftShape,
    /// Guide paths in model coordinates. Empty preserves the original section matching.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rails: Vec<soliddraft_kernel_api::Sweep>,
}

/// A sketch and the plane it is drawn on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SketchFeature {
    /// Where the sketch lies.
    pub plane: SketchPlane,
    /// The geometry and constraints, in the plane's coordinates.
    pub sketch: Sketch,
}

/// Where a sketch lies.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "on", rename_all = "snake_case")]
pub enum SketchPlane {
    /// A reusable plane feature, followed through edits and renames.
    Feature {
        /// Stable identity of the source plane.
        feature: FeatureId,
        /// Signed distance along its normal, in millimetres.
        #[serde(default, skip_serializing_if = "is_zero")]
        offset: f64,
    },
    /// A reference plane, moved along its normal by `offset` millimetres.
    Datum {
        /// Which reference plane.
        datum: DatumPlane,
        /// Distance along the plane's normal.
        #[serde(default, skip_serializing_if = "is_zero")]
        offset: f64,
    },
    /// A planar face of the part, found again on every rebuild by its persistent name.
    /// The sketch's X axis is horizontal when the face is not, and the world X axis
    /// projected onto the face when it is; the origin is the world origin projected onto
    /// the face. The normal points out of the material.
    Face {
        /// The face.
        face: FaceRef,
    },
    /// A plane offset from a persistently named planar face.
    FaceOffset {
        /// The face whose plane follows upstream edits.
        face: FaceRef,
        /// Signed distance along the face normal, in millimetres.
        offset: f64,
    },
    /// A planar face of another component, taken while the part was edited in an
    /// assembly. The part keeps the face's plane and builds on that copy; editing the
    /// part in the assembly again reads the face afresh (see [`crate::context`]).
    Context {
        /// The face and its plane as last read.
        context: ContextFace,
        /// Signed distance along the face normal, in millimetres.
        #[serde(default, skip_serializing_if = "is_zero")]
        offset: f64,
    },
}

impl SketchPlane {
    /// Signed distance from the datum or face plane, in millimetres.
    pub fn offset(&self) -> f64 {
        match self {
            Self::Datum { offset, .. }
            | Self::FaceOffset { offset, .. }
            | Self::Feature { offset, .. }
            | Self::Context { offset, .. } => *offset,
            Self::Face { .. } => 0.0,
        }
    }
}

/// The three reference planes. Z is up; the Front plane faces a viewer standing on -Y.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DatumPlane {
    /// The XY plane, normal +Z.
    Top,
    /// The XZ plane, normal -Y, X to the right and Z up.
    Front,
    /// The YZ plane, normal +X, Y to the right and Z up.
    Right,
}

impl DatumPlane {
    /// The plane through the origin.
    pub fn plane(self) -> Plane {
        match self {
            DatumPlane::Top => Plane::XY,
            DatumPlane::Front => Plane { origin: Vec3::ZERO, normal: -Vec3::Y, x_dir: Vec3::X },
            DatumPlane::Right => Plane::YZ,
        }
    }

    /// Name for people.
    pub fn label(self) -> &'static str {
        match self {
            DatumPlane::Top => "Top plane",
            DatumPlane::Front => "Front plane",
            DatumPlane::Right => "Right plane",
        }
    }
}

/// The three origin axes. Every part has them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DatumAxis {
    /// The X axis.
    X,
    /// The Y axis.
    Y,
    /// The Z axis.
    Z,
}

impl DatumAxis {
    /// The axis's unit direction.
    pub fn direction(self) -> Vec3 {
        match self {
            DatumAxis::X => Vec3::X,
            DatumAxis::Y => Vec3::Y,
            DatumAxis::Z => Vec3::Z,
        }
    }

    /// Name for people.
    pub fn label(self) -> &'static str {
        match self {
            DatumAxis::X => "X axis",
            DatumAxis::Y => "Y axis",
            DatumAxis::Z => "Z axis",
        }
    }
}

/// Whether an extrusion or a revolve adds or removes material.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtrudeOp {
    /// Adds material: the first boss makes the part's body, later ones join it.
    #[default]
    Boss,
    /// Removes material from the part's body.
    Cut,
}

impl ExtrudeOp {
    /// True for [`ExtrudeOp::Boss`].
    pub fn is_boss(&self) -> bool {
        *self == ExtrudeOp::Boss
    }
}

/// How far an extrusion goes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EndCondition {
    /// A fixed depth from the sketch plane.
    Blind {
        /// Depth in millimetres, greater than zero.
        depth: f64,
    },
    /// Through everything beyond the sketch plane, in the extrusion direction.
    ThroughAll,
    /// To the first place the sweep crosses the part's boundary.
    UpToNext,
    /// To the first hit on a face of the part.
    UpToFace {
        /// The face, by persistent name.
        face: FaceRef,
    },
}

/// Where an extrusion's profile comes from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "from", rename_all = "snake_case")]
pub enum ProfileSource {
    /// Every closed region of a sketch feature.
    Sketch {
        /// The sketch feature.
        feature: FeatureId,
    },
    /// A built-in shape centred on a reference plane's origin: a quick extrude without
    /// a sketch feature.
    Shape {
        /// The reference plane.
        datum: DatumPlane,
        /// The shape.
        shape: BuiltinShape,
    },
}

/// A built-in profile, centred on its plane's origin.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BuiltinShape {
    /// An axis-aligned rectangle.
    Rectangle {
        /// Size along the plane's X axis.
        width: f64,
        /// Size along the plane's Y axis.
        height: f64,
    },
    /// A circle.
    Circle {
        /// Diameter.
        diameter: f64,
    },
}

impl BuiltinShape {
    /// The shape as a fully constrained sketch. The same shape always gives the same
    /// entity ids, so faces named after its entities keep their names.
    pub fn sketch(&self) -> Result<Sketch, String> {
        let mut sketch = Sketch::new();
        let made = match *self {
            BuiltinShape::Rectangle { width, height } => sketch.rectangle(P2::ZERO, width, height),
            BuiltinShape::Circle { diameter } => sketch.circle_at(P2::ZERO, diameter),
        };
        made.map_err(|e| e.to_string())?;
        soliddraft_sketch::solve::solve(&mut sketch, None, false);
        Ok(sketch)
    }
}

/// A boss or cut swept from the closed regions of a profile.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExtrudeFeature {
    /// The profile.
    pub profile: ProfileSource,
    /// Add or remove material.
    pub operation: ExtrudeOp,
    /// How far.
    pub end: EndCondition,
    /// Sweep against the sketch plane's normal instead of along it. A cut on a face of
    /// the part usually needs this, since the face normal points out of the material.
    #[serde(default, skip_serializing_if = "is_false")]
    pub reverse: bool,
    /// Where it starts, a second direction, a thin wall and the regions it uses. Each is
    /// saved only when set, so an extrusion without them reads as it always did.
    #[serde(flatten)]
    pub options: ExtrudeOptions,
}

/// The less common choices of an extrusion or cut. All default to off: the extrusion
/// starts on its sketch plane, goes one way, is solid and uses every closed region.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ExtrudeOptions {
    /// Sharp taper in degrees. Positive narrows the material away from the sketch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taper: Option<f64>,
    /// Slopes the side faces by this many degrees from where the extrusion starts, before it
    /// joins or cuts the part. Positive narrows the shape as it goes, in either direction.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft: Option<f64>,
    /// Where the extrusion starts. None starts on the sketch plane.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<ExtrudeStart>,
    /// How far it also goes against its first direction, from the same start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direction2: Option<EndCondition>,
    /// A wall of constant thickness along the profile instead of the solid region.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thin: Option<ThinFeature>,
    /// The closed regions to extrude. Empty extrudes every region.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub contours: Vec<Contour>,
}

impl ExtrudeOptions {
    /// True when no option is set.
    pub fn is_default(&self) -> bool {
        *self == ExtrudeOptions::default()
    }
}

/// Where an extrusion starts when it does not start on its sketch plane. The profile
/// keeps its shape and moves along the sketch plane's normal to the start.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ExtrudeStart {
    /// A plane parallel to the sketch plane, `distance` millimetres from it in the
    /// extrusion's first direction, or against it when `reverse`.
    Offset {
        /// Positive distance in millimetres.
        distance: f64,
        /// Measure the distance against the first direction.
        #[serde(default, skip_serializing_if = "is_false")]
        reverse: bool,
    },
    /// A reference plane or a face, planar or curved, where the profile's lines along
    /// the first direction first cross it.
    Surface {
        /// The plane or face.
        plane: PlaneRef,
    },
    /// The plane through a vertex of the part, parallel to the sketch plane.
    Vertex {
        /// The vertex.
        vertex: VertexRef,
    },
}

/// A thin extrusion: a wall of constant thickness along the sketch's curves.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ThinFeature {
    /// Wall thickness in millimetres, on the first side.
    pub thickness: f64,
    /// Which side of the curves the wall lies on.
    pub side: ThinSide,
}

/// Which side of the sketch's curves a thin wall lies on.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ThinSide {
    /// One side: outside a closed contour, or the default side of an open one, unless
    /// `reverse`.
    One {
        /// Put the wall on the other side.
        #[serde(default, skip_serializing_if = "is_false")]
        reverse: bool,
    },
    /// Centred on the curves, half the thickness each way.
    MidPlane,
    /// Both sides: the thickness on the first and `other` on the second.
    Two {
        /// Thickness on the second side, in millimetres.
        other: f64,
    },
}

impl ThinSide {
    /// The thickness on the first and the second side, in millimetres.
    pub fn split(self, thickness: f64) -> (f64, f64) {
        match self {
            ThinSide::One { .. } => (thickness, 0.0),
            ThinSide::MidPlane => (thickness / 2.0, thickness / 2.0),
            ThinSide::Two { other } => (thickness, other),
        }
    }
}

/// One closed region of a sketch, named by every sketch entity on its boundary, in
/// ascending order. Moving or resizing the entities keeps the name; deleting or
/// splitting one of them loses it.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Contour(pub Vec<soliddraft_sketch::EntityId>);

impl Contour {
    /// The name of `region`.
    pub fn of(region: &soliddraft_sketch::Region) -> Contour {
        let mut ids: Vec<_> =
            region.outer.entities.iter().chain(region.holes.iter().flat_map(|h| &h.entities)).copied().collect();
        ids.sort();
        ids.dedup();
        Contour(ids)
    }
}

/// A fillet or chamfer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BlendFeature {
    /// The edges, by persistent name.
    pub edges: Vec<EdgeRef>,
    /// Fillet radius or chamfer distance, in millimetres.
    pub size: f64,
    /// Second chamfer setback in millimetres. Absent for equal-distance chamfers
    /// and fillets. Old files retain their equal-distance behaviour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub other_distance: Option<f64>,
    /// Fillet profile; absent in older files.
    #[serde(default, skip_serializing_if = "FilletStyle::is_circular")]
    pub fillet_style: FilletStyle,
}

/// Holes drilled into a planar face, one per point (or per point in an absorbed
/// position sketch).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HoleFeature {
    /// The planar face the holes start on. They drill against its outward normal
    /// (or along it when `wizard.flip_direction` is true).
    pub face: FaceRef,
    /// Hole centres in the face's sketch frame (see
    /// [`plane_on_face`](crate::plane_on_face)), in millimetres. Used when `sketch`
    /// is `None`, or as a cached mirror of the position sketch's points.
    pub points: Vec<P2>,
    /// Diameter of the main wall (or slot width).
    pub diameter: f64,
    /// How deep the main wall goes (legacy / fallback when `wizard` is absent).
    pub depth: HoleDepth,
    /// The bottom of a blind hole.
    pub tip: HoleTip,
    /// A counterbore or countersink at the entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<HoleHead>,
    /// A cosmetic thread tapped in the main wall. The wall stays the drill's cylinder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<crate::thread::HoleThread>,
    /// Optional absorbed position sketch whose non-construction `Point` entities
    /// drive hole placements (including dimensions, relations, and sketch patterns).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sketch: Option<FeatureId>,
    /// Optional Hole Wizard specification (standard, hole type, fastener, size, fit,
    /// end condition, options, and callout tolerances).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wizard: Option<crate::hole_wizard::HoleWizardSpec>,
    /// Steps and cones cut from either end: near ones outside the head, far ones from
    /// the mouth of a through hole, each end's from its mouth inward.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stages: Vec<crate::hole_stack::HoleStage>,
}

impl HoleFeature {
    /// The fixed depth or through condition in the definition. Geometry resolves the
    /// conditions that depend on another surface or vertex.
    pub fn specified_depth(&self) -> Option<HoleDepth> {
        use crate::hole_wizard::HoleEndCondition;
        match self.wizard.as_ref().map(|wizard| &wizard.end_condition) {
            None => Some(self.depth),
            Some(HoleEndCondition::Blind { depth }) => Some(HoleDepth::Blind { depth: *depth }),
            Some(HoleEndCondition::ThroughAll) => Some(HoleDepth::Through),
            Some(_) => None,
        }
    }

    /// Sets a fixed hole depth in the definition and its legacy mirror.
    pub fn set_depth(&mut self, depth: HoleDepth) {
        use crate::hole_wizard::HoleEndCondition;
        self.depth = depth;
        if let Some(wizard) = &mut self.wizard {
            wizard.end_condition = match depth {
                HoleDepth::Blind { depth } => HoleEndCondition::Blind { depth },
                HoleDepth::Through => HoleEndCondition::ThroughAll,
            };
        }
    }

    /// True when this hole uses Hole Wizard fields that require `soliddraft-part/7`.
    pub fn uses_wizard_format(&self) -> bool {
        self.sketch.is_some() || self.wizard.is_some()
    }

    /// The effective entry head, accounting for Hole Wizard head clearance and
    /// near-side countersink options. Clearance above a countersink is a bore of its own:
    /// see [`HoleFeature::stack`].
    pub fn effective_head(&self) -> Option<HoleHead> {
        let Some(wizard) = &self.wizard else {
            return self.head;
        };
        match self.head {
            Some(HoleHead::Counterbore { diameter, depth }) => {
                let extra = wizard.options.head_clearance.unwrap_or(0.0).max(0.0);
                Some(HoleHead::Counterbore { diameter, depth: depth + extra })
            }
            Some(other) => Some(other),
            None => wizard
                .options
                .near_side_csk
                .map(|csk| HoleHead::Countersink { diameter: csk.diameter, angle_deg: csk.angle_deg }),
        }
    }

    /// Why the hole's thread cannot be cut in it, for people, or `None`.
    pub fn thread_problem(&self) -> Option<String> {
        let depth = self.specified_depth().unwrap_or(HoleDepth::Through);
        let head = self.effective_head();
        self.thread.as_ref()?.problem(self.diameter, &depth, head.as_ref())
    }
}

/// Where a pattern's copies go.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PatternSpec {
    /// Copies along a direction, and along a second one for a grid.
    Linear {
        /// The direction, of any length.
        direction: Vec3,
        /// Distance between neighbouring copies, in millimetres.
        spacing: f64,
        /// Number of copies, including the original.
        count: u32,
        /// The grid's rows: each copies the first row along a second direction.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        second: Option<PatternRow>,
    },
    /// Copies around an axis.
    Circular {
        /// A point on the axis.
        axis_origin: Vec3,
        /// The axis direction; positive angles turn counter-clockwise about it.
        axis_direction: Vec3,
        /// Number of copies, including the original.
        count: u32,
        /// Angle between neighbouring copies, in degrees.
        angle: f64,
    },
}

/// The second direction of a grid pattern.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PatternRow {
    /// The direction, of any length.
    pub direction: Vec3,
    /// Distance between neighbouring rows, in millimetres.
    pub spacing: f64,
    /// Number of rows, including the original's.
    pub count: u32,
}

/// A repeated feature operation, or copies of the whole body.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PatternFeature {
    /// Where the copies go.
    pub layout: PatternSpec,
    /// The local feature to repeat. Missing in older parts, which pattern the whole body.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<FeatureId>,
    /// Copies left out, by their place (i, j): `i` along the first direction and `j` along
    /// the second, both from 0 at the original. A linear pattern's copies are (i, 0).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped: Vec<[u32; 2]>,
}

impl PatternFeature {
    /// Whether the copy at this place is left out.
    pub fn skips(&self, cell: [u32; 2]) -> bool {
        self.skipped.contains(&cell)
    }
}

/// A plane a feature reads: a reference plane or a planar face of the part.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "on", rename_all = "snake_case")]
pub enum PlaneRef {
    /// A reusable plane feature.
    Feature {
        /// Stable identity of the source plane.
        feature: FeatureId,
    },
    /// A reference plane, moved along its normal by `offset` millimetres.
    Datum {
        /// Which reference plane.
        datum: DatumPlane,
        /// Distance along the plane's normal.
        #[serde(default, skip_serializing_if = "is_zero")]
        offset: f64,
    },
    /// A planar face of the part, with its outward normal.
    Face {
        /// The face.
        face: FaceRef,
    },
}

/// Features, or the part's whole body, reflected in a plane.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MirrorFeature {
    /// The mirror plane.
    pub plane: PlaneRef,
    /// For a whole body: unites the reflection with the original when true; keeps only
    /// the reflection when false. A mirrored feature is always added beside its original.
    pub keep_original: bool,
    /// The features to mirror. None mirrors the whole body.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<FeatureId>,
}

/// Faces tilted by an angle about a neutral plane.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DraftFeature {
    /// The faces to tilt.
    pub faces: Vec<FaceRef>,
    /// Where the drafted faces keep their place.
    pub neutral: PlaneRef,
    /// The direction the part leaves its mould in. None pulls along the neutral plane's
    /// normal, as drafts saved before this choice existed do.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pull: Option<PullRef>,
    /// Draft angle in degrees, in (-90, 90).
    pub angle: f64,
    /// Pull against the chosen direction instead of along it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub reverse: bool,
}

/// Where a draft reads its pull direction from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "from", rename_all = "snake_case")]
pub enum PullRef {
    /// An origin axis.
    Axis {
        /// Which axis.
        axis: DatumAxis,
    },
    /// A straight edge's direction, or a circular edge's axis.
    Edge {
        /// The edge.
        edge: EdgeRef,
    },
    /// A planar face's outward normal.
    Face {
        /// The face.
        face: FaceRef,
    },
}

impl PullRef {
    /// Name for people.
    pub fn label(&self) -> String {
        match self {
            Self::Axis { axis } => axis.label().into(),
            Self::Edge { edge } if !edge.label.is_empty() => edge.label.to_string(),
            Self::Edge { .. } => "Edge".into(),
            Self::Face { face } if !face.label.is_empty() => face.label.clone(),
            Self::Face { .. } => "Face".into(),
        }
    }
}

/// Which faces a shell opens. Saved as a list: `[]` opens nothing, a list of references
/// opens those faces, and `[{}]` opens every face. A picked face that vanishes stays a
/// lost reference to repair; it never widens to every face.
#[derive(Clone, Debug, PartialEq)]
pub enum ShellOpenings {
    /// The picked faces; none means a closed shell.
    Faces(Vec<FaceRef>),
    /// Every face of the body, whichever faces earlier features leave.
    All,
}

impl ShellOpenings {
    /// The picked faces. An all-faces opening picks none.
    pub fn picked(&self) -> &[FaceRef] {
        match self {
            ShellOpenings::Faces(faces) => faces,
            ShellOpenings::All => &[],
        }
    }

    /// Whether this opens every face.
    pub fn is_all(&self) -> bool {
        matches!(self, ShellOpenings::All)
    }
}

/// One saved entry: `{}`, or a picked face. Any other object is refused, so a malformed
/// reference is never read as every face.
#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum SavedOpening {
    Face(FaceRef),
    All(AllFaces),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AllFaces {}

impl Serialize for ShellOpenings {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            ShellOpenings::Faces(faces) => faces.serialize(serializer),
            ShellOpenings::All => [SavedOpening::All(AllFaces {})].serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for ShellOpenings {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let saved = Vec::<SavedOpening>::deserialize(deserializer)?;
        if matches!(saved.as_slice(), [SavedOpening::All(_)]) {
            return Ok(ShellOpenings::All);
        }
        saved
            .into_iter()
            .map(|opening| match opening {
                SavedOpening::Face(face) => Ok(face),
                SavedOpening::All(_) => Err(serde::de::Error::custom("{} must be the shell's only opening")),
            })
            .collect::<Result<_, _>>()
            .map(ShellOpenings::Faces)
    }
}

/// A shell with persistent references to its openings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ShellFeature {
    /// Faces removed to open the shell.
    pub open_faces: ShellOpenings,
    /// Positive wall thickness in millimetres, constant or graded.
    pub thickness: FieldGrade,
}

impl ShellFeature {
    /// Validates the wall and the all-faces opening, which only accepts a constant.
    pub fn check_thickness(&self) -> Result<(), &'static str> {
        self.thickness.check_thickness()?;
        if self.open_faces.is_all() && self.thickness.constant().is_none() {
            return Err("Opening every face requires a constant thickness.");
        }
        Ok(())
    }
}

/// A signed offset of the complete body boundary.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OffsetFeature {
    /// Positive grows the body; negative shrinks it, in millimetres.
    pub distance: f64,
}

/// A solid thickened from selected faces of the preceding body.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ThickenFeature {
    /// Persistent names of the selected faces.
    pub faces: Vec<FaceRef>,
    /// Positive thickness in millimetres, constant or graded.
    pub thickness: FieldGrade,
    /// Which side of the selected faces receives material.
    pub side: soliddraft_kernel_api::ThickenSide,
}

/// A sketch region laid onto one face of the body by arc length: raised off it, sunk into
/// it or drawn on it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WrapFeature {
    /// The sketch whose closed region is wrapped.
    pub sketch: FeatureId,
    /// The face: a plane, or a whole band of a cylinder. None until one is picked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub face: Option<FaceRef>,
    /// Emboss, deboss or scribe.
    #[serde(default)]
    pub mode: soliddraft_kernel_api::WrapMode,
    /// How far an emboss rises or a deboss sinks, in mm. A scribe has none.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub height: f64,
}

/// A terminal field's grade as a part saves it: a distance grade names its faces by
/// persistent reference.
pub type FieldGrade = Grade<FaceRef>;

/// The final lattice stage. It reads the whole finished body; only a density graded by
/// distance from picked faces references anything. Cell, density and output settings
/// are saved with the feature. Unknown keys are refused, so a file from a later version
/// is not read as a different lattice.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LatticeFeature {
    /// Missing in legacy files, which keep their earlier body visible until configured.
    #[serde(default)]
    pub cell: Option<soliddraft_kernel_api::LatticeCell>,
    /// Cell edge length, in millimetres.
    #[serde(default)]
    pub cell_size_mm: Option<f64>,
    /// Density as the beam radius in millimetres: one value, or a grade over the part.
    #[serde(default)]
    pub radius_mm: Option<FieldGrade>,
    /// Grid fixed to the part origin and axes.
    #[serde(default)]
    pub frame: soliddraft_kernel_api::FieldFrame,
    /// Accuracy the lattice is proven to, in millimetres.
    pub accuracy_mm: f64,
    /// The smallest detail the lattice keeps, in millimetres.
    pub min_detail_mm: f64,
}

impl Default for LatticeFeature {
    fn default() -> Self {
        LatticeFeature {
            cell: Some(soliddraft_kernel_api::LatticeCell::Cubic),
            cell_size_mm: Some(5.0),
            radius_mm: Some(Grade::Constant(1.0)),
            frame: soliddraft_kernel_api::FieldFrame::Part,
            accuracy_mm: 0.1,
            min_detail_mm: 0.5,
        }
    }
}

/// The final gyroid stage. It reads the whole finished body; only a level graded by
/// distance from picked faces references anything. The level is the dimensionless value
/// of the gyroid function, not a wall thickness. Unknown keys are refused, as for
/// [`LatticeFeature`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GyroidFeature {
    /// Only the network is supported.
    pub kind: soliddraft_kernel_api::GyroidKind,
    /// Length of one period, in millimetres.
    pub period_mm: f64,
    /// Dimensionless level: one value, or a grade over the part. Zero and negative
    /// levels are valid.
    pub level: FieldGrade,
    /// Gyroid fixed to the part origin and axes.
    pub frame: soliddraft_kernel_api::FieldFrame,
    /// Accuracy the gyroid is proven to, in millimetres.
    pub accuracy_mm: f64,
    /// The smallest detail the gyroid keeps, in millimetres.
    pub min_detail_mm: f64,
}

impl Default for GyroidFeature {
    fn default() -> Self {
        GyroidFeature {
            kind: soliddraft_kernel_api::GyroidKind::Network,
            period_mm: 10.0,
            level: Grade::Constant(0.0),
            frame: soliddraft_kernel_api::FieldFrame::Part,
            accuracy_mm: 0.1,
            min_detail_mm: 0.5,
        }
    }
}

/// An imported body: the source file, kept unchanged, and what the user decided about
/// its proposed repairs. The body is derived from the two and rebuilds from them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ImportStepFeature {
    /// One source entity key, bound to `sha256`; absent in older single-solid imports.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_solid: Option<String>,
    /// Older files omit this field and always use STEP.
    #[serde(default, skip_serializing_if = "soliddraft_kernel_api::ImportFormat::is_step")]
    pub format: soliddraft_kernel_api::ImportFormat,
    /// The file name as imported, for display. It is never used as a path.
    pub source_name: String,
    /// Bind generated reference names to this source hash. Older parts retain legacy names.
    #[serde(default, skip_serializing_if = "is_false")]
    pub source_bound_names: bool,
    /// The sha256 of `source`, in lowercase hex.
    pub sha256: String,
    /// The file bytes, unchanged.
    #[serde(with = "hex_bytes")]
    pub source: Vec<u8>,
    /// Answers to repair questions, by question id: `accept:<tolerance_mm>:<approver>` or
    /// `decline`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub decisions: BTreeMap<String, String>,
    /// Names this file's faces keep from the file it replaced, by face key in this file.
    /// A face listed here is the verified partner of a face of the earlier file and is
    /// known by that face's name, so every reference to it, in this part or in another
    /// document, still finds it. Faces not listed are named from this file.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub face_names: BTreeMap<String, InheritedName>,
    /// The first ordinal for a face of this file without an inherited name. The others
    /// follow in the order of their entity names. A replacement sets it past every
    /// ordinal the earlier files used, so no new face takes an earlier face's number.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub new_ordinals_from: u32,
    /// Where the solid goes in the part, when not where the file has it: a turn and a move,
    /// exactly. The part's own frame is then the one its maker meant, whatever frame the file
    /// was written in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pose: Option<soliddraft_kernel_api::ImportPose>,
}

fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}

/// A face name carried over from the file an import replaced.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct InheritedName {
    /// The earlier face's generator: the hash of the file that first named it, or
    /// [`Generator::Other`] for an import saved before names were bound to a file.
    pub generator: Generator,
    /// The earlier face's ordinal.
    pub ordinal: u32,
}

impl ImportStepFeature {
    /// An import of `source`, hashed, with no decisions.
    pub fn new(source_name: impl Into<String>, source: Vec<u8>) -> ImportStepFeature {
        ImportStepFeature {
            source_solid: None,
            format: soliddraft_kernel_api::ImportFormat::Step,
            source_name: source_name.into(),
            source_bound_names: true,
            sha256: sha256_hex(&source),
            source,
            decisions: BTreeMap::new(),
            face_names: BTreeMap::new(),
            new_ordinals_from: 0,
            pose: None,
        }
    }

    /// True when `sha256` is the hash of `source`.
    pub fn hash_matches(&self) -> bool {
        self.sha256 == sha256_hex(&self.source)
    }

    /// This import with `question` accepted at `tolerance_mm` by `approver`, replacing any
    /// earlier answer.
    pub fn accepted(&self, question: &str, tolerance_mm: &str, approver: &str) -> ImportStepFeature {
        let mut out = self.clone();
        out.decisions.insert(question.to_string(), format!("accept:{tolerance_mm}:{approver}"));
        out
    }

    /// This import with `question` declined, replacing any earlier answer.
    pub fn declined(&self, question: &str) -> ImportStepFeature {
        let mut out = self.clone();
        out.decisions.insert(question.to_string(), "decline".to_string());
        out
    }

    /// This import with the answer to `question` removed, so it is asked again.
    pub fn unanswered(&self, question: &str) -> ImportStepFeature {
        let mut out = self.clone();
        out.decisions.remove(question);
        out
    }

    /// The saved answers as the kernel reads them, or why one cannot be read. A question
    /// must name a gap of this source, a tolerance must be a plain decimal, and an
    /// acceptance needs an approver.
    pub fn kernel_decisions(&self) -> Result<Vec<Decision>, String> {
        let mut out = Vec::new();
        for (question, answer) in &self.decisions {
            let Some(index) = question_index(&self.sha256, question) else {
                return Err(format!("{question} is not a question about this file"));
            };
            let id = format!("g{index}");
            if answer == "decline" {
                out.push(Decision::Decline { id });
                continue;
            }
            let Some((tol, approver)) = answer.strip_prefix("accept:").and_then(|a| a.split_once(':')) else {
                return Err(format!("{question} has an unreadable answer {answer:?}"));
            };
            if !is_decimal(tol) {
                return Err(format!("{question} has an unreadable answer {answer:?}"));
            }
            if approver.is_empty() {
                return Err(format!("{question} is accepted without an approver"));
            }
            out.push(Decision::Accept { id, tolerance_mm: tol.to_string(), approver: approver.to_string() });
        }
        Ok(out)
    }
}

/// True for a plain non-negative decimal such as `0.02`.
fn is_decimal(text: &str) -> bool {
    let (whole, frac) = text.split_once('.').unwrap_or((text, "0"));
    !whole.is_empty()
        && !frac.is_empty()
        && whole.bytes().all(|b| b.is_ascii_digit())
        && frac.bytes().all(|b| b.is_ascii_digit())
}

/// The sha256 of `bytes`, in lowercase hex.
pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// Source bytes in a part file: lowercase hex, so the text file stays deterministic.
mod hex_bytes {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer>(bytes: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&bytes.iter().map(|b| format!("{b:02x}")).collect::<String>())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let text = String::deserialize(d)?;
        if text.len() % 2 != 0 || !text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            return Err(D::Error::custom("source bytes must be lowercase hex"));
        }
        Ok((0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).expect("checked hex")).collect())
    }
}

/// An embedded reference scan and its accepted fit, when present.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ScanFeature {
    /// Unchanged source in millimetres.
    pub source: soliddraft_kernel_api::scan::ScanSource,
    /// The accepted native definitions. How far the scan lies from them is
    /// [`Document::scan_deviation`](crate::Document::scan_deviation).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fit: Option<soliddraft_kernel_api::scan::ScanFit>,
}

impl ScanFeature {
    /// The hash of the fitted definitions, which its faces are named by.
    pub(crate) fn fit_fingerprint(&self) -> Option<String> {
        let recipe = &self.fit.as_ref()?.recipe;
        Some(sha256_hex(&serde_json::to_vec(recipe).expect("recipe serializes")))
    }
}

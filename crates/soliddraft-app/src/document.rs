//! The document as the interface sees it: the feature tree, the displayed body
//! with its named faces and edges, picking, selection and previews.
//!
//! The part itself lives in [`soliddraft_model::Document`]: the features, the
//! commands with undo and redo, the rebuild, persistent references and part
//! files. This layer turns the panels' commands into model commands, one undo
//! entry each, and mirrors the model's tree after every change in the shape
//! the panels read.

use crate::display_quality::{self, DisplayQuality};
use crate::sketch::{self, Sketch};
use glam::Vec3;
use part_display::PartDisplay;
pub(crate) use part_display::{ReadyDisplay, ready_display, ready_fallback, ready_preview};
// The browser's page meshes the GPU preview of a part its kernel worker rebuilt.
#[cfg(target_arch = "wasm32")]
pub(crate) use part_display::{PreviewTarget, preview_display, preview_target};
use serde::{Deserialize, Serialize};
use soliddraft_document::{ContentHash, DocumentId};
use soliddraft_kernel_api::{
    BodyId, BooleanOp, EdgeId, EdgePolyline, Extrude, FaceId, Kernel, KernelError, Mesh, OpTag, Plane, Point2, Profile,
    SurfaceKind, TessellationParams, Topology,
};
use soliddraft_materials::{Appearance, Shading};
use soliddraft_model as model;
use soliddraft_tessellation::{Projection, Quality, Settings};
use std::collections::HashMap;
use std::sync::Arc;

pub use soliddraft_model::{EdgeRef, FaceRef};

mod part_display;

pub type FeatureId = u64;

pub(crate) fn model_id(id: FeatureId) -> model::FeatureId {
    model::FeatureId(id as u32)
}

pub(crate) fn app_id(id: model::FeatureId) -> FeatureId {
    id.0 as FeatureId
}

/// Built-in profiles: a quick extrude without a sketch.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum ProfileKind {
    Rectangle { width: f64, height: f64 },
    Circle { diameter: f64 },
}

impl ProfileKind {
    pub fn to_kernel(self, plane: Plane) -> Profile {
        match self {
            ProfileKind::Rectangle { width, height } => Profile::rectangle(plane, Point2::new(0.0, 0.0), width, height),
            ProfileKind::Circle { diameter } => Profile::circle(plane, Point2::new(0.0, 0.0), diameter / 2.0),
        }
    }

    pub fn summary(&self) -> String {
        match self {
            ProfileKind::Rectangle { width, height } => format!("Rectangle {} × {}", fmt_mm(*width), fmt_mm(*height)),
            ProfileKind::Circle { diameter } => format!("Circle Ø{}", fmt_mm(*diameter)),
        }
    }

    fn to_model(self) -> model::BuiltinShape {
        match self {
            ProfileKind::Rectangle { width, height } => model::BuiltinShape::Rectangle { width, height },
            ProfileKind::Circle { diameter } => model::BuiltinShape::Circle { diameter },
        }
    }

    fn from_model(shape: model::BuiltinShape) -> Self {
        match shape {
            model::BuiltinShape::Rectangle { width, height } => ProfileKind::Rectangle { width, height },
            model::BuiltinShape::Circle { diameter } => ProfileKind::Circle { diameter },
        }
    }
}

/// The three reference planes. Z is up; Front faces the viewer standing on -Y.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlaneKind {
    Top,
    Front,
    Right,
}

impl PlaneKind {
    pub const ALL: [PlaneKind; 3] = [PlaneKind::Top, PlaneKind::Front, PlaneKind::Right];

    pub fn label(&self) -> &'static str {
        self.to_model().label()
    }

    pub fn to_kernel(self) -> Plane {
        self.to_model().plane()
    }

    pub(crate) fn to_model(self) -> model::DatumPlane {
        match self {
            PlaneKind::Top => model::DatumPlane::Top,
            PlaneKind::Front => model::DatumPlane::Front,
            PlaneKind::Right => model::DatumPlane::Right,
        }
    }

    fn from_model(datum: model::DatumPlane) -> Self {
        match datum {
            model::DatumPlane::Top => PlaneKind::Top,
            model::DatumPlane::Front => PlaneKind::Front,
            model::DatumPlane::Right => PlaneKind::Right,
        }
    }
}

/// The three origin axes. They are fixed and every part has them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AxisKind {
    X,
    Y,
    Z,
}

impl AxisKind {
    pub const ALL: [AxisKind; 3] = [AxisKind::X, AxisKind::Y, AxisKind::Z];

    pub fn label(self) -> &'static str {
        match self {
            AxisKind::X => "X axis",
            AxisKind::Y => "Y axis",
            AxisKind::Z => "Z axis",
        }
    }

    /// The positive direction.
    pub fn direction(self) -> Vec3 {
        match self {
            AxisKind::X => Vec3::X,
            AxisKind::Y => Vec3::Y,
            AxisKind::Z => Vec3::Z,
        }
    }

    pub(crate) fn to_model(self) -> model::view::DatumAxis {
        match self {
            AxisKind::X => model::view::DatumAxis::X,
            AxisKind::Y => model::view::DatumAxis::Y,
            AxisKind::Z => model::view::DatumAxis::Z,
        }
    }
}

/// Something the user shows or hides: a feature, a reference plane or an origin axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewItem {
    Feature(FeatureId),
    Plane(PlaneKind),
    Axis(AxisKind),
    Body(u32),
}

impl ViewItem {
    fn to_model(self) -> model::view::ViewItem {
        match self {
            ViewItem::Feature(id) => model::view::ViewItem::Feature(model_id(id)),
            ViewItem::Plane(plane) => model::view::ViewItem::Plane(plane.to_model()),
            ViewItem::Axis(axis) => model::view::ViewItem::Axis(axis.to_model()),
            ViewItem::Body(key) => model::view::ViewItem::Body(key),
        }
    }
}

/// A fixed reference of every part: the origin, a reference plane or an origin axis.
/// No part file stores one, and none has a pick id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reference {
    Origin,
    Plane(PlaneKind),
    Axis(AxisKind),
}

/// Where a sketch lies: a reference plane or a planar face of the body so far.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum SketchPlane {
    Feature {
        feature: FeatureId,
        #[serde(default)]
        offset: f64,
    },
    Reference {
        plane: PlaneKind,
        /// Signed distance along the datum normal, in millimetres.
        #[serde(default)]
        offset: f64,
    },
    Face {
        face: FaceRef,
    },
    FaceOffset {
        face: FaceRef,
        /// Signed distance along the face normal, in millimetres.
        offset: f64,
    },
    /// A planar face of another component, taken while editing the part in an assembly.
    Context {
        context: Box<model::ContextFace>,
        /// Signed distance along the face normal, in millimetres.
        offset: f64,
    },
}

impl SketchPlane {
    pub fn label(&self) -> String {
        match self {
            SketchPlane::Context { context, offset } if *offset == 0.0 => context.label(),
            SketchPlane::Context { context, offset } => format!("{} (offset {} mm)", context.label(), fmt_mm(*offset)),
            SketchPlane::Feature { offset, .. } => format!("Reference plane (offset {} mm)", fmt_mm(*offset)),
            SketchPlane::Reference { plane, offset } if *offset == 0.0 => plane.label().to_owned(),
            SketchPlane::Reference { plane, offset } => {
                format!("{} (offset {} mm)", plane.label(), fmt_mm(*offset))
            }
            SketchPlane::Face { face } | SketchPlane::FaceOffset { face, .. } => {
                let offset = self.offset();
                let label = if face.label.is_empty() { "Face" } else { &face.label };
                if offset == 0.0 { label.to_owned() } else { format!("{label} (offset {} mm)", fmt_mm(offset)) }
            }
        }
    }

    /// Signed distance from the datum or face plane, in millimetres.
    pub fn offset(&self) -> f64 {
        match self {
            Self::Reference { offset, .. }
            | Self::FaceOffset { offset, .. }
            | Self::Feature { offset, .. }
            | Self::Context { offset, .. } => *offset,
            Self::Face { .. } => 0.0,
        }
    }

    pub(crate) fn to_model(&self) -> model::SketchPlane {
        match self {
            SketchPlane::Feature { feature, offset } => {
                model::SketchPlane::Feature { feature: model_id(*feature), offset: *offset }
            }
            SketchPlane::Reference { plane, offset } => {
                model::SketchPlane::Datum { datum: plane.to_model(), offset: *offset }
            }
            SketchPlane::Face { face } => model::SketchPlane::Face { face: face.clone() },
            SketchPlane::FaceOffset { face, offset } => {
                model::SketchPlane::FaceOffset { face: face.clone(), offset: *offset }
            }
            SketchPlane::Context { context, offset } => {
                model::SketchPlane::Context { context: (**context).clone(), offset: *offset }
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SketchFeature {
    pub plane: SketchPlane,
    pub sketch: Sketch,
}

/// Where an extrude or cut stops.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum EndKind {
    /// At the depth.
    #[default]
    Blind,
    /// Through the whole part; cuts only.
    ThroughAll,
    /// At the first place the sweep crosses the part's boundary.
    UpToNext,
    /// At the first hit on a face, once one is picked.
    UpToFace(Option<FaceRef>),
}

impl EndKind {
    pub fn label(&self) -> &'static str {
        match self {
            EndKind::Blind => "Blind",
            EndKind::ThroughAll => "Through all",
            EndKind::UpToNext => "Up to next",
            EndKind::UpToFace(_) => "Up to face",
        }
    }

    fn to_model(&self, depth: f64) -> model::EndCondition {
        match self {
            EndKind::Blind => model::EndCondition::Blind { depth },
            EndKind::ThroughAll => model::EndCondition::ThroughAll,
            EndKind::UpToNext => model::EndCondition::UpToNext,
            EndKind::UpToFace(Some(face)) => model::EndCondition::UpToFace { face: face.clone() },
            // The editor refuses to commit without a face; keep the depth meanwhile.
            EndKind::UpToFace(None) => model::EndCondition::Blind { depth },
        }
    }

    fn from_model(end: &model::EndCondition) -> (EndKind, Option<f64>) {
        match end {
            model::EndCondition::Blind { depth } => (EndKind::Blind, Some(*depth)),
            model::EndCondition::ThroughAll => (EndKind::ThroughAll, None),
            model::EndCondition::UpToNext => (EndKind::UpToNext, None),
            model::EndCondition::UpToFace { face } => (EndKind::UpToFace(Some(face.clone())), None),
        }
    }
}

/// Where an extrusion or cut starts, as its From choice offers it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum StartKind {
    /// On the sketch plane.
    #[default]
    SketchPlane,
    /// On a reference plane or planar face parallel to the sketch, once one is picked.
    Surface(Option<model::PlaneRef>),
    /// On the plane through a vertex, once one is picked.
    Vertex(Option<model::VertexRef>),
    /// On a plane parallel to the sketch plane, `distance` along the first direction, or
    /// against it when `reverse`.
    Offset { distance: f64, reverse: bool },
}

impl StartKind {
    pub fn label(&self) -> &'static str {
        match self {
            StartKind::SketchPlane => "Sketch plane",
            StartKind::Surface(_) => "Surface/Face/Plane",
            StartKind::Vertex(_) => "Vertex",
            StartKind::Offset { .. } => "Offset",
        }
    }

    /// The model's start, or why the form cannot apply yet.
    pub fn to_model(&self) -> Result<Option<model::ExtrudeStart>, String> {
        match self {
            StartKind::SketchPlane => Ok(None),
            StartKind::Surface(Some(plane)) => Ok(Some(model::ExtrudeStart::Surface { plane: plane.clone() })),
            StartKind::Surface(None) => Err("Pick the face or plane the extrusion starts from".into()),
            StartKind::Vertex(Some(vertex)) => Ok(Some(model::ExtrudeStart::Vertex { vertex: vertex.clone() })),
            StartKind::Vertex(None) => Err("Pick the vertex the extrusion starts from".into()),
            StartKind::Offset { distance, reverse } => {
                Ok(Some(model::ExtrudeStart::Offset { distance: *distance, reverse: *reverse }))
            }
        }
    }

    fn from_model(start: Option<&model::ExtrudeStart>) -> StartKind {
        match start {
            None => StartKind::SketchPlane,
            Some(model::ExtrudeStart::Surface { plane }) => StartKind::Surface(Some(plane.clone())),
            Some(model::ExtrudeStart::Vertex { vertex }) => StartKind::Vertex(Some(vertex.clone())),
            Some(model::ExtrudeStart::Offset { distance, reverse }) => {
                StartKind::Offset { distance: *distance, reverse: *reverse }
            }
        }
    }

    /// True while the start waits for a pick in the viewport.
    pub fn picking(&self) -> bool {
        matches!(self, StartKind::Surface(None) | StartKind::Vertex(None))
    }
}

/// An extrusion's or cut's Direction 2: how far it also goes against the first direction.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Direction2 {
    pub end: EndKind,
    pub depth: f64,
}

impl Default for Direction2 {
    fn default() -> Self {
        Direction2 { end: EndKind::Blind, depth: 10.0 }
    }
}

/// The choices an extrusion and a cut share past their first direction: From,
/// Direction 2, Thin feature and Selected contours.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ExtrudeChoices {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taper: Option<f64>,
    #[serde(default, skip_serializing_if = "is_sketch_plane")]
    pub from: StartKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direction2: Option<Direction2>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thin: Option<model::ThinFeature>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub contours: Vec<model::Contour>,
}

fn is_sketch_plane(start: &StartKind) -> bool {
    *start == StartKind::SketchPlane
}

fn yes() -> bool {
    true
}

fn is_yes(value: &bool) -> bool {
    *value
}

impl ExtrudeChoices {
    /// True when none is set: the extrusion builds as it did before these choices.
    pub fn is_default(&self) -> bool {
        *self == ExtrudeChoices::default()
    }

    /// The model's options, or why the form cannot apply yet.
    pub fn to_model(&self) -> Result<model::ExtrudeOptions, String> {
        let direction2 = match &self.direction2 {
            Some(d) if matches!(d.end, EndKind::UpToFace(None)) => {
                return Err("Pick the face Direction 2 goes up to".into());
            }
            Some(d) => Some(d.end.to_model(d.depth)),
            None => None,
        };
        Ok(model::ExtrudeOptions {
            from: self.from.to_model()?,
            direction2,
            taper: self.taper,
            thin: self.thin,
            contours: self.contours.clone(),
        })
    }

    /// The options as the model reads, with a start still to pick kept as the
    /// sketch plane, as a missing Up to face keeps the depth.
    fn to_model_lenient(&self) -> model::ExtrudeOptions {
        model::ExtrudeOptions {
            from: self.from.to_model().ok().flatten(),
            direction2: self.direction2.as_ref().map(|d| d.end.to_model(d.depth)),
            taper: self.taper,
            thin: self.thin,
            contours: self.contours.clone(),
        }
    }

    fn from_model(options: &model::ExtrudeOptions) -> ExtrudeChoices {
        ExtrudeChoices {
            from: StartKind::from_model(options.from.as_ref()),
            direction2: options.direction2.as_ref().map(|end| {
                let (end, depth) = EndKind::from_model(end);
                Direction2 { end, depth: depth.unwrap_or(10.0) }
            }),
            taper: options.taper,
            thin: options.thin,
            contours: options.contours.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExtrudeParams {
    /// The sketch to extrude; when `None`, the built-in profile on `plane`.
    pub sketch: Option<FeatureId>,
    pub profile: ProfileKind,
    pub plane: PlaneKind,
    pub depth: f64,
    pub flip: bool,
    /// Where it stops; [`EndKind::ThroughAll`] is for cuts.
    #[serde(default)]
    pub end: EndKind,
    /// The Draft option: side faces tapered from where the extrusion starts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft: Option<ExtrudeDraft>,
    /// Merge result: join the body the extrusion grows from. Off starts a new body.
    #[serde(default = "yes", skip_serializing_if = "is_yes")]
    pub merge: bool,
    /// From, Direction 2, Thin feature and Selected contours.
    #[serde(default, skip_serializing_if = "ExtrudeChoices::is_default")]
    pub choices: ExtrudeChoices,
}

impl Default for ExtrudeParams {
    fn default() -> Self {
        Self {
            sketch: None,
            profile: ProfileKind::Rectangle { width: 60.0, height: 40.0 },
            plane: PlaneKind::Top,
            depth: 20.0,
            flip: false,
            end: EndKind::Blind,
            draft: None,
            merge: true,
            choices: ExtrudeChoices::default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CutParams {
    pub sketch: FeatureId,
    pub depth: f64,
    pub through_all: bool,
    /// Cuts go against the sketch normal (into a face) unless flipped.
    pub flip: bool,
    /// Up to next or up to face; overrides `through_all` and `depth` when set.
    #[serde(default)]
    pub up_to: Option<EndKind>,
    /// The Draft option: the cut's walls tapered from where it starts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft: Option<ExtrudeDraft>,
    /// From, Direction 2, Thin feature and Selected contours.
    #[serde(default, skip_serializing_if = "ExtrudeChoices::is_default")]
    pub choices: ExtrudeChoices,
}

impl CutParams {
    pub fn new(sketch: FeatureId) -> Self {
        CutParams {
            sketch,
            depth: 10.0,
            through_all: true,
            flip: false,
            up_to: None,
            draft: None,
            choices: ExtrudeChoices::default(),
        }
    }

    /// Where the cut stops.
    pub fn end(&self) -> EndKind {
        match &self.up_to {
            Some(end) => end.clone(),
            None if self.through_all => EndKind::ThroughAll,
            None => EndKind::Blind,
        }
    }

    /// Sets where the cut stops.
    pub fn set_end(&mut self, end: EndKind) {
        self.through_all = end == EndKind::ThroughAll;
        self.up_to = matches!(end, EndKind::UpToNext | EndKind::UpToFace(_)).then_some(end);
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FilletParams {
    pub edges: Vec<EdgeRef>,
    pub radius: f64,
    #[serde(default, skip_serializing_if = "soliddraft_kernel_api::FilletStyle::is_circular")]
    pub style: soliddraft_kernel_api::FilletStyle,
}

impl FilletParams {
    /// The model's fillet these parameters make.
    pub fn blend(&self) -> model::BlendFeature {
        model::BlendFeature {
            edges: self.edges.clone(),
            size: self.radius,
            other_distance: None,
            fillet_style: self.style,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChamferParams {
    pub edges: Vec<EdgeRef>,
    pub distance: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub other_distance: Option<f64>,
}

impl ChamferParams {
    /// The model's chamfer these parameters make.
    pub fn blend(&self) -> model::BlendFeature {
        model::BlendFeature {
            edges: self.edges.clone(),
            size: self.distance,
            other_distance: self.other_distance,
            fillet_style: Default::default(),
        }
    }
}

/// Which tab is active in the Hole Wizard property panel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum HoleWizardTab {
    /// Hole type, standard, size, fit, end condition, options, tolerances.
    #[default]
    Type,
    /// Placement face and inline editable position sketch.
    Positions,
}

/// Which geometric pick the Hole Wizard is currently awaiting from the viewport.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum HolePickTarget {
    /// Pick a planar target face for Up To Surface / Offset From Surface.
    Surface,
    /// Pick a vertex for Up To Vertex.
    Vertex,
}

/// A target end condition chosen before its target was picked. The panel keeps showing
/// the chosen mode, and OK is refused, until a pick in the viewport resolves it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum UnresolvedEnd {
    UpToVertex,
    UpToSurface,
    OffsetFromSurface { offset: f64, reverse_offset: bool },
}

impl UnresolvedEnd {
    /// The pick that resolves it.
    pub fn pick(self) -> HolePickTarget {
        match self {
            Self::UpToVertex => HolePickTarget::Vertex,
            Self::UpToSurface | Self::OffsetFromSurface { .. } => HolePickTarget::Surface,
        }
    }

    /// Why OK is refused until the target is picked.
    pub fn refusal(self) -> &'static str {
        match self {
            Self::UpToVertex => "pick the vertex Up To Vertex ends at",
            Self::UpToSurface => "pick the face Up To Surface ends at",
            Self::OffsetFromSurface { .. } => "pick the face Offset From Surface is measured from",
        }
    }

    /// The end condition with its picked target face, for the face modes.
    pub fn with_face(self, face: FaceRef) -> Option<model::hole_wizard::HoleEndCondition> {
        match self {
            Self::UpToVertex => None,
            Self::UpToSurface => Some(model::hole_wizard::HoleEndCondition::UpToSurface { face }),
            Self::OffsetFromSurface { offset, reverse_offset } => {
                Some(model::hole_wizard::HoleEndCondition::OffsetFromSurface { face, offset, reverse_offset })
            }
        }
    }
}

/// Inline draft parameters for creating a linear point pattern in the position sketch.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct HoleLinearPatternDraft {
    pub count_x: u32,
    pub spacing_x: f64,
    pub count_y: u32,
    pub spacing_y: f64,
}

impl Default for HoleLinearPatternDraft {
    fn default() -> Self {
        Self { count_x: 2, spacing_x: 20.0, count_y: 2, spacing_y: 20.0 }
    }
}

/// Inline draft parameters for creating a circular bolt-circle pattern in the position sketch.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct HoleCircularPatternDraft {
    pub center_u: f64,
    pub center_v: f64,
    pub radius: f64,
    pub count: u32,
    pub start_angle_deg: f64,
}

impl Default for HoleCircularPatternDraft {
    fn default() -> Self {
        Self { center_u: 0.0, center_v: 0.0, radius: 15.0, count: 4, start_angle_deg: 0.0 }
    }
}

/// A hole's parameters as its editor holds them: the face may not be picked yet.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HoleParams {
    pub face: Option<FaceRef>,
    /// Centres in the face's sketch frame.
    pub points: Vec<sketch::P2>,
    pub diameter: f64,
    pub depth: soliddraft_kernel_api::HoleDepth,
    pub tip: soliddraft_kernel_api::HoleTip,
    pub head: Option<soliddraft_kernel_api::HoleHead>,
    /// A cosmetic thread in the main wall.
    pub thread: Option<model::thread::HoleThread>,
    /// Hole Wizard specification (`None` for legacy quick-bar plain/tapped holes until
    /// any Hole Wizard control is touched).
    pub wizard: Option<model::hole_wizard::HoleWizardSpec>,
    /// Steps and cones at either end, outside the head.
    pub stages: Vec<model::hole_stack::HoleStage>,
    /// Active tab in the Hole Wizard panel.
    pub wizard_tab: HoleWizardTab,
    /// Existing absorbed position sketch id when editing a Hole Wizard feature.
    pub sketch_feature: Option<FeatureId>,
    /// Editable position sketch driving hole centre points (including dimensions,
    /// relations, and linear/circular sketch patterns).
    pub position_sketch: Option<sketch::Sketch>,
    /// Active viewport pick target (surface/vertex end condition), if any.
    pub picking_target: Option<HolePickTarget>,
    /// A target end condition chosen before its target was picked.
    pub unresolved_end: Option<UnresolvedEnd>,
    /// Text field for naming a new favorite preset.
    pub favorite_name: String,
    /// Currently selected callout parameter in the Tolerance/Precision section.
    pub selected_callout_param: model::hole_wizard::CalloutParam,
    /// Show custom sizing override fields in the Hole Specifications section.
    pub show_custom_sizing: bool,
    /// Draft inputs for inline linear point pattern generator.
    pub lin_pat: HoleLinearPatternDraft,
    /// Draft inputs for inline circular point pattern generator.
    pub circ_pat: HoleCircularPatternDraft,
}

impl Default for HoleParams {
    fn default() -> Self {
        HoleParams {
            face: None,
            points: vec![sketch::P2::ZERO],
            diameter: 6.6,
            depth: soliddraft_kernel_api::HoleDepth::Through,
            tip: soliddraft_kernel_api::HoleTip::Cone { angle_deg: 118.0 },
            head: None,
            thread: None,
            wizard: None,
            stages: Vec::new(),
            wizard_tab: HoleWizardTab::Type,
            sketch_feature: None,
            position_sketch: None,
            picking_target: None,
            unresolved_end: None,
            favorite_name: String::new(),
            selected_callout_param: model::hole_wizard::CalloutParam::Diameter,
            show_custom_sizing: false,
            lin_pat: HoleLinearPatternDraft::default(),
            circ_pat: HoleCircularPatternDraft::default(),
        }
    }
}

impl HoleParams {
    /// Initializes `HoleParams` from an existing [`model::HoleFeature`] and optional
    /// absorbed position sketch.
    pub fn from_model(h: &model::HoleFeature, sketch_body: Option<sketch::Sketch>) -> Self {
        let mut params = Self {
            face: Some(h.face.clone()),
            points: h.points.clone(),
            diameter: h.diameter,
            depth: h.specified_depth().unwrap_or(h.depth),
            tip: h.tip,
            head: h.head,
            thread: h.thread.clone(),
            wizard: h.wizard.clone(),
            stages: h.stages.clone(),
            sketch_feature: h.sketch.map(app_id),
            position_sketch: sketch_body,
            show_custom_sizing: h.wizard.as_ref().is_some_and(|w| w.custom_sizing),
            ..Self::default()
        };
        if params.position_sketch.is_some() {
            params.sync_points_from_sketch();
        }
        params
    }

    /// How deep the hole goes, when a depth and not the part or a target ends it.
    pub(crate) fn blind_depth(&self) -> Option<f64> {
        match self.depth {
            soliddraft_kernel_api::HoleDepth::Blind { depth } if self.unresolved_end.is_none() => Some(depth),
            _ => None,
        }
    }

    /// The Hole Wizard specification these values amount to: an ISO hole of the type the
    /// head and thread imply, marked as custom sizing when the values are not that size's
    /// table values. The wizard panel shows it before the person first touches the wizard.
    pub fn derived_wizard(&self) -> model::hole_wizard::HoleWizardSpec {
        let hole_type = if self.thread.is_some() {
            model::hole_wizard::HoleType::StraightTap
        } else if matches!(self.head, Some(soliddraft_kernel_api::HoleHead::Counterbore { .. })) {
            model::hole_wizard::HoleType::Counterbore
        } else if matches!(self.head, Some(soliddraft_kernel_api::HoleHead::Countersink { .. })) {
            model::hole_wizard::HoleType::Countersink
        } else {
            model::hole_wizard::HoleType::Simple
        };
        let mut spec = model::hole_wizard::HoleWizardSpec::new(model::hole_wizard::HoleStandard::Iso, hole_type);
        spec.end_condition = match self.depth {
            soliddraft_kernel_api::HoleDepth::Through => model::hole_wizard::HoleEndCondition::ThroughAll,
            soliddraft_kernel_api::HoleDepth::Blind { depth } => model::hole_wizard::HoleEndCondition::Blind { depth },
        };
        let table = spec.resolve_defaults();
        spec.custom_sizing = table.diameter != self.diameter || table.head != self.head;
        spec
    }

    /// Ensures the Hole Wizard specification is populated, from [`Self::derived_wizard`]
    /// when absent.
    pub fn ensure_wizard(&mut self) -> &mut model::hole_wizard::HoleWizardSpec {
        if self.wizard.is_none() {
            self.wizard = Some(self.derived_wizard());
        }
        self.wizard.as_mut().expect("wizard initialized")
    }

    /// Applies the active wizard table's default dimensions to `diameter`, `head`, `tip`,
    /// `thread`, and `slot_length`.
    pub fn apply_wizard_defaults(&mut self) {
        let Some(wizard) = self.wizard.as_mut() else { return };
        let resolved = wizard.resolve_defaults();
        self.diameter = resolved.diameter;
        self.tip = resolved.tip;
        self.head = resolved.head;
        let prev_len = self.thread.as_ref().and_then(|t| t.length);
        self.thread = resolved.thread.map(|mut t| {
            t.length = prev_len;
            t
        });
        wizard.slot_length = resolved.slot_length;
        wizard.custom_sizing = false;
    }

    /// Restores default table dimensions and clears custom sizing overrides.
    pub fn restore_wizard_defaults(&mut self) {
        self.apply_wizard_defaults();
    }

    /// Ensures an editable position sketch exists, seeded from `self.points`.
    pub fn ensure_position_sketch(&mut self) -> &mut sketch::Sketch {
        if self.position_sketch.is_none() {
            let mut sk = sketch::Sketch::new();
            for p in &self.points {
                sk.add(sketch::EntityKind::Point { p: *p }, false);
            }
            sketch::solve::solve(&mut sk, None, true);
            self.position_sketch = Some(sk);
        }
        self.position_sketch.as_mut().expect("position sketch initialized")
    }

    /// Extracts all non-construction `Point` entities from `position_sketch` into `points`.
    pub fn sync_points_from_sketch(&mut self) {
        let Some(sk) = &self.position_sketch else { return };
        let pts: Vec<sketch::P2> = sk
            .entities
            .iter()
            .filter(|e| e.id != sketch::ORIGIN && !e.construction)
            .filter_map(|e| match e.kind {
                sketch::EntityKind::Point { p } => Some(p),
                _ => None,
            })
            .collect();
        self.points = pts;
    }

    /// Adds a hole point to the position sketch (or `points` when no sketch is active).
    pub fn add_position_point(&mut self, p: sketch::P2) {
        if let Some(sk) = &mut self.position_sketch {
            sk.add(sketch::EntityKind::Point { p }, false);
            sketch::solve::solve(sk, None, true);
            self.sync_points_from_sketch();
        } else {
            self.points.push(p);
        }
    }

    /// Removes the `idx`-th hole point from the position sketch (or `points`).
    pub fn remove_position_point(&mut self, idx: usize) {
        if let Some(sk) = &mut self.position_sketch {
            let ids: Vec<sketch::EntityId> = sk
                .entities
                .iter()
                .filter(|e| e.id != sketch::ORIGIN && !e.construction)
                .filter_map(|e| matches!(e.kind, sketch::EntityKind::Point { .. }).then_some(e.id))
                .collect();
            if ids.len() > 1
                && let Some(&eid) = ids.get(idx)
            {
                sk.remove_entity(eid);
                sketch::solve::solve(sk, None, true);
                self.sync_points_from_sketch();
            }
        } else if self.points.len() > 1 && idx < self.points.len() {
            self.points.remove(idx);
        }
    }

    /// Updates coordinates of the `idx`-th point in the position sketch (or `points`).
    pub fn set_position_point(&mut self, idx: usize, p: sketch::P2) {
        if let Some(sk) = &mut self.position_sketch {
            let ids: Vec<sketch::EntityId> = sk
                .entities
                .iter()
                .filter(|e| e.id != sketch::ORIGIN && !e.construction)
                .filter_map(|e| matches!(e.kind, sketch::EntityKind::Point { .. }).then_some(e.id))
                .collect();
            if let Some(&eid) = ids.get(idx)
                && let Some(ent) = sk.entities.iter_mut().find(|e| e.id == eid)
            {
                ent.kind = sketch::EntityKind::Point { p };
                sketch::solve::solve(
                    sk,
                    Some(sketch::solve::Drag { point: sketch::PointRef::new(eid, 0), to: p }),
                    true,
                );
                self.sync_points_from_sketch();
            }
        } else if let Some(slot) = self.points.get_mut(idx) {
            *slot = p;
        }
    }

    /// Generates an editable linear point pattern inside the position sketch, anchored on
    /// the last point (or `(0, 0)`).
    pub fn apply_linear_point_pattern(&mut self) -> Result<(), String> {
        let draft = self.lin_pat;
        if draft.count_x == 0 || draft.count_y == 0 || draft.count_x.saturating_mul(draft.count_y) < 2 {
            return Err("Linear pattern needs at least 2 points".into());
        }
        let sk = self.ensure_position_sketch();
        let seed_id = sk
            .entities
            .iter()
            .rev()
            .find(|e| e.id != sketch::ORIGIN && !e.construction && matches!(e.kind, sketch::EntityKind::Point { .. }))
            .map(|e| e.id)
            .unwrap_or_else(|| sk.add(sketch::EntityKind::Point { p: sketch::P2::ZERO }, false));
        let second = (draft.count_y > 1).then_some(sketch::tools::PatternDirection {
            step: sketch::P2::new(0.0, draft.spacing_y),
            count: draft.count_y,
        });
        sk.apply_operation(&sketch::tools::Operation::Pattern {
            entities: vec![seed_id],
            spec: sketch::tools::PatternSpec::Linear {
                step: sketch::P2::new(draft.spacing_x, 0.0),
                count: draft.count_x,
                second,
            },
            skipped: vec![],
        })
        .map_err(|e| e.to_string())?;
        sketch::solve::solve(sk, None, true);
        self.sync_points_from_sketch();
        Ok(())
    }

    /// Generates an editable circular bolt-circle point pattern inside the position sketch.
    pub fn apply_circular_point_pattern(&mut self) -> Result<(), String> {
        let draft = self.circ_pat;
        if draft.count < 2 || !(draft.radius.is_finite() && draft.radius > 0.0) {
            return Err("Circular pattern needs a positive radius and at least 2 holes".into());
        }
        let sk = self.ensure_position_sketch();
        let center = sketch::P2::new(draft.center_u, draft.center_v);
        let rad = draft.start_angle_deg.to_radians();
        let first = sketch::P2::new(center.u + draft.radius * rad.cos(), center.v + draft.radius * rad.sin());
        let seed_id = sk.add(sketch::EntityKind::Point { p: first }, false);
        sk.apply_operation(&sketch::tools::Operation::Pattern {
            entities: vec![seed_id],
            spec: sketch::tools::PatternSpec::Circular {
                center,
                angle_degrees: 360.0,
                count: draft.count,
                total_angle: true,
            },
            skipped: vec![],
        })
        .map_err(|e| e.to_string())?;
        sketch::solve::solve(sk, None, true);
        self.sync_points_from_sketch();
        Ok(())
    }

    /// Applies a saved [`model::hole_wizard::HoleFavorite`] preset.
    pub fn apply_favorite(&mut self, fav: &model::hole_wizard::HoleFavorite) {
        self.wizard = Some(fav.spec.clone());
        self.depth = fav.spec.legacy_depth();
        self.apply_wizard_defaults();
        if fav.spec.custom_sizing {
            if let Some(d) = fav.custom_diameter {
                self.diameter = d;
            }
            if let Some(h) = fav.custom_head {
                self.head = Some(h);
            }
            if let Some(t) = fav.custom_tip {
                self.tip = t;
            }
            if let Some(th) = &fav.custom_thread {
                self.thread = Some(th.clone());
            }
            if let Some(w) = self.wizard.as_mut() {
                w.custom_sizing = true;
            }
            self.show_custom_sizing = true;
        }
    }

    /// Captures the current Hole Wizard setup as a named [`model::hole_wizard::HoleFavorite`].
    pub fn to_favorite(&mut self, name: String) -> model::hole_wizard::HoleFavorite {
        let spec = self.ensure_wizard().clone();
        model::hole_wizard::HoleFavorite {
            name,
            custom_diameter: spec.custom_sizing.then_some(self.diameter),
            custom_head: if spec.custom_sizing { self.head } else { None },
            custom_tip: spec.custom_sizing.then_some(self.tip),
            custom_thread: if spec.custom_sizing { self.thread.clone() } else { None },
            spec,
        }
    }

    /// Builds a model [`model::HoleFeature`] for preview (inline points without needing
    /// an uncommitted sketch feature in the forked preview document).
    pub fn to_preview_model(&self) -> Result<model::HoleFeature, String> {
        if let Some(end) = self.unresolved_end {
            return Err(end.refusal().to_owned());
        }
        let points = if let Some(sk) = &self.position_sketch {
            sk.entities
                .iter()
                .filter(|e| e.id != sketch::ORIGIN && !e.construction)
                .filter_map(|e| match e.kind {
                    sketch::EntityKind::Point { p } => Some(p),
                    _ => None,
                })
                .collect()
        } else {
            self.points.clone()
        };
        let depth = self.wizard.as_ref().map_or(self.depth, |w| w.legacy_depth());
        let hole = model::HoleFeature {
            face: self.face.clone().ok_or("pick the face the holes start on")?,
            points,
            diameter: self.diameter,
            depth,
            tip: self.tip,
            head: self.head,
            thread: self.thread.clone(),
            sketch: None,
            wizard: self.wizard.clone(),
            stages: self.stages.clone(),
        };
        match hole.thread_problem() {
            Some(problem) => Err(problem),
            None => Ok(hole),
        }
    }

    pub fn to_model(&self) -> Result<model::HoleFeature, String> {
        let mut hole = self.to_preview_model()?;
        hole.sketch = self.sketch_feature.map(model_id);
        Ok(hole)
    }

    /// The positions that do not start on the face the holes start on, by index.
    pub(crate) fn positions_off_face(&self, doc: &Document) -> Vec<usize> {
        let Ok(hole) = self.to_preview_model() else { return Vec::new() };
        let head = match hole.head {
            Some(
                soliddraft_kernel_api::HoleHead::Counterbore { diameter, .. }
                | soliddraft_kernel_api::HoleHead::Countersink { diameter, .. },
            ) => diameter,
            None => 0.0,
        };
        let stages = hole.stages.iter().map(|s| s.shape.diameter());
        let slot = self
            .wizard
            .as_ref()
            .filter(|w| w.hole_type.is_slot())
            .map_or(0.0, |w| w.slot_length.unwrap_or_else(|| w.size_row().default_slot_length_mm()));
        let reach = stages.fold(hole.diameter.max(head), f64::max) + slot;
        doc.model().hole_positions_off_face(&hole.face, &hole.points, reach)
    }

    /// Taps the holes with `thread`, or makes them plain, and drills them with the
    /// thread's tap drill.
    pub fn set_thread(&mut self, thread: Option<model::thread::HoleThread>) {
        if let Some(thread) = &thread {
            self.diameter = thread.tap_drill();
        }
        self.thread = thread;
    }
}

/// A draft's parameters as its editor holds them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DraftParams {
    pub faces: Vec<FaceRef>,
    pub neutral: model::PlaneRef,
    /// None pulls along the neutral plane's normal.
    pub pull: Option<model::PullRef>,
    pub angle: f64,
    pub reverse: bool,
    /// The next face click sets the neutral plane instead of adding a face.
    pub picking_neutral: bool,
    /// The next face click sets the pull direction instead of adding a face.
    pub picking_pull: bool,
}

impl Default for DraftParams {
    fn default() -> Self {
        DraftParams {
            faces: Vec::new(),
            neutral: model::PlaneRef::Datum { datum: model::DatumPlane::Top, offset: 0.0 },
            pull: None,
            angle: 3.0,
            reverse: false,
            picking_neutral: false,
            picking_pull: false,
        }
    }
}

impl DraftParams {
    pub fn to_model(&self) -> model::DraftFeature {
        model::DraftFeature {
            faces: self.faces.clone(),
            neutral: self.neutral.clone(),
            pull: self.pull.clone(),
            angle: self.angle,
            reverse: self.reverse,
            of: None,
        }
    }

    /// The editor for a saved draft.
    pub fn of(d: &model::DraftFeature) -> Self {
        DraftParams {
            faces: d.faces.clone(),
            neutral: d.neutral.clone(),
            pull: d.pull.clone(),
            angle: d.angle,
            reverse: d.reverse,
            picking_neutral: false,
            picking_pull: false,
        }
    }
}

/// Whether a draft angle below zero tapers an extrusion's sides inward, towards its
/// profile's inside, as it grows. Pinned by `the_draft_option_tapers_inward_or_outward`.
const DRAFT_INWARD_NEGATIVE: bool = false;

/// The Draft option of an extrusion or cut, as SOLIDWORKS offers it in the extrude form:
/// the side faces taper by `angle` degrees from where it starts, inward unless
/// `outward`. It is built as a draft feature linked to the extrusion.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExtrudeDraft {
    pub angle: f64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub outward: bool,
}

impl Default for ExtrudeDraft {
    fn default() -> Self {
        ExtrudeDraft { angle: 3.0, outward: false }
    }
}

/// True for a feature that makes or changes a solid: not a sketch or a reference plane.
fn makes_solid(kind: &model::FeatureKind) -> bool {
    !matches!(kind, model::FeatureKind::Sketch(_)) && !kind.is_plane()
}

/// A plane's label for people.
pub fn plane_ref_label(plane: &model::PlaneRef) -> String {
    match plane {
        model::PlaneRef::Feature { .. } => "Reference plane".into(),
        model::PlaneRef::Datum { datum, offset } if *offset == 0.0 => datum.label().to_owned(),
        model::PlaneRef::Datum { datum, offset } => format!("{} + {} mm", datum.label(), fmt_mm(*offset)),
        model::PlaneRef::Face { face } if face.label.is_empty() => "Face".to_owned(),
        model::PlaneRef::Face { face } => face.label.clone(),
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum FeatureKind {
    Combine {
        operation: soliddraft_kernel_api::BooleanOp,
        tool: u32,
    },
    ReferencePlane(model::SketchPlane),
    /// The parting plane of a moulded part, with its draft and wall.
    Parting(model::plastic::PartingFeature),
    /// A rib, boss, lip or snap hook.
    Plastic(crate::plastic::Plastic),
    Sketch(SketchFeature),
    Extrude(ExtrudeParams),
    Revolve(model::RevolveFeature),
    Sweep(model::SweepFeature),
    Loft(model::LoftFeature),
    Cut(CutParams),
    Fillet(FilletParams),
    Chamfer(ChamferParams),
    Hole(model::HoleFeature),
    Thread(model::ShaftThread),
    Slot(model::slot::SlotFeature),
    BaseFlange(model::sheet_metal::BaseFlangeFeature),
    EdgeFlange(model::sheet_metal::EdgeFlangeFeature),
    Pattern(model::PatternFeature),
    Mirror(model::MirrorFeature),
    Draft(model::DraftFeature),
    DirectFace(model::DirectFaceFeature),
    Shell(model::ShellFeature),
    Shape(soliddraft_model::ShapeEdit),
    Offset(model::OffsetFeature),
    Thicken(model::ThickenFeature),
    Wrap(model::WrapFeature),
    ImportStep(model::ImportStepFeature),
    Scan(model::ScanFeature),
    Lattice(model::LatticeFeature),
    Gyroid(model::GyroidFeature),
    Form(model::FormFeature),
}

impl FeatureKind {
    pub fn prefix(&self) -> &'static str {
        match self {
            FeatureKind::Combine { .. } => "Combine",
            FeatureKind::ReferencePlane(_) => "Plane",
            FeatureKind::Parting(_) => "Parting-Plane",
            FeatureKind::Plastic(part) => part.to_model().base_name(),
            FeatureKind::Sketch(_) => "Sketch",
            FeatureKind::Extrude(_) => "Boss-Extrude",
            FeatureKind::Revolve(r) if !r.operation.is_boss() => "Cut-Revolve",
            FeatureKind::Revolve(_) => "Revolve",
            FeatureKind::Sweep(_) => "Sweep",
            FeatureKind::Loft(_) => "Loft",
            FeatureKind::Cut(_) => "Cut-Extrude",
            FeatureKind::Fillet(_) => "Fillet",
            FeatureKind::Chamfer(_) => "Chamfer",
            FeatureKind::Hole(_) => "Hole",
            FeatureKind::Thread(_) => "Thread",
            FeatureKind::Slot(_) => "Slot",
            FeatureKind::BaseFlange(_) => "Base-Flange",
            FeatureKind::EdgeFlange(_) => "Edge-Flange",
            FeatureKind::Pattern(p) => match p.layout {
                model::PatternSpec::Linear { .. } => "LPattern",
                model::PatternSpec::Circular { .. } => "CirPattern",
            },
            FeatureKind::Mirror(_) => "Mirror",
            FeatureKind::Draft(_) => "Draft",
            FeatureKind::DirectFace(d) => d.edit.name(),
            FeatureKind::Shell(_) => "Shell",
            FeatureKind::Shape(edit) => edit.label(),
            FeatureKind::Offset(_) => "Offset",
            FeatureKind::Thicken(_) => "Thicken",
            FeatureKind::Wrap(_) => "Wrap",
            FeatureKind::ImportStep(_) => "Import",
            FeatureKind::Scan(_) => "Scan",
            FeatureKind::Lattice(_) => "Lattice",
            FeatureKind::Gyroid(_) => "Gyroid",
            FeatureKind::Form(_) => "Form",
        }
    }

    /// Whether the feature is a plane others can lie on.
    pub fn is_plane(&self) -> bool {
        matches!(self, FeatureKind::ReferencePlane(_) | FeatureKind::Parting(_))
    }

    /// The kind in lower case, for menu labels: "hole", "linear pattern".
    pub fn noun(&self) -> &'static str {
        match self {
            FeatureKind::Combine { .. } => "combine",
            FeatureKind::ReferencePlane(_) => "reference plane",
            FeatureKind::Parting(_) => "parting plane",
            FeatureKind::Plastic(part) => part.kind().noun(),
            FeatureKind::Sketch(_) => "sketch",
            FeatureKind::Extrude(_) => "extrude",
            FeatureKind::Revolve(_) => "revolve",
            FeatureKind::Sweep(_) => "sweep",
            FeatureKind::Loft(_) => "loft",
            FeatureKind::Cut(_) => "cut",
            FeatureKind::Fillet(_) => "fillet",
            FeatureKind::Chamfer(_) => "chamfer",
            FeatureKind::Hole(_) => "hole",
            FeatureKind::Thread(_) => "thread",
            FeatureKind::Slot(_) => "slot",
            FeatureKind::BaseFlange(_) => "base flange",
            FeatureKind::EdgeFlange(_) => "edge flange",
            FeatureKind::Pattern(p) => match p.layout {
                model::PatternSpec::Linear { .. } => "linear pattern",
                model::PatternSpec::Circular { .. } => "circular pattern",
            },
            FeatureKind::Mirror(_) => "mirror",
            FeatureKind::Draft(_) => "draft",
            FeatureKind::DirectFace(_) => "direct_face",
            FeatureKind::Shell(_) => "shell",
            FeatureKind::Shape(soliddraft_kernel_api::ShapeEdit::ExtendSurface { .. }) => "extend surface",
            FeatureKind::Shape(edit) => edit.kind().name(),
            FeatureKind::Offset(_) => "offset",
            FeatureKind::Thicken(_) => "thicken",
            FeatureKind::Wrap(_) => "wrap",
            FeatureKind::ImportStep(_) => "import",
            FeatureKind::Scan(_) => "scan",
            FeatureKind::Lattice(_) => "lattice",
            FeatureKind::Gyroid(_) => "gyroid",
            FeatureKind::Form(_) => "form",
        }
    }

    /// The sketch this feature consumes, if any.
    pub fn sketch(&self) -> Option<FeatureId> {
        match self {
            FeatureKind::Extrude(p) => p.sketch,
            FeatureKind::Revolve(r) => Some(app_id(r.sketch)),
            FeatureKind::Sweep(s) => Some(app_id(s.sketch)),
            FeatureKind::Wrap(w) => Some(app_id(w.sketch)),
            FeatureKind::BaseFlange(b) => Some(app_id(b.sketch)),
            FeatureKind::Cut(p) => Some(p.sketch),
            FeatureKind::Hole(h) => h.sketch.map(app_id),
            _ => None,
        }
    }

    /// The model's definition of the feature. A sketch's plane comes from the
    /// panels; a sketch is stored as the panels solved it.
    pub(crate) fn to_model(&self) -> model::FeatureKind {
        match self {
            FeatureKind::ReferencePlane(p) => model::FeatureKind::ReferencePlane(p.clone()),
            FeatureKind::Parting(p) => model::FeatureKind::Parting(p.clone()),
            FeatureKind::Plastic(part) => part.to_model(),
            FeatureKind::Sketch(s) => {
                model::FeatureKind::Sketch(model::SketchFeature { plane: s.plane.to_model(), sketch: s.sketch.clone() })
            }
            FeatureKind::Extrude(p) => model::FeatureKind::Extrude(model::ExtrudeFeature {
                profile: match p.sketch {
                    Some(id) => model::ProfileSource::Sketch { feature: model_id(id) },
                    None => model::ProfileSource::Shape { datum: p.plane.to_model(), shape: p.profile.to_model() },
                },
                operation: model::ExtrudeOp::Boss,
                end: p.end.to_model(p.depth),
                reverse: p.flip,
                options: p.choices.to_model_lenient(),
            }),
            FeatureKind::Cut(p) => model::FeatureKind::Extrude(model::ExtrudeFeature {
                profile: model::ProfileSource::Sketch { feature: model_id(p.sketch) },
                operation: model::ExtrudeOp::Cut,
                end: p.end().to_model(p.depth),
                // The model sweeps along the sketch normal; a cut goes into the face.
                reverse: !p.flip,
                options: p.choices.to_model_lenient(),
            }),
            FeatureKind::Fillet(p) => model::FeatureKind::Fillet(p.blend()),
            FeatureKind::Chamfer(p) => model::FeatureKind::Chamfer(p.blend()),
            FeatureKind::Revolve(r) => model::FeatureKind::Revolve(r.clone()),
            FeatureKind::Sweep(s) => model::FeatureKind::Sweep(s.clone()),
            FeatureKind::Loft(l) => model::FeatureKind::Loft(l.clone()),
            FeatureKind::Hole(h) => model::FeatureKind::Hole(h.clone()),
            FeatureKind::Thread(t) => model::FeatureKind::Thread(t.clone()),
            FeatureKind::Slot(s) => model::FeatureKind::Slot(s.clone()),
            FeatureKind::BaseFlange(b) => model::FeatureKind::BaseFlange(b.clone()),
            FeatureKind::EdgeFlange(e) => model::FeatureKind::EdgeFlange(e.clone()),
            FeatureKind::Pattern(p) => model::FeatureKind::Pattern(p.clone()),
            FeatureKind::Mirror(m) => model::FeatureKind::Mirror(m.clone()),
            FeatureKind::Draft(d) => model::FeatureKind::Draft(d.clone()),
            FeatureKind::DirectFace(d) => model::FeatureKind::DirectFace(d.clone()),
            FeatureKind::Shell(s) => model::FeatureKind::Shell(s.clone()),
            FeatureKind::Shape(edit) => model::FeatureKind::Shape(edit.clone()),
            FeatureKind::Offset(s) => model::FeatureKind::Offset(s.clone()),
            FeatureKind::Thicken(s) => model::FeatureKind::Thicken(s.clone()),
            FeatureKind::Wrap(w) => model::FeatureKind::Wrap(w.clone()),
            FeatureKind::Combine { operation, tool } => {
                model::FeatureKind::Combine { operation: *operation, tool: *tool }
            }
            FeatureKind::ImportStep(i) => model::FeatureKind::ImportStep(i.clone()),
            FeatureKind::Scan(s) => model::FeatureKind::Scan(s.clone()),
            FeatureKind::Lattice(l) => model::FeatureKind::Lattice(l.clone()),
            FeatureKind::Gyroid(g) => model::FeatureKind::Gyroid(g.clone()),
            FeatureKind::Form(f) => model::FeatureKind::Form(f.clone()),
        }
    }

    pub(crate) fn from_model(kind: &model::FeatureKind) -> Self {
        match kind {
            model::FeatureKind::ReferencePlane(p) => FeatureKind::ReferencePlane(p.clone()),
            model::FeatureKind::Parting(p) => FeatureKind::Parting(p.clone()),
            model::FeatureKind::Rib(r) => FeatureKind::Plastic(crate::plastic::Plastic::Rib(r.clone())),
            model::FeatureKind::Boss(b) => FeatureKind::Plastic(crate::plastic::Plastic::Boss(b.clone())),
            model::FeatureKind::Lip(l) => FeatureKind::Plastic(crate::plastic::Plastic::Lip(l.clone())),
            model::FeatureKind::Snap(s) => FeatureKind::Plastic(crate::plastic::Plastic::Snap(s.clone())),
            model::FeatureKind::Sketch(s) => {
                let plane = match &s.plane {
                    model::SketchPlane::Feature { feature, offset } => {
                        SketchPlane::Feature { feature: app_id(*feature), offset: *offset }
                    }
                    model::SketchPlane::Datum { datum, offset } => {
                        SketchPlane::Reference { plane: PlaneKind::from_model(*datum), offset: *offset }
                    }
                    model::SketchPlane::Face { face } => SketchPlane::Face { face: face.clone() },
                    model::SketchPlane::FaceOffset { face, offset } => {
                        SketchPlane::FaceOffset { face: face.clone(), offset: *offset }
                    }
                    model::SketchPlane::Context { context, offset } => {
                        SketchPlane::Context { context: Box::new(context.clone()), offset: *offset }
                    }
                };
                let mut sketch = s.sketch.clone();
                if sketch.status == sketch::SolveStatus::Empty {
                    // Solve states are not saved; a sketch read from a file gets its back.
                    sketch.normalise();
                    sketch::solve::solve(&mut sketch, None, true);
                }
                FeatureKind::Sketch(SketchFeature { plane, sketch })
            }
            model::FeatureKind::Revolve(r) => FeatureKind::Revolve(r.clone()),
            model::FeatureKind::Sweep(s) => FeatureKind::Sweep(s.clone()),
            model::FeatureKind::Loft(l) => FeatureKind::Loft(l.clone()),
            model::FeatureKind::Extrude(e) => {
                let (end, depth) = EndKind::from_model(&e.end);
                let depth = depth.unwrap_or(10.0);
                match (e.operation, &e.profile) {
                    (model::ExtrudeOp::Cut, profile) => {
                        let mut cut = CutParams {
                            sketch: match profile {
                                model::ProfileSource::Sketch { feature } => app_id(*feature),
                                model::ProfileSource::Shape { .. } => 0,
                            },
                            depth,
                            through_all: false,
                            flip: !e.reverse,
                            up_to: None,
                            draft: None,
                            choices: ExtrudeChoices::from_model(&e.options),
                        };
                        cut.set_end(end);
                        FeatureKind::Cut(cut)
                    }
                    (model::ExtrudeOp::Boss, model::ProfileSource::Sketch { feature }) => {
                        FeatureKind::Extrude(ExtrudeParams {
                            sketch: Some(app_id(*feature)),
                            depth,
                            flip: e.reverse,
                            end,
                            choices: ExtrudeChoices::from_model(&e.options),
                            ..Default::default()
                        })
                    }
                    (model::ExtrudeOp::Boss, model::ProfileSource::Shape { datum, shape }) => {
                        FeatureKind::Extrude(ExtrudeParams {
                            sketch: None,
                            profile: ProfileKind::from_model(*shape),
                            plane: PlaneKind::from_model(*datum),
                            depth,
                            flip: e.reverse,
                            end,
                            draft: None,
                            merge: true,
                            choices: ExtrudeChoices::from_model(&e.options),
                        })
                    }
                }
            }
            model::FeatureKind::Fillet(b) => {
                FeatureKind::Fillet(FilletParams { edges: b.edges.clone(), radius: b.size, style: b.fillet_style })
            }
            model::FeatureKind::Chamfer(b) => FeatureKind::Chamfer(ChamferParams {
                edges: b.edges.clone(),
                distance: b.size,
                other_distance: b.other_distance,
            }),
            model::FeatureKind::Hole(h) => FeatureKind::Hole(h.clone()),
            model::FeatureKind::Thread(t) => FeatureKind::Thread(t.clone()),
            model::FeatureKind::Slot(s) => FeatureKind::Slot(s.clone()),
            model::FeatureKind::BaseFlange(b) => FeatureKind::BaseFlange(b.clone()),
            model::FeatureKind::EdgeFlange(e) => FeatureKind::EdgeFlange(e.clone()),
            model::FeatureKind::Pattern(p) => FeatureKind::Pattern(p.clone()),
            model::FeatureKind::Mirror(m) => FeatureKind::Mirror(m.clone()),
            model::FeatureKind::Draft(d) => FeatureKind::Draft(d.clone()),
            model::FeatureKind::DirectFace(d) => FeatureKind::DirectFace(d.clone()),
            model::FeatureKind::Shell(s) => FeatureKind::Shell(s.clone()),
            model::FeatureKind::Shape(edit) => FeatureKind::Shape(edit.clone()),
            model::FeatureKind::Offset(s) => FeatureKind::Offset(s.clone()),
            model::FeatureKind::Thicken(s) => FeatureKind::Thicken(s.clone()),
            model::FeatureKind::Wrap(w) => FeatureKind::Wrap(w.clone()),
            model::FeatureKind::Combine { operation, tool } => {
                FeatureKind::Combine { operation: *operation, tool: *tool }
            }
            model::FeatureKind::ImportStep(i) => FeatureKind::ImportStep(i.clone()),
            model::FeatureKind::Scan(s) => FeatureKind::Scan(s.clone()),
            model::FeatureKind::Lattice(l) => FeatureKind::Lattice(l.clone()),
            model::FeatureKind::Gyroid(g) => FeatureKind::Gyroid(g.clone()),
            model::FeatureKind::Form(f) => FeatureKind::Form(f.clone()),
        }
    }
}

/// Whether a reference names a plane, face or edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RefKind {
    Plane,
    /// A planar face.
    Face,
    /// A face of any shape: an extrusion starts or stops on a curved one too.
    AnyFace,
    Edge,
}

/// A replacement reference collected by the repair editor.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum EntityRef {
    Plane { plane: model::SketchPlane, label: String },
    Face(FaceRef),
    Edge(EdgeRef),
}

impl EntityRef {
    pub fn label(&self) -> &str {
        match self {
            EntityRef::Plane { label, .. } => label,
            EntityRef::Face(f) => &f.label,
            EntityRef::Edge(e) => &e.label,
        }
    }

    pub fn kind(&self) -> RefKind {
        match self {
            EntityRef::Plane { .. } => RefKind::Plane,
            EntityRef::Face(_) => RefKind::Face,
            EntityRef::Edge(_) => RefKind::Edge,
        }
    }
}

/// A reference the rebuild could not resolve.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RepairItem {
    /// Index into the feature's references: 0 for a sketch plane, the edge's
    /// position for a fillet or chamfer.
    pub index: usize,
    pub kind: RefKind,
    pub label: String,
}

pub const WITHIN_BOUND_LABEL: &str = "Answered within a stated bound";

/// An answer against a kept definition and a rule whose limit was set before evaluation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "AnswerBoundFields")]
pub struct AnswerBound {
    rule: String,
    kept_definition: String,
    measured_bound: f64,
    allowed_bound: f64,
    unit: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    display: Option<soliddraft_kernel_api::DisplayBound>,
}

#[derive(Deserialize)]
struct AnswerBoundFields {
    rule: String,
    kept_definition: String,
    measured_bound: f64,
    allowed_bound: f64,
    unit: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    display: Option<soliddraft_kernel_api::DisplayBound>,
}

impl TryFrom<AnswerBoundFields> for AnswerBound {
    type Error = String;
    fn try_from(value: AnswerBoundFields) -> Result<Self, Self::Error> {
        let mut answer =
            Self::new(value.rule, value.kept_definition, value.measured_bound, value.allowed_bound, value.unit)?;
        if let Some(display) = value.display {
            display.validate()?;
            if display.rule != answer.rule
                || display.definition != answer.kept_definition
                || display.measured_mm != answer.measured_bound
                || display.level_mm != answer.allowed_bound
                || answer.unit != "mm"
            {
                return Err("The display bound must match its native measurement record".into());
            }
            answer.display = Some(display);
        }
        Ok(answer)
    }
}

impl AnswerBound {
    pub fn new(
        rule: String,
        kept_definition: String,
        measured_bound: f64,
        allowed_bound: f64,
        unit: String,
    ) -> Result<Self, String> {
        if rule.trim().is_empty() || kept_definition.trim().is_empty() || unit.trim().is_empty() {
            return Err("A bounded answer needs its rule, kept definition and unit".into());
        }
        if !measured_bound.is_finite()
            || !allowed_bound.is_finite()
            || measured_bound < 0.0
            || allowed_bound < 0.0
            || measured_bound > allowed_bound
        {
            return Err("The measured bound must be finite, nonnegative and within the rule's limit".into());
        }
        Ok(Self { rule, kept_definition, measured_bound, allowed_bound, unit, display: None })
    }

    fn from_display(display: soliddraft_kernel_api::DisplayBound) -> Result<Self, String> {
        display.validate()?;
        let mut answer = Self::new(
            display.rule.clone(),
            display.definition.clone(),
            display.measured_mm,
            display.level_mm,
            "mm".into(),
        )?;
        answer.display = Some(display);
        Ok(answer)
    }

    pub fn summary(&self) -> String {
        format!("≤ {} {}", self.measured_bound, self.unit)
    }

    pub fn description(&self) -> String {
        if let Some(display) = &self.display {
            return format!(
                "Kind: {}\nMeasured bound: {} mm\nRule limit: {} mm\nMeasurement: {}",
                display.kind, display.measured_mm, display.level_mm, display.method
            );
        }
        format!(
            "Measured bound: {} {}\nRule limit: {} {}\nRule: {}\nKept definition: {}",
            self.measured_bound, self.unit, self.allowed_bound, self.unit, self.rule, self.kept_definition
        )
    }
}

#[derive(Clone, Default)]
struct FeatureBounds {
    model: Option<AnswerBound>,
    display: Option<AnswerBound>,
}

impl FeatureBounds {
    fn visible(&self) -> Option<&AnswerBound> {
        self.model.as_ref().or(self.display.as_ref())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum FeatureStatus {
    Ok,
    /// Authored definitions await the scoped proof; no prior body certifies them.
    Pending,
    AnsweredWithinBound(AnswerBound),
    Error(String),
    /// Some reference no longer resolves; the feature was skipped.
    NeedsRepair(Vec<RepairItem>),
    /// Suppressed, or past the rollback bar: not built.
    Inactive,
}

/// A face of the displayed body with the name the interface shows for it.
#[derive(Clone, Debug, PartialEq)]
pub struct NamedFace {
    pub id: FaceId,
    /// The body it is on.
    pub body: BodyId,
    pub feature: FeatureId,
    pub label: String,
    pub surface: SurfaceKind,
    pub accuracy: soliddraft_kernel_api::FaceAccuracy,
    /// Immutable entity name in the imported source, when present.
    pub imported_key: Option<String>,
    pub area: f64,
    pub centroid: Vec3,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NamedEdge {
    pub id: EdgeId,
    pub feature: FeatureId,
    pub label: String,
    pub length: f64,
    pub midpoint: Vec3,
}

/// One row of the feature tree, mirrored from the model after every change.
#[derive(Clone, Debug)]
pub struct Feature {
    pub body_key: u32,
    pub id: FeatureId,
    pub name: String,
    pub kind: FeatureKind,
    pub status: FeatureStatus,
    pub suppressed: bool,
    /// The body after this feature, when it was built.
    pub body: Option<BodyId>,
    /// The resolved plane of a sketch or reference plane feature.
    pub plane: Option<Plane>,
    /// Who created the feature: the user through the ribbon or the assistant.
    pub via_assistant: bool,
}

/// A feature's summary with its Draft option, such as "25 mm · 3° draft".
fn with_draft(summary: String, draft: Option<ExtrudeDraft>) -> String {
    match draft {
        Some(d) => format!("{summary} · {}° draft{}", fmt_mm(d.angle), if d.outward { " out" } else { "" }),
        None => summary,
    }
}

impl Feature {
    pub fn summary(&self) -> String {
        if let FeatureStatus::AnsweredWithinBound(bound) = &self.status {
            return bound.summary();
        }
        match &self.kind {
            FeatureKind::Combine { operation, tool } => {
                format!("{} with Body {}", crate::multibody::operation_name(*operation), tool + 1)
            }
            FeatureKind::ReferencePlane(p) => format!("offset {} mm", fmt_mm(p.offset())),
            FeatureKind::Parting(p) => crate::plastic::parting_summary(p),
            FeatureKind::Plastic(part) => part.summary(),
            FeatureKind::Sketch(s) => {
                let n = s.sketch.drawn().count();
                match s.sketch.status {
                    sketch::SolveStatus::Empty => "empty".to_owned(),
                    _ => format!("{n} entit{}", if n == 1 { "y" } else { "ies" }),
                }
            }
            FeatureKind::Extrude(p) => with_draft(
                match p.end {
                    EndKind::Blind => format!("{} mm", fmt_mm(p.depth)),
                    ref end => end.label().to_lowercase(),
                },
                p.draft,
            ),
            FeatureKind::Cut(p) => with_draft(
                match p.end() {
                    EndKind::Blind => format!("{} mm", fmt_mm(p.depth)),
                    end => end.label().to_lowercase(),
                },
                p.draft,
            ),
            FeatureKind::Revolve(r) => format!("{}°", fmt_mm(r.angle_deg)),
            FeatureKind::Thread(t) => crate::shaft_thread::text(&t.thread),
            FeatureKind::Sweep(s) => match &s.path.offset {
                Some(offset) => format!("{} mm, offset {} mm", fmt_mm(s.path.length()), fmt_mm(offset.distance)),
                None => format!("{} mm", fmt_mm(s.path.length())),
            },
            FeatureKind::Loft(l) => format!(
                "{} profiles, {}",
                l.profiles.len(),
                match l.shape {
                    soliddraft_kernel_api::LoftShape::Ruled => "ruled",
                    soliddraft_kernel_api::LoftShape::Smooth => "smooth",
                }
            ),
            FeatureKind::Fillet(f) => format!("R{}", fmt_mm(f.radius)),
            FeatureKind::Chamfer(c) => match c.other_distance {
                Some(other) => format!("{} × {} mm", fmt_mm(c.distance), fmt_mm(other)),
                None => format!("{} mm", fmt_mm(c.distance)),
            },
            FeatureKind::Hole(h) => {
                if let Some(w) = &h.wizard {
                    let count = h.points.len().max(1);
                    match &h.thread {
                        Some(thread) => format!("{count} × {} ({})", thread.designation(), w.standard.label()),
                        None => format!("{count} × {} {} {}", w.standard.label(), w.size, w.hole_type.short_label()),
                    }
                } else {
                    match &h.thread {
                        Some(thread) => format!("{} × {}", h.points.len(), thread.designation()),
                        None => format!("{} × Ø{}", h.points.len(), fmt_mm(h.diameter)),
                    }
                }
            }
            FeatureKind::Pattern(p) => match p.layout {
                model::PatternSpec::Linear { spacing, count, second: None, .. } => {
                    format!("{count} × {} mm", fmt_mm(spacing))
                }
                model::PatternSpec::Linear { spacing, count, second: Some(row), .. } => {
                    format!("{count} × {} by {} × {} mm", fmt_mm(spacing), row.count, fmt_mm(row.spacing))
                }
                model::PatternSpec::Circular { count, angle, .. } => format!("{count} × {}°", fmt_mm(angle)),
            },
            FeatureKind::Slot(s) => {
                let depth = match s.depth {
                    soliddraft_kernel_api::HoleDepth::Blind { depth } => format!("{} deep", fmt_mm(depth)),
                    soliddraft_kernel_api::HoleDepth::Through => "through".into(),
                };
                format!("{} × {} mm, {depth}", fmt_mm(s.width), fmt_mm(s.length()))
            }
            FeatureKind::BaseFlange(_) | FeatureKind::EdgeFlange(_) => crate::sheet_metal::tools::summary(&self.kind),
            FeatureKind::Mirror(m) => plane_ref_label(&m.plane),
            FeatureKind::Draft(d) => format!("{}°", fmt_mm(d.angle)),
            FeatureKind::DirectFace(d) => d.face.as_ref().map(|face| face.label.clone()).unwrap_or_default(),
            FeatureKind::Shell(s) => format!("{} wall", wall_thickness_text(&s.thickness)),
            FeatureKind::Shape(edit) => {
                use soliddraft_kernel_api::ShapeEdit;
                let summary: String = match edit {
                    ShapeEdit::Split { keep_above, .. } | ShapeEdit::SplitBySheet { keep_above, .. } => {
                        if *keep_above { "Keep above" } else { "Keep below" }.into()
                    }
                    ShapeEdit::Imprint { tool } => format!("Tool body {tool}"),
                    ShapeEdit::ImprintPath { direction: None, .. } => "Path on the faces".into(),
                    ShapeEdit::ImprintPath { faces, .. } if faces.is_empty() => "Projected path".into(),
                    ShapeEdit::ImprintPath { faces, .. } => match faces.len() {
                        1 => "Projected onto 1 face".into(),
                        n => format!("Projected onto {n} faces"),
                    },
                    ShapeEdit::ExtendSurface { along_v, target } => {
                        format!("{} = {}", if *along_v { "V" } else { "U" }, fmt_mm(*target))
                    }
                    ShapeEdit::Fill { path } => match path.segments.len() {
                        1 => "1 side".into(),
                        n => format!("{n} sides"),
                    },
                    ShapeEdit::FillFace { face } => face.as_ref().map(|face| face.label.clone()).unwrap_or_default(),
                    ShapeEdit::Bend { radius, .. } => format!("Radius {} mm", fmt_mm(*radius)),
                    ShapeEdit::Twist { angle, length, .. } => {
                        format!("{}° over {} mm", fmt_mm(*angle), fmt_mm(*length))
                    }
                };
                match edit {
                    ShapeEdit::SplitBySheet { path, .. } | ShapeEdit::ImprintPath { path, .. } => match &path.offset {
                        Some(offset) => format!("{summary}, offset {} mm", fmt_mm(offset.distance)),
                        None => summary,
                    },
                    _ => summary,
                }
            }
            FeatureKind::Offset(s) => format!("{} mm", fmt_mm(s.distance)),
            FeatureKind::Wrap(w) => match w.mode {
                soliddraft_kernel_api::WrapMode::Scribe => "Scribe".into(),
                mode => format!("{} {} mm", mode.label(), fmt_mm(w.height)),
            },
            FeatureKind::Thicken(s) => format!(
                "{} {}, {}",
                s.faces.len(),
                if s.faces.len() == 1 { "face" } else { "faces" },
                wall_thickness_text(&s.thickness)
            ),
            FeatureKind::ImportStep(i) => i.source_name.clone(),
            FeatureKind::Scan(s) => format!(
                "{} · {}",
                s.source.name,
                if s.fit.is_some() { "Fitted part and scan reference" } else { "Scan reference" }
            ),
            FeatureKind::Lattice(l) => self.field_summary(l.accuracy_mm),
            FeatureKind::Gyroid(g) => self.field_summary(g.accuracy_mm),
            FeatureKind::Form(f) => format!("{} faces", f.cage.faces().len()),
        }
    }

    /// A field's accuracy: the tolerance its export is held to.
    fn field_summary(&self, accuracy_mm: f64) -> String {
        format!("±{} mm", fmt_mm(accuracy_mm))
    }

    pub fn is_sketch(&self) -> bool {
        matches!(self.kind, FeatureKind::Sketch(_))
    }

    pub fn sketch(&self) -> Option<&SketchFeature> {
        match &self.kind {
            FeatureKind::Sketch(s) => Some(s),
            _ => None,
        }
    }
}

/// A corner the interface can pick. Corners are the body's vertices where three or
/// more faces meet, keyed by their feature and ordinal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct VertexKey {
    pub feature: FeatureId,
    pub index: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Selection {
    /// The part's solid body: the running body at the rollback bar.
    Body,
    Feature(FeatureId),
    Face(FaceId),
    Edge(EdgeId),
    Vertex(VertexKey),
    /// The origin, a reference plane or an origin axis. Selecting one shows the origin
    /// axes.
    Reference(Reference),
}

/// What the tree, the property panel and the agent tools call the part's body.
pub const BODY_NAME: &str = "Solid body";
/// The body row's name when the part's one body is open faces, as an imported surface.
pub const SURFACE_BODY_NAME: &str = "Surface body";
/// The body row's name when the part's one body was built within a stated tolerance.
pub const APPROXIMATE_BODY_NAME: &str = "Approximate solid body";
/// The body row's name when that body is also open faces.
pub const APPROXIMATE_SURFACE_BODY_NAME: &str = "Approximate surface body";
/// A STEP body admitted with local, sampled tolerances rather than a certificate.
pub const TOLERANT_BODY_NAME: &str = "Tolerant solid body";
/// What is said of a body that came from a file and is not exact.
pub const TOLERANT_WORDS: &str = "Close, not exact. Display, measurements and mass are estimates";

/// How a body built within `tolerance_mm` is described, in Details.
pub fn approximate_words(tolerance_mm: &str) -> String {
    format!("Approximate, built within {tolerance_mm} mm. Its display, measurements and mass are estimates")
}

/// What a pick id in the id buffer stands for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PickEntry {
    Face(FeatureId, FaceId),
    Edge(FeatureId, EdgeId),
    Vertex(VertexKey, Vec3),
}

/// Human description of a selectable entity, shown in the hover label, the
/// property panel and the status bar.
#[derive(Clone, Debug, PartialEq)]
pub struct EntityInfo {
    pub title: String,
    pub feature: Option<FeatureId>,
    pub details: Vec<(String, String)>,
}

/// Display geometry of one body, built from the kernel mesh and topology.
/// Vertices are unshared so every one carries its face's pick id. Edges are the
/// kernel's samples of each B-rep edge's exact curve and corners its vertices, so
/// the mesh's density never changes which edges and corners exist or where.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DisplayMesh {
    pub positions: Vec<Vec3>,
    pub normals: Vec<Vec3>,
    /// Pick id of the face each vertex belongs to.
    pub face_picks: Vec<u32>,
    /// Feature that made the face each vertex belongs to (0 when unknown).
    pub face_features: Vec<u32>,
    /// Index into `appearances` of the face each vertex belongs to.
    pub face_appearances: Vec<u32>,
    /// The appearances the body shows, as the shader reads them. Entry 0 is the part's;
    /// an empty table draws everything in [`Appearance::default_part`].
    pub appearances: Vec<Shading>,
    pub indices: Vec<u32>,
    /// Line segments (pairs of points) per B-rep edge, with the edge's pick id.
    pub edges: Vec<DisplayEdge>,
    pub corners: Vec<DisplayCorner>,
    /// The faces a GPU preview draws from buffers on the renderer's device. The CPU
    /// arrays above then hold only the faces the GPU mesher refused.
    pub gpu: Option<crate::viewport::gpu_preview::GpuFaces>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DisplayEdge {
    pub pick: u32,
    pub segments: Vec<Vec3>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DisplayCorner {
    pub pick: u32,
    pub position: Vec3,
}

impl DisplayMesh {
    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }

    pub fn bounds(&self) -> Option<(Vec3, Vec3)> {
        let gpu = self.gpu.as_ref().map(|gpu| gpu.bounds);
        let mut it = self.positions.iter();
        let Some(first) = it.next().copied() else { return gpu };
        let cpu = it.fold((first, first), |(lo, hi), p| (lo.min(*p), hi.max(*p)));
        Some(gpu.map_or(cpu, |(lo, hi)| (lo.min(cpu.0), hi.max(cpu.1))))
    }

    /// Whether this is a GPU preview, with faces that have no CPU triangles.
    pub fn is_gpu_preview(&self) -> bool {
        self.gpu.is_some()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Command {
    Track {
        name: String,
        source: model::tracked::Source,
        check: Option<String>,
    },
    AddConfiguration {
        name: String,
    },
    SetConfigurationValue {
        configuration: String,
        name: String,
        expression: String,
    },
    ActivateConfiguration {
        name: String,
    },
    /// Edits the part's parameters or configurations in one undo step.
    EditParameters(model::configs::Edit),
    /// Replaces the whole configuration table as one step.
    SetConfigurationGrid {
        grid: Box<model::configs::Grid>,
    },
    SetValue {
        name: String,
        expression: String,
    },
    /// Shares selected driving dimensions through one named value, atomically.
    LinkSketchValues {
        id: FeatureId,
        constraints: Vec<sketch::ConstraintId>,
        name: String,
        value: Option<f64>,
    },
    /// Removes direct shared aliases without changing current numeric values.
    UnlinkSketchValues {
        id: FeatureId,
        constraints: Vec<sketch::ConstraintId>,
    },
    Drive {
        input: model::values::Input,
        expression: String,
    },
    RenameValue {
        name: String,
        to: String,
    },
    /// One cell of the values table; see [`model::Command::SetValueCell`].
    SetValueCell {
        configuration: String,
        name: String,
        expression: Option<String>,
    },
    /// Several cells of one configuration's column, by name, as one undo step.
    SetValueCells {
        configuration: String,
        cells: Vec<(String, String)>,
    },
    /// Deletes a global that nothing reads.
    RemoveValue {
        name: String,
    },
    AddSketch {
        plane: SketchPlane,
    },
    EditSketch {
        id: FeatureId,
        sketch: Sketch,
    },
    AddExtrude {
        params: ExtrudeParams,
        via_assistant: bool,
    },
    /// Adds a revolve. One that does not merge its result starts a new body.
    AddRevolve {
        revolve: model::RevolveFeature,
        merge: bool,
    },
    /// Replaces a revolve's definition and its Merge result.
    EditRevolve {
        id: FeatureId,
        revolve: model::RevolveFeature,
        merge: bool,
    },
    EditExtrude {
        id: FeatureId,
        params: ExtrudeParams,
    },
    AddCut {
        params: CutParams,
    },
    EditCut {
        id: FeatureId,
        params: CutParams,
    },
    AddFillet {
        params: FilletParams,
    },
    EditFillet {
        id: FeatureId,
        params: FilletParams,
    },
    AddChamfer {
        params: ChamferParams,
    },
    EditChamfer {
        id: FeatureId,
        params: ChamferParams,
    },
    /// Adds a hole, pattern, mirror or draft.
    AddFeature(FeatureKind),
    /// Adds an absorbed position sketch and a Hole Wizard feature referencing it as one
    /// undoable step.
    AddHoleWithSketch {
        sketch: Sketch,
        hole: model::HoleFeature,
    },
    /// Edits a hole and stores its position sketch in one undoable step.
    EditHoleWithSketch {
        id: FeatureId,
        sketch_id: FeatureId,
        sketch: Sketch,
        hole: model::HoleFeature,
    },
    ImportBodies(Vec<model::ImportStepFeature>),
    /// Moves every import of one file to a replacement file and every reference into
    /// those imports to the new file's faces, as one step.
    ReplaceImportFile(Vec<(FeatureId, model::FeatureKind)>),
    /// Updates the in-context references of a part's sketches, as one step: each
    /// feature's definition as it was read and as it now is. Any other part refuses it,
    /// and so does this one when a feature changed since it was read, so an update queued
    /// for one part never lands on another.
    FollowContext {
        part: soliddraft_document::DocumentId,
        edits: Vec<(FeatureId, model::FeatureKind, model::FeatureKind)>,
    },
    /// Cuts in-context references: those of one sketch or of all, to one component, by its
    /// assembly's id and its path there, or to all. The planes and curves stay where they are.
    Delink {
        sketch: Option<FeatureId>,
        component: Option<(String, String)>,
    },
    /// Replaces a hole's, pattern's, mirror's or draft's definition.
    EditFeature {
        id: FeatureId,
        kind: FeatureKind,
    },
    DeleteFeature(FeatureId),
    Rename {
        id: FeatureId,
        name: String,
    },
    RenamePlane {
        plane: PlaneKind,
        name: String,
    },
    Suppress {
        id: FeatureId,
        suppressed: bool,
    },
    /// Moves the feature so it sits at `index` in the list.
    Reorder {
        id: FeatureId,
        index: usize,
    },
    /// Builds only the first `count` features; `None` builds everything.
    Rollback(Option<usize>),
    /// Replaces the feature's `index`-th reference.
    Repair {
        id: FeatureId,
        index: usize,
        replacement: EntityRef,
    },
}

impl Command {
    /// Short text for the Edit menu ("Undo Add fillet").
    pub fn label(&self) -> String {
        match self {
            Command::AddSketch { .. } => "Add sketch".into(),
            Command::EditSketch { .. } => "Edit sketch".into(),
            Command::Track { .. } => "Track this".into(),
            Command::AddConfiguration { .. }
            | Command::SetConfigurationValue { .. }
            | Command::ActivateConfiguration { .. } => "Configuration".into(),
            Command::EditParameters(_) => "Edit parameters".into(),
            Command::SetConfigurationGrid { .. } => "Configuration grid".into(),
            Command::SetValue { .. } => "Set value".into(),
            Command::LinkSketchValues { .. } => "Link values".into(),
            Command::UnlinkSketchValues { .. } => "Unlink values".into(),
            Command::Drive { .. } => "Drive input".into(),
            Command::RenameValue { .. } => "Rename value".into(),
            Command::SetValueCell { .. } => "Set value".into(),
            Command::SetValueCells { .. } => "Set values".into(),
            Command::RemoveValue { .. } => "Delete global".into(),
            Command::AddExtrude { .. } => "Add extrude".into(),
            Command::EditExtrude { .. } => "Edit extrude".into(),
            Command::AddRevolve { .. } => "Add revolve".into(),
            Command::EditRevolve { .. } => "Edit revolve".into(),
            Command::AddCut { .. } => "Add cut".into(),
            Command::EditCut { .. } => "Edit cut".into(),
            Command::AddFillet { .. } => "Add fillet".into(),
            Command::EditFillet { .. } => "Edit fillet".into(),
            Command::AddChamfer { .. } => "Add chamfer".into(),
            Command::EditChamfer { .. } => "Edit chamfer".into(),
            Command::AddFeature(kind) => format!("Add {}", kind.noun()),
            Command::AddHoleWithSketch { .. } => "Add hole".into(),
            Command::EditHoleWithSketch { .. } => "Edit hole".into(),
            Command::ImportBodies(_) => "Import bodies".into(),
            Command::ReplaceImportFile(_) => "Replace imported file".into(),
            Command::FollowContext { .. } => "Update in-context references".into(),
            Command::Delink { .. } => "Delink".into(),
            Command::EditFeature { kind, .. } => format!("Edit {}", kind.noun()),
            Command::DeleteFeature(_) => "Delete feature".into(),
            Command::Rename { .. } => "Rename".into(),
            Command::RenamePlane { .. } => "Rename plane".into(),
            Command::Suppress { suppressed: true, .. } => "Suppress".into(),
            Command::Suppress { suppressed: false, .. } => "Unsuppress".into(),
            Command::Reorder { .. } => "Reorder".into(),
            Command::Rollback(_) => "Roll back".into(),
            Command::Repair { .. } => "Repair reference".into(),
        }
    }
}

/// An appearance the properties panel shows before it applies it.
#[derive(Clone, Debug)]
struct AppearancePreview {
    target: model::AppearanceTarget,
    appearance: Option<Appearance>,
    /// The part's assignments the preview was made over; it lapses when they change.
    base: model::PartMaterials,
}

#[derive(Clone, Debug)]
struct ConstructionFace {
    id: FaceId,
    feature: FeatureId,
    label: String,
    origins: Vec<soliddraft_kernel_api::Origin>,
}

#[derive(Clone, Debug)]
pub(crate) struct ConstructionView {
    mesh: Arc<DisplayMesh>,
    picks: Vec<PickEntry>,
    faces: Vec<ConstructionFace>,
}

#[derive(Clone, Debug)]
pub(crate) enum CandidateDisplay {
    // The browser shows its kernel worker's proved part and has no early construction display.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    Construction(Arc<ConstructionView>),
    Proved(Arc<ReadyDisplay>),
    /// The rebuilt part's GPU preview, shown until its checked display arrives.
    Preview(Arc<ReadyDisplay>),
}

impl CandidateDisplay {
    pub(crate) fn mesh(&self) -> Arc<DisplayMesh> {
        match self {
            Self::Construction(view) => view.mesh.clone(),
            Self::Proved(view) | Self::Preview(view) => view.mesh.clone(),
        }
    }

    /// Whether this display may replace `shown`, an earlier display of the same request.
    /// The rebuilt part's GPU preview stays over the construction display that the
    /// construction worker may finish after it.
    pub(crate) fn replaces(&self, shown: &CandidateDisplay) -> bool {
        !(matches!(self, Self::Construction(_)) && matches!(shown, Self::Preview(_)))
    }

    fn picks(&self) -> &[PickEntry] {
        match self {
            Self::Construction(view) => &view.picks,
            Self::Proved(view) | Self::Preview(view) => &view.part.picks,
        }
    }

    fn face(&self, id: FaceId) -> Option<(FeatureId, &str, &[soliddraft_kernel_api::Origin])> {
        match self {
            Self::Construction(view) => view
                .faces
                .iter()
                .find(|face| face.id == id)
                .map(|face| (face.feature, face.label.as_str(), face.origins.as_slice())),
            Self::Proved(view) | Self::Preview(view) => {
                let face = view.part.faces.iter().find(|face| face.id == id)?;
                Some((
                    face.feature,
                    &face.label,
                    view.topology.faces.iter().find(|face| face.id == id)?.origins.as_slice(),
                ))
            }
        }
    }

    fn resolve(&self, origins: &[soliddraft_kernel_api::Origin]) -> Option<FaceId> {
        unique_origin_face(
            self.picks().iter().filter_map(|pick| {
                let PickEntry::Face(_, face) = pick else {
                    return None;
                };
                Some((*face, self.face(*face)?.2))
            }),
            origins,
        )
    }
}

fn unique_origin_face<'a>(
    faces: impl Iterator<Item = (FaceId, &'a [soliddraft_kernel_api::Origin])>,
    origins: &[soliddraft_kernel_api::Origin],
) -> Option<FaceId> {
    let mut matching = faces.filter(|(_, candidates)| candidates.iter().any(|origin| origins.contains(origin)));
    let face = matching.next()?.0;
    matching.next().is_none().then_some(face)
}

pub(crate) fn scalar_edits(
    baseline: &model::Document,
    edited: &model::Document,
) -> Option<Vec<soliddraft_kernel_api::ScalarEdit>> {
    use crate::drag::Dimension;
    use soliddraft_kernel_api::{OpKind, ScalarEdit, ScalarParameter};
    if baseline.features().len() != edited.features().len() || baseline.active_count() != edited.active_count() {
        return None;
    }
    let mut changes = Vec::new();
    for (before, after) in baseline.features().iter().zip(edited.features()) {
        if before.id != after.id || before.suppressed != after.suppressed {
            return None;
        }
        if before.kind == after.kind {
            continue;
        }
        let original = FeatureKind::from_model(&before.kind);
        let next = FeatureKind::from_model(&after.kind);
        let dimension = Dimension::of(&original)?;
        let value = dimension.get(&next)?;
        if dimension.with(&original, value).to_model() != after.kind {
            return None;
        }
        let (operation, parameter) = match dimension {
            Dimension::Depth => (OpKind::Extrude, ScalarParameter::ExtrudeDistance),
            Dimension::Radius => (OpKind::Fillet, ScalarParameter::FilletRadius),
            Dimension::Distance => (OpKind::Chamfer, ScalarParameter::ChamferDistance),
        };
        changes.push((after.id, operation, parameter, value));
    }
    let history = baseline.kernel().history(baseline.body()?).ok()?;
    let mut edits = Vec::new();
    for (feature, operation, parameter, value) in changes {
        let before = edits.len();
        for record in &history {
            if record.op == operation && model::feature_of_tag(record.tag.as_str()) == Some(feature) {
                edits.push(ScalarEdit { tag: record.tag.clone(), parameter, value });
            }
        }
        if edits.len() == before {
            return None;
        }
    }
    Some(edits)
}

pub(crate) fn scalar_draft_command(
    source: &model::Document,
    edit: crate::drag::ScalarDraft,
) -> Result<model::Command, String> {
    let feature = source.feature(edit.feature).ok_or("no such feature")?;
    let original = FeatureKind::from_model(&feature.kind);
    edit.dimension.get(&original).ok_or("the feature has no requested dimension")?;
    Ok(model::Command::EditFeature { id: edit.feature, kind: edit.dimension.with(&original, edit.value).to_model() })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ViewToken {
    pub revision: u64,
    pub request: u64,
    pub transient: bool,
}

/// Read-only model/display state, not an output or measurement certificate.
#[derive(Clone, Copy, Debug, serde::Serialize)]
pub struct ProofState {
    pub document: soliddraft_document::DocumentId,
    pub requested_revision: u64,
    pub displayed_revision: u64,
    pub display_ready: bool,
    pub mesh_version: u64,
    pub proved_revision: Option<u64>,
    pub requested_edit: Option<u64>,
    pub displayed_edit: Option<u64>,
    pub proved_edit: Option<u64>,
    pub transient: bool,
    pub pending: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub answered_within_bound: bool,
    /// The exact model is proved independently; only its rendering has a measured bound.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub display_only_bound: bool,
    pub failed: bool,
}

impl ProofState {
    pub fn current_proved_model(&self) -> bool {
        !self.pending
            && (!self.answered_within_bound || self.display_only_bound)
            && !self.failed
            && !self.transient
            && self.proved_revision == Some(self.requested_revision)
            && self.proved_edit == self.requested_edit
    }

    pub fn current_proved_display(&self) -> bool {
        self.current_proved_model()
            && !self.answered_within_bound
            && self.display_ready
            && self.displayed_edit.is_none()
            && self.displayed_revision == self.requested_revision
    }
}

struct ProvisionalShown {
    token: ViewToken,
    display: CandidateDisplay,
}

/// Ghost geometry of an unapplied feature.
#[derive(Clone, Debug, Default)]
pub struct Preview {
    /// The body the feature would produce, drawn in place of the current one.
    pub result: Option<Arc<DisplayMesh>>,
    /// Material the feature adds (extrude) or removes (cut), drawn as a ghost.
    pub tool: Option<Arc<DisplayMesh>>,
    pub removes: bool,
    /// What the viewport draws over the preview to explain it.
    pub guides: PreviewGuides,
}

/// Marks a form's preview carries: numbers on a pattern's or mirror's copies, a draft's
/// neutral plane and pull, and an extrusion's depth arrow.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PreviewGuides {
    /// Text at a point, such as a copy's number.
    pub labels: Vec<(Vec3, String)>,
    /// A closed outline, such as a draft's neutral plane.
    pub outline: Vec<Vec3>,
    /// An arrow from its first point to its second, with the value it shows.
    pub arrow: Option<PreviewArrow>,
}

/// An arrow on a preview: an extrusion's depth, which the pointer can drag, or a
/// draft's pull, which it cannot.
#[derive(Clone, Debug, PartialEq)]
pub struct PreviewArrow {
    pub from: Vec3,
    pub to: Vec3,
    /// The value at the tip, such as "25"; empty for none.
    pub text: String,
    /// Dragging the arrow changes the depth.
    pub drags: bool,
}

/// Keeps the previous proved bodies alive through the model's existing shared
/// ownership. Failed definitions remain in the current model, not this snapshot.
struct ProvedRevision {
    revision: u64,
    request: Option<u64>,
    model: Arc<model::Document>,
}

/// The part as it last finished building, whether or not every feature did.
#[derive(Clone)]
struct BuiltRevision {
    /// The undo depth it stands at, for [`Document::cancel_build`].
    depth: usize,
    model: Arc<model::Document>,
}

struct PendingBuild {
    revision: u64,
    request: u64,
    candidate: Option<CandidateDisplay>,
    completed: Option<Result<crate::drag::ProvedBuild, String>>,
}

/// The next moment on the clock that orders what happens to the open copies of a part.
pub(crate) fn tick() -> u64 {
    static CLOCK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    CLOCK.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// What the last answers of [`Document::digest`] and [`Document::geometry_digest`] were worked
/// out from.
type DigestKey = (u64, u64, u64, usize, usize, Option<usize>, bool, String);

/// The part's hashes as last worked out, each once it was asked for.
#[derive(Default)]
struct Digests {
    of: Option<DigestKey>,
    part: KeptDigest,
    geometry: KeptDigest,
}

#[derive(Default)]
struct KeptDigest {
    hash: Option<ContentHash>,
    /// How often it was given since it was worked out, or since something may have changed it.
    given: u32,
}

pub struct Document {
    instance: DocumentId,
    /// When this copy was last edited or saved, and when it was opened, on one clock for all
    /// copies.
    changed: (u64, u64),
    /// When its file was last read or written, on the same clock, and the revision that holds.
    filed: (u64, Option<ContentHash>),
    digests: std::sync::Mutex<Digests>,
    /// Where each feature's values stand on the shown body.
    pub(crate) anchors: crate::viewport::dimensions::Anchors,
    /// What the part is called: as its file, unless its script names it. See [`Self::called`].
    pub name: String,
    /// The name of its file, without the extension, once it has one.
    stem: Option<String>,
    /// Whether `name` is one its script gave.
    named_by_script: bool,
    pub path: Option<std::path::PathBuf>,
    /// The feature tree as the last rebuild left it. A mirror of the model:
    /// change it through commands.
    pub features: Vec<Feature>,
    pub selection: Option<Selection>,
    pub active_body: u32,
    pub combine_form: Option<crate::multibody::CombineForm>,
    /// What the display meshes are tessellated with: the shown level's parameters,
    /// from the part's viewport quality. Previews use them too.
    pub tess_params: TessellationParams,
    /// Display meshes keyed by body. Replaced when the displayed body changes.
    pub meshes: HashMap<BodyId, Arc<DisplayMesh>>,
    /// Bumped when display geometry or shading changes, so the renderer re-uploads.
    pub mesh_version: u64,
    /// The model's table edits this display has followed.
    table_edits: u64,
    /// Features past this index are not built. `None` builds all. Setting it
    /// and calling [`Document::rebuild`] rolls the display back without an
    /// undo entry, as the feature editors do; [`Command::Rollback`] is the
    /// undoable form.
    pub rollback: Option<usize>,
    /// Named faces and edges of the displayed body.
    pub faces: Vec<NamedFace>,
    pub edges: Vec<NamedEdge>,
    /// Changes since the last save.
    pub dirty: bool,
    /// Counts every change, so autosave can tell edits apart from redraws.
    pub edits: u64,
    /// Counts every rebuild of the tree, undo and redo included; see [`Document::revision`].
    revision: u64,
    edit_request: Option<u64>,
    /// Pick id (index + 1) to entity, rebuilt with the meshes.
    picks: Vec<PickEntry>,
    /// The immutable body `meshes` and `picks` show.
    shown: Option<BodyId>,
    /// Assignments used by the currently shown mesh.
    shading: (model::PartMaterials, Option<soliddraft_document::ConfigurationId>),
    /// An appearance shown but not applied yet, while a colour or a transparency is
    /// being dragged in the properties panel.
    appearance_preview: Option<AppearancePreview>,
    /// The pointer gesture under way when history moved or the part was edited. It
    /// shows and applies no appearance until the pointer is released.
    appearance_gesture_void: bool,
    /// Single-body displays shown before, latest last, kept while the part keeps them.
    recent: Vec<PartDisplay>,
    model: model::Document,
    /// What the last STEP import's manufacturing information became in this part.
    pub pmi_import: Option<model::pmi::PmiImport>,
    geometry: ContentHash,
    /// Keep verdicts with their geometry so rename and undo cannot turn them into proof.
    bounded_answers: HashMap<ContentHash, HashMap<FeatureId, FeatureBounds>>,
    last_proved: Option<ProvedRevision>,
    /// The part as it last finished building, features that failed included: what the view
    /// draws until a later change has finished too.
    last_built: Option<BuiltRevision>,
    worker: Option<crate::drag::Worker>,
    /// The file the last save wrote, until [`crate::file::SavedChecks::watch`] takes it.
    saved_file: Option<(std::path::PathBuf, Vec<u8>)>,
    /// A part opened with features left to the background build, as it was before they
    /// were: where Cancel returns while no revision has been proved.
    as_opened: Option<(usize, Arc<model::Document>)>,
    /// Woken when a background answer arrives; see [`Document::set_repaint`].
    repaint: Option<egui::Context>,
    pending: Option<PendingBuild>,
    provisional: Option<ProvisionalShown>,
    /// The browser's GPU preview of the shown body, while its device meshes it. Its
    /// checked levels are asked for once it is on screen.
    gpu_pending: Option<(BodyId, crate::viewport::gpu_preview::Pending)>,
    proof_failure: Option<String>,
    proof_notice: Option<String>,
    /// Why the current body has no display mesh, or why the last change was rolled back
    /// for lacking one. Holds until the next change.
    display_failure: Option<String>,
    /// The undo depth of the part on screen while deferred edits after it wait for a
    /// display. Later edits keep it, because the ones before them were never drawn.
    edit_depth: Option<usize>,
    shown_revision: u64,
    /// Which display level is shown, and the worker that makes the others.
    quality: DisplayQuality,
    /// Marks added features as the assistant's; see [`Document::set_assistant_mark`].
    assistant_mark: bool,
    /// Names faces and edges but makes no display meshes; see [`Document::scratch`].
    headless: bool,
    /// A copy that only shows what commands make of a feature's definition: it builds
    /// sketches, whose planes later commands read, and no body.
    unbuilt: bool,
}

fn kv(v: soliddraft_kernel_api::Vec3) -> Vec3 {
    Vec3::new(v.x as f32, v.y as f32, v.z as f32)
}

impl Document {
    pub fn new(name: &str, kernel: Arc<dyn Kernel>) -> Self {
        Self::from_model(model::Document::new(name, kernel))
    }

    /// A part the window opened. A feature too long to build while the window waits goes
    /// to the background build, where it has no limit and the window stays usable. Cancel
    /// leaves the part as it opened, with that feature failed. The browser's worker has
    /// the same limit as its page, so there the feature stays failed.
    pub(crate) fn opened_in_window(mut model: model::Document) -> Self {
        if cfg!(target_arch = "wasm32") || model.unfinished_feature().is_none() {
            return Self::from_model(model);
        }
        let as_opened = (model.undo_depth(), Arc::new(model.fork()));
        model.defer_unfinished();
        let mut doc = Self::from_model(model);
        doc.as_opened = Some(as_opened);
        doc
    }

    /// A document over a part the model already holds, such as one opened from a file.
    pub fn from_model(model: model::Document) -> Self {
        let geometry = model.geometry_hash();
        let active_body = model.live_bodies().first().map_or(0, |(key, _)| *key);
        let mut doc = Self {
            instance: DocumentId::new(),
            changed: (0, tick()),
            filed: (tick(), None),
            digests: Default::default(),
            anchors: Default::default(),
            name: model.name().to_owned(),
            stem: None,
            named_by_script: false,
            path: None,
            features: Vec::new(),
            selection: None,
            active_body,
            combine_form: None,
            tess_params: TessellationParams::default(),
            meshes: HashMap::new(),
            mesh_version: 0,
            table_edits: 0,
            rollback: None,
            faces: Vec::new(),
            edges: Vec::new(),
            dirty: false,
            edits: 0,
            revision: 0,
            edit_request: None,
            picks: Vec::new(),
            shown: None,
            shading: (model.materials().clone(), model.active_configuration().cloned()),
            appearance_preview: None,
            appearance_gesture_void: false,
            recent: Vec::new(),
            quality: DisplayQuality::new(model.kernel().clone()),
            model,
            pmi_import: None,
            geometry,
            bounded_answers: HashMap::new(),
            last_proved: None,
            last_built: None,
            worker: None,
            saved_file: None,
            as_opened: None,
            repaint: None,
            pending: None,
            provisional: None,
            gpu_pending: None,
            proof_failure: None,
            proof_notice: None,
            display_failure: None,
            edit_depth: None,
            shown_revision: 0,
            assistant_mark: false,
            headless: false,
            unbuilt: false,
        };
        doc.sync();
        doc.retain_proved_revision();
        doc.refresh_display();
        if doc.model.is_dirty()
            && let Err(message) = doc.schedule_proof()
        {
            doc.fail_proof(message);
        }
        doc
    }

    /// A proposal copy shares display buffers as well as immutable kernel builds.
    pub(crate) fn fork(&self) -> Self {
        Self {
            instance: self.instance,
            changed: self.changed,
            filed: self.filed.clone(),
            digests: Default::default(),
            anchors: Default::default(),
            name: self.name.clone(),
            stem: self.stem.clone(),
            named_by_script: self.named_by_script,
            path: None,
            features: self.features.clone(),
            selection: None,
            active_body: self.active_body,
            combine_form: None,
            tess_params: self.tess_params,
            meshes: self.meshes.clone(),
            mesh_version: self.mesh_version,
            table_edits: self.table_edits,
            rollback: self.rollback,
            faces: self.faces.clone(),
            edges: self.edges.clone(),
            dirty: self.dirty,
            edits: self.edits,
            revision: self.revision,
            edit_request: self.edit_request,
            picks: self.picks.clone(),
            shown: self.shown,
            shading: self.shading.clone(),
            appearance_preview: None,
            appearance_gesture_void: false,
            recent: Vec::new(),
            model: self.model.fork(),
            pmi_import: None,
            geometry: self.geometry.clone(),
            bounded_answers: self.bounded_answers.clone(),
            last_built: self.last_built.clone(),
            last_proved: self.last_proved.as_ref().map(|proved| ProvedRevision {
                revision: proved.revision,
                request: proved.request,
                model: proved.model.clone(),
            }),
            worker: None,
            saved_file: None,
            as_opened: self.as_opened.clone(),
            repaint: self.repaint.clone(),
            pending: None,
            provisional: None,
            gpu_pending: None,
            proof_failure: self.proof_failure.clone(),
            proof_notice: None,
            display_failure: None,
            edit_depth: None,
            shown_revision: self.shown_revision,
            quality: self.quality.fork(self.kernel().clone()),
            assistant_mark: self.assistant_mark,
            headless: self.headless,
            unbuilt: self.unbuilt,
        }
    }

    /// A copy for a dry run. It names faces and edges as rebuilds go, but makes no
    /// display mesh until [`Document::show`], so lines that are refused cost none.
    pub(crate) fn scratch(&self) -> Self {
        Self { headless: true, ..self.fork() }
    }

    /// Meshes a scratch document's current result, and every result after it.
    pub(crate) fn show(&mut self) {
        self.headless = false;
        self.refresh_display();
    }

    /// Names the part after its file, called `stem` without its extension. A part whose script
    /// names it keeps that name while its file does; see [`model::StatedName`].
    pub(crate) fn called(&mut self, stem: &str) {
        self.name = stem.to_owned();
        self.stem = Some(stem.to_owned());
        self.follow_name();
    }

    /// The name a save at `path` keeps the part under. Saved again where it is, a copy that
    /// a browser or a file manager numbered keeps its own name; a file the user names is
    /// called that.
    pub(crate) fn saved_name(&self, path: &std::path::Path) -> String {
        let stem = crate::file::part_name(path);
        match &self.stem {
            Some(name) if self.path.as_deref() == Some(path) && model::StatedName::saved(name).names_file(&stem) => {
                name.clone()
            }
            _ => stem,
        }
    }

    /// The part as a file called `stem` holds it. One whose script names it says there what it
    /// is called in that file.
    pub(crate) fn bytes_called(
        &mut self,
        stem: &str,
        extras: &model::file::Extras<'_>,
    ) -> Result<Vec<u8>, model::file::FileError> {
        let before = self.model.name().to_owned();
        if let Some(stated) = self.model.script().and_then(model::PartScript::stated_name) {
            self.model.set_name(stated.in_file(stem));
        }
        let bytes = self.model.to_bytes_with(&model::file::Extras { saved_as: Some(stem), ..*extras });
        if bytes.is_err() {
            self.model.set_name(before);
        }
        bytes
    }

    /// The name for the part's file, which leaves out the size its script states.
    pub fn file_name(&self) -> String {
        let stated = || self.model.script()?.stated_name().map(|stated| stated.name);
        self.stem.clone().or_else(stated).unwrap_or_else(|| self.name.clone())
    }

    /// Notes the file a tool saved the part in, under `name`: the part is called as its file.
    pub(crate) fn saved_by_tool(&mut self, path: &std::path::Path, name: &str) {
        self.path = Some(path.to_path_buf());
        self.called(name);
    }

    /// Puts back the name and the file a recovery copy was kept with.
    pub(crate) fn restored(&mut self, name: &str, path: Option<std::path::PathBuf>) {
        let stated = self.model.script().and_then(model::PartScript::stated_name);
        let kept = model::StatedName::saved(name);
        self.stem = path.as_deref().map(|path| kept.base_of(&crate::file::part_name(path)));
        // Without a file it has the whole name its script gives, or the one the user gave it.
        if path.is_none() && stated.is_some_and(|stated| stated.full() != name) {
            self.stem = Some(name.to_owned());
        }
        self.name = name.to_owned();
        self.path = path;
    }

    /// Brings the name up to date with what the script says of it now.
    fn follow_name(&mut self) {
        let stated = self.model.script().and_then(model::PartScript::stated_name);
        let followed = std::mem::replace(&mut self.named_by_script, stated.is_some());
        match (stated, &self.stem) {
            (Some(stated), Some(stem)) => self.name = stated.in_file(stem),
            (Some(stated), None) => self.name = stated.full(),
            (None, Some(stem)) if followed => self.name = stem.clone(),
            (None, _) => {}
        }
    }

    /// Marks a change: unsaved, and one more edit for autosave.
    pub fn touch(&mut self) {
        self.follow_name();
        // Exports and other readers of the part's file take its name from the model.
        if self.named_by_script {
            self.model.set_name(self.name.clone());
        }
        self.dirty = true;
        self.edits += 1;
        self.changed.0 = tick();
        // A preview belongs to the part as it was when the drag began.
        self.void_appearance_gesture();
    }

    /// Notes that the file holds the part as it is now.
    pub(crate) fn saved(&mut self) {
        self.as_filed();
        self.changed.0 = self.filed.0;
    }

    /// Notes that the part was just read from its file.
    pub(crate) fn as_filed(&mut self) {
        self.dirty = false;
        self.filed = (tick(), Some(self.digest()));
    }

    /// When the file was last read or written here.
    pub(crate) fn filed_at(&self) -> u64 {
        self.filed.0
    }

    /// Whether the part has something its file does not.
    pub(crate) fn unsaved(&self) -> bool {
        self.dirty && self.filed.1.as_ref() != Some(&self.digest())
    }

    /// What the part's tab and the documents that show it call it: its file's name, or without a
    /// file its own.
    pub(crate) fn shown_name(&self) -> String {
        self.path.as_deref().map_or_else(|| self.name.clone(), crate::file::part_name)
    }

    /// Orders the open copies of a part: the one changed last is the greatest.
    pub(crate) fn changed(&self) -> (u64, u64) {
        self.changed
    }

    /// The part's revision: its semantic hash, equal while nothing about the part changed. It is
    /// asked for every frame, and worked out again only after a change.
    pub fn digest(&self) -> ContentHash {
        self.kept_digest(|kept| &mut kept.part, model::Document::semantic_hash)
    }

    /// The hash of the part's shape, equal while only names, notes and looks changed. Like
    /// [`Self::digest`] it may be asked for every frame.
    pub fn geometry_digest(&self) -> ContentHash {
        self.kept_digest(|kept| &mut kept.geometry, model::Document::geometry_hash)
    }

    fn kept_digest(
        &self,
        which: fn(&mut Digests) -> &mut KeptDigest,
        work_out: fn(&model::Document) -> ContentHash,
    ) -> ContentHash {
        let model = &self.model;
        let key = (
            self.edits,
            self.revision,
            self.mesh_version,
            model.undo_depth(),
            model.redo_depth(),
            self.rollback,
            model.is_dirty(),
            model.name().to_owned(),
        );
        let mut last = self.digests.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if last.of.as_ref() != Some(&key) {
            *last = Digests { of: Some(key), ..Digests::default() };
        }
        let kept = which(&mut last);
        if let Some(digest) = &kept.hash {
            // The desktop's tests check this, at the 1st, 2nd, 4th, 8th and so on time it is given
            // after an action. Every time would hash the whole part several times a frame. The
            // browser checks drive a debug build too, and there one hash of a large imported file
            // is long enough to miss a click.
            kept.given = kept.given.saturating_add(1);
            if cfg!(all(debug_assertions, not(target_arch = "wasm32"))) && kept.given.is_power_of_two() {
                assert_eq!(*digest, work_out(model), "the part changed without counting an edit");
            }
            return digest.clone();
        }
        kept.hash.insert(work_out(model)).clone()
    }

    /// Has the kept hashes checked again from the next time they are given, in the builds that
    /// check them: an action or a tool ran, which may have changed the part.
    pub(crate) fn check_digests_again(&self) {
        let mut kept = self.digests.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        kept.part.given = 0;
        kept.geometry.given = 0;
    }

    /// Changes whenever the tree is rebuilt: a command, undo, redo or a rollback. Work
    /// started at one revision, such as a drag preview, is obsolete at the next.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Identifies this open copy, including when the same file is opened again.
    pub(crate) fn instance(&self) -> DocumentId {
        self.instance
    }

    /// The revision whose geometry is displayed. A change that has not finished building
    /// keeps its own requested revision while the view shows the part before it.
    pub fn displayed_revision(&self) -> u64 {
        self.provisional.as_ref().map_or(self.shown_revision, |view| view.token.revision)
    }

    /// Records a result for the current kept geometry, independent of the tree projection.
    pub fn record_answer_within_bound(&mut self, id: FeatureId, answer: AnswerBound) -> Result<(), String> {
        let index = self.model.index_of(model_id(id)).ok_or("no such feature")?;
        if self.model.is_dirty()
            || self.proof_failure.is_some()
            || index >= self.model.active_count()
            || self.model.features()[index].suppressed
            || self.model.status(model_id(id)) != Some(&model::FeatureStatus::Ok)
        {
            return Err("A bounded answer needs a completed current feature result".into());
        }
        self.geometry = self.model.geometry_hash();
        let bounds = self.bounded_answers.entry(self.geometry.clone()).or_default().entry(id).or_default();
        if answer.display.is_some() {
            bounds.display = Some(answer);
        } else {
            bounds.model = Some(answer);
        }
        self.sync();
        Ok(())
    }

    /// Retained display evidence, independent of any model bound for the feature.
    pub fn display_answer(&self, id: FeatureId) -> Option<&AnswerBound> {
        self.bounded_answers.get(&self.geometry)?.get(&id)?.display.as_ref()
    }

    /// Feature answers for export, keeping model and display bounds independent.
    pub fn proof_report(&self) -> soliddraft_exchange::proof::ProofReport {
        use soliddraft_exchange::proof::AnswerKind;
        let mut report = self.model.proof_report();
        for (answer, feature) in report.features.iter_mut().zip(&self.features) {
            if answer.answer_kind == AnswerKind::Inactive {
                continue;
            }
            match &feature.status {
                FeatureStatus::Pending => answer.answer_kind = AnswerKind::Pending,
                FeatureStatus::Error(message) => {
                    answer.answer_kind =
                        if matches!(self.model.status(model_id(feature.id)), Some(model::FeatureStatus::Blocked(_))) {
                            AnswerKind::Pending
                        } else {
                            AnswerKind::Refused
                        };
                    answer.message = Some(crate::geometry_message::for_user(message));
                }
                FeatureStatus::NeedsRepair(_) => {
                    answer.answer_kind = AnswerKind::Refused;
                    answer.message = Some("A reference needs repair".into());
                }
                _ => {}
            }
            if let Some(bounds) = self.bounded_answers.get(&self.geometry).and_then(|answers| answers.get(&feature.id))
            {
                if let Some(bound) = &bounds.model {
                    answer.answer_kind = AnswerKind::WithinStatedBound;
                    answer.model_bound = Some(serde_json::to_value(bound).expect("validated finite bound"));
                }
                if let Some(bound) = &bounds.display {
                    answer.display_bound = Some(serde_json::to_value(bound).expect("validated finite bound"));
                }
            }
        }
        report
    }

    fn bounded_state(&self) -> (bool, bool) {
        let Some(answers) = self.bounded_answers.get(&self.geometry) else { return (false, false) };
        self.model.features().iter().take(self.model.active_count()).filter(|feature| !feature.suppressed).fold(
            (false, false),
            |(model, display), feature| {
                let Some(bounds) = answers.get(&app_id(feature.id)) else { return (model, display) };
                (
                    model || bounds.model.is_some(),
                    display
                        || (bounds.display.is_some()
                            && self.model.body_after(feature.id).is_some_and(|body| {
                                self.model.live_bodies().iter().any(|(_, current)| *current == body)
                            })),
                )
            },
        )
    }

    fn capture_display_bound(&mut self, body: BodyId) -> Result<(), String> {
        if self.model.is_dirty()
            || !self.model.live_bodies().iter().any(|(_, current)| *current == body)
            || self.has_model_failure()
        {
            return Ok(());
        }
        let Some(bound) = self.kernel().display_bound(body).map_err(|error| error.to_string())? else { return Ok(()) };
        let answer = AnswerBound::from_display(bound)?;
        let id = self
            .model
            .features()
            .iter()
            .rev()
            .find(|feature| {
                makes_solid(&feature.kind)
                    && self.model.body_after(feature.id) == Some(body)
                    && self.model.status(feature.id) == Some(&model::FeatureStatus::Ok)
            })
            .map(|feature| app_id(feature.id))
            .ok_or("The display has no current feature")?;
        self.record_answer_within_bound(id, answer)
    }

    pub(crate) fn note_saved_file(&mut self, path: &std::path::Path, bytes: Vec<u8>) {
        self.saved_file = Some((path.to_path_buf(), bytes));
    }

    /// The file the last save wrote, once, and what to wake when it has been read back.
    pub(crate) fn take_saved_file(&mut self) -> Option<(std::path::PathBuf, Vec<u8>, Option<egui::Context>)> {
        self.saved_file.take().map(|(path, bytes)| (path, bytes, self.repaint.clone()))
    }

    pub fn proof_state(&self) -> ProofState {
        let (model_bound, display_bound) = self.bounded_state();
        ProofState {
            document: self.model.id(),
            requested_revision: self.revision,
            displayed_revision: self.displayed_revision(),
            mesh_version: self.mesh_version,
            display_ready: self.provisional.is_some()
                || self.shown.is_some()
                || (!self.model.is_dirty() && self.model.live_bodies().is_empty()),
            proved_revision: self.last_proved.as_ref().map(|proved| proved.revision),
            requested_edit: self.edit_request,
            displayed_edit: self.provisional.as_ref().map(|shown| shown.token.request),
            proved_edit: self.last_proved.as_ref().and_then(|proved| proved.request),
            transient: self.provisional.as_ref().is_some_and(|shown| shown.token.transient),
            pending: self.proof_pending(),
            answered_within_bound: model_bound || display_bound,
            display_only_bound: display_bound && !model_bound,
            failed: self.proof_failure.is_some() || self.has_model_failure(),
        }
    }

    /// A feature that shapes the body did not build. A sketch adds no geometry: an
    /// active feature that uses a sketch which did not build is blocked itself.
    fn has_model_failure(&self) -> bool {
        self.model.features().iter().any(|feature| self.failed(feature))
    }

    fn failed(&self, feature: &model::Feature) -> bool {
        use model::FeatureStatus::{Blocked, Failed, RepairNeeded};
        !matches!(feature.kind, model::FeatureKind::Sketch(_))
            && matches!(self.model.status(feature.id), Some(Failed(_) | RepairNeeded(_) | Blocked(_)))
    }

    /// The display shows the current revision's proved exact body, so its entities have
    /// their final names.
    pub fn exact_display_current(&self) -> bool {
        self.current_exact_display()
    }

    fn current_exact_display(&self) -> bool {
        // Headless proposal documents have exact named entities without a rendered mesh.
        self.proof_state().current_proved_model() && self.provisional.is_none() && self.shown_revision == self.revision
    }

    /// The model the view draws: the part itself once it has finished building, whether or
    /// not every feature did, so a deleted feature leaves the view with its row in the tree.
    /// Until then, and when a build ends without a result, it is the part before the change.
    fn drawn_model(&self) -> &model::Document {
        if self.model.is_dirty() || self.proof_failure.is_some() {
            self.last_built.as_ref().map_or(&self.model, |built| &built.model)
        } else {
            &self.model
        }
    }

    /// What the view leaves out or shows of an earlier part, in the user's words. `None` when
    /// it shows every feature as the tree has it.
    pub fn view_notice(&self) -> Option<String> {
        const BEFORE: &str = " The view shows the part before it.";
        if self.headless || self.provisional.is_some() {
            return None;
        }
        // A part that has not finished building since it was opened was not changed, and there
        // is none before it to show.
        let what = if self.last_built.is_some() { "last change" } else { "part" };
        let earlier = self.last_built.as_ref().is_some_and(|built| !built.model.live_bodies().is_empty());
        let before = if earlier { BEFORE } else { "" };
        if self.proof_failure.is_some() {
            return Some(format!("The {what} could not be built.{before}"));
        }
        if self.model.is_dirty() {
            return Some(format!("Building the {what}.{before}"));
        }
        let bodies = self.model.live_bodies();
        if self.meshes.keys().any(|shown| !bodies.iter().any(|(_, body)| body == shown)) {
            return Some(format!("The last change could not be drawn.{BEFORE}"));
        }
        if self.display_failure.is_some() && self.meshes.is_empty() {
            return Some("The part could not be drawn.".into());
        }
        let missing: Vec<&str> =
            self.model.features().iter().filter(|f| self.failed(f)).map(|f| f.name.as_str()).collect();
        Some(match missing[..] {
            [] => return None,
            [one] => format!("{one} needs repair. The view shows the part without it."),
            [first, second] => format!("{first} and {second} need repair. The view shows the part without them."),
            [first, ..] => format!(
                "{first} and {} more features need repair. The view shows the part without them.",
                missing.len() - 1
            ),
        })
    }

    fn retain_proved_revision(&mut self) {
        if self.model.is_dirty() || self.proof_failure.is_some() {
            return;
        }
        let depth = self.model.undo_depth();
        match &mut self.last_built {
            Some(built)
                if built.model.live_bodies() == self.model.live_bodies()
                    && built.model.features() == self.model.features()
                    && built.model.active_count() == self.model.active_count() =>
            {
                built.depth = depth;
            }
            built => *built = Some(BuiltRevision { depth, model: Arc::new(self.model.fork()) }),
        }
        if self.has_model_failure()
            || (self.proof_state().answered_within_bound && !self.proof_state().display_only_bound)
        {
            return;
        }
        if let Some(proved) = &mut self.last_proved
            && proved.model.live_bodies() == self.model.live_bodies()
            && proved.model.features() == self.model.features()
            && proved.model.active_count() == self.model.active_count()
        {
            proved.revision = self.revision;
            proved.request = self.edit_request;
            return;
        }
        self.last_proved = Some(ProvedRevision {
            revision: self.revision,
            request: self.edit_request,
            model: self.last_built.clone().expect("kept above").model,
        });
        self.as_opened = None;
    }

    /// Returns a part still building to the revision that finished last, and drops the
    /// builds still running for it. Undo or redo returns when the history passes back
    /// through that revision: an edit or redo still building is undone, an undo still
    /// building is redone. An undo followed by a new edit leaves no such path, so the
    /// features that differ are set back to their accepted definitions as one step,
    /// which Undo takes back. Refuses, changing nothing, when neither restores the
    /// accepted geometry. Does nothing when no build is owed.
    pub fn cancel_build(&mut self) -> Result<(), String> {
        if !self.proof_pending() {
            return Ok(());
        }
        let built = self.last_built.clone().map(|built| (built.depth, built.model));
        let (depth, model) = built.or_else(|| self.as_opened.clone()).ok_or("There is no earlier part to return to")?;
        let wanted = model.geometry_hash();
        // Cancelling the build an open started changes nothing the file holds.
        let opening =
            self.last_built.is_none() && self.model.undo_depth() == depth && self.model.geometry_hash() == wanted;
        if self.walk_history(depth, &wanted)? || self.restore_definitions(&model, &wanted)? {
            self.model.count_step_back();
            // The restored definitions are the ones already proved, so their builds are
            // taken from that proof rather than proved again: the part is usable at once.
            // If they cannot be (another kernel, retained inputs gone), the part is proved
            // as before.
            let reused = match self.model.rebuild_reusing(&model) {
                Ok(()) => {
                    // Nothing is proved for the restored part, so the cancelled build is
                    // no longer wanted: its answer is dropped and its job can be stopped.
                    if let Some(worker) = self.worker.as_mut() {
                        worker.invalidate();
                        worker.protect(None);
                    }
                    self.pending = None;
                    self.edit_request = None;
                    true
                }
                Err(why) => {
                    log::debug!("cancel proves the restored part again: {why}");
                    false
                }
            };
            if opening && reused {
                self.provisional = None;
                self.revision += 1;
                self.shown_revision = self.revision;
                self.mesh_version += 1;
                self.sync();
                self.refresh_display();
            } else {
                self.after_history_change();
            }
            // The cancelled build stops now instead of running to its end, so the restored
            // part does not wait behind it.
            if let Some(worker) = self.worker.as_mut() {
                worker.stop_unwanted();
            }
            return Ok(());
        }
        Err("The part cannot return to its last accepted state. Let the build finish, then undo.".into())
    }

    /// Undoes or redoes, without building, to `depth`. Keeps the result when the part
    /// then has geometry `wanted`; otherwise walks back and reports false.
    fn walk_history(&mut self, depth: usize, wanted: &ContentHash) -> Result<bool, String> {
        let start = self.model.undo_depth();
        let step = |model: &mut model::Document, back: bool| {
            if back { model.undo_deferred() } else { model.redo_deferred() }.map(|_| ()).map_err(|e| e.to_string())
        };
        let back = depth < start;
        let mut moved = 0;
        while self.model.undo_depth() != depth {
            if step(&mut self.model, back).is_err() {
                break;
            }
            moved += 1;
        }
        if self.model.undo_depth() == depth && self.model.geometry_hash() == *wanted {
            return Ok(true);
        }
        for _ in 0..moved {
            step(&mut self.model, !back)?;
        }
        Ok(false)
    }

    /// Sets each feature whose definition differs from `accepted` back to it, as one
    /// undo entry. Keeps it when the part then has geometry `wanted`; otherwise takes it
    /// back and reports false, as when features were added or removed since.
    fn restore_definitions(&mut self, accepted: &model::Document, wanted: &ContentHash) -> Result<bool, String> {
        let ids = |doc: &model::Document| doc.features().iter().map(|feature| feature.id).collect::<Vec<_>>();
        if ids(accepted) != ids(&self.model) {
            return Ok(false);
        }
        let commands: Vec<model::Command> = accepted
            .features()
            .iter()
            .zip(self.model.features())
            .filter(|(then, now)| then.kind != now.kind)
            .map(|(then, _)| model::Command::EditFeature { id: then.id, kind: then.kind.clone() })
            .collect();
        if commands.is_empty() {
            return Ok(false);
        }
        let depth = self.model.undo_depth();
        let label = "Return to the last accepted part".to_owned();
        if self.model.execute_deferred(model::Command::Batch { label, commands }).is_err() {
            return Ok(false);
        }
        if self.model.geometry_hash() == *wanted {
            return Ok(true);
        }
        self.model.withdraw(depth).map_err(|error| error.to_string())?;
        Ok(false)
    }

    /// Settles the part after undo, redo or a restore changed it without building: a
    /// return to the accepted geometry takes the accepted result and drops the pending
    /// build, anything else is built.
    fn after_history_change(&mut self) {
        self.touch();
        if self.model.geometry_hash() == self.geometry {
            self.after_metadata_change();
            return;
        }
        self.after_deferred_change();
        if let Err(message) = self.schedule_proof() {
            self.fail_proof(message);
        }
    }

    /// Definitions are saved immediately, but only a current exact result may export.
    pub fn proof_pending(&self) -> bool {
        self.model.is_dirty() && self.proof_failure.is_none()
    }

    pub fn proof_message(&self) -> Option<(&str, bool)> {
        if let Some(message) = &self.proof_failure {
            return Some((message, true));
        }
        if self.proof_pending() {
            return Some(("Working", false));
        }
        self.display_failure
            .as_deref()
            .or(self.proof_notice.as_deref())
            .map(|message| (message, false))
            .or_else(|| self.kernel().body_notice(self.display_body()?).map(|message| (message, false)))
    }

    /// Why the part has no display mesh, or why the last change was rolled back for
    /// lacking one. The exact model can still be proved and exported.
    pub fn display_failure(&self) -> Option<&str> {
        self.display_failure.as_deref()
    }

    /// Retains a numbered display refusal from a proposal that never changed this document.
    pub(crate) fn record_display_refusal(&mut self, message: String) {
        self.display_failure = Some(message);
    }

    /// Background proof answers wake `ctx` instead of waiting for a polled frame.
    pub fn set_repaint(&mut self, ctx: &egui::Context) {
        if self.repaint.is_none() {
            self.repaint = Some(ctx.clone());
        }
    }

    /// Whether the edit worker is still building a request, wanted or not. A build
    /// nobody wants any more stops at once, so this turns false soon after Cancel.
    pub fn worker_busy(&self) -> bool {
        self.worker.as_ref().is_some_and(crate::drag::Worker::busy)
    }

    pub(crate) fn take_worker(&mut self) -> Result<crate::drag::Worker, String> {
        self.worker.take().map_or_else(|| crate::drag::Worker::new(self.repaint.clone()), Ok)
    }

    pub(crate) fn return_worker(&mut self, mut worker: crate::drag::Worker) {
        if let Some(mut pending) = self.pending.take() {
            worker.activate(pending.request);
            worker.protect(Some(pending.request));
            self.worker = Some(worker);
            if let Some(result) = pending.completed.take() {
                self.worker.as_mut().expect("returned worker").protect(None);
                if let Err(message) = self.adopt_proof(result) {
                    self.fail_proof(message);
                }
            } else {
                let token = ViewToken { revision: pending.revision, request: pending.request, transient: false };
                let candidate = pending.candidate.clone();
                self.pending = Some(pending);
                if let Some(display) = candidate {
                    self.show_provisional(token, display);
                }
            }
        } else {
            worker.invalidate();
            worker.protect(None);
            self.worker = Some(worker);
        }
    }

    pub(crate) fn build_job(
        &self,
        source: Arc<model::Document>,
        edit: Option<crate::drag::ScalarDraft>,
    ) -> crate::drag::Job {
        crate::drag::Job {
            source,
            edit,
            baseline: self.last_proved.as_ref().map(|proved| proved.model.clone()),
            params: self.tess_params,
            level: self.quality.wanted(),
            curved_surfaces: self.quality.curved_surfaces(),
            gpu: crate::viewport::gpu_preview::active(),
        }
    }

    fn schedule_proof(&mut self) -> Result<(), String> {
        if !self.model.is_dirty() {
            self.sync();
            self.retain_proved_revision();
            self.refresh_display();
            self.shown_revision = self.revision;
            return Ok(());
        }
        let job = self.build_job(Arc::new(self.model.fork()), None);
        let mut worker = self.take_worker()?;
        let request = worker.invalidate();
        worker.protect(Some(request));
        self.edit_request = Some(request);
        let queued = worker.enqueue(request, job);
        self.worker = Some(worker);
        queued?;
        self.pending = Some(PendingBuild { revision: self.revision, request, candidate: None, completed: None });
        Ok(())
    }

    /// A committed revision remains owed while a newer transient edit borrows its
    /// worker. Retain its receipt, never publish it over that transient display.
    pub(crate) fn hold_proof_answer(&mut self, answer: crate::drag::Answer) {
        let Some(pending) = &mut self.pending else {
            return;
        };
        if pending.revision != self.revision || pending.request != answer.request {
            return;
        }
        match answer.kind {
            crate::drag::AnswerKind::Construction(Ok(display))
                if pending.completed.is_none()
                    && pending.candidate.as_ref().is_none_or(|shown| display.replaces(shown)) =>
            {
                pending.candidate = Some(display);
            }
            crate::drag::AnswerKind::Construction(_) => {}
            crate::drag::AnswerKind::Proved(result) => pending.completed = Some(result),
        }
    }

    pub fn poll_proof(&mut self) -> bool {
        let answers = self.worker.as_mut().map(crate::drag::Worker::answers).unwrap_or_default();
        for answer in answers {
            let Some(pending) = &self.pending else {
                continue;
            };
            if pending.revision != self.revision || pending.request != answer.request {
                continue;
            }
            let token = ViewToken { revision: pending.revision, request: pending.request, transient: false };
            match answer.kind {
                crate::drag::AnswerKind::Construction(Ok(display)) => {
                    let pending = self.pending.as_mut().expect("matched pending revision");
                    if pending.candidate.as_ref().is_some_and(|shown| !display.replaces(shown)) {
                        continue;
                    }
                    pending.candidate = Some(display.clone());
                    self.show_provisional(token, display);
                }
                crate::drag::AnswerKind::Construction(Err(message)) => self.proof_notice = Some(message),
                crate::drag::AnswerKind::Proved(result) => {
                    self.pending = None;
                    self.worker.as_mut().expect("polled worker").protect(None);
                    if let Err(message) = self.adopt_proof(result) {
                        self.fail_proof(message);
                    }
                }
            }
        }
        self.pending.is_some()
    }

    fn fail_proof(&mut self, message: String) {
        let selected = self.selection.and_then(|selection| self.selection_feature(selection));
        self.pending = None;
        if let Some(worker) = &mut self.worker {
            worker.protect(None);
        }
        self.model.stale_tracked(&message);
        self.proof_failure = Some(message);
        self.provisional = None;
        self.mesh_version += 1;
        self.sync();
        self.refresh_display();
        self.selection = selected.filter(|feature| self.feature(*feature).is_some()).map(Selection::Feature);
    }

    pub(crate) fn show_provisional(&mut self, token: ViewToken, display: CandidateDisplay) {
        if token.revision != self.revision {
            return;
        }
        if self.provisional.as_ref().is_some_and(|shown| {
            (shown.token.transient && !token.transient) || (shown.token == token && !display.replaces(&shown.display))
        }) {
            return;
        }
        let selected = self.provisional_selection();
        let same_request = self.provisional.as_ref().is_some_and(|shown| shown.token == token);
        self.provisional = Some(ProvisionalShown { token, display });
        self.mesh_version += 1;
        if let Some((feature, origins)) = selected {
            if same_request {
                self.restore_origins(feature, &origins);
            } else {
                self.selection = Some(Selection::Feature(feature));
            }
        }
    }

    pub(crate) fn discard_provisional(&mut self, token: ViewToken) {
        if self.provisional.as_ref().is_some_and(|view| view.token == token) {
            if let Some((feature, _)) = self.provisional_selection() {
                self.selection = Some(Selection::Feature(feature));
            }
            self.provisional = None;
            self.mesh_version += 1;
        }
    }

    pub fn provisional_mesh(&self) -> Option<Arc<DisplayMesh>> {
        self.provisional.as_ref().map(|view| view.display.mesh())
    }

    fn provisional_selection(&self) -> Option<(FeatureId, Vec<soliddraft_kernel_api::Origin>)> {
        let Selection::Face(face) = self.selection? else {
            return None;
        };
        let (feature, _, origins) = self.provisional.as_ref()?.display.face(face)?;
        Some((feature, origins.to_vec()))
    }

    fn restore_origins(&mut self, feature: FeatureId, origins: &[soliddraft_kernel_api::Origin]) {
        let face = self.provisional.as_ref().and_then(|view| view.display.resolve(origins));
        self.selection = Some(face.map_or(Selection::Feature(feature), Selection::Face));
    }

    fn adopt_proof(&mut self, result: Result<crate::drag::ProvedBuild, String>) -> Result<(), String> {
        // The build an open started has ended, so there is no longer one to cancel.
        self.as_opened = None;
        let proof = result?;
        self.model.rebuild_reusing(&proof.model)?;
        let selected = self.provisional_selection();
        let resolved = selected.as_ref().map(|(feature, origins)| {
            let face = proof.display.as_ref().and_then(|display| {
                unique_origin_face(
                    display.topology.faces.iter().map(|face| (face.id, face.origins.as_slice())),
                    origins,
                )
            });
            face.map_or(Selection::Feature(*feature), Selection::Face)
        });
        self.provisional = None;
        self.proof_failure = None;
        self.proof_notice = proof.display_error;
        self.sync();
        if let Some(display) = proof.display.as_ref().filter(|_| proof.checked) {
            for body in display.part.meshes.keys() {
                self.capture_display_bound(*body)?;
            }
        }
        self.retain_proved_revision();
        let depth = self.edit_depth.take();
        if let Some(display) = proof.display {
            let ReadyDisplay { part, topology, kernel_mesh, .. } =
                Arc::try_unwrap(display).unwrap_or_else(|display| (*display).clone());
            let wanted = self.quality.retarget(part.body, &topology, &self.model.settings().viewport);
            if !proof.checked {
                // The preview stays: its checked display failed, and asking again
                // would fail again.
            } else if wanted == part.params {
                self.quality.made(part.body, kernel_mesh);
            } else {
                self.quality.set_quality(&self.model.settings().viewport);
            }
            self.publish(part);
            self.shown_revision = self.revision;
            // The proof meshed its bodies at the curved-surface setting it was asked
            // with. A setting chosen while it ran meshes the other bodies again.
            if self.model.live_bodies().len() > 1 {
                self.refresh_bodies(false);
            }
        } else if self.model.body().is_none() || (proof.failure.is_some() && self.proof_notice.is_none()) {
            self.refresh_display();
            self.mesh_version += 1;
            self.shown_revision = self.revision;
        } else {
            // A display refusal does not unprove the model, or retag an old LOD
            // answer with the new body's identity.
            let message = self.proof_notice.take().map(display_unavailable);
            if let (Some(depth), Some(message)) = (depth, &message) {
                self.abandon(depth).map_err(|e| format!("{message}; {e}"))?;
                self.display_failure = Some(message.clone());
                return Ok(());
            }
            self.quality.clear();
            self.display_failure = message;
            self.mesh_version += 1;
        }
        if let Some(selection) = resolved {
            self.selection = Some(selection);
        }
        Ok(())
    }

    pub(crate) fn apply_prepared(
        &mut self,
        command: Command,
        prepared: crate::drag::PreparedBuild,
    ) -> Result<bool, String> {
        let crate::drag::PreparedBuild { worker, request, completed, candidate } = prepared;
        self.worker = Some(worker);
        if let Err(message) = self.execute_command(command, true, None) {
            let worker = self.worker.take().expect("prepared worker");
            self.return_worker(worker);
            return Err(message);
        }
        self.worker.as_mut().expect("prepared worker").protect(completed.is_none().then_some(request));
        self.edit_request = Some(request);
        if let Some(result) = completed {
            if let Err(message) = self.adopt_proof(result) {
                self.fail_proof(message);
            }
            return Ok(true);
        }
        self.pending =
            Some(PendingBuild { revision: self.revision, request, candidate: candidate.clone(), completed: None });
        if let Some(display) = candidate {
            self.show_provisional(ViewToken { revision: self.revision, request, transient: false }, display);
        }
        Ok(false)
    }

    /// Whether `command` edits a feature dimension, which rebuilds through the deferred
    /// proof the drag and the typed value use.
    pub fn edits_scalar(&self, command: &Command) -> bool {
        match command {
            // A Draft option rebuilds as a second feature, so it takes the plain path.
            Command::EditExtrude { id, params } => params.draft.is_none() && self.linked_draft(*id).is_none(),
            Command::EditCut { id, params } => params.draft.is_none() && self.linked_draft(*id).is_none(),
            Command::EditFillet { .. } | Command::EditChamfer { .. } => true,
            Command::EditFeature { kind, .. } => crate::drag::Dimension::of(kind).is_some(),
            _ => false,
        }
    }

    pub fn apply_interactive(&mut self, command: Command) -> Result<Option<FeatureId>, String> {
        if !self.edits_scalar(&command) {
            return self.apply(command);
        }
        let created = self.execute_command(command, true, None)?;
        if let Err(message) = self.schedule_proof() {
            self.fail_proof(message);
        }
        Ok(created)
    }

    pub fn undo_interactive(&mut self) -> Result<String, String> {
        if self.model.annotation_history(false) {
            return self.model.undo_deferred().map_err(|error| error.to_string());
        }
        let label = self.model.undo_deferred().map_err(|error| error.to_string())?;
        self.touch();
        if self.model.geometry_hash() == self.geometry {
            self.after_metadata_change();
            return Ok(label);
        }
        self.after_deferred_change();
        if let Err(message) = self.schedule_proof() {
            self.fail_proof(message);
        }
        Ok(label)
    }

    pub fn redo_interactive(&mut self) -> Result<String, String> {
        if self.model.annotation_history(true) {
            return self.model.redo_deferred().map_err(|error| error.to_string());
        }
        let label = self.model.redo_deferred().map_err(|error| error.to_string())?;
        self.touch();
        if self.model.geometry_hash() == self.geometry {
            self.after_metadata_change();
            return Ok(label);
        }
        self.after_deferred_change();
        if let Err(message) = self.schedule_proof() {
            self.fail_proof(message);
        }
        Ok(label)
    }

    fn after_deferred_change(&mut self) {
        let selected = self.selection.and_then(|selection| self.selection_feature(selection));
        self.revision += 1;
        self.edit_request = None;
        self.pending = None;
        self.provisional = None;
        self.proof_failure = None;
        self.proof_notice = None;
        self.display_failure = None;
        self.edit_depth = None;
        self.mesh_version += 1;
        self.sync();
        self.selection = selected.filter(|feature| self.feature(*feature).is_some()).map(Selection::Feature);
    }

    /// The part behind the interface.
    pub fn model(&self) -> &model::Document {
        &self.model
    }

    /// Runs a canonical model command and refreshes the application document.
    pub fn run_journal_command(&mut self, input: serde_json::Value) -> Result<(), String> {
        match input["op"].as_str().unwrap_or_default() {
            "app_command" => {
                self.assistant_mark = input["assistant_mark"].as_bool().unwrap_or(false);
                return self
                    .apply(serde_json::from_value(input["command"].clone()).map_err(|e| e.to_string())?)
                    .map(|_| ());
            }
            "app_undo" => return self.undo().map(|_| ()),
            "app_redo" => return self.redo().map(|_| ()),
            "app_rebuild" => {
                self.rollback = serde_json::from_value(input["rollback"].clone()).map_err(|e| e.to_string())?;
                return self.rebuild();
            }
            _ => {}
        }
        let result = self.model.run_journal_command(input);
        self.touch();
        self.after_change();
        result
    }

    pub(crate) fn into_model(self) -> model::Document {
        self.model
    }

    /// How far the fitted scan `id` lies from its part, as the fit measured it.
    pub fn scan_deviation(&self, id: FeatureId) -> Option<&soliddraft_kernel_api::scan::ScanDeviation> {
        self.model.scan_deviation(model_id(id))
    }

    /// Keeps how far the fitted scan `id` lies from the part its feature now holds.
    pub fn keep_scan_deviation(
        &mut self,
        id: FeatureId,
        deviation: soliddraft_kernel_api::scan::ScanDeviation,
    ) -> Result<(), String> {
        self.model.keep_scan_deviation(model_id(id), deviation)
    }

    pub(crate) fn reuse_builds_from(&mut self, source: &model::Document) {
        self.model.reuse_builds_from(source);
    }

    pub fn kernel(&self) -> &Arc<dyn Kernel> {
        self.model.kernel()
    }

    pub fn backend_name(&self) -> String {
        self.kernel().backend().name
    }

    /// The command log: one line per executed, undone or redone command.
    pub fn command_log(&self) -> &[String] {
        self.model.log()
    }

    pub fn feature(&self, id: FeatureId) -> Option<&Feature> {
        self.features.iter().find(|f| f.id == id)
    }

    pub fn index_of(&self, id: FeatureId) -> Option<usize> {
        self.features.iter().position(|f| f.id == id)
    }

    pub fn error_count(&self) -> usize {
        self.features.iter().filter(|f| matches!(f.status, FeatureStatus::Error(_))).count()
    }

    pub fn repair_count(&self) -> usize {
        let lost =
            |f: &Feature| !matches!(f.status, FeatureStatus::Inactive) && crate::sketch_links::lost(&f.kind).is_some();
        self.features.iter().filter(|f| matches!(f.status, FeatureStatus::NeedsRepair(_)) || lost(f)).count()
    }

    /// `body`'s display mesh with its triangles on the CPU, for what reads them once, such as
    /// a picture drawn here or an answer to a tool. A GPU preview on screen has none, so
    /// the body is meshed again on the CPU, under the same face picks.
    pub(crate) fn readable_mesh(&self, body: BodyId) -> Option<Arc<DisplayMesh>> {
        let shown = self.meshes.get(&body)?;
        if !shown.is_gpu_preview() {
            return Some(shown.clone());
        }
        let mesh = self.kernel().rendering(body, &self.tess_params);
        let mesh = mesh.map_err(|e| log::warn!("no triangles of {body:?}: {e}")).ok()?;
        let face_picks = self.picks.iter().zip(1..).filter_map(|(pick, number)| match pick {
            PickEntry::Face(_, face) => Some((*face, number)),
            _ => None,
        });
        let faces = display_faces(&mesh, &face_picks.collect(), &HashMap::new());
        Some(Arc::new(DisplayMesh { edges: shown.edges.clone(), ..faces }))
    }

    /// The triangles on screen, a GPU preview's included.
    pub fn triangle_count(&self) -> usize {
        self.meshes.values().map(|m| m.triangle_count() + m.gpu.as_ref().map_or(0, |gpu| gpu.triangle_count())).sum()
    }

    /// The feature that consumes a sketch, if any.
    pub fn consumer_of(&self, sketch: FeatureId) -> Option<FeatureId> {
        self.features.iter().find(|f| f.kind.sketch() == Some(sketch) || matches!(&f.kind,
            FeatureKind::Loft(l) if l.profiles.iter().any(|p| matches!(p, model::LoftProfile::Sketch { feature } if app_id(*feature) == sketch))
        )).map(|f| f.id)
    }

    pub fn sketch_of(&self, id: FeatureId) -> Option<&SketchFeature> {
        self.feature(id)?.sketch()
    }

    /// Index of the last feature that is built and displayed.
    pub fn display_index(&self) -> Option<usize> {
        let end = self.rollback.unwrap_or(self.features.len()).min(self.features.len());
        self.last_body(end)
    }

    /// The last feature before `end` with a body, unless a later one left none.
    fn last_body(&self, end: usize) -> Option<usize> {
        let last = (0..end).rev().find(|&i| {
            self.features[i].body_key == self.active_body && (self.features[i].body.is_some() || self.left_nothing(i))
        })?;
        self.features[last].body.is_some().then_some(last)
    }

    /// Whether feature `index` built and took the part's whole body away, as opening every
    /// face of a shell does. A feature that is suppressed, pending or failed has not.
    fn left_nothing(&self, index: usize) -> bool {
        let feature = &self.features[index];
        let id = model_id(feature.id);
        feature.status == FeatureStatus::Ok
            && !feature.suppressed
            && self.model.body_after(id).is_none()
            && self.model.body_before(id).is_some()
    }

    /// The viewport body, of [`Self::drawn_model`]. A part with a failed feature is drawn
    /// without it, and [`Self::view_notice`] says so.
    pub fn display_body(&self) -> Option<BodyId> {
        let drawn = self.drawn_model();
        if self.model.next_body() == 1 && self.active_body == 0 {
            return drawn.body();
        }
        drawn.live_bodies().into_iter().find(|(key, _)| *key == self.active_body).map(|(_, body)| body)
    }

    /// Stable body keys and kernel ids of the geometry currently on screen.
    pub(crate) fn display_bodies(&self) -> Vec<(u32, BodyId)> {
        self.drawn_model().live_bodies()
    }

    /// The running body before feature `index`.
    pub fn body_before(&self, index: usize) -> Option<BodyId> {
        self.features.get(index).and_then(|f| self.model.body_before(model_id(f.id)))
    }

    pub fn can_undo(&self) -> bool {
        self.model.undo_label().is_some()
    }

    pub fn can_redo(&self) -> bool {
        self.model.redo_label().is_some()
    }

    pub fn undo_label(&self) -> Option<&str> {
        self.model.undo_label()
    }

    pub fn redo_label(&self) -> Option<&str> {
        self.model.redo_label()
    }

    /// How many steps the undo stack holds.
    pub fn undo_depth(&self) -> usize {
        self.model.undo_depth()
    }

    /// How many steps the redo stack holds.
    pub fn redo_depth(&self) -> usize {
        self.model.redo_depth()
    }

    /// See [`model::Document::steps_back`].
    pub fn steps_back(&self) -> u64 {
        self.model.steps_back()
    }

    /// Joins the undo steps recorded since the stack was `depth` deep into one step
    /// called `label`, so the commands of an assistant proposal undo together.
    pub fn group_undo(&mut self, depth: usize, label: String) {
        self.model.group_undo(depth, label);
    }

    /// Puts the part back as it was when the undo stack was `depth` deep and forgets
    /// the steps since, leaving nothing to redo.
    pub fn abandon(&mut self, depth: usize) -> Result<(), String> {
        self.model.abandon(depth).map_err(|e| e.to_string())?;
        self.after_change();
        Ok(())
    }

    /// Abandons the steps since `depth`, and those since `drawn` too if the part at
    /// `depth` cannot be displayed either. With nothing drawn to return to, the part at
    /// `depth` may not display, and `retained` stays on screen at its own revision.
    fn withdraw(
        &mut self,
        depth: usize,
        drawn: Option<usize>,
        retained: Option<(PartDisplay, u64)>,
    ) -> Result<(), String> {
        // The history goes back as the command found it, with what redo held then.
        self.model.withdraw(depth).map_err(|e| e.to_string())?;
        self.after_change();
        match drawn {
            Some(drawn) if drawn < depth && self.display_failure.is_some() => {
                // Back to the part on screen, with the history as it was there.
                self.model.withdraw(drawn).map_err(|e| e.to_string())?;
                self.model.count_step_back();
                self.after_change();
                Ok(())
            }
            Some(_) => Ok(()),
            None => {
                if self.display_failure.is_some()
                    && let Some((shown, revision)) = retained
                {
                    self.keep_shown(shown, revision);
                }
                Ok(())
            }
        }
    }

    /// The display on screen and the revision it was drawn at, when that is not the
    /// current revision, as after an undo the viewport could not draw.
    fn retained_display(&self) -> Option<(PartDisplay, u64)> {
        let body = self.shown.filter(|_| self.shown_revision != self.revision)?;
        if !self.meshes.contains_key(&body) {
            return None;
        }
        let shown = PartDisplay {
            body,
            params: self.tess_params,
            meshes: self.meshes.clone(),
            picks: self.picks.clone(),
            faces: self.faces.clone(),
            edges: self.edges.clone(),
        };
        Some((shown, self.shown_revision))
    }

    /// Puts a display back on screen without calling it the current model: the displayed
    /// revision stays the one it was drawn at.
    fn keep_shown(&mut self, shown: PartDisplay, revision: u64) {
        self.recent.retain(|s| s.body != shown.body);
        self.publish(shown);
        self.shown_revision = revision;
    }

    /// Puts one revision's display on screen whole: each body's mesh with the names and
    /// the pick table it was made with, so a pick number always means an entity of the
    /// mesh shown.
    fn publish(&mut self, display: PartDisplay) {
        let PartDisplay { body, params, meshes, picks, faces, edges } = display;
        self.tess_params = params;
        self.meshes = meshes;
        self.faces = faces;
        self.edges = edges;
        self.picks = picks;
        self.shown = Some(body);
        self.apply_appearances();
        self.mesh_version += 1;
    }

    /// Publishes a display made of every live body, or records why there is none. A
    /// headless document keeps its names and picks and draws nothing. When the checked
    /// display failed, `fallback` makes the bodies' previews: a built body is always drawn.
    fn publish_ready(
        &mut self,
        ready: Result<Option<ReadyDisplay>, String>,
        fallback: impl FnOnce() -> Result<Option<ReadyDisplay>, String>,
    ) {
        let ready = ready.or_else(|error| match fallback() {
            Ok(Some(display)) => {
                log::warn!("the checked display failed; the preview stays: {error}");
                Ok(Some(display))
            }
            _ => Err(error),
        });
        match ready {
            Ok(Some(mut display)) => {
                if self.headless {
                    display.part.meshes.clear();
                }
                self.publish(display.part);
            }
            Ok(None) => {}
            Err(message) => self.display_failure = Some(display_unavailable(message)),
        }
    }

    /// Adds a line to the command log.
    pub fn log_note(&mut self, line: impl Into<String>) {
        self.model.log_note(line);
    }

    /// While on, every feature a command adds carries the assistant's mark in the tree.
    pub fn set_assistant_mark(&mut self, on: bool) {
        self.assistant_mark = on;
    }

    pub fn undo(&mut self) -> Result<String, String> {
        // Once history moves, the drag under way never applies, even if Redo brings
        // the part back to where it began.
        self.void_appearance_gesture();
        if self.model.annotation_history(false) {
            return self.model.undo_deferred().map_err(|error| error.to_string());
        }
        let journal = self.model.journal_command(|| serde_json::json!({"op":"app_undo"}));
        journal.finish((|| {
            let label = self.model.undo_deferred().map_err(|e| e.to_string())?;
            if self.model.geometry_hash() != self.geometry {
                self.model.rebuild();
            }
            self.touch();
            self.after_change();
            Ok(label)
        })())
    }

    pub fn redo(&mut self) -> Result<String, String> {
        self.void_appearance_gesture();
        if self.model.annotation_history(true) {
            return self.model.redo_deferred().map_err(|error| error.to_string());
        }
        let journal = self.model.journal_command(|| serde_json::json!({"op":"app_redo"}));
        journal.finish((|| {
            let label = self.model.redo_deferred().map_err(|e| e.to_string())?;
            if self.model.geometry_hash() != self.geometry {
                self.model.rebuild();
            }
            self.touch();
            self.after_change();
            Ok(label)
        })())
    }

    /// Runs a command as one undo entry and rebuilds. Returns the id of a
    /// feature the command created. A created feature that fails to build stays
    /// in the tree with its error, and the error comes back here too.
    pub fn apply(&mut self, command: Command) -> Result<Option<FeatureId>, String> {
        self.execute_command(command, false, None)
    }

    /// Applies a feature form's OK. A feature the kernel refuses is withdrawn, new or
    /// edited, so the form can stay open with the reason and the tree gains no failed row.
    pub fn apply_form(&mut self, command: Command) -> Result<Option<FeatureId>, String> {
        let edited = match &command {
            Command::EditFeature { id, .. }
            | Command::EditExtrude { id, .. }
            | Command::EditRevolve { id, .. }
            | Command::EditCut { id, .. }
            | Command::EditFillet { id, .. }
            | Command::EditChamfer { id, .. }
            | Command::EditHoleWithSketch { id, .. } => Some(*id),
            _ => None,
        };
        self.execute_command(command, false, Some(edited))
    }

    /// `form` is `Some` for a form's OK, holding the feature it edits, if any: a refused
    /// feature is then withdrawn.
    fn execute_command(
        &mut self,
        command: Command,
        deferred: bool,
        form: Option<Option<FeatureId>>,
    ) -> Result<Option<FeatureId>, String> {
        let journal = self.model.journal_command(|| {
            serde_json::json!({
                "op":"app_command", "command":command, "assistant_mark":self.assistant_mark
            })
        });
        journal.finish((|| {
            let label = command.label();
            let rounding = matches!(command, Command::AddFillet { .. } | Command::AddChamfer { .. });
            let depth = self.model.undo_depth();
            // Rolling back helps only when the part on screen can come back.
            let showing = self.display_body().is_none() || !self.meshes.is_empty();
            let drawn = self.edit_depth.or((showing && self.shown_revision == self.revision).then_some(depth));
            let retained = if deferred || drawn.is_some() { None } else { self.retained_display() };
            let commands = self.to_model(command)?;
            let batch = model::Command::Batch { label, commands };
            let edited = form.flatten();
            // A form's feature, and a fillet or chamfer, is built in a fork first. A refused
            // one then leaves the part and its history as they were, redo included.
            let staged = if !deferred && !self.unbuilt && (rounding || form.is_some()) {
                let mut fork = self.model.fork();
                let done = fork.execute(batch.clone()).map_err(|e| refused(&fork, e))?;
                let made = done.created.into_iter().chain(edited.map(model_id));
                if let Some(why) = form_features(&fork, made).into_iter().find_map(|id| refusal(&fork, id)) {
                    return Err(why);
                }
                Some(fork)
            } else {
                None
            };
            let done = self.model.execute_deferred(batch).map_err(|e| refused(&self.model, e))?;
            let deferred = deferred || self.unbuilt && self.model.owes_a_body();
            if !deferred && self.model.geometry_hash() != self.geometry {
                // The fork built exactly these definitions; anything else builds again.
                if staged.is_none_or(|fork| self.model.rebuild_reusing(&fork).is_err()) {
                    self.model.rebuild();
                }
            }
            self.touch();
            if deferred {
                self.after_deferred_change();
                self.edit_depth = drawn;
            } else {
                self.after_change();
            }
            let created = done.created.map(app_id);
            if let Some(feature) = created.and_then(|id| self.feature(id)) {
                self.active_body = feature.body_key;
            }
            // A form's feature fails when it or its Draft option does.
            let refused =
                created.into_iter().chain(edited).chain(edited.and_then(|id| self.linked_draft(id))).find_map(|id| {
                    match self.feature(id).map(|f| f.status.clone()) {
                        Some(FeatureStatus::Error(msg)) => Some(msg),
                        _ => None,
                    }
                });
            // A new extrusion's Draft option is created last; the extrusion stands for both.
            let created = created.map(|id| self.draft_owner(id).unwrap_or(id));
            if !deferred && let Some(msg) = refused {
                // A refused fillet or chamfer is rolled back, as the command tools do: left
                // red, it would block every later edge and face reference. A form's refused
                // feature is too: the form stays open with the reason instead.
                if rounding || form.is_some() {
                    self.withdraw(depth, drawn, retained).map_err(|e| format!("{msg}; {e}"))?;
                }
                return Err(msg);
            }
            // A body with no display mesh would leave the viewport empty, so it does not
            // replace the part on screen.
            if !deferred
                && showing
                && let Some(message) = self.display_failure.take()
            {
                self.withdraw(depth, drawn, retained).map_err(|e| format!("{message}; {e}"))?;
                self.display_failure = Some(message.clone());
                return Err(message);
            }
            Ok(created)
        })())
    }

    /// The model commands for one panel command.
    /// `base` followed by the commands for its Draft option, when it has or had one.
    fn with_draft_option(
        &self,
        mut base: Vec<model::Command>,
        target: Option<FeatureId>,
        draft: Option<ExtrudeDraft>,
    ) -> Result<Vec<model::Command>, String> {
        if draft.is_none() && target.and_then(|id| self.linked_draft(id)).is_none() {
            return Ok(base);
        }
        let linked = self.linked_draft_commands(&base, target, draft)?;
        if let Some(model::Command::DeleteFeature { .. }) = linked.first() {
            // The old draft goes before the edit that could leave its faces behind.
            let mut commands = linked;
            commands.append(&mut base);
            return Ok(commands);
        }
        // An edited draft keeps its identity, body and place: the batch builds once, after
        // both edits, so the old faces are never built under the new extrusion.
        base.extend(linked);
        Ok(base)
    }

    fn to_model(&self, command: Command) -> Result<Vec<model::Command>, String> {
        // A feature joins the body of its sketch, or the active body. One that does not
        // merge its result starts a new body when that body already has a solid.
        let add_merged = |kind: model::FeatureKind, via_assistant: bool, merge: bool| {
            let sketch = match &kind {
                model::FeatureKind::Extrude(model::ExtrudeFeature {
                    profile: model::ProfileSource::Sketch { feature },
                    ..
                }) => Some(*feature),
                model::FeatureKind::Revolve(r) => Some(r.sketch),
                model::FeatureKind::Sweep(s) => Some(s.sketch),
                _ => None,
            };
            let mut body = sketch.and_then(|id| self.model.feature(id)).map_or(self.active_body, |f| f.body);
            if !merge && self.model.features().iter().any(|f| f.body == body && makes_solid(&f.kind)) {
                body = self.model.next_body();
            }
            if body != 0 {
                model::Command::AddFeatureInBody {
                    body,
                    kind,
                    via_assistant: via_assistant || self.assistant_mark,
                    position: None,
                }
            } else {
                model::Command::AddFeature {
                    kind,
                    name: None,
                    position: None,
                    via_assistant: via_assistant || self.assistant_mark,
                }
            }
        };
        let add = |kind: model::FeatureKind, via_assistant: bool| add_merged(kind, via_assistant, true);
        let edit =
            |id: FeatureId, kind: &FeatureKind| model::Command::EditFeature { id: model_id(id), kind: kind.to_model() };
        Ok(match command {
            Command::Track { name, source, check } => vec![model::Command::Track { name, source, check }],
            Command::AddConfiguration { name } => vec![model::Command::AddConfiguration { name }],
            Command::SetConfigurationValue { configuration, name, expression } => {
                vec![model::Command::SetConfigurationValue { configuration, name, expression }]
            }
            Command::ActivateConfiguration { name } => vec![model::Command::ActivateConfiguration { name }],
            Command::EditParameters(edit) => vec![model::Command::EditParameters { edit }],
            Command::SetConfigurationGrid { grid } => vec![model::Command::SetConfigurationGrid { grid }],
            Command::SetValue { name, expression } => vec![model::Command::SetValue { name, expression }],
            Command::LinkSketchValues { id, constraints, name, value } => {
                crate::sketch_values::commands(&self.model, model_id(id), &constraints, &name, value, false)?
            }
            Command::UnlinkSketchValues { id, constraints } => {
                crate::sketch_values::commands(&self.model, model_id(id), &constraints, "", None, true)?
            }
            Command::Drive { input, expression } => vec![model::Command::Drive { input, expression }],
            Command::RenameValue { name, to } => vec![model::Command::RenameValue { name, to }],
            Command::SetValueCell { configuration, name, expression } => {
                vec![model::Command::SetValueCell { configuration, name, expression }]
            }
            Command::SetValueCells { configuration, cells } => cells
                .into_iter()
                .map(|(name, expression)| model::Command::SetValueCell {
                    configuration: configuration.clone(),
                    name,
                    expression: Some(expression),
                })
                .collect(),
            Command::RemoveValue { name } => vec![model::Command::RemoveValue { name }],
            Command::AddSketch { plane } => {
                let mut sketch = Sketch::new();
                sketch::solve::solve(&mut sketch, None, true);
                vec![add(FeatureKind::Sketch(SketchFeature { plane, sketch }).to_model(), false)]
            }
            Command::EditSketch { id, mut sketch } => {
                let f = self.feature(id).ok_or("no such feature")?;
                let FeatureKind::Sketch(s) = &f.kind else { return Err("not a sketch".into()) };
                sketch.normalise();
                sketch::solve::solve(&mut sketch, None, true);
                vec![edit(id, &FeatureKind::Sketch(SketchFeature { plane: s.plane.clone(), sketch }))]
            }
            Command::AddExtrude { params, via_assistant } => {
                params.choices.to_model()?;
                let (draft, merge) = (params.draft, params.merge);
                let base = vec![add_merged(FeatureKind::Extrude(params).to_model(), via_assistant, merge)];
                self.with_draft_option(base, None, draft)?
            }
            Command::EditExtrude { id, params } => {
                params.choices.to_model()?;
                let draft = params.draft;
                // The Draft option moves with its extrusion, unless the edit removes it.
                let mut base = self.merge_commands(id, params.merge);
                if draft.is_none()
                    && let Some(linked) = self.linked_draft(id)
                {
                    base.retain(|c| !matches!(c, model::Command::MoveToBody { id, .. } if *id == model_id(linked)));
                }
                base.push(edit(id, &FeatureKind::Extrude(params)));
                self.with_draft_option(base, Some(id), draft)?
            }
            Command::AddRevolve { revolve, merge } => {
                vec![add_merged(FeatureKind::Revolve(revolve).to_model(), false, merge)]
            }
            Command::EditRevolve { id, revolve, merge } => {
                let mut commands = self.merge_commands(id, merge);
                commands.push(edit(id, &FeatureKind::Revolve(revolve)));
                commands
            }
            Command::AddCut { params } => {
                params.choices.to_model()?;
                let draft = params.draft;
                self.with_draft_option(vec![add(FeatureKind::Cut(params).to_model(), false)], None, draft)?
            }
            Command::EditCut { id, params } => {
                params.choices.to_model()?;
                let draft = params.draft;
                self.with_draft_option(vec![edit(id, &FeatureKind::Cut(params))], Some(id), draft)?
            }
            Command::AddFillet { params } => vec![add(FeatureKind::Fillet(params).to_model(), false)],
            Command::EditFillet { id, params } => vec![edit(id, &FeatureKind::Fillet(params))],
            Command::AddChamfer { params } => vec![add(FeatureKind::Chamfer(params).to_model(), false)],
            Command::EditChamfer { id, params } => vec![edit(id, &FeatureKind::Chamfer(params))],
            // A filled path is a sheet in a body of its own.
            Command::AddFeature(kind @ FeatureKind::Shape(soliddraft_kernel_api::ShapeEdit::Fill { .. })) => {
                vec![add_merged(kind.to_model(), false, false)]
            }
            Command::AddFeature(kind) => vec![add(kind.to_model(), false)],
            Command::AddHoleWithSketch { mut sketch, mut hole } => {
                sketch::solve::solve(&mut sketch, None, true);
                let sketch_id = self.model.next_feature_id();
                hole.sketch = Some(sketch_id);
                let sk_kind = model::FeatureKind::Sketch(model::SketchFeature {
                    plane: model::SketchPlane::Face { face: hole.face.clone() },
                    sketch,
                });
                vec![add(sk_kind, false), add(model::FeatureKind::Hole(hole), false)]
            }
            Command::EditHoleWithSketch { id, sketch_id, mut sketch, mut hole } => {
                sketch::solve::solve(&mut sketch, None, true);
                let sk_kind = model::FeatureKind::Sketch(model::SketchFeature {
                    plane: model::SketchPlane::Face { face: hole.face.clone() },
                    sketch,
                });
                let id = model_id(id);
                let sketch_id = model_id(sketch_id);
                let position = self.model.index_of(id).ok_or("The hole no longer exists")?;
                let feature = &self.model.features()[position];
                let model::FeatureKind::Hole(previous) = &feature.kind else {
                    return Err("The feature is no longer a hole".into());
                };
                let sketch_command = match previous.sketch {
                    Some(saved) if saved == sketch_id => model::Command::EditFeature { id: sketch_id, kind: sk_kind },
                    None if sketch_id == self.model.next_feature_id() => model::Command::AddFeatureInBody {
                        body: feature.body,
                        via_assistant: false,
                        kind: sk_kind,
                        position: Some(position),
                    },
                    _ => return Err("The hole's position sketch has changed".into()),
                };
                hole.sketch = Some(sketch_id);
                vec![sketch_command, model::Command::EditFeature { id, kind: model::FeatureKind::Hole(hole) }]
            }
            Command::ImportBodies(imports) => {
                if imports.is_empty() {
                    return Err("The file contains no solid bodies.".into());
                }
                let refusal = "This part cannot hold more bodies. Import the file into a new part.";
                let count = u32::try_from(imports.len()).map_err(|_| refusal)?;
                let first = if self.model.live_bodies().iter().any(|(key, _)| *key == self.active_body) {
                    self.model.next_body()
                } else {
                    self.active_body
                };
                let next = self.model.next_body().max(first.checked_add(1).ok_or(refusal)?);
                // Reserve the next-free identity too.
                next.checked_add(count - 1).ok_or(refusal)?;
                imports
                    .into_iter()
                    .enumerate()
                    .map(|(index, import)| model::Command::AddFeatureInBody {
                        body: if index == 0 { first } else { next + (index as u32 - 1) },
                        kind: model::FeatureKind::ImportStep(import),
                        via_assistant: self.assistant_mark,
                        position: None,
                    })
                    .collect()
            }
            Command::ReplaceImportFile(edits) => {
                edits.into_iter().map(|(id, kind)| model::Command::EditFeature { id: model_id(id), kind }).collect()
            }
            Command::FollowContext { part, edits } => {
                if part != self.model.id() {
                    return Err("This in-context update was read for another part; it is not applied here.".into());
                }
                let mut out = Vec::with_capacity(edits.len());
                for (id, before, after) in edits {
                    if self.model.feature(model_id(id)).map(|f| &f.kind) != Some(&before) {
                        return Err("A sketch changed after its in-context reference was read; it is read again when the assembly changes.".into());
                    }
                    out.push(model::Command::EditFeature { id: model_id(id), kind: after });
                }
                out
            }
            Command::Delink { sketch, component } => {
                let of = |f: &&model::Feature| sketch.is_none_or(|id| model_id(id) == f.id);
                let edits: Vec<model::Command> = self
                    .model
                    .features()
                    .iter()
                    .filter(of)
                    .filter_map(|f| {
                        let from = component.as_ref().map(|(assembly, path)| (assembly.as_str(), path.as_str()));
                        let kind = model::context::delinked(&f.kind, from)?;
                        Some(model::Command::EditFeature { id: f.id, kind })
                    })
                    .collect();
                if edits.is_empty() {
                    return Err("There is no in-context reference to delink.".into());
                }
                edits
            }
            Command::EditFeature { id, kind } => {
                if kind.is_plane() {
                    let target = self.index_of(id).ok_or("no such reference plane")?;
                    let reads = kind.to_model().dependencies();
                    if reads.iter().any(|id| self.model.index_of(*id).is_some_and(|i| i >= target)) {
                        return Err("Choose a source above this plane in the feature tree".into());
                    }
                }
                vec![edit(id, &kind)]
            }
            Command::DeleteFeature(id) => {
                let index = self.index_of(id).ok_or("no such feature")?;
                // Deleting a feature also deletes the sketch it absorbed, and
                // deleting a sketch deletes the features that consume it.
                let mut doomed = vec![id];
                if let Some(s) = self.features[index].kind.sketch()
                    && self.feature(s).is_some_and(|f| f.is_sketch())
                {
                    doomed.push(s);
                }
                if self.features[index].is_sketch() {
                    doomed.extend(self.features.iter().filter(|f| f.kind.sketch() == Some(id)).map(|f| f.id));
                }
                // A Draft option goes first, before the feature its faces belong to.
                let drafts: Vec<FeatureId> = doomed.iter().filter_map(|id| self.linked_draft(*id)).collect();
                drafts.into_iter().chain(doomed).map(|id| model::Command::DeleteFeature { id: model_id(id) }).collect()
            }
            Command::Rename { id, name } => {
                let name = name.trim().to_owned();
                if name.is_empty() {
                    return Err("a name cannot be empty".into());
                }
                vec![model::Command::RenameFeature { id: model_id(id), name }]
            }
            Command::RenamePlane { plane, name } => {
                vec![model::Command::RenameDatumPlane { datum: plane.to_model(), name }]
            }
            Command::Suppress { id, suppressed } => {
                let f = self.feature(id).ok_or("no such feature")?;
                // A sketch's consumers go with it.
                let mut ids = vec![id];
                if f.is_sketch() {
                    ids.extend(self.features.iter().filter(|g| g.kind.sketch() == Some(id)).map(|g| g.id));
                }
                let drafts: Vec<FeatureId> = ids.iter().filter_map(|id| self.linked_draft(*id)).collect();
                ids.extend(drafts);
                ids.into_iter().map(|id| model::Command::SetSuppressed { id: model_id(id), suppressed }).collect()
            }
            Command::Reorder { id, index } => {
                let mut order: Vec<FeatureId> = self.features.iter().map(|f| f.id).collect();
                let from = order.iter().position(|x| *x == id).ok_or("no such feature")?;
                order.remove(from);
                let index = index.min(order.len());
                order.insert(index, id);
                // Keep a sketch ahead of its consumer and the consumer after its sketch.
                if let Some(s) = self.feature(id).and_then(|f| f.kind.sketch())
                    && let Some(si) = order.iter().position(|x| *x == s)
                    && si > index
                {
                    let sk = order.remove(si);
                    order.insert(index, sk);
                }
                if self.feature(id).is_some_and(|f| f.is_sketch())
                    && let Some(c) = self.consumer_of(id)
                    && let (Some(ci), Some(si)) =
                        (order.iter().position(|x| *x == c), order.iter().position(|x| *x == id))
                    && ci < si
                {
                    let cf = order.remove(ci);
                    order.insert(si, cf);
                }
                // Placing each feature in turn keeps every step in a valid order.
                let mut moves = Vec::new();
                let mut current: Vec<FeatureId> = self.features.iter().map(|f| f.id).collect();
                for (i, want) in order.iter().enumerate() {
                    let at = current.iter().position(|x| x == want).expect("same features");
                    if at != i {
                        current.remove(at);
                        current.insert(i, *want);
                        moves.push(model::Command::MoveFeature { id: model_id(*want), position: i });
                    }
                }
                moves
            }
            Command::Rollback(count) => {
                let before = count.and_then(|c| self.features.get(c)).map(|f| model_id(f.id));
                vec![model::Command::RollTo { before }]
            }
            Command::Repair { id, index, replacement } => {
                let f = self.model.feature(model_id(id)).ok_or("no such feature")?;
                let mut kind = f.kind.clone();
                match (&mut kind, replacement) {
                    (
                        kind @ (model::FeatureKind::Rib(_)
                        | model::FeatureKind::Boss(_)
                        | model::FeatureKind::Lip(_)
                        | model::FeatureKind::Snap(_)),
                        replacement,
                    ) => {
                        let mut part = crate::plastic::Plastic::of(kind).ok_or("no such reference")?;
                        match replacement {
                            EntityRef::Face(face) if index == 0 => part.set_face(face),
                            EntityRef::Plane { plane: model::SketchPlane::Feature { feature, .. }, .. }
                                if index == 1
                                    && self.model.parting().is_some_and(|(parting, _)| parting == feature) =>
                            {
                                part.set_parting(feature)
                            }
                            _ => return Err("Choose the part's parting plane".into()),
                        }
                        *kind = part.to_model();
                    }
                    (
                        model::FeatureKind::ReferencePlane(p)
                        | model::FeatureKind::Parting(model::plastic::PartingFeature { plane: p, .. }),
                        EntityRef::Plane { mut plane, .. },
                    ) if index == 0 => {
                        match &mut plane {
                            model::SketchPlane::Datum { offset, .. }
                            | model::SketchPlane::Feature { offset, .. }
                            | model::SketchPlane::FaceOffset { offset, .. }
                            | model::SketchPlane::Context { offset, .. } => *offset = p.offset(),
                            _ => {}
                        }
                        *p = plane;
                    }
                    (
                        model::FeatureKind::ReferencePlane(p)
                        | model::FeatureKind::Parting(model::plastic::PartingFeature { plane: p, .. }),
                        EntityRef::Face(face),
                    ) if index == 0 => {
                        *p = model::SketchPlane::FaceOffset { face, offset: p.offset() };
                    }
                    (model::FeatureKind::Sketch(s), EntityRef::Plane { mut plane, .. }) if index == 0 => {
                        match &mut plane {
                            model::SketchPlane::Datum { offset, .. }
                            | model::SketchPlane::Feature { offset, .. }
                            | model::SketchPlane::FaceOffset { offset, .. }
                            | model::SketchPlane::Context { offset, .. } => *offset = s.plane.offset(),
                            _ => {}
                        }
                        s.plane = plane;
                    }
                    (model::FeatureKind::Slot(s), EntityRef::Plane { plane, .. }) if index == 0 => {
                        s.plane = match plane {
                            model::SketchPlane::Datum { datum, offset } => model::PlaneRef::Datum { datum, offset },
                            model::SketchPlane::Feature { feature, .. } => model::PlaneRef::Feature { feature },
                            _ => return Err("choose a reference plane".into()),
                        };
                    }
                    (model::FeatureKind::Slot(s), EntityRef::Face(face)) if index == 0 => {
                        s.plane = model::PlaneRef::Face { face };
                    }
                    (model::FeatureKind::Mirror(m), EntityRef::Plane { plane, .. }) if index == 0 => {
                        m.plane = match plane {
                            model::SketchPlane::Datum { datum, offset } => model::PlaneRef::Datum { datum, offset },
                            model::SketchPlane::Feature { feature, .. } => model::PlaneRef::Feature { feature },
                            _ => return Err("choose a reference plane".into()),
                        };
                    }
                    (model::FeatureKind::Sketch(s), EntityRef::Face(face)) if index == 0 => {
                        let offset = s.plane.offset();
                        s.plane = if offset == 0.0 {
                            model::SketchPlane::Face { face }
                        } else {
                            model::SketchPlane::FaceOffset { face, offset }
                        };
                    }
                    (model::FeatureKind::Fillet(b) | model::FeatureKind::Chamfer(b), EntityRef::Edge(edge)) => {
                        *b.edges.get_mut(index).ok_or("no such reference")? = edge;
                    }
                    (model::FeatureKind::EdgeFlange(e), EntityRef::Edge(edge)) if index == 0 => *e.edge = edge,
                    (model::FeatureKind::Thread(t), EntityRef::Edge(edge)) if index == 0 => *t.edge = edge,
                    (model::FeatureKind::Hole(h), EntityRef::Face(face)) if index == 0 => h.face = face,
                    (model::FeatureKind::Mirror(m), EntityRef::Face(face)) if index == 0 => {
                        m.plane = model::PlaneRef::Face { face };
                    }
                    (model::FeatureKind::Thicken(s), EntityRef::Face(face)) => {
                        *s.faces.get_mut(index).ok_or("no such reference")? = face;
                    }
                    (model::FeatureKind::Wrap(w), EntityRef::Face(face)) if index == 0 => w.face = Some(face),
                    (
                        model::FeatureKind::Shape(soliddraft_kernel_api::ShapeEdit::ImprintPath { faces, .. }),
                        EntityRef::Face(face),
                    ) => {
                        *faces.get_mut(index).ok_or("no such reference")? = face;
                    }
                    (
                        model::FeatureKind::Shape(soliddraft_kernel_api::ShapeEdit::FillFace { face: saved }),
                        EntityRef::Face(face),
                    ) if index == 0 => {
                        *saved = Some(face);
                    }
                    (
                        model::FeatureKind::Lattice(model::LatticeFeature { radius_mm: Some(grade), .. }),
                        EntityRef::Face(face),
                    )
                    | (model::FeatureKind::Gyroid(model::GyroidFeature { level: grade, .. }), EntityRef::Face(face)) => {
                        let faces = grade.picked_faces_mut().ok_or("no such reference")?;
                        *faces.get_mut(index).ok_or("no such reference")? = face;
                    }
                    (model::FeatureKind::Shell(s), EntityRef::Face(face)) => {
                        let model::ShellOpenings::Faces(faces) = &mut s.open_faces else {
                            return Err("no such reference".into());
                        };
                        *faces.get_mut(index).ok_or("no such reference")? = face;
                    }
                    (model::FeatureKind::DirectFace(d), EntityRef::Face(face)) if index == 0 => {
                        d.face = Some(face);
                    }
                    (model::FeatureKind::DirectFace(d), EntityRef::Face(face)) if index == 1 => {
                        let model::DirectFaceOperation::Replace { support, plane } = &mut d.edit else {
                            return Err("no such reference".into());
                        };
                        *support = Some(face);
                        *plane = None;
                    }
                    (model::FeatureKind::Draft(d), EntityRef::Face(face)) if index < d.faces.len() => {
                        d.faces[index] = face;
                    }
                    (model::FeatureKind::Draft(d), EntityRef::Face(face)) if index == d.faces.len() => {
                        d.neutral = model::PlaneRef::Face { face };
                    }
                    (model::FeatureKind::Draft(d), EntityRef::Face(face)) if index == d.faces.len() + 1 => {
                        d.pull = Some(model::PullRef::Face { face });
                    }
                    (model::FeatureKind::Draft(d), EntityRef::Edge(edge)) if index == d.faces.len() + 1 => {
                        d.pull = Some(model::PullRef::Edge { edge });
                    }
                    (model::FeatureKind::Extrude(e), EntityRef::Face(face)) if index == 0 => {
                        e.end = model::EndCondition::UpToFace { face };
                    }
                    (model::FeatureKind::Extrude(e), EntityRef::Face(face)) if index == 1 => {
                        e.options.from = Some(model::ExtrudeStart::Surface { plane: model::PlaneRef::Face { face } });
                    }
                    (model::FeatureKind::Extrude(e), EntityRef::Plane { plane, .. }) if index == 1 => {
                        let plane = match plane {
                            model::SketchPlane::Datum { datum, offset } => model::PlaneRef::Datum { datum, offset },
                            model::SketchPlane::Feature { feature, offset: 0.0 } => {
                                model::PlaneRef::Feature { feature }
                            }
                            _ => return Err("choose a reference plane or a planar face".into()),
                        };
                        e.options.from = Some(model::ExtrudeStart::Surface { plane });
                    }
                    (model::FeatureKind::Extrude(e), EntityRef::Face(face)) if index == 2 => {
                        e.options.direction2 = Some(model::EndCondition::UpToFace { face });
                    }
                    _ => return Err("the replacement is the wrong kind of entity".into()),
                }
                vec![model::Command::EditFeature { id: model_id(id), kind }]
            }
        })
    }

    /// Holds the rollback bar as the user left it for saving and recovery copies, while a
    /// view such as an editor rolls the part back further.
    pub fn hold_rollback(&mut self) {
        self.model.hold_rollback();
    }

    /// Ends the hold once the view has put the bar back.
    pub fn release_rollback(&mut self) {
        self.model.release_rollback();
    }

    /// Ends a view's hold and puts the rollback bar back where the user left it: where
    /// it stood when the view opened, or where the user moved it while the view was open.
    pub fn end_rollback_view(&mut self) {
        let Some(held) = self.model.held_rollback() else { return };
        self.rollback = held.and_then(|id| self.index_of(app_id(id)));
        self.model.release_rollback();
        let _ = self.rebuild();
    }

    /// Pushes the display rollback to the model and rebuilds what it changed.
    /// The model caches every feature's body, so this rebuilds only from the
    /// first feature whose state moved.
    pub fn rebuild(&mut self) -> Result<(), String> {
        let journal = self.model.journal_command(|| serde_json::json!({"op":"app_rebuild", "rollback":self.rollback}));
        journal.finish({
            let before = self.rollback.and_then(|c| self.features.get(c)).map(|f| model_id(f.id));
            self.model.set_rollback(before);
            self.display_failure = None;
            self.after_change();
            match self.features.iter().find_map(|f| match &f.status {
                FeatureStatus::Error(e) => Some(format!("{}: {e}", f.name)),
                _ => None,
            }) {
                Some(e) => Err(e),
                None => Ok(()),
            }
        })
    }

    /// Mirrors the model and refreshes the display, keeping the selection by name.
    fn after_change(&mut self) {
        if self.model.next_body() > 1 || self.active_body != 0 {
            let bodies = self.model.live_bodies();
            let authored = self.model.features().iter().any(|f| f.body == self.active_body);
            let consumed = self.model.features().iter().any(|f| {
                matches!(f.kind, model::FeatureKind::Combine { tool, .. } if tool == self.active_body)
                    && self.model.status(f.id) == Some(&model::FeatureStatus::Ok)
            });
            if !bodies.iter().any(|(key, _)| *key == self.active_body)
                && (!authored || consumed)
                && let Some((key, _)) = bodies.first()
            {
                self.active_body = *key;
            }
        }
        if self.model.geometry_hash() == self.geometry {
            self.after_metadata_change();
            return;
        }
        if let Some(worker) = &mut self.worker {
            worker.invalidate();
        }
        self.pending = None;
        self.provisional = None;
        if let Some(worker) = &mut self.worker {
            worker.protect(None);
        }
        self.proof_failure = None;
        self.proof_notice = None;
        self.display_failure = None;
        self.edit_depth = None;
        self.revision += 1;
        self.edit_request = None;
        let previous_selection = self.selection.and_then(|s| self.describe(s)).map(|i| (i.feature, i.title));
        self.sync();
        self.retain_proved_revision();
        self.refresh_display();
        // A table change can keep the mesh and still give the drawing a new source.
        if self.table_edits != self.model.table_edits() {
            self.table_edits = self.model.table_edits();
            self.mesh_version += 1;
        }
        if !self.model.is_dirty() {
            self.shown_revision = self.revision;
        }
        self.restore_selection(previous_selection);
    }

    fn after_metadata_change(&mut self) {
        // Identical parameter edits dirty the model without changing its geometry.
        if !self.model.is_dirty() || (self.pending.is_none() && self.proof_failure.is_none()) {
            self.model.rebuild();
        }
        let previous = self.revision;
        let selection = self.selection.and_then(|s| self.describe(s)).map(|i| (i.feature, i.title));
        let pending = self.pending.is_some();
        if pending {
            if let Some(worker) = &mut self.worker {
                worker.invalidate();
            }
            self.pending = None;
        }
        self.provisional = None;
        self.revision += 1;
        self.sync();
        if pending && let Err(message) = self.schedule_proof() {
            self.fail_proof(message);
        }
        self.retain_proved_revision();
        self.refresh_display();
        if self.table_edits != self.model.table_edits() {
            self.table_edits = self.model.table_edits();
            self.mesh_version += 1;
        }
        if self.shown_revision == previous && !self.proof_pending() && self.proof_failure.is_none() {
            self.shown_revision = self.revision;
        }
        self.restore_selection(selection);
    }

    /// Copies the model's tree into the panels' shape.
    fn sync(&mut self) {
        self.geometry = self.model.geometry_hash();
        let m = &self.model;
        let bounded = self.bounded_answers.get(&self.geometry);
        let active = m.active_count();
        let pending_from = if m.is_dirty() {
            self.last_proved.as_ref().map_or(0, |proved| {
                proved
                    .model
                    .features()
                    .iter()
                    .zip(m.features())
                    .position(|(before, after)| {
                        before.id != after.id || before.kind != after.kind || before.suppressed != after.suppressed
                    })
                    .unwrap_or(proved.model.features().len().min(m.features().len()))
            })
        } else {
            usize::MAX
        };
        self.rollback = (active < m.features().len()).then_some(active);
        // Whether a sketch has changed since the last build, so that its placed curves are
        // those of another definition, as they are for a moment after an undo.
        let changed = |f: &model::Feature| {
            m.is_dirty()
                && self
                    .last_proved
                    .as_ref()
                    .and_then(|proved| proved.model.features().iter().find(|before| before.id == f.id))
                    .is_none_or(|before| before.kind != f.kind)
        };
        let names: HashMap<model::FeatureId, String> = m.features().iter().map(|f| (f.id, f.name.clone())).collect();
        self.features = m
            .features()
            .iter()
            .enumerate()
            .map(|(index, f)| {
                let status = m.status(f.id).cloned().unwrap_or(model::FeatureStatus::RolledBack);
                let inactive = f.suppressed || index >= active;
                Feature {
                    body_key: f.body,
                    id: app_id(f.id),
                    name: f.name.clone(),
                    kind: match (FeatureKind::from_model(&f.kind), m.built_sketch(f.id).and_then(|b| b.linked.as_ref()))
                    {
                        // A sketch shows its projected curves where the last rebuild put them.
                        (FeatureKind::Sketch(s), Some(linked)) => {
                            let sketch = if changed(f) { as_defined(s.sketch, linked) } else { linked.clone() };
                            FeatureKind::Sketch(SketchFeature { plane: s.plane, sketch })
                        }
                        (kind, _) => kind,
                    },
                    status: if index >= pending_from && index < active && !inactive {
                        if index == pending_from {
                            self.proof_failure
                                .as_ref()
                                .map_or(FeatureStatus::Pending, |message| FeatureStatus::Error(message.clone()))
                        } else {
                            FeatureStatus::Pending
                        }
                    } else {
                        match view_status(&f.kind, status, &names) {
                            FeatureStatus::Ok if !inactive => bounded
                                .and_then(|answers| answers.get(&app_id(f.id)))
                                .and_then(FeatureBounds::visible)
                                .map_or(FeatureStatus::Ok, |answer| FeatureStatus::AnsweredWithinBound(answer.clone())),
                            status => status,
                        }
                    },
                    suppressed: f.suppressed,
                    body: if inactive || index >= pending_from { None } else { m.body_after(f.id) },
                    plane: m.built_sketch(f.id).map(|b| b.plane).or_else(|| m.reference_plane(f.id)),
                    via_assistant: f.via_assistant,
                }
            })
            .collect();
        // An extrusion or cut reads its Draft option back from its linked draft.
        for f in m.features() {
            let model::FeatureKind::Draft(d) = &f.kind else { continue };
            let Some(owner) = d.of.and_then(|of| self.features.iter_mut().find(|g| g.id == app_id(of))) else {
                continue;
            };
            let option = Some(ExtrudeDraft { angle: d.angle.abs(), outward: (d.angle < 0.0) != DRAFT_INWARD_NEGATIVE });
            match &mut owner.kind {
                FeatureKind::Extrude(p) => p.draft = option,
                FeatureKind::Cut(p) => p.draft = option,
                _ => {}
            }
        }
        // An extrusion reads its Merge result back from the body it is in.
        let merged: Vec<(FeatureId, bool)> = self
            .features
            .iter()
            .filter(|f| matches!(f.kind, FeatureKind::Extrude(_)))
            .map(|f| (f.id, self.merges(f.id)))
            .collect();
        for (id, merge) in merged {
            if let Some(FeatureKind::Extrude(p)) = self.features.iter_mut().find(|f| f.id == id).map(|f| &mut f.kind) {
                p.merge = merge;
            }
        }
    }

    /// Whether feature `id` adds to a body that features before it made: the Merge
    /// result of an extrusion or revolve. The first solid feature of a body starts it,
    /// so it merges into nothing.
    pub fn merges(&self, id: FeatureId) -> bool {
        let features = self.model.features();
        let Some(i) = features.iter().position(|f| f.id == model_id(id)) else { return false };
        let body = features[i].body;
        features[..i].iter().any(|f| f.body == body && makes_solid(&f.kind))
    }

    /// The body a feature at tree position `index` would merge into: the body of the
    /// nearest solid feature above it, or none when no feature above made a solid.
    fn merge_target(&self, index: usize) -> Option<u32> {
        self.model.features()[..index.min(self.model.features().len())]
            .iter()
            .rev()
            .find(|f| makes_solid(&f.kind))
            .map(|f| f.body)
    }

    /// The commands that give feature `id` and its Draft option the Merge result
    /// `merge`: none when it already has it, else a move to a new body, or into the
    /// body the nearest solid feature above it is in.
    fn merge_commands(&self, id: FeatureId, merge: bool) -> Vec<model::Command> {
        if merge == self.merges(id) {
            return Vec::new();
        }
        let Some(index) = self.model.index_of(model_id(id)) else { return Vec::new() };
        let body = if merge {
            match self.merge_target(index) {
                Some(body) => body,
                None => return Vec::new(),
            }
        } else {
            self.model.next_body()
        };
        let mut moves = vec![model::Command::MoveToBody { id: model_id(id), body }];
        if let Some(draft) = self.linked_draft(id) {
            moves.push(model::Command::MoveToBody { id: model_id(draft), body });
        }
        moves
    }

    /// The draft that is feature `id`'s Draft option, if it has one.
    pub fn linked_draft(&self, id: FeatureId) -> Option<FeatureId> {
        let owner = model_id(id);
        self.model
            .features()
            .iter()
            .find(|f| matches!(&f.kind, model::FeatureKind::Draft(d) if d.of == Some(owner)))
            .map(|f| app_id(f.id))
    }

    /// The extrusion or cut whose Draft option draft `id` is.
    pub fn draft_owner(&self, id: FeatureId) -> Option<FeatureId> {
        match &self.model.feature(model_id(id))?.kind {
            model::FeatureKind::Draft(d) => d.of.map(app_id).filter(|owner| self.feature(*owner).is_some()),
            _ => None,
        }
    }

    /// The model commands that give an extrusion or cut its Draft option once `base`, the
    /// commands that add or edit it, has run: its linked draft added, edited or removed.
    /// The draft's faces are the feature's sides as `base` leaves them, its neutral plane
    /// is the plane the feature starts on, and it pulls the way the feature grows.
    fn linked_draft_commands(
        &self,
        base: &[model::Command],
        target: Option<FeatureId>,
        draft: Option<ExtrudeDraft>,
    ) -> Result<Vec<model::Command>, String> {
        let existing = target.and_then(|id| self.linked_draft(id));
        let Some(option) = draft else {
            return Ok(existing.map(|id| model::Command::DeleteFeature { id: model_id(id) }).into_iter().collect());
        };
        let mut fork = self.model.fork();
        fork.execute_deferred(model::Command::RollTo { before: None }).map_err(|e| refused(&fork, e))?;
        if let Some(id) = existing {
            // The old draft goes first, so the sides are named as the extrusion makes them.
            fork.execute(model::Command::DeleteFeature { id: model_id(id) }).map_err(|e| refused(&fork, e))?;
        }
        let executed = fork
            .execute(model::Command::Batch { label: "draft option".into(), commands: base.to_vec() })
            .map_err(|e| refused(&fork, e))?;
        let owner = target.map(model_id).or(executed.created).ok_or("The extrusion could not be drafted")?;
        match fork.status(owner) {
            Some(model::FeatureStatus::Ok) => {}
            Some(model::FeatureStatus::Failed(message)) => return Err(message.clone()),
            _ => return Err("The extrusion did not build, so it cannot be drafted".into()),
        }
        let feature = fork.feature(owner).ok_or("The extrusion could not be drafted")?.clone();
        let model::FeatureKind::Extrude(extrude) = &feature.kind else {
            return Err("Only an extrusion or a cut takes the Draft option".into());
        };
        let neutral = match &extrude.profile {
            model::ProfileSource::Shape { datum, .. } => model::PlaneRef::Datum { datum: *datum, offset: 0.0 },
            model::ProfileSource::Sketch { feature: sketch } => {
                let Some(model::FeatureKind::Sketch(s)) = fork.feature(*sketch).map(|f| &f.kind) else {
                    return Err("The extrusion's sketch is missing".into());
                };
                match &s.plane {
                    model::SketchPlane::Datum { datum, offset } => {
                        model::PlaneRef::Datum { datum: *datum, offset: *offset }
                    }
                    model::SketchPlane::Feature { feature, offset } if *offset == 0.0 => {
                        model::PlaneRef::Feature { feature: *feature }
                    }
                    model::SketchPlane::Face { face } => model::PlaneRef::Face { face: face.clone() },
                    _ => return Err("Draft needs the sketch on a reference plane or a face, without an offset".into()),
                }
            }
        };
        let body = fork.body_after(owner).ok_or("The extrusion did not build, so it cannot be drafted")?;
        let topology = fork.kernel().topology(body).map_err(|e| e.to_string())?;
        let faces: Vec<model::FaceRef> = topology
            .faces
            .iter()
            .filter_map(|face| fork.face_ref(face.id).ok())
            .filter(|r| r.feature == owner && matches!(r.generator, model::Generator::Side { .. }))
            .collect();
        if faces.is_empty() {
            return Err("This extrusion has no side faces to draft".into());
        }
        // One that starts off its sketch has the profile's size where it starts. The sketch plane
        // is outside it then, and sides cannot turn about a line they do not reach.
        let start = extrude.options.from.as_ref().and_then(|_| {
            let mut own = topology.faces.iter().filter_map(|face| fork.face_ref(face.id).ok());
            own.find(|r| r.feature == owner && r.generator == model::Generator::StartCap)
        });
        let (neutral, reverse) = match start {
            // A body's first face looks back from where it grows, and a cut's looks into the cut.
            Some(face) => (model::PlaneRef::Face { face }, extrude.operation == model::ExtrudeOp::Boss),
            None => (neutral, extrude.reverse),
        };
        let angle = if option.outward != DRAFT_INWARD_NEGATIVE { -option.angle } else { option.angle };
        let kind = model::FeatureKind::Draft(model::DraftFeature {
            faces,
            neutral,
            pull: None,
            angle,
            reverse,
            of: Some(owner),
        });
        // A new extrusion's draft follows it; an edited one's goes right below it, in its body.
        let position = target.and(fork.features().iter().position(|f| f.id == owner).map(|i| i + 1));
        Ok(vec![match existing {
            Some(id) => model::Command::EditFeature { id: model_id(id), kind },
            None if feature.body != 0 => model::Command::AddFeatureInBody {
                body: feature.body,
                kind,
                via_assistant: self.assistant_mark,
                position,
            },
            None => model::Command::AddFeature { kind, name: None, position, via_assistant: self.assistant_mark },
        }])
    }

    /// Shows a new body at the requested level. Unchanged bodies keep their display
    /// geometry and GPU buffers; undo and redo restore recent bodies' meshes and picks.
    fn refresh_display(&mut self) {
        self.gpu_pending = None;
        if (self.model.is_dirty() || self.proof_failure.is_some())
            && let Some(BuiltRevision { model: built, .. }) = &self.last_built
            && built.next_body() > 1
            && built.live_bodies().len() > 1
        {
            let (level, curved) = (soliddraft_tessellation::Level::Standard, self.quality.curved_surfaces());
            let model = built.clone();
            let ready = ready_display(&model, level, curved);
            self.publish_ready(ready, || ready_fallback(&model, level, curved));
            return;
        }
        if self.model.next_body() > 1 && self.model.live_bodies().len() > 1 && !self.model.is_dirty() {
            self.refresh_bodies(false);
            return;
        }
        let next = self.display_body().or_else(|| {
            (self.model.next_body() > 1 || self.active_body != 0)
                .then(|| self.model.live_bodies().first().map(|(_, body)| *body))
                .flatten()
        });
        if let Some(body) = next
            && let Err(message) = self.capture_display_bound(body)
        {
            self.display_failure = Some(display_unavailable(message));
            return;
        }
        if next.is_some() && next == self.shown && self.meshes.len() == 1 {
            if self.shading.0 != *self.model.materials() || self.shading.1.as_ref() != self.model.active_configuration()
            {
                self.apply_appearances();
                self.mesh_version += 1;
            }
            return;
        }
        let model = &self.model;
        let built = self.last_built.as_ref().map(|built| &built.model);
        let kept = [built, self.last_proved.as_ref().map(|proved| &proved.model)];
        let keeps = |body| model.keeps(body) || kept.iter().flatten().any(|earlier| earlier.keeps(body));
        self.quality.retain(keeps);
        self.recent.retain(|s| keeps(s.body));
        if self.headless {
            // Drop the earlier display, so `show` makes the current one.
            self.shown = None;
            self.meshes.clear();
            self.picks.clear();
            self.faces.clear();
            self.edges.clear();
            if let Some(body) = next
                && let Ok(topology) = self.kernel().topology(body)
            {
                self.name_entities(body, &topology);
            }
            self.mesh_version += 1;
            return;
        }
        let previous = self.shown.take();
        if self.meshes.len() == 1
            && let Some(body) = previous
            && self.meshes.contains_key(&body)
        {
            self.recent.retain(|s| s.body != body);
            self.recent.push(PartDisplay {
                body,
                params: self.tess_params,
                meshes: std::mem::take(&mut self.meshes),
                picks: std::mem::take(&mut self.picks),
                faces: std::mem::take(&mut self.faces),
                edges: std::mem::take(&mut self.edges),
            });
            if self.recent.len() > display_quality::RECENT {
                self.recent.remove(0);
            }
        }
        self.faces.clear();
        self.edges.clear();
        self.meshes.clear();
        self.picks.clear();
        let topology = next.map(|body| (body, self.kernel().topology(body)));
        if let Some((body, Err(error))) = &topology
            && self.sampled_only(*body, error)
        {
            // Catallax made the body but cannot sample its faces, so nothing could be drawn,
            // picked or measured: refuse it like a body with no display mesh.
            self.display_failure = Some(display_unavailable(error.to_string()));
        }
        if let Some((body, Ok(topology))) = topology {
            self.tess_params = self.quality.retarget(body, &topology, &self.model.settings().viewport);
            let kept = self.recent.iter().position(|s| s.body == body && s.params == self.tess_params);
            let cached = self.quality.reuse(body);
            if let (Some(i), Some(_)) = (kept, &cached) {
                // The kept display was made at these parameters for this body alone.
                let kept = self.recent.remove(i);
                self.publish(kept);
                return;
            }
            self.name_entities(body, &topology);
            if let Some(mesh) = cached {
                self.show_mesh(body, &topology, &mesh);
                self.shown = next;
            } else {
                let pending = crate::viewport::gpu_preview::start(self.kernel().clone(), body, self.tess_params);
                match pending.as_ref().map(|pending| pending.take()) {
                    // The display worker makes the checked levels; the first to arrive at
                    // the wanted level replaces this preview.
                    Some(Some(Some(meshing))) => {
                        self.show_gpu_preview(body, &topology, meshing);
                        self.quality.request_levels(body);
                    }
                    // The browser's device answers after this frame.
                    Some(None) => self.gpu_pending = pending.map(|pending| (body, pending)),
                    _ => self.show_screen_mesh(body, &topology),
                }
                self.shown = next;
            }
        } else {
            self.quality.clear();
        }
        self.mesh_version += 1;
    }

    fn refresh_bodies(&mut self, force: bool) {
        let bodies = self.model.live_bodies();
        for (_, body) in &bodies {
            if let Err(message) = self.capture_display_bound(*body) {
                self.display_failure = Some(display_unavailable(message));
                return;
            }
        }
        let params = bodies.last().and_then(|(_, body)| self.kernel().topology(*body).ok()).map(|topology| {
            *crate::graphics::body_mesh_levels(
                self.quality.curved_surfaces(),
                &self.model.settings().viewport,
                &topology,
            )
            .params(soliddraft_tessellation::Level::Standard)
        });
        if !force
            && params == Some(self.tess_params)
            && bodies.len() == self.meshes.len()
            && bodies.iter().all(|(_, body)| self.meshes.contains_key(body))
        {
            if self.shading.0 != *self.model.materials() || self.shading.1.as_ref() != self.model.active_configuration()
            {
                self.apply_appearances();
                self.mesh_version += 1;
            }
            return;
        }
        let (level, curved) = (soliddraft_tessellation::Level::Standard, self.quality.curved_surfaces());
        let ready = ready_display(&self.model, level, curved);
        let model = &self.model;
        let fallback = ready.is_err().then(|| ready_fallback(model, level, curved));
        self.publish_ready(ready, || fallback.unwrap_or(Ok(None)));
    }

    /// Makes the part what a script made of a copy of it, as one undo step.
    pub(crate) fn adopt(
        &mut self,
        made: &model::Document,
        script: Option<model::PartScript>,
        label: &str,
    ) -> Result<(), String> {
        self.void_appearance_gesture();
        self.model.reuse_builds_from(made);
        let command = self.model.take(made.whole(), script, label);
        self.model.execute(command).map_err(|e| refused(&self.model, e))?;
        self.touch();
        self.after_change();
        Ok(())
    }

    /// Makes a copy what a script made, without building it.
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn become_whole(&mut self, made: model::WholePart) -> Result<(), String> {
        let command = self.model.take(made, None, "");
        self.model.execute_deferred(command).map(|_| ()).map_err(|e| e.to_string())
    }

    /// Lets go of the script the part keeps, as an undo step of its own.
    pub fn drop_script(&mut self) -> Result<(), String> {
        self.model.execute_deferred(model::Command::SetScript { script: None }).map_err(|e| e.to_string())?;
        self.touch();
        Ok(())
    }

    /// The first edit the part's script does not say yet: how deep the undo stack was before
    /// it, and a copy of the part that has that edit and none of the later ones.
    pub(crate) fn due(&self) -> Option<(usize, Self)> {
        let model::Due { depth, part } = self.model.due()?;
        let mut copy = self.scratch();
        copy.model = part;
        copy.rollback = None;
        Some((depth, copy))
    }

    /// Settles the edit [`Self::due`] gave; see [`model::Document::settle`]. `made` is the copy
    /// a new script made. With `wait` the part is built when this returns. Without, what is left
    /// to build is built beside the window. Answers the labels of later edits that went too.
    pub(crate) fn settle(
        &mut self,
        depth: usize,
        outcome: model::Outcome,
        made: Option<&model::Document>,
        wait: bool,
    ) -> Result<Vec<String>, String> {
        self.void_appearance_gesture();
        if let Some(made) = made {
            self.model.reuse_builds_from(made);
        }
        let model::Settled { lost, depths } = self.model.settle(depth, outcome).map_err(|e| e.to_string())?;
        if let Some(built) = self.last_built.as_mut().filter(|built| built.depth > depth) {
            built.depth = depths.get(built.depth - depth - 1).copied().unwrap_or(built.depth);
        }
        self.touch();
        if wait {
            self.model.rebuild();
            self.after_change();
        } else if self.model.geometry_hash() == self.geometry {
            self.after_metadata_change();
        } else {
            self.after_deferred_change();
            if let Err(message) = self.schedule_proof() {
                self.fail_proof(message);
            }
        }
        Ok(lost)
    }

    /// Empties a copy for a script that builds the part from nothing.
    pub(crate) fn start_fresh(&mut self, ids: Vec<model::FeatureId>) {
        self.model.start_fresh(ids);
        (self.rollback, self.active_body) = (None, 0);
        self.after_change();
    }

    /// A copy of the part as its first `count` features leave it, by the names in `names`. What
    /// is added next goes in the body worked on last.
    pub(crate) fn first(&self, count: usize, names: &HashMap<model::FeatureId, String>) -> Self {
        let mut copy = self.scratch();
        copy.model.keep_first(count, names);
        copy.rollback = None;
        copy.active_body = copy.model.features().last().map_or(0, |f| f.body);
        copy.after_change();
        copy
    }

    /// Makes a copy one that builds no body; see `unbuilt`.
    pub(crate) fn build_no_bodies(&mut self) {
        self.unbuilt = true;
    }

    /// Gives the features a copy makes next these ids.
    pub(crate) fn plan_ids(&mut self, ids: Vec<model::FeatureId>) {
        self.model.plan_ids(ids);
    }

    /// Takes back ids given to what has been abandoned.
    pub(crate) fn rewind_ids(&mut self, ids: (usize, u32)) {
        self.model.rewind_ids(ids);
    }

    /// Adds a feature from its whole definition, to one body.
    pub(crate) fn add_definition(&mut self, kind: model::FeatureKind, body: Option<u32>) -> Result<FeatureId, String> {
        let body = body.unwrap_or(self.active_body);
        let via_assistant = self.assistant_mark;
        let command = model::Command::AddFeatureInBody { body, via_assistant, kind, position: None };
        let made = self.model.execute_deferred(command).map_err(|e| refused(&self.model, e))?;
        self.touch();
        if self.unbuilt && self.model.owes_a_body() {
            self.after_deferred_change();
        } else {
            self.model.rebuild();
            self.after_change();
        }
        self.active_body = body;
        made.created.map(app_id).ok_or_else(|| "the feature was not made".to_owned())
    }

    /// Removes every feature and every material, and counts bodies from the first again,
    /// so what is built next is named as it would be in a new part.
    pub(crate) fn start_over(&mut self) -> Result<(), String> {
        self.void_appearance_gesture();
        for assigned in self.model.materials().material.clone() {
            let (material, default_appearance, scope) = (None, None, assigned.scope);
            let command = match assigned.body {
                Some(body) => model::Command::SetBodyMaterial { body, material, default_appearance, scope },
                None => model::Command::SetMaterial { material, default_appearance, scope },
            };
            self.model.execute(command).map_err(|e| refused(&self.model, e))?;
            self.touch();
        }
        // Last first, so nothing is left without what it is built on.
        while let Some(id) = self.features.last().map(|f| f.id) {
            self.apply(Command::DeleteFeature(id))?;
        }
        self.model.restart_bodies();
        self.active_body = 0;
        Ok(())
    }

    /// Starts the next additive feature in a separate body.
    pub fn new_body(&mut self) {
        self.active_body = if self.model.features().is_empty() { 0 } else { self.model.next_body() };
        self.selection = None;
    }

    /// Features whose dimensions contribute to the selected body.
    pub fn body_features(&self) -> std::collections::BTreeSet<FeatureId> {
        self.model.body_features(self.active_body).into_iter().map(app_id).collect()
    }

    /// The body label used by the tree and the property panel. A body of open faces, such
    /// as a STEP surface model imported as it is, is named a surface body, and one built
    /// within a stated tolerance an approximate body.
    pub fn body_name(&self, key: u32) -> String {
        self.model.visibility().body_name(key).map_or_else(|| self.plain_body_name(key), str::to_owned)
    }

    /// The label body `key` has while the user gives it no other.
    pub(crate) fn plain_body_name(&self, key: u32) -> String {
        if self
            .model
            .live_bodies()
            .into_iter()
            .find(|(k, _)| *k == key)
            .is_some_and(|(_, body)| self.kernel_body_is_tolerant(body))
        {
            return if key == 0 && self.model.next_body() == 1 {
                TOLERANT_BODY_NAME.to_owned()
            } else {
                format!("Tolerant body {}", key + 1)
            };
        }
        let surface = self.body_is_surface(key);
        let approximate = self.body_tolerance(key).is_some();
        match (key == 0 && self.model.next_body() == 1, surface, approximate) {
            (true, false, false) => BODY_NAME.to_owned(),
            (true, true, false) => SURFACE_BODY_NAME.to_owned(),
            (true, false, true) => APPROXIMATE_BODY_NAME.to_owned(),
            (true, true, true) => APPROXIMATE_SURFACE_BODY_NAME.to_owned(),
            (false, false, false) => format!("Body {}", key + 1),
            (false, true, false) => format!("Surface body {}", key + 1),
            (false, false, true) => format!("Approximate body {}", key + 1),
            (false, true, true) => format!("Approximate surface body {}", key + 1),
        }
    }

    /// The part's saved views of its manufacturing information.
    pub fn saved_views(&self) -> &[model::file::saved_view::SavedView] {
        self.model.saved_views()
    }

    /// Puts `views` in place of the part's saved views. Like what the tree shows, this is
    /// no undoable command and leaves the part's revision alone; the part has changed and
    /// is saved with them.
    pub fn set_saved_views(&mut self, views: Vec<model::file::saved_view::SavedView>) {
        if self.model.saved_views() != views.as_slice() {
            *self.model.saved_views_mut() = views;
            self.touch();
        }
    }

    pub fn set_body_name(&mut self, key: u32, name: &str) {
        if !self.display_bodies().iter().any(|(body, _)| *body == key) {
            return;
        }
        let name = name.trim();
        if self.model.visibility().body_name(key).unwrap_or_default() != name {
            self.model.set_body_name(key, name);
            self.touch();
        }
    }

    /// The tolerance body `key` was built within, as a decimal in millimetres, or `None`
    /// for an exact body.
    pub fn body_tolerance(&self, key: u32) -> Option<String> {
        let (_, body) = self.model.live_bodies().into_iter().find(|(k, _)| *k == key)?;
        self.kernel_body_tolerance(body)
    }

    /// The tolerance kernel body `body` was built within, as [`Document::body_tolerance`].
    /// Whether a body that failed its topology query is refused for it. An approximate
    /// body's faces, edges and picks all come from its display sample, so a body Catallax
    /// built and cannot sample is withdrawn. So is any body Catallax's mesher cannot
    /// triangulate, which leaves nothing to draw or pick. An exact body whose query fails
    /// for another reason is accepted as it was before this rule: an edit that leaves an
    /// exact loft whose face-area measurement runs out of budget is still accepted, as
    /// `loft_app` expects.
    fn sampled_only(&self, body: BodyId, error: &soliddraft_kernel_api::KernelError) -> bool {
        use soliddraft_kernel_api::KernelError::QueryFailed;
        self.kernel_body_tolerance(body).is_some()
            || matches!(error, QueryFailed { query, .. } if query == "approximate_display")
            || matches!(error, QueryFailed { message, .. } if unmeshable(message))
    }

    pub fn kernel_body_tolerance(&self, body: BodyId) -> Option<String> {
        match self.model.kernel().body_accuracy(body).ok()? {
            soliddraft_kernel_api::BodyAccuracy::Approximate { tolerance_mm } => Some(tolerance_mm),
            soliddraft_kernel_api::BodyAccuracy::Exact | soliddraft_kernel_api::BodyAccuracy::Tolerant => None,
        }
    }

    /// Whether a body came from the default reader's sampled admission.
    pub fn kernel_body_is_tolerant(&self, body: BodyId) -> bool {
        self.model
            .kernel()
            .body_accuracy(body)
            .is_ok_and(|accuracy| accuracy == soliddraft_kernel_api::BodyAccuracy::Tolerant)
    }

    /// Accuracy words for Details and measurement panels.
    pub fn kernel_body_accuracy_words(&self, body: BodyId) -> Option<String> {
        match self.model.kernel().body_accuracy(body).ok()? {
            soliddraft_kernel_api::BodyAccuracy::Exact => None,
            soliddraft_kernel_api::BodyAccuracy::Approximate { tolerance_mm } => Some(approximate_words(&tolerance_mm)),
            soliddraft_kernel_api::BodyAccuracy::Tolerant => Some(TOLERANT_WORDS.into()),
        }
    }

    /// Whether body `key` is open faces that enclose no volume.
    pub fn body_is_surface(&self, key: u32) -> bool {
        let Some((_, body)) = self.model.live_bodies().into_iter().find(|(k, _)| *k == key) else { return false };
        self.model.kernel().body_kind(body).is_ok_and(|kind| kind == soliddraft_kernel_api::BodyKind::Sheet)
    }

    /// Selects a solid and uses it for subsequent features.
    pub fn select_body(&mut self, key: u32) {
        self.active_body = key;
        self.selection = Some(Selection::Body);
    }

    /// Uses the selected entity's body for subsequent features.
    pub fn target_selection(&mut self, selection: Option<Selection>) {
        if self.active_body != 0 && !self.model.features().iter().any(|f| f.body == self.active_body) {
            return;
        }
        let bodies = self.model.live_bodies();
        let key = match selection {
            Some(Selection::Face(face)) => {
                bodies.iter().find_map(|(key, body)| self.kernel().topology(*body).ok()?.face(face).map(|_| *key))
            }
            Some(Selection::Edge(edge)) => {
                bodies.iter().find_map(|(key, body)| self.kernel().topology(*body).ok()?.edge(edge).map(|_| *key))
            }
            Some(Selection::Vertex(vertex)) => self.feature(vertex.feature).map(|f| f.body_key),
            Some(Selection::Feature(id)) => self.feature(id).map(|f| f.body_key),
            _ => None,
        };
        if let Some(key) = key.filter(|key| bodies.iter().any(|(body, _)| body == key)) {
            self.active_body = key;
        }
    }

    /// Adds a boolean feature to the selected target body.
    pub fn combine(
        &mut self,
        target: u32,
        tool: u32,
        operation: soliddraft_kernel_api::BooleanOp,
    ) -> Result<Option<FeatureId>, String> {
        if target == tool {
            return Err("Choose two different bodies to combine.".into());
        }
        let bodies = self.model.live_bodies();
        if ![target, tool].iter().all(|key| bodies.iter().any(|(body, _)| body == key)) {
            return Err("Combine needs two available solid bodies.".into());
        }
        let mut trial = self.scratch();
        trial.active_body = target;
        let command = Command::AddFeature(FeatureKind::Combine { operation, tool });
        trial.apply(command.clone())?;
        self.reuse_builds_from(trial.model());
        self.active_body = target;
        self.apply(command)
    }

    /// Checks a Combine edit before changing the document or its undo history.
    pub fn edit_combine(
        &mut self,
        id: FeatureId,
        tool: u32,
        operation: soliddraft_kernel_api::BooleanOp,
    ) -> Result<Option<FeatureId>, String> {
        let command = Command::EditFeature { id, kind: FeatureKind::Combine { operation, tool } };
        let mut trial = self.scratch();
        trial.apply(command.clone())?;
        if let Some(FeatureStatus::Error(message)) = trial.feature(id).map(|f| &f.status) {
            return Err(message.clone());
        }
        self.reuse_builds_from(trial.model());
        self.apply(command)
    }

    /// The effective material of the configuration shown by the app.
    pub fn material(&self) -> Option<&soliddraft_materials::Material> {
        self.model.material(self.model.active_configuration())
    }

    /// The effective material of one solid body in the configuration shown: its own, or
    /// the part's when it has none.
    pub fn body_material(&self, body: u32) -> Option<&soliddraft_materials::Material> {
        self.model.body_material(body, self.model.active_configuration())
    }

    fn material_scope(&self) -> soliddraft_document::ConfigScope {
        match self.model.active_configuration() {
            Some(id) => soliddraft_document::ConfigScope::Only(vec![id.clone()]),
            None => soliddraft_document::ConfigScope::All,
        }
    }

    /// The assignment owned by the current configuration for a part or body.
    pub fn material_assignment_for(&self, body: Option<u32>) -> Option<&soliddraft_materials::MaterialId> {
        let scope = self.material_scope();
        self.model.materials().material.iter().find(|a| a.body == body && a.scope == scope).map(|a| &a.material)
    }

    /// The part assignment owned by the current configuration.
    pub fn material_assignment(&self) -> Option<&soliddraft_materials::MaterialId> {
        self.material_assignment_for(None)
    }

    /// Assigns a material to the current configuration, or sets the part default.
    pub fn set_material(
        &mut self,
        material: Option<soliddraft_materials::Material>,
        default_appearance: Option<Appearance>,
    ) -> Result<(), String> {
        self.set_material_for(None, material, default_appearance)
    }

    /// Assigns or clears the material for the part or one body.
    pub fn set_material_for(
        &mut self,
        body: Option<u32>,
        material: Option<soliddraft_materials::Material>,
        default_appearance: Option<Appearance>,
    ) -> Result<(), String> {
        self.void_appearance_gesture();
        let scope = self.material_scope();
        let command = match body {
            Some(body) => model::Command::SetBodyMaterial { body, material, default_appearance, scope },
            None => model::Command::SetMaterial { material, default_appearance, scope },
        };
        self.model.execute(command).map_err(|e| refused(&self.model, e))?;
        self.touch();
        self.apply_appearances();
        self.mesh_version += 1;
        Ok(())
    }

    /// The part's named display states.
    pub fn display_states(&self) -> &soliddraft_document::display_state::DisplayStates<model::PartDisplay> {
        &self.model.materials().display_states
    }

    /// The state selected for the current configuration.
    pub fn display_state(&self) -> Option<&soliddraft_document::display_state::DisplayState<model::PartDisplay>> {
        self.display_states().selected(self.model.active_configuration())
    }

    /// Saves a display state edit and refreshes the viewport.
    pub fn change_display_states(
        &mut self,
        states: soliddraft_document::display_state::DisplayStates<model::PartDisplay>,
    ) -> Result<(), String> {
        self.void_appearance_gesture();
        self.model
            .execute(model::Command::SetDisplayStates { states: Box::new(states) })
            .map_err(|e| refused(&self.model, e))?;
        self.touch();
        self.apply_appearances();
        self.mesh_version += 1;
        Ok(())
    }

    /// The kernel handles of bodies the selected display state hides.
    pub fn hidden_display_bodies(&self) -> Vec<BodyId> {
        let Some(state) = self.display_state().filter(|s| !s.view.hidden.is_empty()) else { return Vec::new() };
        self.model
            .live_bodies()
            .into_iter()
            .filter_map(|(key, body)| state.view.hidden.contains(&key).then_some(body))
            .collect()
    }

    /// Applies an appearance as one undo entry, and ends any preview.
    pub fn set_appearance(
        &mut self,
        target: model::AppearanceTarget,
        appearance: Option<Appearance>,
    ) -> Result<(), String> {
        self.appearance_preview = None;
        if let Some(mut display) = self.display_state().cloned() {
            display.view.paint(target, appearance);
            let mut states = self.display_states().clone();
            states.put(display)?;
            return self.change_display_states(states);
        }
        self.set_base_appearance(target, appearance, soliddraft_document::ConfigScope::All)
    }

    pub(crate) fn set_base_appearance(
        &mut self,
        target: model::AppearanceTarget,
        appearance: Option<Appearance>,
        scope: soliddraft_document::ConfigScope,
    ) -> Result<(), String> {
        self.appearance_preview = None;
        let result = self
            .model
            .execute(model::Command::SetAppearance { target, appearance, scope })
            .map_err(|e| refused(&self.model, e));
        if result.is_ok() {
            self.touch();
        }
        self.apply_appearances();
        self.mesh_version += 1;
        result.map(|_| ())
    }

    /// Shows `appearance` at `target` (or no appearance there, with `None`) without
    /// applying it: no undo entry, no edit. [`Document::set_appearance`] applies it;
    /// [`Document::end_appearance_preview`] drops it. Undo, redo, a material and any
    /// other edit drop it for good and void the gesture under way, so neither it nor a
    /// new preview from a still-held pointer can be applied over a part it was not made
    /// on.
    pub fn preview_appearance(&mut self, target: model::AppearanceTarget, appearance: Option<Appearance>) {
        if self.appearance_gesture_void {
            return;
        }
        if let Some(a) = &appearance
            && !a.problems().is_empty()
        {
            return;
        }
        self.appearance_preview = Some(AppearancePreview { target, appearance, base: self.model.materials().clone() });
        self.apply_appearances();
        self.mesh_version += 1;
    }

    /// The preview [`Document::preview_appearance`] shows, while it still applies.
    pub fn appearance_preview(&self) -> Option<(&model::AppearanceTarget, Option<&Appearance>)> {
        self.appearance_preview
            .as_ref()
            .filter(|p| p.base == *self.model.materials())
            .map(|p| (&p.target, p.appearance.as_ref()))
    }

    /// Drops any preview and ignores the pointer gesture under way: the panel neither
    /// previews nor applies an appearance until [`Document::release_appearance_gesture`].
    fn void_appearance_gesture(&mut self) {
        self.appearance_gesture_void = true;
        self.end_appearance_preview();
    }

    /// True while the gesture under way is void (see [`Document::preview_appearance`]).
    pub fn appearance_gesture_void(&self) -> bool {
        self.appearance_gesture_void
    }

    /// Ends a void gesture. The properties panel calls it at the end of each frame in
    /// which no pointer button is down, so the release frame is still ignored.
    pub fn release_appearance_gesture(&mut self) {
        self.appearance_gesture_void = false;
    }

    /// Stops showing a preview and shows the part's applied appearances again.
    pub fn end_appearance_preview(&mut self) {
        if self.appearance_preview.take().is_some() {
            self.apply_appearances();
            self.mesh_version += 1;
        }
    }

    /// The appearance shown now, preview included: on `face`, or with `None` what a
    /// face without an appearance of its own or its feature's shows.
    pub fn shown_appearance(&self, face: Option<FaceId>) -> Appearance {
        self.shown_appearance_at(face, None)
    }

    /// The displayed appearance of a face, body or the whole part.
    pub fn shown_appearance_at(&self, face: Option<FaceId>, body: Option<u32>) -> Appearance {
        let configuration = self.model.active_configuration();
        let mut table = match self.appearance_preview() {
            Some((target, appearance)) => self.model.appearance_table_previewing(configuration, target, appearance),
            None => self.model.appearance_table(configuration),
        };
        match face {
            Some(id) => table.of(id).clone(),
            None if body.is_some() => table.of_body(body.unwrap()).clone(),
            None => table.appearances.swap_remove(0),
        }
    }

    /// True when `target` has an appearance of its own applied, not one it inherits.
    pub fn has_own_appearance(&self, target: &model::AppearanceTarget) -> bool {
        if let Some(display) = self.display_state() {
            return display.view.appearances.iter().any(|(place, _)| place.same_place(target));
        }
        self.model
            .materials()
            .appearances
            .iter()
            .any(|a| a.target.same_place(target) && a.scope == soliddraft_document::ConfigScope::All)
    }

    /// Fills each display mesh's appearance table and per-vertex index from the part's
    /// appearance assignments, resolved for the visible configuration, with the
    /// preview on top while there is one.
    fn apply_appearances(&mut self) {
        self.shading = (self.model.materials().clone(), self.model.active_configuration().cloned());
        let configuration = self.model.active_configuration();
        let resolved = match self.appearance_preview() {
            Some((target, appearance)) => self.model.appearance_table_previewing(configuration, target, appearance),
            None => self.model.appearance_table(configuration),
        };
        let table: Vec<Shading> = resolved.appearances.iter().map(Appearance::shading).collect();
        let wanted_of = |pick: u32| match self.picks.get((pick as usize).wrapping_sub(1)) {
            Some(PickEntry::Face(_, face)) => resolved.faces.get(face).copied().unwrap_or(0),
            _ => 0,
        };
        for mesh in self.meshes.values_mut() {
            if let Some(gpu) = &mesh.gpu
                && gpu.faces.iter().any(|face| face.appearance != wanted_of(face.pick))
            {
                let m = Arc::make_mut(mesh);
                for face in &mut m.gpu.as_mut().expect("a GPU preview").faces {
                    face.appearance = wanted_of(face.pick);
                }
                m.appearances = table.clone();
            }
            if mesh.appearances == table
                && mesh.face_picks.iter().zip(&mesh.face_appearances).all(|(&pick, &appearance)| {
                    let wanted = match self.picks.get((pick as usize).wrapping_sub(1)) {
                        Some(PickEntry::Face(_, face)) => resolved.faces.get(face).copied().unwrap_or(0),
                        _ => 0,
                    };
                    appearance == wanted
                })
                && mesh.face_picks.len() == mesh.face_appearances.len()
            {
                continue;
            }
            let m = Arc::make_mut(mesh);
            m.face_appearances = m
                .face_picks
                .iter()
                .map(|&pick| match self.picks.get((pick as usize).wrapping_sub(1)) {
                    Some(PickEntry::Face(_, face)) => resolved.faces.get(face).copied().unwrap_or(0),
                    _ => 0,
                })
                .collect();
            m.appearances = table.clone();
        }
    }

    /// Shows `body`'s screen mesh. A built body is always drawn: its CPU preview stays
    /// when its checked mesh fails, and the reason goes to the log only.
    fn show_screen_mesh(&mut self, body: BodyId, topology: &Topology) {
        match screen_mesh(self.kernel().as_ref(), body, &self.tess_params) {
            Ok(mesh) => {
                self.show_mesh(body, topology, &mesh);
                self.quality.made(body, mesh);
            }
            Err(error) => {
                crate::viewport::gpu_preview::note_cpu_preview(body);
                match self.kernel().preview(body, &self.tess_params) {
                    Ok(mesh) => {
                        log::warn!("the checked mesh of {body:?} failed; its preview stays: {error}");
                        self.show_mesh(body, topology, &mesh);
                    }
                    Err(_) => self.display_failure = Some(display_unavailable(error.to_string())),
                }
            }
        }
    }

    /// Shows the browser's GPU preview once its device has meshed it, and asks for the
    /// checked levels that replace it. One the device failed falls back to the screen
    /// mesh. Returns whether the display changed.
    fn land_gpu_preview(&mut self) -> bool {
        let Some((body, pending)) = &self.gpu_pending else { return false };
        let body = *body;
        let Some(meshed) = pending.take() else { return false };
        self.gpu_pending = None;
        if self.display_body() != Some(body) {
            return false;
        }
        let Ok(topology) = self.kernel().topology(body) else { return false };
        match meshed {
            Some(meshing) => {
                self.show_gpu_preview(body, &topology, meshing);
                self.quality.request_levels(body);
            }
            None => self.show_screen_mesh(body, &topology),
        }
        self.mesh_version += 1;
        true
    }

    /// Makes a GPU preview the displayed body's display mesh, with its picks, until the
    /// display worker's checked mesh replaces it.
    fn show_gpu_preview(&mut self, body: BodyId, topology: &Topology, meshing: crate::viewport::gpu_preview::Meshing) {
        let mut picks = Vec::new();
        let feature = self.features.iter().rev().find(|f| f.body == Some(body)).map_or(0, |f| f.id);
        let makers: HashMap<FaceId, FeatureId> = self.faces.iter().map(|f| (f.id, f.feature)).collect();
        let mesh = gpu_display_mesh(feature, body, meshing, topology, &makers, &mut picks);
        self.meshes = HashMap::from([(body, Arc::new(mesh))]);
        self.picks = picks;
        self.apply_appearances();
    }

    /// Makes `mesh` the displayed body's display mesh and its picks.
    fn show_mesh(&mut self, body: BodyId, topology: &Topology, mesh: &Mesh) {
        let mut picks = Vec::new();
        let feature = self.features.iter().rev().find(|f| f.body == Some(body)).map_or(0, |f| f.id);
        let makers: HashMap<FaceId, FeatureId> = self.faces.iter().map(|f| (f.id, f.feature)).collect();
        let edges = self.edge_polylines(body);
        self.meshes =
            HashMap::from([(body, Arc::new(display_mesh(feature, mesh, &edges, topology, &makers, &mut picks)))]);
        self.picks = picks;
        self.apply_appearances();
    }

    /// Waits for the checked mesh of a GPU preview on screen and shows it, for hosts
    /// that draw no frames, such as the MCP server. The window's frames take it through
    /// [`update_display`](Self::update_display) instead.
    pub fn finish_display(&mut self) {
        if self.provisional.is_some() || !self.meshes.values().any(|mesh| mesh.gpu.is_some()) {
            return;
        }
        let Some((level, mesh)) = self.quality.wait_wanted(std::time::Duration::from_secs(600)) else { return };
        let Some(body) = self.display_body() else { return };
        let Ok(topology) = self.kernel().topology(body) else { return };
        self.tess_params = *self.quality.levels().params(level);
        self.show_mesh(body, &topology, &mesh);
        self.mesh_version += 1;
    }

    /// Moves the display level on by one frame of `dt_s` seconds under `projection`,
    /// and shows a finer or coarser mesh when the camera calls for one and it is ready.
    /// Returns true while the viewport should keep repainting: the mesh changed, or the
    /// worker still owes a level.
    pub fn update_display(&mut self, projection: &Projection, dt_s: f32) -> bool {
        // Display levels wait for a proved part. A pending proof's worker wakes the
        // interface itself, so waiting here draws nothing.
        if self.model.live_bodies().len() > 1
            || self.model.is_dirty()
            || self.provisional.is_some()
            || self.proof_failure.is_some()
        {
            return false;
        }
        if self.gpu_pending.is_some() {
            return self.land_gpu_preview() || self.gpu_pending.is_some();
        }
        let Some((level, mesh)) = self.quality.update(projection, dt_s) else {
            return self.quality.pending();
        };
        let Some(body) = self.display_body() else { return false };
        let Ok(topology) = self.kernel().topology(body) else { return false };
        self.tess_params = *self.quality.levels().params(level);
        self.show_mesh(body, &topology, &mesh);
        self.mesh_version += 1;
        true
    }

    pub(crate) fn set_display_budget(&mut self, budget: soliddraft_tessellation::DeviceBudget) {
        self.quality.set_budget(budget);
    }

    /// The display levels: the level shown and wanted, and each level's parameters.
    pub fn display_quality(&self) -> &DisplayQuality {
        &self.quality
    }

    pub(crate) fn take_display_quality_error(&mut self) -> Option<String> {
        self.quality.take_error()
    }

    /// Applies the application's curves setting without editing the part.
    pub fn set_curved_surfaces(&mut self, choice: Option<crate::graphics::CurvedSurfaces>) {
        if self.quality.curved_surfaces() == choice {
            return;
        }
        self.quality.set_curved_surfaces(choice, &self.model.settings().viewport);
        if !self.headless
            && !self.model.is_dirty()
            && (self.model.live_bodies().len() > 1 || self.quality.holds_certified_spline())
        {
            self.refresh_bodies(true);
        }
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn curved_surfaces(&self) -> Option<crate::graphics::CurvedSurfaces> {
        self.quality.curved_surfaces()
    }

    /// Sets the part's viewport quality, saved in its file. The part's revision does not
    /// change and nothing rebuilds: the worker makes the new meshes and the old one stays
    /// on screen until they arrive.
    pub fn set_viewport_quality(&mut self, quality: Quality) -> Result<(), String> {
        let settings = Settings { viewport: quality, ..self.model.settings().clone() };
        if settings == *self.model.settings() {
            return Ok(());
        }
        self.model.set_settings(settings)?;
        self.quality.set_quality(&quality);
        self.touch();
        Ok(())
    }

    /// Replaces the part's display and accuracy settings, saved in its file, as
    /// [`set_viewport_quality`](Self::set_viewport_quality) does for the quality.
    pub fn set_settings(&mut self, settings: Settings) -> Result<(), String> {
        if settings == *self.model.settings() {
            return Ok(());
        }
        let quality = settings.viewport;
        self.model.set_settings(settings)?;
        self.quality.set_quality(&quality);
        self.touch();
        Ok(())
    }

    /// Whether the user showed (`Some(true)`) or hid `item` in this part, or left it at
    /// its default.
    pub fn view_choice(&self, item: ViewItem) -> Option<bool> {
        self.model.visibility().choice(item.to_model())
    }

    /// Shows or hides `item`, saved in the part's file. Not an undoable command and not a
    /// change to the part: its revision and history stay. The renderer uploads the scene
    /// again, so no readback of the old one picks a hidden face.
    pub fn set_view_choice(&mut self, item: ViewItem, shown: Option<bool>) {
        if self.view_choice(item) == shown {
            return;
        }
        self.model.set_visibility(item.to_model(), shown);
        self.touch();
        self.mesh_version += 1;
    }

    /// Records one annotation gesture without rebuilding or invalidating a proof.
    pub fn move_annotation(&mut self, key: model::view::AnnotationKey, position: Vec3) -> Result<(), String> {
        self.model
            .execute_deferred(model::Command::SetAnnotationPlacement { key, position: Some(position.to_array()) })
            .map_err(|e| refused(&self.model, e))?;
        Ok(())
    }

    /// Labels every face and edge of the displayed body by the feature that
    /// made it. Face names come from the model's persistent names (caps, sides
    /// of sketch entities, walls, blends); edges are numbered per feature.
    fn name_entities(&mut self, body: BodyId, topology: &Topology) {
        (self.faces, self.edges) = named_entities(&self.model, body, topology);
    }

    /// Kernel ids change on every rebuild, so a selection is carried across a
    /// rebuild by the name it had: the same feature and the same label.
    fn restore_selection(&mut self, previous: Option<(Option<FeatureId>, String)>) {
        let Some(sel) = self.selection else { return };
        if self.describe(sel).is_some() {
            return;
        }
        let Some((Some(feature), title)) = previous else {
            self.selection = None;
            return;
        };
        let label = title.rsplit(" · ").next().unwrap_or("").to_owned();
        self.selection = match sel {
            Selection::Face(_) => {
                self.faces.iter().find(|nf| nf.feature == feature && nf.label == label).map(|nf| Selection::Face(nf.id))
            }
            Selection::Edge(_) => {
                self.edges.iter().find(|ne| ne.feature == feature && ne.label == label).map(|ne| Selection::Edge(ne.id))
            }
            Selection::Vertex(v) => {
                self.picks.iter().any(|p| matches!(p, PickEntry::Vertex(k, _) if *k == v)).then_some(sel)
            }
            Selection::Feature(id) => self.feature(id).map(|_| sel),
            Selection::Body => None,
            Selection::Reference(_) => Some(sel),
        };
    }

    /// Profiles of a sketch feature on its resolved plane.
    fn sketch_profiles(&self, sketch_id: FeatureId) -> Result<(Vec<Profile>, Plane), String> {
        let f = self.feature(sketch_id).ok_or("the sketch no longer exists")?;
        let s = f.sketch().ok_or("the profile feature is not a sketch")?;
        let plane = f.plane.ok_or("the sketch plane is not resolved")?;
        let profiles = sketch::profile::profiles(&s.sketch, plane).map_err(|e| e.to_string())?;
        if profiles.is_empty() {
            return Err("the sketch has no closed profile".into());
        }
        Ok((profiles, plane))
    }

    /// Applies the shared text limit before creating any extrusion preview solids.
    fn check_text_extrusion(&self, sketch_id: FeatureId, region_count: usize) -> Result<(), String> {
        if let Some(sketch) = self.feature(sketch_id).and_then(|feature| feature.sketch())
            && let Some(message) = sketch.sketch.text_extrusion_notice(region_count)
        {
            return Err(message.into());
        }
        Ok(())
    }

    /// Extrudes every profile and unions the results into one solid, for previews.
    fn extrude_profiles(
        &self,
        profiles: &[Profile],
        direction: soliddraft_kernel_api::Vec3,
        distance: f64,
    ) -> Result<(BodyId, Vec<BodyId>), KernelError> {
        if !(distance.is_finite() && distance > 0.0) {
            return Err(KernelError::InvalidInput(format!("depth must be positive, got {distance}")));
        }
        let k = self.kernel();
        let mut made = Vec::new();
        let mut acc: Option<BodyId> = None;
        let result = (|| {
            for profile in profiles {
                let sheet = k.create_body_from_profile(&OpTag::new("preview-profile"), profile)?;
                let solid =
                    k.extrude(&OpTag::new("preview"), sheet.body, &Extrude { distance, direction: Some(direction) });
                let _ = k.release(sheet.body);
                let solid = solid?;
                made.push(solid.body);
                acc = Some(match acc {
                    None => solid.body,
                    Some(a) => {
                        let u = k.boolean(&OpTag::new("preview-join"), BooleanOp::Union, a, solid.body)?;
                        made.push(u.body);
                        u.body
                    }
                });
            }
            Ok(())
        })();
        match result {
            Ok(()) => Ok((acc.expect("at least one profile"), made)),
            Err(e) => {
                self.release_all(&made);
                Err(e)
            }
        }
    }

    fn release_all(&self, bodies: &[BodyId]) {
        for b in bodies {
            let _ = self.kernel().release(*b);
        }
    }

    /// A cut distance that passes right through the body from any face.
    fn through_all_depth(&self, body: BodyId) -> f64 {
        self.kernel().topology(body).map(|t| t.bbox.diagonal() * 2.0 + 10.0).unwrap_or(1000.0)
    }

    /// Builds the revolution tool for the editor without changing the document.
    /// Temporary bodies are released on both success and refusal.
    pub fn preview_revolve(&self, params: &model::RevolveFeature) -> Result<Preview, String> {
        let (profiles, _) = self.sketch_profiles(app_id(params.sketch))?;
        let k = self.kernel();
        let mut made = Vec::new();
        let result = (|| -> Result<Arc<DisplayMesh>, String> {
            let mut body = None;
            for profile in profiles {
                let sheet =
                    k.create_body_from_profile(&OpTag::new("preview-profile"), &profile).map_err(|e| e.to_string())?;
                made.push(sheet.body);
                let tool = k
                    .revolve(
                        &OpTag::new("preview-revolve"),
                        sheet.body,
                        &soliddraft_kernel_api::Revolve {
                            axis_origin: params.axis_origin.into(),
                            axis_direction: params.axis_direction.into(),
                            angle_deg: params.angle_deg,
                        },
                    )
                    .map_err(|e| e.to_string())?;
                made.push(tool.body);
                body = Some(match body {
                    None => tool.body,
                    Some(previous) => {
                        let joined = k
                            .boolean(&OpTag::new("preview-union"), BooleanOp::Union, previous, tool.body)
                            .map_err(|e| e.to_string())?;
                        made.push(joined.body);
                        joined.body
                    }
                });
            }
            self.mesh_of(body.ok_or("revolve needs a closed sketch region")?)
        })();
        self.release_all(&made);
        let removes = !params.operation.is_boss();
        Ok(Preview { result: None, tool: Some(result?), removes, guides: Default::default() })
    }

    /// Where a new path starts on a sketch's profiles, and a distance that clears them:
    /// an arc with at least this radius keeps them on one side of its axis.
    pub fn sweep_anchor(&self, sketch_id: FeatureId) -> Option<([f64; 3], f64)> {
        let (profiles, plane) = self.sketch_profiles(sketch_id).ok()?;
        let points: Vec<_> = profiles
            .iter()
            .flat_map(|p| p.outer.0.iter())
            .flat_map(|s| [s.start(), s.end()])
            .map(|p| plane.to_world(p))
            .collect();
        let mean = points.iter().fold(soliddraft_kernel_api::Vec3::ZERO, |a, p| a + *p) * (1.0 / points.len() as f64);
        let start = [mean.x, mean.y, mean.z].map(|v| (v * 100.0).round() / 100.0 + 0.0);
        let centre = soliddraft_kernel_api::Vec3::from(start);
        let reach = points.iter().map(|p| p.distance(centre)).fold(0.0, f64::max);
        Some((start, (reach * 1.5).ceil().max(5.0)))
    }

    /// Previews a loft with the same rebuild and refusal handling as a committed feature.
    pub fn preview_loft(&self, params: &model::LoftFeature, target: Option<FeatureId>) -> Result<Preview, String> {
        let mut fork = self.model.fork();
        let command = match target {
            Some(id) => {
                let index = fork.index_of(model_id(id)).ok_or("Select an existing loft to edit")?;
                let after = fork.features().get(index + 1).map(|feature| feature.id);
                // The editor rolls the real document back before this feature.
                fork.execute_deferred(model::Command::RollTo { before: after }).map_err(|e| refused(&fork, e))?;
                model::Command::EditFeature { id: model_id(id), kind: model::FeatureKind::Loft(params.clone()) }
            }
            None => model::Command::AddFeature {
                kind: model::FeatureKind::Loft(params.clone()),
                name: None,
                position: None,
                via_assistant: false,
            },
        };
        let executed = fork.execute(command).map_err(|e| refused(&fork, e))?;
        let id = target.map(model_id).or(executed.created).ok_or("Loft could not be previewed")?;
        match fork.status(id) {
            Some(model::FeatureStatus::Ok) => {}
            Some(model::FeatureStatus::Failed(message)) => return Err(message.clone()),
            _ => return Err("A loft profile is missing or needs repair. Select it again".into()),
        }
        let body = fork.body_after(id).ok_or("Loft did not produce a solid")?;
        let mesh = self.mesh_of(body).map_err(|error| {
            log::warn!("Loft preview: {error}");
            "Loft could not be displayed. Try simpler profiles"
        })?;
        Ok(Preview { result: Some(mesh), tool: None, removes: false, guides: Default::default() })
    }

    /// Builds `command`, a form's OK, in a fork of the part and returns the body it would
    /// leave, with the faces it makes or tilts marked, and the guides that explain it.
    /// This is how a form previews a feature the kernel only shows once built: a draft, a
    /// pattern, a mirror, a hole, and an extrusion or cut with its Draft option. An edited
    /// feature `target` is built again past the rollback its editor set.
    pub fn preview_built(&self, command: Command, target: Option<FeatureId>) -> Result<Preview, String> {
        self.prepare_built(command, target).map(|(preview, _)| preview)
    }

    /// [`Self::preview_built`], with the fork that built it, so OK can reuse its builds.
    pub(crate) fn prepare_built(
        &self,
        command: Command,
        target: Option<FeatureId>,
    ) -> Result<(Preview, model::Document), String> {
        let commands = self.to_model(command)?;
        let mut fork = self.model.fork();
        if let Some(id) = target {
            let last = self.linked_draft(id).unwrap_or(id);
            let index = fork.index_of(model_id(last)).ok_or("Select an existing feature to edit")?;
            let after = fork.features().get(index + 1).map(|feature| feature.id);
            fork.execute_deferred(model::Command::RollTo { before: after }).map_err(|e| refused(&fork, e))?;
        }
        let before: std::collections::HashSet<model::FeatureId> = fork.features().iter().map(|f| f.id).collect();
        fork.execute(model::Command::Batch { label: "preview".into(), commands }).map_err(|e| refused(&fork, e))?;
        let mut built: Vec<model::FeatureId> =
            fork.features().iter().map(|f| f.id).filter(|id| !before.contains(id)).collect();
        if let Some(id) = target {
            built.push(model_id(id));
        }
        let drafts: Vec<model::FeatureId> = fork
            .features()
            .iter()
            .filter(|f| matches!(&f.kind, model::FeatureKind::Draft(d) if d.of.is_some_and(|of| built.contains(&of))))
            .map(|f| f.id)
            .collect();
        built.extend(drafts.into_iter().filter(|id| !built.contains(id)).collect::<Vec<_>>());
        for id in &built {
            match fork.status(*id) {
                Some(model::FeatureStatus::Ok) => {}
                Some(model::FeatureStatus::Failed(message)) => return Err(message.clone()),
                _ => return Err("This feature could not be previewed, so apply it to see it.".into()),
            }
        }
        let last = built.iter().copied().max_by_key(|id| fork.index_of(*id)).ok_or("Nothing to preview")?;
        let body = fork.body_after(last).ok_or("This feature leaves no solid to preview")?;
        let topology = fork.kernel().topology(body).map_err(|e| e.to_string())?;
        let mut made: HashMap<FaceId, FeatureId> = HashMap::new();
        let mut copies: std::collections::BTreeMap<u32, (Vec3, f64)> = Default::default();
        for face in &topology.faces {
            let Ok(r) = fork.face_ref(face.id) else { continue };
            if built.contains(&r.feature) {
                made.insert(face.id, PREVIEW_MADE as FeatureId);
                if let model::Generator::Copy { instance } = r.generator {
                    let c = Vec3::new(face.centroid.x as f32, face.centroid.y as f32, face.centroid.z as f32);
                    let sum = copies.entry(instance).or_insert((Vec3::ZERO, 0.0));
                    sum.0 += c * face.area as f32;
                    sum.1 += face.area;
                }
            }
        }
        let mut guides = PreviewGuides::default();
        for (instance, (sum, area)) in copies {
            if area > 0.0 {
                guides.labels.push((sum / area as f32, soliddraft_kernel_api::copy_label(instance)));
            }
        }
        for id in &built {
            let Some(model::FeatureKind::Draft(d)) = fork.feature(*id).map(|f| &f.kind) else { continue };
            // A draft tilts faces it names, so they carry the mark too.
            for r in &d.faces {
                for face in fork.resolve_picked_faces(r, body).unwrap_or_default() {
                    made.insert(face, PREVIEW_MADE as FeatureId);
                }
            }
            if d.of.is_none()
                && let Ok(plane) = fork.plane_of(&d.neutral, body)
            {
                let pull = match &d.pull {
                    Some(r) => fork.pull_of(r, body).unwrap_or(plane.normal),
                    None => plane.normal,
                };
                guides = draft_guides(guides, &plane, &topology, if d.reverse { -pull } else { pull });
            }
        }
        let mesh = preview_mesh_marked(fork.kernel().as_ref(), body, &self.tess_params, &made)?;
        Ok((Preview { result: Some(mesh), tool: None, removes: false, guides }, fork))
    }

    /// The depth arrow of an extrusion or cut previewed as built. It stands on the sketch
    /// plane under the middle of the faces the preview made and is as long as the
    /// extrusion's extent: its depth, or for Through All as far as the cut faces reach.
    /// It needs no kernel work. An extrusion up to the part's boundary has none.
    pub(crate) fn extrusion_arrow(&self, params: &crate::state::EditorParams, built: &Preview) -> Option<PreviewArrow> {
        use crate::state::EditorParams;
        let plane_of = |sketch: FeatureId| self.feature(sketch).and_then(|f| f.plane);
        // The plane, the direction, and the depth unless the extent is Through All.
        let (plane, dir, depth) = match params {
            EditorParams::Extrude(p) if p.end == EndKind::Blind => {
                let plane = match p.sketch {
                    Some(sketch) => plane_of(sketch)?,
                    None => p.plane.to_kernel(),
                };
                (plane, if p.flip { -plane.normal } else { plane.normal }, Some(p.depth))
            }
            EditorParams::Cut(p) if p.up_to.is_none() => {
                let plane = plane_of(p.sketch)?;
                (plane, if p.flip { plane.normal } else { -plane.normal }, (!p.through_all).then_some(p.depth))
            }
            _ => return None,
        };
        let mesh = built.result.as_ref()?;
        let made: Vec<Vec3> = mesh
            .positions
            .iter()
            .zip(&mesh.face_features)
            .filter(|(_, feature)| **feature == PREVIEW_MADE)
            .map(|(p, _)| *p)
            .collect();
        let first = *made.first()?;
        let bounds = made.iter().fold((first, first), |(lo, hi), p| (lo.min(*p), hi.max(*p)));
        let Some(depth) = depth else {
            let origin = Vec3::new(plane.origin.x as f32, plane.origin.y as f32, plane.origin.z as f32);
            let along = Vec3::new(dir.x as f32, dir.y as f32, dir.z as f32).normalize_or_zero();
            let reach = made.iter().map(|p| (*p - origin).dot(along)).fold(f32::MIN, f32::max);
            let mut arrow = arrow_in(bounds, &plane, dir, f64::from(reach.max(0.0)), false)?;
            arrow.text = "Through all".into();
            return Some(arrow);
        };
        arrow_in(bounds, &plane, dir, depth, true)
    }

    /// Builds the sweep tool for the editor without changing the document.
    /// Temporary bodies are released on both success and refusal.
    pub fn preview_sweep(&self, params: &model::SweepFeature) -> Result<Preview, String> {
        let (profiles, _) = self.sketch_profiles(app_id(params.sketch))?;
        let k = self.kernel();
        let failure = |error: soliddraft_kernel_api::KernelError| match error {
            soliddraft_kernel_api::KernelError::InvalidInput(message)
            | soliddraft_kernel_api::KernelError::Unsupported(message) => message,
            soliddraft_kernel_api::KernelError::Profile(error) => error.to_string(),
            _ => "This sweep could not finish. Try a simpler profile or path".into(),
        };
        let mut made = Vec::new();
        let result = (|| -> Result<Arc<DisplayMesh>, String> {
            let mut body = None;
            for profile in profiles {
                let sheet = k.create_body_from_profile(&OpTag::new("preview-profile"), &profile).map_err(failure)?;
                made.push(sheet.body);
                let tool = k.sweep(&OpTag::new("preview-sweep"), sheet.body, &params.path).map_err(failure)?;
                made.push(tool.body);
                body = Some(match body {
                    None => tool.body,
                    Some(previous) => {
                        let joined = k
                            .boolean(&OpTag::new("preview-union"), BooleanOp::Union, previous, tool.body)
                            .map_err(failure)?;
                        made.push(joined.body);
                        joined.body
                    }
                });
            }
            self.mesh_of(body.ok_or("Select a closed sketch to sweep")?)
                .map_err(|_| "This sweep could not be displayed. Try a simpler profile".into())
        })();
        self.release_all(&made);
        Ok(Preview { result: None, tool: Some(result?), removes: false, guides: Default::default() })
    }

    /// Builds the extrusion tool without changing the document.
    pub fn preview_extrude(&self, params: &ExtrudeParams) -> Result<Preview, String> {
        if params.end != EndKind::Blind {
            // An extrusion up to the part's boundary previews only once applied.
            return Ok(Preview::default());
        }
        let (profiles, plane) = match params.sketch {
            Some(s) => self.sketch_profiles(s)?,
            None => {
                let plane = params.plane.to_kernel();
                (vec![params.profile.to_kernel(plane)], plane)
            }
        };
        if let Some(sketch) = params.sketch {
            self.check_text_extrusion(sketch, profiles.len())?;
        }
        let dir = if params.flip { -plane.normal } else { plane.normal };
        let (tool, made) = self.extrude_profiles(&profiles, dir, params.depth).map_err(|e| e.to_string())?;
        let mesh = self.mesh_of(tool);
        self.release_all(&made);
        let mesh = mesh?;
        let arrow = depth_arrow(&mesh, &plane, dir, params.depth, true);
        Ok(Preview {
            result: None,
            tool: Some(mesh),
            removes: false,
            guides: PreviewGuides { arrow, ..Default::default() },
        })
    }

    /// The body after a cut and the material it removes.
    pub fn preview_cut(&self, params: &CutParams, before: Option<BodyId>) -> Result<Preview, String> {
        let base = before.ok_or("nothing to cut yet; extrude a base first")?;
        if params.up_to.is_some() {
            // A cut up to the part's boundary previews only once applied.
            return Ok(Preview::default());
        }
        let (profiles, plane) = self.sketch_profiles(params.sketch)?;
        self.check_text_extrusion(params.sketch, profiles.len())?;
        let dir = if params.flip { plane.normal } else { -plane.normal };
        let depth = if params.through_all { self.through_all_depth(base) } else { params.depth };
        let (tool, mut made) = self.extrude_profiles(&profiles, dir, depth).map_err(|e| e.to_string())?;
        let tool_mesh = self.mesh_of(tool);
        let result = self.kernel().boolean(&OpTag::new("preview"), BooleanOp::Subtract, base, tool);
        let result_mesh = match &result {
            Ok(r) => {
                made.push(r.body);
                self.mesh_of(r.body).ok()
            }
            Err(_) => None,
        };
        self.release_all(&made);
        let err = result.err().map(|e| e.to_string());
        let tool_mesh = tool_mesh.ok();
        let arrow = tool_mesh.as_ref().and_then(|m| {
            depth_arrow(m, &plane, dir, depth, !params.through_all).map(|mut arrow| {
                if params.through_all {
                    arrow.text = "Through all".into();
                }
                arrow
            })
        });
        let guides = PreviewGuides { arrow, ..Default::default() };
        let preview = Preview { result: result_mesh, tool: tool_mesh, removes: true, guides };
        match err {
            Some(e) => Err(e),
            None => Ok(preview),
        }
    }

    /// The body after the fillet or chamfer `b` of `before`.
    pub fn preview_rounding(
        &self,
        b: &model::BlendFeature,
        chamfer: bool,
        before: Option<BodyId>,
    ) -> Result<Preview, String> {
        let base = before.ok_or("nothing to round yet")?;
        if b.edges.is_empty() {
            return Err("select at least one edge".into());
        }
        let mut edges = Vec::new();
        for r in &b.edges {
            let found = self.model.resolve_picked_edges(r, base);
            edges.extend(found.map_err(|repair| format!("{}: {}", r.label, repair.message))?);
        }
        let k = self.kernel();
        let r = self.model.round(&OpTag::new("preview"), b, chamfer, &edges, base)?;
        // The faces the rounding makes carry the preview mark, so the viewport can tint them.
        // An approximate result is new throughout, so its rounds are found by their roles.
        let rounds: Vec<FaceId> = r
            .record
            .face_roles
            .iter()
            .filter(|o| {
                matches!(
                    o.role,
                    soliddraft_kernel_api::FaceRole::Blend { .. } | soliddraft_kernel_api::FaceRole::Corner { .. }
                )
            })
            .map(|o| o.face)
            .collect();
        let made: HashMap<FaceId, FeatureId> = if rounds.is_empty() { &r.record.faces.created } else { &rounds }
            .iter()
            .map(|face| (*face, PREVIEW_MADE as FeatureId))
            .collect();
        let mesh = preview_mesh_marked(k.as_ref(), r.body, &self.tess_params, &made);
        let _ = k.release(r.body);
        Ok(Preview { result: Some(mesh?), tool: None, removes: false, guides: Default::default() })
    }

    /// The picked edges of a fillet or chamfer on `body`, sampled along their curves for
    /// the viewport to mark. An edge that no longer resolves is left out.
    pub fn edge_paths(&self, refs: &[EdgeRef], body: Option<BodyId>) -> Vec<Vec<Vec3>> {
        let Some(body) = body else { return Vec::new() };
        let picked: Vec<EdgeId> =
            refs.iter().flat_map(|r| self.model.resolve_picked_edges(r, body).unwrap_or_default()).collect();
        if picked.is_empty() {
            return Vec::new();
        }
        edge_polylines(self.kernel().as_ref(), body, &self.tess_params)
            .into_iter()
            .filter(|p| picked.contains(&p.edge))
            .map(|p| p.points.iter().map(|q| Vec3::new(q.x as f32, q.y as f32, q.z as f32)).collect())
            .collect()
    }

    /// Preview an analytic shell through the same kernel operation as a committed feature.
    pub fn preview_shell(&self, shell: &model::ShellFeature, before: Option<BodyId>) -> Result<Preview, String> {
        let body = before.ok_or("nothing to shell yet")?;
        shell.check_thickness()?;
        if shell.open_faces.is_all() {
            let thickness = shell.thickness.constant().expect("validated all-faces thickness");
            self.kernel().shell_all_faces(body, thickness).map_err(|error| error.to_string())?;
            return Ok(Preview {
                result: Some(Arc::default()),
                tool: None,
                removes: false,
                guides: Default::default(),
            });
        }
        let mut faces = Vec::new();
        for reference in shell.open_faces.picked() {
            let found = self.model.resolve_picked_faces(reference, body);
            faces.extend(found.map_err(|repair| format!("{}: {}", reference.label, repair.message))?);
        }
        let result = self
            .kernel()
            .shell_with_grade(&OpTag::new("preview"), body, &faces, wall_grade(&shell.thickness)?)
            .map_err(|error| error.to_string())?;
        if let Some(refusal) = model::shell_refusal(&result) {
            let _ = self.kernel().release(result.body);
            return Err(refusal.into());
        }
        let mesh = self.mesh_of(result.body);
        let _ = self.kernel().release(result.body);
        Ok(Preview { result: Some(mesh?), tool: None, removes: false, guides: Default::default() })
    }

    pub fn preview_offset(&self, offset: &model::OffsetFeature, before: Option<BodyId>) -> Result<Preview, String> {
        let body = before.ok_or("Offset needs a body")?;
        let result = self.kernel().offset(&OpTag::new("preview"), body, offset.distance).map_err(plain_kernel_error)?;
        let mesh = self.mesh_of(result.body);
        let _ = self.kernel().release(result.body);
        Ok(Preview { result: Some(mesh?), tool: None, removes: false, guides: Default::default() })
    }

    pub fn preview_thicken(&self, thicken: &model::ThickenFeature, before: Option<BodyId>) -> Result<Preview, String> {
        let body = before.ok_or("Thicken needs a body")?;
        let mut faces = Vec::new();
        for face in &thicken.faces {
            faces.extend(self.model.resolve_picked_faces(face, body).map_err(|r| r.message)?);
        }
        thicken.thickness.check_thickness()?;
        let result = self
            .kernel()
            .thicken_with_grade(&OpTag::new("preview"), body, faces, wall_grade(&thicken.thickness)?, thicken.side)
            .map_err(plain_kernel_error)?;
        let mesh = self.mesh_of(result.body);
        let _ = self.kernel().release(result.body);
        Ok(Preview { result: Some(mesh?), tool: None, removes: false, guides: Default::default() })
    }

    fn mesh_of(&self, body: BodyId) -> Result<Arc<DisplayMesh>, String> {
        preview_mesh(self.kernel().as_ref(), body, &self.tess_params)
    }

    /// The body's edges at the shown level's parameters.
    fn edge_polylines(&self, body: BodyId) -> Vec<EdgePolyline> {
        edge_polylines(self.kernel().as_ref(), body, &self.tess_params)
    }

    /// A persistent reference to an edge of the part, for fillets and chamfers.
    pub fn edge_ref(&self, edge: EdgeId) -> Option<EdgeRef> {
        if !self.current_exact_display() {
            return None;
        }
        self.model.edge_ref(edge).ok()
    }

    /// Persistent references to the edges on a face's boundary, so a picked face can
    /// stand for its edges in a fillet or chamfer. Smooth edges, where the face meets its
    /// neighbour tangentially, are left out, as SolidWorks leaves them out of a face
    /// pick. None unless every edge kept has a name.
    pub fn face_edge_refs(&self, face: FaceId) -> Option<Vec<EdgeRef>> {
        if !self.current_exact_display() {
            return None;
        }
        let body = self.display_body()?;
        let kernel = self.kernel().as_ref();
        let topology = kernel.topology(body).ok()?;
        topology
            .face(face)?
            .edges
            .iter()
            .filter(|&&e| !crate::fillet_collect::smooth(kernel, body, &topology, e))
            .map(|&e| self.model.edge_ref(e).ok())
            .collect()
    }

    /// A persistent reference to a planar face of the part, for sketching on it. A piece
    /// of a split face names the plane all its pieces share.
    pub fn face_ref(&self, face: FaceId) -> Option<FaceRef> {
        if !self.current_exact_display() {
            return None;
        }
        let nf = self.faces.iter().find(|f| f.id == face)?;
        if nf.surface != SurfaceKind::Plane {
            return None;
        }
        self.model.plane_ref(face).ok()
    }

    /// A persistent reference to any face of the part, for drafts and end faces.
    pub fn any_face_ref(&self, face: FaceId) -> Option<FaceRef> {
        if !self.current_exact_display() {
            return None;
        }
        self.model.face_ref(face).ok()
    }

    /// A reference to a face and every piece a later feature splits it into, as a
    /// projected imprint takes its faces. A piece of a split face names the whole face.
    pub fn face_pieces_ref(&self, face: FaceId) -> Option<FaceRef> {
        if !self.current_exact_display() {
            return None;
        }
        self.model.face_pieces_ref(face).ok()
    }

    /// The item the eye of an origin plane or a plane feature shows and hides, when
    /// `selection` is one.
    pub fn plane_item(&self, selection: Selection) -> Option<ViewItem> {
        match selection {
            Selection::Reference(Reference::Plane(plane)) => Some(ViewItem::Plane(plane)),
            Selection::Feature(id) if self.feature(id)?.kind.is_plane() => Some(ViewItem::Feature(id)),
            _ => None,
        }
    }

    /// The plane of a selected flat face, origin plane or plane feature.
    pub fn selection_plane(&self, selection: Selection) -> Option<Plane> {
        match selection {
            Selection::Face(face) => self.face_plane(face),
            Selection::Reference(Reference::Plane(plane)) => Some(plane.to_kernel()),
            Selection::Feature(id) => self.plane_item(selection).and_then(|_| self.feature(id)?.plane),
            _ => None,
        }
    }

    /// The sketch plane on a planar face of the displayed part.
    pub fn face_plane(&self, face: FaceId) -> Option<Plane> {
        if !self.current_exact_display() {
            return None;
        }
        let plane = |body| {
            let topology = self.kernel().topology(body).ok()?;
            let info = topology.face(face)?;
            Some(model::plane_on_face(info.normal?, info.centroid))
        };
        if self.model.next_body() == 1 {
            return plane(self.display_body()?);
        }
        self.model.live_bodies().into_iter().find_map(|(_, body)| plane(body))
    }

    pub fn mass_properties(&self, id: FeatureId) -> Option<soliddraft_kernel_api::MassProperties> {
        self.measure_mass(id).ok()
    }

    /// The mass properties after a feature, or why there are none.
    pub fn measure_mass(&self, id: FeatureId) -> Result<soliddraft_kernel_api::MassProperties, String> {
        let body = self.feature(id).filter(|_| self.current_exact_display()).and_then(|f| f.body);
        let body = body.ok_or("no measurable body")?;
        self.kernel().mass_properties(body).map_err(|error| crate::measure::mass::refusal(&error.to_string()))
    }

    /// A face's area and area centroid, and whether they are estimates, judged by the face's
    /// own body. Why there are none, on a part that is refused.
    pub fn face_numbers(&self, face: FaceId) -> Result<(f64, Vec3, bool), String> {
        let face = self.named_face(face).ok_or("no such face")?;
        match self.kernel().estimated_face(face.body, face.id) {
            Ok(Some((area, centroid))) => Ok((area, kv(centroid), true)),
            Ok(None) => Ok((face.area, face.centroid, false)),
            Err(error) => Err(crate::measure::mass::refusal(&error.to_string())),
        }
    }

    pub fn bounds(&self) -> Option<(Vec3, Vec3)> {
        if self.model.active_field().is_some() {
            let bounds = self.kernel().topology(self.display_body()?).ok()?.bbox;
            return Some((kv(bounds.min), kv(bounds.max)));
        }
        if let Some(mesh) = self.provisional_mesh() {
            return mesh.bounds();
        }
        let mut acc: Option<(Vec3, Vec3)> = None;
        for m in self.meshes.values() {
            if let Some((lo, hi)) = m.bounds() {
                acc = Some(match acc {
                    Some((a, b)) => (a.min(lo), b.max(hi)),
                    None => (lo, hi),
                });
            }
        }
        acc.or_else(|| self.pending_bounds())
    }

    /// The box of the body whose GPU preview the browser's device is still meshing. The
    /// preview carries the same box once it lands (see `gpu_display_mesh`), so a fit made
    /// before then, as opening a part does, frames the part and not an empty document.
    fn pending_bounds(&self) -> Option<(Vec3, Vec3)> {
        let (body, _) = self.gpu_pending.as_ref()?;
        let bbox = self.kernel().topology(*body).ok()?.bbox;
        Some((kv(bbox.min), kv(bbox.max)))
    }

    pub fn selection_feature(&self, sel: Selection) -> Option<FeatureId> {
        self.describe(sel).and_then(|i| i.feature)
    }

    /// The entity behind a pick id from the id buffer.
    pub fn pick(&self, pick: u32) -> Option<PickEntry> {
        let picks = self.provisional.as_ref().map_or(self.picks.as_slice(), |view| view.display.picks());
        let entry = picks.get(pick.checked_sub(1)? as usize).copied()?;
        (self.provisional.is_none() || matches!(entry, PickEntry::Face(_, _))).then_some(entry)
    }

    /// The pick id of a selected face, for the shader's highlight.
    /// What a pick id of the display stands for.
    pub fn pick_entry(&self, pick: u32) -> Option<PickEntry> {
        let picks = self.provisional.as_ref().map_or(self.picks.as_slice(), |view| view.display.picks());
        picks.get((pick as usize).wrapping_sub(1)).copied()
    }

    /// The middle of a flat face in its own sketch frame.
    pub fn face_centre(&self, face: FaceId) -> Option<crate::sketch::P2> {
        let plane = self.face_plane(face)?;
        let find = |(_, body)| self.kernel().topology(body).ok()?.face(face).map(|f| f.centroid);
        let d = self.model.live_bodies().into_iter().find_map(find)? - plane.origin;
        Some(crate::sketch::P2::new(d.dot(plane.x_dir), d.dot(plane.y_dir())))
    }

    pub fn pick_of_face(&self, face: FaceId) -> Option<u32> {
        let picks = self.provisional.as_ref().map_or(self.picks.as_slice(), |view| view.display.picks());
        picks.iter().position(|p| matches!(p, PickEntry::Face(_, f) if *f == face)).map(|i| i as u32 + 1)
    }

    pub fn pick_of_edge(&self, edge: EdgeId) -> Option<u32> {
        if self.provisional.is_some() {
            return None;
        }
        self.picks.iter().position(|p| matches!(p, PickEntry::Edge(_, e) if *e == edge)).map(|i| i as u32 + 1)
    }

    /// A persistent name for a picked corner: the faces that meet at it. None when the
    /// part on screen is not the exact body or the corner cannot be named.
    pub fn vertex_ref(&self, key: VertexKey) -> Option<model::VertexRef> {
        if !self.current_exact_display() {
            return None;
        }
        let at = self.vertex_position(key)?;
        let body = self.display_body()?;
        let topology = self.model.kernel().topology(body).ok()?;
        let distance = |v: &soliddraft_kernel_api::VertexInfo| {
            Vec3::new(v.position.x as f32, v.position.y as f32, v.position.z as f32).distance(at)
        };
        let nearest = topology.vertices.iter().min_by(|a, b| distance(a).total_cmp(&distance(b)))?;
        if distance(nearest) > 1e-3 {
            return None;
        }
        self.model.vertex_ref(nearest.id).ok()
    }

    pub fn vertex_position(&self, key: VertexKey) -> Option<Vec3> {
        if self.provisional.is_some() {
            return None;
        }
        self.picks.iter().find_map(|p| match p {
            PickEntry::Vertex(k, pos) if *k == key => Some(*pos),
            _ => None,
        })
    }

    /// The key the interface has for a vertex of a drawn body, when it is one of its corners.
    pub(crate) fn corner_key(&self, vertex: soliddraft_kernel_api::VertexId) -> Option<VertexKey> {
        let bodies = self.display_body().into_iter().chain(self.meshes.keys().copied());
        bodies.into_iter().find_map(|body| {
            let corners = corners(&self.kernel().topology(body).ok()?);
            let index = corners.iter().position(|(id, _)| *id == vertex)?;
            self.picks.iter().find_map(|p| match p {
                PickEntry::Vertex(key, at) if key.index as usize == index && *at == corners[index].1 => Some(*key),
                _ => None,
            })
        })
    }

    /// The measured source deviation of an unchanged imported face. The record
    /// covers the import body only, so a later modified body never inherits it.
    pub fn import_face_tolerance(&self, id: FaceId) -> Option<&soliddraft_kernel_api::FaceTolerance> {
        let named = self.named_face(id)?;
        let feature = self.feature(named.feature)?;
        let body = self.display_body()?;
        if feature.body != Some(body) || !matches!(feature.kind, FeatureKind::ImportStep(_)) {
            return None;
        }
        let key = named.imported_key.as_ref()?;
        let record = self.model.import_record(model_id(named.feature))?;
        record.face_tolerances.iter().find(|tolerance| &tolerance.face == key)
    }

    pub fn named_face(&self, id: FaceId) -> Option<&NamedFace> {
        self.faces.iter().find(|f| f.id == id)
    }

    pub fn named_edge(&self, id: EdgeId) -> Option<&NamedEdge> {
        self.edges.iter().find(|e| e.id == id)
    }

    pub fn describe(&self, sel: Selection) -> Option<EntityInfo> {
        if self.provisional.is_some() && matches!(sel, Selection::Edge(_) | Selection::Vertex(_)) {
            return None;
        }
        if let Some(view) = &self.provisional
            && let Selection::Face(face) = sel
        {
            let (feature, label, _) = view.display.face(face)?;
            return Some(EntityInfo {
                title: label.into(),
                feature: Some(feature),
                details: vec![("State".into(), "Revision-bound preview · working".into())],
            });
        }
        match sel {
            Selection::Reference(reference) => {
                let title = match reference {
                    Reference::Origin => "Origin".to_owned(),
                    Reference::Plane(plane) => self.model().datum_name(plane.to_model()).to_owned(),
                    Reference::Axis(axis) => axis.label().to_owned(),
                };
                Some(EntityInfo { title, feature: None, details: Vec::new() })
            }
            Selection::Body => {
                self.display_body()?;
                let end = self.rollback.unwrap_or(self.features.len()).min(self.features.len());
                let contributing = self.body_features();
                let built =
                    self.features[..end].iter().filter(|f| contributing.contains(&f.id) && f.body.is_some()).count();
                let mut details =
                    vec![("Built from".to_owned(), format!("{built} feature{}", if built == 1 { "" } else { "s" }))];
                if self.body_is_surface(self.active_body) {
                    details.push(("Kind".to_owned(), "Surface: open faces, no volume or mass".to_owned()));
                }
                if let Some(words) = self.display_body().and_then(|body| self.kernel_body_accuracy_words(body)) {
                    details.push(("Accuracy".to_owned(), words));
                }
                details.extend(self.display_body().into_iter().flat_map(|body| crate::fit::rows(self, body)));
                Some(EntityInfo { title: self.body_name(self.active_body), feature: None, details })
            }
            Selection::Feature(id) => {
                let f = self.feature(id)?;
                let mut details = Vec::new();
                match &f.kind {
                    FeatureKind::Combine { operation, tool } => {
                        details.push(("Operation".into(), crate::multibody::operation_name(*operation).into()));
                        details.push(("Tool body".into(), format!("Body {}", tool + 1)));
                    }
                    FeatureKind::Plastic(part) => {
                        details.push(("Size".to_owned(), f.summary()));
                        if let crate::plastic::Plastic::Snap(snap) = part {
                            details.push(("Stretch".to_owned(), format!("{:.1}%", snap.strain_percent())));
                        }
                    }
                    FeatureKind::ReferencePlane(p)
                    | FeatureKind::Parting(model::plastic::PartingFeature { plane: p, .. }) => {
                        let source = match p {
                            model::SketchPlane::Datum { datum, .. } => self.model().datum_name(*datum).to_owned(),
                            model::SketchPlane::Feature { feature, .. } => self
                                .feature(app_id(*feature))
                                .map(|f| f.name.clone())
                                .unwrap_or_else(|| "Missing plane".into()),
                            model::SketchPlane::Face { face } | model::SketchPlane::FaceOffset { face, .. } => {
                                face.label.clone()
                            }
                            model::SketchPlane::Context { context, .. } => context.label(),
                        };
                        details.push(("Source".into(), source));
                        details.push(("Offset".into(), format!("{} mm", fmt_mm(p.offset()))));
                        if let FeatureKind::Parting(p) = &f.kind {
                            details.push(("Draft".into(), format!("{}°", fmt_mm(p.draft_deg))));
                            details.push(("Wall".into(), format!("{} mm", fmt_mm(p.wall))));
                        }
                    }
                    FeatureKind::Sketch(s) => {
                        details.push((
                            "Plane".to_owned(),
                            match &s.plane {
                                SketchPlane::Feature { feature, .. } => self
                                    .feature(*feature)
                                    .map(|f| f.name.clone())
                                    .unwrap_or_else(|| "Missing plane".into()),
                                _ => s.plane.label(),
                            },
                        ));
                        let (dims, rels) = s.sketch.counts();
                        details.push(("Entities".to_owned(), s.sketch.drawn().count().to_string()));
                        details.push(("Relations".to_owned(), format!("{rels} relations, {dims} dimensions")));
                        details.push(("State".to_owned(), s.sketch.status.label().to_owned()));
                    }
                    FeatureKind::Extrude(p) => {
                        let profile = match p.sketch {
                            Some(s) => self.feature(s).map(|f| f.name.clone()).unwrap_or("missing sketch".into()),
                            None => format!("{} on {}", p.profile.summary(), p.plane.label()),
                        };
                        details.push(("Profile".to_owned(), profile));
                        details.push(("Depth".to_owned(), f.summary()));
                    }
                    FeatureKind::Loft(_) => {
                        details.push(("Profiles".into(), f.summary()));
                    }
                    FeatureKind::Sweep(s) => {
                        details.push((
                            "Profile".into(),
                            self.feature(app_id(s.sketch)).map(|f| f.name.clone()).unwrap_or("Missing sketch".into()),
                        ));
                        details.push(("Path".into(), f.summary()));
                    }
                    FeatureKind::Revolve(r) => {
                        details.push((
                            "Profile".to_owned(),
                            self.feature(app_id(r.sketch)).map(|f| f.name.clone()).unwrap_or("missing sketch".into()),
                        ));
                        details.push(("Angle".to_owned(), f.summary()));
                        if !r.operation.is_boss() {
                            details.push(("Operation".to_owned(), "Removes material".to_owned()));
                        }
                    }
                    FeatureKind::Cut(p) => {
                        details.push((
                            "Profile".to_owned(),
                            self.feature(p.sketch).map(|f| f.name.clone()).unwrap_or("missing sketch".into()),
                        ));
                        details.push(("End".to_owned(), f.summary()));
                    }
                    FeatureKind::Fillet(p) => {
                        details.push(("Edges".to_owned(), p.edges.len().to_string()));
                        details.push(("Radius".to_owned(), format!("{} mm", fmt_mm(p.radius))));
                    }
                    FeatureKind::Chamfer(p) => {
                        details.push(("Edges".to_owned(), p.edges.len().to_string()));
                        details.push(("Distance".to_owned(), format!("{} mm", fmt_mm(p.distance))));
                        if let Some(other) = p.other_distance {
                            details.push(("Second distance".into(), format!("{} mm", fmt_mm(other))));
                        }
                    }
                    FeatureKind::Hole(h) => {
                        details.push(("Face".to_owned(), h.face.label.clone()));
                        details.push(("Holes".to_owned(), h.points.len().to_string()));
                        details.push(("Diameter".to_owned(), format!("{} mm", fmt_mm(h.diameter))));
                        let depth = h.specified_depth().map_or_else(
                            || h.wizard.as_ref().map_or_else(String::new, |w| w.end_condition.label().to_owned()),
                            |depth| hole_depth_text(&depth, &h.tip),
                        );
                        details.push(("Depth".to_owned(), depth));
                        if let Some(head) = &h.head {
                            details.push(("Head".to_owned(), hole_head_text(head)));
                        }
                        if let Some(thread) = &h.thread {
                            details.push(("Thread".to_owned(), hole_thread_text(thread)));
                        }
                    }
                    FeatureKind::Shape(_) => {
                        details.push(("Operation".into(), f.summary()));
                    }
                    FeatureKind::Offset(_) | FeatureKind::Thicken(_) => {
                        details.push(("Size".into(), f.summary()));
                    }
                    FeatureKind::Wrap(_) => details.push(("Operation".into(), f.summary())),
                    FeatureKind::Thread(_) => details.push(("Thread".into(), f.summary())),
                    FeatureKind::Shell(s) => {
                        let open = match &s.open_faces {
                            model::ShellOpenings::All => "All".to_owned(),
                            model::ShellOpenings::Faces(faces) => faces.len().to_string(),
                        };
                        details.push(("Open faces".to_owned(), open));
                        details.push(("Wall thickness".to_owned(), f.summary()));
                    }
                    FeatureKind::Pattern(_) | FeatureKind::Mirror(_) => {
                        details.push(("Layout".to_owned(), f.summary()));
                    }
                    FeatureKind::Slot(_) | FeatureKind::BaseFlange(_) | FeatureKind::EdgeFlange(_) => {
                        details.push(("Size".to_owned(), f.summary()));
                    }
                    // A draft has an angle, not a layout of copies.
                    FeatureKind::Draft(_) => {
                        details.push(("Angle".to_owned(), f.summary()));
                    }
                    FeatureKind::DirectFace(d) => {
                        if let Some(face) = &d.face {
                            details.push(("Face".into(), face.label.clone()));
                        }
                        match &d.edit {
                            model::DirectFaceOperation::Replace { plane: Some(plane), .. } => {
                                details.push(("Replacement plane".into(), plane_ref_label(plane)));
                            }
                            model::DirectFaceOperation::Replace { support: Some(face), .. } => {
                                details.push(("Replacement face".into(), face.label.clone()));
                            }
                            _ => {}
                        }
                    }
                    FeatureKind::Lattice(l) => {
                        // A constant lattice keeps the rows it always had; a grade is shown.
                        if let Some(radius) = &l.radius_mm
                            && radius.constant().is_none()
                        {
                            details.push(("Beam radius, controls density".to_owned(), grade_text(radius, " mm")));
                        }
                        details.push(("Accuracy".to_owned(), format!("{} mm", fmt_mm(l.accuracy_mm))));
                        details.push(("Minimum detail".to_owned(), format!("{} mm", fmt_mm(l.min_detail_mm))));
                    }
                    FeatureKind::Gyroid(g) => {
                        details.push(("Period".to_owned(), format!("{} mm", fmt_mm(g.period_mm))));
                        let level = match &g.level {
                            soliddraft_kernel_api::Grade::Constant(v) => fmt_mm(*v),
                            graded => grade_text(graded, ""),
                        };
                        details.push(("Level".to_owned(), level));
                        details.push(("Accuracy".to_owned(), format!("{} mm", fmt_mm(g.accuracy_mm))));
                        details.push(("Minimum detail".to_owned(), format!("{} mm", fmt_mm(g.min_detail_mm))));
                    }
                    FeatureKind::Scan(s) => {
                        details.push(("File".into(), s.source.name.clone()));
                        details.push(("SHA-256".into(), s.source.sha256.clone()));
                        details.push(("Reference".into(), "No volume; original samples retained".into()));
                        if let Some(fit) = self.scan_deviation(id) {
                            details.push((
                                "Scan to part, sampled maximum".into(),
                                format!("{:.4} mm", fit.scan_to_part.max_mm),
                            ));
                            details.push((
                                "Part to scan, sampled maximum".into(),
                                format!("{:.4} mm", fit.part_to_scan.max_mm),
                            ));
                        }
                    }
                    FeatureKind::Form(f) => {
                        details.push(("Cage faces".to_owned(), f.cage.faces().len().to_string()));
                        details.push(("Cage points".to_owned(), f.cage.points().len().to_string()));
                    }
                    FeatureKind::ImportStep(i) => {
                        details.push(("File".to_owned(), i.source_name.clone()));
                        details.push(("SHA-256".to_owned(), i.sha256.clone()));
                        details.push(("Size".to_owned(), format!("{} bytes", i.source.len())));
                        details.push(("Answers".to_owned(), i.decisions.len().to_string()));
                        if let Some(record) = self.model().import_record(model_id(id)) {
                            details.extend(crate::import::record_rows(record));
                        }
                    }
                }
                // Whether or not its mass is known yet, a non-certified result says so.
                if !f.is_sketch()
                    && let Some(body) = f.body
                    && let Some(words) = self.kernel_body_accuracy_words(body)
                {
                    details.push(("Accuracy".to_owned(), words));
                    details.extend(crate::fit::rows(self, body));
                }
                if !f.is_sketch()
                    && !matches!(&f.kind, FeatureKind::Scan(scan) if scan.fit.is_none())
                    && self.current_exact_display()
                    && let Some(body) = f.body
                    && let Some(mp) = crate::measure::mass::cached(self, body)
                {
                    let estimate = crate::measure::mass::estimate(mp.estimate());
                    details.push(("Volume".to_owned(), mp.volume.text(0, "mm³")));
                    details.push(("Surface area".to_owned(), format!("{:.0} mm²{estimate}", mp.area)));
                    let material = self.material();
                    let mass = soliddraft_materials::mass::of_body(&mp, material);
                    details.push((
                        "Mass".into(),
                        match mass {
                            Ok(mass) => mass.kg.text(6, "kg"),
                            Err(why) => why.to_string(),
                        },
                    ));
                    details.push((
                        "Centre of mass".into(),
                        format!("{:.3}, {:.3}, {:.3} mm{estimate}", mp.centroid.x, mp.centroid.y, mp.centroid.z),
                    ));
                }
                let made = self.faces.iter().filter(|nf| nf.feature == id).count();
                if made > 0 {
                    details.push(("Faces made".to_owned(), made.to_string()));
                }
                match &f.status {
                    FeatureStatus::Error(e) => details.push(("Error".to_owned(), e.clone())),
                    FeatureStatus::NeedsRepair(items) => details.push((
                        "Needs repair".to_owned(),
                        items.iter().map(|i| i.label.as_str()).collect::<Vec<_>>().join(", "),
                    )),
                    FeatureStatus::Inactive if f.suppressed => {
                        details.push(("State".to_owned(), "Suppressed".to_owned()))
                    }
                    FeatureStatus::Inactive => details.push(("State".to_owned(), "Rolled back".to_owned())),
                    FeatureStatus::Ok => {}
                    FeatureStatus::Pending => details.push(("State".into(), "Working".into())),
                    FeatureStatus::AnsweredWithinBound(bound) => {
                        details.push((WITHIN_BOUND_LABEL.into(), bound.description()))
                    }
                }
                Some(EntityInfo { title: f.name.clone(), feature: Some(id), details })
            }
            Selection::Face(fid) => {
                let nf = self.named_face(fid)?;
                let f = self.feature(nf.feature);
                let surface = match nf.surface {
                    SurfaceKind::Plane => "Planar",
                    SurfaceKind::Cylinder => "Cylindrical",
                    SurfaceKind::Cone => "Conical",
                    SurfaceKind::Sphere => "Spherical",
                    SurfaceKind::Torus => "Toroidal",
                    SurfaceKind::Spline => "Spline",
                    SurfaceKind::Other => "Other",
                };
                let name = f.map(|f| f.name.clone()).unwrap_or("Body".into());
                let details = vec![
                    ("Feature".to_owned(), name.clone()),
                    ("Surface".to_owned(), surface.to_owned()),
                    (
                        "Carrier accuracy".into(),
                        match nf.accuracy {
                            soliddraft_kernel_api::FaceAccuracy::Exact => "Exact".into(),
                            soliddraft_kernel_api::FaceAccuracy::Fitted { max_deviation_mm } => {
                                format!("Fitted, deviation ≤ {max_deviation_mm:e} mm")
                            }
                            soliddraft_kernel_api::FaceAccuracy::Unknown => "Unknown".into(),
                            soliddraft_kernel_api::FaceAccuracy::Approximate { tolerance_mm } => {
                                format!("Approximate, built within {tolerance_mm} mm")
                            }
                        },
                    ),
                ];
                let mut details = details;
                match self.face_numbers(fid) {
                    Ok((area, c, estimate)) => {
                        let mark = if estimate { " (estimate)" } else { "" };
                        details.push(("Area".into(), format!("{area:.1} mm²{mark}")));
                        details.push(("Centroid".into(), format!("{:.2}, {:.2}, {:.2}{mark}", c.x, c.y, c.z)));
                    }
                    Err(why) => details.push(("Area".into(), why)),
                }
                if let Some(tolerance) = self.import_face_tolerance(fid) {
                    details.push((
                        "Import deviation".into(),
                        format!("≤ {} mm from source", tolerance.deviation_upper_mm),
                    ));
                    details.push(("Approved import limit".into(), format!("{} mm", tolerance.approved_tolerance_mm)));
                }
                Some(EntityInfo { title: format!("{} · {}", name, nf.label), feature: f.map(|f| f.id), details })
            }
            Selection::Edge(eid) => {
                let ne = self.named_edge(eid)?;
                let f = self.feature(ne.feature);
                let name = f.map(|f| f.name.clone()).unwrap_or("Body".into());
                let details =
                    vec![("Feature".to_owned(), name.clone()), ("Length".to_owned(), format!("{:.2} mm", ne.length))];
                Some(EntityInfo { title: format!("{} · {}", name, ne.label), feature: f.map(|f| f.id), details })
            }
            Selection::Vertex(key) => {
                let f = self.feature(key.feature)?;
                let p = self.vertex_position(key)?;
                let details = vec![
                    ("Feature".to_owned(), f.name.clone()),
                    ("Position".to_owned(), format!("{:.2}, {:.2}, {:.2} mm", p.x, p.y, p.z)),
                ];
                Some(EntityInfo {
                    title: format!("{} · Vertex {}", f.name, key.index + 1),
                    feature: Some(f.id),
                    details,
                })
            }
        }
    }
}

fn named_entities(model: &model::Document, body: BodyId, topology: &Topology) -> (Vec<NamedFace>, Vec<NamedEdge>) {
    let labels: HashMap<FaceId, model::FaceLabel> =
        model.face_labels(body).into_iter().filter_map(|(id, label)| Some((id, label?))).collect();
    let mut unnamed = 0;
    let faces = topology
        .faces
        .iter()
        .map(|face| {
            let (feature, label) = match labels.get(&face.id) {
                Some(label) => (app_id(label.feature), label.part.clone()),
                None => {
                    unnamed += 1;
                    (0, format!("Face {unnamed}"))
                }
            };
            NamedFace {
                id: face.id,
                body,
                feature,
                label,
                surface: face.surface,
                accuracy: face.accuracy,
                imported_key: face.origins.iter().find_map(|origin| match &origin.role {
                    soliddraft_kernel_api::FaceRole::Imported { key } => Some(key.clone()),
                    _ => None,
                }),
                area: face.area,
                centroid: kv(face.centroid),
            }
        })
        .collect();
    let makers: HashMap<EdgeId, Option<model::FeatureId>> = model.edge_features(body).into_iter().collect();
    let mut counters: HashMap<FeatureId, u32> = HashMap::new();
    let edges = topology
        .edges
        .iter()
        .map(|edge| {
            let feature = makers.get(&edge.id).copied().flatten().map(app_id).unwrap_or(0);
            let number = counters.entry(feature).or_default();
            *number += 1;
            NamedEdge {
                id: edge.id,
                feature,
                label: format!("Edge {number}"),
                length: edge.length,
                midpoint: kv(edge.midpoint),
            }
        })
        .collect();
    (faces, edges)
}

// The browser shows its kernel worker's proved part and has no early construction display.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub(crate) fn construction_view(
    display: soliddraft_kernel_api::ConstructionMesh,
    model: &model::Document,
) -> Result<ConstructionView, String> {
    let mut faces = Vec::with_capacity(display.faces.len());
    let mut picks = Vec::with_capacity(display.faces.len());
    let mut face_picks = HashMap::new();
    let mut makers = HashMap::new();
    for face in display.faces {
        let (origin, feature) = face
            .origins
            .iter()
            .find_map(|origin| {
                let feature = model::feature_of_tag(origin.tag.as_str())?;
                model.feature(feature)?;
                Some((origin, app_id(feature)))
            })
            .ok_or("a construction face has no feature origin in this revision")?;
        let label = format!("{:?}", origin.role);
        picks.push(PickEntry::Face(feature, face.id));
        face_picks.insert(face.id, picks.len() as u32);
        makers.insert(face.id, feature);
        faces.push(ConstructionFace { id: face.id, feature, label, origins: face.origins });
    }
    Ok(ConstructionView { mesh: Arc::new(display_faces(&display.mesh, &face_picks, &makers)), picks, faces })
}

/// A hole's depth and tip for people: "through", "12 mm, 118° tip".
pub fn hole_depth_text(depth: &soliddraft_kernel_api::HoleDepth, tip: &soliddraft_kernel_api::HoleTip) -> String {
    use soliddraft_kernel_api::{HoleDepth, HoleTip};
    match (depth, tip) {
        (HoleDepth::Through, _) => "through".to_owned(),
        (HoleDepth::Blind { depth }, HoleTip::Flat) => format!("{} mm, flat", fmt_mm(*depth)),
        (HoleDepth::Blind { depth }, HoleTip::Cone { angle_deg }) => {
            format!("{} mm, {}° tip", fmt_mm(*depth), fmt_mm(*angle_deg))
        }
    }
}

/// A hole's thread for people: "M6x1-6H, 12 mm", "M8x1-6H, full depth".
pub fn hole_thread_text(thread: &model::thread::HoleThread) -> String {
    match thread.length {
        Some(length) => format!("{}, {} mm", thread.designation(), fmt_mm(length)),
        None => format!("{}, full depth", thread.designation()),
    }
}

/// A hole's head for people: "counterbore Ø11 × 6.4", "countersink Ø13 × 90°".
pub fn hole_head_text(head: &soliddraft_kernel_api::HoleHead) -> String {
    match head {
        soliddraft_kernel_api::HoleHead::Counterbore { diameter, depth } => {
            format!("counterbore Ø{} × {}", fmt_mm(*diameter), fmt_mm(*depth))
        }
        soliddraft_kernel_api::HoleHead::Countersink { diameter, angle_deg } => {
            format!("countersink Ø{} × {}°", fmt_mm(*diameter), fmt_mm(*angle_deg))
        }
    }
}

/// The panels' state for a feature after a rebuild.
/// The features a form's OK makes or edits, `ids`, with the draft that is the Draft option
/// of one and the extrusion whose Draft option another is.
fn form_features(model: &model::Document, ids: impl Iterator<Item = model::FeatureId>) -> Vec<model::FeatureId> {
    let mut found: Vec<model::FeatureId> = Vec::new();
    for id in ids {
        let owner = match model.feature(id).map(|f| &f.kind) {
            Some(model::FeatureKind::Draft(d)) => d.of,
            _ => None,
        };
        let drafts = model
            .features()
            .iter()
            .filter(|f| matches!(&f.kind, model::FeatureKind::Draft(d) if d.of == Some(id)))
            .map(|f| f.id);
        for id in std::iter::once(id).chain(owner).chain(drafts) {
            if !found.contains(&id) {
                found.push(id);
            }
        }
    }
    found
}

/// Why `model` refused a command, naming features as the tree does, never by their ids. The
/// one feature it does not know is the one the command was about to add.
pub(crate) fn refused(model: &model::Document, error: model::CommandError) -> String {
    use model::CommandError as Refusal;
    let name = |id| model.feature(id).map_or_else(|| "The new feature".to_owned(), |f| f.name.clone());
    match error {
        Refusal::Order(feature, read) => format!("{} must come after {}, which it reads", name(feature), name(read)),
        Refusal::UnknownFeature(_) => "That feature is no longer in the part".into(),
        Refusal::WrongKind(id, kind) => format!("{} is not a {kind}", name(id)),
        Refusal::AfterLattice(id) => format!(
            "{} is the lattice stage and must stay last; return before the lattice to change the part",
            name(id)
        ),
        Refusal::AfterGyroid(id) => {
            format!("{} is the gyroid stage and must stay last; return before the gyroid to change the part", name(id))
        }
        other => other.to_string(),
    }
}

/// Why feature `id` did not build in `model`: it failed, a reference of it needs repair,
/// or an input of it does.
fn refusal(model: &model::Document, id: model::FeatureId) -> Option<String> {
    let name = |id: model::FeatureId| model.feature(id).map_or_else(|| id.to_string(), |f| f.name.clone());
    match model.status(id)? {
        model::FeatureStatus::Failed(message) => Some(message.clone()),
        model::FeatureStatus::RepairNeeded(repairs) => {
            Some(repairs.first().map_or_else(|| format!("{} needs repair", name(id)), |repair| repair.message.clone()))
        }
        model::FeatureStatus::Blocked(input) => Some(format!("{} needs repair first", name(*input))),
        _ => None,
    }
}

/// A sketch that follows the part, until a build has placed it: solved from its own definition,
/// which holds what it follows where that was last. `placed` is its last build, of another
/// definition, and still says which of its sources the part has lost.
fn as_defined(mut sketch: sketch::Sketch, placed: &sketch::Sketch) -> sketch::Sketch {
    for link in &mut sketch.links {
        let same = placed.links.iter().find(|l| l.kind == link.kind && l.reference == link.reference);
        link.missing = same.and_then(|l| l.missing.clone());
    }
    sketch::solve::solve(&mut sketch, None, true);
    sketch
}

fn view_status(
    kind: &model::FeatureKind,
    status: model::FeatureStatus,
    names: &HashMap<model::FeatureId, String>,
) -> FeatureStatus {
    match status {
        model::FeatureStatus::Ok => FeatureStatus::Ok,
        model::FeatureStatus::Suppressed | model::FeatureStatus::RolledBack => FeatureStatus::Inactive,
        model::FeatureStatus::Failed(message) => FeatureStatus::Error(message),
        model::FeatureStatus::Blocked(input) => FeatureStatus::Error(format!(
            "{} needs repair first",
            names.get(&input).cloned().unwrap_or_else(|| input.to_string())
        )),
        model::FeatureStatus::RepairNeeded(repairs) => FeatureStatus::NeedsRepair(
            repairs
                .iter()
                .map(|r| {
                    let (index, kind, label) = match (r.slot, kind) {
                        (model::ReferenceSlot::SketchPlane, model::FeatureKind::Sketch(s)) => {
                            let label = match &s.plane {
                                model::SketchPlane::Face { face } | model::SketchPlane::FaceOffset { face, .. } => {
                                    face.label.clone()
                                }
                                model::SketchPlane::Feature { feature, .. } => {
                                    names.get(feature).cloned().unwrap_or_else(|| "Reference plane".into())
                                }
                                model::SketchPlane::Datum { .. } => String::new(),
                                model::SketchPlane::Context { context, .. } => context.label(),
                            };
                            (0, RefKind::Plane, label)
                        }
                        (
                            model::ReferenceSlot::Edge { index },
                            model::FeatureKind::Fillet(b) | model::FeatureKind::Chamfer(b),
                        ) => {
                            let label = b.edges.get(index as usize).map(|e| e.label.to_string()).unwrap_or_default();
                            (index as usize, RefKind::Edge, label)
                        }
                        (model::ReferenceSlot::Edge { index }, model::FeatureKind::EdgeFlange(e)) => {
                            (index as usize, RefKind::Edge, e.edge.label.to_string())
                        }
                        (model::ReferenceSlot::Edge { index }, model::FeatureKind::Thread(t)) => {
                            (index as usize, RefKind::Edge, t.edge.label.to_string())
                        }
                        (model::ReferenceSlot::Face { index }, model::FeatureKind::Wrap(w)) => {
                            let label = w.face.as_ref().map(|f| f.label.clone()).unwrap_or_default();
                            (index as usize, RefKind::Face, label)
                        }
                        (model::ReferenceSlot::Face { index }, model::FeatureKind::Thicken(s)) => {
                            let label = s.faces.get(index as usize).map(|f| f.label.clone()).unwrap_or_default();
                            (index as usize, RefKind::Face, label)
                        }
                        (model::ReferenceSlot::Face { index }, model::FeatureKind::Shape(edit)) => {
                            let label = edit.faces().get(index as usize).map(|f| f.label.clone()).unwrap_or_default();
                            (index as usize, RefKind::Face, label)
                        }
                        (model::ReferenceSlot::Face { index }, model::FeatureKind::Shell(s)) => {
                            let faces = s.open_faces.picked();
                            let label = faces.get(index as usize).map(|f| f.label.clone()).unwrap_or_default();
                            (index as usize, RefKind::Face, label)
                        }
                        (model::ReferenceSlot::Face { index }, model::FeatureKind::DirectFace(d)) => {
                            let face = if index == 0 {
                                d.face.as_ref()
                            } else if let model::DirectFaceOperation::Replace { support, .. } = &d.edit {
                                support.as_ref()
                            } else {
                                None
                            };
                            (index as usize, RefKind::Face, face.map(|f| f.label.clone()).unwrap_or_default())
                        }
                        (model::ReferenceSlot::Face { index }, model::FeatureKind::Draft(d)) => {
                            let label = d.faces.get(index as usize).map(|f| f.label.clone()).unwrap_or_default();
                            (index as usize, RefKind::Face, label)
                        }
                        (model::ReferenceSlot::Face { index }, model::FeatureKind::Lattice(l)) => {
                            let faces = l.radius_mm.as_ref().map_or(&[][..], |g| g.picked_faces());
                            let label = faces.get(index as usize).map(|f| f.label.clone()).unwrap_or_default();
                            (index as usize, RefKind::Face, label)
                        }
                        (model::ReferenceSlot::Face { index }, model::FeatureKind::Gyroid(g)) => {
                            let label =
                                g.level.picked_faces().get(index as usize).map(|f| f.label.clone()).unwrap_or_default();
                            (index as usize, RefKind::Face, label)
                        }
                        (model::ReferenceSlot::Plane, model::FeatureKind::Draft(d)) => {
                            (d.faces.len(), RefKind::Face, plane_ref_label(&d.neutral))
                        }
                        (model::ReferenceSlot::Pull, model::FeatureKind::Draft(d)) => {
                            let kind = match d.pull {
                                Some(model::PullRef::Edge { .. }) => RefKind::Edge,
                                _ => RefKind::Face,
                            };
                            (d.faces.len() + 1, kind, d.pull.as_ref().map(model::PullRef::label).unwrap_or_default())
                        }
                        (model::ReferenceSlot::Plane, model::FeatureKind::Hole(h)) => {
                            (0, RefKind::Face, h.face.label.clone())
                        }
                        (
                            model::ReferenceSlot::SketchPlane | model::ReferenceSlot::Plane,
                            model::FeatureKind::ReferencePlane(source)
                            | model::FeatureKind::Parting(model::plastic::PartingFeature { plane: source, .. }),
                        ) => {
                            let label = match source {
                                model::SketchPlane::Feature { feature, .. } => {
                                    names.get(feature).cloned().unwrap_or_else(|| "Reference plane".into())
                                }
                                model::SketchPlane::Face { face } | model::SketchPlane::FaceOffset { face, .. } => {
                                    if face.label.is_empty() {
                                        "Source face".into()
                                    } else {
                                        face.label.clone()
                                    }
                                }
                                model::SketchPlane::Datum { datum, .. } => datum.label().to_owned(),
                                model::SketchPlane::Context { context, .. } => context.label(),
                            };
                            (0, RefKind::Plane, label)
                        }
                        (model::ReferenceSlot::Plane, model::FeatureKind::Mirror(m)) => {
                            (0, RefKind::Plane, plane_ref_label(&m.plane))
                        }
                        (model::ReferenceSlot::Plane, model::FeatureKind::Slot(s)) => {
                            (0, RefKind::Plane, plane_ref_label(&s.plane))
                        }
                        (
                            slot @ (model::ReferenceSlot::Start | model::ReferenceSlot::Plane),
                            kind @ (model::FeatureKind::Rib(_)
                            | model::FeatureKind::Boss(_)
                            | model::FeatureKind::Lip(_)
                            | model::FeatureKind::Snap(_)),
                        ) => match crate::plastic::Plastic::of(kind).as_ref().and_then(crate::plastic::Plastic::face) {
                            Some(face) if slot == model::ReferenceSlot::Start => (0, RefKind::Face, face.label.clone()),
                            _ => (1, RefKind::Plane, "Parting plane".into()),
                        },
                        (model::ReferenceSlot::Limit, model::FeatureKind::Extrude(e)) => {
                            let label = match &e.end {
                                model::EndCondition::UpToFace { face } => face.label.clone(),
                                _ => String::new(),
                            };
                            (0, RefKind::AnyFace, label)
                        }
                        (model::ReferenceSlot::Start, model::FeatureKind::Extrude(e)) => {
                            let label = match &e.options.from {
                                Some(model::ExtrudeStart::Surface { plane }) => plane_ref_label(plane),
                                Some(model::ExtrudeStart::Vertex { vertex }) => vertex.label.clone(),
                                _ => String::new(),
                            };
                            (1, RefKind::AnyFace, label)
                        }
                        (model::ReferenceSlot::SecondLimit, model::FeatureKind::Extrude(e)) => {
                            let label = match &e.options.direction2 {
                                Some(model::EndCondition::UpToFace { face }) => face.label.clone(),
                                _ => String::new(),
                            };
                            (2, RefKind::AnyFace, label)
                        }
                        (
                            model::ReferenceSlot::SketchPlane
                            | model::ReferenceSlot::Plane
                            | model::ReferenceSlot::Limit
                            | model::ReferenceSlot::Start
                            | model::ReferenceSlot::SecondLimit
                            | model::ReferenceSlot::Pull,
                            _,
                        ) => (0, RefKind::Face, String::new()),
                        (model::ReferenceSlot::Face { index }, _) => (index as usize, RefKind::Face, String::new()),
                        (model::ReferenceSlot::Edge { index }, _) => (index as usize, RefKind::Edge, String::new()),
                    };
                    RepairItem { index, kind, label: if label.is_empty() { r.message.clone() } else { label } }
                })
                .collect(),
        ),
    }
}

/// Whether a refused query's `message` is Catallax's mesher refusing to triangulate the
/// body's faces. A display that ran out of work is not: more work can still draw it.
fn unmeshable(message: &str) -> bool {
    message.starts_with("mesh.") && !message.starts_with("mesh.spline-display-budget")
}

/// The display mesh of a body that is only previewed: no picks, so nothing in it can be
/// selected or confused with the document's own body.
fn display_unavailable(reason: String) -> String {
    if reason.starts_with("Spline display ") && reason.contains("(SD-DISPLAY-") {
        return reason;
    }
    format!("Display unavailable: {reason}")
}

pub(crate) fn preview_mesh(
    kernel: &dyn Kernel,
    body: BodyId,
    params: &TessellationParams,
) -> Result<Arc<DisplayMesh>, String> {
    preview_mesh_marked(kernel, body, params, &HashMap::new())
}

/// An extrusion's depth arrow: from the middle of its profile on the sketch plane, along
/// `dir` for `depth`, labelled with the depth.
fn depth_arrow(
    tool: &DisplayMesh,
    plane: &soliddraft_kernel_api::Plane,
    dir: soliddraft_kernel_api::Vec3,
    depth: f64,
    drags: bool,
) -> Option<PreviewArrow> {
    arrow_in(tool.bounds()?, plane, dir, depth, drags)
}

/// An arrow from the middle of `bounds`, dropped onto `plane`, `depth` along `dir`.
fn arrow_in(
    (lo, hi): (Vec3, Vec3),
    plane: &soliddraft_kernel_api::Plane,
    dir: soliddraft_kernel_api::Vec3,
    depth: f64,
    drags: bool,
) -> Option<PreviewArrow> {
    let v = |p: soliddraft_kernel_api::Vec3| Vec3::new(p.x as f32, p.y as f32, p.z as f32);
    let centre = (lo + hi) / 2.0;
    let normal = v(plane.normal).normalize_or_zero();
    let from = centre - normal * (centre - v(plane.origin)).dot(normal);
    let to = from + v(dir).normalize_or_zero() * depth as f32;
    Some(PreviewArrow { from, to, text: fmt_mm(depth), drags })
}

/// A draft's neutral plane, outlined round the part's footprint on it, and its pull: an
/// arrow from the plane's middle along the pull.
fn draft_guides(
    mut guides: PreviewGuides,
    plane: &soliddraft_kernel_api::Plane,
    topology: &soliddraft_kernel_api::Topology,
    pull: soliddraft_kernel_api::Vec3,
) -> PreviewGuides {
    let v = |p: soliddraft_kernel_api::Vec3| Vec3::new(p.x as f32, p.y as f32, p.z as f32);
    let (origin, normal, u) =
        (v(plane.origin), v(plane.normal).normalize_or_zero(), v(plane.x_dir).normalize_or_zero());
    let w = normal.cross(u);
    let points: Vec<Vec3> = topology.faces.iter().map(|f| v(f.centroid)).collect();
    if points.is_empty() || normal == Vec3::ZERO {
        return guides;
    }
    let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
    let mut reach = 0.0_f32;
    for p in &points {
        let d = *p - origin;
        let (a, b) = (d.dot(u), d.dot(w));
        lo = [lo[0].min(a), lo[1].min(b)];
        hi = [hi[0].max(a), hi[1].max(b)];
        reach = reach.max(d.dot(normal).abs());
    }
    let margin = 0.15 * (hi[0] - lo[0]).max(hi[1] - lo[1]).max(10.0);
    let (lo, hi) = ([lo[0] - margin, lo[1] - margin], [hi[0] + margin, hi[1] + margin]);
    let at = |a: f32, b: f32| origin + u * a + w * b;
    guides.outline = vec![at(lo[0], lo[1]), at(hi[0], lo[1]), at(hi[0], hi[1]), at(lo[0], hi[1])];
    let centre = at((lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0);
    let pull = v(pull).normalize_or_zero();
    let length = reach.max(margin * 2.0);
    guides.arrow = Some(PreviewArrow { from: centre, to: centre + pull * length, text: "Pull".into(), drags: false });
    guides
}

/// The mark a preview mesh carries in [`DisplayMesh::face_features`] on the faces the
/// previewed operation made. No feature has this id.
pub const PREVIEW_MADE: u32 = u32::MAX;

/// A preview mesh whose faces in `made` carry their marks in `face_features`.
///
/// Tool and section previews stay on the CPU preview, with or without the GPU preview.
/// The code around them reads their triangles (the depth arrow, the section cap's tint,
/// the dimension anchors), no checked mesh ever replaces them, and some bodies they show
/// are released as soon as they are meshed, so the kernel cannot answer picks on them.
fn preview_mesh_marked(
    kernel: &dyn Kernel,
    body: BodyId,
    params: &TessellationParams,
    made: &HashMap<FaceId, FeatureId>,
) -> Result<Arc<DisplayMesh>, String> {
    let topology = kernel.topology(body).map_err(|e| e.to_string())?;
    let mut picks = Vec::new();
    let mesh = kernel.rendering(body, params).map_err(|e| e.to_string())?;
    let edges = kernel.rendering_edges(body, params).unwrap_or_else(|e| {
        log::warn!("edges of body {body:?}: {e}");
        Vec::new()
    });
    Ok(Arc::new(display_mesh(0, &mesh, &edges, &topology, made, &mut picks)))
}

/// The body's edges sampled along their curves. A kernel that cannot sample them
/// leaves the body without edges rather than without faces.
fn edge_polylines(kernel: &dyn Kernel, body: BodyId, params: &TessellationParams) -> Vec<EdgePolyline> {
    let edges = if crate::viewport::gpu_preview::route_active() {
        kernel.checked_rendering_edges(body, params)
    } else {
        kernel.rendering_edges(body, params)
    };
    edges.unwrap_or_else(|e| {
        log::warn!("edges of body {body:?}: {e}");
        Vec::new()
    })
}

/// The mesh the screen ends on: the checked mesh after a GPU preview, or the kernel's
/// own rendering where the CPU preview is the display.
fn screen_mesh(
    kernel: &dyn Kernel,
    body: BodyId,
    params: &TessellationParams,
) -> soliddraft_kernel_api::KernelResult<Mesh> {
    if crate::viewport::gpu_preview::route_active() {
        kernel.checked_rendering(body, params)
    } else {
        crate::viewport::gpu_preview::note_cpu_preview(body);
        kernel.rendering(body, params)
    }
}

/// The display mesh of a body's GPU preview: the GPU's faces in buffers on the
/// renderer's device, the faces it refused from the CPU preview, and edges and corners
/// from the description and the topology, numbered as [`display_mesh`] numbers them.
fn gpu_display_mesh(
    feature: FeatureId,
    body: BodyId,
    meshing: crate::viewport::gpu_preview::Meshing,
    topology: &Topology,
    makers: &HashMap<FaceId, FeatureId>,
    picks: &mut Vec<PickEntry>,
) -> DisplayMesh {
    let crate::viewport::gpu_preview::Meshing { preview, meshed, refused, device, maker: preview_maker } = meshing;
    crate::viewport::gpu_preview::note_shown(body);
    let first = picks.len();
    let mut out = display_mesh(feature, &refused, &preview.edges, topology, makers, picks);
    let face_picks: HashMap<FaceId, u32> = picks
        .iter()
        .enumerate()
        .skip(first)
        .filter_map(|(i, pick)| match pick {
            PickEntry::Face(_, face) => Some((*face, i as u32 + 1)),
            _ => None,
        })
        .collect();
    let bounds = (kv(topology.bbox.min), kv(topology.bbox.max));
    let maker = |face: FaceId| makers.get(&face).map_or(0, |feature| *feature as u32);
    out.gpu =
        Some(crate::viewport::gpu_preview::faces(body, meshed, device, preview_maker, &face_picks, maker, bounds));
    out
}

fn display_faces(mesh: &Mesh, face_picks: &HashMap<FaceId, u32>, makers: &HashMap<FaceId, FeatureId>) -> DisplayMesh {
    let mut out = DisplayMesh::default();
    for (index, triangle) in mesh.indices.as_chunks::<3>().0.iter().enumerate() {
        let face = mesh.triangle_faces.get(index).copied().unwrap_or(FaceId::from_raw(0));
        let pick = face_picks.get(&face).copied().unwrap_or(0);
        let maker = makers.get(&face).map(|feature| *feature as u32).unwrap_or(0);
        for &vertex in triangle {
            let next = out.positions.len() as u32;
            out.positions.push(Vec3::from(mesh.positions[vertex as usize]));
            out.normals.push(Vec3::from(mesh.normals[vertex as usize]));
            out.face_picks.push(pick);
            out.face_features.push(maker);
            out.indices.push(next);
        }
    }
    out
}

/// A body's corners in the order their [`VertexKey`] counts them: vertices where three or more
/// faces meet, which leaves out the lone vertex on a full circle's seam.
pub(crate) fn corners(topology: &Topology) -> Vec<(soliddraft_kernel_api::VertexId, Vec3)> {
    let faces_meet = |v: &&soliddraft_kernel_api::VertexInfo| {
        let mut faces: Vec<FaceId> =
            v.edges.iter().filter_map(|e| topology.edge(*e)).flat_map(|e| e.faces.clone()).collect();
        faces.sort();
        faces.dedup();
        faces.len() >= 3
    };
    let mut corners: Vec<_> = topology.vertices.iter().filter(faces_meet).map(|v| (v.id, kv(v.position))).collect();
    corners.sort_by(|(_, a), (_, b)| a.to_array().partial_cmp(&b.to_array()).unwrap_or(std::cmp::Ordering::Equal));
    corners
}

/// Builds the display mesh and registers its faces, edges and corners as picks.
/// `feature` 0 marks a preview whose picks are discarded.
fn display_mesh(
    feature: FeatureId,
    mesh: &Mesh,
    polylines: &[EdgePolyline],
    topology: &Topology,
    makers: &HashMap<FaceId, FeatureId>,
    picks: &mut Vec<PickEntry>,
) -> DisplayMesh {
    let mut face_pick: HashMap<FaceId, u32> = HashMap::new();
    for f in &topology.faces {
        picks.push(PickEntry::Face(feature, f.id));
        face_pick.insert(f.id, picks.len() as u32);
    }
    let mut out = display_faces(mesh, &face_pick, makers);
    // Edges in topology order, as segment pairs. A seam, where a closed face meets
    // itself, is not an edge anyone draws or picks.
    let lines: HashMap<EdgeId, &EdgePolyline> = polylines.iter().map(|l| (l.edge, l)).collect();
    for e in &topology.edges {
        let seam = e.faces.len() == 2 && e.faces[0] == e.faces[1];
        let Some(line) = lines.get(&e.id).filter(|l| l.points.len() >= 2 && !seam) else { continue };
        let segments = line.points.windows(2).flat_map(|w| [kv(w[0]), kv(w[1])]).collect();
        picks.push(PickEntry::Edge(feature, e.id));
        out.edges.push(DisplayEdge { pick: picks.len() as u32, segments });
    }
    for (i, (_, p)) in corners(topology).into_iter().enumerate() {
        let k = VertexKey { feature, index: i as u32 };
        picks.push(PickEntry::Vertex(k, p));
        out.corners.push(DisplayCorner { pick: picks.len() as u32, position: p });
    }
    if feature == 0 {
        // A preview: no picks, and no face ids that could match the real body's.
        picks.clear();
        out.face_picks.iter_mut().for_each(|p| *p = 0);
    }
    out
}

/// The display of a section's cut mesh: no picks, since the cut body is not the part,
/// and no edges, which the section adds clipped to its plane.
pub(crate) fn section_display_mesh(mesh: &Mesh, topology: &Topology) -> DisplayMesh {
    display_mesh(0, mesh, &[], topology, &HashMap::new(), &mut Vec::new())
}

pub fn fmt_mm(v: f64) -> String {
    if (v - v.round()).abs() < 1e-6 { format!("{}", v.round() as i64) } else { format!("{v:.2}") }
}

/// A field grade as the user entered it, each number exact: "1 mm", or
/// "1 mm to 2 mm along z from 20 to 30 mm".
pub fn grade_text(grade: &model::FieldGrade, unit: &str) -> String {
    use soliddraft_kernel_api::{Grade, GradeFaces};
    let point = |p: &[f64; 3]| format!("({}, {}, {})", p[0], p[1], p[2]);
    match grade {
        Grade::Constant(v) => format!("{v}{unit}"),
        Grade::Linear(l) => {
            format!("{}{unit} to {}{unit} along {} from {} to {} mm", l.start, l.end, l.axis.name(), l.from, l.to)
        }
        Grade::Distance(d) => {
            let from = match &d.faces {
                GradeFaces::Skin => "the skin".to_owned(),
                GradeFaces::Picked(faces) if faces.len() == 1 => faces[0].label.clone(),
                GradeFaces::Picked(faces) => format!("{} faces", faces.len()),
            };
            format!("{}{unit} at {from} to {}{unit} at {} mm from it", d.near, d.far, d.span)
        }
        Grade::Radial(r) => format!(
            "{}{unit} to {}{unit} at {} to {} mm from the {} axis through {}",
            r.start,
            r.end,
            r.from,
            r.to,
            r.axis.name(),
            point(&r.through)
        ),
        Grade::Point(p) => {
            format!("{}{unit} to {}{unit} at {} to {} mm from {}", p.start, p.end, p.from, p.to, point(&p.centre))
        }
    }
}

/// A wall thickness for a kernel request: it names no faces.
fn wall_grade(grade: &model::FieldGrade) -> Result<soliddraft_kernel_api::Grade, String> {
    grade.faceless().ok_or_else(|| "Wall thickness is a constant or a linear grade.".to_owned())
}

pub(crate) fn wall_thickness_text(grade: &model::FieldGrade) -> String {
    grade.constant().map_or_else(|| grade_text(grade, " mm"), |value| format!("{} mm", fmt_mm(value)))
}

fn plain_kernel_error(error: soliddraft_kernel_api::KernelError) -> String {
    match error {
        soliddraft_kernel_api::KernelError::InvalidInput(message) => message,
        other => other.to_string(),
    }
}

impl Document {
    /// Adds an item of manufacturing information, or replaces the one called `replaces`,
    /// as one undo entry.
    pub fn put_pmi(
        &mut self,
        item: soliddraft_kernel_api::pmi::PmiItem<model::FaceRef>,
        replaces: Option<String>,
    ) -> Result<(), String> {
        self.run_pmi("", vec![model::Command::PutPmiItem { item: Box::new(item), replaces }])
    }

    /// Removes an item of manufacturing information, as one undo entry.
    pub fn remove_pmi(&mut self, id: &str) -> Result<(), String> {
        if let Some(stated) = self.model.thread_items().into_iter().find(|stated| stated.item.id == id) {
            let hole = self.model.feature(stated.feature).map_or_else(|| "its hole".to_owned(), |f| f.name.clone());
            return Err(format!("{id} is the thread of {hole}: change the thread in {hole}."));
        }
        self.run_pmi("", vec![model::Command::RemovePmiItem { id: id.to_owned() }])
    }

    /// Sets the notes of the whole part, as one undo entry.
    pub fn set_part_notes(&mut self, notes: soliddraft_kernel_api::pmi::PartNotes) -> Result<(), String> {
        self.run_pmi("", vec![model::Command::SetPartNotes { notes }])
    }

    /// Runs commands that change only the manufacturing information: one alone as it
    /// is, several as one undo entry called `label`. The body is not rebuilt.
    /// The manufacturing information of the STEP file `added` was imported from, on its
    /// faces; what was and was not read stays for the panel and the tools.
    pub(crate) fn adopt_step_pmi(&mut self, added: &[FeatureId]) {
        let added: Vec<_> = added.iter().map(|id| model_id(*id)).collect();
        if let Some(report) = self.model.adopt_step_pmi(&added) {
            self.touch();
            self.pmi_import = Some(report);
        }
    }

    pub(crate) fn run_pmi(&mut self, label: &str, mut commands: Vec<model::Command>) -> Result<(), String> {
        let command = match commands.len() {
            0 => return Ok(()),
            1 => commands.remove(0),
            _ => model::Command::Batch { label: label.to_owned(), commands },
        };
        self.model.execute(command).map_err(|e| refused(&self.model, e))?;
        self.touch();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sketch::{ConstraintKind, EntityKind, P2, PointRef};

    fn doc() -> Document {
        Document::new("Test", Arc::new(soliddraft_kernel_catallax::CatallaxKernel::new()))
    }

    fn rect_sketch(w: f64, h: f64, at: P2) -> Sketch {
        let mut s = Sketch::new();
        let c = [at, at + P2::new(w, 0.0), at + P2::new(w, h), at + P2::new(0.0, h)];
        let ids: Vec<_> = (0..4).map(|i| s.add(EntityKind::Line { a: c[i], b: c[(i + 1) % 4] }, false)).collect();
        for i in 0..4 {
            s.constrain(ConstraintKind::Coincident {
                a: PointRef::new(ids[i], 1),
                b: PointRef::new(ids[(i + 1) % 4], 0),
            });
        }
        s
    }

    fn volume(d: &Document) -> f64 {
        d.kernel().mass_properties(d.display_body().unwrap()).unwrap().volume.without_mark()
    }

    /// A change of the part that counted no edit is caught the first time its hash is given after
    /// an action, and without an action by the time the hash was given twice as often.
    #[cfg(debug_assertions)]
    #[test]
    fn a_change_that_counts_no_edit_is_caught() {
        let given = |d: &Document, times: usize| {
            let give = || (0..times).for_each(|_| drop(d.digest()));
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(give)).is_ok()
        };
        let changed_behind = || {
            let mut d = doc();
            let add = Command::AddExtrude { params: ExtrudeParams::default(), via_assistant: false };
            let id = model_id(d.apply(add).unwrap().unwrap());
            let rename = |name: &str| model::Command::RenameFeature { id, name: name.into() };
            d.model.execute(rename("Base")).unwrap();
            assert!(given(&d, 9), "worked out once and given eight times");
            d.model.undo().unwrap();
            d.model.execute(rename("Block")).unwrap();
            d
        };
        let d = changed_behind();
        assert!(given(&d, 7) && !given(&d, 1), "caught the sixteenth time");
        let d = changed_behind();
        d.check_digests_again();
        assert!(!given(&d, 1), "caught at once after an action");
    }

    /// A change still building says which part the view shows. A part still building since it was
    /// opened was not changed, and there is none before it. Cancel counts as a step back.
    #[test]
    fn the_view_names_an_earlier_part_only_when_there_is_one() {
        let mut d = doc();
        let id =
            d.apply(Command::AddExtrude { params: ExtrudeParams::default(), via_assistant: false }).unwrap().unwrap();
        assert_eq!(d.view_notice(), None);
        let deeper = Command::EditExtrude { id, params: ExtrudeParams { depth: 30.0, ..Default::default() } };
        d.execute_command(deeper.clone(), true, None).unwrap();
        let said = d.view_notice().unwrap();
        assert_eq!(said, "Building the last change. The view shows the part before it.");
        let steps = d.steps_back();
        d.cancel_build().unwrap();
        assert!(d.view_notice().is_none() && d.steps_back() > steps);

        d.execute_command(deeper, true, None).unwrap();
        let opened = Document::from_model(d.into_model());
        assert_eq!(opened.view_notice().unwrap(), "Building the part.");
    }

    /// An extrusion form with its Draft option previews as built, and OK applies the same
    /// edit. With the part as it was at the preview, OK reuses the preview's builds and
    /// runs no kernel operation of its own. Once the part changes, nothing is offered.
    #[test]
    fn ok_reuses_the_build_of_an_unchanged_preview() {
        use crate::state::{EditorParams, FeatureEditor, extrusion_command};
        use soliddraft_kernel_api::counting::{Counting, Work};
        let kernel = Arc::new(Counting::new(Arc::new(soliddraft_kernel_catallax::CatallaxKernel::new())));
        let mut d = Document::new("Test", kernel.clone());
        let params = ExtrudeParams { draft: Some(ExtrudeDraft { angle: 5.0, outward: false }), ..Default::default() };
        let open = |d: &Document| {
            let mut editor = FeatureEditor::new(None, EditorParams::Extrude(params.clone()), None);
            editor.refresh(d);
            assert!(editor.preview.result.is_some(), "{:?}", editor.error);
            assert!(editor.preview.guides.arrow.as_ref().is_some_and(|a| a.drags), "the depth arrow shows");
            editor
        };
        let (mut editor, mut stale) = (open(&d), open(&d));
        let command = extrusion_command(None, &editor.params).unwrap();
        kernel.take();
        editor.take_prepared(&d).expect("the preview prepared its build").offer(&mut d, &command);
        d.apply_form(command).unwrap().unwrap();
        let operations = kernel.take().iter().filter(|w| matches!(w, Work::Operation(_))).count();
        assert_eq!(operations, 0, "OK built the previewed extrusion again");
        assert!(stale.take_prepared(&d).is_none(), "a preview of an earlier part was offered");
    }

    /// Draft is an option of Extrude and Cut: one undo step adds the extrusion and a draft
    /// linked to it, whose faces are the extrusion's sides. Inward narrows the block as it
    /// grows, outward widens it. Editing, undoing and deleting keep the two together.
    #[test]
    fn the_draft_option_tapers_inward_or_outward() {
        let block = 60.0 * 40.0 * 20.0;
        for (outward, sign) in [(false, -1.0), (true, 1.0)] {
            let mut d = doc();
            let params =
                ExtrudeParams { draft: Some(ExtrudeDraft { angle: 5.0, outward }), ..ExtrudeParams::default() };
            let id = d.apply_form(Command::AddExtrude { params, via_assistant: false }).unwrap().unwrap();
            assert!(matches!(d.feature(id).unwrap().kind, FeatureKind::Extrude(_)), "the extrusion stands for both");
            let draft = d.linked_draft(id).expect("the extrusion has its draft");
            assert_eq!(d.draft_owner(draft), Some(id));
            assert_eq!(d.features.len(), 2);
            let FeatureKind::Extrude(p) = d.feature(id).unwrap().kind.clone() else { panic!() };
            assert_eq!(p.draft, Some(ExtrudeDraft { angle: 5.0, outward }), "the option reads back");
            let tapered = volume(&d);
            assert!((tapered - block) * sign > 1.0, "outward {outward}: {tapered} against {block}");

            d.undo().unwrap();
            assert!(d.features.is_empty(), "one undo takes the extrusion and its draft");
            d.redo().unwrap();
            assert_eq!(d.features.len(), 2);

            // Editing the depth keeps the draft on the new sides.
            let mut edit = p.clone();
            edit.depth = 30.0;
            d.apply_form(Command::EditExtrude { id, params: edit.clone() }).unwrap();
            assert!(d.features.iter().all(|f| f.status == FeatureStatus::Ok), "{:?}", d.features);
            assert!((volume(&d) - 60.0 * 40.0 * 30.0) * sign > 1.0);
            // Turning the option off removes the draft.
            edit.draft = None;
            d.apply_form(Command::EditExtrude { id, params: edit }).unwrap();
            assert_eq!(d.linked_draft(id), None);
            assert!((volume(&d) - 60.0 * 40.0 * 30.0).abs() < 1e-6);
        }

        // Deleting the extrusion deletes its draft.
        let mut d = doc();
        let params = ExtrudeParams { draft: Some(ExtrudeDraft::default()), ..ExtrudeParams::default() };
        let id = d.apply_form(Command::AddExtrude { params, via_assistant: false }).unwrap().unwrap();
        d.apply(Command::DeleteFeature(id)).unwrap();
        assert!(d.features.is_empty());
    }

    /// The profile keeps its size where the extrusion starts, also off the sketch plane.
    #[test]
    fn a_draft_starts_where_its_extrusion_does() {
        let from = StartKind::Offset { distance: 3.0, reverse: false };
        // 60 by 40 at the start, each side moved by the height at 45 degrees:
        // the integral of (60 + 2st)(40 + 2st) over t from 0 to 12.
        for (outward, expected) in [(false, 28_800.0 - 14_400.0 + 2_304.0), (true, 28_800.0 + 14_400.0 + 2_304.0)] {
            let mut d = doc();
            let mut params = ExtrudeParams {
                depth: 12.0,
                draft: Some(ExtrudeDraft { angle: 45.0, outward }),
                ..ExtrudeParams::default()
            };
            params.choices.from = from.clone();
            d.apply_form(Command::AddExtrude { params, via_assistant: false }).unwrap();
            assert!((volume(&d) - expected).abs() < 1e-3, "outward {outward}: {}, not {expected}", volume(&d));
        }
        // A cut from 17 up through the top at 20 takes the same, sketched there or 3 below.
        let removed = |offset: f64, from: StartKind| {
            let mut d = doc();
            d.apply(Command::AddExtrude { params: ExtrudeParams::default(), via_assistant: false }).unwrap();
            let plane = SketchPlane::Reference { plane: PlaneKind::Top, offset };
            let sketch = d.apply(Command::AddSketch { plane }).unwrap().unwrap();
            let mut drawn = Sketch::new();
            drawn.rectangle(P2::new(0.0, 0.0), 20.0, 10.0).unwrap();
            d.apply(Command::EditSketch { id: sketch, sketch: drawn }).unwrap();
            let before = volume(&d);
            let mut params = CutParams { depth: 4.0, through_all: false, flip: true, ..CutParams::new(sketch) };
            params.draft = Some(ExtrudeDraft { angle: 45.0, outward: false });
            params.choices.from = from;
            d.apply_form(Command::AddCut { params }).unwrap();
            before - volume(&d)
        };
        let (there, below) = (removed(17.0, StartKind::SketchPlane), removed(14.0, from));
        assert!((there - 600.0).abs() > 100.0, "the walls lean: {there}");
        assert!((there - below).abs() < 1e-3, "{there} sketched there, {below} sketched below");
    }

    /// A drafted extrusion in a second body keeps its draft when edited: the same feature,
    /// in the same body, right below it. An extrusion there that gains the option gets its
    /// draft right below it too.
    #[test]
    fn a_drafted_extrusion_in_a_second_body_keeps_its_draft_when_edited() {
        let mut d = doc();
        d.apply(Command::AddExtrude { params: ExtrudeParams::default(), via_assistant: false }).unwrap();
        d.new_body();
        let params = ExtrudeParams { draft: Some(ExtrudeDraft::default()), ..ExtrudeParams::default() };
        let id = d.apply_form(Command::AddExtrude { params, via_assistant: false }).unwrap().unwrap();
        let body = d.feature(id).unwrap().body_key;
        assert_ne!(body, 0, "the extrusion is in the second body");
        let draft = d.linked_draft(id).expect("the extrusion has its draft");
        assert_eq!(d.feature(draft).unwrap().body_key, body);

        let FeatureKind::Extrude(mut edit) = d.feature(id).unwrap().kind.clone() else { panic!() };
        edit.depth = 30.0;
        d.apply_form(Command::EditExtrude { id, params: edit.clone() }).unwrap();
        assert_eq!(d.linked_draft(id), Some(draft), "the draft keeps its identity");
        assert_eq!(d.feature(draft).unwrap().body_key, body, "the draft stays in the extrusion's body");
        assert_eq!(d.index_of(draft), d.index_of(id).map(|i| i + 1));
        assert!(d.features.iter().all(|f| f.status == FeatureStatus::Ok), "{:?}", d.features);

        // An undrafted extrusion followed by another feature of its body gains the option.
        edit.draft = None;
        d.apply_form(Command::EditExtrude { id, params: edit.clone() }).unwrap();
        assert_eq!(d.linked_draft(id), None);
        let later = ExtrudeParams { depth: 5.0, ..ExtrudeParams::default() };
        d.apply_form(Command::AddExtrude { params: later, via_assistant: false }).unwrap();
        edit.draft = Some(ExtrudeDraft::default());
        d.apply_form(Command::EditExtrude { id, params: edit }).unwrap();
        let draft = d.linked_draft(id).expect("the option adds a draft");
        assert_eq!(d.feature(draft).unwrap().body_key, body);
        assert_eq!(d.index_of(draft), d.index_of(id).map(|i| i + 1), "the draft goes right below the extrusion");
    }

    /// A form's feature whose reference does not resolve is refused, as a failed one is:
    /// the form keeps it, and the tree gains no row that needs repair.
    #[test]
    fn a_form_whose_feature_needs_repair_is_refused() {
        let mut d = doc();
        let params = ExtrudeParams { draft: Some(ExtrudeDraft::default()), ..ExtrudeParams::default() };
        let id = d.apply_form(Command::AddExtrude { params, via_assistant: false }).unwrap().unwrap();
        let draft = d.linked_draft(id).unwrap();
        let FeatureKind::Draft(mut kind) = d.feature(draft).unwrap().kind.clone() else { panic!() };
        kind.of = None;
        kind.faces[0].ordinal = 9;
        let count = d.features.len();
        let refused = d.apply_form(Command::AddFeature(FeatureKind::Draft(kind)));
        assert!(refused.is_err(), "{refused:?}: {:?}", d.features);
        assert_eq!(d.features.len(), count, "the tree gains nothing");
        assert!(d.features.iter().all(|f| f.status == FeatureStatus::Ok));
    }

    /// A refused form leaves the history as it was, redo included.
    #[test]
    fn a_refused_form_keeps_what_redo_would_repeat() {
        let mut d = doc();
        let id =
            d.apply(Command::AddExtrude { params: ExtrudeParams::default(), via_assistant: false }).unwrap().unwrap();
        d.apply(Command::EditExtrude { id, params: ExtrudeParams { depth: 35.0, ..Default::default() } }).unwrap();
        d.undo().unwrap();
        assert_eq!(d.redo_depth(), 1);
        let zero = ExtrudeParams { depth: 0.0, ..Default::default() };
        assert!(d.apply_form(Command::AddExtrude { params: zero, via_assistant: false }).is_err());
        assert_eq!(d.features.len(), 1);
        assert_eq!(d.redo_depth(), 1, "the refusal keeps the redo step");
        d.redo().unwrap();
        let FeatureKind::Extrude(p) = &d.features[0].kind else { panic!() };
        assert_eq!(p.depth, 35.0);
    }

    #[test]
    fn extrude_appears_in_tree_with_named_faces() {
        let mut d = doc();
        let id =
            d.apply(Command::AddExtrude { params: ExtrudeParams::default(), via_assistant: false }).unwrap().unwrap();
        assert_eq!(d.features.len(), 1);
        assert_eq!(d.features[0].name, "Boss-Extrude1");
        let labels: Vec<&str> = d.faces.iter().map(|f| f.label.as_str()).collect();
        assert!(labels.contains(&"Start cap") && labels.contains(&"End cap"), "{labels:?}");
        assert_eq!(labels.iter().filter(|l| l.starts_with("Side")).count(), 4);
        let end = d.faces.iter().find(|f| f.label == "End cap").unwrap().id;
        let info = d.describe(Selection::Face(end)).unwrap();
        assert_eq!(info.title, "Boss-Extrude1 · End cap");
        assert_eq!(info.feature, Some(id));
        let mesh = d.meshes.values().next().unwrap();
        assert_eq!(mesh.edges.len(), 12, "twelve box edges from the mesh");
        assert_eq!(mesh.corners.len(), 8, "eight corners");
        assert!(mesh.triangle_count() >= 12);
    }

    #[test]
    fn invalid_extrude_reports_error_and_keeps_feature() {
        let mut d = doc();
        let params = ExtrudeParams { depth: 0.0, ..Default::default() };
        let err = d.apply(Command::AddExtrude { params, via_assistant: false }).unwrap_err();
        assert!(err.contains("depth"), "{err}");
        assert_eq!(d.features.len(), 1);
        assert!(matches!(d.features[0].status, FeatureStatus::Error(_)));
        assert!(d.meshes.is_empty());
    }

    #[test]
    fn selection_survives_a_rebuild_by_name_and_undo_restores() {
        let mut d = doc();
        let id =
            d.apply(Command::AddExtrude { params: ExtrudeParams::default(), via_assistant: false }).unwrap().unwrap();
        let end = d.faces.iter().find(|f| f.label == "End cap").unwrap().id;
        d.selection = Some(Selection::Face(end));
        let params = ExtrudeParams { depth: 35.0, ..Default::default() };
        d.apply(Command::EditExtrude { id, params }).unwrap();
        let title = d.describe(d.selection.unwrap()).unwrap().title;
        assert_eq!(title, "Boss-Extrude1 · End cap");
        d.undo().unwrap();
        let FeatureKind::Extrude(p) = &d.features[0].kind else { panic!() };
        assert_eq!(p.depth, 20.0);
        d.redo().unwrap();
        let FeatureKind::Extrude(p) = &d.features[0].kind else { panic!() };
        assert_eq!(p.depth, 35.0);
        d.apply(Command::DeleteFeature(id)).unwrap();
        assert!(d.selection.is_none());
        assert!(d.features.is_empty());
        d.undo().unwrap();
        assert_eq!(d.features.len(), 1);
    }

    #[test]
    fn second_extrude_merges_into_one_body_and_cut_removes_material() {
        let mut d = doc();
        d.apply(Command::AddExtrude {
            params: ExtrudeParams {
                profile: ProfileKind::Rectangle { width: 100.0, height: 60.0 },
                depth: 10.0,
                ..Default::default()
            },
            via_assistant: false,
        })
        .unwrap();
        let v0 = d.mass_properties(d.features[0].id).unwrap().volume.without_mark();
        // A boss sketched on the top face of the base.
        let top = d.faces.iter().find(|f| f.label == "End cap").unwrap().id;
        let face = d.face_ref(top).unwrap();
        let sk = d.apply(Command::AddSketch { plane: SketchPlane::Face { face } }).unwrap().unwrap();
        let plane = d.feature(sk).unwrap().plane.unwrap();
        assert!((plane.origin.z - 10.0).abs() < 1e-6 && (plane.normal.z - 1.0).abs() < 1e-6, "{plane:?}");
        let mut s = Sketch::new();
        s.add(EntityKind::Circle { center: P2::new(10.0, 0.0), radius: 8.0 }, false);
        d.apply(Command::EditSketch { id: sk, sketch: s }).unwrap();
        let boss = d
            .apply(Command::AddExtrude {
                params: ExtrudeParams { sketch: Some(sk), depth: 15.0, ..Default::default() },
                via_assistant: false,
            })
            .unwrap()
            .unwrap();
        assert_eq!(d.meshes.len(), 1, "one merged body");
        let v1 = d.mass_properties(boss).unwrap().volume.without_mark();
        assert!((v1 - v0 - std::f64::consts::PI * 64.0 * 15.0).abs() < 1.0, "{v0} -> {v1}");
        assert_eq!(d.consumer_of(sk), Some(boss));
        // A bore through the boss from its top face.
        let boss_top = d.faces.iter().find(|f| f.feature == boss && f.label == "End cap").unwrap().id;
        let face = d.face_ref(boss_top).unwrap();
        let sk2 = d.apply(Command::AddSketch { plane: SketchPlane::Face { face } }).unwrap().unwrap();
        let mut s = Sketch::new();
        s.add(EntityKind::Circle { center: P2::new(10.0, 0.0), radius: 4.0 }, false);
        d.apply(Command::EditSketch { id: sk2, sketch: s }).unwrap();
        let cut = d.apply(Command::AddCut { params: CutParams::new(sk2) }).unwrap().unwrap();
        let v2 = d.mass_properties(cut).unwrap().volume.without_mark();
        assert!(v2 < v1 - std::f64::consts::PI * 16.0 * 20.0, "{v1} -> {v2}");
        assert!(d.faces.iter().any(|f| f.feature == cut && f.surface == SurfaceKind::Cylinder));
    }

    #[test]
    fn fillet_references_survive_a_thickness_change_reopen_and_report_repair_when_gone() {
        let mut d = doc();
        let base = d
            .apply(Command::AddExtrude {
                params: ExtrudeParams {
                    profile: ProfileKind::Rectangle { width: 100.0, height: 60.0 },
                    depth: 10.0,
                    ..Default::default()
                },
                via_assistant: false,
            })
            .unwrap()
            .unwrap();
        let flange_sketch = d
            .apply(Command::AddSketch { plane: SketchPlane::Reference { plane: PlaneKind::Front, offset: 0.0 } })
            .unwrap()
            .unwrap();
        d.apply(Command::EditSketch { id: flange_sketch, sketch: rect_sketch(100.0, 40.0, P2::new(-50.0, 0.0)) })
            .unwrap();
        let flange = d
            .apply(Command::AddExtrude {
                params: ExtrudeParams { sketch: Some(flange_sketch), depth: 30.0, flip: true, ..Default::default() },
                via_assistant: false,
            })
            .unwrap()
            .unwrap();
        // The flange runs back to the base's edge at y = 30, so the merge leaves one inside
        // corner: the edge on the top face at y = 0, z = 10.
        let inside = d
            .edges
            .iter()
            .filter(|e| e.feature == flange)
            .min_by(|a, b| {
                (a.midpoint - Vec3::new(0.0, 0.0, 10.0))
                    .length()
                    .total_cmp(&(b.midpoint - Vec3::new(0.0, 0.0, 10.0)).length())
            })
            .unwrap();
        let r = d.edge_ref(inside.id).unwrap();
        assert!(r.label.contains("Boss-Extrude2"), "{}", r.label);
        let fillet = d
            .apply(Command::AddFillet {
                params: FilletParams { edges: vec![r], radius: 4.0, style: Default::default() },
            })
            .unwrap()
            .unwrap();
        let built = |d: &Document| {
            let status = &d.feature(fillet).unwrap().status;
            assert_eq!(*status, FeatureStatus::Ok, "{status:?}");
            assert_ne!(d.model.body_after(model_id(fillet)), d.model.body_before(model_id(fillet)));
        };
        built(&d);
        let v_before = d.mass_properties(fillet).unwrap().volume.without_mark();
        let reopened = Document::from_model(
            model::Document::from_bytes(&d.model.to_bytes().unwrap(), crate::startup::kernel()).unwrap(),
        );
        built(&reopened);
        assert!((reopened.mass_properties(fillet).unwrap().volume.without_mark() - v_before).abs() < 1e-9 * v_before);
        // Thicker base: the inside edge moves up; the fillet follows it.
        d.apply(Command::EditExtrude {
            id: base,
            params: ExtrudeParams {
                profile: ProfileKind::Rectangle { width: 100.0, height: 60.0 },
                depth: 14.0,
                ..Default::default()
            },
        })
        .unwrap();
        built(&d);
        let v_after = d.mass_properties(fillet).unwrap().volume.without_mark();
        assert!(v_after > v_before);
        // Suppress the flange: the edge is gone and the fillet asks for repair.
        d.apply(Command::Suppress { id: flange, suppressed: true }).unwrap();
        assert!(matches!(d.feature(fillet).unwrap().status, FeatureStatus::NeedsRepair(_)));
        assert!(d.display_body().is_some(), "the body passes through a skipped feature");
        d.apply(Command::Suppress { id: flange, suppressed: false }).unwrap();
        built(&d);
        // Rollback hides the fillet without removing it.
        d.apply(Command::Rollback(Some(3))).unwrap();
        assert_eq!(d.feature(fillet).unwrap().status, FeatureStatus::Inactive);
        assert_eq!(d.display_index(), Some(2));
        d.apply(Command::Rollback(None)).unwrap();
        built(&d);
    }

    /// The browser's GPU preview lands a frame or more after the part opens, so the part
    /// opens with nothing drawn yet. The fit made at the open frames the part as it is
    /// shown once the preview lands, not the empty document's view of the origin.
    #[test]
    fn a_part_opened_before_its_gpu_preview_lands_is_framed_as_shown() {
        use crate::viewport::camera::{Camera, Framing};
        let mut d = doc();
        // Off the origin, as the P1 bracket is.
        let sketch = d
            .apply(Command::AddSketch { plane: SketchPlane::Reference { plane: PlaneKind::Top, offset: 0.0 } })
            .unwrap()
            .unwrap();
        d.apply(Command::EditSketch { id: sketch, sketch: rect_sketch(60.0, 40.0, P2::new(20.0, 10.0)) }).unwrap();
        d.apply(Command::AddExtrude {
            params: ExtrudeParams { sketch: Some(sketch), depth: 30.0, ..Default::default() },
            via_assistant: false,
        })
        .unwrap()
        .unwrap();
        let shown = d.bounds().expect("the drawn part has bounds");
        // What the page holds until its device answers: the body's GPU preview is
        // meshing and no mesh is drawn.
        let body = d.display_body().unwrap();
        d.meshes.clear();
        d.gpu_pending = Some((body, crate::viewport::gpu_preview::Pending::unanswered()));
        let framed = |bounds| {
            let mut camera = Camera::default();
            camera.set_framing(Framing { top: 8.0, bottom: 84.0, height: 600.0, width: 900.0 });
            camera.fit_framed(bounds);
            while camera.tick(1.0 / 60.0) {}
            (camera.target, camera.distance)
        };
        let pending = crate::scan::document_bounds(&d);
        let (opened, landed) = (framed(pending), framed(Some(shown)));
        // The kernel's box may sit a little outside the drawn triangles. The empty
        // document's view is tens of millimetres away.
        assert!(
            (opened.0 - landed.0).length() < 0.1 && (opened.1 / landed.1 - 1.0).abs() < 1e-3,
            "the open framed {opened:?} from {pending:?}, the drawn part {landed:?} from {shown:?}"
        );
    }
}

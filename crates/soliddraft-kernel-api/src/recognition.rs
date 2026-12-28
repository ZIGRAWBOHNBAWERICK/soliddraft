//! Features proved from a body's boundary, without relying on feature history.
//!
//! A part made in the app knows its features from its history. An imported body has
//! none, so the kernel reads them from the faces: which lie on one cylinder, which side
//! holds material, which faces close a hole. Nothing is fitted or guessed; a face no
//! rule reads is in no feature.

use serde::{Deserialize, Serialize};

use crate::{FaceId, Vec3};

/// The features of one body.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Recognised {
    /// Round holes, each once.
    pub holes: Vec<Hole>,
    /// Groups of equal holes, as indices into `holes`. A hole is in at most one.
    pub hole_patterns: Vec<Vec<usize>>,
    /// Round bosses.
    pub bosses: Vec<Boss>,
    /// Slots with round ends.
    pub slots: Vec<Slot>,
    /// Stepped or conical mouths with a single coaxial pilot. Not repeated in `holes`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub compound_holes: Vec<CompoundHole>,
    /// Holes with more than one head: several steps and cones at one end, or stages at
    /// both ends of one core. Not repeated in `holes` or `compound_holes`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stepped_holes: Vec<SteppedHole>,
    /// Shallow recesses with a flat floor and straight walls.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recesses: Vec<Recess>,
    /// Cuts of one straight section along a straight run that are not recesses: those
    /// with a shaped floor, and those that open onto curved stock.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub channels: Vec<Channel>,
    /// Edge treatments with proved analytic support on both sides.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub edge_treatments: Vec<EdgeTreatment>,
    /// Faces the search could not use. A hole, boss or slot that needs one is missing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unread: Vec<FaceId>,
}

/// A round hole.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Hole {
    /// Its wall: the faces of one cylinder or cone.
    pub faces: Vec<FaceId>,
    /// Its diameter in millimetres. Of a tapered hole, that of its narrow end.
    pub diameter: f64,
    /// True when the wall is a cone.
    #[serde(default)]
    pub tapered: bool,
    /// Whether no face closes it. `None` when the face past its end could not be read: it
    /// may be either.
    pub through: Option<bool>,
    /// The distance between its two ends, when both are circles about its axis.
    pub depth: Option<f64>,
    /// The faces it opens onto.
    pub opens_onto: Vec<FaceId>,
    /// The faces that close it.
    pub bottoms: Vec<FaceId>,
}

/// A round boss.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Boss {
    /// Its wall: the faces of one cylinder.
    pub faces: Vec<FaceId>,
    /// Its diameter in millimetres.
    pub diameter: f64,
    /// Its height, when both ends are circles about its axis.
    pub height: Option<f64>,
    /// The face it stands on.
    pub base: FaceId,
    /// The face that closes it.
    pub top: FaceId,
}

/// A slot with round ends.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Slot {
    /// Its two flat sides.
    pub flats: [FaceId; 2],
    /// Its two round ends, each the faces of one cylinder.
    pub ends: [Vec<FaceId>; 2],
    /// Its width, the distance between the flats.
    pub width: f64,
    /// Its length over the ends.
    pub length: f64,
    /// Whether no face floors it. `None` when a face beside it could not be read.
    pub through: Option<bool>,
}

/// A pilot and a larger head joined at a common axis.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CompoundHole {
    /// Pilot wall faces.
    pub pilot_faces: Vec<FaceId>,
    /// Head wall faces; excludes a flat counterbore shoulder.
    pub head_faces: Vec<FaceId>,
    /// The entry face containing the head opening.
    pub entry: FaceId,
    /// The exit face or flat blind bottom.
    pub end: FaceId,
    /// Centre of the entry circle in millimetres.
    pub mouth_center: Vec3,
    /// Unit direction along the axis from the mouth into the body.
    pub direction: Vec3,
    /// Pilot diameter in millimetres.
    pub pilot_diameter: f64,
    /// Head diameter at the mouth in millimetres.
    pub head_diameter: f64,
    /// Axial distance from the entry to the exit or flat blind bottom, in millimetres.
    pub depth: f64,
    /// Axial distance from the entry to the pilot, in millimetres.
    pub head_depth: f64,
    /// True for a pilot that opens through the body.
    pub through: bool,
    /// The geometry joining the two diameters.
    pub head: CompoundHead,
}

/// A hole whose core has stages at one or both ends: steps and cones that widen from the
/// core to each mouth, all on one axis.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SteppedHole {
    /// The core's wall: the narrowest cylinder, between the two ends' stages.
    pub core_faces: Vec<FaceId>,
    /// The core's diameter in millimetres.
    pub core_diameter: f64,
    /// True when both ends open.
    pub through: bool,
    /// Unit direction along the axis from the first end's mouth toward the second end.
    pub direction: Vec3,
    /// The two ends. The first opens; the second opens too when the hole goes through,
    /// and is the core's flat floor otherwise.
    pub ends: [HoleEnd; 2],
}

/// One end of a stepped hole.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HoleEnd {
    /// The face the end opens onto, or the floor that closes the core.
    pub face: FaceId,
    /// True when the end opens through the body.
    pub open: bool,
    /// Centre of the mouth circle, or of the core's rim on its floor.
    pub center: Vec3,
    /// The stages from the mouth inward.
    pub stages: Vec<HoleStageFound>,
}

/// One stage of a stepped hole.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HoleStageFound {
    /// The stage's wall faces.
    pub faces: Vec<FaceId>,
    /// Its shape.
    pub shape: StageFound,
}

/// The shape of a stage of a stepped hole.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum StageFound {
    /// A cylinder ending in a flat annular shoulder.
    Bore {
        /// Diameter in millimetres.
        diameter: f64,
        /// Axial length in millimetres.
        depth: f64,
        /// The shoulder at its inner end.
        shoulder: FaceId,
    },
    /// A cone narrowing inward to the next stage or the core.
    Cone {
        /// Diameter at its mouth in millimetres.
        diameter: f64,
        /// Included angle in degrees.
        angle_deg: f64,
    },
}

/// Geometry of a compound hole's head.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum CompoundHead {
    /// A cylindrical wall and a planar annular shoulder.
    Counterbore {
        /// The annular face.
        shoulder: FaceId,
    },
    /// A conical wall joining the pilot directly.
    Countersink {
        /// Included angle of the cone in degrees.
        angle_deg: f64,
    },
}

/// A flat-bottomed pocket or open step, shallower than its narrowest floor span.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Recess {
    /// The recessed plane.
    pub floor: FaceId,
    /// Rising faces bounding the floor. Excludes exterior faces below an open side.
    pub walls: Vec<FaceId>,
    /// The coplanar faces at the top of the rising walls.
    pub opens_onto: Vec<FaceId>,
    /// Perpendicular depth in millimetres.
    pub depth: f64,
    /// True when at least one side of the floor is open.
    pub open_sided: bool,
}

/// A cut of one straight section along a straight run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Channel {
    /// Its floor: a plane, or the half cylinder of a half-round channel.
    pub floor: FaceId,
    /// Its walls and floor rounds, across the run from one rim to the other.
    pub walls: Vec<FaceId>,
    /// The faces that close its ends, one for each closed end.
    pub ends: Vec<FaceId>,
    /// The faces it opens onto along its rims.
    pub opens_onto: Vec<FaceId>,
    /// The section across the run.
    pub section: ChannelSection,
    /// The width between its walls, in millimetres.
    pub width: f64,
    /// The depth from the highest point of the stock over its middle to its floor, in
    /// millimetres.
    pub depth: f64,
    /// The length between its end faces when both ends are closed, in millimetres.
    pub length: Option<f64>,
    /// The unit direction of its run.
    pub run: Vec3,
    /// How many of its ends run out of the part: 0, 1 or 2.
    pub open_ends: u8,
}

/// The section across a channel's run.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ChannelSection {
    /// A flat floor meeting straight walls.
    Flat,
    /// A flat floor joined to straight walls by rounds of this radius.
    RoundedU {
        /// The rounds' radius in millimetres.
        radius: f64,
    },
    /// A half-circle floor of this radius, with straight walls above it when deeper.
    HalfRound {
        /// The floor's radius in millimetres.
        radius: f64,
    },
}

/// An analytic band between two perpendicular flat supports.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EdgeTreatment {
    /// The face between the supports.
    pub face: FaceId,
    /// The two faces joined by the band.
    pub supports: [FaceId; 2],
    /// The recognized profile and its geometric size.
    pub kind: EdgeTreatmentKind,
}

/// Profile of a recognized edge treatment; no manufacturing intent is implied.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum EdgeTreatmentKind {
    /// A tangent quarter cylinder.
    Fillet {
        /// Radius in millimetres.
        radius: f64,
    },
    /// An equal-setback planar bevel.
    Chamfer {
        /// Setback along either support in millimetres.
        setback: f64,
    },
}

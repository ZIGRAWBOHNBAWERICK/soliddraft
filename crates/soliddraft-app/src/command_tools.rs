//! The command layer as tools, for the assistant and for MCP clients.
//!
//! Every change an agent makes is a proposal: recipe lines (command-layer verbs with
//! every reference by name) plus a summary. Proposing runs the lines on a scratch copy
//! of the part first, so a line whose reference does not resolve, or a result that does
//! not rebuild, is rejected before anyone sees a preview. Applying runs the same
//! commands the ribbon runs, as one undo step, and records who asked for it in the
//! command log.
//!
//! The assistant can only propose. It may apply only when the user turned on auto-apply
//! for the session; otherwise the user applies from the proposal card. An MCP client is
//! a tool the user connected on purpose, so its verb tools and `apply` run directly.

use crate::commands::{self, Agents, CommandSpec};
use crate::document::EdgeRef;
use crate::document::{
    ChamferParams, Command, CutParams, Document, EndKind, ExtrudeParams, FeatureId, FeatureKind, FeatureStatus,
    FilletParams, PlaneKind, Preview, Selection, SketchPlane, VertexKey, fmt_mm, grade_text, hole_depth_text,
    hole_head_text, plane_ref_label, wall_thickness_text,
};
use crate::geometry_message::refusal;
use crate::plastic::tools as plastic;
use crate::sheet_metal::tools as sheet;
use crate::sketch::{self, ConstraintKind, EntityKind, P2, PointRef, Sketch};
use glam::Vec3;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use soliddraft_assistant::tools::schema::{
    any_of, array, boolean, constant, described, integer, non_empty_array, number, object, one_of, optional, string,
};
use soliddraft_assistant::{Caller, ToolHost, ToolOutput, ToolSpec};
use soliddraft_kernel_api::{ArcTurn, FaceId, PathSegment, Plane, SurfaceKind, Sweep, SweepOrientation};
use soliddraft_kernel_api::{HoleDepth, HoleHead, HoleTip, ShapeEdit};
use soliddraft_model::thread::HoleThread;
use soliddraft_model::{DatumPlane, PatternSpec, PlaneRef, ShellOpenings};

/// A world point in a recipe line, in millimetres.
pub type Point = [f64; 3];

/// A point on a sketch plane or a face, in millimetres.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum OnPlane {
    /// World coordinates.
    World(Point),
    /// The plane's own coordinates, which stay with it when it moves.
    Own([f64; 2]),
}

impl OnPlane {
    /// The distance to a point given in the same coordinates.
    fn distance(self, other: Self) -> Option<f64> {
        match (self, other) {
            (Self::World(a), Self::World(b)) => Some(glam::DVec3::from(a).distance(b.into())),
            (Self::Own(a), Self::Own(b)) => Some(glam::DVec2::from(a).distance(b.into())),
            _ => None,
        }
    }
}

impl std::fmt::Display for OnPlane {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let numbers: &[f64] = match self {
            Self::World(p) => p,
            Self::Own(p) => p,
        };
        let numbers: Vec<String> = numbers.iter().map(|n| fmt_mm(*n)).collect();
        write!(f, "({})", numbers.join(", "))
    }
}

/// A closed shape in a sketch line. Points lie on the sketch plane.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "shape", rename_all = "snake_case")]
pub enum Shape {
    /// A rectangle: `width` along the plane's u direction, `height` along v.
    Rectangle {
        /// Centre.
        center: OnPlane,
        /// Along u, mm.
        width: f64,
        /// Along v, mm.
        height: f64,
    },
    /// A circle.
    Circle {
        /// Centre.
        center: OnPlane,
        /// Diameter, mm.
        diameter: f64,
    },
    /// A straight slot: two arc centres and the slot's width.
    Slot {
        /// First arc centre.
        start: OnPlane,
        /// Second arc centre.
        end: OnPlane,
        /// Width across the slot, mm.
        width: f64,
    },
}

/// One piece of a sweep path. Without an `id`, a piece keeps the saved identity at its
/// position, or takes a new one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SweepSegment {
    /// A straight line.
    Line {
        /// Saved identity.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        /// End in model millimetres.
        to: [f64; 3],
        /// The turn axis where this piece doubles back along the previous one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        corner_axis: Option<[f64; 3]>,
    },
    /// A circular arc from the previous piece's end, counterclockwise about `axis`.
    Arc {
        /// Saved identity.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        /// Centre in model millimetres.
        centre: [f64; 3],
        /// Normal of the arc's plane.
        axis: [f64; 3],
        /// `quarter`, `half` or `three_quarter`.
        turn: ArcTurn,
        /// The turn axis where this piece doubles back along the previous one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        corner_axis: Option<[f64; 3]>,
    },
    /// A screw motion about an axis through the centre.
    Helix {
        /// Saved identity.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        /// Axis point in the plane of the path start.
        centre: [f64; 3],
        /// Positive rotation axis.
        axis: [f64; 3],
        /// Total signed angle in degrees.
        angle: f64,
        /// Total rise in millimetres.
        rise: f64,
    },
    /// A rational B-spline path.
    Spline {
        /// Saved identity.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        /// Polynomial degree.
        degree: usize,
        /// Control points, including the path start and end, in millimetres.
        control_points: Vec<[f64; 3]>,
        /// Positive weights, one per control point.
        weights: Vec<f64>,
        /// Nondecreasing knot vector.
        knots: Vec<f64>,
    },
}

/// A path: one `end`, or `segments`. A loft follows it through successive profiles as a
/// guide; a sweep turns its profile to keep facing it. A split's or an imprint's path can
/// be offset.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoftRail {
    start: [f64; 3],
    #[serde(default)]
    end: Option<[f64; 3]>,
    #[serde(default)]
    segments: Option<Vec<SweepSegment>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    offset: Option<soliddraft_kernel_api::PathOffset>,
}

impl LoftRail {
    fn path(&self) -> Result<Sweep, String> {
        SweepInput {
            start: self.start,
            end: self.end,
            segments: self.segments.as_deref(),
            orientation: None,
            offset: self.offset,
        }
        .path(None)
    }
}

/// The path as a sweep verb spells it: one `end`, or a chain of `segments`.
struct SweepInput<'a> {
    start: [f64; 3],
    end: Option<[f64; 3]>,
    segments: Option<&'a [SweepSegment]>,
    orientation: Option<SweepOrientation>,
    offset: Option<soliddraft_kernel_api::PathOffset>,
}

impl SweepInput<'_> {
    /// The path, keeping the saved identities of the path it replaces.
    fn path(&self, saved: Option<&Sweep>) -> Result<Sweep, String> {
        let kept = |index: usize| saved.and_then(|s| s.segments.get(index)).map(|s| s.id().to_owned());
        let segments = match (self.end, self.segments) {
            (Some(end), None) => {
                let mut path = Sweep::line(self.start, end, kept(0).unwrap_or_else(|| "travel".into()));
                path.orientation = self
                    .orientation
                    .or(saved.map(|s| s.orientation).filter(|o| *o != SweepOrientation::Screw))
                    .unwrap_or_default();
                path.offset = self.offset;
                return Ok(path);
            }
            (None, Some(segments)) => segments,
            _ => return Err("Give the path as `end` or as `segments`".into()),
        };
        let mut taken: Vec<String> = segments
            .iter()
            .enumerate()
            .filter_map(|(index, segment)| {
                let (SweepSegment::Line { id, .. }
                | SweepSegment::Arc { id, .. }
                | SweepSegment::Spline { id, .. }
                | SweepSegment::Helix { id, .. }) = segment;
                id.clone().or_else(|| kept(index))
            })
            .collect();
        let mut chain = Vec::with_capacity(segments.len());
        for (index, segment) in segments.iter().enumerate() {
            let (SweepSegment::Line { id, .. }
            | SweepSegment::Arc { id, .. }
            | SweepSegment::Spline { id, .. }
            | SweepSegment::Helix { id, .. }) = segment;
            let id = id.clone().or_else(|| kept(index)).unwrap_or_else(|| {
                let id = (1..).map(|n| format!("segment{n}")).find(|c| !taken.contains(c)).expect("a free name");
                taken.push(id.clone());
                id
            });
            chain.push(match segment {
                SweepSegment::Line { to, corner_axis, .. } => {
                    PathSegment::Line { id, to: *to, corner_axis: *corner_axis }
                }
                SweepSegment::Helix { centre, axis, angle, rise, .. } => {
                    PathSegment::Helix { id, centre: *centre, axis: *axis, angle: *angle, rise: *rise }
                }
                SweepSegment::Spline { degree, control_points, weights, knots, .. } => PathSegment::Spline {
                    id,
                    degree: *degree,
                    control_points: control_points.clone(),
                    weights: weights.clone(),
                    knots: knots.clone(),
                },
                SweepSegment::Arc { centre, axis, turn, corner_axis, .. } => {
                    PathSegment::Arc { id, centre: *centre, axis: *axis, turn: *turn, corner_axis: *corner_axis }
                }
            });
        }
        let arcs = segments.iter().any(|s| matches!(s, SweepSegment::Arc { .. }));
        let fallback = saved.map(|s| s.orientation).filter(|o| *o != SweepOrientation::Screw).unwrap_or_default();
        let orientation = self.orientation.unwrap_or(if matches!(segments, [SweepSegment::Helix { .. }]) {
            SweepOrientation::Screw
        } else if arcs {
            SweepOrientation::FollowPath
        } else {
            fallback
        });
        Ok(Sweep { start: self.start, segments: chain, orientation, offset: self.offset })
    }

    fn text(&self) -> String {
        let path = match (self.end, self.segments) {
            (Some(end), _) => format!("{:?} to {end:?}", self.start),
            (_, Some(segments)) => format!("{:?}, {} path segments", self.start, segments.len()),
            _ => format!("{:?}", self.start),
        };
        match self.offset {
            Some(offset) => format!("{path}, offset {} mm", offset.distance),
            None => path,
        }
    }
}

/// A polygon sketch and its path.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SweepLine {
    /// Profile sketch name.
    pub sketch: String,
    /// Path start in model millimetres.
    pub start: [f64; 3],
    /// End of a one-line path in model millimetres.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<[f64; 3]>,
    /// The pieces of a chain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub segments: Option<Vec<SweepSegment>>,
    /// How the profile turns. Without it, arcs turn the profile and lines keep it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orientation: Option<SweepOrientation>,
    /// A guide path the profile keeps facing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guide: Option<LoftRail>,
    /// Signed rotation about the path in degrees, spread evenly along it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub twist_deg: Option<f64>,
    /// Sweeps along the path's offset instead of the path as drawn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<soliddraft_kernel_api::PathOffset>,
}

impl SweepLine {
    fn input(&self) -> SweepInput<'_> {
        SweepInput {
            start: self.start,
            end: self.end,
            segments: self.segments.as_deref(),
            orientation: self.orientation,
            offset: self.offset,
        }
    }
}

/// The guide and twist a sweep verb asks for, applied over `saved`: an absent field keeps
/// the saved one, `guide: null` is the same as absent, and `clear_guide` removes it.
fn sweep_turn(
    saved: &mut soliddraft_model::SweepFeature,
    guide: Option<&LoftRail>,
    clear_guide: bool,
    twist_deg: Option<f64>,
) -> Result<(), String> {
    if let Some(guide) = guide {
        saved.guide = Some(guide.path()?);
    } else if clear_guide {
        saved.guide = None;
    }
    if let Some(twist) = twist_deg {
        if !twist.is_finite() {
            return Err("twist_deg must be finite".into());
        }
        saved.twist_deg = twist;
    }
    Ok(())
}

/// A new path for an existing sweep.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EditSweepLine {
    /// Sweep feature name.
    pub feature: String,
    /// Path start in model millimetres.
    pub start: [f64; 3],
    /// End of a one-line path in model millimetres.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<[f64; 3]>,
    /// The pieces of a chain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub segments: Option<Vec<SweepSegment>>,
    /// How the profile turns. Without it, the saved orientation stays, and arcs turn it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orientation: Option<SweepOrientation>,
    /// A new guide path. Without it, the saved guide stays.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guide: Option<LoftRail>,
    /// Removes the saved guide.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub clear_guide: bool,
    /// A new twist in degrees. Without it, the saved twist stays.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub twist_deg: Option<f64>,
    /// Sweeps along the new path's offset. Without it, the path is used as drawn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<soliddraft_kernel_api::PathOffset>,
}

impl EditSweepLine {
    fn input(&self) -> SweepInput<'_> {
        SweepInput {
            start: self.start,
            end: self.end,
            segments: self.segments.as_deref(),
            orientation: self.orientation,
            offset: self.offset,
        }
    }
}

/// A linear pattern's grid rows and left-out copies, as the pattern verbs spell them.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GridLine {
    /// The rows' direction, [x, y, z].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub second_direction: Option<Point>,
    /// Distance between rows, mm.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub second_spacing: Option<f64>,
    /// Rows, including the original's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub second_count: Option<u32>,
    /// Copies left out, as [i, j] from 0 at the original.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skip: Option<Vec<[u32; 2]>>,
}

impl GridLine {
    /// The rows a line asks for: all three of direction, spacing and count, or none.
    fn row(&self) -> Result<Option<soliddraft_model::PatternRow>, String> {
        match (self.second_direction, self.second_spacing, self.second_count) {
            (None, None, None) => Ok(None),
            (Some(direction), Some(spacing), Some(count)) if count >= 1 => Ok(Some(soliddraft_model::PatternRow {
                direction: vec3_of(direction, "second direction")?,
                spacing: positive("second spacing", spacing)?,
                count,
            })),
            (Some(_), Some(_), Some(_)) => Err("second_count must be at least 1".into()),
            (Some(_), _, _) => Err("a second direction needs second_spacing and second_count".into()),
            (None, ..) => Ok(None),
        }
    }

    fn describe(&self) -> String {
        let mut text = String::new();
        if let (Some(count), Some(spacing)) = (self.second_count, self.second_spacing) {
            text.push_str(&format!(", {count} rows {} mm apart", fmt_mm(spacing)));
        }
        if let Some(skip) = self.skip.as_ref().filter(|s| !s.is_empty()) {
            text.push_str(&format!(", {} left out", skip.len()));
        }
        text
    }
}

/// The kinds of slot the `slot` verb cuts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SlotKindLine {
    /// Round ends, a flat floor.
    #[default]
    MountingSlot,
    /// Square ends, a flat floor.
    Recess,
    /// Square ends, a flat floor with a round at each wall.
    RoundedU,
    /// Square ends, a half-round floor.
    HalfRound,
}

/// One recipe line: a command-layer verb with every reference by name.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Line {
    /// Creates a reusable offset plane.
    ReferencePlane { plane: String, offset: f64 },
    /// Changes a reusable plane's source and distance.
    EditReferencePlane { feature: String, plane: String, offset: f64 },
    /// Adds an inactive configuration row.
    AddConfiguration { name: String },
    /// Changes one row override.
    SetConfigurationValue { configuration: String, name: String, expression: String },
    /// Selects a row and resolves its feature inputs.
    ActivateConfiguration { name: String },
    /// Creates or changes a named value.
    SetValue {
        /// The value identifier.
        name: String,
        /// Authored expression text.
        expression: String,
    },
    /// Renames a value and its expression references.
    RenameValue {
        /// The existing identifier.
        name: String,
        /// The new identifier.
        to: String,
    },
    /// Drives a sketch dimension or an extrusion depth.
    Drive {
        /// Sketch name, for a dimension.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sketch: Option<String>,
        /// Dimension number from 1.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dimension: Option<usize>,
        /// Extrusion name, for a depth.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        feature: Option<String>,
        /// The parameter name, depth.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parameter: Option<String>,
        /// Authored driver text.
        expression: String,
    },
    /// A sketch of closed shapes on a reference plane or a planar face.
    Sketch {
        /// `top`, `front`, `right`, a reusable plane name, or a planar face's name.
        plane: String,
        /// Signed distance along the plane or face normal, mm; omitted means zero.
        #[serde(default)]
        offset: f64,
        /// The shapes.
        shapes: Vec<Shape>,
    },
    /// A sketch built with the analytic geometry tools, in plane coordinates.
    SketchGeometry {
        /// Reference plane or planar face name.
        plane: String,
        /// Signed distance along the plane or face normal, mm; omitted means zero.
        #[serde(default)]
        offset: f64,
        /// Operations in order; entity ids start at 1 and are never reused.
        operations: Vec<sketch::tools::Operation>,
    },
    /// Adds material: extrudes a sketch's profiles and joins them to the part.
    Extrude {
        /// The sketch's name, or `previous` for the sketch an earlier line made.
        sketch: String,
        /// Depth, mm.
        depth: f64,
        /// Extrude against the sketch normal.
        flip: bool,
        /// Stop at the first place the sweep crosses the part's boundary; `depth` is ignored.
        #[serde(default, skip_serializing_if = "is_false")]
        up_to_next: bool,
        /// Stop at the first hit on this face; `depth` is ignored.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        up_to_face: Option<String>,
        /// Signed sharp taper angle in degrees.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        taper: Option<f64>,
        /// Whether it joins the part; false keeps it as a separate body.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        merge: Option<bool>,
    },
    /// Revolves a meridian sketch around a model-space axis.
    Revolve {
        /// The sketch's name, or `previous`.
        sketch: String,
        /// A point on the axis, mm.
        axis_origin: [f64; 3],
        /// Which way the axis goes.
        axis_direction: [f64; 3],
        /// How far it turns, degrees.
        angle_deg: f64,
        /// Take the turned shape out of the part instead of adding it.
        #[serde(default, skip_serializing_if = "is_false")]
        cut: bool,
        /// Whether it joins the part; false keeps it as a separate body.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        merge: Option<bool>,
    },
    /// Joins two bodies, cuts one from the other or keeps what they share.
    Combine {
        /// The combine to change; none adds one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        feature: Option<String>,
        /// The body that becomes the result, by its name or a feature's in it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        body: Option<String>,
        /// The body it uses up, by its name or a feature's in it.
        with: String,
        /// What becomes of the two.
        operation: CombineLine,
    },
    /// Marks a thread on a shaft.
    Thread(crate::shaft_thread::ShaftThreadLine),
    /// Changes a revolution angle without changing its sketch or axis.
    EditRevolve { feature: String, angle_deg: f64 },
    /// Sweeps a closed polygon along a chain of lines and arcs.
    Sweep(SweepLine),
    /// Joins ordered sketch or face profiles.
    Loft {
        /// Sketch names or face labels in traversal order.
        profiles: Vec<String>,
        /// Ruled sides by default.
        #[serde(default)]
        shape: soliddraft_kernel_api::LoftShape,
        /// Guide paths between sections.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rails: Option<Vec<LoftRail>>,
    },
    /// Changes a loft while retaining its feature identity.
    EditLoft {
        /// The loft's tree name.
        feature: String,
        /// Sketch names or face labels in traversal order.
        profiles: Vec<String>,
        /// Straight or smooth sides.
        shape: soliddraft_kernel_api::LoftShape,
        /// Omit to retain existing guides, or pass an empty list to remove them.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rails: Option<Vec<LoftRail>>,
    },
    /// Changes endpoints while retaining the path segment's identity.
    EditSweep(EditSweepLine),
    /// Makes a freeform shape from a box, a ring or a cage.
    Form(Box<crate::form_lines::FormLine>),
    /// Pulls a freeform shape's cage.
    EditForm(crate::form_lines::EditFormLine),
    /// Starts a sheet metal part.
    BaseFlange(sheet::BaseFlangeLine),
    /// Changes the part's sheet settings.
    EditBaseFlange(sheet::EditBaseFlangeLine),
    /// Folds a flange from an edge of the sheet.
    EdgeFlange(sheet::EdgeFlangeLine),
    /// Changes an edge flange.
    EditEdgeFlange(sheet::EditEdgeFlangeLine),
    /// Sets the part's parting plane, draft and wall.
    PartingPlane(plastic::PartingLine),
    /// Adds or changes a rib.
    Rib(plastic::RibLine),
    /// Adds or changes bosses.
    Boss(plastic::BossLine),
    /// Adds or changes a lip or its groove.
    Lip(plastic::LipLine),
    /// Adds or changes snap hooks or their windows.
    SnapHook(plastic::SnapLine),
    /// Removes material: cuts a sketch's profiles into the part.
    Cut {
        /// The sketch's name, or `previous`.
        sketch: String,
        /// Cut through the whole part; `depth` is then ignored.
        through_all: bool,
        /// Depth, mm.
        depth: f64,
        /// Cut along the sketch normal instead of into the face.
        flip: bool,
        /// Stop at the first place the sweep crosses the part's boundary.
        #[serde(default, skip_serializing_if = "is_false")]
        up_to_next: bool,
        /// Stop at the first hit on this face.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        up_to_face: Option<String>,
        /// Signed sharp taper angle in degrees.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        taper: Option<f64>,
    },
    /// Drills holes into a planar face.
    Hole {
        /// The planar face's name.
        face: String,
        /// Hole centres on the face.
        points: Vec<OnPlane>,
        /// Diameter, mm; absent with a thread drills the thread's tap drill.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        diameter: Option<f64>,
        /// Depth, mm; absent drills through.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        depth: Option<f64>,
        /// Full drill-point angle of a blind hole, degrees; absent leaves a flat floor.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tip_angle: Option<f64>,
        /// A counterbore at the entry.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        counterbore: Option<Counterbore>,
        /// A countersink at the entry.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        countersink: Option<Countersink>,
        /// A cosmetic thread tapped in the wall.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread: Option<ThreadLine>,
    },
    /// Repeats a feature or copies the body along a direction.
    LinearPattern {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<String>,
        /// Direction, [x, y, z].
        direction: Point,
        /// Distance between copies, mm.
        spacing: f64,
        /// Copies, including the original.
        count: u32,
        /// A grid's rows, and the copies left out.
        #[serde(flatten)]
        grid: GridLine,
    },
    /// Repeats a feature or copies the body around an axis.
    CircularPattern {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<String>,
        /// A point on the axis.
        axis_origin: Point,
        /// The axis direction.
        axis_direction: Point,
        /// Copies, including the original.
        count: u32,
        /// Angle between copies, degrees.
        angle: f64,
    },
    /// Cuts a slot, a recess or a channel along a straight run.
    Slot {
        /// `top`, `front`, `right`, a reusable plane name, or a planar face's name.
        plane: String,
        /// The run's start centre, in the plane's sketch frame.
        start: [f64; 2],
        /// The run's end centre.
        end: [f64; 2],
        /// Width across the run, mm.
        width: f64,
        /// Mounting slot, recess, rounded U or half round.
        #[serde(default)]
        kind: SlotKindLine,
        /// Depth from the plane, or through when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        depth: Option<f64>,
        /// A rounded U's floor rounds, mm.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        radius: Option<f64>,
        /// Cut along the plane's normal.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        flip: bool,
    },
    /// Reflects features, or the part's whole body, in a plane.
    Mirror {
        /// `top`, `front`, `right`, a reusable plane name, or a planar face's name.
        plane: String,
        /// Unite the reflection with the original.
        keep_original: bool,
        /// Features to mirror; none mirrors the whole body.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        features: Vec<String>,
    },
    /// Replaces the finished body with a terminal lattice.
    Lattice { cell: soliddraft_kernel_api::LatticeCell, cell_size: f64, radius: f64, accuracy: f64, min_detail: f64 },
    /// Edits only the supplied lattice settings.
    EditLattice {
        feature: String,
        #[serde(default)]
        cell: Option<soliddraft_kernel_api::LatticeCell>,
        #[serde(default)]
        cell_size: Option<f64>,
        #[serde(default)]
        radius: Option<f64>,
        #[serde(default)]
        accuracy: Option<f64>,
        #[serde(default)]
        min_detail: Option<f64>,
    },
    /// Replaces the finished body with a terminal network gyroid.
    Gyroid { kind: soliddraft_kernel_api::GyroidKind, period: f64, level: f64, accuracy: f64, min_detail: f64 },
    /// Edits only the supplied gyroid settings.
    EditGyroid {
        feature: String,
        #[serde(default)]
        period: Option<f64>,
        #[serde(default)]
        level: Option<f64>,
        #[serde(default)]
        accuracy: Option<f64>,
        #[serde(default)]
        min_detail: Option<f64>,
    },
    /// Grades a terminal field linearly along one part axis: a lattice's beam radius or a
    /// gyroid's level is `start` at part coordinate `from` and `end` at `to`.
    GradeField { feature: String, axis: soliddraft_kernel_api::GradeAxis, from: f64, to: f64, start: f64, end: f64 },
    /// Keep one side of a plane through a point, or of the sheet a path sweeps along a
    /// direction.
    Split {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        feature: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        point: Option<[f64; 3]>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        normal: Option<[f64; 3]>,
        keep_above: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<LoftRail>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        direction: Option<[f64; 3]>,
    },
    /// Divide faces at a second body's intersection with the target, or along a path.
    Imprint {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        feature: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tool_body: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<LoftRail>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        direction: Option<[f64; 3]>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        faces: Option<Vec<String>>,
    },
    /// Lay a sketch's closed region onto a face of the active body by arc length.
    Wrap {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        feature: Option<String>,
        sketch: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        face: Option<String>,
        #[serde(default)]
        mode: soliddraft_kernel_api::WrapMode,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        height: Option<f64>,
    },
    /// Fill a closed path with a sheet, a body of its own, or fill a face of the active body
    /// again from its edges.
    Fill {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        feature: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<LoftRail>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        face: Option<String>,
    },
    /// Extend one side of a spline sheet in parameter space.
    ExtendSurface {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        feature: Option<String>,
        along_v: bool,
        target: f64,
    },
    /// Bend the body about the supplied axis.
    Bend {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        feature: Option<String>,
        point: [f64; 3],
        axis: [f64; 3],
        toward: [f64; 3],
        radius: f64,
    },
    /// Twist the body by the supplied rotation per reference length.
    Twist {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        feature: Option<String>,
        point: [f64; 3],
        axis: [f64; 3],
        angle: f64,
        length: f64,
    },
    /// Offsets every face by a signed distance.
    Offset { distance: f64 },
    /// Builds a solid from selected faces.
    Thicken { faces: Vec<String>, thickness: soliddraft_model::FieldGrade, side: soliddraft_kernel_api::ThickenSide },
    /// Changes an offset distance.
    EditOffset { feature: String, distance: f64 },
    /// Changes thickness and side, retaining selected faces.
    EditThicken { feature: String, thickness: soliddraft_model::FieldGrade, side: soliddraft_kernel_api::ThickenSide },
    /// Hollows the part, leaving named faces open.
    Shell {
        /// Faces left open; empty requests a closed shell.
        open_faces: Vec<String>,
        /// Opens every face, in place of naming any.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        all_faces: bool,
        /// Positive constant or linear wall thickness, mm.
        thickness: soliddraft_model::FieldGrade,
    },
    /// Tilts faces about a neutral plane.
    Draft {
        /// Face names.
        faces: Vec<String>,
        /// `top`, `front`, `right`, a reusable plane name, or a planar face's name.
        neutral: String,
        /// `x`, `y`, `z`, an edge's name or a planar face's name; none pulls along the
        /// neutral plane's normal.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pull: Option<String>,
        /// Draft angle, degrees.
        angle: f64,
        /// Pull against the chosen direction.
        reverse: bool,
    },
    /// Rounds edges.
    Fillet {
        /// Edge names.
        edges: Vec<String>,
        /// Radius, mm.
        radius: f64,
    },
    /// A radius correction for the editor's existing picks.
    #[serde(skip)]
    RefusedFillet { target: Option<FeatureId>, params: FilletParams },
    /// Bevels edges.
    Chamfer {
        /// Edge names.
        edges: Vec<String>,
        /// Distance, mm.
        distance: f64,
        #[serde(default)]
        other_distance: Option<f64>,
    },
    /// Changes an extrude's depth or direction.
    EditExtrude {
        /// The feature's name.
        feature: String,
        /// New depth, mm.
        depth: f64,
        /// New direction.
        flip: bool,
    },
    /// Changes a cut's end condition.
    EditCut {
        /// The feature's name.
        feature: String,
        /// Through the whole part.
        through_all: bool,
        /// Depth, mm.
        depth: f64,
        /// Direction.
        flip: bool,
    },
    /// Changes a fillet's radius.
    EditFillet {
        /// The feature's name.
        feature: String,
        /// New radius, mm.
        radius: f64,
    },
    /// Changes a chamfer's distance.
    EditChamfer {
        /// The feature's name.
        feature: String,
        /// New distance, mm.
        distance: f64,
        #[serde(default)]
        other_distance: Option<f64>,
    },
    /// Changes a hole's diameter and depth.
    EditHole {
        /// The feature's name.
        feature: String,
        /// New diameter, mm; absent keeps it, or drills a new thread's tap drill.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        diameter: Option<f64>,
        /// New depth, mm; absent drills through.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        depth: Option<f64>,
        /// A new countersink at the entry; absent keeps the hole's head.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        countersink: Option<Countersink>,
        /// A new thread; absent keeps the hole's thread.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread: Option<ThreadLine>,
        /// `true` takes the thread out, leaving a plain hole.
        #[serde(default, skip_serializing_if = "is_false")]
        plain: bool,
    },
    /// Changes a pattern's copies and spacing or angle.
    EditPattern {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<String>,
        /// The feature's name.
        feature: String,
        /// Copies, including the original.
        count: u32,
        /// Spacing in mm for a linear pattern, angle in degrees for a circular one.
        step: f64,
        /// A grid's rows, and the copies left out; what is left out stays as it was.
        #[serde(flatten)]
        grid: GridLine,
    },
    /// Changes whether a mirror keeps the original, or what it mirrors.
    EditMirror {
        /// The feature's name.
        feature: String,
        /// Unite the reflection with the original.
        keep_original: bool,
        /// Features to mirror; none for the whole body. Left out keeps them.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        features: Option<Vec<String>>,
    },
    /// Changes a shell's wall thickness, retaining its openings.
    EditShell {
        /// The shell feature's name.
        feature: String,
        /// Positive constant or linear wall thickness, mm.
        thickness: soliddraft_model::FieldGrade,
    },
    /// Changes a draft's angle, and optionally its pull direction.
    EditDraft {
        /// The feature's name.
        feature: String,
        /// New angle, degrees.
        angle: f64,
        /// New pull direction, as `draft` takes it, or `neutral` for the neutral plane's
        /// normal; none keeps it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pull: Option<String>,
        /// Pull against the chosen direction; none keeps it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reverse: Option<bool>,
    },
    /// Suppresses or restores a feature.
    Suppress {
        /// The feature's name.
        feature: String,
        /// `true` to suppress.
        suppressed: bool,
    },
    /// Removes a feature, and the sketch it consumes.
    DeleteFeature {
        /// The feature's name.
        feature: String,
    },
    /// Renames a feature.
    Rename {
        /// The feature's name.
        feature: String,
        /// Its new name.
        name: String,
    },
    /// Sets one dimension of a sketch.
    EditDimension {
        /// The sketch's name.
        sketch: String,
        /// Its number, from 1, as the sketch lists them.
        dimension: usize,
        /// The size, in mm or degrees.
        value: f64,
    },
    /// Gives the part or one body a material from the library.
    SetMaterial {
        /// The material's name or id.
        material: String,
        /// A density of its own, for a material the library does not have.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        density_kg_m3: Option<f64>,
        /// The body's name; none is the whole part.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        body: Option<String>,
    },
    /// Removes every feature, for a script that builds the part from nothing.
    StartOver,
    /// A sketch from all of its geometry, relations and dimensions, as a script writes one
    /// that was drawn by hand.
    Draw {
        /// As `sketch` takes it.
        plane: String,
        /// Signed distance along the plane or face normal, mm.
        #[serde(default)]
        offset: f64,
        /// The sketch as saved, with names for the faces it refers to.
        #[serde(flatten)]
        drawn: serde_json::Map<String, Value>,
    },
    /// A feature from its whole definition, as a script writes one no other line can make.
    Add {
        /// The saved definition, with names for what it refers to.
        definition: Value,
        /// The body it goes in, from 1; none is the body worked on last.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        body: Option<u32>,
    },
}

/// A counterbore in a hole line.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Counterbore {
    /// Diameter, mm.
    pub diameter: f64,
    /// Depth, mm.
    pub depth: f64,
}

/// What a combine line makes of two bodies.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CombineLine {
    /// Both, as one body.
    Join,
    /// The first without the second.
    Cut,
    /// Only what both share.
    Common,
}

impl CombineLine {
    fn operation(self) -> soliddraft_kernel_api::BooleanOp {
        use soliddraft_kernel_api::BooleanOp;
        match self {
            CombineLine::Join => BooleanOp::Union,
            CombineLine::Cut => BooleanOp::Subtract,
            CombineLine::Common => BooleanOp::Intersect,
        }
    }

    /// The word for a saved operation.
    pub(crate) fn of(operation: soliddraft_kernel_api::BooleanOp) -> Self {
        use soliddraft_kernel_api::BooleanOp;
        match operation {
            BooleanOp::Union => CombineLine::Join,
            BooleanOp::Subtract => CombineLine::Cut,
            BooleanOp::Intersect => CombineLine::Common,
        }
    }
}

/// A cosmetic thread in a hole line or on a shaft: an ISO metric size.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ThreadLine {
    /// Nominal diameter, mm: 6 for M6.
    pub size: f64,
    /// Pitch, mm; absent takes the size's coarse pitch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pitch: Option<f64>,
    /// Tolerance class; absent takes 6H in a hole and 6g on a shaft.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class: Option<String>,
    /// Thread depth from the face the hole starts on, or length from the edge a shaft's
    /// thread starts at, mm; absent threads the whole wall.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length: Option<f64>,
}

impl ThreadLine {
    /// The thread it states in a hole, or why it states none.
    pub fn thread(&self) -> Result<HoleThread, String> {
        self.stated(HoleThread::coarse)
    }

    /// The thread it states on a shaft, or why it states none.
    pub fn on_shaft(&self) -> Result<HoleThread, String> {
        self.stated(HoleThread::coarse_on_shaft)
    }

    /// The thread of a size, with what the line says of it in place of what `usual` gives.
    fn stated(&self, usual: fn(&soliddraft_model::thread::MetricSize) -> HoleThread) -> Result<HoleThread, String> {
        let size = soliddraft_model::thread::metric(self.size)
            .ok_or_else(|| format!("M{} is not an ISO metric thread size", fmt_mm(self.size)))?;
        let mut thread = usual(size);
        if let Some(pitch) = self.pitch {
            thread.pitch = pitch;
        }
        if let Some(class) = &self.class {
            thread.class = class.trim().to_owned();
        }
        thread.length = self.length;
        Ok(thread)
    }

    /// The line's thread for people: "M6x1-6H, 12 mm deep".
    fn text(&self) -> String {
        match self.thread() {
            Ok(thread) => crate::document::hole_thread_text(&thread),
            Err(why) => why,
        }
    }
}

/// A countersink in a hole line.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Countersink {
    /// Diameter at the face, mm.
    pub diameter: f64,
    /// Full angle, degrees.
    pub angle: f64,
}

fn is_false(b: &bool) -> bool {
    !*b
}

pub(crate) fn point(what: &str) -> Value {
    array(
        number("mm"),
        &format!(
            "{what}: [x, y, z] in world coordinates, mm, on the sketch plane; or [u, v] in the plane's own, which stay with it when it moves"
        ),
    )
}

fn shape_schema() -> Value {
    any_of(vec![
        object(&[
            ("shape", constant("rectangle")),
            ("center", point("Centre")),
            ("width", number("Size along the plane's u direction, mm, greater than 0")),
            ("height", number("Size along the plane's v direction, mm, greater than 0")),
        ]),
        object(&[
            ("shape", constant("circle")),
            ("center", point("Centre")),
            ("diameter", number("Diameter, mm, greater than 0")),
        ]),
        object(&[
            ("shape", constant("slot")),
            ("start", point("First arc centre")),
            ("end", point("Second arc centre")),
            (
                "width",
                number("Width across the slot, mm; the slot's overall length is the centre distance plus the width"),
            ),
        ]),
    ])
}

fn feature_param() -> (&'static str, Value) {
    ("feature", string("The feature's tree name, such as Fillet1"))
}

fn sketch_param() -> (&'static str, Value) {
    (
        "sketch",
        string("The sketch's tree name, or `previous` for the sketch the nearest earlier line of this proposal made"),
    )
}

fn edges_param() -> (&'static str, Value) {
    ("edges", non_empty_array(string("An edge name, such as Boss-Extrude2 · Edge 5"), "The edges"))
}

/// The canonical command tool's parameters.
pub fn document_command_params() -> Vec<(&'static str, Value)> {
    vec![(
        "command_json",
        string("Canonical journal command as JSON: op execute, undo, redo, rollback, settings, group_undo or abandon"),
    )]
}

/// The rollback tool's parameters.
pub fn rollback_params() -> Vec<(&'static str, Value)> {
    vec![("before", any_of(vec![string("First inactive feature, or null for the end"), json!({"type":"null"})]))]
}

/// The `sketch` verb's parameters.
pub fn sketch_params() -> Vec<(&'static str, Value)> {
    vec![
        (
            "plane",
            string(
                "`top` (XY, u=X, v=Y), `front` (XZ, normal -Y, u=X, v=Z), `right` (YZ, u=Y, v=Z), or a planar \
                 face's name, such as Boss-Extrude1 · End cap (its u and v are listed by `feature`)",
            ),
        ),
        ("offset", optional(number("Signed distance along the plane or face normal, mm; default 0"))),
        ("shapes", non_empty_array(shape_schema(), "The closed shapes")),
    ]
}

/// Parameters for analytic sketch geometry and editing tools.
pub fn sketch_geometry_params() -> Vec<(&'static str, Value)> {
    vec![
        ("plane", string("top, front, right, or a planar face name")),
        ("offset", optional(number("Signed distance along the plane or face normal, mm; default 0"))),
        (
            "operations",
            non_empty_array(
                crate::sketch_tools::operation_schema(),
                "Sketch tools in order, using u/v plane coordinates in mm. Entity ids start at 1; operations return independent copies. Offset chains use selection walking order. Trim/extend discard target relations.",
            ),
        ),
    ]
}

/// The `extrude` verb's parameters.
pub fn extrude_params() -> Vec<(&'static str, Value)> {
    let mut params = vec![
        sketch_param(),
        ("depth", number("Depth, mm, greater than 0")),
        ("flip", boolean("true extrudes against the sketch normal")),
    ];
    params.extend(up_to_params());
    params.push(("merge", optional(boolean("false keeps the result as a separate body; default true joins the part"))));
    params
}

/// The `set_material` verb's parameters.
pub fn set_material_params() -> Vec<(&'static str, Value)> {
    vec![
        (
            "material",
            string("A material library's name or id, such as steel-aisi-4140, or any name with density_kg_m3"),
        ),
        (
            "density_kg_m3",
            optional(number("Density in kg/m³, for a material the library does not have; without it the library's")),
        ),
        ("body", optional(string("A body's name; without it the material is the whole part's"))),
    ]
}

/// The `revolve` verb's parameters.
pub fn revolve_params() -> Vec<(&'static str, Value)> {
    vec![
        sketch_param(),
        ("axis_origin", array(number("component"), "Point on the axis [x, y, z] in model millimetres")),
        ("axis_direction", array(number("component"), "Nonzero model-space axis direction [x, y, z]")),
        ("angle_deg", number("Angle in degrees, greater than 0 and at most 360")),
        ("cut", optional(boolean("true takes the turned shape out of the part; default false adds it"))),
        ("merge", optional(boolean("false keeps the result as a separate body; default true joins the part"))),
    ]
}

/// The `combine` verb's parameters.
pub fn combine_params() -> Vec<(&'static str, Value)> {
    vec![
        ("feature", optional(string("The name of a combine to change; leave out to add one"))),
        (
            "body",
            optional(string(
                "The body that becomes the result, by its name or the name of a feature in it. An edit keeps its body",
            )),
        ),
        ("with", string("The body to combine it with, by its name or the name of a feature in it")),
        ("operation", one_of(&["join", "cut", "common"], "What becomes of the two bodies")),
    ]
}

/// The `edit_revolve` verb's parameters.
pub fn edit_revolve_params() -> Vec<(&'static str, Value)> {
    vec![feature_param(), ("angle_deg", number("Angle in degrees, greater than 0 and at most 360"))]
}

fn sweep_segment_schema() -> Value {
    let corner = || optional(array(number("component"), "Turn axis where this piece doubles back along the last one"));
    let id = || optional(string("Saved identity: lowercase letters, digits, `_` and `-`"));
    any_of(vec![
        object(&[
            ("kind", constant("line")),
            ("id", id()),
            ("to", array(number("component"), "End [x, y, z], mm")),
            ("corner_axis", corner()),
        ]),
        object(&[
            ("kind", constant("helix")),
            ("id", id()),
            ("centre", array(number("component"), "Axis point [x, y, z] in the start plane")),
            ("axis", array(number("component"), "Axis direction")),
            ("angle", number("Total signed rotation in degrees")),
            ("rise", number("Total rise in mm")),
        ]),
        object(&[
            ("kind", constant("spline")),
            ("id", id()),
            ("degree", integer("Polynomial degree, greater than zero")),
            (
                "control_points",
                non_empty_array(
                    array(number("component"), "Point [x, y, z], mm"),
                    "Control points, including path start and end",
                ),
            ),
            ("weights", non_empty_array(number("Positive weight"), "One weight per control point")),
            ("knots", non_empty_array(number("Knot"), "Nondecreasing clamped knot vector")),
        ]),
        object(&[
            ("kind", constant("arc")),
            ("id", id()),
            ("centre", array(number("component"), "Centre [x, y, z], mm")),
            ("axis", array(number("component"), "Normal of the arc's plane; the arc turns counterclockwise about it")),
            ("turn", one_of(&["quarter", "half", "three_quarter"], "How far the arc turns")),
            ("corner_axis", corner()),
        ]),
    ])
}

fn sweep_path_params() -> Vec<(&'static str, Value)> {
    vec![
        ("start", array(number("component"), "Path start [x, y, z], mm")),
        ("end", optional(array(number("component"), "End of a one-line path [x, y, z], mm"))),
        (
            "segments",
            optional(non_empty_array(
                sweep_segment_schema(),
                "Lines and arcs, one fixed spline or one helix, instead of `end`",
            )),
        ),
        (
            "orientation",
            optional(one_of(
                &["fixed", "follow_path", "screw"],
                "Keep direction, turn with the path, or rotate about a helix axis",
            )),
        ),
        ("offset", optional(offset_schema())),
    ]
}

/// A sweep's guide and twist, for a proposal's summary.
fn turn_text(guide: bool, twist_deg: Option<f64>) -> String {
    let mut text = String::new();
    if guide {
        text.push_str(", with a guide");
    }
    if let Some(twist) = twist_deg.filter(|t| *t != 0.0) {
        text.push_str(&format!(", twisted {}°", fmt_mm(twist)));
    }
    text
}

fn sweep_turn_params() -> Vec<(&'static str, Value)> {
    vec![
        (
            "guide",
            optional(path_object(
                "Guide start [x, y, z]",
                "A guide path the profile keeps facing: one line, arc or spline that starts beside the profile. \
                 Needs a path of one line, arc or spline.",
            )),
        ),
        (
            "twist_deg",
            optional(number(
                "Signed rotation about the path in degrees, spread evenly along it. Needs a path of one line, arc or \
                 spline.",
            )),
        ),
    ]
}

/// The `sweep` verb's parameters.
pub fn sweep_params() -> Vec<(&'static str, Value)> {
    let mut params = vec![sketch_param()];
    params.extend(sweep_path_params());
    params.extend(sweep_turn_params());
    params
}

/// The `edit_sweep` verb's parameters.
pub fn edit_sweep_params() -> Vec<(&'static str, Value)> {
    let mut params = vec![feature_param()];
    params.extend(sweep_path_params());
    params.extend(sweep_turn_params());
    params.push(("clear_guide", optional(boolean("Remove the saved guide"))));
    params
}

fn loft_profiles_param() -> (&'static str, Value) {
    (
        "profiles",
        non_empty_array(
            string("Closed sketch name or full face label, such as Boss-Extrude1 · End cap"),
            "Two or more profiles in order",
        ),
    )
}

/// A path as a start and one end, or a chain of pieces. The verbs that take one appear in
/// the assistant's proposal schema, so the pieces stay flat there to keep within its
/// union limit; SweepSegment checks each kind.
fn path_object(start: &str, what: &str) -> Value {
    path_schema(start, what, false)
}

/// A split's or an imprint's path, which may be offset.
fn offset_path_object(start: &str, what: &str) -> Value {
    path_schema(start, what, true)
}

fn path_schema(start: &str, what: &str, offset: bool) -> Value {
    let point = || array(number("component"), "Point [x, y, z], mm");
    let piece = object(&[
        ("kind", one_of(&["line", "arc", "spline"], "Line to a point, circular turn or spline")),
        ("id", optional(string("Saved segment identity"))),
        ("to", optional(point())),
        ("centre", optional(point())),
        ("axis", optional(array(number("component"), "Normal of the arc's plane"))),
        ("turn", optional(one_of(&["quarter", "half", "three_quarter"], "Arc turn"))),
        ("degree", optional(integer("Spline degree"))),
        ("control_points", optional(non_empty_array(point(), "Spline control points including both ends"))),
        ("weights", optional(non_empty_array(number("Positive weight"), "One weight per control point"))),
        ("knots", optional(non_empty_array(number("Knot"), "Clamped knot vector"))),
    ]);
    let mut fields = vec![
        ("start", array(number("component"), start)),
        ("end", optional(array(number("component"), "End of a straight path"))),
        ("segments", optional(non_empty_array(piece, "Lines, arcs or a spline"))),
    ];
    if offset {
        fields.push(("offset", optional(offset_schema())));
    }
    described(object(&fields), what)
}

/// A path's offset: the path moved square to a plane normal by a signed distance.
fn offset_schema() -> Value {
    object(&[
        (
            "distance",
            number(
                "Signed distance, mm, more than 0.001 either way; positive moves the path to its right seen from the \
                 tip of direction",
            ),
        ),
        ("direction", xyz("Normal of the plane the offset is measured in; each point keeps its height along it")),
    ])
}

fn loft_rails_param() -> (&'static str, Value) {
    (
        "rails",
        optional(array(
            path_object("Guide start [x, y, z]", "One line, short arc or spline"),
            "Guides in profile order, each meeting every profile. An empty list clears the guides.",
        )),
    )
}

/// The `loft` verb's parameters.
pub fn loft_params() -> Vec<(&'static str, Value)> {
    vec![
        loft_profiles_param(),
        loft_rails_param(),
        ("shape", optional(one_of(&["ruled", "smooth"], "How the sides pass between profiles; defaults to ruled"))),
    ]
}

/// The `edit_loft` verb's parameters.
pub fn edit_loft_params() -> Vec<(&'static str, Value)> {
    vec![
        feature_param(),
        loft_profiles_param(),
        loft_rails_param(),
        ("shape", one_of(&["ruled", "smooth"], "How the sides pass between profiles")),
    ]
}

/// The `cut` verb's parameters.
pub fn cut_params() -> Vec<(&'static str, Value)> {
    let mut params = vec![
        sketch_param(),
        ("through_all", boolean("true cuts through the whole part; depth is then ignored")),
        ("depth", number("Depth, mm, greater than 0")),
        ("flip", boolean("true cuts along the sketch normal instead of into the face")),
    ];
    params.extend(up_to_params());
    params
}

fn up_to_params() -> [(&'static str, Value); 3] {
    [
        (
            "taper",
            optional(number(
                "Signed sharp taper in degrees for a blind depth or through all. Positive narrows the material.",
            )),
        ),
        ("up_to_next", optional(boolean("true stops at the first place the sweep crosses the part's boundary"))),
        ("up_to_face", optional(string("Stops at the first hit on this face, by name"))),
    ]
}

/// The `hole` verb's parameters.
pub fn hole_params() -> Vec<(&'static str, Value)> {
    vec![
        ("face", string("The planar face the holes start on, such as Boss-Extrude1 · End cap")),
        ("points", non_empty_array(point("A hole centre"), "Hole centres on the face")),
        ("diameter", optional(number("Diameter, mm, greater than 0; leave out with a thread to drill its tap drill"))),
        ("depth", optional(number("Depth, mm; leave out to drill through"))),
        ("tip_angle", optional(number("Drill-point angle of a blind hole, degrees, such as 118; leave out for flat"))),
        ("counterbore", optional(object(&[("diameter", number("Diameter, mm")), ("depth", number("Depth, mm"))]))),
        ("countersink", optional(countersink_param())),
        ("thread", optional(thread_param())),
    ]
}

fn thread_param() -> Value {
    object(&[
        ("size", number("ISO metric nominal diameter, mm: 6 for M6, from M1.6 to M64")),
        ("pitch", optional(number("Pitch, mm; leave out for the coarse pitch, such as 1 for M8x1 fine"))),
        ("class", optional(string("Tolerance class; leave out for 6H"))),
        ("length", optional(number("Thread depth from the face, mm; leave out to thread the whole wall"))),
    ])
}

fn countersink_param() -> Value {
    object(&[("diameter", number("Diameter at the face, mm")), ("angle", number("Full angle, degrees: 82, 90 or 100"))])
}

/// The `linear_pattern` verb's parameters.
pub fn linear_pattern_params() -> Vec<(&'static str, Value)> {
    vec![
        ("source", optional(string("Feature name to repeat; omit or use body to copy the whole body"))),
        ("direction", array(number("component"), "Direction [x, y, z]")),
        ("spacing", number("Distance between copies, mm, greater than 0")),
        ("count", number("Copies including the original, at least 2")),
        ("second_direction", optional(array(number("component"), "A grid's second direction [x, y, z]"))),
        ("second_spacing", optional(number("Distance between a grid's rows, mm, greater than 0"))),
        ("second_count", optional(number("Rows including the original's, at least 1"))),
        (
            "skip",
            optional(array(
                array(integer("index"), "[i, j]: i along the first direction, j along the second, from 0"),
                "Copies to leave out; the original [0, 0] stays",
            )),
        ),
    ]
}

/// The `circular_pattern` verb's parameters.
pub fn circular_pattern_params() -> Vec<(&'static str, Value)> {
    vec![
        ("source", optional(string("Feature name to repeat; omit or use body to copy the whole body"))),
        ("axis_origin", point("A point on the axis")),
        ("axis_direction", array(number("component"), "Axis direction [x, y, z]")),
        ("count", number("Copies including the original, at least 2")),
        ("angle", number("Angle between copies, degrees")),
    ]
}

/// The `reference_plane` verb's parameters.
pub fn reference_plane_params() -> Vec<(&'static str, Value)> {
    vec![
        ("plane", string("Origin plane, reusable plane name, or planar face name")),
        ("offset", number("Signed distance along the source normal, in millimetres")),
    ]
}

/// The `edit_reference_plane` verb's parameters.
pub fn edit_reference_plane_params() -> Vec<(&'static str, Value)> {
    let mut params = vec![("feature", string("Reference plane feature name"))];
    params.extend(reference_plane_params());
    params
}

/// The `slot` verb's parameters.
pub fn slot_params() -> Vec<(&'static str, Value)> {
    vec![
        ("plane", string("`top`, `front`, `right`, a reusable plane name, or a planar face's name")),
        ("start", array(number("coordinate"), "The run's start centre [x, y] in the plane's sketch frame, mm")),
        ("end", array(number("coordinate"), "The run's end centre [x, y] in the plane's sketch frame, mm")),
        ("width", number("Width across the run, mm, greater than 0")),
        (
            "kind",
            optional(string(
                "mounting_slot (round ends, flat floor; the default), recess (square ends, flat floor), \
                 rounded_u or half_round (square ends, shaped floor)",
            )),
        ),
        ("depth", optional(number("Depth from the plane, mm; omit to cut through a mounting slot or recess"))),
        ("radius", optional(number("The floor rounds' radius of a rounded_u slot, mm"))),
        ("flip", optional(boolean("true cuts along the plane's normal instead of against it"))),
    ]
}

/// The `mirror` verb's parameters.
pub fn mirror_params() -> Vec<(&'static str, Value)> {
    vec![
        ("plane", string("`top`, `front`, `right`, a reusable plane name, or a planar face's name")),
        ("keep_original", boolean("true unites the reflection with the original")),
        ("features", optional(mirror_features_param("does the same"))),
    ]
}

fn mirror_features_param(left_out: &str) -> Value {
    array(
        string("A feature's tree name, such as Hole1"),
        &format!(
            "Bosses, cuts, holes, chamfers or rounds to mirror, which needs keep_original true; empty mirrors the \
             whole body, left out {left_out}"
        ),
    )
}

/// The `lattice` verb's parameters.
pub fn lattice_params() -> Vec<(&'static str, Value)> {
    vec![
        ("cell", json!({"type":"string", "enum":["cubic", "body_centred", "face_centred", "octet"]})),
        ("cell_size", number("Cell size in millimetres")),
        ("radius", number("Density as beam radius in millimetres")),
        ("accuracy", number("Export accuracy in millimetres")),
        ("min_detail", number("Minimum preserved detail in millimetres")),
    ]
}

/// The `edit_lattice` verb's parameters.
pub fn edit_lattice_params() -> Vec<(&'static str, Value)> {
    let mut params = vec![feature_param()];
    params.extend(lattice_params().into_iter().map(|(key, value)| (key, optional(value))));
    params
}

/// The `gyroid` verb's parameters.
pub fn gyroid_params() -> Vec<(&'static str, Value)> {
    vec![
        ("kind", constant("network")),
        ("period", number("Length of one period in millimetres")),
        ("level", number("Constant dimensionless level of the gyroid function, which may be zero or negative")),
        ("accuracy", number("Export accuracy in millimetres")),
        ("min_detail", number("Minimum preserved detail in millimetres")),
    ]
}

/// The `grade_field` verb's parameters.
pub fn grade_field_params() -> Vec<(&'static str, Value)> {
    vec![
        ("feature", string("The lattice or gyroid's tree name, such as Lattice1")),
        ("axis", json!({"type": "string", "enum": ["x", "y", "z"], "description": "The part axis it changes along"})),
        ("from", number("Part coordinate on the axis where the value is start, in millimetres")),
        ("to", number("Part coordinate on the axis where the value is end, in millimetres; not from")),
        ("start", number("The value at from and before it: beam radius in millimetres, or the dimensionless level")),
        ("end", number("The value at to and beyond it: beam radius in millimetres, or the dimensionless level")),
    ]
}

/// The `edit_gyroid` verb's parameters.
pub fn edit_gyroid_params() -> Vec<(&'static str, Value)> {
    let mut params = vec![feature_param()];
    params.extend(
        gyroid_params().into_iter().filter(|(key, _)| *key != "kind").map(|(key, value)| (key, optional(value))),
    );
    params
}

fn shape_target() -> (&'static str, Value) {
    ("feature", optional(string("Name of the feature to edit. Omit to add a new feature.")))
}

fn xyz(label: &str) -> Value {
    array(number("component"), label)
}

/// Parameters for a plane split.
pub fn split_params() -> Vec<(&'static str, Value)> {
    vec![
        shape_target(),
        ("point", optional(xyz("Point on the plane in mm; give it with normal, or give path and direction"))),
        ("normal", optional(xyz("Plane normal"))),
        (
            "keep_above",
            boolean("Keep the side the normal points to; for a path, its direction crossed with the sweep direction"),
        ),
        (
            "path",
            optional(offset_path_object("Path start [x, y, z]", "The path, or its offset, whose sheet cuts the body")),
        ),
        ("direction", optional(xyz("The direction the path sweeps along, both ways"))),
    ]
}

/// Parameters for an imprint by a body or a path.
pub fn imprint_params() -> Vec<(&'static str, Value)> {
    vec![
        shape_target(),
        ("tool_body", optional(integer("Stable body key of the imprint tool; or give a path"))),
        (
            "path",
            optional(offset_path_object(
                "Path start [x, y, z]",
                "Curves lying on the body's faces, or projected along direction; or their offset",
            )),
        ),
        ("direction", optional(xyz("Project the path along this direction, both ways"))),
        (
            "faces",
            optional(array(
                string("Full face label"),
                "Faces the projection divides; every face it meets when empty. An edit that leaves them out keeps its faces",
            )),
        ),
    ]
}

/// Parameters for a wrap.
pub fn wrap_params() -> Vec<(&'static str, Value)> {
    vec![
        shape_target(),
        sketch_param(),
        (
            "face",
            optional(string(
                "Full face label of a flat face, or of a whole round face, of the active body; an edit that \
                 leaves it out keeps the face it has",
            )),
        ),
        (
            "mode",
            optional(one_of(
                &["emboss", "deboss", "scribe"],
                "Raise it, sink it or draw it on the face; emboss by default",
            )),
        ),
        ("height", optional(number("How far an emboss rises or a deboss sinks, in mm; a scribe has none"))),
    ]
}

/// Parameters for a fill of a path or a face.
pub fn fill_params() -> Vec<(&'static str, Value)> {
    vec![
        shape_target(),
        (
            "path",
            optional(path_object(
                "Path start [x, y, z]",
                "Three or more lines and quarter-turn arcs that end at the start; the fill is a body of its own",
            )),
        ),
        ("face", optional(string("Full face label of the active body's face to fill again; or give a path"))),
    ]
}

/// Parameters for a surface extension.
pub fn extend_surface_params() -> Vec<(&'static str, Value)> {
    vec![
        shape_target(),
        ("along_v", boolean("Extend V instead of U")),
        ("target", number("Boundary parameter outside the current range")),
    ]
}

/// Parameters for a bend.
pub fn bend_params() -> Vec<(&'static str, Value)> {
    vec![
        shape_target(),
        ("point", xyz("Axis point in mm")),
        ("axis", xyz("Axis direction")),
        ("toward", xyz("Direction perpendicular to the axis")),
        ("radius", number("Neutral radius in mm")),
    ]
}

/// Parameters for a twist.
pub fn twist_params() -> Vec<(&'static str, Value)> {
    vec![
        shape_target(),
        ("point", xyz("Axis point in mm")),
        ("axis", xyz("Axis direction")),
        ("angle", number("Signed angle in degrees")),
        ("length", number("Reference length in mm")),
    ]
}

/// The signed distance for a solid or surface offset.
pub fn offset_params() -> Vec<(&'static str, Value)> {
    vec![("distance", number("Signed offset in mm, nonzero; positive grows, negative shrinks"))]
}
pub fn edit_offset_params() -> Vec<(&'static str, Value)> {
    let mut params = vec![feature_param()];
    params.extend(offset_params());
    params
}
fn thickness_schema() -> Value {
    let linear = object(&[
        ("axis", one_of(&["x", "y", "z"], "Part axis")),
        ("from", number("Start coordinate in mm")),
        ("to", number("End coordinate in mm")),
        ("start", number("Positive thickness at the start in mm")),
        ("end", number("Positive thickness at the end in mm")),
    ]);
    any_of(vec![number("Positive thickness in mm"), object(&[("linear", linear)])])
}

pub fn thicken_params() -> Vec<(&'static str, Value)> {
    vec![
        // The model refuses empty selections so the command journal records the refusal.
        ("faces", array(string("Face name"), "Select at least one face")),
        ("thickness", thickness_schema()),
        ("side", string("front or back")),
    ]
}
pub fn edit_thicken_params() -> Vec<(&'static str, Value)> {
    let mut params = vec![feature_param()];
    params.extend(thicken_params().into_iter().filter(|(key, _)| *key != "faces"));
    params
}

/// The `shell` verb's parameters.
pub fn shell_params() -> Vec<(&'static str, Value)> {
    vec![
        ("open_faces", array(string("A face name"), "Faces left open; empty for a closed shell")),
        ("all_faces", optional(boolean("true opens every face, which leaves nothing; open_faces must then be empty"))),
        ("thickness", thickness_schema()),
    ]
}

/// The `edit_shell` verb's parameters.
pub fn edit_shell_params() -> Vec<(&'static str, Value)> {
    vec![feature_param(), ("thickness", thickness_schema())]
}

/// The `draft` verb's parameters.
pub fn draft_params() -> Vec<(&'static str, Value)> {
    vec![
        ("faces", non_empty_array(string("A face name"), "The faces to tilt")),
        (
            "neutral",
            string("The neutral plane: `top`, `front`, `right`, a reusable plane name, or a planar face's name"),
        ),
        (
            "pull",
            optional(string(
                "The pull direction: `x`, `y` or `z` for an origin axis, a straight or circular edge's name, or a \
                 planar face's name for its normal; leave out to pull along the neutral plane's normal",
            )),
        ),
        ("angle", number("Draft angle, degrees, between -90 and 90")),
        ("reverse", boolean("true pulls against the pull direction")),
    ]
}

/// The `edit_hole` verb's parameters.
pub fn edit_hole_params() -> Vec<(&'static str, Value)> {
    vec![
        feature_param(),
        (
            "diameter",
            optional(number("Diameter, mm, greater than 0; leave out to keep it or drill a new thread's tap drill")),
        ),
        ("depth", optional(number("Depth, mm; leave out to drill through"))),
        ("countersink", optional(countersink_param())),
        ("thread", optional(thread_param())),
        ("plain", optional(boolean("true takes the thread out"))),
    ]
}

/// The `edit_pattern` verb's parameters.
pub fn edit_pattern_params() -> Vec<(&'static str, Value)> {
    vec![
        ("source", optional(string("Feature name to repeat; body copies the whole body; omit to retain"))),
        feature_param(),
        ("count", number("Copies including the original, at least 2")),
        ("step", number("Spacing in mm for a linear pattern, angle in degrees for a circular one")),
        ("second_direction", optional(array(number("component"), "A grid's second direction [x, y, z]"))),
        ("second_spacing", optional(number("Distance between a grid's rows, mm, greater than 0"))),
        ("second_count", optional(number("Rows including the original's, at least 1"))),
        (
            "skip",
            optional(array(
                array(integer("index"), "[i, j]: i along the first direction, j along the second, from 0"),
                "Copies to leave out; the original [0, 0] stays",
            )),
        ),
    ]
}

/// The `edit_mirror` verb's parameters.
pub fn edit_mirror_params() -> Vec<(&'static str, Value)> {
    vec![
        feature_param(),
        ("keep_original", boolean("true unites the reflection with the original")),
        ("features", optional(mirror_features_param("keeps the mirror's choice"))),
    ]
}

/// The `edit_draft` verb's parameters.
pub fn edit_draft_params() -> Vec<(&'static str, Value)> {
    vec![
        feature_param(),
        ("angle", number("Draft angle, degrees")),
        (
            "pull",
            optional(string(
                "New pull direction as `draft` takes it, or `neutral` for the neutral plane's normal; leave out to keep it",
            )),
        ),
        ("reverse", optional(boolean("true pulls against the pull direction; leave out to keep it"))),
    ]
}

/// The `fillet` verb's parameters.
pub fn fillet_params() -> Vec<(&'static str, Value)> {
    vec![edges_param(), ("radius", number("Radius, mm, greater than 0"))]
}

/// The `chamfer` verb's parameters.
pub fn chamfer_params() -> Vec<(&'static str, Value)> {
    vec![
        edges_param(),
        ("distance", number("Distance, mm, greater than 0")),
        ("other_distance", optional(number("Second distance in mm; omit for equal distances"))),
    ]
}

/// The `edit_extrude` verb's parameters.
pub fn edit_extrude_params() -> Vec<(&'static str, Value)> {
    vec![
        feature_param(),
        ("depth", number("Depth, mm, greater than 0")),
        ("flip", boolean("true extrudes against the sketch normal")),
    ]
}

/// The `edit_cut` verb's parameters.
pub fn edit_cut_params() -> Vec<(&'static str, Value)> {
    vec![
        feature_param(),
        ("through_all", boolean("true cuts through the whole part")),
        ("depth", number("Depth, mm, greater than 0")),
        ("flip", boolean("true cuts along the sketch normal")),
    ]
}

/// The `edit_fillet` verb's parameters.
pub fn edit_fillet_params() -> Vec<(&'static str, Value)> {
    vec![feature_param(), ("radius", number("Radius, mm, greater than 0"))]
}

/// The `edit_chamfer` verb's parameters.
pub fn edit_chamfer_params() -> Vec<(&'static str, Value)> {
    vec![
        feature_param(),
        ("distance", number("Distance, mm, greater than 0")),
        ("other_distance", optional(number("Second distance in mm; omit for equal distances"))),
    ]
}

/// The `suppress` verb's parameters.
pub fn suppress_params() -> Vec<(&'static str, Value)> {
    vec![feature_param(), ("suppressed", boolean("true suppresses, false restores"))]
}

/// The `delete_feature` verb's parameters.
pub fn delete_feature_params() -> Vec<(&'static str, Value)> {
    vec![feature_param()]
}

/// The `rename` tool's parameters.
pub fn rename_params() -> Vec<(&'static str, Value)> {
    vec![feature_param(), ("name", string("The new tree name, not empty and not used by another feature"))]
}

/// The `rename_plane` tool's parameters.
pub fn rename_plane_params() -> Vec<(&'static str, Value)> {
    vec![("plane", string("top, front, right, or the plane's current name")), ("name", string("The new display name"))]
}

/// Parameters for a named value expression.
pub fn set_value_params() -> Vec<(&'static str, Value)> {
    vec![("name", string("Value identifier")), ("expression", string("Expression in document units"))]
}

/// Parameters for renaming a value.
pub fn rename_value_params() -> Vec<(&'static str, Value)> {
    vec![("name", string("Existing value name")), ("to", string("New identifier"))]
}

/// Parameters for binding a sketch dimension or extrusion depth.
pub fn drive_params() -> Vec<(&'static str, Value)> {
    vec![
        ("sketch", optional(string("Sketch name"))),
        ("dimension", optional(integer("Dimension number from 1"))),
        ("feature", optional(string("Extrude name"))),
        (
            "parameter",
            optional(string(
                "The size to drive: depth, or another size of the feature, such as radius, diameter or spacing",
            )),
        ),
        ("expression", string("Driver expression")),
    ]
}

/// The `edit_dimension` tool's parameters.
pub fn edit_dimension_params() -> Vec<(&'static str, Value)> {
    vec![
        ("sketch", string("The sketch's tree name")),
        ("dimension", integer("The dimension's number, from 1, as `feature` lists the sketch's dimensions")),
        (
            "value",
            number("The new value: mm for lengths, a diameter or radius as the dimension is, degrees for angles"),
        ),
    ]
}

/// The `save` and `open` tools' parameters.
pub fn part_path_params() -> Vec<(&'static str, Value)> {
    vec![("path", string("A part file path ending in .dwprt"))]
}

/// The `feature` tool's parameters.
pub fn feature_params() -> Vec<(&'static str, Value)> {
    vec![("name", string("The feature's tree name, such as Boss-Extrude1"))]
}

/// The `mass_properties` tool's parameters.
pub fn mass_params() -> Vec<(&'static str, Value)> {
    vec![("name", optional(string("The feature's tree name, such as Boss-Extrude1; leave out for the part's body")))]
}

/// The `measure` tool's parameters.
pub fn measure_params() -> Vec<(&'static str, Value)> {
    crate::measure::tools::pair_params()
}

/// The `propose` tool's parameters.
pub fn propose_params() -> Vec<(&'static str, Value)> {
    vec![
        ("summary", string("One line for the card's title, such as `Four Ø9 holes on 90 × 44`")),
        (
            "commands",
            non_empty_array(
                any_of(commands::verbs().map(line_schema).collect()),
                "Recipe lines, run in order. A sketch line followed by an extrude or cut line naming `previous` \
                 makes one feature from new geometry.",
            ),
        ),
    ]
}

/// The `apply` tool's parameters.
pub fn apply_params() -> Vec<(&'static str, Value)> {
    vec![("proposal_id", string("The id propose returned, such as P1"))]
}

/// The schema of one recipe line of a verb: its parameters tagged with `op`.
pub fn line_schema(verb: &CommandSpec) -> Value {
    let mut params = vec![("op", constant(verb.id))];
    params.extend((verb.params)());
    object(&params)
}

/// The largest length, in millimetres, an agent's command takes: a size, a depth, a radius
/// or a coordinate. The kernel meshes every result, and the time and memory it takes grow
/// with the size of the shape (about 0.3 GB and 7 s for a 10 m circle, 0.9 GB and 40 s for
/// a 100 m one, and several gigabytes for a 1,000 km one), so a size no part has is refused
/// by name before it reaches the kernel.
pub const MAX_LENGTH_MM: f64 = 100_000.0;

pub(crate) fn positive(what: &str, v: f64) -> Result<f64, String> {
    if !v.is_finite() || v <= 0.0 {
        return Err(format!("{what} must be greater than 0, got {v}"));
    }
    if v > MAX_LENGTH_MM {
        return Err(format!("{what} must be at most {MAX_LENGTH_MM} mm, got {v}"));
    }
    Ok(v)
}

fn shell_thickness(grade: soliddraft_model::FieldGrade) -> Result<soliddraft_model::FieldGrade, String> {
    for value in grade.endpoints() {
        positive("wall thickness", value)?;
    }
    Ok(grade)
}

fn feature_names(doc: &Document) -> String {
    let names: Vec<&str> = doc.features.iter().map(|f| f.name.as_str()).collect();
    if names.is_empty() { "nothing".into() } else { names.join(", ") }
}

/// A sketch's dimensions, in the order `feature` numbers them.
fn dimensions(sketch: &Sketch) -> impl Iterator<Item = &sketch::Constraint> {
    sketch.constraints.iter().filter(|c| c.is_dimension())
}

fn dimension_kind(c: &sketch::Constraint) -> &'static str {
    match c.geometry_kind() {
        ConstraintKind::Radius { diameter: true, .. } => "diameter",
        ConstraintKind::Radius { .. } => "radius",
        ConstraintKind::Angle { .. } => "angle",
        _ => "distance",
    }
}

/// The part file a `save` or `open` call names.
fn part_path(input: &Value) -> Result<std::path::PathBuf, String> {
    let path = std::path::PathBuf::from(input["path"].as_str().unwrap_or_default());
    if path.extension().is_none_or(|e| e != "dwprt") {
        return Err("the path must name a .dwprt part file".into());
    }
    Ok(path)
}

pub(crate) fn feature_by_name(doc: &Document, name: &str) -> Result<FeatureId, String> {
    doc.features
        .iter()
        .find(|f| f.name == name.trim())
        .map(|f| f.id)
        .ok_or_else(|| format!("no feature named `{name}` (the tree has: {})", feature_names(doc)))
}

/// Splits `Boss-Extrude1 · End cap` into the feature and the label.
fn split_name(name: &str) -> Option<(&str, &str)> {
    let (f, l) = ["·", "/", ":"].iter().find_map(|sep| name.split_once(sep))?;
    Some((f.trim(), l.trim()))
}

/// The faces that share a label, in the part's order. A cut across a face, or a line
/// imprinted on it, leaves several pieces with one label.
fn pieces<'d>(doc: &'d Document, feature: FeatureId, label: &'d str) -> impl Iterator<Item = FaceId> + 'd {
    doc.faces.iter().filter(move |f| f.feature == feature && f.label.eq_ignore_ascii_case(label)).map(|f| f.id)
}

/// The face of that name, as `name_of_face` or `name_of_piece` gives it. A label alone is its
/// first piece.
pub(crate) fn face_by_name(doc: &Document, name: &str) -> Option<FaceId> {
    let (feature, label) = split_name(name)?;
    let id = doc.features.iter().find(|f| f.name == feature)?.id;
    pieces(doc, id, label).next().or_else(|| {
        let (label, number) = label.strip_suffix(')')?.rsplit_once(" (")?;
        pieces(doc, id, label).nth(number.parse::<usize>().ok()?.checked_sub(1)?)
    })
}

/// Every face a name stands for: all the pieces of a face that is divided, or the piece whose
/// number the name gives.
pub(crate) fn faces_by_name(doc: &Document, name: &str) -> Vec<FaceId> {
    let of = split_name(name).and_then(|(feature, label)| Some((feature_by_name(doc, feature).ok()?, label)));
    let all: Vec<FaceId> = of.map(|(id, label)| pieces(doc, id, label).collect()).unwrap_or_default();
    if all.is_empty() { face_by_name(doc, name).into_iter().collect() } else { all }
}

pub(crate) fn edge_by_name(doc: &Document, name: &str) -> Option<soliddraft_kernel_api::EdgeId> {
    let (feature, label) = split_name(name)?;
    let id = doc.features.iter().find(|f| f.name == feature)?.id;
    doc.edges.iter().find(|e| e.feature == id && e.label.eq_ignore_ascii_case(label)).map(|e| e.id)
}

pub(crate) fn name_of_face(doc: &Document, face: FaceId) -> Option<String> {
    let nf = doc.named_face(face)?;
    Some(format!("{} · {}", doc.feature(nf.feature).map(|f| f.name.as_str()).unwrap_or("Body"), nf.label))
}

/// A script's name for a face: the second piece of a divided face is `End cap (2)`, so each
/// piece can be asked for. Everyone else reads the label all the pieces share.
pub(crate) fn name_of_piece(doc: &Document, face: FaceId) -> Option<String> {
    let name = name_of_face(doc, face)?;
    let nf = doc.named_face(face)?;
    Some(match pieces(doc, nf.feature, &nf.label).position(|id| id == face) {
        Some(piece) if piece > 0 => format!("{name} ({})", piece + 1),
        _ => name,
    })
}

pub(crate) fn name_of_edge(doc: &Document, edge: soliddraft_kernel_api::EdgeId) -> Option<String> {
    let ne = doc.named_edge(edge)?;
    Some(format!("{} · {}", doc.feature(ne.feature).map(|f| f.name.as_str()).unwrap_or("Body"), ne.label))
}

pub(crate) fn edge_ref(doc: &Document, name: &str) -> Result<EdgeRef, String> {
    let edge = edge_by_name(doc, name)
        .ok_or_else(|| format!("no edge named `{name}`; `feature` lists each feature's edges by name"))?;
    doc.edge_ref(edge).ok_or_else(|| match doc.model().edge_ref(edge) {
        Err(soliddraft_model::NamingError::NotUnique(..)) => {
            format!("`{name}` matches more than one edge or face, so pick the intended one again")
        }
        _ => format!("`{name}` cannot be referenced"),
    })
}

fn datum_by_name(doc: &Document, name: &str) -> Option<PlaneKind> {
    let key = name.trim().to_ascii_lowercase();
    let key = key.trim_end_matches(" plane");
    PlaneKind::ALL.into_iter().find(|p| {
        [doc.model().datum_name(p.to_model()), p.label()]
            .iter()
            .any(|label| label.to_ascii_lowercase().trim_end_matches(" plane") == key)
    })
}

pub(crate) fn sketch_plane(doc: &Document, plane: &str, offset: f64) -> Result<SketchPlane, String> {
    if !offset.is_finite() || offset.abs() > MAX_LENGTH_MM {
        return Err(format!("plane offset must be finite and within {MAX_LENGTH_MM} mm of zero"));
    }
    if let Some(plane) = datum_by_name(doc, plane) {
        return Ok(SketchPlane::Reference { plane, offset });
    }
    if let Some(f) = doc.features.iter().find(|f| f.name == plane && f.kind.is_plane()) {
        return Ok(SketchPlane::Feature { feature: f.id, offset });
    }
    let face = face_by_name(doc, plane).ok_or_else(|| {
        format!("`{plane}` is not an origin plane, reusable plane or planar face; `feature` lists their names")
    })?;
    let face = doc.face_ref(face).ok_or_else(|| format!("`{plane}` is not planar, so it cannot carry a sketch"))?;
    Ok(if offset == 0.0 { SketchPlane::Face { face } } else { SketchPlane::FaceOffset { face, offset } })
}

/// Any face by name, as a persistent reference.
pub(crate) fn face_ref_by_name(doc: &Document, name: &str) -> Result<crate::document::FaceRef, String> {
    let face = face_by_name(doc, name)
        .ok_or_else(|| format!("no face named `{name}`; `feature` lists each feature's faces"))?;
    doc.any_face_ref(face).ok_or_else(|| format!("`{name}` cannot be referenced"))
}

/// A face by name, with every piece a later feature splits it into, as a projected
/// imprint takes its faces.
fn face_pieces_ref_by_name(doc: &Document, name: &str) -> Result<crate::document::FaceRef, String> {
    let face = face_by_name(doc, name)
        .ok_or_else(|| format!("no face named `{name}`; `feature` lists each feature's faces"))?;
    doc.face_pieces_ref(face).ok_or_else(|| format!("`{name}` cannot be referenced"))
}

/// A reference plane or a planar face, by name.
fn plane_ref(doc: &Document, plane: &str) -> Result<PlaneRef, String> {
    Ok(match sketch_plane(doc, plane, 0.0)? {
        SketchPlane::Feature { feature, .. } => {
            PlaneRef::Feature { feature: soliddraft_model::FeatureId(feature as u32) }
        }
        SketchPlane::Reference { plane, offset } => PlaneRef::Datum {
            datum: match plane {
                PlaneKind::Top => DatumPlane::Top,
                PlaneKind::Front => DatumPlane::Front,
                PlaneKind::Right => DatumPlane::Right,
            },
            offset,
        },
        SketchPlane::Face { face } | SketchPlane::FaceOffset { face, .. } => PlaneRef::Face { face },
        SketchPlane::Context { .. } => return Err(format!("`{plane}` is a face of another component")),
    })
}

/// A draft's pull direction by name: an origin axis, an edge, or a planar face. `neutral`
/// is the neutral plane's normal, which a draft stores as no direction.
fn pull_ref(doc: &Document, name: &str) -> Result<Option<soliddraft_model::PullRef>, String> {
    let key = name.trim().to_ascii_lowercase();
    let axis = match key.trim_end_matches(" axis") {
        "neutral" => return Ok(None),
        "x" => Some(soliddraft_model::DatumAxis::X),
        "y" => Some(soliddraft_model::DatumAxis::Y),
        "z" => Some(soliddraft_model::DatumAxis::Z),
        _ => None,
    };
    if let Some(axis) = axis {
        return Ok(Some(soliddraft_model::PullRef::Axis { axis }));
    }
    if edge_by_name(doc, name).is_some() {
        return Ok(Some(soliddraft_model::PullRef::Edge { edge: edge_ref(doc, name)? }));
    }
    let face = face_by_name(doc, name).ok_or_else(|| {
        format!("`{name}` is not `x`, `y`, `z`, an edge or a planar face; `feature` lists edges and faces by name")
    })?;
    let face = doc.face_ref(face).ok_or_else(|| format!("`{name}` is not planar, so it has no single normal"))?;
    Ok(Some(soliddraft_model::PullRef::Face { face }))
}

/// The end of an extrude or cut line.
fn end_of(doc: &Document, up_to_next: bool, up_to_face: &Option<String>) -> Result<Option<EndKind>, String> {
    match (up_to_next, up_to_face) {
        (true, Some(_)) => Err("choose up_to_next or up_to_face, not both".into()),
        (true, None) => Ok(Some(EndKind::UpToNext)),
        (false, Some(face)) => Ok(Some(EndKind::UpToFace(Some(face_ref_by_name(doc, face)?)))),
        (false, None) => Ok(None),
    }
}

fn vec3_of(p: Point, what: &str) -> Result<soliddraft_kernel_api::Vec3, String> {
    let v = soliddraft_kernel_api::Vec3::new(p[0], p[1], p[2]);
    if !v.is_finite() || v.normalized().is_none() {
        return Err(format!("{what} must be a finite, non-zero vector"));
    }
    Ok(v)
}

/// Projects a world point into the plane's (u, v) frame. Points more than half a
/// millimetre off the plane are refused: they mean the plane or the point is wrong.
pub(crate) fn to_plane(plane: &Plane, p: OnPlane, what: &str) -> Result<P2, String> {
    let p = match p {
        OnPlane::World(p) => p,
        OnPlane::Own([u, v]) if !(u.is_finite() && v.is_finite()) => {
            return Err(format!("{what} is not a finite point"));
        }
        OnPlane::Own([u, v]) if u.abs().max(v.abs()) > MAX_LENGTH_MM => {
            return Err(format!("{what} must lie within {MAX_LENGTH_MM} mm of the plane's origin"));
        }
        OnPlane::Own([u, v]) => return Ok(P2::new(u, v)),
    };
    let w = soliddraft_kernel_api::Vec3::new(p[0], p[1], p[2]);
    if !w.is_finite() {
        return Err(format!("{what} is not a finite point"));
    }
    if p.iter().any(|c| c.abs() > MAX_LENGTH_MM) {
        return Err(format!("{what} must lie within {MAX_LENGTH_MM} mm of the origin on every axis"));
    }
    let d = w - plane.origin;
    let off = d.dot(plane.normal);
    if off.abs() > 0.5 {
        return Err(format!(
            "{what} [{}, {}, {}] is {} mm off the sketch plane; give points on the plane",
            fmt_mm(p[0]),
            fmt_mm(p[1]),
            fmt_mm(p[2]),
            fmt_mm(off)
        ));
    }
    Ok(P2::new(d.dot(plane.x_dir), d.dot(plane.y_dir())))
}

/// Draws a shape into a sketch with the relations and dimensions the sketcher would give it.
fn draw(sketch: &mut Sketch, plane: &Plane, shape: &Shape, n: usize) -> Result<(), String> {
    let what = |part: &str| format!("shape {n} {part}");
    let coincident = |s: &mut Sketch, a: PointRef, b: PointRef| {
        s.constrain(ConstraintKind::Coincident { a, b });
    };
    match *shape {
        Shape::Rectangle { center, width, height } => {
            let c = to_plane(plane, center, &what("centre"))?;
            let (width, height) = (positive("width", width)?, positive("height", height)?);
            sketch.rectangle(c, width, height).map_err(|e| format!("{}: {e}", what("rectangle")))?;
        }
        Shape::Circle { center, diameter } => {
            let c = to_plane(plane, center, &what("centre"))?;
            let diameter = positive("diameter", diameter)?;
            sketch.circle_at(c, diameter).map_err(|e| format!("{}: {e}", what("circle")))?;
        }
        Shape::Slot { start, end, width } => {
            let c0 = to_plane(plane, start, &what("start"))?;
            let c1 = to_plane(plane, end, &what("end"))?;
            let r = positive("width", width)? / 2.0;
            let d = c1 - c0;
            if d.len() < 1e-6 {
                return Err(format!("{}: the two centres are the same point", what("slot")));
            }
            if d.v.abs() < 1e-9 {
                // Along u: the sketch crate's slot, fully defined.
                sketch.slot(c0.mid(c1), d.len() + width, width).map_err(|e| format!("{}: {e}", what("slot")))?;
                return Ok(());
            }
            let n = d.normalized().perp();
            let top = sketch.add(EntityKind::Line { a: c0 + n.scale(r), b: c1 + n.scale(r) }, false);
            let right = sketch.add(EntityKind::Arc { center: c1, start: c1 - n.scale(r), end: c1 + n.scale(r) }, false);
            let bottom = sketch.add(EntityKind::Line { a: c1 - n.scale(r), b: c0 - n.scale(r) }, false);
            let left = sketch.add(EntityKind::Arc { center: c0, start: c0 + n.scale(r), end: c0 - n.scale(r) }, false);
            let axis = sketch.add(EntityKind::Line { a: c0, b: c1 }, true);
            for (a, b) in [
                (PointRef::new(top, 1), PointRef::new(right, 2)),
                (PointRef::new(right, 1), PointRef::new(bottom, 0)),
                (PointRef::new(bottom, 1), PointRef::new(left, 2)),
                (PointRef::new(left, 1), PointRef::new(top, 0)),
                (PointRef::new(axis, 0), PointRef::new(left, 0)),
                (PointRef::new(axis, 1), PointRef::new(right, 0)),
            ] {
                coincident(sketch, a, b);
            }
            for (a, b) in [(top, right), (bottom, right), (top, left), (bottom, left)] {
                sketch.constrain(ConstraintKind::Tangent { a, b });
            }
            sketch.constrain(ConstraintKind::Equal { a: left, b: right });
            sketch.constrain(ConstraintKind::Radius {
                entity: right,
                value: width,
                diameter: true,
                label: c1 + n.scale(r + 6.0),
            });
            sketch.constrain(ConstraintKind::Distance {
                a: PointRef::new(axis, 0),
                b: PointRef::new(axis, 1),
                kind: sketch::DistanceKind::Aligned,
                value: d.len(),
                label: c0.mid(c1) - n.scale(r + 8.0),
            });
        }
    }
    Ok(())
}

/// What a run of lines has made so far.
#[derive(Clone, Debug, Default)]
pub(crate) struct Run {
    last_sketch: Option<FeatureId>,
    pub(crate) made: Vec<FeatureId>,
}

impl Run {
    /// A run that goes on from the part as it is: `previous` is its last sketch.
    pub(crate) fn after(doc: &Document) -> Self {
        let last_sketch = doc.features.iter().rev().find(|f| f.is_sketch()).map(|f| f.id);
        Self { last_sketch, made: Vec::new() }
    }

    fn sketch(&self, doc: &Document, name: &str) -> Result<FeatureId, String> {
        let id = if name.trim().eq_ignore_ascii_case("previous") {
            self.last_sketch
                .ok_or("`previous` names the sketch an earlier line of this proposal made, and there is none")?
        } else {
            feature_by_name(doc, name)?
        };
        match doc.feature(id) {
            Some(f) if f.is_sketch() => Ok(id),
            Some(f) => Err(format!("{} is not a sketch", f.name)),
            None => Err("the sketch no longer exists".into()),
        }
    }

    pub(crate) fn apply(&mut self, doc: &mut Document, cmd: Command) -> Result<Option<FeatureId>, String> {
        let made = doc.apply(cmd).map_err(refusal)?;
        if let Some(id) = made {
            self.made.push(id);
        }
        Ok(made)
    }
}

fn value_command(doc: &Document, name: &str, input: &Value) -> Result<Command, String> {
    match name {
        "set_value" => {
            let name = input["name"].as_str().ok_or("missing name")?.to_owned();
            let expression = input["expression"].as_str().ok_or("missing expression")?.to_owned();
            Ok(Command::SetValue { name, expression })
        }
        "rename_value" => {
            let name = input["name"].as_str().ok_or("missing name")?.to_owned();
            let to = input["to"].as_str().ok_or("missing to")?.to_owned();
            Ok(Command::RenameValue { name, to })
        }
        "drive" => {
            let expression = input["expression"].as_str().ok_or("missing expression")?.to_owned();
            let target = if let Some(sketch) = input["sketch"].as_str() {
                if input.get("feature").is_some() || input.get("parameter").is_some() {
                    return Err("choose a sketch or feature input".into());
                }
                let id = feature_by_name(doc, sketch)?;
                let Some(FeatureKind::Sketch(s)) = doc.feature(id).map(|f| &f.kind) else {
                    return Err("not a sketch".into());
                };
                let number = input["dimension"]
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .filter(|n| *n > 0)
                    .ok_or("dimension must be a positive index")?;
                let constraint =
                    dimensions(&s.sketch).nth(number - 1).map(|c| c.id).ok_or("dimension number is out of range")?;
                soliddraft_model::values::Input::Dimension {
                    feature: soliddraft_model::FeatureId(id as u32),
                    constraint,
                }
            } else {
                if input.get("dimension").is_some() || input.get("sketch").is_some() {
                    return Err("choose a sketch or feature input".into());
                }
                let feature = input["feature"].as_str().ok_or("missing feature")?;
                let id = soliddraft_model::FeatureId(feature_by_name(doc, feature)? as u32);
                let wanted = input["parameter"].as_str().ok_or("missing parameter")?;
                let sizes = doc.model().feature(id).map(soliddraft_model::params::parameters).unwrap_or_default();
                let key = |size: &soliddraft_model::params::Param| match size.input {
                    soliddraft_model::values::Input::Parameter { parameter, .. } => Some(parameter.key()),
                    soliddraft_model::values::Input::Depth { .. } => Some("depth".to_owned()),
                    soliddraft_model::values::Input::Dimension { .. } => None,
                };
                let found = sizes.iter().find(|size| key(size).as_deref() == Some(wanted));
                found.map(|size| size.input.clone()).ok_or_else(|| {
                    let keys: Vec<String> = sizes.iter().filter_map(key).collect();
                    match keys.as_slice() {
                        [] => format!("{feature} has no size to drive"),
                        keys => format!("{feature} has no `{wanted}`; it has {}", keys.join(", ")),
                    }
                })?
            };
            Ok(Command::Drive { input: target, expression })
        }
        _ => Err("unknown value command".into()),
    }
}

fn rename_command(doc: &Document, feature: &str, name: &str) -> Result<Command, String> {
    let id = feature_by_name(doc, feature)?;
    let name = name.trim().to_owned();
    if doc.features.iter().any(|f| f.name == name && f.id != id) {
        return Err(format!("a feature is already named `{name}`"));
    }
    Ok(Command::Rename { id, name })
}

/// Sets dimension `number` of a sketch, counted from 1 as `feature` lists them.
fn dimension_command(doc: &Document, name: &str, number: usize, value: f64) -> Result<Command, String> {
    let id = feature_by_name(doc, name)?;
    let Some(FeatureKind::Sketch(s)) = doc.feature(id).map(|f| &f.kind) else {
        return Err(format!("`{name}` is not a sketch"));
    };
    if !value.is_finite() {
        return Err("the value must be a finite number".into());
    }
    let mut sketch = s.sketch.clone();
    let target = dimensions(&sketch)
        .nth(number.wrapping_sub(1))
        .map(|c| c.id)
        .ok_or_else(|| format!("`{name}` has {} dimensions; number them from 1", dimensions(&sketch).count()))?;
    let constraint = sketch.constraint_mut(target).expect("listed by dimensions");
    if constraint.is_reference() {
        return Err("Reference dimensions are read-only".into());
    }
    // Lengths are sizes: the sketch would build -4 as 4 and keep showing -4.
    if !matches!(constraint.kind, ConstraintKind::Angle { .. }) && value <= 0.0 {
        return Err(format!("a length must be greater than 0, got {value}"));
    }
    constraint.set_value(value);
    Ok(Command::EditSketch { id, sketch })
}

/// A material from the library, or one of the caller's own with a name and a density.
fn material_for(
    name: &str,
    density: Option<f64>,
) -> Result<(soliddraft_materials::Material, Option<soliddraft_materials::Appearance>), String> {
    if let Some(density) = density {
        if name.is_empty() || !(density.is_finite() && density > 0.0) {
            return Err("a material of your own needs a name and a density above 0".into());
        }
        let id: String = name.to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { '-' }).collect();
        let mut material = soliddraft_materials::Material::new(format!("user-{id}-{density}"), name);
        material.category = "Custom".into();
        material.density_kg_m3 = Some(density);
        return Ok((material, None));
    }
    let catalog = crate::settings::material_catalog();
    let (_, found) = catalog
        .materials()
        .find(|(_, m)| m.id.0 == name || m.name.eq_ignore_ascii_case(name))
        .ok_or_else(|| format!("the material library has no `{name}`; give density_kg_m3 to use your own"))?;
    Ok((found.clone(), catalog.default_appearance_of(found).cloned()))
}

fn body_by_name(doc: &Document, name: &str) -> Result<u32, String> {
    body_among(doc, name, &doc.model().live_bodies())
}

fn body_among(doc: &Document, name: &str, bodies: &[(u32, soliddraft_kernel_api::BodyId)]) -> Result<u32, String> {
    let bodies: Vec<(u32, String)> = bodies.iter().map(|(key, _)| (*key, doc.body_name(*key))).collect();
    let names = || bodies.iter().map(|(_, name)| name.as_str()).collect::<Vec<_>>().join(", ");
    let is = |body: &str| body.eq_ignore_ascii_case(name.trim());
    // A body the user has renamed since still answers to the name a script knew it by.
    let shown = bodies.iter().find(|(_, body)| is(body));
    shown
        .or_else(|| bodies.iter().find(|(key, _)| is(&doc.plain_body_name(*key))))
        .map(|(key, _)| *key)
        .ok_or_else(|| format!("no body named `{name}`; the part has {}", names()))
}

/// A body a line names, by its own name or by the name of a feature in it: as the part is, or
/// as it stands just before a feature.
fn body_named(doc: &Document, name: &str, before: Option<FeatureId>) -> Result<u32, String> {
    let before = before.map(crate::document::model_id);
    let feature = feature_by_name(doc, name).ok();
    if let Some(key) = feature.and_then(|id| doc.model().body_of_feature(crate::document::model_id(id), before)) {
        return Ok(key);
    }
    match before {
        Some(before) => body_among(doc, name, &doc.model().bodies_before(before)),
        None => body_by_name(doc, name),
    }
}

/// The faces a saved path imprint divides, for an edit that leaves them out.
fn saved_imprint_faces(doc: &Document, feature: &Option<String>) -> Vec<crate::document::FaceRef> {
    let saved = feature.as_ref().and_then(|name| feature_by_name(doc, name).ok()).and_then(|id| doc.feature(id));
    match saved.map(|f| &f.kind) {
        Some(FeatureKind::Shape(ShapeEdit::ImprintPath { faces, .. })) => faces.clone(),
        _ => Vec::new(),
    }
}

fn shape_command(
    doc: &Document,
    feature: &Option<String>,
    edit: soliddraft_model::ShapeEdit,
) -> Result<Command, String> {
    let (op, label) = (edit.kind(), edit.label());
    let kind = FeatureKind::Shape(edit);
    let Some(feature) = feature else { return Ok(Command::AddFeature(kind)) };
    let id = feature_by_name(doc, feature)?;
    if !matches!(doc.feature(id).map(|f| &f.kind), Some(FeatureKind::Shape(saved)) if saved.kind() == op) {
        return Err(format!("Select a {label} feature to edit"));
    }
    Ok(Command::EditFeature { id, kind })
}

impl Line {
    /// Runs the line on `doc` through the command layer.
    pub(crate) fn run(&self, doc: &mut Document, run: &mut Run) -> Result<(), String> {
        // An active field is last: a CAD add is refused before any of its inputs are read.
        if self.adds_cad()
            && let Some(refusal) = doc.model().cad_after_field()
        {
            return Err(refusal.to_string());
        }
        match self {
            Line::AddConfiguration { .. } | Line::SetConfigurationValue { .. } | Line::ActivateConfiguration { .. } => {
                run.apply(doc, crate::grid::tools::command(self)?)?;
            }
            Line::SetValue { .. } | Line::RenameValue { .. } | Line::Drive { .. } => {
                let input = serde_json::to_value(self).map_err(|e| e.to_string())?;
                let command = value_command(doc, self.op(), &input)?;
                run.apply(doc, command)?;
            }
            Line::ReferencePlane { plane, offset } => {
                let source = sketch_plane(doc, plane, *offset)?.to_model();
                run.apply(doc, Command::AddFeature(FeatureKind::ReferencePlane(source)))?;
            }
            Line::EditReferencePlane { feature, plane, offset } => {
                let id = feature_by_name(doc, feature)?;
                if !matches!(doc.feature(id).map(|f| &f.kind), Some(FeatureKind::ReferencePlane(_))) {
                    return Err(format!("{feature} is not a reference plane"));
                }
                let source = sketch_plane(doc, plane, *offset)?.to_model();
                run.apply(doc, Command::EditFeature { id, kind: FeatureKind::ReferencePlane(source) })?;
            }
            Line::Sketch { plane, offset, shapes } => {
                if shapes.is_empty() {
                    return Err("a sketch needs at least one shape".into());
                }
                let at = sketch_plane(doc, plane, *offset)?;
                let id = run.apply(doc, Command::AddSketch { plane: at })?.ok_or("the sketch was not created")?;
                let plane = doc.feature(id).and_then(|f| f.plane).ok_or("the sketch plane did not resolve")?;
                let mut s = Sketch::new();
                for (i, shape) in shapes.iter().enumerate() {
                    draw(&mut s, &plane, shape, i + 1)?;
                }
                sketch::profile::profiles(&s, plane).map_err(|e| format!("the shapes do not make profiles: {e}"))?;
                run.apply(doc, Command::EditSketch { id, sketch: s })?;
                run.last_sketch = Some(id);
            }
            Line::SketchGeometry { plane, offset, operations } => {
                if operations.is_empty() {
                    return Err("a sketch needs at least one geometry operation".into());
                }
                let at = sketch_plane(doc, plane, *offset)?;
                let id = run.apply(doc, Command::AddSketch { plane: at })?.ok_or("the sketch was not created")?;
                let mut s = Sketch::new();
                for (i, operation) in operations.iter().enumerate() {
                    s.apply_operation(operation).map_err(|e| format!("sketch tool {}: {e}", i + 1))?;
                }
                run.apply(doc, Command::EditSketch { id, sketch: s })?;
                run.last_sketch = Some(id);
            }
            Line::Extrude { sketch, depth, flip, up_to_next, up_to_face, taper, merge } => {
                let end = end_of(doc, *up_to_next, up_to_face)?;
                let params = ExtrudeParams {
                    sketch: Some(run.sketch(doc, sketch)?),
                    depth: if end.is_some() { depth.clamp(1.0, MAX_LENGTH_MM) } else { positive("depth", *depth)? },
                    flip: *flip,
                    end: end.unwrap_or_default(),
                    choices: crate::document::ExtrudeChoices { taper: *taper, ..Default::default() },
                    merge: merge.unwrap_or(true),
                    ..Default::default()
                };
                run.apply(doc, Command::AddExtrude { params, via_assistant: false })?;
            }
            Line::Loft { profiles, shape, rails } | Line::EditLoft { profiles, shape, rails, .. } => {
                if profiles.len() < 2 {
                    return Err("Loft needs at least two profiles in order".into());
                }
                // The faces a saved loft was made on are gone from the part it joined, so an
                // edit that names one again keeps the loft's own reference.
                let saved_faces: Vec<_> = match self {
                    Line::EditLoft { feature, .. } => {
                        match doc.feature(feature_by_name(doc, feature)?).map(|f| &f.kind) {
                            Some(FeatureKind::Loft(saved)) => saved
                                .profiles
                                .iter()
                                .filter_map(|profile| match profile {
                                    soliddraft_model::LoftProfile::Face { face } => Some(face.clone()),
                                    soliddraft_model::LoftProfile::Sketch { .. } => None,
                                })
                                .collect(),
                            _ => return Err(format!("{feature} is not a loft")),
                        }
                    }
                    _ => Vec::new(),
                };
                let profiles = profiles
                    .iter()
                    .map(|name| {
                        if let Ok(id) = run.sketch(doc, name) {
                            return Ok(soliddraft_model::LoftProfile::Sketch {
                                feature: soliddraft_model::FeatureId(id as u32),
                            });
                        }
                        let kept = saved_faces.iter().find(|face| face.label.eq_ignore_ascii_case(name)).cloned();
                        kept.map_or_else(|| face_ref_by_name(doc, name), Ok)
                            .map(|face| soliddraft_model::LoftProfile::Face { face })
                    })
                    .collect::<Result<Vec<_>, String>>()?;
                let mut loft = soliddraft_model::LoftFeature {
                    profiles,
                    shape: *shape,
                    rails: rails.iter().flatten().map(LoftRail::path).collect::<Result<_, _>>()?,
                };
                let command = if let Line::EditLoft { feature, .. } = self {
                    let id = feature_by_name(doc, feature)?;
                    let Some(FeatureKind::Loft(saved)) = doc.feature(id).map(|f| &f.kind) else {
                        return Err(format!("{feature} is not a loft"));
                    };
                    if rails.is_none() {
                        loft.rails.clone_from(&saved.rails);
                    }
                    Command::EditFeature { id, kind: FeatureKind::Loft(loft) }
                } else {
                    Command::AddFeature(FeatureKind::Loft(loft))
                };
                run.apply(doc, command)?;
            }
            Line::Sweep(line) => {
                let mut s = soliddraft_model::SweepFeature::along(
                    soliddraft_model::FeatureId(run.sketch(doc, &line.sketch)? as u32),
                    line.input().path(None)?,
                );
                sweep_turn(&mut s, line.guide.as_ref(), false, line.twist_deg)?;
                run.apply(doc, Command::AddFeature(FeatureKind::Sweep(s)))?;
            }
            Line::Form(line) => {
                run.apply(doc, line.command()?)?;
            }
            Line::EditForm(line) => {
                let command = line.command(doc)?;
                run.apply(doc, command)?;
            }
            Line::EditSweep(line) => {
                let feature = &line.feature;
                let id = feature_by_name(doc, feature)?;
                let Some(FeatureKind::Sweep(mut s)) = doc.feature(id).map(|f| f.kind.clone()) else {
                    return Err(format!("{feature} is not a sweep"));
                };
                s.path = line.input().path(Some(&s.path))?;
                if line.guide.is_some() && line.clear_guide {
                    return Err("Give a new guide or clear_guide, not both".into());
                }
                sweep_turn(&mut s, line.guide.as_ref(), line.clear_guide, line.twist_deg)?;
                run.apply(doc, Command::EditFeature { id, kind: FeatureKind::Sweep(s) })?;
            }
            Line::Combine { feature, body, with, operation } => {
                let operation = operation.operation();
                let Some(name) = feature else {
                    let body = body.as_ref().ok_or("Give a combine the `body` that becomes the result")?;
                    let (target, tool) = (body_named(doc, body, None)?, body_named(doc, with, None)?);
                    let made = doc.combine(target, tool, operation)?;
                    run.made.extend(made);
                    return Ok(());
                };
                let id = feature_by_name(doc, name)?;
                if !matches!(doc.feature(id).map(|f| &f.kind), Some(FeatureKind::Combine { .. })) {
                    return Err(format!("{name} is not a combine"));
                }
                if body.is_some() {
                    return Err("A saved combine keeps its `body`; change `with` or `operation`".into());
                }
                let tool = body_named(doc, with, Some(id))?;
                doc.edit_combine(id, tool, operation)?;
            }
            Line::Thread(line) => {
                run.apply(doc, line.command(doc)?)?;
            }
            Line::Revolve { sketch, axis_origin, axis_direction, angle_deg, cut, merge } => {
                if axis_direction.iter().any(|v| !v.is_finite()) || axis_direction.iter().all(|v| *v == 0.0) {
                    return Err("axis direction must be finite and nonzero".into());
                }
                if axis_origin.iter().any(|v| !v.is_finite() || v.abs() > MAX_LENGTH_MM) {
                    return Err(format!("axis origin must lie within {MAX_LENGTH_MM} mm on each axis"));
                }
                if *cut && merge.is_some() {
                    return Err("A revolve that cuts takes from the part, so `merge` says nothing of it".into());
                }
                let r = soliddraft_model::RevolveFeature {
                    sketch: soliddraft_model::FeatureId(run.sketch(doc, sketch)? as u32),
                    axis_origin: *axis_origin,
                    axis_direction: *axis_direction,
                    angle_deg: *angle_deg,
                    operation: if *cut { soliddraft_model::ExtrudeOp::Cut } else { soliddraft_model::ExtrudeOp::Boss },
                };
                run.apply(doc, Command::AddRevolve { revolve: r, merge: merge.unwrap_or(true) })?;
            }
            Line::EditRevolve { feature, angle_deg } => {
                let id = feature_by_name(doc, feature)?;
                let Some(FeatureKind::Revolve(mut r)) = doc.feature(id).map(|f| f.kind.clone()) else {
                    return Err(format!("{feature} is not a revolve"));
                };
                r.angle_deg = *angle_deg;
                run.apply(doc, Command::EditFeature { id, kind: FeatureKind::Revolve(r) })?;
            }
            Line::Cut { sketch, through_all, depth, flip, up_to_next, up_to_face, taper } => {
                let end = end_of(doc, *up_to_next, up_to_face)?;
                let free = *through_all || end.is_some();
                let params = CutParams {
                    sketch: run.sketch(doc, sketch)?,
                    depth: if free { depth.clamp(1.0, MAX_LENGTH_MM) } else { positive("depth", *depth)? },
                    through_all: *through_all && end.is_none(),
                    flip: *flip,
                    up_to: end,
                    draft: None,
                    choices: crate::document::ExtrudeChoices { taper: *taper, ..Default::default() },
                };
                run.apply(doc, Command::AddCut { params })?;
            }
            Line::Hole { face, points, diameter, depth, tip_angle, counterbore, countersink, thread } => {
                let id = face_by_name(doc, face).ok_or_else(|| format!("no face named `{face}`"))?;
                let r =
                    doc.face_ref(id).ok_or_else(|| format!("`{face}` is not planar, so holes cannot start on it"))?;
                let plane = doc.face_plane(id).ok_or_else(|| format!("`{face}` has no plane"))?;
                let points = points
                    .iter()
                    .enumerate()
                    .map(|(i, p)| to_plane(&plane, *p, &format!("hole {}", i + 1)))
                    .collect::<Result<Vec<_>, _>>()?;
                let head = match (counterbore, countersink) {
                    (Some(_), Some(_)) => return Err("a hole has a counterbore or a countersink, not both".into()),
                    (Some(c), None) => Some(HoleHead::Counterbore {
                        diameter: positive("counterbore diameter", c.diameter)?,
                        depth: positive("counterbore depth", c.depth)?,
                    }),
                    (None, Some(c)) => Some(HoleHead::Countersink {
                        diameter: positive("countersink diameter", c.diameter)?,
                        angle_deg: positive("countersink angle", c.angle)?,
                    }),
                    (None, None) => None,
                };
                let thread = thread.as_ref().map(ThreadLine::thread).transpose()?;
                let diameter = match (diameter, &thread) {
                    (Some(d), _) => positive("diameter", *d)?,
                    (None, Some(thread)) => thread.tap_drill(),
                    (None, None) => return Err("a plain hole needs its diameter".into()),
                };
                let hole = soliddraft_model::HoleFeature {
                    face: r,
                    points,
                    diameter,
                    depth: match depth {
                        Some(d) => HoleDepth::Blind { depth: positive("depth", *d)? },
                        None => HoleDepth::Through,
                    },
                    tip: match tip_angle {
                        Some(a) => HoleTip::Cone { angle_deg: positive("tip angle", *a)? },
                        None => HoleTip::Flat,
                    },
                    head,
                    thread,
                    sketch: None,
                    wizard: None,
                    stages: Vec::new(),
                };
                if let Some(problem) = hole.thread_problem() {
                    return Err(problem);
                }
                run.apply(doc, Command::AddFeature(FeatureKind::Hole(hole)))?;
            }
            Line::LinearPattern { direction, spacing, count, source, grid } => {
                let layout = PatternSpec::Linear {
                    direction: vec3_of(*direction, "direction")?,
                    spacing: positive("spacing", *spacing)?,
                    count: *count,
                    second: grid.row()?,
                };
                run.apply(
                    doc,
                    Command::AddFeature(FeatureKind::Pattern(soliddraft_model::PatternFeature {
                        layout,
                        source: pattern_source(doc, source.as_deref())?,
                        skipped: grid.skip.clone().unwrap_or_default(),
                    })),
                )?;
            }
            Line::CircularPattern { axis_origin, axis_direction, count, angle, source } => {
                let layout = PatternSpec::Circular {
                    axis_origin: soliddraft_kernel_api::Vec3::new(axis_origin[0], axis_origin[1], axis_origin[2]),
                    axis_direction: vec3_of(*axis_direction, "axis direction")?,
                    count: *count,
                    angle: *angle,
                };
                run.apply(
                    doc,
                    Command::AddFeature(FeatureKind::Pattern(soliddraft_model::PatternFeature {
                        layout,
                        source: pattern_source(doc, source.as_deref())?,
                        skipped: Vec::new(),
                    })),
                )?;
            }
            Line::Mirror { plane, keep_original, features } => {
                let mirror = soliddraft_model::MirrorFeature {
                    plane: plane_ref(doc, plane)?,
                    keep_original: *keep_original,
                    sources: mirror_sources(doc, features)?,
                };
                added_beside(&mirror)?;
                run.apply(doc, Command::AddFeature(FeatureKind::Mirror(mirror)))?;
            }
            Line::Slot { plane, start, end, width, kind, depth, radius, flip } => {
                use soliddraft_model::slot::{SlotEnds, SlotFeature, SlotSection};
                let (section, ends) = match kind {
                    SlotKindLine::MountingSlot => (SlotSection::Flat, SlotEnds::Round),
                    SlotKindLine::Recess => (SlotSection::Flat, SlotEnds::Square),
                    SlotKindLine::RoundedU => (
                        SlotSection::RoundedU { radius: radius.ok_or("a rounded_u slot needs its floor radius")? },
                        SlotEnds::Square,
                    ),
                    SlotKindLine::HalfRound => (SlotSection::HalfRound, SlotEnds::Square),
                };
                let slot = SlotFeature {
                    plane: plane_ref(doc, plane)?,
                    start: soliddraft_model::sketch::P2::new(start[0], start[1]),
                    end: soliddraft_model::sketch::P2::new(end[0], end[1]),
                    width: positive("width", *width)?,
                    section,
                    ends,
                    depth: match depth {
                        Some(depth) => soliddraft_kernel_api::HoleDepth::Blind { depth: positive("depth", *depth)? },
                        None => soliddraft_kernel_api::HoleDepth::Through,
                    },
                    flip: *flip,
                };
                if let Some(problem) = slot.problem() {
                    return Err(problem);
                }
                run.apply(doc, Command::AddFeature(FeatureKind::Slot(slot)))?;
            }
            Line::BaseFlange(line) => {
                let flange = line.feature(run.sketch(doc, &line.sketch)?)?;
                run.apply(doc, Command::AddFeature(FeatureKind::BaseFlange(flange)))?;
            }
            Line::EdgeFlange(line) => {
                let flange = line.feature(doc)?;
                run.apply(doc, Command::AddFeature(FeatureKind::EdgeFlange(flange)))?;
            }
            Line::EditBaseFlange(line) => {
                let (id, kind) = line.edited(doc)?;
                run.apply(doc, Command::EditFeature { id, kind })?;
            }
            Line::EditEdgeFlange(line) => {
                let (id, kind) = line.edited(doc)?;
                run.apply(doc, Command::EditFeature { id, kind })?;
            }
            Line::PartingPlane(line) => drop(run.apply(doc, line.command(doc)?)?),
            Line::Rib(line) => drop(run.apply(doc, line.command(doc)?)?),
            Line::Boss(line) => drop(run.apply(doc, line.command(doc)?)?),
            Line::Lip(line) => drop(run.apply(doc, line.command(doc)?)?),
            Line::SnapHook(line) => drop(run.apply(doc, line.command(doc)?)?),
            Line::Lattice { cell, cell_size, radius, accuracy, min_detail } => {
                let lattice = soliddraft_model::LatticeFeature {
                    cell: Some(*cell),
                    cell_size_mm: Some(positive("cell size", *cell_size)?),
                    radius_mm: Some(positive("density", *radius)?.into()),
                    accuracy_mm: *accuracy,
                    min_detail_mm: *min_detail,
                    ..Default::default()
                };
                run.apply(doc, Command::AddFeature(FeatureKind::Lattice(lattice)))?;
            }
            Line::EditLattice { feature, cell, cell_size, radius, accuracy, min_detail } => {
                let id = feature_by_name(doc, feature)?;
                let Some(FeatureKind::Lattice(mut lattice)) = doc.feature(id).map(|f| f.kind.clone()) else {
                    return Err(format!("{feature} is not a lattice"));
                };
                if let Some(cell) = cell {
                    lattice.cell = Some(*cell);
                }
                if let Some(v) = cell_size {
                    lattice.cell_size_mm = Some(positive("cell size", *v)?);
                }
                if let Some(v) = radius {
                    lattice.radius_mm = Some(positive("density", *v)?.into());
                }
                if let Some(v) = accuracy {
                    lattice.accuracy_mm = *v;
                }
                if let Some(v) = min_detail {
                    lattice.min_detail_mm = *v;
                }
                run.apply(doc, Command::EditFeature { id, kind: FeatureKind::Lattice(lattice) })?;
            }
            Line::Gyroid { kind, period, level, accuracy, min_detail } => {
                let gyroid = soliddraft_model::GyroidFeature {
                    kind: *kind,
                    period_mm: positive("period", *period)?,
                    level: (*level).into(),
                    accuracy_mm: *accuracy,
                    min_detail_mm: *min_detail,
                    ..Default::default()
                };
                run.apply(doc, Command::AddFeature(FeatureKind::Gyroid(gyroid)))?;
            }
            Line::EditGyroid { feature, period, level, accuracy, min_detail } => {
                let id = feature_by_name(doc, feature)?;
                let Some(FeatureKind::Gyroid(mut gyroid)) = doc.feature(id).map(|f| f.kind.clone()) else {
                    return Err(format!("{feature} is not a gyroid"));
                };
                if let Some(v) = period {
                    gyroid.period_mm = positive("period", *v)?;
                }
                if let Some(v) = level {
                    gyroid.level = (*v).into();
                }
                if let Some(v) = accuracy {
                    gyroid.accuracy_mm = *v;
                }
                if let Some(v) = min_detail {
                    gyroid.min_detail_mm = *v;
                }
                run.apply(doc, Command::EditFeature { id, kind: FeatureKind::Gyroid(gyroid) })?;
            }
            Line::GradeField { feature, axis, from, to, start, end } => {
                let id = feature_by_name(doc, feature)?;
                let grade = soliddraft_kernel_api::Grade::Linear(soliddraft_kernel_api::LinearGrade {
                    axis: *axis,
                    from: *from,
                    to: *to,
                    start: *start,
                    end: *end,
                });
                let kind = match doc.feature(id).map(|f| f.kind.clone()) {
                    Some(FeatureKind::Lattice(lattice)) => {
                        FeatureKind::Lattice(soliddraft_model::LatticeFeature { radius_mm: Some(grade), ..lattice })
                    }
                    Some(FeatureKind::Gyroid(gyroid)) => {
                        FeatureKind::Gyroid(soliddraft_model::GyroidFeature { level: grade, ..gyroid })
                    }
                    _ => return Err(format!("{feature} is not a lattice or a gyroid")),
                };
                run.apply(doc, Command::EditFeature { id, kind })?;
            }
            Line::Split { feature, point, normal, keep_above, path, direction } => {
                let edit = match (point, normal, path, direction) {
                    (Some(point), Some(normal), None, None) => {
                        ShapeEdit::Split { point: *point, normal: *normal, keep_above: *keep_above }
                    }
                    (None, None, Some(path), Some(direction)) => {
                        ShapeEdit::SplitBySheet { path: path.path()?, direction: *direction, keep_above: *keep_above }
                    }
                    _ => return Err("Give a split a `point` and `normal`, or a `path` and `direction`".into()),
                };
                run.apply(doc, shape_command(doc, feature, edit)?)?;
            }
            Line::Imprint { feature, tool_body, path, direction, faces } => {
                let edit = match (tool_body, path) {
                    (Some(tool), None) if direction.is_none() && faces.is_none() => ShapeEdit::Imprint { tool: *tool },
                    (None, Some(path)) => {
                        // An edit that leaves the faces out keeps the ones it has.
                        let faces = match faces {
                            Some(names) => {
                                names.iter().map(|face| face_pieces_ref_by_name(doc, face)).collect::<Result<_, _>>()?
                            }
                            None => saved_imprint_faces(doc, feature),
                        };
                        if direction.is_none() && !faces.is_empty() {
                            return Err("Give a `direction` to project the path onto chosen faces".into());
                        }
                        ShapeEdit::ImprintPath { path: path.path()?, direction: *direction, faces }
                    }
                    _ => return Err("Give an imprint a `tool_body`, or a `path`".into()),
                };
                run.apply(doc, shape_command(doc, feature, edit)?)?;
            }
            Line::Wrap { feature, sketch, face, mode, height } => {
                let height = match (mode, height) {
                    (soliddraft_kernel_api::WrapMode::Scribe, None) => 0.0,
                    (soliddraft_kernel_api::WrapMode::Scribe, Some(_)) => {
                        return Err("A scribe has no `height`".into());
                    }
                    (_, Some(height)) => *height,
                    (_, None) => return Err("Give an emboss or a deboss a `height`".into()),
                };
                let saved = match feature {
                    None => None,
                    Some(name) => {
                        let id = feature_by_name(doc, name)?;
                        let Some(FeatureKind::Wrap(saved)) = doc.feature(id).map(|f| f.kind.clone()) else {
                            return Err(format!("{name} is not a wrap"));
                        };
                        Some((id, saved.face))
                    }
                };
                // An edit keeps its face unless given another. Once a wrap onto a round face
                // is built, the part is built within a tolerance and its faces cannot be
                // picked again, so the face's own name keeps it too.
                let kept = saved.as_ref().and_then(|(_, face)| face.clone());
                let face = match (face, kept) {
                    (None, Some(kept)) => kept,
                    (Some(label), Some(kept)) if &kept.label == label => kept,
                    (Some(label), _) => face_ref_by_name(doc, label)?,
                    (None, None) => return Err("Give a wrap the `face` to wrap onto".into()),
                };
                let wrap = soliddraft_model::WrapFeature {
                    sketch: soliddraft_model::FeatureId(run.sketch(doc, sketch)? as u32),
                    face: Some(face),
                    mode: *mode,
                    height,
                };
                let command = match saved {
                    None => Command::AddFeature(FeatureKind::Wrap(wrap)),
                    Some((id, _)) => Command::EditFeature { id, kind: FeatureKind::Wrap(wrap) },
                };
                run.apply(doc, command)?;
            }
            Line::Fill { feature, path, face } => {
                let edit = match (path, face) {
                    (Some(path), None) => ShapeEdit::Fill { path: path.path()? },
                    (None, Some(face)) => ShapeEdit::FillFace { face: Some(face_ref_by_name(doc, face)?) },
                    _ => return Err("Give a fill a closed `path`, or a `face`".into()),
                };
                // A filled path is a body of its own, so a fill keeps its kind.
                let saved =
                    feature.as_ref().and_then(|name| feature_by_name(doc, name).ok()).and_then(|id| doc.feature(id));
                if let Some(FeatureKind::Shape(saved @ (ShapeEdit::Fill { .. } | ShapeEdit::FillFace { .. }))) =
                    saved.map(|f| &f.kind)
                    && matches!(saved, ShapeEdit::Fill { .. }) != matches!(edit, ShapeEdit::Fill { .. })
                {
                    return Err(
                        "A fill keeps its kind: edit a filled path with a `path` and a filled face with a `face`"
                            .into(),
                    );
                }
                run.apply(doc, shape_command(doc, feature, edit)?)?;
            }
            Line::ExtendSurface { feature, along_v, target } => {
                run.apply(
                    doc,
                    shape_command(doc, feature, ShapeEdit::ExtendSurface { along_v: *along_v, target: *target })?,
                )?;
            }
            Line::Bend { feature, point, axis, toward, radius } => {
                run.apply(
                    doc,
                    shape_command(
                        doc,
                        feature,
                        ShapeEdit::Bend { point: *point, axis: *axis, toward: *toward, radius: *radius },
                    )?,
                )?;
            }
            Line::Twist { feature, point, axis, angle, length } => {
                run.apply(
                    doc,
                    shape_command(
                        doc,
                        feature,
                        ShapeEdit::Twist { point: *point, axis: *axis, angle: *angle, length: *length },
                    )?,
                )?;
            }
            Line::Offset { distance } => {
                run.apply(
                    doc,
                    Command::AddFeature(FeatureKind::Offset(soliddraft_model::OffsetFeature { distance: *distance })),
                )?;
            }
            Line::Thicken { faces, thickness, side } => {
                let faces = faces.iter().map(|name| face_ref_by_name(doc, name)).collect::<Result<Vec<_>, _>>()?;
                run.apply(
                    doc,
                    Command::AddFeature(FeatureKind::Thicken(soliddraft_model::ThickenFeature {
                        faces,
                        thickness: thickness.clone(),
                        side: *side,
                    })),
                )?;
            }
            Line::EditOffset { feature, distance } => {
                let id = feature_by_name(doc, feature)?;
                if !matches!(doc.feature(id).map(|f| &f.kind), Some(FeatureKind::Offset(_))) {
                    return Err(format!("{feature} is not an offset"));
                }
                run.apply(
                    doc,
                    Command::EditFeature {
                        id,
                        kind: FeatureKind::Offset(soliddraft_model::OffsetFeature { distance: *distance }),
                    },
                )?;
            }
            Line::EditThicken { feature, thickness, side } => {
                let id = feature_by_name(doc, feature)?;
                let Some(FeatureKind::Thicken(mut s)) = doc.feature(id).map(|f| f.kind.clone()) else {
                    return Err(format!("{feature} is not a thicken feature"));
                };
                s.thickness = thickness.clone();
                s.side = *side;
                run.apply(doc, Command::EditFeature { id, kind: FeatureKind::Thicken(s) })?;
            }
            Line::Shell { open_faces, all_faces, thickness } => {
                if *all_faces && !open_faces.is_empty() {
                    return Err("name faces in open_faces or set all_faces, not both".into());
                }
                let shell = soliddraft_model::ShellFeature {
                    open_faces: if *all_faces {
                        ShellOpenings::All
                    } else {
                        ShellOpenings::Faces(
                            open_faces.iter().map(|f| face_ref_by_name(doc, f)).collect::<Result<Vec<_>, _>>()?,
                        )
                    },
                    thickness: shell_thickness(thickness.clone())?,
                };
                run.apply(doc, Command::AddFeature(FeatureKind::Shell(shell)))?;
            }
            Line::Draft { faces, neutral, pull, angle, reverse } => {
                let draft = soliddraft_model::DraftFeature {
                    faces: faces.iter().map(|f| face_ref_by_name(doc, f)).collect::<Result<Vec<_>, _>>()?,
                    neutral: plane_ref(doc, neutral)?,
                    pull: pull.as_deref().map(|p| pull_ref(doc, p)).transpose()?.flatten(),
                    angle: *angle,
                    reverse: *reverse,
                };
                run.apply(doc, Command::AddFeature(FeatureKind::Draft(draft)))?;
            }
            Line::Fillet { edges, radius } => {
                let edges = edges.iter().map(|e| edge_ref(doc, e)).collect::<Result<Vec<_>, _>>()?;
                let params = FilletParams { edges, radius: positive("radius", *radius)?, style: Default::default() };
                run.apply(doc, Command::AddFillet { params })?;
            }
            Line::RefusedFillet { target, params } => {
                let mut params = params.clone();
                params.radius = positive("radius", params.radius)?;
                let command = match target {
                    Some(id) => Command::EditFillet { id: *id, params },
                    None => Command::AddFillet { params },
                };
                run.apply(doc, command)?;
            }
            Line::Chamfer { edges, distance, other_distance } => {
                let edges = edges.iter().map(|e| edge_ref(doc, e)).collect::<Result<Vec<_>, _>>()?;
                let params = ChamferParams {
                    edges,
                    distance: positive("distance", *distance)?,
                    other_distance: other_distance.map(|d| positive("second distance", d)).transpose()?,
                };
                run.apply(doc, Command::AddChamfer { params })?;
            }
            Line::EditExtrude { feature, depth, flip } => {
                let id = feature_by_name(doc, feature)?;
                let Some(FeatureKind::Extrude(p)) = doc.feature(id).map(|f| f.kind.clone()) else {
                    return Err(format!("{feature} is not an extrude"));
                };
                let params = ExtrudeParams { depth: positive("depth", *depth)?, flip: *flip, end: EndKind::Blind, ..p };
                run.apply(doc, Command::EditExtrude { id, params })?;
            }
            Line::EditCut { feature, through_all, depth, flip } => {
                let id = feature_by_name(doc, feature)?;
                let Some(FeatureKind::Cut(p)) = doc.feature(id).map(|f| f.kind.clone()) else {
                    return Err(format!("{feature} is not a cut"));
                };
                let depth = if *through_all { depth.clamp(1.0, MAX_LENGTH_MM) } else { positive("depth", *depth)? };
                let params = CutParams { through_all: *through_all, depth, flip: *flip, up_to: None, ..p };
                run.apply(doc, Command::EditCut { id, params })?;
            }
            Line::EditHole { feature, diameter, depth, countersink, thread, plain } => {
                let id = feature_by_name(doc, feature)?;
                let Some(FeatureKind::Hole(mut h)) = doc.feature(id).map(|f| f.kind.clone()) else {
                    return Err(format!("{feature} is not a hole"));
                };
                match (thread, *plain) {
                    (Some(_), true) => return Err("a hole is threaded or plain, not both".into()),
                    (Some(line), false) => {
                        let thread = line.thread()?;
                        h.diameter = thread.tap_drill();
                        h.thread = Some(thread);
                    }
                    (None, true) => h.thread = None,
                    (None, false) => {}
                }
                if let Some(d) = diameter {
                    h.diameter = positive("diameter", *d)?;
                }
                h.set_depth(match depth {
                    Some(d) => HoleDepth::Blind { depth: positive("depth", *d)? },
                    None => HoleDepth::Through,
                });
                if let Some(c) = countersink {
                    h.head = Some(HoleHead::Countersink {
                        diameter: positive("countersink diameter", c.diameter)?,
                        angle_deg: positive("countersink angle", c.angle)?,
                    });
                }
                if let Some(problem) = h.thread_problem() {
                    return Err(problem);
                }
                run.apply(doc, Command::EditFeature { id, kind: FeatureKind::Hole(h) })?;
            }
            Line::EditPattern { feature, count, step, source, grid } => {
                let id = feature_by_name(doc, feature)?;
                let Some(FeatureKind::Pattern(mut p)) = doc.feature(id).map(|f| f.kind.clone()) else {
                    return Err(format!("{feature} is not a pattern"));
                };
                if source.is_some() {
                    p.source = pattern_source(doc, source.as_deref())?;
                }
                if let Some(skip) = &grid.skip {
                    p.skipped = skip.clone();
                }
                match &mut p.layout {
                    PatternSpec::Linear { spacing, count: c, second, .. } => {
                        *spacing = positive("spacing", *step)?;
                        *c = *count;
                        if let Some(row) = grid.row()? {
                            *second = Some(row);
                        } else if let Some(row) = second {
                            // Only the spacing or the count of the rows can change alone.
                            if let Some(spacing) = grid.second_spacing {
                                row.spacing = positive("second spacing", spacing)?;
                            }
                            if let Some(count) = grid.second_count {
                                row.count = count;
                            }
                        }
                    }
                    PatternSpec::Circular { angle, count: c, .. } => {
                        *angle = *step;
                        *c = *count;
                    }
                }
                run.apply(doc, Command::EditFeature { id, kind: FeatureKind::Pattern(p) })?;
            }
            Line::EditMirror { feature, keep_original, features } => {
                let id = feature_by_name(doc, feature)?;
                let Some(FeatureKind::Mirror(mut m)) = doc.feature(id).map(|f| f.kind.clone()) else {
                    return Err(format!("{feature} is not a mirror"));
                };
                m.keep_original = *keep_original;
                if let Some(features) = features {
                    m.sources = mirror_sources(doc, features)?;
                }
                added_beside(&m)?;
                run.apply(doc, Command::EditFeature { id, kind: FeatureKind::Mirror(m) })?;
            }
            Line::EditShell { feature, thickness } => {
                let id = feature_by_name(doc, feature)?;
                let Some(FeatureKind::Shell(mut shell)) = doc.feature(id).map(|f| f.kind.clone()) else {
                    return Err(format!("{feature} is not a shell"));
                };
                shell.thickness = shell_thickness(thickness.clone())?;
                run.apply(doc, Command::EditFeature { id, kind: FeatureKind::Shell(shell) })?;
            }
            Line::EditDraft { feature, angle, pull, reverse } => {
                let id = feature_by_name(doc, feature)?;
                let Some(FeatureKind::Draft(mut d)) = doc.feature(id).map(|f| f.kind.clone()) else {
                    return Err(format!("{feature} is not a draft"));
                };
                d.angle = *angle;
                if let Some(pull) = pull {
                    d.pull = pull_ref(doc, pull)?;
                }
                if let Some(reverse) = reverse {
                    d.reverse = *reverse;
                }
                run.apply(doc, Command::EditFeature { id, kind: FeatureKind::Draft(d) })?;
            }
            Line::EditFillet { feature, radius } => {
                let id = feature_by_name(doc, feature)?;
                let Some(FeatureKind::Fillet(p)) = doc.feature(id).map(|f| f.kind.clone()) else {
                    return Err(format!("{feature} is not a fillet"));
                };
                let params = FilletParams { radius: positive("radius", *radius)?, ..p };
                run.apply(doc, Command::EditFillet { id, params })?;
            }
            Line::EditChamfer { feature, distance, other_distance } => {
                let id = feature_by_name(doc, feature)?;
                let Some(FeatureKind::Chamfer(p)) = doc.feature(id).map(|f| f.kind.clone()) else {
                    return Err(format!("{feature} is not a chamfer"));
                };
                let params = ChamferParams {
                    distance: positive("distance", *distance)?,
                    other_distance: other_distance.map(|d| positive("second distance", d)).transpose()?,
                    ..p
                };
                run.apply(doc, Command::EditChamfer { id, params })?;
            }
            Line::Suppress { feature, suppressed } => {
                let id = feature_by_name(doc, feature)?;
                run.apply(doc, Command::Suppress { id, suppressed: *suppressed })?;
            }
            Line::DeleteFeature { feature } => {
                let id = feature_by_name(doc, feature)?;
                run.apply(doc, Command::DeleteFeature(id))?;
            }
            Line::Rename { feature, name } => run.apply(doc, rename_command(doc, feature, name)?).map(|_| ())?,
            Line::EditDimension { sketch, dimension, value } => {
                run.apply(doc, dimension_command(doc, sketch, *dimension, *value)?)?;
            }
            Line::SetMaterial { material, density_kg_m3, body } => {
                let (material, default_appearance) = material_for(material.trim(), *density_kg_m3)?;
                let body = body.as_ref().map(|name| body_by_name(doc, name)).transpose()?;
                doc.set_material_for(body, Some(material), default_appearance)?;
            }
            Line::StartOver => {
                doc.start_over()?;
                run.last_sketch = None;
            }
            Line::Draw { plane, offset, drawn } => {
                let id = crate::script::definition::draw(doc, run, plane, *offset, drawn)?;
                run.last_sketch = Some(id);
            }
            Line::Add { definition, body } => {
                let id = crate::script::definition::add(doc, definition, *body)?;
                run.made.push(id);
                if doc.feature(id).is_some_and(crate::document::Feature::is_sketch) {
                    run.last_sketch = Some(id);
                }
            }
        }
        Ok(())
    }

    /// Whether the line adds a CAD feature, which an active terminal field refuses. A
    /// second field meets the document's one-field rule instead.
    fn adds_cad(&self) -> bool {
        matches!(
            self,
            Line::ReferencePlane { .. }
                | Line::Sketch { .. }
                | Line::SketchGeometry { .. }
                | Line::Draw { .. }
                | Line::Add { .. }
                | Line::Extrude { .. }
                | Line::Revolve { .. }
                | Line::Combine { feature: None, .. }
                | Line::Thread(crate::shaft_thread::ShaftThreadLine { feature: None, .. })
                | Line::Loft { .. }
                | Line::Sweep(_)
                | Line::Form(_)
                | Line::BaseFlange(_)
                | Line::EdgeFlange(_)
                | Line::PartingPlane(_)
                | Line::Rib(_)
                | Line::Boss(_)
                | Line::Lip(_)
                | Line::SnapHook(_)
                | Line::Cut { .. }
                | Line::Fillet { .. }
                | Line::RefusedFillet { target: None, .. }
                | Line::Chamfer { .. }
                | Line::Hole { .. }
                | Line::LinearPattern { .. }
                | Line::CircularPattern { .. }
                | Line::Mirror { .. }
                | Line::Slot { .. }
                | Line::Draft { .. }
                | Line::Shell { .. }
                | Line::Split { feature: None, .. }
                | Line::Imprint { feature: None, .. }
                | Line::ExtendSurface { feature: None, .. }
                | Line::Wrap { feature: None, .. }
                | Line::Fill { feature: None, .. }
                | Line::Bend { feature: None, .. }
                | Line::Twist { feature: None, .. }
                | Line::Offset { .. }
                | Line::Thicken { .. }
        )
    }

    /// The line's `op`: the id of its verb in the command registry.
    pub fn op(&self) -> &'static str {
        match self {
            Line::AddConfiguration { .. } => "add_configuration",
            Line::SetConfigurationValue { .. } => "set_configuration_value",
            Line::ActivateConfiguration { .. } => "activate_configuration",
            Line::SetValue { .. } => "set_value",
            Line::RenameValue { .. } => "rename_value",
            Line::Drive { .. } => "drive",
            Line::ReferencePlane { .. } => "reference_plane",
            Line::EditReferencePlane { .. } => "edit_reference_plane",
            Line::Sketch { .. } => "sketch",
            Line::SketchGeometry { .. } => "sketch_geometry",
            Line::Extrude { .. } => "extrude",
            Line::Revolve { .. } => "revolve",
            Line::Combine { .. } => "combine",
            Line::Thread(_) => "thread",
            Line::Loft { .. } => "loft",
            Line::EditLoft { .. } => "edit_loft",
            Line::Form(_) => "form",
            Line::EditForm(_) => "edit_form",
            Line::Sweep(_) => "sweep",
            Line::EditSweep(_) => "edit_sweep",
            Line::BaseFlange(_) => "base_flange",
            Line::EditBaseFlange(_) => "edit_base_flange",
            Line::EdgeFlange(_) => "edge_flange",
            Line::EditEdgeFlange(_) => "edit_edge_flange",
            Line::PartingPlane(_) => "parting_plane",
            Line::Rib(_) => "rib",
            Line::Boss(_) => "boss",
            Line::Lip(_) => "lip",
            Line::SnapHook(_) => "snap_hook",
            Line::EditRevolve { .. } => "edit_revolve",
            Line::Cut { .. } => "cut",
            Line::Fillet { .. } => "fillet",
            Line::RefusedFillet { target: None, .. } => "fillet",
            Line::RefusedFillet { target: Some(_), .. } => "edit_fillet",
            Line::Chamfer { .. } => "chamfer",
            Line::EditExtrude { .. } => "edit_extrude",
            Line::EditCut { .. } => "edit_cut",
            Line::EditFillet { .. } => "edit_fillet",
            Line::EditChamfer { .. } => "edit_chamfer",
            Line::Hole { .. } => "hole",
            Line::LinearPattern { .. } => "linear_pattern",
            Line::CircularPattern { .. } => "circular_pattern",
            Line::Mirror { .. } => "mirror",
            Line::Slot { .. } => "slot",
            Line::Draft { .. } => "draft",
            Line::Lattice { .. } => "lattice",
            Line::EditLattice { .. } => "edit_lattice",
            Line::Gyroid { .. } => "gyroid",
            Line::EditGyroid { .. } => "edit_gyroid",
            Line::GradeField { .. } => "grade_field",
            Line::Shell { .. } => "shell",
            Line::Split { .. } => "split",
            Line::Imprint { .. } => "imprint",
            Line::ExtendSurface { .. } => "extend_surface",
            Line::Wrap { .. } => "wrap",
            Line::Fill { .. } => "fill",
            Line::Bend { .. } => "bend",
            Line::Twist { .. } => "twist",
            Line::Offset { .. } => "offset",
            Line::Thicken { .. } => "thicken",
            Line::EditOffset { .. } => "edit_offset",
            Line::EditThicken { .. } => "edit_thicken",
            Line::EditShell { .. } => "edit_shell",
            Line::EditHole { .. } => "edit_hole",
            Line::EditPattern { .. } => "edit_pattern",
            Line::EditMirror { .. } => "edit_mirror",
            Line::EditDraft { .. } => "edit_draft",
            Line::Suppress { .. } => "suppress",
            Line::DeleteFeature { .. } => "delete_feature",
            Line::Rename { .. } => "rename",
            Line::EditDimension { .. } => "edit_dimension",
            Line::SetMaterial { .. } => "set_material",
            Line::StartOver => "start_over",
            Line::Draw { .. } => "draw",
            Line::Add { .. } => "add",
        }
    }

    /// The line as people read it, for the card and the command log.
    pub fn describe(&self) -> (String, String) {
        let source_prefix =
            |source: &Option<String>| source.as_ref().map_or_else(String::new, |name| format!("{name}, "));
        let pt = |p: &Point| format!("({}, {}, {})", fmt_mm(p[0]), fmt_mm(p[1]), fmt_mm(p[2]));
        let pt2 = |p: &[f64; 2]| format!("({}, {})", fmt_mm(p[0]), fmt_mm(p[1]));
        let end = |through: bool, depth: f64, flip: bool| {
            let mut s = if through { "through all".to_owned() } else { format!("{} mm", fmt_mm(depth)) };
            if flip {
                s.push_str(", flipped");
            }
            s
        };
        let up_to = |next: bool, face: &Option<String>, otherwise: String| match (next, face) {
            (true, _) => "up to next".to_owned(),
            (_, Some(f)) => format!("up to {f}"),
            _ => otherwise,
        };
        match self {
            Line::ReferencePlane { plane, offset } => {
                ("Reference Plane".into(), format!("{plane}, offset {} mm", fmt_mm(*offset)))
            }
            Line::EditReferencePlane { feature, plane, offset } => {
                (format!("Edit {feature}"), format!("{plane}, offset {} mm", fmt_mm(*offset)))
            }
            Line::Sketch { plane, offset, shapes } => {
                let list: Vec<String> = shapes
                    .iter()
                    .map(|s| match s {
                        Shape::Rectangle { center, width, height } => {
                            format!("rectangle {} × {} at {}", fmt_mm(*width), fmt_mm(*height), center)
                        }
                        Shape::Circle { center, diameter } => format!("Ø{} at {center}", fmt_mm(*diameter)),
                        Shape::Slot { start, end, width } => {
                            let long = match start.distance(*end) {
                                Some(apart) => format!("{} × ", fmt_mm(apart + width)),
                                None => String::new(),
                            };
                            format!("slot {long}{} from {start} to {end}", fmt_mm(*width))
                        }
                    })
                    .collect();
                let title = if *offset == 0.0 {
                    format!("Sketch on {plane}")
                } else {
                    format!("Sketch on {plane}, offset {} mm", fmt_mm(*offset))
                };
                (title, list.join("; "))
            }
            Line::SketchGeometry { plane, offset, operations } => {
                let title = if *offset == 0.0 {
                    format!("Sketch geometry on {plane}")
                } else {
                    format!("Sketch geometry on {plane}, offset {} mm", fmt_mm(*offset))
                };
                (title, format!("{} tool operations", operations.len()))
            }
            Line::Loft { profiles, shape, .. } => ("Loft".into(), format!("{}, {shape:?}", profiles.join(", "))),
            Line::EditLoft { feature, profiles, shape, .. } => {
                (format!("Edit {feature}"), format!("{}, {shape:?}", profiles.join(", ")))
            }
            Line::Form(_) => ("Form".into(), "Freeform shape".into()),
            Line::EditForm(line) => (format!("Edit {}", line.feature), format!("{} changes", line.changes.len())),
            Line::Sweep(line) => (
                "Sweep".into(),
                format!("{}, {}{}", line.sketch, line.input().text(), turn_text(line.guide.is_some(), line.twist_deg)),
            ),
            Line::EditSweep(line) => (
                format!("Edit {}", line.feature),
                format!("{}{}", line.input().text(), turn_text(line.guide.is_some(), line.twist_deg)),
            ),
            Line::Revolve { sketch, angle_deg, cut, .. } => {
                let title = if *cut { "Revolved cut" } else { "Revolve" };
                (title.into(), format!("{sketch}, {}°", fmt_mm(*angle_deg)))
            }
            Line::Combine { feature, body, with, operation } => {
                let title = feature.as_ref().map_or_else(|| "Combine".to_owned(), |name| format!("Edit {name}"));
                let body = body.as_deref().or(feature.as_deref()).unwrap_or("The body");
                let what = match operation {
                    CombineLine::Join => format!("{body} joined with {with}"),
                    CombineLine::Cut => format!("{body} without {with}"),
                    CombineLine::Common => format!("what {body} and {with} share"),
                };
                (title, what)
            }
            Line::Thread(line) => line.describe(),
            Line::EditRevolve { feature, angle_deg } => (format!("Edit {feature}"), format!("{}°", fmt_mm(*angle_deg))),
            Line::Extrude { sketch, depth, flip, up_to_next, up_to_face, .. } => {
                ("Extrude".into(), format!("{sketch}, {}", up_to(*up_to_next, up_to_face, end(false, *depth, *flip))))
            }
            Line::Cut { sketch, through_all, depth, flip, up_to_next, up_to_face, .. } => (
                "Cut".into(),
                format!("{sketch}, {}", up_to(*up_to_next, up_to_face, end(*through_all, *depth, *flip))),
            ),
            Line::Hole { face, points, diameter, depth, tip_angle, counterbore, countersink, thread } => {
                let depth = match depth {
                    Some(d) => {
                        let tip = tip_angle.map(|a| HoleTip::Cone { angle_deg: a }).unwrap_or(HoleTip::Flat);
                        hole_depth_text(&HoleDepth::Blind { depth: *d }, &tip)
                    }
                    None => "through".into(),
                };
                let head = match (counterbore, countersink) {
                    (Some(c), _) => {
                        format!(", {}", hole_head_text(&HoleHead::Counterbore { diameter: c.diameter, depth: c.depth }))
                    }
                    (_, Some(c)) => format!(
                        ", {}",
                        hole_head_text(&HoleHead::Countersink { diameter: c.diameter, angle_deg: c.angle })
                    ),
                    _ => String::new(),
                };
                let size = match (thread, diameter) {
                    (Some(thread), Some(d)) => format!("{} in Ø{}", thread.text(), fmt_mm(*d)),
                    (Some(thread), None) => thread.text(),
                    (None, d) => format!("Ø{}", d.map_or("?".into(), fmt_mm)),
                };
                ("Hole".into(), format!("{} × {size} {depth}{head} on {face}", points.len()))
            }
            Line::LinearPattern { direction, spacing, count, source, grid } => (
                "Linear pattern".into(),
                format!(
                    "{}{count} × {} mm along {}{}",
                    source_prefix(source),
                    fmt_mm(*spacing),
                    pt(direction),
                    grid.describe()
                ),
            ),
            Line::CircularPattern { axis_direction, count, angle, source, .. } => (
                "Circular pattern".into(),
                format!("{}{count} × {}° about {}", source_prefix(source), fmt_mm(*angle), pt(axis_direction)),
            ),
            Line::BaseFlange(line) => line.describe(),
            Line::EditBaseFlange(line) => line.describe(),
            Line::EdgeFlange(line) => line.describe(),
            Line::EditEdgeFlange(line) => line.describe(),
            Line::PartingPlane(line) => line.describe(),
            Line::Rib(line) => line.describe(),
            Line::Boss(line) => line.describe(),
            Line::Lip(line) => line.describe(),
            Line::SnapHook(line) => line.describe(),
            Line::Mirror { plane, features, .. } if !features.is_empty() => {
                ("Mirror".into(), format!("{} in {plane}", features.join(", ")))
            }
            Line::Mirror { plane, keep_original, .. } => {
                ("Mirror".into(), format!("in {plane}{}", if *keep_original { ", keeping the original" } else { "" }))
            }
            Line::Slot { plane, width, depth, start, end, .. } => (
                "Slot".into(),
                format!(
                    "{} mm wide from {} to {} on {plane}, {}",
                    fmt_mm(*width),
                    pt2(start),
                    pt2(end),
                    depth.map_or("through".to_owned(), |depth| format!("{} deep", fmt_mm(depth)))
                ),
            ),
            Line::Lattice { cell, cell_size, radius, .. } => (
                "Lattice".into(),
                format!("{} cell {} mm, beam radius {} mm", cell.label(), fmt_mm(*cell_size), fmt_mm(*radius)),
            ),
            Line::EditLattice { feature, .. } => (format!("Edit {feature}"), "Change lattice settings".into()),
            Line::Gyroid { period, level, .. } => {
                ("Gyroid".into(), format!("Network, period {} mm, level {}", fmt_mm(*period), fmt_mm(*level)))
            }
            Line::EditGyroid { feature, .. } => (format!("Edit {feature}"), "Change gyroid settings".into()),
            Line::GradeField { feature, axis, from, to, start, end } => {
                (format!("Grade {feature}"), format!("{start} to {end} along {} from {from} to {to} mm", axis.name()))
            }
            Line::Split { point, keep_above, path, .. } => {
                let side = if *keep_above { "above" } else { "below" };
                let swept = match path.as_ref().and_then(|path| path.offset) {
                    Some(offset) => format!("Keep {side} a swept path offset {} mm", fmt_mm(offset.distance)),
                    None => format!("Keep {side} a swept path"),
                };
                ("Split".into(), point.map_or(swept, |p| format!("Keep {side} {p:?}")))
            }
            Line::Imprint { tool_body, path, .. } => (
                "Imprint".into(),
                match (tool_body, path.as_ref().and_then(|path| path.offset)) {
                    (Some(tool), _) => format!("Tool body {tool}"),
                    (None, Some(offset)) => format!("A path offset {} mm", fmt_mm(offset.distance)),
                    (None, None) => "A path".into(),
                },
            ),
            Line::ExtendSurface { along_v, target, .. } => {
                ("Extend surface".into(), format!("{} = {target}", if *along_v { "V" } else { "U" }))
            }
            Line::Wrap { sketch, face, mode, .. } => (
                "Wrap".into(),
                match face {
                    Some(face) => format!("{} {sketch} onto {face}", mode.label()),
                    None => format!("{} {sketch}", mode.label()),
                },
            ),
            Line::Fill { face, .. } => {
                ("Fill".into(), face.as_ref().map_or_else(|| "A closed path".into(), |face| format!("Face {face}")))
            }
            Line::Bend { radius, .. } => ("Bend".into(), format!("Radius {radius} mm")),
            Line::Twist { angle, length, .. } => ("Twist".into(), format!("{angle}° over {length} mm")),
            Line::Offset { distance } => ("Offset".into(), format!("{distance} mm")),
            Line::Thicken { faces, thickness, side } => (
                "Thicken".into(),
                format!(
                    "{} {}, {}, {side:?}",
                    faces.len(),
                    if faces.len() == 1 { "face" } else { "faces" },
                    grade_text(thickness, " mm"),
                ),
            ),
            Line::EditOffset { feature, distance } => ("Edit offset".into(), format!("{feature}, {distance} mm")),
            Line::EditThicken { feature, thickness, side } => {
                ("Edit thicken".into(), format!("{feature}, {}, {side:?}", grade_text(thickness, " mm")))
            }
            Line::Shell { open_faces, all_faces, thickness } => (
                "Shell".into(),
                format!(
                    "{} wall, {}",
                    wall_thickness_text(thickness),
                    if *all_faces {
                        "every face open".into()
                    } else if open_faces.is_empty() {
                        "closed".into()
                    } else {
                        format!("open at {}", open_faces.join(", "))
                    }
                ),
            ),
            Line::EditShell { feature, thickness } => {
                (format!("Edit {feature}"), format!("{} wall", wall_thickness_text(thickness)))
            }
            Line::Draft { faces, neutral, pull, angle, .. } => (
                "Draft".into(),
                format!(
                    "{}° on {} about {neutral}{}",
                    fmt_mm(*angle),
                    faces.join(", "),
                    pull.as_ref().map_or(String::new(), |p| format!(", pulled along {p}"))
                ),
            ),
            Line::EditHole { feature, diameter, depth, countersink, thread, plain } => (
                format!("Edit {feature}"),
                format!(
                    "{}{}{}{}",
                    diameter.map_or(String::new(), |d| format!("Ø{}, ", fmt_mm(d))),
                    depth.map_or("through".into(), |d| format!("{} mm", fmt_mm(d))),
                    countersink.map_or(String::new(), |c| format!(
                        ", {}",
                        hole_head_text(&HoleHead::Countersink { diameter: c.diameter, angle_deg: c.angle })
                    )),
                    match (thread, plain) {
                        (Some(thread), _) => format!(", {}", thread.text()),
                        (None, true) => ", plain".to_owned(),
                        (None, false) => String::new(),
                    }
                ),
            ),
            Line::EditPattern { feature, count, step, source, grid } => (
                format!("Edit {feature}"),
                format!("{}{count} × {}{}", source_prefix(source), fmt_mm(*step), grid.describe()),
            ),
            Line::EditMirror { feature, keep_original, features } => {
                let what = match features {
                    Some(features) if !features.is_empty() => features.join(", "),
                    _ if *keep_original => "keep the original".into(),
                    _ => "reflection only".into(),
                };
                (format!("Edit {feature}"), what)
            }
            Line::EditDraft { feature, angle, pull, .. } => (
                format!("Edit {feature}"),
                format!(
                    "{}°{}",
                    fmt_mm(*angle),
                    pull.as_ref().map_or(String::new(), |p| format!(", pulled along {p}"))
                ),
            ),
            Line::Fillet { edges, radius } => {
                ("Fillet".into(), format!("R{} on {}", fmt_mm(*radius), edges.join(", ")))
            }
            Line::Chamfer { edges, distance, other_distance } => {
                ("Chamfer".into(), format!("{} mm on {}", chamfer_size(*distance, *other_distance), edges.join(", ")))
            }
            Line::AddConfiguration { name } => ("Add configuration".into(), name.clone()),
            Line::SetConfigurationValue { configuration, name, expression } => {
                (format!("Set {configuration} {name}"), expression.clone())
            }
            Line::ActivateConfiguration { name } => ("Activate configuration".into(), name.clone()),
            Line::SetValue { name, expression } => (format!("Set {name}"), expression.clone()),
            Line::RenameValue { name, to } => (format!("Rename {name}"), to.clone()),
            Line::Drive { sketch, feature, expression, .. } => {
                (format!("Drive {}", sketch.as_deref().or(feature.as_deref()).unwrap_or("input")), expression.clone())
            }
            Line::EditExtrude { feature, depth, flip } => (format!("Edit {feature}"), end(false, *depth, *flip)),
            Line::EditCut { feature, through_all, depth, flip } => {
                (format!("Edit {feature}"), end(*through_all, *depth, *flip))
            }
            Line::EditFillet { feature, radius } => (format!("Edit {feature}"), format!("R{}", fmt_mm(*radius))),
            Line::RefusedFillet { params, .. } => ("Fillet radius".into(), format!("{} mm", params.radius)),
            Line::EditChamfer { feature, distance, other_distance } => {
                (format!("Edit {feature}"), format!("{} mm", chamfer_size(*distance, *other_distance)))
            }
            Line::Suppress { feature, suppressed } => {
                (if *suppressed { "Suppress" } else { "Unsuppress" }.into(), feature.clone())
            }
            Line::DeleteFeature { feature } => ("Delete".into(), feature.clone()),
            Line::Rename { feature, name } => (format!("Rename {feature}"), name.clone()),
            Line::EditDimension { sketch, dimension, value } => {
                (format!("{sketch}, dimension {dimension}"), fmt_mm(*value))
            }
            Line::SetMaterial { material, body, .. } => (body.clone().unwrap_or("Material".into()), material.clone()),
            Line::StartOver => ("Start over".into(), "remove every feature".into()),
            Line::Draw { plane, .. } => ("Sketch".into(), format!("drawn on {plane}")),
            Line::Add { definition, .. } => {
                ("Add".into(), definition["type"].as_str().unwrap_or("feature").replace('_', " "))
            }
        }
    }
}

/// Runs lines on `doc` in order. Each line resolves against the part as the earlier
/// lines left it.
fn run_lines(doc: &mut Document, lines: &[Line]) -> Result<Vec<FeatureId>, String> {
    let mut run = Run::default();
    for (i, line) in lines.iter().enumerate() {
        line.run(doc, &mut run).map_err(|e| format!("line {} ({}): {e}", i + 1, line.describe().0))?;
    }
    Ok(run.made)
}

/// Runs a proposal's lines, marking what they add as the assistant's.
fn run_marked(doc: &mut Document, lines: &[Line]) -> Result<Vec<FeatureId>, String> {
    doc.set_assistant_mark(true);
    let made = run_lines(doc, lines);
    doc.set_assistant_mark(false);
    made
}

/// Previously requested properties; inspection must not start a measurement.
fn cached_body_mass(doc: &Document) -> Option<soliddraft_kernel_api::MassProperties> {
    if !doc.proof_state().current_proved_model() {
        return None;
    }
    crate::measure::mass::cached(doc, doc.model().body()?)
}

/// An independent proposal copy sharing the part's immutable bodies and meshes. It makes
/// no new display mesh until the dry run asks for its preview.
fn scratch_copy(doc: &Document) -> Document {
    doc.scratch()
}

pub(crate) fn status_text(doc: &Document, id: FeatureId) -> String {
    match doc.feature(id).map(|f| (&f.status, f.suppressed)) {
        Some((FeatureStatus::Ok, _)) => "ok".into(),
        Some((FeatureStatus::Pending, _)) => "building".into(),
        Some((FeatureStatus::AnsweredWithinBound(bound), _)) => {
            format!("{}: {}", crate::document::WITHIN_BOUND_LABEL, bound.description())
        }
        Some((FeatureStatus::Error(e), _)) => format!("error: {}", crate::geometry_message::for_user(e)),
        Some((FeatureStatus::NeedsRepair(items), _)) => format!(
            "needs repair: {} no longer resolve{}",
            items.iter().map(|i| i.label.as_str()).collect::<Vec<_>>().join(", "),
            if items.len() == 1 { "s" } else { "" }
        ),
        Some((FeatureStatus::Inactive, true)) => "suppressed".into(),
        Some((FeatureStatus::Inactive, false)) => "rolled back".into(),
        None => "missing".into(),
    }
}

pub(crate) fn broken(f: &crate::document::Feature) -> bool {
    matches!(f.status, FeatureStatus::Error(_) | FeatureStatus::NeedsRepair(_))
}

/// What a dry run found.
struct DryRun {
    rows: Vec<(String, String)>,
    effect: Value,
    preview: Preview,
    builds: PreparedBuilds,
}

fn dry_run(doc: &Document, lines: &[Line], preview: bool) -> Result<DryRun, String> {
    let mut scratch = scratch_copy(doc);
    let before: Vec<(FeatureId, String, FeatureKind, bool, bool)> =
        scratch.features.iter().map(|f| (f.id, f.name.clone(), f.kind.clone(), f.suppressed, broken(f))).collect();
    let volume_before = cached_body_mass(&scratch).map(|m| m.volume);
    run_marked(&mut scratch, lines)?;
    // A proposal may not break what built before it, nor add something broken.
    let failing: Vec<String> = scratch
        .features
        .iter()
        .filter(|f| broken(f) && !before.iter().any(|b| b.0 == f.id && b.4))
        .map(|f| format!("{} ({})", f.name, status_text(&scratch, f.id)))
        .collect();
    if !failing.is_empty() {
        return Err(format!("after these lines the part does not rebuild: {}", failing.join("; ")));
    }
    let added: Vec<String> =
        scratch.features.iter().filter(|f| !before.iter().any(|b| b.0 == f.id)).map(|f| f.name.clone()).collect();
    let changed: Vec<String> = scratch
        .features
        .iter()
        .filter(|f| before.iter().any(|b| b.0 == f.id && (b.2 != f.kind || b.3 != f.suppressed)))
        .map(|f| f.name.clone())
        .collect();
    let removed: Vec<String> = before.iter().filter(|b| scratch.feature(b.0).is_none()).map(|b| b.1.clone()).collect();
    let volume_after = cached_body_mass(&scratch).map(|m| m.volume);
    let mut rows: Vec<(String, String)> = lines.iter().map(Line::describe).collect();
    let mut effect = Vec::new();
    if !added.is_empty() {
        effect.push(format!("+{} feature{}", added.len(), if added.len() == 1 { "" } else { "s" }));
    }
    if !changed.is_empty() {
        effect.push(format!("{} changed", changed.join(", ")));
    }
    if !removed.is_empty() {
        effect.push(format!("{} removed", removed.join(", ")));
    }
    rows.push(("Effect".into(), effect.join(", ")));
    if let (Some(before), Some(after)) = (volume_before, volume_after) {
        let estimate = crate::measure::mass::estimate(before.estimate().or(after.estimate()));
        let [before, after] = [before, after].map(|volume| fmt_mm(volume.without_mark().round()));
        let change = format!("{before} → {after} mm³{estimate}");
        rows.push(("Volume".into(), change));
    }
    let result = if preview {
        scratch.show();
        scratch.display_body().and_then(|b| scratch.meshes.get(&b).cloned())
    } else {
        None
    };
    let mut volumes = json!({
        "features_added": added,
        "features_changed": changed,
        "features_removed": removed,
        "volume_before_mm3": volume_before.map(|volume| round(volume.without_mark())),
        "volume_after_mm3": volume_after.map(|volume| round(volume.without_mark())),
    });
    // Said once, for both.
    if [volume_before, volume_after].iter().flatten().any(|volume| volume.estimate().is_some()) {
        volumes["estimate"] = "volume_before_mm3 and volume_after_mm3 are estimates".into();
    }
    Ok(DryRun {
        rows,
        effect: volumes,
        preview: Preview { result, tool: None, removes: false, guides: Default::default() },
        builds: PreparedBuilds(std::sync::Arc::new(scratch.into_model())),
    })
}

fn round(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// Where a proposal stands.
#[derive(Clone, Debug, PartialEq)]
pub enum ProposalStatus {
    /// Waiting for the user.
    Pending,
    /// Applied as one undo step.
    Applied {
        /// The undo step's label.
        label: String,
        /// The undo stack's depth right after applying: the proposal's step is on top
        /// while the depth and label still match.
        depth: usize,
        /// Features the proposal made.
        made: Vec<FeatureId>,
    },
    /// Applied, then undone.
    Undone,
    /// Turned down by the user.
    Discarded,
}

#[derive(Clone)]
struct PreparedBuilds(std::sync::Arc<soliddraft_model::Document>);

impl std::fmt::Debug for PreparedBuilds {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreparedBuilds").field("features", &self.0.features().len()).finish_non_exhaustive()
    }
}

/// A proposed change.
#[derive(Clone, Debug)]
pub struct Proposal {
    /// `P1`, `P2`, ...
    pub id: String,
    /// One-line summary from the proposer.
    pub summary: String,
    /// The recipe lines; none when it runs a tool call.
    pub lines: Vec<Line>,
    /// The manufacturing information tool call it runs in place of recipe lines.
    pub call: Option<ProposedCall>,
    /// Tool caller, or the local refusal assistant.
    origin: Option<Caller>,
    /// What it does to the part, as rows for the card.
    pub rows: Vec<(String, String)>,
    /// The part as it would be after the proposal.
    pub preview: Preview,
    /// Where it stands.
    pub status: ProposalStatus,
    builds: Option<PreparedBuilds>,
    /// The part as a script found it. The script's questions about the part are answered
    /// already in its lines, so they fit that part and no other.
    found: Option<crate::script::Found>,
    /// The script, when it describes the whole part: applying the card keeps it.
    script: Option<soliddraft_model::PartScript>,
    /// The open part it was made for, and that part's name then. It applies only there.
    part: soliddraft_document::DocumentId,
    part_name: String,
}

/// A tool call a proposal runs when it is applied: one of the assistant's manufacturing
/// information changes, such as `pmi_answer`.
#[derive(Clone, Debug, PartialEq)]
pub struct ProposedCall {
    /// The tool's name.
    pub tool: String,
    /// Its input, as the assistant gave it.
    pub input: Value,
}

impl Proposal {
    /// Whether it waits for the user.
    pub fn pending(&self) -> bool {
        matches!(self.status, ProposalStatus::Pending)
    }

    /// What its card says once it is applied.
    pub fn applied_text(&self) -> &'static str {
        match self.call.as_ref().map(|call| call.tool.as_str()) {
            None => "Applied to the tree as ordinary features.",
            Some(crate::pmi::assistant::PACKAGE) => "Written; the drawing is open.",
            Some(tool) if tool.starts_with("assembly_") => "Done. Undo in the assembly takes it back.",
            Some(_) => "Applied to the part's manufacturing information.",
        }
    }

    fn origin_text(&self) -> String {
        match &self.origin {
            Some(Caller::Assistant { prompt, model }) => format!("assistant, model {model}, prompt {prompt:?}"),
            Some(Caller::Mcp { client }) => format!("MCP client {client}"),
            None => "refusal assistant".into(),
        }
    }
}

/// The session's proposals and the auto-apply switch.
#[derive(Default)]
pub struct ProposalBook {
    /// Every proposal of the session, oldest first.
    pub proposals: Vec<Proposal>,
    /// Whether the assistant may apply its own proposals.
    pub auto_apply: bool,
    next: u32,
}

impl ProposalBook {
    /// The proposal with this id.
    pub fn get(&self, id: &str) -> Option<&Proposal> {
        self.proposals.iter().find(|p| p.id == id.trim())
    }

    fn index(&self, id: &str) -> Result<usize, String> {
        self.proposals.iter().position(|p| p.id == id.trim()).ok_or_else(|| format!("no proposal `{id}`"))
    }

    /// A proposal's status as the part stands now: an applied proposal whose features
    /// are gone (the user pressed Undo in the Edit menu) reads as undone. Another part's
    /// proposal keeps the status it has.
    pub fn status(&self, doc: &Document, id: &str) -> Option<ProposalStatus> {
        let p = self.get(id)?;
        Some(match &p.status {
            ProposalStatus::Applied { made, .. }
                if p.part == doc.instance() && !made.is_empty() && made.iter().all(|f| doc.feature(*f).is_none()) =>
            {
                ProposalStatus::Undone
            }
            s => s.clone(),
        })
    }

    /// Whether the proposal's undo step is the one on top of the undo stack. A proposal
    /// that left no undo step has an empty label.
    pub fn can_undo(&self, doc: &Document, id: &str) -> bool {
        matches!(self.get(id).map(|p| &p.status), Some(ProposalStatus::Applied { label, depth, .. })
            if !label.is_empty() && doc.undo_depth() == *depth && doc.undo_label() == Some(label.as_str()))
    }

    /// Records a pending proposal that runs one manufacturing information tool, once the
    /// call is checked: `pmi_answer` and `pmi_add` run on a scratch copy of the part,
    /// and the card lists what they would change. Answers its id and those changes.
    pub fn propose_call(
        &mut self,
        doc: &Document,
        call: ProposedCall,
        origin: Caller,
    ) -> Result<(String, Value), String> {
        // What Apply runs is what the card was made from.
        let call = crate::pmi::assistant::normalized(call);
        let card = crate::pmi::assistant::card(doc, &call)?;
        self.next += 1;
        let id = format!("P{}", self.next);
        let effect: Vec<String> = card.rows.iter().map(|(what, item)| format!("{what} {item}")).collect();
        self.proposals.push(Proposal {
            id: id.clone(),
            summary: card.summary,
            lines: Vec::new(),
            call: Some(call),
            origin: Some(origin),
            rows: card.rows,
            preview: Preview::default(),
            status: ProposalStatus::Pending,
            builds: None,
            found: None,
            script: None,
            part: doc.instance(),
            part_name: doc.name.clone(),
        });
        Ok((id, json!(effect)))
    }

    /// Records a card for a change the app runs itself, outside the part, already checked.
    pub(crate) fn propose_app(
        &mut self,
        doc: &Document,
        call: ProposedCall,
        summary: String,
        rows: Vec<(String, String)>,
        origin: Caller,
    ) -> String {
        self.next += 1;
        let id = format!("P{}", self.next);
        self.proposals.push(Proposal {
            id: id.clone(),
            summary,
            lines: Vec::new(),
            call: Some(call),
            origin: Some(origin),
            rows,
            preview: Preview::default(),
            status: ProposalStatus::Pending,
            builds: None,
            found: None,
            script: None,
            part: doc.instance(),
            part_name: doc.name.clone(),
        });
        id
    }

    /// Fails unless the proposal waits for the user and was made for `doc`: the
    /// proposals outlive a switch to another part tab, and one part's card must not
    /// change or export another part.
    fn check_pending(&self, doc: &Document, i: usize) -> Result<(), String> {
        let p = &self.proposals[i];
        match p.status {
            ProposalStatus::Pending => {}
            ProposalStatus::Applied { .. } => return Err(format!("{} is already applied", p.id)),
            ProposalStatus::Undone => return Err(format!("{} was applied and undone; propose it again", p.id)),
            ProposalStatus::Discarded => return Err(format!("{} was discarded", p.id)),
        }
        if p.part != doc.instance() {
            return Err(format!(
                "{} was made for another part ({}), not this one. Apply it in that part's tab, or discard it.",
                p.id, p.part_name
            ));
        }
        Ok(())
    }

    /// The tool call of a pending proposal made for `doc`.
    pub(crate) fn pending_call(&self, doc: &Document, id: &str) -> Result<ProposedCall, String> {
        let i = self.index(id)?;
        self.check_pending(doc, i)?;
        self.proposals[i].call.clone().ok_or_else(|| format!("{} runs recipe lines, not a tool", self.proposals[i].id))
    }

    /// Runs a pending proposal's tool call on the part as one undo step, and answers
    /// what the tool answered. A call that would now change other things than its card
    /// shows, because the part changed since the card was made, is refused. The
    /// manufacturing package writes files and opens a drawing, which the app does
    /// (`pmi::assistant::apply_package`).
    pub fn apply_call(&mut self, doc: &mut Document, id: &str) -> Result<Value, String> {
        let call = self.pending_call(doc, id)?;
        let i = self.index(id)?;
        let p = &self.proposals[i];
        if call.tool == crate::pmi::assistant::PACKAGE {
            return Err(format!("{} writes files and opens a drawing: the user applies it from its card", p.id));
        }
        // The call runs again on the part as it is now, so it must do what the card showed.
        if !crate::pmi::assistant::card(doc, &call).is_ok_and(|card| card.rows == p.rows) {
            return Err(format!(
                "{} is out of date: the part changed since its card was made, and it would no longer do what the \
                 card shows. Discard it and ask again.",
                p.id
            ));
        }
        let depth = doc.undo_depth();
        let answer = crate::pmi::tools::run(doc, &call.tool, &call.input)
            .unwrap_or_else(|| Err(format!("unknown tool `{}`", call.tool)))?;
        let label = format!("Apply {}: {}", p.id, p.summary);
        if doc.undo_depth() > depth {
            doc.group_undo(depth, label.clone());
        }
        doc.log_note(format!("apply {} \"{}\" ({})", p.id, p.summary, p.origin_text()));
        doc.log_note(format!("  {}: {}", call.tool, call.input));
        self.proposals[i].status = ProposalStatus::Applied { label, depth: doc.undo_depth(), made: Vec::new() };
        Ok(answer)
    }

    /// Marks a pending proposal applied once the app has run its call, which left
    /// nothing on the part's undo stack.
    pub(crate) fn applied_by_app(&mut self, doc: &mut Document, id: &str) -> Result<(), String> {
        let call = self.pending_call(doc, id)?;
        let i = self.index(id)?;
        let p = &self.proposals[i];
        doc.log_note(format!("apply {} \"{}\" ({})", p.id, p.summary, p.origin_text()));
        doc.log_note(format!("  {}: {}", call.tool, call.input));
        self.proposals[i].status = ProposalStatus::Applied { label: String::new(), depth: 0, made: Vec::new() };
        Ok(())
    }

    /// Tries `lines` on a scratch copy of `doc` and records a pending proposal. A
    /// proposal that is applied at once can skip the `preview` mesh of its result.
    pub fn propose(
        &mut self,
        doc: &Document,
        summary: &str,
        lines: Vec<Line>,
        origin: Caller,
        preview: bool,
    ) -> Result<(String, Value), String> {
        self.propose_from(doc, summary, lines, Some(origin), preview)
    }

    /// Applies the radius selected in the refusal. The proposal first checks the
    /// corrected feature and its downstream features on a scratch copy.
    pub(crate) fn accept_fillet_radius(
        &mut self,
        doc: &mut Document,
        target: Option<FeatureId>,
        params: FilletParams,
    ) -> Result<(), String> {
        let summary = format!("Use {} mm fillet radius", params.radius);
        let lines = vec![Line::RefusedFillet { target, params }];
        let (id, _) = self.propose_from(doc, &summary, lines, None, false)?;
        let result = self.apply(doc, &id).map(|_| ());
        if result.is_err() {
            let _ = self.discard(&id);
        }
        result
    }

    /// Records a clean script run as a pending proposal: the commands it ran, and the
    /// result it already built.
    pub(crate) fn propose_script(
        &mut self,
        doc: &Document,
        summary: &str,
        tried: crate::script::Tried,
        report: &Value,
        origin: Caller,
    ) -> String {
        let script = tried.whole.then(|| tried.script(""));
        let scratch = tried.scratch;
        let list = |key: &str| {
            let names: Vec<&str> = report[key].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            names.join(", ")
        };
        let mut rows = vec![("Script".to_owned(), format!("{} commands", tried.lines.len()))];
        for (label, key) in [("Adds", "added"), ("Changes", "changed"), ("Removes", "removed")] {
            rows.push((label.to_owned(), list(key)));
        }
        for (label, key, unit) in [("Volume", "volume_mm3", "mm³"), ("Mass", "mass_g", "g")] {
            let value = report[key].as_f64().map(|v| format!("{v} {unit}{}", crate::script::estimated(report)));
            rows.push((label.to_owned(), value.unwrap_or_default()));
        }
        rows.retain(|(_, value)| !value.is_empty());
        self.next += 1;
        let id = format!("P{}", self.next);
        self.proposals.push(Proposal {
            id: id.clone(),
            summary: if summary.is_empty() { "Run a script".to_owned() } else { summary.to_owned() },
            lines: tried.lines,
            call: None,
            origin: Some(origin),
            rows,
            preview: Preview {
                result: scratch.display_body().and_then(|b| scratch.meshes.get(&b).cloned()),
                tool: None,
                removes: false,
                guides: Default::default(),
            },
            status: ProposalStatus::Pending,
            builds: Some(PreparedBuilds(std::sync::Arc::new(scratch.into_model()))),
            found: Some(crate::script::Found::of(doc)),
            script,
            part: doc.instance(),
            part_name: doc.name.clone(),
        });
        id
    }

    fn propose_from(
        &mut self,
        doc: &Document,
        summary: &str,
        lines: Vec<Line>,
        origin: Option<Caller>,
        preview: bool,
    ) -> Result<(String, Value), String> {
        if lines.is_empty() {
            return Err("a proposal needs at least one line".into());
        }
        let run = dry_run(doc, &lines, preview)?;
        self.next += 1;
        let id = format!("P{}", self.next);
        self.proposals.push(Proposal {
            id: id.clone(),
            summary: summary.trim().to_owned(),
            lines,
            call: None,
            origin,
            rows: run.rows,
            preview: run.preview,
            builds: Some(run.builds),
            found: None,
            script: None,
            status: ProposalStatus::Pending,
            part: doc.instance(),
            part_name: doc.name.clone(),
        });
        Ok((id, run.effect))
    }

    /// Applies a pending proposal through the command layer, as one undo step. On any
    /// failure the part is put back as it was.
    pub fn apply(&mut self, doc: &mut Document, id: &str) -> Result<Vec<FeatureId>, String> {
        let i = self.index(id)?;
        self.check_pending(doc, i)?;
        if self.proposals[i].call.is_some() {
            return self.apply_call(doc, id).map(|_| Vec::new());
        }
        let p = &self.proposals[i];
        if p.found.as_ref().is_some_and(|found| *found != crate::script::Found::of(doc)) {
            return Err(format!(
                "{} is out of date: the part changed since the script ran, and it could now change other things than \
                 the card shows. Discard it and ask again.",
                p.id
            ));
        }
        if let Some(builds) = &p.builds {
            doc.reuse_builds_from(&builds.0);
        }
        let depth = doc.undo_depth();
        let lines = p.lines.clone();
        let label = format!("Apply {}: {}", p.id, p.summary);
        let ran = match (&p.script, &p.builds) {
            (Some(script), Some(builds)) => doc
                .adopt(&builds.0, Some(script.clone()), &label)
                .map_err(refusal)
                .map(|()| script.ids().into_iter().map(crate::document::app_id).collect()),
            _ => run_marked(doc, &lines),
        };
        let made: Vec<FeatureId> = match ran {
            Ok(made) => made,
            Err(e) => {
                doc.abandon(depth).ok();
                return Err(e);
            }
        };
        doc.group_undo(depth, label.clone());
        doc.log_note(format!("apply {} \"{}\" ({})", p.id, p.summary, p.origin_text()));
        for line in &lines {
            let (k, v) = line.describe();
            doc.log_note(format!("  {k}: {v}"));
        }
        if let Some(last) = made.iter().rev().find(|f| doc.feature(**f).is_some_and(|f| !f.is_sketch())) {
            doc.selection = Some(Selection::Feature(*last));
        }
        self.proposals[i].status = ProposalStatus::Applied { label, depth: doc.undo_depth(), made: made.clone() };
        self.proposals[i].builds = None;
        Ok(made)
    }

    /// Undoes an applied proposal, if its step is the last one on the undo stack.
    pub fn undo(&mut self, doc: &mut Document, id: &str) -> Result<(), String> {
        let i = self.index(id)?;
        if !self.can_undo(doc, id) {
            return Err(match self.proposals[i].status {
                ProposalStatus::Applied { .. } => {
                    format!("the part changed after {} was applied; undo the later changes first", self.proposals[i].id)
                }
                _ => format!("{} is not applied", self.proposals[i].id),
            });
        }
        doc.undo()?;
        doc.log_note(format!("undo {}", self.proposals[i].id));
        self.proposals[i].status = ProposalStatus::Undone;
        Ok(())
    }

    /// Discards a pending proposal.
    pub fn discard(&mut self, id: &str) -> Result<(), String> {
        let i = self.index(id)?;
        if !self.proposals[i].pending() {
            return Err(format!("{} is not pending", self.proposals[i].id));
        }
        self.proposals[i].status = ProposalStatus::Discarded;
        self.proposals[i].builds = None;
        Ok(())
    }
}

/// Which set of tools a caller gets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surface {
    /// The in-app assistant: read tools, `propose` and `apply`.
    Assistant,
    /// An MCP client: the same, plus every verb as a direct tool, `undo` and `redo`.
    Mcp,
    /// A script reading the part: the MCP tools, with each piece of a divided face named.
    Script,
}

impl Surface {
    fn face_name(self, doc: &Document, face: FaceId) -> Option<String> {
        if self == Surface::Script { name_of_piece(doc, face) } else { name_of_face(doc, face) }
    }
}

/// The command layer as a [`ToolHost`].
pub struct CommandTools<'a> {
    /// The part.
    pub doc: &'a mut Document,
    /// The session's proposals.
    pub book: &'a mut ProposalBook,
    /// Which tools to offer.
    pub surface: Surface,
    /// The open drawing, when this command host has one.
    pub drawing: Option<&'a mut crate::drawing::document::DrawingDoc>,
}

/// What an MCP client is told about this server in `initialize`.
pub const MCP_INSTRUCTIONS: &str = "SolidDraft, a parametric CAD application. The tools drive the open part through \
the same command layer as the ribbon. Units are millimetres, Z is up, and no length or coordinate may exceed 100000. Read the part with model_summary and \
feature; change it with the verb tools (each runs at once as one undo step) or with propose and apply; undo and \
redo step through the undo stack. Entities are named as the interface names them: Boss-Extrude1 for a feature, \
Boss-Extrude1 · End cap for a face, Boss-Extrude1 · Edge 3 for an edge. make_drawing or opening a .dwdrw file \
gives a drawing, which model_summary lists by sheet, view and annotation for the drawing_ tools. Every command of \
the ribbon is a tool here except those that need the window; `soliddraft commands` says why for each.";

/// How agents are told to name entities, for the tools that take names and their errors.
macro_rules! names_help {
    () => {
        "Entities are named as the interface names them: a feature by its tree name (Boss-Extrude1), a face or edge \
         as `<feature> · <label>` (Boss-Extrude1 · End cap, Boss-Extrude1 · Edge 3), a vertex as `<feature> · \
         Vertex <n>`."
    };
}

pub(crate) const NAMES_HELP: &str = names_help!();

/// What the user should know of an import: a repair made when it opened, or what another
/// version of the app saved.
fn import_note(doc: &Document, id: FeatureId) -> Option<Value> {
    if let Some((_, note)) = doc.model().import_notes().into_iter().find(|(import, _)| import.0 == id as u32) {
        return Some(json!(note));
    }
    let record = doc.model().import_record(soliddraft_model::FeatureId(id as u32))?;
    let message = crate::import::report::repair_sentence(record)?;
    Some(json!({ "message": message, "changed": false }))
}

/// The tools whose replies shorten what was read from a file unless `full_report` asks.
const WHOLE_REPORTS: [&str; 4] = ["preview_import", "import_scene", "import_step_assembly", "pmi_list"];

/// The tools for a surface, in the registry's order.
pub fn tool_specs(surface: Surface) -> Vec<ToolSpec> {
    commands::for_agents()
        .filter(|c| surface != Surface::Assistant || c.agents == Agents::Tool)
        .map(CommandSpec::tool_spec)
        .map(|mut spec| {
            // Only for a program reading the file: the assistant has no use for it.
            if surface == Surface::Mcp && spec.name == "feature" {
                spec.input_schema["properties"]["import_evidence"] = soliddraft_assistant::tools::schema::boolean(
                    "For an imported feature, give everything recorded about how its file was read. Replies \
                     otherwise give counts and the worst cases.",
                );
            }
            if surface == Surface::Mcp && WHOLE_REPORTS.contains(&spec.name.as_str()) {
                spec.input_schema["properties"]["full_report"] = soliddraft_assistant::tools::schema::boolean(
                    "Give every entry of what was read from the file, not only counts and the worst cases.",
                );
            }
            spec
        })
        .collect()
}

fn vec3(v: Vec3) -> Value {
    json!([round(v.x as f64), round(v.y as f64), round(v.z as f64)])
}

fn kvec(v: soliddraft_kernel_api::Vec3) -> Value {
    json!([round(v.x), round(v.y), round(v.z)])
}

/// Finds an entity by the name the interface gives it.
pub fn find_entity(doc: &Document, name: &str) -> Option<Selection> {
    let name = name.trim();
    if let Some(f) = doc.features.iter().find(|f| f.name == name) {
        return Some(Selection::Feature(f.id));
    }
    if [crate::document::BODY_NAME, crate::document::SURFACE_BODY_NAME]
        .iter()
        .any(|body| name.eq_ignore_ascii_case(body))
        || doc.display_body().is_some() && name == doc.body_name(doc.active_body)
    {
        return doc.display_body().map(|_| Selection::Body);
    }
    if let Some(face) = face_by_name(doc, name) {
        return Some(Selection::Face(face));
    }
    if let Some(edge) = edge_by_name(doc, name) {
        return Some(Selection::Edge(edge));
    }
    let (feature, label) = split_name(name)?;
    let f = doc.features.iter().find(|f| f.name == feature)?;
    let n: u32 = label.to_ascii_lowercase().strip_prefix("vertex")?.trim().parse().ok()?;
    let key = VertexKey { feature: f.id, index: n.checked_sub(1)? };
    doc.vertex_position(key).map(|_| Selection::Vertex(key))
}

/// Whether an edge is an outside (convex) edge or an inside corner (concave), from the
/// display mesh. One of its faces must be planar: a point of the other face next to the
/// edge lies outside the planar face's plane exactly when the corner is concave.
fn corner(doc: &Document, edge_mid: Vec3, a: FaceId, b: FaceId) -> &'static str {
    let planar = |f: FaceId| doc.named_face(f).is_some_and(|n| n.surface == SurfaceKind::Plane);
    let (a, b) = match (planar(a), planar(b)) {
        (true, _) => (a, b),
        (false, true) => (b, a),
        (false, false) => return "curved",
    };
    let Some(pa) = doc.face_plane(a) else { return "unknown" };
    let na = Vec3::new(pa.normal.x as f32, pa.normal.y as f32, pa.normal.z as f32);
    if planar(b)
        && let Some(pb) = doc.face_plane(b)
        && na.dot(Vec3::new(pb.normal.x as f32, pb.normal.y as f32, pb.normal.z as f32)) > 0.999
    {
        return "smooth";
    }
    let mesh = doc.meshes.keys().next().and_then(|body| doc.readable_mesh(*body));
    let (Some(mesh), Some(pick)) = (mesh, doc.pick_of_face(b)) else { return "unknown" };
    let near = mesh
        .indices
        .as_chunks::<3>()
        .0
        .iter()
        .filter(|t| mesh.face_picks[t[0] as usize] == pick)
        .map(|t| (mesh.positions[t[0] as usize] + mesh.positions[t[1] as usize] + mesh.positions[t[2] as usize]) / 3.0)
        .min_by(|x, y| x.distance(edge_mid).total_cmp(&y.distance(edge_mid)));
    match near {
        Some(c) if (c - edge_mid).dot(na) > 1e-4 => "concave",
        Some(_) => "convex",
        None => "unknown",
    }
}

fn face_json(doc: &Document, face: FaceId, surface: Surface) -> Value {
    let Some(nf) = doc.named_face(face) else { return Value::Null };
    if doc.model().active_field().is_some_and(|f| doc.model().status(f.id).is_some_and(|s| s.is_ok())) {
        // A field's one display region is a placeholder with no measured area or centroid.
        return json!({
            "name": surface.face_name(doc, face),
            "surface": "field display region",
            "accuracy": soliddraft_kernel_api::FaceAccuracy::Unknown,
            "area_mm2": null,
            "centroid": null,
            "measured": "field_mass proves the field's moments; the display region has none",
        });
    }
    let mut v = json!({
        "name": surface.face_name(doc, face),
        "surface": format!("{:?}", nf.surface).to_lowercase(),
        "accuracy": nf.accuracy,
        "import_tolerance": doc.import_face_tolerance(face),
    });
    match doc.face_numbers(face) {
        Ok((area, centroid, estimate)) => {
            v["area_mm2"] = json!(round(area));
            v["centroid"] = json!(vec3(centroid));
            if estimate {
                v["estimate"] = "area_mm2 and centroid are estimates".into();
            }
        }
        Err(why) => {
            v["area_mm2"] = Value::Null;
            v["centroid"] = Value::Null;
            v["not_measured"] = why.into();
        }
    }
    if nf.surface == SurfaceKind::Plane
        && let Some(p) = doc.face_plane(face)
    {
        v["normal"] = kvec(p.normal);
        v["sketch_frame"] = json!({ "origin": kvec(p.origin), "u": kvec(p.x_dir), "v": kvec(p.y_dir()) });
    }
    v
}

fn edge_json(
    doc: &Document,
    edge: soliddraft_kernel_api::EdgeId,
    topology: Option<&soliddraft_kernel_api::Topology>,
    surface: Surface,
) -> Value {
    let Some(ne) = doc.named_edge(edge) else { return Value::Null };
    let mut v = json!({
        "name": name_of_edge(doc, edge),
        "length_mm": round(ne.length),
        "midpoint": vec3(ne.midpoint),
    });
    // The edges listed are those of every body, and `topology` is only the active one's.
    let found = topology.and_then(|t| t.edge(edge)).cloned().or_else(|| {
        doc.model()
            .live_bodies()
            .into_iter()
            .find_map(|(_, body)| doc.kernel().topology(body).ok()?.edge(edge).cloned())
    });
    v["faces"] = json!([]);
    if let Some(info) = found {
        v["faces"] = info.faces.iter().filter_map(|f| surface.face_name(doc, *f)).collect::<Vec<_>>().into();
        match info.faces[..] {
            // The seam of a cylinder or cone joins a face to itself.
            [a, b] if a == b => v["corner"] = "seam".into(),
            [a, b] => v["corner"] = corner(doc, ne.midpoint, a, b).into(),
            [_] => v["corner"] = "seam".into(),
            _ => {}
        }
    }
    v
}

/// Says when the centroids, midpoints and lengths shown come from the display mesh rather
/// than the kernel's proofs, which only `measure` asks for.
fn mark_estimates(v: &mut Value, topology: Option<&soliddraft_kernel_api::Topology>) {
    if let Some(chord) = topology.and_then(|t| t.display_chord_height) {
        v["estimates"] = format!(
            "centroids, midpoints and lengths are estimated from the display mesh, within {chord:.3} mm; measure_entity gives exact edge length or face area; measure reports reference-point offsets"
        )
        .into();
    }
}

fn selection_json(doc: &Document, sel: Selection, surface: Surface) -> Value {
    let Some(info) = doc.describe(sel) else { return Value::Null };
    let topology = doc.display_body().and_then(|b| doc.kernel().topology(b).ok());
    let mut v = match sel {
        Selection::Face(f) => face_json(doc, f, surface),
        Selection::Edge(e) => edge_json(doc, e, topology.as_ref(), surface),
        _ => json!({}),
    };
    if matches!(sel, Selection::Face(_) | Selection::Edge(_)) {
        mark_estimates(&mut v, topology.as_ref());
    }
    if matches!(sel, Selection::Body) && (doc.model().next_body() > 1 || doc.active_body != 0) {
        v["body_id"] = doc.active_body.into();
    }
    v["name"] = info.title.into();
    v["kind"] = match sel {
        Selection::Body => "body",
        Selection::Feature(_) => "feature",
        Selection::Face(_) => "face",
        Selection::Edge(_) => "edge",
        Selection::Vertex(_) => "vertex",
        Selection::Reference(_) => "reference",
    }
    .into();
    v["details"] =
        info.details.into_iter().map(|(k, v)| (k, Value::String(v))).collect::<serde_json::Map<_, _>>().into();
    v
}

fn end_json(v: &mut Value, end: &EndKind) {
    match end {
        EndKind::UpToNext => v["end"] = "up to next".into(),
        EndKind::UpToFace(face) => {
            v["end"] = "up to face".into();
            v["up_to_face"] = face.as_ref().map(|f| f.label.clone()).into();
        }
        EndKind::Blind | EndKind::ThroughAll => {}
    }
}

fn params_json(doc: &Document, kind: &FeatureKind) -> Value {
    let name = |id: FeatureId| doc.feature(id).map(|f| f.name.clone()).unwrap_or_else(|| "missing".into());
    let labels = |refs: &[EdgeRef]| refs.iter().map(|r| r.label.clone()).collect::<Vec<_>>();
    match kind {
        FeatureKind::Combine { operation, tool } => json!({"type":"combine", "operation":operation, "tool_body":tool}),
        FeatureKind::ReferencePlane(p) => json!({"type": "reference_plane", "source": p, "offset": p.offset()}),
        FeatureKind::Sketch(s) => json!({
            "type": "sketch",
            "plane": match &s.plane {
                SketchPlane::Feature { feature, .. } => name(*feature),
                SketchPlane::Reference { plane, .. } => doc.model().datum_name(plane.to_model()).to_owned(),
                other => other.label(),
            },
            "offset": match &s.plane {
                SketchPlane::Face { .. } => None,
                _ => Some(s.plane.offset()),
            },
            "entities": s.sketch.drawn().count(),
            "state": s.sketch.status.label(),
        }),
        FeatureKind::Extrude(p) => {
            let mut v = match p.sketch {
                Some(s) => json!({ "type": "extrude", "sketch": name(s), "depth": p.depth, "flip": p.flip }),
                None => json!({
                    "type": "extrude", "profile": p.profile.summary(), "plane": doc.model().datum_name(p.plane.to_model()), "depth": p.depth, "flip": p.flip,
                }),
            };
            end_json(&mut v, &p.end);
            if let Some(angle) = p.choices.taper {
                v["taper"] = json!(angle);
            }
            if let Some(draft) = p.draft {
                v["draft"] = json!(draft.signed());
            }
            v
        }
        FeatureKind::Cut(p) => {
            let mut v = json!({
                "type": "cut", "sketch": name(p.sketch), "through_all": p.through_all, "depth": p.depth, "flip": p.flip,
            });
            end_json(&mut v, &p.end());
            if let Some(angle) = p.choices.taper {
                v["taper"] = json!(angle);
            }
            if let Some(draft) = p.draft {
                v["draft"] = json!(draft.signed());
            }
            v
        }
        FeatureKind::Loft(l) => json!({"type":"loft", "profiles": l.profiles.iter().map(|p| match p {
            soliddraft_model::LoftProfile::Sketch { feature } => name(feature.0 as u64),
            soliddraft_model::LoftProfile::Face { face } => face.label.clone(),
        }).collect::<Vec<_>>(), "shape":l.shape, "rails": l.rails}),
        FeatureKind::Sweep(s) => {
            let mut v = json!({"type":"sweep","sketch":name(s.sketch.0 as u64),"path":s.path});
            if let Some(guide) = &s.guide {
                v["guide"] = json!(guide);
            }
            if s.twist_deg != 0.0 {
                v["twist_deg"] = json!(s.twist_deg);
            }
            v
        }
        FeatureKind::Revolve(r) => {
            let mut v = json!({"type":"revolve","sketch":name(r.sketch.0 as u64),"axis_origin":r.axis_origin,"axis_direction":r.axis_direction,"angle_deg":r.angle_deg});
            if !r.operation.is_boss() {
                v["cut"] = json!(true);
            }
            v
        }
        FeatureKind::Thread(t) => json!({
            "type": "thread", "edge": t.edge.label, "thread": t.thread.designation(), "size": t.thread.size,
            "pitch": t.thread.pitch, "class": t.thread.class, "length": t.thread.length,
        }),
        FeatureKind::Fillet(p) => json!({ "type": "fillet", "edges": labels(&p.edges), "radius": p.radius }),
        FeatureKind::Chamfer(p) => {
            json!({ "type": "chamfer", "edges": labels(&p.edges), "distance": p.distance, "other_distance": p.other_distance })
        }
        FeatureKind::Hole(h) => {
            let mut v = json!({
                "type": "hole", "face": h.face.label, "holes": h.points.len(), "diameter": h.diameter,
                "depth": match h.specified_depth() {
                    Some(HoleDepth::Blind { depth }) => json!(depth),
                    Some(HoleDepth::Through) => json!("through"),
                    None => json!(h.wizard.as_ref().map(|wizard| wizard.end_condition.label())),
                },
            });
            if let HoleTip::Cone { angle_deg } = h.tip {
                v["tip_angle"] = angle_deg.into();
            }
            match h.head {
                Some(HoleHead::Counterbore { diameter, depth }) => {
                    v["counterbore"] = json!({ "diameter": diameter, "depth": depth });
                }
                Some(HoleHead::Countersink { diameter, angle_deg }) => {
                    v["countersink"] = json!({ "diameter": diameter, "angle": angle_deg });
                }
                None => {}
            }
            if let Some(thread) = &h.thread {
                v["thread"] = json!({
                    "designation": thread.designation(), "size": thread.size, "pitch": thread.pitch,
                    "class": thread.class, "length": thread.length,
                });
            }
            v
        }
        FeatureKind::Pattern(p) => match p.layout {
            PatternSpec::Linear { direction, spacing, count, second } => {
                let mut v = json!({
                    "type": "linear_pattern", "direction": kvec(direction), "spacing": spacing, "count": count, "source":p.source.map(|id| name(id.0 as _)),
                });
                if let Some(row) = second {
                    v["second_direction"] = json!(kvec(row.direction));
                    v["second_spacing"] = json!(row.spacing);
                    v["second_count"] = json!(row.count);
                }
                if !p.skipped.is_empty() {
                    v["skip"] = json!(p.skipped);
                }
                v
            }
            PatternSpec::Circular { axis_origin, axis_direction, count, angle } => json!({
                "type": "circular_pattern", "axis_origin": kvec(axis_origin), "axis_direction": kvec(axis_direction),
                "count": count, "angle": angle, "source":p.source.map(|id| name(id.0 as _)),
            }),
        },
        FeatureKind::Mirror(m) => {
            let features: Vec<_> = m.sources.iter().map(|id| name(id.0 as _)).collect();
            json!({ "type": "mirror", "plane": match &m.plane { PlaneRef::Feature { feature } => name(feature.0 as _), _ => plane_ref_label(&m.plane) }, "keep_original": m.keep_original, "features": features })
        }
        FeatureKind::BaseFlange(b) => sheet::params_json(kind, &name(u64::from(b.sketch.0))),
        FeatureKind::EdgeFlange(_) => sheet::params_json(kind, ""),
        FeatureKind::Parting(p) => {
            let mut said = plastic::parting_line(p, &plane_ref_label(&crate::feature_forms::source_plane(&p.plane)));
            said["type"] = json!("parting_plane");
            said
        }
        FeatureKind::Plastic(part) => plastic::params_json(part),
        FeatureKind::Slot(s) => {
            use soliddraft_model::slot::{SlotEnds, SlotSection};
            let kind = match (s.section, s.ends) {
                (SlotSection::Flat, SlotEnds::Round) => "mounting_slot",
                (SlotSection::Flat, SlotEnds::Square) => "recess",
                (SlotSection::RoundedU { .. }, _) => "rounded_u",
                (SlotSection::HalfRound, _) => "half_round",
            };
            let mut v = json!({
                "type": "slot",
                "plane": match &s.plane { PlaneRef::Feature { feature } => name(feature.0 as _), _ => plane_ref_label(&s.plane) },
                "start": [s.start.u, s.start.v], "end": [s.end.u, s.end.v], "width": s.width, "kind": kind,
            });
            if let soliddraft_kernel_api::HoleDepth::Blind { depth } = s.depth {
                v["depth"] = json!(depth);
            }
            if let SlotSection::RoundedU { radius } = s.section {
                v["radius"] = json!(radius);
            }
            if s.flip {
                v["flip"] = json!(true);
            }
            v
        }
        FeatureKind::Shape(edit) => {
            let mut value = json!(edit);
            value["type"] = edit.kind().name().into();
            value.as_object_mut().unwrap().remove("operation");
            match edit {
                ShapeEdit::Imprint { tool } => {
                    value.as_object_mut().unwrap().remove("tool");
                    value["tool_body"] = json!(tool);
                }
                // `feature` lists the faces a feature made under `faces`.
                ShapeEdit::ImprintPath { faces, .. } => {
                    value.as_object_mut().unwrap().remove("faces");
                    if !faces.is_empty() {
                        value["picked_faces"] = json!(faces.iter().map(|f| &f.label).collect::<Vec<_>>());
                    }
                }
                ShapeEdit::FillFace { face } => {
                    value.as_object_mut().unwrap().remove("face");
                    if let Some(face) = face {
                        value["picked_face"] = json!(face.label);
                    }
                }
                _ => {}
            }
            value
        }
        FeatureKind::Offset(s) => json!({ "type":"offset", "distance":s.distance }),
        FeatureKind::Wrap(w) => json!({
            "type": "wrap", "sketch": name(w.sketch.0 as _), "face": w.face.as_ref().map(|f| &f.label),
            "mode": w.mode, "height": w.height,
        }),
        FeatureKind::Thicken(s) => {
            json!({ "type":"thicken", "faces":s.faces.iter().map(|f| &f.label).collect::<Vec<_>>(), "thickness":s.thickness, "side":s.side })
        }
        FeatureKind::Shell(s) => json!({
            "type": "shell", "open_faces": s.open_faces.picked().iter().map(|f| f.label.clone()).collect::<Vec<_>>(),
            "all_faces": s.open_faces.is_all(), "thickness": s.thickness,
        }),
        FeatureKind::Draft(d) => json!({
            "type": "draft", "faces": d.faces.iter().map(|f| f.label.clone()).collect::<Vec<_>>(),
            "neutral": plane_ref_label(&d.neutral),
            "pull": d.pull.as_ref().map_or_else(|| "neutral plane normal".into(), soliddraft_model::PullRef::label),
            "angle": d.angle, "reverse": d.reverse,
        }),
        FeatureKind::Lattice(l) => json!({
            "type": "lattice", "cell": l.cell, "cell_size_mm": l.cell_size_mm, "radius_mm": l.radius_mm,
            "frame": l.frame, "accuracy_mm": l.accuracy_mm, "min_detail_mm": l.min_detail_mm,
            "display": "unproved preview",
        }),
        FeatureKind::Gyroid(g) => json!({
            "type": "gyroid", "kind": g.kind, "period_mm": g.period_mm, "level": g.level,
            "frame": g.frame, "accuracy_mm": g.accuracy_mm, "min_detail_mm": g.min_detail_mm,
            "display": "unproved preview",
        }),
        FeatureKind::Scan(s) => {
            json!({"source":s.source.name,"sha256":s.source.sha256,"reference":true,"fitted":s.fit.is_some()})
        }
        FeatureKind::DirectFace(d) => json!({"type": "direct_face", "face": d.face, "edit": d.edit}),
        // Counts only: the summary goes with every message, and `feature` answers the cage.
        FeatureKind::Form(f) => json!({"type": "form", "faces": f.cage.faces().len(), "points": f.cage.points().len()}),
        FeatureKind::ImportStep(i) => {
            let mut value = json!({
            "type": match i.format { soliddraft_kernel_api::ImportFormat::Step => "import_step", soliddraft_kernel_api::ImportFormat::Iges => "import_iges", soliddraft_kernel_api::ImportFormat::Mesh => "import_mesh" }, "source_name": i.source_name, "sha256": i.sha256,
            "bytes": i.source.len(), "made_exact": i.prove,
            });
            if let Some(entity) = &i.source_solid {
                value["source_solid"] = entity.clone().into();
            }
            value
        }
    }
}

impl CommandTools<'_> {
    /// The part summary the assistant sees at the start of every message.
    pub fn summary(&self) -> Value {
        let doc = &*self.doc;
        let (lo, hi) = doc.bounds().unwrap_or((Vec3::ZERO, Vec3::ZERO));
        let imported =
            doc.features.iter().any(|f| matches!(&f.kind, FeatureKind::ImportStep(_)) && f.status == FeatureStatus::Ok);
        // A repair smaller than 0.01 mm must remain visible in the imported bounds.
        let bounds = if imported {
            json!({"min": lo.to_array(), "max": hi.to_array()})
        } else {
            json!({"min": vec3(lo), "max": vec3(hi)})
        };
        let proof = doc.proof_state();
        let current = proof.current_proved_display() || (proof.display_only_bound && proof.current_proved_model());
        let mass = if current && doc.model().active_field().is_none() { cached_body_mass(doc) } else { None };
        let body_context = doc.model().next_body() > 1 || doc.active_body != 0;
        let mut summary = json!({
            "part": doc.name,
            "units": "mm",
            "values": crate::grid::tools::values(crate::measure::values(doc), doc.model().values().summary()),
            "configurations": doc.model().configuration_summary(),
            "edit_state": proof,
            "planes": PlaneKind::ALL.map(|p| doc.model().datum_name(p.to_model())),
            "features": doc.features.iter().map(|f| {
                let mut v = params_json(doc, &f.kind);
                if let Some(feature) = doc.model().feature(soliddraft_model::FeatureId(f.id as u32)) {
                    let expressions = doc.model().values().expressions(feature);
                    if !expressions.is_empty() { v["expressions"] = json!(expressions); }
                }
                if body_context { v["body_id"] = f.body_key.into(); }
                v["id"] = f.id.into();
                v["name"] = f.name.clone().into();
                v["status"] = status_text(doc, f.id).into();
                if let FeatureStatus::AnsweredWithinBound(bound) = &f.status {
                    v["answer_bound"] = json!(bound);
                }
                if let Some(display) = doc.display_answer(f.id) {
                    v["display_answer"] = json!(display);
                }
                if let Some(record) = doc.model().import_record(soliddraft_model::FeatureId(f.id as u32)) {
                    v["record"] = crate::brief::record(record);
                }
                if let Some(note) = import_note(doc, f.id) {
                    v["import_note"] = note;
                }
                if let Some(missing) = crate::import::report::undrawn(doc, f.id) {
                    v["not_drawn"] = missing.into();
                }
                if f.via_assistant {
                    v["via_assistant"] = true.into();
                }
                v
            }).collect::<Vec<_>>(),
            "body": {
                "bounding_box": bounds,
                "volume_mm3": null,
                "area_mm2": mass.map(|m| round(m.area)),
                "faces": current.then_some(doc.faces.len()),
                "edges": current.then_some(doc.edges.len()),
            },
            "selection": doc.selection.map(|s| selection_json(doc, s, self.surface)).unwrap_or(Value::Null),
            "pending_proposals": self.book.proposals.iter().filter(|p| p.pending())
                .map(|p| json!({ "id": p.id, "summary": p.summary })).collect::<Vec<_>>(),
            "auto_apply": self.book.auto_apply,
            "undo": doc.undo_label(),
        });
        if let Some(script) = doc.model().script() {
            // The features come from it: an edit changes its text too.
            summary["script"] = json!({ "name": script.name, "lines": script.source.lines().count() });
        }
        if let Some(mass) = mass {
            mass.volume.rounded(round).write(&mut summary["body"], "volume_mm3");
        }
        if let Some(accuracy) = doc.display_body().and_then(|body| crate::fit::json(doc, body)) {
            summary["body"]["accuracy"] = accuracy;
        }
        if body_context {
            let named = |(key, body): &(u32, soliddraft_kernel_api::BodyId)| {
                let mut named = json!({"id":key,"name":doc.body_name(*key)});
                if let Some(accuracy) = crate::fit::json(doc, *body) {
                    named["accuracy"] = accuracy;
                }
                named
            };
            summary["bodies"] = doc.model().live_bodies().iter().map(named).collect();
            summary["active_body"] = doc.active_body.into();
        }
        summary
    }

    fn feature(&self, name: &str, evidence: bool) -> Result<Value, String> {
        let doc = &*self.doc;
        let id = feature_by_name(doc, name)?;
        let f = doc.feature(id).expect("found by name");
        let mut v = params_json(doc, &f.kind);
        if doc.model().next_body() > 1 || doc.active_body != 0 {
            v["body_id"] = f.body_key.into();
        }
        v["name"] = f.name.clone().into();
        v["status"] = status_text(doc, id).into();
        if let FeatureKind::Form(form) = &f.kind {
            v["cage"] = json!(form.cage);
        }
        if let Some(record) = doc.model().import_record(soliddraft_model::FeatureId(id as u32)) {
            v["record"] = if evidence { json!(record) } else { crate::brief::record(record) };
        }
        if evidence
            && let FeatureKind::ImportStep(import) = &f.kind
            && v["record"]["tolerant"].is_object()
            && let Some(samples) = doc.kernel().import_evidence(&import.sha256, import.pose.as_ref())
        {
            v["record"]["tolerant"]["native"] = samples;
        }
        if let Some(note) = import_note(doc, id) {
            v["import_note"] = note;
        }
        if let Some(missing) = crate::import::report::undrawn(doc, id) {
            v["not_drawn"] = missing.into();
        }
        if let Some(accuracy) = f.body.and_then(|body| crate::fit::json(doc, body)) {
            v["accuracy"] = accuracy;
        }
        let topology = doc.display_body().and_then(|b| doc.kernel().topology(b).ok());
        // A fillet's or chamfer's own edges are gone from the body it made; keep their names
        // beside the edges it made, so an edit can name them.
        if matches!(f.kind, FeatureKind::Fillet(_) | FeatureKind::Chamfer(_)) {
            v["picked_edges"] = v["edges"].take();
        }
        v["faces"] = doc.faces.iter().filter(|x| x.feature == id).map(|x| face_json(doc, x.id, self.surface)).collect();
        v["edges"] = doc
            .edges
            .iter()
            .filter(|x| x.feature == id)
            .map(|x| edge_json(doc, x.id, topology.as_ref(), self.surface))
            .collect();
        mark_estimates(&mut v, topology.as_ref());
        if let FeatureKind::Sketch(s) = &f.kind {
            v["dimensions"] = dimensions(&s.sketch)
                .enumerate()
                .map(|(i, c)| json!({ "number": i + 1, "kind": dimension_kind(c), "value": c.display_value(&s.sketch), "reference":c.is_reference() }))
                .collect();
        }
        if let Some(plane) = f.plane {
            v["sketch_frame"] = json!({
                "origin": kvec(plane.origin), "normal": kvec(plane.normal), "u": kvec(plane.x_dir), "v": kvec(plane.y_dir()),
            });
        }
        Ok(v)
    }

    /// Of the feature called `name`, or of the part's body without one.
    fn mass_properties(&self, name: Option<&str>) -> Result<Value, String> {
        let doc = &*self.doc;
        let id = match name {
            Some(name) => feature_by_name(doc, name)?,
            None => doc.display_index().map(|last| doc.features[last].id).ok_or("the part has no body to measure")?,
        };
        let name = doc.feature(id).map_or("", |f| f.name.as_str());
        let mass = doc.measure_mass(id).map_err(|why| format!("`{name}` has no volume or mass to give: {why}"))?;
        let mut result = json!({
            "feature": name,
            "volume_mm3": null,
            "area_mm2": round(mass.area),
            "centre_of_mass": kvec(mass.centroid),
            "mass_error": crate::measure::mass::error_words(&mass),
        });
        mass.volume.rounded(round).write(&mut result, "volume_mm3");
        if let Some(accuracy) = doc.feature(id).and_then(|f| f.body).and_then(|body| crate::fit::json(doc, body)) {
            result["accuracy"] = accuracy;
        }
        if let Some(inertia) = mass.inertia {
            result["inertia_mm5"] = json!(inertia);
        }
        Ok(result)
    }

    fn propose(&mut self, input: &Value, caller: &Caller) -> Result<Value, String> {
        let lines: Vec<Line> =
            serde_json::from_value(input["commands"].clone()).map_err(|e| format!("bad commands: {e}"))?;
        self.propose_lines(input["summary"].as_str().unwrap_or_default(), lines, caller, true)
    }

    fn propose_lines(
        &mut self,
        summary: &str,
        lines: Vec<Line>,
        caller: &Caller,
        preview: bool,
    ) -> Result<Value, String> {
        let (id, effect) = self.book.propose(self.doc, summary, lines, caller.clone(), preview)?;
        self.proposed(id, effect, caller)
    }

    /// Records a clean script run as `propose` does its lines.
    pub(crate) fn propose_script(
        &mut self,
        summary: &str,
        tried: crate::script::Tried,
        report: &Value,
        caller: &Caller,
    ) -> Result<Value, String> {
        let id = self.book.propose_script(self.doc, summary, tried, report, caller.clone());
        self.proposed(id, Value::Null, caller)
    }

    /// What the proposer hears: the card waits for the user, or it is applied.
    fn proposed(&mut self, id: String, effect: Value, caller: &Caller) -> Result<Value, String> {
        let auto = match caller {
            Caller::Assistant { .. } => self.book.auto_apply,
            Caller::Mcp { .. } => false,
        };
        if auto {
            let made = self.book.apply(self.doc, &id)?;
            return Ok(json!({
                "proposal_id": id, "status": "applied", "effect": effect,
                "made": self.names(&made),
                "note": "Auto-apply is on, so the proposal was applied. The user can undo it from its card.",
            }));
        }
        Ok(json!({
            "proposal_id": id,
            "status": "pending",
            "effect": effect,
            "note": match caller {
                Caller::Assistant { .. } => "The user now sees a card with Preview, Apply and Discard. Do not call apply; tell the user what the proposal does.",
                Caller::Mcp { .. } => "Call apply with this id to run it.",
            },
        }))
    }

    /// A manufacturing information change from the assistant: a card the user applies,
    /// or the change itself when auto-apply is on. The package writes files, which only
    /// the app does, so it stays a card here (see `pmi::assistant::apply_package`).
    fn propose_call(&mut self, tool: &str, input: &Value, caller: &Caller) -> Result<Value, String> {
        let call = ProposedCall { tool: tool.to_owned(), input: input.clone() };
        let needs_user = crate::pmi::assistant::requires_user(&call);
        let (id, effect) = self.book.propose_call(self.doc, call, caller.clone())?;
        let auto = matches!(caller, Caller::Assistant { .. }) && self.book.auto_apply;
        if auto && tool != crate::pmi::assistant::PACKAGE && !needs_user {
            let answer = self.book.apply_call(self.doc, &id)?;
            return Ok(json!({
                "proposal_id": id, "status": "applied", "effect": effect, "answer": answer,
                "note": "Auto-apply is on, so the change was applied. The user can undo it from its card.",
            }));
        }
        Ok(json!({
            "proposal_id": id,
            "status": "pending",
            "effect": effect,
            "note": "The user now sees a card with Apply and Discard. Nothing changes until they apply it; tell them \
                     what it does.",
        }))
    }

    fn apply(&mut self, id: &str, caller: &Caller) -> Result<Value, String> {
        if matches!(caller, Caller::Assistant { .. })
            && (!self.book.auto_apply
                || self
                    .book
                    .get(id)
                    .and_then(|proposal| proposal.call.as_ref())
                    .is_some_and(crate::pmi::assistant::requires_user))
        {
            return Err("only the user can apply proposals in this session: they apply it from its card. \
                        Tell them the proposal is ready."
                .into());
        }
        let made = self.book.apply(self.doc, id)?;
        Ok(json!({ "proposal_id": id, "status": "applied", "made": self.names(&made) }))
    }

    fn edit_dimension(&mut self, input: &Value) -> Result<Value, String> {
        let name = input["sketch"].as_str().unwrap_or_default();
        let number = input["dimension"].as_u64().unwrap_or(0) as usize;
        let value = input["value"].as_f64().ok_or("the value must be a finite number")?;
        let command = dimension_command(self.doc, name, number, value)?;
        self.doc.apply(command).map_err(refusal)?;
        Ok(json!({ "sketch": name, "dimension": number, "value": value }))
    }

    fn value_command(&mut self, name: &str, input: &Value) -> Result<Value, String> {
        let command = value_command(self.doc, name, input)?;
        self.doc.apply(command).map_err(refusal)?;
        Ok(self.summary())
    }

    fn names(&self, ids: &[FeatureId]) -> Vec<String> {
        ids.iter().filter_map(|id| self.doc.feature(*id)).map(|f| f.name.clone()).collect()
    }
}

impl ToolHost for CommandTools<'_> {
    fn tools(&self) -> Vec<ToolSpec> {
        tool_specs(self.surface)
    }

    fn call(&mut self, name: &str, input: Value, caller: &Caller) -> ToolOutput {
        let drawing_key = self.drawing.as_deref().map(|d| d.journal_key());
        let journal = self.doc.model().journal_command(|| {
            json!({
                "op":"tool", "name":name, "input":input,
                "assistant":matches!(caller, Caller::Assistant { .. }),
                "auto_apply":self.book.auto_apply,
                "drawing":drawing_key,
                "surface":if self.surface == Surface::Assistant {"assistant"} else {"mcp"}
            })
        });
        let mcp = self.surface != Surface::Assistant;
        let mut picture = None;
        let result = match name {
            "run_script" => crate::script::tools::run(self, &input, caller).map(|(report, png)| {
                picture = png;
                report
            }),
            "document_command" if mcp => input["command_json"]
                .as_str()
                .ok_or_else(|| "missing command_json".to_owned())
                .and_then(|s| serde_json::from_str(s).map_err(|e| format!("bad command JSON: {e}")))
                .and_then(|command| self.doc.run_journal_command(command))
                .map(|()| json!({"status":"applied"})),
            "drawing_command" if mcp => (|| {
                let command = serde_json::from_str(input["command_json"].as_str().ok_or("missing command_json")?)
                    .map_err(|e| format!("bad command JSON: {e}"))?;
                let drawing = self.drawing.as_deref_mut().ok_or("no open drawing")?;
                let part = crate::drawing::part::PartContext::new(self.doc);
                drawing.run_journal_command(command, part.as_ref())?;
                Ok(json!({"status":"applied"}))
            })(),
            "preview_import" if mcp => (|| {
                let preview = crate::import::Preview::read_source(self.doc, &crate::import::source_path(&input)?, crate::import::source_format(&input)?)?;
                let preview = if let Some(feature) = input["feature"].as_str() { preview.replacing(self.doc, feature_by_name(self.doc, feature)?)? } else { preview };
                let review = preview.summary();
                Ok(if input["full_report"] == true { review } else { crate::brief::review(review) })
            })(),
            "import_step" | "import_iges" | "import_mesh" | "replace_import" if mcp => (|| {
                let expected = input["preview_token"]
                    .as_str()
                    .filter(|token| !token.is_empty())
                    .ok_or("preview_token is required; review the source with preview_import first")?;
                let replacement = if name == "replace_import" { Some(feature_by_name(self.doc, input["feature"].as_str().ok_or("Choose the imported feature to replace.")?)?) } else { None };
                if replacement.is_none() && input.get("feature").is_some() { return Err("Use replace_import to replace an existing feature.".into()); }
                let format = match name {
                    "import_iges" => soliddraft_kernel_api::ImportFormat::Iges,
                    "import_mesh" => soliddraft_kernel_api::ImportFormat::Mesh,
                    "replace_import" => crate::import::source_format(&input)?,
                    _ => soliddraft_kernel_api::ImportFormat::Step,
                };
                if input.get("format").is_some() && crate::import::source_format(&input)? != format {
                    return Err("The source format does not match the import command. Review the correct format first.".into());
                }
                let preview = crate::import::Preview::read_source(self.doc, &crate::import::source_path(&input)?, format)?;
                let preview = if let Some(id) = replacement { preview.replacing(self.doc, id)? } else { preview };
                if preview.token() != expected {
                    return Err(
                        "the source or the part changed since review; run preview_import again".into()
                    );
                }
                self.doc.pmi_import = None;
                crate::import::commit(self.doc, &preview)?;
                let mut summary = self.summary();
                if let Some(report) = &self.doc.pmi_import {
                    summary["manufacturing_information"] =
                        json!({ "summary": crate::pmi::import_summary(report), "report": crate::brief::pmi_report(report) });
                }
                Ok(summary)
            })(),
            "make_exact" if mcp => (|| {
                let id = feature_by_name(self.doc, input["feature"].as_str().unwrap_or_default())?;
                let command = crate::import::exact_command(self.doc, id)?;
                self.doc.apply_form(command)?;
                Ok(self.summary())
            })(),
            "model_summary" => Ok(self.summary()),
            "feature" => {
                self.feature(input["name"].as_str().unwrap_or_default(), input["import_evidence"] == true)
            }
            "mass_properties" => self.mass_properties(input["name"].as_str()),
            // The app answers these from its open assembly; a part's tools have none.
            "assembly_mass_properties" | "assembly_bom" | "assembly_robot" | "assembly_parts" | "assembly_replace"
            | "assembly_mirror" | "assembly_pattern" | "assembly_delete_pattern" | "assembly_hole_series"
            | "assembly_cut" | "assembly_delete_cut" | "assembly_suppress_cut" | "assembly_write_holes" => {
                Err("no assembly is open".into())
            }
            "field_mass" => self
                .doc
                .model()
                .field_mass(&soliddraft_kernel_api::FieldMassAccuracy::default())
                .map_err(refusal)
                .map(|mass| json!({ "field_mass": mass, "density": "unit", "units": { "volume": "mm3", "centroid": "mm", "inertia": "mm5" } })),
            "selection" => Ok(json!({
                "selection": self.doc.selection.map(|s| selection_json(self.doc, s, self.surface)).unwrap_or(Value::Null)
            })),
            "flat_pattern" => sheet::flat_pattern(self.doc).map_err(refusal),
            "draft_check" => plastic::draft_check(self.doc, input["angle"].as_f64()).map_err(refusal),
            "measure_entity" | "track" | "measure" => crate::measure::tools::call(self.doc, name, &input),
            change if !mcp && crate::pmi::assistant::CHANGES.contains(&change) => self.propose_call(change, &input, caller),
            "pmi_recognise" | "pmi_interview" | "pmi_list" | "pmi_add" | "pmi_answer" | "pmi_remove" | "pmi_notes"
            | "pmi_stack" | "pmi_update_step" | "export_3d_pdf" | "export_qif" => {
                let ran = crate::pmi::tools::run(self.doc, name, &input).expect("a manufacturing information tool");
                ran.map_err(refusal)
            }
            "propose" => self.propose(&input, caller),
            "apply" => self.apply(input["proposal_id"].as_str().unwrap_or_default(), caller),
            "rollback" if mcp => (|| {
                self.doc.rollback = match input["before"].as_str() {
                    Some(name) => {
                        let id = feature_by_name(self.doc, name)?;
                        Some(self.doc.index_of(id).ok_or("feature disappeared")?)
                    }
                    None => None,
                };
                self.doc.rebuild()?;
                Ok(json!({"before":input["before"]}))
            })(),
            "undo" if mcp => self.doc.undo().map(|label| json!({ "undone": label, "undo": self.doc.undo_label() })),
            "rename" if mcp => (|| {
                let name = input["name"].as_str().unwrap_or_default().trim();
                let command = rename_command(self.doc, input["feature"].as_str().unwrap_or_default(), name)?;
                self.doc.apply(command).map_err(refusal)?;
                Ok(json!({ "renamed": name }))
            })(),
            "rename_plane" if mcp => (|| {
                let requested = input["plane"].as_str().unwrap_or_default();
                let plane =
                    datum_by_name(self.doc, requested).ok_or_else(|| format!("no plane named `{requested}`"))?;
                let name = input["name"].as_str().unwrap_or_default().trim().to_owned();
                self.doc.apply(Command::RenamePlane { plane, name: name.clone() }).map_err(refusal)?;
                Ok(json!({ "renamed_plane": name }))
            })(),
            "set_value" | "rename_value" | "drive" if mcp => self.value_command(name, &input),
            "edit_dimension" if mcp => self.edit_dimension(&input),
            "save" if mcp => (|| {
                let path = part_path(&input)?;
                // The part file alone: no backups or recent-file list, which belong to the user's session.
                let name = self.doc.saved_name(&path);
                let bytes = crate::journal::save_part(self.doc, &path, &name)?;
                self.doc.saved_by_tool(&path, &name);
                self.doc.saved();
                let mut said = json!({ "saved": path });
                let model = self.doc.model();
                // A part still building is one in a running window, which must not wait here
                // for a second build of it.
                if model.is_dirty() {
                    said["warning"] =
                        "the part was still building. Save again once it is built to learn whether the file opens the same"
                            .into();
                } else if model.may_be_slow_to_open()
                    && let Some(problem) = model.open_check().problem(&bytes, crate::startup::kernel())
                {
                    said["warning"] = problem.into();
                }
                Ok(said)
            })(),
            "open" if mcp => (|| {
                let path = part_path(&input)?;
                let mut doc = crate::journal::open_part(&path, self.doc.kernel().clone(), Some(self.doc.model()))?;
                doc.path = Some(path.clone());
                *self.doc = doc;
                Ok(json!({ "opened": path }))
            })(),
            "delete_feature" | "suppress" | "grade_field" if mcp => {
                let mut line = input.clone();
                line["op"] = json!(name);
                serde_json::from_value::<Line>(line)
                    .map_err(|e| format!("bad input: {e}"))
                    .and_then(|line| run_lines(self.doc, &[line]).map(|_| self.summary()))
            }
            "redo" if mcp => self.doc.redo().map(|label| json!({ "redone": label })),
            verb if mcp && commands::verbs().any(|v| v.id == verb) => {
                let mut line = input.clone();
                line["op"] = json!(verb);
                match serde_json::from_value::<Line>(line) {
                    Ok(line) => {
                        let (k, v) = line.describe();
                        // Applied at once, so no card shows a preview of it.
                        self.propose_lines(&format!("{k}: {v}"), vec![line], caller, false).and_then(|r| {
                            let id = r["proposal_id"].as_str().unwrap_or_default().to_owned();
                            self.apply(&id, caller).map(|mut a| {
                                a["effect"] = r["effect"].clone();
                                a
                            })
                        })
                    }
                    Err(e) => Err(format!("bad input: {e}")),
                }
            }
            other => Err(format!("unknown tool `{other}`")),
        };
        let result = journal.finish(result);
        if name == "open" && result.is_ok() {
            self.doc.model().journal_key();
        }
        match result {
            Ok(v) => ToolOutput {
                image: picture.map(|png| soliddraft_assistant::tools::base64(&png)),
                ..ToolOutput::json(&v)
            },
            Err(e) => ToolOutput::error(e),
        }
    }
}

/// The sample L-bracket before the assistant's three exchanges: a 120 × 90 × 10 base
/// plate from the origin, a 10 mm flange 60 mm tall along its front edge, and a Ø24
/// boss with a Ø12 bore. The fillet, the hole pattern and the slot are left for the
/// assistant.
pub fn board_bracket() -> Document {
    let mut doc = Document::new("Part1", crate::startup::kernel());
    let rect =
        |center: Point, width: f64, height: f64| Shape::Rectangle { center: OnPlane::World(center), width, height };
    let circle = |center: Point, diameter: f64| Shape::Circle { center: OnPlane::World(center), diameter };
    let steps = [
        vec![
            Line::Sketch { plane: "top".into(), offset: 0.0, shapes: vec![rect([60.0, 45.0, 0.0], 120.0, 90.0)] },
            Line::Extrude {
                sketch: "previous".into(),
                depth: 10.0,
                flip: false,
                up_to_next: false,
                up_to_face: None,
                taper: None,
                merge: None,
            },
        ],
        vec![
            Line::Sketch { plane: "front".into(), offset: 0.0, shapes: vec![rect([60.0, 0.0, 30.0], 120.0, 60.0)] },
            Line::Extrude {
                sketch: "previous".into(),
                depth: 10.0,
                flip: true,
                up_to_next: false,
                up_to_face: None,
                taper: None,
                merge: None,
            },
        ],
        vec![
            Line::Sketch {
                plane: "Boss-Extrude1 · End cap".into(),
                offset: 0.0,
                shapes: vec![circle([85.0, 55.0, 10.0], 24.0)],
            },
            Line::Extrude {
                sketch: "previous".into(),
                depth: 24.0,
                flip: false,
                up_to_next: false,
                up_to_face: None,
                taper: None,
                merge: None,
            },
        ],
        vec![
            Line::Sketch {
                plane: "Boss-Extrude3 · End cap".into(),
                offset: 0.0,
                shapes: vec![circle([85.0, 55.0, 34.0], 12.0)],
            },
            Line::Cut {
                sketch: "previous".into(),
                through_all: true,
                depth: 1.0,
                flip: false,
                up_to_next: false,
                up_to_face: None,
                taper: None,
            },
        ],
    ];
    for lines in steps {
        run_lines(&mut doc, &lines).expect("the sample bracket builds");
    }
    doc.selection = None;
    doc
}

fn chamfer_size(distance: f64, other: Option<f64>) -> String {
    match other {
        Some(other) => format!("{} × {}", fmt_mm(distance), fmt_mm(other)),
        None => fmt_mm(distance),
    }
}

/// A mirrored feature stays beside its original, unlike a body, which can be moved across.
fn added_beside(mirror: &soliddraft_model::MirrorFeature) -> Result<(), String> {
    if mirror.sources.is_empty() || mirror.keep_original {
        return Ok(());
    }
    Err("A mirrored feature is added beside its original, so give keep_original true".into())
}

fn mirror_sources(doc: &Document, features: &[String]) -> Result<Vec<soliddraft_model::FeatureId>, String> {
    let source = |name: &String| {
        let id = feature_by_name(doc, name)?;
        if !doc.feature(id).is_some_and(|f| f.kind.to_model().can_mirror_feature()) {
            return Err(format!("{name} cannot be mirrored: select a boss, cut, hole, chamfer or round"));
        }
        Ok(soliddraft_model::FeatureId(id as u32))
    };
    features.iter().map(source).collect()
}

fn pattern_source(doc: &Document, source: Option<&str>) -> Result<Option<soliddraft_model::FeatureId>, String> {
    let Some(source) = source.filter(|name| !name.eq_ignore_ascii_case("body")) else { return Ok(None) };
    let id = feature_by_name(doc, source)?;
    let kind = doc.feature(id).map(|f| &f.kind);
    if matches!(kind, Some(FeatureKind::Plastic(_))) {
        return Err(soliddraft_kernel_api::cannot(
            format!("{source} is a plastic part feature and cannot be patterned"),
            "add one at each place instead",
        ));
    }
    if !kind.is_some_and(|kind| kind.to_model().can_pattern_feature()) {
        return Err("Select a boss, cut, hole or local face feature to pattern".into());
    }
    Ok(Some(soliddraft_model::FeatureId(id as u32)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use soliddraft_assistant::tools::{call_checked, check_strict};
    use soliddraft_kernel_api::{
        BodyId, BooleanOp, EdgeId, EdgePolyline, Extrude, HistoryRecord, KernelResult, MassProperties, Mesh, OpResult,
        OpTag, Profile, Revolve, TessellationParams, Topology, Validation,
    };

    fn assistant() -> Caller {
        Caller::Assistant { prompt: "add holes".into(), model: soliddraft_assistant::DEFAULT_MODEL.into() }
    }

    #[test]
    fn every_schema_is_strict_and_within_the_limits() {
        for surface in [Surface::Assistant, Surface::Mcp] {
            for t in tool_specs(surface) {
                check_strict(&t.input_schema).unwrap_or_else(|e| panic!("{}: {e}", t.name));
            }
        }
        let tools = tool_specs(Surface::Assistant);
        assert!(tools.len() <= 20, "strict tools per request");
        let text = serde_json::to_string(&tools.iter().map(|t| &t.input_schema).collect::<Vec<_>>()).unwrap();
        assert!(text.matches("anyOf").count() <= 16, "union parameters");
    }

    #[test]
    fn revolve_axes_still_require_three_components() {
        for field in ["axis_origin", "axis_direction"] {
            for malformed in [json!([]), json!([0, 1]), json!([0, 1, 0, 0])] {
                let mut input = json!({"op":"revolve", "sketch":"Sketch1",
                    "axis_origin":[0,0,0], "axis_direction":[0,1,0], "angle_deg":360});
                input[field] = malformed;
                assert!(serde_json::from_value::<Line>(input).is_err(), "{field} requires exactly three components");
            }
        }
    }

    #[test]
    fn the_tool_lists_come_from_the_registry() {
        let names = |s: Surface| tool_specs(s).into_iter().map(|t| t.name).collect::<Vec<_>>();
        let assistant: Vec<&str> = commands::all().iter().filter(|c| c.agents == Agents::Tool).map(|c| c.id).collect();
        assert_eq!(names(Surface::Assistant), assistant);
        let mcp: Vec<&str> = commands::for_agents().map(|c| c.id).collect();
        assert_eq!(names(Surface::Mcp), mcp);
        for t in tool_specs(Surface::Mcp) {
            let c = commands::get(&t.name).unwrap();
            assert!(t.description.starts_with(c.doc), "{}: the description starts with the registry's doc", t.name);
        }
        for name in ["model_summary", "feature", "selection", "measure", "propose", "apply", "undo", "redo"] {
            assert!(names(Surface::Mcp).iter().any(|n| n == name), "MCP lists {name}");
        }
        assert!(!names(Surface::Assistant).iter().any(|n| n == "undo" || n == "extrude"));
    }

    #[test]
    fn the_board_bracket_builds() {
        let doc = board_bracket();
        let names: Vec<&str> = doc.features.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "Sketch1",
                "Boss-Extrude1",
                "Sketch2",
                "Boss-Extrude2",
                "Sketch3",
                "Boss-Extrude3",
                "Sketch4",
                "Cut-Extrude1"
            ]
        );
        assert!(
            doc.features.iter().all(|f| f.status == FeatureStatus::Ok),
            "{:?}",
            doc.features.iter().map(|f| (&f.name, &f.status)).collect::<Vec<_>>()
        );
        let v = doc.kernel().mass_properties(doc.display_body().unwrap()).unwrap().volume.without_mark();
        let pi = std::f64::consts::PI;
        let expected = 120.0 * 90.0 * 10.0 + 120.0 * 10.0 * 50.0 + pi * 144.0 * 24.0 - pi * 36.0 * 34.0;
        assert!((v - expected).abs() < 50.0, "volume {v}, expected {expected}");
    }

    #[test]
    fn assistant_values_require_a_proposal_and_explicit_apply() {
        let mut doc = Document::new("Part1", crate::startup::kernel());
        let mut book = ProposalBook::default();
        let mut tools = CommandTools { doc: &mut doc, book: &mut book, surface: Surface::Assistant, drawing: None };
        let arguments = json!({"name":"plate_w","expression":"140"});
        assert!(call_checked(&mut tools, "set_value", arguments, &assistant()).is_error);
        let proposed = call_checked(
            &mut tools,
            "propose",
            json!({
                "summary":"Name the width", "commands":[{"op":"set_value","name":"plate_w","expression":"140"}]
            }),
            &assistant(),
        );
        assert!(!proposed.is_error, "{}", proposed.content);
        assert!(tools.doc.model().values().is_empty());
        assert!(call_checked(&mut tools, "apply", json!({"proposal_id":"P1"}), &assistant()).is_error);
        assert!(tools.doc.model().values().is_empty());
        tools.book.apply(tools.doc, "P1").unwrap();
        assert_eq!(tools.doc.model().values().summary()[0]["value"], json!(140.0));
    }

    #[test]
    fn propose_apply_undo_is_one_step() {
        let mut doc = board_bracket();
        let mut book = ProposalBook::default();
        let before = doc.features.len();
        let depth = doc.undo_depth();
        let volume_before = doc.kernel().mass_properties(doc.display_body().unwrap()).unwrap().volume.without_mark();
        let mut tools = CommandTools { doc: &mut doc, book: &mut book, surface: Surface::Assistant, drawing: None };
        let input = json!({
            "summary": "Four Ø9 holes on 90 × 44",
            "commands": [
                { "op": "sketch", "plane": "Boss-Extrude1 · End cap", "shapes": [
                    { "shape": "circle", "center": [15, 28, 10], "diameter": 9 },
                    { "shape": "circle", "center": [105, 28, 10], "diameter": 9 },
                    { "shape": "circle", "center": [15, 72, 10], "diameter": 9 },
                    { "shape": "circle", "center": [105, 72, 10], "diameter": 9 }
                ]},
                { "op": "cut", "sketch": "previous", "through_all": true, "depth": 10, "flip": false }
            ]
        });
        let out = call_checked(&mut tools, "propose", input, &assistant());
        assert!(!out.is_error, "{}", out.content);
        let v: Value = serde_json::from_str(&out.content).unwrap();
        assert_eq!(v["effect"]["features_added"], json!(["Sketch5", "Cut-Extrude2"]));
        assert_eq!(tools.doc.features.len(), before, "proposing changes nothing");
        assert!(tools.book.get("P1").unwrap().preview.result.is_some());

        assert!(call_checked(&mut tools, "apply", json!({ "proposal_id": "P1" }), &assistant()).is_error);
        tools.book.apply(tools.doc, "P1").unwrap();
        let volume_after =
            tools.doc.kernel().mass_properties(tools.doc.display_body().unwrap()).unwrap().volume.without_mark();
        let removed = volume_before - volume_after;
        assert!((removed - 4.0 * std::f64::consts::PI * 4.5 * 4.5 * 10.0).abs() < 5.0, "removed {removed}");
        assert_eq!(tools.doc.features.len(), before + 2);
        assert_eq!(tools.doc.undo_depth(), depth + 1, "one undo step");
        assert!(tools.doc.features.iter().rev().take(2).all(|f| f.via_assistant));
        let log = tools.doc.command_log().join("\n");
        let model = format!("model {}", soliddraft_assistant::DEFAULT_MODEL);
        assert!(log.contains("prompt \"add holes\"") && log.contains(&model), "{log}");
        tools.book.undo(tools.doc, "P1").unwrap();
        assert_eq!(tools.doc.features.len(), before);
        assert_eq!(tools.book.status(tools.doc, "P1"), Some(ProposalStatus::Undone));
    }

    #[test]
    fn unresolved_references_are_rejected_before_preview() {
        let mut doc = board_bracket();
        let mut book = ProposalBook::default();
        let mut tools = CommandTools { doc: &mut doc, book: &mut book, surface: Surface::Assistant, drawing: None };
        for (commands, expect) in [
            (json!([{ "op": "fillet", "edges": ["Boss-Extrude2 · Edge 99"], "radius": 8 }]), "no edge named"),
            (json!([{ "op": "delete_feature", "feature": "Fillet9" }]), "no feature named `Fillet9`"),
            (
                json!([{ "op": "cut", "sketch": "previous", "through_all": true, "depth": 1, "flip": false }]),
                "previous",
            ),
            (
                json!([{ "op": "sketch", "plane": "top", "shapes": [{ "shape": "circle", "center": [0, 0, 5], "diameter": 4 }] }]),
                "off the sketch plane",
            ),
        ] {
            let out =
                call_checked(&mut tools, "propose", json!({ "summary": "x", "commands": commands }), &assistant());
            assert!(out.is_error && out.content.contains(expect), "{expect}: {}", out.content);
        }
        assert!(tools.book.proposals.is_empty());
    }

    #[test]
    fn the_inside_corner_reads_as_concave() {
        let mut doc = board_bracket();
        let mut book = ProposalBook::default();
        let tools = CommandTools { doc: &mut doc, book: &mut book, surface: Surface::Assistant, drawing: None };
        let all: Vec<Value> = tools
            .doc
            .features
            .iter()
            .flat_map(|f| tools.feature(&f.name, false).unwrap()["edges"].as_array().cloned().unwrap_or_default())
            .collect();
        let inside: Vec<&Value> = all.iter().filter(|e| e["corner"] == "concave").collect();
        let long: Vec<&&Value> = inside.iter().filter(|e| e["length_mm"].as_f64() == Some(120.0)).collect();
        assert_eq!(long.len(), 1, "{inside:#?}");
        assert_eq!(long[0]["midpoint"], json!([60.0, 10.0, 10.0]));
        // The bore's rims are outside edges; the boss's foot on the plate is an inside corner.
        let of = |name: &str| tools.feature(name, false).unwrap()["edges"].as_array().cloned().unwrap_or_default();
        let bore = of("Cut-Extrude1");
        assert!(bore.iter().filter(|e| e["corner"] == "convex").count() >= 2, "{bore:#?}");
        assert!(bore.iter().all(|e| e["corner"] == "convex" || e["corner"] == "seam"), "{bore:#?}");
        let foot: Vec<Value> =
            of("Boss-Extrude3").into_iter().filter(|e| e["midpoint"][2].as_f64() == Some(10.0)).collect();
        assert!(!foot.is_empty() && foot.iter().all(|e| e["corner"] == "concave"), "{foot:#?}");
    }

    #[test]
    fn mcp_verbs_run_directly_and_undo() {
        use soliddraft_kernel_api::counting::{Counting, Work};
        let kernel = std::sync::Arc::new(Counting::new(crate::startup::kernel()));
        let mut doc = Document::new("Part1", kernel.clone());
        let mut book = ProposalBook::default();
        let mut tools = CommandTools { doc: &mut doc, book: &mut book, surface: Surface::Mcp, drawing: None };
        let mcp = Caller::Mcp { client: "test".into() };
        let out = call_checked(
            &mut tools,
            "sketch",
            json!({ "plane": "top", "shapes": [{ "shape": "rectangle", "center": [0, 0, 0], "width": 40, "height": 30 }] }),
            &mcp,
        );
        assert!(!out.is_error, "{}", out.content);
        kernel.take();
        let out = call_checked(&mut tools, "extrude", json!({ "sketch": "Sketch1", "depth": 10, "flip": false }), &mcp);
        assert!(!out.is_error, "{}", out.content);
        let operations = kernel.take().into_iter().filter(|w| matches!(w, Work::Operation(_))).count();
        assert_eq!(operations, 2, "the dry run's profile and extrusion must not be built again on apply");
        let body = tools.doc.display_body();
        let m = call_checked(
            &mut tools,
            "measure",
            json!({ "a": "Boss-Extrude1 · Start cap", "b": "Boss-Extrude1 · End cap" }),
            &mcp,
        );
        let v: Value = serde_json::from_str(&m.content).unwrap();
        assert_eq!(v["gap_mm"], 10.0, "{v}");
        assert!(!call_checked(&mut tools, "undo", json!({}), &mcp).is_error);
        assert_eq!(tools.doc.features.len(), 1);
        assert!(!call_checked(&mut tools, "redo", json!({}), &mcp).is_error);
        assert_eq!(tools.doc.features.len(), 2);
        assert_eq!(tools.doc.display_body(), body);
        assert!(kernel.take().iter().all(|w| !matches!(w, Work::Operation(_))), "history rebuilt the prepared body");

        let mesh = tools.doc.meshes[&body.unwrap()].clone();
        let out = call_checked(
            &mut tools,
            "sketch",
            json!({ "plane": "top", "shapes": [{ "shape": "circle", "center": [0, 0, 0], "diameter": 5 }] }),
            &mcp,
        );
        assert!(!out.is_error, "{}", out.content);
        // A direct verb is applied at once, so its dry run makes no preview.
        assert!(tools.book.proposals.last().unwrap().preview.result.is_none());
        assert!(
            std::sync::Arc::ptr_eq(&tools.doc.meshes[&body.unwrap()], &mesh),
            "a sketch preflight regenerated the solid's display buffers"
        );
    }

    /// Catallax, refusing every proof a measurement asks for.
    struct RefusesProofs(std::sync::Arc<dyn soliddraft_kernel_api::Kernel>);

    impl soliddraft_kernel_api::Kernel for RefusesProofs {
        fn backend(&self) -> soliddraft_kernel_api::BackendInfo {
            self.0.backend()
        }
        fn create_body_from_profile(&self, tag: &OpTag, profile: &Profile) -> KernelResult<OpResult> {
            self.0.create_body_from_profile(tag, profile)
        }
        fn extrude(&self, tag: &OpTag, profile: BodyId, params: &Extrude) -> KernelResult<OpResult> {
            self.0.extrude(tag, profile, params)
        }
        fn revolve(&self, tag: &OpTag, profile: BodyId, params: &Revolve) -> KernelResult<OpResult> {
            self.0.revolve(tag, profile, params)
        }
        fn boolean(&self, tag: &OpTag, op: BooleanOp, target: BodyId, tool: BodyId) -> KernelResult<OpResult> {
            self.0.boolean(tag, op, target, tool)
        }
        fn fillet(&self, tag: &OpTag, body: BodyId, edges: &[EdgeId], radius: f64) -> KernelResult<OpResult> {
            self.0.fillet(tag, body, edges, radius)
        }
        fn chamfer(&self, tag: &OpTag, body: BodyId, edges: &[EdgeId], distance: f64) -> KernelResult<OpResult> {
            self.0.chamfer(tag, body, edges, distance)
        }
        fn shell(&self, tag: &OpTag, body: BodyId, open: &[FaceId], thickness: f64) -> KernelResult<OpResult> {
            self.0.shell(tag, body, open, thickness)
        }
        fn tessellate(&self, body: BodyId, params: &TessellationParams) -> KernelResult<Mesh> {
            self.0.tessellate(body, params)
        }
        fn tessellate_edges(&self, body: BodyId, params: &TessellationParams) -> KernelResult<Vec<EdgePolyline>> {
            self.0.tessellate_edges(body, params)
        }
        fn mass_properties(&self, _body: BodyId) -> KernelResult<MassProperties> {
            Err(Self::refusal("mass_properties"))
        }
        fn validate(&self, body: BodyId) -> KernelResult<Validation> {
            self.0.validate(body)
        }
        fn topology(&self, body: BodyId) -> KernelResult<Topology> {
            self.0.topology(body)
        }
        fn measured_topology(&self, _body: BodyId) -> KernelResult<Topology> {
            Err(Self::refusal("measured_topology"))
        }
        fn measure_pair(
            &self,
            _body: BodyId,
            _a: soliddraft_kernel_api::PairEndpoint,
            _b: soliddraft_kernel_api::PairEndpoint,
            _quantity: soliddraft_kernel_api::PairQuantity,
        ) -> KernelResult<soliddraft_kernel_api::Measurement> {
            Err(Self::refusal("measure_pair"))
        }
        fn history(&self, body: BodyId) -> KernelResult<Vec<HistoryRecord>> {
            self.0.history(body)
        }
        fn release(&self, body: BodyId) -> KernelResult<()> {
            self.0.release(body)
        }
    }

    impl RefusesProofs {
        fn refusal(query: &str) -> soliddraft_kernel_api::KernelError {
            soliddraft_kernel_api::KernelError::QueryFailed {
                query: query.into(),
                code: 0,
                message: "work limit reached".into(),
            }
        }
    }

    #[test]
    fn mcp_measure_refuses_when_the_kernel_refuses_the_proof() {
        let kernel = std::sync::Arc::new(RefusesProofs(crate::startup::kernel()));
        let mut doc = Document::new("Part1", kernel);
        let mut book = ProposalBook::default();
        let mut tools = CommandTools { doc: &mut doc, book: &mut book, surface: Surface::Mcp, drawing: None };
        let mcp = Caller::Mcp { client: "test".into() };
        let rectangle = json!({ "shape": "rectangle", "center": [0, 0, 0], "width": 40, "height": 30 });
        assert!(!call_checked(&mut tools, "sketch", json!({ "plane": "top", "shapes": [rectangle] }), &mcp).is_error);
        let out = call_checked(&mut tools, "extrude", json!({ "sketch": "Sketch1", "depth": 10, "flip": false }), &mcp);
        assert!(!out.is_error, "{}", out.content);

        for (a, b) in [
            ("Boss-Extrude1 · Start cap", "Boss-Extrude1 · End cap"),
            ("Boss-Extrude1 · Edge 1", "Boss-Extrude1 · End cap"),
        ] {
            let m = call_checked(&mut tools, "measure", json!({ "a": a, "b": b }), &mcp);
            assert!(m.is_error, "{a} to {b} answered without a proof: {}", m.content);
            assert!(m.content.contains("could not be measured") && !m.content.contains("status"), "{}", m.content);
        }
        // A feature has no proven pair quantity; it is refused before any proof.
        let m =
            call_checked(&mut tools, "measure", json!({ "a": "Boss-Extrude1", "b": "Boss-Extrude1 · End cap" }), &mcp);
        assert!(m.is_error && m.content.contains("select an edge or a face"), "{}", m.content);

        // The descriptions still show the display's estimates, and say so.
        let feature = call_checked(&mut tools, "feature", json!({ "name": "Boss-Extrude1" }), &mcp);
        let v: Value = serde_json::from_str(&feature.content).unwrap();
        assert!(v["estimates"].as_str().is_some_and(|s| s.contains("display mesh")), "{v}");
    }

    #[test]
    fn reference_dimensions_report_measurements_and_refuse_numeric_edits() {
        let mut doc = Document::new("Reference controls", crate::startup::kernel());
        let mut book = ProposalBook::default();
        let mut tools = CommandTools { doc: &mut doc, book: &mut book, surface: Surface::Mcp, drawing: None };
        let mcp = Caller::Mcp { client: "test".into() };
        let circle = json!({"shape":"circle","center":[0,0,0],"diameter":12});
        assert!(!call_checked(&mut tools, "sketch", json!({"plane":"top","shapes":[circle]}), &mcp).is_error);
        let id = feature_by_name(tools.doc, "Sketch1").unwrap();
        let FeatureKind::Sketch(s) = &tools.doc.feature(id).unwrap().kind else { unreachable!() };
        let mut sketch = s.sketch.clone();
        let c = sketch.constraints.iter_mut().find(|c| c.is_dimension()).unwrap();
        c.kind = c.kind.as_reference().unwrap();
        tools.doc.apply(Command::EditSketch { id, sketch }).unwrap();
        let before = tools.doc.undo_depth();
        let out = call_checked(&mut tools, "feature", json!({"name":"Sketch1"}), &mcp);
        assert!(!out.is_error, "{}", out.content);
        let data: Value = serde_json::from_str(&out.content).unwrap();
        assert_eq!(data["dimensions"][0]["value"], 12.0);
        assert_eq!(data["dimensions"][0]["reference"], true);
        let out =
            call_checked(&mut tools, "edit_dimension", json!({"sketch":"Sketch1","dimension":1,"value":20}), &mcp);
        assert!(out.is_error && out.content.contains("read-only"), "{}", out.content);
        assert_eq!(tools.doc.undo_depth(), before);
    }

    /// The real-use pass typed -4 for a boss's diameter: the boss built at 4 while the
    /// sketch showed -4.
    #[test]
    fn a_negative_or_zero_length_is_refused_and_changes_nothing() {
        let mut doc = Document::new("Part1", crate::startup::kernel());
        let mut book = ProposalBook::default();
        let mut tools = CommandTools { doc: &mut doc, book: &mut book, surface: Surface::Mcp, drawing: None };
        let mcp = Caller::Mcp { client: "test".into() };
        let circle = json!({ "shape": "circle", "center": [0, 0, 0], "diameter": 12 });
        assert!(!call_checked(&mut tools, "sketch", json!({ "plane": "top", "shapes": [circle] }), &mcp).is_error);
        let out = call_checked(&mut tools, "extrude", json!({ "sketch": "Sketch1", "depth": 5, "flip": false }), &mcp);
        assert!(!out.is_error, "{}", out.content);
        let depth = tools.doc.undo_depth();
        for value in [-4.0, 0.0] {
            let out = call_checked(
                &mut tools,
                "edit_dimension",
                json!({ "sketch": "Sketch1", "dimension": 1, "value": value }),
                &mcp,
            );
            assert!(out.is_error && out.content.contains("must be greater than 0"), "{value}: {}", out.content);
            assert_eq!(tools.doc.undo_depth(), depth, "{value} changed the part");
        }
        let sketch = call_checked(&mut tools, "feature", json!({ "name": "Sketch1" }), &mcp);
        let v: Value = serde_json::from_str(&sketch.content).unwrap();
        assert_eq!(v["dimensions"][0]["value"], 12.0, "{v}");
        let out = call_checked(
            &mut tools,
            "edit_dimension",
            json!({ "sketch": "Sketch1", "dimension": 1, "value": 8 }),
            &mcp,
        );
        assert!(!out.is_error, "{}", out.content);
    }
}

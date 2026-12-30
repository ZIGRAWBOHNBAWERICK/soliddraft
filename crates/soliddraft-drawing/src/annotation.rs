//! Annotations: dimensions, notes and symbols attached to model entities in a view.

use serde::{Deserialize, Serialize};
// The tolerance types are the part's: a drawing shows what the part states.
pub use soliddraft_kernel_api::pmi::{DatumRef, GdtCharacteristic, Lay, MaterialCondition, SurfaceProcess, Tolerance};
use soliddraft_kernel_api::pmi::{Decimal, PositionSegment};
use soliddraft_kernel_api::{Point2, Vec3};

use crate::entity::EntityRef;
use crate::ids::{AnnotationId, ViewId};

/// One annotation on a sheet.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Annotation {
    /// Id, unique within the drawing.
    pub id: AnnotationId,
    /// The view it belongs to. It moves with the view.
    pub view: ViewId,
    /// What it is.
    pub body: AnnotationKind,
    /// The model entities it is attached to, in order. A linear dimension has two, a
    /// diameter one, a note's leader one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub anchors: Vec<Anchor>,
    /// Where its text sits, in view millimetres.
    pub placement: Point2,
    /// Style that differs from the template's.
    #[serde(default, skip_serializing_if = "StyleOverrides::is_empty")]
    pub style: StyleOverrides,
    /// Whether its references still resolve.
    #[serde(default)]
    pub state: AnnotationState,
    /// The item of the part's manufacturing information this annotation shows, when the
    /// drawing made it from the part. Its values are the part's: the drawing copies them
    /// at every update and never edits them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<PmiSource>,
}

/// What of the part's manufacturing information an annotation shows.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PmiSource {
    /// One item, by the name the part gives it.
    Item {
        /// The item's name in the part.
        item: String,
    },
    /// A basic distance that locates a feature of a position tolerance from one of its
    /// datums. The part measures it; nobody states it.
    Located {
        /// The tolerance's name in the part.
        item: String,
        /// The datum it is measured from.
        datum: String,
        /// The distance in micrometres, which tells apart the rows and columns of a
        /// pattern.
        micrometres: i64,
    },
    /// The part's notes.
    Notes,
    /// The thread a hole feature states, which the part does not store: the drawing
    /// follows the hole, whatever the item is called.
    Thread {
        /// The hole feature's id in the part.
        feature: u32,
        /// The hole this annotation follows, from zero.
        placement: u32,
        /// The item's name in the part when the drawing was last brought up to it.
        item: String,
    },
    /// A leader note Model items placed, following the size of that feature by name.
    ModelItem {
        /// The feature's name in the part.
        feature: String,
        /// The size's name in the feature's model dimensions.
        name: String,
    },
}

impl PmiSource {
    /// The name of the part item behind the annotation, if it has one.
    pub fn item(&self) -> Option<&str> {
        match self {
            PmiSource::Item { item } | PmiSource::Located { item, .. } | PmiSource::Thread { item, .. } => Some(item),
            PmiSource::Notes | PmiSource::ModelItem { .. } => None,
        }
    }
}

impl Annotation {
    /// True when the annotation changed or lost a reference in the last update.
    pub fn needs_attention(&self) -> bool {
        self.state != AnnotationState::Ok
    }
}

/// What an annotation is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AnnotationKind {
    /// A dimension.
    Dimension(Dimension),
    /// Free text, with an optional leader.
    Note {
        /// The text. Lines are separated by `\n`.
        text: String,
        /// Leader bend points in view millimetres, from the text towards the anchor.
        /// Empty for a note without a leader.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        leader: Vec<Point2>,
    },
    /// A callout read from a hole feature, such as "4X ⌀9 THRU".
    HoleCallout {
        /// The callout text.
        text: String,
    },
    /// A centre mark on a circular edge.
    CentreMark,
    /// A centreline of a cylindrical face or between two edges.
    Centreline,
    /// A fillet weld with its reference line and leader on the arrow side.
    Weld {
        /// Leg size in millimetres. Empty when unspecified.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<f64>,
    },
    /// A surface finish symbol (ISO 1302, ASME Y14.36) on a surface or its extension
    /// line. Its anchor, when it has one, is the surface; the symbol stands on that
    /// point and its text sits at the placement.
    SurfaceFinish {
        /// The roughness requirement, such as "Ra 1.6".
        text: String,
        /// What the process may do to the surface.
        #[serde(default)]
        process: SurfaceProcess,
        /// The production method, such as "Ground", written on the symbol's extension.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        method: String,
        /// The direction of the lay.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lay: Option<Lay>,
        /// The machining allowance, such as "0.5".
        #[serde(default, skip_serializing_if = "String::is_empty")]
        allowance: String,
        /// The requirement holds all around the outline.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        all_around: bool,
    },
    /// A geometric tolerance: a feature control frame (ISO 1101, ASME Y14.5), with a
    /// leader to its anchor when it has one.
    Gdt {
        /// The geometric characteristic.
        characteristic: GdtCharacteristic,
        /// The tolerance value in millimetres.
        tolerance: f64,
        /// The tolerance zone is a cylinder: the value carries a diameter sign.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        diameter: bool,
        /// The material condition the tolerance applies at.
        #[serde(default, skip_serializing_if = "MaterialCondition::is_regardless")]
        material: MaterialCondition,
        /// Datum references, primary first.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        datums: Vec<DatumRef>,
    },
    /// Position frame copied from part PMI, with a shared position symbol for a composite.
    PositionFrame {
        /// Single or upper locating segment.
        upper: PositionSegment,
        /// Lower refinement segment on a composite.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lower: Option<PositionSegment>,
        /// Positive projected height for a single segment, in millimetres.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        projected_height_mm: Option<Decimal>,
    },
    /// Datum target symbol with a leader to the actual target point on the part.
    DatumTarget {
        /// Datum letter and target number, such as `A1`.
        label: String,
        /// Target size text in drawing units, empty for a point.
        extent: String,
    },
    /// A datum feature symbol: the letter in a frame, joined to a filled triangle on the
    /// feature it names.
    Datum {
        /// The datum letter.
        letter: String,
    },
    /// A revision symbol: the revision letter in a triangle, with a leader to its anchor
    /// when it has one.
    RevisionSymbol {
        /// The revision it marks.
        revision: String,
    },
    /// Ordinate, baseline or chain dimensions: several distances along one direction
    /// measured from the first anchor or from one anchor to the next.
    DimensionSet(DimensionSet),
    /// A balloon on an assembly drawing: the BOM item number in a circle, with a leader
    /// to its anchor on the occurrence it numbers.
    Balloon {
        /// The BOM item.
        item: u32,
        /// The item number shown, such as `2.1`; empty shows `item`.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        number: String,
        /// The occurrence the leader points at, by its path in the assembly.
        occurrence: String,
    },
}

/// Ordinate, baseline or chain dimensions as one annotation. Anchor 0 is the origin (for
/// a chain, the first end); `values[i]` belongs to anchor `i + 1`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DimensionSet {
    /// How the distances are measured and drawn.
    pub kind: SetKind,
    /// The direction distances are measured in: horizontal or vertical on the sheet.
    pub orientation: LinearOrientation,
    /// The measured distances, one per anchor after the first: from anchor 0 for
    /// ordinate and baseline sets, from the previous anchor for a chain.
    pub values: Vec<f64>,
    /// Decimal places shown.
    pub precision: u8,
    /// Whether lengths are measured in the view plane or in 3D.
    #[serde(default)]
    pub dim_type: DimType,
}

impl DimensionSet {
    /// The values as the set displays them, joined: what "changed" compares.
    pub fn values_text(&self) -> String {
        self.values.iter().map(|v| crate::measure::format_value(*v, self.precision)).collect::<Vec<_>>().join(", ")
    }
}

/// How a set of dimensions is laid out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SetKind {
    /// Each point's distance from the origin, written at the end of a leader, the origin
    /// marked 0.
    Ordinate,
    /// Stacked dimension lines, all from the origin.
    Baseline,
    /// Dimension lines end to end on one line.
    Chain,
}

/// Where an annotation attaches to a model entity.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Anchor {
    /// The entity.
    pub entity: EntityRef,
    /// Which point of the entity.
    pub attach: Attach,
    /// The attachment point in view millimetres at the last resolve.
    pub cached: Point2,
}

/// Which point of an entity an anchor attaches to.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Attach {
    /// Start of an edge.
    Start,
    /// End of an edge.
    End,
    /// Middle of an edge, or the edge as a whole for a distance between parallel edges.
    Mid,
    /// Centre of a circle or arc.
    Centre,
    /// The near side of a circle or arc along the dimension direction.
    Min,
    /// The far side of a circle or arc along the dimension direction.
    Max,
    /// The silhouette of a curved face.
    Silhouette,
    /// A position along the model edge.
    EdgeParameter {
        /// Parameter in the edge's normalized range.
        t: f64,
    },
    /// A point off the edge: a position along it, and how far from there.
    Beside {
        /// Parameter in the edge's normalized range.
        t: f64,
        /// From that position to the point, along the model's axes.
        off: Vec3,
    },
    /// A position on the face.
    OnFace {
        /// Fractions of the face's box along the axes of the part it is on.
        at: [f64; 3],
    },
    /// A point that stays where it is in the model, whatever becomes of the entity: a datum
    /// target, which the part states by its coordinates, and a balloon's end. Other notes
    /// saved with one get their place on the entity when they are next read.
    Point {
        /// The point in model space.
        at: Vec3,
    },
}

impl Attach {
    /// Whether this is a point of the edge that a broken view can leave out.
    pub(crate) fn breaks_with_edge(self) -> bool {
        matches!(self, Attach::Centre | Attach::EdgeParameter { .. } | Attach::Beside { .. })
    }
}

/// Style that differs from the template's. Every field left `None` uses the template.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StyleOverrides {
    /// Text height in sheet millimetres.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_height: Option<f64>,
    /// Arrow length in sheet millimetres.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arrow_size: Option<f64>,
    /// Line width in sheet millimetres.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_width: Option<f64>,
}

impl StyleOverrides {
    /// True when nothing is overridden.
    pub fn is_empty(&self) -> bool {
        *self == StyleOverrides::default()
    }
}

/// Whether an annotation's references still resolve after the last update.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AnnotationState {
    /// Every reference resolved and nothing changed.
    #[default]
    Ok,
    /// Every reference resolved but the displayed value changed. Highlighted until the
    /// user accepts it.
    Changed {
        /// The displayed text before the update, such as "8".
        previous: String,
    },
    /// At least one reference no longer resolves. The annotation stays on the sheet with
    /// its last geometry.
    Dangling {
        /// Indices into `anchors` of the references that were lost.
        lost: Vec<usize>,
        /// The cause in words, for the Needs attention panel.
        cause: String,
    },
}

/// A dimension.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Dimension {
    /// What it measures.
    pub kind: DimensionKind,
    /// The value.
    pub value: DimValue,
    /// The included acute angle of a chamfer against the picked adjacent edge, in degrees.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chamfer_angle: Option<f64>,
    /// The tolerance.
    #[serde(default)]
    pub tolerance: Tolerance,
    /// Decimal places shown.
    pub precision: u8,
    /// The displayed text. `<DIM>` stands for the formatted value.
    #[serde(default = "Dimension::default_text")]
    pub text: String,
    /// Whether a length is measured in the view plane or in 3D.
    #[serde(default)]
    pub dim_type: DimType,
    /// True for a requirement the part states, such as a toleranced size. A requirement
    /// is never marked as a reference dimension.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub requirement: bool,
}

impl Dimension {
    /// The text that shows only the value.
    pub const VALUE_TEXT: &'static str = "<DIM>";

    fn default_text() -> String {
        Dimension::VALUE_TEXT.to_owned()
    }

    /// A measured dimension with no tolerance, the default text and the given precision.
    pub fn measured(kind: DimensionKind, value: f64, precision: u8) -> Dimension {
        Dimension {
            kind,
            value: DimValue::Measured { value },
            chamfer_angle: None,
            tolerance: Tolerance::None,
            precision,
            text: Dimension::default_text(),
            dim_type: DimType::Projected,
            requirement: false,
        }
    }
}

/// What a dimension measures.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DimensionKind {
    /// A distance between two anchors, or the length of one edge.
    Linear {
        /// The direction the distance is measured in.
        orientation: LinearOrientation,
    },
    /// The diameter of a circle.
    Diameter,
    /// The radius of an arc.
    Radius,
    /// The angle between two edges.
    Angular,
    /// A distance from an origin anchor.
    Ordinate,
    /// A chamfer's size and angle.
    Chamfer,
}

/// The direction a linear dimension is measured in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinearOrientation {
    /// Along the sheet's X.
    Horizontal,
    /// Along the sheet's Y.
    Vertical,
    /// Along the line between the two anchors.
    Aligned,
}

/// The value of a dimension.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DimValue {
    /// A reference dimension: measured from the model, never drives it.
    Measured {
        /// Millimetres or degrees.
        value: f64,
    },
    /// A dimension that drives a model parameter.
    Driving {
        /// The parameter.
        parameter: ParameterRef,
    },
}

/// A model parameter. A placeholder until the sketch parameters land.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParameterRef {
    /// Tag of the feature that owns the parameter.
    pub feature: String,
    /// The parameter's name.
    pub name: String,
}

/// Whether a length is measured as projected in the view or in 3D.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DimType {
    /// Measured in the view plane. The default for orthographic views.
    #[default]
    Projected,
    /// The true 3D length.
    True,
}

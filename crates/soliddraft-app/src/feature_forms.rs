//! Field lists and controls for the feature editors. The feature property panel (see
//! `feature_panel.rs`) shows the fields in sections, one per field group.

use crate::document::{EndKind, ProfileKind, StartKind};
use crate::form_bar::Field;
use crate::icons::Icon;
use crate::picks_table::Table;
use crate::properties;
use crate::state::EditorParams;
use soliddraft_kernel_api::{FilletStyle, Grade, HoleDepth as DrillDepth, HoleHead, HoleTip, OpKind, ShapeEdit};
use soliddraft_model::PatternSpec;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    ShapeFields,
    /// The whole panel of a freeform shape.
    Freeform,
    Profile,
    Width,
    Height,
    Diameter,
    Plane,
    End,
    Depth,
    UpToFace,
    Flip,
    RevolveAxis,
    Angle,
    Edges,
    Radius,
    FilletStyle,
    EndRadius,
    ReverseFillet,
    FilletSetback,
    SetbackFit,
    SecondRow,
    SlotKind,
    SlotStart,
    SlotEnd,
    SlotDepth,
    SlotRadius,
    SlotFlip,
    Count2,
    Spacing2,
    Direction2,
    SkipCells,
    Distance,
    TwoDistances,
    Distance2,
    HoleFace,
    Positions,
    PositionList,
    HoleDepth,
    TipKind,
    TipAngle,
    HeadKind,
    HeadDiameter,
    HeadDepth,
    HeadAngle,
    /// A hole's cosmetic thread: none or an ISO metric one.
    Thread,
    /// The round edge a shaft's thread starts at.
    ThreadEdge,
    ThreadSize,
    ThreadPitch,
    ThreadClass,
    ThreadLength,
    Layout,
    Count,
    Spacing,
    Direction,
    AxisPoint,
    PlaneSource,
    Offset,
    KeepOriginal,
    Body,
    PatternSource,
    ThickenFaces,
    ThickenSide,
    WrapFace,
    WrapMode,
    WrapHeight,
    Cell,
    CellSize,
    BeamRadius,
    BeamGrade,
    Accuracy,
    MinimumDetail,
    Period,
    Level,
    LevelGrade,
    OpenFaces,
    Thickness,
    ThicknessGrade,
    DraftFaces,
    DirectFace,
    DirectFaceSupport,
    DirectFaceValues,
    NeutralPlane,
    PullDirection,
    Reverse,
    /// An extrusion's or cut's Draft option: on or off, its angle, and outward.
    TaperOn,
    TaperAngle,
    TaperOutward,
    PathStart,
    Orientation,
    SweepPath,
    /// A sweep's twist about its path, in degrees.
    SweepTwist,
    /// A sweep's guide path.
    SweepGuide,
    LoftProfiles,
    LoftShape,
    LoftProfileList,
    LoftRails,
    PlaneDatum(u8),
    PlaneFeature(u64),
    SketchPrompt,
    NewSketch,
    UseSketch(u64),
    /// Extrude's sized rectangle (false) or circle (true) on an origin plane, without a sketch.
    QuickProfile(bool),
    RepairWas,
    RepairReplacement,
    RepairNavigation,
    RepairList,
    /// Where an extrusion or cut starts.
    From,
    /// The face, plane or vertex it starts at.
    StartPick,
    /// The distance of an offset start.
    StartOffset,
    /// An offset start measured against the first direction.
    StartReverse,
    /// Merge result: join the body the feature grows from, or start a new body.
    Merge,
    /// Direction 2's end, depth and face.
    End2,
    Depth2,
    UpToFace2,
    /// A thin feature's side, thickness, side flip and second thickness.
    ThinType,
    ThinThickness,
    ThinReverse,
    ThinOther,
    /// The closed regions an extrusion or cut uses.
    Contours,
    /// A revolve's direction about its axis.
    RevolveFlip,
    /// Whether a revolve takes material away.
    RevolveCut,
    /// Holds the place of a section a tick box has turned off, so its header shows.
    SectionOff,
    /// A field of the Base flange or Edge flange form.
    Sheet(crate::sheet_metal::form::SheetKey),
    /// A field of the forms of the parting plane and what stands on it.
    Plastic(crate::plastic::form::PlasticKey),
}

/// The section of an extrusion's or cut's start.
pub const FROM: &str = "From";
/// The section of the first direction: end, depth, flip, merge and draft.
pub const DIRECTION_1: &str = "Direction 1";
/// The section of the second direction, turned on by its tick box.
pub const DIRECTION_2: &str = "Direction 2";
/// The section of a thin feature, turned on by its tick box.
pub const THIN: &str = "Thin feature";
/// The section listing the closed regions to use.
pub const CONTOURS: &str = "Selected contours";

pub struct Spec {
    pub kind: &'static str,
    pub icon: Icon,
    pub confirm: bool,
    pub fields: Vec<Field<Key>>,
}

/// The Draft option's fields: a tick box, then, when ticked, its angle and Outward.
fn draft_fields(fields: &mut Vec<Field<Key>>, on: bool) {
    fields.push(Field::new(Key::TaperOn, "", DIRECTION_1, 194.0));
    if on {
        fields.push(Field::new(Key::TaperAngle, "Draft angle", DIRECTION_1, 130.0));
        fields.push(Field::new(Key::TaperOutward, "", DIRECTION_1, 96.0));
    }
}

/// The sections an extrusion and a cut share past their first direction: From before
/// it, then Direction 2, Thin feature and Selected contours. A section that is off or
/// empty is folded: its fields go on the sheet.
fn shared_fields(fields: &mut Vec<Field<Key>>, choices: &crate::document::ExtrudeChoices, at: usize, sketch: bool) {
    use Key::*;
    let field = |id, label, group, width| Field::new(id, label, group, width);
    let mut from = vec![field(From, "From", FROM, 200.0)];
    match choices.from {
        StartKind::SketchPlane => from[0] = field(From, "From", FROM, 200.0).sheet(),
        StartKind::Surface(_) | StartKind::Vertex(_) => from.push(field(StartPick, "Start", FROM, 220.0)),
        StartKind::Offset { .. } => {
            from.push(field(StartOffset, "Offset", FROM, 150.0));
            from.push(field(StartReverse, "", FROM, 150.0));
        }
    }
    fields.splice(at..at, from);
    match &choices.direction2 {
        Some(d) => {
            fields.push(field(End2, "End", DIRECTION_2, 170.0));
            match d.end {
                EndKind::Blind => fields.push(field(Depth2, "Depth", DIRECTION_2, 140.0)),
                EndKind::UpToFace(_) => fields.push(field(UpToFace2, "To", DIRECTION_2, 190.0)),
                _ => {}
            }
        }
        None => fields.push(field(SectionOff, "", DIRECTION_2, 0.0).sheet()),
    }
    match &choices.thin {
        Some(thin) => {
            fields.push(field(ThinType, "Type", THIN, 170.0));
            fields.push(field(ThinThickness, "Thickness", THIN, 150.0));
            match thin.side {
                soliddraft_model::ThinSide::One { .. } => fields.push(field(ThinReverse, "", THIN, 150.0)),
                soliddraft_model::ThinSide::Two { .. } => fields.push(field(ThinOther, "Thickness 2", THIN, 150.0)),
                soliddraft_model::ThinSide::MidPlane => {}
            }
        }
        None => fields.push(field(SectionOff, "", THIN, 0.0).sheet()),
    }
    // A built-in shape is one region: only a sketch has contours to choose.
    if sketch {
        let contours = field(Contours, "", CONTOURS, 280.0).count(choices.contours.len().max(1));
        fields.push(if choices.contours.is_empty() { contours.sheet() } else { contours });
    }
}

/// The form for `params`. A plane picker lists `plane_choices`; a feature asking for its
/// sketch lists `sketch_choices`, the sketches no other feature uses.
pub fn spec(
    params: &EditorParams,
    plane_choices: &[(soliddraft_model::FeatureId, String)],
    sketch_choices: &[(crate::document::FeatureId, String)],
) -> Spec {
    use Key::*;
    let field = |id, label, group, width| Field::new(id, label, group, width);
    let (kind, icon, fields) = match params {
        EditorParams::Extrude(p) => {
            let mut fields = vec![field(Profile, "Profile", "Profile", 160.0)];
            if p.sketch.is_none() {
                match p.profile {
                    ProfileKind::Rectangle { .. } => fields
                        .extend([field(Width, "Width", "Profile", 130.0), field(Height, "Height", "Profile", 130.0)]),
                    ProfileKind::Circle { .. } => fields.push(field(Diameter, "Diameter", "Profile", 145.0)),
                }
                fields.push(field(Plane, "Plane", "Profile", 160.0));
            }
            let at = fields.len();
            fields.push(field(End, "End", DIRECTION_1, 170.0));
            fields.push(field(Flip, "", DIRECTION_1, 112.0));
            match p.end {
                EndKind::Blind => fields.push(field(Depth, "Depth", DIRECTION_1, 140.0)),
                EndKind::UpToFace(_) => fields.push(field(UpToFace, "To", DIRECTION_1, 190.0)),
                _ => {}
            }
            fields.push(field(Merge, "", DIRECTION_1, 130.0));
            draft_fields(&mut fields, p.draft.is_some());
            shared_fields(&mut fields, &p.choices, at, p.sketch.is_some());
            ("extrude", Icon::Extrude, fields)
        }
        EditorParams::Revolve(r) => {
            let mut fields = vec![
                field(Profile, "Profile", "Profile", 175.0),
                field(RevolveAxis, "Axis", "Axis", 220.0),
                field(Angle, "Angle", DIRECTION_1, 145.0),
                field(RevolveFlip, "", DIRECTION_1, 150.0),
                field(RevolveCut, "", DIRECTION_1, 150.0),
            ];
            // A cut takes from the body it grows from, so it has nothing to join.
            if r.operation.is_boss() {
                fields.push(field(Merge, "", DIRECTION_1, 130.0));
            }
            ("revolve", Icon::Revolve, fields)
        }
        EditorParams::Thread(_) => ("thread", Icon::Thread, crate::shaft_thread::fields()),
        EditorParams::Sweep(s) => (
            "sweep",
            Icon::Sweep,
            vec![
                field(Profile, "Profile", "Profile", 175.0),
                field(PathStart, "Path start", "Path", 210.0),
                field(Orientation, "Profile", "Path", 200.0),
                field(SweepTwist, "Twist", "Path", 140.0),
                field(SweepPath, "", "Path", 280.0).sheet().count(s.path.segments.len()),
                field(SweepGuide, "", "Guide", 280.0).sheet().count(usize::from(s.guide.is_some())),
            ],
        ),
        EditorParams::Loft(l) => (
            "loft",
            Icon::Loft,
            vec![
                field(LoftProfiles, "Profiles", "Profiles", 170.0),
                field(LoftShape, "Sides", "Sides", 160.0),
                field(LoftProfileList, "", "Profiles in order", 280.0).sheet().count(l.profiles.len()),
                field(LoftRails, "", "Guide rails", 280.0).sheet().count(l.rails.len()),
            ],
        ),
        EditorParams::Cut(p) => {
            let mut fields = vec![field(Profile, "Profile", "Profile", 175.0)];
            let at = fields.len();
            fields.push(field(End, "End", DIRECTION_1, 170.0));
            fields.push(field(Flip, "", DIRECTION_1, 112.0));
            match p.end() {
                EndKind::Blind => fields.push(field(Depth, "Depth", DIRECTION_1, 140.0)),
                EndKind::UpToFace(_) => fields.push(field(UpToFace, "To", DIRECTION_1, 190.0)),
                _ => {}
            }
            draft_fields(&mut fields, p.draft.is_some());
            shared_fields(&mut fields, &p.choices, at, true);
            ("cut", Icon::Cut, fields)
        }
        EditorParams::Fillet(p) => {
            let mut fields = vec![
                field(Edges, "", "Picks", 220.0),
                field(FilletStyle, "", "Size", 190.0),
                field(Radius, "Radius", "Size", 160.0),
            ];
            match p.style {
                soliddraft_kernel_api::FilletStyle::Variable { .. } => {
                    fields.push(field(EndRadius, "End radius", "Size", 160.0));
                    fields.push(field(ReverseFillet, "", "Size", 160.0));
                }
                soliddraft_kernel_api::FilletStyle::CurvatureContinuousSetback { .. } => {
                    fields.push(field(FilletSetback, "Setback", "Size", 160.0));
                    fields.push(field(SetbackFit, "Short edges", "Size", 190.0));
                }
                _ => {}
            }
            ("fillet", Icon::Fillet, fields)
        }
        EditorParams::Chamfer(p) => {
            let mut fields = vec![
                field(Edges, "", "Picks", 220.0),
                field(Distance, "Distance", "Size", 170.0),
                field(TwoDistances, "", "Size", 130.0),
            ];
            if p.other_distance.is_some() {
                fields.push(field(Distance2, "Distance 2", "Size", 190.0));
            }
            ("chamfer", Icon::Chamfer, fields)
        }
        EditorParams::Hole(h) => {
            let mut fields = vec![
                field(HoleFace, "Face", "Placement", 190.0),
                field(Positions, "Positions", "Placement", 160.0),
                field(Thread, "Thread", "Hole", 150.0),
            ];
            if h.thread.is_some() {
                fields.push(field(ThreadSize, "Size", "Hole", 120.0));
                fields.push(field(ThreadPitch, "Pitch", "Hole", 130.0));
            }
            fields.extend([
                field(Diameter, if h.thread.is_some() { "Drill" } else { "Diameter" }, "Hole", 150.0),
                field(HoleDepth, "Depth", "Hole", 170.0),
                field(PositionList, "", "Positions", 280.0).sheet().count(h.points.len()),
            ]);
            if h.thread.is_some() {
                fields.push(field(ThreadClass, "Class", "Thread", 130.0).sheet());
                fields.push(field(ThreadLength, "Thread depth", "Thread", 200.0).sheet());
            }
            if matches!(h.depth, DrillDepth::Blind { .. }) {
                fields.push(field(Depth, "Depth", "Blind depth", 150.0).sheet());
                fields.push(field(TipKind, "Tip", "Tip", 150.0).sheet());
                if matches!(h.tip, HoleTip::Cone { .. }) {
                    fields.push(field(TipAngle, "Tip angle", "Tip", 150.0).sheet());
                }
            }
            fields.push(field(HeadKind, "Head", "Head", 180.0).sheet());
            if h.head.is_some() {
                fields.push(field(HeadDiameter, "Head diameter", "Head", 180.0).sheet());
            }
            match h.head {
                Some(HoleHead::Counterbore { .. }) => {
                    fields.push(field(HeadDepth, "Head depth", "Head", 170.0).sheet())
                }
                Some(HoleHead::Countersink { .. }) => {
                    fields.push(field(HeadAngle, "Head angle", "Head", 170.0).sheet())
                }
                None => {}
            }
            ("hole", Icon::Hole, fields)
        }
        EditorParams::Pattern(p) => {
            let mut fields = vec![
                field(PatternSource, "Source", "Seed", 220.0),
                field(Layout, "Layout", "Layout", 165.0),
                field(Count, "Copies", "Layout", 135.0),
            ];
            let icon = match &p.layout {
                PatternSpec::Linear { second, .. } => {
                    fields.push(field(Spacing, "Spacing", "Layout", 150.0));
                    fields.push(field(SecondRow, "", "Layout", 170.0));
                    if second.is_some() {
                        fields.push(field(Count2, "Rows", "Layout", 135.0));
                        fields.push(field(Spacing2, "Row spacing", "Layout", 170.0));
                        fields.push(field(Direction2, "Row direction", "Direction", 180.0).sheet());
                    }
                    fields.push(field(SkipCells, "Copies", "Leave out", 220.0).sheet());
                    Icon::LinearPattern
                }
                PatternSpec::Circular { .. } => {
                    fields.push(field(Angle, "Angle", "Layout", 145.0));
                    fields.push(field(AxisPoint, "Axis point", "Direction", 200.0).sheet());
                    Icon::CircularPattern
                }
            };
            fields.push(field(Direction, "Direction", "Direction", 180.0).sheet());
            ("pattern", icon, fields)
        }
        EditorParams::ReferencePlane(_) => (
            "plane",
            Icon::Plane,
            vec![field(PlaneSource, "From", "Source", 220.0), field(Offset, "Offset", "Offset", 160.0)],
        ),
        EditorParams::Parting(_) => ("parting_plane", Icon::PartingPlane, crate::plastic::form::parting_fields()),
        EditorParams::Plastic(form) => {
            (form.part.kind().command(), form.part.kind().icon(), crate::plastic::form::fields(form))
        }
        EditorParams::Mirror(_) => (
            "mirror",
            Icon::Mirror,
            vec![field(PlaneSource, "Plane", "Plane", 220.0), field(KeepOriginal, "", "Plane", 150.0)],
        ),
        EditorParams::Slot(s) => {
            let mut fields = vec![
                field(PlaneSource, "Plane", "Plane", 220.0),
                field(SlotKind, "Kind", "Shape", 170.0),
                field(Width, "Width", "Shape", 150.0),
            ];
            if matches!(s.section, soliddraft_model::slot::SlotSection::RoundedU { .. }) {
                fields.push(field(SlotRadius, "Floor round", "Shape", 150.0));
            }
            fields.extend([
                field(SlotDepth, "Depth", "Shape", 190.0),
                field(SlotStart, "Start", "Run", 220.0).sheet(),
                field(SlotEnd, "End", "Run", 220.0).sheet(),
                field(SlotFlip, "", "Plane", 150.0),
            ]);
            ("slot", Icon::Slot, fields)
        }
        EditorParams::DirectFace(d) => {
            let mut fields = vec![field(DirectFace, "", "Picks", 220.0)];
            if matches!(d.edit, soliddraft_model::DirectFaceOperation::Replace { .. }) {
                fields.push(field(DirectFaceSupport, "", "Picks", 220.0));
            } else {
                fields.push(field(DirectFaceValues, "", "Edit", 220.0));
            }
            ("direct_face", Icon::Plane, fields)
        }
        EditorParams::Draft(_) => (
            "draft",
            Icon::Draft,
            vec![
                field(DraftFaces, "", "Picks", 190.0),
                field(NeutralPlane, "Neutral plane", "Neutral plane", 240.0),
                field(PullDirection, "Pull", "Pull", 220.0),
                field(Angle, "Angle", "Size", 150.0),
                field(Reverse, "", "Size", 120.0),
            ],
        ),
        EditorParams::Shell(_) => (
            "shell",
            Icon::Shell,
            vec![field(OpenFaces, "", "Picks", 210.0), field(Thickness, "Thickness", "Wall", 180.0)],
        ),
        EditorParams::Shape(edit) => {
            (edit.kind().name(), shape_icon(edit), vec![field(ShapeFields, "", edit.label(), 285.0).sheet()])
        }
        EditorParams::Offset(_) => {
            ("offset", Icon::Cad("srf_offset"), vec![field(Offset, "Offset", "Distance", 170.0)])
        }
        EditorParams::Wrap(w) => {
            let mut fields = vec![
                field(Profile, "Sketch", "Sketch", 175.0),
                field(WrapFace, "", "Picks", 240.0),
                field(WrapMode, "", "Size", 240.0),
            ];
            if w.mode != soliddraft_kernel_api::WrapMode::Scribe {
                fields.push(field(WrapHeight, "Height", "Size", 160.0));
            }
            ("wrap", Icon::Wrap, fields)
        }
        EditorParams::BaseFlange(_) => ("base_flange", Icon::BaseFlange, crate::sheet_metal::form::fields(params)),
        EditorParams::EdgeFlange(_) => ("edge_flange", Icon::EdgeFlange, crate::sheet_metal::form::fields(params)),
        EditorParams::Thicken(_) => (
            "thicken",
            Icon::Shell,
            vec![
                field(ThickenFaces, "", "Picks", 220.0),
                field(Thickness, "Thickness", "Size", 180.0),
                field(ThickenSide, "Side", "Size", 160.0),
            ],
        ),
        EditorParams::Lattice(l) => (
            "lattice",
            Icon::Cad("lattice"),
            vec![
                field(Body, "Body", "Body", 150.0),
                field(Cell, "Cell", "Cell", 210.0),
                field(CellSize, "Cell size", "Cell", 160.0),
                field(BeamRadius, "Beam radius", "Cell", 180.0),
                field(BeamGrade, "", "Beam gradient", 280.0)
                    .sheet()
                    .count(l.radius_mm.as_ref().map_or(1, properties::grade_rows)),
                field(Accuracy, "Accuracy", "Accuracy", 170.0).sheet(),
                field(MinimumDetail, "Minimum detail", "Accuracy", 180.0).sheet(),
            ],
        ),
        EditorParams::Gyroid(g) => (
            "gyroid",
            Icon::Cad("lattice"),
            vec![
                field(Body, "Body", "Body", 150.0),
                field(Period, "Period", "Network", 150.0),
                field(Level, "Level", "Network", 155.0),
                field(LevelGrade, "", "Level gradient", 280.0).sheet().count(properties::grade_rows(&g.level)),
                field(Accuracy, "Accuracy", "Accuracy", 170.0).sheet(),
                field(MinimumDetail, "Minimum detail", "Accuracy", 180.0).sheet(),
            ],
        ),
        EditorParams::Form(_) => ("freeform", Icon::Freeform, vec![field(Freeform, "", "Shape", 285.0)]),
        EditorParams::PickPlane => {
            let mut fields = vec![
                field(PlaneDatum(0), "", "Origin planes", 130.0),
                field(PlaneDatum(1), "", "Origin planes", 130.0),
                field(PlaneDatum(2), "", "Origin planes", 130.0),
            ];
            fields.extend(
                plane_choices.iter().map(|(id, name)| {
                    Field::new(PlaneFeature(id.0 as u64), name, "Construction planes", 180.0).sheet()
                }),
            );
            ("pick_plane", Icon::Sketch, fields)
        }
        EditorParams::PickSketch(feature) => {
            let mut fields = vec![field(SketchPrompt, "", "Sketch", 330.0), field(NewSketch, "", "Sketch", 120.0)];
            fields.extend(sketch_choices.iter().map(|(id, _)| field(UseSketch(*id), "", "Existing sketches", 130.0)));
            if *feature == crate::state::ProfileFeature::Extrude {
                fields.extend([
                    field(QuickProfile(false), "", "Without a sketch", 110.0),
                    field(QuickProfile(true), "", "Without a sketch", 100.0),
                ]);
            }
            let icon = match feature {
                crate::state::ProfileFeature::Extrude => Icon::Extrude,
                crate::state::ProfileFeature::Cut => Icon::Cut,
                crate::state::ProfileFeature::Revolve => Icon::Revolve,
                crate::state::ProfileFeature::Sweep => Icon::Sweep,
                crate::state::ProfileFeature::Wrap => Icon::Wrap,
                crate::state::ProfileFeature::BaseFlange => Icon::BaseFlange,
            };
            ("pick_sketch", icon, fields)
        }
        EditorParams::Repair { items, .. } => (
            "repair",
            Icon::Repair,
            vec![
                field(RepairWas, "Was", "Current reference", 220.0),
                field(RepairReplacement, "Replace with", "Current reference", 250.0),
                field(RepairNavigation, "", "Current reference", 150.0),
                field(RepairList, "", "Missing references", 280.0).sheet().count(items.len()),
            ],
        ),
    };
    Spec { kind, icon, confirm: !matches!(params, EditorParams::PickPlane | EditorParams::PickSketch(_)), fields }
}

pub(crate) fn shape_icon(edit: &soliddraft_model::ShapeEdit) -> Icon {
    match edit {
        ShapeEdit::Split { .. } | ShapeEdit::SplitBySheet { .. } => Icon::Cut,
        ShapeEdit::Imprint { .. } | ShapeEdit::ImprintPath { .. } => Icon::Cad("srf_boundary"),
        ShapeEdit::ExtendSurface { .. } => Icon::Cad("srf_extend"),
        ShapeEdit::Fill { .. } | ShapeEdit::FillFace { .. } => Icon::Fill,
        ShapeEdit::Bend { .. } => Icon::Draft,
        ShapeEdit::Twist { .. } => Icon::Sweep,
    }
}

/// A fill's first path: a closed 20 mm square on the Top plane.
pub(crate) fn fill_square() -> soliddraft_kernel_api::Sweep {
    let corners = [[20.0, 0.0, 0.0], [20.0, 20.0, 0.0], [0.0, 20.0, 0.0], [0.0, 0.0, 0.0]];
    soliddraft_kernel_api::Sweep {
        start: [0.0; 3],
        segments: corners
            .iter()
            .zip(["side1", "side2", "side3", "side4"])
            .map(|(to, id)| soliddraft_kernel_api::PathSegment::Line { id: id.into(), to: *to, corner_axis: None })
            .collect(),
        orientation: soliddraft_kernel_api::SweepOrientation::Fixed,
        offset: None,
    }
}

fn shape_fields(ui: &mut egui::Ui, edit: &mut soliddraft_model::ShapeEdit, tools: &[(u32, String)], editing: bool) {
    let vector = |ui: &mut egui::Ui, label: &str, xyz: &mut [f64; 3]| {
        ui.label(label);
        ui.horizontal(|ui| {
            for (axis, value) in ["X", "Y", "Z"].into_iter().zip(xyz) {
                properties::coord(ui, &format!("{label} {axis}"), axis, value);
            }
        });
    };
    let scalar = |ui: &mut egui::Ui, label: &str, unit: &str, value: &mut f64| {
        ui.horizontal(|ui| {
            ui.label(label);
            ui.add(crate::number_field::NumberField::new(value).speed(0.1).suffix(unit));
        });
    };
    // Split and Imprint each cut with a plane or a body, or with a path. A new Fill fills
    // a path or a face; a made one keeps its kind, since a filled path is a body of its own.
    let second =
        matches!(edit, ShapeEdit::SplitBySheet { .. } | ShapeEdit::ImprintPath { .. } | ShapeEdit::FillFace { .. });
    let switch = match edit {
        ShapeEdit::Split { .. } | ShapeEdit::SplitBySheet { .. } => Some(("Cut with a plane", "Cut with a path")),
        ShapeEdit::Imprint { .. } | ShapeEdit::ImprintPath { .. } => Some(("Imprint a body", "Imprint a path")),
        ShapeEdit::Fill { .. } | ShapeEdit::FillFace { .. } if !editing => Some(("Fill a path", "Fill a face")),
        _ => None,
    };
    if let Some((first, other)) = switch {
        let mut chosen = second;
        ui.horizontal(|ui| {
            ui.radio_value(&mut chosen, false, first);
            ui.radio_value(&mut chosen, true, other);
        });
        if chosen != second {
            *edit = switched(edit, tools);
        }
    }
    match edit {
        ShapeEdit::Split { point, normal, keep_above } => {
            vector(ui, "Point on plane (mm)", point);
            vector(ui, "Plane normal", normal);
            ui.radio_value(keep_above, true, "Keep above");
            ui.radio_value(keep_above, false, "Keep below");
        }
        ShapeEdit::SplitBySheet { path, direction, keep_above } => {
            crate::sweep_panel::page(ui, path, 10.0, crate::sweep_panel::PathRole::Sheet, properties::coord);
            crate::sweep_panel::offset(ui, path, *direction, properties::coord);
            vector(ui, "Sweep direction", direction);
            ui.label(
                egui::RichText::new(
                    "The path sweeps a sheet both ways along the direction. It must cut through the body.",
                )
                .size(11.0)
                .color(crate::theme::muted()),
            );
            ui.radio_value(keep_above, true, "Keep above")
                .on_hover_text("The side the path's direction turned toward the sweep direction faces");
            ui.radio_value(keep_above, false, "Keep below");
        }
        ShapeEdit::Imprint { tool } => {
            if tools.is_empty() {
                ui.label("Create a second body to use as the imprint tool.");
            }
            for (key, name) in tools {
                ui.radio_value(tool, *key, name.as_str());
            }
        }
        ShapeEdit::ImprintPath { path, direction, faces } => {
            crate::sweep_panel::page(ui, path, 10.0, crate::sweep_panel::PathRole::Sheet, properties::coord);
            crate::sweep_panel::offset(ui, path, direction.unwrap_or([0.0, 0.0, 1.0]), properties::coord);
            let mut project = direction.is_some();
            if ui.checkbox(&mut project, "Project along a direction").changed() {
                *direction = project.then_some([0.0, 0.0, 1.0]);
                faces.clear();
            }
            match direction {
                Some(direction) => {
                    vector(ui, "Projection direction", direction);
                    let picked = match faces.len() {
                        0 => "Click faces to divide. With none, every face the projection meets is divided.".to_owned(),
                        1 => "1 face picked. Click a face again to remove it.".to_owned(),
                        n => format!("{n} faces picked. Click a face again to remove it."),
                    };
                    ui.label(egui::RichText::new(picked).size(11.0).color(crate::theme::muted()));
                }
                None => {
                    ui.label(
                        egui::RichText::new("The path's curves divide the faces they lie on.")
                            .size(11.0)
                            .color(crate::theme::muted()),
                    );
                }
            }
        }
        ShapeEdit::Fill { path } => {
            crate::sweep_panel::page(ui, path, 10.0, crate::sweep_panel::PathRole::Sheet, properties::coord);
            ui.label(
                egui::RichText::new("The path ends where it starts. The fill is a body of its own.")
                    .size(11.0)
                    .color(crate::theme::muted()),
            );
        }
        ShapeEdit::FillFace { face } => {
            let picked = match face {
                None => "Click the face to fill.".to_owned(),
                Some(face) => format!("{} picked. Click another face to fill it instead.", face.label),
            };
            ui.label(egui::RichText::new(picked).size(11.0).color(crate::theme::muted()));
        }
        ShapeEdit::ExtendSurface { along_v, target } => {
            ui.horizontal(|ui| {
                ui.radio_value(along_v, false, "Extend U");
                ui.radio_value(along_v, true, "Extend V");
            });
            scalar(ui, "New boundary parameter", "", target);
        }
        ShapeEdit::Twist { point, axis, angle, length } => {
            vector(ui, "Axis point (mm)", point);
            vector(ui, "Axis direction", axis);
            scalar(ui, "Rotation", "°", angle);
            scalar(ui, "Over length", " mm", length);
        }
        ShapeEdit::Bend { point, axis, toward, radius } => {
            vector(ui, "Axis point (mm)", point);
            vector(ui, "Axis direction", axis);
            vector(ui, "Bend toward", toward);
            scalar(ui, "Radius", " mm", radius);
        }
    }
}

/// The other form of a Split, an Imprint or a Fill: a plane or a body becomes a path, a
/// path to fill becomes a face, and back.
fn switched(edit: &soliddraft_model::ShapeEdit, tools: &[(u32, String)]) -> soliddraft_model::ShapeEdit {
    let path = || soliddraft_kernel_api::Sweep::line([-50.0, 0.0, 0.0], [50.0, 0.0, 0.0], String::from("travel"));
    match edit {
        ShapeEdit::Split { keep_above, .. } => {
            ShapeEdit::SplitBySheet { path: path(), direction: [0.0, 0.0, 1.0], keep_above: *keep_above }
        }
        ShapeEdit::SplitBySheet { keep_above, .. } => {
            ShapeEdit::Split { point: [0.0; 3], normal: [0.0, 0.0, 1.0], keep_above: *keep_above }
        }
        ShapeEdit::Imprint { .. } => {
            ShapeEdit::ImprintPath { path: path(), direction: Some([0.0, 0.0, 1.0]), faces: Vec::new() }
        }
        ShapeEdit::ImprintPath { .. } => ShapeEdit::Imprint { tool: tools.first().map_or(0, |(key, _)| *key) },
        ShapeEdit::Fill { .. } => ShapeEdit::FillFace { face: None },
        ShapeEdit::FillFace { .. } => ShapeEdit::Fill { path: fill_square() },
        other => other.clone(),
    }
}

pub(crate) struct Context {
    /// The form edits a feature already in the tree.
    editing: bool,
    imprint_tools: Vec<(u32, String)>,
    sketches: Vec<(crate::document::FeatureId, String)>,
    /// The closed regions of the extruded sketch, with their names for people.
    contours: Vec<(soliddraft_model::Contour, String)>,
    /// A solid feature comes before the one in the form, so it can merge into it.
    can_merge: bool,
    /// Sketches with geometry that no feature uses yet, for a feature asking for one.
    free_sketches: Vec<(crate::document::FeatureId, String)>,
    planes: Vec<(soliddraft_model::FeatureId, String)>,
    datums: Vec<(crate::document::PlaneKind, String)>,
    sweep_radius: f64,
    loft_choices: Vec<(soliddraft_model::LoftProfile, String)>,
    pattern_choices: Vec<(soliddraft_model::FeatureId, String)>,
    /// The grades the kernel builds for a lattice's or a gyroid's field.
    grades: properties::GradeChoices,
    /// Whether the kernel builds a graded wall for the open Shell or Thicken.
    graded_thickness: bool,
    /// What the sheet metal forms read from the part.
    sheet: crate::sheet_metal::form::Facts,
    /// What the plastic part forms read from the part.
    plastic: crate::plastic::form::Facts,
}

impl Context {
    /// The reference planes before the feature, for plane choices.
    pub(crate) fn planes(&self) -> &[(soliddraft_model::FeatureId, String)] {
        &self.planes
    }

    /// The sketches no feature uses yet, for a feature asking for its sketch.
    pub(crate) fn free_sketches(&self) -> &[(crate::document::FeatureId, String)] {
        &self.free_sketches
    }
}

/// The open form's fields as the feature panel shows them: [`spec`], with a Thickness
/// grade section for a Shell or Thicken whose wall the kernel can grade.
pub(crate) fn form_spec(params: &EditorParams, context: &Context) -> Spec {
    let mut spec = spec(params, context.planes(), context.free_sketches());
    if context.graded_thickness {
        let linear = match params {
            EditorParams::Shell(p) => matches!(p.thickness, Grade::Linear(_)),
            EditorParams::Thicken(p) => matches!(p.thickness, Grade::Linear(_)),
            _ => false,
        };
        let rows = if linear { 5 } else { 1 };
        spec.fields.push(Field::new(Key::ThicknessGrade, "", "Thickness grade", 280.0).sheet().count(rows));
    }
    spec
}

/// What the fields of the open form read besides its parameters: the part's sketches,
/// planes and the choices its lists offer.
pub(crate) fn context(state: &crate::state::AppState) -> Option<Context> {
    let editor = state.editor.as_ref()?;
    let target = editor.target.and_then(|id| state.doc.index_of(id)).unwrap_or(state.doc.features.len());
    let wall = match &editor.params {
        EditorParams::Shell(p) if !p.open_faces.is_all() => Some((OpKind::Shell, &p.thickness)),
        EditorParams::Thicken(p) => Some((OpKind::Thicken, &p.thickness)),
        _ => None,
    };
    let graded_thickness = wall.is_some_and(|(op, _)| {
        let before = if editor.target.is_some() { state.doc.body_before(target) } else { state.doc.display_body() };
        before.is_some_and(|body| state.doc.kernel().graded_thickness_available(op, body))
    });
    let profile_sketch = match &editor.params {
        EditorParams::Extrude(p) => p.sketch,
        EditorParams::Cut(p) => Some(p.sketch),
        _ => None,
    };
    Some(Context {
        editing: editor.target.is_some(),
        sheet: crate::sheet_metal::form::facts(&state.doc, &editor.params, editor.target),
        plastic: crate::plastic::form::facts(&state.doc),
        graded_thickness,
        imprint_tools: if matches!(
            editor.params,
            EditorParams::Shape(ShapeEdit::Imprint { .. } | ShapeEdit::ImprintPath { .. })
        ) {
            state
                .doc
                .model()
                .live_bodies()
                .into_iter()
                .filter(|(key, _)| *key != state.doc.active_body)
                .map(|(key, _)| (key, state.doc.body_name(key)))
                .collect()
        } else {
            Vec::new()
        },
        pattern_choices: if matches!(editor.params, EditorParams::Pattern(_)) {
            crate::properties::pattern_sources(&state.doc, target)
        } else {
            Vec::new()
        },
        loft_choices: if matches!(editor.params, EditorParams::Loft(_)) {
            crate::loft_panel::choices(&state.doc, target)
        } else {
            Vec::new()
        },
        sketches: state.doc.features.iter().filter(|f| f.is_sketch()).map(|f| (f.id, f.name.clone())).collect(),
        free_sketches: if matches!(editor.params, EditorParams::PickSketch(_)) {
            state
                .doc
                .features
                .iter()
                .filter(|f| f.sketch().is_some_and(|s| !s.sketch.is_empty()))
                .filter(|f| state.doc.consumer_of(f.id).is_none())
                .map(|f| (f.id, f.name.clone()))
                .collect()
        } else {
            Vec::new()
        },
        planes: state
            .doc
            .features
            .iter()
            .take(target)
            .filter(|f| f.kind.is_plane())
            .map(|f| (soliddraft_model::FeatureId(f.id as u32), f.name.clone()))
            .collect(),
        datums: crate::document::PlaneKind::ALL
            .into_iter()
            .map(|p| (p, state.doc.model().datum_name(p.to_model()).to_owned()))
            .collect(),
        grades: match &editor.params {
            EditorParams::Lattice(l) => properties::GradeChoices::ask(
                state.doc.kernel().as_ref(),
                soliddraft_kernel_api::GradedField::LatticeRadius,
                l.radius_mm.as_ref(),
            ),
            EditorParams::Gyroid(g) => properties::GradeChoices::ask(
                state.doc.kernel().as_ref(),
                soliddraft_kernel_api::GradedField::GyroidLevel,
                Some(&g.level),
            ),
            _ => properties::GradeChoices::default(),
        },
        sweep_radius: match &editor.params {
            EditorParams::Sweep(s) => state.doc.sweep_anchor(s.sketch.0 as u64).map_or(10.0, |(_, radius)| radius),
            _ => 0.0,
        },
        contours: profile_sketch
            .and_then(|id| state.doc.model().built_sketch(soliddraft_model::FeatureId(id as u32)))
            .and_then(|built| built.regions.as_ref().ok())
            .map(|regions| {
                regions
                    .iter()
                    .enumerate()
                    .map(|(i, region)| {
                        let edges =
                            region.outer.entities.len() + region.holes.iter().map(|h| h.entities.len()).sum::<usize>();
                        let holes = match region.holes.len() {
                            0 => String::new(),
                            1 => ", 1 hole".to_owned(),
                            n => format!(", {n} holes"),
                        };
                        (
                            soliddraft_model::Contour::of(region),
                            format!("Contour {} ({}{holes})", i + 1, crate::picks_table::counted(edges, "edge")),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default(),
        // Merge result means something once a solid feature comes before this one.
        can_merge: state.doc.features.iter().take(target).any(|f| {
            !f.kind.is_plane()
                && !matches!(f.kind, crate::document::FeatureKind::Sketch(_))
                && Some(f.id) != editor.target
        }),
    })
}

/// The message the open form shows: why OK was refused, a refused size or pick, or why
/// the preview failed.
pub(crate) fn message(editor: &crate::state::FeatureEditor) -> Option<String> {
    editor
        .refusal()
        .or(editor.feedback.size.as_deref())
        .or(editor.feedback.second_size.as_deref())
        .or(editor.feedback.pick.as_deref())
        .or(editor.error.as_deref())
        .map(crate::geometry_message::for_user)
}

/// Whether section `group` of the form is one a tick box turns on, and if so whether it
/// is on: Direction 2 and Thin feature of an extrusion or cut.
pub fn section_toggle(params: &EditorParams, group: &str) -> Option<bool> {
    let choices = match params {
        EditorParams::Extrude(p) => &p.choices,
        EditorParams::Cut(p) => &p.choices,
        _ => return None,
    };
    match group {
        DIRECTION_2 => Some(choices.direction2.is_some()),
        THIN => Some(choices.thin.is_some()),
        _ => None,
    }
}

/// Turns section `group` on or off. Turning it on starts from defaults: 10 mm blind for
/// Direction 2, a 1 mm one-sided wall for a thin feature.
pub fn set_section(params: &mut EditorParams, group: &str, on: bool) {
    let choices = match params {
        EditorParams::Extrude(p) => &mut p.choices,
        EditorParams::Cut(p) => &mut p.choices,
        _ => return,
    };
    match group {
        DIRECTION_2 => choices.direction2 = on.then(Default::default),
        THIN => {
            choices.thin = on.then_some(soliddraft_model::ThinFeature {
                thickness: 1.0,
                side: soliddraft_model::ThinSide::One { reverse: false },
            });
            if on {
                // A thin feature follows the sketch's curves, not chosen regions.
                choices.contours.clear();
            }
        }
        _ => {}
    }
}

/// Why the Draft box is greyed while the extrusion goes both ways.
const ONE_WAY_DRAFT: &str = "A draft works in one direction, so use a sharp taper or turn Direction 2 off.";

/// The Draft option beside the other choices. A draft of a thin wall, or of both
/// directions, cannot be made: the box is greyed and says what to do instead. A sharp taper
/// works in both directions.
fn draft_with(
    ui: &mut egui::Ui,
    key: Key,
    draft: &mut Option<crate::document::ExtrudeDraft>,
    choices: &mut crate::document::ExtrudeChoices,
) {
    if key == Key::TaperOn && draft.is_none() && choices.thin.is_none() {
        // Keep the alternatives on one row so the wall thickness field stays in reach.
        ui.horizontal(|ui| {
            if choices.taper.is_none() {
                if choices.direction2.is_some() {
                    ui.add_enabled_ui(false, |ui| {
                        ui.checkbox(&mut false, "Draft");
                    })
                    .response
                    .on_disabled_hover_text(ONE_WAY_DRAFT);
                } else {
                    draft_option(ui, key, draft);
                }
            }
            sharp_taper(ui, choices);
        });
        return;
    }
    if key == Key::TaperOn && choices.taper.is_some() {
        sharp_taper(ui, choices);
        return;
    }
    let why = if choices.direction2.is_some() {
        Some(ONE_WAY_DRAFT)
    } else if choices.thin.is_some() {
        Some("A thin feature cannot take a draft, so turn one of them off.")
    } else {
        None
    };
    match why {
        None => draft_option(ui, key, draft),
        Some(why) => {
            if key == Key::TaperOn {
                *draft = None;
                ui.add_enabled_ui(false, |ui| {
                    ui.checkbox(&mut false, "Draft");
                })
                .response
                .on_disabled_hover_text(why);
            }
        }
    }
}

fn sharp_taper(ui: &mut egui::Ui, choices: &mut crate::document::ExtrudeChoices) {
    let mut enabled = choices.taper.is_some();
    if ui.checkbox(&mut enabled, "Sharp taper").changed() {
        choices.taper = enabled.then_some(3.0);
    }
    if let Some(angle) = &mut choices.taper {
        ui.add(crate::number_field::NumberField::new(angle).speed(0.1).suffix("°"))
            .on_hover_text("Positive narrows the material away from the sketch");
    }
}

/// One field of the Draft option. Ticking it starts at three degrees inward.
fn draft_option(ui: &mut egui::Ui, key: Key, draft: &mut Option<crate::document::ExtrudeDraft>) {
    match (key, draft.as_mut()) {
        (Key::TaperOn, _) => {
            let mut on = draft.is_some();
            if ui.checkbox(&mut on, "Draft").on_hover_text("Taper the side faces from the sketch plane").changed() {
                *draft = on.then(Default::default);
            }
        }
        (Key::TaperAngle, Some(d)) => number(
            ui,
            "Draft angle",
            "°",
            crate::number_field::NumberField::new(&mut d.angle).speed(0.25).range(0.01..=89.0).fixed_decimals(2),
        ),
        (Key::TaperOutward, Some(d)) => {
            ui.checkbox(&mut d.outward, "Outward").on_hover_text("Widen the sides as they grow, not narrow them");
        }
        _ => {}
    }
}

pub(crate) fn number(ui: &mut egui::Ui, label: &str, unit: &str, widget: impl egui::Widget) {
    number_field(ui, label, unit, widget);
}

fn number_field(ui: &mut egui::Ui, label: &str, unit: &str, widget: impl egui::Widget) -> egui::Response {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width().max(36.0), 24.0), egui::Sense::hover());
    let response = crate::form_bar::value_cell(ui, rect, unit, |ui, inner| ui.put(inner, widget));
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::DragValue, true, format!("{label} value")));
    response
}

/// An extrusion's Depth, which takes the keyboard when `focus`, as a double-click on the
/// preview's depth asks.
fn depth_field(ui: &mut egui::Ui, value: &mut f64, focus: bool) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width().max(36.0), 24.0), egui::Sense::hover());
    let widget = crate::number_field::NumberField::new(value).speed(0.5).range(0.01..=100_000.0).fixed_decimals(2);
    let response = crate::form_bar::value_cell(ui, rect, "mm", |ui, inner| ui.put(inner, widget));
    if focus {
        response.request_focus();
    }
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::DragValue, true, "Depth value"));
}

pub(crate) fn mm(ui: &mut egui::Ui, label: &str, value: &mut f64) {
    number(
        ui,
        label,
        "mm",
        crate::number_field::NumberField::new(value).speed(0.5).range(0.01..=100_000.0).fixed_decimals(2),
    );
}

/// A choice whose box and open entries a browser check can find: the box is noted as
/// `label` and each entry of its open list as `label: entry` (see `web::shown_controls`).
fn noted_choice<T: Clone + PartialEq>(ui: &mut egui::Ui, label: &str, value: &mut T, choices: &[(T, String)]) {
    let text = choices.iter().find(|(v, _)| v == value).map_or_else(|| "Custom".to_owned(), |(_, s)| s.clone());
    let shown = egui::ComboBox::from_id_salt(label).width(ui.available_width().max(40.0)).selected_text(text).show_ui(
        ui,
        |ui| {
            for (v, entry) in choices {
                let _response = ui.selectable_value(value, v.clone(), entry);
                #[cfg(target_arch = "wasm32")]
                crate::web::show_visible_control(ui, format!("{label}: {entry}"), _response.rect);
            }
        },
    );
    #[cfg(target_arch = "wasm32")]
    crate::web::show_visible_control(ui, label, shown.response.rect);
    shown.response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, label));
}

/// The nominal size of a metric thread. Another size takes its coarse pitch.
pub(crate) fn thread_size(ui: &mut egui::Ui, thread: &mut soliddraft_model::thread::HoleThread) {
    use soliddraft_model::thread::{HoleThread, METRIC, metric};
    let mut nominal = thread.size;
    let sizes: Vec<(f64, String)> =
        METRIC.iter().map(|size| (size.nominal, format!("M{}", crate::document::fmt_mm(size.nominal)))).collect();
    noted_choice(ui, "Thread size", &mut nominal, &sizes);
    if nominal != thread.size
        && let Some(size) = metric(nominal)
    {
        *thread =
            HoleThread { class: std::mem::take(&mut thread.class), length: thread.length, ..HoleThread::coarse(size) };
    }
}

/// The pitch of a metric thread, among those of its size.
pub(crate) fn thread_pitch(ui: &mut egui::Ui, thread: &mut soliddraft_model::thread::HoleThread) {
    let Some(size) = thread.metric() else { return };
    let label = |pitch: f64| {
        format!("{} mm{}", crate::document::fmt_mm(pitch), if size.coarse == pitch { " coarse" } else { " fine" })
    };
    let pitches: Vec<(f64, String)> = size.pitches().map(|pitch| (pitch, label(pitch))).collect();
    noted_choice(ui, "Thread pitch", &mut thread.pitch, &pitches);
}

/// The tolerance class of a thread, among the usual ones.
pub(crate) fn thread_class(ui: &mut egui::Ui, thread: &mut soliddraft_model::thread::HoleThread, classes: &[&str]) {
    egui::ComboBox::from_id_salt("thread_class")
        .width(ui.available_width())
        .selected_text(thread.class.clone())
        .show_ui(ui, |ui| {
            for class in classes {
                ui.selectable_value(&mut thread.class, (*class).to_owned(), *class);
            }
        })
        .response
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, "Tolerance class"));
}

fn direct_face_pick(ui: &mut egui::Ui, face: &mut Option<soliddraft_model::FaceRef>, prompt: &str) {
    if let Some(selected) = face {
        let clear = ui
            .horizontal(|ui| {
                ui.label(&selected.label);
                ui.small_button("Clear").clicked()
            })
            .inner;
        if clear {
            *face = None;
        }
    } else {
        ui.label(prompt);
    }
}

/// The copies of a linear pattern or grid, one switch each, rows from the top. A copy
/// switched off is left out; the original always stays.
fn pattern_cells(ui: &mut egui::Ui, p: &mut soliddraft_model::PatternFeature) {
    let PatternSpec::Linear { count, second, .. } = p.layout else { return };
    let rows = second.map_or(1, |row| row.count);
    if count.saturating_mul(rows) > 400 {
        readout(ui, format!("{} left out", p.skipped.len()));
        return;
    }
    egui::Grid::new("pattern_cells").spacing([2.0, 2.0]).show(ui, |ui| {
        for j in (0..rows).rev() {
            for i in 0..count {
                let cell = [i, j];
                let mut kept = !p.skips(cell);
                let name =
                    format!("Copy {}", soliddraft_kernel_api::copy_label(i + soliddraft_kernel_api::GRID_STRIDE * j));
                let response = ui
                    .add_enabled(cell != [0, 0], egui::Checkbox::without_text(&mut kept))
                    .on_hover_text(&name)
                    .on_disabled_hover_text("The original stays");
                response.widget_info(|| {
                    egui::WidgetInfo::selected(egui::WidgetType::Checkbox, cell != [0, 0], kept, &name)
                });
                if response.changed() {
                    if kept {
                        p.skipped.retain(|c| *c != cell);
                    } else {
                        p.skipped.push(cell);
                        p.skipped.sort();
                    }
                }
            }
            ui.end_row();
        }
    });
}

fn choice<T: Copy + PartialEq>(ui: &mut egui::Ui, name: &str, value: &mut T, choices: &[(T, &str)]) {
    let text = choices.iter().find(|(v, _)| v == value).map_or("Custom", |(_, s)| *s);
    egui::ComboBox::from_id_salt(name)
        .width(ui.available_width().max(40.0))
        .selected_text(text)
        .show_ui(ui, |ui| {
            for (v, label) in choices {
                ui.selectable_value(value, *v, *label);
            }
        })
        .response
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, name));
}

pub(crate) fn readout(ui: &mut egui::Ui, text: impl Into<String>) {
    let text = text.into();
    ui.add(egui::Label::new(&text).truncate()).on_hover_text(text);
}

fn axis(ui: &mut egui::Ui, name: &str, value: &mut soliddraft_kernel_api::Vec3) {
    use soliddraft_kernel_api::Vec3;
    choice(
        ui,
        name,
        value,
        &[(Vec3::X, "X"), (Vec3::Y, "Y"), (Vec3::Z, "Z"), (-Vec3::X, "-X"), (-Vec3::Y, "-Y"), (-Vec3::Z, "-Z")],
    );
}

fn end(ui: &mut egui::Ui, salt: &str, value: &mut crate::document::EndKind, cut: bool, linked: bool) {
    use crate::document::EndKind;
    let text = match value {
        EndKind::Blind => "Blind",
        EndKind::ThroughAll => "Through all",
        EndKind::UpToFace(_) => "Up to face",
        EndKind::UpToNext => "Up to next",
    };
    egui::ComboBox::from_id_salt(salt).width(ui.available_width()).selected_text(text).show_ui(ui, |ui| {
        ui.selectable_value(value, EndKind::Blind, "Blind");
        if cut {
            ui.selectable_value(value, EndKind::ThroughAll, "Through all");
        }
        if linked {
            let chosen = matches!(value, EndKind::UpToFace(_));
            if ui.selectable_label(chosen, "Up to face").clicked() && !chosen {
                *value = EndKind::UpToFace(None);
            }
        }
        if linked {
            ui.selectable_value(value, EndKind::UpToNext, "Up to next");
        }
    });
}

/// Merge result. With nothing before the feature to merge into, the box is ticked and
/// greyed: the first solid starts the body.
fn merge(ui: &mut egui::Ui, merge: &mut bool, can_merge: bool) {
    ui.add_enabled_ui(can_merge, |ui| {
        let mut shown = *merge || !can_merge;
        let response =
            ui.checkbox(&mut shown, "Merge result").on_hover_text("Join the body it grows from. Off makes a new body");
        #[cfg(target_arch = "wasm32")]
        crate::web::show_visible_control(ui, "Merge result", response.rect);
        if response.changed() {
            *merge = shown;
        }
    })
    .response
    .on_disabled_hover_text("The first solid feature starts the body");
}

/// True for the fields of From, Direction 2, Thin feature and Selected contours.
fn shared_key(key: Key) -> bool {
    matches!(
        key,
        Key::From
            | Key::StartPick
            | Key::StartOffset
            | Key::StartReverse
            | Key::End2
            | Key::Depth2
            | Key::UpToFace2
            | Key::ThinType
            | Key::ThinThickness
            | Key::ThinReverse
            | Key::ThinOther
            | Key::Contours
    )
}

/// One field of From, Direction 2, Thin feature or Selected contours.
fn shared(
    ui: &mut egui::Ui,
    key: Key,
    choices: &mut crate::document::ExtrudeChoices,
    cut: bool,
    linked: bool,
    context: &Context,
) {
    use soliddraft_model::ThinSide;
    match key {
        Key::From => {
            let mut kind = match choices.from {
                StartKind::SketchPlane => 0,
                StartKind::Surface(_) => 1,
                StartKind::Vertex(_) => 2,
                StartKind::Offset { .. } => 3,
            };
            let was = kind;
            noted_choice(
                ui,
                "Extrude from",
                &mut kind,
                &[
                    (0, "Sketch plane".into()),
                    (1, "Surface/Face/Plane".into()),
                    (2, "Vertex".into()),
                    (3, "Offset".into()),
                ],
            );
            if kind != was {
                choices.from = match kind {
                    1 => StartKind::Surface(None),
                    2 => StartKind::Vertex(None),
                    3 => StartKind::Offset { distance: 5.0, reverse: false },
                    _ => StartKind::SketchPlane,
                };
            }
        }
        Key::StartPick => {
            let picked = match &choices.from {
                StartKind::Surface(Some(plane)) => Some(crate::document::plane_ref_label(plane)),
                StartKind::Vertex(Some(vertex)) if !vertex.label.is_empty() => Some(vertex.label.clone()),
                StartKind::Vertex(Some(_)) => Some("Vertex".into()),
                _ => None,
            };
            match picked {
                Some(label) => {
                    ui.horizontal(|ui| {
                        if ui.small_button("Change").on_hover_text("Pick the start again").clicked() {
                            choices.from = match choices.from {
                                StartKind::Vertex(_) => StartKind::Vertex(None),
                                _ => StartKind::Surface(None),
                            };
                        }
                        readout(ui, label);
                    });
                }
                None => readout(
                    ui,
                    if matches!(choices.from, StartKind::Vertex(_)) {
                        "Click a vertex"
                    } else {
                        "Click a planar face or a plane"
                    },
                ),
            }
        }
        Key::StartOffset => {
            if let StartKind::Offset { distance, .. } = &mut choices.from {
                mm(ui, "Start offset", distance);
            }
        }
        Key::StartReverse => {
            if let StartKind::Offset { reverse, .. } = &mut choices.from {
                ui.checkbox(reverse, "Reverse offset").on_hover_text("Measure the offset against the first direction");
            }
        }
        Key::End2 => {
            if let Some(d) = &mut choices.direction2 {
                end(ui, "end2", &mut d.end, cut, linked);
            }
        }
        Key::Depth2 => {
            if let Some(d) = &mut choices.direction2 {
                mm(ui, "Depth 2", &mut d.depth);
            }
        }
        Key::UpToFace2 => {
            if let Some(crate::document::Direction2 { end: EndKind::UpToFace(face), .. }) = &choices.direction2 {
                readout(ui, face.as_ref().map(|f| f.label.as_str()).unwrap_or("Click a face"));
            }
        }
        Key::ThinType => {
            if let Some(thin) = &mut choices.thin {
                let mut kind = match thin.side {
                    ThinSide::One { .. } => 0,
                    ThinSide::MidPlane => 1,
                    ThinSide::Two { .. } => 2,
                };
                let was = kind;
                noted_choice(
                    ui,
                    "Thin type",
                    &mut kind,
                    &[(0, "One direction".into()), (1, "Mid-plane".into()), (2, "Two directions".into())],
                );
                if kind != was {
                    thin.side = match kind {
                        1 => ThinSide::MidPlane,
                        2 => ThinSide::Two { other: thin.thickness },
                        _ => ThinSide::One { reverse: false },
                    };
                }
            }
        }
        Key::ThinThickness => {
            if let Some(thin) = &mut choices.thin {
                mm(ui, "Wall thickness", &mut thin.thickness);
            }
        }
        Key::ThinReverse => {
            if let Some(soliddraft_model::ThinFeature { side: ThinSide::One { reverse }, .. }) = &mut choices.thin {
                ui.checkbox(reverse, "Reverse side").on_hover_text("Put the wall on the other side of the sketch");
            }
        }
        Key::ThinOther => {
            if let Some(soliddraft_model::ThinFeature { side: ThinSide::Two { other }, .. }) = &mut choices.thin {
                mm(ui, "Second thickness", other);
            }
        }
        Key::Contours => {
            if choices.thin.is_some() {
                readout(ui, "A thin feature follows every curve of the sketch");
                return;
            }
            if context.contours.is_empty() {
                readout(ui, "The sketch has no closed contours");
                return;
            }
            for (contour, label) in &context.contours {
                let mut on = choices.contours.contains(contour);
                if ui.checkbox(&mut on, label).changed() {
                    if on {
                        choices.contours.push(contour.clone());
                    } else {
                        choices.contours.retain(|c| c != contour);
                    }
                }
            }
            ui.colored_label(
                crate::theme::muted(),
                if choices.contours.is_empty() { "None ticked: every contour" } else { "Only the ticked contours" },
            );
        }
        _ => {}
    }
}

fn thickness(ui: &mut egui::Ui, label: &str, grade: &mut soliddraft_model::FieldGrade, available: bool) -> bool {
    match grade {
        Grade::Constant(value) => {
            let _response = number_field(ui, label, "mm", crate::number_field::NumberField::new(value).speed(0.1));
            #[cfg(target_arch = "wasm32")]
            crate::web::show_control("Thickness value", _response.rect);
        }
        Grade::Linear(_) if available => return ui.button("Linear grade").clicked(),
        // A grade this wall cannot take here: offer the constant it starts from.
        _ => {
            let start = grade.endpoints().first().copied().unwrap_or(1.0);
            let response = ui.button("Use constant");
            #[cfg(target_arch = "wasm32")]
            crate::web::show_control("Use constant", response.rect);
            if response.clicked() {
                *grade = Grade::Constant(start);
            }
        }
    }
    false
}

/// The edges a fillet or chamfer holds, in the picks table.
fn picked_edges(ui: &mut egui::Ui, editor: &mut crate::state::FeatureEditor) {
    let labels: Vec<String> = editor.edges().iter().map(|e| e.label.to_string()).collect();
    let outcome = Table::new("edges", "edge", "Click edges or faces", Icon::Axis).show(ui, &labels);
    if let Some(edges) = editor.edges_mut() {
        outcome.apply(edges);
    }
}

pub(crate) fn source_plane(source: &soliddraft_model::SketchPlane) -> soliddraft_model::PlaneRef {
    use soliddraft_model::{PlaneRef, SketchPlane};
    match source {
        SketchPlane::Datum { datum, .. } => PlaneRef::Datum { datum: *datum, offset: 0.0 },
        SketchPlane::Feature { feature, .. } => PlaneRef::Feature { feature: *feature },
        SketchPlane::Face { face } | SketchPlane::FaceOffset { face, .. } => PlaneRef::Face { face: face.clone() },
        // Only a sketch takes another component's face; the model refuses a reference
        // plane that does, so Top stands in should a file hold one.
        SketchPlane::Context { .. } => PlaneRef::Datum { datum: soliddraft_model::DatumPlane::Top, offset: 0.0 },
    }
}

pub(crate) fn set_source(source: &mut soliddraft_model::SketchPlane, plane: soliddraft_model::PlaneRef, offset: f64) {
    use soliddraft_model::{PlaneRef, SketchPlane};
    *source = match plane {
        PlaneRef::Datum { datum, .. } => SketchPlane::Datum { datum, offset },
        PlaneRef::Feature { feature } => SketchPlane::Feature { feature, offset },
        PlaneRef::Face { face } => SketchPlane::FaceOffset { face, offset },
    };
}

/// Draws field `key` of the open form. Returns true when the field asks for its
/// details, such as a path's or a hole's position list.
pub(crate) fn render(
    ui: &mut egui::Ui,
    key: Key,
    editor: &mut crate::state::FeatureEditor,
    context: &Context,
    actions: &mut Vec<crate::state::AppAction>,
) -> bool {
    use crate::{
        document::{EndKind, SketchPlane},
        properties,
        state::AppAction,
    };
    use soliddraft_kernel_api::{HoleDepth, LatticeCell};
    if key == Key::Edges {
        picked_edges(ui, editor);
        return false;
    }
    if let Key::Plastic(key) = key {
        match &mut editor.params {
            EditorParams::Parting(parting) => {
                crate::plastic::form::render_parting(ui, key, parting, &context.planes);
            }
            EditorParams::Plastic(form) => crate::plastic::form::render(ui, key, form, context.plastic),
            _ => {}
        }
        return false;
    }
    if let Key::Sheet(key) = key {
        let sketch_name = |id| {
            context.sketches.iter().find(|(i, _)| *i == id).map_or_else(|| "Missing sketch".into(), |(_, n)| n.clone())
        };
        crate::sheet_metal::form::render(ui, key, &mut editor.params, &context.sheet, &sketch_name);
        return false;
    }
    if let Key::QuickProfile(circle) = key {
        let (name, profile) = if circle {
            ("Circle", ProfileKind::Circle { diameter: 24.0 })
        } else {
            ("Rectangle", ProfileKind::Rectangle { width: 60.0, height: 40.0 })
        };
        let button =
            ui.button(name).on_hover_text(format!("Extrude a sized {} on an origin plane", name.to_lowercase()));
        #[cfg(target_arch = "wasm32")]
        crate::web::show_visible_control(ui, name, button.rect);
        if button.clicked() {
            editor.params = EditorParams::Extrude(crate::document::ExtrudeParams { profile, ..Default::default() });
        }
        return false;
    }
    let sketch_name =
        |id| context.sketches.iter().find(|(i, _)| *i == id).map(|(_, n)| n.as_str()).unwrap_or("Missing sketch");
    let mut editor_focus = key == Key::Depth && std::mem::take(&mut editor.focus_depth);
    match (&mut editor.params, key) {
        (EditorParams::Shape(edit), Key::ShapeFields) => {
            shape_fields(ui, edit, &context.imprint_tools, context.editing)
        }
        (EditorParams::Offset(p), Key::Offset) => {
            number(ui, "Offset", "mm", crate::number_field::NumberField::new(&mut p.distance).speed(0.1));
        }
        (EditorParams::Thicken(p), Key::Thickness) => {
            return thickness(ui, "Thickness", &mut p.thickness, context.graded_thickness);
        }
        (EditorParams::Thicken(p), Key::ThickenSide) => properties::thicken_side(ui, &mut p.side),
        (EditorParams::Wrap(w), Key::Profile) => readout(ui, sketch_name(w.sketch.0 as u64)),
        (EditorParams::Wrap(w), Key::WrapFace) => {
            let picked = match &w.face {
                None => "Click the face to wrap onto: a flat face, or a round one.".to_owned(),
                Some(face) => format!("{} picked. Click another face to wrap onto it instead.", face.label),
            };
            ui.label(egui::RichText::new(picked).size(11.0).color(crate::theme::muted()));
        }
        (EditorParams::Wrap(w), Key::WrapMode) => {
            use soliddraft_kernel_api::WrapMode;
            choice(
                ui,
                "Wrap mode",
                &mut w.mode,
                &[(WrapMode::Emboss, "Emboss"), (WrapMode::Deboss, "Deboss"), (WrapMode::Scribe, "Scribe")],
            );
        }
        (EditorParams::Wrap(w), Key::WrapHeight) => {
            number(
                ui,
                "Height",
                "mm",
                crate::number_field::NumberField::new(&mut w.height).speed(0.1).range(0.0..=f64::MAX),
            );
        }
        (EditorParams::Thicken(p), Key::ThickenFaces) => {
            let labels: Vec<&str> = p.faces.iter().map(|f| f.label.as_str()).collect();
            Table::new("thicken_faces", "face", "Click faces to thicken", Icon::Plane)
                .show(ui, &labels)
                .apply(&mut p.faces);
        }
        (EditorParams::Pattern(p), Key::PatternSource) => properties::pattern_source(ui, p, &context.pattern_choices),
        (EditorParams::Loft(l), Key::LoftProfiles) => {
            let count = l.profiles.len();
            readout(ui, format!("{count} {}", if count == 1 { "profile" } else { "profiles" }));
        }
        (EditorParams::Loft(l), Key::LoftShape) => {
            use soliddraft_kernel_api::LoftShape;
            choice(ui, "loft_shape", &mut l.shape, &[(LoftShape::Ruled, "Ruled"), (LoftShape::Smooth, "Smooth")]);
        }
        (EditorParams::Loft(l), Key::LoftProfileList) => crate::loft_panel::profiles(ui, l, &context.loft_choices),
        (EditorParams::Loft(l), Key::LoftRails) => {
            crate::sweep_panel::rails(ui, &mut l.rails, context.sweep_radius, properties::coord)
        }
        (EditorParams::Extrude(p), Key::Profile) => match p.sketch {
            Some(id) => readout(ui, sketch_name(id)),
            None => {
                let mut rectangle = matches!(p.profile, ProfileKind::Rectangle { .. });
                let was = rectangle;
                choice(ui, "profile", &mut rectangle, &[(true, "Rectangle"), (false, "Circle")]);
                if rectangle != was {
                    p.profile = if rectangle {
                        ProfileKind::Rectangle { width: 60.0, height: 40.0 }
                    } else {
                        ProfileKind::Circle { diameter: 24.0 }
                    };
                }
            }
        },
        (EditorParams::Extrude(p), Key::Width) => {
            if let ProfileKind::Rectangle { width, .. } = &mut p.profile {
                mm(ui, "Width", width);
            }
        }
        (EditorParams::Extrude(p), Key::Height) => {
            if let ProfileKind::Rectangle { height, .. } = &mut p.profile {
                mm(ui, "Height", height);
            }
        }
        (EditorParams::Extrude(p), Key::Diameter) => {
            if let ProfileKind::Circle { diameter } = &mut p.profile {
                mm(ui, "Diameter", diameter);
            }
        }
        (EditorParams::Extrude(p), Key::Plane) => {
            let text = context.datums.iter().find(|(v, _)| *v == p.plane).map(|(_, n)| n.as_str()).unwrap_or("Plane");
            egui::ComboBox::from_id_salt("plane").width(ui.available_width()).selected_text(text).show_ui(ui, |ui| {
                for (plane, name) in &context.datums {
                    ui.selectable_value(&mut p.plane, *plane, name);
                }
            });
        }
        (EditorParams::Extrude(p), Key::End) => end(ui, "end", &mut p.end, false, p.sketch.is_some()),
        (EditorParams::Extrude(p), Key::Merge) => merge(ui, &mut p.merge, context.can_merge),
        (EditorParams::Revolve(_), Key::Merge) => merge(ui, &mut editor.merge, context.can_merge),
        (EditorParams::Revolve(p), Key::RevolveCut) => {
            let mut cut = !p.operation.is_boss();
            let words = "Take the turned shape out of the part instead of adding it";
            let response = ui.checkbox(&mut cut, "Remove material").on_hover_text(words);
            #[cfg(target_arch = "wasm32")]
            crate::web::show_visible_control(ui, "Remove material", response.rect);
            if response.changed() {
                p.operation = if cut { soliddraft_model::ExtrudeOp::Cut } else { soliddraft_model::ExtrudeOp::Boss };
                editor.merge |= cut;
            }
        }
        (EditorParams::Revolve(p), Key::RevolveFlip) => {
            // A revolve turns counter-clockwise about its axis; flipping turns the axis.
            if ui.button("Reverse direction").on_hover_text("Revolve the other way about the axis").clicked() {
                for v in &mut p.axis_direction {
                    *v = -*v;
                }
            }
        }
        (EditorParams::Extrude(p), key) if shared_key(key) => {
            let linked = p.sketch.is_some();
            shared(ui, key, &mut p.choices, false, linked, context)
        }
        (EditorParams::Cut(p), key) if shared_key(key) => shared(ui, key, &mut p.choices, true, true, context),
        (EditorParams::Extrude(p), Key::Depth) => {
            let focus = std::mem::take(&mut editor_focus);
            depth_field(ui, &mut p.depth, focus)
        }
        (EditorParams::Extrude(p), Key::UpToFace) => {
            if let EndKind::UpToFace(face) = &p.end {
                readout(ui, face.as_ref().map(|f| f.label.as_str()).unwrap_or("Click a planar face"));
            }
        }
        (EditorParams::Extrude(p), Key::Flip) => {
            ui.checkbox(&mut p.flip, "Flip direction");
        }
        (EditorParams::Extrude(p), key @ (Key::TaperOn | Key::TaperAngle | Key::TaperOutward)) => {
            draft_with(ui, key, &mut p.draft, &mut p.choices)
        }
        (EditorParams::Cut(p), key @ (Key::TaperOn | Key::TaperAngle | Key::TaperOutward)) => {
            draft_with(ui, key, &mut p.draft, &mut p.choices)
        }
        (EditorParams::Cut(p), Key::Profile) => readout(ui, sketch_name(p.sketch)),
        (EditorParams::Cut(p), Key::End) => {
            let mut value = p.end();
            end(ui, "end", &mut value, true, true);
            if value != p.end() {
                p.set_end(value);
            }
        }
        (EditorParams::Cut(p), Key::Depth) => {
            let focus = std::mem::take(&mut editor_focus);
            depth_field(ui, &mut p.depth, focus)
        }
        (EditorParams::Cut(p), Key::UpToFace) => {
            if let EndKind::UpToFace(face) = p.end() {
                readout(ui, face.as_ref().map(|f| f.label.as_str()).unwrap_or("Click a planar face"));
            }
        }
        (EditorParams::Cut(p), Key::Flip) => {
            ui.checkbox(&mut p.flip, "Flip direction");
        }
        (EditorParams::Revolve(p), Key::Profile) => readout(ui, sketch_name(p.sketch.0 as u64)),
        (EditorParams::Revolve(p), Key::RevolveAxis) => {
            ui.menu_button("Point and direction", |ui| {
                ui.set_width(260.0);
                for (name, values) in [("origin", &mut p.axis_origin), ("direction", &mut p.axis_direction)] {
                    ui.label(name);
                    ui.horizontal(|ui| {
                        for (i, label) in ["X", "Y", "Z"].iter().enumerate() {
                            properties::coord(ui, &format!("revolve {name} {label}"), label, &mut values[i]);
                        }
                    });
                }
            });
        }
        (EditorParams::Revolve(p), Key::Angle) => number(
            ui,
            "Angle",
            "°",
            crate::number_field::NumberField::new(&mut p.angle_deg).speed(1.0).range(0.0..=360.0),
        ),
        (EditorParams::Sweep(p), Key::Profile) => readout(ui, sketch_name(p.sketch.0 as u64)),
        (EditorParams::Sweep(p), Key::PathStart) => {
            if ui
                .button(format!("{:.1}, {:.1}, {:.1}", p.path.start[0], p.path.start[1], p.path.start[2]))
                .on_hover_text("Edit path")
                .clicked()
            {
                return true;
            }
        }
        (EditorParams::Sweep(p), Key::Orientation) => {
            egui::ComboBox::from_id_salt("orientation")
                .width(ui.available_width())
                .selected_text(match p.path.orientation {
                    soliddraft_kernel_api::SweepOrientation::Fixed => "Keep direction",
                    soliddraft_kernel_api::SweepOrientation::FollowPath => "Turn with the path",
                    soliddraft_kernel_api::SweepOrientation::Screw => "Screw",
                })
                .show_ui(ui, |ui| crate::sweep_panel::orientation(ui, &mut p.path));
            crate::sweep_panel::keep_valid(&mut p.path);
        }
        (EditorParams::Sweep(p), Key::SweepPath) => {
            crate::sweep_panel::page(
                ui,
                &mut p.path,
                context.sweep_radius,
                crate::sweep_panel::PathRole::Sweep,
                properties::coord,
            );
            // A helix has no offset.
            if p.path.orientation != soliddraft_kernel_api::SweepOrientation::Screw {
                crate::sweep_panel::offset(ui, &mut p.path, [0.0, 0.0, 1.0], properties::coord);
            }
        }
        (EditorParams::Sweep(p), Key::SweepTwist) => {
            // A twist already saved stays editable, so it can be cleared after the path changes.
            if crate::sweep_panel::turnable(&p.path) || p.twist_deg != 0.0 {
                number(
                    ui,
                    "Twist",
                    "°",
                    crate::number_field::NumberField::new(&mut p.twist_deg).speed(1.0).range(-3600.0..=3600.0),
                );
            } else {
                readout(ui, crate::sweep_panel::ONE_PIECE_PATH);
            }
        }
        (EditorParams::Sweep(p), Key::SweepGuide) => {
            crate::sweep_panel::guide(ui, &mut p.guide, &p.path, context.sweep_radius, properties::coord)
        }
        (EditorParams::Fillet(p), Key::FilletStyle) => {
            let before = p.style;
            let variable = match before {
                FilletStyle::Variable { .. } => p.style,
                _ => FilletStyle::Variable { end_radius: p.radius, reverse: false },
            };
            let setback = match before {
                FilletStyle::CurvatureContinuousSetback { .. } => before,
                _ => FilletStyle::CurvatureContinuousSetback { setback: p.radius * 1.5, fit: Default::default() },
            };
            choice(
                ui,
                "Fillet profile",
                &mut p.style,
                &[
                    (FilletStyle::Circular, "Circular"),
                    (variable, "Variable radius"),
                    (FilletStyle::CurvatureContinuous, "Curvature continuous (G2)"),
                    (FilletStyle::CurvatureContinuousCorner, "G2 with rounded corners"),
                    (setback, "G2 with setback corners"),
                ],
            );
            if p.style != before {
                editor.feedback.second_size = None;
            }
        }
        (EditorParams::Fillet(p), Key::EndRadius | Key::FilletSetback) => {
            let second_size = match (&mut p.style, key) {
                (FilletStyle::Variable { end_radius, .. }, Key::EndRadius) => Some(("End radius", end_radius)),
                (FilletStyle::CurvatureContinuousSetback { setback, .. }, Key::FilletSetback) => {
                    Some(("Setback", setback))
                }
                _ => None,
            };
            if let Some((label, size)) = second_size {
                let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 24.0), egui::Sense::hover());
                properties::size_input(
                    ui,
                    label,
                    size,
                    &mut editor.feedback.second_size,
                    rect,
                    egui::Id::new(("feature_size", editor.target, key)),
                );
            }
        }
        (EditorParams::Fillet(p), Key::SetbackFit) => {
            if let FilletStyle::CurvatureContinuousSetback { fit, .. } = &mut p.style {
                use soliddraft_kernel_api::SetbackFit;
                choice(
                    ui,
                    "Setback fit",
                    fit,
                    &[
                        (SetbackFit::Keep, "Keep the setback"),
                        (SetbackFit::Reduce, "Shorten every setback"),
                        (SetbackFit::Taper, "Shorten where needed"),
                    ],
                );
            }
        }
        (EditorParams::Fillet(p), Key::ReverseFillet) => {
            if let FilletStyle::Variable { reverse, .. } = &mut p.style {
                ui.checkbox(reverse, "Reverse taper")
                    .on_hover_text("The start radius is at the lower X, Y, Z endpoint unless reversed.");
            }
        }
        (EditorParams::Fillet(p), Key::Radius) => {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 24.0), egui::Sense::hover());
            properties::size_input(
                ui,
                "Radius",
                &mut p.radius,
                &mut editor.feedback.size,
                rect,
                egui::Id::new(("feature_size", editor.target, key)),
            );
        }
        (EditorParams::Chamfer(p), Key::Distance) => {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 24.0), egui::Sense::hover());
            properties::size_input(
                ui,
                "Distance",
                &mut p.distance,
                &mut editor.feedback.size,
                rect,
                egui::Id::new(("feature_size", editor.target, key)),
            );
        }
        (EditorParams::Chamfer(p), Key::TwoDistances) => {
            let mut unequal = p.other_distance.is_some();
            if ui.checkbox(&mut unequal, "Two distances").changed() {
                p.other_distance = unequal.then_some(p.distance);
                editor.feedback.second_size = None;
            }
        }
        (EditorParams::Chamfer(p), Key::Distance2) => {
            if let Some(other) = &mut p.other_distance {
                let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 24.0), egui::Sense::hover());
                properties::size_input(
                    ui,
                    "Distance 2",
                    other,
                    &mut editor.feedback.second_size,
                    rect,
                    egui::Id::new(("feature_size", editor.target, key)),
                );
            }
        }
        (EditorParams::Hole(p), Key::HoleFace) => {
            readout(ui, p.face.as_ref().map(|f| f.label.as_str()).unwrap_or("Click a planar face"))
        }
        (EditorParams::Hole(p), Key::Positions) => {
            if ui.button(format!("{} position{}", p.points.len(), if p.points.len() == 1 { "" } else { "s" })).clicked()
            {
                return true;
            }
        }
        (EditorParams::Hole(p), Key::PositionList) => {
            let mut remove = None;
            let mut edits = Vec::new();
            for (i, point) in p.points.iter().enumerate() {
                let mut u = point.u;
                let mut v = point.v;
                ui.horizontal(|ui| {
                    ui.label(format!("{}", i + 1));
                    properties::coord(ui, &format!("hole_u{i}"), "u", &mut u);
                    properties::coord(ui, &format!("hole_v{i}"), "v", &mut v);
                    if ui.small_button("Remove").clicked() {
                        remove = Some(i);
                    }
                });
                if u != point.u || v != point.v {
                    edits.push((i, crate::sketch::P2::new(u, v)));
                }
            }
            for (i, pt) in edits {
                p.set_position_point(i, pt);
            }
            if let Some(i) = remove.filter(|_| p.points.len() > 1) {
                p.remove_position_point(i);
            }
            if ui.button("Add point").clicked() {
                let next = p.points.last().copied().unwrap_or_default();
                p.add_position_point(crate::sketch::P2::new(next.u + 10.0, next.v));
            }
        }
        (EditorParams::Hole(p), Key::Diameter) => {
            mm(ui, if p.thread.is_some() { "Drill" } else { "Diameter" }, &mut p.diameter)
        }
        (EditorParams::Hole(p), Key::Thread) => {
            let mut tapped = p.thread.is_some();
            let was = tapped;
            noted_choice(ui, "Hole thread", &mut tapped, &[(false, "Plain".into()), (true, "Tapped".into())]);
            if tapped != was {
                // The coarse thread whose tap drill is nearest the hole as drawn; the
                // drill then becomes that tap drill.
                let size = soliddraft_model::thread::METRIC
                    .iter()
                    .min_by(|a, b| (a.coarse_drill - p.diameter).abs().total_cmp(&(b.coarse_drill - p.diameter).abs()))
                    .expect("the thread table has sizes");
                p.set_thread(tapped.then(|| soliddraft_model::thread::HoleThread::coarse(size)));
            }
        }
        (EditorParams::Hole(p), key @ (Key::ThreadSize | Key::ThreadPitch | Key::ThreadClass)) => {
            if let Some(mut thread) = p.thread.clone() {
                match key {
                    Key::ThreadSize => thread_size(ui, &mut thread),
                    Key::ThreadPitch => thread_pitch(ui, &mut thread),
                    _ => thread_class(ui, &mut thread, soliddraft_model::thread::INTERNAL_CLASSES),
                }
                let class_only = key == Key::ThreadClass;
                if p.thread.as_ref() != Some(&thread) {
                    // Another class drills the same hole.
                    if class_only { p.thread = Some(thread) } else { p.set_thread(Some(thread)) }
                }
            }
        }
        (EditorParams::Thread(form), key) => crate::shaft_thread::control(ui, form, key),
        (EditorParams::Hole(p), Key::ThreadLength) => {
            let full_depth = match p.depth {
                HoleDepth::Blind { depth } => depth,
                HoleDepth::Through => 2.0 * p.diameter.max(1.0),
            };
            if let Some(thread) = &mut p.thread {
                ui.horizontal(|ui| {
                    let mut full = thread.length.is_none();
                    if ui.checkbox(&mut full, "Full depth").changed() {
                        // A part-depth thread starts at twice the nominal diameter, or the
                        // hole's depth when that is less.
                        thread.length = (!full).then(|| (2.0 * thread.size).min(full_depth));
                    }
                    if let Some(length) = &mut thread.length {
                        mm(ui, "Thread depth", length);
                    }
                });
            }
        }
        (EditorParams::Hole(p), Key::HoleDepth) => {
            let mut through = matches!(p.depth, HoleDepth::Through);
            let was = through;
            choice(ui, "hole_depth", &mut through, &[(true, "Through"), (false, "Blind")]);
            if through != was {
                p.depth = if through { HoleDepth::Through } else { HoleDepth::Blind { depth: 10.0 } };
                if let Some(w) = p.wizard.as_mut() {
                    w.end_condition = if through {
                        soliddraft_model::hole_wizard::HoleEndCondition::ThroughAll
                    } else {
                        soliddraft_model::hole_wizard::HoleEndCondition::Blind { depth: 10.0 }
                    };
                }
            }
        }
        (EditorParams::Hole(p), Key::Depth) => {
            if let HoleDepth::Blind { depth } = &mut p.depth {
                mm(ui, "Depth", depth);
                if let Some(w) = p.wizard.as_mut() {
                    w.end_condition = soliddraft_model::hole_wizard::HoleEndCondition::Blind { depth: *depth };
                }
            }
        }
        (EditorParams::Hole(p), Key::TipKind) => {
            let mut cone = matches!(p.tip, HoleTip::Cone { .. });
            let was = cone;
            choice(ui, "tip", &mut cone, &[(false, "Flat"), (true, "Cone")]);
            if cone != was {
                p.tip = if cone { HoleTip::Cone { angle_deg: 118.0 } } else { HoleTip::Flat };
            }
        }
        (EditorParams::Hole(p), Key::TipAngle) => {
            if let HoleTip::Cone { angle_deg } = &mut p.tip {
                number(
                    ui,
                    "Tip angle",
                    "°",
                    crate::number_field::NumberField::new(angle_deg).speed(0.5).range(1.0..=179.0),
                );
            }
        }
        (EditorParams::Hole(p), Key::HeadKind) => {
            let mut kind = match p.head {
                None => 0,
                Some(HoleHead::Counterbore { .. }) => 1,
                Some(HoleHead::Countersink { .. }) => 2,
            };
            let was = kind;
            choice(ui, "head", &mut kind, &[(0, "None"), (1, "Counterbore"), (2, "Countersink")]);
            if kind != was {
                p.head = match kind {
                    1 => Some(HoleHead::Counterbore { diameter: p.diameter * 1.8, depth: p.diameter }),
                    2 => Some(HoleHead::Countersink { diameter: p.diameter * 2.0, angle_deg: 90.0 }),
                    _ => None,
                };
            }
        }
        (EditorParams::Hole(p), Key::HeadDiameter) => {
            if let Some(HoleHead::Counterbore { diameter, .. } | HoleHead::Countersink { diameter, .. }) = &mut p.head {
                mm(ui, "Head diameter", diameter);
            }
        }
        (EditorParams::Hole(p), Key::HeadDepth) => {
            if let Some(HoleHead::Counterbore { depth, .. }) = &mut p.head {
                mm(ui, "Head depth", depth);
            }
        }
        (EditorParams::Hole(p), Key::HeadAngle) => {
            if let Some(HoleHead::Countersink { angle_deg, .. }) = &mut p.head {
                number(
                    ui,
                    "Head angle",
                    "°",
                    crate::number_field::NumberField::new(angle_deg).speed(0.5).range(1.0..=179.0),
                );
            }
        }
        (EditorParams::Lattice(_), Key::Body) | (EditorParams::Gyroid(_), Key::Body) => readout(ui, "Part body"),
        (EditorParams::Pattern(p), Key::Layout) => readout(
            ui,
            match p.layout {
                PatternSpec::Linear { .. } => "Linear",
                PatternSpec::Circular { .. } => "Circular",
            },
        ),
        (EditorParams::Pattern(p), Key::Count) => {
            let (PatternSpec::Linear { count, .. } | PatternSpec::Circular { count, .. }) = &mut p.layout;
            number(ui, "Copies", "", crate::number_field::NumberField::new(count).speed(1.0).range(2..=1000));
        }
        (EditorParams::Pattern(p), Key::Spacing) => {
            if let PatternSpec::Linear { spacing, .. } = &mut p.layout {
                mm(ui, "Spacing", spacing);
            }
        }
        (EditorParams::Pattern(p), Key::SecondRow) => {
            if let PatternSpec::Linear { direction, spacing, second, .. } = &mut p.layout {
                let mut grid = second.is_some();
                if ui.checkbox(&mut grid, "Second direction").changed() {
                    use soliddraft_kernel_api::Vec3;
                    // Rows run along the first axis square to the copies' direction.
                    let across = if direction.cross(Vec3::Y).length() > 1e-9 { Vec3::Y } else { Vec3::X };
                    *second =
                        grid.then_some(soliddraft_model::PatternRow { direction: across, spacing: *spacing, count: 2 });
                }
            }
        }
        (EditorParams::Pattern(p), Key::Count2) => {
            if let PatternSpec::Linear { second: Some(row), .. } = &mut p.layout {
                number(
                    ui,
                    "Rows",
                    "",
                    crate::number_field::NumberField::new(&mut row.count).speed(1.0).range(1..=1000),
                );
            }
        }
        (EditorParams::Pattern(p), Key::Spacing2) => {
            if let PatternSpec::Linear { second: Some(row), .. } = &mut p.layout {
                mm(ui, "Row spacing", &mut row.spacing);
            }
        }
        (EditorParams::Pattern(p), Key::Direction2) => {
            if let PatternSpec::Linear { second: Some(row), .. } = &mut p.layout {
                axis(ui, "pattern_row_dir", &mut row.direction);
            }
        }
        (EditorParams::Pattern(p), Key::SkipCells) => pattern_cells(ui, p),
        (EditorParams::Pattern(p), Key::Angle) => {
            if let PatternSpec::Circular { angle, .. } = &mut p.layout {
                number(
                    ui,
                    "Angle",
                    "°",
                    crate::number_field::NumberField::new(angle).speed(0.5).range(0.01..=100_000.0).fixed_decimals(2),
                );
            }
        }
        (EditorParams::Pattern(p), Key::Direction) => {
            let direction = match &mut p.layout {
                PatternSpec::Linear { direction, .. } => direction,
                PatternSpec::Circular { axis_direction, .. } => axis_direction,
            };
            axis(ui, "pattern_dir", direction);
        }
        (EditorParams::Pattern(p), Key::AxisPoint) => {
            if let PatternSpec::Circular { axis_origin, .. } = &mut p.layout {
                ui.menu_button("Coordinates", |ui| {
                    ui.set_width(260.0);
                    ui.horizontal(|ui| {
                        properties::coord(ui, "pattern origin X", "X", &mut axis_origin.x);
                        properties::coord(ui, "pattern origin Y", "Y", &mut axis_origin.y);
                        properties::coord(ui, "pattern origin Z", "Z", &mut axis_origin.z);
                    });
                });
            }
        }
        (EditorParams::ReferencePlane(source), Key::PlaneSource) => {
            let mut plane = source_plane(source);
            let offset = source.offset();
            properties::plane_combo(ui, "reference_plane_source", &mut plane, &context.planes);
            set_source(source, plane, offset);
        }
        (EditorParams::ReferencePlane(source), Key::Offset) => {
            let mut offset = source.offset();
            let plane = source_plane(source);
            number(
                ui,
                "Offset",
                "mm",
                crate::number_field::NumberField::new(&mut offset).speed(0.5).range(-100_000.0..=100_000.0),
            );
            set_source(source, plane, offset);
        }
        (EditorParams::Mirror(p), Key::PlaneSource) => {
            properties::plane_combo(ui, "mirror_plane", &mut p.plane, &context.planes)
        }
        (EditorParams::Mirror(p), Key::KeepOriginal) => {
            ui.checkbox(&mut p.keep_original, "Keep original");
        }
        (EditorParams::Slot(s), Key::PlaneSource) => {
            properties::plane_combo(ui, "slot_plane", &mut s.plane, &context.planes)
        }
        (EditorParams::Slot(s), Key::SlotKind) => {
            use soliddraft_model::slot::{SlotEnds, SlotSection};
            // The kinds a slot comes in: a mounting slot, a recess, and two channels.
            let mut kind = match (s.section, s.ends) {
                (SlotSection::Flat, SlotEnds::Round) => 0,
                (SlotSection::Flat, SlotEnds::Square) => 1,
                (SlotSection::RoundedU { .. }, _) => 2,
                (SlotSection::HalfRound, _) => 3,
            };
            let was = kind;
            choice(
                ui,
                "slot_kind",
                &mut kind,
                &[(0, "Mounting slot"), (1, "Recess"), (2, "Rounded U"), (3, "Half round")],
            );
            if kind != was {
                let depth = match s.depth {
                    soliddraft_kernel_api::HoleDepth::Blind { depth } => depth,
                    soliddraft_kernel_api::HoleDepth::Through => s.width,
                };
                (s.section, s.ends) = match kind {
                    0 => (SlotSection::Flat, SlotEnds::Round),
                    1 => (SlotSection::Flat, SlotEnds::Square),
                    2 => (SlotSection::RoundedU { radius: (s.width / 4.0).min(depth / 2.0) }, SlotEnds::Square),
                    _ => (SlotSection::HalfRound, SlotEnds::Square),
                };
                // A shaped floor needs a depth, at least half the width for a half round.
                if kind >= 2 {
                    let least = if kind == 3 { s.width / 2.0 } else { 0.0 };
                    s.depth = soliddraft_kernel_api::HoleDepth::Blind { depth: depth.max(least) };
                }
            }
        }
        (EditorParams::Slot(s), Key::Width) => {
            mm(ui, "Width", &mut s.width);
        }
        (EditorParams::Slot(s), Key::SlotRadius) => {
            if let soliddraft_model::slot::SlotSection::RoundedU { radius } = &mut s.section {
                mm(ui, "Floor round", radius);
            }
        }
        (EditorParams::Slot(s), Key::SlotDepth) => {
            use soliddraft_kernel_api::HoleDepth;
            let shaped = !matches!(s.section, soliddraft_model::slot::SlotSection::Flat);
            ui.horizontal(|ui| {
                let mut through = matches!(s.depth, HoleDepth::Through);
                if !shaped && ui.checkbox(&mut through, "Through").changed() {
                    s.depth = if through { HoleDepth::Through } else { HoleDepth::Blind { depth: s.width } };
                }
                if let HoleDepth::Blind { depth } = &mut s.depth {
                    mm(ui, "Depth", depth);
                }
            });
        }
        (EditorParams::Slot(s), Key::SlotStart) => {
            ui.horizontal(|ui| {
                properties::coord(ui, "slot start X", "X", &mut s.start.u);
                properties::coord(ui, "slot start Y", "Y", &mut s.start.v);
            });
        }
        (EditorParams::Slot(s), Key::SlotEnd) => {
            ui.horizontal(|ui| {
                properties::coord(ui, "slot end X", "X", &mut s.end.u);
                properties::coord(ui, "slot end Y", "Y", &mut s.end.v);
            });
        }
        (EditorParams::Slot(s), Key::SlotFlip) => {
            ui.checkbox(&mut s.flip, "Cut the other way");
        }
        (EditorParams::DirectFace(p), Key::DirectFace) => {
            direct_face_pick(ui, &mut p.face, "Click the face to edit");
        }
        (EditorParams::DirectFace(p), Key::DirectFaceSupport) => {
            if let soliddraft_model::DirectFaceOperation::Replace { support, plane } = &mut p.edit {
                if let Some(chosen) = plane {
                    let label = crate::document::plane_ref_label(chosen);
                    let clear = ui
                        .horizontal(|ui| {
                            ui.label(label);
                            ui.small_button("Clear").clicked()
                        })
                        .inner;
                    if clear {
                        *plane = None;
                    }
                } else {
                    direct_face_pick(ui, support, "Click the replacement face or a plane");
                }
            }
        }
        (EditorParams::DirectFace(p), Key::DirectFaceValues) => {
            use soliddraft_model::DirectFaceOperation::{Delete, DeleteHole, DeleteRound, Move, Offset, Replace};
            match &mut p.edit {
                Move { translation, turn } => {
                    properties::coord(ui, "direct_move_x", "Translate X", &mut translation.x);
                    properties::coord(ui, "direct_move_y", "Translate Y", &mut translation.y);
                    properties::coord(ui, "direct_move_z", "Translate Z", &mut translation.z);
                    let mut turning = turn.is_some();
                    if ui.checkbox(&mut turning, "Rotate").changed() {
                        *turn = turning.then_some(soliddraft_kernel_api::FaceTurn {
                            origin: soliddraft_kernel_api::Vec3::ZERO,
                            axis: soliddraft_kernel_api::Vec3::Z,
                            degrees: 1.0,
                        });
                    }
                    if let Some(turn) = turn {
                        use soliddraft_kernel_api::Vec3;
                        choice(ui, "Rotate about", &mut turn.axis, &[(Vec3::X, "X"), (Vec3::Y, "Y"), (Vec3::Z, "Z")]);
                        number(ui, "Angle", "°", crate::number_field::NumberField::new(&mut turn.degrees).speed(0.1));
                        properties::coord(ui, "direct_pivot_x", "Pivot X", &mut turn.origin.x);
                        properties::coord(ui, "direct_pivot_y", "Pivot Y", &mut turn.origin.y);
                        properties::coord(ui, "direct_pivot_z", "Pivot Z", &mut turn.origin.z);
                    }
                }
                Offset { distance } => properties::coord(ui, "direct_offset", "Distance", distance),
                Delete | DeleteRound | DeleteHole => {
                    let mut mode = match p.edit {
                        Delete => 0,
                        DeleteRound => 1,
                        _ => 2,
                    };
                    choice(ui, "Remove", &mut mode, &[(0, "Face and heal"), (1, "Round"), (2, "Hole")]);
                    p.edit = match mode {
                        0 => Delete,
                        1 => DeleteRound,
                        _ => DeleteHole,
                    };
                }
                Replace { .. } => {}
            }
        }
        (EditorParams::Draft(p), Key::DraftFaces) => {
            let labels: Vec<&str> = p.faces.iter().map(|f| f.label.as_str()).collect();
            Table::new("draft_faces", "face", "Click faces to draft", Icon::Plane)
                .show(ui, &labels)
                .apply(&mut p.faces);
        }
        (EditorParams::Draft(p), Key::NeutralPlane) => {
            ui.menu_button(crate::document::plane_ref_label(&p.neutral), |ui| {
                ui.set_min_width(260.0);
                properties::plane_combo(ui, "draft_neutral", &mut p.neutral, &context.planes);
                if ui.checkbox(&mut p.picking_neutral, "Next face click sets the neutral plane").changed() {
                    p.picking_pull = false;
                }
            });
        }
        (EditorParams::Draft(p), Key::PullDirection) => {
            let label = p.pull.as_ref().map_or_else(|| "Neutral plane normal".into(), |r| r.label());
            ui.menu_button(label, |ui| {
                ui.set_min_width(260.0);
                if ui.selectable_label(p.pull.is_none(), "Neutral plane normal").clicked() {
                    p.pull = None;
                    p.picking_pull = false;
                }
                for axis in
                    [soliddraft_model::DatumAxis::X, soliddraft_model::DatumAxis::Y, soliddraft_model::DatumAxis::Z]
                {
                    let chosen = p.pull == Some(soliddraft_model::PullRef::Axis { axis });
                    if ui.selectable_label(chosen, axis.label()).clicked() {
                        p.pull = Some(soliddraft_model::PullRef::Axis { axis });
                        p.picking_pull = false;
                    }
                }
                if ui.checkbox(&mut p.picking_pull, "Next face click sets the pull direction").changed() {
                    p.picking_neutral = false;
                }
                ui.colored_label(crate::theme::muted(), "Or click an edge or an origin axis");
            });
        }
        (EditorParams::Draft(p), Key::Angle) => number(
            ui,
            "Angle",
            "°",
            crate::number_field::NumberField::new(&mut p.angle).speed(0.5).range(0.01..=100_000.0).fixed_decimals(2),
        ),
        (EditorParams::Draft(p), Key::Reverse) => {
            ui.checkbox(&mut p.reverse, "Reverse pull");
        }
        (EditorParams::Shell(p), Key::OpenFaces) => {
            let mut all = p.open_faces.is_all();
            if ui.checkbox(&mut all, "Open every face").changed() {
                p.open_faces = if all {
                    soliddraft_model::ShellOpenings::All
                } else {
                    soliddraft_model::ShellOpenings::Faces(Vec::new())
                };
            }
            if let soliddraft_model::ShellOpenings::Faces(faces) = &mut p.open_faces {
                let labels: Vec<&str> = faces.iter().map(|f| f.label.as_str()).collect();
                Table::new("open_faces", "face", "Click faces to open, or none for a closed shell", Icon::Plane)
                    .show(ui, &labels)
                    .apply(faces);
            }
        }
        (EditorParams::Shell(p), Key::Thickness) => {
            return thickness(ui, "Wall thickness", &mut p.thickness, context.graded_thickness);
        }
        (
            EditorParams::Shell(soliddraft_model::ShellFeature { thickness, .. })
            | EditorParams::Thicken(soliddraft_model::ThickenFeature { thickness, .. }),
            Key::ThicknessGrade,
        ) => {
            // A wall takes a constant or a linear grade.
            let walls = properties::GradeChoices {
                offered: vec![soliddraft_kernel_api::GradeKind::Constant, soliddraft_kernel_api::GradeKind::Linear],
                refusal: None,
            };
            properties::grade_options(ui, "Thickness", thickness, "mm", 0.1, &walls)
        }
        (EditorParams::Lattice(p), Key::Cell) => {
            let cell = p.cell.get_or_insert(LatticeCell::Cubic);
            let response = egui::ComboBox::from_id_salt("cell_type")
                .width(ui.available_width())
                .selected_text(cell.label())
                .show_ui(ui, |ui| {
                    for choice in LatticeCell::ALL {
                        ui.selectable_value(cell, choice, choice.label());
                    }
                });
            response.response.widget_info(|| {
                let mut info = egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, "Cell type");
                info.current_text_value = Some(cell.label().into());
                info
            });
        }
        // A lattice saved before it had sizes holds none; showing the fields gives it none.
        (EditorParams::Lattice(p), Key::CellSize) => {
            let mut size = p.cell_size_mm.unwrap_or(0.0);
            number(ui, "Cell size", "mm", crate::number_field::NumberField::new(&mut size).speed(0.1));
            if p.cell_size_mm.unwrap_or(0.0) != size {
                p.cell_size_mm = Some(size);
            }
        }
        (EditorParams::Lattice(p), Key::BeamRadius) => match &mut p.radius_mm {
            Some(Grade::Constant(v)) => {
                number(ui, "Beam radius", "mm", crate::number_field::NumberField::new(v).speed(0.1));
            }
            Some(graded) => {
                if ui.button(graded.kind().label()).clicked() {
                    return true;
                }
            }
            None => {
                let mut radius = 0.0;
                number(ui, "Beam radius", "mm", crate::number_field::NumberField::new(&mut radius).speed(0.1));
                if radius != 0.0 {
                    p.radius_mm = Some(Grade::Constant(radius));
                }
            }
        },
        (EditorParams::Lattice(p), Key::BeamGrade) => properties::grade_options(
            ui,
            "Beam radius",
            p.radius_mm.get_or_insert(Grade::Constant(0.0)),
            "mm",
            0.1,
            &context.grades,
        ),
        (EditorParams::Lattice(p), Key::Accuracy) => {
            number(ui, "Accuracy", "mm", crate::number_field::NumberField::new(&mut p.accuracy_mm).speed(0.01))
        }
        (EditorParams::Lattice(p), Key::MinimumDetail) => {
            number(ui, "Minimum detail", "mm", crate::number_field::NumberField::new(&mut p.min_detail_mm).speed(0.01))
        }
        (EditorParams::Gyroid(p), Key::Period) => {
            number(ui, "Period", "mm", crate::number_field::NumberField::new(&mut p.period_mm).speed(0.1))
        }
        (EditorParams::Gyroid(p), Key::Level) => match &mut p.level {
            Grade::Constant(v) => number(ui, "Level", "", crate::number_field::NumberField::new(v).speed(0.01)),
            graded => {
                if ui.button(graded.kind().label()).clicked() {
                    return true;
                }
            }
        },
        (EditorParams::Gyroid(p), Key::LevelGrade) => {
            properties::grade_options(ui, "Network level", &mut p.level, "", 0.01, &context.grades)
        }
        (EditorParams::Gyroid(p), Key::Accuracy) => {
            number(ui, "Accuracy", "mm", crate::number_field::NumberField::new(&mut p.accuracy_mm).speed(0.01))
        }
        (EditorParams::Gyroid(p), Key::MinimumDetail) => {
            number(ui, "Minimum detail", "mm", crate::number_field::NumberField::new(&mut p.min_detail_mm).speed(0.01))
        }
        (EditorParams::PickPlane, Key::PlaneDatum(i)) => {
            if let Some((plane, name)) = context.datums.get(i as usize)
                && ui.button(name).clicked()
            {
                actions.push(AppAction::StartSketchOn(SketchPlane::Reference { plane: *plane, offset: 0.0 }));
            }
        }
        (EditorParams::PickPlane, Key::PlaneFeature(id)) => {
            if let Some((_, name)) = context.planes.iter().find(|(v, _)| v.0 as u64 == id)
                && ui.button(name).clicked()
            {
                actions.push(AppAction::StartSketchOn(SketchPlane::Feature { feature: id, offset: 0.0 }));
            }
        }
        (EditorParams::PickSketch(_), Key::SketchPrompt) => {
            readout(ui, "Pick a sketch, or a plane or face to draw one on")
        }
        (EditorParams::PickSketch(feature), Key::NewSketch) => {
            if ui.button("New sketch").on_hover_text("Draw the profile on a plane or flat face").clicked() {
                actions.push(AppAction::NewSketchFor(*feature));
            }
        }
        (EditorParams::PickSketch(_), Key::UseSketch(id)) => {
            if let Some((_, name)) = context.free_sketches.iter().find(|(v, _)| *v == id) {
                let button = ui.button(name);
                #[cfg(target_arch = "wasm32")]
                crate::web::show_visible_control(ui, format!("Use {name}"), button.rect);
                if button.clicked() {
                    actions.push(AppAction::Select(Some(crate::document::Selection::Feature(id))));
                }
            }
        }
        (EditorParams::Repair { items, active, .. }, Key::RepairWas) => {
            readout(ui, items.get(*active).map(|v| v.label.as_str()).unwrap_or("No missing references"));
        }
        (EditorParams::Repair { chosen, active, .. }, Key::RepairReplacement) => {
            readout(
                ui,
                chosen.get(*active).and_then(|v| v.as_ref()).map(|v| v.label()).unwrap_or("Pick a replacement"),
            );
        }
        (EditorParams::Repair { items, active, .. }, Key::RepairNavigation) => {
            if ui.small_button("Previous").clicked() {
                *active = active.saturating_sub(1);
            }
            if ui.small_button("Next").clicked() {
                *active = (*active + 1).min(items.len().saturating_sub(1));
            }
        }
        (EditorParams::Repair { items, chosen, active }, Key::RepairList) => {
            for (i, item) in items.iter().enumerate() {
                if ui.selectable_label(*active == i, &item.label).clicked() {
                    *active = i;
                }
                ui.label(chosen.get(i).and_then(|v| v.as_ref()).map(|v| v.label()).unwrap_or("Pick a replacement"));
            }
        }
        _ => {}
    }
    false
}

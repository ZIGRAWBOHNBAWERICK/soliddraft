//! The Manufacturing information panel: the part's items as a drawing writes them, and
//! a form that puts a datum, a dimension, a slot, a geometric tolerance or a surface
//! finish on the faces picked in the viewport.

use soliddraft_kernel_api::pmi::{
    Anchor, At, DatumRef, DatumTarget, Decimal, DimensioningStandard, Feature, GdtCharacteristic, HoleHead,
    HoleHeadKind, HoleThread, MaterialCondition, PartNotes, PmiItem, PmiKind, PositionControl, PositionFrame,
    PositionSegment, ProjectedZone, SizeKind, SurfaceProcess, TargetArea, TargetKind, Tolerance, length_text,
};
use soliddraft_kernel_api::{FaceId, SurfaceKind};
use soliddraft_model::FaceRef;
use soliddraft_model::pmi::stack::StackDirection;
use soliddraft_model::pmi::{FaceTolerance, Outcome, PartPmi, PmiRow};

use crate::document::{Document, Selection};
use crate::icons::Icon;
use crate::picks_table::Table;
use crate::state::AppState;
use crate::theme;
use egui::vec2;

/// What the form adds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Datum,
    DatumTarget,
    Diameter,
    Radius,
    Hole,
    Distance,
    Slot,
    Width,
    Chamfer,
    EdgeBreak,
    BasicAngle,
    Tolerance,
    PositionControl,
    Finish,
    Knurl,
    FaceNote,
}

impl Kind {
    const ALL: [Kind; 16] = [
        Kind::Datum,
        Kind::DatumTarget,
        Kind::Diameter,
        Kind::Radius,
        Kind::Hole,
        Kind::Distance,
        Kind::Slot,
        Kind::Width,
        Kind::Chamfer,
        Kind::EdgeBreak,
        Kind::BasicAngle,
        Kind::Tolerance,
        Kind::PositionControl,
        Kind::Finish,
        Kind::Knurl,
        Kind::FaceNote,
    ];

    fn label(self) -> &'static str {
        match self {
            Kind::Datum => "Datum",
            Kind::DatumTarget => "Datum target",
            Kind::Diameter => "Diameter",
            Kind::Radius => "Radius",
            Kind::Hole => "Hole",
            Kind::Distance => "Distance",
            Kind::Slot => "Slot",
            Kind::Width => "Width",
            Kind::Chamfer => "Chamfer",
            Kind::EdgeBreak => "Edge break",
            Kind::BasicAngle => "Basic angle",
            Kind::Tolerance => "Geometric tolerance",
            Kind::PositionControl => "Position control",
            Kind::Finish => "Surface finish",
            Kind::Knurl => "Knurl",
            Kind::FaceNote => "Face note",
        }
    }

    /// What to pick for this kind of item.
    pub fn prompt(self) -> &'static str {
        match self {
            Kind::Datum => "Click the datum face",
            Kind::DatumTarget => "Click the face where the target is",
            Kind::Diameter | Kind::Radius => "Click round faces",
            Kind::Hole => "Click the hole's wall",
            Kind::Distance => "Click where it starts, then where it ends",
            Kind::Slot => "Click both sides and both ends",
            Kind::Width | Kind::BasicAngle => "Click the two faces",
            Kind::Chamfer | Kind::EdgeBreak => "Click the bevel, then its two sides",
            Kind::Tolerance => "Click faces",
            Kind::PositionControl => "Click each hole",
            Kind::Finish | Kind::Knurl | Kind::FaceNote => "Click the face",
        }
    }

    /// The kind to change to when the first face picked cannot carry this one, while the
    /// user has not chosen a kind: a diameter for a round face, a datum for a flat one.
    fn fitting(self, surface: SurfaceKind) -> Option<Kind> {
        let round =
            matches!(surface, SurfaceKind::Cylinder | SurfaceKind::Cone | SurfaceKind::Sphere | SurfaceKind::Torus);
        match self {
            Kind::Datum | Kind::Width | Kind::BasicAngle if round => Some(Kind::Diameter),
            Kind::Diameter | Kind::Radius | Kind::Hole | Kind::PositionControl if surface == SurfaceKind::Plane => {
                Some(Kind::Datum)
            }
            _ => None,
        }
    }

    /// The item takes one face; a new pick replaces it.
    fn one_face(self) -> bool {
        matches!(self, Kind::DatumTarget | Kind::Knurl | Kind::FaceNote)
    }
}

/// A group of faces an item needs, each picked into a table of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Slot {
    Faces,
    From,
    To,
    Head,
    Pilot,
    Bevel,
    Side1,
    Side2,
    /// Each pick is one controlled feature.
    Features,
    Entries,
}

impl Slot {
    fn title(self) -> &'static str {
        match self {
            Slot::Faces => "Faces",
            Slot::From => "From",
            Slot::To => "To",
            Slot::Head => "Head",
            Slot::Pilot => "Pilot",
            Slot::Bevel => "Bevel",
            Slot::Side1 => "Side 1",
            Slot::Side2 => "Side 2",
            Slot::Features => "Features",
            Slot::Entries => "Entry faces",
        }
    }

    /// Once this table has a face, the next pick goes to the table after it.
    fn hands_on(self) -> bool {
        matches!(self, Slot::From | Slot::Head | Slot::Bevel | Slot::Side1)
    }
}

/// The tolerances a fitted size is usually given.
const FITS: [&str; 9] = ["H7", "H8", "H9", "H11", "H13", "\u{b1}0.05", "\u{b1}0.1", "+0.1/0", "Basic"];
/// The tolerances a length is usually given.
const DEVIATIONS: [&str; 7] = ["\u{b1}0.05", "\u{b1}0.1", "\u{b1}0.2", "\u{b1}0.5", "+0.1/0", "+0.2/0", "Basic"];
/// Geometric tolerance and zone values, in millimetres.
const ZONES: [&str; 7] = ["0.01", "0.02", "0.05", "0.1", "0.2", "0.3", "0.5"];
const ROUGHNESS: [&str; 7] = ["Ra 0.4", "Ra 0.8", "Ra 1.6", "Ra 3.2", "Ra 6.3", "Ra 12.5", "Ra 25"];
const GENERAL: [&str; 6] = ["ISO 2768-f", "ISO 2768-m", "ISO 2768-c", "ISO 2768-fH", "ISO 2768-mK", "ISO 2768-cL"];
const COMMON_NOTES: [&str; 3] = ["Break sharp edges", "Remove all burrs", "Do not scale the drawing"];
const AXES: [(&str, [f64; 3]); 6] = [
    ("+X", [1.0, 0.0, 0.0]),
    ("-X", [-1.0, 0.0, 0.0]),
    ("+Y", [0.0, 1.0, 0.0]),
    ("-Y", [0.0, -1.0, 0.0]),
    ("+Z", [0.0, 0.0, 1.0]),
    ("-Z", [0.0, 0.0, -1.0]),
];
/// The width of a row's caption.
const CAPTION: f32 = 78.0;
/// The tallest a list gets before it scrolls: room for every tolerance and thread.
const LIST_HEIGHT: f32 = 460.0;

const ENDS: [(At, &str); 4] =
    [(At::Feature, "Face or axis"), (At::Middle, "Middle"), (At::Inner, "Near side"), (At::Outer, "Far side")];

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum TargetShape {
    #[default]
    Point,
    Line,
    Circular,
    Rectangular,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum FrameShape {
    #[default]
    Single,
    Composite,
    Projected,
}

#[derive(Default)]
struct SegmentDraft {
    value: String,
    material: MaterialCondition,
    datums: String,
}

impl SegmentDraft {
    fn of(segment: &PositionSegment) -> Self {
        Self {
            value: segment.value_mm.to_string(),
            material: segment.material,
            datums: segment
                .datums
                .iter()
                .map(|datum| {
                    if datum.material.is_regardless() {
                        datum.letter.clone()
                    } else {
                        format!("{}({})", datum.letter, datum.material.letter())
                    }
                })
                .collect::<Vec<_>>()
                .join(" "),
        }
    }

    fn typed(&self) -> Result<PositionSegment, String> {
        let datums = self
            .datums
            .split(|c: char| c == '|' || c == ',' || c.is_whitespace())
            .filter(|word| !word.is_empty())
            .map(|word| {
                let (letter, material) = if let Some(letter) = word.strip_suffix("(M)") {
                    (letter, MaterialCondition::Maximum)
                } else if let Some(letter) = word.strip_suffix("(L)") {
                    (letter, MaterialCondition::Least)
                } else {
                    (word, MaterialCondition::Regardless)
                };
                if !soliddraft_kernel_api::pmi::is_datum_letter(letter) {
                    return Err(format!("Invalid datum reference {word}; use A, A(M) or A(L)."));
                }
                Ok(DatumRef { letter: letter.into(), material })
            })
            .collect::<Result<_, String>>()?;
        Ok(PositionSegment {
            value_mm: decimal(&self.value, "zone diameter")?,
            diameter_zone: true,
            material: self.material,
            datums,
        })
    }

    /// The segment's zone, material condition and datums; `lower` for a composite frame's
    /// second segment.
    fn show(&mut self, ui: &mut egui::Ui, typing: &mut Option<&'static str>, letters: &[String], lower: bool) {
        let (zone, prefix) = if lower { ("Lower zone", "Lower reference ") } else { ("Zone", "Reference ") };
        pick_value(ui, typing, zone, &mut self.value, None, &ZONES);
        caption(ui, "Condition", |ui| material(ui, &mut self.material));
        caption(ui, "Datums", |ui| datum_chips(ui, prefix, letters, &mut self.datums));
    }
}

fn vector_text([x, y, z]: [f64; 3]) -> String {
    format!("{x}, {y}, {z}")
}

/// A clicked point as its field holds it, to a micrometre.
fn point_text(point: [f64; 3]) -> String {
    vector_text(point.map(|v| (v * 1000.0).round() / 1000.0 + 0.0))
}

fn vector(text: &str, label: &str) -> Result<[f64; 3], String> {
    let mut values = text.split(|c: char| c == ',' || c.is_whitespace()).filter(|s| !s.is_empty());
    let [Some(x), Some(y), Some(z), None] = std::array::from_fn(|_| values.next()) else {
        return Err(format!("Enter three coordinates for {label}."));
    };
    let parse = |s: &str| {
        soliddraft_model::typed_number(s, soliddraft_model::params::Unit::Length)
            .map_err(|_| format!("Enter finite coordinates for {label}."))
    };
    Ok([parse(x)?, parse(y)?, parse(z)?])
}

fn decimal(text: &str, label: &str) -> Result<Decimal, String> {
    Decimal::parse(text).ok_or_else(|| format!("Enter the {label} as a decimal in mm."))
}

/// The rows last listed, and what they were listed from.
struct Listed {
    geometry: soliddraft_document::ContentHash,
    pmi: PartPmi,
    pending: bool,
    rows: Vec<PmiRow>,
    /// The rows as a browser check reads them; see
    /// `web::shown_manufacturing_information`. Empty on the desktop.
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    shown: String,
    /// The interview's open questions, worked out when the interview is first shown.
    questions: Option<Result<Vec<soliddraft_model::interview::Question>, String>>,
}

/// The listed rows for a browser check: each item with its callout and its faces, a
/// face by its name, its surface and its centroid to a micrometre.
fn shown(doc: &Document, rows: &[PmiRow]) -> String {
    let face = |face: &FaceId| -> String {
        let name = crate::command_tools::name_of_face(doc, *face).unwrap_or_default();
        match doc.named_face(*face) {
            Some(named) => {
                let c = [named.centroid.x, named.centroid.y, named.centroid.z]
                    .map(|v| (f64::from(v) * 1000.0).round() / 1000.0 + 0.0);
                format!("{name} @ {:?} ({}, {}, {})", named.surface, c[0], c[1], c[2])
            }
            None => name,
        }
    };
    let items: Vec<serde_json::Value> = rows
        .iter()
        .map(|row| {
            let faces: Vec<Vec<String>> = row.on_body.as_ref().map_or_else(Vec::new, |on_body| {
                on_body.features().into_iter().map(|feature| feature.iter().map(face).collect()).collect()
            });
            let mut item = serde_json::json!({ "name": row.item.id, "callout": row.callout(), "faces": faces });
            if let Some(problem) = &row.problem {
                item["problem"] = serde_json::json!(problem);
            }
            item
        })
        .collect();
    serde_json::json!({ "items": items, "notes": doc.model().part_notes() }).to_string()
}

pub struct State {
    /// The pane shows and its form takes the viewport's face picks.
    pub open: bool,
    /// The faces picked for the item being made, in order: the item's only group, or
    /// its last one (To, Pilot, Side 2).
    pub picks: Vec<FaceId>,
    /// The table the next face pick goes to, among the kind's groups of faces.
    slot: usize,
    /// The user chose the kind; a first pick no longer changes it.
    kind_chosen: bool,
    /// Where the last face pick was clicked on the model, in part millimetres.
    pub point: Option<[f64; 3]>,
    /// The field whose value is being typed instead of picked from its list.
    typing: Option<&'static str>,
    /// The first group of a distance or planar dimension.
    from: Vec<FaceId>,
    bevel: Vec<FaceId>,
    min_mm: String,
    max_mm: String,
    /// The selection seen last frame: a new face selection is a pick, and so is a click on the
    /// face that is still selected, which [`Self::chosen_again`] tells of.
    seen: Option<Selection>,
    pub kind: Kind,
    name: String,
    letter: String,
    tolerance: String,
    /// The design size of a diameter, radius or distance, as typed; empty for none.
    design: String,
    through: bool,
    /// A diameter's thread designation, such as `M6x1-6H`; empty for a plain one.
    thread: String,
    head_kind: Option<HoleHeadKind>,
    head_faces: Vec<FaceId>,
    drill_depth: String,
    thread_depth: String,
    /// Several picked faces are one feature each, such as four equal holes.
    pattern: bool,
    from_at: At,
    to_at: At,
    characteristic: GdtCharacteristic,
    value: String,
    diameter: bool,
    material: MaterialCondition,
    datums: String,
    target_shape: TargetShape,
    target_number: String,
    target_point: String,
    gdt_direction: String,
    gdt_length: String,
    gdt_width: String,
    frame_shape: FrameShape,
    upper: SegmentDraft,
    lower: SegmentDraft,
    position_groups: Vec<Feature<FaceId>>,
    entry_faces: Vec<FaceId>,
    roughness: String,
    process: SurfaceProcess,
    annotation_text: String,
    /// The item the form replaces, when it was filled from one.
    replaces: Option<String>,
    /// That item as the form was filled from it.
    was: Option<PmiItem<FaceRef>>,
    /// The form let go of its picks and has yet to look up those of the item it changes, which
    /// it can once the part is built.
    reread: bool,
    error: Option<String>,
    notes: Option<NotesDraft>,
    listed: Option<Listed>,
    /// How the selected face stands, kept until the part, its items or the selection change.
    face_status: Option<FaceStatus>,
    /// The viewport draws each item's callout beside its face.
    pub overlay: bool,
    /// Items left out of the viewport, by name.
    pub hidden: std::collections::BTreeSet<String>,
    /// The saved view the viewport was last put to.
    pub active_view: Option<String>,
    /// The part the hidden items and the shown view belong to.
    part: Option<soliddraft_document::DocumentId>,
    /// What the last update of the imported file did, or why it was refused. It stands
    /// until the part or its items change.
    pub imported: Option<Result<String, String>>,
    /// The dimensions picked for the stack, in the order picked, each added or
    /// subtracted.
    pub stack: Vec<(String, StackDirection)>,
}

/// The selected face under its tolerances, and what it was worked out from.
struct FaceStatus {
    geometry: soliddraft_document::ContentHash,
    pmi: PartPmi,
    face: FaceId,
    pending: bool,
    status: FaceTolerance,
}

/// The part's notes while they are typed.
struct NotesDraft {
    of: PartNotes,
    asme: bool,
    general_tolerance: String,
    material: String,
    notes: String,
}

impl NotesDraft {
    fn of(notes: &PartNotes) -> NotesDraft {
        NotesDraft {
            of: notes.clone(),
            asme: notes.standard == Some(DimensioningStandard::AsmeY14_5_2018),
            general_tolerance: notes.general_tolerance.clone().unwrap_or_default(),
            material: notes.material.clone().unwrap_or_default(),
            notes: notes.notes.join("\n"),
        }
    }

    fn typed(&self) -> PartNotes {
        let text = |value: &str| Some(value.trim().to_owned()).filter(|value| !value.is_empty());
        PartNotes {
            standard: self.asme.then_some(DimensioningStandard::AsmeY14_5_2018),
            general_tolerance: text(&self.general_tolerance),
            material: text(&self.material),
            notes: self.notes.lines().filter_map(text).collect(),
        }
    }
}

impl Default for State {
    fn default() -> Self {
        State {
            open: false,
            picks: Vec::new(),
            slot: 0,
            kind_chosen: false,
            point: None,
            typing: None,
            from: Vec::new(),
            seen: None,
            kind: Kind::Datum,
            name: String::new(),
            letter: String::new(),
            tolerance: String::new(),
            design: String::new(),
            through: false,
            thread: String::new(),
            head_kind: None,
            head_faces: Vec::new(),
            drill_depth: String::new(),
            thread_depth: String::new(),
            bevel: Vec::new(),
            min_mm: String::new(),
            max_mm: String::new(),
            pattern: true,
            from_at: At::Feature,
            to_at: At::Feature,
            characteristic: GdtCharacteristic::Position,
            value: String::new(),
            diameter: false,
            material: MaterialCondition::Regardless,
            datums: String::new(),
            target_shape: TargetShape::default(),
            target_number: String::new(),
            target_point: String::new(),
            gdt_direction: String::new(),
            gdt_length: String::new(),
            gdt_width: String::new(),
            frame_shape: FrameShape::default(),
            upper: SegmentDraft::default(),
            lower: SegmentDraft::default(),
            position_groups: Vec::new(),
            entry_faces: Vec::new(),
            roughness: String::new(),
            process: SurfaceProcess::Any,
            annotation_text: String::new(),
            replaces: None,
            was: None,
            reread: false,
            error: None,
            notes: None,
            listed: None,
            face_status: None,
            overlay: false,
            hidden: std::collections::BTreeSet::new(),
            active_view: None,
            part: None,
            imported: None,
            stack: Vec::new(),
        }
    }
}

impl State {
    pub(crate) fn use_part(&mut self, part: soliddraft_document::DocumentId) {
        if self.part != Some(part) {
            self.hidden.clear();
            self.active_view = None;
            self.stack.clear();
            // The item it was changing is another part's.
            if self.replaces.is_some() {
                self.clear();
            }
            self.part = Some(part);
        }
    }

    /// Empties the form for the next item, keeping its kind and, for a geometric
    /// tolerance, its characteristic.
    fn clear(&mut self) {
        let (open, kind, kind_chosen, characteristic) = (self.open, self.kind, self.kind_chosen, self.characteristic);
        let (seen, notes, listed) = (self.seen, self.notes.take(), self.listed.take());
        let face_status = self.face_status.take();
        let (overlay, hidden) = (self.overlay, std::mem::take(&mut self.hidden));
        let (active_view, part) = (self.active_view.take(), self.part);
        let imported = self.imported.take();
        let stack = std::mem::take(&mut self.stack);
        *self = State {
            open,
            kind,
            kind_chosen,
            characteristic,
            seen,
            notes,
            listed,
            face_status,
            overlay,
            hidden,
            active_view,
            part,
            imported,
            stack,
            ..State::default()
        };
    }

    /// Fills the form from an item of the part, to change it.
    fn load(&mut self, row: &PmiRow) {
        self.clear();
        self.kind_chosen = true;
        self.replaces = Some(row.item.id.clone());
        self.was = Some(row.item.clone());
        self.name.clone_from(&row.item.id);
        match &row.item.kind {
            PmiKind::Knurl { designation, .. } => {
                self.kind = Kind::Knurl;
                self.annotation_text.clone_from(designation);
            }
            PmiKind::FaceNote { text, .. } => {
                self.kind = Kind::FaceNote;
                self.annotation_text.clone_from(text);
            }
            _ => {}
        }
        let Some(on_body) = &row.on_body else { return };
        let all = |features: &[Feature<FaceId>]| features.iter().flatten().copied().collect::<Vec<_>>();
        match &on_body.kind {
            PmiKind::Datum { letter, feature } => {
                self.kind = Kind::Datum;
                self.letter.clone_from(letter);
                self.picks.clone_from(feature);
            }
            PmiKind::DatumTarget(target) => {
                self.kind = Kind::DatumTarget;
                self.letter.clone_from(&target.datum);
                self.target_number = target.number.to_string();
                self.target_point = vector_text(target.point_mm);
                self.picks.push(target.face);
                self.target_shape = match &target.kind {
                    TargetKind::Point => TargetShape::Point,
                    TargetKind::Line { length_mm, direction } => {
                        self.gdt_length = length_mm.to_string();
                        self.gdt_direction = vector_text(*direction);
                        TargetShape::Line
                    }
                    TargetKind::Area { area: TargetArea::Circular { diameter_mm } } => {
                        self.gdt_length = diameter_mm.to_string();
                        TargetShape::Circular
                    }
                    TargetKind::Area { area: TargetArea::Rectangular { length_mm, width_mm, direction } } => {
                        self.gdt_length = length_mm.to_string();
                        self.gdt_width = width_mm.to_string();
                        self.gdt_direction = vector_text(*direction);
                        TargetShape::Rectangular
                    }
                };
            }
            PmiKind::PositionControl(control) => {
                self.kind = Kind::PositionControl;
                self.position_groups.clone_from(&control.features);
                match &control.frame {
                    PositionFrame::Single { segment, projected_zone } => {
                        self.upper = SegmentDraft::of(segment);
                        if let Some(zone) = projected_zone {
                            self.frame_shape = FrameShape::Projected;
                            self.gdt_length = zone.height_mm.to_string();
                            self.gdt_direction = vector_text(zone.direction);
                            self.entry_faces.clone_from(&zone.entry_faces);
                        }
                    }
                    PositionFrame::Composite { upper, lower } => {
                        self.frame_shape = FrameShape::Composite;
                        self.upper = SegmentDraft::of(upper);
                        self.lower = SegmentDraft::of(lower);
                    }
                }
            }
            PmiKind::Size { size, features, tolerance, through, thread, nominal } => {
                self.kind = if *size == SizeKind::Diameter { Kind::Diameter } else { Kind::Radius };
                self.design = nominal.map(soliddraft_kernel_api::pmi::length_text).unwrap_or_default();
                self.tolerance = tolerance_text(tolerance);
                self.through = *through;
                self.thread = thread.clone().unwrap_or_default();
                self.pattern = features.len() > 1;
                self.picks = all(features);
            }
            PmiKind::Hole { pilot, head, tolerance, through, drill_depth, thread } => {
                self.kind = Kind::Hole;
                self.picks.clone_from(pilot);
                if let Some(head) = head {
                    self.head_kind = Some(head.kind);
                    self.head_faces.clone_from(&head.faces);
                }
                self.tolerance = tolerance_text(tolerance);
                self.through = *through;
                if let Some(depth) = drill_depth {
                    self.drill_depth = depth.to_string();
                }
                if let Some(thread) = thread {
                    self.thread.clone_from(&thread.designation);
                    if let Some(depth) = &thread.depth {
                        self.thread_depth = depth.to_string();
                    }
                }
            }
            PmiKind::Location { from, to, tolerance, nominal } => {
                self.kind = Kind::Distance;
                self.design = nominal.map(soliddraft_kernel_api::pmi::length_text).unwrap_or_default();
                self.tolerance = tolerance_text(tolerance);
                self.from.clone_from(&from.feature);
                self.from_at = from.at;
                self.picks.clone_from(&to.feature);
                self.to_at = to.at;
            }
            PmiKind::Slot { flats, ends, tolerance } => {
                self.kind = Kind::Slot;
                self.tolerance = tolerance_text(tolerance);
                self.picks = flats.iter().chain(ends).flatten().copied().collect();
            }
            PmiKind::Width { flats: [a, b], tolerance } => {
                self.kind = Kind::Width;
                self.from.clone_from(a);
                self.picks.clone_from(b);
                self.tolerance = tolerance_text(tolerance);
            }
            PmiKind::BasicAngle { planes: [a, b] } => {
                self.kind = Kind::BasicAngle;
                self.from.clone_from(a);
                self.picks.clone_from(b);
            }
            PmiKind::Chamfer { bevel, sides: [a, b] } | PmiKind::EdgeBreak { bevel, sides: [a, b], .. } => {
                self.kind = Kind::Chamfer;
                self.bevel.clone_from(bevel);
                self.from.clone_from(a);
                self.picks.clone_from(b);
                if let PmiKind::EdgeBreak { min_mm, max_mm, .. } = &on_body.kind {
                    self.kind = Kind::EdgeBreak;
                    self.min_mm = min_mm.to_string();
                    self.max_mm = max_mm.to_string();
                }
            }
            PmiKind::Gdt { characteristic, tolerance, diameter, material, datums, features } => {
                self.kind = Kind::Tolerance;
                self.characteristic = *characteristic;
                self.value = soliddraft_kernel_api::pmi::length_text(*tolerance);
                self.diameter = *diameter;
                self.material = *material;
                self.datums = datums.iter().map(|datum| datum.letter.as_str()).collect::<Vec<_>>().join(" ");
                self.pattern = features.len() > 1;
                self.picks = all(features);
            }
            PmiKind::SurfaceFinish { text, process, feature, .. } => {
                self.kind = Kind::Finish;
                self.roughness.clone_from(text);
                self.process = *process;
                self.picks.clone_from(feature);
            }
            PmiKind::Knurl { face, .. } | PmiKind::FaceNote { face, .. } => self.picks.push(*face),
        }
    }
}

/// A tolerance as its field holds it: `H7`, `+0.1/0`, `Basic`, or empty for none.
fn tolerance_text(tolerance: &Tolerance) -> String {
    match tolerance {
        Tolerance::Basic => "Basic".to_owned(),
        other => other.suffix().trim().to_owned(),
    }
}

impl State {
    /// The groups of faces the kind needs, each picked into a table of its own.
    fn slots(&self) -> Vec<Slot> {
        match self.kind {
            Kind::Hole if self.head_kind.is_some() => vec![Slot::Head, Slot::Pilot],
            Kind::Hole => vec![Slot::Pilot],
            Kind::Distance => vec![Slot::From, Slot::To],
            Kind::Width | Kind::BasicAngle => vec![Slot::Side1, Slot::Side2],
            Kind::Chamfer | Kind::EdgeBreak => vec![Slot::Bevel, Slot::Side1, Slot::Side2],
            Kind::PositionControl if self.frame_shape == FrameShape::Projected => vec![Slot::Features, Slot::Entries],
            Kind::PositionControl => vec![Slot::Features],
            _ => vec![Slot::Faces],
        }
    }

    /// The faces of a group; the features of a position control are their own list.
    fn faces_mut(&mut self, slot: Slot) -> &mut Vec<FaceId> {
        match slot {
            Slot::Faces | Slot::To | Slot::Pilot | Slot::Side2 | Slot::Features => &mut self.picks,
            Slot::From | Slot::Side1 => &mut self.from,
            Slot::Head => &mut self.head_faces,
            Slot::Bevel => &mut self.bevel,
            Slot::Entries => &mut self.entry_faces,
        }
    }

    fn nothing_picked(&self) -> bool {
        self.picks.is_empty()
            && self.from.is_empty()
            && self.bevel.is_empty()
            && self.head_faces.is_empty()
            && self.position_groups.is_empty()
            && self.entry_faces.is_empty()
    }

    /// Lets go of the picked faces and of a point clicked on one. What was typed stays. A form
    /// that changes an item looks its faces up again: see [`Self::read_again`].
    pub(crate) fn release_picks(&mut self) {
        if self.point.take().is_some_and(|point| point_text(point) == self.target_point) {
            self.target_point.clear();
        }
        self.picks.clear();
        self.from.clear();
        self.bevel.clear();
        self.head_faces.clear();
        self.position_groups.clear();
        self.entry_faces.clear();
        self.slot = 0;
        self.error = None;
        self.seen = None;
        self.reread = self.replaces.is_some();
    }

    /// Gives a form that let go of its picks those of the item it changes. If the item itself
    /// is no longer what the form was filled from, the form is filled again, or emptied when
    /// the item is gone. `rows` are those of a part that is built.
    fn read_again(&mut self, rows: &[PmiRow]) {
        self.reread = false;
        let row = rows.iter().find(|row| row.feature.is_none() && Some(&row.item.id) == self.replaces.as_ref());
        let Some(row) = row else { return self.clear() };
        if self.was.as_ref() != Some(&row.item) {
            return self.load(row);
        }
        let mut item = State::default();
        item.load(row);
        // Another kind of item, chosen in the form since, takes other faces.
        if item.kind == self.kind {
            self.picks = item.picks;
            self.from = item.from;
            self.bevel = item.bevel;
            self.head_faces = item.head_faces;
            self.position_groups = item.position_groups;
            self.entry_faces = item.entry_faces;
            if self.target_point.is_empty() {
                self.target_point = item.target_point;
            }
        }
    }

    /// A face was clicked. It is a pick whether or not it was selected already: a form emptied
    /// for its next item leaves the face of the last one selected.
    pub(crate) fn chosen_again(&mut self) {
        self.seen = None;
    }

    /// Puts a face picked on the model into the table taking picks, then moves on to
    /// the next table when this one hands on after a face.
    fn take_pick(&mut self, doc: &Document, face: FaceId) {
        self.reread = false;
        if self.nothing_picked()
            && !self.kind_chosen
            && let Some(kind) = doc.named_face(face).and_then(|named| self.kind.fitting(named.surface))
        {
            self.kind = kind;
            self.slot = 0;
        }
        let slots = self.slots();
        let index = self.slot.min(slots.len() - 1);
        let slot = slots[index];
        if slot == Slot::Features {
            if !self.position_groups.iter().any(|group| group.contains(&face)) {
                self.position_groups.push(vec![face]);
            }
        } else {
            let one = self.kind.one_face();
            let faces = self.faces_mut(slot);
            if one {
                faces.clear();
            }
            if !faces.contains(&face) {
                faces.push(face);
            }
        }
        if self.kind == Kind::DatumTarget
            && let Some(point) = self.point
        {
            self.target_point = point_text(point);
        }
        if slot.hands_on() && index + 1 < slots.len() {
            self.slot = index + 1;
        }
        self.error = None;
    }
}

fn face_title(doc: &Document, face: FaceId) -> String {
    crate::command_tools::name_of_face(doc, face).unwrap_or_else(|| "A face".to_owned())
}

fn feature(doc: &Document, faces: &[FaceId]) -> Result<Feature<FaceRef>, String> {
    doc.model().pmi_feature(faces).map_err(|error| error.to_string())
}

/// One feature per picked face for a pattern, else all picked faces as one feature.
fn features(doc: &Document, faces: &[FaceId], pattern: bool) -> Result<Vec<Feature<FaceRef>>, String> {
    if pattern && faces.len() > 1 {
        faces.iter().map(|face| feature(doc, &[*face])).collect()
    } else {
        Ok(vec![feature(doc, faces)?])
    }
}

/// The design size typed for a size or a distance: none when left empty.
fn typed_design(text: &str) -> Result<Option<f64>, String> {
    if text.trim().is_empty() {
        return Ok(None);
    }
    Decimal::parse(text)
        .filter(Decimal::is_positive)
        .map(|size| Some(size.value()))
        .ok_or_else(|| "Write the design size in mm, such as 16.".to_owned())
}

fn typed_tolerance(text: &str) -> Result<Tolerance, String> {
    if text.trim().is_empty() {
        return Ok(Tolerance::None);
    }
    Tolerance::parse(text).ok_or_else(|| "Write the tolerance as H7, \u{b1}0.1 or +0.1/0.".to_owned())
}

/// The item the form describes, on the part's faces.
fn item(doc: &Document, form: &State) -> Result<PmiItem<FaceRef>, String> {
    let pmi = doc.model().pmi();
    if form.picks.is_empty() && form.kind != Kind::PositionControl {
        return Err(form.kind.prompt().to_owned());
    }
    let planes =
        || -> Result<[Feature<FaceRef>; 2], String> { Ok([feature(doc, &form.from)?, feature(doc, &form.picks)?]) };
    let kind = match form.kind {
        Kind::Datum => PmiKind::Datum {
            letter: Some(form.letter.trim().to_ascii_uppercase())
                .filter(|letter| !letter.is_empty())
                .unwrap_or_else(|| pmi.next_datum_letter()),
            feature: feature(doc, &form.picks)?,
        },
        Kind::DatumTarget => {
            let [face] = form.picks.as_slice() else {
                return Err("Pick exactly one target face.".into());
            };
            let kind = match form.target_shape {
                TargetShape::Point => TargetKind::Point,
                TargetShape::Line => TargetKind::Line {
                    length_mm: decimal(&form.gdt_length, "line length")?,
                    direction: vector(&form.gdt_direction, "the target direction")?,
                },
                TargetShape::Circular => TargetKind::Area {
                    area: TargetArea::Circular { diameter_mm: decimal(&form.gdt_length, "target diameter")? },
                },
                TargetShape::Rectangular => TargetKind::Area {
                    area: TargetArea::Rectangular {
                        length_mm: decimal(&form.gdt_length, "target length")?,
                        width_mm: decimal(&form.gdt_width, "target width")?,
                        direction: vector(&form.gdt_direction, "the target direction")?,
                    },
                },
            };
            PmiKind::DatumTarget(DatumTarget {
                datum: form.letter.trim().to_ascii_uppercase(),
                number: form.target_number.trim().parse().map_err(|_| "Enter a positive target number.")?,
                face: doc.model().face_ref(*face).map_err(|error| error.to_string())?,
                point_mm: vector(&form.target_point, "the target point")?,
                kind,
            })
        }
        Kind::PositionControl => {
            let segment = form.upper.typed()?;
            let frame = match form.frame_shape {
                FrameShape::Single => PositionFrame::Single { segment, projected_zone: None },
                FrameShape::Composite => PositionFrame::Composite { upper: segment, lower: form.lower.typed()? },
                FrameShape::Projected => PositionFrame::Single {
                    segment,
                    projected_zone: Some(ProjectedZone {
                        height_mm: decimal(&form.gdt_length, "projection height")?,
                        direction: vector(&form.gdt_direction, "the outward direction")?,
                        entry_faces: form
                            .entry_faces
                            .iter()
                            .map(|face| doc.model().face_ref(*face).map_err(|error| error.to_string()))
                            .collect::<Result<_, _>>()?,
                    }),
                },
            };
            let features = form
                .position_groups
                .iter()
                .map(Vec::as_slice)
                .chain((!form.picks.is_empty()).then_some(form.picks.as_slice()))
                .map(|faces| feature(doc, faces))
                .collect::<Result<Vec<_>, _>>()?;
            if features.is_empty() {
                return Err(form.kind.prompt().into());
            }
            PmiKind::PositionControl(PositionControl { features, frame })
        }
        Kind::Diameter | Kind::Radius => PmiKind::Size {
            size: if form.kind == Kind::Diameter { SizeKind::Diameter } else { SizeKind::Radius },
            features: features(doc, &form.picks, form.pattern)?,
            tolerance: typed_tolerance(&form.tolerance)?,
            through: form.kind == Kind::Diameter && form.through,
            thread: Some(form.thread.trim().to_owned()).filter(|t| form.kind == Kind::Diameter && !t.is_empty()),
            nominal: typed_design(&form.design)?,
        },
        Kind::Hole => {
            let decimal = |input: &str, label: &str| {
                if input.trim().is_empty() {
                    Ok(None)
                } else {
                    Decimal::parse(input).map(Some).ok_or_else(|| format!("{label} must be a decimal in mm."))
                }
            };
            let head = match form.head_kind {
                Some(kind) => Some(HoleHead { kind, faces: feature(doc, &form.head_faces)? }),
                None => None,
            };
            let thread = match form.thread.trim() {
                "" if !form.thread_depth.trim().is_empty() => return Err("Enter a thread designation.".into()),
                "" => None,
                designation => Some(HoleThread {
                    designation: designation.to_owned(),
                    depth: decimal(&form.thread_depth, "Usable thread depth")?,
                }),
            };
            PmiKind::Hole {
                pilot: feature(doc, &form.picks)?,
                head,
                tolerance: typed_tolerance(&form.tolerance)?,
                through: form.through,
                drill_depth: decimal(&form.drill_depth, "Drill depth")?,
                thread,
            }
        }
        Kind::Distance => {
            if form.from.is_empty() {
                return Err("Pick the faces it starts on and press From.".to_owned());
            }
            PmiKind::Location {
                from: Anchor { feature: feature(doc, &form.from)?, at: form.from_at },
                to: Anchor { feature: feature(doc, &form.picks)?, at: form.to_at },
                tolerance: typed_tolerance(&form.tolerance)?,
                nominal: typed_design(&form.design)?,
            }
        }
        Kind::Slot => {
            let of = |kind: SurfaceKind| -> Vec<FaceId> {
                form.picks
                    .iter()
                    .copied()
                    .filter(|face| doc.named_face(*face).is_some_and(|named| named.surface == kind))
                    .collect()
            };
            let (flats, ends) = (of(SurfaceKind::Plane), of(SurfaceKind::Cylinder));
            if flats.len() != 2 || ends.len() != 2 || form.picks.len() != 4 {
                return Err("A slot is two flat sides and two round ends.".to_owned());
            }
            PmiKind::Slot {
                flats: [feature(doc, &flats[..1])?, feature(doc, &flats[1..])?],
                ends: [feature(doc, &ends[..1])?, feature(doc, &ends[1..])?],
                tolerance: typed_tolerance(&form.tolerance)?,
            }
        }
        Kind::Width => PmiKind::Width { flats: planes()?, tolerance: typed_tolerance(&form.tolerance)? },
        Kind::BasicAngle => PmiKind::BasicAngle { planes: planes()? },
        Kind::Chamfer => PmiKind::Chamfer { bevel: feature(doc, &form.bevel)?, sides: planes()? },
        Kind::EdgeBreak => {
            let bound = |text: &str, label| Decimal::parse(text).ok_or_else(|| format!("Enter the {label} in mm."));
            PmiKind::EdgeBreak {
                bevel: feature(doc, &form.bevel)?,
                sides: planes()?,
                min_mm: bound(&form.min_mm, "minimum setback")?,
                max_mm: bound(&form.max_mm, "maximum setback")?,
            }
        }
        Kind::Tolerance => PmiKind::Gdt {
            characteristic: form.characteristic,
            tolerance: soliddraft_model::typed_number(&form.value, soliddraft_model::params::Unit::Length)
                .map_err(|_| "Write the tolerance as a number, such as 0.05.")?,
            diameter: form.diameter,
            material: form.material,
            datums: form
                .datums
                .split(|c: char| c == '|' || c == ',' || c.is_whitespace())
                .filter(|letter| !letter.is_empty())
                .map(|letter| DatumRef::new(&letter.to_ascii_uppercase()))
                .collect(),
            features: features(doc, &form.picks, form.pattern)?,
        },
        Kind::Finish => PmiKind::SurfaceFinish {
            text: form.roughness.trim().to_owned(),
            process: form.process,
            method: String::new(),
            lay: None,
            allowance: String::new(),
            all_around: false,
            feature: feature(doc, &form.picks)?,
        },
        Kind::Knurl | Kind::FaceNote => {
            let [face] = form.picks.as_slice() else {
                return Err(form.kind.prompt().to_owned());
            };
            let face = doc.model().face_ref(*face).map_err(|error| error.to_string())?;
            if form.kind == Kind::Knurl {
                PmiKind::Knurl { designation: form.annotation_text.clone(), face }
            } else {
                PmiKind::FaceNote { text: form.annotation_text.clone(), face }
            }
        }
    };
    let mut item = PmiItem { id: String::new(), kind };
    item.id = match (form.name.trim(), &form.replaces) {
        ("", Some(old)) => old.clone(),
        ("", None) => pmi.free_name(&match &item.kind {
            PmiKind::Datum { letter, .. } => format!("Datum {letter}"),
            PmiKind::DatumTarget(target) => format!("Datum target {}{}", target.datum, target.number),
            _ => item.kind_label().to_owned(),
        }),
        (name, _) => name.to_owned(),
    };
    Ok(item)
}

/// True while the pane shows on a part outside a sketch and outside a feature form: then
/// the form takes the viewport's face picks.
pub fn pane_open(state: &AppState) -> bool {
    state.start.is_none()
        && state.pane_shown(crate::panels::Pane::Pmi)
        && !state.in_sketch()
        && !crate::feature_panel::shown(state)
}

/// Follows the viewport while the pane shows: a face selected since last frame goes into
/// the table taking picks.
pub fn follow_selection(state: &mut AppState) {
    if !state.pmi.open {
        return;
    }
    let selection = state.doc.selection;
    if selection == state.pmi.seen {
        return;
    }
    state.pmi.seen = selection;
    if let Some(Selection::Face(face)) = selection {
        state.pmi.take_pick(&state.doc, face);
    }
}

/// Gives a form that let go of its picks those of the item it changes, once the part is built.
fn read_again(state: &mut AppState, rows: &[PmiRow]) {
    if state.pmi.reread && !state.doc.proof_pending() {
        state.pmi.read_again(rows);
    }
}

/// The part's rows, listed again only when the part or its information changed.
pub(crate) fn rows(state: &mut AppState) -> Vec<PmiRow> {
    state.pmi.use_part(state.doc.instance());
    let geometry = state.doc.geometry_digest();
    let pmi = state.doc.model().pmi();
    let pending = state.doc.proof_pending();
    let same = state.pmi.listed.as_ref().is_some_and(|listed| listed.geometry == geometry && &listed.pmi == pmi);
    let settled = state.pmi.listed.as_ref().is_some_and(|listed| !listed.pending);
    if !same || pending || !settled {
        // What was said of the imported file was said of the part as it was.
        if !same && state.pmi.listed.is_some() {
            state.pmi.imported = None;
        }
        let rows = state.doc.model().pmi_rows();
        let shown = if cfg!(target_arch = "wasm32") { shown(&state.doc, &rows) } else { String::new() };
        let listed = Listed { geometry, pmi: pmi.clone(), pending, rows, shown, questions: None };
        state.pmi.listed = Some(listed);
    }
    state.pmi.listed.as_ref().map(|listed| listed.rows.clone()).unwrap_or_default()
}

fn labelled(response: egui::Response, label: &str) -> egui::Response {
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, label));
    response
}

/// A row with its caption in a fixed column, then its control. The caption is painted:
/// the control carries the name assistive technology reads.
fn caption<R>(ui: &mut egui::Ui, text: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(CAPTION, 24.0), egui::Sense::hover());
        let mut job =
            egui::text::LayoutJob::simple_singleline(text.to_owned(), theme::font(theme::text::LABEL), theme::muted());
        job.wrap = egui::text::TextWrapping::truncate_at_width(CAPTION - 4.0);
        let galley = ui.painter().layout_job(job);
        ui.painter().galley(rect.left_center() - vec2(0.0, galley.size().y / 2.0), galley, theme::muted());
        add(ui)
    })
    .inner
}

/// A text field in a caption row, for what only typing can say. `label` names it for
/// assistive technology and checks.
fn typed(ui: &mut egui::Ui, text: &str, label: &str, value: &mut String, hint: &str) -> egui::Response {
    caption(ui, text, |ui| {
        let field = egui::TextEdit::singleline(value).hint_text(hint).desired_width(ui.available_width());
        labelled(ui.add(crate::look::outlined(field)), label)
    })
}

/// A value picked from `options`, or typed after Other. An empty value reads as `none`
/// when the field offers one. True when the value was picked, or typed and left.
fn pick_value(
    ui: &mut egui::Ui,
    typing: &mut Option<&'static str>,
    label: &'static str,
    value: &mut String,
    none: Option<&str>,
    options: &[&str],
) -> bool {
    pick_value_as(ui, typing, label, label, value, none, options)
}

/// [`pick_value`] with a caption shorter than the field's name.
fn pick_value_as(
    ui: &mut egui::Ui,
    typing: &mut Option<&'static str>,
    text: &str,
    label: &'static str,
    value: &mut String,
    none: Option<&str>,
    options: &[&str],
) -> bool {
    let listed = |value: &str| value.trim().is_empty() || options.iter().any(|option| *option == value.trim());
    let other = *typing == Some(label) || !listed(value);
    let shown = if other {
        "Other".to_owned()
    } else if value.trim().is_empty() {
        none.unwrap_or("Choose").to_owned()
    } else {
        value.trim().to_owned()
    };
    let mut picked = false;
    caption(ui, text, |ui| {
        let response = egui::ComboBox::from_id_salt(("pmi_value", label))
            .width(ui.available_width())
            .height(LIST_HEIGHT)
            .selected_text(shown)
            .show_ui(ui, |ui| {
                if let Some(none) = none
                    && ui.selectable_label(!other && value.trim().is_empty(), none).clicked()
                {
                    value.clear();
                    (*typing, picked) = (None, true);
                }
                for option in options {
                    if ui.selectable_label(!other && value.trim() == *option, *option).clicked() {
                        *value = (*option).to_owned();
                        (*typing, picked) = (None, true);
                    }
                }
                if ui.selectable_label(other, "Other").clicked() {
                    *typing = Some(label);
                }
            })
            .response;
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, label));
    });
    if *typing == Some(label) || !listed(value) {
        let name = format!("Other {}", label.to_lowercase());
        let field = caption(ui, "", |ui| {
            labelled(
                ui.add(crate::look::outlined(egui::TextEdit::singleline(value).desired_width(ui.available_width()))),
                &name,
            )
        });
        picked |= field.lost_focus();
    }
    picked
}

/// A direction along one of the part's axes, or typed as X, Y, Z after Other.
fn direction(ui: &mut egui::Ui, typing: &mut Option<&'static str>, label: &'static str, text: &mut String) {
    let along = vector(text, label).ok().and_then(|v| AXES.iter().find(|(_, axis)| *axis == v)).map(|(name, _)| *name);
    let mut shown = along.map_or_else(|| text.clone(), str::to_owned);
    let names: Vec<&str> = AXES.iter().map(|(name, _)| *name).collect();
    pick_value(ui, typing, label, &mut shown, None, &names);
    *text = AXES.iter().find(|(name, _)| *name == shown).map_or(shown, |(_, axis)| vector_text(*axis));
}

/// Regardless of feature size, or at maximum or least material.
fn material(ui: &mut egui::Ui, condition: &mut MaterialCondition) {
    ui.selectable_value(condition, MaterialCondition::Regardless, "RFS").on_hover_text("Regardless of feature size");
    ui.selectable_value(condition, MaterialCondition::Maximum, "MMC").on_hover_text("Maximum material condition");
    ui.selectable_value(condition, MaterialCondition::Least, "LMC").on_hover_text("Least material condition");
}

/// The part's datums as chips, clicked in order, primary first. `text` holds the
/// references as the frame writes them, such as `A B(M) C`.
fn datum_chips(ui: &mut egui::Ui, prefix: &str, letters: &[String], text: &mut String) {
    if letters.is_empty() {
        ui.label(egui::RichText::new("No datums yet").color(theme::muted()));
        return;
    }
    let mut refs: Vec<String> = text
        .split(|c: char| c == '|' || c == ',' || c.is_whitespace())
        .filter(|word| !word.is_empty())
        .map(str::to_owned)
        .collect();
    let letter_of = |word: &str| word.trim_end_matches("(M)").trim_end_matches("(L)").to_owned();
    ui.horizontal_wrapped(|ui| {
        for letter in letters {
            let at = refs.iter().position(|word| letter_of(word) == *letter);
            let shown = at.map_or_else(|| letter.clone(), |i| format!("{letter} {}", i + 1));
            let chip = ui.add(egui::Button::selectable(at.is_some(), shown));
            chip.widget_info(|| {
                egui::WidgetInfo::selected(egui::WidgetType::Button, true, at.is_some(), format!("{prefix}{letter}"))
            });
            if chip.on_hover_text("Primary first; click again to take it out").clicked() {
                match at {
                    Some(i) => {
                        refs.remove(i);
                    }
                    None => refs.push(letter.clone()),
                }
            }
        }
    });
    *text = refs.join(" ");
}

/// The letter of a new datum: the next free one, or another free one picked.
fn datum_letter(ui: &mut egui::Ui, doc: &Document, form: &mut State) {
    let pmi = doc.model().pmi();
    let used = pmi.datum_letters();
    // The letter of the datum being changed is its own to keep.
    let own = form.replaces.as_deref().and_then(|name| pmi.item(name)).and_then(|item| match &item.kind {
        PmiKind::Datum { letter, .. } => Some(letter.clone()),
        _ => None,
    });
    let free_or_own = |letter: &str| own.as_deref() == Some(letter) || !used.contains(&letter);
    // A letter left from a datum target names a declared datum: the next free one stands.
    if form.letter.is_empty() || !free_or_own(&form.letter) {
        form.letter = pmi.next_datum_letter();
    }
    let free: Vec<String> = ('A'..='Z')
        .filter(|c| !matches!(c, 'I' | 'O' | 'Q'))
        .map(String::from)
        .filter(|letter| free_or_own(letter))
        .take(8)
        .collect();
    caption(ui, "Letter", |ui| {
        egui::ComboBox::from_id_salt("pmi_datum_letter")
            .width(ui.available_width())
            .selected_text(form.letter.clone())
            .show_ui(ui, |ui| {
                for letter in &free {
                    ui.selectable_value(&mut form.letter, letter.clone(), letter);
                }
            })
            .response
            .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, "Datum letter"));
    });
}

/// The datum a target belongs to, its number, the point clicked on the face and its
/// shape.
fn datum_target(ui: &mut egui::Ui, doc: &Document, form: &mut State) {
    let pmi = doc.model().pmi();
    let letters: Vec<String> = pmi.datum_letters().into_iter().map(str::to_owned).collect();
    if !letters.contains(&form.letter) {
        form.letter = letters.first().cloned().unwrap_or_default();
        form.target_number.clear();
    }
    if letters.is_empty() {
        caption(ui, "Datum", |ui| ui.label(egui::RichText::new("Add a datum first").color(theme::muted())));
        return;
    }
    let before = form.letter.clone();
    caption(ui, "Datum", |ui| {
        egui::ComboBox::from_id_salt("pmi_target_datum")
            .width(ui.available_width())
            .selected_text(form.letter.clone())
            .show_ui(ui, |ui| {
                for letter in &letters {
                    ui.selectable_value(&mut form.letter, letter.clone(), letter);
                }
            })
            .response
            .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, "Declared datum"));
    });
    if form.letter != before || form.target_number.trim().parse::<u32>().is_err() {
        let last = pmi
            .items
            .iter()
            .filter_map(|item| match &item.kind {
                PmiKind::DatumTarget(target) if target.datum == form.letter => Some(target.number),
                _ => None,
            })
            .max()
            .unwrap_or(0);
        form.target_number = (last + 1).to_string();
    }
    let mut number = form.target_number.trim().parse::<u32>().unwrap_or(1);
    caption(ui, "Number", |ui| {
        ui.add(crate::number_field::NumberField::new(&mut number).range(1..=999))
            .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::DragValue, true, "Target number"));
    });
    form.target_number = number.to_string();
    typed(ui, "Point", "Target point", &mut form.target_point, "Click the face where it is");
    caption(ui, "Shape", |ui| {
        for (shape, label) in [
            (TargetShape::Point, "Point"),
            (TargetShape::Line, "Line"),
            (TargetShape::Circular, "Circle"),
            (TargetShape::Rectangular, "Rectangle"),
        ] {
            ui.selectable_value(&mut form.target_shape, shape, label);
        }
    });
    match form.target_shape {
        TargetShape::Point => {}
        TargetShape::Circular => {
            typed(ui, "Diameter", "Target diameter", &mut form.gdt_length, "mm");
        }
        TargetShape::Line | TargetShape::Rectangular => {
            typed(ui, "Length", "Target length", &mut form.gdt_length, "mm");
            if form.target_shape == TargetShape::Rectangular {
                typed(ui, "Width", "Target width", &mut form.gdt_width, "mm");
            }
            direction(ui, &mut form.typing, "Direction", &mut form.gdt_direction);
        }
    }
}

/// One table for each group of faces the kind needs. The one taking picks has an accent
/// edge; a click on another's header gives it the picks.
fn pick_tables(ui: &mut egui::Ui, doc: &Document, form: &mut State) {
    let slots = form.slots();
    let current = form.slot.min(slots.len() - 1);
    for (index, slot) in slots.iter().copied().enumerate() {
        let rows: Vec<String> = match slot {
            Slot::Features => form
                .position_groups
                .iter()
                .map(|group| group.iter().map(|face| face_title(doc, *face)).collect::<Vec<_>>().join(" + "))
                .collect(),
            _ => form.faces_mut(slot).iter().map(|face| face_title(doc, *face)).collect(),
        };
        let prompt = if index == 0 { form.kind.prompt() } else { "Click a face" };
        let mut table = Table::new(("pmi", slot.title()), "face", prompt, Icon::Plane);
        if slots.len() > 1 {
            table = table.title(slot.title()).active(index == current);
        }
        let outcome = table.show(ui, &rows);
        if outcome.activated {
            form.slot = index;
        }
        match slot {
            Slot::Features => outcome.apply(&mut form.position_groups),
            _ => outcome.apply(form.faces_mut(slot)),
        }
        let end = match slot {
            Slot::From if !form.from.is_empty() => Some(&mut form.from_at),
            Slot::To if !form.picks.is_empty() => Some(&mut form.to_at),
            _ => None,
        };
        if let Some(at) = end {
            caption(ui, "At", |ui| {
                ui.horizontal_wrapped(|ui| {
                    for (end, label) in ENDS {
                        ui.selectable_value(at, end, label);
                    }
                });
            });
        }
        ui.add_space(4.0);
    }
}

/// The ISO metric coarse threads up to M24, as a hole's callout writes them.
fn threads() -> Vec<String> {
    soliddraft_model::thread::METRIC
        .iter()
        .filter(|size| size.nominal <= 24.0)
        .map(|size| soliddraft_model::thread::HoleThread::coarse(size).designation())
        .collect()
}

/// The form that adds an item, or changes the one it was filled from.
fn form(ui: &mut egui::Ui, state: &mut AppState) {
    crate::form_keys::form(ui, |ui, accept| {
        let letters: Vec<String> = state.doc.model().pmi().datum_letters().into_iter().map(str::to_owned).collect();
        let (doc, form) = (&mut state.doc, &mut state.pmi);
        let before = form.kind;
        caption(ui, "Kind", |ui| {
            egui::ComboBox::from_id_salt("pmi_kind")
                .width(ui.available_width())
                .selected_text(form.kind.label())
                .height(LIST_HEIGHT)
                .show_ui(ui, |ui| {
                    for (index, kind) in Kind::ALL.into_iter().enumerate() {
                        // Datums, sizes, geometric tolerances, then what a face carries.
                        if matches!(index, 2 | 11 | 13) {
                            ui.separator();
                        }
                        ui.selectable_value(&mut form.kind, kind, kind.label());
                    }
                })
                .response
                .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, "Kind"));
        });
        if form.kind != before {
            (form.kind_chosen, form.slot, form.error) = (true, 0, None);
        }
        if form.kind == Kind::Hole {
            let had = form.head_kind;
            caption(ui, "Head", |ui| {
                ui.selectable_value(&mut form.head_kind, None, "None");
                ui.selectable_value(&mut form.head_kind, Some(HoleHeadKind::Counterbore), "Counterbore");
                ui.selectable_value(&mut form.head_kind, Some(HoleHeadKind::Countersink), "Countersink");
            });
            if had.is_none() != form.head_kind.is_none() {
                form.slot = 0;
            }
        }
        if form.kind == Kind::PositionControl {
            caption(ui, "Frame", |ui| {
                ui.selectable_value(&mut form.frame_shape, FrameShape::Single, "Single");
                ui.selectable_value(&mut form.frame_shape, FrameShape::Composite, "Composite");
                ui.selectable_value(&mut form.frame_shape, FrameShape::Projected, "Projected");
            });
        }
        pick_tables(ui, doc, form);
        match form.kind {
            Kind::Datum => datum_letter(ui, doc, form),
            Kind::DatumTarget => datum_target(ui, doc, form),
            Kind::PositionControl => {
                form.upper.show(ui, &mut form.typing, &letters, false);
                if form.frame_shape == FrameShape::Composite {
                    form.lower.show(ui, &mut form.typing, &letters, true);
                }
                if form.frame_shape == FrameShape::Projected {
                    typed(ui, "Height", "Projection height", &mut form.gdt_length, "mm");
                    direction(ui, &mut form.typing, "Outward", &mut form.gdt_direction);
                }
            }
            Kind::Diameter | Kind::Radius | Kind::Hole | Kind::Distance | Kind::Slot | Kind::Width => {
                let fitted = matches!(form.kind, Kind::Diameter | Kind::Hole);
                let options: &[&str] = if fitted { &FITS } else { &DEVIATIONS };
                pick_value(ui, &mut form.typing, "Tolerance", &mut form.tolerance, Some("General"), options);
                if fitted {
                    let threads = threads();
                    let threads: Vec<&str> = threads.iter().map(String::as_str).collect();
                    pick_value(ui, &mut form.typing, "Thread", &mut form.thread, Some("None"), &threads);
                    caption(ui, "", |ui| crate::look::tick(ui, &mut form.through, "Through"));
                }
                if matches!(form.kind, Kind::Diameter | Kind::Radius) && form.picks.len() > 1 {
                    caption(ui, "", |ui| {
                        crate::look::tick(ui, &mut form.pattern, "Pattern")
                            .on_hover_text("One feature per face, such as 4\u{d7} \u{d8}4")
                    });
                }
                if form.kind == Kind::Hole && form.through {
                    form.drill_depth.clear();
                }
                crate::look::fold("More").id_salt("pmi_more").show(ui, |ui| {
                    if matches!(form.kind, Kind::Diameter | Kind::Radius | Kind::Distance) {
                        typed(ui, "Design size", "Design size", &mut form.design, "mm, the nominal; else as measured");
                    }
                    if form.kind == Kind::Hole {
                        if !form.through {
                            typed(ui, "Drill depth", "Drill depth", &mut form.drill_depth, "mm, measured if empty");
                        }
                        typed(ui, "Thread depth", "Usable thread depth", &mut form.thread_depth, "mm, optional");
                    }
                    if matches!(form.kind, Kind::Slot | Kind::Width) {
                        ui.label(egui::RichText::new("Nothing more to set").color(theme::muted()));
                    }
                });
            }
            Kind::EdgeBreak => {
                typed(ui, "Minimum", "Minimum setback", &mut form.min_mm, "mm");
                typed(ui, "Maximum", "Maximum setback", &mut form.max_mm, "mm");
            }
            Kind::Chamfer | Kind::BasicAngle => {}
            Kind::Tolerance => {
                caption(ui, "Control", |ui| {
                    egui::ComboBox::from_id_salt("pmi_characteristic")
                        .width(ui.available_width())
                        .height(LIST_HEIGHT)
                        .selected_text(form.characteristic.name())
                        .show_ui(ui, |ui| {
                            for characteristic in GdtCharacteristic::ALL {
                                ui.selectable_value(&mut form.characteristic, characteristic, characteristic.name());
                            }
                        })
                        .response
                        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, "Characteristic"));
                });
                pick_value(ui, &mut form.typing, "Value", &mut form.value, None, &ZONES);
                caption(ui, "", |ui| crate::look::tick(ui, &mut form.diameter, "\u{d8} zone"));
                caption(ui, "Condition", |ui| material(ui, &mut form.material));
                caption(ui, "Datums", |ui| datum_chips(ui, "Reference ", &letters, &mut form.datums));
                if form.picks.len() > 1 {
                    caption(ui, "", |ui| {
                        crate::look::tick(ui, &mut form.pattern, "Pattern")
                            .on_hover_text("One feature per face, such as 4 holes")
                    });
                }
            }
            Kind::Finish => {
                pick_value(ui, &mut form.typing, "Roughness", &mut form.roughness, None, &ROUGHNESS);
                caption(ui, "Process", |ui| {
                    ui.selectable_value(&mut form.process, SurfaceProcess::Any, "Any");
                    ui.selectable_value(&mut form.process, SurfaceProcess::Removal, "Removal");
                    ui.selectable_value(&mut form.process, SurfaceProcess::NoRemoval, "No removal");
                });
            }
            Kind::Knurl => {
                typed(ui, "Knurl", "Knurl designation", &mut form.annotation_text, "Such as RGE 1.0");
            }
            Kind::FaceNote => {
                caption(ui, "Note", |ui| {
                    let note = ui.add(crate::look::outlined(
                        egui::TextEdit::multiline(&mut form.annotation_text).desired_rows(2),
                    ));
                    crate::form_keys::own_enter(&note);
                    labelled(note, "Note text")
                });
            }
        }
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let action = if form.replaces.is_some() { "Change" } else { "Add" };
            let button = egui::Button::new(egui::RichText::new(action).color(theme::on_accent()))
                .fill(theme::accent())
                .min_size(vec2(76.0, 26.0));
            if ui.add(button).clicked() || accept {
                put(doc, form);
            }
            if ui.add(egui::Button::new("Clear").min_size(vec2(0.0, 26.0))).on_hover_text("Empty the form").clicked() {
                form.clear();
            }
            if let Some(name) = &form.replaces {
                ui.label(egui::RichText::new(name).color(theme::muted()));
            }
        });
        if let Some(error) = &form.error {
            crate::look::error(ui, error);
        }
    });
}

/// Puts the item the form describes on the part, in place of the one it changes, and empties
/// the form.
fn put(doc: &mut Document, form: &mut State) {
    match item(doc, form).and_then(|item| doc.put_pmi(item, form.replaces.clone())) {
        Ok(()) => form.clear(),
        Err(error) => form.error = Some(error),
    }
}

fn list(ui: &mut egui::Ui, state: &mut AppState, rows: &[PmiRow]) {
    if rows.is_empty() {
        ui.label(egui::RichText::new("No items yet").color(theme::muted()));
        return;
    }
    for row in rows {
        // One row an item: its callout, its name, and Edit and Delete at the right. The
        // hole that states a thread is where that thread is changed.
        let mut edit = false;
        let mut delete = false;
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if row.feature.is_none() {
                    delete = ui.small_button("Delete").on_hover_text(format!("Remove {}", row.item.id)).clicked();
                    edit = ui.small_button("Edit").on_hover_text(format!("Change {}", row.item.id)).clicked();
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    let text = row.callout();
                    let named = text != row.item.id;
                    let callout = egui::RichText::new(text).family(theme::semibold()).color(theme::ink());
                    ui.add(egui::Label::new(callout).truncate());
                    // A datum's name is its callout: it is said once.
                    if named {
                        ui.add(egui::Label::new(egui::RichText::new(&row.item.id).color(theme::muted())).truncate());
                    }
                });
            });
        });
        if let Some(measured) = row.measured_apart() {
            ui.label(egui::RichText::new(format!("Measured: {measured} mm")).color(theme::muted()));
        }
        if edit {
            state.pmi.load(row);
        }
        if delete {
            state.pmi.error = state.doc.remove_pmi(&row.item.id).err();
        }
        if !row.located.is_empty() {
            let located: Vec<String> = row
                .located
                .iter()
                .map(|one| {
                    let length_text = soliddraft_kernel_api::pmi::length_text;
                    let value = length_text(one.value);
                    let measured = one.measured.map(length_text).filter(|measured| *measured != value);
                    let measured = measured.map(|m| format!(" (measured {m})")).unwrap_or_default();
                    format!("{value} from {}{measured}", one.datum)
                })
                .collect();
            ui.label(egui::RichText::new(format!("Located: {}", located.join(", "))).color(theme::muted()));
        }
        if let Some(problem) = &row.problem {
            crate::look::error(ui, problem);
        }
        if let Some(feature) = row.feature {
            let hole =
                state.doc.feature(u64::from(feature.0)).map_or_else(|| "its hole".to_owned(), |f| f.name.clone());
            ui.label(egui::RichText::new(format!("Set by {hole}")).color(theme::muted()));
        }
        if state.pmi.overlay {
            let mut shown = super::views::visible(state, &row.item.id);
            if crate::look::tick(ui, &mut shown, "In view").on_hover_text("Show this item in the viewport").changed() {
                if state.pmi.active_view.is_some() {
                    state.pmi.hidden = super::views::hidden(state, rows.iter().map(|row| row.item.id.as_str()));
                    state.pmi.active_view = None;
                }
                if shown {
                    state.pmi.hidden.remove(&row.item.id);
                } else {
                    state.pmi.hidden.insert(row.item.id.clone());
                }
            }
        }
    }
}

/// The part's notes: the standard, the general tolerance and the material are picked
/// and apply at once; other notes apply when their field is left.
fn notes(ui: &mut egui::Ui, state: &mut AppState) {
    let current = state.doc.model().pmi().part.clone();
    if state.pmi.notes.as_ref().is_none_or(|draft| draft.of != current) {
        state.pmi.notes = Some(NotesDraft::of(&current));
    }
    let assigned = state.doc.material().map(|material| material.name.clone());
    let pmi = &mut state.pmi;
    let Some(draft) = pmi.notes.as_mut() else { return };
    let mut apply = false;
    caption(ui, "Standard", |ui| {
        apply |= ui.selectable_value(&mut draft.asme, false, "ISO 1101").clicked();
        apply |= ui
            .selectable_value(&mut draft.asme, true, "ASME Y14.5")
            .on_hover_text(DimensioningStandard::AsmeY14_5_2018.name())
            .clicked();
    });
    let general = &mut draft.general_tolerance;
    apply |= pick_value_as(ui, &mut pmi.typing, "General", "General tolerance", general, Some("None"), &GENERAL);
    let materials: Vec<&str> = assigned.as_deref().into_iter().collect();
    apply |=
        pick_value_as(ui, &mut pmi.typing, "Material", "Material note", &mut draft.material, Some("None"), &materials);
    let mut add = None;
    caption(ui, "Notes", |ui| {
        let field = egui::TextEdit::multiline(&mut draft.notes).desired_rows(2).desired_width(ui.available_width());
        apply |= labelled(ui.add(crate::look::outlined(field)), "Part notes").lost_focus();
    });
    caption(ui, "", |ui| {
        egui::ComboBox::from_id_salt("pmi_common_note")
            .width(ui.available_width())
            .selected_text("Add a common note")
            .show_ui(ui, |ui| {
                for note in COMMON_NOTES {
                    if ui.selectable_label(false, note).clicked() {
                        add = Some(note);
                    }
                }
            })
            .response
            .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, "Common note"));
    });
    if let Some(note) = add
        && !draft.notes.lines().any(|line| line.trim() == note)
    {
        if !draft.notes.trim().is_empty() {
            draft.notes.push('\n');
        }
        draft.notes.push_str(note);
        apply = true;
    }
    let typed = draft.typed();
    if apply && typed != current {
        pmi.error = state.doc.set_part_notes(typed).err();
    }
}

/// The interview: each decision the part has not taken, with the proposal the rules
/// make and why, and a button to take it.
fn interview(ui: &mut egui::Ui, state: &mut AppState) {
    let questions = match state.pmi.listed.as_mut() {
        Some(listed) => listed.questions.get_or_insert_with(|| state.doc.model().interview()).clone(),
        None => return,
    };
    let questions = match questions {
        Ok(questions) => questions,
        Err(error) => {
            ui.label(error);
            return;
        }
    };
    if questions.is_empty() {
        ui.label(egui::RichText::new("Nothing is missing.").color(theme::muted()));
        return;
    }
    let mut accept: Option<serde_json::Value> = None;
    if ui.button("Accept all").clicked() {
        accept = Some(serde_json::json!("all"));
    }
    for question in &questions {
        ui.add_space(4.0);
        ui.label(egui::RichText::new(&question.asks).family(theme::semibold()).color(theme::ink()));
        if question.proposes.is_empty() {
            ui.label(egui::RichText::new("No proposal: set it under Part notes.").color(theme::muted()));
        } else {
            ui.horizontal(|ui| {
                ui.label(format!("Proposed: {}", question.proposes));
                let button = ui.small_button("Accept");
                button.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("Accept {}", question.id))
                });
                if button.clicked() {
                    accept = Some(serde_json::json!([question.id]));
                }
            });
        }
        ui.label(egui::RichText::new(&question.reason).color(theme::muted()));
    }
    if let Some(accept) = accept {
        state.pmi.error = super::tools::answer(&mut state.doc, &serde_json::json!({ "accept": accept })).err();
    }
}

/// A value with its bounds as the stack shows it: `+18 (17.9 to 18.1)`. What a dimension
/// adds carries its sign; a total is shown as it is.
fn range_text(nominal: f64, min: f64, max: f64, signed: bool) -> String {
    let plus = if signed && nominal > 0.0 { "+" } else { "" };
    format!("{plus}{} ({} to {})", length_text(nominal), length_text(min), length_text(max))
}

/// A signed worst-case stack of picked dimensions. Each size on one feature and each
/// distance can be added or subtracted. The section shows what each adds, with its
/// sign, and the total. Without a total it shows the reason and no number: a
/// dimension with no numeric limits is never estimated.
fn stack(ui: &mut egui::Ui, state: &mut AppState, rows: &[PmiRow]) {
    let stackable = |row: &&PmiRow| match &row.item.kind {
        PmiKind::Size { features, .. } => features.len() == 1,
        PmiKind::Location { .. } => true,
        _ => false,
    };
    // A pick whose item is gone from the part goes with it.
    state.pmi.stack.retain(|(name, _)| rows.iter().any(|row| row.item.id == *name));
    let mut any = false;
    for row in rows.iter().filter(stackable) {
        any = true;
        ui.horizontal(|ui| {
            let picked = state.pmi.stack.iter().find(|(name, _)| *name == row.item.id).map(|(_, direction)| *direction);
            for (direction, word, hint) in [
                (StackDirection::Forward, "Add", "Add this dimension to the stack"),
                (StackDirection::Reverse, "Subtract", "Subtract this dimension from the stack"),
            ] {
                let button = ui.selectable_label(picked == Some(direction), word).on_hover_text(hint);
                button.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("{word} {}", row.item.id))
                });
                if button.clicked() {
                    state.pmi.stack.retain(|(name, _)| *name != row.item.id);
                    if picked != Some(direction) {
                        state.pmi.stack.push((row.item.id.clone(), direction));
                    }
                }
            }
            ui.label(egui::RichText::new(row.callout()).family(theme::semibold()).color(theme::ink()));
            ui.label(egui::RichText::new(&row.item.id).color(theme::muted()));
        });
    }
    if !any {
        ui.label(
            egui::RichText::new("The part has no size on one feature and no distance to stack.").color(theme::muted()),
        );
        return;
    }
    if state.pmi.stack.is_empty() {
        ui.label(egui::RichText::new("Pick the dimensions to add and to subtract.").color(theme::muted()));
        return;
    }
    match soliddraft_model::pmi::stack::stack_rows(rows, &state.pmi.stack) {
        Ok(stack) => {
            for line in &stack.contributions {
                ui.label(format!("{}: {} mm", line.name, range_text(line.nominal_mm, line.min_mm, line.max_mm, true)));
            }
            let total = stack.total;
            ui.label(
                egui::RichText::new(format!(
                    "Total: {} mm",
                    range_text(total.nominal_mm, total.min_mm, total.max_mm, false)
                ))
                .family(theme::semibold())
                .color(theme::ink()),
            );
        }
        Err(reason) => {
            crate::look::error(ui, reason);
        }
    }
    if ui.small_button("Clear stack").on_hover_text("Take every dimension out of the stack").clicked() {
        state.pmi.stack.clear();
    }
}

/// For a part imported from a STEP file: the file's name and the update that writes the
/// part's changed tolerance values into the file's own records. A refusal is shown in
/// full and stays until the part changes; nothing is written with one.
fn imported(ui: &mut egui::Ui, state: &mut AppState) {
    let Some(file) = super::imported_step(&state.doc) else { return };
    // The button under the file's name: the pane may be too narrow for both on a row.
    ui.vertical(|ui| {
        ui.label(format!("Imported from {file}"));
        let update = ui.button("Update imported STEP").on_hover_text(
            "Write the tolerance values changed here into the imported file's own records. Every other record of \
             the file stays as it was written.",
        );
        if update.clicked() {
            state.pmi.imported = match state.doc.model().step_update() {
                Err(reason) => Some(Err(reason)),
                Ok(update) if update.changes.is_empty() => {
                    Some(Ok(format!("The part states what {file} states. There is nothing to write.")))
                }
                Ok(update) => {
                    crate::platform::save_path("Update imported STEP", "STEP", "step", &update.file).map(|path| {
                        crate::platform::write_file(&path, &update.bytes)
                            .map(|()| super::update_summary(&update, &path))
                    })
                }
            };
        }
    });
    match &state.pmi.imported {
        Some(Err(reason)) => {
            crate::look::error(ui, format!("The imported file was not updated. {reason}"));
        }
        Some(Ok(done)) => {
            ui.label(egui::RichText::new(done).color(theme::muted()));
        }
        None => {}
    }
    ui.separator();
}

/// The first free view name: View 1, View 2 and on.
fn free_view_name(state: &AppState) -> String {
    let views = state.doc.saved_views();
    (1..).map(|n| format!("View {n}")).find(|name| views.iter().all(|view| view.name != *name)).unwrap_or_default()
}

/// The viewport's share of the pane: whether it draws the items, and the saved views.
/// A view keeps a camera and the items in view by name, under a name made up for it. An
/// item a view names that the part no longer has is listed under it and is never given
/// to another item.
fn views(ui: &mut egui::Ui, state: &mut AppState, rows: &[PmiRow]) {
    ui.horizontal(|ui| {
        crate::look::tick(ui, &mut state.pmi.overlay, "Show in viewport")
            .on_hover_text("Draw each item beside its face");
        if rows.iter().any(|row| !super::views::visible(state, &row.item.id))
            && ui.small_button("Show all items").on_hover_text("Bring every item back into view").clicked()
        {
            state.pmi.hidden.clear();
            state.pmi.active_view = None;
        }
    });
    let listed: Vec<String> = rows.iter().map(|row| row.item.id.clone()).collect();
    for view in state.doc.saved_views().to_vec() {
        ui.horizontal(|ui| {
            let shown = state.pmi.active_view.as_deref() == Some(view.name.as_str());
            if ui
                .selectable_label(shown, &view.name)
                .on_hover_text("Show this view: its camera and its items")
                .clicked()
            {
                state.pmi.error = super::views::show(state, &view.name).err();
            }
            if ui
                .small_button("Update view")
                .on_hover_text(format!("Save the viewport as {} again", view.name))
                .clicked()
            {
                state.pmi.error = super::views::save(state, &view.name, None).err();
            }
            if ui.small_button("Delete view").on_hover_text(format!("Remove {}", view.name)).clicked() {
                state.pmi.error = super::views::remove(state, &view.name).err();
            }
        });
        let missing = super::views::missing(&view, &listed);
        if !missing.is_empty() {
            ui.label(egui::RichText::new(format!("Not in the part: {}", missing.join(", "))).color(theme::muted()));
        }
    }
    ui.horizontal(|ui| {
        if ui.button("Save view").on_hover_text("Keep this camera and the items in view").clicked() {
            let name = free_view_name(state);
            state.pmi.error = super::views::save(state, &name, None).err();
        }
        if ui
            .button("Export 3D PDF")
            .on_hover_text("Write the part, its saved views and their callouts as an interactive 3D PDF")
            .clicked()
        {
            // The file is made before a place is asked for: a part that cannot be
            // written says why and asks for nothing.
            match state.doc.model().pdf3d() {
                Err(error) => state.pmi.error = Some(error),
                Ok(out) => {
                    let name = format!("{}.pdf", state.doc.name);
                    if let Some(path) = crate::platform::save_path("Export 3D PDF", "PDF", "pdf", &name) {
                        match crate::platform::write_file(&path, &out.bytes) {
                            Ok(()) => {
                                let views = out.views.len();
                                let callouts: usize = out.views.iter().map(|view| view.callouts.len()).sum();
                                state.note(
                                    format!(
                                        "3D PDF written: {views} views, {callouts} callouts, {} triangles",
                                        out.triangles
                                    ),
                                    crate::state::NoteKind::Answer,
                                );
                            }
                            Err(error) => state.pmi.error = Some(error),
                        }
                    }
                }
            }
        }
    });
}

/// How the selected face stands under the tolerances that name it, worked out again
/// when the part, its items or the selection change.
fn selected_face(state: &mut AppState) -> Option<(FaceId, FaceTolerance)> {
    let Some(Selection::Face(face)) = state.doc.selection else {
        state.pmi.face_status = None;
        return None;
    };
    let geometry = state.doc.geometry_digest();
    let pmi = state.doc.model().pmi();
    let pending = state.doc.proof_pending();
    let current = state
        .pmi
        .face_status
        .as_ref()
        .is_some_and(|kept| !kept.pending && kept.face == face && kept.geometry == geometry && &kept.pmi == pmi);
    if !current || pending {
        let status = state.doc.model().face_tolerance(face);
        state.pmi.face_status = Some(FaceStatus { geometry, pmi: pmi.clone(), face, pending, status });
    }
    state.pmi.face_status.as_ref().map(|kept| (kept.face, kept.status.clone()))
}

/// The selected face's standing when a tolerance names it: the worst of its controls,
/// then each control with its measured value and limits, or the reason it is not
/// determined.
fn face_status(ui: &mut egui::Ui, state: &mut AppState) {
    let Some((face, status)) = selected_face(state) else { return };
    let Some(outcome) = status.outcome else { return };
    let colour = |outcome: Outcome| match outcome {
        Outcome::InTolerance => theme::ok(),
        Outcome::OutOfTolerance => theme::error(),
        Outcome::NotDetermined => theme::warn(),
    };
    ui.label(egui::RichText::new(face_title(&state.doc, face)).color(theme::muted()));
    ui.label(egui::RichText::new(outcome.label()).family(theme::semibold()).color(colour(outcome)))
        .on_hover_text("The model against its design sizes, not a made part");
    for control in &status.controls {
        ui.label(egui::RichText::new(control.summary()).color(colour(control.outcome)));
        if let Some(reason) = &control.reason {
            ui.label(egui::RichText::new(reason).color(theme::muted()));
        }
    }
    ui.separator();
}

/// A folding section of the pane; true while it is open. The pane remembers each
/// section's state for the session, as the feature panel does.
fn section(ui: &mut egui::Ui, state: &mut AppState, title: &'static str, opens: bool) -> bool {
    let mut open = state.feature_panel.is_open("pmi", title, opens);
    crate::feature_panel::section_header(ui, title, &mut open, None);
    state.feature_panel.set_open("pmi", title, open);
    open
}

/// The pane: how the selected face stands, the form, the items, then the part's notes,
/// its views, the interview and the stack, each in a section that folds.
pub fn show(ui: &mut egui::Ui, state: &mut AppState) {
    if !state.pmi.open {
        return;
    }
    follow_selection(state);
    ui.spacing_mut().text_edit_width = ui.available_width();
    ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
    face_status(ui, state);
    let rows = rows(state);
    read_again(state, &rows);
    #[cfg(target_arch = "wasm32")]
    if let Some(listed) = &state.pmi.listed {
        crate::web::show_manufacturing_information(&listed.shown);
    }
    let adding = if state.pmi.replaces.is_some() { "Change item" } else { "Add item" };
    if section(ui, state, adding, true) {
        form(ui, state);
        ui.add_space(6.0);
    }
    if section(ui, state, "Items", true) {
        imported(ui, state);
        list(ui, state, &rows);
        if let Some(report) = &state.doc.pmi_import
            && !report.left_out.is_empty()
        {
            ui.add_space(4.0);
            ui.label(egui::RichText::new("Not read from the file").color(theme::muted()));
            for (name, reason) in &report.left_out {
                ui.label(format!("{name}: {reason}"));
            }
        }
        ui.add_space(6.0);
    }
    if section(ui, state, "Part notes", false) {
        notes(ui, state);
        ui.add_space(6.0);
    }
    if section(ui, state, "Views", false) {
        views(ui, state, &rows);
        ui.add_space(6.0);
    }
    if section(ui, state, "Interview", false) {
        interview(ui, state);
        ui.add_space(6.0);
    }
    if section(ui, state, "Stack", false) {
        stack(ui, state, &rows);
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};
    use soliddraft_assistant::{Caller, tools::call_checked};

    use super::*;
    use crate::app_tools::AppTools;

    fn tool(state: &mut AppState, name: &str, input: Value) -> Value {
        let caller = Caller::Mcp { client: "test".into() };
        let out = call_checked(&mut AppTools { state }, name, input, &caller);
        assert!(!out.is_error, "{name}: {}", out.content);
        serde_json::from_str(&out.content).unwrap()
    }

    /// A block 10 high with the form open for a flatness, and its top and bottom faces.
    fn block() -> (AppState, [FaceId; 2]) {
        let mut state = AppState::new(crate::startup::new_document());
        let square = json!({ "shape": "rectangle", "center": [0, 0, 0], "width": 40, "height": 40 });
        tool(&mut state, "sketch", json!({ "plane": "top", "shapes": [square] }));
        tool(&mut state, "extrude", json!({ "sketch": "Sketch1", "depth": 10, "flip": false }));
        state.pmi.open = true;
        flatness(&mut state);
        let at = |z: f32| {
            let flat = |f: &&crate::document::NamedFace| f.surface == SurfaceKind::Plane;
            state.doc.faces.iter().filter(flat).find(|f| (f.centroid.z - z).abs() < 1e-3).unwrap().id
        };
        let faces = [at(10.0), at(0.0)];
        (state, faces)
    }

    fn flatness(state: &mut AppState) {
        (state.pmi.kind, state.pmi.kind_chosen) = (Kind::Tolerance, true);
        state.pmi.characteristic = GdtCharacteristic::Flatness;
    }

    fn pick(state: &mut AppState, face: FaceId) {
        state.pmi.take_pick(&state.doc, face);
    }

    /// What a frame does for the picks.
    fn frame(state: &mut AppState) {
        crate::picks::follow(state);
        let rows = rows(state);
        read_again(state, &rows);
    }

    #[test]
    fn what_was_typed_stays_when_the_picks_go() {
        let (mut state, [top, _]) = block();
        let state = &mut state;
        frame(state);
        pick(state, top);
        state.pmi.value = "0.05".into();
        state.pmi.name = "Seat".into();
        frame(state);
        assert_eq!(state.pmi.picks, [top], "nothing happened to let go of it");

        // Another document and back.
        tool(state, "make_drawing", json!({ "template": "iso-a3" }));
        frame(state);
        state.drawing.active = false;
        frame(state);
        assert!(state.pmi.picks.is_empty());
        assert_eq!((state.pmi.value.as_str(), state.pmi.name.as_str()), ("0.05", "Seat"));

        // The assistant's change, taken back with its own Undo.
        let hole = json!({ "summary": "A hole", "commands": [
            { "op": "sketch", "plane": "top", "shapes": [{ "shape": "circle", "center": [0, 0, 0], "diameter": 6 }] },
            { "op": "cut", "sketch": "previous", "through_all": true, "depth": 1, "flip": true },
        ] });
        let id = tool(state, "propose", hole)["proposal_id"].as_str().unwrap().to_owned();
        state.apply_proposal(&id);
        frame(state);
        let top = state.doc.faces.iter().find(|f| (f.centroid.z - 10.0).abs() < 1e-3).unwrap().id;
        pick(state, top);
        frame(state);
        assert_eq!(state.pmi.picks, [top]);
        state.undo_proposal(&id);
        assert_eq!(state.doc.features.len(), 2, "{:?}", state.note.as_ref().map(|note| &note.text));
        frame(state);
        assert!(state.pmi.picks.is_empty());
        assert_eq!((state.pmi.value.as_str(), state.pmi.name.as_str()), ("0.05", "Seat"));
    }

    #[test]
    fn a_form_changing_an_item_follows_the_item_through_undo() {
        let (mut state, [top, bottom]) = block();
        let state = &mut state;
        let load = |state: &mut AppState| {
            let row = rows(state).swap_remove(0);
            state.pmi.load(&row);
            frame(state);
        };
        let shown = |state: &AppState| (state.pmi.picks.clone(), state.pmi.value.clone());
        pick(state, top);
        state.pmi.value = "0.05".into();
        put(&mut state.doc, &mut state.pmi);
        state.pmi.kind = Kind::Datum;
        pick(state, bottom);
        put(&mut state.doc, &mut state.pmi);
        assert_eq!(state.doc.model().pmi().items.len(), 2, "{:?}", state.pmi.error);

        // Undo of the datum: the face picked for the flatness goes, the value typed stays.
        load(state);
        pick(state, bottom);
        state.pmi.value = "0.2".into();
        frame(state);
        assert_eq!(shown(state), (vec![top, bottom], "0.2".into()));
        state.doc.undo().unwrap();
        frame(state);
        assert_eq!(shown(state), (vec![top], "0.2".into()));
        put(&mut state.doc, &mut state.pmi);
        assert_eq!(rows(state)[0].callout(), "Flatness 0.2");

        // Undo of that change: the form says what the item is again.
        load(state);
        state.pmi.value = "0.3".into();
        state.doc.undo().unwrap();
        frame(state);
        assert_eq!(shown(state), (vec![top], "0.05".into()));
        // Undo of the item: there is nothing left to change.
        state.doc.undo().unwrap();
        frame(state);
        assert_eq!(state.pmi.replaces, None);
        assert_eq!(shown(state), (Vec::new(), String::new()));
    }
}

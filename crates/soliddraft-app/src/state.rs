//! Shared application state and the action queue panels write into. Panels
//! never mutate the document directly; they push an `AppAction` and the app
//! applies the queue once per frame, so every change goes through one place.

pub use crate::chat::{ChatMessage, ChatState, Role};
use crate::document::{
    ChamferParams, Command, CutParams, DisplayMesh, Document, DraftParams, EntityInfo, ExtrudeParams, FeatureId,
    FeatureStatus, FilletParams, HoleParams, Preview, Selection, SketchPlane,
};
use crate::document::{EdgeRef, EntityRef};
use crate::drag::{Dimension, DragPreview, Finish};
use crate::sketch::{
    ConstraintId, EntityId, EntityKind, P2, PointRef, Sketch,
    tools::{ChamferSize, OffsetOptions, Operation, TrimOptions},
};
use crate::viewport::ViewportState;
use crate::viewport::camera::StandardView;
use crate::viewport::look::Preset;
use crate::viewport::render::DisplayMode;
use glam::Vec3;
use soliddraft_kernel_api::Plane;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use web_time::Instant;

// A drawing action can carry a placed view; actions are made one at a time by a click.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq)]
pub enum AppAction {
    Command(Command),
    /// A step of the Values tab.
    Values(crate::values_tab::ValuesAction),
    /// Link or edit shared sketch dimensions.
    SketchValues(crate::sketch_values::Action),
    Undo,
    Redo,
    /// Joins the undo steps taken since the stack was this deep into one, as a dimension's
    /// placing and its first value are.
    JoinUndo(usize),
    /// Returns a part still building to its last accepted revision.
    CancelBuild,
    /// Starts a sketch on the selected plane or face, or asks for one.
    StartSketch,
    StartSketchOn(SketchPlane),
    /// A new sketch on the selected flat face with the face's edges projected into it, or,
    /// for another pick, a plane to choose and then Convert entities.
    UseInSketch,
    /// Makes the selected projected curves ordinary sketch geometry.
    UnlinkSketchCurves,
    /// Asks for a plane or planar face for a new sketch, then starts the feature on it.
    NewSketchFor(ProfileFeature),
    /// Opens the sketch feature for editing.
    EditSketch(FeatureId),
    /// Closes the sketch and returns to the part without starting a feature.
    ExitSketch,
    Profile(crate::app::ProfileAction),
    Body(crate::app::BodyAction),
    Hole(crate::app::HoleAction),
    Editor(crate::app::EditorAction),
    ShowMaterial,
    ShowBodyMaterial,
    ShowMaterialLibrary,
    ShowBodyAppearance,
    ShowPartAppearance,
    /// Opens the window that exports a picture, a turntable or a video.
    ExportRender,
    /// Shows the selected face's colour and transparency, or the part's when no face
    /// is selected.
    ShowAppearance,
    SketchTool(Tool),
    /// Escape in a sketch: drops the tool, or clears the selection. It never closes the
    /// sketch.
    SketchEscape,
    /// Completes the spline currently being placed.
    FinishSpline,
    /// Opens or closes the sketch relation list.
    SketchRelations(bool),
    /// Apply a relation offered by the sketch selection's existing relation list.
    SketchRelationSet(Vec<crate::sketch::ConstraintKind>),
    /// Show closed-region fills in the active sketch.
    SketchShading(bool),
    /// Show and pick dimension annotations in the active sketch.
    SketchDimensions(bool),
    /// Round new placements to the viewport grid when no geometry snap applies.
    SketchGridSnap(bool),
    /// Open or close a read-only report of sketch profile warnings.
    SketchDiagnostics(bool),
    /// Open the same inspector with intended extrusion checks enabled.
    CheckSketchFeature,
    /// Focus the current, still-valid diagnostic locations.
    LocateSketchDiagnostic,
    /// Toggles construction on the sketch selection.
    ToggleConstruction,
    /// Deletes the sketch selection, or the selected feature.
    DeleteSelection,
    /// Selects everything drawn in the open sketch.
    SketchSelectAll,
    /// Opens or closes the flat pattern view of the sheet metal part.
    Flatten,
    RenameSelected,
    Select(Option<Selection>),
    /// Computes mass properties only after the user requests them.
    MeasureMassProperties,
    MeasureEntity,
    /// Shows the Manufacturing information pane in the side column.
    ShowManufacturingInformation,
    /// Writes the part's STEP file with its manufacturing information and a drawing of
    /// it as PDF and DXF, side by side.
    ManufacturingPackage,
    /// Measures how precise the part or the assembly on screen is, or closes what it said.
    Precision,
    DraftCheck,
    ToggleSection,
    SetView(StandardView),
    /// Look straight at the active sketch plane, or the selected flat face or plane.
    NormalTo,
    ZoomFit,
    SetDisplay(DisplayMode),
    SetCurrentView(crate::graphics::CurrentView),
    /// Switches the render look (Fast, Studio, Realistic).
    SetPreset(Preset),
    SetScene(crate::viewport::scenes::Scene),
    SetBodyVisible(bool),
    /// Shows only the active body, or every body again when only it shows.
    IsolateBody,
    /// Shows or hides a plane or a sketch, as its eye in the tree does.
    SetShown(crate::document::ViewItem, bool),
    ShowAllBodies,
    SetReferenceDisplay(crate::settings::ReferenceDisplay),
    /// Switches the interface between light and dark, and saves the choice.
    SetTheme(crate::theme::Mode),
    ToggleProjection,
    /// Opens the browser page's feedback form.
    GiveFeedback,
    PreviewProposal(String),
    ApplyProposal(String),
    DiscardProposal(String),
    UndoProposal(String),
    /// Opens the assistant session and puts the keyboard on its prompt.
    FocusChat,
    /// Opens the assistant session, or closes it when it is open.
    ToggleSession,
    SendChat,
    StopChat,
    /// Sends a ready-made question to the assistant.
    Ask(String),
    ToggleAutoApply,
    /// Opens Preferences, AI: the services connected, the one in use, and the agents.
    ShowProviderSettings,
    /// Opens the File locations page, on one kind of reference file or the first.
    ShowFileLocations(Option<soliddraft_document::LocationKind>),
    NewPart,
    /// Asks for a script file and runs it on the part.
    RunScript,
    /// Shows the script the part keeps, or hides it.
    PartScript,
    /// Opens the form that places a standard part.
    StandardPart,
    /// Writes the part as a script and keeps it.
    SaveAsScript,
    /// Makes a drawing of the open part, or asks for a part file first when the part has
    /// no body.
    NewDrawing,
    /// `None` asks with a file dialog.
    Open(Option<PathBuf>),
    /// Opens the part a drawing shows, leaving the drawing in front.
    LoadModel(PathBuf),
    /// Opens a document file from its bytes, such as one the browser keeps.
    OpenBytes {
        name: String,
        bytes: Vec<u8>,
    },
    /// Shows the start page.
    ShowStartPage,
    ImportStep(Option<PathBuf>),
    ImportIges(Option<PathBuf>),
    /// Review a closed STL or OBJ mesh as an exact solid.
    ImportMesh(Option<PathBuf>),
    ImportScan(Option<PathBuf>),
    FitScan,
    ShowScan,
    /// Opens the Import report window.
    ShowImportReport,
    /// Review a replacement source for an imported feature.
    ReplaceImport {
        feature: FeatureId,
        path: Option<PathBuf>,
    },
    /// Works out the body of an import exactly.
    MakeExact(FeatureId),
    /// Imports an OpenUSD, glTF, URDF, OBJ or STL file as an assembly of mesh bodies and
    /// opens it. `None` asks for the file and where to write the assembly.
    ImportScene(Option<PathBuf>),
    Save,
    SaveAs(Option<PathBuf>),
    /// Exports the part's body. `None` asks with a file dialog.
    Export {
        format: soliddraft_exchange::Format,
        path: Option<PathBuf>,
    },
    /// Exports a sheet metal part's flat pattern as DXF. `None` asks with a file dialog.
    ExportFlatDxf {
        path: Option<PathBuf>,
    },
    ClearRecent,
    ResetLayout,
    /// Show or hide the side area.
    TogglePanel(crate::panels::Side),
    ShowPreferences,
    /// Preferences, on the page that says what the mouse buttons do.
    ShowMouseButtons,
    ShowShortcuts,
    /// Opens the command palette, or closes it when it is open.
    TogglePalette,
    ToggleShortcutMenu,
    ShowAbout,
    /// Opens the Recover documents window.
    ShowRecovery,
    /// Opens the document in a recovery copy in a tab of its own.
    RestoreRecovery(PathBuf),
    /// Deletes a recovery copy the user does not want.
    DiscardRecovery(PathBuf),
    /// Saves a path-redacted journal for a crash report.
    ExportCrashJournal(PathBuf),
    Quit,
    /// Everything the drawing tab does.
    Drawing(crate::drawing::DrawingAction),
    /// Brings what is shown up to date with the documents it is made from.
    BringUpToDate(crate::behind::Shown),
    /// [`AppAction::BringUpToDate`] without anyone asking for it: files written before stay as
    /// they are.
    UpdateByItself(crate::behind::Shown),
    /// Writes the files Update left alone, as they were changed since they were written.
    WriteOver(crate::behind::Shown),
    /// Shows the tab of this open document.
    ShowTab(soliddraft_document::DocumentId),
    /// Closes the tab of this open document, after a question when that would lose something.
    CloseTab(soliddraft_document::DocumentId),
    /// Opens a new part in a tab of its own.
    NewPartTab,
    /// Shows the part that was read while an open form held work, now that it may take its place.
    ShowOpened,
    /// Answers the question about the open form.
    Leave(crate::leaving::Answer),
    /// Makes this part, or this open copy of one, the active one without leaving what the window
    /// shows.
    BringPartForward(soliddraft_document::DocumentId),
    /// Saves this open document, which is taken in hand for it.
    SaveTab(soliddraft_document::DocumentId),
    /// Opens the sub-assembly that holds a changed part, for its own update.
    OpenSubassembly(crate::behind::Shown, soliddraft_assembly::OccurrencePath),
    /// Undoes the update a banner tells of.
    UndoUpdate(crate::behind::Shown),
    /// Closes the banner's message over what is shown.
    CloseNotice(crate::behind::Shown),
    /// Everything the assembly tab does.
    Assembly(crate::assembly::AssemblyAction),
    OpenComponentPart(soliddraft_assembly::OccurrencePath),
    /// A step of a drag of a feature's dimension.
    DragDimension(DragStep),
    /// Opens a dimension the selected body shows for editing.
    EditDimension(crate::viewport::dimensions::DimensionTarget),
    /// Shows dimensions in the viewport and types a value at one of them.
    Dimension(crate::dimension_edit::DimensionAction),
}

/// The steps of a drag of a feature's dimension, in the order a drag makes them.
#[derive(Clone, Debug, PartialEq)]
pub enum DragStep {
    Start {
        feature: FeatureId,
        dimension: Dimension,
    },
    Move(f64),
    /// The pointer let go: the final value is applied.
    Finish,
    /// Escape: nothing is applied.
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RibbonTab {
    Solid,
    Sketch,
    Assembly,
    Inspect,
    View,
}

impl RibbonTab {
    pub const ALL: [RibbonTab; 5] =
        [RibbonTab::Solid, RibbonTab::Sketch, RibbonTab::Assembly, RibbonTab::Inspect, RibbonTab::View];

    pub fn label(&self) -> &'static str {
        match self {
            RibbonTab::Solid => "Solid",
            RibbonTab::Sketch => "Sketch",
            RibbonTab::Assembly => "Assembly",
            RibbonTab::Inspect => "Inspect",
            RibbonTab::View => "View",
        }
    }

    /// The tab's name in code and tests, which stays when its label changes.
    pub fn id(&self) -> &'static str {
        match self {
            RibbonTab::Solid => "solid",
            RibbonTab::Sketch => "sketch",
            RibbonTab::Assembly => "assembly",
            RibbonTab::Inspect => "inspect",
            RibbonTab::View => "view",
        }
    }
}

/// An open sketch as it was when a feature closed it.
pub struct LeftSketch {
    pub session: SketchSession,
    pub camera: crate::viewport::camera::Camera,
}

/// The PropertyManager while a feature is being created or edited.
pub struct FeatureEditor {
    pub target: Option<FeatureId>,
    pub params: EditorParams,
    /// The sketch tool to arm after this plane picker completes. Closing it drops the tool.
    pub pending_sketch_tool: Option<Tool>,
    /// The feature this plane picker's new sketch is for. It starts when the sketch closes.
    pub then_feature: Option<ProfileFeature>,
    /// The open sketch this feature closed to start on it. Cancel opens it again.
    pub left_sketch: Option<LeftSketch>,
    pub preview: Preview,
    pub error: Option<String>,
    /// The document's rollback before the editor rolled the display back to the
    /// feature being edited.
    pub saved_rollback: Option<usize>,
    /// The picks and typed sizes a Fillet or Chamfer panel refused.
    pub feedback: crate::fillet_collect::Feedback,
    /// A Fillet or Chamfer panel's picked edges on the body it rounds, sampled for the
    /// viewport to mark.
    pub marks: Vec<Vec<glam::Vec3>>,
    /// The picks and the body `marks` were sampled for.
    marked: (Vec<EdgeRef>, Option<soliddraft_kernel_api::BodyId>),
    last: Option<EditorParams>,
    /// Why OK was refused, with the values it was refused for. It shows until a value
    /// changes.
    refused: Option<(EditorParams, String)>,
    /// A revolve's Merge result: join the body it grows from. Off starts a new body. An
    /// extrusion keeps its own in its parameters.
    pub merge: bool,
    /// The viewport shows the feature's preview. The panel's eye turns it off to see
    /// the part as it is.
    pub show_preview: bool,
    /// The number being typed cannot be read yet.
    pub(crate) unread: bool,
    /// The extrusion or cut the preview built, kept for OK.
    prepared: Option<PreparedForm>,
    /// What the form said, and its Merge result, before the user did anything in it. None in a
    /// form that was opened again with work already in it.
    pub(crate) opened: Option<(EditorParams, bool)>,
    /// The command that opened the form may still fill it in, such as with what was selected.
    pub(crate) opening: bool,
    /// The user gave its work up for the command that runs now.
    pub(crate) given_up: bool,
    /// How many changes autosave has seen, and the form at the last of them.
    pub(crate) changes: u64,
    counted: Option<EditorParams>,
    /// A hole's positions that do not start on its face, by index, as the last preview found.
    pub off_face: Vec<usize>,
}

/// An extrusion or cut form's OK as one edit: the command that adds its feature or edits
/// `target`. The form's preview and its OK both take it from here. Other forms have none.
pub(crate) fn extrusion_command(target: Option<FeatureId>, params: &EditorParams) -> Option<crate::document::Command> {
    use crate::document::Command;
    Some(match (target, params.clone()) {
        (Some(id), EditorParams::Extrude(params)) => Command::EditExtrude { id, params },
        (None, EditorParams::Extrude(params)) => Command::AddExtrude { params, via_assistant: false },
        (Some(id), EditorParams::Cut(params)) => Command::EditCut { id, params },
        (None, EditorParams::Cut(params)) => Command::AddCut { params },
        _ => return None,
    })
}

/// An extrusion or cut as its form's preview built it, in a fork of the part. OK reuses
/// those builds only while the part, its rollback and the form's edit are as they were.
pub(crate) struct PreparedForm {
    revision: u64,
    rollback: Option<usize>,
    command: crate::document::Command,
    fork: soliddraft_model::Document,
}

impl PreparedForm {
    /// Lets `doc` reuse the prepared builds when OK applies the same edit.
    pub(crate) fn offer(self, doc: &mut Document, command: &crate::document::Command) {
        if self.command == *command {
            doc.reuse_builds_from(&self.fork);
        }
    }
}

/// A feature built from one sketch. Starting one with no sketch selected asks for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ProfileFeature {
    Extrude,
    Cut,
    Revolve,
    Sweep,
    Wrap,
    BaseFlange,
}

impl ProfileFeature {
    /// The feature's panel title, the same before and after its sketch is chosen.
    pub fn title(self) -> &'static str {
        match self {
            ProfileFeature::Extrude => "Boss-Extrude",
            ProfileFeature::Cut => "Cut-Extrude",
            ProfileFeature::Revolve => "Revolve",
            ProfileFeature::Sweep => "Sweep",
            ProfileFeature::Wrap => "Wrap",
            ProfileFeature::BaseFlange => "Base flange",
        }
    }

    /// The action that starts the feature from the selected sketch.
    pub fn start(self) -> AppAction {
        match self {
            ProfileFeature::Extrude => AppAction::Profile(crate::app::ProfileAction::Extrude),
            ProfileFeature::Cut => AppAction::Profile(crate::app::ProfileAction::Cut),
            ProfileFeature::Revolve => AppAction::Profile(crate::app::ProfileAction::Revolve),
            ProfileFeature::Sweep => AppAction::Profile(crate::app::ProfileAction::Sweep),
            ProfileFeature::Wrap => AppAction::Profile(crate::app::ProfileAction::Wrap),
            ProfileFeature::BaseFlange => AppAction::Profile(crate::app::ProfileAction::BaseFlange),
        }
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum EditorParams {
    Extrude(ExtrudeParams),
    Revolve(soliddraft_model::RevolveFeature),
    Sweep(soliddraft_model::SweepFeature),
    /// Ordered profiles and the loft side shape.
    Loft(soliddraft_model::LoftFeature),
    Cut(CutParams),
    Fillet(FilletParams),
    Chamfer(ChamferParams),
    Hole(Box<HoleParams>),
    /// A thread on a shaft, before and after its edge is picked.
    Thread(crate::shaft_thread::ThreadForm),
    Slot(soliddraft_model::slot::SlotFeature),
    Pattern(soliddraft_model::PatternFeature),
    Mirror(soliddraft_model::MirrorFeature),
    ReferencePlane(soliddraft_model::SketchPlane),
    Parting(soliddraft_model::plastic::PartingFeature),
    Plastic(Box<crate::plastic::form::PlasticForm>),
    Draft(Box<DraftParams>),
    DirectFace(soliddraft_model::DirectFaceFeature),
    Shell(soliddraft_model::ShellFeature),
    Shape(soliddraft_model::ShapeEdit),
    Offset(soliddraft_model::OffsetFeature),
    Thicken(soliddraft_model::ThickenFeature),
    Wrap(soliddraft_model::WrapFeature),
    BaseFlange(soliddraft_model::sheet_metal::BaseFlangeFeature),
    EdgeFlange(crate::sheet_metal::form::EdgeFlangeForm),
    Lattice(soliddraft_model::LatticeFeature),
    Gyroid(soliddraft_model::GyroidFeature),
    /// A freeform shape, pulled in the view.
    Form(Box<crate::form::FormEditor>),
    /// Picking a plane or planar face for a new sketch.
    PickPlane,
    /// A feature started with no sketch selected, asking for its sketch: an existing one,
    /// or a plane or planar face to draw a new one on.
    PickSketch(ProfileFeature),
    /// Choosing replacements for a feature's missing references.
    Repair {
        items: Vec<crate::document::RepairItem>,
        chosen: Vec<Option<EntityRef>>,
        active: usize,
    },
}

impl EditorParams {
    /// Whether both would make the same feature. What is picked in a freeform shape and how it
    /// is looked at makes no difference to it.
    fn same_work(&self, other: &EditorParams) -> bool {
        match (self, other) {
            (EditorParams::Form(a), EditorParams::Form(b)) => a.cage() == b.cage(),
            _ => self == other,
        }
    }
}

impl FeatureEditor {
    pub fn new(target: Option<FeatureId>, params: EditorParams, saved_rollback: Option<usize>) -> Self {
        let opened = Some((params.clone(), true));
        Self {
            target,
            params,
            pending_sketch_tool: None,
            then_feature: None,
            left_sketch: None,
            preview: Preview::default(),
            error: None,
            saved_rollback,
            feedback: Default::default(),
            marks: Vec::new(),
            marked: (Vec::new(), None),
            last: None,
            refused: None,
            merge: true,
            show_preview: true,
            unread: false,
            prepared: None,
            opened,
            opening: true,
            given_up: false,
            changes: 0,
            counted: None,
            off_face: Vec::new(),
        }
    }

    /// Whether the user has done something in the form that no document has yet. A form that
    /// only asks for a plane or a sketch holds nothing.
    pub fn holds_work(&self) -> bool {
        if self.given_up || self.opening || matches!(self.params, EditorParams::PickPlane | EditorParams::PickSketch(_))
        {
            return false;
        }
        let same = |(params, merge): &(EditorParams, bool)| *merge == self.merge && params.same_work(&self.params);
        !self.opened.as_ref().is_some_and(same)
    }

    /// The command that opened the form is done: what the form says now is where the user
    /// starts from.
    pub(crate) fn settle(&mut self) {
        if std::mem::take(&mut self.opening) {
            self.opened = Some((self.params.clone(), self.merge));
        }
    }

    /// Counts a change since the last look, for autosave.
    pub(crate) fn count_change(&mut self) {
        if self.holds_work() && !self.counted.as_ref().is_some_and(|last| last.same_work(&self.params)) {
            self.counted = Some(self.params.clone());
            self.changes += 1;
        }
    }

    /// Why a number in the form is not one it can be finished with. OK waits until it is put
    /// right: it cannot apply the last good one in its place.
    pub(crate) fn unmet(&self) -> Option<&str> {
        let EditorParams::Form(form) = &self.params else { return None };
        form.unmet()
    }

    /// The build the preview prepared, while the part and its rollback are as they were
    /// when the preview built it.
    pub(crate) fn take_prepared(&mut self, doc: &Document) -> Option<PreparedForm> {
        self.prepared.take().filter(|p| p.revision == doc.revision() && p.rollback == doc.rollback)
    }

    /// Keeps the form open after OK was refused, saying why.
    pub fn refuse(&mut self, why: String) {
        self.refused = Some((self.params.clone(), why));
    }

    /// Why OK was refused for the values in the form now.
    pub fn refusal(&self) -> Option<&str> {
        self.refused.as_ref().filter(|(params, _)| *params == self.params).map(|(_, why)| why.as_str())
    }

    pub(crate) fn suggested_fillet_radius(&self) -> Option<f64> {
        let EditorParams::Fillet(params) = &self.params else { return None };
        if self.feedback.pick.is_some() {
            return None;
        }
        let reason =
            self.refusal().or_else(|| self.error.as_deref().filter(|_| self.last.as_ref() == Some(&self.params)))?;
        crate::geometry_message::suggested_fillet_radius(reason, params.radius)
    }

    pub fn title(&self) -> String {
        let edit = if self.target.is_some() { "Edit " } else { "" };
        match &self.params {
            EditorParams::Extrude(_) => format!("{edit}Boss-Extrude"),
            EditorParams::Revolve(_) => format!("{edit}Revolve"),
            EditorParams::Sweep(_) => format!("{edit}Sweep"),
            EditorParams::Loft(_) => format!("{edit}Loft"),
            EditorParams::Cut(_) => format!("{edit}Cut-Extrude"),
            EditorParams::Fillet(_) => format!("{edit}Fillet"),
            EditorParams::Chamfer(_) => format!("{edit}Chamfer"),
            EditorParams::Hole(_) => format!("{edit}Hole"),
            EditorParams::Thread(_) => format!("{edit}Thread"),
            EditorParams::Slot(_) => format!("{edit}Slot"),
            EditorParams::Pattern(p) => match p.layout {
                soliddraft_model::PatternSpec::Linear { .. } => format!("{edit}Linear Pattern"),
                soliddraft_model::PatternSpec::Circular { .. } => format!("{edit}Circular Pattern"),
            },
            EditorParams::Mirror(_) => format!("{edit}Mirror"),
            EditorParams::ReferencePlane(_) => format!("{edit}Reference Plane"),
            EditorParams::Parting(_) => format!("{edit}Parting plane"),
            EditorParams::Plastic(form) => format!("{edit}{}", form.part.kind().title()),
            EditorParams::Draft(_) => format!("{edit}Draft"),
            EditorParams::DirectFace(d) => format!("{edit}{}", d.edit.name()),
            EditorParams::Shell(_) => format!("{edit}Shell"),
            EditorParams::Shape(shape) => format!("{edit}{}", shape.label()),
            EditorParams::Offset(_) => format!("{edit}Offset"),
            EditorParams::Thicken(_) => format!("{edit}Thicken"),
            EditorParams::Wrap(_) => format!("{edit}Wrap"),
            EditorParams::BaseFlange(_) => format!("{edit}Base flange"),
            EditorParams::EdgeFlange(_) => format!("{edit}Edge flange"),
            EditorParams::Lattice(_) => format!("{edit}Lattice"),
            EditorParams::Gyroid(_) => format!("{edit}Gyroid"),
            EditorParams::Form(_) => format!("{edit}Freeform"),
            EditorParams::PickPlane => "Sketch".to_owned(),
            EditorParams::PickSketch(feature) => feature.title().to_owned(),
            EditorParams::Repair { .. } => "Repair references".to_owned(),
        }
    }

    /// Whether the form takes a plane: the origin planes and reference planes it could take
    /// then show and can be picked, and otherwise none can.
    pub fn takes_planes(&self) -> bool {
        use crate::document::{RefKind, StartKind};
        match &self.params {
            EditorParams::ReferencePlane(_)
            | EditorParams::Parting(_)
            | EditorParams::Mirror(_)
            | EditorParams::Slot(_)
            | EditorParams::PickPlane
            | EditorParams::PickSketch(_) => true,
            EditorParams::DirectFace(d) => {
                matches!(d.edit, soliddraft_model::DirectFaceOperation::Replace { .. })
            }
            EditorParams::Extrude(p) => matches!(p.choices.from, StartKind::Surface(None)),
            EditorParams::Cut(p) => matches!(p.choices.from, StartKind::Surface(None)),
            EditorParams::Repair { items, active, .. } => {
                items.get(*active).is_some_and(|item| item.kind == RefKind::Plane)
            }
            EditorParams::Revolve(_)
            | EditorParams::Sweep(_)
            | EditorParams::Loft(_)
            | EditorParams::Fillet(_)
            | EditorParams::Chamfer(_)
            | EditorParams::Hole(_)
            | EditorParams::Thread(_)
            | EditorParams::Pattern(_)
            | EditorParams::Plastic(_)
            | EditorParams::Draft(_)
            | EditorParams::Shell(_)
            | EditorParams::Shape(_)
            | EditorParams::Offset(_)
            | EditorParams::Thicken(_)
            | EditorParams::Wrap(_)
            | EditorParams::BaseFlange(_)
            | EditorParams::EdgeFlange(_)
            | EditorParams::Form(_)
            | EditorParams::Lattice(_)
            | EditorParams::Gyroid(_) => false,
        }
    }

    /// Whether the form takes one of the origin axes.
    pub fn takes_axes(&self) -> bool {
        matches!(self.params, EditorParams::Revolve(_) | EditorParams::Pattern(_) | EditorParams::Draft(_))
    }

    /// What of the part a click can take while the form is open: only the kind it asks for,
    /// where it asks for one kind, so a click beside an edge does not take a face instead.
    pub fn model_picks(&self) -> crate::viewport::PickFilter {
        use crate::viewport::PickFilter;
        let faces = PickFilter { faces: true, edges: false, bodies: false };
        let edges = PickFilter { faces: false, edges: true, bodies: false };
        match self.params {
            EditorParams::EdgeFlange(_) | EditorParams::Thread(_) => edges,
            EditorParams::Shell(_)
            | EditorParams::Thicken(_)
            | EditorParams::Wrap(_)
            | EditorParams::Plastic(_)
            | EditorParams::DirectFace(_)
            | EditorParams::Lattice(_)
            | EditorParams::Gyroid(_)
            | EditorParams::Mirror(_)
            | EditorParams::Slot(_)
            | EditorParams::ReferencePlane(_)
            | EditorParams::Parting(_)
            | EditorParams::PickPlane => faces,
            _ => PickFilter::default(),
        }
    }

    /// The feature to start once the sketch this picker leads to closes.
    pub fn feature_after_sketch(&self) -> Option<ProfileFeature> {
        match self.params {
            EditorParams::PickSketch(feature) => Some(feature),
            _ => self.then_feature,
        }
    }

    /// Edge references the editor collects from viewport clicks.
    pub fn edges_mut(&mut self) -> Option<&mut Vec<EdgeRef>> {
        match &mut self.params {
            EditorParams::Fillet(f) => Some(&mut f.edges),
            EditorParams::Chamfer(c) => Some(&mut c.edges),
            _ => None,
        }
    }

    pub fn edges(&self) -> &[EdgeRef] {
        match &self.params {
            EditorParams::Fillet(f) => &f.edges,
            EditorParams::Chamfer(c) => &c.edges,
            EditorParams::EdgeFlange(f) => f.edge.as_slice(),
            EditorParams::Thread(t) => t.edge.as_slice(),
            _ => &[],
        }
    }

    /// Regenerates the preview when the parameters changed. A number that cannot be read shows
    /// no preview, so no picture stands for a value that was not accepted.
    pub fn refresh(&mut self, doc: &Document) {
        let before = match self.target.and_then(|id| doc.index_of(id)) {
            Some(i) => doc.body_before(i),
            None => doc.display_body(),
        };
        if self.marked.1 != before && self.last.is_some() && matches!(self.params, EditorParams::Fillet(_)) {
            self.last = None;
            self.refused = None;
        }
        if self.marked.0 != self.edges() || self.marked.1 != before {
            self.marked = (self.edges().to_vec(), before);
            self.marks = doc.edge_paths(&self.marked.0, before);
        }
        if self.unread {
            self.preview = Preview::default();
            self.error = None;
            self.last = None;
            return;
        }
        // A freeform shape draws itself, on every frame of a pull.
        if matches!(self.params, EditorParams::Form(_)) || self.last.as_ref() == Some(&self.params) {
            return;
        }
        self.last = Some(self.params.clone());
        self.off_face = match &self.params {
            EditorParams::Hole(h) => h.positions_off_face(doc),
            _ => Vec::new(),
        };
        // A fillet or chamfer starts with no edges. The form's field asks for them; a
        // red refusal before the first click would blame the user for nothing.
        if self.edges().is_empty() && matches!(self.params, EditorParams::Fillet(_) | EditorParams::Chamfer(_)) {
            self.preview = Preview::default();
            self.error = None;
            return;
        }
        use crate::document::{Command, FeatureKind};
        let target = self.target;
        let built = |kind: FeatureKind| {
            let command = match target {
                Some(id) => Command::EditFeature { id, kind },
                None => Command::AddFeature(kind),
            };
            doc.preview_built(command, target)
        };
        // With its Draft option, From, Direction 2, a thin wall or chosen contours an
        // extrusion or cut previews as built, so the picture is the kernel's own answer.
        let as_built = match &self.params {
            EditorParams::Extrude(p) => p.draft.is_some() || !p.choices.is_default(),
            EditorParams::Cut(p) => p.draft.is_some() || !p.choices.is_default(),
            _ => false,
        };
        self.prepared = None;
        let prepared = as_built.then(|| extrusion_command(target, &self.params)).flatten();
        let result = if let Some(command) = prepared {
            let (revision, rollback) = (doc.revision(), doc.rollback);
            doc.prepare_built(command.clone(), target).map(|(mut built, fork)| {
                built.guides.arrow = doc.extrusion_arrow(&self.params, &built);
                self.prepared = Some(PreparedForm { revision, rollback, command, fork });
                built
            })
        } else {
            match &self.params {
                EditorParams::Extrude(p) => doc.preview_extrude(p),
                EditorParams::Revolve(r) => doc.preview_revolve(r),
                EditorParams::Sweep(s) => doc.preview_sweep(s),
                EditorParams::Loft(l) => doc.preview_loft(l, self.target),
                EditorParams::Cut(p) => doc.preview_cut(p, before),
                EditorParams::Fillet(f) => doc.preview_rounding(&f.blend(), false, before),
                EditorParams::Chamfer(c) => doc.preview_rounding(&c.blend(), true, before),
                EditorParams::Shell(s) => doc.preview_shell(s, before),
                // A face to fill previews once it is picked.
                EditorParams::Shape(soliddraft_kernel_api::ShapeEdit::FillFace { face: None }) => {
                    Ok(Preview::default())
                }
                // A filled path is a body of its own: the part stays and the sheet shows beside it.
                EditorParams::Shape(edit @ soliddraft_kernel_api::ShapeEdit::Fill { .. }) => {
                    built(FeatureKind::Shape(edit.clone())).map(|mut preview| {
                        preview.tool = preview.result.take();
                        preview
                    })
                }
                EditorParams::Shape(edit) => built(FeatureKind::Shape(edit.clone())),
                EditorParams::Offset(s) => doc.preview_offset(s, before),
                EditorParams::Thicken(s) => doc.preview_thicken(s, before),
                EditorParams::Wrap(w) if w.face.is_some() => built(FeatureKind::Wrap(w.clone())),
                EditorParams::BaseFlange(b) => built(FeatureKind::BaseFlange(b.clone())),
                // A flange previews once its edge is picked.
                EditorParams::EdgeFlange(e) => {
                    e.feature().map_or_else(|| Ok(Preview::default()), |f| built(FeatureKind::EdgeFlange(f)))
                }
                // A thread mark leaves the part as it is: its refusal is what the form shows.
                EditorParams::Thread(t) => {
                    t.feature().map_or_else(|| Ok(Preview::default()), |t| built(FeatureKind::Thread(t)))
                }
                // These preview as built, in a fork of the part.
                EditorParams::Draft(d) if !d.faces.is_empty() => built(FeatureKind::Draft(d.to_model())),
                EditorParams::DirectFace(d)
                    if d.face.is_some()
                        && !matches!(
                            d.edit,
                            soliddraft_model::DirectFaceOperation::Replace { support: None, plane: None }
                        ) =>
                {
                    built(FeatureKind::DirectFace(d.clone()))
                }
                EditorParams::Pattern(p) => built(FeatureKind::Pattern(p.clone())),
                EditorParams::Mirror(m) => built(FeatureKind::Mirror(m.clone())),
                EditorParams::Slot(s) => built(FeatureKind::Slot(s.clone())),
                // One previews once its start is picked.
                EditorParams::Plastic(form) => form.feature().map_or_else(|| Ok(Preview::default()), built),
                EditorParams::Hole(h) if h.face.is_some() => {
                    h.to_preview_model().and_then(|h| built(FeatureKind::Hole(h)))
                }
                // These preview once applied. A hole without its face shows a ghost at the
                // pointer instead.
                EditorParams::Lattice(_)
                | EditorParams::Gyroid(_)
                | EditorParams::Form(_)
                | EditorParams::Wrap(_)
                | EditorParams::Hole(_)
                | EditorParams::ReferencePlane(_)
                | EditorParams::Parting(_)
                | EditorParams::Draft(_)
                | EditorParams::DirectFace(_)
                | EditorParams::PickPlane
                | EditorParams::PickSketch(_)
                | EditorParams::Repair { .. } => Ok(Preview::default()),
            }
        };
        match result {
            Ok(p) => {
                self.preview = p;
                self.error = None;
            }
            Err(e) => {
                self.preview = Preview::default();
                self.error = Some(e);
            }
        }
    }
}

/// The sketch tools.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Select,
    Line,
    /// A construction line, independent of the session's ordinary drawing mode.
    Centreline,
    Rectangle,
    /// Axis-aligned rectangle from a centre and corner.
    CentreRectangle,
    /// Rotated rectangle from an edge and perpendicular height.
    ThreePointCornerRectangle,
    /// Rotated rectangle from a centre, side midpoint and corner.
    ThreePointCentreRectangle,
    /// Three consecutive corners, retaining opposite parallel sides.
    Parallelogram,
    Circle,
    PerimeterCircle,
    Ellipse,
    PartialEllipse,
    FitSpline,
    ControlSpline,
    Text,
    Arc,
    ThreePointArc,
    TangentArc,
    Slot,
    CentrepointSlot,
    ThreePointArcSlot,
    CentrepointArcSlot,
    Point,
    Dimension,
    /// A retained regular polygon from a centre and construction-circle point.
    Polygon,
    /// Removes a picked interval or power-trims a pointer trail.
    Trim,
    /// Trims or extends two picked lines/arcs to a shared corner.
    TrimCorner,
    /// Inserts a tangent radius between two lines or arcs.
    Fillet,
    /// Replaces a line corner by a setback or distance/angle chamfer.
    Chamfer,
    /// Divides a line or arc at one point, or a circle at two points.
    Split,
    /// Removes the portion between two chosen boundary crossings.
    TrimInside,
    /// Removes the portions outside two chosen boundary crossings.
    TrimOutside,
    /// Lengthens the end of a line or arc under the pointer to the nearest curve beyond it.
    Extend,
    /// Copies the selected chain at a distance.
    Offset,
    /// Replaces the selected points, or a chain of curves, by one spline within a tolerance.
    FitCurve,
    /// Copies the selection across an axis.
    Mirror,
    /// Copies the selection along a step.
    LinearPattern,
    /// Copies the selection around a centre.
    CircularPattern,
    /// Translates the selection while retaining compatible constraints.
    Move,
    /// Copies the selection from a base point to a destination.
    Copy,
    /// Rotates the selection about a centre, optionally copying it.
    Rotate,
    /// Uniformly resizes the selection about a base point.
    Scale,
    /// Projects picked model edges, or a picked face's edges, onto the sketch. The
    /// projections follow the part.
    Convert,
    /// Projects the outline of a picked curved face onto the sketch. It follows the part.
    Silhouette,
}

impl Tool {
    pub fn label(&self) -> &'static str {
        match self {
            Tool::Select => "Select",
            Tool::Line => "Line",
            Tool::Centreline => "Centreline",
            Tool::Rectangle => "Rectangle",
            Tool::CentreRectangle => "Centre rectangle",
            Tool::ThreePointCornerRectangle => "3-point corner rectangle",
            Tool::ThreePointCentreRectangle => "3-point centre rectangle",
            Tool::Parallelogram => "Parallelogram",
            Tool::Circle => "Circle",
            Tool::PerimeterCircle => "Perimeter circle",
            Tool::Ellipse => "Ellipse",
            Tool::PartialEllipse => "Partial ellipse",
            Tool::FitSpline => "Fit-point spline",
            Tool::ControlSpline => "Control-point spline",
            Tool::Text => "Sketch text",
            Tool::Arc => "Arc",
            Tool::ThreePointArc => "Three-point arc",
            Tool::TangentArc => "Tangent arc",
            Tool::Slot => "Slot",
            Tool::CentrepointSlot => "Centrepoint slot",
            Tool::ThreePointArcSlot => "Three-point arc slot",
            Tool::CentrepointArcSlot => "Centrepoint arc slot",
            Tool::Point => "Point",
            Tool::Dimension => "Smart dimension",
            Tool::Polygon => "Polygon",
            Tool::Trim => "Trim",
            Tool::TrimCorner => "Trim corner",
            Tool::Fillet => "Sketch fillet",
            Tool::Chamfer => "Sketch chamfer",
            Tool::Split => "Split entities",
            Tool::TrimInside => "Trim inside",
            Tool::TrimOutside => "Trim outside",
            Tool::Extend => "Extend",
            Tool::Offset => "Offset",
            Tool::FitCurve => "Fit spline",
            Tool::Mirror => "Mirror entities",
            Tool::LinearPattern => "Linear pattern",
            Tool::CircularPattern => "Circular pattern",
            Tool::Move => "Move entities",
            Tool::Copy => "Copy entities",
            Tool::Rotate => "Rotate entities",
            Tool::Scale => "Scale entities",
            Tool::Convert => "Convert entities",
            Tool::Silhouette => "Silhouette edges",
        }
    }

    /// Tools that share chained line placement and directional inference.
    pub fn draws_line(self) -> bool {
        matches!(self, Tool::Line | Tool::Centreline)
    }

    pub fn spline_mode(self) -> Option<soliddraft_sketch::SplineMode> {
        match self {
            Self::FitSpline => Some(soliddraft_sketch::SplineMode::Fit),
            Self::ControlSpline => Some(soliddraft_sketch::SplineMode::Control),
            _ => None,
        }
    }

    /// Tools that pick edges and faces of the part in the viewport instead of sketch
    /// geometry.
    pub fn picks_model(self) -> bool {
        matches!(self, Tool::Convert | Tool::Silhouette)
    }

    /// Tools that place points with the sketcher's inference, one click at a time.
    pub fn places_points(self) -> bool {
        matches!(
            self,
            Tool::Line
                | Tool::Centreline
                | Tool::Rectangle
                | Tool::CentreRectangle
                | Tool::ThreePointCornerRectangle
                | Tool::ThreePointCentreRectangle
                | Tool::Parallelogram
                | Tool::Circle
                | Tool::PerimeterCircle
                | Tool::Ellipse
                | Tool::PartialEllipse
                | Tool::FitSpline
                | Tool::ControlSpline
                | Tool::Text
                | Tool::Arc
                | Tool::ThreePointArc
                | Tool::TangentArc
                | Tool::Slot
                | Tool::CentrepointSlot
                | Tool::ThreePointArcSlot
                | Tool::CentrepointArcSlot
                | Tool::Point
                | Tool::Polygon
        )
    }

    /// The rectangle family, sharing placement geometry and loop relations.
    pub fn rectangle(self) -> bool {
        matches!(
            self,
            Self::Rectangle
                | Self::CentreRectangle
                | Self::ThreePointCornerRectangle
                | Self::ThreePointCentreRectangle
                | Self::Parallelogram
        )
    }

    /// The modes of the existing Trim command.
    pub fn trims(self) -> bool {
        matches!(self, Tool::Trim | Tool::TrimCorner) || self.bounded_trim()
    }

    /// Trim modes that collect two bounding curves before target picks.
    pub fn bounded_trim(self) -> bool {
        matches!(self, Tool::TrimInside | Tool::TrimOutside)
    }

    /// Tools that pick two retained portions around a corner.
    pub fn picks_corner(self) -> bool {
        matches!(self, Tool::TrimCorner | Tool::Fillet | Tool::Chamfer)
    }

    /// Tools that change the line or arc under the pointer, and preview the change first.
    pub fn picks_curve(self) -> bool {
        self.trims() || matches!(self, Tool::Extend | Tool::Fillet | Tool::Chamfer | Tool::Split)
    }

    /// Tools that keep the selection as their input.
    pub fn selects(self) -> bool {
        matches!(
            self,
            Tool::Select | Tool::Offset | Tool::FitCurve | Tool::Mirror | Tool::LinearPattern | Tool::CircularPattern
        ) || self.transforms()
    }

    /// Selection transforms with a numeric panel and pointer placement.
    pub fn transforms(self) -> bool {
        matches!(self, Tool::Move | Tool::Copy | Tool::Rotate | Tool::Scale)
    }

    /// The tools of the ribbon's Modify group, which make or change geometry through
    /// [`crate::sketch::tools::Operation`].
    pub fn modifies(self) -> bool {
        self.trims()
            || self.transforms()
            || matches!(
                self,
                Tool::Polygon
                    | Tool::Fillet
                    | Tool::Chamfer
                    | Tool::Split
                    | Tool::Extend
                    | Tool::Offset
                    | Tool::FitCurve
                    | Tool::Mirror
                    | Tool::LinearPattern
                    | Tool::CircularPattern
            )
    }
}

/// The values of the Modify tools, kept while the sketch is open so that the ribbon,
/// the property panel and the pointer share them. Coordinates are in the sketch plane, mm.
#[derive(Clone, Debug, PartialEq)]
pub struct ModifyInputs {
    /// Polygon sides, 3 to 1000.
    pub sides: u32,
    /// Polygon circle/placement interpretation.
    pub polygon_mode: crate::sketch::tools::PolygonMode,
    /// Draft parameters for the selected retained polygon.
    pub polygon_edit: Option<crate::sketch_tools::PolygonEdit>,
    /// Offset distance; positive is left of the chain's walking direction.
    pub distance: f64,
    /// Sketch fillet radius, mm.
    pub fillet_radius: f64,
    /// Sketch chamfer sizing mode and values.
    pub chamfer: ChamferSize,
    /// Chain, side, cap and original-geometry choices for new offsets.
    pub offset: OffsetOptions,
    /// An existing offset group being edited instead of copied.
    pub offset_group: Option<ConstraintId>,
    /// Follow an existing mirror axis instead of placing two points.
    pub mirror_axis: Option<EntityId>,
    /// Retain symmetry about the chosen axis.
    pub keep_symmetry: bool,
    /// The mirror axis.
    pub axis_start: P2,
    pub axis_end: P2,
    /// The linear pattern's step between instances.
    pub step: P2,
    /// Instances including the seed, for both patterns.
    pub count: u32,
    /// The circular pattern's centre and the angle between instances, in degrees.
    pub center: P2,
    pub angle: f64,
    /// Base point for Move/Copy placement and uniform scaling.
    pub base: P2,
    /// Uniform scale factor.
    pub factor: f64,
    /// Rotate adds independent copies when enabled.
    pub copy: bool,
    /// Optional second direction of a linear pattern.
    pub two_directions: bool,
    pub second_step: P2,
    pub second_count: u32,
    /// Circular angle describes a total span instead of one step.
    pub total_angle: bool,
    /// Omitted zero-based pattern positions.
    pub skipped: Vec<[u32; 2]>,
    /// Existing definition being edited; None creates a new pattern.
    pub pattern_group: Option<u32>,
    /// Largest distance from a fitted spline to what it replaces, mm.
    pub fit_tolerance: f64,
}

impl Default for ModifyInputs {
    fn default() -> Self {
        Self {
            sides: 6,
            polygon_mode: crate::sketch::tools::PolygonMode::Inscribed,
            polygon_edit: None,
            distance: 2.0,
            fillet_radius: 2.0,
            chamfer: ChamferSize::Distances { first: 2.0, second: 2.0 },
            offset: OffsetOptions { chain: true, ..Default::default() },
            offset_group: None,
            mirror_axis: None,
            keep_symmetry: true,
            axis_start: P2::ZERO,
            axis_end: P2::new(0.0, 10.0),
            step: P2::new(20.0, 0.0),
            count: 3,
            center: P2::ZERO,
            angle: 90.0,
            base: P2::ZERO,
            factor: 2.0,
            copy: false,
            two_directions: false,
            second_step: P2::new(0.0, 20.0),
            second_count: 2,
            total_angle: false,
            skipped: Vec::new(),
            pattern_group: None,
            fit_tolerance: soliddraft_sketch::fit::FIT_TOLERANCE,
        }
    }
}

/// What the active Modify tool would do now: at the pointer for Trim and Extend, with the
/// selection and the current values for the copy tools. The sketcher draws it every frame
/// and applies `operation` on the click or the Apply button.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ToolPreview {
    /// Geometry the tool would add, or the new shape of what it changes.
    pub added: Vec<EntityKind>,
    /// Construction state of the added geometry, when supplied by the operation.
    pub construction: Vec<bool>,
    /// Existing geometry replaced by the preview.
    pub replaced: Vec<EntityId>,
    /// Geometry the tool would remove.
    pub removed: Vec<EntityKind>,
    /// The entity Trim or Extend works on.
    pub target: Option<EntityId>,
    /// The curve an extension meets.
    pub boundary: Option<EntityId>,
    /// The operation the preview shows, ready to apply. `None` with `refused` says why not.
    pub operation: Option<Operation>,
    /// Why the tool can do nothing yet, in the user's words.
    pub refused: Option<String>,
}

/// Something selected inside a sketch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SketchSel {
    Entity(EntityId),
    Point(PointRef),
    Constraint(ConstraintId),
}

/// A dimension value being typed.
#[derive(Clone, Debug, PartialEq)]
pub struct DimEdit {
    pub constraint: ConstraintId,
    pub text: String,
    /// Original display text: unchanged acceptance must not round the target.
    pub opened_with: String,
    pub focus: bool,
    /// The undo depth before the dimension this opened for was placed, so its first value
    /// joins that step. `None` for a dimension opened again later.
    pub placed: Option<usize>,
}

impl DimEdit {
    /// Open a value using the viewport's compact display text.
    pub fn new(constraint: ConstraintId, value: f64) -> Self {
        let text = crate::sketch::fmt_value(value);
        Self { constraint, opened_with: text.clone(), text, focus: true, placed: None }
    }
}

pub use soliddraft_sketch::inference::{Snap, SnapFilter};

/// The property list's relation scope, independent of geometry selection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RelationFilter {
    /// Relations on the selected geometry or inspected owners.
    #[default]
    Selected,
    /// Every stored constraint in this sketch.
    All,
    /// Constraints the current solver result marks conflicting.
    Conflicting,
    /// Constraints with missing entity or directly referenced point IDs.
    Dangling,
}

impl RelationFilter {
    pub fn label(self) -> &'static str {
        match self {
            Self::Selected => "Selected",
            Self::All => "All",
            Self::Conflicting => "Conflicting",
            Self::Dangling => "Dangling",
        }
    }
}

/// Buffered edits and their saved source, so geometry changes refresh the form.
pub struct TextEdit {
    /// Entity whose form is open.
    pub entity: EntityId,
    /// Saved geometry when the form was opened or refreshed.
    pub original: crate::sketch::SketchText,
    /// Edits awaiting Apply.
    pub draft: crate::sketch::SketchText,
}

/// The sketcher while a sketch is open.
pub struct SketchSession {
    /// Draft for the next text placement.
    pub text: crate::sketch::SketchText,
    /// Buffered settings for the selected text entity.
    pub text_edit: Option<TextEdit>,
    pub feature: FeatureId,
    pub plane: Plane,
    pub sketch: Sketch,
    pub tool: Tool,
    /// Points placed so far by the current tool, with the snaps that landed them.
    pub pending: Vec<(P2, Vec<Snap>)>,
    /// The end of the last line drawn, so the next line chains from it.
    pub chain_from: Option<PointRef>,
    /// What is selected, in the order it was picked.
    pub selection: Vec<SketchSel>,
    pub hover: Option<SketchSel>,
    pub cursor: Option<P2>,
    pub snaps: Vec<Snap>,
    pub drag: Option<SketchDrag>,
    /// A selection box being dragged from empty space with the Select tool.
    pub selection_box: Option<crate::sketcher::select_box::SelectionBox>,
    /// Live power-trim edits, committed together on release.
    pub trim_drag: Option<TrimDrag>,
    /// The first corner-trim target and the portion to keep, before the second pick.
    pub corner_first: Option<(EntityId, P2)>,
    /// Up to two bounding curves, retained across inside/outside target edits.
    pub trim_bounds: Vec<EntityId>,
    /// Construction choices shared by every mode of Trim for this sketch session.
    pub trim_options: TrimOptions,
    pub dim_edit: Option<DimEdit>,
    /// Smart dimension: the first picked item, waiting for a second or a placement.
    pub dim_first: Option<SketchSel>,
    pub dim_second: Option<SketchSel>,
    pub was_orthographic: bool,
    /// The part's rollback before this sketch opened, when opening it rolled the part
    /// back to the sketch: closing the sketch puts it back.
    pub restore_rollback: Option<Option<usize>>,
    pub message: Option<(String, Instant)>,
    /// Whether the pointer infers relations; see [`crate::measure::guides`].
    pub auto_relations: bool,
    /// A snap class for the next placement only.
    pub quick_snap: Option<SnapFilter>,
    /// Whether the ribbon's relation list is open.
    pub relations_open: bool,
    /// The list of relations a right-click on a relation glyph opened.
    pub relations_menu: Option<crate::sketcher::relations::RelationsMenu>,
    /// Where the last entity was added to the selection while Ctrl (Cmd on macOS) is
    /// still held. Releasing the key opens the pair menu there.
    pub pair_pick: Option<egui::Pos2>,
    /// The strip of relations that opened when Ctrl was released after a pick.
    pub pair_menu: Option<crate::sketcher::pair_menu::PairMenu>,
    /// Pending shared-value form; saved truth stays in the part's values.
    pub link_values: Option<crate::sketch_values::LinkValues>,
    /// Shows relation glyphs without changing the constraints or dimensions.
    pub show_relations: bool,
    /// Session-local closed-contour fill visibility.
    pub show_regions: bool,
    /// Session-local dimension painting and picking visibility.
    pub show_dimensions: bool,
    /// Snap placements to the current grid, independently of grid visibility.
    pub grid_snap: bool,
    /// Scope of the Existing relations property list for this session.
    pub relations_filter: RelationFilter,
    /// A read-only profile report, cached until refresh or closed.
    pub diagnostics: Option<crate::sketch_diagnostics::Inspection>,
    /// Whether new entities are drawn as construction geometry.
    pub construction: bool,
    /// Direction for centrepoint arc placement.
    pub arc_clockwise: bool,
    /// Smart dimension creates reference annotations instead of equations.
    pub reference_dimensions: bool,
    /// The Modify tools' numeric and pointer-placed values.
    pub modify: ModifyInputs,
    /// Axis used to mirror newly drawn geometry in this session.
    pub dynamic_mirror: Option<EntityId>,
    /// The build of the part this sketch was last taken from.
    pub taken_from: u64,
    /// The part under the sketch, to snap to.
    pub part: crate::sketcher::part::PartGeometry,
    /// Reflected geometry from the current drawing placement, without a document edit.
    pub dynamic_preview: Vec<(EntityKind, bool)>,
    /// What the active Modify tool would do now, redrawn every frame.
    pub preview: Option<ToolPreview>,
    /// The feature waiting for this sketch. It starts on it when the sketch closes.
    pub then_feature: Option<ProfileFeature>,
}

/// One power-trim gesture and the checkpoints its trail can undo.
#[derive(Clone, Debug, PartialEq)]
pub struct TrimDrag {
    /// The committed sketch before the gesture.
    pub before: Sketch,
    /// A line or arc grabbed at the press, for natural-path extension.
    pub extend: Option<EntityId>,
    /// The pointer trail in sketch coordinates.
    pub path: Vec<P2>,
    /// Cuts that retracing can restore, newest last.
    pub checkpoints: Vec<crate::sketch::tools::TrimCheckpoint>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SketchDrag {
    /// Distance placement on a selected offset curve, without moving the source.
    Offset {
        entity: EntityId,
    },
    Point {
        point: PointRef,
        moved: bool,
    },
    Entity {
        entity: EntityId,
        last: P2,
        moved: bool,
    },
    Label {
        constraint: ConstraintId,
        offset: P2,
    },
}

impl SketchSession {
    pub fn new(feature: FeatureId, plane: Plane, sketch: Sketch, was_orthographic: bool) -> Self {
        Self {
            restore_rollback: None,
            feature,
            plane,
            sketch,
            tool: Tool::Select,
            text: Default::default(),
            text_edit: None,
            pending: Vec::new(),
            chain_from: None,
            selection: Vec::new(),
            hover: None,
            cursor: None,
            snaps: Vec::new(),
            drag: None,
            selection_box: None,
            trim_drag: None,
            corner_first: None,
            trim_bounds: Vec::new(),
            trim_options: TrimOptions::default(),
            dim_edit: None,
            dim_first: None,
            dim_second: None,
            was_orthographic,
            message: None,
            auto_relations: true,
            quick_snap: None,
            relations_open: false,
            relations_menu: None,
            pair_pick: None,
            pair_menu: None,
            link_values: None,
            show_relations: true,
            show_regions: true,
            show_dimensions: true,
            grid_snap: false,
            relations_filter: RelationFilter::default(),
            diagnostics: None,
            construction: false,
            arc_clockwise: false,
            reference_dimensions: false,
            modify: ModifyInputs::default(),
            dynamic_mirror: None,
            taken_from: 0,
            part: Default::default(),
            dynamic_preview: Vec::new(),
            preview: None,
            then_feature: None,
        }
    }

    /// Picks a tool. Whatever the old tool had started is dropped. A tool that works on
    /// the selection keeps it, so entities picked first are its input.
    /// Effective construction mode without changing the ordinary drawing preference.
    pub fn draws_construction(&self) -> bool {
        self.construction || self.tool == Tool::Centreline
    }

    pub fn set_tool(&mut self, tool: Tool) {
        // Two picks made before Smart Dimension starts are its first two picks.
        let dimension_pair =
            (tool == Tool::Dimension).then(|| crate::sketcher::dimension_pair(&self.sketch, &self.selection)).flatten();
        self.pair_pick = None;
        self.modify.offset_group = None;
        if tool == Tool::Select {
            self.dynamic_mirror = None;
        }
        self.dynamic_preview.clear();
        self.modify.pattern_group = None;
        self.modify.skipped.clear();
        self.link_values = None;
        self.quick_snap = None;
        self.snaps.clear();
        self.part.hover.clear();
        self.cancel_trim();
        let bounds = if self.tool.bounded_trim() && tool.bounded_trim() {
            std::mem::take(&mut self.trim_bounds)
        } else {
            Vec::new()
        };
        if self.tool.picks_corner() || self.tool == Tool::Split || self.tool.bounded_trim() {
            self.selection.clear();
        }
        self.corner_first = None;
        self.trim_bounds = bounds;
        self.tool = tool;
        self.pending.clear();
        self.chain_from = None;
        self.dim_first = None;
        self.dim_second = None;
        self.dim_edit = None;
        self.preview = None;
        self.drag = None;
        self.selection_box = None;
        if !tool.selects() {
            self.selection.clear();
        }
        if tool.bounded_trim() {
            self.selection = self.trim_bounds.iter().copied().map(SketchSel::Entity).collect();
        }
        if let Some((first, second)) = dimension_pair {
            self.dim_first = Some(first);
            self.dim_second = Some(second);
            self.say("Click to place the dimension");
        }
    }

    /// Lets go of what the current tool has picked so far. The tool and its settings stay.
    pub(crate) fn release_picks(&mut self) {
        self.pending.clear();
        self.dim_first = None;
        self.dim_second = None;
        if self.corner_first.take().is_some() {
            self.selection.clear();
        }
    }

    /// Drops an uncommitted trim gesture without changing document history.
    pub fn cancel_trim(&mut self) {
        if let Some(drag) = self.trim_drag.take() {
            self.sketch = drag.before;
        }
    }

    /// Whether Escape has something to drop before it leaves the sketch: a tool other
    /// than Select, a started shape, a started dimension or a selection box.
    pub fn tool_in_progress(&self) -> bool {
        self.tool != Tool::Select
            || !self.pending.is_empty()
            || self.dim_first.is_some()
            || self.selection_box.is_some()
    }

    /// Whether nothing is half done that taking the sketch from the part again would drop.
    pub fn at_rest(&self) -> bool {
        self.drag.is_none()
            && self.trim_drag.is_none()
            && self.corner_first.is_none()
            && self.pending.is_empty()
            && self.dim_first.is_none()
            && self.dim_edit.is_none()
    }

    pub fn say(&mut self, text: impl Into<String>) {
        self.message = Some((text.into(), Instant::now()));
    }

    /// Selects everything drawn in the sketch, with the Select tool: what Delete then takes,
    /// relations and dimensions with their geometry.
    pub fn select_all(&mut self) {
        self.set_tool(Tool::Select);
        self.pending.clear();
        self.chain_from = None;
        self.selection = self.sketch.drawn().map(|e| SketchSel::Entity(e.id)).collect();
    }

    pub fn selected_entities(&self) -> Vec<EntityId> {
        self.selection
            .iter()
            .filter_map(|s| match s {
                SketchSel::Entity(e) => Some(*e),
                _ => None,
            })
            .collect()
    }

    /// The selected relations and dimensions, in selection order.
    pub fn selected_constraints(&self) -> Vec<ConstraintId> {
        self.selection
            .iter()
            .filter_map(|s| match s {
                SketchSel::Constraint(c) => Some(*c),
                _ => None,
            })
            .collect()
    }

    pub fn selected_points(&self) -> Vec<PointRef> {
        self.selection
            .iter()
            .filter_map(|s| match s {
                SketchSel::Point(p) => Some(*p),
                _ => None,
            })
            .collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoteKind {
    Info,
    Ok,
    /// Done, with something the user should look at.
    Warn,
    Error,
    /// Nothing was done: the words say why, or what to do first.
    Refused,
    /// What was asked for is done, and nothing else on the screen shows it.
    Answer,
}

pub struct Note {
    pub text: String,
    pub kind: NoteKind,
    pub at: Instant,
    /// The status bar's details link to the import report.
    pub report: bool,
    /// Shown as it is, for text that never came from the geometry code.
    pub plain: bool,
}

/// Inline rename of a tree row.
#[derive(Clone, Debug, PartialEq)]
pub struct Rename {
    pub feature: FeatureId,
    pub text: String,
    pub focus: bool,
}

/// Display length unit for the current file (Zoo bottom-bar model).
/// Internal model and kernel coordinates always stay in millimetres.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DisplayUnit {
    #[default]
    Mm,
    Cm,
    M,
    In,
    Ft,
    Yd,
}

impl DisplayUnit {
    pub const ALL: [Self; 6] = [Self::In, Self::Ft, Self::Yd, Self::Mm, Self::Cm, Self::M];

    pub fn name(self) -> &'static str {
        match self {
            Self::Mm => "Millimeters",
            Self::Cm => "Centimeters",
            Self::M => "Meters",
            Self::In => "Inches",
            Self::Ft => "Feet",
            Self::Yd => "Yards",
        }
    }

    pub fn short(self) -> &'static str {
        match self {
            Self::Mm => "mm",
            Self::Cm => "cm",
            Self::M => "m",
            Self::In => "in",
            Self::Ft => "ft",
            Self::Yd => "yd",
        }
    }

    /// Millimetres per 1 unit.
    pub fn mm_per_unit(self) -> f64 {
        match self {
            Self::Mm => 1.0,
            Self::Cm => 10.0,
            Self::M => 1000.0,
            Self::In => 25.4,
            Self::Ft => 304.8,
            Self::Yd => 914.4,
        }
    }

    /// Converts a length in millimetres to this unit.
    pub fn from_mm(self, mm: f64) -> f64 {
        mm / self.mm_per_unit()
    }
}

/// One open copy of a part, as the documents that show the part see it.
#[derive(Clone, Debug, PartialEq)]
pub struct OpenPart {
    pub document: soliddraft_document::OpenDocument,
    /// The copy, told from another tab of the same file.
    pub instance: soliddraft_document::DocumentId,
    pub name: String,
    /// It has something its file does not.
    pub unsaved: bool,
    /// What failed in it, as [`AppState::failed_feature`] says it.
    pub failed: Option<String>,
    pub(crate) changed: (u64, u64),
    pub(crate) filed_at: u64,
}

impl OpenPart {
    /// Whether both are the part in one file.
    pub(crate) fn is_copy_of(&self, other: &OpenPart) -> bool {
        self.document.id == other.document.id && self.document.path == other.document.path
    }
}

pub struct AppState {
    pub doc: Document,
    pub measure: crate::measure::State,
    pub pmi: crate::pmi::panel::State,
    /// Where the tools' picks were made; see [`crate::picks`].
    pub(crate) picked_in: Option<crate::picks::Place>,
    /// What the banners over views that are behind remember.
    pub behind: crate::behind::State,
    pub draft_check: crate::plastic::check::Panel,
    pub print_check: Option<crate::print_check::Dialog>,
    pub section: crate::section::State,
    pub(crate) mass: crate::measure::mass::State,
    pub renders: crate::renders::State,
    pub script: crate::script::State,
    /// The standard parts and the form that places them.
    pub generators: crate::generators::State,
    /// Inspect > Precision: its window and what it measured.
    pub(crate) precision: crate::precision::State,
    /// The notice about the file just opened.
    pub(crate) file_notice: Option<crate::file_notice::FileNotice>,
    pub viewport: ViewportState,
    /// The appearance on screen, which an open Preferences window may be previewing.
    pub(crate) appearance: std::sync::Arc<crate::theme::Appearance>,
    /// The appearance as saved: what a preview leaves when it is cancelled.
    pub(crate) saved_appearance: std::sync::Arc<crate::theme::Appearance>,
    pub graphics: crate::graphics::Graphics,
    pub graphics_device: crate::graphics::GraphicsDevice,
    pub pick_filter: crate::viewport::PickFilter,
    pub form_bar: crate::form_bar::State,
    /// Which sections of the feature property panel are folded or open.
    pub feature_panel: crate::feature_panel::State,
    pub options_details: bool,
    pub(crate) material_dialog: Option<crate::material_dialog::Dialog>,
    /// The flat pattern view Flatten opens.
    pub flat_view: Option<crate::sheet_metal::view::FlatView>,
    /// The open robot export window.
    pub robot_export: Option<crate::assembly_files::robot::Dialog>,
    /// The running live link, while the user has it on.
    #[cfg(not(target_arch = "wasm32"))]
    pub live_link: Option<crate::assembly_files::live_link::LiveLink>,
    pub(crate) appearance_editor: Option<(soliddraft_document::DocumentId, soliddraft_model::AppearanceTarget)>,
    /// The selection's properties are drawing inside the options sheet, whose own X
    /// closes it: their Clear selection X would be a second close button.
    pub properties_in_sheet: bool,
    pub editor: Option<FeatureEditor>,
    pub sketch: Option<SketchSession>,
    pub ribbon_tab: RibbonTab,
    pub chat: ChatState,
    pub note: Option<Note>,
    /// What answers the user's last press or key, where they are looking.
    pub(crate) answers: crate::answers::State,
    pub expanded: HashSet<FeatureId>,
    pub origin_open: bool,
    pub hover_info: Option<EntityInfo>,
    pub hover_point: Option<Vec3>,
    /// Where the viewport click behind the selection waiting to be applied met the
    /// model, with that selection: a tool that places at the click, as Hole does, takes
    /// the point of the same click that picked the face.
    pub click_point: Option<(Selection, Vec3)>,
    pub show_about: bool,
    pub show_shortcuts: bool,
    pub show_design_properties: bool,
    pub show_customize_bar: bool,
    /// The length unit the active part's readouts use, chosen in the bottom bar. Each
    /// part tab keeps its own; it is not saved in the file.
    pub display_unit: DisplayUnit,
    /// The open command palette.
    pub palette: Option<crate::palette::Palette>,
    pub(crate) body_rename: Option<crate::tree::BodyRename>,
    pub(crate) shortcut_menu: crate::shortcut_menu::Preferences,
    pub(crate) shortcut_menu_editor: Option<crate::shortcut_menu::Customize>,
    /// The open import review.
    pub import_dialog: Option<crate::import::Preview>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) step_open: Option<crate::import::Opening>,
    /// The imported assembly or the exported STEP file being written.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) step_saving: Option<crate::step_assembly::Saving>,
    /// Import STEP asked the browser for a file: the next uploaded STEP file is reviewed
    /// for import, not opened as a document.
    pub step_upload: bool,
    /// A STEP assembly the browser is building.
    #[cfg(target_arch = "wasm32")]
    pub(crate) step_building: Option<crate::step_assembly::Building>,
    /// The Import report window is open.
    pub import_report: bool,
    /// Files the importer refused this session, for the import report.
    pub import_refusals: Vec<crate::import::report::Refusal>,
    /// Cancel was clicked and the build it cancels is still owed: the browser says
    /// Cancelling and offers no second Cancel. A refused Cancel clears it.
    pub cancelling: bool,
    /// Saved part files being read back; see [`AppState::save_part`].
    pub saved_checks: crate::file::SavedChecks,
    pub scan: crate::scan::Workspace,
    /// The AI services connected, the one in use, and the agents let in.
    pub ai: crate::ai::Ai,
    /// The open File locations page.
    pub locations_dialog: Option<crate::locations::LocationsDialog>,
    /// Bumped when File locations are saved, so cached lookups refresh.
    pub locations_epoch: u64,
    pub rename: Option<Rename>,
    /// A click on the selected tree row, and when it landed. It becomes a rename once the
    /// double-click time passes with no second click, so a double-click never renames.
    pub rename_armed: Option<(FeatureId, f64)>,
    /// The tree row being dragged for reordering.
    pub drag_feature: Option<FeatureId>,
    /// The feature dimension being dragged, with its previews.
    pub drag_preview: Option<DragPreview>,
    /// The feature value being typed at its dimension in the viewport.
    pub dimension_edit: Option<crate::dimension_edit::DimensionEdit>,
    pub drag_rollback: bool,
    /// The feature whose row the tree last scrolled to.
    pub tree_followed: Option<FeatureId>,
    pub recent: Vec<PathBuf>,
    /// Smoothed frame time in milliseconds, for the status bar.
    pub frame_ms: f32,
    /// The open drawing, the New drawing PropertyManager and which document is active.
    pub drawing: crate::drawing::DrawingState,
    /// The open assembly and whether it is the active document.
    pub assembly: crate::assembly::AssemblyState,
    /// Previews of candidate configuration tables.
    pub grid: crate::grid::preview::GridState,
    /// The Values pane's drafts and refusals.
    pub values: crate::values_tab::ValuesTab,
    /// The part number being typed.
    pub part_number: Option<crate::properties::PartNumberDraft>,
    /// Whether the side area is shown and how wide it is.
    pub layout: crate::panels::Layout,
    /// The command line along the bottom and the assistant session above it.
    pub command_line: crate::command_line::CommandLine,
    /// Where pinned revisions of referenced documents come from. Cache-only for now: the
    /// revisions this session opened or saved.
    pub revisions: Arc<dyn soliddraft_document::RevisionStore>,
    /// Every other open document, and the order of the tabs.
    pub tabs: crate::tabs::Tabs,
    /// The commands run lately and the pinned ones, for the command search.
    pub commands: crate::commands::History,
    /// The create commands pinned to the tool strip from the Create menu.
    pub create_pins: crate::create_menu::Pins,
    /// The navigation preset, the wheel, the view keys and the camera settings.
    pub navigation: crate::navigation::NavigationSettings,
    /// The shortcut preset and per-command overrides.
    pub shortcuts: crate::commands::Shortcuts,
    /// Autosave and the copies found after a crash. `None` until the app starts it, and
    /// in tests and automated runs that do not.
    pub recovery: Option<crate::recovery::Recovery>,
    /// The start page, while it shows instead of the documents.
    pub start: Option<crate::start_page::StartPage>,
    /// New drawing asked for a part file: once it opens, the drawing setup starts.
    pub drawing_after_open: bool,
    /// A document tab the user is closing with unsaved changes, while Save, Discard or
    /// Cancel is asked.
    pub closing: Option<crate::top_bar::Closing>,
    /// A command that would leave the open form's work behind, while the user is asked.
    pub leaving: Option<crate::leaving::Leaving>,
    actions: Vec<AppAction>,
    /// The recent-files writes this session started are on disk when it is gone.
    _finish_recent: crate::file::FinishRecent,
}

impl AppState {
    /// For window tests: measurements wait until the returned sender is used or dropped.
    #[doc(hidden)]
    #[cfg(not(target_arch = "wasm32"))]
    pub fn hold_measurements(&mut self) -> Result<std::sync::mpsc::Sender<()>, String> {
        self.mass.hold()
    }

    pub fn tree_shown(&self) -> bool {
        let doc_shown = if self.assembly.is_active() {
            self.layout.suite.assembly
        } else if self.drawing.is_active() || self.drawing.new.is_some() {
            self.layout.suite.drawing
        } else {
            self.layout.suite.part
        };
        doc_shown && self.layout.panes.any_open()
    }

    pub fn show_tree(&mut self, shown: bool) {
        if shown && !self.layout.panes.any_open() {
            self.layout.panes = crate::panels::SidePanes::default();
        }
        if self.assembly.is_active() {
            self.layout.suite.assembly = shown;
        } else if self.drawing.is_active() || self.drawing.new.is_some() {
            self.layout.suite.drawing = shown;
        } else {
            self.layout.suite.part = shown;
        }
    }

    /// Whether `pane` is currently open in the stacked side column.
    pub fn pane_shown(&self, pane: crate::panels::Pane) -> bool {
        // An assembly has no part parameters: its side column never shows Values. Only a
        // part has manufacturing information.
        self.tree_shown() && self.layout.panes.is_open(pane) && crate::left_bar::pane_offered(self, pane)
    }

    /// Opens `pane` in the stacked side column (leaving other open panes stacked beside it).
    pub fn show_pane(&mut self, pane: crate::panels::Pane) {
        // A pane the document does not have, such as an assembly's Values, shows its tree.
        let pane = if crate::left_bar::pane_offered(self, pane) { pane } else { crate::panels::Pane::Tree };
        self.layout.panes.set(pane, true);
        self.layout.pane = pane;
        self.show_tree(true);
    }

    /// Whether the properties of the document in front are in view: in their pane, or in the
    /// options sheet.
    pub fn properties_shown(&self) -> bool {
        self.options_details || self.pane_shown(crate::panels::Pane::Props)
    }

    /// Brings the properties into view, for a command whose panel or answer is among them: a
    /// panel in a closed sheet looks like a command that did nothing.
    pub fn show_properties(&mut self) {
        if !self.properties_shown() {
            self.options_details = true;
        }
    }

    /// Closes a single `pane` in the stacked side column; if none remain open, clears the column.
    pub fn close_pane(&mut self, pane: crate::panels::Pane) {
        self.layout.panes.set(pane, false);
        if !self.layout.panes.any_open() {
            self.show_tree(false);
        }
    }

    /// Closes every open pane, clearing the side column completely.
    pub fn clear_panes(&mut self) {
        self.layout.panes.clear();
        self.show_tree(false);
    }

    /// Toggles `pane` on or off in the stacked side column. When the column is hidden
    /// (e.g. after F9), clicking a rail button opens just that pane.
    pub fn toggle_pane(&mut self, pane: crate::panels::Pane) {
        if !self.tree_shown() {
            self.layout.panes.clear();
            self.layout.panes.set(pane, true);
            self.layout.pane = pane;
            self.show_tree(true);
        } else if self.layout.panes.is_open(pane) {
            self.close_pane(pane);
        } else {
            self.show_pane(pane);
        }
    }

    /// The workspaces offered by the active document in Edit Suite.
    pub fn workspaces(&self) -> Vec<crate::commands::Tab> {
        if self.drawing.is_active() {
            crate::drawing::DrawingTab::EDIT_SUITE.into_iter().map(Into::into).collect()
        } else if self.assembly.is_active() {
            crate::assembly::Workspace::ALL.into_iter().map(Into::into).collect()
        } else {
            RibbonTab::ALL.into_iter().filter(|tab| *tab != RibbonTab::Assembly).map(Into::into).collect()
        }
    }

    pub fn workspace(&self) -> crate::commands::Tab {
        if let Some(session) = self.drawing.session.as_ref().filter(|_| self.drawing.is_active()) {
            if session.tab == crate::drawing::DrawingTab::Assistant {
                crate::drawing::DrawingTab::Views.into()
            } else {
                session.tab.into()
            }
        } else if self.assembly.is_active() {
            self.assembly.workspace.into()
        } else if self.in_sketch() {
            RibbonTab::Sketch.into()
        } else {
            self.ribbon_tab.into()
        }
    }

    pub fn select_workspace(&mut self, tab: crate::commands::Tab) {
        if self.in_sketch() && !self.drawing.is_active() && !self.assembly.is_active() {
            return;
        }
        if !self.workspaces().contains(&tab) {
            return;
        }
        self.options_details = false;
        self.form_bar.expanded = false;
        if self.drawing.is_active() {
            if let crate::commands::Tab::Drawing(tab) = tab {
                self.push(AppAction::Drawing(crate::drawing::DrawingAction::SetTab(tab)));
            }
        } else if self.assembly.is_active() {
            self.assembly.workspace = match tab {
                crate::commands::Tab::Assembly => crate::assembly::Workspace::Assembly,
                crate::commands::Tab::AssemblyInspect => crate::assembly::Workspace::Inspect,
                crate::commands::Tab::AssemblyView => crate::assembly::Workspace::View,
                _ => return,
            };
        } else {
            self.ribbon_tab = match tab {
                crate::commands::Tab::Part(tab) => tab,
                crate::commands::Tab::Assembly => RibbonTab::Assembly,
                _ => return,
            };
        }
    }

    pub fn active_viewport(&self) -> &ViewportState {
        match self.assembly.session.as_ref().filter(|_| self.assembly.is_active()) {
            Some(session) => &session.viewport,
            None => &self.viewport,
        }
    }

    pub fn active_viewport_mut(&mut self) -> &mut ViewportState {
        if self.assembly.is_active() {
            &mut self.assembly.session.as_mut().expect("active assembly").viewport
        } else {
            &mut self.viewport
        }
    }

    pub fn new(doc: Document) -> Self {
        Self {
            doc,
            measure: Default::default(),
            pmi: Default::default(),
            picked_in: None,
            behind: Default::default(),
            draft_check: Default::default(),
            print_check: None,
            section: Default::default(),
            mass: Default::default(),
            script: Default::default(),
            generators: Default::default(),
            precision: Default::default(),
            file_notice: None,
            viewport: ViewportState::default(),
            appearance: Default::default(),
            saved_appearance: Default::default(),
            graphics: Default::default(),
            graphics_device: Default::default(),
            renders: Default::default(),
            pick_filter: Default::default(),
            form_bar: Default::default(),
            feature_panel: Default::default(),
            options_details: false,
            material_dialog: None,
            flat_view: None,
            robot_export: None,
            #[cfg(not(target_arch = "wasm32"))]
            live_link: None,
            appearance_editor: None,
            properties_in_sheet: false,
            editor: None,
            sketch: None,
            ribbon_tab: RibbonTab::Solid,
            chat: ChatState::offline("The assistant is not connected.".into()),
            note: None,
            answers: Default::default(),
            expanded: HashSet::new(),
            origin_open: false,
            hover_info: None,
            hover_point: None,
            click_point: None,
            show_about: false,
            show_shortcuts: false,
            show_design_properties: false,
            show_customize_bar: false,
            display_unit: DisplayUnit::default(),
            palette: None,
            body_rename: None,
            shortcut_menu: crate::settings::shortcut_menu(),
            shortcut_menu_editor: None,
            import_dialog: None,
            #[cfg(not(target_arch = "wasm32"))]
            step_open: None,
            #[cfg(not(target_arch = "wasm32"))]
            step_saving: None,
            step_upload: false,
            #[cfg(target_arch = "wasm32")]
            step_building: None,
            import_report: false,
            import_refusals: Vec::new(),
            cancelling: false,
            saved_checks: Default::default(),
            scan: Default::default(),
            ai: Default::default(),
            locations_dialog: None,
            locations_epoch: 0,
            rename: None,
            rename_armed: None,
            drag_feature: None,
            drag_preview: None,
            dimension_edit: None,
            drag_rollback: false,
            tree_followed: None,
            recent: crate::file::recent(),
            frame_ms: 0.0,
            drawing: Default::default(),
            grid: Default::default(),
            values: Default::default(),
            part_number: None,
            assembly: Default::default(),
            layout: crate::panels::Layout::load(),
            command_line: crate::command_line::CommandLine::load(),
            revisions: Arc::new(soliddraft_document::CacheOnlyStore::new()),
            tabs: Default::default(),
            commands: crate::settings::command_history(),
            create_pins: crate::settings::create_pins(),
            navigation: crate::settings::navigation(crate::settings::install_kind()),
            shortcuts: crate::settings::shortcuts(),
            recovery: None,
            start: None,
            drawing_after_open: false,
            closing: None,
            leaving: None,
            actions: Vec::new(),
            _finish_recent: crate::file::FinishRecent,
        }
    }

    pub fn selection_filter(&self) -> crate::viewport::PickFilter {
        if self.sketch.is_some() || self.measure.open {
            return Default::default();
        }
        self.editor.as_ref().map_or(self.pick_filter, FeatureEditor::model_picks)
    }

    /// Uses new choices of what the viewport shows of the reference geometry and saves
    /// them. They are the user's, not the document's: the part, its undo steps and its
    /// selection are untouched. When they cannot be kept they still apply until the app
    /// closes, and the note says why.
    pub fn set_reference_display(
        &mut self,
        references: crate::settings::ReferenceDisplay,
    ) -> Result<(), crate::settings::NotKept> {
        // A floor command chooses each view's ground shadow, as the Current view box does,
        // so the two never disagree and a look change keeps the choice.
        let take = |view: &mut ViewportState| {
            if view.references.show_floor != references.show_floor {
                view.lighting.ground_shadow = Some(references.show_floor);
            }
            view.references = references;
        };
        take(&mut self.viewport);
        if let Some(session) = self.assembly.session.as_mut() {
            take(&mut session.viewport);
        }
        crate::settings::save_reference_display(&references).inspect_err(|why| self.not_kept("Viewport settings", why))
    }

    pub fn display_mode(&self) -> DisplayMode {
        if let Some(session) = self.assembly.session.as_ref().filter(|_| self.assembly.is_active()) {
            session.doc.assembly().viewport_state().map_or(session.viewport.display, |s| s.mode)
        } else {
            self.doc.display_state().map_or(self.viewport.display, |s| s.mode)
        }
    }

    pub fn set_display_mode(&mut self, d: DisplayMode) -> Result<(), String> {
        let assembly_active = self.assembly.is_active();
        if let Some(s) = self.assembly.session.as_mut().filter(|_| assembly_active) {
            if let Some(mut display) = s.doc.assembly().viewport_state().cloned() {
                display.mode = d;
                let mut states = s.doc.assembly().viewport_states.clone();
                states.put(display).and_then(|_| s.doc.change_viewport_states(states).map_err(|e| e.to_string()))
            } else {
                s.viewport.display = d;
                Ok(())
            }
        } else if let Some(mut display) = self.doc.display_state().cloned() {
            display.mode = d;
            let mut states = self.doc.display_states().clone();
            states.put(display).and_then(|_| self.doc.change_display_states(states))
        } else {
            self.active_viewport_mut().display = d;
            Ok(())
        }
    }

    /// The 3D view the Current view controls change, or `None` while the start page or a
    /// drawing shows instead of one.
    pub fn current_view_target(&self) -> Option<crate::graphics::ViewTarget> {
        if self.start.is_some() || self.drawing.is_active() || self.drawing.new.is_some() {
            return None;
        }
        Some(if self.assembly.is_active() {
            crate::graphics::ViewTarget::Assembly
        } else {
            crate::graphics::ViewTarget::Part
        })
    }

    /// Applies the Current view controls to the 3D view on screen. They are that view's
    /// own: no default changes and nothing is saved. With no 3D view on screen they change
    /// nothing.
    pub fn set_current_view(&mut self, view: crate::graphics::CurrentView) {
        let Some(target) = self.current_view_target() else { return };
        if view.display != self.display_mode()
            && let Err(error) = self.set_display_mode(view.display)
        {
            self.note(error, NoteKind::Error);
        }
        let camera_editable = target == crate::graphics::ViewTarget::Assembly || self.sketch.is_none();
        let active = self.active_viewport_mut();
        let lighting = active.lighting;
        view.apply(active, camera_editable);
        if !target.lit() {
            active.lighting = lighting;
        }
        active.references = view.references;
    }

    pub fn set_appearance(
        &mut self,
        ctx: &egui::Context,
        appearance: std::sync::Arc<crate::theme::Appearance>,
        keep: bool,
    ) -> Result<(), crate::settings::NotKept> {
        crate::theme::apply_appearance(ctx, &appearance);
        if keep {
            self.saved_appearance = appearance.clone();
        }
        self.appearance = appearance.clone();
        self.viewport.appearance = appearance.clone();
        if let Some(session) = self.assembly.session.as_mut() {
            session.viewport.appearance = appearance.clone();
        }
        ctx.request_repaint();
        if keep {
            crate::settings::save_theme_preferences(&appearance).inspect_err(|why| self.not_kept("Appearance", why))?;
        }
        Ok(())
    }

    /// Changes the saved appearance from outside Preferences, as the scene bar and the
    /// light and dark switch do, and saves it with `scene` when there is one. A theme an
    /// open Preferences window previews stays on screen with the same change, unsaved.
    pub(crate) fn change_saved_appearance(
        &mut self,
        ctx: &egui::Context,
        scene: Option<crate::viewport::scenes::Scene>,
        change: impl Fn(&mut crate::theme::Appearance),
    ) -> Result<(), crate::settings::NotKept> {
        let mut saved = self.saved_appearance.clone();
        change(std::sync::Arc::make_mut(&mut saved));
        let mut shown = self.appearance.clone();
        change(std::sync::Arc::make_mut(&mut shown));
        self.saved_appearance = saved;
        let kept = crate::settings::save_appearance_and_view(&self.saved_appearance, scene);
        let _ = self.set_appearance(ctx, shown, false);
        kept
    }

    pub fn set_graphics(&mut self, graphics: crate::graphics::Graphics) -> Result<(), crate::settings::NotKept> {
        self.graphics = graphics;
        #[cfg(not(target_arch = "wasm32"))]
        self.doc.set_curved_surfaces(graphics.curved_surfaces);
        crate::settings::save_graphics(&graphics).inspect_err(|why| self.not_kept("Graphics settings", why))
    }

    /// Uses a new grid style and saves it, as [`AppState::set_reference_display`] does.
    pub fn set_grid_style(&mut self, style: crate::settings::GridStyle) -> Result<(), crate::settings::NotKept> {
        self.viewport.grid_style = style;
        crate::settings::save_grid_style(&style).inspect_err(|why| self.not_kept("Grid settings", why))
    }

    /// The autosave settings in use: the running autosave's, or the saved ones.
    pub fn autosave_policy(&self) -> soliddraft_document::AutosavePolicy {
        self.recovery.as_ref().map_or_else(|| crate::settings::documents().autosave, |r| r.policy)
    }

    /// Uses new autosave settings and saves them. The next copy follows them; copies
    /// already written stay. When they cannot be kept they still apply until the app
    /// closes, and the note says why.
    pub fn set_autosave(
        &mut self,
        policy: soliddraft_document::AutosavePolicy,
    ) -> Result<(), crate::settings::NotKept> {
        if let Some(r) = self.recovery.as_mut() {
            r.policy = policy;
        }
        let mut documents = crate::settings::documents();
        documents.autosave = policy;
        crate::settings::save_documents(&documents).inspect_err(|why| self.not_kept("Autosave settings", why))
    }

    /// Says that `what` applies but was not kept, and for how long it lasts.
    fn not_kept(&mut self, what: &str, why: &crate::settings::NotKept) {
        self.note(format!("{what} not saved: {why}. {}", crate::settings::store::lasts()), NoteKind::Error);
    }

    /// Whether the open form has something that is not in the part.
    pub fn form_holds_work(&self) -> bool {
        self.editor.as_ref().is_some_and(FeatureEditor::holds_work)
    }

    /// Whether the active part, or the form open on it, has something its file does not.
    pub fn part_unsaved(&self) -> bool {
        self.doc.dirty || self.form_holds_work()
    }

    /// Ends the part's editor and sketch session before another part takes the active
    /// tab, and puts back the rollback and the projection they set for their view: the
    /// part waits in its tab as the user left it.
    pub fn end_document_views(&mut self) {
        let sketch = self.sketch.take();
        let editor = self.editor.take();
        if let Some(session) = &sketch {
            self.viewport.camera.orthographic = session.was_orthographic;
        }
        if sketch.is_some() || editor.is_some() {
            self.doc.end_rollback_view();
            self.ribbon_tab = RibbonTab::Solid;
        }
    }

    /// Hands the revision store the part as it is now, after it was opened or saved.
    pub fn remember_revision(&self) {
        let model = self.doc.model();
        if let Ok(bytes) = model.to_bytes() {
            self.revisions.record(model.id(), &model.semantic_hash(), &bytes);
        }
    }

    /// Hands the revision store the open part's unsaved edits, which are in no file, for the
    /// documents that show the part.
    pub fn remember_unsaved(&self) {
        let model = self.doc.model();
        if self.doc.dirty && !self.revisions.has(model.id(), &model.semantic_hash()) {
            self.remember_revision();
        }
    }

    /// The part in the active part tab, as the documents that show it see it.
    pub fn open_part(&self) -> OpenPart {
        OpenPart {
            document: soliddraft_document::OpenDocument {
                id: self.doc.model().id(),
                kind: soliddraft_document::DocKind::Part,
                path: self.doc.path.clone(),
                revision: self.doc.digest(),
            },
            instance: self.doc.instance(),
            name: self.doc.shown_name(),
            unsaved: self.doc.unsaved(),
            failed: self.failed_feature(),
            changed: self.doc.changed(),
            filed_at: self.doc.filed_at(),
        }
    }

    /// The first feature of the open part that failed, with the part's name: "Fillet1 in Bracket".
    pub fn failed_feature(&self) -> Option<String> {
        let failed = |status: &FeatureStatus| matches!(status, FeatureStatus::NeedsRepair(_) | FeatureStatus::Error(_));
        let feature = self.doc.features.iter().find(|f| failed(&f.status))?;
        Some(format!("{} in {}", feature.name, self.doc.shown_name()))
    }

    /// Every part open in this session, the one changed last first: their unsaved edits count over
    /// their files. A file open in two tabs is one part, as the tab changed last has it. A copy
    /// without edits whose file was changed outside the app leaves its place to the file.
    pub fn open_parts(&self) -> Vec<OpenPart> {
        let copies = std::iter::once(self.open_part()).chain(self.tabs.open_parts().cloned());
        let mut parts: Vec<OpenPart> = copies.filter(|part| !self.behind.file_is_newer(part)).collect();
        parts.sort_by_key(|part| std::cmp::Reverse(part.changed));
        let mut seen: Vec<OpenPart> = Vec::with_capacity(parts.len());
        for part in parts {
            if !seen.iter().any(|newer| newer.is_copy_of(&part)) {
                seen.push(part);
            }
        }
        seen
    }

    /// Whether the active part tab has the part as the documents that show it see it.
    pub(crate) fn part_tab_stands(&self) -> bool {
        self.open_parts().iter().any(|part| part.instance == self.doc.instance())
    }

    /// Remembers the open part's revision as `saved`, the bytes it was just opened from,
    /// instead of saving the part again to get them.
    pub fn remember_opened_revision(&self, saved: &[u8]) {
        let model = self.doc.model();
        self.revisions.record(model.id(), &model.semantic_hash(), saved);
    }

    /// Saves new navigation settings and uses them. They are the user's, not the
    /// document's: the part, its undo steps and its selection are untouched. Settings
    /// from a newer SolidDraft are refused: nothing changes and the note says why. When
    /// there is nowhere to keep them, or the write fails, they still apply until the app
    /// closes, and the note says so.
    pub fn set_navigation(
        &mut self,
        settings: crate::navigation::NavigationSettings,
    ) -> Result<(), crate::navigation::SaveError> {
        match crate::settings::save_navigation(&settings) {
            Ok(()) => {
                self.navigation = settings;
                Ok(())
            }
            Err(crate::navigation::SaveError::NotKept(why)) => {
                self.navigation = settings;
                self.not_kept("Navigation settings", &why);
                Err(crate::navigation::SaveError::NotKept(why))
            }
            Err(e) => {
                self.note(format!("Navigation settings not saved: {e}"), NoteKind::Error);
                Err(e)
            }
        }
    }

    /// Uses new command shortcuts and saves them, as [`AppState::set_reference_display`]
    /// does. When they cannot be kept they still apply until the app closes, and the note
    /// says so.
    pub fn set_shortcuts(&mut self, shortcuts: crate::commands::Shortcuts) -> Result<(), crate::settings::NotKept> {
        self.shortcuts = shortcuts;
        crate::settings::save_shortcuts(&self.shortcuts).inspect_err(|why| self.not_kept("Shortcuts", why))
    }

    pub fn push(&mut self, action: AppAction) {
        self.actions.push(action);
    }

    /// Runs a registry command from a button, shortcut, menu or command search.
    /// Opening Preferences leaves history unchanged so browsing does not write settings.
    /// A disabled command runs nothing and says why when its hint has a reason.
    pub fn run_command(&mut self, command: &crate::commands::CommandSpec) {
        self.answers.ran(command.id);
        match command.action_now(self) {
            Some(action) => {
                #[cfg(target_arch = "wasm32")]
                crate::web::feedback_event(serde_json::json!({"type": "action", "command": command.id}));
                if !matches!(&action, AppAction::ShowPreferences) {
                    self.commands.record(command.id);
                }
                self.push(action);
            }
            None => {
                if let Some(why) = command.hint_now(self) {
                    self.note(why, NoteKind::Refused);
                }
            }
        }
    }

    /// Whether anything asked for has not run yet.
    pub(crate) fn has_actions(&self) -> bool {
        !self.actions.is_empty()
    }

    pub fn take_actions(&mut self) -> Vec<AppAction> {
        std::mem::take(&mut self.actions)
    }

    /// Shows `text` on the status bar. An error note is something the user can act on,
    /// such as a refused shape or a file that would not save; the page records it for a
    /// later report but offers feedback only for crashes and internal errors.
    pub fn note(&mut self, text: impl Into<String>, kind: NoteKind) {
        #[cfg(target_arch = "wasm32")]
        if matches!(kind, NoteKind::Error) {
            crate::web::feedback_event(
                serde_json::json!({"type": "diagnostic", "code": "app-warning", "level": "warning"}),
            );
        }
        let text = text.into();
        self.answers.said(&text, kind);
        self.note = Some(Note { text, kind, at: Instant::now(), report: false, plain: false });
    }

    /// Keeps the status bar's copy of a message the open form already shows where the user
    /// is looking, without putting a second copy beside the tile.
    pub(crate) fn note_shown_in_form(&mut self, text: impl Into<String>, kind: NoteKind) {
        self.note = Some(Note { text: text.into(), kind, at: Instant::now(), report: false, plain: false });
    }

    /// A note about an import that did not open as an exact solid, with a link from the
    /// status bar's details to the import report.
    pub fn note_import(&mut self, text: impl Into<String>, kind: NoteKind) {
        self.note = Some(Note { text: text.into(), kind, at: Instant::now(), report: true, plain: false });
    }

    /// Ghost geometry the viewport shows this frame: added or removed material.
    pub fn ghost(&self) -> Option<(Arc<DisplayMesh>, bool)> {
        if let Some(e) = &self.editor {
            if !e.show_preview {
                return None;
            }
            if let Some(t) = &e.preview.tool {
                return Some((t.clone(), e.preview.removes));
            }
        }
        let (_, p) = self.chat.preview.as_ref()?;
        p.tool.clone().map(|t| (t, p.removes))
    }

    /// The freeform shape being pulled.
    pub fn form(&mut self) -> Option<&mut crate::form::FormEditor> {
        match &mut self.editor.as_mut()?.params {
            EditorParams::Form(form) => Some(form),
            _ => None,
        }
    }

    /// Makes the picture of the open freeform shape follow its cage, and gives it.
    pub(crate) fn refresh_form(&mut self) -> Option<Arc<DisplayMesh>> {
        let kernel = self.doc.kernel().clone();
        let form = self.form()?;
        form.refresh(&*kernel);
        form.mesh()
    }

    /// A body drawn in place of the document's while a feature is previewed.
    pub fn preview_body(&self) -> Option<Arc<DisplayMesh>> {
        if let Some(mesh) = self.doc.provisional_mesh() {
            return Some(mesh);
        }
        if let Some(d) = &self.drag_preview {
            return d.mesh();
        }
        match &self.editor {
            Some(e) if !e.show_preview => None,
            Some(e) => e.preview.result.clone(),
            None => self.chat.preview.as_ref().and_then(|(_, p)| p.result.clone()),
        }
    }

    /// Controls must not call a transient edit or an outstanding proof rebuilt.
    pub fn edit_status(&self) -> Option<(&'static str, NoteKind)> {
        if let Some(drag) = &self.drag_preview {
            return Some(if matches!(drag.shown(), crate::drag::Shown::Failed { .. }) {
                ("Edit failed", NoteKind::Error)
            } else if drag.pending() {
                ("Working", NoteKind::Info)
            } else {
                ("Preview", NoteKind::Info)
            });
        }
        if self.doc.proof_pending() {
            return Some(("Working", NoteKind::Info));
        }
        None
    }

    pub(crate) fn feature_edit_open(&self) -> bool {
        self.editor.is_some() || self.sketch.is_some() || self.doc.combine_form.is_some()
    }

    /// Exports only the committed revision. A live dimension edit cannot export
    /// the preceding body as if it represented the value currently requested.
    pub fn export_part(&self, format: soliddraft_exchange::Format) -> Result<soliddraft_exchange::Export, String> {
        self.export_part_at(format, None)
    }

    /// Exports at an explicitly chosen accuracy, retaining the current revision guards.
    pub fn export_part_at(
        &self,
        format: soliddraft_exchange::Format,
        accuracy_mm: Option<f64>,
    ) -> Result<soliddraft_exchange::Export, String> {
        self.export_ready()?;
        let mut out = self.doc.model().export_at(format, accuracy_mm)?;
        if out.proof.is_some() {
            out.proof = Some(self.doc.proof_report());
        }
        Ok(out)
    }

    pub(crate) fn export_ready(&self) -> Result<(), String> {
        if self.drag_preview.is_some() {
            return Err("Finish or cancel the dimension edit before exporting".into());
        }
        if self.feature_edit_open() {
            return Err("Finish or cancel the feature or sketch edit before exporting".into());
        }
        let proof = self.doc.proof_state();
        if proof.answered_within_bound && !proof.display_only_bound {
            return Err("This part can't be exported: its body is built only within a stated bound.".into());
        }
        if self.doc.proof_pending() {
            return Err("The current edit is still working. Export waits for it.".into());
        }
        if proof.failed {
            let reason = self
                .doc
                .proof_message()
                .filter(|(_, failed)| *failed)
                .map(|(message, _)| crate::geometry_message::for_user(message))
                .or_else(|| {
                    self.doc.features.iter().find_map(|feature| match &feature.status {
                        FeatureStatus::Error(message) => {
                            Some(format!("{}: {}", feature.name, crate::geometry_message::for_user(message)))
                        }
                        FeatureStatus::NeedsRepair(_) => Some(format!("{} needs a reference repaired", feature.name)),
                        _ => None,
                    })
                })
                .unwrap_or_else(|| "The current edit was refused".into());
            return Err(format!("Export needs every feature built. {reason}"));
        }
        if !proof.current_proved_model() {
            return Err("The current edit is still working. Export waits for it.".into());
        }
        Ok(())
    }

    /// Runs one step of a dimension drag. Only the final value reaches the document, as
    /// one command; a drag the part changed under applies nothing.
    pub fn drag_dimension(&mut self, step: DragStep) {
        match step {
            DragStep::Start { feature, dimension } => {
                if self.feature_edit_open() {
                    return;
                }
                if let Some(previous) = self.drag_preview.take() {
                    previous.cancel(&mut self.doc);
                }
                match DragPreview::start(&mut self.doc, feature, dimension) {
                    Ok(d) => self.drag_preview = Some(d),
                    Err(e) => self.note(e, NoteKind::Error),
                }
            }
            DragStep::Move(value) => {
                if let Some(d) = self.drag_preview.as_mut() {
                    d.request(value, &mut self.doc);
                }
            }
            DragStep::Finish => {
                let Some(d) = self.drag_preview.take() else { return };
                let what = d.dimension().label();
                match d.finish(&mut self.doc) {
                    Finish::Applied { value } => {
                        self.note(format!("{what} {} mm", crate::document::fmt_mm(value)), NoteKind::Ok)
                    }
                    Finish::Pending { value } => {
                        self.note(format!("{what} {} mm requested", crate::document::fmt_mm(value)), NoteKind::Info)
                    }
                    Finish::Failed { value, message } | Finish::Refused { value, message } => self.note(
                        format!("{what} {} mm did not build: {message}", crate::document::fmt_mm(value)),
                        NoteKind::Error,
                    ),
                    Finish::Obsolete => self.note("The part changed during the drag; nothing applied", NoteKind::Info),
                    Finish::Unchanged => {}
                }
            }
            DragStep::Cancel => {
                if let Some(drag) = self.drag_preview.take() {
                    drag.cancel(&mut self.doc);
                    self.note("Drag cancelled", NoteKind::Info);
                }
            }
        }
    }

    /// Saves the active part as [`crate::file::save_with`] does, and reads the file back
    /// when the part may not open as it is.
    pub fn save_part(
        &mut self,
        path: &std::path::Path,
        extras: &crate::file::Extras<'_>,
    ) -> Result<Option<String>, String> {
        let warning = crate::file::save_with(&mut self.doc, path, extras)?;
        self.saved_checks.watch(&mut self.doc);
        Ok(warning)
    }

    /// Takes a dimension drag's answers, once per frame. A drag whose setup changed under
    /// it, such as by an undo, an assistant command or a new selection, ends with nothing
    /// applied. Returns true while the drag waits for an answer.
    pub fn poll_drag(&mut self) -> bool {
        let lost = self.saved_checks.found();
        if !lost.is_empty() {
            self.note(lost.join(" · "), NoteKind::Error);
        }
        let Some(d) = self.drag_preview.as_mut() else {
            return self.doc.poll_proof();
        };
        if !d.is_current(&self.doc) {
            self.drag_preview.take().expect("active drag").cancel(&mut self.doc);
            self.note("The part changed during the drag; nothing applied", NoteKind::Info);
            return self.doc.poll_proof();
        }
        d.poll(&mut self.doc);
        d.pending()
    }

    pub fn selected_feature(&self) -> Option<FeatureId> {
        self.doc.selection.and_then(|s| self.doc.selection_feature(s))
    }

    /// The feature a sketch-based command would use: the selected sketch, or the
    /// sketch under the selected feature.
    pub fn selected_sketch(&self) -> Option<FeatureId> {
        let id = self.selected_feature()?;
        let f = self.doc.feature(id)?;
        if f.is_sketch() { Some(id) } else { f.kind.sketch() }
    }

    /// Work the part viewport's own frame leaves to the panels: Measure's midpoint target
    /// and picks.
    pub fn after_viewport(&mut self, ui: &mut egui::Ui, events: &crate::viewport::ViewportEvents) {
        crate::measure::hover::frame(ui, self, events);
        crate::precision::mark(ui, self);
    }

    pub fn in_sketch(&self) -> bool {
        self.sketch.is_some()
    }
}

/// The time a frame holding a pointer press or release runs at, in seconds: when the
/// browser saw the event, kept after the frame before (`previous`) and no later than the
/// frame's own time.
pub fn pointer_time(frame: f64, previous: f64, event: f64) -> f64 {
    event.max(previous + 1e-4).min(frame.max(previous + 1e-4))
}

#[cfg(test)]
mod pointer_time_tests {
    use super::pointer_time;

    /// Two clicks 0.1 s apart that the page could only run 0.5 s apart still read as a
    /// double-click: their frames take the browser's times.
    #[test]
    fn a_busy_frame_keeps_the_time_the_browser_saw_the_click() {
        let first = pointer_time(10.0, 9.9, 10.0);
        let second = pointer_time(10.5, first, 10.1);
        assert!((second - first - 0.1).abs() < 1e-9, "{first} {second}");
        // Never before the last frame, never after this one.
        assert!(pointer_time(11.0, 10.8, 10.2) > 10.8);
        assert!(pointer_time(11.0, 10.8, 12.0) <= 11.0);
    }
}

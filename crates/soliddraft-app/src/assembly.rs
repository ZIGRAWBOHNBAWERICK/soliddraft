//! Assemblies in the window: File > New assembly, Make assembly from the open part,
//! Insert component (a file picker, or part files dropped on the window), the component
//! tree, typed placement, and opening and saving `.dwasm` files. The format, loading,
//! edits and undo are `soliddraft-assembly`'s (see `docs/assemblies.md`); this module
//! holds the session the window shows and draws it with the part viewport's renderer.
//!
//! Hooks into the shell are small: `Tab::Assembly` in `app.rs`, one arm each in
//! `ribbon.rs`, the tree and property tabs and the bottom status, one `AppAction::Assembly`
//! variant and one `AssemblyState` field in `state.rs`.

mod aimed;
mod grab;
pub(crate) mod handle;
pub(crate) mod members;
pub(crate) mod tools;

pub(crate) use aimed::{
    aimed_alone, aimed_at, aimed_part, all_hidden, all_suppressed, any_drawn, changed_elsewhere, clicked_face,
    colour_panel, configuration_panel, configurations, fits, flat_face, held, not_suppressible, part_inside,
    sub_to_open,
};

use crate::app::Tab;
use crate::behind::{Asked, Shown};
use crate::command_line::{Status, StatusNote};
use crate::icons::{self, Icon};
use crate::mates::MateAction;
use crate::menu::{self, Row};
use crate::state::{AppAction, AppState, NoteKind};
use crate::theme;
use crate::tree::{RowSpec, row};
use crate::viewport::ViewportState;
use crate::viewport::assembly::{AssemblyFrame, Detail};
use crate::windows::Place;
use egui::{Align2, Rect, Sense, Stroke, pos2, vec2};
use glam::{DMat4, DQuat, DVec3, EulerRot};
use soliddraft_assembly::{
    AssemblyDocument, CameraKey, DefinitionIndex, Flags, Freshness, KernelSource, Light, LitFace, LoadState, MateId,
    MeshBounds, Moment, MotionKey, OccurrenceIndex, OccurrencePath, OpenOptions, Opening, Placement, RebuildReport,
    Scene, SharedMesh, SolverState, SolverStatus,
};
use soliddraft_document::kind::ASSEMBLY_EXTENSION;
use soliddraft_document::reference::slashed;
use soliddraft_document::{ContentHash, DocKind, DocRef, DocumentId};
use soliddraft_tessellation::{DeviceBudget, Level};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How long a frame spends taking in meshes the loader found.
const POLL_BUDGET: Duration = Duration::from_millis(4);
/// How many arrived meshes a frame hands the GPU.
const MESHES_PER_FRAME: usize = 256;
/// The gap left between the assembly and a component inserted beside it, in millimetres.
const INSERT_GAP: f64 = 20.0;

/// What the assembly tab does.
#[derive(Clone, Debug, PartialEq)]
pub enum AssemblyAction {
    /// A new, empty assembly in a tab of its own.
    New,
    /// A new assembly that places the open part, which must be saved.
    FromPart,
    /// Opens an assembly file in a tab of its own.
    Open(PathBuf),
    /// Opens the assembly the drawing in front shows, which stays in front.
    OpenModel(PathBuf),
    /// Places part or assembly files; `None` asks with a file dialog.
    Insert(Option<Vec<PathBuf>>),
    /// Saves to the assembly's own file, or to this one; with neither, asks.
    Save(Option<PathBuf>),
    /// Asks where to save.
    SaveAs,
    Select(Option<OccurrencePath>),
    /// Adds an occurrence to the parts chosen in the tree, or takes it out again.
    Choose(OccurrencePath),
    /// Moves an occurrence to a placement relative to the assembly that contains it.
    Place(OccurrencePath, Placement),
    /// Takes the part the handle is on to where its number is this, as far as the mates let it come.
    MoveBy(f64),
    Show,
    ShowPart,
    /// Opens a component's part for editing in place: the given one, or the selected one.
    EditPartInContext(Option<OccurrencePath>),
    /// Edits the part in place and starts a sketch on the flat face the last click met.
    Sketch,
    /// Shows the selected component's placement, ready for typing, and a handle on it to drag.
    Move,
    /// Ends editing a part in context and shows the assembly.
    ExitInContext,
    Update,
    /// Whether an open assembly takes in a part by itself once an edit of it is saved.
    SetAutoUpdate(bool),
    Undo,
    Redo,
    ZoomFit,
    /// Edits the appearance of a component.
    SetColour(Vec<OccurrencePath>, Option<soliddraft_materials::Appearance>),
    /// Hides or shows a component.
    SetHidden(OccurrencePath, bool),
    /// Hides or shows the chosen components.
    HideChosen(bool),
    /// Hides everything but the chosen components.
    Isolate,
    /// Shows every hidden component.
    ShowAll,
    /// Leaves a component out of the active configuration, or takes it back in: the given one, or
    /// the chosen ones when none is named.
    SetSuppressed(Option<OccurrencePath>, bool),
    /// Fixes or floats a component, or the chosen ones when none is named.
    SetFixed(Option<OccurrencePath>, bool),
    /// Shows a component in one of its part's or sub-assembly's configurations.
    SetConfiguration(soliddraft_assembly::ComponentId, String),
    Mate(crate::mates::MateAction),
    Form(crate::subassembly::FormAction),
    /// Makes a subassembly flexible, or rigid.
    SetFlexible(OccurrencePath, bool),
    Interference(crate::interference::InterferenceAction),
    /// Configurations and the exploded view.
    Configure(crate::configurations::ConfigureAction),
    /// Pack and Go and the exports.
    Files(crate::assembly_files::FilesAction),
    /// The mass properties and the bill of materials.
    Report(crate::assembly_report::ReportAction),
    /// Replace, mirror and pattern parts.
    PartOps(crate::part_ops::PartOpsAction),
    Cuts(crate::assembly_cuts::CutAction),
    /// The Screws panel.
    Screws(crate::screws::ScrewAction),
    /// The Motion panel.
    Timeline(crate::timeline::TimelineAction),
    /// Deletes the given component, or the chosen or selected ones.
    Delete(Option<OccurrencePath>),
}

/// The workspaces of an assembly document in Edit Suite.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Workspace {
    #[default]
    Assembly,
    Inspect,
    View,
}

impl Workspace {
    pub const ALL: [Self; 3] = [Self::Assembly, Self::Inspect, Self::View];
}

/// An assembly file whose structure is being read on another thread.
pub struct Arriving {
    pub path: PathBuf,
    pub opening: Opening,
    /// Said once it is shown, in place of its component count: what a STEP file brought in and
    /// left out.
    pub(crate) note: Option<(String, NoteKind)>,
    /// The drawing that is made of it stays in front.
    pub(crate) for_drawing: bool,
}

impl Arriving {
    pub(crate) fn new(path: PathBuf, opening: Opening) -> Arriving {
        Arriving { path, opening, note: None, for_drawing: false }
    }
}

/// The assembly in hand, those being opened, and what the window keeps beside them.
#[derive(Default)]
pub struct AssemblyState {
    /// A per-document choice; the Edit Suite tree starts open.
    pub tree_hidden: bool,
    pub workspace: Workspace,
    pub session: Option<AssemblySession>,
    /// The assemblies being opened, in the order they were asked for.
    pub opening: Vec<Arriving>,
    /// A drawing of the assembly being worked out on another thread.
    #[cfg(not(target_arch = "wasm32"))]
    pub drawing_job: Option<crate::assembly_files::drawing::job::DrawingJob>,
    /// The export for Blender under way.
    pub blender: crate::assembly_files::blender::Blender,
    pub active: bool,
    /// The documents the assembly was last compared with.
    last_open: Vec<soliddraft_document::OpenDocument>,
    /// The part in the active tab then: the document, the open copy and its revision.
    last_part: Option<(DocumentId, DocumentId, ContentHash)>,
    /// The open copy of a part edited since the assembly last looked at it.
    pub(crate) edited: Option<DocumentId>,
    /// The part and assembly files handed to the page this session, as the browser hands
    /// them over: uploaded to open an assembly with, inserted, or dropped. They count as
    /// open documents, their bytes held in the revision store, because the page has no
    /// folder to find them in.
    pub held: Vec<soliddraft_document::OpenDocument>,
    /// The held documents that are in no file of the user's yet: see [`members`].
    pub(crate) unsaved: std::collections::BTreeSet<soliddraft_document::DocumentId>,
    /// The assembly just opened from a file is looked over for files that were not found.
    pub(crate) look_for_missing: bool,
    /// Files uploaded together that hold more than one assembly, by name and bytes, kept
    /// until the visitor chooses which assembly opens.
    pub choice: Option<Vec<(String, Vec<u8>)>>,
    /// The Mate panel's fields.
    pub mate: crate::mates::Draft,
    /// The Form subassembly panel's fields.
    pub form: crate::subassembly::Draft,
    /// The Interference panel's fields and last report.
    pub interference: crate::interference::Draft,
    /// The Motion panel.
    pub timeline: crate::timeline::Draft,
    /// Who waits for a motion's clashes.
    pub clashes: crate::interference::motion::Waiting,
    /// Who waits for a check of the parts where they stand.
    pub checks: crate::interference::Checks,
    /// The Configurations panel's fields.
    pub configure: crate::configurations::Draft,
    /// The mass properties and bill of materials panel.
    pub report: crate::assembly_report::Draft,
    /// The Replace, Mirror and Pattern panel.
    pub part_ops: crate::part_ops::Draft,
    /// Convert to solid: its panel, the conversion under way and its report.
    pub solids: crate::to_solid::ToSolid,
    /// The Hole series and Assembly cut panel.
    pub cuts: crate::assembly_cuts::Draft,
    /// The Screws panel.
    pub screws: crate::screws::Draft,
    pub collision_drag: bool,
    pub dynamic_clearance: bool,
    pub clearance_mm: f64,
    /// Physical Dynamics: a guarded drag pushes the parts it meets.
    pub physical_dynamics: bool,
    /// The setting [`AssemblyAction::SetAutoUpdate`] keeps, once the panel has read it.
    auto_update: Option<bool>,
    /// The component whose part is being edited in context.
    pub in_context: Option<crate::in_context::InContext>,
    /// The open part's in-context references are checked at the next frame.
    pub context_check: bool,
    /// What they were last read against: they are read again only against another part
    /// or another revision of the assembly (see `in_context::follow`).
    pub context_seen: Option<crate::in_context::Seen>,
    /// The sketches whose in-context curves wait for the sketch to be built.
    pub context_waiting: Vec<soliddraft_model::FeatureId>,
    /// A component whose part is opening to be edited in context, in the browser.
    pub entering: Option<OccurrencePath>,
    /// The flat face of that part, by its lasting name, that a sketch starts on once the
    /// part is open.
    pub sketch_on: Option<(OccurrencePath, String)>,
    /// What the last update of the in-context references found, said at the next frame.
    pub context_note: Option<(String, NoteKind)>,
}

/// What a move of a part keeps clear of, as the Placement panel has it.
#[derive(Clone, Copy)]
struct Checks {
    collision: bool,
    clearance: Option<f64>,
    push: bool,
}

impl Checks {
    /// Starts moving what is at `path`.
    fn begin(self, doc: &mut AssemblyDocument, path: OccurrencePath) -> Result<(), soliddraft_assembly::EditError> {
        if self.push {
            doc.begin_dynamic_drag(path, self.clearance)
        } else if self.collision || self.clearance.is_some() {
            doc.begin_guarded_drag(path, self.clearance)
        } else {
            doc.begin_drag(path)
        }
    }
}

impl AssemblyState {
    /// Takes over from `last` what belongs to the window and to no assembly.
    pub(crate) fn take_window(&mut self, last: &mut AssemblyState) {
        use std::mem::take;
        self.active = take(&mut last.active);
        self.opening = take(&mut last.opening);
        self.held = take(&mut last.held);
        self.unsaved = take(&mut last.unsaved);
        self.choice = take(&mut last.choice);
        (self.collision_drag, self.dynamic_clearance) = (last.collision_drag, last.dynamic_clearance);
        (self.clearance_mm, self.physical_dynamics) = (last.clearance_mm, last.physical_dynamics);
        self.auto_update = last.auto_update;
    }

    /// Whether something goes on in the assembly that nobody has to look at.
    pub(crate) fn is_working(&self) -> bool {
        self.blender.runs()
            || self.solids.runs()
            || self.checks.runs()
            || self.clashes.any()
            || self.session.as_ref().is_some_and(|s| s.doc.is_loading() || s.doc.clashes_pending())
    }

    /// Whether the pointer holds a part.
    pub(crate) fn holding(&self) -> bool {
        self.session.as_ref().is_some_and(AssemblySession::holding)
    }

    /// Closes whatever panel has the properties' place. One has it at a time, so a command that
    /// opens one calls this first and then [`AppState::show_properties`].
    pub(crate) fn close_panels(&mut self) {
        (self.mate.open, self.form.open, self.interference.open, self.configure.open) = (false, false, false, false);
        self.report.open = None;
        self.part_ops = Default::default();
        self.cuts = Default::default();
        self.screws = Default::default();
    }

    fn checks(&self) -> Checks {
        Checks {
            collision: self.collision_drag,
            clearance: self.dynamic_clearance.then_some(self.clearance_mm),
            push: self.physical_dynamics,
        }
    }

    /// True while the assembly tab is the document being worked on.
    pub fn is_active(&self) -> bool {
        self.active && self.session.is_some()
    }

    /// Whether the assembly takes in a saved edit of its part by itself, as the user set it.
    pub(crate) fn updates_itself(&self) -> bool {
        self.auto_update.unwrap_or_else(|| crate::settings::documents().update_assemblies)
    }
}

/// The most instances an assembly has and still opens drawn with edges, as a part does.
const EDGES_UP_TO: usize = 10_000;

/// An open assembly as the window shows it.
pub struct AssemblySession {
    /// This opening of the assembly: the same file opened again is another.
    pub(crate) instance: DocumentId,
    pub doc: AssemblyDocument,
    /// The instances the renderer draws, shared with it.
    pub scene: Arc<Mutex<Scene>>,
    /// The assembly's own camera, independent of the part's.
    pub viewport: ViewportState,
    /// The selected occurrence, by path so it outlives a restructure.
    pub selected: Option<OccurrencePath>,
    /// The occurrences chosen in the tree, in the order they were chosen: a click chooses
    /// one, a Ctrl-click adds or takes away one more.
    pub chosen: Vec<OccurrencePath>,
    /// What the last click in the viewport named: the occurrence and the face's persistent
    /// name, whatever it selected.
    pub picked: Option<soliddraft_assembly::Selection>,
    /// The configurations the right-clicked component can show.
    choices: Option<(soliddraft_assembly::ComponentId, Arc<soliddraft_assembly::ShownConfiguration>)>,
    /// The placement fields of the selection as typed.
    pub draft: Option<PlacementDraft>,
    /// The first placement field takes the keyboard when it next shows.
    type_placement: bool,
    /// Sub-assemblies open in the tree.
    pub expanded: HashSet<OccurrencePath>,
    /// What the scene shows as selected and hovered, by path: an undo or another edit
    /// that rereads the structure renumbers the rows.
    shown: (Option<OccurrencePath>, Option<OccurrencePath>),
    /// Meshes taken from the scene for the renderer, kept until a painted frame took them.
    outbox: Outbox,
    /// The camera frames the parts once the first meshes arrive.
    fit_pending: bool,
    /// The faces lit for what a tool holds and what the pointer is on.
    lights: Vec<LitFace>,
    /// What the pointer is on, for a tool that takes faces.
    pointed: Option<String>,
    /// The faces two parts touch by, while one is dragged.
    contacts: Vec<LitFace>,
    /// A Mate Controller animation under way.
    pub animation: Option<ControllerAnimation>,
    /// The primary button, held down in the view.
    grab: Option<grab::Grab>,
    /// The arrows and arcs Move puts on the selected part.
    pub(crate) handle: Option<handle::Handle>,
    /// A step of a drag took longer than a frame, so drags are solved beside the window.
    slow: bool,
    /// How long the last Update took, or before one how long the parts took to load.
    pub(crate) update_took: Option<Duration>,
    /// When the parts being loaded began to.
    loads_since: Option<web_time::Instant>,
}

impl AssemblySession {
    /// Takes the next Update for a quick one, whatever the last took, so a test does not hang on
    /// how fast the machine is.
    pub fn assume_quick(&mut self) {
        self.update_took = Some(Duration::ZERO);
    }

    /// Selects `path`, or nothing. It is then the one chosen occurrence, so an action on
    /// the chosen ones and one on the selection act on the same component.
    pub(crate) fn select(&mut self, path: Option<OccurrencePath>) {
        self.chosen = path.iter().cloned().collect();
        self.selected = path;
    }
}

/// A Mate Controller animation holds each driver's start and end values. It plays as a motion
/// on the timeline does, and its end is applied as one undo step.
pub struct ControllerAnimation {
    pub(crate) drivers: BTreeMap<MateId, (f64, f64)>,
    pub seconds: f64,
    pub started: web_time::Instant,
    /// The time last shown. Each picture goes on by a frame at most, so an assembly that
    /// solves slowly plays slowly and the window keeps answering.
    pub shown: f64,
}

/// Active controller drivers in display order, keyed by stable mate identity.
pub(crate) fn controller_drivers(doc: &AssemblyDocument) -> impl Iterator<Item = (MateId, &str, Option<f64>)> {
    let values = soliddraft_assembly::controller_values(doc);
    doc.mate_controller().into_iter().flat_map(|c| &c.mates).filter_map(move |&id| {
        let mate = doc.assembly().known_mates().find(|m| m.id() == id)?;
        Some((id, mate.name(), values.get(mate.name()).copied()))
    })
}

/// The selection's placement as the property panel edits it.
#[derive(Clone, Debug, PartialEq)]
pub struct PlacementDraft {
    pub path: OccurrencePath,
    /// Millimetres.
    pub translation: [f64; 3],
    /// Degrees about x, then y, then z.
    pub rotation: [f64; 3],
    /// The placement the fields were filled from.
    pub source: Placement,
}

impl PlacementDraft {
    pub fn of(path: OccurrencePath, p: &Placement) -> PlacementDraft {
        let (x, y, z) = p.rotation.to_euler(EulerRot::XYZ);
        let tidy = |v: f64| if v.abs() < 1e-9 { 0.0 } else { v };
        PlacementDraft {
            path,
            translation: p.translation.to_array().map(tidy),
            rotation: [x, y, z].map(|a| tidy(a.to_degrees())),
            source: *p,
        }
    }

    /// True when the fields say something other than the placement they came from.
    pub fn edited(&self) -> bool {
        let filled = PlacementDraft::of(self.path.clone(), &self.source);
        filled.translation != self.translation || filled.rotation != self.rotation
    }

    pub fn placement(&self) -> Placement {
        let [x, y, z] = self.rotation.map(f64::to_radians);
        Placement::new(DQuat::from_euler(EulerRot::XYZ, x, y, z), DVec3::from_array(self.translation))
    }
}

/// Meshes on their way to the GPU. egui can discard a pass before its paint callbacks
/// run; what a discarded pass carried goes again with the next.
#[derive(Default)]
struct Outbox {
    meshes: Vec<(DefinitionIndex, SharedMesh)>,
    levels: Vec<(DefinitionIndex, Level, SharedMesh)>,
    deviations: Vec<(DefinitionIndex, [f32; 3])>,
    /// The scene generation the indices above belong to.
    generation: u64,
    /// The pass the last batch went with.
    sent_at: Option<u64>,
}

impl AssemblySession {
    /// Hands the renderer every part again: it held another assembly's while that was shown.
    pub(crate) fn show_again(&mut self) {
        self.scene.lock().expect("the scene lock").offer_again(self.doc.store());
    }

    /// How many mates do not hold, as far as that is known, and how many need fixing.
    pub(crate) fn mates_wrong(&self) -> (usize, usize) {
        let solver = self.doc.known_solver().filter(|solver| solver.state == SolverState::Error);
        (solver.map_or(0, |solver| solver.broken.len().max(1)), self.doc.assembly().unresolved_mates.len())
    }

    /// `said` of a move that was kept, with the mates that do not hold. They did not before it either,
    /// or it would have been refused.
    fn moved(&self, said: String) -> (String, NoteKind) {
        match self.doc.known_solver().and_then(crate::mates::broken) {
            Some(broken) => (format!("{said}. {broken}, and did not before the move."), NoteKind::Warn),
            None => (said, NoteKind::Ok),
        }
    }

    pub(crate) fn new(mut doc: AssemblyDocument, scene: Scene) -> AssemblySession {
        let fit_pending = true;
        let mut viewport = ViewportState::default();
        // Lines are drawn for every instance, so a very large assembly opens without them.
        if scene.instances().len() > EDGES_UP_TO {
            viewport.display = crate::viewport::render::DisplayMode::Shaded;
        }
        viewport.camera.fit_framed(None);
        let scene = Arc::new(Mutex::new(scene));
        doc.poll(POLL_BUDGET);
        AssemblySession {
            instance: DocumentId::new(),
            doc,
            scene,
            viewport,
            selected: None,
            chosen: Vec::new(),
            picked: None,
            choices: None,
            type_placement: false,
            draft: None,
            expanded: HashSet::new(),
            shown: (None, None),
            outbox: Outbox::default(),
            fit_pending,
            lights: Vec::new(),
            pointed: None,
            contacts: Vec::new(),
            animation: None,
            grab: None,
            handle: None,
            slow: false,
            update_took: None,
            loads_since: Some(web_time::Instant::now()),
        }
    }

    /// Shows the animation's frame for now, and keeps the pose it reached once it is over.
    /// Returns whether it runs on.
    pub fn animate(&mut self) -> Result<bool, soliddraft_assembly::MateRefusal> {
        let Some(a) = self.animation.as_mut() else { return Ok(false) };
        // An edit under it, of what it drives, ends it.
        let drivers: Vec<_> = controller_drivers(&self.doc).collect();
        let start = |id: &MateId| a.drivers.get(id).map(|(from, _)| *from);
        let same = drivers.iter().all(|(id, _, now)| now.is_some() && *now == start(id));
        if drivers.len() != a.drivers.len() || !same {
            self.animation = None;
            self.doc.end_pose();
            return Ok(false);
        }
        let frame = 1.0 / soliddraft_assembly::timeline::FRAMES_PER_SECOND;
        a.shown = a.started.elapsed().as_secs_f64().min(a.shown + frame).min(a.seconds);
        let (shown, seconds) = (a.shown, a.seconds);
        let keys: Vec<MotionKey> = a
            .drivers
            .iter()
            .flat_map(|(&mate, &(from, to))| {
                [(0.0, from), (seconds, to)].map(|(time, value)| MotionKey { mate, time, value })
            })
            .collect();
        if shown >= seconds {
            self.animation = None;
            let done = self.doc.in_window(|doc| doc.finish_motion(&keys));
            self.doc.end_pose();
            return done.map(|()| false);
        }
        if let Err(e) = self.doc.show_motion(&keys, shown) {
            self.animation = None;
            self.doc.end_pose();
            return Err(e);
        }
        Ok(true)
    }

    /// Shows the assembly as it is at `time` on its timeline, from where the timeline has the
    /// viewer then.
    pub fn show_at(&mut self, time: f64) -> Result<Moment, soliddraft_assembly::MateRefusal> {
        let moment = self.doc.show_at(time)?;
        if let Some(at) = &moment.camera {
            self.look_from(at);
        }
        Ok(moment)
    }

    /// Looks from where a key of the timeline has the viewer.
    pub(crate) fn look_from(&mut self, at: &CameraKey) {
        let [yaw, pitch] = [at.yaw, at.pitch].map(|degrees| degrees.to_radians() as f32);
        let target = DVec3::from_array(at.target).as_vec3();
        self.viewport.camera.set_pose("Timeline", target, at.distance as f32, yaw, pitch);
        self.fit_pending = false;
    }

    /// The name the tab and the tree show, with a dot for unsaved edits.
    pub fn title(&self) -> String {
        let name = self.doc.name();
        if self.doc.is_unsaved() { format!("{name} •") } else { name.to_owned() }
    }

    /// The selected occurrence's row, if it is still there.
    pub fn selected_row(&self) -> Option<OccurrenceIndex> {
        let path = self.selected.as_ref()?;
        self.doc.table().find(path).filter(|r| !self.doc.table().flags(*r).has(Flags::REMOVED))
    }

    /// The root's own components, in tree order, with their rows.
    pub fn components(&self) -> Vec<OccurrenceIndex> {
        let table = self.doc.table();
        table.children(OccurrenceIndex::ROOT).filter(|r| !table.flags(*r).has(Flags::REMOVED)).collect()
    }

    /// The box around everything loaded, in the assembly's frame.
    pub(crate) fn bounds(&self) -> Option<(glam::Vec3, glam::Vec3)> {
        let b = self.doc.table().bounds(OccurrenceIndex::ROOT);
        (!b.is_empty()).then(|| (b.min.as_vec3(), b.max.as_vec3()))
    }

    /// Takes in what the loader found and what edits changed, once a frame.
    fn update(&mut self) {
        self.doc.poll(POLL_BUDGET);
        if self.doc.is_loading() {
            self.loads_since.get_or_insert_with(web_time::Instant::now);
        } else if let Some(since) = self.loads_since.take() {
            self.update_took = Some(since.elapsed());
        }
        self.doc.poll_drag();
        let previewed = self.doc.dragging() && !self.doc.drag_released();
        if previewed && self.draft.as_ref().is_some_and(|d| Some(&d.path) != self.selected.as_ref()) {
            self.doc.cancel_drag();
        }
        self.contacts = self
            .doc
            .drag_report()
            .filter(|r| r.stopped)
            .into_iter()
            .flat_map(|r| &r.faces)
            .filter_map(|f| {
                let row = self.doc.table().find(&f.path)?;
                let def = self.doc.store().get(self.doc.table().definition(row));
                let mesh = def.mesh.as_ref()?;
                let face = mesh.faces.iter().position(|face| !f.reference.is_empty() && face.name == f.reference)?;
                Some((row, face as u32, Light::Contact))
            })
            .collect();
        let mut scene = self.scene.lock().expect("the scene lock");
        scene.update(&mut self.doc);
        scene.set_lit([&self.lights[..], &self.contacts].concat());
        let selected = self.selected_row();
        let path = selected.map(|r| self.doc.table().path(r));
        if self.shown.0 != path {
            scene.set_selection(self.doc.table(), selected.as_slice());
            self.shown.0 = path;
        }
        drop(scene);
        if self.fit_pending && self.bounds().is_some() && !self.doc.is_loading() {
            self.viewport.camera.fit_framed(self.bounds());
            self.fit_pending = false;
        }
        // The fields follow the selection, and its placement after an undo or a move.
        let local = selected.map(|r| (self.doc.table().path(r), self.doc.placed_local(r)));
        self.draft = match (local, self.draft.take()) {
            (Some((path, p)), Some(d))
                if d.path == path && (d.source == p || self.doc.dragging() && !self.holding()) =>
            {
                Some(d)
            }
            (Some((path, p)), _) => Some(PlacementDraft::of(path, &p)),
            (None, _) => None,
        };
    }

    /// What this pass hands the renderer: the meshes that arrived, and again those a
    /// discarded pass carried.
    fn frame(&mut self, ctx: &egui::Context, budget: DeviceBudget) -> AssemblyFrame {
        let pass = ctx.cumulative_pass_nr();
        let resend = ctx.current_pass_index() > 0 && self.outbox.sent_at.is_some_and(|p| p + 1 == pass);
        let (meshes, levels, generation) = {
            let mut scene = self.scene.lock().expect("the scene lock");
            (scene.take_new_meshes(MESHES_PER_FRAME), scene.take_new_levels(), scene.generation())
        };
        // A batch from before the scene was rebuilt names definitions by old numbers; the
        // rebuild queued every mesh again under the new ones.
        if !resend || self.outbox.generation != generation {
            self.outbox.meshes.clear();
            self.outbox.levels.clear();
            self.outbox.deviations.clear();
            self.outbox.generation = generation;
        }
        let store = self.doc.store();
        for d in meshes {
            if let Some(m) = store.get(d).mesh.clone() {
                self.outbox.deviations.push((d, store.get(d).deviations()));
                self.outbox.meshes.push((d, m));
            }
        }
        for (d, l) in levels {
            if let Some(m) = store.get(d).level_mesh(l).cloned() {
                self.outbox.levels.push((d, l, m));
            }
        }
        if !self.outbox.meshes.is_empty() || !self.outbox.levels.is_empty() {
            ctx.request_repaint();
        }
        self.outbox.sent_at = Some(pass);
        AssemblyFrame {
            scene: self.scene.clone(),
            generation,
            meshes: self.outbox.meshes.clone(),
            // The viewport sets the camera.
            view_proj: DMat4::IDENTITY,
            eye: DVec3::ZERO,
            detail: Detail::default(),
            levels: self.outbox.levels.clone(),
            deviations: self.outbox.deviations.clone(),
            budget,
            display: self.doc.assembly().viewport_state().map_or(self.viewport.display, |s| s.mode),
        }
    }
}

/// What opening and inserting may consult: the referenced documents folders, the
/// documents open, the revisions this session has seen, and the part's kernel for parts
/// without display data.
fn options(state: &AppState) -> OpenOptions {
    OpenOptions {
        search: crate::settings::file_locations().search_folders().to_vec(),
        open: documents(state),
        revisions: Some(state.revisions.clone()),
        display: Some(Arc::new(KernelSource::new(state.doc.kernel().clone()))),
        check_freshness: true,
        ..OpenOptions::default()
    }
}

/// The documents open in this session: the parts, then the files handed to the page. The
/// parts come first, so their unsaved edits count over a file held at an older revision. A page has
/// no folder to find a saved sub-assembly in, so there one that is open in a tab of its own counts too.
pub(crate) fn documents(state: &AppState) -> Vec<soliddraft_document::OpenDocument> {
    let parts = state.open_parts().into_iter().map(|part| part.document);
    let others = crate::tabs::assemblies(state).skip(1).filter(|s| cfg!(target_arch = "wasm32") && !s.doc.is_dirty());
    parts.chain(others.map(|s| s.doc.as_open())).chain(state.assembly.held.iter().cloned()).collect()
}

pub(crate) fn refresh(state: &mut AppState) {
    let open = documents(state);
    if let Some(session) = state.assembly.session.as_mut() {
        session.doc.refresh_references(open.clone());
    }
    state.assembly.last_open = open;
    state.assembly.last_part = Some(active_part(state));
}

fn active_part(state: &AppState) -> (DocumentId, DocumentId, ContentHash) {
    (state.doc.model().id(), state.doc.instance(), state.doc.digest())
}

/// Holds a part or assembly file handed to the page as an open document, its bytes in the
/// revision store, in place of an earlier one of the same document.
fn hold(state: &mut AppState, name: &str, bytes: &[u8]) -> Result<soliddraft_document::Identity, String> {
    let identity = soliddraft_document::identify(std::io::Cursor::new(bytes)).map_err(|e| format!("{name}: {e}"))?;
    if !matches!(identity.kind, DocKind::Part | DocKind::Assembly | DocKind::Mesh) {
        return Err(format!("{name}: a {} cannot be placed in an assembly", identity.kind));
    }
    state.revisions.record(identity.id, &identity.revision, bytes);
    state.assembly.held.retain(|d| d.id != identity.id);
    state.assembly.held.push(soliddraft_document::OpenDocument {
        id: identity.id,
        kind: identity.kind,
        path: Some(PathBuf::from(name)),
        revision: identity.revision.clone(),
    });
    Ok(identity)
}

/// Undoes or repeats the assembly's last step, returning its label. A file the page holds goes
/// back with it, unless another revision was handed over since.
pub(crate) fn step(state: &mut AppState, undo: bool) -> Option<String> {
    let s = state.assembly.session.as_mut()?;
    let label = if undo { s.doc.undo_label() } else { s.doc.redo_label() }?.to_owned();
    let changes = s.doc.held_changes(undo);
    let done = if undo { s.doc.undo() } else { s.doc.redo() };
    if !done {
        return None;
    }
    if changes.is_empty() {
        return Some(label);
    }
    let revision = |bytes: &[u8]| soliddraft_document::identify(std::io::Cursor::new(bytes)).ok().map(|i| i.revision);
    for change in changes {
        let now = state.assembly.held.iter().find(|d| d.id == change.document).map(|d| d.revision.clone());
        if now != change.from.as_deref().and_then(revision) {
            continue;
        }
        match change.to {
            Some(bytes) => {
                if let Err(why) = hold(state, &change.name, &bytes) {
                    state.note(why, NoteKind::Error);
                }
            }
            None => state.assembly.held.retain(|d| d.id != change.document),
        }
    }
    refresh(state);
    Some(label)
}

/// Holds the part and assembly files handed over with an assembly to open, so it finds
/// them. Other files are left out, and the note says so.
pub fn hold_all(state: &mut AppState, files: &[(String, Vec<u8>)]) {
    let refused: Vec<String> = files.iter().filter_map(|(name, bytes)| hold(state, name, bytes).err()).collect();
    if let Some(first) = refused.first() {
        state.note(first.clone(), NoteKind::Error);
    }
    refresh(state);
}

fn is_assembly(name: &str) -> bool {
    DocKind::of_path(std::path::Path::new(name)) == Some(DocKind::Assembly)
}

/// Opens uploaded files that hold assemblies. With one assembly it opens, the other files
/// held as the documents it places. With more than one, nothing opens yet: a parent
/// and the child assembly it places can arrive in either order, so the visitor chooses
/// which one opens, in the window [`show_choice`] draws.
pub fn open_uploaded(state: &mut AppState, mut files: Vec<(String, Vec<u8>)>) {
    let assemblies: Vec<usize> = (0..files.len()).filter(|&i| is_assembly(&files[i].0)).collect();
    match assemblies[..] {
        [] => {}
        [only] => {
            let (name, bytes) = files.remove(only);
            hold_all(state, &files);
            open_bytes(state, &name, bytes);
        }
        _ => state.assembly.choice = Some(files),
    }
}

/// Opens the uploaded assembly called `name` that the visitor chose, holding the other
/// files of its upload, the other assemblies among them, as documents it may place.
pub fn open_choice(state: &mut AppState, name: &str) {
    let Some(mut files) = state.assembly.choice.take() else { return };
    let Some(at) = files.iter().position(|(n, _)| n == name && is_assembly(n)) else {
        state.assembly.choice = Some(files);
        return;
    };
    let (name, bytes) = files.remove(at);
    hold_all(state, &files);
    open_bytes(state, &name, bytes);
}

/// The window that asks which of several uploaded assemblies opens. Closing it opens
/// none of them.
pub fn show_choice(ctx: &egui::Context, state: &mut AppState) {
    let Some(files) = &state.assembly.choice else { return };
    let names: Vec<String> = files.iter().map(|(n, _)| n.clone()).filter(|n| is_assembly(n)).collect();
    let mut open = true;
    let mut chosen = None;
    crate::look::dim_page(ctx);
    egui::Window::new("Open assembly").collapsible(false).resizable(false).in_middle(ctx).open(&mut open).show(
        ctx,
        |ui| {
            ui.label("These files hold more than one assembly. Choose the one to open.");
            ui.label("The other files stay available as the parts and subassemblies it places.");
            for name in &names {
                let button = ui.button(name);
                #[cfg(target_arch = "wasm32")]
                crate::web::show_control(format!("Open assembly: {name}"), button.rect);
                if button.clicked() {
                    chosen = Some(name.clone());
                }
            }
        },
    );
    if let Some(name) = chosen {
        open_choice(state, &name);
    } else if !open {
        state.assembly.choice = None;
        state.note("Opened nothing; open the files again to choose an assembly", NoteKind::Refused);
    }
}

/// Opens an assembly from the bytes of its file, called `name`, as the browser hands it
/// over. Its parts come from the documents held this session, or show as the copies the
/// file keeps.
pub fn open_bytes(state: &mut AppState, name: &str, bytes: Vec<u8>) {
    #[cfg(target_arch = "wasm32")]
    crate::documents_browser::remember(name, DocKind::Assembly, &bytes);
    state.note(format!("Opening {name}…"), NoteKind::Info);
    // Kept for Pack and Go, which packs the file as it was opened: the page has no folder.
    if let Ok(identity) = soliddraft_document::identify(std::io::Cursor::new(&bytes)) {
        if crate::tabs::show_document(state, identity.id, &identity.revision) {
            return;
        }
        state.revisions.record(identity.id, &identity.revision, &bytes);
    }
    let path = PathBuf::from(name);
    let opening = AssemblyDocument::open_bytes_in_background(bytes, Some(path.clone()), options(state));
    state.assembly.opening.push(Arriving::new(path, opening));
}

/// Places files handed to the page, by name and bytes, in the open assembly.
pub fn insert_bytes(state: &mut AppState, files: Vec<(String, Vec<u8>)>) {
    if state.assembly.session.is_none() {
        return state.note("Open or start an assembly to insert parts in", NoteKind::Refused);
    }
    insert(state, files.into_iter().map(|(name, bytes)| Placing::Bytes(name, bytes)).collect());
}

pub(crate) fn warning(def: &soliddraft_assembly::Definition) -> Option<String> {
    match (&def.state, &def.freshness) {
        (LoadState::Stale, _) => def.problem.clone(),
        _ if def.unsettled.is_some() => {
            def.unsettled.as_ref().map(|why| crate::geometry_message::for_user(&why.to_string()))
        }
        (_, Freshness::NewerAvailable { .. }) => Some("The part has changed; Update to use it".into()),
        (_, Freshness::Missing) => Some("The file cannot be found; the assembly shows its copy".into()),
        _ => None,
    }
}

fn from_part(state: &mut AppState) -> Result<(), String> {
    const SAVE_FIRST: &str = "Save the part before making an assembly of it";
    if state.doc.dirty {
        return Err(SAVE_FIRST.into());
    }
    // The browser places the part from its bytes: the page has no file to read it from.
    let part = if cfg!(target_arch = "wasm32") {
        let bytes = state.doc.model().to_bytes().map_err(|e| e.to_string())?;
        let name = format!("{}.{}", state.doc.file_name(), crate::file::EXTENSION);
        hold(state, &name, &bytes)?;
        Placing::Bytes(name, bytes)
    } else {
        Placing::File(state.doc.path.clone().ok_or(SAVE_FIRST)?)
    };
    let mut session = new_session(state, format!("{} assembly", state.doc.name));
    let placed = place(&mut session, &*state.revisions, &part, None)?;
    session.select(Some(placed));
    session.doc.finish_loading();
    show(state, session);
    refresh(state);
    Ok(())
}

/// Runs Update for the documents in `only`, or for every source; the others keep the
/// revisions they show. A refusal comes back as the report that says why.
pub(crate) fn update_sources(
    state: &mut AppState,
    only: Option<&[soliddraft_document::DocumentId]>,
) -> Result<RebuildReport, Box<RebuildReport>> {
    state.remember_unsaved();
    refresh(state);
    if let Some(why) = crate::behind::failed_below(state, only) {
        return Err(Box::new(RebuildReport { refusal: Some(why), ..RebuildReport::default() }));
    }
    let Some(session) = state.assembly.session.as_mut() else {
        let refusal = Some("no assembly is open".into());
        return Err(Box::new(RebuildReport { refusal, ..RebuildReport::default() }));
    };
    let exploded = session.doc.is_exploded();
    let report = match only {
        Some(ids) => session.doc.update_documents(ids),
        None => session.doc.rebuild(),
    };
    if report.refusal.is_some() {
        return Err(Box::new(report));
    }
    // An edit shows the parts assembled; this one leaves the view as the user has it. A view
    // whose steps are gone with their parts stays assembled.
    if exploded {
        let _ = session.doc.set_exploded(true);
    }
    session.update();
    session.update_took = Some(report.elapsed);
    if let Err(e) = keep_files(state, &report.files) {
        state.note(e, NoteKind::Error);
    }
    refresh(state);
    Ok(report)
}

/// Holds the files an operation made for an assembly without a folder. A page downloads them.
pub(crate) fn keep_files(state: &mut AppState, files: &[(PathBuf, Vec<u8>)]) -> Result<(), String> {
    let on_page = cfg!(target_arch = "wasm32");
    for (path, bytes) in files {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let file = [(name, bytes.clone())];
        if on_page {
            hold_all(state, &file);
            crate::platform::write_file(path, bytes)?;
        } else if members::no_folder(state) {
            members::hold_new(state, &file);
        } else {
            hold_all(state, &file);
        }
    }
    Ok(())
}

/// `said` with what else the user should know after it.
pub(crate) fn with_notes(said: impl Into<String>, notes: &[String]) -> String {
    notes.iter().fold(said.into(), |said, note| format!("{said}. {note}"))
}

/// Takes in the assemblies that finished opening, in the order they were asked for.
fn take_opened(state: &mut AppState, ctx: &egui::Context) {
    while let Some(opened) = state.assembly.opening.first().and_then(|first| first.opening.try_take()) {
        let Arriving { path, note, for_drawing, .. } = state.assembly.opening.remove(0);
        let (doc, scene) = match opened {
            Ok(opened) => opened,
            Err(e) => {
                state.note(format!("{}: {e}", path.display()), NoteKind::Error);
                continue;
            }
        };
        let drawing = for_drawing && state.drawing.is_active();
        if let Some(open) = crate::tabs::has_assembly(state, &doc) {
            if drawing {
                crate::tabs::take_in_hand(state, open)
            } else {
                crate::tabs::show(state, open)
            }
            continue;
        }
        let n = doc.assembly().components.len();
        let settled = doc.settled_on_open();
        show(state, AssemblySession::new(doc, scene));
        if drawing {
            crate::tabs::set_front(state, Tab::Drawing);
        }
        // One that is in no file yet cannot be opened again from the recent list.
        if state.assembly.session.as_ref().is_some_and(|s| s.doc.path().is_some()) {
            crate::file::remember(&path);
            state.recent = crate::file::recent();
            state.assembly.look_for_missing = true;
        }
        match note {
            // Something left out: the note links to the Import report.
            Some((note, NoteKind::Info)) => state.note_import(note, NoteKind::Info),
            Some((note, kind)) => state.note(note, kind),
            None if settled => state.note(
                "A sub-assembly has its parts elsewhere than when this was saved, so the mates on them were solved \
                 again. Save to keep that.",
                NoteKind::Info,
            ),
            None => state.note(format!("Opened {} · {n} component{}", path.display(), plural(n)), NoteKind::Ok),
        }
    }
    if !state.assembly.opening.is_empty() {
        ctx.request_repaint_after(Duration::from_millis(16));
    }
}

/// What goes on in an assembly whether it is looked at or not: its parts load and its checks run.
fn work_on(state: &mut AppState) {
    if let Some(s) = state.assembly.session.as_mut().filter(|s| s.doc.is_loading()) {
        s.update();
    }
    crate::interference::motion::poll(state);
    crate::interference::poll(state);
    crate::to_solid::poll(state);
    crate::assembly_files::blender::poll(state);
}

/// Runs once a frame before the panels: takes in the assemblies that finished opening, and brings
/// the one in hand up to date.
pub fn frame(state: &mut AppState, ctx: &egui::Context) {
    take_opened(state, ctx);
    if crate::tabs::assembly_states(state).skip(1).any(AssemblyState::is_working) {
        crate::tabs::each_waiting_assembly(state, work_on);
        ctx.request_repaint_after(Duration::from_millis(50));
    }
    #[cfg(target_arch = "wasm32")]
    if let Some(s) = state.assembly.session.as_mut().filter(|s| !s.doc.has_motion_host()) {
        let kernel = state.doc.kernel().clone();
        s.doc.set_motion_host(std::sync::Arc::new(crate::kernel_worker::MotionWorkers::new(ctx.clone(), kernel)));
    }
    crate::timeline::frame(state, ctx);
    if crate::interference::poll(state) {
        ctx.request_repaint_after(Duration::from_millis(50));
    }
    crate::mates::follow(state);
    if let Some(s) = state.assembly.session.as_mut() {
        s.update();
        // Said here for every command that places parts, after what the command says itself.
        if s.doc.take_reach_news()
            && let Some(said) = crate::mates::reached(&s.doc)
        {
            let just_now = state.note.as_ref().filter(|n| n.at.elapsed() < Duration::from_secs(1));
            let said = just_now.map_or_else(|| said.clone(), |n| format!("{}. {said}", n.text.trim_end_matches('.')));
            state.note(said, NoteKind::Info);
        }
        let Some(s) = state.assembly.session.as_mut() else { return };
        if s.doc.is_loading() || s.doc.drag_pending() || s.doc.clashes_pending() || s.doc.reach_pending() {
            ctx.request_repaint_after(Duration::from_millis(16));
        }
    }
    let part = active_part(state);
    // Another part opened: its in-context references are read afresh. Edits of the same part
    // do not ask, so undoing an update of its references stays undone. Another open copy of it
    // is no edit.
    match &state.assembly.last_part {
        Some((id, ..)) if *id != part.0 => state.assembly.context_check = true,
        None => state.assembly.context_check = true,
        Some((_, copy, revision)) if *copy == part.1 && *revision != part.2 => {
            crate::behind::part_edited(state, part.1);
        }
        _ => {}
    }
    state.assembly.last_part = Some(part);
    let open = documents(state);
    if state.assembly.last_open != open {
        // Loading checks every file against the documents that were open, away from this
        // thread, so an assembly just opened has nothing to read again here.
        let checked = state.assembly.session.as_ref().is_some_and(|s| s.doc.checked_against(&open));
        if checked {
            state.assembly.last_open = open;
        } else {
            refresh(state);
        }
    }
    crate::in_context::frame(state);
    if let Some((text, kind)) = state.assembly.context_note.take() {
        state.note(text, kind);
    }
    if state.assembly.context_check || crate::in_context::waited(state) {
        crate::in_context::follow(state);
    }
    #[cfg(target_arch = "wasm32")]
    crate::web::show_assembly(shown(state));
}

/// One component as [`shown`] lists it.
fn shown_component(s: &AssemblySession, r: OccurrenceIndex) -> serde_json::Value {
    let table = s.doc.table();
    let def = s.doc.store().get(table.definition(r));
    let local = table.local(r);
    let freshness = match &def.freshness {
        Freshness::Unchecked => "unchecked",
        Freshness::Current => "current",
        Freshness::NewerAvailable { .. } => "newer",
        Freshness::Missing => "missing",
    };
    let inside: Vec<serde_json::Value> =
        table.children(r).filter(|c| !table.flags(*c).has(Flags::REMOVED)).map(|c| shown_component(s, c)).collect();
    serde_json::json!({
        "path": table.path(r).to_string(),
        "label": s.doc.tree_label(r),
        "state": format!("{:?}", def.state),
        "freshness": freshness,
        "warning": warning(def),
        "problem": def.problem,
        "translation": local.translation.to_array(),
        "rotation": local.rotation.to_array(),
        "components": inside,
    })
}

/// The open assembly as the window shows it, as JSON, for browser checks: `{"open": false}`
/// with nothing open, else its `name`, whether it is `active`, `dirty`, `opening` another
/// or `loading`, each of the root's `components` (`path`, `label`, `state` and
/// `freshness` of what it places, a `warning` or `problem`, `translation` in millimetres
/// and `rotation` as `[x, y, z, w]`, and a subassembly's own `components` in the same
/// form), the `selected` component's path, the number of `mates` and their
/// `mate_names`, the `undo` step's label and depth, whether a checked `drag` is `pending` and
/// its last `report`, the window's last `note` (`text` and `kind`), the Mate panel's picks and error, the `file` it came from, the names of
/// the files `held` for it, the assemblies of an upload it is `choosing` between, whether
/// the Configurations panel is open (`configure_open`), the `configurations` by name and
/// the `active_configuration`, how many `explode_steps` it has and whether it is shown
/// `exploded` (a component's `translation` is then where the exploded view shows it), and what
/// the Motion panel is at (`timeline`).
pub fn shown(state: &AppState) -> serde_json::Value {
    let held: Vec<String> =
        state.assembly.held.iter().filter_map(|d| d.path.as_ref().map(|p| p.display().to_string())).collect();
    let opening = !state.assembly.opening.is_empty();
    let choosing: Vec<&str> =
        state.assembly.choice.iter().flatten().map(|(n, _)| n.as_str()).filter(|n| is_assembly(n)).collect();
    let Some(s) = state.assembly.session.as_ref() else {
        return serde_json::json!({ "open": false, "opening": opening, "held": held, "choosing": choosing });
    };
    let components: Vec<serde_json::Value> = s.components().into_iter().map(|r| shown_component(s, r)).collect();
    serde_json::json!({
        "open": true,
        "active": state.assembly.is_active(),
        "name": s.doc.name(),
        "file": s.doc.path().map(|p| p.display().to_string()),
        "dirty": s.doc.is_dirty(),
        "opening": opening,
        "loading": s.doc.is_loading(),
        "components": components,
        "selected": s.selected.as_ref().map(|p| p.to_string()),
        "pointed_at": s.viewport.on_something,
        "mates": s.doc.assembly().mates.len(),
        "controller": {
            "mates": s.doc.controller_mates(),
            "positions": s.doc.mate_controller().map(|c| c.positions.iter().map(|p| p.name.clone()).collect::<Vec<_>>()).unwrap_or_default(),
            "animating": s.animation.is_some(),
        },
        "mate_names": s.doc.assembly().mates.iter().map(|m| match m {
            soliddraft_assembly::MateEntry::Known(mate) => mate.name(),
            soliddraft_assembly::MateEntry::Future(kept) => kept["name"].as_str().unwrap_or_default(),
        }).collect::<Vec<_>>(),
        "undo": { "label": s.doc.undo_label(), "depth": s.doc.undo_depth() },
        "drag": { "pending": s.doc.drag_pending(), "report": s.doc.drag_report() },
        "note": state.note.as_ref().map(|n| serde_json::json!({ "text": n.text, "kind": format!("{:?}", n.kind) })),
        "mate_panel": {
            "open": state.assembly.mate.open,
            "a": state.assembly.mate.a.as_ref().map(picked_face),
            "b": state.assembly.mate.b.as_ref().map(picked_face),
            "error": state.assembly.mate.error,
            "type": state.assembly.mate.family.label(),
            "shown": s.doc.previewed(),
            "settled": !s.doc.reach_pending(),
        },
        "held": held,
        "choosing": choosing,
        "configure_open": state.assembly.configure.open,
        "configurations": s.doc.assembly().configurations.iter().map(|c| c.name.clone()).collect::<Vec<_>>(),
        "active_configuration": s.doc.assembly().active_configuration().map(|c| c.name.clone()),
        "explode_steps": s.doc.assembly().explode.len(),
        "exploded": s.doc.is_exploded(),
        "in_context": crate::in_context::shown(state),
        "timeline": crate::timeline::shown(state),
        "banner": crate::behind::notice(state, Shown::Assembly).map(|n| n.text()),
    })
}

/// Files dropped on the window: placed in the active assembly, or else the first one
/// that opens is opened.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub fn dropped(state: &mut AppState, files: Vec<PathBuf>) {
    // A STEP file opens as File > Open opens it, whichever document is active.
    if let Some(step) = files.iter().find(|p| crate::step_assembly::is_step(p)) {
        state.push(AppAction::Open(Some(step.clone())));
    } else if state.assembly.is_active() {
        let placeable: Vec<PathBuf> = files
            .into_iter()
            .filter(|p| matches!(DocKind::of_path(p), Some(DocKind::Part | DocKind::Assembly)))
            .collect();
        if placeable.is_empty() {
            state.note("Drop part or assembly files to insert them", NoteKind::Refused);
        } else {
            state.push(AppAction::Assembly(AssemblyAction::Insert(Some(placeable))));
        }
    } else if let Some(p) = files.into_iter().find(|p| DocKind::of_path(p).is_some()) {
        state.push(AppAction::Open(Some(p)));
    }
}

/// Shows an opened assembly in a tab of its own, as File > Open does once the assembly is read.
pub fn show_opened(state: &mut AppState, doc: AssemblyDocument, scene: Scene) {
    show(state, AssemblySession::new(doc, scene));
}

/// Shows a session in a tab of its own.
pub(crate) fn show(state: &mut AppState, mut session: AssemblySession) {
    session.viewport.scene = Some(state.viewport.scene.unwrap_or_else(|| crate::settings::view().scene));
    session.viewport.references = state.viewport.references;
    crate::tabs::arrive_assembly(state, session);
    members::keep_unsaved_of_open(state);
}

/// The name a new assembly takes: Assembly1, or the next number not open.
fn new_name(state: &AppState) -> String {
    let taken = |name: &String| crate::tabs::assemblies(state).any(|s| s.doc.name() == name);
    (1..).map(|n| format!("Assembly{n}")).find(|name| !taken(name)).expect("numbers do not run out")
}

fn new_session(state: &AppState, name: String) -> AssemblySession {
    let mut doc = AssemblyDocument::new_with(name, options(state));
    let scene = Scene::new(&mut doc);
    AssemblySession::new(doc, scene)
}

pub fn apply(state: &mut AppState, action: AssemblyAction) {
    // Whoever is at the window has to take hold of the parts afterwards, whichever command places
    // them. What tools and scripts do does not come this way.
    let window = |state: &mut AppState, on| {
        if let Some(s) = state.assembly.session.as_mut() {
            s.doc.set_in_window(on);
        }
    };
    window(state, true);
    act(state, action);
    window(state, false);
}

fn act(state: &mut AppState, action: AssemblyAction) {
    use AssemblyAction::{Configure, Cuts, Form, Interference, Mate, PartOps, Report};
    // Another panel takes the place of the Screws panel, and its picks with it.
    if matches!(action, Mate(_) | Form(_) | Interference(_) | Configure(_) | Report(_) | PartOps(_) | Cuts(_)) {
        state.assembly.screws = Default::default();
    }
    // Any assembly change may move a face an in-context reference follows.
    state.assembly.context_check = true;
    // A drag let go is part of what the action finds, but a click does not wait for it.
    let looks = matches!(
        action,
        AssemblyAction::Select(_)
            | AssemblyAction::Choose(_)
            | AssemblyAction::Show
            | AssemblyAction::ShowPart
            | AssemblyAction::Move
            | AssemblyAction::ZoomFit
    );
    if !looks && let Some(s) = state.assembly.session.as_mut() {
        s.doc.settle_drag();
    }
    match action {
        AssemblyAction::New => {
            let session = new_session(state, new_name(state));
            let name = session.doc.name().to_owned();
            show(state, session);
            state.note(format!("New assembly {name} · insert a part to start"), NoteKind::Info);
        }
        AssemblyAction::FromPart => {
            if let Err(e) = from_part(state) {
                state.note(e, NoteKind::Refused);
            }
        }
        AssemblyAction::SetColour(paths, appearance) => {
            if let Some(s) = state.assembly.session.as_mut()
                && let Err(error) = s.doc.set_colour(&paths, appearance)
            {
                state.note(error.to_string(), crate::state::NoteKind::Error);
            }
        }
        AssemblyAction::SetHidden(path, hidden) => {
            if let Some(s) = state.assembly.session.as_mut()
                && let Err(error) = s.doc.set_hidden(&[path], hidden)
            {
                state.note(error.to_string(), crate::state::NoteKind::Error);
            }
        }
        AssemblyAction::HideChosen(hidden) => {
            let paths = picked(state);
            if let Some(s) = state.assembly.session.as_mut()
                && let Err(error) = s.doc.set_hidden(&paths, hidden)
            {
                state.note(error.to_string(), NoteKind::Error);
            }
        }
        AssemblyAction::Isolate => {
            let paths = picked(state);
            let Some(s) = state.assembly.session.as_mut() else { return };
            match s.doc.isolate(&paths) {
                Ok(()) => state.note("Everything else is hidden · Show all parts brings it back", NoteKind::Info),
                Err(error) => state.note(error.to_string(), NoteKind::Error),
            }
        }
        AssemblyAction::ShowAll => {
            let Some(s) = state.assembly.session.as_mut() else { return };
            let hidden = s.doc.hidden();
            if let Err(error) = s.doc.set_hidden(&hidden, false) {
                state.note(error.to_string(), NoteKind::Error);
            } else if hidden.is_empty() {
                state.note("Every part is shown already", NoteKind::Refused);
            }
        }
        AssemblyAction::Move => {
            let a = &mut state.assembly;
            // The panels take the placement fields' room.
            a.close_panels();
            let push = a.physical_dynamics;
            if let Some(s) = a.session.as_mut() {
                s.type_placement = true;
                s.show_handle(true, push);
            }
            state.show_properties();
        }
        AssemblyAction::SetConfiguration(component, name) => {
            if let Some(s) = state.assembly.session.as_mut() {
                match s.doc.set_configuration(component, Some(&name)) {
                    Ok(done) => {
                        let messages = done.messages();
                        let kind =
                            if messages.is_empty() { crate::state::NoteKind::Ok } else { crate::state::NoteKind::Info };
                        let said: Vec<String> = [format!("Showing {name}")].into_iter().chain(messages).collect();
                        state.note(said.join("; "), kind);
                    }
                    Err(error) => state.note(error.to_string(), crate::state::NoteKind::Error),
                }
            }
        }
        AssemblyAction::Show => {
            if state.assembly.session.is_some() {
                crate::tabs::set_front(state, Tab::Assembly);
            }
        }
        AssemblyAction::ShowPart => crate::tabs::set_front(state, Tab::Viewport),
        // The window opens the part first (see app::dispatch), then starts the editing.
        AssemblyAction::EditPartInContext(_) | AssemblyAction::Sketch => {}
        AssemblyAction::ExitInContext => {
            if let Some(path) = crate::in_context::leave(state) {
                let newer = state.assembly.session.as_ref().and_then(|s| {
                    let r = s.doc.table().find(&path)?;
                    let def = s.doc.table().definition(r);
                    let fresh = matches!(s.doc.store().get(def).freshness, Freshness::NewerAvailable { .. });
                    s.doc.reference(def).and_then(|r| r.id).filter(|_| fresh)
                });
                // Saved edits come into the assembly at once, as SolidWorks shows them; the
                // other components keep the revisions they show.
                if let Some(id) = newer.filter(|_| !state.doc.dirty) {
                    let done = crate::behind::update_assembly(state, Some(&[id]));
                    crate::behind::brought(state, Shown::Assembly, done, Asked::ByNobody);
                }
            }
            if state.assembly.session.is_some() {
                crate::tabs::set_front(state, Tab::Assembly);
            }
        }
        AssemblyAction::Update => {
            let done = crate::behind::update_assembly(state, None);
            crate::behind::brought(state, Shown::Assembly, done, Asked::ByUser);
        }
        AssemblyAction::SetAutoUpdate(on) => {
            state.assembly.auto_update = Some(on);
            let mut documents = crate::settings::documents();
            documents.update_assemblies = on;
            if let Err(why) = crate::settings::save_documents(&documents) {
                state.note(format!("The setting was not saved: {why}"), NoteKind::Error);
            }
        }
        AssemblyAction::Mate(action) => crate::mates::apply(state, action),
        AssemblyAction::Form(action) => crate::subassembly::apply(state, action),
        AssemblyAction::SetFlexible(path, flexible) => {
            let Some(s) = state.assembly.session.as_mut() else { return };
            let done = s.doc.set_flexible(&path, flexible);
            // A refusal that names mates also fills the Mate panel's Conflicts list.
            let said = if flexible { "Subassembly is flexible" } else { "Subassembly is rigid" };
            crate::mates::report(state, done, said);
        }
        AssemblyAction::Interference(action) => crate::interference::apply(state, action),
        AssemblyAction::Configure(action) => crate::configurations::apply(state, action),
        AssemblyAction::Report(action) => crate::assembly_report::apply(state, action),
        AssemblyAction::PartOps(action) => crate::part_ops::apply(state, action),
        AssemblyAction::Cuts(action) => crate::assembly_cuts::apply(state, action),
        AssemblyAction::Screws(action) => crate::screws::apply(state, action),
        AssemblyAction::Timeline(action) => crate::timeline::apply(state, action),
        AssemblyAction::SetSuppressed(path, suppressed) => {
            let paths = path.map_or_else(|| picked(state), |path| vec![path]);
            match set_suppressed(state, &paths, suppressed) {
                Ok(said) => state.note(said, NoteKind::Ok),
                Err(e) => state.note(e, NoteKind::Error),
            }
        }
        AssemblyAction::SetFixed(path, fixed) => {
            let paths = path.map_or_else(|| picked(state), |path| vec![path]);
            match set_fixed(state, &paths, fixed) {
                Ok(()) => state.note(if fixed { "Fixed" } else { "Floating" }, NoteKind::Ok),
                Err(e) => state.note(e, NoteKind::Error),
            }
        }
        AssemblyAction::Delete(path) => {
            let paths = match (path, state.assembly.session.as_ref()) {
                (Some(path), _) => vec![path],
                (None, Some(s)) if !s.chosen.is_empty() => s.chosen.clone(),
                (None, Some(s)) => s.selected.iter().cloned().collect(),
                (None, None) => Vec::new(),
            };
            match delete_components(state, &paths) {
                Ok(()) => state.note("Deleted", NoteKind::Ok),
                Err(e) => state.note(e, NoteKind::Error),
            }
        }
        AssemblyAction::Files(action) => {
            use crate::assembly_files::FilesAction;
            // These refer to the assembly's file, so one that has none yet is saved first.
            let needs_file =
                matches!(action, FilesAction::MakeDrawing | FilesAction::PackAndGo | FilesAction::PackAndGoZip);
            if needs_file && members::no_folder(state) && !cfg!(target_arch = "wasm32") {
                apply(state, AssemblyAction::SaveAs);
                if members::no_folder(state) {
                    return state.note("Save the assembly to go on: this refers to its file", NoteKind::Refused);
                }
            }
            crate::assembly_files::apply(state, action);
        }
        AssemblyAction::Open(path) => {
            state.note(format!("Opening {}…", path.display()), NoteKind::Info);
            let opening = AssemblyDocument::open_in_background(&path, options(state));
            state.assembly.opening.push(Arriving::new(path, opening));
        }
        AssemblyAction::OpenModel(path) => {
            let opening = AssemblyDocument::open_in_background(&path, options(state));
            state.assembly.opening.push(Arriving { for_drawing: true, ..Arriving::new(path, opening) });
        }
        AssemblyAction::Insert(files) => {
            let Some(files) = files.or_else(|| {
                crate::platform::open_paths(
                    "Insert component",
                    "SolidDraft parts and assemblies",
                    &[crate::file::EXTENSION, ASSEMBLY_EXTENSION],
                )
            }) else {
                return;
            };
            insert(state, files.into_iter().map(Placing::File).collect());
        }
        AssemblyAction::Save(path) => save(state, path),
        AssemblyAction::SaveAs => {
            let Some(s) = state.assembly.session.as_ref() else { return };
            let name = format!("{}.{ASSEMBLY_EXTENSION}", members::offered_name(&s.doc));
            if let Some(path) =
                crate::platform::save_path("Save assembly", "SolidDraft assembly", ASSEMBLY_EXTENSION, &name)
            {
                save(state, Some(path));
            }
        }
        AssemblyAction::Select(path) => {
            // A click beside everything lets go of the timeline's too.
            state.assembly.timeline.selected = None;
            if let Some(s) = state.assembly.session.as_mut() {
                s.select(path);
            }
        }
        AssemblyAction::Choose(path) => {
            if let Some(s) = state.assembly.session.as_mut() {
                match s.chosen.iter().position(|p| *p == path) {
                    // A row taken away is not left selected.
                    Some(i) => {
                        s.chosen.remove(i);
                        s.selected = s.chosen.last().cloned();
                    }
                    None => {
                        s.chosen.push(path.clone());
                        s.selected = Some(path);
                    }
                }
            }
        }
        AssemblyAction::Place(path, placement) => {
            let checks = state.assembly.checks();
            let Some(s) = state.assembly.session.as_mut() else { return };
            let depth = s.doc.undo_depth();
            let result = checks
                .begin(&mut s.doc, path.clone())
                .map_err(|e| e.to_string())
                .and_then(|_| s.doc.preview_drag(placement).map_err(|e| e.to_string()))
                .and_then(|_| s.doc.commit_drag().map_err(|e| e.to_string()));
            if result.is_err() {
                s.doc.cancel_drag();
            }
            match result {
                Ok(()) if s.doc.drag_released() => s.leaving(&path, depth, true),
                Ok(()) => {
                    let (said, kind) = s.moved("Moved".into());
                    state.note(said, kind);
                }
                Err(e) => state.note(e, NoteKind::Error),
            }
        }
        AssemblyAction::MoveBy(value) => {
            let checks = state.assembly.checks();
            let Some(s) = state.assembly.session.as_mut() else { return };
            if let Some((said, kind)) = s.move_by(value, &checks) {
                state.note(said, kind);
            }
        }
        AssemblyAction::Undo | AssemblyAction::Redo => {
            if state.assembly.session.is_none() {
                return;
            }
            let undo = action == AssemblyAction::Undo;
            match step(state, undo) {
                Some(l) => state.note(format!("{} {l}", if undo { "Undid" } else { "Redid" }), NoteKind::Info),
                None => state.note(if undo { "Nothing to undo" } else { "Nothing to redo" }, NoteKind::Refused),
            }
        }
        AssemblyAction::ZoomFit => {
            if let Some(s) = state.assembly.session.as_mut() {
                let bounds = s.bounds();
                s.viewport.camera.fit_framed(bounds);
            }
        }
    }
}

/// What the status line says of the component just placed at `path`.
fn inserted(s: &AssemblySession, path: &OccurrencePath) -> String {
    let row = s.doc.table().find(path);
    format!("Inserted {}", row.map_or_else(|| path.to_string(), |row| s.doc.listed_label(row)))
}

/// A file to place: where it is, or, handed to the page, its name and bytes.
enum Placing {
    File(PathBuf),
    Bytes(String, Vec<u8>),
}

impl Placing {
    fn path(&self) -> &Path {
        match self {
            Placing::File(path) => path,
            Placing::Bytes(name, _) => Path::new(name),
        }
    }
}

/// Places the part `script` makes once more, when the open assembly already has it. Answers
/// whether it did.
pub(crate) fn place_again(state: &mut AppState, script: &str) -> Result<bool, String> {
    let Some(s) = state.assembly.session.as_mut() else { return Ok(false) };
    let Some((document, bytes)) = s.doc.part_made_by(script) else { return Ok(false) };
    place_there(state, document, &bytes)?;
    Ok(true)
}

/// Places a document the open assembly can find beside what is there.
pub(crate) fn place_there(state: &mut AppState, document: DocRef, bytes: &[u8]) -> Result<(), String> {
    let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
    let placed = put(s, document, bytes, None).map_err(|refusal| readable(&refusal))?;
    let said = inserted(s, &placed);
    s.select(Some(placed));
    s.fit_pending = true;
    state.note(said, NoteKind::Ok);
    Ok(())
}

/// A reference to the document in `bytes`, a file at `path` or one the app holds under that
/// name, as the open assembly stores it.
pub(crate) fn reference(state: &AppState, path: &Path, bytes: &[u8]) -> Result<DocRef, String> {
    let s = state.assembly.session.as_ref().ok_or("no assembly is open")?;
    let held = state.assembly.held.iter().any(|d| d.path.as_deref() == Some(path));
    let absolute = if held { path.to_path_buf() } else { std::path::absolute(path).map_err(|e| e.to_string())? };
    referred(s, &*state.revisions, &absolute, bytes)
}

/// Places each file in the open assembly, pinned at its revision now. The first
/// component goes at the origin and each later one beside what is there, along x. A file
/// handed to the page is held first, so the assembly finds it again.
fn insert(state: &mut AppState, files: Vec<Placing>) {
    let mut problems = Vec::new();
    let mut held = Vec::new();
    for file in files {
        match &file {
            Placing::Bytes(name, bytes) => match hold(state, name, bytes) {
                Ok(_) => held.push(file),
                Err(e) => problems.push(e),
            },
            Placing::File(_) => held.push(file),
        }
    }
    refresh(state);
    let revisions = state.revisions.clone();
    let Some(s) = state.assembly.session.as_mut() else { return };
    let mut placed = Vec::new();
    let files = held;
    for file in &files {
        match place(s, &*revisions, file, None) {
            Ok(path) => placed.push(path),
            Err(e) => problems.push(format!("{}: {}", file.path().display(), readable(&e))),
        }
    }
    if let Some(last) = placed.last() {
        s.select(Some(last.clone()));
        s.fit_pending = true;
    }
    match (placed.len(), problems.first()) {
        (_, Some(p)) => state.note(p.clone(), NoteKind::Error),
        (1, None) => {
            let said = inserted(s, &placed[0]);
            state.note(said, NoteKind::Ok)
        }
        (n, None) => state.note(format!("Inserted {n} components"), NoteKind::Ok),
    }
}

/// Places one file: reads it for its id and revision, hands its bytes to the revision
/// store so an assembly with no folder yet can show it, and places it at `placement`, or
/// beside what is there. A file handed to the page is referenced by its name.
fn place(
    s: &mut AssemblySession,
    revisions: &dyn soliddraft_document::RevisionStore,
    file: &Placing,
    placement: Option<Placement>,
) -> Result<OccurrencePath, String> {
    let (bytes, absolute) = match file {
        Placing::File(path) => {
            (std::fs::read(path).map_err(|e| e.to_string())?, std::path::absolute(path).map_err(|e| e.to_string())?)
        }
        Placing::Bytes(name, bytes) => (bytes.clone(), PathBuf::from(name)),
    };
    let r = referred(s, revisions, &absolute, &bytes)?;
    put(s, r, &bytes, placement)
}

/// A reference to the document in `bytes`, a file at `absolute`, whose bytes are kept so that
/// the assembly shows it before anything is saved.
fn referred(
    s: &AssemblySession,
    revisions: &dyn soliddraft_document::RevisionStore,
    absolute: &Path,
    bytes: &[u8],
) -> Result<DocRef, String> {
    let identity = soliddraft_document::identify(std::io::Cursor::new(bytes)).map_err(|e| e.to_string())?;
    if !matches!(identity.kind, DocKind::Part | DocKind::Assembly) {
        return Err(format!("a {} cannot be placed in an assembly", identity.kind));
    }
    revisions.record(identity.id, &identity.revision, bytes);
    let mut r = DocRef::new(identity.id, identity.kind, slashed(absolute), identity.revision);
    if let Some(here) = s.doc.path() {
        r.set_path(here, absolute);
    }
    Ok(r)
}

/// Places a document in the assembly: at `placement`, or beside what is there.
fn put(
    s: &mut AssemblySession,
    document: DocRef,
    bytes: &[u8],
    placement: Option<Placement>,
) -> Result<OccurrencePath, String> {
    // Beside what is there: the part's own box comes from its saved display data.
    s.doc.finish_loading();
    // Where it is, not where a mate that is not accepted shows it.
    let there = s.doc.placed_bounds(OccurrenceIndex::ROOT);
    let at = if s.components().is_empty() || there.is_empty() {
        DVec3::ZERO
    } else {
        let own_min = soliddraft_model::display::read(bytes, Level::Standard)
            .ok()
            .flatten()
            .map(|(m, _)| m.bounds().min.x)
            .unwrap_or(0.0);
        DVec3::new(there.max.x + INSERT_GAP - own_min, 0.0, 0.0)
    };
    let id = s.doc.insert(document, placement.unwrap_or(Placement::translation(at))).map_err(insert_refusal)?;
    Ok(OccurrencePath::root().child(soliddraft_assembly::Step::component(id)))
}

/// A refused insert as a tool reports it: a cycle is typed JSON naming the occurrence it
/// runs through; anything else is its message.
fn insert_refusal(e: soliddraft_assembly::EditError) -> String {
    match &e {
        soliddraft_assembly::EditError::Cycle(at) => {
            serde_json::json!({ "refused": "cycle", "message": e.to_string(), "cause": at }).to_string()
        }
        _ => e.to_string(),
    }
}

/// What a refusal says to people: its message when it is typed JSON.
fn readable(refusal: &str) -> String {
    serde_json::from_str::<serde_json::Value>(refusal)
        .ok()
        .and_then(|v| v["message"].as_str().map(str::to_owned))
        .unwrap_or_else(|| refusal.to_owned())
}

fn save(state: &mut AppState, path: Option<PathBuf>) {
    match save_file(state, path) {
        Ok(Some((saved, parts))) => state.note(members::saved_words(&saved, parts), NoteKind::Ok),
        Ok(None) => {}
        Err(e) => state.note(e, NoteKind::Error),
    }
}

/// Saves the open assembly to `path`, or to its own file, and says how many files went with
/// it. `None` when there is nothing to save, or no file yet and Save As was asked for
/// instead.
fn save_file(state: &mut AppState, path: Option<PathBuf>) -> Result<Option<(PathBuf, usize)>, String> {
    let Some(s) = state.assembly.session.as_ref() else { return Ok(None) };
    if path.is_none() && s.doc.path().is_none() {
        apply_save_as(state);
        return Ok(None);
    }
    let saved = members::save(state, path.as_deref())?;
    crate::file::remember(&saved.0);
    state.recent = crate::file::recent();
    Ok(Some(saved))
}

/// The component Edit part opens when none is named: the part the last click in the
/// view met, when it lies in the selected component (a click selects the root's
/// component, a sub-assembly for a part inside one), or else the selected component.
pub(crate) fn edit_target(s: &AssemblySession) -> Option<OccurrencePath> {
    let selected = s.selected.as_ref()?;
    match s.picked.as_ref() {
        Some(p) if p.path.starts_with(selected) => Some(p.path.clone()),
        _ => Some(selected.clone()),
    }
}

/// Brings what saving a part edited in context changed up the assembly that shows it:
/// each sub-assembly from the one holding the part up to the open assembly takes the
/// new revision of the document below it, and only that one, and is saved. Returns the
/// files written, innermost first, and what else the updates say. A refusal or a failed
/// write stops it and says why.
pub(crate) fn save_chain(state: &mut AppState, own: &OccurrencePath) -> Result<(Vec<PathBuf>, Vec<String>), String> {
    refresh(state);
    let s = state.assembly.session.as_ref().ok_or("no assembly is open")?;
    let table = s.doc.table();
    let mut row = table.find(own).ok_or("the part is no longer in the assembly")?;
    // The sub-assemblies between the open assembly and the part, outermost first.
    let mut subs = Vec::new();
    while let Some(parent) = table.parent(row).filter(|p| *p != OccurrenceIndex::ROOT) {
        subs.push(parent);
        row = parent;
    }
    subs.reverse();
    let mut notes = Vec::new();
    let (mut written, child) = save_subassemblies(state, &subs, &mut notes)?;
    let session = state.assembly.session.as_mut().ok_or("no assembly is open")?;
    let report = session.doc.update_documents(&[child]);
    if let Some(why) = report.refusal {
        if let Some(r) = report.mate_refusal.filter(|r| !r.mates.is_empty() || !r.free.is_empty()) {
            state.assembly.mate.conflict = Some(r);
        }
        return Err(why);
    }
    session.update();
    notes.extend(report.notes);
    keep_files(state, &report.files)?;
    refresh(state);
    match save_file(state, None)? {
        Some((saved, _)) => written.push(saved),
        None => return Err("the assembly has no file yet; choose where to save it".into()),
    }
    Ok((written, notes))
}

/// The file and id of each sub-assembly in `subs`, outermost first, each found from the file
/// that holds it.
#[cfg(not(target_arch = "wasm32"))]
fn sub_files(
    state: &AppState,
    subs: &[OccurrenceIndex],
) -> Result<Vec<(PathBuf, soliddraft_document::DocumentId)>, String> {
    let s = state.assembly.session.as_ref().ok_or("no assembly is open")?;
    let settings = crate::settings::file_locations();
    let mut holder = s.doc.path().map(Path::to_path_buf);
    let mut files = Vec::new();
    for &sub in subs {
        let reference = s.doc.reference(s.doc.table().definition(sub)).ok_or("a sub-assembly has no file")?;
        let found = soliddraft_document::Resolver::new(holder.as_deref())
            .with_open(documents(state))
            .with_search_folders(settings.search_folders())
            .resolve(reference);
        let file = found
            .target()
            .and_then(|t| t.path())
            .map(Path::to_path_buf)
            .ok_or_else(|| format!("could not find the sub-assembly {}", reference.path))?;
        let id = reference.id.ok_or_else(|| format!("{} has no document id", reference.path))?;
        files.push((file.clone(), id));
        holder = Some(file);
    }
    Ok(files)
}

/// The file of the sub-assembly at `path`, to open it. The browser has none.
pub(crate) fn file_of(state: &AppState, path: &OccurrencePath) -> Result<PathBuf, String> {
    const GONE: &str = "The sub-assembly is no longer there";
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (state, path);
        Err(GONE.replace("is no longer there", "cannot be opened from here. Open its file, update it and save it."))
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let table = state.assembly.session.as_ref().ok_or(GONE)?.doc.table();
        let mut subs = vec![table.find(path).ok_or(GONE)?];
        while let Some(parent) = table.parent(subs[0]).filter(|p| *p != OccurrenceIndex::ROOT) {
            subs.insert(0, parent);
        }
        sub_files(state, &subs)?.pop().map(|(file, _)| file).ok_or_else(|| GONE.into())
    }
}

/// Updates and saves each sub-assembly in `subs`, innermost first, each taking only the
/// new revision of the document below it. Returns the files written and the document the
/// open assembly takes next: the outermost sub-assembly, or the part itself.
#[cfg(not(target_arch = "wasm32"))]
fn save_subassemblies(
    state: &mut AppState,
    subs: &[OccurrenceIndex],
    notes: &mut Vec<String>,
) -> Result<(Vec<PathBuf>, soliddraft_document::DocumentId), String> {
    let mut child = state.doc.model().id();
    let mut written = Vec::new();
    if subs.is_empty() {
        return Ok((written, child));
    }
    for (file, id) in sub_files(state, subs)?.into_iter().rev() {
        let mut doc = AssemblyDocument::open(&file, options(state)).map_err(|e| format!("{}: {e}", file.display()))?;
        let report = doc.update_documents(&[child]);
        if let Some(why) = report.refusal {
            return Err(format!("{}: {why}", file.display()));
        }
        notes.extend(report.notes);
        let saved = doc.save(None).map_err(|e| format!("cannot save {}: {e}", file.display()))?;
        if let Ok(bytes) = std::fs::read(&saved) {
            state.revisions.record(id, &doc.revision(), &bytes);
        }
        written.push(saved);
        child = id;
    }
    refresh(state);
    Ok((written, child))
}

/// The browser holds sub-assemblies as uploads with no file to write back.
#[cfg(target_arch = "wasm32")]
fn save_subassemblies(
    state: &mut AppState,
    subs: &[OccurrenceIndex],
    notes: &mut Vec<String>,
) -> Result<(Vec<PathBuf>, soliddraft_document::DocumentId), String> {
    let _ = notes;
    if subs.is_empty() {
        return Ok((Vec::new(), state.doc.model().id()));
    }
    Err("A sub-assembly cannot be saved from here in the browser, so open it, press Update and save it.".into())
}

fn apply_save_as(state: &mut AppState) {
    state.push(AppAction::Assembly(AssemblyAction::SaveAs));
}

/// A face picked for a mate, as the view's state reports it: its part by component id, or by
/// path inside a subassembly.
fn picked_face(p: &crate::mates::MatePick) -> serde_json::Value {
    let part = match p.path.steps() {
        [step] if step.member.is_none() => serde_json::json!(step.component),
        _ => serde_json::json!(p.path),
    };
    serde_json::json!({ "component": part, "face": p.label })
}

/// How many ways the parts can still move.
fn freedoms(n: usize) -> String {
    format!("{n} degree{} of freedom left", plural(n))
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// The assembly tab: the viewport with the assembly's parts.
pub fn viewport(ui: &mut egui::Ui, state: &mut AppState) {
    let checks = state.assembly.checks();
    let screwing = state.assembly.screws.open;
    let picking = screwing
        || state.assembly.cuts.open.is_some()
        || state.assembly.part_ops.open == Some(crate::part_ops::Operation::Mirror);
    // A panel that takes faces or parts has the pointer to itself.
    let allowed = !picking && !state.assembly.mate.open && !state.assembly.form.open && !state.measure.open;
    let nav = &state.navigation;
    let Some(s) = state.assembly.session.as_mut() else { return };
    let ctx = ui.ctx().clone();
    let area = s.viewport.assembly_area(ui);
    if !allowed {
        s.show_handle(false, checks.push);
    }
    let (taken, said) = s.follow_pointer(ui, &area, &grab::Rules { allowed, checks });
    if s.holding() {
        state.assembly.timeline.selected = None;
    }
    let frame = s.frame(&ctx, state.graphics_device.display_budget);
    let hover_label = s.pointed.take().or_else(|| s.pointer_label(ui, allowed));
    let empty = s.components().is_empty();
    // While a click picks for a panel, a right-click must not change what the panel is for.
    s.viewport.context_menus = !picking;
    let events = s.viewport.show_assembly(ui, &area, frame, hover_label.as_deref(), nav, taken);
    if events.worked {
        state.form_bar.wake();
    }
    #[cfg(target_arch = "wasm32")]
    crate::web::show_assembly_view(&s.viewport.camera, s.viewport.rect);
    let picked = |s: &AssemblySession, texel: Option<[u32; 2]>| {
        let scene = s.scene.lock().expect("the scene lock");
        texel.and_then(|t| scene.decode(t)).map(|p| p.occurrence)
    };
    // While Measure is open it lights the face or edge under the pointer and takes the click.
    let measuring = state.measure.open;
    let mate_open = state.assembly.mate.open;
    let mirroring = state.assembly.part_ops.open == Some(crate::part_ops::Operation::Mirror);
    let cutting = state.assembly.cuts.open.is_some();
    let rect = s.viewport.rect;
    // A tool lights what it would take on a click; without one, that is the whole part.
    let on = |s: &AssemblySession, texel: Option<[u32; 2]>, at: Option<egui::Pos2>| {
        let seen = texel.and_then(|t| s.scene.lock().expect("the scene lock").decode(t));
        match at {
            Some(at) if mate_open || screwing => crate::mates::pick::under(s, seen, at, rect),
            _ => {
                let face = seen.and_then(|p| Some((p.occurrence, p.face?)));
                face.map(|(row, face)| crate::mates::pick::Under::Face { row, face }).into_iter().collect()
            }
        }
    };
    let taking = !measuring && (mate_open || mirroring || cutting || screwing);
    let pointer = s.viewport.pointer.filter(|_| taking);
    let front = if pointer.is_some() { on(s, events.hover_texel, pointer).first().copied() } else { None };
    let held = || state.assembly.mate.picks().filter(|_| mate_open);
    s.lights = crate::mates::pick::lights(s, held(), front);
    s.scene.lock().expect("the scene lock").set_lit([&s.lights[..], &s.contacts].concat());
    crate::mates::pick::paint(ui.painter(), s, rect, held(), front);
    s.pointed = front.map(|front| crate::mates::pick::words(s, front));
    let hovered = picked(s, events.hover_texel).filter(|_| !taking && !measuring);
    let hovered_path = hovered.map(|r| s.doc.table().path(r));
    if hovered_path != s.shown.1 {
        s.scene.lock().expect("the scene lock").set_hover(s.doc.table(), hovered);
        s.shown.1 = hovered_path;
    }
    let mut actions = Vec::new();
    if let Some(texel) = events.clicked_texel.filter(|_| !measuring) {
        let row = picked(s, texel);
        // A click names the face under it; with the Mate panel open it also picks it.
        let face = texel.and_then(|t| s.scene.lock().expect("the scene lock").decode(t));
        s.picked = face.map(|f| s.doc.selection(&f));
        state.assembly.solids.chosen_again();
        if let Some(selection) = s.picked.clone().filter(|_| mirroring)
            && let Some(name) = selection.face
        {
            actions.push(AppAction::Assembly(AssemblyAction::PartOps(crate::part_ops::PartOpsAction::PickFace(
                selection.path,
                name,
            ))));
        }
        if cutting
            && let Some(selection) = s.picked.clone()
            && let Some(pos) = ctx.input(|i| i.pointer.interact_pos())
        {
            let (origin, dir) = s.viewport.camera.ray(pos, rect);
            let ray = |v: glam::Vec3| v.as_dvec3().to_array();
            actions.push(AppAction::Assembly(AssemblyAction::Cuts(crate::assembly_cuts::CutAction::Pick(
                selection.path,
                ray(origin),
                ray(dir),
            ))));
        }
        if mate_open || screwing {
            let pos = ctx.input(|i| i.pointer.interact_pos());
            let found = on(s, texel, pos);
            let hit = !found.is_empty();
            let offered: Vec<_> =
                found.into_iter().filter_map(|u| crate::mates::pick::named(s, &state.doc, u)).collect();
            if let Some(pos) = pos.filter(|_| hit && screwing) {
                let look = s.viewport.camera.ray(pos, rect).1.as_dvec3().to_array();
                let take = crate::screws::ScrewAction::Take(offered, look);
                actions.push(AppAction::Assembly(AssemblyAction::Screws(take)));
            } else if hit {
                actions.push(AppAction::Assembly(AssemblyAction::Mate(crate::mates::MateAction::Take(offered))));
            }
        }
        // A click selects the root's component the part belongs to, as SolidWorks does.
        let top = row.map(|mut r| {
            while let Some(p) = s.doc.table().parent(r).filter(|p| *p != OccurrenceIndex::ROOT) {
                r = p;
            }
            s.doc.table().path(r)
        });
        // A tool that takes faces takes the click: it chooses no part.
        if !taking {
            actions.push(AppAction::Assembly(AssemblyAction::Select(top)));
        }
    }
    if events.context_position.is_some() {
        let met = events.context_texel.and_then(|t| s.scene.lock().expect("the scene lock").decode(t));
        let met = met.map(|met| s.doc.selection(&met));
        s.aim_in_view(met);
        state.assembly.timeline.selected = None;
    }
    let target = match s.selected {
        Some(_) => crate::context_menu::Target::Component,
        None => crate::context_menu::Target::Assembly,
    };
    crate::part_ops::preview::paint(ui, &mut state.assembly.part_ops, s, rect);
    crate::screws::panel::paint(ui.painter(), &mut state.assembly.screws, s, rect);
    crate::assembly_cuts::panel::paint(ui.painter(), &state.assembly.cuts, s, rect);
    s.paint_handle(ui, checks.push);
    if let Some(v) = events.set_view {
        s.viewport.camera.set_view(v);
    }
    if events.fit {
        actions.push(AppAction::Assembly(AssemblyAction::ZoomFit));
    }
    if let Some(d) = events.set_display {
        actions.push(AppAction::SetDisplay(d));
    }
    if events.toggle_projection {
        s.viewport.camera.orthographic = !s.viewport.camera.orthographic;
    }
    for a in actions {
        state.push(a);
    }
    if let Some((text, kind)) = said {
        state.note(text, kind);
    }
    crate::precision::mark(ui, state);
    if let Some(response) = &events.context_response {
        crate::context_menu::show_at(state, response, target, None, events.context_position, events.context_ring);
    }
    if measuring {
        crate::measure::components::frame(ui, state, &events);
    }
    crate::configurations::handles::show(ui, state);
    crate::behind::show(ui, state, Shown::Assembly, rect);
    let dropping = ctx.input(|i| !i.raw.hovered_files.is_empty());
    if empty || dropping {
        let text = if dropping {
            "Drop to insert the parts"
        } else {
            "Insert component, or drop part files here, to place parts"
        };
        let painter = ui.painter().with_clip_rect(rect);
        let mut job = egui::text::LayoutJob::simple(
            text.to_owned(),
            theme::font_medium(theme::text::BODY),
            theme::muted(),
            (rect.width() - 40.0).max(1.0),
        );
        job.halign = egui::Align::Center;
        let galley = painter.layout_job(job);
        let r = Rect::from_center_size(rect.center(), galley.size() + vec2(28.0, 14.0));
        painter.rect_filled(r, egui::CornerRadius::same(99), theme::hud_bg());
        painter.rect_stroke(r, egui::CornerRadius::same(99), Stroke::new(1.0, theme::line()), egui::StrokeKind::Inside);
        painter.galley(r.center() - galley.rect.center().to_vec2(), galley, theme::muted());
    }
}

/// The assembly tree: the assembly, then a row per component; a sub-assembly opens to
/// show its own.
pub fn tree(ui: &mut egui::Ui, state: &mut AppState) {
    let Some(s) = state.assembly.session.as_mut() else { return };
    let (head, header) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
    ui.painter().text(
        pos2(head.left() + 12.0, head.center().y),
        Align2::LEFT_CENTER,
        s.title(),
        theme::font_semibold(theme::text::BODY),
        theme::ink(),
    );
    let counts = s.doc.table().counts();
    let (status, color) = if s.doc.is_loading() {
        ("Loading…".to_owned(), theme::muted())
    } else {
        let failed = s.doc.store().counts()[5];
        if failed > 0 {
            (format!("{failed} not loaded"), theme::error())
        } else {
            (format!("{} part{}", counts.parts, plural(counts.parts)), theme::ok())
        }
    };
    ui.painter().text(
        pos2(head.right() - 12.0, head.center().y),
        Align2::RIGHT_CENTER,
        status,
        theme::font_medium(theme::text::SMALL),
        color,
    );
    ui.painter().hline(head.x_range(), head.bottom() - 0.5, Stroke::new(1.0, theme::line()));
    let mut actions = Vec::new();
    let mut error = None;
    let mut right_clicked = None;
    let footed = crate::tree::has_foot(ui);
    let mut settings = |ui: &mut egui::Ui, s: &mut AssemblySession, actions: &mut Vec<AppAction>| {
        error = crate::display_states::show_assembly(ui, s).err();
        assembly_appearances(ui, s, actions);
    };
    if footed {
        crate::tree::view_settings(ui, |ui| settings(ui, s, &mut actions));
    }
    egui::ScrollArea::vertical().id_salt("assembly_tree").auto_shrink([false, false]).show(ui, |ui| {
        ui.add_space(4.0);
        let selected = s.selected_row();
        let root = s.doc.name().to_owned();
        let r = row(ui, RowSpec { icon: Icon::Tree, name: &root, selected: selected.is_none(), ..RowSpec::plain() });
        if r.clicked() {
            actions.push(AppAction::Assembly(AssemblyAction::Select(None)));
        }
        if r.secondary_clicked() {
            right_clicked = Some((None, r.interact_pointer_pos()));
        }
        let components = s.components();
        crate::look::fold(format!("Components ({})", components.len())).default_open(true).show(ui, |ui| {
            let mut stack: Vec<(OccurrenceIndex, u8)> = components.into_iter().rev().map(|r| (r, 0)).collect();
            while let Some((r, indent)) = stack.pop() {
                let definition = s.doc.table().definition(r);
                let configuration = s.doc.shown_configuration(definition);
                let table = s.doc.table();
                let flags = table.flags(r);
                let path = table.path(r);
                let def = s.doc.store().get(table.definition(r));
                let sub = flags.has(Flags::ASSEMBLY);
                let open = sub && s.expanded.contains(&path);
                let name = s.doc.tree_label(r);
                let problem = match (&def.state, &def.freshness) {
                    (LoadState::Failed, _) => Some(def.problem.clone().unwrap_or_else(|| "Not loaded".into())),
                    _ => None,
                };
                let warn = warning(def);
                let sub_text = match (flags.has(Flags::HIDDEN_SELF), sub && s.doc.is_flexible(&path)) {
                    (true, true) => "hidden, flexible",
                    (true, false) => "hidden",
                    (false, true) => "flexible",
                    (false, false) => "",
                };
                let chosen = s.chosen.contains(&path);
                let name = match &configuration {
                    Some(shown) => format!("{name} ({})", shown.name),
                    None => name,
                };
                let resp = row(
                    ui,
                    RowSpec {
                        indent,
                        fixed: s.doc.is_fixed(&path),
                        chevron: sub.then_some(open),
                        icon: if sub { Icon::Tree } else { Icon::Extrude },
                        name: &name,
                        sub: sub_text,
                        selected: Some(r) == selected || chosen,
                        dim: flags.has(Flags::HIDDEN) || flags.has(Flags::SUPPRESSED),
                        error: problem.as_deref(),
                        warn: warn.as_deref(),
                        suppressed: flags.has(Flags::SUPPRESSED_SELF),
                        ..RowSpec::plain()
                    },
                );
                #[cfg(target_arch = "wasm32")]
                crate::web::show_control(&name, resp.rect);
                if !sub && resp.double_clicked() {
                    actions.push(AppAction::OpenComponentPart(path.clone()));
                } else if resp.clicked() {
                    // A row names the part, not a face of it.
                    s.picked = None;
                    if sub
                        && resp
                            .interact_pointer_pos()
                            .is_some_and(|p| p.x < resp.rect.left() + 18.0 + indent as f32 * 20.0)
                    {
                        if !s.expanded.remove(&path) {
                            s.expanded.insert(path.clone());
                        }
                    } else if ui.input(|i| i.modifiers.command) {
                        actions.push(AppAction::Assembly(AssemblyAction::Choose(path.clone())));
                    } else {
                        actions.push(AppAction::Assembly(AssemblyAction::Select(Some(path.clone()))));
                    }
                }
                if resp.secondary_clicked() {
                    right_clicked = Some((Some(path.clone()), resp.interact_pointer_pos()));
                }
                if open {
                    let children: Vec<OccurrenceIndex> =
                        table.children(r).filter(|c| !table.flags(*c).has(Flags::REMOVED)).collect();
                    stack.extend(children.into_iter().rev().map(|c| (c, indent + 1)));
                }
            }
        });
        let assembly = s.doc.assembly();
        let waiting = s.doc.waiting_mates();
        crate::look::fold(format!("Mates ({})", assembly.mates.len())).default_open(true).show(ui, |ui| {
            for entry in &assembly.mates {
                match entry.known() {
                    Some(mate) if assembly.unresolved_mates.contains(&mate.id()) => {
                        let why = "A replaced part has no such face or edge. Delete the mate and make it again.";
                        let spec = RowSpec {
                            icon: Icon::Relation,
                            name: mate.name(),
                            sub: "needs fixing",
                            warn: Some(why),
                            ..RowSpec::plain()
                        };
                        let resp = row(ui, spec).on_hover_text(why);
                        mate_menu(&resp, mate, &mut actions, false);
                    }
                    Some(mate) if waiting.contains(&mate.id()) => {
                        let why = "It holds nothing while a part of it is suppressed.";
                        let spec = RowSpec {
                            icon: Icon::Relation,
                            name: mate.name(),
                            sub: "part suppressed",
                            dim: true,
                            ..RowSpec::plain()
                        };
                        let resp = row(ui, spec).on_hover_text(why);
                        mate_menu(&resp, mate, &mut actions, true);
                    }
                    Some(mate) => {
                        let off =
                            s.doc.known_solver().is_some_and(|solver| solver.broken.iter().any(|b| b == mate.name()));
                        let value = crate::mates::edit::value(assembly, mate).unwrap_or_default();
                        let spec = RowSpec { icon: Icon::Relation, name: mate.name(), sub: &value, ..RowSpec::plain() };
                        let why = "Its parts are not where the mate asks.";
                        let resp = match off {
                            true => row(ui, RowSpec { sub: "does not hold", error: Some(why), ..spec }),
                            false => row(ui, spec),
                        };
                        if resp.double_clicked() {
                            actions.push(AppAction::Assembly(AssemblyAction::Mate(MateAction::Edit(mate.id()))));
                        }
                        mate_menu(&resp, mate, &mut actions, true);
                    }
                    None => {
                        ui.label("A mate this version cannot read");
                    }
                }
            }
        });
        crate::look::fold(format!("Assembly features ({})", assembly.patterns.len() + assembly.cuts.len()))
            .default_open(true)
            .show(ui, |ui| {
                cut_rows(ui, &s.doc, &mut actions);
                for pattern in &assembly.patterns {
                    let name = pattern.name.clone().unwrap_or_else(|| format!("Pattern {}", pattern.id.0));
                    let resp = row(ui, RowSpec { icon: Icon::LinearPattern, name: &name, ..RowSpec::plain() });
                    let edit =
                        crate::part_ops::PartOpsAction::Open(crate::part_ops::Operation::EditPattern(pattern.id));
                    if resp.clicked() {
                        actions.push(AppAction::Assembly(AssemblyAction::PartOps(edit.clone())));
                    }
                    menu::context(&resp, &name, |ui| {
                        if Row::new(Icon::Pencil, "Edit pattern").lead().show(ui) {
                            actions.push(AppAction::Assembly(AssemblyAction::PartOps(edit.clone())));
                        }
                        menu::line(ui);
                        if Row::new(Icon::Close, "Delete pattern").danger(true).show(ui) {
                            let delete = crate::part_ops::PartOpsAction::DeletePattern(pattern.id);
                            actions.push(AppAction::Assembly(AssemblyAction::PartOps(delete)));
                        }
                    });
                }
            });
        if !footed {
            ui.add_space(6.0);
            settings(ui, s, &mut actions);
        }
    });
    let at = right_clicked.and_then(|(path, at)| {
        s.aim_at_row(path);
        at
    });
    let target = match s.selected {
        Some(_) => crate::context_menu::Target::Component,
        None => crate::context_menu::Target::Assembly,
    };
    if at.is_some() {
        state.assembly.timeline.selected = None;
    }
    // One menu for every row, kept by the header, which is always there.
    crate::context_menu::show_at(state, &header, target, None, at, false);
    if let Some(error) = error {
        state.note(error, crate::state::NoteKind::Error);
    }
    for a in actions {
        state.push(a);
    }
}

/// What a right-click on a mate's row offers. One that has lost a face cannot be edited.
fn mate_menu(resp: &egui::Response, mate: &soliddraft_assembly::Mate, actions: &mut Vec<AppAction>, whole: bool) {
    use soliddraft_assembly::Alignment;
    let mut ask = |action| actions.push(AppAction::Assembly(AssemblyAction::Mate(action)));
    menu::context(resp, mate.name(), |ui| {
        let editable = whole && crate::mates::edit::editable(mate);
        if editable && Row::new(Icon::Pencil, "Edit mate").lead().show(ui) {
            ask(MateAction::Edit(mate.id()));
        }
        let sided = mate.sided();
        if sided && Row::new(Icon::Mirror, "Flip direction").show(ui) {
            ask(MateAction::FlipSide(mate.name().to_owned(), !mate.flipped()));
        }
        if let Some(now) = mate.alignment() {
            let other = if now == Alignment::Aligned { Alignment::Opposed } else { Alignment::Aligned };
            if Row::new(Icon::Mirror, if sided { "Turn over" } else { "Flip direction" }).show(ui) {
                ask(MateAction::Flip(mate.name().to_owned(), other));
            }
        }
        if editable || sided || mate.alignment().is_some() {
            menu::line(ui);
        }
        if Row::new(Icon::Trash, "Delete mate").danger(true).show(ui) {
            ask(MateAction::Delete(mate.name().to_owned()));
        }
    });
}

pub(crate) enum ComponentPart {
    Current,
    #[cfg(not(target_arch = "wasm32"))]
    File(PathBuf),
    /// Held for the session: its name and bytes.
    Held(String, Vec<u8>),
}

/// The document of the part the occurrence at `path` shows.
pub(crate) fn component_document(state: &AppState, path: &OccurrencePath) -> Option<soliddraft_document::DocumentId> {
    let session = state.assembly.session.as_ref()?;
    let row = session.doc.table().find(path)?;
    session.doc.reference(session.doc.table().definition(row)).filter(|r| r.kind == DocKind::Part)?.id
}

pub(crate) fn component_part(state: &AppState, path: &OccurrencePath) -> Result<ComponentPart, String> {
    let session = state.assembly.session.as_ref().ok_or("Open an assembly first.")?;
    let table = session.doc.table();
    let row = table.find(path).ok_or("The component is no longer in the assembly.")?;
    let def = table.definition(row);
    let reference =
        session.doc.reference(def).filter(|r| r.kind == DocKind::Part).ok_or("The component has no source part.")?;
    if reference.id == Some(state.doc.model().id()) {
        return Ok(ComponentPart::Current);
    }
    #[cfg(not(target_arch = "wasm32"))]
    if let Some((name, bytes)) = reference.id.and_then(|id| members::unsaved_part(state, id)) {
        return Ok(ComponentPart::Held(name, bytes));
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let settings = crate::settings::file_locations();
        let source_path = Path::new(&reference.path);
        let referencing = session.doc.path().or_else(|| source_path.is_absolute().then_some(source_path));
        let resolution = soliddraft_document::Resolver::new(referencing)
            .with_open(documents(state))
            .with_search_folders(settings.search_folders())
            .resolve(reference);
        resolution
            .target()
            .and_then(|target| target.path())
            .map(|path| ComponentPart::File(path.to_owned()))
            .ok_or_else(|| format!("Could not find source part {}", reference.path))
    }
    #[cfg(target_arch = "wasm32")]
    {
        let held = state.assembly.held.iter().find(|doc| Some(doc.id) == reference.id);
        let id = reference.id.ok_or("Upload the source part with the assembly first.")?;
        let revision = held.map_or(&reference.pinned, |doc| &doc.revision);
        let bytes = state
            .revisions
            .fetch(id, revision)
            .map_err(|_| format!("Upload {} to open the source part.", reference.path))?;
        let name = held
            .and_then(|doc| doc.path.as_ref())
            .and_then(|path| path.file_name())
            .map_or_else(|| reference.path.clone(), |name| name.to_string_lossy().into_owned());
        Ok(ComponentPart::Held(name, bytes))
    }
}

/// The cuts and hole series in the tree: a click opens one, the right-click menu the rest.
fn cut_rows(ui: &mut egui::Ui, doc: &AssemblyDocument, actions: &mut Vec<AppAction>) {
    use crate::assembly_cuts::CutAction;
    let mut ask = |action| actions.push(AppAction::Assembly(AssemblyAction::Cuts(action)));
    for cut in &doc.assembly().cuts {
        let stale = doc.cut_out_of_date(cut.id);
        let problem = doc.cut_results().iter().any(|r| r.cut == cut.id && r.problem.is_some());
        let (sub, warn) = match (cut.suppressed, stale, problem) {
            (true, _, _) => ("suppressed", None),
            (_, true, _) => ("parts moved", Some("Its parts moved. Update the cut.")),
            (_, _, true) => ("", Some("It could not cut every part. Edit the cut to see why.")),
            _ => ("", None),
        };
        let spec = RowSpec {
            icon: Icon::Cut,
            name: &cut.name,
            sub,
            dim: cut.suppressed,
            suppressed: cut.suppressed,
            warn,
            ..RowSpec::plain()
        };
        let resp = row(ui, spec);
        if resp.clicked() {
            ask(CutAction::Edit(cut.id));
        }
        menu::context(&resp, &cut.name, |ui| {
            if Row::new(Icon::Pencil, "Edit cut").lead().show(ui) {
                ask(CutAction::Edit(cut.id));
            }
            let words = if cut.suppressed { "Unsuppress here" } else { "Suppress here" };
            if Row::new(Icon::Check, words).show(ui) {
                ask(CutAction::Suppress(cut.id, !cut.suppressed));
            }
            if cut.is_holes() && !cut.suppressed && !cfg!(target_arch = "wasm32") {
                let words = if cut.written.is_some() { "Update holes in parts" } else { "Write holes into parts" };
                if Row::new(Icon::Open, words).show(ui) {
                    ask(CutAction::Write(cut.id));
                }
            }
            menu::line(ui);
            if Row::new(Icon::Close, "Delete cut").danger(true).show(ui) {
                ask(CutAction::Delete(cut.id));
            }
        });
    }
}

/// The root component at `path`, when it is one and not a pattern's copy or a part
/// inside a sub-assembly: what has a configuration of its own to choose.
fn root_component(path: &OccurrencePath) -> Option<soliddraft_assembly::ComponentId> {
    match path.steps() {
        [step] if step.member.is_none() => Some(step.component),
        _ => None,
    }
}

fn assembly_appearances(ui: &mut egui::Ui, session: &AssemblySession, actions: &mut Vec<AppAction>) {
    crate::look::fold("Appearance overrides").show(ui, |ui| {
        let assembly = session.doc.assembly();
        let display = assembly.viewport_state().map(|state| &state.id);
        let choices: Vec<_> =
            assembly
                .appearances
                .iter()
                .filter_map(|a| assembly.appearance(&a.appearance).map(|look| (&a.path, look, None)))
                .chain(
                    assembly.viewport_states.states().iter().flat_map(|state| {
                        state.view.appearances.iter().map(move |(path, look)| (path, look, Some(state)))
                    }),
                )
                .collect();
        if choices.is_empty() {
            ui.label("No component appearance overrides");
        }
        for (i, (path, appearance, in_state)) in choices.into_iter().enumerate() {
            let name =
                session.doc.table().find(path).map_or_else(|| path.to_string(), |row| session.doc.listed_label(row));
            let scope = in_state.map_or("Default", |state| state.name.as_str());
            ui.push_id(i, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let c = appearance.base_color;
                    let words = format!("{} · Component · {name} · {scope}", appearance.name);
                    crate::look::result(ui, egui::Color32::from_rgb(c.r, c.g, c.b), words, Sense::hover());
                    if in_state.map(|state| &state.id) == display && ui.small_button("Remove colour").clicked() {
                        actions.push(AppAction::Assembly(AssemblyAction::SetColour(vec![path.clone()], None)));
                    }
                })
            });
        }
    });
}

/// The components chosen in the tree, or the one selected.
pub(crate) fn picked(state: &AppState) -> Vec<OccurrencePath> {
    let Some(s) = state.assembly.session.as_ref() else { return Vec::new() };
    if s.chosen.is_empty() { s.selected.iter().cloned().collect() } else { s.chosen.clone() }
}

/// Whether Fix and Float apply to the occurrence at `path`: the assembly's own components.
/// A pattern's copies are as their original, and a part inside a subassembly is as the
/// subassembly's own file has it.
pub(crate) fn fixable(path: &OccurrencePath) -> bool {
    matches!(path.steps(), [step] if step.member.is_none())
}

/// What the switch does to a component that is `fixed` now.
pub(crate) fn fix_label(fixed: bool) -> &'static str {
    if fixed { "Float" } else { "Fix" }
}

/// Fixes or floats the components at `paths`, for the window and the tools alike.
pub(crate) fn set_fixed(state: &mut AppState, paths: &[OccurrencePath], fixed: bool) -> Result<(), String> {
    let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
    let ids = paths
        .iter()
        .map(|path| match path.steps() {
            [step] if step.member.is_none() => Ok(step.component),
            _ if path.steps().iter().any(|step| step.member.is_some()) => {
                Err("A pattern's copies are as their original. Fix or float the original.".to_owned())
            }
            _ => Err("Fix and Float are for this assembly's own components. Open the subassembly to change \
                      a part inside it."
                .to_owned()),
        })
        .collect::<Result<Vec<_>, _>>()?;
    if ids.is_empty() {
        return Err("select a component".into());
    }
    s.doc.set_fixed(&ids, fixed).map_err(|e| e.to_string())?;
    // The placement fields fill again, open or closed to typing.
    s.draft = None;
    Ok(())
}

/// Suppresses the occurrences at `paths`, at any depth, or takes them back, for the window and
/// the tools alike. What it did, with the mates that stop or start to hold.
pub(crate) fn set_suppressed(
    state: &mut AppState,
    paths: &[OccurrencePath],
    suppressed: bool,
) -> Result<String, String> {
    let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
    if paths.is_empty() {
        return Err("select a component".into());
    }
    let waiting = s.doc.waiting_mates();
    s.doc.set_suppressed(paths, suppressed).map_err(crate::part_ops::refusal_words)?;
    s.draft = None;
    let now = s.doc.waiting_mates();
    let (more, fewer) = if suppressed { (&now, &waiting) } else { (&waiting, &now) };
    let truth = s.doc.assembly();
    let changed = truth.known_mates().filter(|m| more.contains(&m.id()) && !fewer.contains(&m.id()));
    let mates: Vec<&str> = changed.map(|m| m.name()).collect();
    let what = match paths {
        [path] => s.doc.listed_names([path]).remove(0),
        paths => format!("{} parts", paths.len()),
    };
    let done = if suppressed { "Suppressed" } else { "Unsuppressed" };
    let here = truth.configurations.iter().find(|c| c.is_active()).map(|c| format!(" in {}", c.name));
    let mates = match (mates.is_empty(), suppressed) {
        (true, _) => String::new(),
        (false, true) => format!(". Not held until it is back: {}", mates.join(", ")),
        (false, false) => format!(". Held again: {}", mates.join(", ")),
    };
    Ok(format!("{done} {what}{}{mates}", here.unwrap_or_default()))
}

/// Deletes the assembly's own components at `paths` as one undo step.
pub(crate) fn delete_components(state: &mut AppState, paths: &[OccurrencePath]) -> Result<(), String> {
    let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
    let ids = paths
        .iter()
        .map(|p| match p.steps() {
            [step] if step.member.is_none() => Ok(step.component),
            _ => Err(format!(
                "{p} is inside a sub-assembly or a pattern; only the assembly's own components can be deleted"
            )),
        })
        .collect::<Result<Vec<_>, _>>()?;
    if ids.is_empty() {
        return Err("select a component to delete".into());
    }
    s.doc.delete(&ids).map_err(|e| e.to_string())?;
    s.select(None);
    Ok(())
}

/// The property panel: the Mate panel while it is open, otherwise the selected component's
/// placement, typed; or the assembly's summary.
pub fn properties(ui: &mut egui::Ui, state: &mut AppState) {
    let forming = state.assembly.form.open;
    let checking = state.assembly.interference.open;
    let configuring = state.assembly.configure.open;
    let reporting = state.assembly.report.open.is_some();
    let operating = state.assembly.part_ops.open.is_some();
    let cutting = state.assembly.cuts.open.is_some();
    let screwing = state.assembly.screws.open;
    let collision_drag = &mut state.assembly.collision_drag;
    let dynamic_clearance = &mut state.assembly.dynamic_clearance;
    let clearance_mm = &mut state.assembly.clearance_mm;
    let physical_dynamics = &mut state.assembly.physical_dynamics;
    let auto_update = &mut state.assembly.auto_update;
    let Some(s) = state.assembly.session.as_mut() else { return };
    let (head, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
    // A report is of the whole assembly, whatever is selected.
    let selected = s.selected_row().filter(|_| !reporting && !operating && !cutting && !screwing);
    let title = match selected {
        Some(r) => s.doc.listed_label(r),
        None => s.doc.name().to_owned(),
    };
    icons::paint(
        ui.painter(),
        if selected.is_some() { Icon::Extrude } else { Icon::Tree },
        Rect::from_center_size(pos2(head.left() + 20.0, head.center().y), vec2(16.0, 16.0)),
        theme::ink(),
    );
    ui.painter().text(
        pos2(head.left() + 34.0, head.center().y),
        Align2::LEFT_CENTER,
        title,
        theme::font_semibold(theme::text::BODY),
        theme::ink(),
    );
    ui.painter().hline(head.x_range(), head.bottom() - 0.5, Stroke::new(1.0, theme::line()));
    // The Form subassembly panel and the Mate panel take the whole area while open: their
    // fields do not fit under the placement fields.
    if forming {
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(12, 0))
            .show(ui, |ui| crate::subassembly::panel::show(ui, state));
        return;
    }
    if checking {
        egui::ScrollArea::vertical().id_salt("assembly_interference").auto_shrink([false, true]).show(ui, |ui| {
            egui::Frame::new()
                .inner_margin(egui::Margin::symmetric(12, 0))
                .show(ui, |ui| crate::interference::panel::show(ui, state));
        });
        return;
    }
    if configuring {
        egui::ScrollArea::vertical().id_salt("assembly_configurations").auto_shrink([false, true]).show(ui, |ui| {
            egui::Frame::new()
                .inner_margin(egui::Margin::symmetric(12, 0))
                .show(ui, |ui| crate::configurations::show(ui, state));
        });
        return;
    }
    if reporting {
        egui::ScrollArea::vertical().id_salt("assembly_report").auto_shrink([false, true]).show(ui, |ui| {
            egui::Frame::new()
                .inner_margin(egui::Margin::symmetric(12, 0))
                .show(ui, |ui| crate::assembly_report::panel::show(ui, state));
        });
        return;
    }
    if cutting {
        egui::ScrollArea::vertical().id_salt("assembly_cuts").auto_shrink([false, true]).show(ui, |ui| {
            egui::Frame::new()
                .inner_margin(egui::Margin::symmetric(12, 0))
                .show(ui, |ui| crate::assembly_cuts::panel::show(ui, state));
        });
        return;
    }
    if screwing {
        egui::ScrollArea::vertical().id_salt("assembly_screws").auto_shrink([false, true]).show(ui, |ui| {
            egui::Frame::new()
                .inner_margin(egui::Margin::symmetric(12, 0))
                .show(ui, |ui| crate::screws::panel::show(ui, state));
        });
        return;
    }
    if operating {
        egui::ScrollArea::vertical().id_salt("assembly_part_ops").auto_shrink([false, true]).show(ui, |ui| {
            egui::Frame::new()
                .inner_margin(egui::Margin::symmetric(12, 0))
                .show(ui, |ui| crate::part_ops::panel::show(ui, state));
        });
        return;
    }
    let mut actions = Vec::new();
    let configuration = selected.and_then(|r| {
        let component = root_component(&s.doc.table().path(r));
        let shown = s.doc.shown_configuration(s.doc.table().definition(r))?;
        Some((component, shown))
    });
    egui::Frame::new().inner_margin(egui::Margin::symmetric(12, 8)).show(ui, |ui| {
        if let Some((component, shown)) = &configuration {
            theme::section_label(ui, "Configuration");
            match component {
                Some(component) => {
                    let mut chosen = shown.name.clone();
                    let combo = egui::ComboBox::from_id_salt("component_configuration")
                        .selected_text(chosen.clone())
                        .width(160.0)
                        .show_ui(ui, |ui| {
                            for name in &shown.choices {
                                ui.selectable_value(&mut chosen, name.clone(), name);
                            }
                        });
                    combo.response.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, "Component configuration")
                    });
                    #[cfg(target_arch = "wasm32")]
                    crate::web::show_control("Component configuration", combo.response.rect);
                    if chosen != shown.name {
                        let action = AssemblyAction::SetConfiguration(*component, chosen);
                        actions.push(AppAction::Assembly(action));
                    }
                }
                None => {
                    ui.label(&shown.name);
                }
            }
            ui.add_space(6.0);
        }
        let Some(draft) = s.draft.as_mut() else {
            let counts = s.doc.table().counts();
            theme::section_label(ui, "Assembly");
            ui.label(format!("{} component{}", s.components().len(), plural(s.components().len())));
            ui.label(format!("{} part{} placed", counts.parts, plural(counts.parts)));
            ui.label(match s.doc.path() {
                Some(p) => format!("Saved as {}", p.display()),
                None => "Not saved yet".to_owned(),
            });
            let pmi = &s.doc.assembly().pmi;
            if !pmi.notes.is_empty() || !pmi.items.is_empty() {
                ui.add_space(6.0);
                theme::section_label(ui, "Manufacturing information");
                if let Some(standard) = pmi.notes.standard {
                    ui.label(format!("Standard: {}", standard.name()));
                }
                if let Some(general) = &pmi.notes.general_tolerance {
                    ui.label(format!("General tolerance: {general}"));
                }
                if let Some(material) = &pmi.notes.material {
                    ui.label(format!("Material: {material}"));
                }
                for note in &pmi.notes.notes {
                    ui.label(note);
                }
                for item in &pmi.items {
                    ui.label(format!("{}: {}", item.id, pmi.callout(item)));
                }
            }
            if !s.doc.is_loading() && !s.doc.assembly().mates.is_empty() {
                let solver = s.doc.solver();
                match solver.state {
                    SolverState::Solved => ui.label("Fully constrained"),
                    SolverState::Underconstrained => ui.label(freedoms(solver.remaining_dof)),
                    SolverState::Error => crate::look::error(ui, unsolved(&solver)),
                };
                if solver.state != SolverState::Error {
                    for kept in &solver.diagnostics {
                        ui.label(egui::RichText::new(crate::geometry_message::for_user(kept)).color(theme::muted()));
                    }
                }
            }
            ui.add_space(6.0);
            let mut on = *auto_update.get_or_insert_with(|| crate::settings::documents().update_assemblies);
            let hint =
                "By itself when that is quick, once an edit of an open part is saved. Undo update takes it back.";
            if crate::look::tick(ui, &mut on, "Update after a part changes").on_hover_text(hint).changed() {
                actions.push(AppAction::Assembly(AssemblyAction::SetAutoUpdate(on)));
            }
            ui.add_space(6.0);
            ui.label(egui::RichText::new("Select a component to place it.").color(theme::muted()));
            return;
        };
        ui.add_enabled_ui(!s.doc.dragging(), |ui| {
            let collision = crate::look::tick(ui, collision_drag, "Collision detection");
            #[cfg(target_arch = "wasm32")]
            crate::web::show_control("Collision detection", collision.rect);
            #[cfg(not(target_arch = "wasm32"))]
            let _ = collision;
            crate::look::tick(ui, dynamic_clearance, "Dynamic clearance");
            if *dynamic_clearance {
                ui.add(crate::number_field::NumberField::new(clearance_mm).range(0.0..=1e9).suffix(" mm"));
            }
            crate::look::tick(ui, physical_dynamics, "Physical Dynamics: push what it meets");
        });
        if *collision_drag || *dynamic_clearance {
            ui.label(
                egui::RichText::new(crate::interference::motion::drag_limit())
                    .size(theme::text::SMALL)
                    .color(theme::muted()),
            );
        }
        if s.doc.drag_pending() {
            ui.label("Checking motion...");
        }
        if let Some(report) = s.doc.drag_report() {
            if let Some(error) = &report.error {
                crate::look::error(ui, error);
            }
            if report.stopped {
                crate::look::warning(ui, "Stopped before the requested pose");
            }
            if let Some(distance) = report.distance {
                ui.label(match distance.hi {
                    Some(hi) => format!("Clearance: {:.4} to {:.4} mm", distance.lo, hi),
                    None => format!("Clearance: at least {:.4} mm", distance.lo),
                });
            }
            for face in &report.faces {
                ui.label(format!("{}: {}", face.path, face.face));
            }
        }
        let fixed = s.doc.is_fixed(&draft.path);
        ui.horizontal(|ui| {
            ui.label(if fixed { "Fixed" } else { "Floating" });
            if fixable(&draft.path) && ui.button(fix_label(fixed)).clicked() {
                actions.push(AppAction::Assembly(AssemblyAction::SetFixed(Some(draft.path.clone()), !fixed)));
            }
        });
        theme::section_label(ui, "Placement");
        ui.label(
            egui::RichText::new("Relative to the assembly that holds it. Each change is one undo step.")
                .size(theme::text::SMALL)
                .color(theme::muted()),
        );
        ui.add_space(4.0);
        // A change applies once the field lets go: a drag ends or typing leaves it.
        let mut busy = false;
        let mut changed = false;
        let mut started = false;
        let mut released = false;
        let grid = egui::Grid::new("assembly_placement").num_columns(2).spacing([10.0, 6.0]);
        // A part fixed inside a subassembly is open to a drag, which takes the subassembly.
        let held = s.doc.is_fixed(&s.doc.mover(&draft.path));
        let mut take_keyboard = std::mem::take(&mut s.type_placement) && !held;
        ui.add_enabled_ui(!held, |ui| {
            grid.show(ui, |ui| {
                let rows = ["X", "Y", "Z"].into_iter().zip(draft.translation.iter_mut()).map(|(a, v)| (a, v, "mm"));
                let turns = ["Rotate X", "Rotate Y", "Rotate Z"].into_iter().zip(draft.rotation.iter_mut());
                for (label, value, unit) in rows.chain(turns.map(|(a, v)| (a, v, "°"))) {
                    ui.label(label);
                    let field = crate::number_field::NumberField::new(value)
                        .speed(1.0)
                        .max_decimals(4)
                        .suffix(format!(" {unit}"));
                    let resp = ui.add(field);
                    if std::mem::take(&mut take_keyboard) {
                        resp.request_focus();
                    }
                    resp.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::DragValue, !held, format!("Placement {label}"))
                    });
                    #[cfg(target_arch = "wasm32")]
                    crate::web::show_control(format!("Placement {label}"), resp.rect);
                    busy |= resp.dragged() || resp.has_focus();
                    changed |= resp.changed();
                    started |= resp.drag_started();
                    released |= resp.drag_stopped();
                    ui.end_row();
                }
            });
        });
        let cancel = ui.input(|i| i.key_pressed(egui::Key::Escape));
        if cancel && s.doc.dragging() && !s.doc.drag_released() {
            s.doc.cancel_drag();
            s.draft = None;
            return;
        }
        if started
            && let Err(e) = (Checks {
                collision: *collision_drag,
                clearance: dynamic_clearance.then_some(*clearance_mm),
                push: *physical_dynamics,
            })
            .begin(&mut s.doc, draft.path.clone())
        {
            ui.label(egui::RichText::new(e.to_string()).color(theme::muted()));
        }
        if changed
            && s.doc.dragging()
            && let Err(e) = s.doc.preview_drag(draft.placement())
        {
            ui.label(egui::RichText::new(e.to_string()).color(theme::muted()));
        }
        if released && s.doc.dragging() {
            let (path, depth) = (draft.path.clone(), s.doc.undo_depth());
            // The view says what came of it, a refusal too.
            let _ = s.doc.commit_drag();
            s.leaving(&path, depth, false);
            s.draft = None;
            return;
        }
        if !busy && draft.edited() {
            actions.push(AppAction::Assembly(AssemblyAction::Place(draft.path.clone(), draft.placement())));
        }
    });
    // The fields fill again from the moved placement, or the old one when it was refused.
    if !actions.is_empty() {
        s.draft = None;
    }
    for a in actions {
        state.push(a);
    }
}

/// Says that the mates are not solved: which do not hold, or that they cannot be.
fn unsolved(solver: &SolverStatus) -> String {
    crate::mates::broken(solver).unwrap_or_else(|| "The mates cannot be solved".to_owned())
}

/// The bottom bar's status while the assembly is active.
pub fn status(state: &AppState) -> Option<Status> {
    let s = state.assembly.session.as_ref()?;
    let headline = if s.doc.is_loading() {
        ("Loading parts…".to_owned(), theme::muted())
    } else {
        ("Assembly".to_owned(), theme::ok())
    };
    let counts = s.doc.table().counts();
    let n = s.components().len();
    let mut details = vec![
        "Editing assembly".to_owned(),
        format!("{n} component{}", plural(n)),
        format!("{} part{} placed", counts.parts, plural(counts.parts)),
    ];
    if let Some(solver) = s.doc.known_solver().filter(|_| !s.doc.assembly().mates.is_empty()) {
        details.push(match solver.state {
            SolverState::Solved => "Fully constrained".to_owned(),
            SolverState::Underconstrained => freedoms(solver.remaining_dof),
            SolverState::Error => unsolved(solver),
        });
    }
    Some(Status { headline, note: state.note.as_ref().map(StatusNote::of), details, position: "mm".to_owned() })
}

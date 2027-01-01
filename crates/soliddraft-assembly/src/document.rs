//! An open assembly: its truth, what it shows, the edits made to it and their undo.
//!
//! [`AssemblyDocument`] is what the interface and the command line hold. Opening reads
//! the structure at once and loads display meshes in the background
//! ([`AssemblyDocument::poll`] takes in what has arrived), so the assembly can be shown
//! and edited from the first frame. Edits change the root's truth and the occurrence
//! table in place:
//!
//! - an occurrence that is one of the root's components is changed on the component;
//! - anything deeper, or a pattern member, is changed through an override in the root
//!   (an assembly-level change, like SolidWorks's), and its own file is not touched.
//!
//! Mates and values change through the commands in [`crate::mates`], which solve a
//! candidate and commit here. Every edit is one undo step. What changed for the renderer since it last looked is
//! collected in [`Changes`].

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use soliddraft_document::resolve::{Resolution, Resolver, repin};
use soliddraft_document::{ConfigurationId, ContentHash, DocKind, DocRef, DocumentId, OpenDocument, StatedName};
use soliddraft_materials::{Appearance, Snapshots};
use soliddraft_model::file::PartIdentity;
use soliddraft_model::{Document as PartDocument, Feature, ValueTable};
use soliddraft_tessellation::{Level, Quality, Settings};

use crate::bom::ItemNumber;
use crate::configure::Reconfigured;
use crate::cuts::files::{FileChange, HeldChange};
use crate::cuts::shape::{Built, CutAsked, CutEffects, CutPartState, CutRevisions, CutShape, Wanted, apply_features};
use crate::file::{AssemblyPackage, CopyReader, FileError, RefCopy, display_entry, level_entry};
use crate::load::{self, LevelJob, LevelWorker, LoadError, LoadEvent, LoadHandle, Lookup, OpenOptions, Structure};
use crate::mates::bodies::{self, Gathered, HeldBy, Scope};
use crate::mates::command::Solved;
use crate::mates::{Mate, MateEntry, MateId, MateRefusal, PartKey, Proofs, RefusalCode, SolverStatus};
use crate::mesh::{DisplayMesh, SharedMesh};
use crate::occurrence::{Flags, OccurrenceIndex, OccurrenceTable, label_of};
use crate::part_ops::Recheck;
use crate::path::{ComponentId, OccurrencePath, PatternId, SourceId, Step};
use crate::placement::Placement;
use crate::reference_mesh::MeshDocument;
use crate::scene::Scene;
use crate::schema::{Assembly, Component, OccurrenceAppearance, Override, Pattern, PatternRule, Source};
use crate::source::{DisplaySource, KernelSource};
use crate::store::{Definition, DefinitionIndex, DefinitionKey, DefinitionStore, LoadState};
use crate::worked_out::Unsettled;

/// A sub-assembly file on the way from the root to an occurrence, as it is on disk.
pub(crate) struct ChainLink {
    pub id: DocumentId,
    pub revision: ContentHash,
    pub file: PathBuf,
    pub bytes: Vec<u8>,
    pub truth: Assembly,
    pub called: Option<StatedName>,
}

/// Why a nested sub-assembly file could not be read.
pub(crate) enum ChainError {
    Invalid(String),
    Missing(String),
    Stale(PathBuf),
    NotAssembly(String),
}

/// What changed since the renderer last asked ([`AssemblyDocument::take_changes`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Changes {
    /// Definitions whose display mesh arrived or changed.
    pub meshes: Vec<DefinitionIndex>,
    /// Rows whose world placement changed.
    pub moved: Vec<OccurrenceIndex>,
    /// Rows whose hidden, suppressed or removed flag changed.
    pub flags: Vec<OccurrenceIndex>,
    /// Rows whose assembly-level colour changed.
    pub colours: Vec<OccurrenceIndex>,
    /// Coarse or fine meshes that arrived.
    pub levels: Vec<(DefinitionIndex, Level)>,
    /// Rows were added, or the table was rebuilt: everything should be re-read.
    pub structure: bool,
}

impl Changes {
    /// True when nothing changed.
    pub fn is_empty(&self) -> bool {
        self.meshes.is_empty()
            && self.moved.is_empty()
            && self.flags.is_empty()
            && self.colours.is_empty()
            && self.levels.is_empty()
            && !self.structure
    }
}

/// Why an edit was refused.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum EditError {
    /// No occurrence has that path.
    #[error("no occurrence at {0}")]
    NoOccurrence(OccurrencePath),
    /// No component has that id.
    #[error("the assembly has no component {0}")]
    NoComponent(ComponentId),
    /// The root cannot be changed this way.
    #[error("the root assembly cannot be moved, hidden or suppressed")]
    Root,
    /// The edit is not consistent.
    #[error("{0}")]
    Invalid(String),
    /// The edit would make the assembly contain itself, through the occurrence at this path.
    #[error("the assembly would contain itself through {0}")]
    Cycle(OccurrencePath),
}

impl From<MateRefusal> for EditError {
    fn from(refusal: MateRefusal) -> EditError {
        EditError::Invalid(refusal.to_string())
    }
}

/// One occurrence's editable state, for undo. It names the occurrence by path, since
/// rereading the structure renumbers the rows.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RowState {
    path: OccurrencePath,
    local: Placement,
    hidden: bool,
    suppressed: bool,
}

/// One undo step: the truth before and after, and what to do to the table.
#[derive(Clone, Debug)]
struct Record {
    label: String,
    before: TruthImage,
    after: TruthImage,
    rows_before: Vec<RowState>,
    rows_after: Vec<RowState>,
    /// Rows the edit removed; undo restores them.
    removed: Vec<OccurrenceIndex>,
    /// Part files saved with it; undo puts them back.
    files: Vec<FileChange>,
}

/// What an edit keeps for its undo step: the records of the truth it touches and the rows it
/// moves, as they were, the rows it removes and the part files it saved.
#[derive(Default)]
pub(crate) struct Edited {
    pub before: TruthImage,
    pub rows: Vec<RowState>,
    pub removed: Vec<OccurrenceIndex>,
    pub files: Vec<FileChange>,
}

impl Edited {
    /// An edit that touches the records `before` holds.
    pub(crate) fn of(before: TruthImage) -> Edited {
        Edited { before, ..Default::default() }
    }
}

/// The mates, values and timeline, whole: a change to one can touch what reads it. With them the
/// way the mates' mechanisms were going.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Design {
    mates: Vec<MateEntry>,
    unresolved: Vec<crate::mates::MateId>,
    values: ValueTable,
    timeline: crate::timeline::Timeline,
    heading: crate::mates::Heading,
}

impl Design {
    pub(crate) fn of(truth: &Assembly) -> Design {
        Design {
            mates: truth.mates.clone(),
            unresolved: truth.unresolved_mates.clone(),
            values: truth.values.clone(),
            timeline: truth.timeline.clone(),
            heading: truth.heading.clone(),
        }
    }

    pub(crate) fn restore(&self, truth: &mut Assembly) {
        truth.unresolved_mates = self.unresolved.clone();
        truth.mates = self.mates.clone();
        truth.values = self.values.clone();
        truth.timeline = self.timeline.clone();
        truth.heading = self.heading.clone();
    }
}

/// Everything a configuration holds, with the configurations themselves, whole: an
/// activation swaps all of it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Configured {
    components: Vec<Component>,
    overrides: Vec<Override>,
    values: ValueTable,
    configurations: crate::configuration::Configurations,
    explode: Vec<crate::configuration::ExplodeStep>,
    collision: Vec<crate::schema::CollisionChoice>,
    cuts: Vec<crate::cuts::AssemblyCut>,
    simulation: crate::simulation::Simulation,
    timeline: crate::timeline::Timeline,
    next_configured_id: u32,
}

impl Configured {
    pub(crate) fn of(truth: &Assembly) -> Configured {
        Configured {
            components: truth.components.clone(),
            overrides: truth.overrides.clone(),
            values: truth.values.clone(),
            configurations: truth.configurations.clone(),
            explode: truth.explode.clone(),
            collision: truth.collision.clone(),
            cuts: truth.cuts.clone(),
            simulation: truth.simulation.clone(),
            timeline: truth.timeline.clone(),
            next_configured_id: truth.next_configured_id,
        }
    }

    fn restore(&self, truth: &mut Assembly) {
        truth.components = self.components.clone();
        truth.overrides = self.overrides.clone();
        truth.values = self.values.clone();
        truth.configurations = self.configurations.clone();
        truth.explode = self.explode.clone();
        truth.collision = self.collision.clone();
        truth.cuts = self.cuts.clone();
        truth.simulation = self.simulation.clone();
        truth.timeline = self.timeline.clone();
        truth.next_configured_id = self.next_configured_id;
    }
}

/// The records of the truth an edit touches.
#[derive(Clone, Debug, Default)]
pub(crate) struct TruthImage {
    components: Vec<(ComponentId, Option<Component>)>,
    overrides: Vec<(OccurrencePath, Option<Override>)>,
    sources: Vec<(SourceId, Option<Source>)>,
    patterns: Vec<(PatternId, Option<Pattern>)>,
    /// The colour assignments and appearance copies, when the edit changed colours,
    /// with the paths whose rows to repaint.
    colours: Option<(Vec<OccurrenceAppearance>, Snapshots, Vec<OccurrencePath>)>,
    viewport_states: Option<soliddraft_document::display_state::DisplayStates<crate::AssemblyDisplay>>,
    /// The display settings, when the edit changed a quality.
    settings: Option<Settings>,
    /// The mates and values, when the edit changed them.
    pub(crate) design: Option<Design>,
    /// The configurations and what they hold, when the edit changed them.
    pub(crate) configured: Option<Configured>,
    /// The cuts, when only where they start changed.
    pub(crate) cuts: Option<Vec<crate::cuts::AssemblyCut>>,
    /// The bill's recorded item numbers, when the edit recorded more.
    item_numbers: Option<Vec<ItemNumber>>,
    numbers_used: Option<BTreeMap<DocumentId, u32>>,
    /// The whole truth, for an edit that can touch any of it: a part operation.
    pub(crate) whole: Option<Box<Assembly>>,
    pub(crate) next_id: u32,
}

impl TruthImage {
    /// Takes the records of `later`, an image from before an edit that followed, that it has not.
    fn fill(&mut self, later: TruthImage) {
        fn add<K: PartialEq, V>(own: &mut Vec<(K, V)>, later: Vec<(K, V)>) {
            for (key, was) in later {
                if !own.iter().any(|(k, _)| *k == key) {
                    own.push((key, was));
                }
            }
        }
        if self.whole.is_some() {
            return;
        }
        add(&mut self.components, later.components);
        add(&mut self.overrides, later.overrides);
        add(&mut self.sources, later.sources);
        add(&mut self.patterns, later.patterns);
        self.design = self.design.take().or(later.design);
        self.cuts = self.cuts.take().or(later.cuts);
        self.item_numbers = self.item_numbers.take().or(later.item_numbers);
    }
}

/// What a placed file can show, and what it shows.
#[derive(Clone, Debug, PartialEq)]
pub struct ShownConfiguration {
    /// The configuration shown, by name.
    pub name: String,
    /// Every configuration the file has.
    pub choices: Vec<String>,
}

/// What a part or assembly file says about its configurations.
#[derive(Default)]
pub(crate) struct FileConfigurations {
    /// The one it was saved in.
    pub(crate) saved: Option<ConfigurationId>,
    /// All of them, by id and name.
    pub(crate) choices: Vec<(ConfigurationId, String)>,
}

impl FileConfigurations {
    /// A sub-assembly's.
    fn of(truth: &Assembly) -> FileConfigurations {
        let id = |id: u32| ConfigurationId(id.to_string());
        let rows = &truth.configurations;
        FileConfigurations {
            saved: rows.iter().find(|c| c.is_active()).map(|c| id(c.id)),
            choices: rows.iter().map(|c| (id(c.id), c.name.clone())).collect(),
        }
    }
}

/// The assembly's truth with its revision, worked out when it is first asked for. The window
/// asks every frame whether there is anything to save, and the revision hashes the whole
/// assembly; whatever borrows the truth to change it drops the revision, so none is stale.
pub(crate) struct Truth {
    assembly: Assembly,
    revision: OnceLock<ContentHash>,
}

impl Truth {
    pub(crate) fn revision(&self) -> &ContentHash {
        self.revision.get_or_init(|| self.assembly.semantic_hash())
    }

    /// Takes the revision of `other`, of which this is a copy, when it is worked out.
    fn same_as(&self, other: &Truth) {
        if let Some(revision) = other.revision.get() {
            let _ = self.revision.set(revision.clone());
        }
    }
}

impl From<Assembly> for Truth {
    fn from(assembly: Assembly) -> Truth {
        Truth { assembly, revision: OnceLock::new() }
    }
}

impl Deref for Truth {
    type Target = Assembly;

    fn deref(&self) -> &Assembly {
        &self.assembly
    }
}

impl DerefMut for Truth {
    fn deref_mut(&mut self) -> &mut Assembly {
        self.revision.take();
        &mut self.assembly
    }
}

impl PartialEq<Truth> for Assembly {
    fn eq(&self, other: &Truth) -> bool {
        *self == other.assembly
    }
}

/// What an assembly's display copies are made from: what it shows, with the entry and the note
/// each picture is kept under, and the files that may have the copies already.
struct CopySource {
    shown: Vec<(Definition, String, Option<String>)>,
    readers: Vec<CopyReader>,
    out_of_place: bool,
    cut_asked: CutAsked,
}

impl CopySource {
    fn read(self) -> Vec<RefCopy> {
        let CopySource { shown, mut readers, out_of_place, cut_asked } = self;
        // One copy per document and revision; a part shown at several qualities has
        // one mesh entry per quality in it.
        let mut out: Vec<RefCopy> = Vec::with_capacity(shown.len());
        let mut at: HashMap<(DocumentId, ContentHash), usize> = HashMap::new();
        for (d, name, note) in &shown {
            if matches!(d.state, LoadState::Stale | LoadState::Failed) {
                continue;
            }
            let (id, rev) = (d.key.document, &d.key.revision);
            if let Some(a) = &d.assembly {
                // A sub-assembly placed in several of its configurations has one copy.
                if out.iter().any(|c| c.document == id && &c.revision == rev) {
                    continue;
                }
                if let Some(c) = readers.iter_mut().find_map(|r| r.copy(id, rev).ok().flatten()) {
                    out.push(c);
                } else {
                    out.push(RefCopy::assembly(id, rev.clone(), &d.original.as_ref().unwrap_or(a).truth_entries()));
                }
                continue;
            }
            let bytes: Option<Arc<[u8]>> = readers
                .iter_mut()
                .find_map(|r| r.entry(id, rev, name).ok().flatten())
                .map(Into::into)
                .or_else(|| Some(d.mesh.as_ref()?.encode(note.as_ref()?).into()));
            let Some(bytes) = bytes else { continue };
            let slot = *at.entry((id, rev.clone())).or_insert_with(|| {
                out.push(RefCopy { document: id, revision: rev.clone(), entries: Vec::new() });
                out.len() - 1
            });
            out[slot].entries.push((name.clone(), bytes));
            if d.key.cut.is_some() {
                continue;
            }
            // The coarse level too, when it was loaded or the file already has it, so a
            // reopened assembly can show far parts coarse without asking for them.
            let coarse = level_entry(d.quality.as_ref(), d.key.configuration.as_ref(), Level::Coarse);
            let coarse_bytes: Option<Arc<[u8]>> =
                d.coarse.as_ref().map(|m| m.encode("soliddraft coarse").into()).or_else(|| {
                    readers.iter_mut().find_map(|r| r.entry(id, rev, &coarse).ok().flatten()).map(Into::into)
                });
            if let Some(b) = coarse_bytes {
                out[slot].entries.push((coarse, b));
            }
        }
        // What the sub-assemblies that are worked out are. They also say that this assembly's
        // mates were solved on them, so they are left out where those do not hold.
        for (d, ..) in shown.iter().filter(|_| !out_of_place) {
            let entries = crate::worked_out::entries(d);
            let copy = out.iter_mut().find(|c| c.document == d.key.document && c.revision == d.key.revision);
            let Some(copy) = copy.filter(|_| !entries.is_empty()) else { continue };
            copy.entries.retain(|(name, _)| entries.iter().all(|(new, _)| new != name));
            copy.entries.extend(entries);
        }
        for c in &mut out {
            // What the cuts were found to take from the part, so that they need not be tried
            // again when the file is opened.
            if let Some(asked) = cut_asked.get(&(c.document, c.revision.clone())) {
                let bytes = serde_json::to_vec(asked).expect("effects always serialise");
                c.entries.push((crate::cuts::shape::EFFECTS_ENTRY.into(), bytes.into()));
            }
            c.entries.sort_by(|a, b| a.0.cmp(&b.0));
        }
        out
    }
}

/// An assembly at one moment, apart from the document that goes on being edited.
pub struct AssemblySnapshot {
    id: DocumentId,
    assembly: Assembly,
    called: Option<String>,
    copies: CopySource,
}

impl AssemblySnapshot {
    /// The bytes of its file. References stay as the document has them, relative to its own file.
    pub fn encode(self) -> Result<Vec<u8>, FileError> {
        let called = self.called.as_deref().map(StatedName::saved);
        self.assembly.bytes_stating(self.id, None, &self.copies.read(), called)
    }
}

/// An open assembly.
pub struct AssemblyDocument {
    /// What [`AssemblyDocument::shown_configuration`] has read; a key names a revision, so
    /// an entry never goes stale.
    shown_configurations: HashMap<DefinitionKey, Option<Arc<ShownConfiguration>>>,
    pub(crate) path: Option<PathBuf>,
    /// What its file is called, once it has one: see [`AssemblyDocument::name`].
    called: Option<String>,
    pub(crate) id: DocumentId,
    pub(crate) assembly: Truth,
    /// Files whose display copies the document can carry into its own on save: the
    /// opened file first, then sub-assembly files the loader opened.
    packages: Vec<AssemblyPackage>,
    pub(crate) store: DefinitionStore,
    pub(crate) table: OccurrenceTable,
    root: DefinitionIndex,
    pub(crate) refs: HashMap<DefinitionIndex, DocRef>,
    /// The assembly whose file holds each definition's reference.
    pub(crate) parents: HashMap<DefinitionIndex, DefinitionIndex>,
    pub(crate) options: OpenOptions,
    loading: Option<LoadHandle>,
    /// Loads coarse and fine meshes on request, for the current generation.
    levels: Option<LevelWorker>,
    exact: HashMap<DefinitionIndex, Arc<Mutex<PartDocument>>>,
    /// The definitions that show parts as assembly cuts leave them ([`crate::cuts`]).
    pub(crate) cut_shapes: HashMap<DefinitionIndex, CutShape>,
    /// The revisions references name cut parts by.
    pub(crate) cut_revisions: CutRevisions,
    /// Their pictures from before the structure was last read, by key.
    pub(crate) cut_meshes: HashMap<DefinitionKey, (SharedMesh, Built)>,
    /// How each part of each active cut came out.
    pub(crate) cut_states: Vec<CutPartState>,
    /// The hole series whose written holes no longer lie where the parts are.
    pub(crate) cuts_out_of_date: HashSet<u32>,
    /// The holes the written series ask of the part files as the parts are now.
    pub(crate) cuts_wanted: Vec<Wanted>,
    /// What a feature was found to take from a part. Derived.
    pub(crate) cut_effects: CutEffects,
    /// What of it the cuts as they are now rest on, which the file keeps.
    pub(crate) cut_asked: CutAsked,
    /// Parts cut in memory while the cuts are being worked out.
    pub(crate) cut_trials: HashMap<ContentHash, crate::cuts::shape::Trial>,
    /// The parts those are cut from, as their files have them.
    pub(crate) uncut_parts: HashMap<DefinitionIndex, Arc<crate::cuts::shape::Uncut>>,
    /// The cut shapes the mates were last solved on, by part. Unset before a file's or an
    /// undone step's are shown: its poses were solved on them.
    pub(crate) solved_on: Option<Vec<(OccurrencePath, ContentHash)>>,
    pub(crate) drag: Option<crate::mates::drag::Drag>,
    /// A mate shown and not accepted.
    pub(crate) preview: Option<crate::mates::drag::Preview>,
    /// The next mate command is shown and not accepted.
    pub(crate) previewing: bool,
    /// The mates are edited by someone at the window ([`AssemblyDocument::in_window`]).
    pub(crate) in_window: bool,
    /// What the last edit of the mates did with the parts it would have buried.
    pub(crate) reach: crate::mates::Reach,
    /// That is not told yet.
    pub(crate) reach_news: bool,
    /// What the parts are asked about their overlaps by.
    pub(crate) reach_solids: crate::mates::Solids,
    /// Whether that is found out beside the window's thread, for edits at the window.
    pub(crate) reach_beside: bool,
    /// Whether what mates bury now is only told of, not moved clear.
    pub(crate) reach_still: bool,
    /// Counts what there is to find out, and which of it is being found out.
    pub(crate) reach_turn: u64,
    pub(crate) reach_job: Option<(u64, crate::interference::motion::Job)>,
    /// The document at this revision as a motion host takes it.
    pub(crate) reach_rig: Option<(ContentHash, Arc<Vec<u8>>)>,
    /// True while the exploded view is shown.
    pub(crate) exploded: bool,
    /// True while a simulator's pose is shown ([`AssemblyDocument::show_pose`]).
    pub(crate) posed: bool,
    /// The motion last asked for, as far as it is solved. Derived.
    pub(crate) played: Option<crate::timeline::Played>,
    /// The accepted local placements of rows moved directly by the exploded view.
    pub(crate) explode_moved: Vec<(OccurrenceIndex, Placement)>,
    pub(crate) motion: Option<crate::interference::motion::Motion>,
    pub(crate) motion_report: Option<crate::interference::motion::MotionReport>,
    /// How the pulls of the drag, or of the last one, have gone.
    pub(crate) pulls: crate::mates::Pulls,
    /// The search for the motion's clashes under way.
    pub(crate) clash_check: Option<crate::interference::motion::ClashCheck>,
    /// A check of the parts where they stand, under way.
    pub(crate) static_check: Option<crate::interference::beside::StaticCheck>,
    /// The timeline's motion being solved beside the window.
    pub(crate) solving: Option<crate::timeline::beside::Solving>,
    /// What runs motion checks, when not a thread of their own.
    pub(crate) motion_host: Option<Arc<dyn crate::interference::motion::MotionHost>>,
    undo: Vec<Record>,
    redo: Vec<Record>,
    /// See [`Self::steps_back`]. Not saved.
    steps_back: u64,
    pub(crate) changes: Changes,
    /// The revision last saved or opened. `None` for one no file has.
    saved: Option<ContentHash>,
    /// The display settings as last saved or opened.
    saved_settings: Settings,
    /// The hierarchy, with the row count it was built for.
    bvh: Option<(usize, crate::bvh::Bvh)>,
    /// Rows moved, or whose meshes arrived, since the hierarchy was last refitted.
    pub(crate) bvh_moved: Vec<OccurrenceIndex>,
    /// A hierarchy being built in the background, for the structure generation it was
    /// started at.
    bvh_job: Option<(u64, std::sync::mpsc::Receiver<crate::bvh::Bvh>)>,
    /// Bumped whenever the table is rebuilt.
    generation: u64,
    /// Plane proofs and the parts rebuilt for them. Derived.
    pub(crate) proofs: Proofs,
    /// The mates that held before what is being solved. Derived.
    pub(crate) held_by: HeldBy,
    /// The mates that left with a suppressed part, and where they held it. Not saved.
    pub(crate) left_mates: Arc<Vec<crate::mates::bodies::Left>>,
    /// Why the mates do not hold where a sub-assembly has its parts now. Derived.
    pub(crate) out_of_place: Option<String>,
    /// Whether opening moved parts to where their mates hold now.
    settled_on_open: bool,
    /// Certified meshes for interference checks. Derived.
    pub(crate) certified: crate::interference::Certified,
    /// The mates' status, until the truth changes. Derived.
    pub(crate) solver_status: Option<SolverStatus>,
    /// What that status rests on, by group of mated parts. Derived.
    pub(crate) groups: crate::mates::Groups,
    /// What the drag or the motion under way moves, as its last step read it. Derived.
    pub(crate) mechanism: Option<crate::mates::mechanism::Mechanism>,
    /// Whether a step of one is being solved.
    pub(crate) stepping: bool,
}

/// An opened document with its scene, or why it could not be opened.
type Opened = Result<(AssemblyDocument, Scene), LoadError>;

/// An assembly being opened on another thread ([`AssemblyDocument::open_in_background`]),
/// or, when it loads on the caller's thread, opened the first time it is asked for.
pub struct Opening {
    state: Mutex<OpeningState>,
}

enum OpeningState {
    Thread(std::sync::mpsc::Receiver<Opened>),
    Here(Option<Box<dyn FnOnce() -> Opened + Send>>),
}

impl Opening {
    /// Opens with `open` on a thread of its own, or later on the caller's thread when
    /// `here` is set.
    fn start(here: bool, open: impl FnOnce() -> Opened + Send + 'static) -> Opening {
        if here {
            return Opening { state: Mutex::new(OpeningState::Here(Some(Box::new(open)))) };
        }
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("assembly open".into())
            .spawn(move || {
                let _ = tx.send(open());
            })
            .expect("the open thread starts");
        Opening { state: Mutex::new(OpeningState::Thread(rx)) }
    }

    /// The opened document and its scene once the structure is read, without waiting.
    /// Opening on the caller's thread, the first call reads the structure.
    pub fn try_take(&self) -> Option<Opened> {
        let mut state = self.state.lock().ok()?;
        match &mut *state {
            OpeningState::Thread(rx) => rx.try_recv().ok(),
            OpeningState::Here(open) => open.take().map(|open| open()),
        }
    }

    /// The opened document and its scene, waiting for them.
    pub fn wait(self) -> Opened {
        match self.state.into_inner().expect("the opening lock") {
            OpeningState::Thread(rx) => rx.recv().expect("the open thread sends its result"),
            OpeningState::Here(open) => open.expect("an opening is taken once")(),
        }
    }
}

/// What a definition's exact part is rebuilt from ([`AssemblyDocument::exact_input`]).
pub enum ExactInput {
    /// The part, rebuilt already.
    Built(Arc<Mutex<PartDocument>>),
    /// The pinned revision's file and the configuration it shows.
    File {
        /// The part file.
        bytes: Vec<u8>,
        /// The configuration, or `None` for the one the file was saved in.
        configuration: Option<ConfigurationId>,
        /// What assembly cuts add to it.
        cuts: Arc<Vec<Feature>>,
    },
}

impl ExactInput {
    /// The part, rebuilt on `source`'s kernel where it is not built yet.
    pub fn build(&self, source: &KernelSource) -> Result<Arc<Mutex<PartDocument>>, String> {
        match self {
            ExactInput::Built(part) => Ok(part.clone()),
            ExactInput::File { bytes, configuration, cuts } => {
                let mut part = source.exact(bytes, configuration.as_ref())?;
                apply_features(&mut part, cuts);
                Ok(Arc::new(Mutex::new(part)))
            }
        }
    }
}

/// A selection in an assembly that outlives the session: the occurrence's path and the
/// persistent name of the picked face.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selection {
    /// The occurrence.
    pub path: OccurrencePath,
    /// The face's persistent name, when a face was picked.
    pub face: Option<String>,
}

impl AssemblyDocument {
    /// A new, empty, unsaved assembly.
    pub fn new(name: impl Into<String>) -> AssemblyDocument {
        AssemblyDocument::new_with(name, OpenOptions::default())
    }

    /// A new, empty, unsaved assembly that loads what is inserted into it as an opened
    /// one would, with `options`: before its first save it has no folder to resolve
    /// references from, so its parts come from `options.revisions` and `options.display`.
    pub fn new_with(name: impl Into<String>, options: OpenOptions) -> AssemblyDocument {
        let assembly = Assembly::new(name);
        let id = DocumentId::new();
        let mut doc = AssemblyDocument::from_parts(None, id, assembly, Vec::new(), options);
        let mut lookup = Lookup::new_empty(&doc.options);
        doc.restructure(&mut lookup).expect("an empty assembly flattens");
        doc
    }

    /// A document built beside this one, a copy of it or a candidate for it. Where it
    /// stands for this document's own file it is called what this one is called.
    fn beside(
        &self,
        path: Option<PathBuf>,
        id: DocumentId,
        truth: Assembly,
        packages: Vec<AssemblyPackage>,
    ) -> AssemblyDocument {
        let called =
            if id == self.id && path == self.path { self.called.clone() } else { path.as_deref().map(stem_of) };
        let mut doc = Self::from_parts(path, id, truth, packages, self.options.clone());
        doc.called = called;
        doc
    }

    fn from_parts(
        path: Option<PathBuf>,
        id: DocumentId,
        assembly: Assembly,
        packages: Vec<AssemblyPackage>,
        options: OpenOptions,
    ) -> AssemblyDocument {
        let assembly_settings = assembly.settings.clone();
        let saved = assembly.semantic_hash();
        AssemblyDocument {
            path,
            called: None,
            id,
            assembly: assembly.into(),
            packages,
            store: DefinitionStore::new(),
            table: OccurrenceTable::default(),
            root: DefinitionIndex(0),
            refs: HashMap::new(),
            parents: HashMap::new(),
            options,
            loading: None,
            levels: None,
            exact: HashMap::new(),
            cut_shapes: HashMap::new(),
            cut_revisions: CutRevisions::default(),
            cut_meshes: HashMap::new(),
            cut_states: Vec::new(),
            cuts_out_of_date: HashSet::new(),
            cuts_wanted: Vec::new(),
            cut_effects: CutEffects::default(),
            cut_asked: CutAsked::default(),
            cut_trials: HashMap::new(),
            uncut_parts: HashMap::new(),
            solved_on: None,
            shown_configurations: HashMap::new(),
            drag: None,
            preview: None,
            previewing: false,
            in_window: false,
            reach: Default::default(),
            reach_news: false,
            reach_solids: Default::default(),
            reach_beside: false,
            reach_still: false,
            reach_turn: 0,
            reach_job: None,
            reach_rig: None,
            exploded: false,
            explode_moved: Vec::new(),
            posed: false,
            played: None,
            motion: None,
            motion_report: None,
            pulls: Default::default(),
            clash_check: None,
            static_check: None,
            solving: None,
            motion_host: None,
            undo: Vec::new(),
            redo: Vec::new(),
            steps_back: 0,
            changes: Changes::default(),
            saved_settings: assembly_settings,
            saved: Some(saved),
            bvh: None,
            bvh_moved: Vec::new(),
            bvh_job: None,
            generation: 0,
            proofs: Proofs::default(),
            held_by: HeldBy::This(None),
            left_mates: Arc::default(),
            out_of_place: None,
            settled_on_open: false,
            certified: Default::default(),
            solver_status: None,
            groups: Default::default(),
            mechanism: None,
            stepping: false,
        }
    }

    /// Opens an assembly file: reads its structure now and starts loading its display
    /// meshes in the background.
    pub fn open(path: impl AsRef<Path>, options: OpenOptions) -> Result<AssemblyDocument, LoadError> {
        let path = path.as_ref();
        let package = AssemblyPackage::open(path)?;
        AssemblyDocument::open_package(package, Some(path), options)
    }

    /// Opens an assembly file on a thread of its own, with its [`Scene`], so the
    /// interface keeps drawing while the structure is read (one to two seconds for a
    /// million occurrences). The display meshes then load in the background as with
    /// [`AssemblyDocument::open`].
    pub fn open_in_background(path: impl AsRef<Path>, options: OpenOptions) -> Opening {
        let path = path.as_ref().to_path_buf();
        Opening::start(options.loads_here(), move || {
            AssemblyDocument::open(&path, options).map(|mut doc| {
                let scene = Scene::new(&mut doc);
                (doc, scene)
            })
        })
    }

    /// Opens an assembly from the bytes of its file, which was at `path`, as
    /// [`AssemblyDocument::open_in_background`] opens one from the file: in the browser,
    /// a file handed to the page.
    pub fn open_bytes_in_background(bytes: Vec<u8>, path: Option<PathBuf>, options: OpenOptions) -> Opening {
        Opening::start(options.loads_here(), move || {
            let package = AssemblyPackage::from_bytes(bytes)?;
            AssemblyDocument::open_package(package, path.as_deref(), options).map(|mut doc| {
                let scene = Scene::new(&mut doc);
                (doc, scene)
            })
        })
    }

    /// Opens an assembly from an opened file.
    pub fn open_package(
        package: AssemblyPackage,
        path: Option<&Path>,
        options: OpenOptions,
    ) -> Result<AssemblyDocument, LoadError> {
        let assembly = (**package.assembly()).clone();
        let mut doc =
            AssemblyDocument::from_parts(path.map(Path::to_path_buf), package.id(), assembly, Vec::new(), options);
        doc.called = path.map(|path| {
            let stem = stem_of(path);
            package.manifest().called.as_ref().map_or_else(|| stem.clone(), |stated| stated.base_of(&stem))
        });
        let mut lookup = Lookup::new(&package, path, &doc.options);
        doc.restructure(&mut lookup)?;
        // A file from before components kept their numbers gets them here, once.
        doc.give_numbers();
        doc.start_loading(lookup);
        doc.settled_on_open = doc.settle_on_children(Some(&package));
        Ok(doc)
    }

    /// Whether opening it moved parts: a sub-assembly has its parts elsewhere than when the file
    /// was saved, and the mates on them were solved again.
    pub fn settled_on_open(&self) -> bool {
        self.settled_on_open
    }

    /// Solves the mates again when they tie parts of sub-assemblies that are worked out
    /// ([`crate::worked_out`]) and do not hold where those have them now. `package` is the file
    /// just opened: what it keeps of a sub-assembly is what its mates were solved on. Not an edit:
    /// it follows from the parts. When the mates cannot hold, the parts stay and the status says
    /// so. True when parts were moved.
    pub(crate) fn settle_on_children(&mut self, package: Option<&AssemblyPackage>) -> bool {
        self.out_of_place = None;
        if !self.store.iter().any(|(_, d)| d.worked) {
            return false;
        }
        let follows = {
            let holders = self.mate_holders();
            let ends = holders.iter().flat_map(|(under, holder)| {
                let mates = holder.known_mates();
                mates.flat_map(move |m| m.ends().into_iter().map(move |e| [under.steps(), e.path.steps()].concat()))
            });
            let worked = |path: OccurrencePath| {
                let d = self.store.get(self.table.definition(self.table.find(&path)?));
                Some(d.worked && !package.is_some_and(|p| crate::worked_out::is_kept(p, d)))
            };
            let mut above: Vec<OccurrencePath> = ends
                .flat_map(|s| (1..s.len()).map(move |k| OccurrencePath(s[..k].to_vec())).collect::<Vec<_>>())
                .collect();
            above.sort();
            above.dedup();
            above.into_iter().any(|path| worked(path) == Some(true))
        };
        if !follows {
            return false;
        }
        self.finish_loading();
        if self.mates_hold().unwrap_or(true) {
            return false;
        }
        let before = self.assembly.clone();
        // What is buried in what now is as it is: nobody is at work on it.
        let still = std::mem::replace(&mut self.reach_still, true);
        let solved = self.solve_shown();
        self.reach_still = still;
        self.solver_status = None;
        if let Err(refusal) = solved {
            if *self.assembly != before {
                self.assembly = before.into();
                self.reflatten();
            }
            self.out_of_place = Some(refusal.to_string());
            return false;
        }
        true
    }

    /// The sub-assemblies shown that may not have their parts where they belong, by name, and why;
    /// and this assembly, when its mates cannot hold where they have them.
    pub fn doubts(&self) -> Vec<(String, String)> {
        let mut said: HashSet<DefinitionIndex> = HashSet::new();
        let own = self.out_of_place.iter().map(|why| {
            (self.name().to_owned(), format!("{why}. Its parts are where they last were; change or delete that mate"))
        });
        let mut out: Vec<(String, String)> = own.collect();
        for row in (1..self.table.len() as u32).map(OccurrenceIndex) {
            let (flags, i) = (self.table.flags(row), self.table.definition(row));
            if flags.has(Flags::REMOVED) || flags.has(Flags::SUPPRESSED) {
                continue;
            }
            // One that is in doubt for what is inside it says the same as that.
            if let Some(why) = &self.store.get(i).unsettled
                && said.insert(i)
                && let why = why.to_string()
                && !out.iter().any(|(_, known)| *known == why)
            {
                out.push((self.listed_label(row), why));
            }
        }
        out
    }

    /// The sub-assembly `id` with `truth` as its own, as the file at `path` would open, its
    /// copies looked for in `packages`, and the parts that could not be read to tell whether its
    /// mates hold.
    pub(crate) fn from_placement(
        id: DocumentId,
        truth: Assembly,
        path: Option<&Path>,
        packages: Vec<AssemblyPackage>,
        options: OpenOptions,
    ) -> Result<(AssemblyDocument, BTreeSet<String>), LoadError> {
        let mut lookup = Lookup::with_packages(packages, path, &options);
        let mut doc = AssemblyDocument::from_parts(path.map(Path::to_path_buf), id, truth, Vec::new(), options);
        doc.restructure(&mut lookup)?;
        doc.start_loading(lookup);
        let (_, missed) = doc.noting_missed(|doc| doc.settle_on_children(None));
        Ok((doc, missed))
    }

    /// Reads the structure for the current truth and replaces the store and table.
    fn restructure(&mut self, lookup: &mut Lookup) -> Result<(), LoadError> {
        let s: Structure =
            load::structure(self.id, self.assembly.semantic_hash(), Arc::new(self.assembly.clone()), lookup)?;
        // Keep the meshes already loaded for definitions that are still shown.
        let old = std::mem::take(&mut self.store);
        let mut store = s.store;
        for (i, d) in old.iter() {
            if let (Some(j), Some(mesh)) = (store.find(&d.key), &d.mesh)
                && store.get(j).state == LoadState::Unresolved
            {
                store.set_mesh(j, mesh.clone(), d.problem.clone().filter(|_| d.state == LoadState::Stale));
                store.get_mut(j).freshness = d.freshness.clone();
                let _ = i;
            }
        }
        // The indices of cut parts go with the old store; their pictures are kept.
        for (i, shape) in self.cut_shapes.drain() {
            if let Some(mesh) = &old.get(i).mesh {
                self.cut_meshes.insert(old.get(i).key.clone(), (mesh.clone(), shape.built));
            }
        }
        self.store = store;
        self.table = s.table;
        self.table.refresh_bounds(&self.store);
        // Built now, on whatever thread opens the document, rather than on the first
        // mesh to arrive.
        self.table.rows_of_definitions(self.store.len());
        self.root = s.root;
        self.refs = s.refs;
        self.parents = s.parents;
        self.packages = lookup.packages.clone();
        self.exact.clear();
        self.mechanism = None;
        self.changes = Changes { structure: true, ..Changes::default() };
        self.bvh = None;
        self.bvh_job = None;
        self.generation += 1;
        Ok(())
    }

    fn start_loading(&mut self, lookup: Lookup) {
        let parts: Vec<(DefinitionIndex, DocRef, Option<Quality>)> = self
            .store
            .iter()
            .filter(|(_, d)| matches!(d.kind, DocKind::Part | DocKind::Mesh) && d.state == LoadState::Unresolved)
            .filter_map(|(i, d)| Some((i, self.refs.get(&i)?.clone(), d.quality)))
            .collect();
        // Every reference is checked, in an assembly never saved too: what a load leaves
        // unanswered nothing else asks about while it goes on.
        let mut refs: Vec<(DefinitionIndex, DocRef, DefinitionIndex)> = if self.options.check_freshness {
            self.refs.iter().map(|(i, r)| (*i, r.clone(), self.parents.get(i).copied().unwrap_or(self.root))).collect()
        } else {
            Vec::new()
        };
        refs.sort_by_key(|(i, _, _)| *i);
        let freshness = load::Freshen { refs, root: self.root };
        self.loading = Some(load::spawn(lookup, parts, freshness, self.options.threads));
    }

    /// Takes in what the background loader has found so far, one batch at a time,
    /// until `budget` is spent (at least one batch); the rest waits for the next call.
    /// Returns true while loading goes on.
    pub fn poll(&mut self, budget: std::time::Duration) -> bool {
        let started = web_time::Instant::now();
        self.take_levels();
        loop {
            let Some(handle) = self.loading.as_mut() else { return false };
            let Some(event) = handle.try_event() else { break };
            self.apply_event(event);
            if started.elapsed() >= budget {
                break;
            }
        }
        let done = self.loading.as_ref().is_some_and(LoadHandle::is_done);
        if done {
            self.loading = None;
            self.show_settled_cuts();
            if self.bvh.is_none() && self.bvh_job.is_none() {
                self.start_bvh();
            }
        }
        !done
    }

    /// Waits for the background loader to finish. Returns how long display and
    /// freshness took, when they ran.
    pub fn finish_loading(&mut self) -> Option<(std::time::Duration, std::time::Duration)> {
        // A file that could not be read may be back since it was last looked for.
        self.proofs.unread.clear();
        let mut times = None;
        let was_loading = self.loading.is_some();
        while let Some(handle) = self.loading.as_mut() {
            match handle.next_event() {
                Some(LoadEvent::Finished { display, freshness }) => times = Some((display, freshness)),
                Some(e) => self.apply_event(e),
                None => self.loading = None,
            }
        }
        if was_loading {
            self.show_settled_cuts();
        }
        times
    }

    /// Asks for the coarse or fine meshes of part definitions, loaded in the
    /// background: from the file's copies, from the part file's display data, or, for
    /// the fine level, rebuilt on the display source's kernel. They arrive through
    /// [`AssemblyDocument::poll`] and [`Changes::levels`]. Levels already loaded or
    /// asked for, standard levels, and definitions without a mesh are skipped.
    pub fn request_levels(&mut self, wanted: &[(DefinitionIndex, Level)]) {
        if wanted.is_empty() {
            return;
        }
        if self.levels.as_ref().is_none_or(|w| w.generation != self.generation) {
            let lookup = Lookup::with_packages(self.packages.clone(), self.path.as_deref(), &self.options);
            self.levels = Some(LevelWorker::spawn(lookup, self.generation));
        }
        let worker = self.levels.as_mut().expect("made above");
        for &(def, level) in wanted {
            // A cut part has only its standard picture.
            if def.0 as usize >= self.store.len() || level == Level::Standard || self.cut_shapes.contains_key(&def) {
                continue;
            }
            let d = self.store.get(def);
            if d.kind != DocKind::Part || d.mesh.is_none() || d.level_mesh(level).is_some() {
                continue;
            }
            let Some(reference) = self.refs.get(&def).cloned() else { continue };
            worker.request(LevelJob { def, reference, quality: d.quality, level });
        }
    }

    /// How many requested levels have not arrived.
    pub fn levels_pending(&self) -> usize {
        self.levels.as_ref().map_or(0, |w| w.pending.len())
    }

    /// Waits until every requested level has arrived or failed. For tools and tests;
    /// the interface polls.
    pub fn finish_levels(&mut self) {
        while self.levels_pending() > 0 {
            if !self.take_levels() {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
    }

    /// Takes in the levels that arrived. Returns true when any did.
    fn take_levels(&mut self) -> bool {
        let Some(worker) = self.levels.as_mut() else { return false };
        if worker.generation != self.generation {
            self.levels = None;
            return false;
        }
        let done = worker.take();
        let any = !done.is_empty();
        // A level that could not be made stays out; the occurrence keeps the level it has.
        for (def, level, mesh) in done {
            if let Ok(m) = mesh {
                self.store.set_level(def, level, m);
                self.changes.levels.push((def, level));
            }
        }
        any
    }

    /// True while meshes or freshness are still arriving.
    pub fn is_loading(&self) -> bool {
        self.loading.is_some()
    }

    fn apply_event(&mut self, e: LoadEvent) {
        match e {
            LoadEvent::Meshes(batch) => {
                for (i, result) in batch {
                    match result {
                        Ok((mesh, stale)) => {
                            self.store.set_mesh(i, mesh, stale);
                            self.table.refresh_definition_bounds(i, &self.store);
                            self.changes.meshes.push(i);
                            // Boxes grew from nothing: the hierarchy is rebuilt when next asked.
                            self.bvh = None;
                        }
                        Err(problem) => self.store.fail(i, problem),
                    }
                }
            }
            LoadEvent::Freshness(batch) => {
                for (i, f) in batch {
                    self.store.get_mut(i).freshness = f;
                }
            }
            LoadEvent::Finished { .. } => {}
        }
    }

    /// The changes since the last call.
    pub fn take_changes(&mut self) -> Changes {
        std::mem::take(&mut self.changes)
    }

    /// The document's id.
    pub fn id(&self) -> DocumentId {
        self.id
    }

    /// The file, once saved or opened.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// The root's truth.
    pub fn assembly(&self) -> &Assembly {
        &self.assembly
    }

    /// The definitions.
    pub fn store(&self) -> &DefinitionStore {
        &self.store
    }

    /// The occurrences.
    pub fn table(&self) -> &OccurrenceTable {
        &self.table
    }

    /// The root assembly's definition.
    pub fn root(&self) -> DefinitionIndex {
        self.root
    }

    /// The reference each definition was reached by.
    pub fn reference(&self, def: DefinitionIndex) -> Option<&DocRef> {
        self.refs.get(&def)
    }

    /// The revision now, unsaved edits included.
    pub fn revision(&self) -> ContentHash {
        self.assembly.revision().clone()
    }

    /// True when there are edits since the last save or open, display settings and a drag let go
    /// but still being solved included.
    pub fn is_dirty(&self) -> bool {
        self.drag_released()
            || self.saved.as_ref() != Some(self.assembly.revision())
            || self.assembly.settings != self.saved_settings
    }

    /// True when closing it would lose something: edits since the last save or open, or an
    /// assembly that has parts and has never had a file, as one a STEP file brought in.
    pub fn is_unsaved(&self) -> bool {
        self.is_dirty() || (self.path.is_none() && !self.assembly.components.is_empty())
    }

    /// Whether the assembly places the document `id`, at any depth.
    pub fn places(&self, id: DocumentId) -> bool {
        self.store.iter().any(|(_, d)| d.key.document == id)
    }

    /// The display settings: a quality for every part, and components shown at their
    /// own. Saved in the file, outside the revision.
    pub fn settings(&self) -> &Settings {
        &self.assembly.settings
    }

    /// The quality the occurrence at `path` is shown at when the assembly overrides
    /// its parts' own: its own override, the nearest above it, or the assembly's
    /// quality for every part. `None` when its parts show at their own.
    pub fn quality_at(&self, path: &OccurrencePath) -> Option<&Quality> {
        self.table.find(path).and_then(|row| self.table.quality(row))
    }

    /// This document as the resolver sees an open one, so a drawing or a parent
    /// assembly resolves to it.
    pub fn as_open(&self) -> OpenDocument {
        OpenDocument { id: self.id, kind: DocKind::Assembly, path: self.path.clone(), revision: self.revision() }
    }

    /// What the document `r` names is called, as this assembly shows it; as its file where
    /// it shows none of it.
    pub(crate) fn source_name(&self, r: &DocRef) -> String {
        let shown = |d: &crate::store::Definition| Some(d.key.document) == r.id && d.key.revision == r.pinned;
        self.store.iter().find(|(_, d)| shown(d)).map_or_else(|| label_of(r), |(_, d)| d.label.clone())
    }

    /// What the assembly is called: as its file, once it has one (see
    /// [`StatedName`](soliddraft_document::StatedName)), and until then the name it was
    /// made with, such as "Assembly1". Tabs, trees, title blocks, lists and exports all
    /// read this.
    pub fn name(&self) -> &str {
        self.called.as_deref().unwrap_or(&self.assembly.name)
    }

    /// The label the tree shows for an occurrence: the component's name, or what its
    /// document is called with its number among those of that name ("bolt<2>"); a pattern
    /// member adds its index. Outside the tree, where nothing shows what holds it, use
    /// [`Self::listed_label`].
    pub fn tree_label(&self, i: OccurrenceIndex) -> String {
        if i == OccurrenceIndex::ROOT {
            return self.name().to_owned();
        }
        Scope::new(&self.assembly, &self.table, &self.store).label(i)
    }

    /// [`Self::listed_labels`] of one row. A list of many asks for them all at once.
    pub fn listed_label(&self, i: OccurrenceIndex) -> String {
        if i == OccurrenceIndex::ROOT {
            return self.name().to_owned();
        }
        Scope::new(&self.assembly, &self.table, &self.store).listed_label(i)
    }

    /// What each row is called in a list that does not show the tree, by row: the tree's label,
    /// after the sub-assemblies it is in, outermost first, while another row reads the same.
    pub fn listed_labels(&self) -> Vec<String> {
        let mut labels = Scope::new(&self.assembly, &self.table, &self.store).listed_labels();
        // The assembly is called what the tabs call it, which a new one's file does not yet say.
        if let Some(root) = labels.first_mut() {
            *root = self.name().to_owned();
        }
        labels
    }

    /// What lists and messages call the occurrences at `paths`: their listed labels, and a path
    /// that names no occurrence as it is written.
    pub fn listed_names<'a>(&self, paths: impl IntoIterator<Item = &'a OccurrencePath>) -> Vec<String> {
        let labels = std::cell::OnceCell::new();
        let name = |path: &OccurrencePath| match self.table.find(path) {
            Some(row) => labels.get_or_init(|| self.listed_labels())[row.0 as usize].clone(),
            None => path.to_string(),
        };
        paths.into_iter().map(name).collect()
    }

    /// What a pick names, as a selection that outlives this session: the occurrence's
    /// path and, when a face was picked, the part's persistent name for it (empty when
    /// the display copy has none).
    pub fn selection(&self, picked: &crate::scene::Picked) -> Selection {
        let def = self.store.get(self.table.definition(picked.occurrence));
        let face =
            picked.face.and_then(|f| def.mesh.as_ref().and_then(|m| m.faces.get(f as usize)).map(|f| f.name.clone()));
        Selection { path: self.table.path(picked.occurrence), face }
    }

    /// The hierarchy of occurrence boxes, refitted after moves. Once loading is done
    /// it is built on a background thread ([`AssemblyDocument::poll`] starts it); this
    /// waits for that build, or builds it here when none is under way.
    pub fn bvh(&mut self) -> &crate::bvh::Bvh {
        if let Some((_, rx)) = self.bvh_job.take()
            && let Ok(b) = rx.recv()
        {
            self.install_bvh(b);
        }
        let stale = self.bvh.as_ref().is_none_or(|(n, _)| *n != self.table.len());
        if stale {
            self.bvh = Some((self.table.len(), crate::bvh::Bvh::build(&self.table)));
            self.bvh_moved.clear();
        }
        self.refit_bvh();
        &self.bvh.as_ref().expect("built above").1
    }

    /// The hierarchy if it is ready, without waiting: for the interface, which asks
    /// every frame and must never stall on a build.
    pub fn bvh_ready(&mut self) -> Option<&crate::bvh::Bvh> {
        if let Some((generation, rx)) = &self.bvh_job
            && let Ok(b) = rx.try_recv()
        {
            let current = *generation == self.generation;
            self.bvh_job = None;
            if current {
                self.install_bvh(b);
            }
        }
        if self.bvh.as_ref().is_some_and(|(n, _)| *n == self.table.len()) {
            self.refit_bvh();
            return self.bvh.as_ref().map(|(_, b)| b);
        }
        None
    }

    fn install_bvh(&mut self, b: crate::bvh::Bvh) {
        // Rows moved while it was built are refitted next.
        self.bvh = Some((self.table.len(), b));
    }

    fn refit_bvh(&mut self) {
        if self.bvh_moved.is_empty() {
            return;
        }
        let moved = std::mem::take(&mut self.bvh_moved);
        if let Some((_, b)) = self.bvh.as_mut() {
            b.refit(&self.table, &moved);
        }
    }

    /// Starts building the hierarchy on another thread from a copy of the boxes, or
    /// builds it now when the document loads on the caller's thread.
    fn start_bvh(&mut self) {
        if self.options.loads_here() {
            self.bvh = Some((self.table.len(), crate::bvh::Bvh::build(&self.table)));
            self.bvh_moved.clear();
            return;
        }
        let (bounds, flags) = (self.table.all_bounds().to_vec(), self.table.all_flags().to_vec());
        let origin = self.table.bounds(OccurrenceIndex::ROOT).center();
        let (tx, rx) = std::sync::mpsc::channel();
        let started = std::thread::Builder::new().name("assembly bvh".into()).spawn(move || {
            let _ = tx.send(crate::bvh::Bvh::build_from(&bounds, &flags, origin));
        });
        if started.is_ok() {
            self.bvh_moved.clear();
            self.bvh_job = Some((self.generation, rx));
        }
    }

    // ----- edits -----

    pub(crate) fn row(&self, path: &OccurrencePath) -> Result<OccurrenceIndex, EditError> {
        if path.is_root() {
            return Err(EditError::Root);
        }
        self.table.find(path).ok_or_else(|| EditError::NoOccurrence(path.clone()))
    }

    pub(crate) fn row_state(&self, row: OccurrenceIndex) -> RowState {
        let f = self.table.flags(row);
        RowState {
            path: self.table.path(row),
            local: Scope::new(&self.assembly, &self.table, &self.store)
                .local(&self.table.path(row))
                .unwrap_or(self.table.local(row)),
            hidden: f.has(Flags::HIDDEN_SELF),
            suppressed: f.has(Flags::SUPPRESSED_SELF),
        }
    }

    pub(crate) fn image(&self, components: &[ComponentId], overrides: &[OccurrencePath]) -> TruthImage {
        TruthImage {
            components: components.iter().map(|c| (*c, self.assembly.component(*c).cloned())).collect(),
            overrides: overrides.iter().map(|p| (p.clone(), self.assembly.override_at(p).cloned())).collect(),
            sources: Vec::new(),
            patterns: Vec::new(),
            colours: None,
            viewport_states: None,
            settings: None,
            design: None,
            configured: None,
            cuts: None,
            item_numbers: None,
            numbers_used: None,
            whole: None,
            next_id: self.assembly.next_id,
        }
    }

    /// Where an occurrence's state lives in the root's truth: its component when it is
    /// one of the root's own, otherwise an override at its path.
    pub(crate) fn owner(path: &OccurrencePath) -> Result<ComponentId, OccurrencePath> {
        match path.steps() {
            [s] if s.member.is_none() => Ok(s.component),
            _ => Err(path.clone()),
        }
    }

    /// Records the bill's item numbers from before an edit, when the edit changed them,
    /// as part of its undo step.
    pub(crate) fn keep_item_numbers(&mut self, was: &[ItemNumber], before: &mut TruthImage) {
        if let Some(kept) = self.item_numbers_to_keep(was) {
            before.item_numbers = Some(std::mem::replace(&mut self.assembly.item_numbers, kept));
        }
    }

    /// Gives each component of the root made since the last call its number, kept from
    /// then on: the next one no copy of its part ever had, passing over a number another
    /// component of its name holds. True when any was given. Numbers are outside the
    /// revision, so an assembly numbered on opening has no unsaved change.
    fn give_numbers(&mut self) -> bool {
        let mut used = self.assembly.numbers_used.clone();
        let mut taken: HashMap<&str, HashSet<u32>> = HashMap::new();
        let mut unnumbered = Vec::new();
        for row in self.table.children(OccurrenceIndex::ROOT).filter(|r| self.table.step(*r).member.is_none()) {
            let id = self.table.step(row).component;
            let Some(component) = self.assembly.component(id) else { continue };
            let Some(source) = self.assembly.source(component.source) else { continue };
            let Some(document) = source.document.id else { continue };
            let name = self.store.get(self.table.definition(row)).label.as_str();
            match component.number {
                Some(number) => {
                    taken.entry(name).or_default().insert(number);
                    let highest = used.entry(document).or_default();
                    *highest = number.max(*highest);
                }
                None => unnumbered.push((id, document, name)),
            }
        }
        unnumbered.sort_unstable();
        let mut given = Vec::with_capacity(unnumbered.len());
        for (id, document, name) in unnumbered {
            let highest = used.entry(document).or_default();
            let taken = taken.entry(name).or_default();
            *highest += 1;
            while !taken.insert(*highest) {
                *highest += 1;
            }
            given.push((id, *highest));
        }
        let changed = !given.is_empty() || used != self.assembly.numbers_used;
        for (id, number) in given {
            if let Some(component) = self.assembly.component_mut(id) {
                component.number = Some(number);
            }
        }
        if changed {
            self.assembly.numbers_used = used;
            self.table.forget_numbers();
        }
        changed
    }

    /// Takes the truth now as the undo step `label`, once what follows from it is worked out:
    /// the parts as the cuts leave them and the mated parts where the mates put them
    /// ([`AssemblyDocument::settle`]). Every change to the truth ends here. One whose cuts and
    /// mates cannot agree is taken back whole and refused. True when parts were moved to
    /// follow the cuts.
    pub(crate) fn record(&mut self, label: &str, mut edited: Edited) -> Result<bool, MateRefusal> {
        self.solver_status = None;
        self.restart_reach();
        let settled = self.settle(&mut edited);
        let used = self.assembly.numbers_used.clone();
        if self.give_numbers() {
            edited.before.numbers_used = Some(used);
        }
        let Edited { before, rows: rows_before, removed, files } = edited;
        let after = self.reimage(&before);
        let rows_after = rows_before.iter().filter_map(|r| Some(self.row_state(self.table.find(&r.path)?))).collect();
        let record = Record { label: label.to_owned(), before, after, rows_before, rows_after, removed, files };
        if settled.is_err() {
            self.apply_record(&record, true);
            return settled;
        }
        self.undo.push(record);
        self.redo.clear();
        settled
    }

    /// Makes `truth`, with parts moved on after the last edit, part of that edit's undo step. True as
    /// [`Self::publish`] says it.
    pub(crate) fn publish_with_last(&mut self, truth: Assembly) -> Result<bool, MateRefusal> {
        let solved = self.publish("Move clear", truth)?;
        if self.undo.len() < 2 {
            return Ok(solved);
        }
        let (Some(last), Some(mut step)) = (self.undo.pop(), self.undo.pop()) else { return Ok(solved) };
        step.before.fill(last.before);
        for row in last.rows_before {
            if !step.rows_before.iter().any(|r| r.path == row.path) {
                step.rows_before.push(row);
            }
        }
        step.removed.extend(last.removed);
        step.files.extend(last.files);
        step.after = self.reimage(&step.before);
        let rows = step.rows_before.iter().filter_map(|r| self.table.find(&r.path));
        step.rows_after = rows.map(|row| self.row_state(row)).collect();
        self.undo.push(step);
        Ok(solved)
    }

    /// Works out what follows from the truth as it is. A mate may hold a part to a hole that a
    /// cut makes, and where a cut makes its hole follows from where the parts are, so the
    /// shapes and the poses are worked out in turn until the mates have been solved on the
    /// shapes shown. Each turn settles what hangs on one more cut, so a chain of them is done
    /// after as many turns as there are cuts; what still moves then runs in a circle and is
    /// refused. True when the mates were solved again.
    pub(crate) fn settle(&mut self, edited: &mut Edited) -> Result<bool, MateRefusal> {
        if !self.has_cuts() {
            return Ok(false);
        }
        let mut solved_on = self.solved_on.take();
        if self.mates_read_cuts() {
            self.finish_loading();
        }
        let turns = self.active_cuts() + 1;
        for turn in 0..=turns {
            self.sync_cuts();
            self.reseat_cuts(edited);
            if self.is_loading() {
                // No mate reads a cut part, so none waits for the shapes.
                self.solved_on = None;
                return Ok(false);
            }
            let shown = self.mated_cuts();
            if solved_on.as_ref() == Some(&shown) {
                self.solved_on = solved_on;
                return Ok(turn > 0);
            }
            if turn < turns {
                self.solve_on_cuts(edited)?;
            }
            solved_on = Some(shown);
        }
        let names = self.mates_on_cuts().join(", ");
        Err(MateRefusal::new(
            crate::mates::RefusalCode::OverConstrained,
            format!(
                "{names} and the cuts cannot agree: the mate moves a part to its hole, and the hole then goes back to \
                 where the cut puts it. Suppress one of them"
            ),
        ))
    }

    /// Shows the cuts of a file just read or a step just undone, whose parts sit where the
    /// mates put them on these very shapes.
    fn show_settled_cuts(&mut self) {
        self.sync_cuts();
        if self.solved_on.is_none() && !self.is_loading() {
            self.solved_on = Some(self.mated_cuts());
        }
    }

    /// Keeps the records of `components` and `overrides` as they are now, and the poses of
    /// their rows, in an edit that did not touch them so far.
    fn keep_poses(&self, edited: &mut Edited, components: &[ComponentId], overrides: &[OccurrencePath]) {
        let paths = components.iter().map(|c| OccurrencePath::from(*c)).chain(overrides.iter().cloned());
        for path in paths {
            if let Some(row) = self.table.find(&path)
                && !edited.rows.iter().any(|r| r.path == path)
            {
                edited.rows.push(self.row_state(row));
            }
        }
        let now = self.image(components, overrides);
        let before = &mut edited.before;
        for (id, c) in now.components {
            if !before.components.iter().any(|(known, _)| *known == id) {
                before.components.push((id, c));
            }
        }
        for (path, o) in now.overrides {
            if !before.overrides.iter().any(|(known, _)| *known == path) {
                before.overrides.push((path, o));
            }
        }
    }

    /// Makes `candidate`, which differs in mates, values, placements, which sub-assemblies are
    /// flexible, and the overrides below the root's components only, the truth, and moves the
    /// rows. What was there goes into `edited`.
    pub(crate) fn take_poses(&mut self, candidate: Assembly, edited: &mut Edited) {
        let changed: Vec<&Component> = candidate
            .components
            .iter()
            .filter(|c| {
                let old = self.assembly.component(c.id);
                old.is_none_or(|old| old.placement != c.placement || old.rigid != c.rigid || old.fixed != c.fixed)
            })
            .collect();
        let ids: Vec<ComponentId> = changed.iter().map(|c| c.id).collect();
        let said = self.assembly.overrides.iter().chain(&candidate.overrides).map(|o| o.path.clone());
        let mut overrides: Vec<OccurrencePath> =
            said.filter(|p| self.assembly.override_at(p) != candidate.override_at(p)).collect();
        overrides.sort();
        overrides.dedup();
        self.keep_poses(edited, &ids, &overrides);
        self.keep_design(edited);
        Design::of(&candidate).restore(&mut self.assembly);
        self.assembly.next_id = candidate.next_id;
        for new in &changed {
            if let Some(c) = self.assembly.component_mut(new.id) {
                c.placement = new.placement;
                c.rigid = new.rigid;
                c.fixed = new.fixed;
            }
        }
        for p in &overrides {
            self.assembly.overrides.retain(|o| o.path != *p);
            self.assembly.overrides.extend(candidate.override_at(p).cloned());
        }
        self.assembly.overrides.sort_by(|a, b| a.path.cmp(&b.path));
        let scope = Scope::new(&self.assembly, &self.table, &self.store);
        let moved = ids.iter().map(|c| OccurrencePath::from(*c)).chain(overrides);
        let placed: Vec<(OccurrenceIndex, Placement)> =
            moved.filter_map(|p| Some((self.table.find(&p)?, scope.local(&p)?))).collect();
        self.place_rows(&placed);
        self.follow_seeds(&ids);
    }

    /// Keeps the mates and values as they are now in an edit that did not touch them so far.
    pub(crate) fn keep_design(&self, edited: &mut Edited) {
        edited.before.design.get_or_insert_with(|| Design::of(&self.assembly));
    }

    /// The records `like` holds, as an edit leaves them. The format says what the truth uses
    /// from then on.
    fn reimage(&mut self, like: &TruthImage) -> TruthImage {
        self.assembly.format = self.assembly.written_format().into();
        TruthImage {
            components: like.components.iter().map(|(c, _)| (*c, self.assembly.component(*c).cloned())).collect(),
            overrides: like.overrides.iter().map(|(p, _)| (p.clone(), self.assembly.override_at(p).cloned())).collect(),
            sources: like.sources.iter().map(|(s, _)| (*s, self.assembly.source(*s).cloned())).collect(),
            patterns: like.patterns.iter().map(|(p, _)| (*p, self.assembly.pattern(*p).cloned())).collect(),
            colours: like.colours.as_ref().map(|(_, _, paths)| {
                (self.assembly.appearances.clone(), self.assembly.snapshots.clone(), paths.clone())
            }),
            viewport_states: like.viewport_states.as_ref().map(|_| self.assembly.viewport_states.clone()),
            settings: like.settings.as_ref().map(|_| self.assembly.settings.clone()),
            design: like.design.as_ref().map(|_| Design::of(&self.assembly)),
            configured: like.configured.as_ref().map(|_| Configured::of(&self.assembly)),
            cuts: like.cuts.as_ref().map(|_| self.assembly.cuts.clone()),
            item_numbers: like.item_numbers.as_ref().map(|_| self.assembly.item_numbers.clone()),
            numbers_used: like.numbers_used.as_ref().map(|_| self.assembly.numbers_used.clone()),
            whole: like.whole.as_ref().map(|_| Box::new(self.assembly.clone())),
            next_id: self.assembly.next_id,
        }
    }

    /// Moves occurrences to new placements relative to the assembly that contains
    /// each. A part inside a rigid sub-assembly takes the sub-assembly along. One undo step.
    pub fn move_to(&mut self, moves: &[(OccurrencePath, Placement)]) -> Result<(), EditError> {
        self.cancel_drag();
        // They stay where they are put by hand.
        self.forget_reach();
        for (path, _) in moves {
            self.row(path)?;
            self.check_free(path)?;
        }
        let moves = {
            let scope = Scope::new(&self.assembly, &self.table, &self.store);
            let mut out: Vec<(OccurrencePath, Placement)> = Vec::with_capacity(moves.len());
            for (path, to) in moves {
                let mover = scope.mover(path);
                // Parts of one rigid sub-assembly move together, by the first of them.
                if out.iter().any(|(p, _)| *p == mover) {
                    continue;
                }
                let to = if mover == *path { Some(*to) } else { scope.carrying(path, &mover, to) };
                out.push((mover, to.ok_or_else(|| EditError::NoOccurrence(path.clone()))?));
            }
            out
        };
        let moves = &moves[..];
        let rows: Vec<OccurrenceIndex> = moves.iter().map(|(p, _)| self.row(p)).collect::<Result<_, _>>()?;
        if moves.iter().any(|(p, _)| self.is_mated(p)) {
            return self.move_mated(moves);
        }
        let (comps, ovs) = split_owners(moves.iter().map(|(p, _)| p));
        let before = self.image(&comps, &ovs);
        let rows_before = rows.iter().map(|r| self.row_state(*r)).collect();
        for (path, placement) in moves {
            match Self::owner(path) {
                Ok(c) => self.assembly.component_mut(c).ok_or(EditError::NoComponent(c))?.placement = *placement,
                Err(p) => self.assembly.override_mut(&p).placement = Some(*placement),
            }
        }
        let placed: Vec<_> = rows.iter().copied().zip(moves.iter().map(|(_, p)| *p)).collect();
        self.place_rows(&placed);
        self.follow_seeds(&comps);
        self.record("Move", Edited { rows: rows_before, ..Edited::of(before) })?;
        Ok(())
    }

    /// Puts the copies of every pattern of `seeds` where the pattern now places them,
    /// as reading the file would. A copy with a placement of its own keeps it.
    fn follow_seeds(&mut self, seeds: &[ComponentId]) {
        let mut placed = Vec::new();
        for p in &self.assembly.patterns {
            // A pattern that follows a part moves its copies with that part too.
            let followed = p.rule.follows().is_some_and(|c| seeds.contains(&c));
            for &id in p.seeds.iter().filter(|s| followed || seeds.contains(s)) {
                let Some(seed) = self.assembly.component(id) else { continue };
                for i in p.members() {
                    let path = OccurrencePath::root().child(Step::member(id, p.id, i));
                    if self.assembly.override_at(&path).is_some_and(|o| o.placement.is_some()) {
                        continue;
                    }
                    placed.push((path, self.assembly.member_placement(p, i).compose(&seed.placement)));
                }
            }
        }
        let rows: Vec<_> = placed
            .into_iter()
            .filter_map(|(path, local)| self.table.find(&path).map(|row| (row, local)))
            .filter(|(row, local)| self.table.local(*row) != *local)
            .collect();
        self.place_rows(&rows);
    }

    /// Moves table rows to new placements together, noting what moved for the display.
    pub(crate) fn place_rows(&mut self, rows: &[(OccurrenceIndex, Placement)]) {
        if rows.is_empty() {
            return;
        }
        let moved = self.table.set_locals(rows, &self.store);
        self.bvh_moved.extend(moved.iter().copied());
        self.changes.moved.extend(moved);
    }

    /// Moves occurrences by `delta`, applied in the root's frame after their current
    /// placement. One undo step. An occurrence inside another one that is moved goes
    /// with it, so it is moved once, not again on its own.
    pub fn move_by(&mut self, paths: &[OccurrencePath], delta: &Placement) -> Result<(), EditError> {
        self.cancel_drag();
        for p in paths {
            self.row(p)?;
        }
        let mut top: Vec<&OccurrencePath> = paths.iter().collect();
        top.sort();
        top.dedup();
        // In path order an ancestor comes before everything under it.
        let mut kept: Vec<&OccurrencePath> = Vec::with_capacity(top.len());
        for p in top {
            if !kept.last().is_some_and(|k| p.starts_with(k)) {
                kept.push(p);
            }
        }
        let mut moves = Vec::with_capacity(kept.len());
        for p in kept {
            let row = self.row(p)?;
            let parent_world = self.table.parent(row).map(|r| self.table.world(r)).unwrap_or_default();
            let world = delta.compose(&self.table.world(row));
            moves.push((p.clone(), parent_world.inverse().compose(&world)));
        }
        self.move_to(&moves)
    }

    /// Applies a display state edit and refreshes the occurrence view.
    pub fn change_viewport_states(
        &mut self,
        states: soliddraft_document::display_state::DisplayStates<crate::AssemblyDisplay>,
    ) -> Result<(), EditError> {
        crate::schema::check_viewport_states(&states).map_err(EditError::Invalid)?;
        if states == self.assembly.viewport_states {
            return Ok(());
        }
        self.cancel_drag();
        let mut before = self.image(&[], &[]);
        before.viewport_states = Some(std::mem::replace(&mut self.assembly.viewport_states, states));
        self.reflatten();
        self.record("Change display state", Edited::of(before))?;
        Ok(())
    }

    /// Hides or shows occurrences. One undo step.
    pub fn set_hidden(&mut self, paths: &[OccurrencePath], hidden: bool) -> Result<(), EditError> {
        let choices: Vec<_> = paths.iter().map(|p| (p.clone(), hidden)).collect();
        self.show_and_hide(if hidden { "Hide" } else { "Show" }, &choices)
    }

    /// Shows the occurrences at `keep` and hides the rest. What is inside one of them stays
    /// as it is, unless it is named too. One undo step.
    pub fn isolate(&mut self, keep: &[OccurrencePath]) -> Result<(), EditError> {
        for path in keep {
            self.row(path)?;
        }
        let mut choices = Vec::new();
        let mut stack: Vec<OccurrenceIndex> = self.table.children(OccurrenceIndex::ROOT).collect();
        while let Some(row) = stack.pop() {
            let flags = self.table.flags(row);
            if flags.has(Flags::REMOVED) {
                continue;
            }
            let path = self.table.path(row);
            let holds_one = keep.iter().any(|k| *k != path && k.starts_with(&path));
            let hidden = !holds_one && !keep.contains(&path);
            let inside = keep.iter().any(|k| *k != path && path.starts_with(k));
            if flags.has(Flags::HIDDEN_SELF) != hidden && !(hidden && inside) {
                choices.push((path, hidden));
            }
            if holds_one {
                stack.extend(self.table.children(row));
            }
        }
        self.show_and_hide("Isolate", &choices)
    }

    /// Every occurrence hidden by its own choice, at any depth.
    pub fn hidden(&self) -> Vec<OccurrencePath> {
        (1..self.table.len())
            .map(|r| OccurrenceIndex(r as u32))
            .filter(|r| self.table.flags(*r).has(Flags::HIDDEN_SELF) && !self.table.flags(*r).has(Flags::REMOVED))
            .map(|r| self.table.path(r))
            .collect()
    }

    /// Every occurrence suppressed by its own choice, at any depth.
    pub fn suppressed(&self) -> Vec<OccurrencePath> {
        (1..self.table.len())
            .map(|r| OccurrenceIndex(r as u32))
            .filter(|r| self.table.flags(*r).has(Flags::SUPPRESSED_SELF) && !self.table.flags(*r).has(Flags::REMOVED))
            .map(|r| self.table.path(r))
            .collect()
    }

    /// The assembly's own mates that hold nothing because a part of theirs is suppressed. They
    /// hold again when it is back.
    pub fn waiting_mates(&self) -> Vec<MateId> {
        let scope = Scope::new(&self.assembly, &self.table, &self.store);
        let left_out = |m: &&Mate| scope.left_out(&OccurrencePath::root(), m);
        self.assembly.known_mates().filter(left_out).map(Mate::id).collect()
    }

    /// Hides each occurrence, or shows it, as its choice says. One undo step, or none
    /// without a choice.
    fn show_and_hide(&mut self, label: &'static str, choices: &[(OccurrencePath, bool)]) -> Result<(), EditError> {
        if choices.is_empty() {
            return Ok(());
        }
        self.cancel_drag();
        let paths: Vec<&OccurrencePath> = choices.iter().map(|(path, _)| path).collect();
        let rows: Vec<OccurrenceIndex> = paths.iter().map(|p| self.row(p)).collect::<Result<_, _>>()?;
        if let Some(mut display) = self.assembly.viewport_state().cloned() {
            display.view.hidden.retain(|(p, _)| !paths.contains(&p));
            display.view.hidden.extend(choices.iter().cloned());
            let mut states = self.assembly.viewport_states.clone();
            states.put(display).map_err(EditError::Invalid)?;
            return self.change_viewport_states(states);
        }
        let (comps, ovs) = split_owners(paths.iter().copied());
        let before = self.image(&comps, &ovs);
        let rows_before = rows.iter().map(|r| self.row_state(*r)).collect();
        for ((path, hidden), row) in choices.iter().zip(&rows) {
            match Self::owner(path) {
                Ok(c) => self.assembly.component_mut(c).ok_or(EditError::NoComponent(c))?.hidden = *hidden,
                Err(p) => self.assembly.override_mut(&p).hidden = Some(*hidden),
            }
            let changed = self.table.set_hidden(*row, *hidden);
            self.changes.flags.extend(changed);
        }
        self.record(label, Edited { rows: rows_before, ..Edited::of(before) })?;
        Ok(())
    }

    /// Suppresses or unsuppresses occurrences. One undo step. What is suppressed is left
    /// out of mates and solves, so unsuppressing works out again what follows from the
    /// parts, as showing a configuration does, and is refused when the mates cannot all
    /// hold. A sub-assembly that was suppressed when the document opened has no rows below
    /// it; unsuppressing it rereads the structure.
    pub fn set_suppressed(&mut self, paths: &[OccurrencePath], suppressed: bool) -> Result<(), EditError> {
        self.remembering_mates(|doc| doc.suppress(paths, suppressed))
    }

    fn suppress(&mut self, paths: &[OccurrencePath], suppressed: bool) -> Result<(), EditError> {
        self.cancel_drag();
        let rows: Vec<OccurrenceIndex> = paths.iter().map(|p| self.row(p)).collect::<Result<_, _>>()?;
        if !suppressed && self.works_out_from_parts(paths) {
            self.finish_loading();
            let mut truth = self.assembly.clone();
            for path in paths {
                match Self::owner(path) {
                    Ok(c) => truth.component_mut(c).ok_or(EditError::NoComponent(c))?.suppressed = false,
                    Err(p) => truth.override_mut(&p).suppressed = Some(false),
                }
            }
            return self.reshow("Unsuppress", truth).map(drop);
        }
        let (comps, ovs) = split_owners(paths.iter());
        // Suppressing can take rows away, or split a sub-assembly's row in two.
        let numbered = if suppressed { self.item_numbering() } else { Vec::new() };
        let mut before = self.image(&comps, &ovs);
        let rows_before = rows.iter().map(|r| self.row_state(*r)).collect();
        for (path, row) in paths.iter().zip(&rows) {
            match Self::owner(path) {
                Ok(c) => self.assembly.component_mut(c).ok_or(EditError::NoComponent(c))?.suppressed = suppressed,
                Err(p) => self.assembly.override_mut(&p).suppressed = Some(suppressed),
            }
            let changed = self.table.set_suppressed(*row, suppressed);
            self.changes.flags.extend(changed);
        }
        if suppressed {
            self.keep_item_numbers(&numbered, &mut before);
        }
        let label = if suppressed { "Suppress" } else { "Unsuppress" };
        self.record(label, Edited { rows: rows_before, ..Edited::of(before) })?;
        if !suppressed {
            self.regrow();
        }
        Ok(())
    }

    /// Whether anything on the components holding `paths` can be worked out from the parts
    /// they show: a mate here or in a sub-assembly, a followed pattern, a cut or a chosen
    /// configuration. Without one, showing them again changes rows only.
    fn works_out_from_parts(&self, paths: &[OccurrencePath]) -> bool {
        let held = paths.iter().filter_map(|p| self.assembly.component(p.steps().first()?.component));
        let of_their_own = held
            .filter_map(|c| self.assembly.source(c.source))
            .any(|s| s.document.kind == DocKind::Assembly || s.document.configuration.is_some());
        of_their_own
            || self.assembly.known_mates().next().is_some()
            || self.assembly.patterns.iter().any(|p| p.rule.follows().is_some())
            || self.has_cuts()
    }

    /// Rereads the structure when a sub-assembly that is shown has no rows below it
    /// though it places components: it was read while it, or an assembly above it, was
    /// suppressed. Called after anything clears a suppression, at any depth.
    fn regrow(&mut self) {
        let unread = (1..self.table.len()).map(|r| OccurrenceIndex(r as u32)).any(|row| {
            let f = self.table.flags(row);
            f.has(Flags::ASSEMBLY)
                && !f.has(Flags::SUPPRESSED)
                && !f.has(Flags::REMOVED)
                && self.table.children(row).next().is_none()
                && self.store.get(self.table.definition(row)).assembly.as_ref().is_none_or(|a| !a.components.is_empty())
        });
        if unread {
            self.reflatten();
        }
    }

    /// Gives occurrences an assembly-level colour, or takes it away (`None`). In this
    /// assembly every face of every part under each occurrence then shows the
    /// appearance, replacing the parts' own colours; the part files keep theirs. One
    /// undo step.
    pub fn set_colour(&mut self, paths: &[OccurrencePath], appearance: Option<Appearance>) -> Result<(), EditError> {
        self.cancel_drag();
        let rows: Vec<OccurrenceIndex> = paths.iter().map(|p| self.row(p)).collect::<Result<_, _>>()?;
        if let Some(a) = &appearance
            && let Some(problem) = a.problems().first()
        {
            return Err(EditError::Invalid(format!("the appearance's {} {}", problem.field, problem.message)));
        }
        if let Some(mut display) = self.assembly.viewport_state().cloned() {
            display.view.appearances.retain(|(p, _)| !paths.contains(p));
            if let Some(appearance) = appearance {
                display.view.appearances.extend(paths.iter().map(|p| (p.clone(), appearance.clone())));
            }
            let mut states = self.assembly.viewport_states.clone();
            states.put(display).map_err(EditError::Invalid)?;
            return self.change_viewport_states(states);
        }
        let mut before = self.image(&[], &[]);
        before.colours = Some((self.assembly.appearances.clone(), self.assembly.snapshots.clone(), paths.to_vec()));
        for (path, row) in paths.iter().zip(&rows) {
            self.assembly.set_colour(path, appearance.clone());
            // Without the root's colour the occurrence shows one an assembly inside sets.
            let shown = self.own_colour(path);
            let changed = self.table.set_colour(*row, shown.as_ref());
            self.changes.colours.extend(changed);
        }
        self.record(if appearance.is_some() { "Colour" } else { "Remove colour" }, Edited::of(before))?;
        Ok(())
    }

    /// The colour the occurrence at `path` has of its own, as reading the file would give
    /// it: the root's, or else that of the outermost sub-assembly on the way that colours
    /// it. `None` when it shows what is above it.
    fn own_colour(&self, path: &OccurrencePath) -> Option<Appearance> {
        if let Some(a) = self.assembly.colour_at(path, None) {
            return Some(a.clone());
        }
        let steps = path.steps();
        (1..steps.len()).find_map(|k| {
            let holder = self.table.find(&OccurrencePath(steps[..k].to_vec()))?;
            let sub = self.store.get(self.table.definition(holder)).assembly.as_deref()?;
            sub.colour_at(&OccurrencePath(steps[k..].to_vec()), None).cloned()
        })
    }

    /// Shows occurrences, and everything under them, at `quality` instead of their
    /// parts' own, or takes the override away (`None`). The parts are re-tessellated
    /// for these occurrences only: other placements of the same parts keep their
    /// meshes. The assembly's revision does not change. One undo step.
    pub fn set_quality(&mut self, paths: &[OccurrencePath], quality: Option<Quality>) -> Result<(), EditError> {
        self.cancel_drag();
        for p in paths {
            self.row(p)?;
        }
        if let Some(q) = &quality {
            q.check().map_err(EditError::Invalid)?;
        }
        let mut next = self.assembly.settings.clone();
        for p in paths {
            next.set_override(&p.to_string(), quality);
        }
        self.change_settings(if quality.is_some() { "Quality" } else { "Remove quality" }, next)
    }

    /// Shows every part of the assembly at `quality` instead of at its own, or at its
    /// own again with [`Quality::Auto`]. Overrides on components still win. One undo
    /// step; the revision does not change.
    pub fn set_viewport_quality(&mut self, quality: Quality) -> Result<(), EditError> {
        self.cancel_drag();
        quality.check().map_err(EditError::Invalid)?;
        let next = Settings { viewport: quality, ..self.assembly.settings.clone() };
        self.change_settings("Assembly quality", next)
    }

    fn change_settings(&mut self, label: &str, next: Settings) -> Result<(), EditError> {
        if next == self.assembly.settings {
            return Ok(());
        }
        let mut before = self.image(&[], &[]);
        before.settings = Some(self.assembly.settings.clone());
        self.assembly.settings = next;
        self.reflatten();
        self.record(label, Edited::of(before))?;
        Ok(())
    }

    /// The configurations root component `component` can show: a part's from its file at
    /// the revision it is pinned at, Default first; a sub-assembly's from its file there.
    pub fn configurations_for(&mut self, component: ComponentId) -> Result<Vec<String>, EditError> {
        Ok(self.configuration_choices(component)?.into_iter().map(|(_, name)| name).collect())
    }

    /// The configuration root component `component` shows, by name; `None` for the one
    /// its file was saved in.
    pub fn configuration_of(&mut self, component: ComponentId) -> Result<Option<String>, EditError> {
        let c = self.assembly.component(component).ok_or(EditError::NoComponent(component))?;
        let Some(id) = self.assembly.source(c.source).and_then(|s| s.document.configuration.clone()) else {
            return Ok(None);
        };
        let choices = self.configuration_choices(component)?;
        Ok(Some(choices.into_iter().find(|(c, _)| *c == id).map_or(id.0, |(_, name)| name)))
    }

    /// The name of the configuration `definition` shows, the one its file was saved in
    /// included, and the names it can show; `None` for a file with no configurations.
    /// Read from the file once per definition, so it can be asked every frame.
    pub fn shown_configuration(&mut self, definition: DefinitionIndex) -> Option<Arc<ShownConfiguration>> {
        let key = self.store.get(definition).key.clone();
        if let Some(found) = self.shown_configurations.get(&key) {
            return found.clone();
        }
        // A definition not read yet is asked again; a file that cannot be read is not
        // until the next Update, so that asking every frame costs nothing.

        let d = self.store.get(definition);
        let read = match d.kind {
            DocKind::Assembly => d.original.is_some() || d.assembly.is_some(),
            _ => self.refs.contains_key(&definition),
        };
        if !read {
            return None;
        }
        let shown = self.definition_configurations(definition).ok().and_then(|file| {
            let id = key.configuration.clone().or(file.saved)?;
            let name = file.choices.iter().find(|(c, _)| *c == id).map(|(_, name)| name.clone())?;
            let choices: Vec<String> = file.choices.into_iter().map(|(_, name)| name).collect();
            (choices.len() > 1).then(|| Arc::new(ShownConfiguration { name, choices }))
        });
        self.shown_configurations.insert(key, shown.clone());
        shown
    }

    /// The configuration `definition` shows when it is another than the one its file was
    /// saved in: a placement that names that one is the same as one that names none.
    pub(crate) fn other_configuration(&self, definition: DefinitionIndex) -> Option<ConfigurationId> {
        let shown = self.store.get(definition).key.configuration.clone()?;
        let saved = self.definition_configurations(definition).ok().and_then(|f| f.saved);
        (saved.as_ref() != Some(&shown)).then_some(shown)
    }

    /// What a definition's file says about its configurations: a sub-assembly's from the
    /// structure read, which needs no file, and a part's from its file.
    pub(crate) fn definition_configurations(&self, definition: DefinitionIndex) -> Result<FileConfigurations, String> {
        let d = self.store.get(definition);
        if d.kind == DocKind::Assembly {
            let truth = d.original.as_ref().or(d.assembly.as_ref()).ok_or("the sub-assembly is not loaded")?;
            return Ok(FileConfigurations::of(truth));
        }
        self.file_configurations(self.refs.get(&definition).ok_or("the file is not known")?)
    }

    /// What the part or assembly file `document` pins says about its configurations.
    fn file_configurations(&self, document: &DocRef) -> Result<FileConfigurations, String> {
        let mut document = document.clone();
        document.configuration = None;
        match document.kind {
            DocKind::Part => {
                let part = PartIdentity::read(&self.revision_bytes(&document)?).map_err(|e| e.to_string())?;
                Ok(FileConfigurations { saved: Some(part.saved_configuration()), choices: part.configuration_names() })
            }
            DocKind::Assembly => {
                let package =
                    AssemblyPackage::from_bytes(self.revision_bytes(&document)?).map_err(|e| e.to_string())?;
                Ok(FileConfigurations::of(package.assembly()))
            }
            _ => Ok(FileConfigurations::default()),
        }
    }

    /// The configurations a part or assembly file has at the revision `document` pins.
    pub(crate) fn choices_of(&mut self, document: &DocRef) -> Result<Vec<(ConfigurationId, String)>, EditError> {
        Ok(self.file_configurations(document).map_err(EditError::Invalid)?.choices)
    }

    pub(crate) fn configuration_choices(
        &mut self,
        component: ComponentId,
    ) -> Result<Vec<(ConfigurationId, String)>, EditError> {
        self.finish_loading();
        let c = self.assembly.component(component).ok_or(EditError::NoComponent(component))?;
        let document =
            self.assembly.source(c.source).map(|s| s.document.clone()).ok_or(EditError::NoComponent(component))?;
        match document.kind {
            DocKind::Part => self.choices_of(&document),
            // A sub-assembly's are in the structure already read, with or without its file.
            DocKind::Assembly => {
                let row = self.row(&crate::configure::component_path(component))?;
                let file = self.definition_configurations(self.table.definition(row)).map_err(EditError::Invalid)?;
                Ok(file.choices)
            }
            _ => Err(EditError::Invalid(format!("{} has no configurations", self.source_name(&document)))),
        }
    }

    /// Shows root component `component` in its part's or sub-assembly's configuration
    /// `name`, or in the one its file was saved in (`None`), in the active assembly
    /// configuration. The others keep what they held when they were last left; one added
    /// before the component was, or saved by an earlier version, has nothing held for it
    /// and shows this one until it is left. The component keeps its placement,
    /// its mates are matched to the faces of that configuration and solved again, and the
    /// patterns that follow it read its places again. A name the part or sub-assembly does
    /// not have is refused with the names it has, and nothing changes. One undo step.
    pub fn set_configuration(&mut self, component: ComponentId, name: Option<&str>) -> Result<Reconfigured, EditError> {
        self.cancel_drag();
        let choices = self.configuration_choices(component)?;
        let wanted = match name {
            None => None,
            Some(name) => Some(choices.iter().find(|(_, n)| n == name).map(|(id, _)| id.clone()).ok_or_else(|| {
                let known: Vec<&str> = choices.iter().map(|(_, n)| n.as_str()).collect();
                let has = if known.is_empty() { "none".to_owned() } else { known.join(", ") };
                EditError::Invalid(format!("no configuration {name}; it has {has}"))
            })?),
        };
        let old = self.assembly.component(component).ok_or(EditError::NoComponent(component))?.source;
        let mut document = self.assembly.source(old).ok_or(EditError::NoComponent(component))?.document.clone();
        if document.configuration == wanted {
            return Ok(Reconfigured::default());
        }
        document.configuration = wanted;
        let mut truth = self.assembly.clone();
        let source = truth.add_source(document);
        truth.component_mut(component).expect("checked above").source = source;
        if !truth.components.iter().any(|c| c.source == old) {
            truth.sources.retain(|s| s.id != old);
        }
        self.reshow("Configuration", truth)
    }

    /// Fixes or floats components of the root. Nothing moves. One undo step.
    pub fn set_fixed(&mut self, components: &[ComponentId], fixed: bool) -> Result<(), EditError> {
        self.cancel_drag();
        if let Some(c) = components.iter().find(|c| self.assembly.component(**c).is_none()) {
            return Err(EditError::NoComponent(*c));
        }
        let changing: Vec<ComponentId> = (components.iter().copied())
            .filter(|c| self.assembly.component(*c).is_some_and(|c| c.fixed != fixed))
            .collect();
        if changing.is_empty() {
            return Ok(());
        }
        let before = self.image(&changing, &[]);
        for c in &changing {
            self.assembly.component_mut(*c).expect("checked").fixed = fixed;
        }
        self.record(if fixed { "Fix" } else { "Float" }, Edited::of(before))?;
        Ok(())
    }

    /// Whether the occurrence at `path` is fixed in the assembly that holds it. A pattern's
    /// copy is as its seed.
    pub fn is_fixed(&self, path: &OccurrencePath) -> bool {
        Scope::new(&self.assembly, &self.table, &self.store).fixed(path)
    }

    /// Whether the occurrence at `path` is held to the assembly's origin: what it moves
    /// with is fixed, and so is every flexible sub-assembly around that.
    pub fn is_grounded(&self, path: &OccurrencePath) -> bool {
        let scope = Scope::new(&self.assembly, &self.table, &self.store);
        let mover = scope.mover(path);
        (1..=mover.steps().len()).all(|k| scope.fixed(&OccurrencePath(mover.steps()[..k].to_vec())))
    }

    /// Renames one of the root's components; `None` goes back to the source's name.
    pub fn rename(&mut self, component: ComponentId, name: Option<String>) -> Result<(), EditError> {
        self.cancel_drag();
        let before = self.image(&[component], &[]);
        self.assembly.component_mut(component).ok_or(EditError::NoComponent(component))?.name =
            name.filter(|n| !n.trim().is_empty());
        self.record("Rename", Edited::of(before))?;
        Ok(())
    }

    /// Places `document` (a part or an assembly, pinned at the revision it carries) in
    /// the root at `placement`. Returns the new component. Its display mesh loads like
    /// any other: call [`AssemblyDocument::poll`]. The new structure is read before the
    /// edit is accepted: an assembly that would contain this one, at any depth, is refused
    /// and nothing changes.
    pub fn insert(&mut self, document: DocRef, placement: Placement) -> Result<ComponentId, EditError> {
        self.cancel_drag();
        if !matches!(document.kind, DocKind::Part | DocKind::Assembly | DocKind::Mesh) || !document.is_bound() {
            return Err(EditError::Invalid(
                "only a part, a mesh reference or an assembly with an id can be inserted".into(),
            ));
        }
        if document.id == Some(self.id) {
            return Err(EditError::Invalid("an assembly cannot contain itself".into()));
        }
        self.finish_loading();
        let mut before = self.image(&[], &[]);
        let known = self.assembly.sources.len();
        let source = self.assembly.add_source(document.clone());
        // A part placed again shares its source, which undo must leave as it was.
        let shared = (self.assembly.sources.len() == known).then(|| self.assembly.source(source).cloned()).flatten();
        before.sources.push((source, shared));
        // The first part of an assembly is what the others are placed against.
        let first = self.assembly.components.is_empty();
        let id = self.assembly.add_component(source, placement);
        self.assembly.component_mut(id).expect("just added").fixed = first;
        before.components.push((id, None));
        let mut lookup = Lookup::with_packages(self.packages.clone(), self.path.as_deref(), &self.options);
        if let Err(e) = self.restructure(&mut lookup) {
            // Reading the structure changes nothing until it succeeds: only the truth goes back.
            self.assembly.components.retain(|c| c.id != id);
            if self.assembly.sources.len() > known {
                self.assembly.sources.retain(|s| s.id != source);
            }
            self.assembly.next_id = before.next_id;
            return Err(match e {
                LoadError::Flatten(crate::occurrence::FlattenError::Cycle(at)) => EditError::Cycle(at),
                e => EditError::Invalid(e.to_string()),
            });
        }
        self.start_loading(lookup);
        self.record("Insert component", Edited::of(before))?;
        Ok(id)
    }

    /// Adds a pattern of the root's components. One undo step.
    pub fn add_pattern(&mut self, seeds: Vec<ComponentId>, rule: PatternRule) -> Result<PatternId, EditError> {
        self.cancel_drag();
        if let Some(s) = seeds.iter().find(|s| self.assembly.component(**s).is_none()) {
            return Err(EditError::NoComponent(*s));
        }
        let mut before = self.image(&[], &[]);
        let id = self.assembly.add_pattern(seeds, rule);
        if let Err(e) = self.assembly.validate() {
            self.assembly.patterns.retain(|p| p.id != id);
            self.assembly.next_id = before.next_id;
            return Err(EditError::Invalid(e.0));
        }
        before.patterns.push((id, None));
        self.reflatten();
        self.record("Pattern", Edited::of(before))?;
        Ok(id)
    }

    /// Deletes components of the root, with the patterns that only repeat them, the
    /// overrides below them and the sources no other component places. One undo step.
    pub fn delete(&mut self, components: &[ComponentId]) -> Result<(), EditError> {
        self.cancel_drag();
        if let Some(c) = components.iter().find(|c| self.assembly.component(**c).is_none()) {
            return Err(EditError::NoComponent(*c));
        }
        let gone: HashSet<ComponentId> = components.iter().copied().collect();
        let held: Vec<&str> = self
            .assembly
            .known_mates()
            .filter(|m| m.components().iter().any(|c| gone.contains(c)))
            .map(|m| m.name())
            .collect();
        if !held.is_empty() {
            return Err(EditError::Invalid(format!("delete its mates first: {}", held.join(", "))));
        }
        let numbered = self.item_numbering();
        let mut before = self.image(components, &[]);
        let follows_gone = |p: &Pattern| p.rule.follows().is_some_and(|c| gone.contains(&c));
        let dropped: HashSet<PatternId> =
            self.assembly.patterns.iter().filter(|p| follows_gone(p)).map(|p| p.id).collect();
        if !dropped.is_empty() {
            // Undo then restores the whole truth, so it is kept before anything goes.
            before.whole = Some(Box::new(self.assembly.clone()));
        }
        if !self.assembly.configurations.is_empty()
            || !self.assembly.explode.is_empty()
            || !self.assembly.collision.is_empty()
            || !self.assembly.cuts.is_empty()
            || !self.assembly.simulation.is_empty()
        {
            before.configured = Some(Configured::of(&self.assembly));
        }
        let goes = |p: &OccurrencePath| {
            p.steps().first().is_some_and(|s| {
                gone.contains(&s.component) || s.member.is_some_and(|(pattern, _)| dropped.contains(&pattern))
            })
        };
        let overrides: Vec<OccurrencePath> =
            self.assembly.overrides.iter().filter(|o| goes(&o.path)).map(|o| o.path.clone()).collect();
        before.overrides = overrides.iter().map(|p| (p.clone(), self.assembly.override_at(p).cloned())).collect();
        // The root's colours on what goes, at any depth, go too: a colour must name an
        // occurrence of the assembly for it to save.
        if self.assembly.appearances.iter().any(|c| goes(&c.path)) {
            before.colours = Some((self.assembly.appearances.clone(), self.assembly.snapshots.clone(), Vec::new()));
        }
        if !self.assembly.viewport_states.is_empty() {
            before.viewport_states = Some(self.assembly.viewport_states.clone());
        }
        if !self.assembly.settings.overrides.is_empty() {
            before.settings = Some(self.assembly.settings.clone());
        }
        let patterns: Vec<PatternId> = self
            .assembly
            .patterns
            .iter()
            .filter(|p| follows_gone(p) || p.seeds.iter().any(|s| gone.contains(s)))
            .map(|p| p.id)
            .collect();
        before.patterns = patterns.iter().map(|p| (*p, self.assembly.pattern(*p).cloned())).collect();
        // A source goes with its last component, so a file nothing places any more
        // cannot block an Update.
        let kept: HashSet<SourceId> =
            self.assembly.components.iter().filter(|c| !gone.contains(&c.id)).map(|c| c.source).collect();
        let sources: HashSet<SourceId> = self
            .assembly
            .components
            .iter()
            .filter(|c| gone.contains(&c.id) && !kept.contains(&c.source))
            .map(|c| c.source)
            .collect();
        before.sources =
            self.assembly.sources.iter().filter(|s| sources.contains(&s.id)).map(|s| (s.id, Some(s.clone()))).collect();
        // A pattern that goes with what it follows leaves nothing said about its copies of
        // components that stay.
        self.assembly.forget_components(&gone);
        self.assembly.forget_occurrences(&goes);
        self.assembly.patterns.retain(|p| !dropped.contains(&p.id));
        self.assembly.components.retain(|c| !gone.contains(&c.id));
        self.assembly.sources.retain(|s| !sources.contains(&s.id));
        for p in &mut self.assembly.patterns {
            p.seeds.retain(|s| !gone.contains(s));
        }
        self.assembly.patterns.retain(|p| !p.seeds.is_empty());
        let rows: Vec<OccurrenceIndex> = self
            .table
            .children(OccurrenceIndex::ROOT)
            .filter(|r| gone.contains(&self.table.step(*r).component))
            .collect();
        let removed = self.table.remove_all(&rows);
        self.changes.flags.extend(removed.iter().copied());
        self.keep_item_numbers(&numbered, &mut before);
        if !dropped.is_empty() {
            self.reflatten();
        }
        self.record("Delete", Edited { removed, ..Edited::of(before) })?;
        Ok(())
    }

    /// Rereads the structure from the truth, keeping loaded meshes, and loads what is
    /// new in the background.
    pub(crate) fn reflatten(&mut self) {
        self.finish_loading();
        let mut lookup = Lookup::with_packages(self.packages.clone(), self.path.as_deref(), &self.options);
        if let Err(e) = self.restructure(&mut lookup) {
            // The truth was valid before; an edit that breaks flattening is undone by
            // the caller's undo record.
            log_problem(&e.to_string());
        }
        self.start_loading(lookup);
        // The new rows sit where the truth puts them; show the exploded view again on them.
        if self.posed {
            self.posed = false;
            self.explode_moved.clear();
        }
        if self.exploded {
            self.exploded = false;
            self.explode_moved.clear();
            self.show_explode();
        }
    }

    /// How many accepted edits this assembly can undo.
    pub fn undo_depth(&self) -> usize {
        self.undo.len()
    }

    /// How many undone edits this assembly can redo.
    pub fn redo_depth(&self) -> usize {
        self.redo.len()
    }

    /// How many times undo or redo put the assembly at another step of its history.
    pub fn steps_back(&self) -> u64 {
        self.steps_back
    }

    /// The label of the step undo would revert.
    pub fn undo_label(&self) -> Option<&str> {
        self.undo.last().map(|r| r.label.as_str())
    }

    /// The label of the step redo would repeat.
    pub fn redo_label(&self) -> Option<&str> {
        self.redo.last().map(|r| r.label.as_str())
    }

    /// The files a page holds that undo, or redo, changes with the step. The document has no
    /// folder to put them back in, so the page does it.
    pub fn held_changes(&self, undo: bool) -> Vec<HeldChange> {
        let step = if undo { self.undo.last() } else { self.redo.last() };
        let held = step.into_iter().flat_map(|r| &r.files).filter(|f| !f.on_disk);
        held.map(|f| {
            let (from, to) = if undo { (&f.after, &f.before) } else { (&f.before, &f.after) };
            let name = f.path.file_name().unwrap_or(f.path.as_os_str()).to_string_lossy().into_owned();
            HeldChange { document: f.document, name, from: from.clone(), to: to.clone() }
        })
        .collect()
    }

    /// Reverts the last edit.
    pub fn undo(&mut self) -> bool {
        self.cancel_drag();
        let Some(r) = self.undo.pop() else { return false };
        self.forget_reach();
        self.apply_record(&r, true);
        self.redo.push(r);
        self.steps_back += 1;
        true
    }

    /// Makes an edit that is judged by what it comes to: when `judge` refuses, the step is taken
    /// back as if it had not been made. Redo keeps what it held before a refused edit.
    pub fn try_step<T, E>(
        &mut self,
        edit: impl FnOnce(&mut Self) -> Result<T, E>,
        judge: impl FnOnce(&mut Self, &T) -> Result<(), E>,
    ) -> Result<T, E> {
        let steps = self.undo.len();
        let redo = std::mem::take(&mut self.redo);
        let made = edit(self).and_then(|value| judge(self, &value).map(|()| value));
        // Taken back without counting as Undo: nothing chosen before the edit is let go.
        while made.is_err() && self.undo.len() > steps {
            let Some(refused) = self.undo.pop() else { break };
            self.cancel_drag();
            self.forget_reach();
            self.apply_record(&refused, true);
        }
        if made.is_err() {
            self.redo = redo;
        }
        made
    }

    /// Repeats the last undone edit.
    pub fn redo(&mut self) -> bool {
        self.cancel_drag();
        let Some(r) = self.redo.pop() else { return false };
        self.forget_reach();
        self.apply_record(&r, false);
        self.undo.push(r);
        self.steps_back += 1;
        true
    }

    fn apply_record(&mut self, r: &Record, undo: bool) {
        // The part files first: what the step's truth pins is then on the disk again. One
        // that was changed since, or is open to be changed, is left as it is, and the pin is
        // read from the revisions kept.
        let open = |f: &&FileChange| self.options.open.iter().any(|d| d.id == f.document);
        let files: Vec<FileChange> = r.files.iter().filter(|f| !open(f)).cloned().collect();
        crate::cuts::files::put_back(&files, undo);
        self.restore_record(r, undo);
        self.solved_on = None;
        self.show_settled_cuts();
        // A step back can be from before a sub-assembly's parts went where they are now.
        self.settle_on_children(None);
    }

    fn restore_record(&mut self, r: &Record, undo: bool) {
        let (image, rows) = if undo { (&r.before, &r.rows_before) } else { (&r.after, &r.rows_after) };
        if let Some(whole) = &image.whole {
            self.assembly = (**whole).clone().into();
            self.solver_status = None;
            self.reflatten();
            return;
        }
        if let Some(configured) = &image.configured {
            configured.restore(&mut self.assembly);
        }
        if let Some(used) = &image.numbers_used {
            self.assembly.numbers_used.clone_from(used);
        }
        for (id, c) in &image.components {
            self.assembly.components.retain(|x| x.id != *id);
            if let Some(c) = c {
                self.assembly.components.push(c.clone());
            }
        }
        for (path, o) in &image.overrides {
            self.assembly.overrides.retain(|x| x.path != *path);
            if let Some(o) = o {
                self.assembly.overrides.push(o.clone());
            }
        }
        for (id, s) in &image.sources {
            self.assembly.sources.retain(|x| x.id != *id);
            if let Some(s) = s {
                self.assembly.sources.push(s.clone());
            }
        }
        for (id, p) in &image.patterns {
            self.assembly.patterns.retain(|x| x.id != *id);
            if let Some(p) = p {
                self.assembly.patterns.push(p.clone());
            }
        }
        self.assembly.next_id = image.next_id;
        if let Some((appearances, snapshots, paths)) = &image.colours {
            self.assembly.appearances = appearances.clone();
            self.assembly.snapshots = snapshots.clone();
            for p in paths {
                if let Some(row) = self.table.find(p) {
                    let a = self.own_colour(p);
                    let changed = self.table.set_colour(row, a.as_ref());
                    self.changes.colours.extend(changed);
                }
            }
        }
        if let Some(states) = &image.viewport_states {
            self.assembly.viewport_states = states.clone();
        }
        if let Some(settings) = &image.settings {
            self.assembly.settings = settings.clone();
        }
        if let Some(design) = &image.design {
            design.restore(&mut self.assembly);
        }
        if let Some(cuts) = &image.cuts {
            self.assembly.cuts = cuts.clone();
        }
        if let Some(item_numbers) = &image.item_numbers {
            self.assembly.item_numbers = item_numbers.clone();
        }
        self.assembly.format = self.assembly.written_format().into();
        self.assembly.normalize();
        self.solver_status = None;
        let moved = |s: &ComponentId| image.components.iter().any(|(c, _)| c == s);
        let seed_moved = image.design.is_some()
            && self
                .assembly
                .patterns
                .iter()
                .any(|p| p.seeds.iter().any(moved) || p.rule.follows().as_ref().is_some_and(moved));
        let structural = !image.sources.is_empty()
            || image.configured.is_some()
            || !image.patterns.is_empty()
            || !r.removed.is_empty()
            || image.settings.is_some()
            || image.viewport_states.is_some()
            || seed_moved;
        if structural {
            self.reflatten();
            return;
        }
        let mut unsuppressed = false;
        // An occurrence with no row now sits under a sub-assembly that was suppressed when
        // the structure was last read; the truth already holds its state.
        let found: Vec<(OccurrenceIndex, &RowState)> =
            rows.iter().filter_map(|s| Some((self.table.find(&s.path)?, s))).collect();
        let placed: Vec<_> =
            found.iter().filter(|(row, s)| self.table.local(*row) != s.local).map(|(row, s)| (*row, s.local)).collect();
        self.place_rows(&placed);
        for (row, s) in found {
            let f = self.table.flags(row);
            if f.has(Flags::HIDDEN_SELF) != s.hidden {
                let changed = self.table.set_hidden(row, s.hidden);
                self.changes.flags.extend(changed);
            }
            if f.has(Flags::SUPPRESSED_SELF) != s.suppressed {
                let changed = self.table.set_suppressed(row, s.suppressed);
                self.changes.flags.extend(changed);
                unsuppressed |= !s.suppressed;
            }
        }
        // As a direct Unsuppress does: a sub-assembly read while suppressed is read again
        // once it shows.
        if unsuppressed {
            self.regrow();
        }
        // A pattern's copies follow a seed the step moved.
        let seeds: Vec<ComponentId> = image.components.iter().map(|(c, _)| *c).collect();
        self.follow_seeds(&seeds);
    }

    // ----- saving -----

    /// The display copies to write: every definition a live occurrence shows, from
    /// the files it was loaded from, or encoded from what is loaded. Stale and failed
    /// definitions have no copy of their pinned revision to write.
    pub fn copies(&self) -> Vec<RefCopy> {
        self.copy_source().read()
    }

    /// What [`Self::copies`] are made from, shared and not yet read or encoded.
    fn copy_source(&self) -> CopySource {
        let mut used: HashSet<DefinitionIndex> = HashSet::new();
        for (row, f) in self.table.all_flags().iter().enumerate().skip(1) {
            if !f.has(Flags::REMOVED) {
                used.insert(self.table.definitions()[row]);
            }
        }
        // The uncut part's picture too: it is what a cut's place is found on.
        used.extend(used.clone().iter().filter_map(|d| Some(self.cut_shapes.get(d)?.base)));
        let mut sorted: Vec<DefinitionIndex> = used.into_iter().filter(|i| *i != self.root).collect();
        sorted.sort();
        let shown = sorted.into_iter().map(|i| {
            let d = self.store.get(i);
            let entry = if d.key.cut.is_some() {
                self.cut_entry(i)
            } else {
                display_entry(d.quality.as_ref(), d.key.configuration.as_ref())
            };
            // A cut part's copy also says what its cuts did.
            let note = match self.cut_shapes.get(&i) {
                Some(shape) => serde_json::to_string(&shape.built).ok(),
                None => Some("soliddraft".into()),
            };
            (d.clone(), entry, note)
        });
        CopySource {
            shown: shown.collect(),
            readers: self.packages.iter().map(AssemblyPackage::reader).collect(),
            out_of_place: self.out_of_place.is_some(),
            cut_asked: self.cut_asked.clone(),
        }
    }

    /// The document as it is now, for [`AssemblySnapshot::encode`] to make its file from on
    /// another thread. A drag or a mate that is only shown is not in it.
    pub fn snapshot(&self) -> AssemblySnapshot {
        AssemblySnapshot {
            id: self.id,
            assembly: self.assembly.clone(),
            called: self.called.clone(),
            copies: self.copy_source(),
        }
    }

    /// Notes that no file holds the document as it was just opened: it came from a recovery copy.
    pub fn recovered(&mut self) {
        self.saved = None;
    }

    /// Every document the assembly shows at the revision it shows, and the file its reference
    /// names.
    pub fn pinned(&self) -> BTreeMap<(DocumentId, ContentHash), PathBuf> {
        let root = self.path.clone().unwrap_or_default();
        self.refs.values().filter_map(|r| Some(((r.id?, r.pinned.clone()), r.stored_path(&root)))).collect()
    }

    /// Saves to `path` (the document's own file when `None`), atomically, with the
    /// display copies of everything it shows.
    pub fn save(&mut self, path: Option<&Path>) -> Result<PathBuf, FileError> {
        self.save_with(path, |path, bytes| Ok(soliddraft_document::save_atomic(path, bytes)?))
    }

    /// Saves as [`AssemblyDocument::save`] does, handing the file's bytes to `write`
    /// instead of writing them: the browser downloads them. The document takes `path` as
    /// its file only once `write` succeeds.
    pub fn save_with(
        &mut self,
        path: Option<&Path>,
        write: impl FnOnce(&Path, &[u8]) -> Result<(), FileError>,
    ) -> Result<PathBuf, FileError> {
        self.save_placing(path, &BTreeMap::new(), write)
    }

    /// The documents the assembly's own components place, or placed before an edit that
    /// undo can take back.
    pub(crate) fn placed_ever(&self) -> Vec<DocumentId> {
        let steps = self.undo.iter().chain(&self.redo).flat_map(|record| [&record.before, &record.after]);
        let before = steps.flat_map(|image| {
            let whole = image.whole.iter().flat_map(|truth| &truth.sources);
            image.sources.iter().filter_map(|(_, source)| source.as_ref()).chain(whole)
        });
        self.assembly.sources.iter().chain(before).filter_map(|source| source.document.id).collect()
    }

    /// Saves as [`AssemblyDocument::save_with`] does, with each document in `places` referred
    /// to where it says: a member that had no file until this save.
    pub fn save_placing(
        &mut self,
        path: Option<&Path>,
        places: &BTreeMap<DocumentId, PathBuf>,
        write: impl FnOnce(&Path, &[u8]) -> Result<(), FileError>,
    ) -> Result<PathBuf, FileError> {
        self.settle_drag();
        let path = match path.or(self.path.as_deref()) {
            Some(p) => soliddraft_document::kind::saved_path(p, DocKind::Assembly),
            None => return Err(FileError::Io(std::io::Error::other("the assembly has no file yet; name one"))),
        };
        // References store paths relative to the file, so a new folder rewrites them. An
        // assembly saved for the first time holds them as they were given: absolute, or
        // relative to the working folder.
        let old = self.path.clone().unwrap_or_default();
        let moved = self.path.is_none() || old.parent() != path.parent();
        let rebasing = moved || !places.is_empty();
        let original = rebasing.then(|| self.assembly.sources.clone());
        let rebase = |s: &mut Source| {
            if let Some(file) = s.document.id.and_then(|id| places.get(&id)) {
                s.document.set_path(&path, file);
            } else if moved && !s.document.path.is_empty() {
                let target = s.document.stored_path(&old);
                s.document.set_path(&path, &target);
            }
        };
        if rebasing {
            for source in &mut self.assembly.sources {
                rebase(source);
            }
        }
        self.finish_loading();
        let copies = self.copies();
        // Saved again where it is, a copy the browser numbered keeps its own name; a file
        // the user names is called that.
        let stem = stem_of(&path);
        let called = self
            .called
            .clone()
            .filter(|c| self.path.as_ref() == Some(&path) && StatedName::saved(c).names_file(&stem))
            .unwrap_or(stem);
        let written = self.assembly.to_bytes_called(self.id, None, &copies, &called).and_then(|bytes| {
            write(&path, &bytes)?;
            Ok(bytes)
        });
        let bytes = match written {
            Ok(bytes) => bytes,
            Err(error) => {
                if let Some(sources) = original {
                    self.assembly.sources = sources;
                }
                return Err(error);
            }
        };
        if rebasing {
            for record in self.undo.iter_mut().chain(&mut self.redo) {
                for image in [&mut record.before, &mut record.after] {
                    let whole = image.whole.iter_mut().flat_map(|truth| &mut truth.sources);
                    for source in image.sources.iter_mut().filter_map(|(_, source)| source.as_mut()).chain(whole) {
                        rebase(source);
                    }
                }
                // A file held until now is on the disk from here on, for undo as well.
                for change in &mut record.files {
                    if let Some(file) = places.get(&change.document) {
                        change.path.clone_from(file);
                        change.on_disk = cfg!(not(target_arch = "wasm32"));
                    }
                }
            }
        }
        self.saved = Some(self.revision());
        self.saved_settings = self.assembly.settings.clone();
        self.path = Some(path.clone());
        self.called = Some(called);
        // The saved file now holds every copy shown: read them from it first. The files
        // read before stay behind it, so undoing a Rebuild still finds the old copies.
        if let Ok(p) = AssemblyPackage::from_bytes(bytes) {
            self.packages.insert(0, p);
        }
        Ok(path)
    }

    // ----- exact work -----

    /// The file a definition shows, at the pinned revision.
    pub fn definition_file(&self, def: DefinitionIndex) -> Result<Vec<u8>, String> {
        let r = self.refs.get(&def).ok_or("the definition has no reference")?;
        self.revision_bytes(r)
    }

    /// The mesh reference file a definition shows, at the pinned revision: what an export
    /// reads for the materials and textures the display copy does not carry.
    pub fn mesh_reference(&self, def: DefinitionIndex) -> Result<MeshDocument, String> {
        let d = self.store.get(def);
        if d.kind != DocKind::Mesh {
            return Err(format!("{} is not a mesh reference body", d.label));
        }
        let r = self.refs.get(&def).ok_or("the definition has no reference")?;
        MeshDocument::from_bytes(&self.revision_bytes(r)?).map_err(|e| e.to_string())
    }

    /// The part a definition shows, rebuilt on `source`'s kernel at the pinned
    /// revision: what measure, mass and drawing projection read. The definition is
    /// exact-ready until [`AssemblyDocument::release_exact`]. Fails when the pinned
    /// revision's bytes are not available (the document moved on and no revision store
    /// has the old one): Rebuild to use the current version.
    ///
    /// A stale definition, drawn from another revision, gets its display made from the
    /// pinned revision's file too, so what is shown and saved is the revision the
    /// exact body is. If that display cannot be made, the definition stays stale.
    pub fn exact(&mut self, def: DefinitionIndex, source: &KernelSource) -> Result<Arc<Mutex<PartDocument>>, String> {
        let input = self.exact_input(def)?;
        let part = input.build(source)?;
        self.keep_exact(def, part.clone(), source);
        Ok(part)
    }

    /// The part and revision a definition shows, with what the assembly's cuts add to it, as a
    /// reference pins them. `None` for one drawn from another revision.
    fn part_shown(&self, def: DefinitionIndex) -> Option<PartKey> {
        let Definition { key, state, .. } = self.store.get(def);
        let revision = match &key.cut {
            Some(cut) => crate::cuts::shape::shown_revision(&key.revision, cut),
            None => key.revision.clone(),
        };
        (*state != LoadState::Stale).then(|| (key.document, revision, key.configuration.clone()))
    }

    /// The part `id` as `r` pins it, when a definition showing it has it rebuilt.
    pub(crate) fn shown_exact(&self, id: DocumentId, r: &DocRef) -> Option<Arc<Mutex<PartDocument>>> {
        let asked = Some((id, r.pinned.clone(), r.configuration.clone()));
        self.exact.iter().find(|(def, _)| self.part_shown(**def) == asked).map(|(_, part)| part.clone())
    }

    /// What [`AssemblyDocument::exact`] rebuilds a definition's part from, so that the
    /// rebuild itself can run on another thread.
    pub fn exact_input(&self, def: DefinitionIndex) -> Result<ExactInput, String> {
        if let Some(e) = self.exact.get(&def) {
            return Ok(ExactInput::Built(e.clone()));
        }
        self.exact_file(def)
    }

    /// [`AssemblyDocument::exact_input`] as the file and what the assembly's cuts add to it,
    /// also when the part is built already: what a thread or a worker of its own can take.
    pub fn exact_file(&self, def: DefinitionIndex) -> Result<ExactInput, String> {
        let d = self.store.get(def);
        if d.kind == DocKind::Mesh {
            return Err(format!("{} is a mesh reference body; it has no solid of its own", d.label));
        }
        if d.kind != DocKind::Part {
            return Err("only parts have a solid body".into());
        }
        let r = self.refs.get(&def).ok_or("the definition has no reference")?;
        let cuts = self.cut_shapes.get(&def).map(|s| s.features.clone()).unwrap_or_default();
        Ok(ExactInput::File { bytes: self.revision_bytes(r)?, configuration: r.configuration.clone(), cuts })
    }

    /// Takes the part built from this document's [`ExactInput`] for `def` as its exact
    /// one, unless it has one already. The document must not have changed since.
    pub fn keep_exact(&mut self, def: DefinitionIndex, part: Arc<Mutex<PartDocument>>, source: &KernelSource) {
        if self.exact.contains_key(&def) {
            return;
        }
        // Placing another part empties `exact`. What a check reads is kept by revision.
        if let Some(shown) = self.part_shown(def) {
            self.keep_proof_part(shown, part.clone());
        }
        self.exact.insert(def, part);
        if self.store.get(def).state == LoadState::Stale
            && let Some(r) = self.refs.get(&def).cloned()
            && let Ok(bytes) = self.revision_bytes(&r)
            && let Ok(shown) = source.configured(&bytes, r.configuration.as_ref())
        {
            self.display_at_pin(def, &shown, source);
        }
        // Exact work does not make another revision's picture this one's.
        let d = self.store.get_mut(def);
        if d.state != LoadState::Stale {
            d.state = LoadState::ExactReady;
        }
    }

    /// Replaces a stale definition's display with one made from `bytes`, its pinned
    /// revision's file, as loading would have had that file been found. Its coarse and
    /// fine levels, and any still being made, were of the other revision and go.
    fn display_at_pin(&mut self, def: DefinitionIndex, bytes: &[u8], source: &KernelSource) {
        let display: &dyn DisplaySource = self.options.display.as_deref().unwrap_or(source);
        let quality = self.store.get(def).quality;
        let made = match &quality {
            None => display.part_mesh(bytes),
            Some(q) => display.part_mesh_at(bytes, q),
        };
        let Ok((mesh, _)) = made else { return };
        self.store.set_mesh(def, Arc::new(mesh), None);
        let d = self.store.get_mut(def);
        d.coarse = None;
        d.fine = None;
        self.levels = None;
        self.table.replace_definition_bounds(def, &self.store);
        self.changes.meshes.push(def);
        self.bvh = None;
    }

    /// The file of the revision `r` pins: the referenced file while it is at that
    /// revision, otherwise the revision store's copy. What is found is handed to the
    /// store, so a pin stays provable after the file moves on.
    pub(crate) fn revision_bytes(&self, r: &DocRef) -> Result<Vec<u8>, String> {
        let id = r.id.ok_or("the reference has no document id")?;
        let resolved = self.resolver().resolve(r);
        let on_disk = match &resolved {
            Resolution::Found(t) if t.revision() == Some(&r.pinned) => t.path().and_then(|p| std::fs::read(p).ok()),
            _ => None,
        };
        // An open document's revision can be one its file does not hold yet.
        if let Some(bytes) = on_disk.filter(|bytes| load::matches_reference(bytes, r)) {
            if let Some(store) = &self.options.revisions {
                store.record(id, &r.pinned, &bytes);
            }
            return Ok(bytes);
        }
        let kept = self.options.revisions.as_ref().map(|store| store.fetch(id, &r.pinned));
        match kept {
            Some(Ok(bytes)) if load::matches_reference(&bytes, r) => Ok(bytes),
            Some(Ok(_)) => Err("the stored version is not the part this assembly uses".into()),
            Some(Err(soliddraft_document::StoreError::Failed(why))) => Err(why),
            _ if resolved.target().is_some() => Err(load::older_version(&self.source_name(r))),
            _ => Err(load::not_found(r)),
        }
    }

    /// Drops a definition's exact body.
    pub fn release_exact(&mut self, def: DefinitionIndex) {
        if self.exact.remove(&def).is_some() {
            let d = self.store.get_mut(def);
            // A stale definition stays stale: its picture is still another revision's.
            if d.state == LoadState::ExactReady {
                d.state = if d.mesh.is_some() { LoadState::DisplayReady } else { LoadState::MetadataOnly };
            }
        }
    }

    /// Gives a definition of the same part the reference `base` is reached by.
    pub(crate) fn share_reference(&mut self, base: DefinitionIndex, made: DefinitionIndex) {
        if let Some(r) = self.refs.get(&base).cloned() {
            self.refs.insert(made, r);
        }
        if let Some(parent) = self.parents.get(&base).copied() {
            self.parents.insert(made, parent);
        }
    }

    /// Rows changed what they show: the hierarchy is built again when next asked.
    pub(crate) fn drop_bvh(&mut self) {
        self.bvh = None;
        self.bvh_job = None;
    }

    /// The part a definition shows as its file holds it, with no cuts and freshly read.
    pub(crate) fn uncut_input(&self, def: DefinitionIndex) -> Result<ExactInput, String> {
        let r = self.refs.get(&def).ok_or("the definition has no reference")?;
        let configuration = r.configuration.clone();
        Ok(ExactInput::File { bytes: self.revision_bytes(r)?, configuration, cuts: Arc::default() })
    }

    /// The copy of a cut part's picture a file this document reads holds, and the note
    /// saved with it.
    pub(crate) fn saved_cut_mesh(&self, def: DefinitionIndex) -> Option<(DisplayMesh, String)> {
        let key = &self.store.get(def).key;
        let name = self.cut_entry(def);
        self.packages.iter().find_map(|p| {
            let bytes = p.reader().entry(key.document, &key.revision, &name).ok().flatten()?;
            DisplayMesh::decode(&bytes).ok()
        })
    }

    /// The entry `name` of the copies of a part in the files this document reads.
    pub(crate) fn saved_entries(&self, part: &(DocumentId, ContentHash), name: &str) -> Vec<Vec<u8>> {
        self.packages.iter().filter_map(|p| p.reader().entry(part.0, &part.1, name).ok().flatten()).collect()
    }

    // ----- references -----

    /// A resolver for this document's references.
    pub fn resolver(&self) -> Resolver {
        self.resolver_at(self.path.as_deref())
    }

    /// A resolver for references held by the assembly file at `referencing`.
    pub(crate) fn resolver_at(&self, referencing: Option<&Path>) -> Resolver {
        Resolver::new(referencing)
            .with_search_folders(self.options.search.iter())
            .with_open(self.options.open.iter().cloned())
    }

    /// What a reference held by the file at `referencing` finds now, and its path if it
    /// was found.
    pub(crate) fn resolved_at(&self, referencing: Option<&Path>, r: &DocRef) -> (Option<ContentHash>, Option<PathBuf>) {
        match self.resolver_at(referencing).resolve(r) {
            Resolution::Found(t) => {
                let file = t.path().map(PathBuf::from);
                (t.revision().cloned(), file)
            }
            Resolution::Missing(_) => (None, None),
        }
    }

    /// The sub-assembly files a root path passes through, each of them on disk at the
    /// revision its parent pins. The path's last step is included.
    pub(crate) fn subassembly_chain(
        &self,
        root_truth: &Assembly,
        path: &OccurrencePath,
    ) -> Result<Vec<ChainLink>, ChainError> {
        let mut links = Vec::new();
        let mut current = root_truth.clone();
        let mut holder = self.path().map(PathBuf::from);
        for step in path.steps() {
            let component = current
                .component(step.component)
                .ok_or_else(|| ChainError::Invalid(format!("the assembly has no component {}", step.component)))?;
            let source =
                current.source(component.source).ok_or_else(|| ChainError::Invalid("the component has no source".into()))?;
            let document = &source.document;
            if document.kind != DocKind::Assembly {
                return Err(ChainError::NotAssembly(document.path.clone()));
            }
            let found = self
                .resolver_at(holder.as_deref())
                .resolve(document)
                .target()
                .and_then(|target| target.path().map(PathBuf::from));
            let Some(file) = found else {
                return Err(ChainError::Missing(document.path.clone()));
            };
            let bytes = std::fs::read(&file)
                .map_err(|e| ChainError::Invalid(format!("cannot read {}: {e}", file.display())))?;
            let package = AssemblyPackage::from_bytes(bytes.clone())
                .map_err(|e| ChainError::Invalid(format!("{}: {e}", file.display())))?;
            if document.id.is_some_and(|id| package.id() != id)
                || package.manifest().semantic_hash != document.pinned
            {
                return Err(ChainError::Stale(file));
            }
            let truth = (**package.assembly()).clone();
            let called = soliddraft_document::stated_name(std::io::Cursor::new(&bytes));
            links.push(ChainLink {
                id: document.id.unwrap_or_else(|| package.id()),
                revision: document.pinned.clone(),
                file: file.clone(),
                bytes,
                truth: truth.clone(),
                called,
            });
            current = truth;
            holder = Some(file);
        }
        Ok(links)
    }

    /// Serializes `truth` as the document `id` at `path`, with the display copies of what
    /// it shows, reading `packages` first for new revisions of its references.
    pub(crate) fn written_subassembly(
        &self,
        path: &Path,
        id: DocumentId,
        truth: &Assembly,
        packages: Vec<AssemblyPackage>,
        called: Option<StatedName>,
    ) -> Result<(Vec<u8>, ContentHash, AssemblyPackage), EditError> {
        let candidate = self
            .candidate(Some(path.to_path_buf()), id, truth.clone(), packages)
            .map_err(|e| EditError::Invalid(e.to_string()))?;
        let copies = candidate.copies();
        let bytes = candidate
            .assembly
            .bytes_stating(id, None, &copies, called)
            .map_err(|e| EditError::Invalid(e.to_string()))?;
        let revision = candidate.assembly.semantic_hash();
        let package = AssemblyPackage::from_bytes(bytes.clone()).map_err(|e| EditError::Invalid(e.to_string()))?;
        Ok((bytes, revision, package))
    }

    /// Whether every reference was checked with exactly these documents open, or is being
    /// checked so while the assembly loads.
    pub fn checked_against(&self, open: &[OpenDocument]) -> bool {
        let checked = |i: DefinitionIndex, d: &Definition| i == self.root || d.freshness != crate::Freshness::Unchecked;
        self.options.open == open
            && self.options.check_freshness
            && (self.is_loading() || self.store.iter().all(|(i, d)| checked(i, d)))
    }

    /// Refreshes every reference's status, the root's sources and those inside its
    /// sub-assemblies, without changing pins, truth, display or undo history. Each
    /// reference is resolved from the file that holds it. Before the first save, only
    /// matching open documents can be checked; a reference whose holding file cannot be
    /// found keeps the status it had.
    pub fn refresh_references(&mut self, open: Vec<OpenDocument>) {
        self.options.open = open;
        // Every reference is answered here, so what a load still finds is left out.
        if let Some(loading) = &mut self.loading {
            loading.supersede_freshness();
        }
        let resolver_from = |holder: Option<&Path>| {
            Resolver::new(holder)
                .with_search_folders(self.options.search.iter())
                .with_open(self.options.open.iter().cloned())
        };
        // The file each assembly definition is held in, outermost first.
        let mut files: HashMap<DefinitionIndex, Option<PathBuf>> = HashMap::from([(self.root, self.path.clone())]);
        let mut pending: Vec<DefinitionIndex> = self.refs.keys().copied().filter(|i| *i != self.root).collect();
        pending.sort_by_key(|i| self.depth(*i));
        let mut freshness = Vec::new();
        // One resolver per holding file, so a folder is indexed once however many
        // references it holds.
        let mut resolvers: HashMap<Option<PathBuf>, Resolver> = HashMap::new();
        for i in pending {
            let r = &self.refs[&i];
            let parent = self.parents.get(&i).copied().unwrap_or(self.root);
            let held_by_root = parent == self.root;
            let holder = files.get(&parent).cloned().flatten();
            match load::check_of(r, held_by_root, self.path.is_some(), holder.is_some(), &self.options.open) {
                load::Check::Resolve => {}
                load::Check::Unchecked => {
                    freshness.push((i, crate::Freshness::Unchecked));
                    continue;
                }
                load::Check::Keep => continue,
            }
            // Without the holding file, a reference keeps the status it had; one with none
            // yet is looked for as opening does.
            if holder.is_none() && !held_by_root && self.store.get(i).freshness != crate::Freshness::Unchecked {
                continue;
            }
            let resolver = resolvers.entry(holder.clone()).or_insert_with(|| resolver_from(holder.as_deref()));
            let (state, file) = load::freshness_of(resolver.resolve(r), r);
            if self.store.get(i).kind == DocKind::Assembly {
                files.insert(i, file);
            }
            freshness.push((i, state));
        }
        for (i, state) in freshness {
            self.store.get_mut(i).freshness = state;
        }
    }

    /// Where the documents this assembly places are stored, those inside its sub-assemblies
    /// included, for a caller that watches the files.
    pub fn source_files(&self) -> Vec<PathBuf> {
        let mut refs: Vec<DefinitionIndex> = self.refs.keys().copied().filter(|i| *i != self.root).collect();
        refs.sort_by_key(|i| self.depth(*i));
        let mut at: HashMap<DefinitionIndex, PathBuf> = self.path.iter().map(|p| (self.root, p.clone())).collect();
        for i in refs {
            let parent = self.parents.get(&i).copied().unwrap_or(self.root);
            if let Some(file) = at.get(&parent).map(|holder| self.refs[&i].stored_path(holder)) {
                at.insert(i, file);
            }
        }
        at.remove(&self.root);
        let mut files: Vec<PathBuf> = at.into_values().collect();
        files.sort();
        files.dedup();
        files
    }

    /// How many assemblies hold a definition's reference, the root's own sources being 1.
    fn depth(&self, mut i: DefinitionIndex) -> usize {
        let mut depth = 0;
        while let Some(p) = self.parents.get(&i).filter(|p| **p != i) {
            depth += 1;
            if *p == self.root {
                break;
            }
            i = *p;
        }
        depth
    }

    pub(crate) fn drag_snapshot(&self) -> AssemblyDocument {
        let mut doc = self.beside(self.path.clone(), self.id, self.assembly.clone(), self.packages.clone());
        doc.assembly.same_as(&self.assembly);
        doc.store = self.store.clone();
        doc.table = self.table.clone();
        doc.root = self.root;
        doc.refs = self.refs.clone();
        doc.parents = self.parents.clone();
        doc.certified = self.certified.clone();
        doc.cut_shapes = self.cut_shapes.clone();
        doc.cut_revisions = self.cut_revisions.clone();
        doc.cut_effects = self.cut_effects.clone();
        self.share_reach(&mut doc);
        doc.drag = self.drag.clone();
        // What is read and rebuilt already is not read again for the copy.
        doc.proofs = self.proofs.clone();
        doc.preview = self.preview.clone();
        doc
    }

    /// A copy to play the timeline on beside this document, on another thread or a slice at a
    /// time: the same truth and structure, everything loaded and nothing shown posed or
    /// exploded. What [`Self::place_at`] answers on it is what it answers here, and this one
    /// may be edited meanwhile.
    pub fn playing_copy(&mut self) -> AssemblyDocument {
        self.finish_loading();
        let mut copy = self.drag_snapshot();
        copy.drag = None;
        if let Some(shown) = copy.preview.take() {
            copy.restore_drag_rows(&shown.shown);
        }
        copy.explode_moved = self.explode_moved.clone();
        copy.exploded = self.exploded;
        copy.posed = self.posed;
        copy.collapse();
        copy
    }

    /// A candidate of this document with `truth` in its place, at `path` under `id`, its
    /// structure read and its meshes loaded, so a change that restructures the tree can be
    /// shown and solved before it is accepted. `extra` files are looked in first.
    pub(crate) fn candidate(
        &self,
        path: Option<PathBuf>,
        id: DocumentId,
        truth: Assembly,
        extra: Vec<AssemblyPackage>,
    ) -> Result<AssemblyDocument, LoadError> {
        let mut packages = extra;
        packages.extend(self.packages.iter().cloned());
        let mut candidate = self.beside(path, id, truth, packages.clone());
        // Meshes already loaded are kept for the definitions the candidate still shows.
        candidate.store = self.store.clone();
        self.share_reach(&mut candidate);
        candidate.cut_shapes = self.cut_shapes.clone();
        candidate.cut_revisions = self.cut_revisions.clone();
        candidate.cut_effects = self.cut_effects.clone();
        candidate.cut_meshes = self.cut_meshes.clone();
        let mut lookup = Lookup::with_packages(packages, candidate.path.as_deref(), &self.options);
        candidate.restructure(&mut lookup)?;
        candidate.start_loading(lookup);
        candidate.finish_loading();
        Ok(candidate)
    }

    /// The image undo returns to after a part operation: the whole truth, since one
    /// operation can touch any of it.
    pub(crate) fn whole_truth(&self) -> TruthImage {
        TruthImage {
            whole: Some(Box::new(self.assembly.clone())),
            next_id: self.assembly.next_id,
            ..Default::default()
        }
    }

    /// The truth an edit that restructures the tree touches: these components and
    /// sources, the mates and values whole, and the id counter.
    pub(crate) fn structural_image(&self, components: &[ComponentId], sources: &[SourceId]) -> TruthImage {
        let mut image = self.image(components, &[]);
        image.sources = sources.iter().map(|s| (*s, self.assembly.source(*s).cloned())).collect();
        image.design = Some(Design::of(&self.assembly));
        image
    }

    /// Makes a candidate's truth and structure this document's, as one undo step.
    pub(crate) fn adopt(
        &mut self,
        label: &str,
        candidate: AssemblyDocument,
        edited: Edited,
    ) -> Result<bool, MateRefusal> {
        self.assembly = candidate.assembly;
        self.out_of_place = None;
        self.store = candidate.store;
        self.table = candidate.table;
        self.root = candidate.root;
        self.refs = candidate.refs;
        self.parents = candidate.parents;
        self.packages = candidate.packages;
        self.levels = None;
        self.exact.clear();
        self.cut_shapes = candidate.cut_shapes;
        self.cut_meshes = candidate.cut_meshes;
        self.cut_states = candidate.cut_states;
        self.cuts_out_of_date = candidate.cuts_out_of_date;
        self.cuts_wanted = candidate.cuts_wanted;
        self.cut_asked = candidate.cut_asked;
        self.solved_on = candidate.solved_on;
        self.bvh = None;
        self.bvh_job = None;
        self.bvh_moved.clear();
        self.generation += 1;
        self.changes = Changes { structure: true, ..Changes::default() };
        let solved = self.record(label, edited)?;
        self.add_reach(candidate.reach);
        Ok(solved)
    }

    /// True when moving the occurrence at `path` moves a part a mate reads: it is one, or
    /// holds one.
    fn is_mated(&self, path: &OccurrencePath) -> bool {
        let scope = Scope::new(&self.assembly, &self.table, &self.store);
        self.gather(&scope).is_ok_and(|p| p.bodies.keys().any(|b| b.starts_with(path)))
            || Self::owner(path).is_ok_and(|c| self.assembly.known_mates().any(|m| m.components().contains(&c)))
    }

    /// Solves a loaded candidate's mates and moves its parts, with the proofs this document
    /// has.
    pub(crate) fn solve_candidate(&mut self, candidate: &mut AssemblyDocument) -> Result<(), MateRefusal> {
        std::mem::swap(&mut self.proofs, &mut candidate.proofs);
        candidate.held_by = HeldBy::Unknown;
        let mut solved = candidate.solve_shown();
        // What the mates of a part that cannot be read hold is known from this document only.
        if solved.as_ref().is_err_and(|refusal| refusal.code == RefusalCode::ProofUnavailable) {
            candidate.held_by = HeldBy::Other(Arc::new(self.held_now()));
            solved = candidate.solve_shown();
        }
        std::mem::swap(&mut self.proofs, &mut candidate.proofs);
        solved
    }

    /// Whether the mates of a loaded candidate hold where it has its parts, as far as can be told,
    /// with the proofs this document has.
    fn holds_in(&mut self, candidate: &mut AssemblyDocument) -> bool {
        candidate.held_by = HeldBy::Other(Arc::new(self.held_now()));
        std::mem::swap(&mut self.proofs, &mut candidate.proofs);
        let hold = candidate.mates_hold().unwrap_or(true);
        std::mem::swap(&mut self.proofs, &mut candidate.proofs);
        hold
    }

    /// Solves this document's mates on the shapes it shows, and then on those that follow.
    fn solve_shown(&mut self) -> Result<(), MateRefusal> {
        let mut edited = Edited::default();
        let shown = self.mated_cuts();
        let problem = self.gather(&Scope::new(&self.assembly, &self.table, &self.store))?;
        let solved = self.solve_problem(problem)?;
        self.refresh_supports()?;
        self.take_solved(solved, &mut edited)?;
        // From here on what held is what was just solved.
        self.held_by = HeldBy::This(None);
        self.solved_on = Some(shown);
        self.settle(&mut edited)?;
        Ok(())
    }

    /// Solves the mates again after the cuts changed the shapes they read. The parts the cuts
    /// go through stay where they are as long as the mates allow: moving one would only move
    /// its holes again.
    fn solve_on_cuts(&mut self, edited: &mut Edited) -> Result<(), MateRefusal> {
        self.keep_design(edited);
        self.match_mates(Recheck::Unsuppressed);
        let mut held = self.gather(&Scope::new(&self.assembly, &self.table, &self.store))?;
        if held.mates.is_empty() {
            return Ok(());
        }
        for body in self.movers_of_cut_parts() {
            if let Some(at) = held.bodies.get(&body).copied() {
                held.holds.push(Gathered::Origin { mate: format!("Cut {body}"), body, axes: true, at, frame: None });
            }
        }
        let solved = match self.solve_problem(held) {
            Ok(solved) => solved,
            Err(_) => {
                let free = self.gather(&Scope::new(&self.assembly, &self.table, &self.store))?;
                self.solve_problem(free)?
            }
        };
        // Moving one clear would move its holes too, so what is buried here is only told.
        let was = std::mem::replace(&mut self.reach_still, true);
        let taken = self.take_solved(solved, edited);
        self.reach_still = was;
        taken
    }

    /// Puts the parts where a solve placed them.
    fn take_solved(&mut self, solved: Solved, edited: &mut Edited) -> Result<(), MateRefusal> {
        let mut truth = self.assembly.clone();
        let scope = Scope::new(&self.assembly, &self.table, &self.store);
        bodies::keep(&mut truth, bodies::locals(&scope, &solved.placements));
        truth.heading = solved.heading;
        let (mut truth, reach) = self.within_reach(truth);
        self.add_reach(reach);
        self.refresh_mechanical(&mut truth, None)?;
        if !solved.status.bounded.is_empty() {
            let problem = self.gather(&Scope::new(&truth, &self.table, &self.store))?;
            self.verify_problem(problem)?;
        }
        self.take_poses(truth, edited);
        Ok(())
    }

    /// Accepts every root source together, only after its proposed revision can be
    /// shown and its mates solve on it. A refusal keeps the accepted truth, display and
    /// undo history.
    pub fn rebuild(&mut self) -> RebuildReport {
        self.rebuild_sources(None)
    }

    /// Accepts the current revision of the root's sources for the documents in `ids`
    /// only, as [`AssemblyDocument::rebuild`] does for every source: what saving a part
    /// edited in place asks of the assembly that shows it. The other sources keep their
    /// pins and are not looked for, and a definition that could not be shown before
    /// does not stop it.
    pub fn update_documents(&mut self, ids: &[DocumentId]) -> RebuildReport {
        self.rebuild_sources(Some(ids))
    }

    fn rebuild_sources(&mut self, only: Option<&[DocumentId]>) -> RebuildReport {
        self.cancel_drag();
        let started = web_time::Instant::now();
        self.finish_loading();
        // A file that was missing may be back.
        self.options.worked.look_again();
        self.shown_configurations.retain(|_, shown| shown.is_some());
        // Opposite hands are made again from changed sources before their pins are read.
        let followed = self.follow_opposite_hands();
        let only = only.map(|ids| ids.iter().copied().chain(followed.documents.iter().copied()).collect::<Vec<_>>());
        let only = only.as_deref();
        let resolver = self.resolver();
        let mut proposed = self.assembly.clone();
        // A source no component places is not looked for: it goes, and the undo step
        // keeps it. Files saved before deletes dropped sources can hold one.
        let placed: HashSet<SourceId> = proposed.components.iter().map(|c| c.source).collect();
        proposed.sources.retain(|s| placed.contains(&s.id));
        let mut report = RebuildReport { notes: followed.notes, files: followed.files, ..Default::default() };
        let mut problems = Vec::new();
        for source in &mut proposed.sources {
            let r = &mut source.document;
            let before = r.pinned.clone();
            let label = self.source_name(r);
            if only.is_some_and(|ids| !r.id.is_some_and(|id| ids.contains(&id))) {
                let after = before.clone();
                report.sources.push(SourceReport {
                    source: source.id,
                    label,
                    before,
                    after,
                    status: RefChange::Unchanged,
                    moved: None,
                });
                continue;
            }
            let (status, moved) = match resolver.resolve(r) {
                Resolution::Found(t) => {
                    let moved = t.new_path.clone();
                    repin(r, &t);
                    (if r.pinned == before { RefChange::Unchanged } else { RefChange::Updated }, moved)
                }
                Resolution::Missing(_) => {
                    problems.push(format!("{} cannot be found", r.path));
                    (RefChange::Missing, None)
                }
            };
            report.sources.push(SourceReport {
                source: source.id,
                label,
                before,
                after: r.pinned.clone(),
                status,
                moved,
            });
        }
        // Updating chosen documents only, a definition that could not be shown before is
        // not theirs to fix.
        let unshown_before: HashSet<(DocumentId, ContentHash)> = match only {
            Some(_) => self
                .store
                .iter()
                .filter(|(i, d)| *i != self.root && !showable(d))
                .map(|(_, d)| (d.key.document, d.key.revision.clone()))
                .collect(),
            None => HashSet::new(),
        };
        if problems.is_empty() {
            let mut candidate = self.beside(self.path.clone(), self.id, proposed, self.packages.clone());
            candidate.store = self.store.clone();
            self.share_reach(&mut candidate);
            candidate.cut_revisions = self.cut_revisions.clone();
            candidate.cut_effects = self.cut_effects.clone();
            let mut lookup = Lookup::with_packages(self.packages.clone(), self.path.as_deref(), &self.options);
            match candidate.restructure(&mut lookup) {
                Err(error) => problems.push(format!(
                    "{}: {error}",
                    self.assembly.sources.iter().map(|s| s.document.path.as_str()).collect::<Vec<_>>().join(", ")
                )),
                Ok(()) => {
                    candidate.start_loading(lookup);
                    candidate.finish_loading();
                    for (i, definition) in candidate.store.iter() {
                        if i == candidate.root {
                            continue;
                        }
                        let key = (definition.key.document, definition.key.revision.clone());
                        if !showable(definition) && !unshown_before.contains(&key) {
                            let file = candidate.refs.get(&i).and_then(|r| r.path.rsplit('/').next());
                            problems
                                .push(format!("{} cannot be shown as it is now", file.unwrap_or(&definition.label)));
                        }
                    }
                    // A file that is back may say where a sub-assembly's parts belong.
                    let unsettled = |doc: &AssemblyDocument| -> Vec<Unsettled> {
                        doc.store.iter().filter_map(|(_, d)| d.unsettled.clone()).collect()
                    };
                    let still = unsettled(&candidate);
                    let mut changes = self.out_of_place.is_some()
                        || still != unsettled(self)
                        || report.sources.iter().any(|s| s.status == RefChange::Updated || s.moved.is_some());
                    report.notes.extend(still.iter().map(Unsettled::to_string));
                    if problems.is_empty() {
                        // A pattern that follows a part reads that part again, and a mate
                        // waiting to be fixed looks for what it lost.
                        changes |= candidate.follow_patterns(None, &mut report.notes);
                        // Nor need the files have changed for the mates to be solved again: a
                        // sub-assembly may have its parts elsewhere than they were solved on.
                        changes = changes || !self.holds_in(&mut candidate);
                        if changes {
                            candidate.match_mates(Recheck::Marked);
                        }
                    }
                    if problems.is_empty()
                        && changes
                        && let Err(refusal) = self.solve_candidate(&mut candidate).and_then(|()| {
                            let before = self.whole_truth();
                            self.adopt("Update", candidate, Edited::of(before)).map(drop)
                        })
                    {
                        problems.push(refusal.to_string());
                        report.mate_refusal = Some(refusal);
                    }
                }
            }
        }
        if !problems.is_empty() {
            report.refusal = Some(format!("{}. Nothing was changed.", problems.join("; ")));
            for source in &mut report.sources {
                source.after = source.before.clone();
                source.moved = None;
                if source.status == RefChange::Updated {
                    source.status = RefChange::Unchanged;
                }
            }
        }
        let open = self.options.open.clone();
        self.refresh_references(open);
        report.elapsed = started.elapsed();
        report
    }
}

/// What [`look_below`] found.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LookedBelow {
    /// The first document that has moved on from the revision shown, by name.
    pub changed: Option<String>,
    /// The files of the documents placed.
    pub files: Vec<PathBuf>,
}

/// Reads whether the documents placed by the assembly in `file`, and inside its sub-assemblies,
/// have moved on from the revisions it shows. None of them is opened.
pub fn look_below(file: &Path, open: &[OpenDocument], search: &[PathBuf]) -> Result<LookedBelow, FileError> {
    let mut found = LookedBelow::default();
    let mut pending = vec![file.to_path_buf()];
    let mut seen: HashSet<PathBuf> = HashSet::new();
    while let Some(holder) = pending.pop() {
        if !seen.insert(holder.clone()) {
            continue;
        }
        let package = AssemblyPackage::open(&holder)?;
        let resolver = Resolver::new(Some(&holder)).with_search_folders(search).with_open(open.iter().cloned());
        let placed: HashSet<SourceId> =
            package.assembly().components.iter().filter(|c| !c.suppressed).map(|c| c.source).collect();
        for r in package.assembly().sources.iter().filter(|s| placed.contains(&s.id)).map(|s| &s.document) {
            let (freshness, at) = load::freshness_of(resolver.resolve(r), r);
            if matches!(freshness, crate::Freshness::NewerAvailable { .. }) {
                found.changed.get_or_insert_with(|| label_of(r));
            }
            let at = at.unwrap_or_else(|| r.stored_path(&holder));
            if r.kind == DocKind::Assembly && at.exists() {
                pending.push(at.clone());
            }
            found.files.push(at);
        }
    }
    Ok(found)
}

/// Whether a definition can be shown at its revision.
fn showable(definition: &crate::store::Definition) -> bool {
    match definition.kind {
        DocKind::Part | DocKind::Mesh => matches!(definition.state, LoadState::DisplayReady | LoadState::ExactReady),
        _ => !matches!(definition.state, LoadState::Failed | LoadState::Stale),
    }
}

/// What a Rebuild did to one source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefChange {
    /// The accepted pin did not change.
    Unchanged,
    /// Re-pinned at a newer revision.
    Updated,
    /// The document could not be found; the pin is kept.
    Missing,
}

/// One source in a Rebuild report.
#[derive(Clone, Debug, PartialEq)]
pub struct SourceReport {
    /// The source.
    pub source: SourceId,
    /// Its file name without the extension.
    pub label: String,
    /// The revision pinned before.
    pub before: ContentHash,
    /// The revision pinned now.
    pub after: ContentHash,
    /// What happened.
    pub status: RefChange,
    /// The new stored path, when the document was found elsewhere.
    pub moved: Option<String>,
}

/// What a Rebuild did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RebuildReport {
    /// Every source of the root.
    pub sources: Vec<SourceReport>,
    /// Why Update was refused, with the blocking source paths.
    pub refusal: Option<String>,
    /// The mates' refusal, when they were why.
    pub mate_refusal: Option<MateRefusal>,
    /// What else the user should know: an opposite hand left as it was, or a pattern that
    /// lost the feature it follows.
    pub notes: Vec<String>,
    /// Opposite hands made again that are not files on a disk, such as those a page holds:
    /// the caller keeps them.
    pub files: Vec<(PathBuf, Vec<u8>)>,
    /// How long resolution and loading took.
    pub elapsed: std::time::Duration,
}

impl RebuildReport {
    /// How many sources were re-pinned at a newer revision.
    pub fn updated(&self) -> usize {
        self.sources.iter().filter(|s| s.status == RefChange::Updated).count()
    }

    /// How many sources could not be found.
    pub fn missing(&self) -> usize {
        self.sources.iter().filter(|s| s.status == RefChange::Missing).count()
    }
}

/// The root's components and the override paths that hold the state of `paths`.
fn split_owners<'a>(paths: impl Iterator<Item = &'a OccurrencePath>) -> (Vec<ComponentId>, Vec<OccurrencePath>) {
    let (mut comps, mut ovs) = (Vec::new(), Vec::new());
    for p in paths {
        match AssemblyDocument::owner(p) {
            Ok(c) => comps.push(c),
            Err(o) => ovs.push(o),
        }
    }
    comps.sort();
    comps.dedup();
    ovs.sort();
    ovs.dedup();
    (comps, ovs)
}

/// A file's name without its extension.
fn stem_of(path: &Path) -> String {
    path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

fn log_problem(message: &str) {
    eprintln!("soliddraft-assembly: {message}");
}

impl Lookup {
    /// A lookup with no files: for a new assembly.
    pub(crate) fn new_empty(options: &OpenOptions) -> Lookup {
        Lookup::with_packages(Vec::new(), None, options)
    }
}

/// A definition key for a reference.
pub fn key_of(r: &DocRef) -> Option<DefinitionKey> {
    Some(DefinitionKey::new(r.id?, r.configuration.clone(), r.pinned.clone()))
}

/// The occurrences of a step under a row, for callers that build paths.
pub fn child_path(table: &OccurrenceTable, parent: OccurrenceIndex, step: Step) -> OccurrencePath {
    table.path(parent).child(step)
}

#[allow(dead_code)]
fn _store_type_check(_: &DefinitionStore) {}

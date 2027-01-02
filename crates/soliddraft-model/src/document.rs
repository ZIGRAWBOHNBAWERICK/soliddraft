//! The part document: features in tree order, rebuilt through the kernel trait.

use std::cell::LazyCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::{Deref, DerefMut};
use std::sync::Arc;

use soliddraft_document::DocumentId;
use soliddraft_kernel_api::{
    BodyId, BodyKind, EdgeId, FaceId, FaceRole, FieldMass, FieldMassAccuracy, Kernel, KernelError, KernelResult,
    OpResult, OpTag, Origin, Plane, Topology, VertexId,
};
use soliddraft_sketch::profile::Region;
use soliddraft_sketch::{EntityKind, Sketch, SolveStatus};
use soliddraft_tessellation::{Report, Settings};

use crate::command::UndoEntry;
use crate::evaluate::{Built, kernel_repair};
use crate::feature::{BlendFeature, DatumPlane, Feature, FeatureId, FeatureKind, ProfileSource};
use crate::file::saved_view::SavedView;
use crate::materials::PartMaterials;
use crate::rebuild::BuildCache;
use crate::reference::{
    self, EdgeRef, FaceRef, Generator, NameMap, NamedFace, NamingError, ReferenceSlot, RepairNeeded, RepairReason,
    VertexRef, View,
};
use crate::view::{ViewItem, Visibility};

/// The state of a feature after the last rebuild.
#[derive(Clone, Debug, PartialEq)]
pub enum FeatureStatus {
    /// Built.
    Ok,
    /// Suppressed by the user; the body passes through unchanged.
    Suppressed,
    /// Below the rollback bar; not built.
    RolledBack,
    /// One or more references did not resolve to exactly one matching entity. The
    /// feature is not built and the body passes through unchanged.
    RepairNeeded(Vec<RepairNeeded>),
    /// An input feature, such as the sketch an extrusion sweeps, was not built because
    /// it needs a repair, failed or is suppressed. The repair is reported on that
    /// feature; this one builds again once it does.
    Blocked(FeatureId),
    /// The feature could not be built: bad parameters, a missing input, or a kernel
    /// failure. The body passes through unchanged.
    Failed(String),
}

impl FeatureStatus {
    /// True when the feature was built.
    pub fn is_ok(&self) -> bool {
        *self == FeatureStatus::Ok
    }
}

/// A sketch as the last rebuild placed it.
#[derive(Clone, Debug)]
pub struct BuiltSketch {
    /// The plane in model space.
    pub plane: Plane,
    /// True when the plane is a face of the part.
    pub on_face: bool,
    /// Exact face attachment, separate from the display frame.
    pub support: Option<soliddraft_kernel_api::FaceSupport>,
    /// The closed regions, or why the sketch has none.
    pub regions: Result<Vec<Region>, String>,
    /// The sketch with its curves projected from the part moved to where the part is
    /// now, when it has any; the regions are this sketch's.
    pub linked: Option<soliddraft_sketch::Sketch>,
    /// The definition this build stands for: the sketch as saved, with its projected curves
    /// where `linked` was solved from.
    pub(crate) placed: Option<soliddraft_sketch::Sketch>,
}

/// What a refused fillet's message adds before the faces it would run into, named as
/// the tree names them: "...; runs into Boss-Extrude1 · Side of arc 3".
pub const RUNS_INTO: &str = "; runs into ";

/// What a refusal adds when the blends of two picked edges meet each other, before the faces
/// beyond the two edges where the tree has names for them: "...; blends meet at
/// Boss-Extrude1 · Side of line 2 and Hole1 · Wall".
pub const BLENDS_MEET: &str = "; blends meet";

/// What a refused fillet's message adds before the two faces it is too large to fit
/// between, named as the tree names them: "...; does not fit between Boss-Extrude1 ·
/// Side of arc 3 and Cut-Extrude1 · Side of line 2".
pub const FITS_BETWEEN: &str = "; does not fit between ";

/// What a refused extrusion's message adds when its sweep stopped on the chosen face and
/// only joining it to the body, or cutting it away, failed along that face.
pub const AT_LIMIT_FACE: &str = "; along the limit face";

/// What a refused extrusion's message adds when its sweep started on a curved face and
/// only joining it to the body, or cutting it away, failed along that face.
pub const AT_START_FACE: &str = "; along the start face";

/// How a face is named for people.
#[derive(Clone, Debug, PartialEq)]
pub struct FaceLabel {
    /// The feature that generated the face.
    pub feature: FeatureId,
    /// The part of the feature that made it.
    pub generator: Generator,
    /// Rank among the feature's faces with the same generator.
    pub ordinal: u32,
    /// The face's part of the feature: "End cap", "Side of line 5".
    pub part: String,
    /// The feature's name and the part: "Boss-Extrude1 · End cap".
    pub text: String,
}

/// View state shared by document forks and file snapshots.
#[derive(Clone, Default)]
pub(crate) struct PartView {
    pub(crate) visibility: Visibility,
    pub(crate) saved: Vec<SavedView>,
}

impl Deref for PartView {
    type Target = Visibility;

    fn deref(&self) -> &Visibility {
        &self.visibility
    }
}

impl DerefMut for PartView {
    fn deref_mut(&mut self) -> &mut Visibility {
        &mut self.visibility
    }
}

/// A part: an ordered feature list, its rebuild, its undo history.
///
/// The document never stores kernel state. It stores features and rebuilds them through
/// [`Kernel`]. A rebuild starts at the first changed feature, and every feature build is
/// kept by its exact inputs, so undo, redo and a value put back reuse the bodies built
/// for them; see [`crate::rebuild`].
pub struct Document {
    /// The document's identity, kept in its file's manifest.
    pub(crate) id: DocumentId,
    pub(crate) name: String,
    pub(crate) features: Vec<Feature>,
    pub(crate) values: crate::values::Values,
    pub(crate) observations: BTreeMap<String, crate::tracked::Observation>,
    pub(crate) configurations: crate::configs::Configurations,
    /// The file's own text properties, under any configuration overrides.
    pub(crate) properties: crate::configs::Properties,
    /// Accepted table changes in this session. Not saved.
    pub(crate) table_edits: u64,
    pub(crate) datum_names: BTreeMap<DatumPlane, String>,
    /// The first feature below the rollback bar.
    pub(crate) rollback: Option<FeatureId>,
    /// The rollback bar as the user left it, held while a view such as an editor shows
    /// the part rolled back further. Files and recovery copies record this one.
    pub(crate) held_rollback: Option<Option<FeatureId>>,
    pub(crate) next_id: u32,
    pub(crate) next_body: u32,
    /// The material, the appearances and the copies of both the part holds.
    pub(crate) materials: PartMaterials,
    /// The manufacturing information: items on faces and the part's notes.
    pub(crate) pmi: crate::pmi::PartPmi,
    /// The part this one is the opposite hand of, if it was made as one.
    pub(crate) opposite_of: Option<crate::OppositeHand>,
    /// What the file the part came from says it was saved as, so that whoever writes that
    /// file again says it too: see [`soliddraft_document::StatedName`]. Outside the truth.
    pub(crate) called: Option<soliddraft_document::StatedName>,
    /// What the readers made of the files the part holds, and the names of those files'
    /// faces: kept in the file's `readings.json`, outside the part's truth and hashes.
    pub(crate) readings: crate::import_record::Readings,
    /// Viewport quality, export accuracy and whether to save display data: kept in the
    /// file's `settings.json`, outside the part's truth and hashes.
    pub(crate) settings: Settings,
    /// Visibility choices and named PMI views, outside part truth and undo history.
    pub(crate) view: PartView,
    pub(crate) kernel: Arc<dyn Kernel>,
    pub(crate) built: Vec<Built>,
    /// Index of the first feature whose cached build is stale.
    pub(crate) dirty: usize,
    /// Feature builds by exact inputs; owns every body the builds made, shared with
    /// forks.
    pub(crate) cache: BuildCache,
    /// True from opening a file to the first command: the part is as the file has it, so its
    /// revision is the file's (see [`crate::sketch_links`]).
    pub(crate) as_opened: bool,
    pub(crate) undo: Vec<UndoEntry>,
    pub(crate) redo: Vec<UndoEntry>,
    /// The redo stack the last command that found one cleared, with the undo depth just
    /// before that command, so [`Self::withdraw`] can put it back.
    pub(crate) cleared_redo: Option<(usize, Vec<UndoEntry>)>,
    /// See [`Self::steps_back`]. Not saved.
    pub(crate) steps_back: u64,
    pub(crate) log: Vec<String>,
    /// The solver's verdict on the last sketch a command solved.
    pub(crate) last_solve: Option<SolveStatus>,
    pub(crate) journal: Option<soliddraft_document::journal::Identity>,
    /// The script the part keeps, if it was made by one.
    pub(crate) script: Option<crate::PartScript>,
    /// Ids for the features a script makes, in a copy it runs on.
    pub(crate) planned: Option<crate::script::PlannedIds>,
}

impl std::fmt::Debug for Document {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Document")
            .field("name", &self.name)
            .field("features", &self.features)
            .field("rollback", &self.rollback)
            .finish_non_exhaustive()
    }
}

impl Document {
    /// An empty part.
    pub fn new(name: impl Into<String>, kernel: Arc<dyn Kernel>) -> Self {
        Document {
            id: DocumentId::new(),
            name: name.into(),
            features: Vec::new(),
            values: Default::default(),
            observations: Default::default(),
            configurations: Default::default(),
            properties: Default::default(),
            table_edits: 0,
            datum_names: BTreeMap::new(),
            rollback: None,
            held_rollback: None,
            next_id: 1,
            next_body: 1,
            materials: PartMaterials::default(),
            pmi: crate::pmi::PartPmi::default(),
            opposite_of: None,
            called: None,
            readings: Default::default(),
            settings: Settings::default(),
            view: PartView::default(),
            kernel,
            built: Vec::new(),
            dirty: 0,
            cache: BuildCache::default(),
            as_opened: false,
            undo: Vec::new(),
            redo: Vec::new(),
            cleared_redo: None,
            steps_back: 0,
            log: Vec::new(),
            last_solve: None,
            journal: Some(Default::default()),
            script: None,
            planned: None,
        }
    }

    /// The part's id: minted when the part is made, kept through renames, moves and
    /// edits.
    pub fn id(&self) -> DocumentId {
        self.id
    }

    /// Gives the part a new id, for Save as copy: the copy is a different document.
    pub fn new_identity(&mut self) {
        self.id = DocumentId::new();
        self.called = None;
    }

    /// Says the part's file is now saved as `stem`, its name without the extension.
    pub fn set_saved_as(&mut self, stem: &str) {
        self.called = self.called_in(Some(stem));
    }

    /// The part's name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The evaluated reusable plane, when its source is available.
    pub fn reference_plane(&self, id: FeatureId) -> Option<Plane> {
        self.built.get(self.built_index(id)?)?.plane
    }

    /// The reference plane's display name. References store the datum, not this label.
    pub fn datum_name(&self, datum: DatumPlane) -> &str {
        self.datum_names.get(&datum).map(String::as_str).unwrap_or_else(|| datum.label())
    }

    /// Renames the part. Not an undoable command: the name is the file's, not the model's.
    pub fn set_name(&mut self, name: impl Into<String>) {
        self.name = name.into();
    }

    /// The part's display and accuracy settings.
    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// Replaces the part's settings after checking them. Not an undoable command, and
    /// not a change to the part: its revision and geometry hash stay the same, so no
    /// assembly or drawing that pins it sees a change.
    pub fn set_settings(&mut self, settings: Settings) -> Result<(), String> {
        let journal = self.journal_command(|| serde_json::json!({"op":"settings", "settings":settings}));
        journal.finish((|| {
            settings.check()?;
            self.settings = settings;
            Ok(())
        })())
    }

    /// What the user chose to show and hide in the part.
    pub fn visibility(&self) -> &Visibility {
        &self.view
    }

    /// Named PMI views, in the order the part saves them.
    pub fn saved_views(&self) -> &[SavedView] {
        &self.view.saved
    }

    /// Edits the saved views without changing the part's geometry or revision.
    pub fn saved_views_mut(&mut self) -> &mut Vec<SavedView> {
        &mut self.view.saved
    }

    /// Shows or hides `item`, or with `None` lets it follow the defaults again. Like the
    /// settings, not an undoable command and not a change to the part.
    pub fn set_visibility(&mut self, item: ViewItem, shown: Option<bool>) {
        self.view.set(item, shown);
    }

    /// Names a body in the browser tree. An empty name restores its generated label.
    pub fn set_body_name(&mut self, key: u32, name: &str) {
        self.view.set_body_name(key, name);
    }

    /// What the part's viewport quality gives its body's certified mesh: each level's
    /// deviation bound in millimetres and triangle count. The screen shows previews at
    /// the same controls, which claim no bound. `None` without a body.
    pub fn quality_report(&self) -> Option<KernelResult<Report>> {
        Some(soliddraft_tessellation::report(self.kernel.as_ref(), self.body()?, &self.settings.viewport))
    }

    /// Exports the part's body as `format`, meshes at the part's export tolerance. A part
    /// with a feature that did not build is refused, so no file shows a body the part does
    /// not have; suppressed and rolled-back features are fine. A field part writes only
    /// its labelled STL, or its mass stand-in when that is the format asked for.
    pub fn export(&self, format: soliddraft_exchange::Format) -> Result<soliddraft_exchange::Export, String> {
        self.export_at(format, None)
    }

    /// The part as STEP with its manufacturing information on its faces. Items that do
    /// not apply are left out and named in the result. A body the kernel cannot write with
    /// information is written without any, and every item is named as left out.
    fn export_step_with_pmi(&self, body: BodyId, wanted: &[FaceId]) -> Result<soliddraft_exchange::Export, String> {
        if let Some(item) = self.pmi.items.iter().find(|item| {
            matches!(
                item.kind,
                soliddraft_kernel_api::pmi::PmiKind::DatumTarget(_)
                    | soliddraft_kernel_api::pmi::PmiKind::PositionControl(_)
                    | soliddraft_kernel_api::pmi::PmiKind::Knurl { .. }
                    | soliddraft_kernel_api::pmi::PmiKind::FaceNote { .. }
            )
        }) && let Some(problem) = item.file_problem()
        {
            return Err(format!("{}: {problem}", item.id));
        }
        // A file states a composite frame under the standard that defines it, and the
        // part names its standard itself: none is chosen for it here.
        let asme = soliddraft_kernel_api::pmi::DimensioningStandard::AsmeY14_5_2018;
        if self.pmi.part.standard != Some(asme)
            && let Some(item) = self.pmi.items.iter().find(|item| {
                matches!(
                    &item.kind,
                    soliddraft_kernel_api::pmi::PmiKind::PositionControl(control)
                        if matches!(control.frame, soliddraft_kernel_api::pmi::PositionFrame::Composite { .. })
                )
            })
        {
            return Err(format!(
                "{}: a composite position frame goes into a STEP file under {}. Set that standard in the part's notes.",
                item.id,
                asme.name()
            ));
        }
        let on_body = self.pmi_on(Some(body));
        let kernel = self.kernel.as_ref();
        let mut for_step = on_body.for_step();
        for_step.faces_wanted = wanted.to_vec();
        match soliddraft_exchange::export_step_with_pmi(kernel, body, &self.name, &for_step) {
            Ok(mut out) => {
                if let Some(pmi) = &mut out.pmi {
                    pmi.items = on_body.items;
                    pmi.left_out = on_body.left_out;
                }
                Ok(out)
            }
            Err(soliddraft_exchange::ExportError::Kernel(
                KernelError::Unsupported(_) | KernelError::QueryFailed { .. },
            )) => {
                let tolerance = self.settings.export;
                let mut out = soliddraft_exchange::export(
                    kernel,
                    body,
                    &self.name,
                    soliddraft_exchange::Format::Step,
                    &tolerance,
                )
                .map_err(|e| e.to_string())?;
                let mut left_out = on_body.left_out;
                let stated = on_body.pmi.items.iter().take(on_body.items);
                let why = soliddraft_kernel_api::cannot(
                    "The STEP file of this body cannot hold tolerances and notes",
                    soliddraft_kernel_api::pmi::KEEP_ON_DRAWING,
                );
                left_out.extend(stated.map(|item| (item.id.clone(), why.clone())));
                let (views, faces) = (Vec::new(), Vec::new());
                out.pmi = Some(soliddraft_exchange::PmiExported { items: 0, left_out, views, faces });
                Ok(out)
            }
            Err(soliddraft_exchange::ExportError::Kernel(KernelError::InvalidInput(detail))) => Err(detail),
            Err(other) => Err(other.to_string()),
        }
    }

    /// [`Self::export_refusal`] for a mesh format, which names the format where the work for it
    /// ran out: all the bodies are meshed on one allowance.
    fn mesh_refusal(&self, format: soliddraft_exchange::Format, error: &soliddraft_exchange::ExportError) -> String {
        let why = self.export_refusal(error);
        if !why.contains("numbers.operation-budget") {
            return why;
        }
        let name = format.name();
        soliddraft_kernel_api::cannot(
            format!("{name} export reached its calculation limit"),
            "set a coarser export accuracy or export STEP",
        )
    }

    /// Why an export failed, with the faces it is about called by their names in the tree.
    pub(crate) fn export_refusal(&self, error: &soliddraft_exchange::ExportError) -> String {
        error.naming(|face| self.face_label(face).map(|label| label.text))
    }

    /// Exports at an explicit mesh accuracy without changing the document settings.
    pub fn export_at(
        &self,
        format: soliddraft_exchange::Format,
        accuracy_mm: Option<f64>,
    ) -> Result<soliddraft_exchange::Export, String> {
        self.export_with(format, accuracy_mm, &[])
    }

    /// The part as STEP, and the entity number each face the STEP import named one of
    /// `keys` was written as, for an assembly whose own information is on them. `None` for a
    /// face the part no longer has, or that the file does not hold.
    pub fn export_step_naming(
        &self,
        keys: &[String],
    ) -> Result<(soliddraft_exchange::Export, Vec<Option<u64>>), String> {
        let body = self.built_body()?;
        let topology = self.view_of(body).map_err(|e| e.to_string())?;
        let named = |key: &String| {
            topology.faces.iter().find(|face| {
                face.origins.iter().any(|origin| matches!(&origin.role, FaceRole::Imported { key: k } if k == key))
            })
        };
        let found: Vec<Option<FaceId>> = keys.iter().map(|key| named(key).map(|face| face.id)).collect();
        let wanted: Vec<FaceId> = found.iter().flatten().copied().collect();
        let out = self.export_with(soliddraft_exchange::Format::Step, None, &wanted)?;
        let written = out.pmi.as_ref().map_or(&[][..], |pmi| &pmi.faces);
        let numbers = |face: FaceId| written.iter().find(|(of, _)| *of == face)?.1.first().copied();
        let numbers = found.into_iter().map(|face| face.and_then(numbers)).collect();
        Ok((out, numbers))
    }

    fn export_with(
        &self,
        format: soliddraft_exchange::Format,
        accuracy_mm: Option<f64>,
        wanted: &[FaceId],
    ) -> Result<soliddraft_exchange::Export, String> {
        let live = self.live_bodies();
        let several = live.len() > 1 && format == soliddraft_exchange::Format::Step;
        let mut tolerance = self.settings.export;
        if let Some(mm) = accuracy_mm {
            tolerance.chord_height = mm;
            tolerance.check()?;
        }
        if format == soliddraft_exchange::Format::StandIn {
            return self.export_stand_in(&FieldMassAccuracy::default());
        }
        if self.is_dirty() {
            return Err("the current part has not been rebuilt; wait for its rebuild before exporting".into());
        }
        let field = self.active_field().is_some();
        if field && format != soliddraft_exchange::Format::Stl {
            return Err("field parts export as meshes; use labelled STL".into());
        }
        if live.len() > 1 && !field && !several {
            let bodies: Vec<_> = live.into_iter().map(|(_, body)| body).collect();
            if format == soliddraft_exchange::Format::Iges {
                return soliddraft_exchange::export_iges(self.kernel.as_ref(), &bodies)
                    .map_err(|error| error.to_string());
            }
            self.every_feature_built()?;
            return soliddraft_exchange::export_meshes(self.kernel.as_ref(), &bodies, &self.name, format, &tolerance)
                .map_err(|e| self.mesh_refusal(format, &e));
        }
        if several && !field {
            let (structure, report) = match self.step_bodies(&self.name, &self.name, None) {
                Ok(written) => written,
                Err(why) => return self.step_as_opened(why),
            };
            let bytes = self.kernel.write_step_structure(&structure).map_err(|e| e.to_string())?;
            let report = soliddraft_exchange::Report::Step(report);
            return Ok(soliddraft_exchange::Export { bytes, report, proof: Some(self.proof_report()), pmi: None });
        }
        let body = self.built_body()?;
        if field {
            let output = match accuracy_mm {
                Some(mm) => self.kernel.export_field_stl_at(body, mm),
                None => self.kernel.export_field_stl(body),
            }
            .map_err(|e| e.to_string())?;
            return Ok(soliddraft_exchange::Export {
                bytes: output.bytes,
                report: soliddraft_exchange::Report::FieldMesh(output.report),
                proof: None,
                pmi: None,
            });
        }

        let stated = !self.pmi.is_empty() || !self.thread_items().is_empty() || !wanted.is_empty();
        let mut out = if format == soliddraft_exchange::Format::Step && stated {
            self.export_step_with_pmi(body, wanted)?
        } else {
            match soliddraft_exchange::export(self.kernel.as_ref(), body, &self.name, format, &tolerance) {
                Ok(out) => out,
                Err(e) if format == soliddraft_exchange::Format::Step => {
                    return self.step_as_opened(self.export_refusal(&e));
                }
                Err(e) => return Err(self.mesh_refusal(format, &e)),
            }
        };
        if out.proof.is_some() {
            out.proof = Some(self.proof_report());
        }
        Ok(out)
    }

    /// The part as STEP where a body could not be written by itself: the bodies nobody has
    /// edited go out together as the file they came from has them, which keeps such a body,
    /// and the others each by itself beside them. `why` is answered where that does not help.
    fn step_as_opened(&self, why: String) -> Result<soliddraft_exchange::Export, String> {
        let live: Vec<_> = self.live_bodies().into_iter().collect();
        let ids: Vec<_> = live.iter().map(|(_, body)| *body).collect();
        let Ok(Some((taken, together))) = self.kernel.export_step_as_opened(&ids) else { return Err(why) };
        let others: Vec<_> = live
            .iter()
            .enumerate()
            .filter(|(_, (_, body))| !taken.contains(body))
            .map(|(index, (key, body))| {
                let own = self.view.body_name(*key).map(str::to_owned);
                (*body, own.unwrap_or_else(|| format!("{} {}", self.name, index + 1)))
            })
            .collect();
        let (bytes, report) = if others.is_empty() {
            (together.text.into_bytes(), together.report)
        } else {
            let kernel = self.kernel.as_ref();
            let (mut structure, report) =
                soliddraft_exchange::step_bodies(kernel, &others, &self.name, &self.name, None).map_err(|_| why)?;
            let report = soliddraft_exchange::beside(&mut structure, report, together, "Imported bodies");
            (self.kernel.write_step_structure(&structure).map_err(|e| e.to_string())?, report)
        };
        let report = soliddraft_exchange::Report::Step(report);
        Ok(soliddraft_exchange::Export { bytes, report, proof: Some(self.proof_report()), pmi: None })
    }

    /// The part's several bodies as STEP products under the part's name, each body at its
    /// place and in `colour`, for [`Self::export_at`] and for a part in an assembly's file.
    pub fn step_bodies(
        &self,
        name: &str,
        part_number: &str,
        colour: Option<[f64; 3]>,
    ) -> Result<(soliddraft_kernel_api::StepStructure, soliddraft_kernel_api::StepReport), String> {
        if !self.pmi.is_empty() || !self.thread_items().is_empty() {
            return Err(crate::one_body("exported with its manufacturing information", "combine them first"));
        }
        self.every_feature_built()?;
        let bodies: Vec<_> = self
            .live_bodies()
            .into_iter()
            .enumerate()
            .map(|(index, (key, body))| {
                let own = self.view.body_name(key).map(str::to_owned);
                (body, own.unwrap_or_else(|| format!("{name} {}", index + 1)))
            })
            .collect();
        soliddraft_exchange::step_bodies(self.kernel.as_ref(), &bodies, name, part_number, colour)
            .map_err(|error| error.to_string())
    }

    /// The active field's explicit mass stand-in: a STEP file holding the field's source
    /// envelope as a massless surface and unit-density proxy solids proven to match the
    /// field's moments to `accuracy`. It is never the field's boundary, and nothing else
    /// stands in for a refused one.
    pub fn export_stand_in(&self, accuracy: &FieldMassAccuracy) -> Result<soliddraft_exchange::Export, String> {
        let body = self.field_body("a mass stand-in")?;
        let output = self.kernel.export_field_stand_in(body, accuracy).map_err(|e| e.to_string())?;
        Ok(soliddraft_exchange::Export {
            bytes: output.bytes,
            report: soliddraft_exchange::Report::StandIn(Box::new(output.report)),
            proof: Some(self.proof_report()),
            pmi: None,
        })
    }

    /// Current feature answers and retained build work, without rendering claims.
    pub fn proof_report(&self) -> soliddraft_exchange::proof::ProofReport {
        use soliddraft_exchange::proof::{AnswerKind, FeatureProof, ProofReport};
        let active = self.active_count();
        ProofReport {
            features: self
                .features
                .iter()
                .enumerate()
                .map(|(index, feature)| {
                    let (answer_kind, message) = if feature.suppressed || index >= active {
                        (AnswerKind::Inactive, Some("Suppressed or past the rollback bar".into()))
                    } else if index >= self.dirty {
                        (AnswerKind::Pending, Some("Waiting to build".into()))
                    } else {
                        match self.status(feature.id) {
                            Some(FeatureStatus::Ok)
                                if self.body_after(feature.id).is_some_and(|body| {
                                    self.kernel
                                        .body_accuracy(body)
                                        .is_ok_and(|accuracy| accuracy == soliddraft_kernel_api::BodyAccuracy::Tolerant)
                                }) =>
                            {
                                (
                                    AnswerKind::Approximate,
                                    Some("Close, not exact; fitted within local tolerances".into()),
                                )
                            }
                            Some(FeatureStatus::Ok)
                                if self.body_after(feature.id).is_some_and(|body| {
                                    matches!(
                                        self.kernel.body_accuracy(body),
                                        Ok(soliddraft_kernel_api::BodyAccuracy::Approximate { .. })
                                    )
                                }) =>
                            {
                                (AnswerKind::Approximate, Some("Built within a stated tolerance, not exact".into()))
                            }
                            Some(FeatureStatus::Ok) => (AnswerKind::Proved, None),
                            Some(FeatureStatus::Failed(reason)) => (AnswerKind::Refused, Some(reason.clone())),
                            Some(FeatureStatus::RepairNeeded(_)) => {
                                (AnswerKind::Refused, Some("A reference needs repair".into()))
                            }
                            Some(FeatureStatus::Blocked(input)) => {
                                (AnswerKind::Pending, Some(format!("Waiting for {input} to build")))
                            }
                            _ => (AnswerKind::Pending, Some("Waiting to build".into())),
                        }
                    };
                    FeatureProof {
                        id: feature.id.to_string(),
                        name: feature.name.clone(),
                        answer_kind,
                        model_bound: None,
                        display_bound: None,
                        work_used: self.feature_work(feature.id),
                        message,
                    }
                })
                .collect(),
        }
    }

    /// Proven unit-density moments of the active field's own definition, on request only.
    pub fn field_mass(&self, accuracy: &FieldMassAccuracy) -> Result<FieldMass, String> {
        let body = self.field_body("field mass")?;
        self.kernel.field_mass(body, accuracy).map_err(|e| e.to_string())
    }

    /// The active field's body, refused as an export is.
    fn field_body(&self, what: &str) -> Result<BodyId, String> {
        if self.is_dirty() {
            return Err("the current part has not been rebuilt; wait for its rebuild before exporting".into());
        }
        if self.active_field().is_none() {
            return Err(format!("{what} needs an active lattice or gyroid; a CAD part exports its solid body"));
        }
        self.built_body()
    }

    /// The body of a part whose every feature built.
    pub(crate) fn built_body(&self) -> Result<BodyId, String> {
        self.every_feature_built()?;
        Ok(self.body().ok_or("the part has no body to export")?)
    }

    fn every_feature_built(&self) -> Result<(), String> {
        if let Some(f) = self.features.iter().find(|f| {
            matches!(
                self.status(f.id),
                Some(FeatureStatus::RepairNeeded(_) | FeatureStatus::Blocked(_) | FeatureStatus::Failed(_))
            )
        }) {
            return Err(format!("{} did not build; repair or suppress it before exporting", f.name));
        }
        Ok(())
    }

    /// Checks every current recipe prefix independently with both representations.
    pub fn independent_check(&self) -> Result<soliddraft_kernel_api::IndependentCheck, String> {
        if self.is_dirty() {
            return Err("Wait for the part to rebuild before checking it".into());
        }
        let mut report = self.kernel.independent_check(self.built_body()?).map_err(|e| e.to_string())?;
        for step in &mut report.steps {
            if let Some(feature) =
                step.feature_tag.as_ref().and_then(|tag| feature_of_tag(tag.as_str())).and_then(|id| self.feature(id))
            {
                step.step = feature.name.clone();
            }
        }
        Ok(report)
    }

    /// The kernel the document builds on.
    pub fn kernel(&self) -> &Arc<dyn Kernel> {
        &self.kernel
    }

    /// Every feature, in tree order.
    pub fn features(&self) -> &[Feature] {
        &self.features
    }

    /// A feature by id.
    pub fn feature(&self, id: FeatureId) -> Option<&Feature> {
        self.features.iter().find(|f| f.id == id)
    }

    /// A feature's position in the tree.
    pub fn index_of(&self, id: FeatureId) -> Option<usize> {
        self.features.iter().position(|f| f.id == id)
    }

    /// The first feature below the rollback bar, or `None` when every feature is active.
    pub fn rollback(&self) -> Option<FeatureId> {
        self.rollback
    }

    /// Number of features above the rollback bar.
    pub fn active_count(&self) -> usize {
        self.rollback.and_then(|id| self.index_of(id)).unwrap_or(self.features.len())
    }

    /// The command log: one line per executed, undone or redone command.
    pub fn log(&self) -> &[String] {
        &self.log
    }

    /// The solver's verdict on the last sketch a command solved.
    pub fn last_solve(&self) -> Option<&SolveStatus> {
        self.last_solve.as_ref()
    }

    pub(crate) fn built_index(&self, id: FeatureId) -> Option<usize> {
        self.index_of(id).filter(|&i| i < self.built.len())
    }

    /// A feature's state after the last rebuild.
    pub fn status(&self, id: FeatureId) -> Option<&FeatureStatus> {
        self.built_index(id).map(|i| &self.built[i].status)
    }

    /// Work used to build the current feature result, excluding display and export.
    /// A reused build keeps its original work count. Unsupported backends return `None`.
    pub fn feature_work(&self, id: FeatureId) -> Option<u64> {
        self.built_index(id).and_then(|i| self.built[i].work_used)
    }

    /// Every feature's id and state, in tree order.
    pub fn statuses(&self) -> Vec<(FeatureId, &FeatureStatus)> {
        self.features.iter().zip(&self.built).map(|(f, b)| (f.id, &b.status)).collect()
    }

    /// The single solid at the rollback bar. Several-body parts use `live_bodies`.
    pub fn body(&self) -> Option<BodyId> {
        if self.next_body == 1 {
            return self.built.last().and_then(|b| b.output);
        }
        let bodies = self.live_bodies();
        (bodies.len() == 1).then(|| bodies[0].1)
    }

    /// The part body right after a feature.
    pub fn body_after(&self, id: FeatureId) -> Option<BodyId> {
        self.built_index(id).and_then(|i| self.built[i].output)
    }

    /// The part body a feature starts from.
    pub fn body_before(&self, id: FeatureId) -> Option<BodyId> {
        let i = self.built_index(id)?;
        self.body_at(self.features[i].body, i)
    }

    /// Current solid for each stable body identity, in body order.
    pub fn live_bodies(&self) -> Vec<(u32, BodyId)> {
        if self.next_body == 1 {
            return self.body().map(|body| vec![(0, body)]).unwrap_or_default();
        }
        self.body_states(self.built.len()).into_iter().collect()
    }

    /// The bodies whose material the part is, in body order: its solids, or all it has when none is
    /// one. A surface beside solids encloses nothing: it cannot clash and has no hidden lines.
    pub fn solid_bodies(&self) -> Vec<BodyId> {
        let bodies: Vec<BodyId> = self.live_bodies().into_iter().map(|(_, body)| body).collect();
        let solid = |body: &BodyId| self.kernel.body_kind(*body).is_ok_and(|kind| kind == BodyKind::Solid);
        let solids: Vec<BodyId> = bodies.iter().copied().filter(solid).collect();
        if solids.is_empty() { bodies } else { solids }
    }

    /// Solid bodies available immediately before a feature.
    pub fn bodies_before(&self, id: FeatureId) -> Vec<(u32, BodyId)> {
        self.index_of(id).map(|end| self.body_states(end).into_iter().collect()).unwrap_or_default()
    }

    /// The body a feature's own became, by its key: as the part is, or as it stands just before
    /// another feature. `None` when that has no such body.
    pub fn body_of_feature(&self, id: FeatureId, before: Option<FeatureId>) -> Option<u32> {
        let end = match before {
            Some(before) => self.index_of(before)?,
            None => self.built.len(),
        };
        let key = self.surviving_key(self.feature(id)?.body, end);
        self.body_at(key, end).map(|_| key)
    }

    /// Features contributing to a body, including tools consumed by Combine.
    pub fn body_features(&self, key: u32) -> Vec<FeatureId> {
        let mut bodies = std::collections::BTreeSet::from([key]);
        let mut features = Vec::new();
        for feature in self.features.iter().take(self.active_count()).rev() {
            if !bodies.contains(&feature.body) {
                continue;
            }
            features.push(feature.id);
            if let FeatureKind::Combine { tool, .. } = feature.kind
                && self.status(feature.id) == Some(&FeatureStatus::Ok)
            {
                bodies.insert(tool);
            }
        }
        features.reverse();
        features
    }

    /// The next unused body identity.
    pub fn next_body(&self) -> u32 {
        self.next_body
    }

    /// Counts bodies from the first again in a part with no features. A command that puts
    /// a feature back brings its body's identity with it.
    pub fn restart_bodies(&mut self) {
        let journal = self.journal_command(|| serde_json::json!({"op":"restart_bodies"}));
        if self.features.is_empty() {
            self.next_body = 1;
        }
        let _ = journal.finish(Ok::<_, String>(()));
    }

    /// The next unused feature identity.
    pub fn next_feature_id(&self) -> FeatureId {
        FeatureId(self.next_id)
    }

    pub(crate) fn body_at(&self, key: u32, end: usize) -> Option<BodyId> {
        if self.next_body == 1 {
            if key != 0 {
                return None;
            }
            return end.checked_sub(1).and_then(|i| self.built.get(i)).and_then(|built| built.output);
        }
        self.body_states(end).get(&key).copied()
    }

    /// The body key that holds what body `key` became by `end`: `key`, or the target of
    /// each Combine that took it as its tool.
    pub(crate) fn surviving_key(&self, key: u32, end: usize) -> u32 {
        self.built.iter().take(end).fold(key, |key, b| if b.consumed_tool == Some(key) { b.body_key } else { key })
    }

    fn body_states(&self, end: usize) -> BTreeMap<u32, BodyId> {
        let mut bodies = BTreeMap::new();
        for b in self.built.iter().take(end) {
            if let Some(body) = b.output {
                bodies.insert(b.body_key, body);
            } else {
                bodies.remove(&b.body_key);
            }
            if let Some(tool) = b.consumed_tool {
                bodies.remove(&tool);
            }
        }
        bodies
    }

    /// Where a sketch lies and what regions it has, as the last rebuild placed it.
    pub fn built_sketch(&self, id: FeatureId) -> Option<&BuiltSketch> {
        self.built_index(id).and_then(|i| self.built[i].sketch.as_ref())
    }

    /// A sketch as it lies on the part now: what follows the part, and what hangs on that, are
    /// where the last rebuild placed them, which the saved definition does not say. Whatever
    /// builds from a sketch's curves or points reads this.
    pub(crate) fn placed_sketch(&self, id: FeatureId) -> Option<&Sketch> {
        let linked = self.built_sketch(id).and_then(|built| built.linked.as_ref());
        linked.or_else(|| match &self.feature(id)?.kind {
            FeatureKind::Sketch(s) => Some(&s.sketch),
            _ => None,
        })
    }

    /// The names a feature defined for the faces it generated in the last rebuild.
    pub fn generated_faces(&self, id: FeatureId) -> &[NamedFace] {
        self.built_index(id).map(|i| &*self.built[i].names).unwrap_or(&[])
    }

    pub(crate) fn name_map(&self) -> NameMap<'_> {
        self.features.iter().zip(&self.built).map(|(f, b)| (f.id, &b.names)).collect()
    }

    /// The bodies of the last rebuild, latest first, without repeats.
    fn bodies(&self) -> Vec<BodyId> {
        let mut out: Vec<BodyId> = Vec::new();
        for b in self.built.iter().rev() {
            if let Some(body) = b.output
                && !out.contains(&body)
            {
                out.push(body);
            }
        }
        out
    }

    pub(crate) fn view_of(&self, body: BodyId) -> KernelResult<Arc<Topology>> {
        self.kernel.shared_topology(body)
    }

    /// The latest body of the rebuild that contains a face or edge.
    fn body_with(&self, has: impl Fn(&Topology) -> bool) -> Option<Arc<Topology>> {
        self.bodies().into_iter().filter_map(|b| self.view_of(b).ok()).find(|t| has(t))
    }

    /// A persistent name for a face of the part, for a feature to store. The face may be
    /// in the final body or in the body after any feature.
    pub fn face_ref(&self, face: FaceId) -> Result<FaceRef, NamingError> {
        let t = self.body_with(|t| t.face(face).is_some()).ok_or(NamingError::NotInModel(face.to_string()))?;
        let mut r = reference::name_face(face, &View::new(&t), &self.name_map())?;
        r.label = self.face_label(face).map(|l| l.text).unwrap_or_default();
        Ok(r)
    }

    /// A persistent name for a face that every piece a later feature splits it into
    /// answers to, as a projected imprint's picked faces take. Unlike
    /// [`face_ref`](Self::face_ref) it accepts a piece of a split face and names the
    /// whole face.
    pub fn face_pieces_ref(&self, face: FaceId) -> Result<FaceRef, NamingError> {
        let t = self.body_with(|t| t.face(face).is_some()).ok_or(NamingError::NotInModel(face.to_string()))?;
        let mut r = reference::name_pieces(face, &View::new(&t), &self.name_map())?;
        r.label = self.face_label(face).map(|l| l.text).unwrap_or_default();
        Ok(r)
    }

    /// [`face_ref`](Self::face_ref) for every face of a body, in the order of its `topology`.
    pub fn body_face_refs(&self, topology: &Topology) -> Vec<Result<FaceRef, NamingError>> {
        let (view, names) = (View::new(topology), self.name_map());
        let labels = self.labels_in(topology).into_iter().map(|(_, label)| label.map(|l| l.text).unwrap_or_default());
        let faces = topology.faces.iter().zip(labels);
        faces.map(|(face, label)| Ok(FaceRef { label, ..reference::name_face(face.id, &view, &names)? })).collect()
    }

    /// Every face reference the part stores, with what holds it: a feature's name, an
    /// appearance, or a tracked measurement's name. Edge and vertex references are
    /// listed by their faces.
    pub fn stored_face_refs(&self) -> Vec<(String, FaceRef)> {
        let held = |owner: &str, faces: Vec<FaceRef>| {
            faces.into_iter().map(|face| (owner.to_owned(), face)).collect::<Vec<_>>()
        };
        let mut out = Vec::new();
        for feature in &self.features {
            // An import holds no face references, only megabytes to search through.
            if !matches!(feature.kind, crate::FeatureKind::ImportStep(_)) {
                out.extend(held(&feature.name, reference::face_refs(&feature.kind)));
            }
        }
        for appearance in &self.materials.appearances {
            out.extend(held("Appearance", reference::face_refs(appearance)));
        }
        for row in &self.values.tracked {
            out.extend(held(&row.name, reference::face_refs(&row.source)));
        }
        for item in &self.pmi.items {
            out.extend(held(&item.id, reference::face_refs(item)));
        }
        out
    }

    /// `r` with the faces its face was made from, when it finds one by its number alone, as a
    /// part saved by an earlier build has it.
    pub fn settled_face_ref(&self, r: &FaceRef) -> FaceRef {
        let live = LazyCell::new(|| self.live_topologies());
        let views = LazyCell::new(|| live.iter().map(|topology| View::new(topology)).collect::<Vec<_>>());
        settled(r, &self.name_map(), || &views).unwrap_or_else(|| r.clone())
    }

    fn live_topologies(&self) -> Vec<Arc<Topology>> {
        self.live_bodies().into_iter().filter_map(|(_, body)| self.view_of(body).ok()).collect()
    }

    /// Gives every reference that finds its face by number the faces that one was made from. A
    /// part just opened is as it was saved, so each number still means what it did; the next edit
    /// can give it to another face. Configurations number the same faces each in their own way, so
    /// a part that has them keeps its numbers, and so does a feature that is not built.
    pub(crate) fn settle_numbers(&mut self) {
        if !self.configurations.is_empty() {
            return;
        }
        let names = self.name_map();
        let mut features = Vec::new();
        for (i, f) in self.features.iter().enumerate() {
            if matches!(f.kind, crate::FeatureKind::ImportStep(_)) || !self.status(f.id).is_some_and(|s| s.is_ok()) {
                continue;
            }
            // It built, so each of its references found its face.
            let by_number = |r: &FaceRef| Some(FaceRef { of: reference::sources_by_number(r, &names)?, ..r.clone() });
            let mut kind = f.kind.clone();
            reference::change_face_refs(&mut kind, by_number);
            if kind != f.kind {
                features.push((i, kind));
            }
        }
        let live = LazyCell::new(|| self.live_topologies());
        let views = LazyCell::new(|| live.iter().map(|topology| View::new(topology)).collect::<Vec<_>>());
        let found = |r: &FaceRef| settled(r, &names, || &views);
        let mut appearances = self.materials.appearances.clone();
        reference::change_face_refs(&mut appearances, found);
        let mut states = self.materials.display_states.clone();
        reference::change_face_refs(&mut states, found);
        let mut tracked = self.values.tracked.clone();
        reference::change_face_refs(&mut tracked, found);
        let mut items = self.pmi.items.clone();
        reference::change_face_refs(&mut items, found);
        for (i, kind) in features {
            self.features[i].kind = kind;
        }
        self.materials.appearances = appearances;
        self.materials.display_states = states;
        self.values.tracked = tracked;
        self.pmi.items = items;
    }

    /// A persistent name for a planar face of the part to sketch on. Unlike
    /// [`face_ref`](Self::face_ref) it accepts a piece of a split face, since every piece
    /// of the face's origin lies in the same plane.
    pub fn plane_ref(&self, face: FaceId) -> Result<FaceRef, NamingError> {
        let t = self.body_with(|t| t.face(face).is_some()).ok_or(NamingError::NotInModel(face.to_string()))?;
        let mut r = reference::name_plane(face, &View::new(&t), &self.name_map())?;
        r.label = self.face_label(face).map(|l| l.text).unwrap_or_default();
        Ok(r)
    }

    /// A persistent name for an edge of the part, for a feature to store. Its label
    /// names the two faces it separates: "Base · End cap ∩ Flange · End cap".
    pub fn edge_ref(&self, edge: EdgeId) -> Result<EdgeRef, NamingError> {
        let t = self.body_with(|t| t.edge(edge).is_some()).ok_or(NamingError::NotInModel(edge.to_string()))?;
        let mut r = reference::name_edge(edge, &View::new(&t), &self.name_map())?;
        let faces = &t.edge(edge).expect("named edges are in the topology").faces;
        let labels: Vec<String> =
            faces.iter().map(|f| self.face_label(*f).map(|l| l.text).unwrap_or_else(|| f.to_string())).collect();
        let mut label = if labels.len() == 2 && labels[0] == labels[1] {
            format!("{} · seam", labels[0])
        } else {
            labels.join(" ∩ ")
        };
        // A piece of an edge that a later feature split names the faces at its ends, so
        // every piece has its own label.
        if r.piece.is_some() {
            let info = t.edge(edge).expect("named edges are in the topology");
            let ends: Vec<String> = reference::end_faces(info, &View::new(&t))
                .into_iter()
                .map(|f| self.face_label(f).map(|l| l.text).unwrap_or_else(|| f.to_string()))
                .collect();
            label.push_str(&format!(" · ends at {}", ends.join(", ")));
        }
        r.label = label.into();
        Ok(r)
    }

    /// Finds a face reference in a body, as a feature reading that body would.
    pub fn resolve_face(&self, r: &FaceRef, body: BodyId) -> Result<FaceId, RepairNeeded> {
        // A name is found by where its face came from, which needs no mesh of the body.
        if let Some(carriers) = self.unmeshed_faces(body)
            && let Some(face) = reference::carrier_face(r, &carriers, &self.name_map())
        {
            return Ok(face);
        }
        let t = self.view_of(body).map_err(|e| kernel_repair(ReferenceSlot::SketchPlane, e))?;
        let view = View::new(&t);
        reference::resolve_face(r, &view, &self.name_map())
            .map_err(|u| u.into_repair(ReferenceSlot::SketchPlane, &view))
    }

    /// Finds every face a reference names in a body, each piece of a split face included.
    pub fn resolve_face_pieces(&self, r: &FaceRef, body: BodyId) -> Result<Vec<FaceId>, RepairNeeded> {
        let t = self.view_of(body).map_err(|e| kernel_repair(ReferenceSlot::SketchPlane, e))?;
        let view = View::new(&t);
        reference::resolve_faces(r, &view, &self.name_map())
            .map_err(|u| u.into_repair(ReferenceSlot::SketchPlane, &view))
    }

    /// Finds the plane a face reference names in a body: the one face, or the first of
    /// the pieces a later feature split it into when they all lie in one plane, since
    /// any of them gives the same plane.
    pub fn resolve_plane_face(&self, r: &FaceRef, body: BodyId) -> Result<FaceId, RepairNeeded> {
        let t = self.view_of(body).map_err(|e| kernel_repair(ReferenceSlot::SketchPlane, e))?;
        let view = View::new(&t);
        reference::resolve_plane(r, &view, &self.name_map())
            .map_err(|u| u.into_repair(ReferenceSlot::SketchPlane, &view))
    }

    /// The faces a feature that works on faces takes for `r`: one, or every piece of a
    /// freeform face that loops have cut since the reference was made.
    pub fn resolve_picked_faces(&self, r: &FaceRef, body: BodyId) -> Result<Vec<FaceId>, RepairNeeded> {
        let t = self.view_of(body).map_err(|e| kernel_repair(ReferenceSlot::SketchPlane, e))?;
        let view = View::new(&t);
        reference::resolve_picked(r, &view, &self.name_map())
            .map_err(|u| u.into_repair(ReferenceSlot::SketchPlane, &view))
    }

    /// The edges a feature that works on edges takes for `r`: one, or each piece of an edge
    /// whose faces loops have cut since the reference was made.
    pub fn resolve_picked_edges(&self, r: &EdgeRef, body: BodyId) -> Result<Vec<EdgeId>, RepairNeeded> {
        let slot = ReferenceSlot::Edge { index: 0 };
        let t = self.view_of(body).map_err(|e| kernel_repair(slot, e))?;
        let view = View::new(&t);
        reference::resolve_picked_edges(r, &view, &self.name_map()).map_err(|u| u.into_repair(slot, &view))
    }

    /// Finds an edge reference in a body, as a feature reading that body would.
    pub fn resolve_edge(&self, r: &EdgeRef, body: BodyId) -> Result<EdgeId, RepairNeeded> {
        let slot = ReferenceSlot::Edge { index: 0 };
        let t = self.view_of(body).map_err(|e| kernel_repair(slot, e))?;
        let view = View::new(&t);
        reference::resolve_edge(r, &view, &self.name_map()).map_err(|u| u.into_repair(slot, &view))
    }

    /// A persistent name for a vertex of the part: the faces that meet there, whole or split,
    /// and what tells it from the other vertices where they meet. Refused when nothing does.
    pub fn vertex_ref(&self, vertex: VertexId) -> Result<VertexRef, NamingError> {
        let t = self.body_with(|t| t.vertex(vertex).is_some()).ok_or(NamingError::NotInModel(vertex.to_string()))?;
        let label = |face: FaceId| self.label_in(face, &t).map(|l| l.text).unwrap_or_default();
        reference::name_vertex(vertex, &View::new(&t), &self.name_map(), label)
    }

    /// Finds a vertex reference in a body, as a feature reading that body would.
    pub fn resolve_vertex(&self, r: &VertexRef, body: BodyId) -> Result<VertexId, RepairNeeded> {
        let slot = ReferenceSlot::SketchPlane;
        let t = self.view_of(body).map_err(|e| kernel_repair(slot, e))?;
        let view = View::new(&t);
        reference::resolve_vertex(r, &view, &self.name_map()).map_err(|u| u.into_repair(slot, &view))
    }

    /// The live body a stored face is on now, and the face. A name says which feature made a face
    /// and not which body holds it, so whatever reads a finished part by its names looks in all
    /// its bodies: this, [`Self::find_edge`] and [`Self::find_vertex`] are how.
    pub fn find_face(&self, r: &FaceRef) -> Result<(BodyId, FaceId), RepairNeeded> {
        self.find_on(std::slice::from_ref(r), |body| self.resolve_face(r, body))
    }

    /// The live body a stored edge is on now, and the edge.
    pub fn find_edge(&self, r: &EdgeRef) -> Result<(BodyId, EdgeId), RepairNeeded> {
        self.find_on(r.faces.as_slice(), |body| self.resolve_edge(r, body))
    }

    /// The live body a stored vertex is on now, and the vertex.
    pub fn find_vertex(&self, r: &VertexRef) -> Result<(BodyId, VertexId), RepairNeeded> {
        self.find_on(&r.faces, |body| self.resolve_vertex(r, body))
    }

    /// What `resolve` finds in the one live body that has it. `faces` are those it is named by: a
    /// body whose exact faces carry none of a name is passed over, so it is not meshed to say so.
    fn find_on<T>(
        &self,
        faces: &[FaceRef],
        resolve: impl Fn(BodyId) -> Result<T, RepairNeeded>,
    ) -> Result<(BodyId, T), RepairNeeded> {
        let broken = |reason, message: &str| RepairNeeded {
            slot: ReferenceSlot::SketchPlane,
            reason,
            message: message.into(),
            candidates: Vec::new(),
        };
        let mut bodies: Vec<BodyId> = self.live_bodies().into_iter().map(|(_, body)| body).collect();
        let Some(&first) = bodies.first() else {
            return Err(broken(RepairReason::Missing, "the part has no body"));
        };
        if bodies.len() > 1 {
            let names = self.name_map();
            bodies.retain(|body| {
                let carriers = self.unmeshed_faces(*body);
                carriers.is_none_or(|carriers| faces.iter().any(|r| reference::carried(r, &carriers, &names)))
            });
            if bodies.is_empty() {
                bodies.push(first);
            }
        }
        let mut found = None;
        let mut why: Option<RepairNeeded> = None;
        for body in bodies {
            match resolve(body) {
                Ok(_) if found.is_some() => {
                    return Err(broken(RepairReason::Ambiguous, "several bodies of the part have it"));
                }
                Ok(one) => found = Some((body, one)),
                Err(repair) if repair.reason == RepairReason::Ambiguous => return Err(repair),
                // A body that has it, only changed, says more than one that never had it.
                Err(repair) if why.as_ref().is_none_or(|w| w.reason == RepairReason::Missing) => why = Some(repair),
                Err(_) => {}
            }
        }
        found.ok_or_else(|| why.expect("a body that does not have it says why"))
    }

    /// Rounds `body` as the fillet or chamfer `b` would, given its edges resolved there,
    /// without adding a feature: what a form previews. The caller releases the result.
    pub fn round(
        &self,
        tag: &OpTag,
        b: &BlendFeature,
        chamfer: bool,
        edges: &[EdgeId],
        body: BodyId,
    ) -> Result<OpResult, String> {
        self.blended(tag, b, chamfer, edges, body).map_err(|e| {
            let message = self.fillet_reaches(&e, body).unwrap_or_else(|| e.to_string());
            self.blend_refusal(message, tag, body, edges, b, chamfer)
        })
    }

    /// The kernel's fillet or chamfer `b` of `edges` on `body`.
    pub(crate) fn blended(
        &self,
        tag: &OpTag,
        b: &BlendFeature,
        chamfer: bool,
        edges: &[EdgeId],
        body: BodyId,
    ) -> KernelResult<OpResult> {
        if chamfer {
            self.kernel.chamfer_distances(tag, body, edges, b.size, b.other_distance)
        } else {
            self.kernel.fillet_with_style(tag, body, edges, b.size, b.fillet_style)
        }
    }

    /// A fillet of `body` refused because it would run into other faces, or does not fit
    /// between two, with those faces named as the tree names them after [`RUNS_INTO`] or
    /// [`FITS_BETWEEN`]. `None` for any other error.
    pub(crate) fn fillet_reaches(&self, error: &KernelError, body: BodyId) -> Option<String> {
        let KernelError::FilletReaches { faces, between, .. } = error else { return None };
        let t = self.view_of(body).ok();
        let mut names: Vec<String> = Vec::new();
        for label in faces.iter().filter_map(|face| self.label_in(*face, t.as_ref()?)) {
            if !names.contains(&label.text) {
                names.push(label.text);
            }
        }
        let marker = if *between { FITS_BETWEEN } else { RUNS_INTO };
        Some(if names.is_empty() { error.to_string() } else { format!("{error}{marker}{}", names.join(" and ")) })
    }

    /// Moves the rollback bar without an undo entry and rebuilds, for views that show
    /// the part as it was before a feature, such as editing that feature. A command
    /// that rolls back for good is [`Command::RollTo`](crate::Command::RollTo).
    pub fn set_rollback(&mut self, before: Option<FeatureId>) {
        let journal = self.journal_command(|| serde_json::json!({"op":"rollback", "before":before}));
        let _ = journal.finish((|| {
            if before == self.rollback {
                return Ok::<_, String>(());
            }
            let end = |r: Option<FeatureId>| r.and_then(|id| self.index_of(id)).unwrap_or(self.features.len());
            let first = end(self.rollback).min(end(before));
            self.rollback = before;
            self.touch(first);
            self.rebuild();
            Ok(())
        })());
    }

    /// Holds the rollback bar where it stands for files and recovery copies while a view
    /// moves it with [`Self::set_rollback`], as an editor does to show the part as it was
    /// before a feature. A second hold keeps the first bar.
    pub fn hold_rollback(&mut self) {
        let journal = self.journal_command(|| serde_json::json!({"op":"hold_rollback"}));
        let _ = journal.finish({
            if self.held_rollback.is_none() {
                self.held_rollback = Some(self.rollback);
            }
            Ok::<_, String>(())
        });
    }

    /// Ends a hold: files record the rollback bar where it stands again.
    pub fn release_rollback(&mut self) {
        let journal = self.journal_command(|| serde_json::json!({"op":"release_rollback"}));
        let _ = journal.finish({
            self.held_rollback = None;
            Ok::<_, String>(())
        });
    }

    /// The rollback bar held for files while a view moves it, if one is held.
    pub fn held_rollback(&self) -> Option<Option<FeatureId>> {
        self.held_rollback
    }

    /// The rollback bar a file records: the held one while a view moves the bar.
    pub(crate) fn saved_rollback(&self) -> Option<FeatureId> {
        self.held_rollback.unwrap_or(self.rollback)
    }

    /// The name of a face for people, such as "Boss-Extrude1 · End cap".
    pub fn face_label(&self, face: FaceId) -> Option<FaceLabel> {
        for body in self.bodies() {
            if let Some(carriers) = self.unmeshed_faces(body) {
                if let Some(f) = carriers.iter().find(|f| f.id == face) {
                    let (feature, generator, ordinal) = reference::origins_label(&f.origins, &self.name_map())?;
                    return self.name_label(feature, generator, ordinal);
                }
            } else if let Ok(t) = self.view_of(body)
                && t.face(face).is_some()
            {
                return self.label_in(face, &t);
            }
        }
        None
    }

    /// The faces of a body from its exact model, when its topology is not worked out yet and
    /// would have to be meshed to answer.
    fn unmeshed_faces(&self, body: BodyId) -> Option<Vec<soliddraft_kernel_api::FaceCarrier>> {
        match self.kernel.topology_ready(body) {
            Ok(false) => self.kernel.face_carriers(body).ok(),
            _ => None,
        }
    }

    /// Names every face of a body for people, in topology order, with one kernel query
    /// for the whole body. Faces no feature generated have no label.
    pub fn face_labels(&self, body: BodyId) -> Vec<(FaceId, Option<FaceLabel>)> {
        self.view_of(body).map_or_else(|_| Vec::new(), |t| self.labels_in(&t))
    }

    /// The labels of a body's faces, in one pass: an imported mesh can have a hundred thousand.
    fn labels_in(&self, t: &Topology) -> Vec<(FaceId, Option<FaceLabel>)> {
        let names = self.name_map();
        let label = |origins: &[Origin]| {
            let (feature, _, name) = names.maker(origins)?;
            self.name_label(feature, name.generator.clone(), name.ordinal)
        };
        t.faces.iter().map(|f| (f.id, label(&f.origins))).collect()
    }

    /// The feature whose operation created each edge of a body, in topology order,
    /// following split edges back to the edge they came from.
    pub fn edge_features(&self, body: BodyId) -> Vec<(EdgeId, Option<FeatureId>)> {
        let (Ok(t), Ok(h)) = (self.kernel.shared_topology(body), self.kernel.history(body)) else { return Vec::new() };
        // What each operation made of the edges, latest first: the ones it created, and what each
        // piece of a split one was.
        let made = h.iter().rev().map(|r| {
            let created: HashSet<EdgeId> = r.edges.created.iter().copied().collect();
            let mut whole: HashMap<EdgeId, EdgeId> = HashMap::new();
            for split in &r.edges.split {
                split.into.iter().for_each(|piece| _ = whole.entry(*piece).or_insert(split.from));
            }
            (feature_of_tag(r.tag.as_str()), created, whole)
        });
        let made: Vec<_> = made.collect();
        let creator = |edge: EdgeId| {
            let mut x = edge;
            for (feature, created, whole) in &made {
                if created.contains(&x) {
                    return *feature;
                }
                x = whole.get(&x).copied().unwrap_or(x);
            }
            None
        };
        t.edges.iter().map(|e| (e.id, creator(e.id))).collect()
    }

    fn label_in(&self, face: FaceId, t: &Topology) -> Option<FaceLabel> {
        let (feature, generator, ordinal) = reference::origin_label(face, &View::new(t), &self.name_map())?;
        self.name_label(feature, generator, ordinal)
    }

    /// The name of a face for people from its persistent name, whether or not the face
    /// is in a body now: "Import1 · Face 3".
    pub fn name_label(&self, feature: FeatureId, generator: Generator, ordinal: u32) -> Option<FaceLabel> {
        let count = self.built_index(feature).map_or(0, |i| self.built[i].names.alike(&generator, ordinal));
        let f = self.feature(feature)?;
        let what = match &generator {
            Generator::Side { entity, path } => {
                let kind = self.profile_sketch(feature).and_then(|s| s.entity(*entity).map(|e| e.kind.clone()));
                let along = path.as_ref().map(|p| format!(" along {p}")).unwrap_or_default();
                match kind {
                    Some(EntityKind::Line { .. }) => format!("Side of line {entity}{along}"),
                    Some(EntityKind::Arc { .. }) => format!("Side of arc {entity}{along}"),
                    Some(EntityKind::Circle { .. }) => format!("Wall of circle {entity}{along}"),
                    Some(EntityKind::Ellipse { .. }) => format!("Wall of ellipse {entity}{along}"),
                    Some(EntityKind::EllipticArc { .. }) => format!("Side of partial ellipse {entity}{along}"),
                    _ => generator.to_string(),
                }
            }
            _ => generator.to_string(),
        };
        let suffix = if count > 1 { format!(" {}", ordinal + 1) } else { String::new() };
        let part = format!("{what}{suffix}");
        Some(FaceLabel { feature, generator, ordinal, text: format!("{} · {part}", f.name), part })
    }

    /// The sketch an extrusion sweeps (a sketch feature's, or its built-in shape's), or
    /// a sketch feature's own.
    fn profile_sketch(&self, id: FeatureId) -> Option<Sketch> {
        let sketch = match &self.feature(id)?.kind {
            FeatureKind::Sketch(_) => id,
            FeatureKind::Sweep(crate::SweepFeature { sketch, .. })
            | FeatureKind::Revolve(crate::RevolveFeature { sketch, .. }) => *sketch,
            FeatureKind::Extrude(e) => match &e.profile {
                ProfileSource::Sketch { feature } => *feature,
                ProfileSource::Shape { shape, .. } => return shape.sketch().ok(),
            },
            _ => return None,
        };
        self.placed_sketch(sketch).cloned()
    }
}

/// The feature an operation tag belongs to. The document tags every kernel operation
/// `F<id>.<step>`.
pub fn feature_of_tag(tag: &str) -> Option<FeatureId> {
    let rest = tag.strip_prefix('F')?;
    let (id, _) = rest.split_once('.')?;
    id.parse().ok().map(FeatureId)
}

/// `r` with the sources of the face it finds by number, when it finds that in one of `views`.
fn settled<'v>(r: &FaceRef, names: &NameMap, views: impl FnOnce() -> &'v Vec<View<'v>>) -> Option<FaceRef> {
    let of = reference::sources_by_number(r, names)?;
    let found = |view: &View| reference::resolve_faces(r, view, names).is_ok();
    views().iter().any(found).then(|| FaceRef { of, ..r.clone() })
}

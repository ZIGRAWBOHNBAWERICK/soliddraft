//! Writing a hole series into the part files it goes through.
//!
//! The part files change only here, when the user asks. Each part gets an ordinary Hole
//! feature, suppressed in every configuration but the one the assembly shows. A part that
//! another assembly uses, or that this one places elsewhere without the same hole, gets a
//! new configuration for it, so those placements keep their geometry; the user may
//! instead write into the configuration they show, or into a copy of the file.
//!
//! The series records what it wrote ([`WrittenPart`]). When the parts move, the holes it
//! would make no longer match, and writing again moves the features it made.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::PathBuf;

use serde::Serialize;
use soliddraft_document::resolve::Resolution;
use soliddraft_document::{ConfigurationId, ContentHash, DocKind, DocRef, DocumentId, FolderIndex};
use soliddraft_model::configs::Edit;
use soliddraft_model::{Command, Document as PartDocument, FaceRef, Feature, FeatureId, FeatureKind, FeatureStatus};

use super::{AssemblyCut, NewCut, WrittenPart};
use crate::document::{AssemblyDocument, EditError};
use crate::mates::{Entity, MateEntry};
use crate::occurrence::{Flags, OccurrenceIndex};
use crate::path::{ComponentId, OccurrencePath};
use crate::schema::Assembly;
use crate::source::KernelSource;

/// The row name every part has.
const DEFAULT_ROW: &str = "Default";

/// What to do with a part another assembly uses.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SharedParts {
    /// Give it a new configuration with the hole.
    #[default]
    NewConfiguration,
    /// Put the hole in the configuration it shows, which the other assembly sees.
    WriteAnyway,
    /// Put the hole in a copy of the file, which this assembly then places.
    SaveCopy,
}

/// A part file a write would change.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SharedPart {
    /// The parts of this assembly that get holes.
    pub paths: Vec<OccurrencePath>,
    /// The part file.
    pub file: PathBuf,
    /// The other assemblies that use it.
    pub used_by: Vec<PathBuf>,
}

/// What writing a series into its parts would do.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct WritePlan {
    /// The part files that get holes.
    pub parts: Vec<SharedPart>,
}

/// What writing a series did.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct PartsWrite {
    /// The files written.
    pub files: Vec<PathBuf>,
    /// What the user should know, by name.
    pub notes: Vec<String>,
}

/// A mark of a hole, which tells whether it still lies where it was written.
pub(crate) fn mark(feature: &Feature) -> String {
    // Which face and where, not how the face measured then: the hole itself changes that.
    let FeatureKind::Hole(hole) = &feature.kind else { return String::new() };
    let face = (hole.face.feature, &hole.face.generator, hole.face.ordinal);
    let made = (face, &hole.points, hole.diameter, &hole.depth, &hole.thread, &hole.tip);
    let bytes = serde_json::to_vec(&made).expect("holes always serialise");
    ContentHash::of_bytes(&bytes).short().to_owned()
}

/// One hole of a series and the part it goes to.
struct Hole {
    path: OccurrencePath,
    component: ComponentId,
    document: DocumentId,
    shown: Option<ConfigurationId>,
    feature: Feature,
}

struct Series {
    cut: AssemblyCut,
    holes: Vec<Hole>,
}

/// A part file opened to write, with what is to be saved in its place.
struct Opened {
    reference: DocRef,
    file: PathBuf,
    used_by: Vec<PathBuf>,
}

fn refuse<T>(message: impl Into<String>) -> Result<T, EditError> {
    Err(EditError::Invalid(message.into()))
}

fn failed(e: impl std::fmt::Display) -> EditError {
    EditError::Invalid(e.to_string())
}

impl AssemblyDocument {
    fn series(&mut self, id: u32) -> Result<Series, EditError> {
        self.finish_loading();
        let cut = self.assembly.cut(id).ok_or_else(|| EditError::Invalid(format!("the assembly has no cut {id}")))?;
        self.series_of(cut.clone())
    }

    fn series_of(&mut self, cut: AssemblyCut) -> Result<Series, EditError> {
        self.finish_loading();
        if !cut.is_holes() {
            return refuse("only a hole series is written into the parts");
        }
        if cut.suppressed {
            return refuse(format!("{} is left out of this configuration", cut.name));
        }
        let worlds = self.accepted_worlds().into_owned();
        let (entered, _) = self.series_holes(0, &cut, &worlds);
        if entered.is_empty() {
            return refuse(format!("{} goes through no part", cut.name));
        }
        let mut holes = Vec::new();
        for e in entered {
            // A part's file is written and the component placing it switched to what was
            // written; one inside a sub-assembly is placed by the sub-assembly's file.
            let [step] = e.path.steps() else {
                let label = self.label(e.row);
                return refuse(format!(
                    "{label} is inside a sub-assembly; keep the holes in this assembly, or make them in the sub-assembly"
                ));
            };
            let key = &self.store().get(self.table().definition(e.row)).key;
            let (document, shown) = (key.document, key.configuration.clone());
            holes.push(Hole { path: e.path.clone(), component: step.component, document, shown, feature: e.feature });
        }
        // A component is switched for every place it has, its pattern's copies included,
        // so all of them need the one hole.
        for hole in &holes {
            let table = self.table();
            let places = (1..table.len()).map(|i| OccurrenceIndex(u32::try_from(i).expect("rows fit"))).filter(|&r| {
                let flags = table.flags(r);
                let path = table.path(r);
                !flags.has(Flags::REMOVED)
                    && !flags.has(Flags::SUPPRESSED)
                    && matches!(path.steps(), [s] if s.component == hole.component)
            });
            let same = |path: &OccurrencePath| {
                holes.iter().any(|h| h.path == *path && mark(&h.feature) == mark(&hole.feature))
            };
            if !places.map(|r| table.path(r)).all(|p| same(&p)) {
                let label = self.label(table.find(&hole.path).expect("entered"));
                return refuse(format!(
                    "the copies of {label} need different holes or none; keep the holes in this assembly"
                ));
            }
        }
        Ok(Series { cut, holes })
    }

    /// The part files a series would write, and who else uses each.
    fn opened(&mut self, series: &Series) -> Result<BTreeMap<DocumentId, Opened>, EditError> {
        let Some(own) = self.path().map(PathBuf::from) else {
            return refuse("save the assembly before writing holes into its parts");
        };
        let mut out = BTreeMap::new();
        for hole in &series.holes {
            if out.contains_key(&hole.document) {
                continue;
            }
            let source = self.assembly.component(hole.component).and_then(|c| self.assembly.source(c.source));
            let reference = source.ok_or(EditError::NoComponent(hole.component))?.document.clone();
            let file = match self.resolver().resolve(&reference) {
                Resolution::Found(t) => t.path().map(PathBuf::from),
                _ => None,
            };
            let Some(file) = file else { return refuse(format!("{} cannot be found", reference.path)) };
            let identity = soliddraft_document::identify_file(&file).map_err(failed)?;
            if identity.revision != reference.pinned {
                return refuse(format!("{} changed on disk; update the assembly first", reference.path));
            }
            // Where `soliddraft doc where-used` looks: the files' folders and the folders
            // searched for referenced documents.
            let mut folders: BTreeSet<PathBuf> =
                [&own, &file].into_iter().filter_map(|p| p.parent().map(PathBuf::from)).collect();
            folders.extend(self.options.search.iter().cloned());
            let used_by = FolderIndex::scan(folders)
                .where_used(hole.document)
                .into_iter()
                .filter(|e| e.identity.kind == DocKind::Assembly && e.identity.id != self.id())
                .map(|e| e.path.clone())
                .collect();
            out.insert(hole.document, Opened { reference, file, used_by });
        }
        Ok(out)
    }

    /// What writing a series not made yet into its parts would change.
    pub fn plan_holes(&mut self, new: &NewCut) -> Result<WritePlan, EditError> {
        let cut = AssemblyCut {
            id: self.assembly.next_id,
            name: new.name.clone().unwrap_or_else(|| "Hole series".into()),
            start: new.start.clone(),
            kind: new.kind.clone(),
            parts: new.parts.clone(),
            suppressed: false,
            written: None,
        };
        let series = self.series_of(cut)?;
        self.plan_of(&series)
    }

    /// What writing series `id` into its parts would change.
    pub fn plan_holes_write(&mut self, id: u32) -> Result<WritePlan, EditError> {
        let series = self.series(id)?;
        self.plan_of(&series)
    }

    fn plan_of(&mut self, series: &Series) -> Result<WritePlan, EditError> {
        let opened = self.opened(series)?;
        let parts = opened
            .into_iter()
            .map(|(document, o)| SharedPart {
                paths: series.holes.iter().filter(|h| h.document == document).map(|h| h.path.clone()).collect(),
                file: o.file,
                used_by: o.used_by,
            })
            .collect();
        Ok(WritePlan { parts })
    }

    /// Writes series `id` into the part files, saving each, and shows them: the parts it
    /// drills then hold the holes themselves. Writing a series again moves the holes it
    /// wrote. Nothing is written when any hole cannot be made. Undo puts the assembly back
    /// as it was; the part files keep what was written.
    pub fn write_holes(&mut self, id: u32, shared: SharedParts) -> Result<PartsWrite, EditError> {
        let series = self.series(id)?;
        let opened = self.opened(&series)?;
        let source = self.options.display.clone();
        let source: &KernelSource = source
            .as_deref()
            .and_then(|d| d.kernel_source())
            .ok_or_else(|| EditError::Invalid("writing holes needs the model engine".into()))?;
        let mut done = PartsWrite::default();
        let mut saves: Vec<(PathBuf, Vec<u8>, bool)> = Vec::new();
        let mut records = Vec::new();
        let mut faces = Vec::new();
        // What each drilled component places afterwards, and every document's new revision.
        let mut placed: Vec<(ComponentId, DocRef)> = Vec::new();
        let mut revised: BTreeMap<DocumentId, ContentHash> = BTreeMap::new();
        let previous = series.cut.written.clone().unwrap_or_default();
        for (document, o) in &opened {
            // The holes this document gets: one for each different hole and shown configuration.
            let mut kinds: Vec<(Option<ConfigurationId>, String, Vec<&Hole>)> = Vec::new();
            for hole in series.holes.iter().filter(|h| h.document == *document) {
                let made = mark(&hole.feature);
                match kinds.iter_mut().find(|k| k.0 == hole.shown && k.1 == made) {
                    Some(k) => k.2.push(hole),
                    None => kinds.push((hole.shown.clone(), made, vec![hole])),
                }
            }
            let drilled: HashSet<ComponentId> =
                series.holes.iter().filter(|h| h.document == *document).map(|h| h.component).collect();
            let elsewhere = self.places_elsewhere(*document, &drilled);
            let bytes = self.revision_bytes(&o.reference).map_err(EditError::Invalid)?;
            let apart = !o.used_by.is_empty() && shared != SharedParts::WriteAnyway;
            let copies = !o.used_by.is_empty() && shared == SharedParts::SaveCopy;
            // Without copies the file is opened once and takes every hole.
            let mut original = None;
            let count = kinds.len();
            for (shown, made, holes) in kinds {
                let mut fresh = None;
                let part = if copies {
                    fresh.insert(source.exact(&bytes, None).map_err(EditError::Invalid)?)
                } else {
                    match &mut original {
                        Some(part) => part,
                        None => original.insert(source.exact(&bytes, None).map_err(EditError::Invalid)?),
                    }
                };
                let saved = part.active_configuration().cloned();
                // The hole the series wrote here before moves; the parts it was written for
                // keep its place.
                let before = previous.iter().find(|w| {
                    w.document == *document && w.configuration == shown && holes.iter().any(|h| h.path == w.path)
                });
                let before = before.filter(|w| !copies && part.feature(w.feature).is_some());
                let shown_name = row_name(part, shown.as_ref().or(saved.as_ref()));
                let new_configuration = before.is_none() && !copies && (count > 1 || elsewhere || apart);
                let target = if new_configuration {
                    let taken: HashSet<String> = part.configuration_names().into_iter().map(|(_, n)| n).collect();
                    let target = std::iter::once(series.cut.name.clone())
                        .chain((2..).map(|k| format!("{} {k}", series.cut.name)))
                        .find(|n| !taken.contains(n))
                        .expect("some name is free");
                    let edit = Edit::Duplicate { configuration: shown_name.clone(), name: target.clone() };
                    part.execute(Command::EditParameters { edit }).map_err(failed)?;
                    done.notes.push(format!("{}: new configuration {target}", o.reference.path));
                    target
                } else {
                    let activate = Command::ActivateConfiguration { name: shown_name.clone() };
                    if part.configuration_names().len() > 1 {
                        part.execute(activate).map_err(failed)?;
                    }
                    shown_name.clone()
                };
                let feature = match before {
                    Some(w) => {
                        let edit = Command::EditFeature { id: w.feature, kind: holes[0].feature.kind.clone() };
                        part.execute(edit).map_err(failed)?;
                        w.feature
                    }
                    None => {
                        let add = Command::AddFeature {
                            kind: holes[0].feature.kind.clone(),
                            name: None,
                            position: None,
                            via_assistant: false,
                        };
                        let added = part.execute(add).map_err(failed)?.created.expect("a feature was added");
                        only_in(part, added, &target)?;
                        added
                    }
                };
                if !matches!(part.status(feature), Some(FeatureStatus::Ok)) {
                    return refuse(format!("the hole could not be made in {}", o.reference.path));
                }
                let configuration = part.active_configuration().cloned();
                // Leave the file showing what it showed.
                let back = row_name(part, saved.as_ref());
                if part.configuration_names().len() > 1 {
                    part.execute(Command::ActivateConfiguration { name: back }).map_err(failed)?;
                }
                let placed_configuration = (configuration != saved || shown.is_some())
                    .then(|| configuration.clone().unwrap_or_else(|| ConfigurationId(DEFAULT_ROW.into())));
                let mut reference = o.reference.clone();
                reference.configuration = placed_configuration;
                if copies {
                    part.new_identity();
                    let copy = self.copy_path(&o.file, &saves);
                    let name = copy.file_name().and_then(|n| n.to_str()).unwrap_or_default();
                    reference.path = match reference.path.rsplit_once('/') {
                        Some((folder, _)) => format!("{folder}/{name}"),
                        None => name.to_owned(),
                    };
                    reference.id = Some(part.id());
                    let bytes = part.to_bytes().map_err(failed)?;
                    reference.pinned =
                        soliddraft_document::identify(std::io::Cursor::new(&bytes)).map_err(failed)?.revision;
                    saves.push((copy, bytes, true));
                }
                let written_document = reference.id.expect("sources are bound");
                for hole in holes {
                    faces.push((hole.path.clone(), hole.feature.id, feature));
                    placed.push((hole.component, reference.clone()));
                    records.push(WrittenPart {
                        path: hole.path.clone(),
                        document: written_document,
                        configuration: reference.configuration.clone(),
                        feature,
                        made: made.clone(),
                    });
                }
            }
            if let Some(part) = original {
                let bytes = part.to_bytes().map_err(failed)?;
                let revision = soliddraft_document::identify(std::io::Cursor::new(&bytes)).map_err(failed)?.revision;
                revised.insert(*document, revision);
                saves.push((o.file.clone(), bytes, false));
            }
        }
        for (path, bytes, new) in saves {
            let wrote = if new {
                soliddraft_document::save_new(&path, &bytes)
            } else {
                soliddraft_document::save_atomic(&path, &bytes)
            };
            wrote.map_err(|e| EditError::Invalid(format!("cannot write {}: {e}", path.display())))?;
            done.files.push(path);
        }
        self.place_written(id, placed, &revised, records, &faces)?;
        Ok(done)
    }

    /// Whether this assembly places `document` anywhere the series does not drill.
    fn places_elsewhere(&self, document: DocumentId, drilled: &HashSet<ComponentId>) -> bool {
        let of = |source| self.assembly.source(source).is_some_and(|s| s.document.id == Some(document));
        self.assembly.components.iter().any(|c| of(c.source) && !drilled.contains(&c.id))
    }

    /// A name for a copy of `file` that nothing has yet.
    fn copy_path(&self, file: &std::path::Path, taken: &[(PathBuf, Vec<u8>, bool)]) -> PathBuf {
        let stem = file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let extension = file.extension().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        std::iter::once(format!("{stem} (holes).{extension}"))
            .chain((2..).map(|k| format!("{stem} (holes {k}).{extension}")))
            .map(|name| file.with_file_name(name))
            .find(|p| !p.exists() && taken.iter().all(|(t, _, _)| t != p))
            .expect("some name is free")
    }

    /// Makes the assembly place what was just written, as one undo step.
    fn place_written(
        &mut self,
        id: u32,
        placed: Vec<(ComponentId, DocRef)>,
        revised: &BTreeMap<DocumentId, ContentHash>,
        records: Vec<WrittenPart>,
        faces: &[Renamed],
    ) -> Result<(), EditError> {
        let mut truth = self.assembly.clone();
        // Other placements of a written file move to its new revision, their shapes the same.
        for source in &mut truth.sources {
            if let Some(revision) = source.document.id.and_then(|id| revised.get(&id)) {
                source.document.pinned = revision.clone();
            }
        }
        for (component, mut reference) in placed {
            if let Some(revision) = reference.id.and_then(|id| revised.get(&id)) {
                reference.pinned = revision.clone();
            }
            let source = truth.add_source(reference);
            truth.component_mut(component).ok_or(EditError::NoComponent(component))?.source = source;
        }
        let used: HashSet<_> = truth.components.iter().map(|c| c.source).collect();
        truth.sources.retain(|s| used.contains(&s.id));
        let cut = truth.cuts.iter_mut().find(|c| c.id == id).expect("read above");
        cut.written = Some(records);
        retarget(&mut truth, faces);
        self.reshow("Holes into parts", truth)?;
        Ok(())
    }
}

/// A part's occurrence, the feature a series gave its faces there and the feature of the
/// hole now written into its file.
type Renamed = (OccurrencePath, FeatureId, FeatureId);

/// Points the mates on the faces a series made at those the written holes made: the same
/// faces of the same hole, under the part's own feature.
fn retarget(truth: &mut Assembly, renamed: &[Renamed]) {
    for entry in &mut truth.mates {
        let MateEntry::Known(mate) = entry else { continue };
        for end in mate.faces_mut() {
            let faces: Vec<&mut FaceRef> = match &mut end.entity {
                Entity::Face(face) => vec![face],
                // An edge's piece is told apart by the faces at its ends.
                Entity::Edge(edge) => {
                    let ends = edge.piece.iter_mut().flat_map(|piece| piece.ends.iter_mut());
                    edge.faces.iter_mut().chain(ends).collect()
                }
                Entity::Vertex(vertex) => vertex.faces.iter_mut().collect(),
                Entity::Plane(_) => continue,
            };
            for face in faces {
                let found = renamed.iter().find(|(path, old, _)| *path == end.path && *old == face.feature);
                if let Some((.., new)) = found {
                    face.feature = *new;
                }
            }
        }
    }
}

/// The name of a part's configuration `id`; Default's for none.
fn row_name(part: &PartDocument, id: Option<&ConfigurationId>) -> String {
    let names = part.configuration_names().into_iter();
    let found = names.into_iter().find(|(c, _)| Some(c) == id);
    found.map_or_else(|| DEFAULT_ROW.into(), |(_, name)| name)
}

/// Keeps a new feature out of every configuration of the part but `target`.
fn only_in(part: &mut PartDocument, feature: FeatureId, target: &str) -> Result<(), EditError> {
    let names: Vec<String> = part.configuration_names().into_iter().map(|(_, name)| name).collect();
    if names.len() < 2 {
        return Ok(());
    }
    // Default last: the others inherit from it until they say otherwise.
    for name in names.iter().filter(|n| *n != DEFAULT_ROW).chain(names.iter().filter(|n| *n == DEFAULT_ROW)) {
        let edit = Edit::Suppress { configuration: name.clone(), feature, suppressed: Some(name != target) };
        part.execute(Command::EditParameters { edit }).map_err(failed)?;
    }
    Ok(())
}

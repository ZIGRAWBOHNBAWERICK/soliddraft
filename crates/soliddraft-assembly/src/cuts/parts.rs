//! Writing hole series into the part files they go through.
//!
//! The part files change only here, when the user asks. Each hole is an ordinary Hole
//! feature, and which holes a component shows is a matter of which configuration of its part
//! it shows. So everything a written series can do (being written, moved, suppressed, taken
//! off a part or back into the assembly, and all of it differently in each configuration of
//! the assembly) is one question: which holes should each component show in each
//! configuration of the assembly, and which configurations of the part files hold those?
//! [`AssemblyDocument::reconcile`] works that out for every written series together and makes
//! the files and the assembly agree, in one undo step.
//!
//! Each hole's record ([`WrittenPart`]) keeps the configuration the component showed before,
//! which is what it shows again without the hole. A configuration that another assembly shows
//! is not changed unless the user says so, so parts shared with it keep their geometry.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::document::ChainError;
use crate::subassembly::tree::Tree;
use serde::Serialize;
use soliddraft_document::resolve::Resolution;
use soliddraft_document::{ConfigurationId, ContentHash, DocKind, DocRef, DocumentId, FolderIndex};
use soliddraft_model::configs::Edit;
use soliddraft_model::{
    Command, Document as PartDocument, FaceRef, Feature, FeatureId, FeatureKind, FeatureStatus, HoleFeature,
};

use super::files::{FileChange, save_all, take_back};
use super::shape::{drilled, feature_id, takes};
use super::{NewCut, WrittenPart};
use crate::configuration::Shows;
use crate::document::{AssemblyDocument, EditError};
use crate::file::AssemblyPackage;
use crate::mates::{Entity, MateEntry};
use crate::occurrence::{Flags, OccurrenceIndex};
use crate::part_ops::Recheck;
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
    /// An outside assembly reaches it through a sub-assembly of this one, so the holes go in
    /// a copy unless written anyway.
    pub held: bool,
}

/// What writing a series into its parts would do.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct WritePlan {
    /// The part files that get holes.
    pub parts: Vec<SharedPart>,
}

/// What an edit of a written series did to the part files.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct PartsWrite {
    /// The files written.
    pub files: Vec<PathBuf>,
    /// What the user should know, by name.
    pub notes: Vec<String>,
}

/// A mark of a hole, which tells whether it still lies where it was written: the face it
/// starts on and where, not how the face measured then, which the hole itself changes.
pub(crate) fn mark(group: &[Feature]) -> String {
    let FeatureKind::Hole(hole) = &group[0].kind else { return String::new() };
    // The number of a copied face counts the others, so the faces it came from tell it.
    if hole.face.of.is_empty() { by_number(hole) } else { hash(hole, &hole.face.of) }
}

/// Whether `made` is the mark of this hole. One from an earlier build has the face by its number.
pub(crate) fn is_marked(made: &str, group: &[Feature]) -> bool {
    made == mark(group) || matches!(&group[0].kind, FeatureKind::Hole(hole) if made == by_number(hole))
}

fn by_number(hole: &HoleFeature) -> String {
    hash(hole, &hole.face.ordinal)
}

fn hash(hole: &HoleFeature, face: &impl Serialize) -> String {
    let face = (hole.face.feature, &hole.face.generator, face);
    let made = (face, &hole.points, hole.diameter, &hole.depth, &hole.thread, &hole.tip);
    let bytes = serde_json::to_vec(&made).expect("holes always serialise");
    ContentHash::of_bytes(&bytes).short().to_owned()
}

/// A hole a component needs: the series and the hole's mark.
type Need = (u32, String);

/// The assembly a part occurrence is placed by: the root or a sub-assembly file.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Owner {
    Root,
    Subassembly { document: DocumentId, revision: ContentHash, configuration: Option<ConfigurationId> },
}

impl Owner {
    fn is_root(&self) -> bool {
        matches!(self, Owner::Root)
    }
}

/// A component of one owner assembly.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct PlaceKey {
    owner: Owner,
    component: ComponentId,
}

/// Where a part occurrence sits: the assembly that places it, the component there, and the
/// part document its source names.
struct HomeInfo {
    owner: Owner,
    component: ComponentId,
    owner_path: OccurrencePath,
    reference: DocRef,
    document: DocumentId,
    shown: Option<ConfigurationId>,
}

type OwnerShow = (ComponentId, Option<u32>, Option<ConfigurationId>);
type OwnerShows = BTreeMap<Owner, Vec<OwnerShow>>;

/// What one component shows and needs in one configuration of the assembly.
struct Stand {
    owner: Owner,
    component: ComponentId,
    /// The occurrence path of the assembly that places it: root for the root.
    owner_path: OccurrencePath,
    reference: DocRef,
    document: DocumentId,
    /// The configuration of the assembly; `None` for the active one.
    state: Option<u32>,
    shown: Option<ConfigurationId>,
    /// Where it is placed there, its pattern's copies included.
    places: Vec<OccurrencePath>,
    needs: BTreeSet<Need>,
}

/// The holes wanted in every configuration of the assembly.
#[derive(Default)]
struct Wants {
    stands: Vec<Stand>,
    /// The components suppressed in a configuration, which may show anything there.
    resting: Vec<(ComponentId, Option<u32>)>,
    /// Each hole in a part, from each face it may start on.
    groups: BTreeMap<(DocumentId, Need), Vec<Feature>>,
    /// The series active in some configuration.
    active: HashSet<u32>,
    /// What the user should know of the configurations.
    notes: Vec<String>,
}

/// A part file opened to write.
struct Opened {
    reference: DocRef,
    file: PathBuf,
    bytes: Vec<u8>,
    used_by: Vec<PathBuf>,
    /// An outside assembly reaches the file through a sub-assembly of this one.
    held: bool,
}

/// What became of one part file.
struct Laid {
    /// The document placed now: the file itself, or a copy of it for the parts drilled.
    reference: DocRef,
    /// Its file on disk, after any copy the write made.
    file: PathBuf,
    /// Whether the written holes went into a copy of the part file.
    copied: bool,
    /// The root components that place it.
    placing: BTreeSet<ComponentId>,
    change: Option<FileChange>,
    /// What each component shows in each configuration of the assembly.
    shows: Vec<(Owner, ComponentId, Option<u32>, Option<ConfigurationId>)>,
    records: Vec<(u32, WrittenPart)>,
    /// The features whose faces are other features' now, by part.
    renamed: Vec<Renamed>,
    notes: Vec<String>,
}

fn refuse<T>(message: impl Into<String>) -> Result<T, EditError> {
    Err(EditError::Invalid(message.into()))
}

fn failed(e: impl std::fmt::Display) -> EditError {
    EditError::Invalid(e.to_string())
}

fn edit(part: &mut PartDocument, edit: Edit) -> Result<(), EditError> {
    part.execute(Command::EditParameters { edit }).map(drop).map_err(failed)
}

fn chain_error(error: ChainError) -> EditError {
    match error {
        ChainError::Invalid(message) => EditError::Invalid(message),
        ChainError::Missing(path) => EditError::Invalid(format!("{path} cannot be found")),
        ChainError::Stale(file) => EditError::Invalid(format!("{} changed; update the assembly first", file.display())),
        ChainError::NotAssembly(path) => EditError::Invalid(format!("{path} is not a sub-assembly")),
    }
}

/// The assembly that places the part at `path`, the component there and its part source.
fn home_from_path(doc: &AssemblyDocument, path: &OccurrencePath) -> Result<HomeInfo, EditError> {
    let steps = path.steps();
    let last = steps.last().ok_or_else(|| refuse::<()>("a part has an occurrence path").unwrap_err())?;
    let component = last.component;
    let owner_path = OccurrencePath(steps[..steps.len() - 1].to_vec());
    if owner_path.is_root() {
        let placed = doc.assembly().component(component).ok_or(EditError::NoComponent(component))?;
        let source = doc
            .assembly()
            .source(placed.source)
            .ok_or_else(|| refuse::<()>("the component has no source").unwrap_err())?;
        let reference = source.document.clone();
        let document = reference.id.ok_or_else(|| refuse::<()>("the part has no document").unwrap_err())?;
        if reference.kind != DocKind::Part {
            return refuse(format!("{path} is a sub-assembly, not a part"));
        }
        Ok(HomeInfo {
            owner: Owner::Root,
            component,
            owner_path,
            shown: reference.configuration.clone(),
            reference,
            document,
        })
    } else {
        let row = doc
            .table()
            .find(&owner_path)
            .ok_or_else(|| refuse::<()>(format!("no occurrence {owner_path}")).unwrap_err())?;
        let definition = doc.store().get(doc.table().definition(row));
        if definition.kind != DocKind::Assembly {
            return refuse(format!("{path} is not inside a sub-assembly"));
        }
        let truth = definition
            .assembly
            .as_ref()
            .ok_or_else(|| refuse::<()>(format!("the sub-assembly {owner_path} is not read")).unwrap_err())?;
        let placed = truth.component(component).ok_or(EditError::NoComponent(component))?;
        let source =
            truth.source(placed.source).ok_or_else(|| refuse::<()>("the component has no source").unwrap_err())?;
        let reference = source.document.clone();
        let document = reference.id.ok_or_else(|| refuse::<()>("the part has no document").unwrap_err())?;
        if reference.kind != DocKind::Part {
            return refuse(format!("{path} is inside a sub-assembly and is not a part"));
        }
        Ok(HomeInfo {
            owner: Owner::Subassembly {
                document: definition.key.document,
                revision: definition.key.revision.clone(),
                configuration: definition.key.configuration.clone(),
            },
            component,
            owner_path,
            shown: reference.configuration.clone(),
            reference,
            document,
        })
    }
}

/// Every live part occurrence of `doc`, by the owner assembly and component it shows.
fn live_part_homes(doc: &AssemblyDocument) -> BTreeMap<PlaceKey, Vec<OccurrencePath>> {
    let table = doc.table();
    let mut out: BTreeMap<PlaceKey, Vec<OccurrencePath>> = BTreeMap::new();
    for index in 1..table.len() as u32 {
        let row = OccurrenceIndex(index);
        let flags = table.flags(row);
        if flags.has(Flags::REMOVED) || flags.has(Flags::SUPPRESSED) {
            continue;
        }
        let definition = table.definition(row);
        if doc.store().get(definition).kind != DocKind::Part {
            continue;
        }
        let path = table.path(row);
        let Ok(home) = home_from_path(doc, &path) else { continue };
        out.entry(PlaceKey { owner: home.owner, component: home.component }).or_default().push(path);
    }
    out
}

/// The component a written part occurrence's path names.
fn written_component(path: &OccurrencePath) -> ComponentId {
    path.steps().last().map_or(ComponentId(0), |step| step.component)
}

impl AssemblyDocument {
    /// The file of the sub-assembly a root occurrence path points at, or the root's own
    /// file for the root.
    fn holder_file(&self, truth: &Assembly, owner: &Owner, owner_path: &OccurrencePath) -> Result<PathBuf, EditError> {
        if owner.is_root() {
            return self
                .path()
                .map(PathBuf::from)
                .ok_or_else(|| EditError::Invalid("save the assembly before writing holes into its parts".into()));
        }
        let links = self.subassembly_chain(truth, owner_path).map_err(chain_error)?;
        links
            .last()
            .map(|link| link.file.clone())
            .ok_or_else(|| EditError::Invalid("the sub-assembly file cannot be found".into()))
    }

    /// The part files that writing `new`'s holes into its parts would change.
    pub fn plan_holes(&mut self, new: &NewCut) -> Result<WritePlan, EditError> {
        self.finish_loading();
        if self.path().is_none() {
            return refuse("save the assembly before writing holes into its parts");
        }
        let truth = self.assembly().clone();
        let tree = self.subassembly_tree(&truth);
        let held = self.held_elsewhere(&tree);
        let mut plan: BTreeMap<DocumentId, SharedPart> = BTreeMap::new();
        for path in &new.parts {
            let home = home_from_path(self, path)?;
            let holder = self.holder_file(&truth, &home.owner, &home.owner_path)?;
            if let Some(part) = plan.get_mut(&home.document) {
                part.paths.push(path.clone());
                continue;
            }
            let (file, used_by, through) = self.file_and_users_at(&home.reference, &holder, (&tree, &held))?;
            plan.insert(home.document, SharedPart { paths: vec![path.clone()], file, used_by, held: through });
        }
        Ok(WritePlan { parts: plan.into_values().collect() })
    }

    /// The part files that writing series `id` into its parts would change.
    pub fn plan_holes_write(&mut self, id: u32) -> Result<WritePlan, EditError> {
        let cut = self.assembly.cut(id).ok_or_else(|| super::no_cut(id))?.clone();
        self.plan_holes(&NewCut { name: Some(cut.name), start: cut.start, kind: cut.kind, parts: cut.parts })
    }

    /// Where a part's file is, and the other assemblies that use it: those where
    /// `soliddraft doc where-used` looks, the files' folders and the folders searched for
    /// referenced documents. `holder` is the assembly file that holds the reference. This
    /// assembly and the sub-assemblies of its `tree` are no other use of the part, but a
    /// sub-assembly that an outside one holds (`held`) is, and so are those that hold it.
    fn file_and_users_at(
        &self,
        reference: &DocRef,
        holder: &Path,
        (tree, held): (&Tree, &[Vec<PathBuf>]),
    ) -> Result<(PathBuf, Vec<PathBuf>, bool), EditError> {
        let Some(own) = self.path().map(PathBuf::from) else {
            return refuse("save the assembly before writing holes into its parts");
        };
        let file = match self.resolver_at(Some(holder)).resolve(reference) {
            Resolution::Found(t) => t.path().map(PathBuf::from),
            _ => None,
        };
        let Some(file) = file else { return refuse(format!("{} cannot be found", reference.path)) };
        let mut folders: BTreeSet<PathBuf> =
            [&own, &file, holder].into_iter().filter_map(|p| p.parent().map(PathBuf::from)).collect();
        folders.extend(self.options.search.iter().cloned());
        let Some(id) = reference.id else { return Ok((file, Vec::new(), false)) };
        let alone = tree.files.iter().zip(held).filter(|(_, users)| users.is_empty());
        let own_files: BTreeSet<DocumentId> = alone.map(|(file, _)| file.id).chain([self.id()]).collect();
        let mut used_by: BTreeSet<PathBuf> = FolderIndex::scan(folders)
            .where_used(id)
            .into_iter()
            .filter(|e| e.identity.kind == DocKind::Assembly && !own_files.contains(&e.identity.id))
            .map(|e| e.path.clone())
            .collect();
        // Those that hold a sub-assembly of this one use the part through it.
        let through: Vec<PathBuf> = used_by.iter().filter_map(|p| tree.at(p)).flat_map(|i| held[i].clone()).collect();
        let held = !through.is_empty();
        used_by.extend(through);
        Ok((file, used_by.into_iter().collect(), held))
    }

    fn open_to_write_at(
        &self,
        reference: &DocRef,
        holder: &Path,
        elsewhere: (&Tree, &[Vec<PathBuf>]),
    ) -> Result<Opened, EditError> {
        let (file, used_by, held) = self.file_and_users_at(reference, holder, elsewhere)?;
        // The part tab's own save would take the holes out again.
        if self.options.open.iter().any(|d| Some(d.id) == reference.id) {
            let name = file.file_name().unwrap_or_default().to_string_lossy();
            return refuse(format!("{name} is open in the part tab; close it there first"));
        }
        let identity = soliddraft_document::identify_file(&file).map_err(failed)?;
        if identity.revision != reference.pinned {
            return refuse(format!("{} changed on disk; update the assembly first", reference.path));
        }
        let bytes = std::fs::read(&file).map_err(failed)?;
        Ok(Opened { reference: reference.clone(), file, bytes, used_by, held })
    }

    /// Makes the part files hold the holes the written series of `truth` ask for in every
    /// configuration of the assembly, and `truth` show them, as the undo step `label`. All of
    /// it happens or none: a refusal, or a file that cannot be saved, leaves every file and
    /// the assembly as they were.
    pub(crate) fn reconcile(
        &mut self,
        label: &str,
        mut truth: Assembly,
        shared: SharedParts,
    ) -> Result<PartsWrite, EditError> {
        let wants = self.wants(&truth)?;
        let drills = |id: u32| wants.stands.iter().any(|s| s.needs.iter().any(|(cut, _)| *cut == id));
        let nowhere = |c: &&super::AssemblyCut| c.written.as_ref().is_some_and(Vec::is_empty) && !drills(c.id);
        if let Some(cut) = truth.cuts.iter().find(|c| nowhere(c) && wants.active.contains(&c.id)) {
            return refuse(format!("{} goes through no part", cut.name));
        }
        // What was written before, for the series that are still there.
        let previous: Vec<(u32, WrittenPart)> = self
            .assembly
            .cuts
            .iter()
            .filter(|c| truth.cut(c.id).is_some())
            .flat_map(|c| c.written.iter().flatten().map(|w| (c.id, w.clone())))
            .filter(|(_, w)| {
                let placed = wants.stands.iter().any(|s| s.document == w.document && s.places.contains(&w.path));
                let under_suppressed = w
                    .path
                    .steps()
                    .first()
                    .and_then(|step| truth.component(step.component))
                    .is_some_and(|component| component.suppressed);
                placed
                    || under_suppressed
                    || self
                        .resting_documents(&truth, &wants)
                        .iter()
                        .any(|(c, d)| *d == w.document && written_component(&w.path) == *c)
            })
            .collect();
        let mut documents: BTreeSet<DocumentId> = previous.iter().map(|(_, w)| w.document).collect();
        documents.extend(wants.stands.iter().filter(|s| !s.needs.is_empty()).map(|s| s.document));
        let source = self.options.display.clone();
        let source: &KernelSource = source
            .as_deref()
            .and_then(|d| d.kernel_source())
            .ok_or_else(|| EditError::Invalid("writing holes needs the model engine".into()))?;
        let tree = self.subassembly_tree(&truth);
        let held = self.held_elsewhere(&tree);
        let mut laid = Vec::new();
        let mut taken = Vec::new();
        for document in documents {
            let Some(stand) = wants.stands.iter().find(|s| s.document == document) else { continue };
            let holder = self.holder_file(&truth, &stand.owner, &stand.owner_path)?;
            let opened = self.open_to_write_at(&stand.reference, &holder, (&tree, &held))?;
            let one = self.lay(&truth, &wants, &previous, opened, shared, source, &mut taken)?;
            laid.push((document, one));
        }
        for cut in truth.cuts.iter_mut().filter(|c| c.written.is_some()) {
            let records = laid.iter().flat_map(|(_, l)| &l.records).filter(|(id, _)| *id == cut.id);
            let mut records: Vec<WrittenPart> = records.map(|(_, w)| w.clone()).collect();
            records.sort_by(|a, b| (&a.path, &a.configuration).cmp(&(&b.path, &b.configuration)));
            cut.written = Some(records);
        }
        let mut done = PartsWrite { notes: wants.notes.clone(), ..Default::default() };
        let mut changes = Vec::new();
        let mut renamed = Vec::new();
        let mut laid_refs: BTreeMap<DocumentId, (DocRef, PathBuf)> = BTreeMap::new();
        // The parts written where they are, which everything that places them follows.
        let mut rewritten: BTreeMap<DocumentId, ContentHash> = BTreeMap::new();
        let mut nested_shows: OwnerShows = BTreeMap::new();
        for (original, one) in laid {
            if let Some(id) = one.reference.id.filter(|_| !one.copied) {
                rewritten.insert(id, one.reference.pinned.clone());
            }
            laid_refs.insert(original, (one.reference.clone(), one.file.clone()));
            for (owner, component, state, configuration) in &one.shows {
                if !owner.is_root() {
                    nested_shows.entry(owner.clone()).or_default().push((*component, *state, configuration.clone()));
                }
            }
            place(&mut truth, &one)?;
            done.notes.extend(one.notes);
            renamed.extend(one.renamed);
            if let Some(change) = one.change {
                if let Some(revisions) = &self.options.revisions {
                    for bytes in [&change.before, &change.after].into_iter().flatten() {
                        revisions.record(change.document, &revision(bytes)?, bytes);
                    }
                }
                done.files.push(change.path.clone());
                changes.push(change);
            }
        }
        truth.prune_sources();
        retarget(&mut truth, &renamed);
        // A sub-assembly an outside one holds keeps what it shows, unless the user writes anyway.
        let keep = match shared {
            SharedParts::WriteAnyway => BTreeSet::new(),
            _ => (0..held.len()).filter(|&i| !held[i].is_empty()).collect(),
        };
        let followed = self.follow(&tree, &mut truth, &rewritten, Vec::new(), &keep, |index, now| {
            let file = &tree.files[index];
            for (owner, shows) in &nested_shows {
                let Owner::Subassembly { document, configuration, .. } = owner else { continue };
                if *document == file.id {
                    show_in(now, &file.file, configuration.as_ref(), shows, &laid_refs)?;
                }
            }
            Ok(())
        })?;
        done.files.extend(followed.changes.iter().map(|c| c.path.clone()));
        let name = |p: &PathBuf| p.file_name().unwrap_or_default().to_string_lossy().into_owned();
        done.notes.extend(followed.copies.iter().map(|(index, copy)| {
            let users: Vec<String> = held[*index].iter().map(name).collect();
            let file = name(&tree.files[*index].file);
            format!(
                "{file} is also used by {}, so it is left as it is and this assembly places {}",
                users.join(", "),
                name(copy)
            )
        }));
        changes.extend(followed.changes);
        let packages = followed.packages;
        truth.normalize();
        save_all(&changes)?;
        if let Err(refusal) = self.reshow_with_packages(label, truth, changes.clone(), packages) {
            take_back(&changes);
            return Err(refusal);
        }
        Ok(done)
    }

    /// The suppressed components with the documents they place.
    fn resting_documents(&self, truth: &Assembly, wants: &Wants) -> Vec<(ComponentId, DocumentId)> {
        let document = |c: ComponentId| truth.source(truth.component(c)?.source)?.document.id;
        wants.resting.iter().filter_map(|(c, _)| Some((*c, document(*c)?))).collect()
    }

    /// Which holes each component of `truth` needs in each configuration of the assembly, as
    /// the parts are there.
    fn wants(&mut self, truth: &Assembly) -> Result<Wants, EditError> {
        let others = truth.configurations.iter().filter(|c| !c.is_active()).map(|c| Some(c.id));
        let states: Vec<Option<u32>> = std::iter::once(None).chain(others).collect();
        let mut wants = Wants::default();
        for state in states {
            let mut doc = match state {
                None => {
                    // Only shapes and places are asked about, and a mate may name a face not made yet.
                    let mut there = truth.clone();
                    there.mates.clear();
                    there.unresolved_mates.clear();
                    there.timeline = Default::default();
                    there.normalize();
                    self.read_candidate(there)?
                }
                Some(id) => self.in_configuration(truth, id, &mut wants.notes)?,
            };
            doc.finish_loading();
            wants.active.extend(doc.assembly().cuts.iter().filter(|c| !c.suppressed).map(|c| c.id));
            let live = live_part_homes(&doc);
            let mut needs: BTreeMap<PlaceKey, BTreeSet<Need>> = BTreeMap::new();
            for wanted in &doc.cuts_wanted {
                let home = home_from_path(&doc, &wanted.path)?;
                let key = PlaceKey { owner: home.owner, component: home.component };
                let need = (wanted.cut, mark(&wanted.group));
                // A component is switched for every place it has, its pattern's copies
                // included, so all of them need the one hole.
                let same = |path: &OccurrencePath| {
                    doc.cuts_wanted.iter().any(|w| w.path == *path && (w.cut, mark(&w.group)) == need)
                };
                if let Some(places) = live.get(&key)
                    && !places.is_empty()
                    && !places.iter().all(same)
                {
                    let label = doc.listed_names([&wanted.path]).remove(0);
                    return refuse(format!(
                        "the copies of {label} need different holes or none; keep the holes in this assembly"
                    ));
                }
                needs.entry(key).or_default().insert(need.clone());
                wants.groups.entry((home.document, need)).or_insert_with(|| wanted.group.clone());
            }
            for c in &doc.assembly().components {
                let Some(placed) = doc.assembly().source(c.source).map(|s| &s.document) else { continue };
                let Some(_) = placed.id.filter(|_| placed.kind == DocKind::Part) else { continue };
                if doc.live_places(c.id).is_empty() {
                    wants.resting.push((c.id, state));
                }
            }
            for (key, places) in live {
                let Some(first) = places.first() else { continue };
                let Ok(home) = home_from_path(&doc, first) else { continue };
                let needs = needs.remove(&key).unwrap_or_default();
                wants.stands.push(Stand {
                    owner: key.owner,
                    component: key.component,
                    owner_path: home.owner_path,
                    reference: home.reference,
                    document: home.document,
                    state,
                    shown: home.shown,
                    places,
                    needs,
                });
            }
        }
        Ok(wants)
    }

    /// This assembly with `truth` as its own in configuration `id`, as activating that would show
    /// it: what the configuration was when it was last left says where its parts were then.
    fn in_configuration(
        &self,
        truth: &Assembly,
        id: u32,
        notes: &mut Vec<String>,
    ) -> Result<AssemblyDocument, EditError> {
        let name = truth.configurations.iter().find(|c| c.id == id).map(|c| c.name.clone()).unwrap_or_default();
        let mut there = truth.clone();
        // A mate may name a face not made yet: matched to what is there, it waits.
        let mates = std::mem::take(&mut there.mates);
        let unresolved = std::mem::take(&mut there.unresolved_mates);
        there.timeline = Default::default();
        there.normalize();
        let mut doc = self.read_candidate(there)?;
        doc.assembly.mates = mates;
        doc.assembly.unresolved_mates = unresolved;
        doc.proofs = self.proofs.clone();
        doc.match_mates(Recheck::Unsuppressed);
        match doc.activate_configuration(id) {
            Ok(done) if done.unread.is_empty() => {}
            Ok(done) => notes.push(format!(
                "{} cannot be read, so in {name} what is mated to it or follows it is taken to be where it last was",
                done.unread.join(", ")
            )),
            Err(why) => {
                return refuse(format!(
                    "where the holes go in configuration {name} is not known, because it cannot be shown: {why}. Fix or \
                     delete that configuration, or keep the holes in this assembly"
                ));
            }
        }
        Ok(doc)
    }

    /// Where a root component is placed, its pattern's copies included, without what is
    /// suppressed.
    fn live_places(&self, component: ComponentId) -> Vec<OccurrencePath> {
        let table = self.table();
        let live = |row: &OccurrenceIndex| {
            let flags = table.flags(*row);
            table.step(*row).component == component && !flags.has(Flags::REMOVED) && !flags.has(Flags::SUPPRESSED)
        };
        table.children(OccurrenceIndex::ROOT).filter(live).map(|row| table.path(row)).collect()
    }

    /// Lays the holes wanted in one part file out over its configurations.
    #[allow(clippy::too_many_arguments, reason = "each is one input of the file made")]
    fn lay(
        &self,
        truth: &Assembly,
        wants: &Wants,
        previous: &[(u32, WrittenPart)],
        opened: Opened,
        shared: SharedParts,
        source: &KernelSource,
        taken: &mut Vec<PathBuf>,
    ) -> Result<Laid, EditError> {
        let document = opened.reference.id.expect("sources are bound");
        let previous: Vec<&(u32, WrittenPart)> = previous.iter().filter(|(_, w)| w.document == document).collect();
        let drilled: BTreeSet<PlaceKey> = wants
            .stands
            .iter()
            .filter(|s| s.document == document && !s.needs.is_empty())
            .map(|s| PlaceKey { owner: s.owner.clone(), component: s.component })
            .collect();
        // A part another assembly reaches through a sub-assembly is copied with it: a new
        // configuration would leave that assembly to rebuild the sub-assembly.
        let apart = shared == SharedParts::SaveCopy || (shared != SharedParts::WriteAnyway && opened.held);
        let copies = apart && !opened.used_by.is_empty() && !drilled.is_empty();
        let part = source.exact(&opened.bytes, None).map_err(EditError::Invalid)?;
        let mut file = Layout::read(part, &previous, &opened.file);
        if shared == SharedParts::NewConfiguration && !opened.used_by.is_empty() && !copies {
            file.freeze(document, &opened.used_by);
        }
        let stands: Vec<&Stand> = wants
            .stands
            .iter()
            .filter(|s| {
                s.document == document
                    && (!copies || drilled.contains(&PlaceKey { owner: s.owner.clone(), component: s.component }))
            })
            .collect();

        // The features first: each hole wanted is one that is there, one that moves, or new.
        let component = |w: &WrittenPart| written_component(&w.path);
        let mut needs: BTreeMap<&Need, (ConfigurationId, BTreeSet<ComponentId>)> = BTreeMap::new();
        for stand in &stands {
            for need in &stand.needs {
                let base = file.base_of(&stand.shown);
                needs.entry(need).or_insert_with(|| (base, BTreeSet::new())).1.insert(stand.component);
            }
        }
        let mut made: BTreeMap<&Need, Vec<FeatureId>> = BTreeMap::new();
        let mut claimed: BTreeSet<FeatureId> = BTreeSet::new();
        for need in needs.keys() {
            let there = previous.iter().find(|(cut, w)| {
                (cut, &w.made) == (&need.0, &need.1) && w.features.iter().all(|f| file.part.feature(*f).is_some())
            });
            if let Some((_, w)) = there {
                made.insert(need, w.features.clone());
                claimed.extend(&w.features);
            }
        }
        for (need, (base, components)) in &needs {
            if made.contains_key(need) {
                continue;
            }
            let moves = previous.iter().find(|(cut, w)| {
                *cut == need.0
                    && components.contains(&component(w))
                    && w.features.iter().all(|f| !claimed.contains(f) && !file.is_frozen(*f))
            });
            let reuse = moves.map(|(_, w)| w.features.clone()).unwrap_or_default();
            let features = file.drill(base, &wants.groups[&(document, (*need).clone())], reuse)?;
            claimed.extend(&features);
            made.insert(need, features);
        }
        // A series suppressed everywhere, or on a part that is, keeps its features for when it
        // comes back; what no series asks for any more goes.
        let mut kept: Vec<(u32, WrittenPart)> = Vec::new();
        for (cut, w) in previous.iter().copied() {
            let written = truth.cut(*cut).is_some_and(|c| c.written.is_some() && c.parts.contains(&w.path));
            let asked = wants.active.contains(cut) && stands.iter().any(|s| s.places.contains(&w.path));
            if written && !asked && w.features.iter().all(|f| !claimed.contains(f)) {
                kept.push((*cut, w.clone()));
            }
        }
        let resting: BTreeSet<FeatureId> = kept.iter().flat_map(|(_, w)| w.features.iter().copied()).collect();
        file.drop_features(|f| !claimed.contains(&f) && !resting.contains(&f));
        file.resting = resting;

        // Then the configurations: one for each set of holes some component shows.
        let stays = |c: ComponentId| {
            let own = previous.iter().filter(move |(_, w)| component(w) == c);
            own.flat_map(|(_, w)| w.kept.iter().copied()).collect::<BTreeSet<FeatureId>>()
        };
        let set = |stand: &Stand| -> BTreeSet<FeatureId> {
            stand.needs.iter().flat_map(|n| made[n].iter().copied()).chain(stays(stand.component)).collect()
        };
        let mut asked: BTreeMap<ConfigurationId, BTreeMap<BTreeSet<FeatureId>, (ConfigurationId, String)>> =
            BTreeMap::new();
        for stand in &stands {
            let names: Vec<&str> = stand.needs.iter().filter_map(|n| truth.cut(n.0)).map(|c| c.name.as_str()).collect();
            let shown = file.row(&stand.shown);
            asked.entry(file.base_of(&stand.shown)).or_default().entry(set(stand)).or_insert((shown, names.join(", ")));
        }
        let rows = file.lay_out(&asked)?;
        for (component, state) in &wants.resting {
            if let Some(shown) = shown_in(truth, *component, *state) {
                file.used.insert(file.row(&shown));
            }
        }
        file.used.extend(kept.iter().map(|(_, w)| file.row(&w.configuration)).collect::<Vec<_>>());
        file.finish()?;

        let mut shows = Vec::new();
        let mut records: Vec<(u32, WrittenPart)> = Vec::new();
        for stand in &stands {
            let base = file.base_of(&stand.shown);
            let row = &rows[&(base.clone(), set(stand))];
            // One that showed the configuration the file is saved in goes on doing so.
            let shown = if *row == file.row(&stand.shown) { stand.shown.clone() } else { Some(row.clone()) };
            shows.push((stand.owner.clone(), stand.component, stand.state, shown.clone()));
            for (need, path) in stand.needs.iter().flat_map(|need| stand.places.iter().map(move |path| (need, path))) {
                let record = WrittenPart {
                    path: path.clone(),
                    document,
                    configuration: shown.clone(),
                    before: base.clone(),
                    features: made[need].clone(),
                    made: need.1.clone(),
                    kept: stays(stand.component).into_iter().collect(),
                };
                if !records.contains(&(need.0, record.clone())) {
                    records.push((need.0, record));
                }
            }
        }
        records.extend(kept);
        let renamed = renamed(truth, &previous, &file.part, &records, &stands, &shows);
        let mut laid = Laid {
            reference: opened.reference,
            file: opened.file.clone(),
            copied: copies,
            placing: stands.iter().filter(|s| s.owner.is_root()).map(|s| s.component).collect(),
            change: None,
            shows,
            records,
            renamed,
            notes: file.notes,
        };
        if copies {
            file.part.new_identity();
            let copy = copy_path(&opened.file, taken);
            taken.push(copy.clone());
            let name = copy.file_name().and_then(|n| n.to_str()).unwrap_or_default();
            laid.reference.path = match laid.reference.path.rsplit_once('/') {
                Some((folder, _)) => format!("{folder}/{name}"),
                None => name.to_owned(),
            };
            laid.reference.id = Some(file.part.id());
            laid.file = copy.clone();
            for (_, record) in &mut laid.records {
                record.document = file.part.id();
            }
            let after = file.part.to_bytes().map_err(failed)?;
            laid.reference.pinned = revision(&after)?;
            laid.change = Some(FileChange {
                document: file.part.id(),
                path: copy,
                before: None,
                after: Some(after),
                on_disk: true,
            });
        } else if file.changed {
            let after = file.part.to_bytes().map_err(failed)?;
            laid.reference.pinned = revision(&after)?;
            laid.file = opened.file.clone();
            laid.change = Some(FileChange {
                document,
                path: opened.file,
                before: Some(opened.bytes),
                after: Some(after),
                on_disk: true,
            });
        }
        Ok(laid)
    }
}

/// The features a series' faces had on each part and have now, for the mates on them: the ones
/// it cut in the assembly, or those of the holes written into the file.
fn renamed(
    truth: &Assembly,
    previous: &[&(u32, WrittenPart)],
    part: &PartDocument,
    records: &[(u32, WrittenPart)],
    stands: &[&Stand],
    shows: &[(Owner, ComponentId, Option<u32>, Option<ConfigurationId>)],
) -> Vec<Renamed> {
    let bodies: Vec<u32> = part.live_bodies().into_iter().map(|(key, _)| key).collect();
    let derived = |cut: u32, features: &[FeatureId]| -> Vec<FeatureId> {
        let body = |f: &FeatureId| part.feature(*f).and_then(|f| bodies.iter().position(|b| *b == f.body));
        features.iter().enumerate().map(|(i, f)| feature_id(0, cut, body(f).unwrap_or(i), 0)).collect()
    };
    let mut out = Vec::new();
    for (stand, path) in stands.iter().filter(|s| s.state.is_none()).flat_map(|s| s.places.iter().map(move |p| (s, p)))
    {
        let Some(now) = shows
            .iter()
            .find(|(owner, c, state, _)| *owner == stand.owner && *c == stand.component && state.is_none())
            .map(|(_, _, _, configuration)| configuration)
        else {
            continue;
        };
        for cut in &truth.cuts {
            let on = |(id, w): &(u32, WrittenPart), shown: &Option<ConfigurationId>| {
                (*id == cut.id && w.path == *path && w.configuration == *shown).then(|| w.features.clone())
            };
            let was = previous.iter().find_map(|w| on(w, &stand.shown));
            let is = records.iter().find_map(|w| on(w, now));
            let (was, is) = match (was, is) {
                (Some(was), Some(is)) if cut.written.is_some() => (was, is),
                (None, Some(is)) if cut.written.is_some() => (derived(cut.id, &is), is),
                (Some(was), _) if cut.written.is_none() => (was.clone(), derived(cut.id, &was)),
                _ => continue,
            };
            out.extend(was.into_iter().zip(is).map(|(old, new)| (path.clone(), old, new)));
        }
    }
    out
}

/// Makes the sub-assembly `held`, in the file at `file`, show what was laid for its components
/// in its `configuration`, the one the assembly places it in.
fn show_in(
    held: &mut Assembly,
    file: &Path,
    configuration: Option<&ConfigurationId>,
    shows: &[OwnerShow],
    laid: &BTreeMap<DocumentId, (DocRef, PathBuf)>,
) -> Result<(), EditError> {
    let row = configuration
        .and_then(|c| c.0.parse::<u32>().ok())
        .filter(|row| held.configurations.iter().any(|c| c.id == *row && !c.is_active()));
    let mut chosen: BTreeMap<ComponentId, &Option<ConfigurationId>> = BTreeMap::new();
    for (component, _, shown) in shows {
        if *chosen.entry(*component).or_insert(shown) != shown {
            return refuse(
                "a part in a sub-assembly cannot have different holes in different configurations of this \
                 assembly; keep the holes in this assembly",
            );
        }
    }
    for (component, shown) in chosen {
        let now = match row {
            Some(row) => {
                let state = held.configurations.iter().find(|c| c.id == row).and_then(|c| c.state.as_ref());
                state
                    .and_then(|s| s.components.iter().find(|c| c.id == component))
                    .and_then(|c| c.shows.as_ref())
                    .map(|s| s.source)
            }
            None => None,
        };
        let Some(source) = now.or_else(|| held.component(component).map(|c| c.source)) else { continue };
        let Some(old) = held.source(source).map(|s| s.document.clone()) else { continue };
        let Some((reference, part)) = old.id.and_then(|id| laid.get(&id)) else { continue };
        let mut document = DocRef { configuration: shown.clone(), ..old.clone() };
        document.pinned = reference.pinned.clone();
        // A copy is another document in another file.
        if reference.id != old.id {
            document.id = reference.id;
            document.set_path(file, part);
        }
        let source = held.add_source(document);
        match row {
            Some(row) => {
                let state = held.configurations.iter_mut().find(|c| c.id == row).and_then(|c| c.state.as_mut());
                if let Some(state) = state.and_then(|s| s.components.iter_mut().find(|c| c.id == component)) {
                    state.shows = Some(Shows { source, configuration: shown.clone() });
                }
            }
            None => {
                held.component_mut(component).ok_or(EditError::NoComponent(component))?.source = source;
            }
        }
    }
    Ok(())
}

/// What root component `component` shows in a configuration of the assembly.
fn shown_in(truth: &Assembly, component: ComponentId, state: Option<u32>) -> Option<Option<ConfigurationId>> {
    let now = || truth.source(truth.component(component)?.source).map(|s| s.document.configuration.clone());
    let Some(state) = state else { return now() };
    let held = truth.configurations.iter().find(|c| c.id == state)?.state.as_ref()?;
    let held = held.components.iter().find(|c| c.id == component).and_then(|c| c.shows.as_ref());
    held.map(|shows| shows.configuration.clone()).or_else(now)
}

fn revision(bytes: &[u8]) -> Result<ContentHash, EditError> {
    Ok(soliddraft_document::identify(std::io::Cursor::new(bytes)).map_err(failed)?.revision)
}

/// A name for a copy of `file` that nothing has yet.
pub(crate) fn copy_path(file: &Path, taken: &[PathBuf]) -> PathBuf {
    let stem = file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let extension = file.extension().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    std::iter::once(format!("{stem} (holes).{extension}"))
        .chain((2..).map(|k| format!("{stem} (holes {k}).{extension}")))
        .map(|name| file.with_file_name(name))
        .find(|p| !p.exists() && !taken.contains(p))
        .expect("some name is free")
}

/// Makes the assembly place what a part file holds now: every placement of the file moves to
/// its new revision, and each component shows the configuration laid out for it.
fn place(truth: &mut Assembly, laid: &Laid) -> Result<(), EditError> {
    for source in truth.sources.iter_mut().filter(|s| s.document.id == laid.reference.id) {
        source.document.pinned = laid.reference.pinned.clone();
    }
    let active = laid.shows.iter().filter(|(owner, _, state, _)| owner.is_root() && state.is_none());
    let shown: HashMap<ComponentId, Option<ConfigurationId>> =
        active.map(|(_, c, _, configuration)| (*c, configuration.clone())).collect();
    for component in &laid.placing {
        let now = shown_in(truth, *component, None).ok_or(EditError::NoComponent(*component))?;
        let configuration = shown.get(component).cloned().unwrap_or(now);
        let source = truth.add_source(DocRef { configuration, ..laid.reference.clone() });
        truth.component_mut(*component).ok_or(EditError::NoComponent(*component))?.source = source;
    }
    for (owner, component, state, configuration) in &laid.shows {
        if !owner.is_root() {
            continue;
        }
        let Some(state) = state else { continue };
        let fresh = truth.next_id;
        let held = truth.configurations.iter_mut().find(|c| c.id == *state).and_then(|c| c.state.as_mut());
        let held = held.and_then(|s| s.components.iter_mut().find(|c| c.id == *component));
        let Some(held) = held else { continue };
        if held.shows.as_ref().is_some_and(|shows| shows.configuration == *configuration) {
            continue;
        }
        held.shows = Some(Shows { source: crate::path::SourceId(fresh), configuration: configuration.clone() });
        truth.next_id += 1;
    }
    Ok(())
}

/// A part's occurrence, the feature a series gave its faces there and the feature that gives
/// the same faces now.
type Renamed = (OccurrencePath, FeatureId, FeatureId);

/// Points the mates on the faces a series made at those its holes make now: the same faces of
/// the same hole, under another feature.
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
                for (_, old, new) in renamed.iter().filter(|(path, ..)| *path == end.path) {
                    face.move_feature(*old, *new);
                }
            }
        }
    }
}

/// A part file's configurations and which of the written holes each has.
struct Layout {
    part: PartDocument,
    /// The configuration the file is saved in, which it stays in.
    saved: ConfigurationId,
    /// The written features there are, and those on in each configuration.
    written: BTreeSet<FeatureId>,
    on: BTreeMap<ConfigurationId, BTreeSet<FeatureId>>,
    /// The configurations that writing holes made, each with the one it was made from.
    made_from: BTreeMap<ConfigurationId, ConfigurationId>,
    /// The configurations other assemblies show, which stay as they are.
    frozen: BTreeSet<ConfigurationId>,
    /// The features of holes that are suppressed everywhere for now.
    resting: BTreeSet<FeatureId>,
    /// The configurations something shows once this is done.
    used: BTreeSet<ConfigurationId>,
    name: String,
    changed: bool,
    notes: Vec<String>,
}

impl Layout {
    fn read(part: PartDocument, previous: &[&(u32, WrittenPart)], file: &Path) -> Layout {
        let saved = part.active_configuration().cloned().unwrap_or_else(|| ConfigurationId(DEFAULT_ROW.into()));
        let features = previous.iter().flat_map(|(_, w)| w.features.iter().chain(&w.kept)).copied();
        let written: BTreeSet<FeatureId> = features.filter(|f| part.feature(*f).is_some()).collect();
        let mut out = Layout {
            saved,
            on: BTreeMap::new(),
            made_from: BTreeMap::new(),
            frozen: BTreeSet::new(),
            resting: BTreeSet::new(),
            used: BTreeSet::new(),
            name: file.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            changed: false,
            notes: Vec::new(),
            written,
            part,
        };
        for (id, _) in out.part.configuration_names() {
            let on = out.written.iter().copied().filter(|f| !out.is_off(&id, *f)).collect();
            out.on.insert(id, on);
        }
        for (_, w) in previous {
            let row = out.row(&w.configuration);
            if row != w.before && out.on.contains_key(&row) && out.on.contains_key(&w.before) {
                out.made_from.insert(row, w.before.clone());
            }
        }
        out
    }

    fn name_of(&self, row: &ConfigurationId) -> String {
        let names = self.part.configuration_names();
        names.into_iter().find(|(id, _)| id == row).map_or_else(|| DEFAULT_ROW.into(), |(_, name)| name)
    }

    fn is_off(&self, row: &ConfigurationId, feature: FeatureId) -> bool {
        let said = self.part.configuration_suppression(&self.name_of(row), feature);
        said.is_some_and(|(default, own)| own.unwrap_or(default))
    }

    /// The configuration a placement shows.
    fn row(&self, shown: &Option<ConfigurationId>) -> ConfigurationId {
        shown.clone().unwrap_or_else(|| self.saved.clone())
    }

    /// The configuration a placement showed before any hole was written for it.
    fn base_of(&self, shown: &Option<ConfigurationId>) -> ConfigurationId {
        let row = self.row(shown);
        self.made_from.get(&row).cloned().unwrap_or(row)
    }

    /// Keeps what the assemblies in `used_by` show of the part as it is: every configuration
    /// that writing holes did not make, and of those it made the ones they show. An assembly
    /// that cannot be read may show any.
    fn freeze(&mut self, document: DocumentId, used_by: &[PathBuf]) {
        let shown = |path: &PathBuf| -> Option<Vec<ConfigurationId>> {
            let package = AssemblyPackage::open(path).ok()?;
            let truth = package.assembly();
            let mut out = Vec::new();
            for source in truth.sources.iter().filter(|s| s.document.id == Some(document)) {
                out.push(self.row(&source.document.configuration));
            }
            let states = truth.configurations.iter().filter_map(|c| c.state.as_ref());
            out.extend(states.flat_map(|s| &s.components).filter_map(|c| c.shows.as_ref()?.configuration.clone()));
            Some(out)
        };
        let shown: Option<Vec<Vec<ConfigurationId>>> = used_by.iter().map(shown).collect();
        let shown = shown.map(|all| all.concat());
        let frozen = |row: &&ConfigurationId| {
            !self.made_from.contains_key(*row) || shown.as_ref().is_none_or(|shown| shown.contains(row))
        };
        self.frozen = self.on.keys().filter(frozen).cloned().collect();
    }

    /// Whether a configuration that must stay as it is has the feature.
    fn is_frozen(&self, feature: FeatureId) -> bool {
        self.frozen.iter().any(|row| self.on[row].contains(&feature))
    }

    fn activate(&mut self, row: &ConfigurationId) -> Result<(), EditError> {
        self.part.show_configuration(row).map_err(EditError::Invalid)
    }

    fn suppress(&mut self, row: &ConfigurationId, feature: FeatureId, suppressed: bool) -> Result<(), EditError> {
        let configuration = self.name_of(row);
        edit(&mut self.part, Edit::Suppress { configuration, feature, suppressed: Some(suppressed) })
    }

    /// Makes the hole `group` in the configuration `base`, one feature for each body it takes
    /// something from, using the features `reuse` again. They are off everywhere until
    /// [`Layout::finish`].
    fn drill(
        &mut self,
        base: &ConfigurationId,
        group: &[Feature],
        mut reuse: Vec<FeatureId>,
    ) -> Result<Vec<FeatureId>, EditError> {
        self.changed = true;
        self.activate(base)?;
        // On the part as it is without any of the holes.
        for feature in self.written.clone() {
            self.suppress(base, feature, true)?;
        }
        let mut made = Vec::new();
        for (_, body, hole) in drilled(&self.part, group) {
            let again = reuse.iter().position(|f| self.part.feature(*f).is_some_and(|f| f.body == body));
            let id = match again.map(|i| reuse.remove(i)) {
                Some(id) => {
                    self.part.execute(Command::EditFeature { id, kind: hole.kind }).map_err(failed)?;
                    id
                }
                None => {
                    let add = Command::AddFeatureInBody { body, via_assistant: false, kind: hole.kind, position: None };
                    self.part.execute(add).map_err(failed)?.created.expect("a feature was added")
                }
            };
            self.written.insert(id);
            self.suppress(base, id, false)?;
            if !matches!(self.part.status(id), Some(FeatureStatus::Ok)) {
                return refuse(format!("the hole could not be made in {}", self.name));
            }
            if takes(&self.part, id).map_err(EditError::Invalid)? {
                made.push(id);
            }
            self.suppress(base, id, true)?;
        }
        if made.is_empty() {
            return refuse(format!("the hole could not be made in {}", self.name));
        }
        Ok(made)
    }

    /// Forgets the written features `gone` names, which [`Layout::finish`] then deletes. One a
    /// frozen configuration has stays there.
    fn drop_features(&mut self, gone: impl Fn(FeatureId) -> bool) {
        for (_, on) in self.on.iter_mut().filter(|(row, _)| !self.frozen.contains(*row)) {
            on.retain(|f| !gone(*f));
        }
    }

    /// Gives every set of holes in `asked` a configuration, by the configuration it is asked
    /// on. A configuration that has the holes already is used as it is. One made from may
    /// itself hold them while nothing asks for it without; else each set gets one of its own.
    fn lay_out(
        &mut self,
        asked: &BTreeMap<ConfigurationId, BTreeMap<BTreeSet<FeatureId>, (ConfigurationId, String)>>,
    ) -> Result<HashMap<(ConfigurationId, BTreeSet<FeatureId>), ConfigurationId>, EditError> {
        let mut rows: HashMap<(ConfigurationId, BTreeSet<FeatureId>), ConfigurationId> = HashMap::new();
        for (base, sets) in asked {
            let made_here: Vec<ConfigurationId> =
                self.made_from.iter().filter(|(_, from)| *from == base).map(|(row, _)| row.clone()).collect();
            let bare = BTreeSet::new();
            let now = self.on[base].clone();
            let own = if self.frozen.contains(base) {
                now
            } else if sets.contains_key(&bare) {
                bare
            } else if sets.len() == 1 && !made_here.iter().any(|row| sets.contains_key(&self.on[row])) {
                sets.keys().next().expect("one set").clone()
            } else if sets.contains_key(&now) {
                now
            } else {
                bare
            };
            self.on.insert(base.clone(), own.clone());
            if sets.contains_key(&own) {
                self.used.insert(base.clone());
                rows.insert((base.clone(), own.clone()), base.clone());
            }
            let left: Vec<_> = sets.iter().filter(|(set, _)| **set != own).collect();
            // Those that are there already keep their configuration, whatever the others take.
            for (set, (shown, _)) in &left {
                let has = |row: &&ConfigurationId| !self.used.contains(*row) && self.on[*row] == **set;
                let found =
                    made_here.iter().find(|row| has(row) && *row == shown).or_else(|| made_here.iter().find(has));
                if let Some(row) = found.cloned() {
                    self.used.insert(row.clone());
                    rows.insert((base.clone(), (*set).clone()), row);
                }
            }
            for (set, (shown, names)) in left {
                if rows.contains_key(&(base.clone(), set.clone())) {
                    continue;
                }
                let free = |row: &&ConfigurationId| !self.used.contains(*row) && !self.frozen.contains(*row);
                let row = match made_here.iter().filter(free).find(|row| *row == shown).cloned() {
                    Some(row) => row,
                    None => self.duplicate(base, names)?,
                };
                self.on.insert(row.clone(), set.clone());
                self.used.insert(row.clone());
                rows.insert((base.clone(), set.clone()), row);
            }
        }
        Ok(rows)
    }

    /// A new configuration made from `base`, named after the series in it.
    fn duplicate(&mut self, base: &ConfigurationId, series: &str) -> Result<ConfigurationId, EditError> {
        self.changed = true;
        let from = self.name_of(base);
        let wanted = if series.is_empty() { format!("{from} without holes") } else { series.to_owned() };
        let taken: HashSet<String> = self.part.configuration_names().into_iter().map(|(_, name)| name).collect();
        let name = std::iter::once(wanted.clone())
            .chain((2..).map(|k| format!("{wanted} {k}")))
            .find(|name| !taken.contains(name))
            .expect("some name is free");
        edit(&mut self.part, Edit::Duplicate { configuration: from, name: name.clone() })?;
        let made = self.part.configuration_names().into_iter().find(|(_, n)| *n == name);
        let (row, _) = made.expect("it was just made");
        self.made_from.insert(row.clone(), base.clone());
        self.notes.push(format!("{}: new configuration {name}", self.name));
        Ok(row)
    }

    /// Makes the part hold what the configurations are to have, drops the features and the
    /// configurations nothing has or shows any more, and leaves it showing what it showed.
    fn finish(&mut self) -> Result<(), EditError> {
        let rows = self.part.configuration_names();
        // Default last: the others inherit from it until they say otherwise.
        let default = |id: &ConfigurationId| id.0 == DEFAULT_ROW;
        for (row, _) in rows.iter().filter(|(id, _)| !default(id)).chain(rows.iter().filter(|(id, _)| default(id))) {
            for feature in self.written.clone() {
                let off = !self.on.get(row).is_some_and(|on| on.contains(&feature));
                let said = self.part.configuration_suppression(&self.name_of(row), feature);
                let says = said.map(|(all, own)| if default(row) { all } else { own.unwrap_or(all) });
                if says != Some(off) || (self.changed && !default(row)) {
                    self.changed = true;
                    self.suppress(row, feature, off)?;
                }
            }
        }
        for row in self.used.clone() {
            self.activate(&row)?;
            let on = self.on.get(&row).cloned().unwrap_or_default();
            if let Some(f) = on.into_iter().find(|f| !matches!(self.part.status(*f), Some(FeatureStatus::Ok))) {
                let hole = self.part.feature(f).map(|f| f.name.clone()).unwrap_or_default();
                return refuse(format!("{hole} could not be made in {}", self.name));
            }
        }
        let shown: BTreeSet<FeatureId> = self.on.values().flatten().chain(&self.resting).copied().collect();
        for id in self.written.clone().difference(&shown).copied() {
            // One that something else in the part reads stays, suppressed.
            if self.part.execute(Command::DeleteFeature { id }).is_ok() {
                self.changed = true;
            }
        }
        let saved = self.saved.clone();
        self.activate(&saved)?;
        let unused =
            |row: &&ConfigurationId| !self.used.contains(*row) && !self.frozen.contains(*row) && **row != self.saved;
        for row in self.made_from.keys().filter(unused).cloned().collect::<Vec<_>>() {
            let configuration = self.name_of(&row);
            edit(&mut self.part, Edit::Delete { configuration })?;
            self.changed = true;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use soliddraft_kernel_api::{HoleDepth, HoleTip, SurfaceKind, Vec3};
    use soliddraft_model::{FaceFingerprint, Generator, SourceFace};

    use super::*;

    /// A number counts the other copied faces, so another number is no move, while another source
    /// is. A mark written when a number was all there was still fits.
    #[test]
    fn a_hole_on_a_copied_face_is_marked_by_the_face_it_came_from() {
        let hole = |ordinal: u32, source: Option<u32>| {
            let of = source.map(|ordinal| SourceFace {
                feature: FeatureId(2),
                generator: Generator::EndCap,
                ordinal,
                of: Default::default(),
            });
            let hole = HoleFeature {
                face: FaceRef {
                    feature: FeatureId(4),
                    generator: Generator::Copy { instance: 1 },
                    ordinal,
                    of: Vec::from_iter(of).into(),
                    fingerprint: FaceFingerprint {
                        surface: SurfaceKind::Plane,
                        normal: Some(Vec3::Z),
                        centroid: Vec3::ZERO,
                        area: 1.0,
                    },
                    label: String::new(),
                },
                points: Vec::new(),
                diameter: 5.0,
                depth: HoleDepth::Through,
                tip: HoleTip::Flat,
                head: None,
                thread: None,
                sketch: None,
                wizard: None,
                stages: Vec::new(),
            };
            [Feature {
                body: 0,
                id: FeatureId(5),
                name: "Hole1".into(),
                kind: FeatureKind::Hole(hole),
                suppressed: false,
                via_assistant: false,
            }]
        };
        let made = mark(&hole(3, Some(0)));
        assert!(is_marked(&made, &hole(7, Some(0))));
        assert!(!is_marked(&made, &hole(3, Some(1))));
        let before = mark(&hole(3, None));
        assert!(is_marked(&before, &hole(3, Some(0))));
        assert!(!is_marked(&before, &hole(7, Some(0))));
    }
}

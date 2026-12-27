//! Assembly files (`.dwasm`).
//!
//! An assembly file is a document envelope (see `soliddraft-document`) with:
//!
//! - `manifest.json`: id, kind, format, writer, the semantic and geometry hashes, the
//!   sections, and a copy of every source reference so an index can answer "where
//!   used";
//! - `assembly.json` (required): the truth ([`Assembly`]);
//! - `placements.bin` (required when present): the unnamed components of a large
//!   assembly as fixed records ([`crate::bulk`]);
//! - `settings.json` (optional): display settings, outside both hashes
//!   ([`Assembly::settings`]);
//! - `cache/refs/<document id>/<revision>/` (optional): display copies of every
//!   document the assembly shows, at the revision it pins, so the assembly opens and
//!   looks as saved without opening any other file. A part's copy is its
//!   [`DisplayMesh`] (`display.bin`); a sub-assembly's copy is its own truth entries
//!   (`assembly.json`, `placements.bin`), whose parts' copies sit beside it in the same
//!   cache. A part shown at a quality of its own has its mesh at that quality beside
//!   the usual one, as `display-<code>.bin` ([`display_entry`]); a part's coarse
//!   level, once loaded, is kept as `coarse.bin` ([`level_entry`]). Copies are keyed
//!   by revision, so two sources pinning one revision share one copy; deleting the
//!   whole cache never changes the design.
//!
//! Writing is deterministic: the same assembly and copies give the same bytes.

use std::collections::BTreeMap;
use std::io::Cursor;
use std::path::Path;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use soliddraft_document::hash::without_format;
use soliddraft_document::manifest::{self, Entry, Manifest, Package, Section};
use soliddraft_document::{
    ConfigurationId, ContentHash, DocKind, DocumentId, EnvelopeError, StatedName,
    display_state::DisplayStates,
    kind::{format_major, found_tag},
};
use soliddraft_materials::Snapshots;
use soliddraft_model::ValueTable;
use soliddraft_tessellation::{Level, Quality, Settings, settings};

use crate::binary::BinaryError;
use crate::bulk::{self, PLACEMENTS};
use crate::mates::MateEntry;
use crate::mesh::{DISPLAY_MESH, DisplayMesh};
use crate::path::ComponentId;
use crate::schema::{
    Assembly, AssemblyDisplay, Component, Invalid, MODES_FORMAT, OccurrenceAppearance, Override, Pattern, Source, Units,
};

/// The truth entry.
pub const ASSEMBLY: &str = "assembly.json";
/// The folder of display copies.
pub const REFS: &str = "cache/refs/";
/// The scene import record ([`Assembly::import`]).
pub const IMPORT: &str = "import.json";
/// The entry holding the numbers components keep, outside the truth.
pub const NUMBERS: &str = "numbers.json";
/// The file name extension assemblies are saved under.
pub const EXTENSION: &str = soliddraft_document::kind::ASSEMBLY_EXTENSION;

/// Why an assembly file could not be read or written.
#[derive(Debug, thiserror::Error)]
pub enum FileError {
    /// Reading or writing failed.
    #[error("{0}")]
    Io(#[from] std::io::Error),
    /// The envelope is not valid or is too new.
    #[error("{0}")]
    Envelope(#[from] EnvelopeError),
    /// `assembly.json` is not valid.
    #[error("the assembly is not valid: {0}")]
    Json(#[from] serde_json::Error),
    /// A binary entry is not valid.
    #[error("{0}")]
    Binary(#[from] BinaryError),
    /// The truth parses but is inconsistent.
    #[error("{0}")]
    Invalid(#[from] Invalid),
    /// The format tag is not one this version reads.
    #[error("the file {}, this version reads soliddraft-assembly/1 through /8 and /10 through /12", found_tag(.found))]
    Format {
        /// The tag in the file.
        found: String,
    },
}

/// The name, within a part's copy folder, of its display mesh at `quality` in
/// `configuration`: the usual `display.bin` for the part's own quality (`None`) in the
/// configuration its file was saved in, `display-<code>.bin` at another quality, and
/// `@<configuration>` before `.bin` for a configuration a placement names.
pub fn display_entry(quality: Option<&Quality>, configuration: Option<&ConfigurationId>) -> String {
    let name = match quality {
        None => DISPLAY_MESH.to_owned(),
        Some(q) => format!("display-{}.bin", q.code()),
    };
    in_configuration(name, configuration)
}

fn in_configuration(name: String, configuration: Option<&ConfigurationId>) -> String {
    match configuration {
        None => name,
        Some(c) => format!("{}@{}.bin", name.trim_end_matches(".bin"), c.0),
    }
}

/// The name, within a part's copy folder, of its mesh at `level` and `quality`: the
/// standard level is [`display_entry`]; the coarse one `coarse.bin` (or
/// `coarse-<code>.bin` at a quality of its own). Fine meshes are made on demand and
/// never saved, but are named the same way (`fine.bin`).
pub fn level_entry(quality: Option<&Quality>, configuration: Option<&ConfigurationId>, level: Level) -> String {
    match (level, quality) {
        (Level::Standard, q) => display_entry(q, configuration),
        (l, None) => in_configuration(format!("{l}.bin"), configuration),
        (l, Some(q)) => in_configuration(format!("{l}-{}.bin", q.code()), configuration),
    }
}

/// The folder in `cache/refs` that holds the copy of document `id` at `revision`.
pub fn copy_folder(id: DocumentId, revision: &ContentHash) -> String {
    format!("{REFS}{id}/{}/", revision.as_str().replace(':', "-"))
}

/// A display copy to write into an assembly file: one document at one revision.
#[derive(Clone, Debug, PartialEq)]
pub struct RefCopy {
    /// The document.
    pub document: DocumentId,
    /// Its revision.
    pub revision: ContentHash,
    /// The entries, by name within the copy's folder: `display.bin` for a part;
    /// `assembly.json` and maybe `placements.bin` for a sub-assembly.
    pub entries: Vec<(String, Arc<[u8]>)>,
}

impl RefCopy {
    /// The copy of a part revision: its display mesh.
    pub fn part(document: DocumentId, revision: ContentHash, mesh: &DisplayMesh, made_by: &str) -> RefCopy {
        RefCopy { document, revision, entries: vec![(DISPLAY_MESH.to_owned(), mesh.encode(made_by).into())] }
    }

    /// The copy of a sub-assembly revision: its truth entries as its file holds them.
    pub fn assembly(document: DocumentId, revision: ContentHash, truth: &TruthEntries) -> RefCopy {
        let mut entries = vec![(ASSEMBLY.to_owned(), truth.json.clone())];
        if let Some(b) = &truth.bulk {
            entries.push((PLACEMENTS.to_owned(), b.clone()));
        }
        if let Some(n) = &truth.numbers {
            entries.push((NUMBERS.to_owned(), n.clone()));
        }
        RefCopy { document, revision, entries }
    }
}

/// An assembly's truth as the bytes of its entries.
#[derive(Clone, Debug, PartialEq)]
pub struct TruthEntries {
    /// `assembly.json`.
    pub json: Arc<[u8]>,
    /// `placements.bin`, for an assembly that has one.
    pub bulk: Option<Arc<[u8]>>,
    /// `numbers.json`, the numbers its components keep, for one that has any.
    pub numbers: Option<Arc<[u8]>>,
}

/// `numbers.json`: the number each component keeps among the copies of its part, and the
/// highest each part has had.
#[derive(Default, Serialize, Deserialize)]
struct Numbers {
    #[serde(default)]
    used: BTreeMap<DocumentId, u32>,
    #[serde(default)]
    components: BTreeMap<crate::path::ComponentId, u32>,
}

impl Assembly {
    /// The truth entries this assembly writes: named components and, for a large
    /// assembly, the rest in `placements.bin`. The lists must be in canonical order.
    pub fn truth_entries(&self) -> TruthEntries {
        let (json, bulk) = self.split_truth(false);
        TruthEntries {
            json: (serde_json::to_string_pretty(&json).expect("an assembly always serialises") + "\n")
                .into_bytes()
                .into(),
            bulk: bulk.map(Into::into),
            numbers: self.numbers().map(Into::into),
        }
    }

    /// The bytes of `numbers.json`, when any component keeps a number.
    fn numbers(&self) -> Option<Vec<u8>> {
        let components: BTreeMap<_, _> = self.components.iter().filter_map(|c| Some((c.id, c.number?))).collect();
        if components.is_empty() && self.numbers_used.is_empty() {
            return None;
        }
        let numbers = Numbers { used: self.numbers_used.clone(), components };
        Some((serde_json::to_string_pretty(&numbers).expect("numbers always serialise") + "\n").into_bytes())
    }

    /// Gives the components the numbers `numbers.json` keeps. Numbers this version cannot
    /// read are left out, and the components are numbered again.
    pub(crate) fn read_numbers(&mut self, json: &[u8]) {
        let Ok(numbers) = serde_json::from_slice::<Numbers>(json) else { return };
        self.numbers_used = numbers.used;
        for component in &mut self.components {
            component.number = numbers.components.get(&component.id).copied();
        }
    }

    /// The JSON truth with the components it keeps, and `placements.bin` if any.
    fn split_truth(&self, geometry: bool) -> (Value, Option<Vec<u8>>) {
        let total = self.components.len();
        let (bulk, named): (Vec<&Component>, Vec<&Component>) =
            self.components.iter().partition(|c| bulk::goes_to_bulk(c, total));
        let out = TruthOut {
            format: self.written_format(),
            name: &self.name,
            units: self.units,
            sources: &self.sources,
            components: named,
            patterns: &self.patterns,
            overrides: &self.overrides,
            appearances: &self.appearances,
            snapshots: &self.snapshots,
            configurations: &self.configurations,
            explode: &self.explode,
            display_states: &self.display_states,
            viewport_states: &self.viewport_states,
            mates: &self.mates,
            values: &self.values,
            mate_controller: self.timeline.controller_only(),
            timeline: Some(&self.timeline).filter(|t| !t.is_empty() && t.controller_only().is_none()),
            item_numbers: &self.item_numbers,
            unresolved_mates: &self.unresolved_mates,
            opposite_of: self.opposite_of.as_ref(),
            collision: &self.collision,
            cuts: &self.cuts,
            simulation: &self.simulation,
            next_id: self.next_id,
            next_configured_id: self.next_configured_id,
        };
        let json = serde_json::to_value(&out).expect("an assembly always serialises");
        let bulk = (!bulk.is_empty()).then(|| bulk::encode(bulk.into_iter(), geometry));
        (json, bulk)
    }

    /// The semantic hash: the assembly's revision, unsaved edits included. BLAKE3 over
    /// the canonical `assembly.json` without its format tag, and over the bytes of
    /// `placements.bin` when there is one.
    pub fn semantic_hash(&self) -> ContentHash {
        let (json, bulk) = self.split_truth(false);
        hash_truth(without_format(&json), bulk.as_deref())
    }

    /// The revision without the opposite-hand record: what tells a sub-assembly made as
    /// one from the same one edited since.
    pub(crate) fn without_opposite_hash(&self) -> ContentHash {
        let mut plain = self.clone();
        plain.opposite_of = None;
        plain.semantic_hash()
    }

    /// The hash of what decides the assembly's shape: the truth without names, hidden
    /// and fixed flags, colours, display states, other configurations, the exploded view and its
    /// id counter, and reference paths. Hiding, colouring or renaming a component, adding
    /// a configuration or an explode step changes the semantic hash and not this one.
    pub fn geometry_hash(&self) -> ContentHash {
        let (mut json, bulk) = self.split_truth(true);
        json = without_format(&json);
        if let Value::Object(map) = &mut json {
            map.remove("name");
            map.remove("display_states");
            // Other configurations' states and the exploded view do not shape this one.
            map.remove("configurations");
            map.remove("explode");
            map.remove("viewport_states");
            map.remove("appearances");
            map.remove("snapshots");
            // Placements hold what mates decide: the same placements are the same shape.
            map.remove("mates");
            map.remove("values");
            // Configurations and explode steps count their ids apart; that counter shapes
            // nothing. The revision keeps it.
            map.remove("next_configured_id");
            map.remove("mate_controller");
            map.remove("timeline");
            map.remove("unresolved_mates");
            map.remove("opposite_of");
            map.remove("item_numbers");
            map.remove("collision");
            map.remove("simulation");
            for list in ["components", "patterns", "cuts"] {
                if let Some(Value::Array(items)) = map.get_mut(list) {
                    for item in items.iter_mut().filter_map(Value::as_object_mut) {
                        item.remove("name");
                        item.remove("hidden");
                        item.remove("fixed");
                    }
                }
            }
            if let Some(Value::Array(items)) = map.get_mut("overrides") {
                for item in items.iter_mut().filter_map(Value::as_object_mut) {
                    item.remove("hidden");
                }
                items.retain(|o| o.as_object().is_some_and(|m| m.len() > 1));
            }
            if let Some(Value::Array(items)) = map.get_mut("sources") {
                for doc in items.iter_mut().filter_map(|s| s.get_mut("document")).filter_map(Value::as_object_mut) {
                    doc.remove("path");
                    doc.remove("locator");
                }
            }
        }
        hash_truth(json, bulk.as_deref())
    }

    /// The assembly's manifest as this version writes it, with `kernel` naming what
    /// made the display copies.
    pub fn manifest(&self, id: DocumentId, kernel: Option<String>, has_copies: bool) -> Manifest {
        let mut m = Manifest::new(id, DocKind::Assembly, self.semantic_hash());
        m.format = self.written_format().to_owned();
        m.kernel = kernel;
        m.geometry_hash = Some(self.geometry_hash());
        m.sections = vec![Section::required(ASSEMBLY)];
        if self.components.iter().any(|c| bulk::goes_to_bulk(c, self.components.len())) {
            m.sections.push(Section::required(PLACEMENTS));
        }
        if !self.settings.is_default() {
            m.sections.push(Section::optional(settings::ENTRY));
        }
        if self.import.is_some() {
            m.sections.push(Section::optional(IMPORT));
        }
        if self.numbers().is_some() {
            m.sections.push(Section::optional(NUMBERS));
        }
        if has_copies {
            m.sections.push(Section::optional(REFS));
        }
        m.references = self.sources.iter().map(|s| s.document.clone()).collect();
        m.marked()
    }

    /// The assembly file's bytes, with `copies` in its cache.
    pub fn to_bytes(&self, id: DocumentId, kernel: Option<String>, copies: &[RefCopy]) -> Result<Vec<u8>, FileError> {
        self.bytes_stating(id, kernel, copies, None)
    }

    /// [`Assembly::to_bytes`] for a file saved under `name`, which its manifest holds.
    pub(crate) fn to_bytes_called(
        &self,
        id: DocumentId,
        kernel: Option<String>,
        copies: &[RefCopy],
        name: &str,
    ) -> Result<Vec<u8>, FileError> {
        self.bytes_stating(id, kernel, copies, Some(StatedName::saved(name)))
    }

    /// [`Assembly::to_bytes`] for a file whose manifest says it is called `called`: whoever
    /// writes an assembly's file again passes what that file said.
    pub(crate) fn bytes_stating(
        &self,
        id: DocumentId,
        kernel: Option<String>,
        copies: &[RefCopy],
        called: Option<StatedName>,
    ) -> Result<Vec<u8>, FileError> {
        let mut a = self.clone();
        a.normalize();
        a.validate()?;
        let truth = a.truth_entries();
        let mut manifest = a.manifest(id, kernel, !copies.is_empty());
        manifest.called = called;
        let mut entries = vec![Entry::new(ASSEMBLY, &*truth.json)];
        if let Some(b) = &truth.bulk {
            entries.push(Entry::new(PLACEMENTS, &**b));
        }
        let settings_json = a.settings.to_json();
        if !a.settings.is_default() {
            entries.push(Entry::new(settings::ENTRY, settings_json.as_bytes()));
        }
        if let Some(import) = &a.import {
            entries.push(Entry::new(IMPORT, import.as_bytes()));
        }
        if let Some(numbers) = &truth.numbers {
            entries.push(Entry::new(NUMBERS, &**numbers));
        }
        // Copies in folder order, each copy's entries in name order, once each.
        let mut sorted: BTreeMap<String, &Arc<[u8]>> = BTreeMap::new();
        for c in copies {
            let folder = copy_folder(c.document, &c.revision);
            for (name, bytes) in &c.entries {
                sorted.insert(format!("{folder}{name}"), bytes);
            }
        }
        entries.extend(sorted.into_iter().map(|(name, bytes)| Entry::new(name, &**bytes)));
        Ok(manifest::write_package(&manifest, &entries)?)
    }

    /// Writes the assembly file atomically.
    pub fn save(
        &self,
        path: impl AsRef<Path>,
        id: DocumentId,
        kernel: Option<String>,
        copies: &[RefCopy],
    ) -> Result<(), FileError> {
        Ok(soliddraft_document::save_atomic(path.as_ref(), &self.to_bytes(id, kernel, copies)?)?)
    }

    /// An assembly from its truth entries' bytes: checks the format, merges the
    /// components of `placements.bin` into the list, and validates.
    pub fn from_truth(json: &[u8], bulk: Option<&[u8]>) -> Result<Assembly, FileError> {
        // One pass in the common case; a file that does not parse is probed for its format
        // tag, so a newer file says so instead of naming a field this version lacks.
        let mut early = None;
        let mut a: Assembly = match serde_json::from_slice(json) {
            Ok(a) => a,
            Err(e) => match early_modes(json) {
                Some((truth, flexible)) => {
                    early = Some(flexible);
                    serde_json::from_value(truth)?
                }
                None => {
                    #[derive(serde::Deserialize)]
                    struct Probe {
                        #[serde(default)]
                        format: String,
                    }
                    // Text that is not JSON at all is damage, not another version.
                    let Ok(Probe { format: found }) = serde_json::from_slice::<Probe>(json) else {
                        return Err(e.into());
                    };
                    if !readable(&found) {
                        return Err(FileError::Format { found });
                    }
                    return Err(e.into());
                }
            },
        };
        if !readable(&a.format) {
            return Err(FileError::Format { found: a.format });
        }
        if early.is_none() && !says_rigid(&a.format) && a.overrides.iter().any(|o| o.flexible.is_some()) {
            early = Some(Vec::new());
        }
        if let Some(b) = bulk {
            a.components.extend(bulk::decode(b)?);
            a.components.sort_by_key(|c| c.id);
        }
        if let Some(flexible) = early {
            let rigid: Vec<bool> =
                a.components.iter().map(|c| a.places_assembly(c.source) && !flexible.contains(&c.id)).collect();
            a.components.iter_mut().zip(rigid).for_each(|(c, rigid)| c.rigid = rigid);
        }
        a.format = a.written_format().into();
        a.validate()?;
        Ok(a)
    }
}

/// Whether this version reads a file of this format.
fn readable(format: &str) -> bool {
    let major = format_major(format, "soliddraft-assembly");
    major.is_some_and(|m| (1..=crate::schema::NEWEST_FORMAT).contains(&m) && m != crate::schema::RESERVED_FORMAT)
}

/// Whether a file of this format says which of its sub-assemblies are rigid.
fn says_rigid(format: &str) -> bool {
    format_major(format, "soliddraft-assembly") >= format_major(MODES_FORMAT, "soliddraft-assembly")
}

/// The truth of a file the first build with modes wrote, without the `flexible` it marked
/// components with, and the components that had it: its other sub-assemblies are rigid.
/// `None` for any other file.
fn early_modes(json: &[u8]) -> Option<(Value, Vec<ComponentId>)> {
    let mut truth: Value = serde_json::from_slice(json).ok()?;
    if says_rigid(truth.get("format")?.as_str()?) {
        return None;
    }
    let mut flexible = Vec::new();
    for c in truth.get_mut("components")?.as_array_mut()?.iter_mut().filter_map(Value::as_object_mut) {
        if c.remove("flexible") == Some(Value::Bool(true)) {
            flexible.push(ComponentId(u32::try_from(c.get("id")?.as_u64()?).ok()?));
        }
    }
    (!flexible.is_empty()).then_some((truth, flexible))
}

/// [`Assembly`] as written, borrowing, with only the components `assembly.json` keeps.
/// The fields and their attributes mirror [`Assembly`]'s, but a timeline that is no more than
/// a Mate Controller goes under the name files gave that before.
#[derive(Serialize)]
struct TruthOut<'a> {
    format: &'a str,
    name: &'a str,
    units: Units,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    sources: &'a [Source],
    #[serde(skip_serializing_if = "Vec::is_empty")]
    components: Vec<&'a Component>,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    patterns: &'a [Pattern],
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    overrides: &'a [Override],
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    appearances: &'a [OccurrenceAppearance],
    #[serde(skip_serializing_if = "Snapshots::is_empty")]
    snapshots: &'a Snapshots,
    #[serde(skip_serializing_if = "no_configurations")]
    configurations: &'a crate::configuration::Configurations,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    explode: &'a [crate::configuration::ExplodeStep],
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    display_states: &'a [Value],
    #[serde(skip_serializing_if = "DisplayStates::is_empty")]
    viewport_states: &'a DisplayStates<AssemblyDisplay>,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    mates: &'a [MateEntry],
    #[serde(skip_serializing_if = "ValueTable::is_empty")]
    values: &'a ValueTable,
    #[serde(skip_serializing_if = "Option::is_none")]
    mate_controller: Option<&'a crate::timeline::MotionTrack>,
    #[serde(skip_serializing_if = "Option::is_none")]
    timeline: Option<&'a crate::timeline::Timeline>,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    item_numbers: &'a [crate::bom::ItemNumber],
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    unresolved_mates: &'a [crate::mates::MateId],
    #[serde(skip_serializing_if = "Option::is_none")]
    opposite_of: Option<&'a crate::schema::OppositeAssembly>,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    collision: &'a [crate::schema::CollisionChoice],
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    cuts: &'a [crate::cuts::AssemblyCut],
    #[serde(skip_serializing_if = "crate::simulation::Simulation::is_empty")]
    simulation: &'a crate::simulation::Simulation,
    next_id: u32,
    #[serde(skip_serializing_if = "is_first_id")]
    next_configured_id: u32,
}

fn is_first_id(id: &u32) -> bool {
    *id == 1
}

fn no_configurations(c: &&crate::configuration::Configurations) -> bool {
    c.is_unused()
}

fn hash_truth(json: Value, bulk: Option<&[u8]>) -> ContentHash {
    match bulk {
        None => ContentHash::of_entries([(ASSEMBLY, &json)]),
        Some(b) => {
            let digest = Value::String(ContentHash::of_bytes(b).to_string());
            ContentHash::of_entries([(ASSEMBLY, &json), (PLACEMENTS, &digest)])
        }
    }
}

/// An assembly file opened for reading. The truth is read at once; display copies are
/// read on demand, so a loader can take them in the order it needs them, from as many
/// threads as it likes ([`AssemblyPackage::reader`]).
#[derive(Clone)]
pub struct AssemblyPackage {
    manifest: Manifest,
    assembly: Arc<Assembly>,
    package: Package<Cursor<Arc<[u8]>>>,
}

impl AssemblyPackage {
    /// Opens an assembly file from its bytes.
    pub fn from_bytes(bytes: impl Into<Arc<[u8]>>) -> Result<AssemblyPackage, FileError> {
        let mut package = Package::new(Cursor::new(bytes.into()))?;
        let manifest = package
            .manifest()
            .cloned()
            .ok_or_else(|| EnvelopeError::Unsupported("not a SolidDraft assembly: no manifest".into()))?;
        manifest.check(DocKind::Assembly, crate::schema::NEWEST_FORMAT, &[ASSEMBLY, PLACEMENTS])?;
        let json = package.read(ASSEMBLY)?.ok_or_else(|| EnvelopeError::Unsupported("no assembly.json".into()))?;
        let bulk = package
            .read(PLACEMENTS)
            .map_err(|e| BinaryError { entry: PLACEMENTS, what: format!("could not read it: {e}") })?;
        if bulk.is_none() && manifest.sections.iter().any(|s| s.name == PLACEMENTS && s.required) {
            return Err(BinaryError { entry: PLACEMENTS, what: "required entry is missing".into() }.into());
        }
        let mut assembly = Assembly::from_truth(&json, bulk.as_deref())?;
        // Optional: settings this version cannot read open as the defaults.
        if let Ok(Some(text)) = package.read_text(settings::ENTRY) {
            assembly.settings = Settings::from_json(&text).unwrap_or_default();
        }
        // Optional: an import record this version cannot read is dropped.
        assembly.import = package.read_text(IMPORT).ok().flatten();
        if let Ok(Some(json)) = package.read(NUMBERS) {
            assembly.read_numbers(&json);
        }
        Ok(AssemblyPackage { manifest, assembly: Arc::new(assembly), package })
    }

    /// Opens an assembly file.
    pub fn open(path: impl AsRef<Path>) -> Result<AssemblyPackage, FileError> {
        AssemblyPackage::from_bytes(std::fs::read(path)?)
    }

    /// The manifest.
    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// The assembly's id.
    pub fn id(&self) -> DocumentId {
        self.manifest.id
    }

    /// The truth.
    pub fn assembly(&self) -> &Arc<Assembly> {
        &self.assembly
    }

    /// A reader of the display copies for another thread. Cheap: the entry list is
    /// shared.
    pub fn reader(&self) -> CopyReader {
        CopyReader { package: self.package.clone() }
    }

    /// Every display copy in the file: document and revision.
    pub fn copies(&self) -> Vec<(DocumentId, ContentHash)> {
        let mut out: Vec<(DocumentId, ContentHash)> = self
            .package
            .names()
            .iter()
            .filter_map(|n| n.strip_prefix(REFS))
            .filter_map(|rest| {
                let mut parts = rest.split('/');
                let id = parts.next()?.parse().ok()?;
                let rev = parts.next()?;
                let (scheme, digest) = rev.split_once('-')?;
                Some((id, ContentHash::foreign(scheme, digest)))
            })
            .collect();
        out.sort();
        out.dedup();
        out
    }
}

/// Reads display copies out of an assembly file.
pub struct CopyReader {
    package: Package<Cursor<Arc<[u8]>>>,
}

impl CopyReader {
    /// The display mesh of part `id` at `revision`, with what made it, if the file
    /// holds it.
    pub fn display_mesh(
        &mut self,
        id: DocumentId,
        revision: &ContentHash,
    ) -> Result<Option<(DisplayMesh, String)>, FileError> {
        self.display_mesh_at(id, revision, None, None)
    }

    /// The display mesh of part `id` at `revision` made at `quality` (`None` for the
    /// part's own), with what made it, if the file holds it.
    pub fn display_mesh_at(
        &mut self,
        id: DocumentId,
        revision: &ContentHash,
        quality: Option<&Quality>,
        configuration: Option<&ConfigurationId>,
    ) -> Result<Option<(DisplayMesh, String)>, FileError> {
        let name = format!("{}{}", copy_folder(id, revision), display_entry(quality, configuration));
        match self.package.read(&name)? {
            Some(bytes) => Ok(Some(DisplayMesh::decode(&bytes)?)),
            None => Ok(None),
        }
    }

    /// The truth entries of sub-assembly `id` at `revision`, if the file holds them.
    pub fn assembly_truth(
        &mut self,
        id: DocumentId,
        revision: &ContentHash,
    ) -> Result<Option<TruthEntries>, FileError> {
        let folder = copy_folder(id, revision);
        let Some(json) = self.package.read(&format!("{folder}{ASSEMBLY}"))? else {
            return Ok(None);
        };
        let bulk = self.package.read(&format!("{folder}{PLACEMENTS}"))?;
        let truth: Value = serde_json::from_slice(&json)?;
        if hash_truth(without_format(&truth), bulk.as_deref()) != *revision {
            return Ok(None);
        }
        let numbers = self.package.read(&format!("{folder}{NUMBERS}"))?.map(Into::into);
        Ok(Some(TruthEntries { json: json.into(), bulk: bulk.map(Into::into), numbers }))
    }

    /// The raw bytes of one entry of the copy of `id` at `revision`.
    pub fn entry(&mut self, id: DocumentId, revision: &ContentHash, name: &str) -> Result<Option<Vec<u8>>, FileError> {
        Ok(self.package.read(&format!("{}{name}", copy_folder(id, revision)))?)
    }

    /// The raw entries of the copy of `id` at `revision`, to carry into another file.
    pub fn copy(&mut self, id: DocumentId, revision: &ContentHash) -> Result<Option<RefCopy>, FileError> {
        let folder = copy_folder(id, revision);
        let names: Vec<String> = self.package.names().into_iter().filter(|n| n.starts_with(&folder)).collect();
        if names.is_empty() {
            return Ok(None);
        }
        let mut entries = Vec::with_capacity(names.len());
        for n in names {
            let bytes = self.package.read(&n)?.unwrap_or_default();
            entries.push((n[folder.len()..].to_owned(), bytes.into()));
        }
        Ok(Some(RefCopy { document: id, revision: revision.clone(), entries }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::path::{OccurrencePath, SourceId};
    use crate::placement::Placement;
    use crate::schema::FORMAT;
    use crate::schema::PatternRule;
    use glam::DVec3;
    use soliddraft_document::DocRef;

    fn sample(components: usize) -> (Assembly, DocumentId, ContentHash) {
        let part = DocumentId::new();
        let rev = ContentHash::of_bytes(b"part rev");
        let mut a = Assembly::new("Rack");
        let s = a.add_source(DocRef::new(part, DocKind::Part, "parts/p.dwprt", rev.clone()));
        for i in 0..components {
            a.add_component(s, Placement::translation(DVec3::new(i as f64 * 10.0, 0.0, 0.0)));
        }
        if components > 0 {
            a.components[0].name = Some("First".into());
            a.add_pattern(
                vec![ComponentId(2)],
                PatternRule::Linear { direction: [0.0, 1.0, 0.0], spacing: 5.0, count: 3, second: None },
            );
        }
        (a, part, rev)
    }

    #[test]
    fn small_assemblies_round_trip_with_their_copies() {
        let (a, part, rev) = sample(3);
        let id = DocumentId::new();
        let copy = RefCopy::part(part, rev.clone(), &DisplayMesh::cuboid(DVec3::ZERO, DVec3::ONE), "test");
        let bytes = a.to_bytes(id, Some("test 1".into()), std::slice::from_ref(&copy)).unwrap();
        assert_eq!(a.to_bytes(id, Some("test 1".into()), std::slice::from_ref(&copy)).unwrap(), bytes, "deterministic");
        let p = AssemblyPackage::from_bytes(bytes).unwrap();
        assert_eq!(**p.assembly(), a);
        assert_eq!(p.id(), id);
        assert_eq!(p.manifest().semantic_hash, a.semantic_hash());
        assert_eq!(p.manifest().references.len(), 1);
        assert_eq!(p.copies(), vec![(part, rev.clone())]);
        let mut r = p.reader();
        let (mesh, made_by) = r.display_mesh(part, &rev).unwrap().unwrap();
        assert_eq!((mesh.triangle_count(), made_by.as_str()), (12, "test"));
        assert!(r.display_mesh(part, &ContentHash::of_bytes(b"other")).unwrap().is_none());
        assert_eq!(r.copy(part, &rev).unwrap().unwrap(), copy);
        assert!(p.manifest().sections.iter().all(|s| s.name != PLACEMENTS));
    }

    #[test]
    fn draftwell_assemblies_open_and_save_with_soliddraft_prefixes() {
        let (a, ..) = sample(3);
        let id = DocumentId::new();
        let mut m = a.manifest(id, None, false);
        m.envelope = "draftwell-document/1".into();
        m.format = "draftwell-assembly/1".into();
        m.writer = "draftwell 0.1.0".into();
        let truth = String::from_utf8(a.truth_entries().json.to_vec())
            .unwrap()
            .replace("soliddraft-assembly/1", "draftwell-assembly/1");
        let bytes = manifest::write_package(&m, &[Entry::new(ASSEMBLY, truth.as_bytes())]).unwrap();
        let old = AssemblyPackage::from_bytes(bytes).unwrap();
        assert_eq!(old.id(), id);
        assert_eq!(**old.assembly(), a);
        assert_eq!(old.assembly().semantic_hash(), m.semantic_hash);
        let bytes = old.assembly().to_bytes(id, None, &[]).unwrap();
        let mut saved = Package::from_bytes(&bytes).unwrap();
        assert_eq!(saved.manifest().unwrap().envelope, manifest::ENVELOPE);
        assert_eq!(saved.manifest().unwrap().format, FORMAT);
        let truth: Value = serde_json::from_slice(&saved.read(ASSEMBLY).unwrap().unwrap()).unwrap();
        assert_eq!(truth["format"], FORMAT);
        let tag = format!("draftwell-assembly/{}", crate::schema::NEWEST_FORMAT + 1);
        let newer = truth.to_string().replace(FORMAT, &tag);
        assert!(matches!(Assembly::from_truth(newer.as_bytes(), None), Err(FileError::Format { .. })));
    }

    /// Only a rigid sub-assembly is marked, and the format says marks are kept. A file with no
    /// mark, older than they are, has none rigid and keeps its bytes. The first files with modes
    /// marked the flexible ones instead: there every other sub-assembly is rigid.
    #[test]
    fn sub_assembly_modes_read_from_files_of_every_age() {
        let mut a = Assembly::new("Rack");
        let sub = DocRef::new(DocumentId::new(), DocKind::Assembly, "sub.dwasm", ContentHash::of_bytes(b"rev"));
        let source = a.add_source(sub);
        let [one, two] = [0.0, 5.0].map(|x| a.add_component(source, Placement::translation(DVec3::X * x)));
        let modes = |a: &Assembly| a.components.iter().map(|c| c.rigid).collect::<Vec<_>>();
        let read = |v: &Value| Assembly::from_truth(v.to_string().as_bytes(), None).unwrap();
        let written: Value = serde_json::from_slice(&a.truth_entries().json).unwrap();
        assert_eq!((written["format"].as_str(), modes(&read(&written))), (Some(MODES_FORMAT), vec![true, true]));

        let mut old = written.clone();
        old["format"] = FORMAT.into();
        for c in old["components"].as_array_mut().unwrap() {
            c.as_object_mut().unwrap().remove("rigid");
        }
        let opened = read(&old);
        assert_eq!(modes(&opened), [false, false]);
        assert_eq!(serde_json::from_slice::<Value>(&opened.truth_entries().json).unwrap(), old);

        let mut early = old.clone();
        early["components"][1]["flexible"] = true.into();
        assert_eq!(modes(&read(&early)), [true, false]);
        let mut nested = old;
        let inner = OccurrencePath::from(two).child(crate::path::Step::component(ComponentId(7)));
        nested["overrides"] = serde_json::json!([{ "path": inner, "flexible": false }]);
        assert_eq!(modes(&read(&nested)), [true, true]);
        assert!(a.component(one).is_some_and(|c| c.rigid));
    }

    #[test]
    fn a_truth_that_is_not_json_is_damage_and_one_without_a_tag_says_so() {
        // Text that is not JSON is not "a file of another format".
        for text in ["", "{ not json", "\u{0}\u{0}"] {
            assert!(matches!(Assembly::from_truth(text.as_bytes(), None), Err(FileError::Json(_))), "{text:?}");
        }
        // A tagless truth is refused as one, in words, not with a blank where the tag goes.
        let untagged = Assembly::from_truth(br#"{"name": "x"}"#, None).unwrap_err();
        assert!(matches!(untagged, FileError::Format { .. }), "{untagged}");
        assert!(untagged.to_string().contains("the file has no format tag"), "{untagged}");
        // A newer number, and one below the newest kept for a feature that is not here.
        for number in [crate::schema::NEWEST_FORMAT + 1, crate::schema::RESERVED_FORMAT] {
            let tag = format!("soliddraft-assembly/{number}");
            let mut truth: Value = serde_json::from_slice(&Assembly::new("Rig").truth_entries().json).unwrap();
            truth["format"] = tag.clone().into();
            let refused = Assembly::from_truth(truth.to_string().as_bytes(), None).unwrap_err();
            assert!(refused.to_string().starts_with(&format!("the file is {tag}, this version reads")), "{refused}");
        }
    }

    #[test]
    fn large_assemblies_keep_unnamed_components_in_placements_bin() {
        let (mut a, ..) = sample(bulk::BULK_THRESHOLD + 5);
        a.components[3].hidden = true;
        let truth = a.truth_entries();
        let json: Value = serde_json::from_slice(&truth.json).unwrap();
        assert_eq!(json["components"].as_array().unwrap().len(), 1, "only the named one");
        assert!(truth.bulk.is_some());
        let bytes = a.to_bytes(DocumentId::new(), None, &[]).unwrap();
        let p = AssemblyPackage::from_bytes(bytes).unwrap();
        assert_eq!(**p.assembly(), a);
        assert!(p.manifest().sections.iter().any(|s| s.name == PLACEMENTS && s.required));
        let back = Assembly::from_truth(&truth.json, truth.bulk.as_deref()).unwrap();
        assert_eq!(back, a);
    }

    #[test]
    fn missing_required_placements_are_rejected() {
        let (mut a, ..) = sample(bulk::BULK_THRESHOLD + 5);
        a.components[0].name = None;
        a.patterns.clear();
        let bytes = a.to_bytes(DocumentId::new(), None, &[]).unwrap();
        let mut package = Package::from_bytes(&bytes).unwrap();
        assert!(package.read(PLACEMENTS).unwrap().is_some());
        let manifest = package.manifest().unwrap().clone();
        assert!(manifest.sections.iter().any(|s| s.name == PLACEMENTS && s.required));
        let json = package.read(ASSEMBLY).unwrap().unwrap();
        let damaged = manifest::write_package(&manifest, &[Entry::new(ASSEMBLY, json)]).unwrap();
        let path = std::env::temp_dir().join(format!("missing-placements-{}.dwasm", manifest.id));
        std::fs::write(&path, damaged).unwrap();
        let opened = AssemblyPackage::open(&path);
        std::fs::remove_file(path).unwrap();
        let error = opened.err().expect("missing required placements must not open an empty assembly");
        assert!(error.to_string().contains("placements.bin"), "{error}");
        assert!(error.to_string().contains("required entry is missing"), "{error}");
    }

    #[test]
    fn unreadable_required_placements_are_rejected() {
        let (a, ..) = sample(bulk::BULK_THRESHOLD + 5);
        let manifest = a.manifest(DocumentId::new(), None, false);
        let truth = a.truth_entries();
        let mut bytes = manifest::write_package(
            &manifest,
            &[Entry::new(ASSEMBLY, &*truth.json), Entry::stored(PLACEMENTS, &**truth.bulk.as_ref().unwrap())],
        )
        .unwrap();
        let start = bytes.windows(4).position(|w| w == b"DWPL").unwrap();
        bytes[start] ^= 0xff;
        let error = AssemblyPackage::from_bytes(bytes).err().expect("corrupt placements must not open");
        assert!(error.to_string().contains("placements.bin"), "{error}");
        assert!(error.to_string().contains("could not read it"), "{error}");
    }

    #[test]
    fn hiding_and_renaming_change_the_revision_and_not_the_geometry() {
        for n in [3, bulk::BULK_THRESHOLD + 2] {
            let (a, ..) = sample(n);
            let mut hidden = a.clone();
            hidden.components[1].hidden = true;
            hidden.name = "Renamed".into();
            hidden.sources[0].document.path = "elsewhere/p.dwprt".into();
            assert_ne!(hidden.semantic_hash(), a.semantic_hash());
            assert_eq!(hidden.geometry_hash(), a.geometry_hash(), "{n} components");
            let mut moved = a.clone();
            moved.components[1].placement = Placement::translation(DVec3::new(1.0, 2.0, 3.0));
            assert_ne!(moved.geometry_hash(), a.geometry_hash());
        }
    }

    #[test]
    fn configurations_and_explode_steps_leave_the_geometry_hash() {
        let (mut a, ..) = sample(2);
        let (geometry, revision) = (a.geometry_hash(), a.semantic_hash());
        a.add_configuration("Open").unwrap();
        assert_eq!(a.geometry_hash(), geometry, "an inactive configuration shapes nothing");
        let id = a.take_configured_id();
        let first = a.components[0].id;
        a.explode.push(crate::configuration::ExplodeStep {
            id,
            occurrences: vec![crate::path::OccurrencePath::root().child(crate::path::Step::component(first))],
            direction: [0.0, 0.0, 1.0],
            distance: 30.0,
        });
        a.validate().unwrap();
        assert_eq!(a.geometry_hash(), geometry, "an explode step shapes nothing");
        assert_ne!(a.semantic_hash(), revision, "both are part of the revision");
    }

    #[test]
    fn the_revision_ignores_the_format_tag() {
        let (a, ..) = sample(2);
        let mut v = serde_json::to_value(&a).unwrap();
        v["format"] = "soliddraft-assembly/1.1".into();
        let b = Assembly::from_truth(serde_json::to_string(&v).unwrap().as_bytes(), None).unwrap();
        assert_eq!(b.semantic_hash(), a.semantic_hash());
        v["format"] = format!("soliddraft-assembly/{}", crate::schema::NEWEST_FORMAT + 1).into();
        assert!(matches!(
            Assembly::from_truth(serde_json::to_string(&v).unwrap().as_bytes(), None),
            Err(FileError::Format { .. })
        ));
    }

    #[test]
    fn inconsistent_files_are_refused() {
        let (mut a, ..) = sample(2);
        a.components.push(Component::new(ComponentId(50), SourceId(77), Placement::IDENTITY));
        a.next_id = 51;
        assert!(matches!(a.to_bytes(DocumentId::new(), None, &[]), Err(FileError::Invalid(_))));
    }
}

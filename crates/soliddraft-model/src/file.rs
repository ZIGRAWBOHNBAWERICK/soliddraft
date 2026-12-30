//! Native part files.
//!
//! A part file (`.dwprt`) is a document envelope (see `soliddraft-document`) with two
//! entries:
//!
//! - `manifest.json`: the part's id, kind and format, the application and kernel that
//!   wrote it, its semantic hash (the revision drawings and assemblies pin) and its
//!   geometry hash, and its sections.
//! - `part.json`: the truth. The format tag (`soliddraft-part/2`, `/3` for explicit
//!   body identities, `/4` from development builds that wrote extrusion options or the
//!   first part options or Hole Wizard features, `/5` for parameter, configuration and
//!   appearance data, `/6` for extrusion options, `/7` for Hole Wizard features,
//!   `/8` for graded wall thickness, `/9` for slots, stepped holes, grid patterns,
//!   fillet setback fits and faces replaced onto a plane, `/10` for wraps and fills,
//!   `/11` for offset paths, `/13` for sheet metal, `/15` for a part that keeps its script,
//!   `/16` for references to other parts of an assembly, `/17` for bodies read from a
//!   file, `/18` for one its import turns or moves, `/19` for threads on shafts and turned cuts,
//!   `/20` for sketches attached to the part, or `/21` for a parting plane and the features
//!   built from it), the part's name and units, every feature in tree order with its
//!   parameters, sketch and persistent references, the rollback bar and the next free feature id, and when it has them
//!   the part's text properties and its material and appearance assignments with copies
//!   of what they use (see [`materials`](crate::materials)). It never holds kernel ids or
//!   geometry the kernel computes, so it rebuilds on any backend.
//! - `readings.json`, when a body is read from a file the part holds: what the reader made
//!   of the file, and the name the part gives each of its faces, by feature id (see
//!   [`import_record`](crate::import_record)). A required section, since references need
//!   the names, and outside both hashes, since a reading changes with the reader and not
//!   with the part.
//! - `settings.json`, when any setting differs from its default: viewport quality,
//!   export accuracy and whether to save display data (see `soliddraft-tessellation`).
//!   It is an optional section outside both hashes, so a quality change never gives the
//!   part a new revision. A reader that cannot read it opens the part with the default
//!   settings.
//! - `view.json`, when the user showed or hid anything: the features, reference planes
//!   and origin axes chosen, by id (see [`view`](crate::view)). An optional section
//!   outside both hashes, like the settings; a reader that cannot read it opens the part
//!   with every item at its default.
//! - `saved-views.json`, when the part has named PMI views: their order, camera poses
//!   and visible PMI item IDs. Optional, outside both hashes.
//! - `cache/mesh/coarse.bin` and `cache/mesh/standard.bin`, when the settings save
//!   display data and the part has a body: its meshes at two display levels, so it can
//!   be shown without a rebuild (see [`display`](crate::display)). Optional, outside both
//!   hashes.
//! - `thumbnail.png`, when the app saved the part with one: a small picture of the part
//!   for a start page or a file browser. Optional, outside both hashes.
//!
//! Files from before the envelope (`.dwpart`, `soliddraft-part/1`) hold the same truth
//! as `recipe.json` beside a `meta.json`. They still open, with an id derived from their
//! content, and are written in the current format when saved.
//!
//! Writing is deterministic: the same document always gives the same bytes, so saving
//! an opened file reproduces it exactly. Floating-point values round-trip bit for bit.
//! The format's major version is the number after the slash; a file with a newer major
//! version, or with a required section this version does not know, is refused rather
//! than misread. A file of a format after `/11` also has a section named after it, so that
//! releases which do not read it say that it needs a newer SolidDraft.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use soliddraft_document::hash::canonical_json;
use soliddraft_document::manifest::{self, Entry, LEGACY_PART_TRUTH, Manifest, Package, Section};
use soliddraft_document::{
    ConfigurationId, ContentHash, DocKind, DocumentId, EnvelopeError,
    kind::{format_major, found_tag},
};
use soliddraft_kernel_api::{BackendInfo, ImportFormat, Kernel};

use soliddraft_materials::Snapshots;
use soliddraft_tessellation::{Settings, settings};

use crate::configs::{DEFAULT_ROW, PART_NUMBER};
use crate::display;
use crate::document::{Document, PartView};
use crate::feature::{DatumPlane, Feature, FeatureId};
use crate::import_record::{Readings, reads_files};
use crate::materials::{AppearanceAssignment, AppearanceTarget, MaterialAssignment, PartMaterials};
use crate::source::{Named, SourceBytes, Sources, by_hash, kept_value, named_value, read_kept};
use crate::view::{self, Visibility};

pub mod saved_view;

/// The format for a part using the original document envelope.
pub const FORMAT: &str = "soliddraft-part/2";
/// Parts with explicit body identities require this version.
pub const MULTIBODY_FORMAT: &str = "soliddraft-part/3";
/// Parts that hold formulas, parameter comments, configuration suppression, body
/// materials and appearances, or display states require this version.
pub const PART_OPTIONS_FORMAT: &str = "soliddraft-part/5";
/// Parts whose extrusions start off their sketch plane, go a second direction, are thin
/// or use chosen contours require this version, which also reads everything before it.
/// An older reader would drop those choices and build a different part, so it must refuse.
pub const OPTIONS_FORMAT: &str = "soliddraft-part/6";
const OPTIONS_VERSION: u32 = 6;
/// Parts with Hole Wizard features (position sketches, standards, end conditions, options)
/// require this version, which also reads everything before it.
pub const HOLE_WIZARD_FORMAT: &str = "soliddraft-part/7";
const HOLE_WIZARD_VERSION: u32 = 7;
/// Parts with a graded thickness in Shell or Thicken require this version.
pub const GRADED_WALL_FORMAT: &str = "soliddraft-part/8";
const GRADED_WALL_VERSION: u32 = 8;
/// Parts with slots, stepped holes, grid patterns or left-out copies, fillet setback
/// fits or faces replaced onto a plane require this version. An older reader would drop
/// the stages, rows, left-out copies or fit and build a different part, so it must refuse.
pub const SLOTS_AND_GRIDS_FORMAT: &str = "soliddraft-part/9";
const SLOTS_AND_GRIDS_VERSION: u32 = 9;
/// Parts with a wrap or a fill require this version. An older reader does not know either.
pub const SURFACE_TOOLS_FORMAT: &str = "soliddraft-part/10";
const SURFACE_TOOLS_VERSION: u32 = 10;
/// Parts with an offset path require this version. An older reader does not know a
/// path's offset.
pub const OFFSET_PATHS_FORMAT: &str = "soliddraft-part/11";
const OFFSET_PATHS_VERSION: u32 = 11;
/// Written for a part that is the opposite hand of another, which versions before it do
/// not know. An opposite hand with flanges is written as [`SHEET_METAL_FORMAT`], which
/// holds both.
pub const OPPOSITE_HAND_FORMAT: &str = "soliddraft-part/12";
/// Parts with a base flange or edge flanges require this version. An older reader does
/// not know either.
pub const SHEET_METAL_FORMAT: &str = "soliddraft-part/13";
const SHEET_METAL_VERSION: u32 = 13;
/// Parts that kept one copy of an imported file's evidence for the bodies that shared it.
/// They still open, and save as [`READINGS_FORMAT`].
pub const SHARED_EVIDENCE_FORMAT: &str = "soliddraft-part/14";
const SHARED_EVIDENCE_VERSION: u32 = 14;
/// Parts that keep the script that made them require this version. An older reader would
/// change the part and leave its script behind.
pub const SCRIPT_FORMAT: &str = "soliddraft-part/15";
const SCRIPT_VERSION: u32 = 15;
/// Parts whose sketches take curves from other parts of an assembly, or a plane kept with
/// what finds it again, require this version, which also reads everything before it. An
/// older reader would look for the other part's edges in this one.
pub const IN_CONTEXT_FORMAT: &str = "soliddraft-part/16";
const IN_CONTEXT_VERSION: u32 = 16;
/// Parts with an imported body or a fitted scan require this version, which also reads
/// everything before it: what the reader made of the file is kept beside the features, with
/// the names of the file's faces by their numbers in it.
pub const READINGS_FORMAT: &str = "soliddraft-part/17";
const READINGS_VERSION: u32 = 17;
/// Parts with an import that turns or moves its solid require this version, which also reads
/// everything before it. An older reader would put the solid where its file has it.
pub const IMPORT_POSE_FORMAT: &str = "soliddraft-part/18";
const IMPORT_POSE_VERSION: u32 = 18;
/// Parts with the mark of a thread on a shaft, or with a turned cut, require this version,
/// which also reads everything before it. An older reader does not know the one, and would
/// add what the other takes away.
pub const THREAD_MARK_FORMAT: &str = "soliddraft-part/19";
const THREAD_MARK_VERSION: u32 = 19;
/// Parts with a sketch whose relations name edges or corners of the part require this
/// version, which also reads everything before it. An older reader would draw those edges as
/// lines of the sketch, and does not know a corner.
pub const PART_RELATIONS_FORMAT: &str = "soliddraft-part/20";
const PART_RELATIONS_VERSION: u32 = 20;
/// Parts that name anything of the plastic part tools, or a number that came with them such
/// as a driven taper, require this version, which also reads everything before it. An older
/// reader knows none of those names.
pub const PLASTIC_FORMAT: &str = "soliddraft-part/21";
const PLASTIC_VERSION: u32 = 21;
/// Parts with a display state that draws hidden edges require this version, which also reads
/// everything before it. An older reader does not know that way of drawing.
pub const HIDDEN_EDGES_FORMAT: &str = "soliddraft-part/22";
const HIDDEN_EDGES_VERSION: u32 = 22;
/// Parts with a freeform solid, or a name of one of its faces, require this version, which
/// also reads everything before it. An older reader does not know a cage.
pub const FORM_FORMAT: &str = "soliddraft-part/23";
const FORM_VERSION: u32 = 23;
/// Development builds wrote extrusion options, the first part options or Hole Wizard
/// features under this tag. All still open: each is read by what it holds.
const EARLY_OPTIONS_FORMAT: &str = "soliddraft-part/4";
const EARLY_OPTIONS_VERSION: u32 = 4;
/// The newest part major version this reader accepts.
pub const NEWEST_FORMAT: u32 = FORM_VERSION;
/// The format tag of part files from before the document envelope.
pub const LEGACY_FORMAT: &str = "soliddraft-part/1";
/// The file name extension parts are saved under.
pub const EXTENSION: &str = soliddraft_document::PART_EXTENSION;
/// The extension of part files from before the envelope, which still open.
pub const LEGACY_EXTENSION: &str = soliddraft_document::LEGACY_PART_EXTENSION;

/// The truth entry.
const PART: &str = "part.json";
/// The entry for what readers made of the files the part holds.
const READINGS: &str = "readings.json";

/// Why a part file could not be written or read.
#[derive(Debug, thiserror::Error)]
pub enum FileError {
    /// Reading or writing the file failed.
    #[error("{0}")]
    Io(#[from] std::io::Error),
    /// The file is not a zip archive, or an entry is missing.
    #[error("not a SolidDraft part file: {0}")]
    Archive(String),
    /// `part.json` is not valid.
    #[error("the part's recipe is not valid: {0}")]
    Json(#[from] serde_json::Error),
    /// The format tag is not one this version reads.
    #[error(
        "the file {}, this version reads {FORM_FORMAT}, {HIDDEN_EDGES_FORMAT}, {PLASTIC_FORMAT}, {PART_RELATIONS_FORMAT}, {THREAD_MARK_FORMAT}, {IMPORT_POSE_FORMAT}, {READINGS_FORMAT}, {IN_CONTEXT_FORMAT}, {SCRIPT_FORMAT}, {SHARED_EVIDENCE_FORMAT}, {SHEET_METAL_FORMAT}, {OPPOSITE_HAND_FORMAT}, {OFFSET_PATHS_FORMAT}, {SURFACE_TOOLS_FORMAT}, {SLOTS_AND_GRIDS_FORMAT}, {GRADED_WALL_FORMAT}, {HOLE_WIZARD_FORMAT}, {OPTIONS_FORMAT}, {PART_OPTIONS_FORMAT}, {EARLY_OPTIONS_FORMAT}, {MULTIBODY_FORMAT}, {FORMAT} and {LEGACY_FORMAT}",
        found_tag(.found)
    )]
    Format {
        /// The tag in the file.
        found: String,
    },
    /// The file needs a newer SolidDraft, or is another kind of document.
    #[error("{0}")]
    Unsupported(String),
    /// The recipe parses but is inconsistent.
    #[error("the part's recipe is inconsistent: {0}")]
    Invalid(String),
    /// The part was not written, because the file would not open as the part is now.
    #[error("{0}")]
    WouldNotOpen(String),
}

impl From<EnvelopeError> for FileError {
    fn from(e: EnvelopeError) -> FileError {
        match e {
            EnvelopeError::Io(e) => FileError::Io(e),
            EnvelopeError::Archive(e) => FileError::Archive(e.to_string()),
            EnvelopeError::Json(e) => FileError::Json(e),
            EnvelopeError::Unsupported(m) => FileError::Unsupported(m),
        }
    }
}

fn first_body_id() -> u32 {
    1
}
fn is_first_body_id(id: &u32) -> bool {
    *id == 1
}

/// `part.json`, and `recipe.json` before the envelope.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Recipe {
    format: String,
    name: String,
    units: Units,
    features: Vec<Feature>,
    /// The table of format 14, which [`Readings::from_earlier`] reads.
    #[serde(default, skip_serializing, rename = "import_evidence")]
    _import_evidence: serde::de::IgnoredAny,
    #[serde(default, skip_serializing_if = "crate::values::Values::is_empty")]
    values: crate::values::Values,
    #[serde(default, skip_serializing_if = "crate::configs::Configurations::is_empty")]
    configurations: crate::configs::Configurations,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    properties: crate::configs::Properties,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    datum_names: BTreeMap<DatumPlane, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rollback: Option<FeatureId>,
    next_feature: u32,
    #[serde(default = "first_body_id", skip_serializing_if = "is_first_body_id")]
    next_body: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    material: Vec<MaterialAssignment>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    appearances: Vec<AppearanceAssignment>,
    #[serde(default, skip_serializing_if = "Snapshots::is_empty")]
    snapshots: Snapshots,
    #[serde(default, skip_serializing_if = "crate::pmi::PartPmi::is_empty")]
    pmi: crate::pmi::PartPmi,
    #[serde(default, skip_serializing_if = "soliddraft_document::display_state::DisplayStates::is_empty")]
    display_states: soliddraft_document::display_state::DisplayStates<crate::materials::PartDisplay>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    opposite_of: Option<crate::OppositeHand>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    script: Option<crate::PartScript>,
    /// The edits that script does not say yet.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    unsaid_edits: Vec<crate::script::UnsaidEdit>,
    /// The files the features above name by hash, which [`part_text`] writes and
    /// [`read_recipe`] takes first.
    #[serde(default, skip_serializing, rename = "sources")]
    _sources: serde::de::IgnoredAny,
}

/// `part.json`: the recipe, then each file its features hold, once.
fn part_text(recipe: &Recipe) -> String {
    #[derive(Serialize)]
    struct Written<'a> {
        #[serde(flatten)]
        recipe: &'a Recipe,
        #[serde(skip_serializing_if = "Named::nothing")]
        sources: Named,
    }
    let write = || serde_json::to_string_pretty(&Written { recipe, sources: Named });
    by_hash(Sources::default(), write).0.expect("a recipe always serialises") + "\n"
}

/// The recipe of a `part.json`, its features sharing the files of its `sources` table, which
/// is taken out of `probe`, the same text as a value.
fn read_recipe(text: &str, probe: &mut Value) -> serde_json::Result<Recipe> {
    let table = probe.as_object_mut().and_then(|map| map.remove("sources"));
    let sources = table.map(Sources::deserialize).transpose()?.unwrap_or_default();
    by_hash(sources, || serde_json::from_str(text)).0
}

impl Recipe {
    /// Whether anything in it, wherever it stands, has a name that came with the plastic
    /// tools: a feature, a face of one, a number a formula drives, or a script's command.
    fn names_plastic(&self) -> bool {
        self.holds_name(crate::plastic::is_new_name)
    }

    /// Whether anything in it names a freeform shape or one of its faces. A face's name
    /// outlives its shape, in a feature that waits for repair or an appearance.
    fn names_form(&self) -> bool {
        self.holds_name(|key, word| matches!(key, "type" | "kind") && word == "form")
    }

    /// Whether any key and word written anywhere in it pass `new`.
    fn holds_name(&self, new: fn(&str, &str) -> bool) -> bool {
        fn named(value: &Value, new: fn(&str, &str) -> bool) -> bool {
            match value {
                Value::Object(held) => held.iter().any(|(key, value)| match value {
                    Value::String(word) => new(key, word),
                    other => named(other, new),
                }),
                Value::Array(held) => held.iter().any(|value| named(value, new)),
                _ => false,
            }
        }
        fn read(part: &impl Serialize, new: fn(&str, &str) -> bool) -> bool {
            named_value(part).is_ok_and(|value| named(&value, new))
        }
        // An import and a scan hold a whole file and name nothing.
        let holds_file =
            |f: &Feature| matches!(f.kind, crate::FeatureKind::ImportStep(_) | crate::FeatureKind::Scan(_));
        self.features.iter().filter(|f| !holds_file(f)).any(|f| read(f, new))
            || read(&self.values, new)
            || read(&self.configurations, new)
            || read(&self.pmi, new)
            || read(&self.material, new)
            || read(&self.appearances, new)
            || read(&self.display_states, new)
            || read(&self.opposite_of, new)
            || read(&self.script, new)
            || read(&self.unsaid_edits, new)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Units {
    /// Millimetres and degrees.
    Mm,
}

/// An immutable file snapshot without kernel bodies, meshes or undo history.
/// Capturing it only copies document data; encoding and hashing can run on a worker.
pub struct Snapshot {
    id: DocumentId,
    recipe: Recipe,
    readings: Option<Value>,
    settings: Settings,
    view: PartView,
    backend: BackendInfo,
    stated_revision: Option<(ContentHash, ContentHash)>,
    called: Option<crate::StatedName>,
}

impl Snapshot {
    /// Encodes a recovery copy and returns the manifest describing those exact bytes.
    /// Display data and thumbnails are deliberately absent.
    pub fn encode(&self) -> Result<(Manifest, Vec<u8>), FileError> {
        let truth = named_value(&self.recipe)?;
        let mut m = part_manifest(self.id, &self.backend, &truth, self.readings.is_some(), &self.settings, &self.view);
        m.semantic_hash = as_stated(m.semantic_hash, &self.stated_revision);
        m.called.clone_from(&self.called);
        let mut entries = vec![Entry::new(PART, part_text(&self.recipe).into_bytes())];
        entries.extend(readings_entry(self.readings.as_ref())?);
        entries.extend(optional_entries(&self.settings, &self.view)?);
        let bytes = manifest::write_package(&m, &entries)?;
        Ok((m, bytes))
    }
}

impl Document {
    /// Copies the data a recovery file needs without serializing it or retaining builds.
    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            id: self.id,
            recipe: self.recipe(),
            readings: self.readings_value(),
            settings: self.settings.clone(),
            view: self.view.clone(),
            backend: self.kernel.backend(),
            stated_revision: self.stated_revision.clone(),
            called: self.called_in(None),
        }
    }

    fn recipe(&self) -> Recipe {
        let mut recipe = self.content();
        // Newest first: a newer format reads everything an older one holds.
        if recipe.names_form() {
            recipe.format = FORM_FORMAT.into();
        } else if recipe.format != HIDDEN_EDGES_FORMAT && recipe.names_plastic() {
            recipe.format = PLASTIC_FORMAT.into();
        }
        recipe
    }

    /// The recipe with a format that leaves out whether it names anything of the plastic part
    /// tools or a freeform shape. To tell that takes writing all of it out once more, and a hash does not count the
    /// format.
    fn content(&self) -> Recipe {
        let cut_faces_named =
            self.stored_face_refs().iter().any(|(_, r)| r.generator == crate::reference::Generator::Cut);
        let unsaid_edits = self.unsaid();
        let holds = |needs: fn(&[Feature]) -> bool| {
            needs(&self.features) || unsaid_edits.iter().any(|edit| needs(&edit.before.features))
        };
        let hidden_edges = self.materials.display_states.draws_hidden_edges();
        let format = if hidden_edges {
            HIDDEN_EDGES_FORMAT
        } else if holds(crate::sketch_links::needs_format) {
            PART_RELATIONS_FORMAT
        } else if holds(uses_thread_marks) {
            THREAD_MARK_FORMAT
        } else if holds(uses_import_poses) {
            IMPORT_POSE_FORMAT
        } else if holds(reads_files) {
            READINGS_FORMAT
        } else if holds(crate::context::needs_format) {
            IN_CONTEXT_FORMAT
        } else if self.script.is_some() {
            SCRIPT_FORMAT
        } else if uses_sheet_metal(&self.features) {
            SHEET_METAL_FORMAT
        } else if self.opposite_of.is_some() {
            OPPOSITE_HAND_FORMAT
        } else if uses_offset_paths(&self.features) {
            OFFSET_PATHS_FORMAT
        } else if uses_surface_tools(&self.features) || cut_faces_named {
            SURFACE_TOOLS_FORMAT
        } else if uses_slots_and_grids(&self.features) {
            SLOTS_AND_GRIDS_FORMAT
        } else if uses_graded_walls(&self.features) {
            GRADED_WALL_FORMAT
        } else if let Some(tag) = feature_options_after(&self.features, EARLY_OPTIONS_VERSION) {
            tag
        } else if self.values.uses_formula_settings()
            || self.configurations.uses_formula_settings()
            || has_extended_styles(&self.materials)
        {
            PART_OPTIONS_FORMAT
        } else if self.next_body > 1 {
            MULTIBODY_FORMAT
        } else {
            FORMAT
        };
        Recipe {
            format: format.into(),
            name: self.name.clone(),
            units: Units::Mm,
            features: self.features.clone(),
            _import_evidence: Default::default(),
            values: self.values.for_file(self.configurations.holds_formulas()),
            configurations: self.configurations.clone(),
            properties: self.properties.clone(),
            datum_names: self.datum_names.clone(),
            rollback: self.saved_rollback(),
            next_feature: self.next_id,
            next_body: self.next_body,
            material: self.materials.material.clone(),
            appearances: self.materials.appearances.clone(),
            snapshots: self.materials.snapshots.clone(),
            pmi: self.pmi.clone(),
            display_states: self.materials.display_states.clone(),
            opposite_of: self.opposite_of.clone(),
            script: self.filed_script(),
            unsaid_edits,
            _sources: Default::default(),
        }
    }

    /// The part's `part.json`: features, parameters and references, no kernel state.
    pub fn part_json(&self) -> String {
        part_text(&self.recipe())
    }

    /// The part's truth as JSON, what its hashes are computed over. It names each imported
    /// file by its hash and leaves the bytes out.
    pub fn truth(&self) -> Value {
        named_value(&self.recipe()).expect("a recipe always serialises")
    }

    /// The truth to hash, whose format may be another than [`Self::truth`] gives.
    pub(crate) fn hashed_truth(&self) -> Value {
        named_value(&self.content()).expect("a recipe always serialises")
    }

    /// The part's revision: BLAKE3 over its canonical truth, unsaved edits included.
    /// Equal while nothing about the part changed, and again once a change is undone; a drawing or
    /// assembly pins it.
    pub fn semantic_hash(&self) -> ContentHash {
        as_stated(revision_hash(self.hashed_truth()), &self.stated_revision)
    }

    /// The hash of what decides the part's shape: the truth without the part's and
    /// features' names, value expressions, text properties, repair-prompt labels, provenance, material, appearances,
    /// manufacturing information
    /// and the unused feature-id counter. Renaming a feature changes
    /// the semantic hash and not this one.
    pub fn geometry_hash(&self) -> ContentHash {
        shape_hash(self.hashed_truth())
    }

    /// The part's manifest as this version writes it.
    pub fn manifest(&self) -> Manifest {
        self.manifest_for(&Extras::default())
    }

    fn manifest_for(&self, extras: &Extras<'_>) -> Manifest {
        let readings = self.readings_value().is_some();
        let mut m = part_manifest(self.id, &self.kernel.backend(), &self.truth(), readings, &self.settings, &self.view);
        m.semantic_hash = as_stated(m.semantic_hash, &self.stated_revision);
        m.called = self.called_in(extras.saved_as);
        if self.saves_display_data(extras) {
            m.sections.push(Section::optional(display::FOLDER));
        }
        if extras.thumbnail.is_some() {
            m.sections.push(Section::optional(manifest::THUMBNAIL));
        }
        m
    }

    /// What a file of the part says it is called, saved as `stem` or, written again where
    /// it is, as it was saved before. A standard part states its name and size whoever
    /// writes the file; a save under another name takes that name instead.
    pub(crate) fn called_in(&self, stem: Option<&str>) -> Option<crate::StatedName> {
        let stated = self.script().and_then(crate::PartScript::stated_name);
        match stem.or_else(|| self.called.as_ref().map(|called| called.name.as_str())) {
            Some(stem) => Some(stated.filter(|s| s.names_file(stem)).unwrap_or_else(|| crate::StatedName::saved(stem))),
            None => stated,
        }
    }

    /// True when saving writes display data: the settings ask for it, the save does not
    /// leave it out and the body's rebuild matches the current definitions.
    fn saves_display_data(&self, extras: &Extras<'_>) -> bool {
        self.settings.save_display_data && !extras.no_display_data && !self.is_dirty() && !self.live_bodies().is_empty()
    }

    /// The part file's bytes. With display data on, the part is tessellated at its
    /// coarse and standard levels; a kernel that cannot do it leaves the data out
    /// rather than failing the save.
    pub fn to_bytes(&self) -> Result<Vec<u8>, FileError> {
        self.to_bytes_with(&Extras::default())
    }

    /// The part file's bytes, with what `extras` adds or leaves out.
    pub fn to_bytes_with(&self, extras: &Extras<'_>) -> Result<Vec<u8>, FileError> {
        let mut entries = vec![Entry::new(PART, self.part_json().into_bytes())];
        entries.extend(readings_entry(self.readings_value().as_ref())?);
        entries.extend(optional_entries(&self.settings, &self.view)?);
        let mut m = self.manifest_for(extras);
        if self.saves_display_data(extras) {
            match self.display_data(&self.settings.viewport, &display::SAVED) {
                Some(Ok(data)) => {
                    for d in data {
                        entries.push(Entry::new(display::entry(d.level), d.mesh.encode(&d.made_by)));
                    }
                }
                _ => m.sections.retain(|s| s.name != display::FOLDER),
            }
        }
        if let Some(png) = extras.thumbnail {
            entries.push(Entry::stored(manifest::THUMBNAIL, png));
        }
        let bytes = manifest::write_package(&m, &entries)?;
        self.check_opens(&bytes)?;
        Ok(bytes)
    }

    /// Refuses a file that would not open as the part is now: one the reader turns away,
    /// and one whose finished body has no faces to show. A part with edits still to build
    /// is only read back.
    fn check_opens(&self, bytes: &[u8]) -> Result<(), FileError> {
        Self::from_bytes_unbuilt(bytes, self.kernel.clone())
            .map_err(|e| FileError::WouldNotOpen(format!("the file would not open again: {e}")))?;
        if self.is_dirty() {
            return Ok(());
        }
        for (_, body) in self.live_bodies() {
            if self.kernel.shared_topology(body).is_err() {
                let last = self.features.iter().rev().find(|f| self.body_after(f.id) == Some(body));
                return Err(FileError::WouldNotOpen(format!(
                    "the body {} makes cannot be shown, so the part would open without it. Change or suppress that feature, then save",
                    last.map_or("the last feature", |f| f.name.as_str())
                )));
            }
        }
        Ok(())
    }

    /// Whether opening this part may cost far more than building it did in this session. An
    /// import reads its file once and keeps the result, and a build in the background has no
    /// work limit, while an opened file pays for all of it within one. What a feature still
    /// to build, or rolled back for a view, will cost is not known.
    pub fn may_be_slow_to_open(&self) -> bool {
        self.is_dirty()
            || self.rollback != self.saved_rollback()
            || self.features.iter().any(|f| {
                !f.suppressed
                    && (matches!(f.kind, crate::FeatureKind::ImportStep(_))
                        || self.is_unfinished(f.id)
                        || self.feature_work(f.id).is_some_and(|work| work > SLOW_FEATURE_WORK))
            })
    }

    /// What is known now of what this part's saved file should open as.
    pub fn open_check(&self) -> OpenCheck {
        // Features still to build keep the status of the definitions before the edit.
        let built = Shown::built(self, self.dirty);
        // Only a part built to where its file holds the rollback bar shows the bodies the
        // file should open with.
        let whole = (!self.is_dirty() && self.rollback == self.saved_rollback()).then(|| Shown::of(self));
        OpenCheck { built, whole }
    }

    /// The first feature an ordinary rebuild ran out of work on.
    pub fn unfinished_feature(&self) -> Option<&str> {
        self.features.iter().find(|f| self.is_unfinished(f.id)).map(|f| f.name.as_str())
    }

    /// Writes the part file atomically: a failed save never leaves a half-written part.
    pub fn save(&self, path: impl AsRef<Path>) -> Result<(), FileError> {
        Ok(soliddraft_document::save_atomic(path.as_ref(), &self.to_bytes()?)?)
    }

    /// Reads a part from a file's bytes and rebuilds it on `kernel`. A file from before
    /// the envelope gets the id derived from its content.
    pub fn from_bytes(bytes: &[u8], kernel: Arc<dyn Kernel>) -> Result<Document, FileError> {
        Self::from_bytes_with_input(bytes, kernel, None, |_| {})
    }

    /// What a STEP assembly writes about a part, read without building it.
    pub fn read_step_head(
        bytes: &[u8],
        configuration: Option<&ConfigurationId>,
        kernel: Arc<dyn Kernel>,
    ) -> Result<StepHead, FileError> {
        let doc = Self::from_bytes_unbuilt(bytes, kernel)?;
        let own = doc.configurations.is_empty() && doc.rollback.is_none();
        let imports: Vec<_> = doc
            .features
            .iter()
            .map(|f| match &f.kind {
                crate::FeatureKind::ImportStep(i)
                    if !f.suppressed && i.format == ImportFormat::Step && i.pose.is_none() =>
                {
                    Some(i)
                }
                _ => None,
            })
            .collect();
        let step_file = match imports.first() {
            Some(Some(first)) if own && imports.iter().all(|i| i.is_some_and(|i| i.sha256 == first.sha256)) => {
                Some(first.source.clone())
            }
            _ => None,
        };
        let step_solids = imports.iter().flatten().map(|i| i.source_solid.clone()).collect();
        let import_names = doc
            .features
            .iter()
            .filter_map(|f| match &f.kind {
                crate::FeatureKind::ImportStep(i) => Some(i.source_name.clone()),
                _ => None,
            })
            .collect();
        // Without one asked for, the part shows the row it was saved in.
        let shown = configuration.or(doc.active_configuration());
        let painted = doc.materials.appearances.iter().any(|a| a.target == AppearanceTarget::Part);
        Ok(StepHead {
            name: doc.name.clone(),
            stated: doc.script().and_then(crate::PartScript::stated_name),
            part_number: doc.properties_in(shown).get(PART_NUMBER).cloned(),
            colour: painted.then(|| {
                let c = doc.part_appearance(shown).base_color;
                [c.r, c.g, c.b]
            }),
            step_file,
            step_solids,
            import_names,
            has_pmi: !doc.pmi.items.is_empty(),
        })
    }

    /// Loads through the ordinary parser and rebuild loop, exposing authored input
    /// once before kernel work so a crash journal does not need the source file.
    /// A matching document on the same kernel may supply retained builds. Its cache
    /// budget is preserved; exact input keys decide reuse, and trimming waits until
    /// the rebuilt tree is live. `None` always starts with a cold cache.
    pub fn from_bytes_with_input(
        bytes: &[u8],
        kernel: Arc<dyn Kernel>,
        source: Option<&Document>,
        input: impl FnOnce(&Document),
    ) -> Result<Document, FileError> {
        let mut doc = Self::from_bytes_unbuilt(bytes, kernel)?;
        input(&doc);
        if let Some(source) = source.filter(|source| source.id == doc.id && Arc::ptr_eq(&source.kernel, &doc.kernel)) {
            doc.cache.set_budget(source.cache.budget());
            doc.cache.import(&source.cache);
        }
        doc.rebuild();
        Ok(doc)
    }

    fn from_bytes_unbuilt(bytes: &[u8], kernel: Arc<dyn Kernel>) -> Result<Document, FileError> {
        let mut package = Package::from_bytes(bytes)?;
        let Some(m) = package.manifest().cloned() else {
            let text = package
                .read_text(LEGACY_PART_TRUTH)?
                .ok_or_else(|| FileError::Archive("no manifest.json or recipe.json".into()))?;
            return Self::read_truth(&text, kernel, 1, None, None);
        };
        m.check(DocKind::Part, NEWEST_FORMAT, &[PART, READINGS])?;
        let text = package.read_text(PART)?.ok_or_else(|| FileError::Archive("no part.json".into()))?;
        let saved_by = m.kernel.as_deref().and_then(|kernel| Some(kernel.split_once(' ')?.1));
        let mut doc = Self::read_truth(&text, kernel, NEWEST_FORMAT, Some(&m.format), saved_by)?;
        if m.sections.iter().any(|section| section.name == READINGS) {
            let text = package.read_text(READINGS)?.ok_or_else(|| FileError::Archive(format!("no {READINGS}")))?;
            doc.readings = Readings::from_value(serde_json::from_str(&text)?, &doc.features)?;
        }
        doc.id = m.id;
        doc.called.clone_from(&m.called);
        if reads_files(&doc.features) {
            // The records of earlier parts counted in their revision. The part has not
            // changed, so what pins that revision still finds it.
            let now = revision_hash(doc.hashed_truth());
            doc.stated_revision = (now != m.semantic_hash).then_some((now, m.semantic_hash));
        }
        if let Ok(Some(text)) = package.read_text(settings::ENTRY) {
            doc.settings = Settings::from_json(&text).unwrap_or_default();
        }
        if let Ok(Some(text)) = package.read_text(view::ENTRY) {
            doc.view.visibility = Visibility::from_json(&text).unwrap_or_default();
        }
        if let Some(text) = package.read_text(saved_view::ENTRY)? {
            doc.view.saved =
                serde_json::from_str(&text).map_err(|err| FileError::Invalid(format!("saved views: {err}")))?;
        }
        Ok(doc)
    }

    /// Reads a part from its `part.json` (or a pre-envelope `recipe.json`) text and
    /// rebuilds it on `kernel`. Without a manifest there is no recorded id, so the part
    /// gets the id derived from its content, as a pre-envelope file does.
    pub fn from_part_json(text: &str, kernel: Arc<dyn Kernel>) -> Result<Document, FileError> {
        let mut doc = Self::read_truth(text, kernel, NEWEST_FORMAT, None, None)?;
        doc.rebuild();
        Ok(doc)
    }

    /// Decodes authored truth without starting a kernel operation.
    pub(crate) fn from_part_json_unbuilt(text: &str, kernel: Arc<dyn Kernel>) -> Result<Document, FileError> {
        Self::read_truth(text, kernel, NEWEST_FORMAT, None, None)
    }

    /// Reads truth text whose format's major version is at most `newest`. `saved_by` is the
    /// version of the kernel that saved it.
    fn read_truth(
        text: &str,
        kernel: Arc<dyn Kernel>,
        newest: u32,
        manifest_format: Option<&str>,
        saved_by: Option<&str>,
    ) -> Result<Document, FileError> {
        let mut probe: Value = serde_json::from_str(text)?;
        let found = probe.get("format").and_then(|f| f.as_str()).unwrap_or_default().to_string();
        let known = |m: &u32| (1..=newest).contains(m);
        let Some(version) = format_major(&found, "soliddraft-part").filter(known) else {
            return Err(FileError::Format { found });
        };
        if let Some(tag) = manifest_format
            && format_major(tag, "soliddraft-part") != Some(version)
        {
            return Err(FileError::Invalid(format!("manifest format {tag} does not match part.json format {found}")));
        }
        let shared = probe.get("import_evidence").is_some();
        let mut recipe = read_recipe(text, &mut probe)?;
        let mut ids: Vec<FeatureId> = recipe.features.iter().map(|f| f.id).collect();
        ids.sort();
        if ids.windows(2).any(|w| w[0] == w[1]) {
            return Err(FileError::Invalid("two features share an id".into()));
        }
        if ids.last().is_some_and(|id| id.0 >= recipe.next_feature) {
            return Err(FileError::Invalid("next_feature is not above every feature id".into()));
        }
        if let Some(r) = recipe.rollback
            && !ids.contains(&r)
        {
            return Err(FileError::Invalid(format!("the rollback bar names {r}, which is not a feature")));
        }
        // A feature may read one that was deleted (it reports that when it rebuilds),
        // but never one below it.
        if let Some((feature, dep)) = crate::inputs::misordered(&recipe.features) {
            return Err(FileError::Invalid(format!("{feature} reads {dep}, which comes after it")));
        }
        // A terminal field is the only one and the last feature; a file that puts CAD after it
        // is damaged, not a different part.
        Document::check_field_last(&recipe.features).map_err(|e| FileError::Invalid(e.to_string()))?;
        // An imported file is immutable: bytes that no longer match their hash are a damaged
        // file, not a different geometry.
        for f in &recipe.features {
            if let crate::FeatureKind::Scan(scan) = &f.kind
                && crate::sha256_hex(&scan.source.bytes) != scan.source.sha256
            {
                return Err(FileError::Invalid(format!("{} holds a scan that does not match its sha256", f.id)));
            }
            if let crate::feature::FeatureKind::ImportStep(i) = &f.kind
                && !i.hash_matches()
            {
                return Err(FileError::Invalid(format!("{} holds a file that does not match its sha256", f.id)));
            }
        }
        let names_plastic = recipe.names_plastic();
        let names_form = recipe.names_form();
        let mut materials = PartMaterials {
            material: recipe.material,
            appearances: recipe.appearances,
            snapshots: recipe.snapshots,
            display_states: recipe.display_states,
        };
        if version < EARLY_OPTIONS_VERSION
            && (recipe.values.uses_formula_settings()
                || recipe.configurations.uses_formula_settings()
                || has_extended_styles(&materials))
        {
            return Err(FileError::Invalid(format!("the part options require {PART_OPTIONS_FORMAT} or later")));
        }
        if version != EARLY_OPTIONS_VERSION
            && let Some(tag) = feature_options_after(&recipe.features, version)
        {
            return Err(FileError::Invalid(format!("the feature options require {tag} or later")));
        }
        // Pre-canonical files could carry graded walls under their original tags.
        if version > EARLY_OPTIONS_VERSION && version < GRADED_WALL_VERSION && uses_graded_walls(&recipe.features) {
            return Err(FileError::Invalid(format!("graded walls require {GRADED_WALL_FORMAT} or later")));
        }
        if version < SLOTS_AND_GRIDS_VERSION && uses_slots_and_grids(&recipe.features) {
            return Err(FileError::Invalid(format!(
                "slots, stepped holes, grid patterns, setback fits and faces replaced onto a plane require {SLOTS_AND_GRIDS_FORMAT} or later"
            )));
        }
        if version < SURFACE_TOOLS_VERSION && uses_surface_tools(&recipe.features) {
            return Err(FileError::Invalid(format!(
                "wraps, fills and named split faces require {SURFACE_TOOLS_FORMAT} or later"
            )));
        }
        if version < OFFSET_PATHS_VERSION && uses_offset_paths(&recipe.features) {
            return Err(FileError::Invalid(format!("offset paths require {OFFSET_PATHS_FORMAT} or later")));
        }
        if version < SHEET_METAL_VERSION && uses_sheet_metal(&recipe.features) {
            return Err(FileError::Invalid(format!("sheet metal flanges require {SHEET_METAL_FORMAT} or later")));
        }
        if version < IMPORT_POSE_VERSION && uses_import_poses(&recipe.features) {
            return Err(FileError::Invalid(format!(
                "an import that turns its solid requires {IMPORT_POSE_FORMAT} or later"
            )));
        }
        if version < IN_CONTEXT_VERSION && crate::context::needs_format(&recipe.features) {
            return Err(FileError::Invalid(format!("in-context references require {IN_CONTEXT_FORMAT} or later")));
        }
        if version < SHARED_EVIDENCE_VERSION && shared {
            return Err(FileError::Invalid(format!(
                "shared import evidence requires {SHARED_EVIDENCE_FORMAT} or later"
            )));
        }
        if version < THREAD_MARK_VERSION && uses_thread_marks(&recipe.features) {
            return Err(FileError::Invalid(format!(
                "threads on shafts and turned cuts require {THREAD_MARK_FORMAT} or later"
            )));
        }
        if version < PART_RELATIONS_VERSION && crate::sketch_links::needs_format(&recipe.features) {
            return Err(FileError::Invalid(format!(
                "sketch relations to the part require {PART_RELATIONS_FORMAT} or later"
            )));
        }
        if version < PLASTIC_VERSION && names_plastic {
            return Err(FileError::Invalid(format!(
                "parting planes, what stands on them and driven tapers require {PLASTIC_FORMAT} or later"
            )));
        }
        if version < HIDDEN_EDGES_VERSION && materials.display_states.draws_hidden_edges() {
            return Err(FileError::Invalid(format!("display states with hidden edges require {HIDDEN_EDGES_FORMAT}")));
        }
        if version < FORM_VERSION && names_form {
            return Err(FileError::Invalid(format!("freeform shapes require {FORM_FORMAT} or later")));
        }
        if version < SCRIPT_VERSION && recipe.script.is_some() {
            return Err(FileError::Invalid(format!("a part's script requires {SCRIPT_FORMAT} or later")));
        }
        materials.snapshots.normalise();
        materials.check().map_err(FileError::Invalid)?;
        let mut doc = Document::new(recipe.name, kernel);
        doc.id = manifest::legacy_identity(DocKind::Part, &probe, Vec::new()).id;
        doc.materials = materials;
        // Every item must fit the ones before it, as it had to when it was added.
        for item in recipe.pmi.items {
            if let Some(problem) = doc.pmi.problem_with(&item, None) {
                return Err(FileError::Invalid(format!("{}: {problem}", item.id)));
            }
            doc.pmi.items.push(item);
        }
        doc.pmi.part = recipe.pmi.part;
        for (datum, name) in recipe.datum_names {
            doc.rename_datum(datum, &name).map_err(|e| FileError::Invalid(e.to_string()))?;
        }
        crate::configs::check_properties(&recipe.properties).map_err(FileError::Invalid)?;
        recipe.values.keep_file_rule(recipe.configurations.holds_formulas());
        let mut resolved =
            recipe.configurations.validate(&mut recipe.values, &recipe.features).map_err(FileError::Invalid)?;
        crate::configs::rest_as(&mut resolved, &recipe.features);
        // Solving a variant also fills solver caches that saved sketches omit.
        let consistent = if recipe.configurations.is_empty() {
            resolved == recipe.features
        } else {
            named_value(&resolved)? == named_value(&recipe.features)?
        };
        if !consistent {
            return Err(FileError::Invalid("driven inputs disagree with their expressions".into()));
        }
        doc.values = recipe.values;
        doc.configurations = recipe.configurations;
        doc.properties = recipe.properties;
        doc.features = recipe.features;
        if version < READINGS_VERSION && reads_files(&doc.features) {
            doc.readings = Readings::from_earlier(&probe, &doc.features, saved_by).map_err(FileError::Invalid)?;
        }
        doc.opposite_of = recipe.opposite_of;
        doc.rollback = recipe.rollback;
        doc.as_opened = true;
        doc.next_id = recipe.next_feature;
        doc.next_body = recipe.next_body.max(doc.features.iter().map(|f| f.body.saturating_add(1)).max().unwrap_or(1));
        // An opposite hand made with an earlier record is as its source left it still.
        if reads_files(&doc.features)
            && doc.opposite_of.as_ref().is_some_and(|of| of.generated == unrecorded_hash(probe))
        {
            let generated = unrecorded_hash(doc.hashed_truth());
            doc.opposite_of.iter_mut().for_each(|of| of.generated = generated.clone());
        }
        // Without edits it does not say, the script describes this part.
        doc.read_script(recipe.script, recipe.unsaid_edits).map_err(FileError::Invalid)?;
        Ok(doc)
    }

    /// Opens a part file and rebuilds it on `kernel`.
    pub fn open(path: impl AsRef<Path>, kernel: Arc<dyn Kernel>) -> Result<Document, FileError> {
        Self::from_bytes(&std::fs::read(path)?, kernel)
    }
}

/// A feature that took this much work is worth opening the saved file for: it is half of
/// what an opened file may spend on one feature.
const SLOW_FEATURE_WORK: u64 = 500_000_000;

/// The features that built, and each body's faces and edges.
#[derive(PartialEq)]
struct Shown {
    built: Vec<FeatureId>,
    bodies: Vec<(u32, Option<(usize, usize)>)>,
}

impl Shown {
    /// The features that built among the first `first` of the tree.
    fn built(doc: &Document, first: usize) -> Vec<FeatureId> {
        doc.statuses().into_iter().take(first).filter(|(_, status)| status.is_ok()).map(|(id, _)| id).collect()
    }

    fn of(doc: &Document) -> Shown {
        let counts = |body| doc.kernel.shared_topology(body).ok().map(|t| (t.faces.len(), t.edges.len()));
        Shown {
            built: Shown::built(doc, usize::MAX),
            bodies: doc.live_bodies().into_iter().map(|(key, body)| (key, counts(body))).collect(),
        }
    }
}

/// A part as it was when saved ([`Document::open_check`]).
pub struct OpenCheck {
    /// The features the session had built from the definitions saved.
    built: Vec<FeatureId>,
    /// All the file should open as, when the session showed all of it.
    whole: Option<Shown>,
}

impl OpenCheck {
    /// Opens the saved `bytes` on `kernel`, which must be a fresh one so that nothing this
    /// session kept is reused, and says what the file loses. `None` when it loses nothing
    /// that can be told.
    pub fn problem(&self, bytes: &[u8], kernel: Arc<dyn Kernel>) -> Option<String> {
        let opened = match Document::from_bytes(bytes, kernel) {
            Ok(opened) => opened,
            Err(e) => return Some(format!("the file does not open again: {e}")),
        };
        let shown = Shown::of(&opened);
        let lost = opened
            .features
            .iter()
            .find(|f| !shown.built.contains(&f.id) && (opened.is_unfinished(f.id) || self.built.contains(&f.id)));
        if let Some(f) = lost {
            return Some(if opened.is_unfinished(f.id) {
                format!(
                    "{} takes very long to build. The desktop app finishes it after opening the file; in the browser, an assembly or a script its body is missing",
                    f.name
                )
            } else {
                format!("the file opens without {}, which does not build again", f.name)
            });
        }
        if shown.bodies.iter().any(|(_, counts)| counts.is_none()) {
            return Some("the file opens without its body, which cannot be shown".into());
        }
        let differs = self.whole.as_ref().is_some_and(|whole| *whole != shown);
        differs.then(|| "the file opens with a different body".into())
    }
}

/// The revision `now`, as the file the part was opened from calls it: `stated_revision` holds
/// the revision this version gave the part on opening and the one its file states.
fn as_stated(now: ContentHash, stated_revision: &Option<(ContentHash, ContentHash)>) -> ContentHash {
    match stated_revision {
        Some((opened, stated)) if *opened == now => stated.clone(),
        _ => now,
    }
}

/// Whether a shaft has a thread mark, or a revolve takes material away.
fn uses_thread_marks(features: &[Feature]) -> bool {
    features.iter().any(|f| match &f.kind {
        crate::FeatureKind::Thread(_) => true,
        crate::FeatureKind::Revolve(revolve) => !revolve.operation.is_boss(),
        _ => false,
    })
}

fn uses_sheet_metal(features: &[Feature]) -> bool {
    features.iter().any(|f| matches!(f.kind, crate::FeatureKind::BaseFlange(_) | crate::FeatureKind::EdgeFlange(_)))
}

/// What a STEP assembly writes about a part ([`Document::read_step_head`]).
#[derive(Clone, Debug)]
pub struct StepHead {
    /// The part's name.
    pub name: String,
    /// What the part's script calls it, when it says.
    pub stated: Option<crate::StatedName>,
    /// The "Part number" property, when it has one.
    pub part_number: Option<String>,
    /// The colour given to the whole part, when one was.
    pub colour: Option<[u8; 3]>,
    /// The STEP file the part is an unchanged import of, when its features are only that.
    pub step_file: Option<SourceBytes>,
    /// The body of `step_file` each feature imports: `None` for a file's only one.
    pub step_solids: Vec<Option<String>>,
    /// The names of the files the part's imports came from.
    pub import_names: Vec<String>,
    /// Whether the part holds manufacturing information.
    pub has_pmi: bool,
}

/// What a bill of materials reads from a part without rebuilding it: its text properties
/// and which configurations it has.
#[derive(Debug, Default)]
pub struct PartIdentity {
    properties: crate::configs::Properties,
    configurations: crate::configs::Configurations,
    opposite_of: Option<crate::OppositeHand>,
    edited: bool,
    script: Option<crate::PartScript>,
    /// Whether the part has edits its script does not say yet.
    ahead: bool,
}

impl PartIdentity {
    /// Reads a part file's text properties and configurations. No kernel is needed.
    pub fn read(bytes: &[u8]) -> Result<PartIdentity, FileError> {
        let mut package = Package::from_bytes(bytes)?;
        // A file from before the envelope has neither.
        if package.manifest().is_none() {
            return Ok(PartIdentity::default());
        }
        let text = package.read_text(PART)?.ok_or_else(|| FileError::Archive("no part.json".into()))?;
        let mut probe: Value = serde_json::from_str(&text)?;
        let recipe = read_recipe(&text, &mut probe)?;
        let edited = match &recipe.opposite_of {
            Some(of) => of.generated != unrecorded_hash(probe),
            None => false,
        };
        Ok(PartIdentity {
            edited,
            properties: recipe.properties,
            configurations: recipe.configurations,
            opposite_of: recipe.opposite_of,
            script: recipe.script,
            ahead: !recipe.unsaid_edits.is_empty(),
        })
    }

    /// What the part's script calls it, when it says.
    pub fn stated_name(&self) -> Option<crate::StatedName> {
        self.script.as_ref()?.stated_name()
    }

    /// Whether the part is the one this script makes.
    pub fn made_by(&self, source: &str) -> bool {
        !self.ahead && self.script.as_ref().is_some_and(|script| script.source == source)
    }

    /// What the part is the opposite hand of, if it is one.
    pub fn opposite_of(&self) -> Option<&crate::OppositeHand> {
        self.opposite_of.as_ref()
    }

    /// Whether an opposite-hand part holds anything its source did not give it.
    pub fn edited_since_made(&self) -> bool {
        self.edited
    }

    /// The configuration the file was saved in; `Default` for its Default.
    pub fn saved_configuration(&self) -> ConfigurationId {
        self.configurations.active().cloned().unwrap_or_else(|| ConfigurationId(DEFAULT_ROW.into()))
    }

    /// The configurations a placement can name, by stable id and name, Default first.
    pub fn configuration_names(&self) -> Vec<(ConfigurationId, String)> {
        self.configurations.names()
    }

    /// The name of configuration `id`.
    pub fn configuration_name<'a>(&'a self, id: &'a ConfigurationId) -> &'a str {
        self.configurations.row_properties(id).map_or(&id.0, |(name, _)| name)
    }

    /// The text property `name` as configuration `id` resolves it.
    pub fn property(&self, id: &ConfigurationId, name: &str) -> Option<&str> {
        let own = self.configurations.row_properties(id).and_then(|(_, p)| p.get(name));
        own.or_else(|| self.properties.get(name)).map(String::as_str)
    }
}

/// The hash of a part's truth without the opposite-hand record.
pub(crate) fn unrecorded_hash(mut truth: Value) -> ContentHash {
    if let Some(map) = truth.as_object_mut() {
        map.remove("opposite_of");
    }
    revision_hash(truth)
}

/// Puts the first number after the features' own in place of the counter for new ones. Undo leaves
/// the counter where it was, so with it an added and undone feature would leave another part.
fn leave_counter_out(map: &mut serde_json::Map<String, Value>) {
    if let Some(Value::Array(features)) = map.get("features") {
        let last = features.iter().filter_map(|f| f.get("id").and_then(Value::as_u64)).max().unwrap_or(0);
        map.insert("next_feature".into(), (last + 1).into());
    }
}

/// A part's semantic hash, which does not count the format tag or the counter for new features.
fn revision_hash(mut truth: Value) -> ContentHash {
    if let Some(map) = truth.as_object_mut() {
        map.remove("format");
        // The features name each file by its hash, which covers the bytes.
        map.remove("sources");
        leave_counter_out(map);
    }
    inline_hash(truth)
}

/// The hash of a part's truth as it reads with a copy of its file's evidence in each
/// record. That is how parts were hashed before there was a table, so a part saved then
/// keeps its revision. The evidence is written out once and hashed where each record
/// points to it. Parts saved now hold neither.
fn inline_hash(mut truth: Value) -> ContentHash {
    let table = match truth.as_object_mut().and_then(|map| map.remove("import_evidence")) {
        Some(Value::Object(table)) => table,
        _ => Default::default(),
    };
    let table: BTreeMap<String, String> =
        table.into_iter().map(|(sha256, evidence)| (sha256, canonical_json(&evidence))).collect();
    // What a record holds in place of evidence kept in the table.
    let marker = serde_json::json!({"in": "import_evidence"});
    ContentHash::of_entries_standing_in([(PART, &truth)], |record, key| {
        if key != "tolerant" || record.get(key) != Some(&marker) {
            return None;
        }
        let sha256 = record.get("source")?.get("sha256")?.as_str()?;
        table.get(sha256).map(String::as_str)
    })
}

/// Whether any import turns or moves its solid.
fn uses_import_poses(features: &[Feature]) -> bool {
    features.iter().any(|f| matches!(&f.kind, crate::FeatureKind::ImportStep(import) if import.pose.is_some()))
}

/// Whether any saved path is offset.
fn uses_offset_paths(features: &[Feature]) -> bool {
    use soliddraft_kernel_api::ShapeEdit;
    features.iter().any(|f| {
        let paths: Vec<&soliddraft_kernel_api::Sweep> = match &f.kind {
            crate::FeatureKind::Shape(
                ShapeEdit::SplitBySheet { path, .. } | ShapeEdit::ImprintPath { path, .. } | ShapeEdit::Fill { path },
            ) => vec![path],
            crate::FeatureKind::Sweep(sweep) => std::iter::once(&sweep.path).chain(&sweep.guide).collect(),
            crate::FeatureKind::Loft(loft) => loft.rails.iter().collect(),
            _ => Vec::new(),
        };
        paths.iter().any(|path| path.offset.is_some())
    })
}

fn uses_surface_tools(features: &[Feature]) -> bool {
    use soliddraft_kernel_api::ShapeEdit;
    features.iter().any(|f| {
        matches!(
            &f.kind,
            crate::FeatureKind::Wrap(_)
                | crate::FeatureKind::Shape(ShapeEdit::Fill { .. } | ShapeEdit::FillFace { .. })
        )
    }) || names_cut_faces(features)
}

/// Whether anything saved names a face a split left on its plane or sheet.
fn names_cut_faces(features: &[Feature]) -> bool {
    features
        .iter()
        // An import holds no face references, only megabytes to search through.
        .filter(|f| !matches!(f.kind, crate::FeatureKind::ImportStep(_)))
        .any(|f| crate::reference::face_refs(f).iter().any(|r| r.generator == crate::reference::Generator::Cut))
}

fn uses_slots_and_grids(features: &[Feature]) -> bool {
    use soliddraft_kernel_api::{FilletStyle, SetbackFit};
    features.iter().any(|f| match &f.kind {
        crate::FeatureKind::Slot(_) => true,
        crate::FeatureKind::Hole(hole) => !hole.stages.is_empty(),
        crate::FeatureKind::Pattern(pattern) => {
            !pattern.skipped.is_empty() || matches!(pattern.layout, crate::PatternSpec::Linear { second: Some(_), .. })
        }
        crate::FeatureKind::Fillet(blend) => matches!(
            blend.fillet_style,
            FilletStyle::CurvatureContinuousSetback { fit: SetbackFit::Reduce | SetbackFit::Taper, .. }
        ),
        crate::FeatureKind::DirectFace(face) => {
            matches!(face.edit, crate::DirectFaceOperation::Replace { plane: Some(_), .. })
        }
        _ => false,
    })
}

fn uses_graded_walls(features: &[Feature]) -> bool {
    features.iter().any(|f| match &f.kind {
        crate::FeatureKind::Shell(wall) => wall.thickness.constant().is_none(),
        crate::FeatureKind::Thicken(wall) => wall.thickness.constant().is_none(),
        _ => false,
    })
}

fn feature_options_after(features: &[Feature], version: u32) -> Option<&'static str> {
    if version < HOLE_WIZARD_VERSION
        && features.iter().any(|f| matches!(&f.kind, crate::FeatureKind::Hole(h) if h.uses_wizard_format()))
    {
        Some(HOLE_WIZARD_FORMAT)
    } else if version < OPTIONS_VERSION && uses_options(features) {
        Some(OPTIONS_FORMAT)
    } else {
        None
    }
}

/// True when a feature uses what only [`OPTIONS_FORMAT`] carries: an extrusion's options,
/// or a reference to a thin extrusion's wall or end, which can outlive the extrusion.
fn uses_options(features: &[Feature]) -> bool {
    fn thin_name(v: &Value) -> bool {
        match v {
            Value::Object(map) => {
                matches!(map.get("kind").and_then(Value::as_str), Some("thin_wall" | "thin_end"))
                    || map.values().any(thin_name)
            }
            Value::Array(items) => items.iter().any(thin_name),
            _ => false,
        }
    }
    features.iter().any(|f| match &f.kind {
        crate::FeatureKind::Extrude(e) if !e.options.is_default() => true,
        // Large sources and fields hold no face names; a sketch holds one, for its plane.
        crate::FeatureKind::ImportStep(_)
        | crate::FeatureKind::Scan(_)
        | crate::FeatureKind::Lattice(_)
        | crate::FeatureKind::Gyroid(_)
        | crate::FeatureKind::Form(_) => false,
        crate::FeatureKind::Sketch(s) => serde_json::to_value(&s.plane).is_ok_and(|v| thin_name(&v)),
        kind => serde_json::to_value(kind).is_ok_and(|v| thin_name(&v)),
    })
}

/// What a save adds to the part file or leaves out of it, beyond the truth.
#[derive(Clone, Copy, Debug, Default)]
pub struct Extras<'a> {
    /// A PNG of the part to store as `thumbnail.png`.
    pub thumbnail: Option<&'a [u8]>,
    /// Leave out the display meshes whatever the settings say, for a quick copy such as
    /// autosave's recovery copy. The part opens from it with a rebuild.
    pub no_display_data: bool,
    /// The name the file is saved under, without its extension, for the manifest to hold
    /// ([`StatedName`](crate::StatedName)). `None` for bytes that are no file of a name.
    pub saved_as: Option<&'a str>,
}

fn part_manifest(
    id: DocumentId,
    backend: &BackendInfo,
    truth: &Value,
    readings: bool,
    settings: &Settings,
    view: &PartView,
) -> Manifest {
    let mut m = Manifest::new(id, DocKind::Part, revision_hash(truth.clone()));
    m.kernel = Some(format!("{} {}", backend.name, backend.version));
    m.format = truth.get("format").and_then(Value::as_str).unwrap_or(FORMAT).to_owned();
    m.geometry_hash = Some(shape_hash(truth.clone()));
    m.sections = vec![Section::required(PART)];
    if readings {
        m.sections.push(Section::required(READINGS));
    }
    if !settings.is_default() {
        m.sections.push(Section::optional(settings::ENTRY));
    }
    if !view.is_empty() {
        m.sections.push(Section::optional(view::ENTRY));
    }
    if !view.saved.is_empty() {
        m.sections.push(Section::optional(saved_view::ENTRY));
    }
    m.marked()
}

/// The readings entry, when the part keeps any.
fn readings_entry<'a>(readings: Option<&Value>) -> Result<Option<Entry<'a>>, FileError> {
    let Some(readings) = readings else { return Ok(None) };
    Ok(Some(Entry::new(READINGS, (serde_json::to_string_pretty(readings)? + "\n").into_bytes())))
}

/// The settings and view entries, each only when it holds something.
fn optional_entries<'a>(
    settings: &Settings,
    view: &PartView,
) -> Result<impl Iterator<Item = Entry<'a>> + use<'a>, FileError> {
    let settings = (!settings.is_default()).then(|| Entry::new(settings::ENTRY, settings.to_json().into_bytes()));
    let saved_views = &view.saved;
    let view = (!view.is_empty()).then(|| Entry::new(view::ENTRY, view.to_json().into_bytes()));
    let saved_views = if saved_views.is_empty() {
        None
    } else {
        Some(Entry::new(saved_view::ENTRY, saved_view::encode(saved_views)?))
    };
    Ok(settings.into_iter().chain(view).chain(saved_views))
}

fn has_extended_styles(materials: &PartMaterials) -> bool {
    !materials.display_states.is_empty()
        || materials.material.iter().any(|assignment| assignment.body.is_some())
        || materials
            .appearances
            .iter()
            .any(|assignment| matches!(assignment.target, crate::AppearanceTarget::Body { .. }))
        || materials
            .snapshots
            .materials
            .iter()
            .any(|material| !material.description.is_empty() || material.damping_ratio.is_some())
}

fn shape_hash(mut truth: Value) -> ContentHash {
    if let Value::Object(map) = &mut truth {
        for key in [
            "format",
            "name",
            "datum_names",
            "material",
            "appearances",
            "snapshots",
            "pmi",
            "values",
            "configurations",
            "properties",
            "next_body",
            "display_states",
            "opposite_of",
            "script",
            "unsaid_edits",
            "sources",
        ] {
            map.remove(key);
        }
        if let Some(Value::Array(features)) = map.get_mut("features") {
            for f in features.iter_mut().filter_map(Value::as_object_mut) {
                f.remove("name");
                f.remove("via_assistant");
            }
        }
        leave_counter_out(map);
    }
    strip_labels(&mut truth);
    inline_hash(truth)
}

/// Removes every `label` key: the words a reference keeps for repair prompts.
fn strip_labels(v: &mut Value) {
    match v {
        Value::Object(map) => {
            map.remove("label");
            map.values_mut().for_each(strip_labels);
        }
        Value::Array(items) => items.iter_mut().for_each(strip_labels),
        _ => {}
    }
}

impl Document {
    /// Restores a journal's starting part without reading any user file.
    pub fn from_journal_state(state: &serde_json::Value, kernel: Arc<dyn Kernel>) -> Result<Self, String> {
        if state["backend"] != serde_json::to_value(kernel.backend()).map_err(|e| e.to_string())? {
            return Err("the kept history was written by another version".into());
        }
        let kept = &state["sources"];
        // The part holds its files by hash, so it is read as text with the table put back.
        let mut part = state["part"].clone();
        if !kept.is_null() {
            part["sources"] = kept.clone();
        }
        let mut doc = Self::from_part_json_unbuilt(&part.to_string(), kernel).map_err(|e| e.to_string())?;
        doc.id = serde_json::from_value(state["id"].clone()).map_err(|e| e.to_string())?;
        doc.settings = serde_json::from_value(state["settings"].clone()).map_err(|e| e.to_string())?;
        if let Some(readings) = state.get("readings").filter(|readings| !readings.is_null()) {
            doc.readings = Readings::from_value(readings.clone(), &doc.features).map_err(|e| e.to_string())?;
        }
        doc.undo = read_kept(kept, state["undo"].clone()).map_err(|e| e.to_string())?;
        doc.redo = read_kept(kept, state["redo"].clone()).map_err(|e| e.to_string())?;
        doc.rebuild();
        Ok(doc)
    }

    /// Authored state and history for a portable journal baseline or file input.
    /// No display caches, kernel handles or measurements are included.
    pub fn journal_state(&self) -> serde_json::Value {
        // `part` is as [`Self::truth`] gives it, and the files it and the history name are once.
        kept_value(|| {
            let part = serde_json::to_value(self.recipe()).expect("a recipe always serialises");
            serde_json::json!({"part":part, "readings":self.readings_value(),
                "id":self.id, "settings":self.settings,
                "undo":self.undo, "redo":self.redo, "backend":self.kernel.backend()})
        })
    }
}

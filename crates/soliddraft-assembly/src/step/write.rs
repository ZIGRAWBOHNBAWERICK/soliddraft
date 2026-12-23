//! An open assembly written as one STEP file: each distinct part once, each distinct
//! arrangement of a sub-assembly once, and a placement for every occurrence.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use serde_json::Value;
use soliddraft_document::{ConfigurationId, ContentHash, DocKind, DocumentId};
use soliddraft_kernel_api::{Kernel, StepComponent, StepContent, StepDefinition, StepStructure};
use soliddraft_model::{Document as PartDocument, StepHead};

use super::{RECORD_FORMAT, file_stem, said};
use crate::document::AssemblyDocument;
use crate::file::AssemblyPackage;
use crate::occurrence::{Flags, OccurrenceIndex};
use crate::source::KernelSource;
use crate::store::DefinitionIndex;

/// A STEP file of an assembly.
#[derive(Debug)]
pub struct StepWritten {
    /// The file.
    pub bytes: Vec<u8>,
    /// Distinct parts written.
    pub parts: usize,
    /// Parts placed, counting every occurrence.
    pub occurrences: usize,
    /// What was left out or written less exactly: the part's name, and why in the words
    /// of what refused it.
    pub notes: Vec<(String, String)>,
}

/// One part, however often it is placed.
type PartKey = (DocumentId, Option<ConfigurationId>, ContentHash);

/// Writes the open assembly, as its active configuration shows it, as STEP. Suppressed
/// occurrences are left out; hidden ones are written. Parts are rebuilt on `source`'s
/// kernel unless their own STEP file can be written as it is.
pub fn write_step(doc: &mut AssemblyDocument, source: &KernelSource) -> Result<StepWritten, String> {
    doc.finish_loading();
    let mut writer = Writer {
        source,
        kernel: source.kernel().clone(),
        definitions: Vec::new(),
        parts: HashMap::new(),
        colours: HashMap::new(),
        notes: Vec::new(),
        occurrences: 0,
    };
    writer.read_colours(doc, OccurrenceIndex::ROOT);
    let root = writer.assembly(doc, OccurrenceIndex::ROOT)?.ok_or("The assembly has no part to write")?;
    let parts = writer.definitions.iter().filter(|d| matches!(d.content, StepContent::Part { .. })).count();
    let structure = StepStructure { root, definitions: writer.definitions, problems: Vec::new() };
    let bytes = writer.kernel.write_step_structure(&structure).map_err(said)?;
    Ok(StepWritten { bytes, parts, occurrences: writer.occurrences, notes: writer.notes })
}

struct Writer<'a> {
    source: &'a KernelSource,
    kernel: Arc<dyn Kernel>,
    definitions: Vec<StepDefinition>,
    /// Each part's definition, or `None` for one that could not be written.
    parts: HashMap<PartKey, Option<usize>>,
    /// The assembly colours each part's occurrences show; `None` for its own colour.
    colours: HashMap<PartKey, BTreeSet<Option<[u8; 3]>>>,
    notes: Vec<(String, String)>,
    occurrences: usize,
}

/// The occurrences directly under `row` that the assembly shows.
fn placed(doc: &AssemblyDocument, row: OccurrenceIndex) -> Vec<OccurrenceIndex> {
    let table = doc.table();
    table.children(row).filter(|&c| !table.flags(c).has(Flags::REMOVED | Flags::SUPPRESSED)).collect()
}

fn key(doc: &AssemblyDocument, def: DefinitionIndex) -> PartKey {
    let k = &doc.store().get(def).key;
    (k.document, k.configuration.clone(), k.revision.clone())
}

impl Writer<'_> {
    fn read_colours(&mut self, doc: &AssemblyDocument, row: OccurrenceIndex) {
        for child in placed(doc, row) {
            let def = doc.table().definition(child);
            if doc.store().get(def).kind == DocKind::Part {
                let colour = doc.table().colour(child).map(|a| [a.base_color.r, a.base_color.g, a.base_color.b]);
                self.colours.entry(key(doc, def)).or_default().insert(colour);
            } else {
                self.read_colours(doc, child);
            }
        }
    }

    /// The definition of the assembly at `row`, or `None` when it places no part.
    fn assembly(&mut self, doc: &mut AssemblyDocument, row: OccurrenceIndex) -> Result<Option<usize>, String> {
        let mut components = Vec::new();
        for child in placed(doc, row) {
            let def = doc.table().definition(child);
            let label = doc.label(child);
            let definition = match doc.store().get(def).kind {
                DocKind::Assembly => self.assembly(doc, child)?,
                DocKind::Part => {
                    let definition = self.part(doc, def);
                    self.occurrences += usize::from(definition.is_some());
                    definition
                }
                _ => {
                    self.notes.push((label.clone(), "a mesh body has no exact shape and was left out".into()));
                    None
                }
            };
            let Some(definition) = definition else { continue };
            let local = doc.table().local(child);
            components.push(StepComponent {
                name: label,
                definition,
                translation_mm: local.translation.to_array(),
                rotation: local.rotation.to_array(),
            });
        }
        if components.is_empty() {
            return Ok(None);
        }
        let (name, part_number) = self.assembly_name(doc, row);
        let definition = StepDefinition { name, part_number, content: StepContent::Assembly(components) };
        // Two sub-assembly occurrences arranged alike are one definition; a flexible one
        // posed differently is its own.
        let found = self.definitions.iter().position(|d| *d == definition);
        Ok(Some(found.unwrap_or_else(|| self.add(definition))))
    }

    fn add(&mut self, definition: StepDefinition) -> usize {
        self.definitions.push(definition);
        self.definitions.len() - 1
    }

    /// An assembly's name, and the product id its STEP file gave it while it keeps that
    /// file's name.
    fn assembly_name(&self, doc: &AssemblyDocument, row: OccurrenceIndex) -> (String, String) {
        let (name, record) = if row == OccurrenceIndex::ROOT {
            (doc.assembly().name.clone(), doc.assembly().import.clone())
        } else {
            let def = doc.table().definition(row);
            let d = doc.store().get(def);
            let name = d.assembly.as_ref().map_or_else(|| d.label.clone(), |a| a.name.clone());
            let record = doc
                .reference(def)
                .and_then(|r| doc.revision_bytes(r).ok())
                .and_then(|bytes| AssemblyPackage::from_bytes(bytes).ok())
                .and_then(|package| package.assembly().import.clone());
            (name, record)
        };
        let number = record
            .and_then(|r| serde_json::from_str::<Value>(&r).ok())
            .filter(|r| r["format"] == RECORD_FORMAT && r["name"] == name.as_str())
            .and_then(|r| r["part_number"].as_str().map(str::to_owned))
            .unwrap_or_else(|| name.clone());
        (name, number)
    }

    /// The definition of the part `def`, written once. A part that cannot be written is
    /// named and left out.
    fn part(&mut self, doc: &mut AssemblyDocument, def: DefinitionIndex) -> Option<usize> {
        let key = key(doc, def);
        if let Some(found) = self.parts.get(&key) {
            return *found;
        }
        let label = doc.store().get(def).label.clone();
        let written = match self.part_definition(doc, def, &key) {
            Ok(definition) => Some(self.add(definition)),
            Err(e) => {
                self.notes.push((format!("{label} (left out)"), e));
                None
            }
        };
        self.parts.insert(key, written);
        written
    }

    fn part_definition(
        &mut self,
        doc: &mut AssemblyDocument,
        def: DefinitionIndex,
        key: &PartKey,
    ) -> Result<StepDefinition, String> {
        let stem = doc.store().get(def).label.clone();
        let reference = doc.reference(def).ok_or("its file is not known")?.clone();
        let bytes = doc.revision_bytes(&reference)?;
        let configuration = reference.configuration.as_ref();
        let head =
            PartDocument::read_step_head(&bytes, configuration, self.kernel.clone()).map_err(|e| e.to_string())?;
        // The product name as the file gave it, while the part's file is still named for it.
        let kept = file_stem(&head.name);
        let name = if stem == kept || stem.starts_with(&format!("{kept} ")) { head.name.clone() } else { stem.clone() };
        // One colour for every copy is the part's colour in the file; copies coloured
        // differently keep the part's own.
        let seen = self.colours.get(key);
        let assembly_colour = seen.filter(|s| s.len() == 1).and_then(|s| *s.first()?);
        if seen.is_some_and(|s| s.len() > 1) {
            let kept = "copies in different colours are written in the part's own colour";
            self.notes.push((name.clone(), kept.into()));
        }
        let colour = assembly_colour.or(head.colour);
        let step = match self.own_file(&head, colour) {
            Some(file) => file,
            None => {
                let part = self.source.exact(&bytes, configuration)?;
                let out = part.export(soliddraft_exchange::Format::Step)?;
                if let soliddraft_exchange::Report::Step(report) = &out.report
                    && (report.tolerant || report.approximate.is_some() || !report.within_tolerance)
                {
                    self.notes.push((name.clone(), out.report.summary()));
                }
                out.bytes
            }
        };
        let part_number = head.part_number.clone().unwrap_or_else(|| name.clone());
        let colour = colour.map(|c| c.map(|v| f64::from(v) / 255.0));
        Ok(StepDefinition { name, part_number, content: StepContent::Part { step, colour } })
    }

    /// The STEP file the part was imported from, when writing it keeps everything the part
    /// holds: the part is that import and nothing more, in the file's colour.
    fn own_file(&self, head: &StepHead, colour: Option<[u8; 3]>) -> Option<Vec<u8>> {
        let file = head.step_file.as_ref()?;
        let structure = self.kernel.read_step_structure(file).ok()?;
        let StepContent::Part { colour: own, .. } = &structure.definitions.get(structure.root)?.content else {
            return None;
        };
        let own = own.map(|c| c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8));
        // Manufacturing information added in SolidDraft is only in the part's own export.
        let added = head.has_pmi && self.kernel.read_step_pmi(file).map_or(true, |read| read.pmi.is_empty());
        (own == colour && !added).then(|| file.clone())
    }
}

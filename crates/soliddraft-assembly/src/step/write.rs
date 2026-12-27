//! An open assembly written as one STEP file: each distinct part once, each distinct
//! arrangement of a sub-assembly once, and a placement for every occurrence.
//!
//! It is written in two halves, so a window can rebuild off its own thread: [`StepPlan::read`]
//! takes what the open document holds, and [`StepPlan::write`] needs only that.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use serde_json::Value;
use soliddraft_document::{ConfigurationId, ContentHash, DocKind, DocumentId};
use soliddraft_kernel_api::{ImportFormat, Kernel, StepComponent, StepContent, StepDefinition, StepStructure};
use soliddraft_model::Feature;
use soliddraft_model::{Document as PartDocument, StepHead};

use super::{RECORD_FORMAT, file_stem, said};
use crate::cuts::shape::apply_features;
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
/// The last is the shape a cut leaves, so parts cut alike are one product.
type PartKey = (DocumentId, Option<ConfigurationId>, ContentHash, Option<u32>);

/// Writes the open assembly, as its active configuration shows it, as STEP. Suppressed
/// occurrences are left out; hidden ones are written. Parts are rebuilt on `source`'s
/// kernel unless their own STEP file can be written as it is.
pub fn write_step(doc: &mut AssemblyDocument, source: &KernelSource) -> Result<StepWritten, String> {
    StepPlan::read(doc).write(source, &|_, _, _| true)
}

/// What an assembly's STEP file is written from, taken from the open document: its
/// arrangement and each distinct part's file.
pub struct StepPlan {
    /// Each part and each sub-assembly occurrence, after what it places; the root last.
    nodes: Vec<Node>,
    notes: Vec<(String, String)>,
}

enum Node {
    Part(PartJob),
    Assembly { name: String, part_number: String, components: Vec<Placed> },
}

/// A part's file, the configuration shown and what assembly cuts add to it.
type PartFile = (Vec<u8>, Option<ConfigurationId>, Arc<Vec<Feature>>);

/// A distinct part still to be written.
struct PartJob {
    /// Its file name's stem.
    stem: String,
    /// Its file and the configuration placed.
    file: Result<PartFile, String>,
    /// The assembly colours its occurrences show; `None` for its own colour.
    colours: BTreeSet<Option<[u8; 3]>>,
}

struct Placed {
    name: String,
    node: usize,
    translation_mm: [f64; 3],
    rotation: [f64; 4],
}

impl StepPlan {
    /// Reads the open assembly. Nothing is built.
    pub fn read(doc: &mut AssemblyDocument) -> StepPlan {
        doc.finish_loading();
        let mut reader = Reader {
            plan: StepPlan { nodes: Vec::new(), notes: Vec::new() },
            parts: HashMap::new(),
            colours: HashMap::new(),
        };
        reader.read_colours(doc, OccurrenceIndex::ROOT);
        reader.assembly(doc, OccurrenceIndex::ROOT);
        reader.plan
    }

    /// Builds the parts on `source`'s kernel and writes the file. `go` hears the parts
    /// done, the parts in all and the next part's name before each one, and once more
    /// after the last; false stops the export.
    pub fn write(self, source: &KernelSource, go: &dyn Fn(usize, usize, &str) -> bool) -> Result<StepWritten, String> {
        const STOPPED: &str = "The export was cancelled";
        let total = self.nodes.iter().filter(|n| matches!(n, Node::Part(_))).count();
        let kernel = source.kernel().clone();
        let mut writer =
            Writer { source, kernel, definitions: Vec::new(), bodies: Vec::new(), parts: 0, notes: self.notes };
        // Each node's definition and the parts it places, or `None` when it wrote nothing.
        let mut made: Vec<Option<(usize, usize)>> = Vec::with_capacity(self.nodes.len());
        let mut done = 0;
        for node in self.nodes {
            made.push(match node {
                Node::Part(job) => {
                    if !go(done, total, &job.stem) {
                        return Err(STOPPED.into());
                    }
                    done += 1;
                    writer.part(job).map(|definition| (definition, 1))
                }
                Node::Assembly { name, part_number, components } => {
                    let mut occurrences = 0;
                    let components: Vec<StepComponent> = components
                        .into_iter()
                        .filter_map(|c| {
                            let (definition, placed) = made[c.node]?;
                            occurrences += placed;
                            Some(StepComponent {
                                name: c.name,
                                definition,
                                translation_mm: c.translation_mm,
                                rotation: c.rotation,
                            })
                        })
                        .collect();
                    (!components.is_empty()).then(|| {
                        let content = StepContent::Assembly(components);
                        let definition = StepDefinition { name, part_number, content };
                        // Two sub-assembly occurrences arranged alike are one definition; a
                        // flexible one posed differently is its own.
                        let found = writer.definitions.iter().position(|d| *d == definition);
                        (found.unwrap_or_else(|| writer.add(definition)), occurrences)
                    })
                }
            });
        }
        if !go(done, total, "") {
            return Err(STOPPED.into());
        }
        let (root, occurrences) = made.last().copied().flatten().ok_or("The assembly has no part to write")?;
        writer.number_bodies();
        let parts = writer.parts;
        let structure = StepStructure { root, definitions: writer.definitions, problems: Vec::new() };
        let bytes = writer.kernel.write_step_structure(&structure).map_err(said)?;
        Ok(StepWritten { bytes, parts, occurrences, notes: writer.notes })
    }
}

struct Reader {
    plan: StepPlan,
    /// Each part's node.
    parts: HashMap<PartKey, usize>,
    colours: HashMap<PartKey, BTreeSet<Option<[u8; 3]>>>,
}

/// The occurrences directly under `row` that the assembly shows.
fn placed(doc: &AssemblyDocument, row: OccurrenceIndex) -> Vec<OccurrenceIndex> {
    let table = doc.table();
    let left_out = |f: Flags| f.has(Flags::REMOVED) || f.has(Flags::SUPPRESSED);
    table.children(row).filter(|&c| !left_out(table.flags(c))).collect()
}

/// One part of the file: two placements of one shape are one, however they name it.
fn key(doc: &AssemblyDocument, def: DefinitionIndex) -> PartKey {
    let k = &doc.store().get(def).key;
    (k.document, doc.other_configuration(def), k.revision.clone(), doc.cut_name(def).map(|(_, shape)| shape))
}

impl Reader {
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

    fn add(&mut self, node: Node) -> usize {
        self.plan.nodes.push(node);
        self.plan.nodes.len() - 1
    }

    /// The node of the assembly at `row`.
    fn assembly(&mut self, doc: &mut AssemblyDocument, row: OccurrenceIndex) -> usize {
        let mut components = Vec::new();
        for child in placed(doc, row) {
            let def = doc.table().definition(child);
            let label = doc.label(child);
            let node = match doc.store().get(def).kind {
                DocKind::Assembly => self.assembly(doc, child),
                DocKind::Part => self.part(doc, def),
                _ => {
                    self.plan.notes.push((label, "a mesh body has no exact shape and was left out".into()));
                    continue;
                }
            };
            let local = doc.placed_local(child);
            components.push(Placed {
                name: label,
                node,
                translation_mm: local.translation.to_array(),
                rotation: local.rotation.to_array(),
            });
        }
        let (name, part_number) = assembly_name(doc, row);
        self.add(Node::Assembly { name, part_number, components })
    }

    fn part(&mut self, doc: &mut AssemblyDocument, def: DefinitionIndex) -> usize {
        let key = key(doc, def);
        if let Some(&node) = self.parts.get(&key) {
            return node;
        }
        let stem = doc.store().get(def).label.clone();
        let cuts = doc.cut_shapes.get(&def).map(|s| s.features.clone()).unwrap_or_default();
        let file = doc.reference(def).cloned().ok_or_else(|| "its file is not known".to_owned()).and_then(|r| {
            let bytes = doc.revision_bytes(&r)?;
            Ok((bytes, r.configuration, cuts))
        });
        let colours = self.colours.get(&key).cloned().unwrap_or_default();
        let node = self.add(Node::Part(PartJob { stem, file, colours }));
        self.parts.insert(key, node);
        node
    }
}

/// An assembly's name and product id: what its STEP file gave it while it is the file
/// that import wrote, and otherwise its file's name.
fn assembly_name(doc: &AssemblyDocument, row: OccurrenceIndex) -> (String, String) {
    let (stem, name, record) = if row == OccurrenceIndex::ROOT {
        let stem = doc.path().and_then(Path::file_stem).map(|s| s.to_string_lossy().into_owned());
        (stem, doc.assembly().name.clone(), doc.assembly().import.clone())
    } else {
        let def = doc.table().definition(row);
        let d = doc.store().get(def);
        let name = d.assembly.as_ref().map_or_else(|| d.label.clone(), |a| a.name.clone());
        let record = doc
            .reference(def)
            .and_then(|r| doc.revision_bytes(r).ok())
            .and_then(|bytes| AssemblyPackage::from_bytes(bytes).ok())
            .and_then(|package| package.assembly().import.clone());
        (Some(d.label.clone()), name, record)
    };
    let number = record
        .and_then(|r| serde_json::from_str::<Value>(&r).ok())
        .filter(|r| {
            r["format"] == RECORD_FORMAT
                && r["name"] == name.as_str()
                && stem.as_deref().is_none_or(|stem| r["file"] == stem)
        })
        .and_then(|r| r["part_number"].as_str().map(str::to_owned));
    match number {
        Some(number) => (name, number),
        None => {
            let name = stem.unwrap_or(name);
            (name.clone(), name)
        }
    }
}

struct Writer<'a> {
    source: &'a KernelSource,
    kernel: Arc<dyn Kernel>,
    definitions: Vec<StepDefinition>,
    /// The definitions that are one body of a part.
    bodies: Vec<usize>,
    /// Parts written, however many bodies each has.
    parts: usize,
    notes: Vec<(String, String)>,
}

impl Writer<'_> {
    fn add(&mut self, definition: StepDefinition) -> usize {
        self.definitions.push(definition);
        self.definitions.len() - 1
    }

    /// The definition of a part. One that cannot be written is named and left out.
    fn part(&mut self, job: PartJob) -> Option<usize> {
        let label = job.stem.clone();
        match self.part_definition(job) {
            Ok(definition) => {
                self.parts += 1;
                Some(self.add(definition))
            }
            Err(e) => {
                self.notes.push((format!("{label} (left out)"), e));
                None
            }
        }
    }

    fn part_definition(&mut self, job: PartJob) -> Result<StepDefinition, String> {
        let PartJob { stem, file, colours } = job;
        let (bytes, configuration, cuts) = file?;
        let configuration = configuration.as_ref();
        let head =
            PartDocument::read_step_head(&bytes, configuration, self.kernel.clone()).map_err(|e| e.to_string())?;
        // The product name as the file gave it, while the part's file is still named for it.
        let imported = head.import_names.contains(&format!("{}.step", head.name));
        let name = match &head.stated {
            Some(stated) => stated.in_file(&stem),
            None if named_for(&stem, &head.name, imported) => head.name.clone(),
            None => stem,
        };
        // One colour for every copy is the part's colour in the file; copies coloured
        // differently keep the part's own.
        let assembly_colour = colours.first().copied().flatten().filter(|_| colours.len() == 1);
        if colours.len() > 1 {
            let kept = "copies in different colours are written in the part's own colour";
            self.notes.push((name.clone(), kept.into()));
        }
        let colour = assembly_colour.or(head.colour);
        let part_number = head.part_number.clone().unwrap_or_else(|| name.clone());
        let shown = colour.map(|c| c.map(|v| f64::from(v) / 255.0));
        // A part cut in the assembly is no longer the file it was imported from.
        let step = match self.own_file(&head, colour).filter(|_| cuts.is_empty()) {
            Some(file) => file,
            None => {
                let mut part = self.source.exact(&bytes, configuration)?;
                apply_features(&mut part, &cuts);
                // Several bodies are written as their own assembly under the part's name.
                if part.live_bodies().len() > 1 {
                    let (structure, report) = part.step_bodies(&name, &part_number, shown)?;
                    self.note(&name, soliddraft_exchange::Report::Step(report));
                    return Ok(self.splice(structure));
                }
                let out = part.export(soliddraft_exchange::Format::Step)?;
                self.note(&name, out.report);
                out.bytes
            }
        };
        Ok(StepDefinition { name, part_number, content: StepContent::Part { step, colour: shown } })
    }

    /// Says where a part is written less exactly than asked.
    fn note(&mut self, name: &str, report: soliddraft_exchange::Report) {
        if let soliddraft_exchange::Report::Step(written) = &report
            && (written.tolerant || written.approximate.is_some() || !written.within_tolerance)
        {
            self.notes.push((name.to_owned(), report.summary()));
        }
    }

    /// Takes in the definitions of a structure and answers its root, which the caller adds.
    fn splice(&mut self, mut structure: StepStructure) -> StepDefinition {
        let root = structure.definitions.remove(structure.root);
        let first = self.definitions.len();
        self.definitions.append(&mut structure.definitions);
        self.bodies.extend(first..self.definitions.len());
        let content = match root.content {
            StepContent::Assembly(mut components) => {
                components.iter_mut().for_each(|component| component.definition += first);
                StepContent::Assembly(components)
            }
            part => part,
        };
        StepDefinition { content, ..root }
    }

    /// A body's product id is made by SolidDraft, so it gives way to every other product's:
    /// one that is taken gets a number.
    fn number_bodies(&mut self) {
        let given = (0..self.definitions.len()).filter(|i| !self.bodies.contains(i));
        let mut taken: HashSet<String> = given.map(|i| self.definitions[i].part_number.clone()).collect();
        for &body in &self.bodies {
            let said = self.definitions[body].part_number.clone();
            let numbered = (2..).map(|n| format!("{said} {n}"));
            let id = std::iter::once(said.clone()).chain(numbered).find(|id| !taken.contains(id));
            let id = id.expect("numbers go on");
            taken.insert(id.clone());
            self.definitions[body].part_number = id;
        }
    }

    /// The STEP file the part was imported from, when writing it keeps everything the part
    /// holds: the part is that file's bodies, each once, and nothing more, in the file's
    /// colour.
    fn own_file(&self, head: &StepHead, colour: Option<[u8; 3]>) -> Option<Vec<u8>> {
        let file = head.step_file.as_ref()?;
        let bodies = self.kernel.source_solid_names(ImportFormat::Step, file).ok()?;
        let all = match head.step_solids.as_slice() {
            [None] => bodies.len() == 1,
            held => held.len() == bodies.len() && bodies.iter().all(|b| held.iter().any(|h| h.as_ref() == Some(b))),
        };
        if !all {
            return None;
        }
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

/// Whether `stem` is what a STEP import calls the file of the part `name`. An imported
/// part may also carry the number that tells two files of one name apart.
fn named_for(stem: &str, name: &str, imported: bool) -> bool {
    let kept = file_stem(name);
    let numbered = || {
        let number = stem.strip_prefix(&kept)?.strip_prefix(' ')?;
        number.parse::<u32>().ok().filter(|&k| k >= 2 && k.to_string() == number)
    };
    stem == kept || (imported && numbered().is_some())
}

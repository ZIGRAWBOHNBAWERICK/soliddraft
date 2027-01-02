//! An open assembly written as one STEP file: each distinct part once, each distinct
//! arrangement of a sub-assembly once, and a placement for every occurrence.
//!
//! It is written in two halves, so a window can rebuild off its own thread: [`StepPlan::read`]
//! takes what the open document holds, and [`StepPlan::write`] needs only that.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use serde_json::Value;
use soliddraft_document::{ConfigurationId, ContentHash, DocKind, DocumentId};
use soliddraft_kernel_api::pmi::{Pmi, PmiItem, PmiKind, StepFace, StepProductNotes};
use soliddraft_kernel_api::{ImportFormat, Kernel, StepComponent, StepContent, StepDefinition, StepStructure};
use soliddraft_model::Feature;
use soliddraft_model::{Document as PartDocument, StepHead};

use super::{RECORD_FORMAT, file_stem, said};
use crate::cuts::shape::apply_features;
use crate::document::AssemblyDocument;
use crate::file::AssemblyPackage;
use crate::occurrence::{Flags, OccurrenceIndex};
use crate::schema::{AssemblyFace, AssemblyPmi};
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
    Assembly { name: String, part_number: String, components: Vec<Placed>, pmi: Box<AssemblyPmi> },
}

/// A part's file, the configuration shown and what assembly cuts add to it.
type PartFile = (Vec<u8>, Option<ConfigurationId>, Arc<Vec<Feature>>);

/// A distinct part still to be written.
struct PartJob {
    /// Its document, by which an assembly's own information names its faces.
    document: DocumentId,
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
            plan: StepPlan { nodes: Vec::new(), notes: doc.doubts() },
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
        // The faces each part's own file has to say the numbers of.
        let mut wanted: BTreeMap<DocumentId, BTreeSet<String>> = BTreeMap::new();
        for node in &self.nodes {
            if let Node::Assembly { pmi, .. } = node {
                for item in &pmi.items {
                    let _ = item.try_map(|face: &AssemblyFace| {
                        wanted.entry(face.part).or_default().insert(face.key.clone());
                        Ok::<_, std::convert::Infallible>(())
                    });
                }
            }
        }
        let mut writer = Writer {
            source,
            kernel,
            definitions: Vec::new(),
            bodies: Vec::new(),
            parts: 0,
            notes: self.notes,
            wanted,
            faces: BTreeMap::new(),
            product_notes: BTreeMap::new(),
        };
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
                Node::Assembly { name, part_number, components, pmi } => {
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
                        let said = writer.product_notes(&name, &components, &pmi);
                        let content = StepContent::Assembly(components);
                        let definition = StepDefinition { name, part_number, content };
                        // Two sub-assembly occurrences arranged alike that say the same are one
                        // definition; a flexible one posed differently is its own.
                        let found = writer.definitions.iter().enumerate().position(|(index, d)| {
                            *d == definition && writer.product_notes.get(&index) == said.as_ref()
                        });
                        let index = found.unwrap_or_else(|| writer.add(definition));
                        if let Some(said) = said {
                            writer.product_notes.insert(index, said);
                        }
                        (index, occurrences)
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
        let structure = StepStructure {
            root,
            definitions: std::mem::take(&mut writer.definitions),
            notes: std::mem::take(&mut writer.product_notes),
            ..Default::default()
        };
        let bytes = writer.write(structure)?;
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
            let label = doc.tree_label(child);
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
        let pmi = if row == OccurrenceIndex::ROOT {
            doc.assembly().pmi.clone()
        } else {
            let def = doc.table().definition(row);
            doc.store().get(def).assembly.as_ref().map(|a| a.pmi.clone()).unwrap_or_default()
        };
        self.add(Node::Assembly { name, part_number, components, pmi: Box::new(pmi) })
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
        let node = self.add(Node::Part(PartJob { document: key.0, stem, file, colours }));
        self.parts.insert(key, node);
        node
    }
}

/// An assembly's name and product id: what its STEP file gave it while it is the file
/// that import wrote, and otherwise its file's name.
fn assembly_name(doc: &AssemblyDocument, row: OccurrenceIndex) -> (String, String) {
    let (stem, name, record) = if row == OccurrenceIndex::ROOT {
        (doc.path().map(|_| doc.name().to_owned()), doc.assembly().name.clone(), doc.assembly().import.clone())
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
    /// The faces of each part that an assembly's own information is on.
    wanted: BTreeMap<DocumentId, BTreeSet<String>>,
    /// By definition, a part's document and the number of each wanted face in its file.
    faces: BTreeMap<usize, (DocumentId, BTreeMap<String, u64>)>,
    /// What each assembly's definition says of itself.
    product_notes: BTreeMap<usize, StepProductNotes>,
}

/// Whether a file's dimension needs a value and this item has none to give: an assembly's are
/// written as they state them, with no faces measured.
fn states_none(item: &PmiItem<AssemblyFace>, pmi: &AssemblyPmi) -> bool {
    if pmi.stated.contains_key(&item.id) || pmi.holes.contains_key(&item.id) {
        return false;
    }
    match &item.kind {
        PmiKind::Size { nominal, .. } | PmiKind::Location { nominal, .. } => nominal.is_none(),
        PmiKind::Hole { .. }
        | PmiKind::Slot { .. }
        | PmiKind::Width { .. }
        | PmiKind::Chamfer { .. }
        | PmiKind::EdgeBreak { .. }
        | PmiKind::BasicAngle { .. } => true,
        _ => false,
    }
}

/// A part's definition and the number of each wanted face in its file.
type Written = (StepDefinition, BTreeMap<String, u64>);

impl Writer<'_> {
    /// The file of `structure`. It is always written: what an assembly says of itself is left
    /// out and named where the file cannot hold it.
    fn write(&mut self, mut structure: StepStructure) -> Result<Vec<u8>, String> {
        let refused = match self.kernel.write_step_structure(&structure) {
            Err(e) if !structure.notes.is_empty() => said(e),
            written => return written.map_err(said),
        };
        for (index, notes) in std::mem::take(&mut structure.notes) {
            let name = &structure.definitions[index].name;
            let items = notes.pmi.items.iter().map(|item| format!("{name}: {}", item.id));
            let all = items.chain([format!("{name}: notes")]);
            let why = format!("the file cannot hold it, so it is not written ({refused})");
            self.notes.extend(all.map(|what| (what, why.clone())));
        }
        self.kernel.write_step_structure(&structure).map_err(said)
    }

    fn add(&mut self, definition: StepDefinition) -> usize {
        self.definitions.push(definition);
        self.definitions.len() - 1
    }

    /// The definition of a part. One that cannot be written is named and left out.
    fn part(&mut self, job: PartJob) -> Option<usize> {
        let label = job.stem.clone();
        let document = job.document;
        match self.part_definition(job) {
            Ok((definition, faces)) => {
                self.parts += 1;
                let index = self.add(definition);
                self.faces.insert(index, (document, faces));
                Some(index)
            }
            Err(e) => {
                self.notes.push((format!("{label} (left out)"), e));
                None
            }
        }
    }

    /// What an assembly that places `components` says of itself, with each face as the
    /// number a part's file gave it. An item on a face no file holds is named and left out.
    fn product_notes(
        &mut self,
        name: &str,
        components: &[StepComponent],
        pmi: &AssemblyPmi,
    ) -> Option<StepProductNotes> {
        if pmi.is_empty() {
            return None;
        }
        // The parts placed, at every depth, in the order the tree has them.
        let mut placed = Vec::new();
        let mut stack: Vec<usize> = components.iter().rev().map(|c| c.definition).collect();
        let mut seen = HashSet::new();
        while let Some(index) = stack.pop() {
            if !seen.insert(index) {
                continue;
            }
            match &self.definitions[index].content {
                StepContent::Assembly(inner) => stack.extend(inner.iter().rev().map(|c| c.definition)),
                StepContent::Part { .. } => placed.push(index),
            }
        }
        let face = |wanted: &AssemblyFace| {
            placed.iter().find_map(|&definition| {
                let (part, faces) = self.faces.get(&definition)?;
                let face = *faces.get(&wanted.key).filter(|_| *part == wanted.part)?;
                Some(StepFace { definition, face })
            })
        };
        let mut items = Vec::with_capacity(pmi.items.len());
        let mut lost: Vec<String> = Vec::new();
        let mut left_out = Vec::new();
        for item in &pmi.items {
            if states_none(item, pmi) {
                let why = "it states no value, so it is not written";
                left_out.push((format!("{name}: {}", item.id), why.to_owned()));
                continue;
            }
            let written = (!lost.iter().any(|letter| item.references_datum(letter)))
                .then(|| item.try_map(|key| face(key).ok_or(())).ok())
                .flatten();
            match written {
                Some(item) => items.push(item),
                None => {
                    if let PmiKind::Datum { letter, .. } = &item.kind {
                        lost.push(letter.clone());
                    }
                    let why = "it is on a face that is not in the file, so it is not written";
                    left_out.push((format!("{name}: {}", item.id), why.to_owned()));
                }
            }
        }
        self.notes.extend(left_out);
        let kept: HashSet<&str> = items.iter().map(|item| item.id.as_str()).collect();
        let mut stated = pmi.stated.clone();
        stated.retain(|id, _| kept.contains(id.as_str()));
        let mut holes = pmi.holes.clone();
        holes.retain(|id, _| kept.contains(id.as_str()));
        Some(StepProductNotes { pmi: Pmi { items, part: pmi.notes.clone() }, holes, stated })
    }

    fn part_definition(&mut self, job: PartJob) -> Result<Written, String> {
        let PartJob { document, stem, file, colours } = job;
        let keys: Vec<String> = self.wanted.get(&document).into_iter().flatten().cloned().collect();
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
        let mut faces = BTreeMap::new();
        // A part cut in the assembly is no longer the file it was imported from.
        let step = match self.own_file(&head, colour).filter(|_| cuts.is_empty()) {
            // Its faces are named for their numbers in it.
            Some(file) => {
                let number = |key: &String| Some((key.clone(), key.strip_prefix('#')?.parse().ok()?));
                faces = keys.iter().filter_map(number).collect();
                file
            }
            None => {
                let mut part = self.source.exact(&bytes, configuration)?;
                apply_features(&mut part, &cuts);
                // Several bodies are written as their own assembly under the part's name.
                if part.live_bodies().len() > 1 {
                    let (structure, report) = part.step_bodies(&name, &part_number, shown)?;
                    self.note(&name, soliddraft_exchange::Report::Step(report));
                    return Ok((self.splice(structure), faces));
                }
                let out = if keys.is_empty() {
                    part.export(soliddraft_exchange::Format::Step)?
                } else {
                    let (out, numbers) = part.export_step_naming(&keys)?;
                    let named = keys.iter().zip(numbers).filter_map(|(key, n)| Some((key.clone(), n?)));
                    faces = named.collect();
                    out
                };
                self.note(&name, out.report);
                out.bytes
            }
        };
        let content = StepContent::Part { step, colour: shown };
        Ok((StepDefinition { name, part_number, content }, faces))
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
        (own == colour && !added).then(|| file.to_vec())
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

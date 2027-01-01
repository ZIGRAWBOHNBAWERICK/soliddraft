//! An open assembly written as one STEP file: each distinct part once, each distinct
//! arrangement of a sub-assembly once, and a placement for every occurrence.
//!
//! It is written in two halves, so a window can rebuild off its own thread: [`StepPlan::read`]
//! takes what the open document holds, and [`StepPlan::write`] needs only that.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use serde_json::Value;
use soliddraft_document::{ConfigurationId, ContentHash, DocKind, DocumentId};
use soliddraft_kernel_api::{ImportFormat, Kernel, StepComponent, StepContent, StepDefinition, StepStructure};
use soliddraft_model::Feature;
use soliddraft_model::{Document as PartDocument, StepHead};

use super::{RECORD_FORMAT, entity, file_stem, said, simple_record, step_real, step_ref, step_statements, step_text};
use crate::cuts::shape::apply_features;
use crate::document::AssemblyDocument;
use crate::file::AssemblyPackage;
use crate::occurrence::{Flags, OccurrenceIndex};
use crate::schema::{AssemblyPmi, AssemblyPmiItem};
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
    Assembly { name: String, part_number: String, components: Vec<Placed>, pmi: AssemblyPmi },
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
        let mut writer =
            Writer { source, kernel, definitions: Vec::new(), bodies: Vec::new(), parts: 0, notes: self.notes };
        // Each node's definition and the parts it places, or `None` when it wrote nothing.
        let mut made: Vec<Option<(usize, usize)>> = Vec::with_capacity(self.nodes.len());
        let mut pmi_by_definition: BTreeMap<usize, AssemblyPmi> = BTreeMap::new();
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
                        let content = StepContent::Assembly(components);
                        let definition = StepDefinition { name, part_number, content };
                        // Two sub-assembly occurrences arranged alike are one definition; a
                        // flexible one posed differently is its own.
                        let found = writer.definitions.iter().position(|d| *d == definition);
                        let index = found.unwrap_or_else(|| writer.add(definition));
                        if !pmi.is_empty() {
                            merge_pmi(pmi_by_definition.entry(index).or_default(), &pmi);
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
        let structure = StepStructure { root, definitions: writer.definitions, problems: Vec::new() };
        let bytes = writer.kernel.write_step_structure(&structure).map_err(said)?;
        let bytes = if pmi_by_definition.is_empty() {
            bytes
        } else {
            attach_assembly_pmi(&bytes, &structure.definitions, &pmi_by_definition)
        };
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
        self.add(Node::Assembly { name, part_number, components, pmi })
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
        (own == colour && !added).then(|| file.to_vec())
    }
}

struct Fresh(u64);

impl Fresh {
    fn next(&mut self) -> u64 {
        let id = self.0;
        self.0 += 1;
        id
    }
}

fn merge_pmi(into: &mut AssemblyPmi, from: &AssemblyPmi) {
    if into.notes.standard.is_none() {
        into.notes.standard = from.notes.standard;
    }
    if into.notes.general_tolerance.is_none() {
        into.notes.general_tolerance = from.notes.general_tolerance.clone();
    }
    if into.notes.material.is_none() {
        into.notes.material = from.notes.material.clone();
    }
    for note in &from.notes.notes {
        if !into.notes.notes.contains(note) {
            into.notes.notes.push(note.clone());
        }
    }
    for item in &from.items {
        if !into.items.contains(item) {
            into.items.push(item.clone());
        }
    }
}

fn step_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

fn push_note(added: &mut String, fresh: &mut Fresh, pd: u64, context: u64, label: &str, text: &str) {
    let prop = fresh.next();
    let rep = fresh.next();
    let item = fresh.next();
    let gp = fresh.next();
    let gpa = fresh.next();
    let pdr = fresh.next();
    let quoted = step_quote(label);
    let value = step_quote(text);
    added.push_str(&format!(
        "#{prop}=PROPERTY_DEFINITION({quoted},'user defined attribute',#{pd});\n\
         #{rep}=REPRESENTATION('',(#{item}),#{context});\n\
         #{item}=DESCRIPTIVE_REPRESENTATION_ITEM({quoted},{value});\n\
         #{gp}=GENERAL_PROPERTY({quoted},{quoted},'user defined attribute');\n\
         #{gpa}=GENERAL_PROPERTY_ASSOCIATION('','',#{gp},#{prop});\n\
         #{pdr}=PROPERTY_DEFINITION_REPRESENTATION(#{prop},#{rep});\n"
    ));
}

fn push_asme(added: &mut String, fresh: &mut Fresh, pd: u64) {
    let context = fresh.next();
    let app = fresh.next();
    let role = fresh.next();
    let assoc = fresh.next();
    let document = fresh.next();
    let document_type = fresh.next();
    let reference = fresh.next();
    added.push_str(&format!(
        "#{document_type}=DOCUMENT_TYPE('configuration controlled document version');\n\
         #{document}=DOCUMENT('ASME Y14.5-2018','Geometrical tolerancing','',#{document_type});\n\
         #{app}=APPLICATION_CONTEXT('geometrical dimensioning and tolerancing representation');\n\
         #{role}=PRODUCT_DEFINITION_CONTEXT_ROLE('additional context','');\n\
         #{context}=PRODUCT_DEFINITION_CONTEXT('',#{app},'design');\n\
         #{assoc}=PRODUCT_DEFINITION_CONTEXT_ASSOCIATION(#{pd},#{context},#{role});\n\
         #{reference}=APPLIED_DOCUMENT_REFERENCE(#{document},'',(#{context}));\n"
    ));
}

fn measure_item(added: &mut String, fresh: &mut Fresh, value: f64, unit: u64) -> u64 {
    let measure = fresh.next();
    added.push_str(&format!(
        "#{measure}=(LENGTH_MEASURE_WITH_UNIT()MEASURE_REPRESENTATION_ITEM()MEASURE_WITH_UNIT(POSITIVE_LENGTH_MEASURE({}),#{unit})REPRESENTATION_ITEM('nominal value'));\n",
        step_real(value)
    ));
    measure
}

fn measure_simple(added: &mut String, fresh: &mut Fresh, value: f64, unit: u64) -> u64 {
    let measure = fresh.next();
    added.push_str(&format!(
        "#{measure}=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE({}),#{unit});\n",
        step_real(value)
    ));
    measure
}

fn push_size_tolerance(added: &mut String, fresh: &mut Fresh, dim: u64, tolerance: &str, unit: u64) {
    let text = tolerance.trim();
    let deviations = if let Some(value) = text.strip_prefix('±').or_else(|| text.strip_prefix("+-")) {
        value
            .trim()
            .parse::<f64>()
            .ok()
            .map(|value| (-value, value))
    } else if let Some((upper, lower)) = text.split_once('/') {
        let upper = upper.trim().trim_start_matches('+').parse::<f64>().ok();
        let lower = lower.trim().trim_start_matches('+').parse::<f64>().ok();
        upper.zip(lower).map(|(upper, lower)| (lower, upper))
    } else {
        None
    };
    if let Some((lower, upper)) = deviations {
        let low = measure_simple(added, fresh, lower, unit);
        let high = measure_simple(added, fresh, upper, unit);
        let value = fresh.next();
        added.push_str(&format!("#{value}=TOLERANCE_VALUE(#{low},#{high});\n"));
        let link = fresh.next();
        added.push_str(&format!("#{link}=PLUS_MINUS_TOLERANCE(#{value},#{dim});\n"));
        return;
    }
    let letters: String = text.chars().take_while(|c| c.is_ascii_alphabetic()).collect();
    let digits: String = text.chars().skip_while(|c| c.is_ascii_alphabetic()).collect();
    if !letters.is_empty() && !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit())
        && let Ok(number) = digits.parse::<u32>()
    {
        let kind = if letters.chars().next().is_some_and(|c| c.is_ascii_uppercase()) { "hole" } else { "shaft" };
        let fits = fresh.next();
        added.push_str(&format!(
            "#{fits}=LIMITS_AND_FITS({},'{kind}','{number}','');\n",
            step_quote(&letters)
        ));
        let link = fresh.next();
        added.push_str(&format!("#{link}=PLUS_MINUS_TOLERANCE(#{fits},#{dim});\n"));
    }
}

fn tolerance_subtype(characteristic: &str) -> String {
    match characteristic.trim().to_lowercase().as_str() {
        "flatness" => "FLATNESS_TOLERANCE".into(),
        "straightness" => "STRAIGHTNESS_TOLERANCE".into(),
        "roundness" | "circularity" => "ROUNDNESS_TOLERANCE".into(),
        "cylindricity" => "CYLINDRICITY_TOLERANCE".into(),
        "profile of a line" | "profile of line" | "line profile" => "PROFILE_OF_LINE_TOLERANCE".into(),
        "profile of a surface" | "profile of surface" | "surface profile" => "SURFACE_PROFILE_TOLERANCE".into(),
        "angularity" => "ANGULARITY_TOLERANCE".into(),
        "parallelism" => "PARALLELISM_TOLERANCE".into(),
        "perpendicularity" => "PERPENDICULARITY_TOLERANCE".into(),
        "position" => "POSITION_TOLERANCE".into(),
        "concentricity" | "coaxiality" => "COAXIALITY_TOLERANCE".into(),
        "symmetry" => "SYMMETRY_TOLERANCE".into(),
        "circular runout" => "CIRCULAR_RUNOUT_TOLERANCE".into(),
        "total runout" => "TOTAL_RUNOUT_TOLERANCE".into(),
        other => {
            let words: Vec<String> = other.split_whitespace().map(str::to_uppercase).collect();
            format!("{}_TOLERANCE", if words.is_empty() { "GEOMETRIC".into() } else { words.join("_") })
        }
    }
}

/// Appends the assembly-level notes, sizes and tolerances to the STEP file the kernel
/// wrote, each on the product definition of the assembly it belongs to.
fn attach_assembly_pmi(
    bytes: &[u8],
    definitions: &[StepDefinition],
    pmi_by_definition: &BTreeMap<usize, AssemblyPmi>,
) -> Vec<u8> {
    let Ok(text) = std::str::from_utf8(bytes) else { return bytes.to_vec() };
    let statements = step_statements(text);
    if statements.is_empty() {
        return bytes.to_vec();
    }
    let mut bodies: BTreeMap<u64, String> = BTreeMap::new();
    let mut simple: BTreeMap<u64, (String, Vec<String>)> = BTreeMap::new();
    let mut max_id = 0u64;
    for (start, end) in statements {
        let Some((id, body)) = entity(&text[start..end]) else { continue };
        max_id = max_id.max(id);
        if let Some((kind, params)) = simple_record(body) {
            simple.insert(id, (kind.to_owned(), params));
        }
        bodies.insert(id, body.to_owned());
    }
    let mut products: BTreeMap<u64, (String, String)> = BTreeMap::new();
    let mut formation_product: BTreeMap<u64, u64> = BTreeMap::new();
    let mut pd_product: BTreeMap<u64, u64> = BTreeMap::new();
    let mut pds_by_pd: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
    for (&id, (kind, params)) in &simple {
        match kind.as_str() {
            "PRODUCT" if params.len() >= 2 => {
                if let (Some(number), Some(name)) = (step_text(&params[0]), step_text(&params[1])) {
                    products.insert(id, (number, name));
                }
            }
            k if k.starts_with("PRODUCT_DEFINITION_FORMATION") && params.len() >= 3 => {
                if let Some(product) = step_ref(&params[2]) {
                    formation_product.insert(id, product);
                }
            }
            "PRODUCT_DEFINITION" if params.len() >= 3 => {
                if let Some(formation) = step_ref(&params[2]) {
                    pd_product.insert(id, formation);
                }
            }
            "PRODUCT_DEFINITION_SHAPE" if params.len() >= 3 => {
                if let Some(pd) = step_ref(&params[2]) {
                    pds_by_pd.entry(pd).or_default().push(id);
                }
            }
            _ => {}
        }
    }
    let mut products_in_file: Vec<(u64, String, String)> = Vec::new();
    for (&pd, &formation) in &pd_product {
        let Some(&product) = formation_product.get(&formation) else { continue };
        let Some((number, name)) = products.get(&product) else { continue };
        products_in_file.push((pd, number.clone(), name.clone()));
    }
    products_in_file.sort_by_key(|(pd, ..)| *pd);
    let mut used: HashSet<u64> = HashSet::new();
    let mut targets: Vec<(u64, AssemblyPmi)> = Vec::new();
    for (&def_index, pmi) in pmi_by_definition {
        let Some(definition) = definitions.get(def_index) else { continue };
        let pick = products_in_file
            .iter()
            .find(|(pd, n, p)| !used.contains(pd) && *p == definition.name && *n == definition.part_number)
            .or_else(|| products_in_file.iter().find(|(pd, _, p)| !used.contains(pd) && *p == definition.name))
            .or_else(|| products_in_file.iter().find(|(pd, n, _)| !used.contains(pd) && *n == definition.part_number));
        if let Some((pd, ..)) = pick {
            used.insert(*pd);
            targets.push((*pd, pmi.clone()));
        }
    }
    if targets.is_empty() {
        return bytes.to_vec();
    }
    let mut fresh = Fresh(max_id + 1);
    let mut added = String::new();
    let context = bodies
        .iter()
        .find(|(_, body)| body.contains("GEOMETRIC_REPRESENTATION_CONTEXT(3)"))
        .or_else(|| bodies.iter().find(|(_, body)| body.contains("GEOMETRIC_REPRESENTATION_CONTEXT")))
        .map(|(id, _)| *id)
        .unwrap_or_else(|| {
            let id = fresh.next();
            added.push_str(&format!(
                "#{id}=(GEOMETRIC_REPRESENTATION_CONTEXT(3)REPRESENTATION_CONTEXT('',''));\n"
            ));
            id
        });
    let unit = bodies
        .iter()
        .find(|(_, body)| body.contains("LENGTH_UNIT") && body.contains("SI_UNIT"))
        .or_else(|| {
            bodies.iter().find(|(_, body)| body.contains("LENGTH_UNIT") && body.contains("CONVERSION_BASED_UNIT"))
        })
        .map(|(id, _)| *id)
        .unwrap_or_else(|| {
            let id = fresh.next();
            added.push_str(&format!("#{id}=(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.));\n"));
            id
        });
    for (pd, pmi) in targets {
        let pds = pds_by_pd.get(&pd).and_then(|list| list.first().copied()).unwrap_or_else(|| {
            let id = fresh.next();
            added.push_str(&format!("#{id}=PRODUCT_DEFINITION_SHAPE('','',#{pd});\n"));
            id
        });
        if pmi.notes.standard.is_some() {
            push_asme(&mut added, &mut fresh, pd);
        }
        if let Some(text) = &pmi.notes.general_tolerance {
            push_note(&mut added, &mut fresh, pd, context, "general tolerance", text);
        }
        if let Some(text) = &pmi.notes.material {
            push_note(&mut added, &mut fresh, pd, context, "material", text);
        }
        for (index, note) in pmi.notes.notes.iter().enumerate() {
            push_note(&mut added, &mut fresh, pd, context, &format!("note {}", index + 1), note);
        }
        for item in &pmi.items {
            let aspect = fresh.next();
            added.push_str(&format!("#{aspect}=SHAPE_ASPECT('','',#{pds},.T.);\n"));
            if item.kind == "tolerance" {
                let value = item.tolerance.as_deref().and_then(|v| v.trim().parse::<f64>().ok()).unwrap_or(0.0);
                let measure = fresh.next();
                added.push_str(&format!(
                    "#{measure}=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE({}),#{unit});\n",
                    step_real(value)
                ));
                let subtype = tolerance_subtype(item.characteristic.as_deref().unwrap_or("geometric"));
                let tolerance = fresh.next();
                if item.datums.is_empty() {
                    added.push_str(&format!(
                        "#{tolerance}={subtype}({},{},#{measure},#{aspect});\n",
                        step_quote(&item.name),
                        "''"
                    ));
                } else {
                    let system = fresh.next();
                    let labels = item.datums.join("|");
                    added.push_str(&format!(
                        "#{system}=DATUM_SYSTEM({},'',#{pds},.F.,());\n",
                        step_quote(&labels)
                    ));
                    added.push_str(&format!(
                        "#{tolerance}=(GEOMETRIC_TOLERANCE({},'',#{measure},#{aspect})\
                         GEOMETRIC_TOLERANCE_WITH_DATUM_REFERENCE((#{system}))\
                         {subtype}());\n",
                        step_quote(&item.name)
                    ));
                }
                let attribute = fresh.next();
                added.push_str(&format!(
                    "#{attribute}=ID_ATTRIBUTE({},#{tolerance});\n",
                    step_quote(&item.name)
                ));
                continue;
            }
            let dim = fresh.next();
            let description = item.description.as_deref().unwrap_or(if item.kind == "location" {
                "linear distance"
            } else {
                "diameter"
            });
            if item.kind == "location" {
                added.push_str(&format!(
                    "#{dim}=DIMENSIONAL_LOCATION({},'',#{aspect},#{aspect});\n",
                    step_quote(description)
                ));
            } else {
                added.push_str(&format!(
                    "#{dim}=DIMENSIONAL_SIZE(#{aspect},{});\n",
                    step_quote(description)
                ));
            }
            if let Some(nominal) = item.nominal {
                let measure = measure_item(&mut added, &mut fresh, nominal, unit);
                let rep = fresh.next();
                added.push_str(&format!(
                    "#{rep}=SHAPE_DIMENSION_REPRESENTATION('',(#{measure}),#{context});\n"
                ));
                let dcr = fresh.next();
                added.push_str(&format!("#{dcr}=DIMENSIONAL_CHARACTERISTIC_REPRESENTATION(#{dim},#{rep});\n"));
            }
            if let Some(tolerance) = &item.tolerance {
                push_size_tolerance(&mut added, &mut fresh, dim, tolerance, unit);
            }
            let attribute = fresh.next();
            added.push_str(&format!("#{attribute}=ID_ATTRIBUTE({},#{dim});\n", step_quote(&item.name)));
        }
    }
    let at = text.rfind("ENDSEC;").unwrap_or(text.len());
    let mut out = String::with_capacity(text.len() + added.len() + 8);
    out.push_str(&text[..at]);
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(&added);
    out.push_str(&text[at..]);
    out.into_bytes()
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

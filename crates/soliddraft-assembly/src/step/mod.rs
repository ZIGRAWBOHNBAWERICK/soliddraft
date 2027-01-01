//! STEP assemblies: a file opened as an assembly of part and sub-assembly documents
//! ([`StepImport`]), and an open assembly written back as one file ([`write_step`]).
//!
//! Each distinct part becomes one `.dwprt` that keeps its own single-part STEP file, as
//! any imported part does; each sub-assembly one `.dwasm`; each occurrence a component
//! with the instance's name and placement. Components get no mates: they stay where the
//! file puts them.

mod write;

pub use write::{StepPlan, StepWritten, write_step};

use soliddraft_kernel_api::KernelError;

/// A kernel's refusal of a file: its own sentence, without the error's kind.
pub(crate) fn said(error: KernelError) -> String {
    match error {
        KernelError::InvalidInput(message) => message,
        other => other.to_string(),
    }
}

use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
#[cfg(not(target_arch = "wasm32"))]
use std::path::{Path, PathBuf};
use std::sync::Arc;

use glam::{DQuat, DVec3};
use serde_json::json;
use soliddraft_document::{ConfigScope, DocKind, DocRef, DocumentId};
use soliddraft_kernel_api::pmi::{PmiKind, StepPmi};
use soliddraft_kernel_api::{
    BodyAccuracy, BodyKind, ImportFormat, Kernel, StepComponent, StepContent, StepDefinition, StepStructure,
};
use soliddraft_materials::{Appearance, Srgb};
use soliddraft_model::configs::{self, PART_NUMBER};
use soliddraft_model::{
    AppearanceTarget, Command, Document as PartDocument, FeatureKind, FeatureStatus, ImportStepFeature,
};
use soliddraft_tessellation::Level;

use crate::file::{FileError, RefCopy};
#[cfg(not(target_arch = "wasm32"))]
use crate::members::{free_folder, write_beside};
use crate::placement::Placement;
use crate::schema::{Assembly, AssemblyFace, AssemblyPmi};

/// The tag of the record an assembly from a STEP file keeps in `import.json`: what the
/// file called it and its product id, which an assembly has no field for.
const RECORD_FORMAT: &str = "soliddraft-step-assembly/1";

/// A STEP assembly being opened: its structure is read, and its parts are built one at a
/// time by [`StepImport::step`], so the caller can show progress and stop.
pub struct StepImport {
    kernel: Arc<dyn Kernel>,
    structure: StepStructure,
    queue: VecDeque<usize>,
    parts: BTreeMap<usize, Part>,
    total: usize,
    problems: Vec<String>,
    inexact: Vec<String>,
    surfaces: Vec<String>,
    /// What the file says of each assembly itself, by definition.
    pmi: BTreeMap<usize, StepPmi>,
}

struct Part {
    id: DocumentId,
    bytes: Vec<u8>,
    copy: RefCopy,
}

#[cfg(not(target_arch = "wasm32"))]
impl StepImport {
    /// The file [`StepImport::write`] would write for `out`, or why it may not: it ends
    /// in `.dwasm`, it is not the STEP file `source`, and it replaces a file only when
    /// `replace` says so.
    pub fn target(source: &Path, out: &Path, replace: bool) -> Result<PathBuf, String> {
        if DocKind::of_path(out) != Some(DocKind::Assembly) {
            return Err("the assembly to write must end in .dwasm".into());
        }
        let out = soliddraft_document::kind::saved_path(out, DocKind::Assembly);
        if matches!((source.canonicalize(), out.canonicalize()), (Ok(a), Ok(b)) if a == b) {
            return Err("the assembly to write is the STEP file itself; give it another name".into());
        }
        if !replace && out.symlink_metadata().is_ok() {
            return Err(format!("{} already exists and was left as it is", out.display()));
        }
        Ok(out)
    }

    /// Builds what is left and writes the assembly read from `source` as `out`, its parts
    /// and sub-assemblies in a new folder beside it named for it with `.parts`. No file
    /// but `out` is replaced, and a write that fails leaves nothing. Returns the
    /// assembly's path and what came in.
    pub fn write(self, source: &Path, out: &Path, replace: bool) -> Result<(PathBuf, StepDocuments), String> {
        let out = Self::target(source, out, replace)?;
        let stem = out.file_stem().map_or_else(|| "Imported".into(), |s| s.to_string_lossy().into_owned());
        let folder = free_folder(&out, Path::exists);
        let documents = self.finish(&folder.file_name().unwrap_or_default().to_string_lossy(), &stem)?;
        let root = documents.root_bytes().map_err(|e| e.to_string())?;
        let paths: Vec<PathBuf> = documents.files.iter().map(|(name, _)| folder.join(name)).collect();
        let files: Vec<(&Path, &[u8])> =
            paths.iter().zip(&documents.files).map(|(path, (_, bytes))| (path.as_path(), bytes.as_slice())).collect();
        write_beside(&folder, &files, || {
            soliddraft_document::save_atomic(&out, &root).map_err(|e| format!("cannot write {}: {e}", out.display()))
        })?;
        Ok((out, documents))
    }
}

/// The documents a STEP assembly became, not yet written anywhere.
pub struct StepDocuments {
    /// The root assembly's name.
    pub name: String,
    /// The root assembly, its id and the display copies it keeps.
    pub root: (DocumentId, Assembly, Vec<RefCopy>),
    /// The part and sub-assembly files, by name, in the folder the root places them from.
    pub files: Vec<(String, Vec<u8>)>,
    /// Distinct parts.
    pub parts: usize,
    /// Parts placed, counting every occurrence.
    pub occurrences: usize,
    /// What could not be read or was left out, in words.
    pub problems: Vec<String>,
    /// The parts that are not exact, by name.
    pub inexact: Vec<String>,
    /// The parts that came in as surfaces, by name.
    pub surfaces: Vec<String>,
}

impl StepDocuments {
    /// The root assembly's file.
    pub fn root_bytes(&self) -> Result<Vec<u8>, FileError> {
        let (id, assembly, copies) = &self.root;
        assembly.to_bytes(*id, None, copies)
    }

    /// One line: what came in and what did not.
    pub fn summary(&self) -> String {
        let plural = |n: usize| if n == 1 { "" } else { "s" };
        let mut line = format!("{}: {} part{}, {} placed", self.name, self.parts, plural(self.parts), self.occurrences);
        if !self.problems.is_empty() {
            line.push_str(&format!(" · {}", self.problems.join("; ")));
        }
        line
    }
}

/// Whether the file holds an assembly. Several products side by side, with nothing that
/// places them, are the bodies of one part, as CAD systems write a multi-body part.
fn is_assembly(source: &[u8], structure: &StepStructure) -> bool {
    let Some(StepContent::Assembly(components)) = structure.definitions.get(structure.root).map(|d| &d.content) else {
        return false;
    };
    // A quaternion and its negation are the same turn.
    let moved =
        |c: &StepComponent| c.translation_mm != [0.0; 3] || c.rotation[..3] != [0.0; 3] || c.rotation[3].abs() != 1.0;
    let part = |i: usize| matches!(structure.definitions[i].content, StepContent::Part { .. });
    // One part placed where its own file puts it is that part: some exporters wrap every
    // part this way.
    if let [only] = components.as_slice()
        && part(only.definition)
        && !moved(only)
        && structure.problems.is_empty()
    {
        return false;
    }
    // Mapped items place parts without a usage record.
    has_occurrences(source)
        || components.iter().enumerate().any(|(i, c)| {
            moved(c) || !part(c.definition) || components[..i].iter().any(|other| other.definition == c.definition)
        })
}

/// Whether the file places parts, so a failure to read its structure is the file's to
/// report rather than a reason to read it as one part.
fn has_occurrences(source: &[u8]) -> bool {
    const USAGE: &[u8] = b"NEXT_ASSEMBLY_USAGE_OCCURRENCE";
    source.windows(USAGE.len()).any(|w| w == USAGE)
}

/// The STEP file with every `CARTESIAN_TRANSFORMATION_OPERATOR_3D` that has a negative
/// scale rewritten as an orientation-reversing frame with the positive scale: the same
/// transformation, which a rigid placement can carry as a mirrored copy. Bytes with no
/// such operator are returned empty, so the caller reads the file it gave.
fn without_negative_scales(source: &[u8]) -> Vec<u8> {
    let text = match std::str::from_utf8(source) {
        Ok(text) => text,
        Err(_) => return Vec::new(),
    };
    let statements = step_statements(text);
    if statements.is_empty() {
        return Vec::new();
    }
    let mut directions = BTreeMap::new();
    let mut max_id = 0u64;
    let mut operators = Vec::new();
    for &(start, end) in &statements {
        let raw = &text[start..end];
        let Some((id, body)) = entity(raw) else { continue };
        max_id = max_id.max(id);
        if let Some(params) = simple_entity(body, "DIRECTION")
            && let Some([_, ratio]) = params.get(..2)
            && let Some([x, y, z]) = triple(ratio)
        {
            directions.insert(id, [x, y, z]);
        }
        if simple_entity(body, "CARTESIAN_TRANSFORMATION_OPERATOR_3D").is_some() {
            operators.push((start, end, id, body.to_owned()));
        }
    }
    if operators.is_empty() {
        return Vec::new();
    }
    let mut replacements: Vec<(usize, usize, String)> = Vec::new();
    let mut added = String::new();
    let mut next_id = max_id + 1;
    for (start, end, id, body) in operators {
        let Some(params) = simple_entity(&body, "CARTESIAN_TRANSFORMATION_OPERATOR_3D") else { continue };
        let offset = match params.len() {
            6 => 1,
            8 => 3,
            _ => continue,
        };
        let Some(scale) = params.get(offset + 3).map(String::as_str) else { continue };
        let scale = scale.trim();
        let Some(negative) = scale.strip_prefix('-') else { continue };
        let magnitude = negative.trim();
        let Ok(value) = magnitude.parse::<f64>() else { continue };
        if !(value.is_finite() && value > 0.0) {
            continue;
        }
        let axis = |index: usize| -> Option<Option<[f64; 3]>> {
            let param = params.get(offset + index)?.trim();
            if matches!(param, "$" | "*") {
                return Some(None);
            }
            let target = param.strip_prefix('#')?.parse::<u64>().ok()?;
            let [x, y, z] = directions.get(&target)?;
            Some(Some([*x, *y, *z]))
        };
        let (Some(axis1), Some(axis2), Some(axis3)) = (axis(0), axis(1), axis(4)) else { continue };
        let Some(old) = moved_axes(axis1, axis2, axis3) else { continue };
        let mut new_refs = Vec::with_capacity(3);
        for vector in old {
            let vector = vector.map(|v| -v);
            let id = next_id;
            next_id += 1;
            let [x, y, z] = vector.map(step_real);
            added.push_str(&format!("#{id}=DIRECTION('',({x},{y},{z}));\n"));
            new_refs.push(format!("#{id}"));
        }
        let mut written = params.clone();
        written[offset] = new_refs[0].clone();
        written[offset + 1] = new_refs[1].clone();
        written[offset + 3] = magnitude.to_owned();
        written[offset + 4] = new_refs[2].clone();
        let replacement = format!("#{id}=CARTESIAN_TRANSFORMATION_OPERATOR_3D({});", written.join(","));
        replacements.push((start, end, replacement));
    }
    if replacements.is_empty() {
        return Vec::new();
    }
    let insertion = text.rfind("ENDSEC;").unwrap_or(text.len());
    replacements.push((insertion, insertion, added));
    replacements.sort_by_key(|r| r.0);
    let mut out = String::with_capacity(text.len() + 64 * replacements.len());
    let mut at = 0;
    for (start, end, replacement) in replacements {
        if start < at {
            continue;
        }
        out.push_str(&text[at..start]);
        out.push_str(&replacement);
        at = end;
    }
    out.push_str(&text[at..]);
    out.into_bytes()
}

/// The ranges of the `#id=...;` entities of a Part 21 file, ignoring strings and comments.
fn step_statements(text: &str) -> Vec<(usize, usize)> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut segment = 0usize;
    let mut i = 0usize;
    let mut string = false;
    let mut comment = false;
    while i < bytes.len() {
        let c = bytes[i];
        if comment {
            if c == b'*' && bytes.get(i + 1) == Some(&b'/') {
                comment = false;
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if string {
            if c == b'\'' {
                if bytes.get(i + 1) == Some(&b'\'') {
                    i += 2;
                } else {
                    string = false;
                    i += 1;
                }
            } else {
                i += 1;
            }
            continue;
        }
        match c {
            b'\'' => {
                string = true;
                i += 1;
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                comment = true;
                i += 2;
            }
            b';' => {
                let end = i + 1;
                let raw = &text[segment..end];
                let trimmed = raw.trim_start();
                if trimmed.starts_with('#') {
                    out.push((segment + raw.len() - trimmed.len(), end));
                }
                segment = end;
                i += 1;
            }
            _ => i += 1,
        }
    }
    out
}

/// An entity's number and the text between `=` and `;`, without the ends.
fn entity(raw: &str) -> Option<(u64, &str)> {
    let rest = raw.strip_prefix('#')?.strip_suffix(';')?;
    let (id, body) = rest.split_once('=')?;
    Some((id.trim().parse().ok()?, body.trim()))
}

/// A simple entity's parameters, when its record is `KIND(...)` and nothing else.
fn simple_entity(body: &str, kind: &str) -> Option<Vec<String>> {
    let rest = body.strip_prefix(kind)?.trim_start();
    let inner = rest.strip_prefix('(')?.strip_suffix(')')?;
    let mut params = Vec::new();
    let mut depth = 0i32;
    let mut string = false;
    let mut from = 0usize;
    let bytes = inner.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let c = bytes[i];
        if string {
            if c == b'\'' {
                if bytes.get(i + 1) == Some(&b'\'') {
                    i += 2;
                    continue;
                }
                string = false;
            }
            i += 1;
            continue;
        }
        match c {
            b'\'' => string = true,
            b'(' => depth += 1,
            b')' => depth -= 1,
            b',' if depth == 0 => {
                params.push(inner[from..i].trim().to_owned());
                from = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    params.push(inner[from..].trim().to_owned());
    Some(params)
}

/// A list of three numbers in a parameter, such as a direction's ratios.
fn triple(param: &str) -> Option<[f64; 3]> {
    let inner = param.trim().strip_prefix('(')?.strip_suffix(')')?;
    let values: Vec<f64> = inner.split(',').map(|v| v.trim().parse().ok()).collect::<Option<_>>()?;
    match values.as_slice() {
        [x, y, z] => Some([*x, *y, *z]),
        _ => None,
    }
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn unit(v: [f64; 3]) -> [f64; 3] {
    let length = dot(v, v).sqrt();
    if length > 1e-12 { v.map(|c| c / length) } else { [0.0; 3] }
}

fn parallel(a: [f64; 3], b: [f64; 3]) -> bool {
    dot(cross(a, b), cross(a, b)) <= 1e-24 * dot(a, a).max(1.0) * dot(b, b).max(1.0)
}

/// The input frame, written or defaulted, that shows a point along its axes and scale:
/// the same rule a STEP reader gives a transformation operator.
fn moved_axes(axis1: Option<[f64; 3]>, axis2: Option<[f64; 3]>, axis3: Option<[f64; 3]>) -> Option<[[f64; 3]; 3]> {
    let up = [0.0, 0.0, 1.0];
    let third = match (axis3, axis1, axis2) {
        (Some(third), ..) => third,
        (None, Some(first), Some(second)) if parallel(first, up) => cross(first, second),
        _ => up,
    };
    if dot(third, third) < 1e-24 {
        return None;
    }
    let reference = |candidate: Option<[f64; 3]>| -> Option<[f64; 3]> {
        let choose = candidate
            .filter(|v| dot(*v, *v) > 1e-24 && !parallel(third, *v))
            .or_else(|| (!parallel(third, [1.0, 0.0, 0.0])).then_some([1.0, 0.0, 0.0]))
            .or_else(|| (!parallel(third, [0.0, 1.0, 0.0])).then_some([0.0, 1.0, 0.0]));
        let reference = choose?;
        let along = dot(reference, third) / dot(third, third);
        let projected = std::array::from_fn(|i| reference[i] - along * third[i]);
        (dot(projected, projected) > 1e-24).then(|| unit(projected))
    };
    let first = reference(axis1)?;
    let across = unit(cross(third, first));
    let mirrored = axis2.is_some_and(|second| dot(second, across) < 0.0);
    let second = if mirrored { across.map(|v| -v) } else { across };
    Some([first, second, unit(third)])
}

fn step_real(value: f64) -> String {
    let value = if value.abs() < 1e-12 { 0.0 } else { value };
    let mut text = format!("{value:.12}");
    while text.ends_with('0') {
        text.pop();
    }
    if text.contains('.') { text } else { format!("{text}.") }
}

/// The entity numbers of the records a part's STEP file holds.
fn records(step: &[u8]) -> BTreeSet<u64> {
    let Ok(text) = std::str::from_utf8(step) else { return BTreeSet::new() };
    step_statements(text).into_iter().filter_map(|(start, end)| Some(entity(&text[start..end])?.0)).collect()
}

/// What a STEP file says of the assembly `index` itself, on the faces of the parts it places.
/// `made` holds the parts that opened. What is on a face of none of them is named in
/// `problems` and left out.
fn adopted(
    structure: &StepStructure,
    index: usize,
    made: &BTreeMap<usize, Made>,
    read: StepPmi,
    problems: &mut Vec<String>,
) -> AssemblyPmi {
    let name = &structure.definitions[index].name;
    let mut placed = Vec::new();
    let mut stack = vec![index];
    let mut seen = HashSet::new();
    while let Some(i) = stack.pop() {
        if !seen.insert(i) {
            continue;
        }
        match &structure.definitions[i].content {
            StepContent::Assembly(components) => stack.extend(components.iter().rev().map(|c| c.definition)),
            StepContent::Part { step, .. } => {
                if let Some(id) = made.get(&i).and_then(|part| part.reference.id) {
                    placed.push((id, records(step)));
                }
            }
        }
    }
    let face = |key: &String| {
        let number: u64 = key.strip_prefix('#')?.parse().ok()?;
        let (part, _) = placed.iter().find(|(_, held)| held.contains(&number))?;
        Some(AssemblyFace { part: *part, key: key.clone() })
    };
    problems.extend(read.skipped.iter().map(|s| format!("{name}: {} {}: {}", s.kind, s.entity, s.reason)));
    let mut out = AssemblyPmi { notes: read.pmi.part, items: Vec::new(), stated: read.stated, holes: read.holes };
    // A file's datums come before what refers to them.
    let mut lost: Vec<String> = Vec::new();
    for item in &read.pmi.items {
        let placed = (!lost.iter().any(|letter| item.references_datum(letter)))
            .then(|| item.try_map(|key| face(key).ok_or(())).ok())
            .flatten();
        match placed {
            Some(item) => out.items.push(item),
            None => {
                if let PmiKind::Datum { letter, .. } = &item.kind {
                    lost.push(letter.clone());
                }
                problems.push(format!("{name}: {} is on a part that did not open, and was left out", item.id));
            }
        }
    }
    let kept: HashSet<&str> = out.items.iter().map(|item| item.id.as_str()).collect();
    out.stated.retain(|id, _| kept.contains(id.as_str()));
    out.holes.retain(|id, _| kept.contains(id.as_str()));
    out
}

impl StepImport {
    /// Reads the structure of a STEP file. `None` for a file of one part, which opens as a
    /// part.
    pub fn read(kernel: Arc<dyn Kernel>, source: &[u8]) -> Result<Option<StepImport>, String> {
        // A mirrored copy written with a negative scale is read as a mirrored copy with
        // square axes, which every placement reader understands.
        let normalized = without_negative_scales(source);
        let placed_source = if normalized.is_empty() { source } else { normalized.as_slice() };
        let structure = match kernel.read_step_structure(placed_source) {
            Ok(structure) => structure,
            Err(e) if has_occurrences(source) => return Err(said(e)),
            // The part import says what is wrong with a file that places nothing.
            Err(_) => return Ok(None),
        };
        if !is_assembly(source, &structure) {
            return Ok(None);
        }
        let queue: VecDeque<usize> = structure
            .definitions
            .iter()
            .enumerate()
            .filter(|(_, d)| matches!(d.content, StepContent::Part { .. }))
            .map(|(i, _)| i)
            .collect();
        let mut problems: Vec<String> =
            structure.problems.iter().map(|p| format!("{}: {}", p.name, p.reason)).collect();
        let total = queue.len();
        let (inexact, surfaces) = (Vec::new(), Vec::new());
        let (assemblies, products): (Vec<usize>, Vec<u64>) = structure
            .definitions
            .iter()
            .enumerate()
            .filter(|(_, d)| matches!(d.content, StepContent::Assembly(_)))
            .filter_map(|(i, _)| Some((i, *structure.products.get(&i)?)))
            .unzip();
        let read = match products.as_slice() {
            [] => Ok(Vec::new()),
            products => kernel.read_step_product_pmi(placed_source, products),
        };
        let pmi = match read {
            Ok(read) => assemblies.into_iter().zip(read).collect(),
            Err(e) => {
                problems.push(format!("The assembly's notes could not be read: {}", said(e)));
                BTreeMap::new()
            }
        };
        Ok(Some(StepImport {
            kernel,
            total,
            queue,
            parts: BTreeMap::new(),
            problems,
            inexact,
            surfaces,
            pmi,
            structure,
        }))
    }

    /// Parts built so far and in all.
    pub fn progress(&self) -> (usize, usize) {
        (self.total - self.queue.len(), self.total)
    }

    /// The name of the part [`StepImport::step`] builds next.
    pub fn next_part(&self) -> Option<&str> {
        self.queue.front().map(|&i| self.structure.definitions[i].name.as_str())
    }

    /// The part to build next, for [`build_part`], on this thread or another.
    pub fn next_definition(&self) -> Option<&StepDefinition> {
        self.queue.front().map(|&i| &self.structure.definitions[i])
    }

    /// Builds the next part. False once there is none left.
    pub fn step(&mut self) -> bool {
        let Some(definition) = self.next_definition() else { return false };
        let built = build_part(&self.kernel, definition);
        self.accept(built)
    }

    /// Takes what [`build_part`] made of the next part. False once there is none left. A
    /// part that cannot be read is named in the problems and left out.
    pub fn accept(&mut self, built: Result<BuiltPart, String>) -> bool {
        let Some(index) = self.queue.pop_front() else { return false };
        let name = &self.structure.definitions[index].name;
        let built = built.and_then(|b| Ok((placed(b.bytes)?, b.whole, b.drawn, b.exact, b.solid)));
        match built {
            Ok((part, whole, drawn, exact, solid)) => {
                if !exact {
                    self.inexact.push(name.clone());
                }
                if !solid {
                    self.surfaces.push(name.clone());
                }
                if !whole {
                    self.problems.push(format!("{name}: some of this part could not be read"));
                }
                if !drawn {
                    self.problems.push(format!("{name}: some faces of this part could not be drawn"));
                }
                self.parts.insert(index, part);
            }
            Err(_) => self.problems.push(format!("{name}: this part could not be read and was left out")),
        }
        !self.queue.is_empty()
    }

    /// The documents, once every part is built. `folder` is where the root places its
    /// files from, relative to itself: empty when they lie beside it. `stem` is the name
    /// the root's own file gets, without its extension.
    pub fn finish(mut self, folder: &str, stem: &str) -> Result<StepDocuments, String> {
        while self.step() {}
        // The structure names a part that did not open once; the build names it again.
        let mut seen = HashSet::new();
        self.problems.retain(|p| seen.insert(p.clone()));
        let mut names = FileNames::default();
        let mut made: BTreeMap<usize, Made> = BTreeMap::new();
        let mut files = Vec::new();
        let root = self.structure.root;
        let mut pmi = std::mem::take(&mut self.pmi);
        for index in order(&self.structure) {
            let definition = &self.structure.definitions[index];
            match &definition.content {
                StepContent::Part { .. } => {
                    let Some(part) = self.parts.remove(&index) else { continue };
                    let file = names.take(&definition.name, soliddraft_model::file::EXTENSION);
                    let revision = part.copy.revision.clone();
                    files.push((file.clone(), part.bytes));
                    let reference = DocRef::new(part.id, DocKind::Part, file, revision);
                    made.insert(index, Made { reference, copies: vec![part.copy], occurrences: 1 });
                }
                StepContent::Assembly(components) => {
                    let mut assembly = Assembly::new(definition.name.clone());
                    let mut copies: Vec<RefCopy> = Vec::new();
                    let mut occurrences = 0;
                    for component in components {
                        let Some(child) = made.get(&component.definition) else { continue };
                        let mut reference = child.reference.clone();
                        if index == root && !folder.is_empty() {
                            reference.path = format!("{folder}/{}", reference.path);
                        }
                        let source = assembly.add_source(reference);
                        let rotation = DQuat::from_array(component.rotation).normalize();
                        let placement = Placement::new(rotation, DVec3::from_array(component.translation_mm));
                        let id = assembly.add_component(source, placement);
                        let placed = assembly.component_mut(id).expect("just added");
                        placed.name = Some(component.name.clone()).filter(|n| !n.is_empty());
                        // The file says where each one is, and nothing says it moves.
                        placed.fixed = true;
                        occurrences += child.occurrences;
                        for copy in &child.copies {
                            if !copies.iter().any(|c| c.document == copy.document && c.revision == copy.revision) {
                                copies.push(copy.clone());
                            }
                        }
                    }
                    if assembly.components.is_empty() {
                        continue;
                    }
                    if let Some(read) = pmi.remove(&index) {
                        assembly.pmi = adopted(&self.structure, index, &made, read, &mut self.problems);
                    }
                    assembly.normalize();
                    let id = DocumentId::new();
                    if index == root {
                        assembly.import = Some(record(definition, stem));
                        let parts = files.iter().filter(|(n, _)| is_part(n)).count();
                        return Ok(StepDocuments {
                            name: definition.name.clone(),
                            root: (id, assembly, copies),
                            files,
                            parts,
                            occurrences,
                            problems: self.problems,
                            inexact: self.inexact,
                            surfaces: self.surfaces,
                        });
                    }
                    let file = names.take(&definition.name, soliddraft_document::kind::ASSEMBLY_EXTENSION);
                    assembly.import = Some(record(definition, file.rsplit_once('.').map_or(&file, |(stem, _)| stem)));
                    let revision = assembly.semantic_hash();
                    let bytes = assembly.to_bytes(id, None, &copies).map_err(|e| e.to_string())?;
                    copies.push(RefCopy::assembly(id, revision.clone(), &assembly.truth_entries()));
                    files.push((file.clone(), bytes));
                    let reference = DocRef::new(id, DocKind::Assembly, file, revision);
                    made.insert(index, Made { reference, copies, occurrences });
                }
            }
        }
        Err(format!("No part in this file could be read. {}", self.problems.join("; ")))
    }
}

/// A definition as written: how a parent places it, what it must keep a copy of, and how
/// many parts it places.
struct Made {
    reference: DocRef,
    copies: Vec<RefCopy>,
    occurrences: usize,
}

fn is_part(file: &str) -> bool {
    DocKind::of_path(std::path::Path::new(file)) == Some(DocKind::Part)
}

/// Definitions under the root, each after everything it places.
fn order(structure: &StepStructure) -> Vec<usize> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut stack = vec![(structure.root, false)];
    while let Some((index, placed)) = stack.pop() {
        if placed {
            out.push(index);
        } else if seen.insert(index) {
            stack.push((index, true));
            if let Some(StepContent::Assembly(components)) = structure.definitions.get(index).map(|d| &d.content) {
                stack.extend(components.iter().rev().map(|c| (c.definition, false)));
            }
        }
    }
    out
}

/// A part file built from its own STEP file, and whether all of it came in.
pub struct BuiltPart {
    /// The `.dwprt` file.
    pub bytes: Vec<u8>,
    /// False when some of the part's bodies could not be built.
    pub whole: bool,
    /// False when the picture of the part has a face missing.
    pub drawn: bool,
    /// False when some of its geometry is only close to the file's.
    pub exact: bool,
    /// False when some of it is surfaces that enclose nothing.
    pub solid: bool,
}

/// A part file as the assembly places it: its id, revision and display copy, read from
/// the file without a kernel.
fn placed(bytes: Vec<u8>) -> Result<Part, String> {
    let copy = part_copy(&bytes)?;
    Ok(Part { id: copy.document, bytes, copy })
}

/// The display copy an assembly keeps of a new part file, read from the file's own display
/// data without a kernel.
pub fn part_copy(bytes: &[u8]) -> Result<RefCopy, String> {
    let identity = soliddraft_document::identify(std::io::Cursor::new(bytes)).map_err(|e| e.to_string())?;
    let (mesh, made_by) = soliddraft_model::display::read_for_styling(bytes, Level::Standard)
        .map_err(|e| e.to_string())?
        .ok_or("the part has no display data")?;
    Ok(RefCopy::part(identity.id, identity.revision, &mesh, &made_by))
}

/// Imports `files`, one import feature for each solid in them, as File > Import does. Also
/// whether every solid was built: one that was not is left out, and the others stay.
pub(crate) fn import_solids(
    kernel: &Arc<dyn Kernel>,
    name: &str,
    files: &[ImportStepFeature],
) -> Result<(PartDocument, bool), String> {
    let mut selected: Vec<ImportStepFeature> = Vec::new();
    for file in files {
        let solids = match file.format {
            ImportFormat::Mesh => Vec::new(),
            format => kernel.source_solid_names(format, &file.source).map_err(|e| e.to_string())?,
        };
        let labels = kernel.source_body_labels(file.format, &file.source).unwrap_or_default();
        let named = |solid: Option<&String>| {
            let mut one = file.clone();
            one.source_solid = solid.cloned().or(one.source_solid);
            one.take_body_name(&solids, &labels);
            one
        };
        if solids.len() > 1 {
            selected.extend(solids.iter().map(|entity| named(Some(entity))));
        } else {
            selected.push(named(None));
        }
    }
    let import = |imports: &[ImportStepFeature]| -> Result<PartDocument, String> {
        let mut doc = PartDocument::new(name.to_owned(), kernel.clone());
        // Several solids are a body each, numbered from the part's first.
        for (body, one) in (0u32..).zip(imports) {
            let kind = FeatureKind::ImportStep(one.clone());
            let command = if imports.len() == 1 {
                Command::AddFeature { kind, name: None, position: None, via_assistant: false }
            } else {
                Command::AddFeatureInBody { body, kind, position: None, via_assistant: false }
            };
            doc.execute(command).map_err(|e| e.to_string())?;
        }
        Ok(doc)
    };
    let doc = import(&selected)?;
    // A body that does not build leaves the others, as File > Import STEP does.
    let built: Vec<bool> = doc.features().iter().map(|f| matches!(doc.status(f.id), Some(FeatureStatus::Ok))).collect();
    if built.iter().all(|ok| *ok) {
        return Ok((doc, true));
    }
    let admitted: Vec<ImportStepFeature> =
        selected.iter().zip(&built).filter(|(_, ok)| **ok).map(|(f, _)| f.clone()).collect();
    if admitted.is_empty() {
        return Err(UNREAD.into());
    }
    Ok((import(&admitted)?, false))
}

const UNREAD: &str = "the part could not be read";

/// Whether the picture of `doc` has every face that has something to draw.
pub(crate) fn drawn(doc: &PartDocument) -> bool {
    let whole = |body| doc.kernel().undrawn_faces(body).is_ok_and(|faces| faces.iter().all(|face| face.empty));
    doc.live_bodies().iter().all(|(_, body)| whole(*body))
}

/// One part's document, imported from its own STEP file as any part is.
pub fn build_part(kernel: &Arc<dyn Kernel>, definition: &StepDefinition) -> Result<BuiltPart, String> {
    let StepContent::Part { step, colour } = &definition.content else { return Err(UNREAD.into()) };
    let file = ImportStepFeature::new(format!("{}.step", definition.name), step.clone());
    let (mut doc, whole) = import_solids(kernel, &definition.name, &[file])?;
    let drawn = drawn(&doc);
    let bodies = doc.live_bodies();
    let exact = bodies.iter().all(|(_, b)| matches!(kernel.body_accuracy(*b), Ok(BodyAccuracy::Exact)));
    let solid = bodies.iter().all(|(_, b)| matches!(kernel.body_kind(*b), Ok(BodyKind::Solid)));
    let added: Vec<_> = doc.features().iter().map(|f| f.id).collect();
    doc.adopt_step_pmi(&added);
    if let Some(rgb) = colour {
        let [r, g, b] = rgb.map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8);
        let name = format!("#{r:02x}{g:02x}{b:02x}");
        let appearance = Appearance::new(format!("step-{}", &name[1..]), name, Srgb::new(r, g, b));
        let paint = Command::SetAppearance {
            target: AppearanceTarget::Part,
            appearance: Some(appearance),
            scope: ConfigScope::All,
        };
        doc.execute(paint).map_err(|e| e.to_string())?;
    }
    let number = configs::Edit::Property {
        configuration: "Default".into(),
        name: PART_NUMBER.into(),
        text: definition.part_number.clone(),
    };
    // A product id the property cannot hold is left off; the part still opens.
    let _ = doc.execute(Command::EditParameters { edit: number });
    let bytes = doc.to_bytes().map_err(|e| e.to_string())?;
    Ok(BuiltPart { bytes, whole, drawn, exact, solid })
}

/// What the STEP file called an assembly, and the name the import gave its file.
fn record(definition: &StepDefinition, file: &str) -> String {
    let record = json!({
        "format": RECORD_FORMAT,
        "name": definition.name,
        "part_number": definition.part_number,
        "file": file,
    });
    format!("{record:#}\n")
}

/// File names unique without regard to case.
#[derive(Default)]
struct FileNames(HashSet<String>);

impl FileNames {
    fn take(&mut self, name: &str, extension: &str) -> String {
        let base = file_stem(name);
        let mut k = 1;
        loop {
            let candidate = if k == 1 { format!("{base}.{extension}") } else { format!("{base} {k}.{extension}") };
            if self.0.insert(candidate.to_lowercase()) {
                return candidate;
            }
            k += 1;
        }
    }
}

/// The most bytes of a product name in a file name. File systems take 255, and the
/// extension, a number and the temporary name while saving come on top.
const STEM_BYTES: usize = 120;

/// A product name as a file name's stem.
pub fn file_stem(name: &str) -> String {
    let mut kept = String::new();
    for c in name.chars() {
        let c = if c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ' ' | '(' | ')') { c } else { '_' };
        if kept.len() + c.len_utf8() > STEM_BYTES {
            break;
        }
        kept.push(c);
    }
    let trimmed = kept.trim_matches(|c: char| c == '.' || c.is_whitespace());
    if trimmed.is_empty() {
        "Part".to_owned()
    } else if is_device(trimmed) {
        format!("_{trimmed}")
    } else {
        trimmed.to_owned()
    }
}

/// Whether Windows keeps this name for a device, with or without an extension.
fn is_device(stem: &str) -> bool {
    let first = stem.split('.').next().unwrap_or_default().trim_end().to_uppercase();
    let numbered = |prefix: &str| {
        let mut rest = first.strip_prefix(prefix).unwrap_or_default().chars();
        matches!((rest.next(), rest.next()), (Some('0'..='9' | '¹' | '²' | '³'), None))
    };
    matches!(first.as_str(), "CON" | "PRN" | "AUX" | "NUL") || numbered("COM") || numbered("LPT")
}

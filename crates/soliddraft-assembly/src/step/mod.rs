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

use std::collections::{BTreeMap, HashSet, VecDeque};
#[cfg(not(target_arch = "wasm32"))]
use std::path::{Path, PathBuf};
use std::sync::Arc;

use glam::{DQuat, DVec3};
use serde_json::json;
use soliddraft_document::{ConfigScope, DocKind, DocRef, DocumentId};
use soliddraft_kernel_api::pmi::DimensioningStandard;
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
use crate::schema::{Assembly, AssemblyPmi, AssemblyPmiItem};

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
    pmi: BTreeMap<usize, AssemblyPmi>,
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
fn simple_entity<'a>(body: &'a str, kind: &str) -> Option<Vec<String>> {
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

/// Splits a STEP parameter list, keeping nested parentheses and strings together.
fn split_step_params(inner: &str) -> Vec<String> {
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
    params
}

/// The parameters of the first `KIND(...)` in `body`, whether the record is simple or
/// the part of a complex entity.
fn find_params(body: &str, kind: &str) -> Option<Vec<String>> {
    let bytes = body.as_bytes();
    let mut from = 0usize;
    while let Some(rel) = body[from..].find(kind) {
        let start = from + rel;
        let before_ok = start == 0 || (!bytes[start - 1].is_ascii_alphanumeric() && bytes[start - 1] != b'_');
        let after = start + kind.len();
        if before_ok {
            let rest = body[after..].trim_start();
            if rest.starts_with('(') {
                let open = after + (body[after..].len() - rest.len());
                let mut depth = 0i32;
                let mut string = false;
                let mut i = open;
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
                        b')' => {
                            depth -= 1;
                            if depth == 0 {
                                return Some(split_step_params(&body[open + 1..i]));
                            }
                        }
                        _ => {}
                    }
                    i += 1;
                }
                return None;
            }
        }
        from = after;
    }
    None
}

fn simple_record(body: &str) -> Option<(&str, Vec<String>)> {
    let text = body.trim();
    if text.starts_with('(') {
        return None;
    }
    let open = text.find('(')?;
    let kind = text[..open].trim();
    if kind.is_empty() || !kind.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return None;
    }
    let close = text.rfind(')')?;
    if close < open || !text[close + 1..].trim().is_empty() {
        return None;
    }
    Some((kind, split_step_params(&text[open + 1..close])))
}

fn step_text(param: &str) -> Option<String> {
    let inner = param.trim().strip_prefix('\'')?.strip_suffix('\'')?;
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\'' && chars.peek() == Some(&'\'') {
            chars.next();
            out.push('\'');
        } else {
            out.push(c);
        }
    }
    Some(out)
}

fn step_ref(param: &str) -> Option<u64> {
    param.trim().strip_prefix('#')?.trim().parse().ok()
}

fn step_refs(param: &str) -> Vec<u64> {
    let bytes = param.as_bytes();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'#' {
            let start = i + 1;
            let mut end = start;
            while end < bytes.len() && bytes[end].is_ascii_digit() {
                end += 1;
            }
            if end > start
                && let Ok(id) = param[start..end].parse::<u64>()
            {
                out.push(id);
            }
            i = end;
        } else {
            i += 1;
        }
    }
    out
}

/// The first length measure in a STEP record, in millimetres when the file is mm.
fn measure_number(body: &str) -> Option<f64> {
    let mut best: Option<(usize, usize)> = None;
    for key in ["POSITIVE_LENGTH_MEASURE(", "LENGTH_MEASURE(", "PLANE_ANGLE_MEASURE("] {
        if let Some(at) = body.find(key)
            && best.is_none_or(|(prior, _)| at < prior)
        {
            best = Some((at, key.len()));
        }
    }
    let (at, len) = best?;
    let rest = &body[at + len..];
    let end = rest.find(')')?;
    rest[..end].trim().trim_end_matches('.').parse().ok()
}

fn representation_measure(bodies: &BTreeMap<u64, String>, rep: u64) -> Option<f64> {
    let body = bodies.get(&rep)?;
    let params = if let Some((_, params)) = simple_record(body) {
        params
    } else {
        find_params(body, "SHAPE_DIMENSION_REPRESENTATION")?
    };
    let first = step_refs(params.get(1)?).into_iter().next()?;
    measure_number(bodies.get(&first)?)
}

fn tolerance_text(bodies: &BTreeMap<u64, String>, tol: u64) -> Option<String> {
    let body = bodies.get(&tol)?;
    let (kind, params) = simple_record(body)?;
    match kind {
        "LIMITS_AND_FITS" if params.len() >= 3 => {
            let letter = step_text(params.first()?)?;
            let number = step_text(params.get(2)?)?;
            Some(format!("{letter}{number}"))
        }
        "TOLERANCE_VALUE" if params.len() >= 2 => {
            let low = measure_number(bodies.get(&step_ref(params.first()?)?)?)?;
            let high = measure_number(bodies.get(&step_ref(params.get(1)?)?)?)?;
            if (low + high).abs() < 1e-12 && high >= 0.0 {
                Some(format!("±{}", trim_assembly_number(high)))
            } else if low.abs() < 1e-12 {
                Some(format!("+{}/0", trim_assembly_number(high)))
            } else {
                Some(format!("+{}/{}", trim_assembly_number(high), trim_assembly_number(low)))
            }
        }
        "SYMMETRIC_TOLERANCE" if !params.is_empty() => {
            let value = measure_number(bodies.get(&step_ref(params.first()?)?)?)?;
            Some(format!("±{}", trim_assembly_number(value)))
        }
        _ => None,
    }
}

fn step_characteristic(name: &str) -> String {
    match name {
        "roundness" => "circularity".into(),
        "coaxiality" => "concentricity".into(),
        "surface_profile" | "profile_of_surface" => "profile_of_surface".into(),
        "line_profile" | "profile_of_line" => "profile_of_line".into(),
        "circular_runout" => "circular_runout".into(),
        "total_runout" => "total_runout".into(),
        other => other.replace(' ', "_"),
    }
}

fn trim_assembly_number(value: f64) -> String {
    if value.fract() == 0.0 {
        format!("{value:.0}")
    } else {
        let text = format!("{value:.6}");
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    }
}

/// Reads the manufacturing information that belongs to the assembly product definitions
/// themselves, rather than to any part they place.
fn read_assembly_pmi(source: &[u8], structure: &StepStructure) -> BTreeMap<usize, AssemblyPmi> {
    let Ok(text) = std::str::from_utf8(source) else { return BTreeMap::new() };
    let statements = step_statements(text);
    if statements.is_empty() {
        return BTreeMap::new();
    }
    let mut bodies: BTreeMap<u64, String> = BTreeMap::new();
    let mut simple: BTreeMap<u64, (String, Vec<String>)> = BTreeMap::new();
    for (start, end) in statements {
        let Some((id, body)) = entity(&text[start..end]) else { continue };
        if let Some((kind, params)) = simple_record(body) {
            simple.insert(id, (kind.to_owned(), params));
        }
        bodies.insert(id, body.to_owned());
    }
    let mut products: BTreeMap<u64, (String, String)> = BTreeMap::new();
    let mut formation_product: BTreeMap<u64, u64> = BTreeMap::new();
    let mut pd_product: BTreeMap<u64, u64> = BTreeMap::new();
    let mut pds_pd: BTreeMap<u64, u64> = BTreeMap::new();
    let mut prop_sources: Vec<(u64, String, u64)> = Vec::new();
    let mut prop_reps: BTreeMap<u64, u64> = BTreeMap::new();
    let mut id_names: BTreeMap<u64, String> = BTreeMap::new();
    let mut dim_reps: BTreeMap<u64, u64> = BTreeMap::new();
    let mut context_assoc: Vec<(u64, u64)> = Vec::new();
    let mut applied_docs: Vec<(u64, Vec<u64>)> = Vec::new();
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
                    pds_pd.insert(id, pd);
                }
            }
            "PROPERTY_DEFINITION" if params.len() == 3 => {
                if step_text(&params[1]).as_deref() == Some("user defined attribute")
                    && let Some(target) = step_ref(&params[2])
                    && let Some(name) = step_text(&params[0])
                {
                    prop_sources.push((id, name, target));
                }
            }
            "PROPERTY_DEFINITION_REPRESENTATION" if params.len() >= 2 => {
                if let (Some(prop), Some(rep)) = (step_ref(&params[0]), step_ref(&params[1])) {
                    prop_reps.insert(prop, rep);
                }
            }
            "ID_ATTRIBUTE" if params.len() >= 2 => {
                if let (Some(name), Some(target)) = (step_text(&params[0]), step_ref(&params[1])) {
                    id_names.entry(target).or_insert(name);
                }
            }
            "DIMENSIONAL_CHARACTERISTIC_REPRESENTATION" if params.len() >= 2 => {
                if let (Some(dim), Some(rep)) = (step_ref(&params[0]), step_ref(&params[1])) {
                    dim_reps.insert(dim, rep);
                }
            }
            "PRODUCT_DEFINITION_CONTEXT_ASSOCIATION" if params.len() >= 2 => {
                if let (Some(pd), Some(context)) = (step_ref(&params[0]), step_ref(&params[1])) {
                    context_assoc.push((pd, context));
                }
            }
            "APPLIED_DOCUMENT_REFERENCE" if params.len() >= 3 => {
                if let Some(doc) = step_ref(&params[0]) {
                    applied_docs.push((doc, step_refs(&params[2])));
                }
            }
            _ => {}
        }
    }
    let mut pd_assembly: BTreeMap<u64, usize> = BTreeMap::new();
    let assemblies: Vec<(usize, &str, &str)> = structure
        .definitions
        .iter()
        .enumerate()
        .filter(|(_, d)| matches!(d.content, StepContent::Assembly(_)))
        .map(|(i, d)| (i, d.name.as_str(), d.part_number.as_str()))
        .collect();
    let mut used: HashSet<usize> = HashSet::new();
    let mut pds: Vec<(u64, u64, String, String)> = Vec::new();
    for (&pd, &formation) in &pd_product {
        let Some(&product) = formation_product.get(&formation) else { continue };
        let Some((number, name)) = products.get(&product) else { continue };
        pds.push((pd, product, number.clone(), name.clone()));
    }
    pds.sort_by_key(|(pd, ..)| *pd);
    for (pd, _product, number, name) in pds {
        let pick = assemblies
            .iter()
            .find(|e| !used.contains(&e.0) && e.1 == name && e.2 == number)
            .or_else(|| assemblies.iter().find(|e| !used.contains(&e.0) && e.1 == name))
            .or_else(|| assemblies.iter().find(|e| !used.contains(&e.0) && e.2 == number));
        if let Some(entry) = pick {
            used.insert(entry.0);
            pd_assembly.insert(pd, entry.0);
        }
    }
    let owner_of = |target: u64,
                    pds_pd: &BTreeMap<u64, u64>,
                    pd_assembly: &BTreeMap<u64, usize>,
                    aspect_assembly: &BTreeMap<u64, usize>|
     -> Option<usize> {
        if let Some(&index) = aspect_assembly.get(&target) {
            return Some(index);
        }
        let pd = pds_pd.get(&target).copied().unwrap_or(target);
        pd_assembly.get(&pd).copied()
    };
    let mut out: BTreeMap<usize, AssemblyPmi> = BTreeMap::new();
    let mut aspect_assembly: BTreeMap<u64, usize> = BTreeMap::new();
    let mut relationships: Vec<(u64, u64)> = Vec::new();
    for (&id, (kind, params)) in &simple {
        if (kind == "SHAPE_ASPECT" || kind.ends_with("_SHAPE_ASPECT")) && params.len() >= 3 {
            if let Some(shape) = step_ref(&params[2])
                && let Some(index) = owner_of(shape, &pds_pd, &pd_assembly, &aspect_assembly)
            {
                aspect_assembly.insert(id, index);
            }
        }
        if kind == "SHAPE_ASPECT_RELATIONSHIP" && params.len() >= 4 {
            if let (Some(relating), Some(related)) = (step_ref(&params[2]), step_ref(&params[3])) {
                relationships.push((relating, related));
            }
        }
    }
    loop {
        let mut changed = false;
        for &(relating, related) in &relationships {
            if let Some(index) = owner_of(relating, &pds_pd, &pd_assembly, &aspect_assembly)
                && aspect_assembly.insert(related, index).is_none()
            {
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    // Notes and the dimensioning standard.
    for (pd, context) in &context_assoc {
        let Some(index) = pd_assembly.get(pd).copied() else { continue };
        let Some((kind, params)) = simple.get(context) else { continue };
        if kind != "PRODUCT_DEFINITION_CONTEXT" || params.len() < 2 {
            continue;
        }
        let Some(app) = step_ref(&params[1]) else { continue };
        let Some((app_kind, app_params)) = simple.get(&app) else { continue };
        if app_kind != "APPLICATION_CONTEXT"
            || step_text(app_params.first().unwrap_or(&String::new())).as_deref()
                != Some("geometrical dimensioning and tolerancing representation")
        {
            continue;
        }
        for (doc, contexts) in &applied_docs {
            if !contexts.contains(context) {
                continue;
            }
            if let Some((doc_kind, doc_params)) = simple.get(doc)
                && doc_kind == "DOCUMENT"
                && step_text(doc_params.first().unwrap_or(&String::new())).as_deref()
                    == Some(DimensioningStandard::AsmeY14_5_2018.name())
            {
                out.entry(index).or_default().notes.standard = Some(DimensioningStandard::AsmeY14_5_2018);
            }
        }
    }
    let mut numbered_notes: BTreeMap<usize, Vec<(u64, u64, String)>> = BTreeMap::new();
    for (prop, name, target) in prop_sources {
        let Some(index) = owner_of(target, &pds_pd, &pd_assembly, &aspect_assembly) else { continue };
        let Some(rep) = prop_reps.get(&prop) else { continue };
        let Some((_, rep_params)) = simple.get(rep) else { continue };
        let Some(items) = rep_params.get(1).map(|list| step_refs(list)) else { continue };
        let Some(item) = items.first() else { continue };
        let Some((item_kind, item_params)) = simple.get(item) else { continue };
        if item_kind != "DESCRIPTIVE_REPRESENTATION_ITEM" || item_params.len() < 2 {
            continue;
        }
        let Some(text) = step_text(&item_params[1]) else { continue };
        if text.trim().is_empty() {
            continue;
        }
        let lower = name.trim().to_lowercase();
        let notes = &mut out.entry(index).or_default().notes;
        if lower == "general tolerance" {
            notes.general_tolerance.get_or_insert(text);
        } else if lower == "material" {
            notes.material.get_or_insert(text);
        } else if let Some(rest) = lower.strip_prefix("note") {
            let rank = if rest.trim().is_empty() { u64::MAX } else { rest.trim().parse().unwrap_or(u64::MAX) };
            numbered_notes.entry(index).or_default().push((rank, prop, text));
        }
    }
    for (index, mut list) in numbered_notes {
        list.sort();
        out.entry(index).or_default().notes.notes.extend(list.into_iter().map(|(_, _, text)| text));
    }
    // Sizes, locations and geometric tolerances attached to the assembly itself.
    let mut tolerance_by_dim: BTreeMap<u64, String> = BTreeMap::new();
    for (_id, (kind, params)) in &simple {
        if kind != "PLUS_MINUS_TOLERANCE" || params.len() < 2 {
            continue;
        }
        let (Some(first), Some(second)) = (step_ref(&params[0]), step_ref(&params[1])) else { continue };
        let (dim, tol) = if dim_reps.contains_key(&second) {
            (second, first)
        } else if dim_reps.contains_key(&first) {
            (first, second)
        } else {
            (second, first)
        };
        if let Some(text) = tolerance_text(&bodies, tol) {
            tolerance_by_dim.insert(dim, text);
        }
    }
    let mut item_counts: BTreeMap<usize, usize> = BTreeMap::new();
    for (&id, (kind, params)) in &simple {
        match kind.as_str() {
            "DIMENSIONAL_SIZE" if params.len() >= 2 => {
                let Some(aspect) = step_ref(&params[0]) else { continue };
                let Some(index) = owner_of(aspect, &pds_pd, &pd_assembly, &aspect_assembly) else { continue };
                let description = step_text(&params[1]).unwrap_or_else(|| params[1].clone());
                let nominal = dim_reps.get(&id).and_then(|rep| representation_measure(&bodies, *rep));
                let tolerance = tolerance_by_dim.get(&id).cloned();
                let count = item_counts.entry(index).or_default();
                *count += 1;
                let name = id_names.get(&id).cloned().unwrap_or_else(|| format!("Size {count}"));
                out.entry(index).or_default().items.push(AssemblyPmiItem {
                    name,
                    kind: "size".into(),
                    description: Some(description),
                    nominal,
                    tolerance,
                    characteristic: None,
                    datums: Vec::new(),
                });
            }
            "DIMENSIONAL_LOCATION" if params.len() >= 4 => {
                let from = step_ref(&params[2]);
                let to = step_ref(&params[3]);
                let owner = from
                    .and_then(|a| owner_of(a, &pds_pd, &pd_assembly, &aspect_assembly))
                    .or_else(|| to.and_then(|a| owner_of(a, &pds_pd, &pd_assembly, &aspect_assembly)));
                let Some(index) = owner else { continue };
                let description =
                    step_text(&params[1]).or_else(|| step_text(&params[0])).unwrap_or_else(|| "linear distance".into());
                let nominal = dim_reps.get(&id).and_then(|rep| representation_measure(&bodies, *rep));
                let tolerance = tolerance_by_dim.get(&id).cloned();
                let count = item_counts.entry(index).or_default();
                *count += 1;
                let name = id_names
                    .get(&id)
                    .cloned()
                    .or_else(|| step_text(&params[0]))
                    .unwrap_or_else(|| format!("Distance {count}"));
                out.entry(index).or_default().items.push(AssemblyPmiItem {
                    name,
                    kind: "location".into(),
                    description: Some(description),
                    nominal,
                    tolerance,
                    characteristic: None,
                    datums: Vec::new(),
                });
            }
            _ => {}
        }
    }
    for (&id, body) in &bodies {
        let (params, characteristic) = if let Some((kind, params)) = simple.get(&id)
            && kind.ends_with("_TOLERANCE")
            && !matches!(
                kind.as_str(),
                "GEOMETRIC_TOLERANCE"
                    | "PLUS_MINUS_TOLERANCE"
                    | "TOLERANCE_VALUE"
                    | "SYMMETRIC_TOLERANCE"
                    | "TOLERANCE_ZONE_FORM"
            )
            && params.len() >= 4
        {
            (
                params.clone(),
                step_characteristic(kind.strip_suffix("_TOLERANCE").unwrap_or(kind).to_lowercase().as_str()),
            )
        } else if body.contains("GEOMETRIC_TOLERANCE(")
            && let Some(params) = find_params(body, "GEOMETRIC_TOLERANCE")
            && params.len() >= 4
        {
            let characteristic = body
                .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .find(|word| {
                    word.ends_with("_TOLERANCE")
                        && !matches!(*word, "GEOMETRIC_TOLERANCE" | "GEOMETRIC_TOLERANCE_WITH_DATUM_REFERENCE")
                })
                .and_then(|word| word.strip_suffix("_TOLERANCE"))
                .unwrap_or("geometric")
                .to_lowercase();
            let characteristic = step_characteristic(&characteristic);
            (params, characteristic)
        } else {
            continue;
        };
        let Some(aspect) = step_ref(&params[3]) else { continue };
        let Some(index) = owner_of(aspect, &pds_pd, &pd_assembly, &aspect_assembly) else { continue };
        let value = step_ref(&params[2]).and_then(|measure| bodies.get(&measure)).and_then(|body| measure_number(body));
        let mut datums = Vec::new();
        if let Some(list) = find_params(body, "GEOMETRIC_TOLERANCE_WITH_DATUM_REFERENCE") {
            let mut systems = Vec::new();
            for param in list {
                systems.extend(step_refs(&param));
            }
            for system in systems {
                if let Some((kind, params)) = simple.get(&system)
                    && kind == "DATUM_SYSTEM"
                    && let Some(names) = params.first().and_then(|p| step_text(p))
                {
                    for letter in names.split('|').map(str::trim).filter(|l| !l.is_empty()) {
                        if !datums.iter().any(|d| d == letter) {
                            datums.push(letter.to_owned());
                        }
                    }
                }
            }
        }
        let count = item_counts.entry(index).or_default();
        *count += 1;
        let name = id_names
            .get(&id)
            .cloned()
            .or_else(|| step_text(&params[0]))
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| format!("Tolerance {count}"));
        out.entry(index).or_default().items.push(AssemblyPmiItem {
            name,
            kind: "tolerance".into(),
            description: step_text(&params[1]).filter(|d| !d.trim().is_empty()),
            nominal: None,
            tolerance: value.map(trim_assembly_number),
            characteristic: Some(characteristic),
            datums,
        });
    }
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
        let problems = structure.problems.iter().map(|p| format!("{}: {}", p.name, p.reason)).collect();
        let total = queue.len();
        let (inexact, surfaces) = (Vec::new(), Vec::new());
        let pmi = read_assembly_pmi(source, &structure);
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
        let pmi = std::mem::take(&mut self.pmi);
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
                    assembly.pmi = pmi.get(&index).cloned().unwrap_or_default();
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

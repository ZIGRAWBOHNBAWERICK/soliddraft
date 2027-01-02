//! Part export: STEP AP242 and IGES from exact geometry, STL, 3MF and OBJ from meshes.
//!
//! Every export returns the file and a report of how far the file may lie from the exact
//! body. A STEP report carries the kernel's proven deviation. A mesh report carries the
//! chord height the mesh was made at, which the kernel guarantees after rounding to the
//! mesh's 32-bit coordinates, and every requested control the kernel could not guarantee.
//!
//! See `docs/exchange.md`.

pub mod mesh;
mod obj;
pub mod pdf3d;
pub mod proof;
pub mod qif;
mod stl;
mod three_mf;

use std::collections::HashSet;
use std::path::Path;

use serde::Serialize;
use soliddraft_kernel_api::{
    BodyId, FaceId, Kernel, KernelError, Mesh, PrintMesh, SampledMesh, StepComponent, StepContent, StepDefinition,
    StepExport, StepOptions, StepReport, StepStructure,
};
use soliddraft_tessellation::ExportTolerance;

pub use mesh::Welded;

/// A file format SolidDraft exports parts to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    /// STEP AP242, exact geometry.
    Step,
    /// IGES 5.3, supported exact surfaces with a whole-boundary certificate.
    Iges,
    /// Binary STL, triangles.
    Stl,
    /// 3MF core, one closed mesh in millimetres.
    ThreeMf,
    /// Wavefront OBJ, triangles with face groups and vertex normals.
    Obj,
    /// STEP AP242 mass stand-in of a terminal field: the field's source envelope as a
    /// massless surface and unit-density proxy solids. It is never the field's boundary
    /// and is only written when asked for by name.
    StandIn,
}

impl Format {
    /// Every format a file extension picks, in menu order. A mass stand-in is asked for
    /// by name, never by extension.
    pub const ALL: [Format; 5] = [Format::Step, Format::Iges, Format::Stl, Format::ThreeMf, Format::Obj];

    /// The file extension written, without the dot.
    pub fn extension(self) -> &'static str {
        match self {
            Format::Step | Format::StandIn => "step",
            Format::Iges => "iges",
            Format::Stl => "stl",
            Format::ThreeMf => "3mf",
            Format::Obj => "obj",
        }
    }

    /// The format's name for people.
    pub fn name(self) -> &'static str {
        match self {
            Format::Step => "STEP AP242",
            Format::Iges => "IGES 5.3",
            Format::Stl => "STL",
            Format::ThreeMf => "3MF",
            Format::Obj => "OBJ",
            Format::StandIn => "STEP mass stand-in",
        }
    }

    /// Whether `path` has an extension this format is written under, ignoring case.
    pub fn suits(self, path: &Path) -> bool {
        Format::of_path(path).is_some_and(|f| f.extension() == self.extension())
    }

    /// The format a path's extension names, ignoring case. `.stp` is STEP too.
    pub fn of_path(path: &Path) -> Option<Format> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        match ext.as_str() {
            "step" | "stp" => Some(Format::Step),
            "iges" | "igs" => Some(Format::Iges),
            "stl" => Some(Format::Stl),
            "3mf" => Some(Format::ThreeMf),
            "obj" => Some(Format::Obj),
            _ => None,
        }
    }
}

/// How far an exported mesh may lie from the exact body.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MeshReport {
    /// Triangles written.
    pub triangles: usize,
    /// Vertices in the indexed mesh, shared across faces except where OBJ keeps normals separate.
    pub vertices: usize,
    /// The kernel's bound, in millimetres, on the distance between the mesh and the exact
    /// surface, after rounding to the file's 32-bit coordinates. For a part that is not
    /// exact it is the greatest distance found, and no bound. `None` where that could not
    /// be measured.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chord_height: Option<f64>,
    /// True for a part that is not exact.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub sampled: bool,
    /// The chord height asked for, where the mesh of a part that is not exact misses it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub missed_mm: Option<f64>,
    /// True when every edge joins exactly two triangles that run it in opposite
    /// directions, so the mesh bounds a volume.
    pub closed: bool,
    /// Requested controls the kernel could not guarantee, in words.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unavailable_controls: Vec<String>,
    /// Native print qualification of the encoded geometry, when available.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub print_check: Option<soliddraft_kernel_api::PrintReport>,
}

/// What an export wrote, by kind.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Report {
    /// Exact geometry, with the kernel's proven deviation.
    Step(StepReport),
    /// Supported exact surfaces with a proven whole-boundary deviation.
    Iges(soliddraft_kernel_api::IgesReport),
    /// A mesh, with its chord height.
    Mesh(MeshReport),
    /// A certified field approximation with a labelled file.
    FieldMesh(soliddraft_kernel_api::FieldReport),
    /// A field's explicit mass stand-in, not its boundary.
    StandIn(Box<soliddraft_kernel_api::StandInReport>),
}

impl Report {
    /// One line for a status bar or a terminal.
    pub fn summary(&self) -> String {
        match self {
            Report::Step(StepReport { tolerant: true, faces, edges, .. }) => {
                format!("{faces} faces, {edges} edges; the file's distance from the part was not measured")
            }
            Report::Step(StepReport { approximate: Some(approximate), faces, edges, .. }) => format!(
                "{faces} faces, {edges} edges; approximate part built within {} mm; lengths written to within {} mm; \
                 the file's distance from the part was not measured",
                approximate.tolerance_mm,
                bound_mm(approximate.max_length_rounding_mm)
            ),
            Report::Step(r) => {
                // A fitted surface's distance from its exact definition adds to the file's own.
                let bound = if r.fit_mm > 0.0 { (r.max_deviation_mm + r.fit_mm).next_up() } else { r.max_deviation_mm };
                let mut s =
                    format!("{} faces, {} edges; within {} mm of the exact part", r.faces, r.edges, bound_mm(bound));
                if !r.within_tolerance {
                    s += "; over the requested tolerance";
                }
                s
            }
            Report::Iges(r) if r.approximate => format!(
                "{} faces, {} edges; approximate part; the file's distance from the part was not measured",
                r.faces, r.edges
            ),
            Report::Iges(r) => format!(
                "{} faces, {} edges; within {} mm of the exact part",
                r.faces,
                r.edges,
                bound_mm(r.max_deviation_mm)
            ),
            Report::FieldMesh(r) => {
                format!(
                    "{} triangles; approximate field mesh, within {} mm",
                    r.triangles,
                    bound_mm(r.deviation_bound_mm)
                )
            }
            Report::StandIn(r) => format!(
                "{} unit-density proxy solids and the massless source envelope; {}, within the field's moments",
                r.mass_bodies, r.label
            ),
            Report::Mesh(r) => {
                let mut s = match (r.sampled, r.chord_height) {
                    (false, Some(chord)) => format!("{} triangles; within {chord} mm of the exact part", r.triangles),
                    (true, Some(stray)) => {
                        let mut s =
                            format!("{} triangles; approximate part, within {} mm", r.triangles, bound_mm(stray));
                        if let Some(asked) = r.missed_mm {
                            s += &format!(", over the {asked} mm asked for");
                        }
                        s
                    }
                    (_, None) => format!(
                        "{} triangles; approximate part; how far the mesh lies from it is not known",
                        r.triangles
                    ),
                };
                if let Some(check) = &r.print_check {
                    s = format!(
                        "{} triangles; within {} mm of the part",
                        r.triangles,
                        bound_mm(check.certified_accuracy_mm)
                    );
                }
                if !r.closed {
                    s += "; the mesh is not closed";
                }
                let limits = limits_not_kept(&r.unavailable_controls);
                if !limits.is_empty() {
                    s += &format!("; not guaranteed: {}", limits.join(", "));
                }
                s
            }
        }
    }
}

/// The limits on a mesh that `controls` says were not kept, in a user's words, each once. The
/// report itself has the controls' names and the faces.
fn limits_not_kept(controls: &[String]) -> Vec<&'static str> {
    const LIMITS: [(&str, &str); 4] = [
        ("angle", "the angle limit"),
        ("edge", "the longest edge"),
        ("aspect", "the triangles' shape"),
        ("chord", "the distance from the part"),
    ];
    let named = LIMITS.into_iter().filter(|(of, _)| controls.iter().any(|control| control.contains(of)));
    named.map(|(_, words)| words).collect()
}

/// An exported file and its report.
#[derive(Clone, Debug)]
pub struct Export {
    /// The file's bytes.
    pub bytes: Vec<u8>,
    /// Feature evidence for STEP sidecar reports.
    pub proof: Option<proof::ProofReport>,
    /// What was written.
    pub report: Report,
    /// What became of the part's manufacturing information, for a part that has some.
    pub pmi: Option<PmiExported>,
}

/// What a STEP export did with a part's manufacturing information.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PmiExported {
    /// Items written to the file, on their faces.
    pub items: usize,
    /// Items not written, by name, each with the reason.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left_out: Vec<(String, String)>,
    /// The saved views written, each with the items the file draws in it and the items
    /// of the view it has no drawing for.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub views: Vec<soliddraft_kernel_api::pmi::StepViewWritten>,
    /// The entity numbers the faces asked for were written as, for the assembly that
    /// composes this file with others.
    #[serde(skip)]
    pub faces: Vec<(FaceId, Vec<u64>)>,
}

impl PmiExported {
    /// The outcome in a line: `14 manufacturing items`, or with the names left out.
    pub fn summary(&self) -> String {
        let items = if self.items == 1 {
            "1 manufacturing item".to_owned()
        } else {
            format!("{} manufacturing items", self.items)
        };
        if self.left_out.is_empty() {
            return items;
        }
        let names: Vec<&str> = self.left_out.iter().map(|(name, _)| name.as_str()).collect();
        format!("{items}; left out: {}", names.join(", "))
    }
}

/// Why an export failed. A failed export writes nothing.
#[derive(Debug, thiserror::Error)]
pub enum ExportError {
    /// The kernel refused the export or its mesh.
    #[error(transparent)]
    Kernel(#[from] KernelError),
    /// The export settings are out of range.
    #[error("{0}")]
    Invalid(String),
    /// The mesh of a solid would have a hole.
    #[error("{}", gaps_in_words(*missing, faces, |_| None))]
    Gaps {
        /// The faces could not be drawn. Otherwise they are drawn and do not meet.
        missing: bool,
        /// The faces at the hole, as many as are known.
        faces: Vec<FaceId>,
    },
    /// 3MF needs a closed mesh and the kernel's mesh is not.
    #[error("3MF needs a closed mesh and this one has open or doubled edges, so export STL.")]
    NotClosed,
    /// Writing the package failed.
    #[error("cannot write the package: {0}")]
    Package(String),
}

/// Exports `body` as STEP with its manufacturing information as AP242 PMI on the faces
/// it applies to. Every dimension's value is measured on the body.
pub fn export_step_with_pmi(
    kernel: &dyn Kernel,
    body: BodyId,
    name: &str,
    pmi: &soliddraft_kernel_api::pmi::PmiForStep,
) -> Result<Export, ExportError> {
    let (mut out, views, faces) = step(kernel, body, name, Some(pmi))?;
    out.pmi = Some(PmiExported { items: pmi.pmi.items.len(), left_out: Vec::new(), views, faces });
    Ok(out)
}

fn step(
    kernel: &dyn Kernel,
    body: BodyId,
    name: &str,
    pmi: Option<&soliddraft_kernel_api::pmi::PmiForStep>,
) -> Result<Stepped, ExportError> {
    let options = StepOptions { product_name: name.to_owned(), ..StepOptions::default() };
    let step = match pmi {
        Some(pmi) => kernel.export_step_with_pmi(body, &options, pmi)?,
        None => kernel.export_step(body, &options)?,
    };
    let answer_kind = if step.report.approximate.is_some() || step.report.tolerant {
        proof::AnswerKind::Approximate
    } else {
        proof::AnswerKind::Proved
    };
    let features = kernel
        .history(body)?
        .into_iter()
        .map(|record| proof::FeatureProof {
            id: record.tag.as_str().to_owned(),
            name: record.tag.as_str().to_owned(),
            answer_kind,
            model_bound: None,
            display_bound: None,
            work_used: None,
            message: None,
        })
        .collect();
    Ok((
        Export {
            bytes: step.text.into_bytes(),
            report: Report::Step(step.report),
            proof: Some(proof::ProofReport { features }),
            pmi: None,
        },
        step.views,
        step.faces,
    ))
}

/// A STEP export, what was written of each saved view, and the numbers of the faces asked for.
type Stepped = (Export, Vec<soliddraft_kernel_api::pmi::StepViewWritten>, Vec<(FaceId, Vec<u64>)>);

/// Exports solids and sheets together as IGES without fusing their geometry.
pub fn export_iges(kernel: &dyn Kernel, bodies: &[BodyId]) -> Result<Export, ExportError> {
    let iges = kernel.export_iges(bodies, &soliddraft_kernel_api::IgesOptions::default())?;
    Ok(Export { bytes: iges.text.into_bytes(), report: Report::Iges(iges.report), proof: None, pmi: None })
}

/// Several bodies of one part as STEP products: each body a part under its own name, in its
/// own place, and last an assembly of them called `name`. The report sums what was written and
/// keeps the worst deviation.
pub fn step_bodies(
    kernel: &dyn Kernel,
    bodies: &[(BodyId, String)],
    name: &str,
    part_number: &str,
    colour: Option<[f64; 3]>,
) -> Result<(StepStructure, StepReport), ExportError> {
    let mut definitions = Vec::with_capacity(bodies.len() + 1);
    let mut components = Vec::with_capacity(bodies.len());
    let mut all: Option<StepReport> = None;
    let mut ids = HashSet::from([part_number.to_owned()]);
    for (body, body_name) in bodies {
        // A product's id is what other programs take for its part number. It says the part and
        // the body, and is numbered when two bodies would say the same. An assembly's writer
        // does the same across its parts.
        let said =
            if body_name.starts_with(part_number) { body_name.clone() } else { format!("{part_number} {body_name}") };
        let numbered = (2..).map(|n| format!("{said} {n}"));
        let id = std::iter::once(said.clone()).chain(numbered).find(|id| !ids.contains(id)).expect("numbers go on");
        ids.insert(id.clone());
        let options = StepOptions { product_name: body_name.clone(), ..StepOptions::default() };
        let step = kernel.export_step(*body, &options)?;
        all = Some(match all {
            None => step.report,
            Some(all) => sum(all, step.report),
        });
        components.push(StepComponent {
            name: body_name.clone(),
            definition: definitions.len(),
            translation_mm: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
        });
        definitions.push(StepDefinition {
            name: body_name.clone(),
            part_number: id,
            content: StepContent::Part { step: step.text.into_bytes(), colour },
        });
    }
    let report = all.ok_or_else(|| ExportError::Invalid("there is no body to export".into()))?;
    let content = StepContent::Assembly(components);
    definitions.push(StepDefinition { name: name.to_owned(), part_number: part_number.to_owned(), content });
    Ok((StepStructure { root: bodies.len(), definitions, problems: Vec::new(), ..Default::default() }, report))
}

/// Puts the file of the bodies that went out together into `structure`, beside the bodies that
/// were written each by itself, and answers what the two hold.
pub fn beside(structure: &mut StepStructure, report: StepReport, together: StepExport, name: &str) -> StepReport {
    let at = structure.definitions.len();
    if let Some(StepContent::Assembly(components)) =
        structure.definitions.get_mut(structure.root).map(|root| &mut root.content)
    {
        components.push(StepComponent {
            name: name.to_owned(),
            definition: at,
            translation_mm: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
        });
    }
    structure.definitions.push(StepDefinition {
        name: name.to_owned(),
        part_number: name.to_owned(),
        content: StepContent::Part { step: together.text.into_bytes(), colour: None },
    });
    sum(report, together.report)
}

/// What two bodies' files hold together.
fn sum(mut all: StepReport, one: StepReport) -> StepReport {
    if one.max_deviation_mm > all.max_deviation_mm || one.approximate.is_some() {
        all.max_deviation = one.max_deviation;
        all.max_deviation_mm = one.max_deviation_mm;
    }
    all.fit_mm = all.fit_mm.max(one.fit_mm);
    all.within_tolerance &= one.within_tolerance;
    all.solids += one.solids;
    all.faces += one.faces;
    all.edges += one.edges;
    all.vertices += one.vertices;
    all.fitted_curves += one.fitted_curves;
    all.added_vertices += one.added_vertices;
    all.added_edges += one.added_edges;
    all.removed_faces += one.removed_faces;
    all.removed_edges += one.removed_edges;
    all.warnings.extend(one.warnings);
    all.approximate = all.approximate.or(one.approximate);
    all.tolerant |= one.tolerant;
    all
}

impl ExportError {
    /// The error in words, with the faces it is about called what `name` calls them.
    pub fn naming(&self, name: impl Fn(FaceId) -> Option<String>) -> String {
        match self {
            Self::Gaps { missing, faces } => gaps_in_words(*missing, faces, name),
            other => other.to_string(),
        }
    }
}

/// What to say of a mesh with a hole at `faces`. Up to six are named, where all have a name.
fn gaps_in_words(missing: bool, faces: &[FaceId], name: impl Fn(FaceId) -> Option<String>) -> String {
    const LISTED: usize = 6;
    let names: Option<Vec<String>> =
        if faces.len() <= LISTED { faces.iter().map(|face| name(*face)).collect() } else { None };
    let which = match names.as_deref() {
        Some([one]) => one.clone(),
        Some([some @ .., last]) => format!("{} and {last}", some.join(", ")),
        _ if faces.len() == 1 => "One face".into(),
        _ if !missing && faces.len() >= SampledMesh::OPEN_NAMED => format!("{} or more faces", faces.len()),
        _ => format!("{} faces", faces.len()),
    };
    let what = match (missing, faces.len()) {
        (true, _) => format!("{which} could not be drawn"),
        (false, 0) => "The faces of this body do not all meet".into(),
        (false, 1) => format!("{which} does not meet the faces beside it"),
        (false, _) => format!("{which} do not all meet the faces beside them"),
    };
    format!("{what}, so a mesh of this body would have a hole. Export it as STEP.")
}

/// Refuses the mesh of a solid whose drawing does not close.
pub fn closes(sampled: &SampledMesh) -> Result<(), ExportError> {
    match &sampled.open {
        Some(faces) => Err(ExportError::Gaps { missing: false, faces: faces.clone() }),
        None => Ok(()),
    }
}

/// Refuses a mesh of a body with a face that could not be drawn: it would have a hole there.
pub fn drawn_whole(kernel: &dyn Kernel, body: BodyId) -> Result<(), ExportError> {
    let undrawn = kernel.undrawn_faces(body)?;
    let faces: Vec<FaceId> = undrawn.iter().filter(|face| !face.empty).map(|face| face.face).collect();
    if faces.is_empty() { Ok(()) } else { Err(ExportError::Gaps { missing: true, faces }) }
}

/// Exports `body` as `format`. `name` is written where the format supports it; meshes use
/// `tolerance`, the document's export setting.
pub fn export(
    kernel: &dyn Kernel,
    body: BodyId,
    name: &str,
    format: Format,
    tolerance: &ExportTolerance,
) -> Result<Export, ExportError> {
    match format {
        Format::Step => step(kernel, body, name, None).map(|(out, ..)| out),
        Format::Iges => export_iges(kernel, &[body]),
        Format::StandIn => {
            Err(ExportError::Invalid("a mass stand-in comes from a part's active lattice or gyroid".into()))
        }
        Format::Stl | Format::ThreeMf | Format::Obj => export_meshes(kernel, &[body], name, format, tolerance),
    }
}

/// One body's mesh as it goes into a file, how far it lies from the body, and what the print
/// check wrote of it.
fn body_mesh(
    kernel: &dyn Kernel,
    body: BodyId,
    tolerance: &ExportTolerance,
) -> Result<(Mesh, Option<f64>, Option<PrintMesh>), ExportError> {
    drawn_whole(kernel, body)?;
    let qualified = kernel.print_mesh(body, &tolerance.params())?;
    // An imported part that is not exact states what its own mesh was found to be, never
    // the chord that was asked for.
    let asked = tolerance.chord_height;
    let (mesh, chord_height) = match &qualified {
        Some(output) => (output.mesh.clone(), Some(asked)),
        None => match kernel.sampled_mesh(body, &tolerance.params())? {
            Some(sampled) => {
                closes(&sampled)?;
                (sampled.mesh, sampled.stray_mm)
            }
            None => {
                let mesh = kernel.tessellate(body, &tolerance.params())?;
                let stated = (!mesh.unproved).then_some(asked);
                (mesh, stated)
            }
        },
    };
    Ok((mesh, chord_height, qualified))
}

/// Writes every one of `bodies` into one mesh file, `format` being STL, 3MF or OBJ. Bodies
/// that touch keep their own vertices, so each stays closed by itself.
pub fn export_meshes(
    kernel: &dyn Kernel,
    bodies: &[BodyId],
    name: &str,
    format: Format,
    tolerance: &ExportTolerance,
) -> Result<Export, ExportError> {
    if !matches!(format, Format::Stl | Format::ThreeMf | Format::Obj) {
        return Err(ExportError::Invalid(format!("{} is not a mesh format", format.name())));
    }
    tolerance.check().map_err(ExportError::Invalid)?;
    let asked = tolerance.chord_height;
    let (mut mesh, mut welded) = (Mesh::default(), Welded::default());
    // The farthest of the bodies, and unknown when one of them is.
    let (mut chord_height, mut known) = (None::<f64>, true);
    let mut qualified = None;
    for &body in bodies {
        let (own, chord, checked) = body_mesh(kernel, body, tolerance)?;
        match chord {
            Some(chord) => chord_height = Some(chord_height.map_or(chord, |far| far.max(chord))),
            None => known = false,
        }
        // The print check's own file and report are of one body.
        qualified = checked.filter(|_| bodies.len() == 1);
        let one = mesh::weld(&own);
        let base = welded.positions.len() as u32;
        welded.positions.extend(one.positions);
        welded.triangles.extend(one.triangles.into_iter().map(|triangle| triangle.map(|i| i + base)));
        let base = mesh.positions.len() as u32;
        mesh.positions.extend(own.positions);
        mesh.normals.extend(own.normals);
        mesh.indices.extend(own.indices.into_iter().map(|i| i + base));
        mesh.triangle_faces.extend(own.triangle_faces);
        mesh.unproved |= own.unproved;
        for control in own.unavailable_controls {
            if !mesh.unavailable_controls.contains(&control) {
                mesh.unavailable_controls.push(control);
            }
        }
    }
    let chord_height = chord_height.filter(|_| known);
    let missed_mm = chord_height.filter(|found| mesh.unproved && *found > asked).map(|_| asked);
    let closed = welded.is_closed();
    let bytes = match format {
        Format::Obj => obj::write(&mesh, name, chord_height),
        Format::Stl => qualified.as_ref().map_or_else(|| stl::write(&welded, name), |output| output.stl.clone()),
        Format::ThreeMf if closed => three_mf::write(&welded, name)?,
        _ => return Err(ExportError::NotClosed),
    };
    let report = MeshReport {
        triangles: welded.triangles.len(),
        vertices: if format == Format::Obj { mesh.positions.len() } else { welded.positions.len() },
        chord_height,
        sampled: mesh.unproved,
        missed_mm,
        closed,
        unavailable_controls: mesh.unavailable_controls,
        print_check: qualified.map(|output| output.report),
    };
    Ok(Export { bytes, report: Report::Mesh(report), proof: None, pmi: None })
}

/// A proven bound for people: rounded up to the micrometre's thousandth, so the shown
/// figure is never smaller than the proof. A bound below that reads as the smallest step.
///
/// The rounding works on the bound's exact decimal value, so a binary64 that sits just above
/// a step, such as `0.01` itself, reads as the next step rather than as the step below it.
pub fn bound_mm(bound: f64) -> String {
    const DECIMALS: usize = 6;
    if !bound.is_finite() || bound <= 0.0 {
        return if bound == 0.0 { "0".into() } else { bound.to_string() };
    }
    let (whole, fraction) = exact_decimal(bound);
    let (kept, rest) = fraction.split_at(DECIMALS);
    let mut digits: Vec<u8> = whole.bytes().chain(kept.bytes()).map(|b| b - b'0').collect();
    if rest.bytes().any(|b| b != b'0') {
        let mut i = digits.len();
        loop {
            if i == 0 {
                digits.insert(0, 1);
                break;
            }
            i -= 1;
            if digits[i] == 9 {
                digits[i] = 0;
            } else {
                digits[i] += 1;
                break;
            }
        }
    }
    let digits: String = digits.iter().map(|d| char::from(b'0' + d)).collect();
    let (whole, fraction) = digits.split_at(digits.len() - DECIMALS);
    let fraction = fraction.trim_end_matches('0');
    if fraction.is_empty() { whole.to_owned() } else { format!("{whole}.{fraction}") }
}

/// Preserve the qualified binary32 point exactly in decimal mesh formats.
pub(crate) fn coordinate(value: f32) -> String {
    // Every finite binary32 has an exact decimal with at most 149 fractional digits.
    format!("{:.149}", f64::from(value)).trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// The exact decimal value of a finite, non-negative `value`: its whole part and every
/// fractional digit. A binary64 has at most 1074 fractional digits, and Rust prints the
/// requested precision exactly, so nothing here is rounded.
fn exact_decimal(value: f64) -> (String, String) {
    let text = format!("{value:.1074}");
    let (whole, fraction) = text.split_once('.').expect("a fixed-precision float has a point");
    (whole.to_owned(), fraction.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mesh_with_a_hole_is_refused_with_the_names_of_the_faces_at_it() {
        let mesh = |open: Option<std::ops::Range<u64>>| SampledMesh {
            mesh: Default::default(),
            stray_mm: None,
            open: open.map(|faces| faces.map(FaceId::from_raw).collect()),
        };
        let said =
            |sampled: &SampledMesh| closes(sampled).unwrap_err().naming(|face| Some(format!("Face {}", face.raw())));
        assert!(closes(&mesh(None)).is_ok());
        assert_eq!(
            said(&mesh(Some(3..4))),
            "Face 3 does not meet the faces beside it, so a mesh of this body would have a hole. Export it as STEP."
        );
        assert!(
            said(&mesh(Some(3..6))).starts_with("Face 3, Face 4 and Face 5 do not all meet the faces beside them,")
        );
        assert!(said(&mesh(Some(1..9))).starts_with("8 or more faces do not all meet"));
        assert!(said(&mesh(Some(1..1))).starts_with("The faces of this body do not all meet,"));
        assert!(closes(&mesh(Some(1..3))).unwrap_err().to_string().starts_with("2 faces do not all meet"));
    }

    #[test]
    fn decimal_coordinates_preserve_the_qualified_binary32_point() {
        assert_eq!(coordinate(0.1), "0.100000001490116119384765625");
        assert_eq!(coordinate(-0.1), "-0.100000001490116119384765625");
        assert_eq!(coordinate(120.0), "120");
        assert_eq!(coordinate(f32::from_bits(1)).split('.').nth(1).unwrap().len(), 149);
        assert_eq!(coordinate(f32::MAX).parse::<f64>().unwrap(), f64::from(f32::MAX));
    }

    #[test]
    fn mesh_summary_distinguishes_unavailable_controls_from_open_geometry() {
        for closed in [true, false] {
            for unavailable_controls in [vec![], vec!["curve angle".into(), "per-face aspect ratio".into()]] {
                let report = Report::Mesh(MeshReport {
                    triangles: 12,
                    vertices: 8,
                    chord_height: Some(0.1),
                    sampled: false,
                    missed_mm: None,
                    closed,
                    unavailable_controls: unavailable_controls.clone(),
                    print_check: None,
                });
                let mut expected = "12 triangles; within 0.1 mm of the exact part".to_owned();
                if !closed {
                    expected += "; the mesh is not closed";
                }
                if !unavailable_controls.is_empty() {
                    expected += "; not guaranteed: the angle limit, the triangles' shape";
                }
                assert_eq!(report.summary(), expected);
            }
        }
    }

    fn step(max_deviation_mm: f64, fit_mm: f64) -> Report {
        Report::Step(StepReport {
            max_deviation: max_deviation_mm.to_string(),
            max_deviation_mm,
            fit_mm,
            within_tolerance: true,
            solids: 1,
            faces: 7,
            edges: 15,
            vertices: 10,
            fitted_curves: 0,
            added_vertices: 0,
            added_edges: 0,
            removed_faces: 0,
            removed_edges: 0,
            warnings: Vec::new(),
            approximate: None,
            tolerant: false,
        })
    }

    #[test]
    fn a_proven_bound_reads_as_a_short_number_never_below_the_proof() {
        // The tray of the real-use pass printed every digit of its binary64 bound.
        assert_eq!(
            step(1.3844827940065006e-16, 0.0).summary(),
            "7 faces, 15 edges; within 0.000001 mm of the exact part"
        );
        // The ring fillet's fitted band: 0.0000188... rounds up, not to the nearest.
        assert_eq!(
            step(0.0, 0.000018850358009776183).summary(),
            "7 faces, 15 edges; within 0.000019 mm of the exact part"
        );
        assert!(step(0.0, 0.0).summary().contains("within 0 mm"));
        // The binary64 nearest 0.01 is a little above it, so it reads as the next step.
        assert_eq!(bound_mm(0.01), "0.010001");
        assert_eq!(bound_mm(0.0123451), "0.012346");
        assert_eq!(bound_mm(2.5), "2.5");
    }

    /// Whether the decimal `shown` is at or above the exact value of `bound`.
    fn not_below(shown: &str, bound: f64) -> bool {
        let (whole, fraction) = shown.split_once('.').unwrap_or((shown, ""));
        let (bound_whole, bound_fraction) = exact_decimal(bound);
        let fraction = format!("{fraction:0<1074}");
        (whole.len(), whole, fraction.as_str()) >= (bound_whole.len(), bound_whole.as_str(), bound_fraction.as_str())
    }

    #[test]
    fn a_shown_bound_is_never_below_the_exact_binary_value() {
        let cases: &[(f64, &str)] = &[
            // The review's case: within 1e-12 of 0.01 relatively, but above it.
            (0.010000000000005, "0.010001"),
            // Exact binary fractions with six decimals or fewer read as themselves.
            (0.5, "0.5"),
            (0.015625, "0.015625"),
            (3.0, "3"),
            // Either side of a step: 0.000002 in binary64 is just below 2e-6, so it reads as
            // 2e-6; one ulp up reads as the next step.
            (0.000002, "0.000002"),
            (0.000002f64.next_up(), "0.000003"),
            (0.000002f64.next_down(), "0.000002"),
            (0.123456, "0.123456"),
            (0.123456f64.next_up(), "0.123457"),
            (0.123456f64.next_down(), "0.123456"),
            (0.1234565, "0.123457"),
            // A carry runs through every digit.
            (0.9999995, "1"),
            (9.9999999, "10"),
            // Very small bounds read as the smallest step.
            (f64::MIN_POSITIVE, "0.000001"),
            (5e-324, "0.000001"),
            (1e-7, "0.000001"),
            // Very large bounds keep their whole digits.
            (1e15, "1000000000000000"),
            (123456789.123, "123456789.123"),
            (123456789.125, "123456789.125"),
        ];
        for &(bound, expected) in cases {
            let shown = bound_mm(bound);
            assert_eq!(shown, expected, "{bound:e}");
            assert!(not_below(&shown, bound), "{shown} is below {bound:e}");
        }
        let huge = bound_mm(f64::MAX);
        assert!(not_below(&huge, f64::MAX) && huge.len() == 309, "{huge}");
    }

    #[test]
    fn a_fitted_step_bound_keeps_its_margin_when_shown() {
        // The sum is rounded and then moved one ulp up; that ulp must survive the display.
        for (deviation, fit) in [(0.005_f64, 0.005_f64), (0.0000005, 0.0000005), (0.25, 0.25), (1e-17, 0.000018)] {
            let bound = (deviation + fit).next_up();
            let summary = step(deviation, fit).summary();
            let shown = summary.split("within ").nth(1).and_then(|s| s.split(' ').next()).unwrap();
            assert!(not_below(shown, bound), "{shown} is below {bound:e}");
            assert!(not_below(shown, deviation) && not_below(shown, fit), "{summary}");
        }
        assert!(step(0.005, 0.005).summary().contains("within 0.010001 mm"));
        assert!(step(0.25, 0.25).summary().contains("within 0.500001 mm"));
    }
}

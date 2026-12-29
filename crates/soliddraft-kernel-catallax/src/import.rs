//! STEP and IGES repair records and the kernel's imported recipe checkpoint.

use std::{
    collections::BTreeMap,
    sync::{Arc, OnceLock},
};

use catallax_import::mesh::ClosedMesh;
use catallax_numbers::{Decider, Rational};
use serde_json::json;
use soliddraft_kernel_api::*;

use crate::{CatallaxKernel, MeshCache, Solid, Stored, convert, display_key};

mod tolerant;

pub(super) const TOO_COMPLEX: &str = "This file is too complex to open yet.";

/// The work a file's exact route may spend before the read answers instead: what Catallax
/// gives an opening of its own. On 412 public files 25 times as much made three more bodies
/// exact.
const EXACT_WORK: u64 = catallax_topology::numerical::DEFAULT_WORK;

/// The work the exact build of a body and its proven mesh may spend before the body is kept as
/// it was read: what Catallax gives any exact build.
const BUILD_WORK: u64 = catallax_app::DEFAULT_BUILD_WORK;

/// The work that read may spend. A solid of every body takes a small part of it, whatever its
/// shape. The rest goes to proofs, which a hole in a body that is not exact needs: on public
/// parts up to 200,000,000 units. Saved parts are read with the same, so theirs stay too.
const READ_WORK: u64 =
    if cfg!(target_arch = "wasm32") { crate::APP_REQUEST_WORK } else { crate::request::EDIT_STOPGAP_WORK };

/// The work the exact route may spend on a body the part was saved with. It was exact, so its
/// features may need it to be, and an earlier version may have spent this much to find out.
const SAVED_EXACT_WORK: u64 = crate::request::EDIT_STOPGAP_WORK;

fn options(input: &ImportOptions) -> KernelResult<catallax_import::ImportOptions> {
    Ok(catallax_import::ImportOptions {
        search_radius_mm: Rational::parse(&input.search_radius_mm)
            .map_err(|e| KernelError::InvalidInput(e.to_string()))?,
    })
}

fn wire<T: serde::de::DeserializeOwned>(input: impl serde::Serialize) -> KernelResult<T> {
    serde_json::from_value(serde_json::to_value(input).map_err(|e| KernelError::InvalidInput(e.to_string()))?)
        .map_err(|e| KernelError::InvalidInput(format!("STEP import contract: {e}")))
}

fn step_refusal(error: catallax_import::ImportRefusal) -> KernelError {
    use catallax_import::ImportRefusal::*;
    let message = match error {
        Malformed { .. } => "This file could not be read as a STEP solid.".into(),
        Unsupported { .. } => "This STEP file contains a surface or curve that cannot be imported. Try exporting it again as a solid.".into(),
        UnknownUnit { .. } => "This STEP file's length units could not be read.".into(),
        HashMismatch { .. } => "The saved import does not match the original file.".into(),
        NotSolid { .. } => "This STEP file does not contain a supported closed solid.".into(),
        InvalidDecision { detail, .. } if detail.contains("below the measured") => {
            "The allowed movement must be at least the measured gap.".into()
        }
        InvalidDecision { detail, .. } if detail.contains("not supported") => {
            return KernelError::cannot("This gap cannot be closed by hand", "export the file again as one closed solid");
        }
        InvalidDecision { .. } => "The saved repair decision does not match this STEP file.".into(),
        ValidationFailed { detail, .. } if detail.contains("tenth") => {
            "This repair would move more than a tenth of the nearest feature, so it cannot be applied. Decline it or correct the file.".into()
        }
        ValidationFailed { detail, .. } if detail.contains("exceeds") => {
            "This repair moves the part further than the allowed movement. Raise the limit or decline the repair.".into()
        }
        ValidationFailed { detail, .. } if detail.contains("convex planar cover") || detail.contains("not be bounded") => {
            return KernelError::Unsupported(
                "This STEP file needs a repair that SolidDraft cannot make, so export it again from the program that made it.".into(),
            );
        }
        ValidationFailed { .. } | IncidenceGap { .. } => {
            "This STEP file could not be imported without a repair SolidDraft cannot make.".into()
        }
        SelfIntersecting { faces, .. } => {
            format!("This STEP solid crosses itself at faces {} and {}.", faces[0], faces[1])
        }
        SelfIntersectionNotVerified { faces, .. } => {
            format!("SolidDraft could not tell whether this STEP solid crosses itself at faces {} and {}.", faces[0], faces[1])
        }
        ResourceLimit => TOO_COMPLEX.into(),
    };
    KernelError::InvalidInput(message)
}

/// Where an import step puts its solid, as a recipe writes it.
fn pose(request: &ImportStepRequest<'_>) -> serde_json::Value {
    match request.pose {
        Some(pose) => json!(pose),
        None => json!({"rotation":["1","0","0","0"],"translation":["0","0","0"]}),
    }
}

/// An exact body as a STEP file.
fn written(model: &catallax_topology::Model, body: catallax_topology::BodyId) -> KernelResult<Vec<u8>> {
    let bytes = crate::numerical("import_step", |dec| {
        let mut bytes = Vec::new();
        catallax_step::write_step(model, &[body], &Default::default(), dec, &mut bytes)?;
        Ok(catallax_numbers::Answer::exact(bytes))
    });
    Ok(bytes.map_err(|error| crate::query_error("import_step", error))?.value)
}

fn source_format(format: ImportFormat) -> catallax_import::SourceFormat {
    match format {
        ImportFormat::Step => catallax_import::SourceFormat::Step,
        ImportFormat::Iges => catallax_import::SourceFormat::Iges,
        ImportFormat::Mesh => unreachable!("mesh uses its own reader"),
    }
}

pub(super) fn source_solids(kernel: &CatallaxKernel, format: ImportFormat, source: &[u8]) -> KernelResult<Vec<String>> {
    if format == ImportFormat::Mesh {
        return Err(KernelError::InvalidInput("Mesh solids do not have source entity selectors.".into()));
    }
    // A STEP file's surface models are source bodies too: each builds as a surface body,
    // keyed by its entity like a solid, so a file of several is imported body by body.
    if format == ImportFormat::Step {
        return Ok(kernel.opened_step(source)?.source().bodies().iter().map(|body| body.name().to_owned()).collect());
    }
    source_format(format).solid_entities(source).map_err(|error| refusal(format, error))
}

/// Reads the file of an import ahead of its build.
pub(super) fn read_ahead(
    kernel: &CatallaxKernel,
    format: ImportFormat,
    request: &ImportStepRequest<'_>,
) -> KernelResult<()> {
    match format {
        ImportFormat::Step => kernel.settled_read(request).map(drop),
        format => source_solids(kernel, format, request.source).map(drop),
    }
}

/// The bodies a STEP file declares, in the order and under the keys [`source_solids`] gives
/// once it has read them all.
pub(super) fn source_solid_names(
    kernel: &CatallaxKernel,
    format: ImportFormat,
    source: &[u8],
) -> KernelResult<Vec<String>> {
    use catallax_import::geometry_source::{ModelDeclarationKind, ParsedStep};
    if format != ImportFormat::Step {
        return source_solids(kernel, format, source);
    }
    let mut decider = Decider::default();
    let mut bodies = ParsedStep::read(source, &mut decider)
        .and_then(|parsed| parsed.model_declarations(&mut decider))
        .map_err(step_refusal)?;
    bodies.sort_unstable_by_key(|body| (body.kind != ModelDeclarationKind::Solid, body.entity));
    Ok(bodies.iter().map(|body| format!("#{}", body.entity)).collect())
}

/// An imported solid whose faces cannot be edited one by one.
pub(super) fn fixed_faces() -> KernelError {
    KernelError::cannot(
        "The faces of this imported body cannot be edited",
        "change them in the program that made it and import it again",
    )
}

fn refusal(format: ImportFormat, error: catallax_import::ImportRefusal) -> KernelError {
    if format == ImportFormat::Step {
        return step_refusal(error);
    }
    use catallax_import::ImportRefusal::*;
    let message = match error {
        Malformed { .. } => "This IGES file could not be read. The file is incomplete or damaged.".into(),
        Unsupported { type_name, .. } => {
            if type_name.contains("orthonormal") {
                "This IGES file uses a transform that changes lengths or angles. It cannot be imported without changing the shape.".into()
            } else {
                cannot(
                    "This IGES file holds a kind of surface or curve that cannot be read",
                    "export it as STEP from the program that made it",
                )
            }
        }
        UnknownUnit { .. } => {
            "This IGES file's length units could not be read. Export it with millimetre, inch or metre units.".into()
        }
        NotSolid { .. } => {
            cannot("This IGES file holds loose surfaces and no closed solid", "export it as a STEP solid")
        }
        SelfIntersectionNotVerified { faces, .. } => {
            format!(
                "SolidDraft could not tell whether this IGES solid crosses itself at faces {} and {}.",
                faces[0], faces[1]
            )
        }
        other => match step_refusal(other) {
            KernelError::InvalidInput(message) => message.replace("STEP", "IGES"),
            _ => "SolidDraft cannot make this IGES repair. Decline the repair or correct the source file.".into(),
        },
    };
    KernelError::InvalidInput(message)
}

pub(super) fn propose(
    kernel: &CatallaxKernel,
    format: ImportFormat,
    source: &[u8],
    input: &ImportOptions,
) -> KernelResult<ProposalSet> {
    if format == ImportFormat::Mesh {
        checked_mesh(source)?;
        return Ok(ProposalSet { source_sha256: catallax_import::sha256_hex(source), proposals: Vec::new() });
    }
    let options = options(input)?;
    let read = || catallax_import::propose_source(source_format(format), source, &options);
    // Only the exact route asks for repairs. A STEP file it cannot finish in its share opens
    // without one, as the import itself will.
    let proposals = if format == ImportFormat::Step {
        crate::request::within_share(EXACT_WORK, read).0.unwrap_or(Err(catallax_import::ImportRefusal::ResourceLimit))
    } else {
        read()
    };
    let proposals = match proposals {
        Ok(proposals) => proposals,
        Err(_) if format == ImportFormat::Step => {
            let opened = kernel.opened_step(source)?;
            tolerant::require_bodies(&opened)?;
            return Ok(ProposalSet { source_sha256: catallax_import::sha256_hex(source), proposals: Vec::new() });
        }
        Err(error) => return Err(refusal(format, error)),
    };
    if proposals.format != PROPOSALS_FORMAT {
        return Err(match format {
            ImportFormat::Mesh => unreachable!(),
            ImportFormat::Step => KernelError::cannot(
                "The repairs of this STEP file cannot be read by this version",
                "export the file again as one closed solid",
            ),
            ImportFormat::Iges => KernelError::InvalidInput(
                "This IGES file needs a repair that cannot be reviewed, so export it as a STEP solid.".into(),
            ),
        });
    }
    let proposals: ProposalSet = wire(proposals)?;
    // An unanswered repair on a refused sibling must not block admitted bodies.
    // Explicit answers still use the source-certified whole-file transaction.
    if format == ImportFormat::Step
        && proposals.proposals.iter().any(|proposal| proposal.disposition == Disposition::Ask)
        && let Ok(opened) = kernel.opened_step(source)
        && tolerant::has_refused_siblings(&opened)
    {
        return Ok(ProposalSet { source_sha256: proposals.source_sha256, proposals: Vec::new() });
    }
    Ok(proposals)
}

fn require_repair_format(source: ImportFormat, format: &str) -> KernelResult<()> {
    match format {
        REPAIR_FORMAT => Ok(()),
        _ if source == ImportFormat::Iges => Err(KernelError::InvalidInput(
            "This IGES file needs a repair that cannot be repeated, so export it as a STEP solid.".into(),
        )),
        _ => Err(KernelError::cannot(
            "The repairs saved with this import cannot be read by this version",
            "import the file again",
        )),
    }
}

/// The faces of a mesh by name, each with its plane's boundary: the corners of its loops, the
/// ones on a straight run left out, so that it does not matter how the mesh divides an edge.
fn mesh_faces(source: &[u8], dec: &mut Decider) -> KernelResult<BTreeMap<String, Vec<Vec<[Rational; 3]>>>> {
    let unread = |_| KernelError::InvalidInput("The new file could not be matched to the old one.".into());
    let mesh = ClosedMesh::read(source, &Rational::one(), dec).map_err(unread)?;
    let straight = |[a, b, c]: [&[Rational; 3]; 3]| {
        let side =
            |from: &[Rational; 3], to: &[Rational; 3]| -> [Rational; 3] { std::array::from_fn(|k| &to[k] - &from[k]) };
        let (u, v) = (side(a, b), side(b, c));
        (0..3).all(|k| (&(&u[(k + 1) % 3] * &v[(k + 2) % 3]) - &(&u[(k + 2) % 3] * &v[(k + 1) % 3])).is_zero())
    };
    let corners = |loop_: &Vec<u32>| {
        let points: Vec<[Rational; 3]> = loop_.iter().map(|v| mesh.vertex(*v)).collect();
        let count = points.len();
        let turns = |i: &usize| !straight([(i + count - 1) % count, *i, (i + 1) % count].map(|i| &points[i]));
        let mut corners: Vec<[Rational; 3]> = (0..count).filter(turns).map(|i| points[i].clone()).collect();
        // A loop starts anywhere, and says the same from its least corner.
        let least = (0..corners.len()).min_by(|a, b| corners[*a].cmp(&corners[*b])).unwrap_or(0);
        corners.rotate_left(least);
        corners
    };
    let faces = mesh.planar_faces(&[], dec).map_err(unread)?;
    Ok(faces
        .iter()
        .map(|face| {
            let mut loops: Vec<_> = face.loops.iter().map(corners).collect();
            loops.sort();
            (face.key(), loops)
        })
        .collect())
}

/// Matches the faces of a mesh to those of its replacement: the ones with the same boundary, and
/// so the same plane, whatever order the triangles come in.
fn replace_mesh(request: &FileReplacementRequest<'_>) -> KernelResult<FileReplacement> {
    let dec = &mut Decider::default();
    let old = mesh_faces(request.old_source, dec)?;
    let new = mesh_faces(request.new_source, dec)?;
    let mut by_boundary: BTreeMap<_, Vec<&String>> = BTreeMap::new();
    for (key, boundary) in &new {
        by_boundary.entry(boundary).or_default().push(key);
    }
    let (mut faces, mut unresolved_faces) = (BTreeMap::new(), BTreeMap::new());
    for (key, boundary) in &old {
        match by_boundary.get(boundary).map(Vec::as_slice) {
            Some([same]) => drop(faces.insert(key.clone(), (*same).clone())),
            _ => drop(unresolved_faces.insert(key.clone(), "changed or removed".to_owned())),
        }
    }
    let import = ReplacedImport { source_solid: None, faces, unresolved_faces };
    Ok(FileReplacement::Verified {
        old_recipe_sha256: request.old_sha256.to_owned(),
        imports: vec![import; request.source_solids.len()],
    })
}

/// Matches every import of one STEP file to its replacement through Catallax's verified
/// file transaction. The imports go in as one recipe of selected-solid import steps; the
/// part's own references stay in the application, which rewrites them from the face
/// correspondence returned here.
pub(super) fn replace_file(request: &FileReplacementRequest<'_>) -> KernelResult<FileReplacement> {
    match request.format {
        ImportFormat::Step => {}
        ImportFormat::Mesh => return replace_mesh(request),
        ImportFormat::Iges => {
            return Err(KernelError::cannot(
                "An IGES file cannot be replaced in place",
                "import the new file and delete the old import",
            ));
        }
    }
    use catallax_features::import_replace::{FileReplacementOutcome, StepFileReplacement, replace_step_file};
    use catallax_import::correspondence::{EntityKind, UnresolvedReason};
    // Catallax checks each file against its digest, charged to the allowance.
    if request.source_solids.is_empty() {
        return Err(KernelError::InvalidInput("No import reads this file.".into()));
    }
    let step = |index: usize, solid: &Option<String>| {
        let mut step = json!({"id":format!("import_{index}"), "op":"import_step",
            "file":{"name":"source.step","sha256":request.old_sha256},
            "pose":{"rotation":["1","0","0","0"],"translation":["0","0","0"]}});
        if let Some(solid) = solid {
            step["source_solid"] = json!(solid);
        }
        step
    };
    let steps: Vec<_> = request.source_solids.iter().enumerate().map(|(index, solid)| step(index, solid)).collect();
    let result = format!("import_{}", steps.len() - 1);
    let recipe = catallax_recipe::Recipe::parse(
        &json!({"format":catallax_recipe::FORMAT_V5, "name":"SolidDraft import file", "steps":steps, "result":result})
            .to_string(),
    )
    .map_err(|e| KernelError::InvalidInput(e.to_string()))?;
    let files = BTreeMap::from([
        (request.old_sha256.to_owned(), request.old_source),
        (request.new_sha256.to_owned(), request.new_source),
    ]);
    let edit = StepFileReplacement {
        old_sha256: request.old_sha256.into(),
        file: catallax_recipe::FileRef { name: request.new_name.into(), sha256: request.new_sha256.into() },
        decisions: BTreeMap::new(),
    };
    let outcome = replace_step_file(&recipe, &edit, &files, &mut Decider::default()).map_err(|refusal| {
        let message = match refusal.code {
            "import.invalid-decision" => "The new file needs repairs, which replacing a file cannot make, so import it instead.",
            "numbers.operation-budget" | "application.work-limit" | "import.resource-limit" =>
                "The new file could not be matched for replacement within the available work limit. Nothing was changed.",
            _ => "The new file's geometry could not be matched for replacement. Nothing was changed.",
        };
        KernelError::InvalidInput(message.into())
    })?;
    let analysis = match outcome {
        FileReplacementOutcome::Ready(verified) => verified.analysis,
        FileReplacementOutcome::NeedsResolution(analysis) => {
            let mut reasons: Vec<String> = analysis
                .imports
                .iter()
                .filter(|import| import.old_source_solid.is_some() && import.new_source_solid.is_none())
                .map(|import| {
                    format!(
                        "The new file has no solid with the same faces as solid {}.",
                        import.old_source_solid.as_deref().unwrap_or_default()
                    )
                })
                .collect();
            if reasons.is_empty() {
                reasons.push("The new file's faces could not be matched to the old file's.".into());
            }
            return Ok(FileReplacement::Unresolved { reasons });
        }
    };
    let reason = |reason: UnresolvedReason| {
        match reason {
            UnresolvedReason::ChangedOrRemoved => "changed or removed",
            UnresolvedReason::AmbiguousGeometry => "the same face occurs more than once",
            UnresolvedReason::UnverifiedMultiplicity => "it may occur more than once",
            UnresolvedReason::UnverifiedGeometry => "its geometry could not be matched",
        }
        .to_owned()
    };
    let imports = analysis
        .imports
        .iter()
        .zip(request.source_solids)
        .map(|(import, old_solid)| {
            let in_solid = |solid: &str| old_solid.as_deref().is_none_or(|old| old == solid);
            let correspondence = &import.correspondence;
            ReplacedImport {
                source_solid: import.new_source_solid.clone(),
                faces: correspondence
                    .verified
                    .iter()
                    .filter(|pair| pair.old.kind == EntityKind::Face && in_solid(&pair.old.solid))
                    .map(|pair| (pair.old.key.clone(), pair.new.key.clone()))
                    .collect(),
                unresolved_faces: correspondence
                    .unresolved
                    .iter()
                    .filter(|entity| entity.old.kind == EntityKind::Face && in_solid(&entity.old.solid))
                    .map(|entity| (entity.old.key.clone(), reason(entity.reason)))
                    .collect(),
            }
        })
        .collect();
    Ok(FileReplacement::Verified { old_recipe_sha256: analysis.old_recipe_sha256, imports })
}

/// The body a saved part had, from the reader that made it or, failing that, from the
/// other one. A reader that gives no body has not opened it, however it says so: it may
/// refuse the file, or leave a gap open that was closed when the part was saved.
fn saved_body(
    own: impl FnOnce() -> KernelResult<ImportStepResult>,
    other: impl FnOnce() -> KernelResult<ImportStepResult>,
) -> KernelResult<ImportStepResult> {
    let made = |answer: &KernelResult<ImportStepResult>| answer.as_ref().is_ok_and(|read| !read.bodies.is_empty());
    let first = own();
    if made(&first) {
        return first;
    }
    let second = other();
    if made(&second) { second } else { first }
}

#[cfg(test)]
thread_local! {
    /// Makes every exact build of an import fail, as one does that is too much for its proof.
    static NO_EXACT_BUILD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

impl CatallaxKernel {
    pub(super) fn direct_face(
        &self,
        tag: &OpTag,
        body: BodyId,
        face: FaceId,
        edit: FaceEdit,
    ) -> KernelResult<OpResult> {
        use catallax_import::direct::{DirectSolid, Edit, Turn};

        let (approximate, exact, source, turned, steps, result, mut history) = {
            let state = self.state()?;
            let stored = state.get(body)?;
            let mut turned = false;
            let source = if stored.approximate.is_none() && stored.steps.len() == 1 {
                let (_, step) = stored.steps.first_key_value().expect("one import step");
                if step["op"] != "import_step" || step["decisions"].as_object().is_some_and(|o| !o.is_empty()) {
                    return Err(fixed_faces());
                }
                turned = step["pose"] != json!({"rotation":["1","0","0","0"],"translation":["0","0","0"]});
                let sha = step["file"]["sha256"].as_str().expect("an import records its source hash");
                // The faces carry the numbers of the file the user imported, so a checkpoint
                // made from it is edited through that file.
                let (sha, selected) = match state.checkpoints.get(sha) {
                    Some((sha, body)) => (sha.as_str(), Some(body.as_str())),
                    None => (sha, step["source_solid"].as_str()),
                };
                let bytes = state
                    .files
                    .get(sha)
                    .ok_or_else(|| KernelError::InvalidInput("The original STEP file is no longer loaded".into()))?;
                Some((bytes.clone(), selected.map(str::to_owned)))
            } else {
                None
            };
            (
                stored.approximate.clone(),
                stored.solid.clone(),
                source,
                turned,
                stored.steps.clone(),
                stored.result.clone(),
                stored.history.clone(),
            )
        };

        // The file has a turned body where it was before the turn, so the body as it stands is
        // written and edited through that. The writer keeps the order of its faces.
        let placed = match &exact {
            Some(solid) if turned => {
                let built = solid.app.checkpoint.built();
                let opened = self.opened_step(&written(&built.model, built.result)?)?;
                let there = crate::approximate::listed_faces(&opened, 0);
                let here = built.model.faces_of_body(built.result);
                if there.len() != here.len() {
                    return Err(fixed_faces());
                }
                let faces: BTreeMap<String, FaceId> =
                    there.into_iter().zip(here).map(|(name, face)| (name, solid.ids.faces[&face])).collect();
                Some((opened, faces))
            }
            _ => None,
        };
        let opened = match (&placed, &source) {
            (None, Some((bytes, _))) => Some(self.opened_step(bytes)?),
            _ => None,
        };
        let (edited, work) = crate::RequestPolicy::Edit.run(|| {
            let mut dec = Decider::default();
            let (direct, previous) = if let Some(approx) = &approximate {
                (approx.direct_input(&mut dec)?, approx.faces.clone())
            } else if let Some((opened, faces)) = &placed {
                let direct = DirectSolid::from_opened(opened.clone(), 0, &mut dec).map_err(|_| fixed_faces())?;
                (Arc::new(direct), faces.clone())
            } else if let (Some(opened), Some((_, selected)), Some(solid)) = (&opened, &source, &exact) {
                let bodies = opened.source().bodies();
                let index = selected
                    .as_ref()
                    .map_or_else(
                        || (bodies.len() == 1).then_some(0),
                        |name| bodies.iter().position(|body| body.name() == name),
                    )
                    .ok_or_else(|| KernelError::InvalidInput("Choose one solid from the STEP file".into()))?;
                let direct = DirectSolid::from_opened(opened.clone(), index, &mut dec).map_err(|_| fixed_faces())?;
                let previous = solid
                    .ids
                    .face_origins
                    .iter()
                    .filter_map(|(id, origins)| {
                        origins.iter().find_map(|origin| match &origin.role {
                            FaceRole::Imported { key } => Some((key.clone(), *id)),
                            _ => None,
                        })
                    })
                    .collect();
                (Arc::new(direct), previous)
            } else {
                return Err(KernelError::InvalidInput("Pick a face on an imported STEP body".into()));
            };

            let face_key = |id| {
                previous
                    .iter()
                    .find_map(|(key, &saved)| (saved == id).then_some(key))
                    .ok_or(KernelError::UnknownFace { body, face: id })
            };
            let key = face_key(face)?.clone();
            let scalar = |n, what| crate::native::number(n, what).map(|n| n.value().clone());
            let vector =
                |v: Vec3, what| Ok::<_, KernelError>([scalar(v.x, what)?, scalar(v.y, what)?, scalar(v.z, what)?]);
            let edit = match edit {
                FaceEdit::Delete => Edit::DeleteFace { face: key },
                FaceEdit::DeleteRound => Edit::DeleteFillet { face: key },
                FaceEdit::DeleteHole => Edit::DeleteHole { face: key },
                FaceEdit::Offset { distance } => {
                    Edit::OffsetFace { face: key, distance_mm: scalar(distance, "offset")? }
                }
                FaceEdit::Move { translation, turn } => Edit::MoveFace {
                    face: key,
                    translation_mm: vector(translation, "translation")?,
                    turn: turn
                        .map(|turn| {
                            Ok::<_, KernelError>(Box::new(Turn {
                                origin_mm: vector(turn.origin, "pivot")?,
                                axis: vector(turn.axis, "axis")?,
                                angle_degrees: scalar(turn.degrees, "angle")?,
                            }))
                        })
                        .transpose()?,
                },
                FaceEdit::Replace { support } => {
                    let support_key = face_key(support)?;
                    let support = direct
                        .faces()
                        .iter()
                        .find(|f| &f.name == support_key)
                        .ok_or(KernelError::UnknownFace { body, face: support })?;
                    Edit::ReplaceFace { face: key, surface: Box::new(support.surface.clone()) }
                }
                FaceEdit::ReplacePlane { origin, normal } => {
                    let axis = vector(normal, "plane normal")?;
                    if axis.iter().all(Rational::is_zero) {
                        return Err(KernelError::InvalidInput("Choose a plane with a direction".into()));
                    }
                    // Any direction square to the normal; it only orients the plane's frame.
                    let ref_dir = if axis[0].is_zero() && axis[1].is_zero() {
                        [Rational::from_i64(1), Rational::zero(), Rational::zero()]
                    } else {
                        [-&axis[1], axis[0].clone(), Rational::zero()]
                    };
                    let plane = catallax_import::Placement { origin: vector(origin, "plane point")?, axis, ref_dir };
                    Edit::ReplaceFace { face: key, surface: Box::new(catallax_import::Surface::Plane(plane)) }
                }
            };
            let edited = direct.apply(edit, Default::default(), Default::default(), &mut dec).map_err(|error| {
                KernelError::Failed { op: OpKind::DirectFace, code: 0, message: format!("{error:?}") }
            })?;
            Ok::<_, KernelError>((edited, previous))
        });
        if work.exhausted_here() {
            return Err(KernelError::InvalidInput(
                "This face edit reached its calculation limit. Try a smaller change.".into(),
            ));
        }
        let (edited, previous) = edited?;
        let origins = match (&approximate, &exact) {
            (Some(body), _) => &body.face_origins,
            (_, Some(body)) => &body.ids.face_origins,
            _ => unreachable!("an imported STEP body is exact or approximate"),
        };
        let mut state = self.state()?;
        let seq = state.id();
        let output = crate::approximate::Approximate::direct_result(
            edited,
            &previous,
            origins,
            tag,
            seq,
            &mut history,
            &mut state.next,
        )
        .with_file_of(approximate.as_deref());
        drop(state);
        output.topology()?;
        let mut state = self.state()?;
        let record = history.last().expect("the edit recorded its history").clone();
        let body = BodyId::from_raw(state.id());
        state.bodies.insert(body, Stored { steps, result, history, solid: None, approximate: Some(Arc::new(output)) });
        Ok(OpResult { body, record })
    }

    pub(super) fn import_body(
        &self,
        format: ImportFormat,
        tag: &OpTag,
        request: &ImportStepRequest<'_>,
    ) -> KernelResult<ImportStepResult> {
        if catallax_import::sha256_hex(request.source) != request.sha256 {
            return Err(KernelError::InvalidInput("the imported file does not match its sha256".into()));
        }
        if format == ImportFormat::Mesh {
            return self.import_mesh_body(tag, request);
        }
        let exact = || self.import_exact_body(format, tag, request);
        let tolerant = || self.import_tolerant_body(tag, &ImportStepRequest { decisions: &[], ..*request });
        // A declined repair leaves its solid open, which only the exact reader knows how to do.
        let declined = request.decisions.iter().any(|decision| matches!(decision, Decision::Decline { .. }));
        match request.route.filter(|_| format == ImportFormat::Step && !declined) {
            None => exact(),
            Some(ImportRoute::Exact) => saved_body(exact, tolerant),
            Some(ImportRoute::Tolerant) => saved_body(tolerant, exact),
        }
    }

    /// The exact reader. A new STEP import it cannot finish within its share, or refuses,
    /// goes to the tolerant one.
    fn import_exact_body(
        &self,
        format: ImportFormat,
        tag: &OpTag,
        request: &ImportStepRequest<'_>,
    ) -> KernelResult<ImportStepResult> {
        let decisions: Vec<catallax_import::Decision> = wire(request.decisions)?;
        let mut model = catallax_topology::Model::new();
        let options = options(request.options)?;
        let apply = |model: &mut catallax_topology::Model| {
            catallax_import::apply_source(
                model,
                source_format(format),
                request.source,
                request.name,
                &options,
                &decisions,
                None,
            )
        };
        // For a new import with no repair answer, the approximate read can answer instead.
        let shared = format == ImportFormat::Step && request.route.is_none() && decisions.is_empty();
        let imported = if shared {
            match crate::request::within_share(EXACT_WORK, || apply(&mut model)).0 {
                Some(imported) => imported,
                None => return self.import_tolerant_body(tag, request),
            }
        } else if format == ImportFormat::Step {
            crate::request::within_share(SAVED_EXACT_WORK, || apply(&mut model))
                .0
                .ok_or_else(|| KernelError::InvalidInput(TOO_COMPLEX.into()))?
        } else {
            apply(&mut model)
        };
        let imported = match imported {
            Ok(imported) => imported,
            Err(error) if shared => {
                if matches!(&error, catallax_import::ImportRefusal::InvalidDecision { .. })
                    && !self.opened_step(request.source).is_ok_and(|opened| tolerant::has_refused_siblings(&opened))
                {
                    return Err(refusal(format, error));
                }
                return self.import_tolerant_body(tag, request);
            }
            Err(error) => return Err(refusal(format, error)),
        };
        require_repair_format(format, &imported.record.format)?;
        let selected = match request.source_solid {
            Some(entity) => imported.bodies.iter().find(|(key, _)| key == entity),
            None if imported.bodies.len() + imported.left_open.len() == 1 => imported.bodies.first(),
            None => return Err(KernelError::InvalidInput("Choose one source solid for each imported body.".into())),
        };
        let record = wire(imported.record)?;
        if !imported.left_open.is_empty() {
            return Ok(ImportStepResult { bodies: Vec::new(), left_open: imported.left_open, record });
        }
        let name = &selected
            .ok_or_else(|| {
                KernelError::InvalidInput(
                    "The selected solid is missing from the original file. Import the file again as new bodies.".into(),
                )
            })?
            .0;
        let kind = match format {
            ImportFormat::Step => OpKind::ImportStep,
            ImportFormat::Iges => OpKind::ImportIges,
            ImportFormat::Mesh => unreachable!(),
        };
        let build = || self.build_imported_body(kind, tag, request, record, name, None);
        if !shared {
            return build();
        }
        // The build is the exact route's last step, so it has a share as the others have, and the
        // approximate read answers for it as for them. Exact is more than opening asks for.
        match crate::request::within_share(BUILD_WORK, build).0 {
            Some(Ok(built)) => Ok(built),
            _ => self.import_as_read(tag, request),
        }
    }

    fn import_mesh_body(&self, tag: &OpTag, request: &ImportStepRequest<'_>) -> KernelResult<ImportStepResult> {
        if !request.decisions.is_empty() {
            return Err(KernelError::InvalidInput("Mesh solids do not take repair decisions.".into()));
        }
        let record = RepairRecord {
            format: "soliddraft-mesh-import/1".into(),
            source: RepairSource { name: request.name.into(), sha256: request.sha256.into() },
            derivative: None,
            changes: Vec::new(),
            face_tolerances: Vec::new(),
            tolerant: None,
        };
        let built = self.build_imported_body(OpKind::ImportMesh, tag, request, record, request.name, None);
        // The build reads and checks the mesh itself. Only a refused one is read again, to say why.
        built.or_else(|refused| checked_mesh(request.source).and(Err(refused)))
    }

    /// Builds the body on its exact checkpoint. `faces` maps the face keys of `request`'s
    /// file to those of the file the user imported, when they are not the same file.
    fn build_imported_body(
        &self,
        kind: OpKind,
        tag: &OpTag,
        request: &ImportStepRequest<'_>,
        record: RepairRecord,
        name: &str,
        faces: Option<&BTreeMap<String, String>>,
    ) -> KernelResult<ImportStepResult> {
        let mut state = self.state()?;
        let seq = state.id();
        let result = format!("op_{seq}");
        let capture = state.capture;
        drop(state);
        let mut saved = BTreeMap::new();
        for decision in request.decisions {
            let (id, answer) = match decision {
                Decision::Decline { id } => (id, "decline".to_owned()),
                Decision::Accept { id, tolerance_mm, approver } => (id, format!("accept:{tolerance_mm}:{approver}")),
            };
            let index = id
                .strip_prefix('g')
                .and_then(|s| s.parse().ok())
                .ok_or("invalid gap id")
                .map_err(|e| KernelError::InvalidInput(e.into()))?;
            saved.insert(question_id(request.sha256, index), answer);
        }
        let mut step = json!({"id":result, "op":kind.name(), "file":{"name":request.name,"sha256":request.sha256},
            "pose":pose(request), "decisions":saved});
        if let Some(entity) = request.source_solid {
            step["source_solid"] = json!(entity);
        }
        if kind == OpKind::ImportMesh {
            step.as_object_mut().expect("step object").remove("decisions");
            step["scale"] = json!("1");
        }
        // The format that later features convert to, so their builds resume this checkpoint
        // instead of importing the file again.
        let problem = json!({"format":catallax_recipe::FORMAT_V5, "name":"SolidDraft", "steps":[step],"result":result});
        let recipe = catallax_recipe::Recipe::parse(&problem.to_string())
            .map_err(|e| KernelError::InvalidInput(e.to_string()))?;
        let files = BTreeMap::from([(request.sha256.to_owned(), request.source)]);
        #[cfg(test)]
        if NO_EXACT_BUILD.get() {
            return Err(KernelError::InvalidInput("the exact build is off for this test".into()));
        }
        let app = catallax_app::build_incremental_with_files(
            &recipe,
            None,
            &files,
            &catallax_mesh::MeshOptions::default(),
            &mut Decider::default(),
        );
        if capture {
            self.state()?.questions.push(json!({"format":"catallax-question/1","source":"recipe","problem":problem}));
        }
        let app = app.map_err(|refused| {
            log::warn!("{}: no exact build: {refused:?}", request.name);
            KernelError::InvalidInput(format!(
                "This {} body could not be imported and displayed. Try a file with a single closed solid.",
                if kind == OpKind::ImportMesh { "mesh" } else { "imported" }
            ))
        })?;
        let built = app.checkpoint.built();
        if kind == OpKind::ImportMesh && built.model.body(built.result).lumps.len() != 1 {
            return Err(KernelError::InvalidInput(ONE_MESH_SOLID.into()));
        }
        let display = MeshCache::new();
        display.get(display_key(&catallax_mesh::MeshOptions::default()), || Ok(app.display.value))?;
        let app = crate::AppBody::built_here(app.checkpoint, app.names);
        let certified = display.any();
        let mut state = self.state()?;
        state.files.entry(request.sha256.to_owned()).or_insert_with(|| request.source.into());
        let tags = BTreeMap::from([(result.clone(), tag.clone())]);
        let mut ids = convert::Ids::new(&app, &[], &tags, &mut state.next, &[]);
        if let Some(faces) = faces {
            ids.rename_imported(faces);
        }
        let history = ids.record(seq, tag, kind, &result, &[]);
        let body = BodyId::from_raw(state.id());
        // The certified mesh of a flat body is what every display of it shows.
        let solid = |solid: Solid| {
            if let Some(mesh) = certified.filter(|_| solid.is_flat()) {
                let key = display_key(&catallax_mesh::MeshOptions::default());
                let _ = solid.previews.get(key, || Ok(Some(crate::early_display(&mesh))));
            }
            solid
        };
        state.bodies.insert(
            body,
            Stored {
                steps: BTreeMap::from([(seq, step)]),
                result,
                history: vec![history.clone()],
                solid: Some(Arc::new(solid(Solid {
                    // Imports are rebuilt from their source, not handed over.
                    key: String::new(),
                    handed_previews: Default::default(),
                    checked: Default::default(),
                    handed_refused: Default::default(),
                    source: None,
                    app,
                    ids,
                    display,
                    print: MeshCache::new(),
                    previews: MeshCache::new(),
                    flat: OnceLock::new(),
                    rendering: MeshCache::new(),
                    area_prefix: Default::default(),
                    areas: Default::default(),
                    topology: OnceLock::new(),
                    measured: OnceLock::new(),
                    mass: OnceLock::new(),
                    standing: OnceLock::new(),
                    mass_proof: Some(crate::WEIGHT_WORK),
                }))),
                approximate: None,
            },
        );
        Ok(ImportStepResult {
            bodies: vec![ImportedBody {
                name: name.to_owned(),
                result: OpResult { body, record: history },
                tolerance_mm: record.largest_movement_mm(),
                earlier_faces: Vec::new(),
            }],
            left_open: Vec::new(),
            record,
        })
    }
}

const ONE_MESH_SOLID: &str = "Import one closed mesh solid at a time.";

fn checked_mesh(source: &[u8]) -> KernelResult<()> {
    let mesh = catallax_import::mesh::ClosedMesh::read(source, &Rational::one(), &mut Decider::default())
        .map_err(|error| KernelError::InvalidInput(match error.code {
            "import.mesh-open" => "This mesh has open edges. Close them before importing it as a solid.",
            "import.mesh-orientation" | "import.mesh-winding" => "This mesh has reversed faces. Orient them outwards before importing it as a solid.",
            "import.mesh-degenerate" => "This mesh has triangles with no area. Remove them before importing it as a solid.",
            "import.mesh-crossing" => "This mesh crosses or touches itself. Correct the crossing faces before importing it as a solid.",
            "import.mesh-too-large" => "This mesh has more than 200,000 triangles. Reduce the triangle count before importing it as a solid.",
            "import.mesh-nonmanifold-edge" | "import.mesh-pinched-vertex" => "This mesh has edges or vertices shared by separate surfaces. Separate them before importing it as a solid.",
            "import.mesh-malformed" => "This file could not be read as an STL or OBJ mesh.",
            _ => "This mesh could not be read within the available work limit.",
        }.into()))?;
    if mesh.lumps().len() != 1 {
        return Err(KernelError::InvalidInput(ONE_MESH_SOLID.into()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A weight measured with little left is not kept for a caller with more: whatever was
    /// answered first, the next whole request gets what a first one would.
    #[test]
    fn a_weight_that_ended_early_is_not_the_answer_for_the_next_request() {
        let disc = || {
            let kernel = CatallaxKernel::new();
            let profile = Profile::circle(Plane::XY, [0.0, 0.0].into(), 10.0);
            let profile = kernel.create_body_from_profile(&OpTag::new("p"), &profile).unwrap().body;
            let extrude = Extrude { distance: 6.0, direction: None };
            let body = kernel.extrude(&OpTag::new("e"), profile, &extrude).unwrap().body;
            // No work for a proof, so the weight is measured.
            let mut state = kernel.state().unwrap();
            let solid = state.bodies.get_mut(&body).unwrap().solid.as_mut().unwrap();
            Arc::get_mut(solid).unwrap().mass_proof = Some(1);
            drop(state);
            (kernel, body)
        };
        let (kernel, body) = disc();
        let whole = kernel.mass_properties(body).unwrap();
        let stated = |mass: &MassProperties| mass.estimate().and_then(|estimate| estimate.volume_error).unwrap();
        assert_eq!(kernel.cached_mass_properties(body), Some(whole));
        let mut coarser = 0;
        for allowance in [100, 10_000, 100_000, 1_000_000, 10_000_000] {
            let (kernel, body) = disc();
            let (early, _) = crate::with_request_allowance(allowance, || kernel.mass_properties(body));
            coarser += usize::from(early.is_ok_and(|early| stated(&early) > stated(&whole)));
            assert_eq!(kernel.mass_properties(body).unwrap(), whole, "after {allowance}");
        }
        assert!(coarser > 0, "no request ended early, so this proves nothing");
    }

    /// A reader that leaves a gap open refuses nothing and makes no body. The other reader
    /// is asked then too, and what the first one said stands when neither makes the body.
    #[test]
    fn a_saved_body_is_asked_of_the_other_reader_when_the_first_leaves_it_open() {
        let read = |bodies: &[&str], left_open: &[&str]| {
            let record = HistoryRecord {
                seq: 1,
                tag: OpTag::new("F1.import"),
                op: OpKind::ImportStep,
                faces: Default::default(),
                edges: Default::default(),
                vertices: Default::default(),
                face_roles: Vec::new(),
            };
            let body = |name: &&str| ImportedBody {
                name: (*name).to_owned(),
                result: OpResult { body: BodyId::from_raw(1), record: record.clone() },
                tolerance_mm: None,
                earlier_faces: Vec::new(),
            };
            Ok(ImportStepResult {
                bodies: bodies.iter().map(body).collect(),
                left_open: left_open.iter().map(|name| (*name).to_owned()).collect(),
                record: RepairRecord {
                    format: REPAIR_FORMAT.into(),
                    source: RepairSource { name: "a.step".into(), sha256: String::new() },
                    derivative: None,
                    changes: Vec::new(),
                    face_tolerances: Vec::new(),
                    tolerant: None,
                },
            })
        };
        let refused = || Err(KernelError::InvalidInput("refused".into()));
        let opened = saved_body(|| read(&[], &["#1"]), || read(&["#1"], &[])).unwrap();
        assert_eq!((opened.bodies.len(), opened.left_open.len()), (1, 0));
        assert_eq!(saved_body(refused, || read(&["#1"], &[])).unwrap().bodies.len(), 1);
        assert_eq!(saved_body(|| read(&[], &["#1"]), refused).unwrap().left_open, ["#1"]);
        assert!(saved_body(refused, || read(&[], &["#1"])).is_err());
    }
}

/// Temporary: why a public part no longer opens exact.
#[cfg(test)]
mod zz {
    use super::*;
    use std::time::Instant;

    struct Say;
    impl log::Log for Say {
        fn enabled(&self, _: &log::Metadata<'_>) -> bool {
            true
        }
        fn log(&self, record: &log::Record<'_>) {
            eprintln!("ZZ log {}: {}", record.level(), record.args());
        }
        fn flush(&self) {}
    }

    #[test]
    fn zz_button() {
        let _ = log::set_logger(&Say).map(|()| log::set_max_level(log::LevelFilter::Warn));
        let url = "https://raw.githubusercontent.com/YiannisBourkelis/autoptis/e80df6249f36489d956e4a683973fff606d60412/hardware/case/step/small_button_print_3.step";
        let got = std::process::Command::new("curl").args(["-sSfL", "-m", "60", url]).output().unwrap().stdout;
        let sha256 = catallax_import::sha256_hex(&got);
        let options = Default::default();
        for route in [None, Some(ImportRoute::Exact)] {
            let request = ImportStepRequest {
                source_solid: None,
                name: "button.step",
                source: &got,
                sha256: &sha256,
                options: &options,
                decisions: &[],
                route,
                was_exact: false,
                numbering: None,
                pose: None,
            };
            let kernel = CatallaxKernel::new();
            let from = Instant::now();
            let ((), work) = crate::RequestPolicy::Limited(crate::request::EDIT_STOPGAP_WORK).run(|| {
                match kernel.import_exact_body(ImportFormat::Step, &OpTag::new("part"), &request) {
                    Err(error) => eprintln!("ZZ {route:?}: {error}"),
                    Ok(imported) => {
                        let body = imported.bodies[0].result.body;
                        eprintln!("ZZ {route:?}: {:?}", kernel.body_accuracy(body));
                    }
                }
            });
            eprintln!("ZZ {route:?}: {:?} in {:.2} s", work.request, from.elapsed().as_secs_f64());
        }
    }
}

//! What is read from STEP, IGES and mesh files, and the recipe checkpoint of an exact import.

use std::{
    collections::BTreeMap,
    sync::{Arc, OnceLock},
};

use catallax_import::mesh::ClosedMesh;
use catallax_numbers::{Decider, Rational};
use serde_json::json;
use soliddraft_kernel_api::*;

use crate::{CatallaxKernel, MeshCache, Solid, Stored, convert, display_key};

mod replace;
mod tolerant;

pub(super) const TOO_COMPLEX: &str = "This file is too complex to open yet.";

/// The work the exact build of a body and its proven mesh may spend before the body is kept as
/// it was read: what Catallax gives any exact build.
const BUILD_WORK: u64 = catallax_app::DEFAULT_BUILD_WORK;

/// The work that read may spend. A solid of every body takes a small part of it, whatever its
/// shape. The rest goes to proofs, which a hole in a body that is not exact needs: on public
/// parts up to 200,000,000 units. Saved parts are read with the same, so theirs stay too.
const READ_WORK: u64 =
    if cfg!(target_arch = "wasm32") { crate::APP_REQUEST_WORK } else { crate::request::EDIT_STOPGAP_WORK };

/// The work a body may take to become exact where the user asked for it, or where its part was
/// saved with it exact: the features on it may need it to be.
const ASKED_EXACT_WORK: u64 = crate::request::EDIT_STOPGAP_WORK;

fn wire<T: serde::de::DeserializeOwned>(input: impl serde::Serialize) -> KernelResult<T> {
    serde_json::from_value(serde_json::to_value(input).map_err(|e| KernelError::InvalidInput(e.to_string()))?)
        .map_err(|e| KernelError::InvalidInput(format!("STEP import contract: {e}")))
}

fn step_refusal(error: catallax_import::ImportRefusal) -> KernelError {
    use catallax_import::ImportRefusal::*;
    let message = match error {
        Malformed { .. } => "This file could not be read as a STEP solid.".into(),
        Unsupported { .. } => {
            "This STEP file contains a surface or curve that cannot be imported. Try exporting it again as a solid."
                .into()
        }
        UnknownUnit { .. } => "This STEP file's length units could not be read.".into(),
        HashMismatch { .. } => "The saved import does not match the original file.".into(),
        NotSolid { .. } => "This STEP file does not contain a supported closed solid.".into(),
        InvalidDecision { .. } | ValidationFailed { .. } => {
            "This STEP file needs a repair that SolidDraft cannot make. Export it again from the program that made it."
                .into()
        }
        SelfIntersecting { faces, .. } => {
            format!("This STEP solid crosses itself at faces {} and {}.", faces[0], faces[1])
        }
        SelfIntersectionNotVerified { faces, .. } => {
            format!(
                "SolidDraft could not tell whether this STEP solid crosses itself at faces {} and {}.",
                faces[0], faces[1]
            )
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
        // A mesh is one solid, which no entity names.
        checked_mesh(source)?;
        return Ok(Vec::new());
    }
    // A STEP file's surface models are source bodies too: each builds as a surface body,
    // keyed by its entity like a solid, so a file of several is imported body by body.
    if format == ImportFormat::Step {
        let opened = kernel.opened_step(source)?;
        let bodies = opened.source().bodies();
        return Ok(tolerant::required_shapes(&opened)?.iter().map(|index| bodies[*index].name().to_owned()).collect());
    }
    if format == ImportFormat::Iges {
        let prepared = crate::iges_planes::planes_as_surfaces(source);
        let bytes = prepared.as_deref().unwrap_or(source);
        return match source_format(format).solid_entities(bytes) {
            Ok(names) if !names.is_empty() => Ok(names),
            other => {
                if prepared.is_some()
                    && let Ok(opened) = catallax_import::open_iges(
                        bytes,
                        &catallax_import::sha256_hex(bytes),
                        "",
                        &iges_repair_policy(),
                        &Decider::default(),
                    )
                {
                    let names: Vec<String> = opened.file().solids.iter().map(|solid| solid.name.clone()).collect();
                    if !names.is_empty() {
                        return Ok(names);
                    }
                }
                other.map_err(|error| refusal(format, error))
            }
        };
    }
    source_format(format).solid_entities(source).map_err(|error| refusal(format, error))
}

/// The conservative policy for OpenCASCADE trimmed-face files: reconcile written constraints and
/// close trim gaps within one micron; nothing is inferred for other IGES files.
fn iges_repair_policy() -> catallax_import::IgesRepairPolicy {
    use catallax_import::{
        IgesRepairOperation::CloseTrimGaps, IgesRepairOperation::ReconcileConstraints, IgesRepairPolicy,
    };
    IgesRepairPolicy::new(&[ReconcileConstraints, CloseTrimGaps], "0.001", "SolidDraft's IGES reader")
        .beyond_resolution()
}

/// The names the file gives its bodies, by the keys [`source_solids`] gives.
pub(super) fn source_body_labels(format: ImportFormat, source: &[u8]) -> KernelResult<BTreeMap<String, String>> {
    let labels = match format {
        ImportFormat::Mesh => BTreeMap::new(),
        ImportFormat::Iges => {
            let prepared = crate::iges_planes::planes_as_surfaces(source);
            match catallax_import::read_iges_names(prepared.as_deref().unwrap_or(source)) {
                Ok(names) => names,
                Err(_) if prepared.is_some() => BTreeMap::new(),
                Err(error) => return Err(refusal(format, error)),
            }
        }
        ImportFormat::Step => crate::approximate::step_body_names(source),
    };
    // A name a writer gives every body says nothing of this one.
    let written = |name: &str| {
        !["", "none", "unknown", "numerical approximate", "numerical approximate surface"]
            .iter()
            .any(|generic| name.eq_ignore_ascii_case(generic))
            && name != "unit-density mass surrogate"
    };
    Ok(labels.into_iter().map(|(key, name)| (key, name.trim().to_owned())).filter(|(_, name)| written(name)).collect())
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
    // A set of loose curves or points is no body.
    bodies.retain(|body| body.kind != ModelDeclarationKind::Geometry);
    bodies.sort_unstable_by_key(|body| (body.kind != ModelDeclarationKind::Solid, body.entity));
    Ok(bodies.iter().map(|body| format!("#{}", body.entity)).collect())
}

/// An imported solid whose faces cannot be edited one by one.
pub(super) fn fixed_faces() -> KernelError {
    KernelError::cannot(
        "These faces cannot be edited one by one",
        "change them in the program that made them and import the file again",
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
            other => other.to_string(),
        },
    };
    KernelError::InvalidInput(message)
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

/// Matches every import of one file to its replacement. The part's own references stay in the
/// application, which rewrites them from the faces matched here.
pub(super) fn replace_file(
    kernel: &CatallaxKernel,
    request: &FileReplacementRequest<'_>,
) -> KernelResult<FileReplacement> {
    if request.source_solids.is_empty() {
        return Err(KernelError::InvalidInput("No import reads this file.".into()));
    }
    match request.format {
        ImportFormat::Step => replace::replace_step(kernel, request),
        ImportFormat::Mesh => replace_mesh(request),
        ImportFormat::Iges => Err(KernelError::cannot(
            "An IGES file cannot be replaced in place",
            "import the new file and delete the old import",
        )),
    }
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
                if step["op"] != "import_step" {
                    return Err(fixed_faces());
                }
                turned = step["pose"] != json!({"rotation":["1","0","0","0"],"translation":["0","0","0"]});
                let sha = step["file"]["sha256"].as_str().expect("an import records its source hash");
                let selected = step["source_solid"].as_str();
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
                        || tolerant::only_shape(opened),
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
                return Err(KernelError::InvalidInput(
                    "This shape was built here, so its faces cannot be edited directly; edit its features instead"
                        .into(),
                ));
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
        match format {
            ImportFormat::Step => self.import_step_body(tag, request),
            ImportFormat::Iges => self.import_iges_body(tag, request),
            ImportFormat::Mesh => self.import_mesh_body(tag, request),
        }
    }

    /// The body: exact where its faces and edges meet exactly, and otherwise opened within a
    /// tolerance, as a body of a STEP file is.
    fn import_iges_body(&self, tag: &OpTag, request: &ImportStepRequest<'_>) -> KernelResult<ImportStepResult> {
        if let Some(prepared) = crate::iges_planes::planes_as_surfaces(request.source) {
            let sha = catallax_import::sha256_hex(&prepared);
            let read = ImportStepRequest { source: &prepared, sha256: &sha, ..*request };
            let mut imported = self.import_exact_iges(tag, &read).or_else(|refused| {
                self.import_loose_iges(tag, &read).or_else(|loose| {
                    log::warn!("{}: not opened strictly: {loose}", request.name);
                    self.import_repaired_iges(tag, &read).map_err(|_| refused)
                })
            })?;
            imported.record.source.sha256 = request.sha256.into();
            return Ok(imported);
        }
        if request.was_exact == Some(false)
            && !request.prove
            && let Ok(loose) = self.import_loose_iges(tag, request)
        {
            return Ok(loose);
        }
        self.import_exact_iges(tag, request).or_else(|refused| {
            self.import_loose_iges(tag, request).map_err(|loose| {
                log::warn!("{}: not opened within a tolerance: {loose}", request.name);
                refused
            })
        })
    }

    fn import_loose_iges(&self, tag: &OpTag, request: &ImportStepRequest<'_>) -> KernelResult<ImportStepResult> {
        let unread = |error| refusal(ImportFormat::Iges, error);
        let solids = source_format(ImportFormat::Iges).solid_entities(request.source).map_err(unread)?;
        let place = match request.source_solid {
            Some(key) => solids.iter().position(|solid| solid == key),
            None => (solids.len() == 1).then_some(0),
        };
        let step = catallax_import::iges_solids_as_step(request.source).map_err(unread)?;
        let opened = self.opened_step(&step)?;
        // The text numbers the solids in the order of the file.
        let mut bodies: Vec<&str> = opened.source().bodies().iter().map(|body| body.name()).collect();
        bodies.sort_by_key(|name| name.trim_start_matches('#').parse::<u64>().unwrap_or(u64::MAX));
        let solid = place.filter(|_| bodies.len() == solids.len()).map(|place| (bodies[place], &solids[place]));
        let (body, solid) =
            solid.ok_or_else(|| KernelError::InvalidInput("Choose one source solid for each imported body.".into()))?;
        let sha256 = catallax_import::sha256_hex(&step);
        let read = ImportStepRequest { source: &step, sha256: &sha256, source_solid: Some(body), ..*request };
        let mut imported = self.import_step_body(tag, &read)?;
        // A face whose edges bound nothing of it cannot be opened, and its solid is refused with it.
        for made in &imported.bodies {
            if let Some(missing) = self.undrawn_faces(made.result.body)?.first() {
                let why = missing.why.clone();
                self.state()?.bodies.remove(&made.result.body);
                return Err(KernelError::InvalidInput(why));
            }
        }
        // The part holds the IGES file, and names what it took from it.
        imported.record.source.sha256 = request.sha256.into();
        imported.bodies.iter_mut().for_each(|body| body.name.clone_from(solid));
        Ok(imported)
    }

    fn import_exact_iges(&self, tag: &OpTag, request: &ImportStepRequest<'_>) -> KernelResult<ImportStepResult> {
        use catallax_import::SourceFormat::Iges;
        let mut model = catallax_topology::Model::new();
        let imported = match request.source_solid {
            Some(solid) => catallax_import::apply_solid(&mut model, Iges, request.source, solid, request.name, None),
            None => catallax_import::apply_source(&mut model, Iges, request.source, request.name, None),
        };
        let imported = imported.map_err(|error| refusal(ImportFormat::Iges, error))?;
        let [(name, _)] = &imported.bodies[..] else {
            return Err(KernelError::InvalidInput("Choose one source solid for each imported body.".into()));
        };
        self.build_imported_body(OpKind::ImportIges, tag, request, wire(&imported.record)?, name, None)
    }

    /// An IGES file of trimmed faces opened by Catallax's explicit repair route under the
    /// conservative policy of [`iges_repair_policy`].
    fn import_repaired_iges(&self, tag: &OpTag, request: &ImportStepRequest<'_>) -> KernelResult<ImportStepResult> {
        let policy = iges_repair_policy();
        let mut model = catallax_topology::Model::new();
        let imported = catallax_import::apply_iges_repair(&mut model, request.source, request.name, &policy, None)
            .map_err(|error| refusal(ImportFormat::Iges, error))?;
        let [(name, _)] = &imported.bodies[..] else {
            return Err(KernelError::InvalidInput("Choose one source solid for each imported body.".into()));
        };
        self.build_imported_body(OpKind::ImportIges, tag, request, wire(&imported.record)?, name, Some(&policy))
    }

    fn import_mesh_body(&self, tag: &OpTag, request: &ImportStepRequest<'_>) -> KernelResult<ImportStepResult> {
        let record = RepairRecord {
            format: "soliddraft-mesh-import/1".into(),
            source: RepairSource { name: request.name.into(), sha256: request.sha256.into() },
            derivative: None,
            face_tolerances: Vec::new(),
            tolerant: None,
            iges_repair: None,
        };
        let built = self.build_imported_body(OpKind::ImportMesh, tag, request, record, request.name, None);
        // The build reads and checks the mesh itself. Only a refused one is read again, to say why.
        built.or_else(|refused| checked_mesh(request.source).and(Err(refused)))
    }

    /// Builds the body on its exact checkpoint.
    fn build_imported_body(
        &self,
        kind: OpKind,
        tag: &OpTag,
        request: &ImportStepRequest<'_>,
        record: RepairRecord,
        name: &str,
        repair: Option<&catallax_import::IgesRepairPolicy>,
    ) -> KernelResult<ImportStepResult> {
        let mut state = self.state()?;
        let seq = state.id();
        let result = format!("op_{seq}");
        let capture = state.capture;
        drop(state);
        let mut step = json!({"id":result, "op":kind.name(), "file":{"name":request.name,"sha256":request.sha256},
            "pose":pose(request)});
        if let Some(entity) = request.source_solid {
            step["source_solid"] = json!(entity);
        }
        if let Some(policy) = repair {
            step["repair"] = serde_json::to_value(policy).map_err(|e| KernelError::InvalidInput(e.to_string()))?;
        }
        if kind == OpKind::ImportMesh {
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
        let ids = convert::Ids::new(&app, &[], &tags, &mut state.next, &[]);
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
                }))),
                approximate: None,
            },
        );
        Ok(ImportStepResult {
            bodies: vec![ImportedBody {
                name: name.to_owned(),
                result: OpResult { body, record: history },
                tolerance_mm: record.largest_movement_mm(),
                proof_left: false,
            }],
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

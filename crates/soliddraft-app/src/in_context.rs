//! Editing a part in context: a component of the open assembly opened for editing in
//! place, as SolidWorks' Edit Part does.
//!
//! The part's own tab shows the part where the assembly places it, with the rest of the
//! assembly drawn dimmed around it. The dimmed components are never the part's own
//! geometry and are never edited; a click on one picks its face as a face of another
//! component, and a sketch started then lies on that face's plane as an in-context
//! reference ([`soliddraft_model::ContextFace`]). The tree shows the part's features
//! while the editing lasts, and the assembly's again once it ends.
//!
//! The references follow the assembly's design: where it places each component, never
//! the exploded view or a drag being previewed. Whenever the assembly reaches a revision
//! the open part has not been read against, the references are read afresh and, where a
//! face moved, updated as one undoable step; a face that cannot be found any more marks
//! its reference broken and leaves its plane as it was, and so does one that now gives
//! another number or order of curves. Curves are read only for a sketch that is built: one that is
//! suppressed or rolled back is read when it is built again. Reading against the same
//! revision again is not done, so an undone update stays undone. Saving reads them once
//! more before the part is written. A part opened on its own keeps the planes it last
//! read.
//!
//! Inside a sketch, Convert entities and Silhouette edges take edges and outlines of the
//! dimmed components too, and the bar offers the assembly's own planes and axes
//! ([`links`]). Every reference is linked until the user delinks it, is named with the mates
//! that can move it, and is refused when it would make the part depend on itself.

use std::hash::{Hash, Hasher};
use std::path::Path;
use std::str::FromStr;
use std::sync::Arc;

use egui::{Align2, Stroke, pos2};
use glam::DVec3;
use soliddraft_assembly::{AssemblyDocument, DefinitionIndex, Flags, KernelSource, OccurrencePath, PlacedOccurrence};
use soliddraft_kernel_api::{Kernel, Plane, Vec3};
use soliddraft_model::query::FaceQuery;
use soliddraft_model::{AssemblyDatum, ContextFace, DatumPlane};
use soliddraft_tessellation::mesh::{DisplayMesh, MeshFace};

use crate::assembly::{AssemblyAction, AssemblySession};
use crate::document::{Command, SketchPlane};
use crate::state::{AppAction, AppState, NoteKind};
use crate::theme;

pub mod links;

/// A component of the open assembly opened for editing in place.
pub struct InContext {
    /// The component, by path.
    pub path: OccurrencePath,
    /// Its name in the assembly tree.
    pub name: String,
    /// The assembly's name.
    pub assembly: String,
    /// The other components in the part's frame, drawn dimmed.
    context: Option<ContextMesh>,
    /// What the dimmed mesh was made from (see [`context_key`]).
    built: Option<u64>,
    /// A face of another component the last click picked.
    pub picked: Option<ContextPick>,
}

/// The other components as one mesh, with the component each of its faces belongs to,
/// and the same mesh as the part's renderer draws it.
struct ContextMesh {
    mesh: Arc<DisplayMesh>,
    owners: Vec<(OccurrencePath, String)>,
    /// The component each of the mesh's edges belongs to.
    edge_owners: Vec<(OccurrencePath, String)>,
    drawn: Arc<crate::document::DisplayMesh>,
}

impl ContextMesh {
    fn new(
        mesh: DisplayMesh,
        owners: Vec<(OccurrencePath, String)>,
        edge_owners: Vec<(OccurrencePath, String)>,
    ) -> ContextMesh {
        let n = mesh.positions.len();
        let point = |p: &[f32; 3]| glam::Vec3::from_array(*p);
        let drawn = crate::document::DisplayMesh {
            positions: mesh.positions.iter().map(point).collect(),
            normals: mesh.normals.iter().map(point).collect(),
            // Pick id 0 is no entity: the dimmed faces are never hovered or selected as
            // the part's.
            face_picks: vec![0; n],
            face_features: vec![0; n],
            face_appearances: vec![0; n],
            appearances: Vec::new(),
            indices: mesh.indices.clone(),
            edges: mesh
                .edges
                .iter()
                .map(|line| crate::document::DisplayEdge {
                    pick: 0,
                    segments: line.windows(2).flat_map(|w| [point(&w[0]), point(&w[1])]).collect(),
                })
                .collect(),
            corners: Vec::new(),
            gpu: None,
        };
        ContextMesh { mesh: Arc::new(mesh), owners, edge_owners, drawn: Arc::new(drawn) }
    }
}

/// A face of another component, picked in the part's tab.
#[derive(Clone, Debug)]
pub struct ContextPick {
    /// The component.
    pub path: OccurrencePath,
    /// Its name in the assembly tree.
    pub component: String,
    /// The face's persistent name on its part.
    pub face: String,
    /// The face's label, such as "Boss-Extrude1 · End cap".
    pub face_label: String,
    /// The mates that can move the component against the part.
    pub mates: Vec<String>,
    /// The face's triangles in the part's frame, for drawing it picked.
    triangles: Vec<[glam::Vec3; 3]>,
}

/// Makes the open part show the configuration the occurrence at `path` places, as the
/// assembly shows it.
fn show_configuration(state: &mut AppState, path: &OccurrencePath) -> Result<(), String> {
    let s = state.assembly.session.as_ref().ok_or("Open an assembly first.")?;
    let occ = s.doc.placed_occurrence(path).ok_or("The component is no longer in the assembly.")?;
    let wanted = occ.configuration().cloned();
    let model = state.doc.model();
    if model.active_configuration() == wanted.as_ref() {
        return Ok(());
    }
    let name = match &wanted {
        None => "Default".to_owned(),
        Some(id) => model
            .named_configurations()
            .find(|(i, _)| *i == id)
            .map(|(_, n)| n.to_owned())
            .ok_or_else(|| format!("{} has no configuration {}", state.doc.name, id.0))?,
    };
    state.doc.apply(Command::ActivateConfiguration { name }).map(|_| ())
}

/// Starts editing the component at `path`, whose part is the open part, in the
/// configuration the assembly places.
pub fn enter(state: &mut AppState, path: &OccurrencePath) -> Result<(), String> {
    show_configuration(state, path)?;
    let s = state.assembly.session.as_ref().ok_or("Open an assembly first.")?;
    let occ = s.doc.placed_occurrence(path).ok_or("The component is no longer in the assembly.")?;
    let name = occ.label;
    let assembly = s.doc.name().to_owned();
    // The part opens seen as the assembly was, when the component is not turned.
    let world = occ.placement;
    if world.rotation.abs_diff_eq(glam::DQuat::IDENTITY, 1e-12) {
        let mut camera = s.viewport.camera.clone();
        camera.target = world.inverse().apply(camera.target.as_dvec3()).as_vec3();
        state.viewport.camera = camera;
    }
    state.assembly.in_context = Some(InContext {
        path: path.clone(),
        name: name.clone(),
        assembly: assembly.clone(),
        context: None,
        built: None,
        picked: None,
    });
    state.assembly.context_check = true;
    state
        .note(format!("Editing {name} in the context of {assembly} · the other components are dimmed"), NoteKind::Info);
    Ok(())
}

/// Ends the editing. Returns the component that was edited.
pub fn leave(state: &mut AppState) -> Option<OccurrencePath> {
    let was = state.assembly.in_context.take()?;
    crate::assembly::refresh(state);
    if state.doc.dirty {
        state.note(
            format!("Stopped editing {} · save the part to bring its edits into {}", was.name, was.assembly),
            NoteKind::Info,
        );
    } else {
        state.note(format!("Stopped editing {} in context", was.name), NoteKind::Info);
    }
    Some(was.path)
}

/// The dimmed assembly to draw with the part, while a part is edited in context.
pub fn mesh(state: &AppState) -> Option<Arc<crate::document::DisplayMesh>> {
    let ic = state.assembly.in_context.as_ref()?;
    ic.context.as_ref().map(|c| c.drawn.clone()).filter(|m| !m.indices.is_empty())
}

/// Runs once a frame after the assembly took in what changed: ends the editing when the
/// assembly became the active document or lost the component, or another part opened,
/// and remakes the dimmed mesh when what it shows changed.
pub(crate) fn frame(state: &mut AppState) {
    // The browser opens the component's part a frame or more after Edit part asked.
    if let Some(path) = state.assembly.entering.clone() {
        if state.assembly.is_active() || state.assembly.session.is_none() {
            state.assembly.entering = None;
        } else if matches!(crate::assembly::component_part(state, &path), Ok(crate::assembly::ComponentPart::Current)) {
            state.assembly.entering = None;
            if let Err(e) = enter(state, &path) {
                state.note(e, NoteKind::Error);
            }
        }
    }
    let Some(ic) = state.assembly.in_context.as_ref() else { return };
    let gone = state.assembly.session.as_ref().is_none_or(|s| s.doc.placed_occurrence(&ic.path).is_none());
    if gone {
        state.assembly.in_context = None;
        state.note("Stopped editing in context: the component is no longer in the assembly", NoteKind::Info);
        return;
    }
    let path = ic.path.clone();
    let same_part =
        matches!(crate::assembly::component_part(state, &path), Ok(crate::assembly::ComponentPart::Current));
    if !same_part || state.assembly.is_active() {
        leave(state);
        return;
    }
    sketch_on_face(state, &path);
    let assembly = &mut state.assembly;
    let (Some(s), Some(ic)) = (assembly.session.as_ref(), assembly.in_context.as_mut()) else { return };
    if s.doc.is_loading() {
        return;
    }
    let key = context_key(s, &ic.path);
    if ic.built != Some(key) {
        ic.context = Some(context_mesh(&s.doc, &ic.path));
        ic.built = Some(key);
        ic.picked = None;
    }
}

/// Starts the sketch asked for on a face of the part at `path`, once the part is built.
fn sketch_on_face(state: &mut AppState, path: &OccurrencePath) {
    if state.doc.proof_pending() || state.sketch.is_some() {
        return;
    }
    let Some((_, face)) = state.assembly.sketch_on.take_if(|(asked, _)| asked == path) else { return };
    let model = state.doc.model();
    // Read from the part's own surface: the view's triangles only suggested that it is flat.
    let found = face_in_part(model, &face, None).and_then(|_| {
        let (_, faces, _) = find_face(model, &face, None, PLANE)?;
        let id = faces.first().ok_or("the face is not on its body")?;
        model.plane_ref(*id).map_err(|e| e.to_string())
    });
    match found {
        Ok(face) => state.push(AppAction::StartSketchOn(SketchPlane::Face { face })),
        Err(why) => state.note(format!("Pick the face again: {why}"), NoteKind::Info),
    }
}

/// A fingerprint of what the dimmed mesh shows: the scene's structure, and each
/// occurrence's design placement, flags and display mesh. Moving, hiding, suppressing or
/// reloading a component changes it, though the scene's structure stays as it was.
fn context_key(s: &AssemblySession, own: &OccurrencePath) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.scene.lock().expect("the scene lock").generation().hash(&mut h);
    own.to_string().hash(&mut h);
    for occ in s.doc.placed_occurrences() {
        occ.row.0.hash(&mut h);
        [Flags::HIDDEN, Flags::SUPPRESSED, Flags::ASSEMBLY].map(|f| occ.flags.has(f)).hash(&mut h);
        for v in occ.placement.translation.to_array().into_iter().chain(occ.placement.rotation.to_array()) {
            v.to_bits().hash(&mut h);
        }
        occ.mesh.as_ref().map(|m| Arc::as_ptr(m) as usize).hash(&mut h);
    }
    h.finish()
}

/// Every component but `own`, shown and not suppressed, in `own`'s frame, where the
/// assembly's design places them.
fn context_mesh(doc: &AssemblyDocument, own: &OccurrencePath) -> ContextMesh {
    let mut out = DisplayMesh::default();
    let (mut owners, mut edge_owners) = (Vec::new(), Vec::new());
    let Some(own_occ) = doc.placed_occurrence(own) else {
        return ContextMesh::new(out, owners, edge_owners);
    };
    for occ in doc.placed_occurrences() {
        if occ.row == own_occ.row || !occ.is_shown_leaf() {
            continue;
        }
        let Some(mesh) = occ.mesh.as_ref() else { continue };
        append(&mut out, mesh, &occ.placement_in(&own_occ.placement));
        let owner = (occ.path, occ.label);
        owners.extend(mesh.faces.iter().map(|_| owner.clone()));
        edge_owners.extend(mesh.edges.iter().map(|_| owner.clone()));
    }
    ContextMesh::new(out, owners, edge_owners)
}

fn append(out: &mut DisplayMesh, mesh: &DisplayMesh, place: &soliddraft_assembly::Placement) {
    let base = out.positions.len() as u32;
    let first = (out.indices.len() / 3) as u32;
    let point = |p: &[f32; 3]| {
        let q = place.apply(DVec3::new(p[0] as f64, p[1] as f64, p[2] as f64));
        [q.x as f32, q.y as f32, q.z as f32]
    };
    out.positions.extend(mesh.positions.iter().map(point));
    out.normals.extend(mesh.normals.iter().map(|n| {
        let q = place.rotate(DVec3::new(n[0] as f64, n[1] as f64, n[2] as f64));
        [q.x as f32, q.y as f32, q.z as f32]
    }));
    out.indices.extend(mesh.indices.iter().map(|i| i + base));
    out.faces.extend(mesh.faces.iter().map(|f| MeshFace {
        first: f.first + first,
        count: f.count,
        name: f.name.clone(),
        style: None,
    }));
    out.edges.extend(mesh.edges.iter().map(|e| e.iter().map(point).collect()));
}

/// The nearest triangle the ray from `origin` along `dir` meets, after its distance.
fn hit(mesh: &DisplayMesh, origin: glam::Vec3, dir: glam::Vec3) -> Option<(f32, u32)> {
    let at = |i: u32| glam::Vec3::from_array(mesh.positions[i as usize]);
    let mut best: Option<(f32, u32)> = None;
    for (t, tri) in mesh.indices.as_chunks::<3>().0.iter().enumerate() {
        let (a, b, c) = (at(tri[0]), at(tri[1]), at(tri[2]));
        let (e1, e2) = (b - a, c - a);
        let p = dir.cross(e2);
        let det = e1.dot(p);
        if det.abs() < 1e-12 {
            continue;
        }
        let s = origin - a;
        let u = s.dot(p) / det;
        let q = s.cross(e1);
        let v = dir.dot(q) / det;
        let d = e2.dot(q) / det;
        if u < 0.0 || v < 0.0 || u + v > 1.0 || d <= 0.0 {
            continue;
        }
        if best.is_none_or(|(near, _)| d < near) {
            best = Some((d, t as u32));
        }
    }
    best
}

/// The face of another component the ray meets first, if any.
fn pick(context: &ContextMesh, origin: glam::Vec3, dir: glam::Vec3) -> Option<ContextPick> {
    let mesh = &context.mesh;
    let face = mesh.face_of_triangle(hit(mesh, origin, dir)?.1)?;
    let f = &mesh.faces[face];
    // Only a face with a persistent name can be followed.
    persistent_face(&f.name).ok()?;
    let (path, component) = context.owners.get(face)?.clone();
    let at = |i: u32| glam::Vec3::from_array(mesh.positions[i as usize]);
    let triangles = (f.first..f.first + f.count)
        .map(|t| {
            let i = &mesh.indices[t as usize * 3..t as usize * 3 + 3];
            [at(i[0]), at(i[1]), at(i[2])]
        })
        .collect();
    let face_label = face_label(&f.name);
    Some(ContextPick { path, component, face: f.name.clone(), face_label, mates: Vec::new(), triangles })
}

/// The label a face's persistent name carries, or the name itself.
fn face_label(name: &str) -> String {
    serde_json::from_str::<soliddraft_model::FaceRef>(name)
        .ok()
        .map(|r| r.label.to_string())
        .filter(|l| !l.is_empty())
        .unwrap_or_else(|| name.to_owned())
}

/// A face's persistent name, read from the name its display mesh gives it. A name that
/// is not one is refused: matching it by its label could bind another face that took
/// the label since.
fn persistent_face(name: &str) -> Result<soliddraft_model::FaceRef, String> {
    serde_json::from_str(name).map_err(|_| "the face has no persistent name to follow".to_owned())
}

/// The name and label a face has now, when it was found by what it is and not by its name.
type Renamed = Option<(String, String)>;

/// Finds the faces a name stands for in a body, as the part's own references do.
type Resolve = fn(
    &soliddraft_model::Document,
    &soliddraft_model::FaceRef,
    soliddraft_kernel_api::BodyId,
) -> Result<Vec<soliddraft_kernel_api::FaceId>, soliddraft_model::RepairNeeded>;

/// The face whose plane a name gives: any piece of a face split within one plane.
const PLANE: Resolve = |part, r, body| part.resolve_plane_face(r, body).map(|id| vec![id]);
/// Every piece of the face a name stands for.
const PIECES: Resolve = |part, r, body| part.resolve_face_pieces(r, body);

/// The face named `face`, on whichever solid body of `part` holds it. The name says where
/// the face came from; when nothing came from there any more, such as after its outline was
/// drawn afresh, `find` says what it is, and the face's new name comes back with it.
fn find_face(
    part: &soliddraft_model::Document,
    face: &str,
    find: Option<&FaceQuery>,
    resolve: Resolve,
) -> Result<(soliddraft_kernel_api::BodyId, Vec<soliddraft_kernel_api::FaceId>, Renamed), String> {
    let mut why = "the part has no solid body".to_owned();
    match persistent_face(face) {
        Ok(r) => {
            for (_, body) in part.live_bodies() {
                match resolve(part, &r, body) {
                    Ok(faces) => return Ok((body, faces, None)),
                    Err(e) => why = e.message,
                }
            }
        }
        Err(e) => why = e,
    }
    if let Some(find) = find
        && let [id] = part.find_faces(find)[..]
        && let Some(body) = holding(part, |t| t.face(id).is_some())
        && let Ok(named) = part.face_ref(id)
        && let Ok(name) = serde_json::to_string(&named)
    {
        return Ok((body, vec![id], Some((name, named.label.to_string()))));
    }
    Err(why)
}

/// The live body of `part` whose topology `has` something.
fn holding(
    part: &soliddraft_model::Document,
    has: impl Fn(&soliddraft_kernel_api::Topology) -> bool,
) -> Option<soliddraft_kernel_api::BodyId> {
    let bodies = part.live_bodies().into_iter().map(|(_, body)| body);
    bodies.into_iter().find(|b| part.kernel().topology(*b).is_ok_and(|t| has(&t)))
}

/// The unit normal and a point of the planar face named `face`, and what tells it apart now.
fn face_in_part(
    part: &soliddraft_model::Document,
    face: &str,
    find: Option<&FaceQuery>,
) -> Result<(DVec3, DVec3, Renamed, Option<FaceQuery>), String> {
    let (body, faces, renamed) = find_face(part, face, find, PLANE)?;
    let topology = part.kernel().topology(body).map_err(|e| e.to_string())?;
    let info = faces.first().and_then(|id| topology.face(*id)).ok_or("the face is not on its body")?;
    let normal = info.normal.ok_or("the face is not flat")?;
    let point = DVec3::new(info.centroid.x, info.centroid.y, info.centroid.z);
    Ok((DVec3::new(normal.x, normal.y, normal.z), point, renamed, part.query_of_face(info.id)))
}

/// A plane of the assembly in the frame of `own`.
fn datum_plane(own: &PlacedOccurrence, datum: DatumPlane) -> Plane {
    let into_own = own.placement.inverse();
    let plane = datum.plane();
    let turned = |v: Vec3| {
        let v = into_own.rotate(DVec3::new(v.x, v.y, v.z)).normalize();
        Vec3::new(v.x, v.y, v.z)
    };
    let at = into_own.apply(DVec3::ZERO);
    Plane { origin: Vec3::new(at.x, at.y, at.z), normal: turned(plane.normal), x_dir: turned(plane.x_dir) }
}

/// Who reads a reference.
#[derive(Clone, Copy)]
struct Reader {
    /// The document id of the part that holds it.
    part: soliddraft_document::DocumentId,
    /// Whether the user is making it now.
    new: bool,
}

/// The part's own occurrence and the other component a reference names, in the open
/// assembly. The other is `None` for the assembly's own geometry. Every reading of a
/// reference, new or kept, starts here, so none is read from a component that now shows
/// another document, or that depends on this part itself, and none is measured from a place
/// that now holds another part than this one.
fn ends(
    doc: &mut AssemblyDocument,
    kernel: &Arc<dyn Kernel>,
    reader: Reader,
    own: &str,
    (component, name): (&str, &str),
    document: &str,
) -> Result<(PlacedOccurrence, Option<PlacedOccurrence>), String> {
    let at = |path: &str| OccurrencePath::from_str(path).ok().and_then(|p| doc.placed_occurrence(&p));
    let own = at(own).filter(|own| own.document() == reader.part);
    let own = own.ok_or("the part is no longer placed where the reference was made")?;
    if component.is_empty() {
        return Ok((own, None));
    }
    let other = at(component).ok_or_else(|| format!("{name} is no longer in the assembly"))?;
    if !document.is_empty() && document != other.document().to_string() {
        return Err(format!("{name} was replaced by {}", other.label));
    }
    links::refuse_loop(doc, kernel, &own, &other, reader.new)?;
    Ok((own, Some(other)))
}

/// The plane of `face` of `other`, in the frame of `own`, read from the part's exact body
/// where the assembly's design places both.
fn face_plane(
    doc: &mut AssemblyDocument,
    kernel: &Arc<dyn Kernel>,
    own: &PlacedOccurrence,
    other: &PlacedOccurrence,
    face: &str,
    find: Option<&FaceQuery>,
) -> Result<(Plane, Renamed, Option<FaceQuery>), String> {
    let into_own = other.placement_in(&own.placement);
    let part = doc.exact(other.definition, &KernelSource::new(kernel.clone()))?;
    let part = part.lock().map_err(|_| format!("{} is busy", other.label))?;
    let (normal, point, renamed, find) =
        face_in_part(&part, face, find).map_err(|why| format!("{} of {}: {why}", face_label(face), other.label))?;
    let n = into_own.rotate(normal).normalize();
    let p = into_own.apply(point);
    Ok((soliddraft_model::plane_on_face(Vec3::new(n.x, n.y, n.z), Vec3::new(p.x, p.y, p.z)), renamed, find))
}

/// The sketch plane on the picked face of another component, taking the pick. `None`
/// when nothing is picked.
pub(crate) fn picked_plane(state: &mut AppState) -> Option<Result<SketchPlane, String>> {
    let pick = state.assembly.in_context.as_mut()?.picked.take()?;
    let face = (pick.face, pick.face_label);
    Some(context_plane(state, (pick.path, pick.component), face))
}

/// A new sketch plane linked to `face` of `component`, by path and name, or to a plane of
/// the assembly at the root's path. It is read as a kept one is.
fn context_plane(
    state: &mut AppState,
    component: (OccurrencePath, String),
    face: (String, String),
) -> Result<SketchPlane, String> {
    let kernel = state.doc.kernel().clone();
    let reader = Reader { part: state.doc.model().id(), new: true };
    let ic = state.assembly.in_context.as_ref().ok_or("No part is edited in context.")?;
    let s = state.assembly.session.as_mut().ok_or("Open an assembly first.")?;
    let mut new = ContextFace::new(
        (s.doc.id().to_string(), s.doc.name().to_owned()),
        ic.path.to_string(),
        (component.0.to_string(), component.1),
        face,
        Plane::XY,
    );
    let other = s.doc.placed_occurrence(&component.0).filter(|_| !component.0.is_root());
    new.document = other.as_ref().map(|o| o.document().to_string()).unwrap_or_default();
    let context = read(&mut s.doc, &kernel, reader, &new)?;
    Ok(SketchPlane::Context { context: Box::new(context), offset: 0.0 })
}

/// `c` read afresh from the open assembly.
fn read(
    doc: &mut AssemblyDocument,
    kernel: &Arc<dyn Kernel>,
    reader: Reader,
    c: &ContextFace,
) -> Result<ContextFace, String> {
    let (own, other) = ends(doc, kernel, reader, &c.own, (&c.component, &c.component_name), &c.document)?;
    let name = doc.name().to_owned();
    let Some(other) = other else {
        let Some(AssemblyDatum::Plane(datum)) = AssemblyDatum::read(&c.face) else {
            return Err("the assembly has no such plane".into());
        };
        return Ok(c.followed(&name, &name, datum_plane(&own, datum)));
    };
    let (plane, renamed, find) = face_plane(doc, kernel, &own, &other, &c.face, c.find.as_ref())?;
    let mut now = c.followed(&name, &other.label, plane);
    // What tells the face apart is asked for afresh at every reading: the query of an earlier
    // one may by now fit something else. A reference saved before queries were kept has no
    // document id either, and keeps its format.
    if !c.document.is_empty() {
        now.find = find;
    }
    if let Some((face, label)) = renamed {
        (now.face, now.face_label) = (face, label);
    }
    Ok(now)
}

/// Within this many millimetres two readings of a plane are the same.
const SAME_PLANE: f64 = 1e-9;

fn same(a: &ContextFace, b: &ContextFace) -> bool {
    // What the assembly and the component are called is left out: a name that changed is
    // no change to the part.
    let close = |x: &[f64; 3], y: &[f64; 3]| x.iter().zip(y).all(|(p, q)| (p - q).abs() <= SAME_PLANE);
    a.broken == b.broken
        && a.face == b.face
        && a.find == b.find
        && close(&a.origin, &b.origin)
        && close(&a.normal, &b.normal)
        && close(&a.x_dir, &b.x_dir)
}

/// What the references were last read against: the part, the assembly, and the
/// assembly's revision.
pub type Seen = (soliddraft_document::DocumentId, soliddraft_document::DocumentId, soliddraft_document::ContentHash);

fn seen(state: &AppState) -> Option<Seen> {
    let s = state.assembly.session.as_ref()?;
    Some((state.doc.model().id(), s.doc.id(), s.doc.revision()))
}

/// What reading the open part's references to the open assembly afresh found: each
/// changed feature's definition as read and as it now is, and why any broke.
struct Reading {
    edits: Vec<(crate::document::FeatureId, soliddraft_model::FeatureKind, soliddraft_model::FeatureKind)>,
    /// How many references changed.
    changed: usize,
    /// The components they are to, by path.
    from: Vec<String>,
    /// Those found by what they are after their name was gone, as they were and now are.
    refound: Vec<String>,
    broken: Vec<String>,
    /// The sketches whose curves were not read, for they are not built.
    waiting: Vec<soliddraft_model::FeatureId>,
}

fn reading(state: &mut AppState) -> Reading {
    let kernel = state.doc.kernel().clone();
    let mut out = Reading {
        edits: Vec::new(),
        changed: 0,
        from: Vec::new(),
        refound: Vec::new(),
        broken: Vec::new(),
        waiting: Vec::new(),
    };
    let Some(s) = state.assembly.session.as_mut() else { return out };
    let id = s.doc.id().to_string();
    let model = state.doc.model();
    // An opposite hand takes its source's references with the rest of its source's shape. An
    // edit here would end that.
    if model.opposite_of().is_some() && !model.edited_since_made() {
        return out;
    }
    let reader = Reader { part: model.id(), new: false };
    for f in model.features() {
        let mut kind = f.kind.clone();
        let before = out.changed;
        // Curves are seen along the normal of the sketch, on the plane it has now.
        let mut plane = model.built_sketch(f.id).map(|b| b.plane);
        if let Some(c) = soliddraft_model::context::of_feature(&f.kind).filter(|c| c.assembly == id) {
            let now = read(&mut s.doc, &kernel, reader, c).unwrap_or_else(|why| c.broken(why));
            plane = plane.map(|built| now.plane().unwrap_or(built));
            if !same(&now, c) {
                if let Some(why) = &now.broken {
                    out.broken.push(format!("{}: {why}", c.label()));
                }
                if now.face != c.face {
                    out.refound.push(format!("{} is now {}", c.label(), now.face_label));
                }
                out.changed += 1;
                out.from.push(c.component.clone());
                kind = soliddraft_model::context::with_reference(&kind, now).unwrap_or(kind);
            }
        }
        if let soliddraft_model::FeatureKind::Sketch(sketch) = &mut kind {
            for i in 0..sketch.sketch.links.len() {
                let link = &sketch.sketch.links[i];
                let Some(c) = link.context.as_deref().filter(|c| c.assembly == id) else { continue };
                let Some(plane) = plane else {
                    out.waiting.push(f.id);
                    break;
                };
                let now = links::read(&mut s.doc, &kernel, reader, link, Some(plane.normal));
                // Taken only when it still gives the sketch its curves, which move with it.
                let now = now.and_then(|now| {
                    let kinds = now.context.as_deref().map(|c| soliddraft_model::project_context(c, &plane));
                    let mut placed = sketch.sketch.clone();
                    soliddraft_model::place_link(&mut placed, i, kinds.unwrap_or_default())?;
                    Ok((now, placed))
                });
                let (now, placed) = match now {
                    Ok((now, placed)) => (now, Some(placed)),
                    Err(why) => (links::broken(link, why), None),
                };
                if links::same(&now, link) {
                    continue;
                }
                if let Some(why) = now.context.as_ref().and_then(|c| c.broken.as_ref()) {
                    out.broken.push(format!("{}: {why}", link.label));
                }
                if now.reference != link.reference {
                    out.refound.push(format!("{} is now {}", link.label, now.label));
                }
                out.changed += 1;
                out.from.push(c.component.clone());
                if let Some(placed) = placed {
                    sketch.sketch = placed;
                }
                sketch.sketch.links[i] = now;
            }
        }
        if out.changed > before {
            out.edits.push((crate::document::app_id(f.id), f.kind.clone(), kind));
        }
    }
    out.broken.sort();
    out.broken.dedup();
    out.from.sort();
    out.from.dedup();
    out
}

/// Whether a sketch whose curves could not be read for want of a build is built now.
pub(crate) fn waited(state: &AppState) -> bool {
    state.assembly.context_waiting.iter().any(|id| state.doc.model().built_sketch(*id).is_some())
}

/// Reads the open part's references to the open assembly afresh, once for each revision
/// of the assembly, and updates those that changed as one undoable step. The update is
/// queued for this part only: another part opened before it runs refuses it.
pub(crate) fn follow(state: &mut AppState) {
    // An open sketch or form edits a draft of the part; the check waits for it to close.
    if state.sketch.is_some() || state.editor.is_some() {
        return;
    }
    state.assembly.context_check = false;
    let Some(s) = state.assembly.session.as_ref() else { return };
    if s.doc.is_loading() {
        state.assembly.context_check = true;
        return;
    }
    let key = seen(state);
    if state.assembly.context_seen == key && !waited(state) {
        return;
    }
    state.assembly.context_seen = key;
    let Reading { edits, changed: n, from, refound, broken, waiting } = reading(state);
    state.assembly.context_waiting = waiting;
    if edits.is_empty() {
        return;
    }
    let mates = links::mates_of(state, &from);
    let part = state.doc.model().id();
    state.push(AppAction::Command(Command::FollowContext { part, edits }));
    // Said after the rebuild's own note, at the next frame.
    state.assembly.context_note = Some(if broken.is_empty() {
        let by = if mates.is_empty() { String::new() } else { format!(" · placed by {}", and_list(&mates)) };
        let again = if refound.is_empty() {
            String::new()
        } else {
            format!(" · redrawn and found again: {}", refound.join(" · "))
        };
        (format!("Updated {n} in-context reference{}{by}{again}", if n == 1 { "" } else { "s" }), NoteKind::Ok)
    } else {
        (format!("In-context reference broken · {}", broken.join(" · ")), NoteKind::Error)
    });
}

/// Reads the open part's references afresh and applies what changed at once, as one
/// undoable step. Returns how many changed and why any broke.
fn follow_now(state: &mut AppState) -> Result<(usize, Vec<String>), String> {
    if let Some(s) = state.assembly.session.as_mut() {
        s.doc.finish_loading();
    }
    let Reading { edits, changed: n, broken, waiting, .. } = reading(state);
    state.assembly.context_seen = seen(state);
    state.assembly.context_waiting = waiting;
    if n > 0 {
        let part = state.doc.model().id();
        state.doc.apply(Command::FollowContext { part, edits })?;
    }
    Ok((n, broken))
}

/// "a", "a and b", "a, b and c".
fn and_list(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// Saves the part edited in context to `path`, then each assembly from the one that holds
/// it up to the open one, each taking only the new revision of the document below it;
/// the other components keep the revisions they show. The references are read afresh
/// first, so the part is written as the assembly places it; should the assemblies'
/// update move them, the part and the assemblies are saved once more. Returns the note
/// that says what was written; an error says what was not.
pub(crate) fn save(state: &mut AppState, path: &Path, thumbnail: Option<&[u8]>) -> Result<(String, NoteKind), String> {
    let own = state.assembly.in_context.as_ref().map(|ic| ic.path.clone()).ok_or("No part is edited in context.")?;
    let (mut warnings, mut flagged, mut written) = (Vec::new(), Vec::new(), Vec::new());
    let mut notes: Vec<String> = Vec::new();
    let mut rounds = 0;
    loop {
        let (moved, broken) = follow_now(state)?;
        flagged.extend(broken);
        if rounds > 0 && moved == 0 {
            break;
        }
        if rounds == 2 {
            return Err(format!(
                "Saved {} and its assemblies, but their update moved {moved} in-context reference{} again; save again",
                path.display(),
                if moved == 1 { "" } else { "s" }
            ));
        }
        let extras = crate::file::Extras { thumbnail, ..Default::default() };
        warnings.extend(state.save_part(path, &extras)?);
        state.remember_revision();
        state.recent = crate::file::recent();
        let said;
        (written, said) =
            crate::assembly::save_chain(state, &own).map_err(|why| format!("Saved {} · {why}", path.display()))?;
        notes.extend(said);
        rounds += 1;
    }
    let mut names = vec![path.display().to_string()];
    names.extend(written.iter().map(|p| p.display().to_string()));
    let mut text = format!("Saved {}", and_list(&names));
    let mut kind = NoteKind::Ok;
    for w in warnings {
        text.push_str(&format!(" · {w}"));
        kind = NoteKind::Error;
    }
    notes.sort();
    notes.dedup();
    text = crate::assembly::with_notes(text, &notes);
    flagged.sort();
    flagged.dedup();
    if !flagged.is_empty() {
        text.push_str(&format!(" · in-context reference broken: {}", flagged.join(" · ")));
        kind = NoteKind::Error;
    }
    Ok((text, kind))
}

/// Whether a picture of the screen shows the part alone, for the recent list: not while
/// the part is edited in context, when the screen also holds the dimmed assembly and the
/// bar over the view.
pub fn screen_shows_part_alone(state: &AppState) -> bool {
    state.assembly.in_context.is_none()
}

/// The in-context plane a feature holds, unless it was delinked.
fn plane_of(kind: &crate::document::FeatureKind) -> Option<&ContextFace> {
    match kind {
        crate::document::FeatureKind::Sketch(s) => match &s.plane {
            SketchPlane::Context { context, .. } if !context.delinked => Some(context.as_ref()),
            _ => None,
        },
        _ => None,
    }
}

/// The warning a feature's broken in-context references put on its tree row.
pub fn broken(kind: &crate::document::FeatureKind) -> Option<String> {
    if let Some(c) = plane_of(kind)
        && let Some(why) = &c.broken
    {
        return Some(format!(
            "In-context reference to {} broken: {why}. The sketch keeps the plane it last read.",
            c.label()
        ));
    }
    let crate::document::FeatureKind::Sketch(s) = kind else { return None };
    s.sketch.links.iter().find_map(|l| {
        let why = l.context.as_ref()?.broken.as_ref()?;
        Some(format!("In-context reference to {} broken: {why}. The sketch keeps the curve as it last was.", l.label))
    })
}

/// What the tree adds to a feature's line for its in-context references.
pub fn tree_note(kind: &crate::document::FeatureKind) -> Option<String> {
    let crate::document::FeatureKind::Sketch(s) = kind else { return None };
    let plane = plane_of(kind);
    let all = soliddraft_model::context::of_sketch(plane, &s.sketch);
    if let Some(why) = all.iter().find_map(|r| r.broken) {
        return Some(format!("in-context reference broken: {why}"));
    }
    let mut parts: Vec<String> = plane.map(ContextFace::label).into_iter().collect();
    let mut curves: Vec<(&str, usize)> = Vec::new();
    for r in all.iter().filter(|r| r.curve) {
        match curves.iter_mut().find(|(name, _)| *name == r.component_name) {
            Some((_, n)) => *n += 1,
            None => curves.push((r.component_name, 1)),
        }
    }
    parts.extend(curves.into_iter().map(|(name, n)| format!("{name} · {n} curve{}", if n == 1 { "" } else { "s" })));
    (!parts.is_empty()).then(|| format!("in context: {}", parts.join(", ")))
}

/// The line above the part's tree while it is edited in context.
pub fn tree_banner(ui: &mut egui::Ui, state: &AppState) {
    let Some(ic) = state.assembly.in_context.as_ref() else { return };
    egui::Frame::new()
        .fill(theme::accent().gamma_multiply(0.14))
        .corner_radius(egui::CornerRadius::same(6))
        .inner_margin(egui::Margin::symmetric(8, 4))
        .outer_margin(egui::Margin::symmetric(6, 2))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(egui::RichText::new(format!("Editing {} in {}", ic.name, ic.assembly)).color(theme::ink()));
        });
}

/// What a click in the part's view does to the picked face of another component:
/// `Some(true)` picks the face under the pointer, `Some(false)` drops the pick, `None`
/// keeps it. A click that met the part, or a reference such as a datum plane, selects
/// that instead, so Sketch never draws on another plane than the one highlighted.
fn click_picks<T>(clicked: Option<Option<T>>, reference: bool, sketching: bool) -> Option<bool> {
    match clicked {
        None => None,
        Some(Some(_)) => Some(false),
        Some(None) if reference => Some(false),
        Some(None) if sketching => None,
        Some(None) => Some(true),
    }
}

/// After the part's viewport: picks a face of another component on a click that met no
/// part geometry, or links the open sketch to what Convert entities or Silhouette edges
/// met there, and draws the picked face and the bar that ends the editing. Returns true
/// when it took the click.
pub(crate) fn after_viewport(
    ui: &mut egui::Ui,
    state: &mut AppState,
    events: &crate::viewport::ViewportEvents,
) -> bool {
    let rect = state.viewport.rect;
    let camera = state.viewport.camera.clone();
    let sketching = state.sketch.is_some() || state.editor.is_some();
    let linking = state.sketch.as_ref().is_some_and(|s| s.tool.picks_model());
    let mut took = false;
    if linking
        && matches!(events.clicked, Some(None))
        && let Some(pos) = ui.input(|i| i.pointer.interact_pos())
    {
        took = links::click(state, pos);
    }
    let Some(ic) = state.assembly.in_context.as_mut() else { return took };
    match click_picks(events.clicked, events.clicked_reference.is_some(), sketching) {
        Some(false) => ic.picked = None,
        Some(true) => {
            let pos = ui.input(|i| i.pointer.interact_pos());
            ic.picked = pos.zip(ic.context.as_ref()).and_then(|(pos, context)| {
                let (origin, dir) = camera.ray(pos, rect);
                pick(context, origin, dir)
            });
            if let (Some(p), Some(s)) = (ic.picked.as_mut(), state.assembly.session.as_ref()) {
                p.mates = s.doc.mates_between(&ic.path, &p.path);
            }
        }
        None => {}
    }
    let painter = ui.painter().with_clip_rect(rect);
    if let Some(p) = &ic.picked {
        let fill = theme::accent().gamma_multiply(0.45);
        for t in &p.triangles {
            let corners: Option<Vec<_>> = t.iter().map(|v| camera.project(*v, rect)).collect();
            if let Some(corners) = corners {
                painter.add(egui::Shape::convex_polygon(corners, fill, Stroke::NONE));
            }
        }
    }
    let text = match &ic.picked {
        Some(p) => format!(
            "Editing {} in {} · picked {} · {} · Sketch draws on it{}",
            ic.name,
            ic.assembly,
            p.component,
            p.face_label,
            links::may_move(&p.mates)
        ),
        None if linking => {
            format!("Editing {} in {} · click a dimmed part's edge or face to link to it", ic.name, ic.assembly)
        }
        None => format!("Editing {} in {}", ic.name, ic.assembly),
    };
    let in_sketch = state.sketch.is_some();
    let idle = state.editor.is_none();
    let mut exit = false;
    let mut datum = None;
    egui::Area::new(egui::Id::new("in_context_bar"))
        .order(egui::Order::Foreground)
        .fixed_pos(pos2(rect.center().x, rect.top() + 52.0))
        .pivot(Align2::CENTER_TOP)
        .show(ui.ctx(), |ui| {
            egui::Frame::new()
                .fill(theme::hud_bg())
                .stroke(Stroke::new(1.0, theme::line()))
                .corner_radius(egui::CornerRadius::same(99))
                .inner_margin(egui::Margin::symmetric(12, 4))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(text).color(theme::ink()));
                        if idle {
                            datum = links::datum_menu(ui, in_sketch);
                        }
                        let button = ui.button("Exit in context");
                        #[cfg(target_arch = "wasm32")]
                        crate::web::show_control("Exit in context", button.rect);
                        exit = button.clicked();
                    });
                });
        });
    if let Some(datum) = datum {
        links::use_datum(state, datum);
    }
    if exit {
        state.push(AppAction::Assembly(AssemblyAction::ExitInContext));
    }
    took
}

/// The editing as JSON for browser checks: `null` when no part is edited in context,
/// else the `component` path and `name`, the `assembly`, how many triangles the
/// dimmed `context` has, the `picked` face, and the open part's `references` by component.
pub fn shown(state: &AppState) -> serde_json::Value {
    let Some(ic) = state.assembly.in_context.as_ref() else { return serde_json::Value::Null };
    let references: Vec<serde_json::Value> = links::groups(state, None)
        .into_iter()
        .map(|g| {
            serde_json::json!({
                "component": g.component, "label": g.name, "holds": g.holds(), "mates": g.mates, "broken": g.broken,
            })
        })
        .collect();
    serde_json::json!({
        "component": ic.path.to_string(),
        "name": ic.name,
        "assembly": ic.assembly,
        "context": ic.context.as_ref().map_or(0, |c| c.mesh.triangle_count()),
        "picked": ic.picked.as_ref().map(|p| serde_json::json!({ "component": p.path.to_string(), "face": p.face_label })),
        "references": references,
    })
}

#[cfg(test)]
mod tests {
    /// A rename of the assembly or a component changes no part: only ids and geometry count.
    #[test]
    fn a_reading_that_only_calls_things_otherwise_is_the_same_reading() {
        use super::*;
        let plane = Plane { origin: Vec3::ZERO, normal: Vec3::Z, x_dir: Vec3::X };
        let read = ContextFace::new(("a", "Assembly1"), "1", ("2", "plate<2>"), ("face", "End cap"), plane);
        assert!(same(&read, &read.followed("rig", "plate<1>", plane)));
        let moved = Plane { origin: Vec3::Z, ..plane };
        assert!(!same(&read, &read.followed("Assembly1", "plate<2>", moved)));
    }

    use super::*;
    use soliddraft_model::sketch::{EntityKind, P2, Sketch, solve::solve};

    /// Two separate solid bodies: round blocks 10 mm tall, one on the Top plane and one
    /// 50 mm above it.
    fn two_blocks() -> soliddraft_model::Document {
        use soliddraft_model::{
            Command, DatumPlane, EndCondition, ExtrudeFeature, ExtrudeOp, FeatureKind, ProfileSource, SketchFeature,
        };
        let kernel = Arc::new(soliddraft_kernel_catallax::CatallaxKernel::new());
        let mut d = soliddraft_model::Document::new("Blocks", kernel);
        for (body, z) in [(0, 0.0), (1, 50.0)] {
            let mut s = Sketch::new();
            s.add(EntityKind::Circle { center: P2::ZERO, radius: 5.0 }, false);
            solve(&mut s, None, true);
            let plane = soliddraft_model::SketchPlane::Datum { datum: DatumPlane::Top, offset: z };
            let kind = FeatureKind::Sketch(SketchFeature { plane, sketch: s });
            let add = Command::AddFeature { kind, name: None, position: None, via_assistant: false };
            let sketch = d.execute(add).unwrap().created.unwrap();
            let boss = FeatureKind::Extrude(ExtrudeFeature {
                profile: ProfileSource::Sketch { feature: sketch },
                operation: ExtrudeOp::Boss,
                end: EndCondition::Blind { depth: 10.0 },
                reverse: false,
                options: Default::default(),
            });
            d.execute(Command::AddFeatureInBody { body, kind: boss, via_assistant: false, position: None }).unwrap();
        }
        assert_eq!(d.live_bodies().len(), 2);
        d
    }

    /// The persistent name of the face of body `index` whose normal points along `z`.
    fn face_name(d: &soliddraft_model::Document, index: usize, z: f64) -> String {
        let body = d.live_bodies()[index].1;
        let topology = d.kernel().topology(body).unwrap();
        let id = d
            .face_labels(body)
            .into_iter()
            .map(|(f, _)| f)
            .find(|f| topology.face(*f).and_then(|i| i.normal).is_some_and(|n| n.z * z > 0.5))
            .unwrap();
        serde_json::to_string(&d.face_ref(id).unwrap()).unwrap()
    }

    fn square(z: f32, name: &str) -> DisplayMesh {
        DisplayMesh {
            positions: vec![[0.0, 0.0, z], [10.0, 0.0, z], [10.0, 10.0, z], [0.0, 10.0, z]],
            normals: vec![[0.0, 0.0, 1.0]; 4],
            indices: vec![0, 1, 2, 0, 2, 3],
            faces: vec![MeshFace { first: 0, count: 2, name: name.into(), style: None }],
            edges: Vec::new(),
        }
    }

    #[test]
    fn a_ray_picks_the_nearest_face_of_another_component() {
        let blocks = two_blocks();
        let (low, high) = (face_name(&blocks, 0, 1.0), face_name(&blocks, 1, 1.0));
        let mut mesh = DisplayMesh::default();
        let place = soliddraft_assembly::Placement::translation(DVec3::ZERO);
        append(&mut mesh, &square(5.0, &low), &place);
        append(&mut mesh, &square(9.0, &high), &place);
        let owners = vec![("1".parse().unwrap(), "Low<1>".into()), ("2".parse().unwrap(), "High<1>".into())];
        let context = ContextMesh::new(mesh, owners, Vec::new());
        let down = glam::Vec3::new(0.0, 0.0, -1.0);
        let p = pick(&context, glam::Vec3::new(5.0, 4.0, 50.0), down).unwrap();
        assert_eq!((p.component.as_str(), p.face.as_str(), p.triangles.len()), ("High<1>", high.as_str(), 2));
        assert!(pick(&context, glam::Vec3::new(50.0, 4.0, 50.0), down).is_none());
        let up = pick(&context, glam::Vec3::new(5.0, 4.0, 7.0), down).unwrap();
        assert_eq!(up.component, "Low<1>");
    }

    #[test]
    fn a_face_without_a_persistent_name_is_never_picked_or_matched_by_label() {
        let mut mesh = DisplayMesh::default();
        append(
            &mut mesh,
            &square(5.0, "Boss-Extrude1 · End cap"),
            &soliddraft_assembly::Placement::translation(DVec3::ZERO),
        );
        let context = ContextMesh::new(mesh, vec![("1".parse().unwrap(), "Low<1>".into())], Vec::new());
        assert!(pick(&context, glam::Vec3::new(5.0, 4.0, 50.0), glam::Vec3::new(0.0, 0.0, -1.0)).is_none());
        let blocks = two_blocks();
        let label = blocks.face_labels(blocks.live_bodies()[0].1).into_iter().find_map(|(_, l)| l).unwrap();
        assert!(face_in_part(&blocks, &label.text, None).is_err(), "a label alone binds no face");
    }

    #[test]
    fn a_face_on_a_second_solid_body_gives_its_plane() {
        let blocks = two_blocks();
        let (normal, point, ..) = face_in_part(&blocks, &face_name(&blocks, 1, -1.0), None).unwrap();
        assert!((normal - DVec3::NEG_Z).length() < 1e-12, "{normal}");
        assert!((point.z - 50.0).abs() < 1e-9, "{point}");
    }

    /// A slot across the top of a block leaves its top face in two pieces. A reference to
    /// the top made before the slot still has its plane, and its edges are those of both.
    #[test]
    fn a_face_split_since_it_was_referenced_is_followed_in_all_its_pieces() {
        use soliddraft_model::{
            Command, EndCondition, ExtrudeFeature, ExtrudeOp, FeatureKind, ProfileSource, SketchFeature,
        };
        let mut d = soliddraft_model::Document::new("Slotted", crate::startup::kernel());
        let block =
            |(w, h): (f64, f64), z: f64, operation: ExtrudeOp, depth: f64, d: &mut soliddraft_model::Document| {
                let mut s = Sketch::new();
                s.rectangle(P2::ZERO, w, h).unwrap();
                solve(&mut s, None, true);
                let plane = soliddraft_model::SketchPlane::Datum { datum: DatumPlane::Top, offset: z };
                let mut add = |kind| {
                    let add = Command::AddFeature { kind, name: None, position: None, via_assistant: false };
                    d.execute(add).unwrap().created.unwrap()
                };
                let sketch = add(FeatureKind::Sketch(SketchFeature { plane, sketch: s }));
                add(FeatureKind::Extrude(ExtrudeFeature {
                    profile: ProfileSource::Sketch { feature: sketch },
                    operation,
                    end: EndCondition::Blind { depth },
                    reverse: operation == ExtrudeOp::Cut,
                    options: Default::default(),
                }));
            };
        block((60.0, 40.0), 0.0, ExtrudeOp::Boss, 10.0, &mut d);
        let top = face_name(&d, 0, 1.0);
        block((10.0, 80.0), 10.0, ExtrudeOp::Cut, 4.0, &mut d);
        let (_, pieces, renamed) = find_face(&d, &top, None, PIECES).unwrap();
        assert!(pieces.len() == 2 && renamed.is_none(), "{pieces:?}");
        let (normal, point, ..) = face_in_part(&d, &top, None).unwrap();
        assert!((normal - DVec3::Z).length() < 1e-12 && (point.z - 10.0).abs() < 1e-9, "{normal} {point}");
    }

    #[test]
    fn appending_moves_each_component_into_the_part_frame() {
        let mut mesh = DisplayMesh::default();
        let place = soliddraft_assembly::Placement::translation(DVec3::new(0.0, 0.0, -5.0));
        append(&mut mesh, &square(5.0, "a"), &place);
        append(&mut mesh, &square(5.0, "b"), &place);
        assert_eq!(mesh.positions[0], [0.0, 0.0, 0.0]);
        assert_eq!(mesh.indices[6..], [4, 5, 6, 4, 6, 7]);
        assert_eq!((mesh.faces[1].first, mesh.faces[1].count), (2, 2));
    }

    #[test]
    fn a_click_on_a_datum_plane_or_the_part_drops_the_picked_face() {
        assert_eq!(click_picks(Some(None::<()>), true, false), Some(false), "a datum plane takes the click");
        assert_eq!(click_picks(Some(Some(())), false, false), Some(false), "the part takes the click");
        assert_eq!(click_picks(Some(None::<()>), false, false), Some(true));
        assert_eq!(click_picks(Some(None::<()>), false, true), None, "a sketch keeps the pick");
        assert_eq!(click_picks(None::<Option<()>>, false, false), None);
    }

    /// A part with one sketch on the base's top face, `z` millimetres from the part.
    fn plate(z: f64) -> crate::document::Document {
        let mut doc = crate::startup::new_document();
        let context = ContextFace::new(
            ("asm", "Rig"),
            "2",
            ("1", "base<1>"),
            ("{}", "Extrude1 · End cap"),
            Plane { origin: Vec3::new(0.0, 0.0, z), normal: Vec3::Z, x_dir: Vec3::X },
        );
        let plane = SketchPlane::Context { context: Box::new(context), offset: 0.0 };
        doc.apply(Command::AddSketch { plane }).unwrap();
        doc
    }

    fn reference_z(doc: &crate::document::Document) -> f64 {
        soliddraft_model::context::references(doc.model().features())[0].1.origin[2]
    }

    /// The update of `doc`'s reference to the base moved to `z`.
    fn update(doc: &crate::document::Document, z: f64) -> Command {
        let (feature, c) = soliddraft_model::context::references(doc.model().features())[0];
        let before = doc.model().feature(feature).unwrap().kind.clone();
        let moved =
            c.followed("Rig", "base<1>", Plane { origin: Vec3::new(0.0, 0.0, z), normal: Vec3::Z, x_dir: Vec3::X });
        let after = soliddraft_model::context::with_reference(&before, moved).unwrap();
        Command::FollowContext {
            part: doc.model().id(),
            edits: vec![(crate::document::app_id(feature), before, after)],
        }
    }

    #[test]
    fn an_update_read_for_one_part_is_refused_by_another() {
        // Both parts hold the same feature ids; an update queued for the first must not
        // land on the second opened before it ran.
        let (mut first, mut second) = (plate(-20.0), plate(-20.0));
        let for_first = update(&first, -15.0);
        assert!(second.apply(for_first.clone()).is_err(), "the second part takes no update read for the first");
        assert_eq!(reference_z(&second), -20.0);
        first.apply(for_first.clone()).unwrap();
        assert_eq!(reference_z(&first), -15.0);
        // Read before a later change of the same sketch, it is refused too.
        assert!(first.apply(for_first).is_err());
        assert_eq!(reference_z(&first), -15.0);
    }

    /// A nested assembly with repeated placements in two configurations, one hidden part
    /// and an exploded view: BOM quantities, robot export poses and in-context face plane
    /// must each follow their own selection and pose rules through `PlacedOccurrence`.
    #[test]
    fn nested_assembly_readers_follow_configuration_visibility_and_accepted_pose_rules() {
        use soliddraft_assembly::{OpenOptions, Placement};
        use soliddraft_document::{CacheOnlyStore, DocRef, identify_file};

        let dir = std::env::temp_dir().join(format!("soliddraft-placed-occ-readers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // Part 1: block with two configurations (Default and Wide), saved showing Default.
        let block_path = dir.join("block.dwprt");
        let mut block = crate::startup::new_document();
        let params = crate::document::ExtrudeParams {
            profile: crate::document::ProfileKind::Rectangle { width: 40.0, height: 20.0 },
            plane: crate::document::PlaneKind::Top,
            depth: 10.0,
            ..Default::default()
        };
        block.apply(Command::AddExtrude { params, via_assistant: false }).unwrap();
        block.apply(Command::AddConfiguration { name: "Wide".into() }).unwrap();
        block.apply(Command::ActivateConfiguration { name: "Default".into() }).unwrap();
        let block_top_face = face_name(block.model(), 0, 1.0);
        // Not through the window's file layer, whose recent list all tests share.
        block.model().save(&block_path).unwrap();

        // Part 2: plate edited in context.
        let plate_path = dir.join("plate.dwprt");
        let mut plate = crate::startup::new_document();
        let params = crate::document::ExtrudeParams {
            profile: crate::document::ProfileKind::Rectangle { width: 40.0, height: 40.0 },
            plane: crate::document::PlaneKind::Top,
            depth: 5.0,
            ..Default::default()
        };
        plate.apply(Command::AddExtrude { params, via_assistant: false }).unwrap();
        plate.model().save(&plate_path).unwrap();

        let ref_to = |from: &Path, to: &Path| {
            let id = identify_file(to).unwrap();
            let mut r = DocRef::new(id.id, id.kind, "", id.revision);
            r.set_path(from, to);
            r
        };
        let kernel = crate::startup::kernel();
        let options = || OpenOptions {
            display: Some(Arc::new(KernelSource::new(kernel.clone()))),
            revisions: Some(Arc::new(CacheOnlyStore::new())),
            ..OpenOptions::default()
        };

        // Sub-assembly: two placements of block, one Default and one Wide.
        let sub_path = dir.join("sub.dwasm");
        let mut sub = AssemblyDocument::new_with("Sub", options());
        sub.save(Some(&sub_path)).unwrap();
        let b_def = sub.insert(ref_to(&sub_path, &block_path), Placement::IDENTITY).unwrap();
        let b_wide =
            sub.insert(ref_to(&sub_path, &block_path), Placement::translation(DVec3::new(100.0, 0.0, 0.0))).unwrap();
        sub.set_configuration(b_wide, Some("Wide")).unwrap();
        sub.finish_loading();
        sub.save(None).unwrap();

        // Root assembly: two placements of sub, one hidden root block (Default), and plate at z = 30.
        let rig_path = dir.join("rig.dwasm");
        let mut doc = AssemblyDocument::new_with("Rig", options());
        doc.save(Some(&rig_path)).unwrap();
        let sub1 = doc.insert(ref_to(&rig_path, &sub_path), Placement::IDENTITY).unwrap();
        let _sub2 =
            doc.insert(ref_to(&rig_path, &sub_path), Placement::translation(DVec3::new(0.0, 80.0, 0.0))).unwrap();
        let hidden_block =
            doc.insert(ref_to(&rig_path, &block_path), Placement::translation(DVec3::new(0.0, -80.0, 0.0))).unwrap();
        let plate_comp =
            doc.insert(ref_to(&rig_path, &plate_path), Placement::translation(DVec3::new(0.0, 0.0, 30.0))).unwrap();
        doc.finish_loading();
        let hidden_path = soliddraft_assembly::component_path(hidden_block);
        let plate_occ_path = soliddraft_assembly::component_path(plate_comp);
        let sub1_block_path =
            soliddraft_assembly::component_path(sub1).child(soliddraft_assembly::Step::component(b_def));
        doc.set_hidden(std::slice::from_ref(&hidden_path), true).unwrap();
        doc.add_explode_step(vec![soliddraft_assembly::component_path(sub1)], DVec3::Z, 50.0).unwrap();
        doc.save(None).unwrap();

        // Show the exploded view before reading from all three readers.
        doc.set_exploded(true).unwrap();
        assert!(doc.is_exploded());
        let sub1_row = doc.table().find(&sub1_block_path).unwrap();
        assert!((doc.table().world(sub1_row).translation.z - 50.0).abs() < 1e-9, "viewport shows exploded pose");

        // 1. Assembly drawing reader: hidden block counts in BOM (Default qty = 3, Wide qty = 2,
        //    plate qty = 1), is excluded from drawn parts (5 drawn), accepted placement stays at
        //    z = 0 while exploded placement is at z = 50.
        let exact = crate::assembly_files::drawing::exact_parts(&mut doc, Default::default()).unwrap();
        let model = exact.model();
        let mut bom: Vec<(String, u32)> = model.bom.iter().map(|r| (r.name.clone(), r.quantity)).collect();
        bom.sort();
        assert_eq!(bom, vec![("block".into(), 3), ("block (Wide)".into(), 2), ("plate".into(), 1)]);
        assert_eq!(model.parts.len(), 5, "hidden block counts in BOM but does not draw");
        assert!(model.parts.iter().all(|p| p.component != hidden_path.to_string()));
        let sub1_idx = model.parts.iter().position(|p| p.component == sub1_block_path.to_string()).unwrap();
        assert!(model.parts[sub1_idx].placement.translation.z.abs() < 1e-9, "drawing accepted pose ignores explode");
        assert!((model.exploded[sub1_idx].translation.z - 50.0).abs() < 1e-9, "drawing exploded pose carries step");

        // 2. Robot export reader: includes all 6 active leaves (including the hidden block)
        //    at their accepted world placements, ignoring the exploded viewport pose.
        let source = soliddraft_assembly::KernelSource::new(crate::startup::kernel());
        let weigh = soliddraft_scene::export::Weigh {
            source: &source,
            measure: &|k, b| k.mass_properties(b).map_err(|e| e.to_string()),
        };
        let articulation = soliddraft_scene::export::articulate(&mut doc, &weigh).unwrap();
        let link_of =
            |path: &OccurrencePath| articulation.links.iter().position(|l| l.parts.iter().any(|p| p.path == *path));
        let parts: usize = articulation.links.iter().map(|l| l.parts.len()).sum();
        assert_eq!(parts, 6, "6 active leaves including the hidden part");
        assert!(link_of(&hidden_path).is_some());
        let sub1_link = link_of(&sub1_block_path).unwrap();
        let sub1_joint = articulation.joints.iter().find(|j| j.child == sub1_link).unwrap();
        assert!(sub1_joint.frame.w_axis.z.abs() < 1e-9, "robot export uses accepted pose, not exploded");

        // 3. In-context reader: skips own occurrence (plate) and hidden block (4 shown neighbours),
        //    and reads sub1/block's top face (accepted z = 10) in plate's frame (z = 30) as z = -20.
        let ctx = context_mesh(&doc, &plate_occ_path);
        let mut owner_paths: Vec<OccurrencePath> = ctx.owners.iter().map(|(p, _)| p.clone()).collect();
        owner_paths.sort();
        owner_paths.dedup();
        assert_eq!(owner_paths.len(), 4, "4 shown nested blocks, excluding plate and hidden block");
        assert!(!owner_paths.contains(&plate_occ_path));
        assert!(!owner_paths.contains(&hidden_path));
        let own_occ = doc.placed_occurrence(&plate_occ_path).unwrap();
        let target_occ = doc.placed_occurrence(&sub1_block_path).unwrap();
        let (plane, ..) = face_plane(&mut doc, &kernel, &own_occ, &target_occ, &block_top_face, None).unwrap();
        assert!((plane.origin.z - (-20.0)).abs() < 1e-9, "in-context face uses accepted pose: {plane:?}");

        let _ = std::fs::remove_dir_all(dir);
    }
}

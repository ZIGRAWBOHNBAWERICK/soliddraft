//! Measuring in an assembly: the face, edge or corner of a component the pointer is on, and the
//! part it is read from, where it stands.

use super::aim::{Aimed, aim};
use super::job::Home;
use super::session::{Pick, Spot};
use super::thing::{Stand, Thing, drawn_shape};
use crate::assembly::AssemblySession;
use crate::state::AppState;
use crate::viewport::ViewportEvents;
use egui::Rect;
use soliddraft_assembly::{DisplayMesh, MeshFace, OccurrenceIndex, OccurrencePath};
use soliddraft_kernel_api::{MeasuredShape, Vec3};
use soliddraft_model::FaceRef;
use std::sync::Arc;

fn wide(p: [f32; 3]) -> Vec3 {
    Vec3::from(p.map(f64::from))
}

/// Where a pick's part stands.
pub(super) fn stand(state: &AppState, pick: &Pick) -> Stand {
    let Pick::Component { path, .. } = pick else { return Stand::default() };
    let Some(s) = &state.assembly.session else { return Stand::default() };
    let Some(row) = s.doc.table().find(path) else { return Stand::default() };
    let at = s.doc.table().world(row);
    Stand { rotation: at.rotation.to_array(), translation: at.translation.to_array() }
}

fn mesh(s: &AssemblySession, row: OccurrenceIndex) -> Option<Arc<DisplayMesh>> {
    s.doc.store().get(s.doc.table().definition(row)).mesh.clone()
}

/// The picture a component's pick was made on.
pub(super) fn picture(state: &AppState, path: &OccurrencePath) -> Option<Arc<DisplayMesh>> {
    let s = state.assembly.session.as_ref()?;
    mesh(s, s.doc.table().find(path)?)
}

/// What a component's picture is known by while [`super::session::State`] keeps it.
pub(super) fn mesh_version(state: &AppState, path: &OccurrencePath) -> u64 {
    picture(state, path).map_or(0, |mesh| Arc::as_ptr(&mesh) as usize as u64)
}

/// The triangles or segments drawn at a spot, in the part's own frame. A corner is an end of
/// its edge's.
pub(super) fn drawn(mesh: &DisplayMesh, spot: Spot) -> Vec<[Vec3; 3]> {
    match spot {
        Spot::Face(face) => {
            let Some(face) = mesh.faces.get(face as usize) else { return Vec::new() };
            let range = face.first as usize * 3..(face.first + face.count) as usize * 3;
            let corners = mesh.indices.get(range).unwrap_or_default();
            corners.as_chunks::<3>().0.iter().map(|t| t.map(|i| wide(mesh.positions[i as usize]))).collect()
        }
        Spot::Edge(edge) | Spot::Corner { edge, .. } => {
            let Some(line) = mesh.edges.get(edge as usize) else { return Vec::new() };
            let points: Vec<_> = line.iter().map(|p| wide(*p)).collect();
            MeasuredShape::segments(&points)
        }
    }
}

/// The face or edge of `mesh` that is drawn with exactly these triangles or segments; else the one
/// face with the lasting name `name`. Nothing is known by how near it lies.
pub(super) fn find(mesh: &DisplayMesh, spot: Spot, samples: &[[Vec3; 3]], name: &str) -> Option<usize> {
    // Drawn coordinates are of 32 bits, which a trip as text keeps.
    let bits = |p: &Vec3| [p.x, p.y, p.z].map(|c| (c as f32).to_bits());
    let same = |spot: Spot| {
        let drawn = drawn(mesh, spot);
        drawn.len() == samples.len()
            && drawn.iter().flatten().zip(samples.iter().flatten()).all(|(a, b)| bits(a) == bits(b))
    };
    let Spot::Face(_) = spot else { return (0..mesh.edges.len()).find(|i| same(Spot::Edge(*i as u32))) };
    (0..mesh.faces.len()).find(|i| same(Spot::Face(*i as u32))).or_else(|| {
        let name: FaceRef = serde_json::from_str(name).ok()?;
        let named =
            |face: &MeshFace| serde_json::from_str(&face.name).is_ok_and(|other: FaceRef| name.same_face(&other));
        let mut named = mesh.faces.iter().enumerate().filter(|(_, face)| named(face)).map(|(i, _)| i);
        named.next().filter(|_| named.next().is_none())
    })
}

/// Finds a pick again on its component's new picture, by how it was drawn on the `old` one.
pub(super) fn again(
    state: &AppState,
    old: Option<&Arc<DisplayMesh>>,
    path: &OccurrencePath,
    spot: &mut Spot,
    name: &str,
) -> bool {
    let (Some(old), Some(new)) = (old, picture(state, path)) else { return false };
    let samples = drawn(old, *spot);
    let Some(found) = find(&new, *spot, &samples, name).filter(|_| !samples.is_empty()) else { return false };
    match spot {
        Spot::Face(at) | Spot::Edge(at) | Spot::Corner { edge: at, .. } => *at = found as u32,
    }
    true
}

/// A picked spot as it is drawn, in the part's own frame.
pub(super) fn thing(state: &AppState, path: &OccurrencePath, spot: Spot, near: Vec3) -> Result<Thing, String> {
    let gone = || "This component is no longer in the assembly".to_owned();
    let s = state.assembly.session.as_ref().ok_or_else(gone)?;
    let row = s.doc.table().find(path).ok_or_else(gone)?;
    let mesh = mesh(s, row).ok_or("This component is still loading")?;
    let samples = match spot {
        Spot::Corner { at, .. } => vec![[at; 3]],
        _ => drawn(&mesh, spot),
    };
    if samples.is_empty() {
        return Err("There is nothing to measure here".into());
    }
    let what = match spot {
        Spot::Face(_) => "face",
        Spot::Edge(_) => "edge",
        Spot::Corner { .. } => "corner",
    };
    let entity = spot.stand_in();
    let mut thing = Thing::drawn(drawn_shape(samples, entity), entity, format!("{} {what}", s.doc.listed_label(row)));
    if !thing.sizes.point {
        thing.shape.near = Some(near);
    }
    Ok(thing)
}

/// Where a component's part is read from. A mesh, or a part whose file is missing, is only
/// drawn.
pub(super) fn home(state: &AppState, path: &OccurrencePath) -> Home {
    let doc = state.assembly.session.as_ref().map(|s| &s.doc);
    // The browser's worker has a kernel of its own, and is sent the file.
    let input = doc.and_then(|doc| doc.measured_input(path, cfg!(target_arch = "wasm32")));
    input.map_or(Home::Drawn, |(definition, input, kernel)| {
        let quality = doc.and_then(|doc| doc.store().get(definition).quality);
        Home::Part { definition, input, kernel, quality }
    })
}

/// Runs after the assembly's view each frame while Measure is open: lights what is under the
/// pointer, takes the click and shows the answer.
pub(crate) fn frame(ui: &mut egui::Ui, state: &mut AppState, events: &ViewportEvents) {
    let rect = state.assembly.session.as_ref().map_or(Rect::NOTHING, |s| s.viewport.rect);
    let clicked = events.clicked_texel.is_some();
    let latest = ui.input(|i| i.pointer.latest_pos()).filter(|p| rect.contains(*p) && clicked);
    // The view says where the pointer is while it is on the view and turns nothing.
    let pointer = state.assembly.session.as_ref().and_then(|s| s.viewport.pointer).or(latest);
    state.measure.aimers.prune();
    let aimed = state.assembly.session.as_ref().and_then(|s| {
        let texel = events.clicked_texel.flatten().or(events.hover_texel);
        let front = texel.and_then(|texel| s.scene.lock().expect("the scene lock").decode(texel));
        aim(s, front, |mesh| state.measure.aimers.of(mesh, ui.ctx(), clicked), (pointer?, rect))
    });
    if let Some(Aimed { row, mesh, spot, near }) = aimed
        && let Some(s) = &state.assembly.session
    {
        if clicked {
            let name = match spot {
                Spot::Face(face) => mesh.faces[face as usize].name.clone(),
                Spot::Edge(_) | Spot::Corner { .. } => String::new(),
            };
            let path = s.doc.table().path(row);
            let near = Vec3::new(near.x, near.y, near.z);
            state.measure.pick(Pick::Component { path, spot, name, near }, pointer);
        } else {
            let at = s.doc.table().world(row);
            let stand = Stand { rotation: at.rotation.to_array(), translation: at.translation.to_array() };
            let camera = &s.viewport.camera;
            super::card::glow(ui, rect, &drawn(&mesh, spot), spot, stand, |p| camera.project(p, rect));
        }
    } else if clicked {
        state.measure.clear();
    }
    let dragging = ui.input(|i| i.pointer.primary_down()) && events.clicked_texel.is_none();
    super::session::update(state, ui.ctx(), dragging);
    if let Some(s) = &state.assembly.session {
        let camera = s.viewport.camera.clone();
        super::card::show(ui, state, rect, |p| camera.project(p, rect));
    }
}

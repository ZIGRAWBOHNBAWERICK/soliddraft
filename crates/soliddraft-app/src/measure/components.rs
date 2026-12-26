//! Measuring in an assembly: which face, edge or corner of a component is under the pointer,
//! and the same thing on the part's own body, where it stands.

use super::job::Home;
use super::session::{Pick, Spot};
use super::thing::{Stand, Thing, drawn_shape};
use crate::assembly::AssemblySession;
use crate::state::AppState;
use crate::viewport::ViewportEvents;
use egui::{Pos2, Rect};
use glam::DVec3;
use soliddraft_assembly::{DisplayMesh, OccurrenceIndex, OccurrencePath};
use soliddraft_kernel_api::{Aabb, BodyId, Kernel, MeasuredEntity, MeasuredShape, Vec3};
use std::sync::Arc;

/// How close the pointer must be to an edge and to a corner, in points.
const EDGE_REACH: f32 = 6.0;
const CORNER_REACH: f32 = 8.0;
/// A drawn face or edge and the body's own are the same when no point parts them by more.
const SAME_MM: f64 = 0.05;

fn wide(p: [f32; 3]) -> DVec3 {
    DVec3::from(p.map(f64::from))
}

fn kv(p: DVec3) -> Vec3 {
    Vec3::new(p.x, p.y, p.z)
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

pub(super) fn mesh_version(state: &AppState, path: &OccurrencePath) -> u64 {
    let shown = state.assembly.session.as_ref().and_then(|s| mesh(s, s.doc.table().find(path)?));
    shown.map_or(0, |mesh| Arc::as_ptr(&mesh) as usize as u64)
}

/// The triangles or segments drawn at a spot, in the part's own frame.
fn drawn(mesh: &DisplayMesh, spot: Spot) -> Vec<[Vec3; 3]> {
    match spot {
        Spot::Face(face) => {
            let Some(face) = mesh.faces.get(face as usize) else { return Vec::new() };
            let range = face.first as usize * 3..(face.first + face.count) as usize * 3;
            let corners = mesh.indices.get(range).unwrap_or_default();
            corners.as_chunks::<3>().0.iter().map(|t| t.map(|i| kv(wide(mesh.positions[i as usize])))).collect()
        }
        Spot::Edge(edge) => {
            let Some(line) = mesh.edges.get(edge as usize) else { return Vec::new() };
            let points: Vec<_> = line.iter().map(|p| kv(wide(*p))).collect();
            MeasuredShape::segments(&points)
        }
        Spot::Corner(at) => vec![[at; 3]],
    }
}

fn bounds(samples: &[[Vec3; 3]]) -> Aabb {
    let first = samples[0][0];
    samples.iter().flatten().fold(Aabb { min: first, max: first }, |b, p| Aabb {
        min: Vec3::new(b.min.x.min(p.x), b.min.y.min(p.y), b.min.z.min(p.z)),
        max: Vec3::new(b.max.x.max(p.x), b.max.y.max(p.y), b.max.z.max(p.z)),
    })
}

/// The body's own face, edge or corner that is drawn as `samples`. It is found by where it
/// is, so a face no rebuild could name again is measured like any other.
pub(super) fn own_entity(
    kernel: &dyn Kernel,
    body: BodyId,
    spot: Spot,
    samples: &[[Vec3; 3]],
) -> Option<MeasuredEntity> {
    let topology = kernel.topology(body).ok()?;
    let drawn = bounds(samples);
    let apart = |b: &Aabb| b.min.distance(drawn.min) + b.max.distance(drawn.max);
    let mut near: Vec<(f64, MeasuredEntity)> = match spot {
        Spot::Corner(at) => {
            let nearest =
                topology.vertices.iter().min_by(|a, b| a.position.distance(at).total_cmp(&b.position.distance(at)))?;
            return (nearest.position.distance(at) <= 1e-3).then_some(MeasuredEntity::Vertex(nearest.id));
        }
        Spot::Face(_) => topology.faces.iter().map(|f| (apart(&f.bbox), MeasuredEntity::Face(f.id))).collect(),
        Spot::Edge(_) => topology.edges.iter().map(|e| (apart(&e.bbox), MeasuredEntity::Edge(e.id))).collect(),
    };
    near.sort_by(|a, b| a.0.total_cmp(&b.0));
    let step = (samples.len() / 12).max(1);
    let probes: Vec<_> = samples.iter().step_by(step).flat_map(|t| [t[0], t[1]]).collect();
    let mut best: Option<(f64, f64, MeasuredEntity)> = None;
    for (apart, entity) in near.into_iter().take(4) {
        // The rest lie farther off than the best is in all.
        if best.is_some_and(|(sum, ..)| sum <= apart) {
            break;
        }
        let Some(miss) = kernel.measured_shape(body, entity, false).ok().and_then(|s| s.farthest(&probes)) else {
            continue;
        };
        if best.is_none_or(|(sum, ..)| apart + miss < sum) {
            best = Some((apart + miss, miss, entity));
        }
    }
    let best = best?;
    (best.1 <= SAME_MM).then_some(best.2)
}

/// A picked spot as it is drawn, in the part's own frame.
pub(super) fn thing(state: &AppState, path: &OccurrencePath, spot: Spot, near: Vec3) -> Result<Thing, String> {
    let gone = || "This component is no longer in the assembly".to_owned();
    let s = state.assembly.session.as_ref().ok_or_else(gone)?;
    let row = s.doc.table().find(path).ok_or_else(gone)?;
    let mesh = mesh(s, row).ok_or("This component is still loading")?;
    let samples = drawn(&mesh, spot);
    if samples.is_empty() {
        return Err("There is nothing to measure here".into());
    }
    let what = match spot {
        Spot::Face(_) => "face",
        Spot::Edge(_) => "edge",
        Spot::Corner(_) => "corner",
    };
    let entity = spot.stand_in();
    let mut thing = Thing::drawn(drawn_shape(samples, entity), entity, format!("{} {what}", s.doc.label(row)));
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
    input.map_or(Home::Drawn, |(definition, input, kernel)| Home::Part { definition, input, kernel })
}

/// Where a ray meets a triangle, as a distance along it.
fn meets(origin: DVec3, dir: DVec3, [a, b, c]: [DVec3; 3]) -> Option<f64> {
    let (e1, e2) = (b - a, c - a);
    let p = dir.cross(e2);
    let det = e1.dot(p);
    if det.abs() < 1e-12 {
        return None;
    }
    let s = origin - a;
    let u = s.dot(p) / det;
    let q = s.cross(e1);
    let v = dir.dot(q) / det;
    let t = e2.dot(q) / det;
    (u >= -1e-9 && v >= -1e-9 && u + v <= 1.0 + 1e-9 && t > 0.0).then_some(t)
}

/// What is under the pointer: a corner or an edge within reach, else the face.
fn aim(s: &AssemblySession, row: OccurrenceIndex, face: Option<u32>, pos: Pos2, rect: Rect) -> Option<(Spot, Vec3)> {
    let mesh = mesh(s, row)?;
    let at = s.doc.table().world(row);
    let camera = &s.viewport.camera;
    let (origin, dir) = camera.ray(pos, rect);
    let (origin, dir) = (origin.as_dvec3(), dir.as_dvec3());
    let back = at.rotation.inverse();
    let (from, along) = (back * (origin - at.translation), back * dir);
    let hit = face.and_then(|f| {
        let own = drawn(&mesh, Spot::Face(f));
        let hits = own.iter().filter_map(|t| meets(from, along, t.map(|p| DVec3::new(p.x, p.y, p.z))));
        hits.min_by(f64::total_cmp)
    });
    // Only what the part itself does not hide can be meant. The faces an edge lies on may
    // cover it by less than a point, where they are drawn a little off it.
    let cover = f64::from(camera.mm_per_point(rect.height())) + 1e-3;
    let seen = |p: DVec3| {
        let back = if camera.orthographic { -along } else { (from - p).normalize_or(-along) };
        let covers = |t: &[u32; 3]| meets(p, back, t.map(|i| wide(mesh.positions[i as usize])));
        !mesh.indices.as_chunks::<3>().0.iter().any(|t| covers(t).is_some_and(|t| t > cover))
    };
    let project = |p: DVec3| camera.project((at.rotation * p + at.translation).as_vec3(), rect);
    let mut edge: Option<(f32, u32, DVec3)> = None;
    let mut corner: Option<(f32, DVec3)> = None;
    for (index, line) in mesh.edges.iter().enumerate() {
        let points: Vec<_> = line.iter().map(|p| wide(*p)).collect();
        let screen: Vec<_> = points.iter().map(|p| project(*p)).collect();
        for (i, pair) in screen.windows(2).enumerate() {
            let [Some(a), Some(b)] = pair else { continue };
            let run = *b - *a;
            let t = if run.length_sq() > 0.0 { ((pos - *a).dot(run) / run.length_sq()).clamp(0.0, 1.0) } else { 0.0 };
            let d = (*a + run * t).distance(pos);
            let p = points[i].lerp(points[i + 1], f64::from(t));
            if d <= EDGE_REACH && seen(p) && edge.is_none_or(|(best, ..)| d < best) {
                edge = Some((d, index as u32, p));
            }
        }
        // A closed edge starts where its loop happens to begin, which is no corner.
        let (Some(first), Some(last)) = (points.first(), points.last()) else { continue };
        if first.distance(*last) < 1e-6 {
            continue;
        }
        for (p, shown) in [(first, screen[0]), (last, screen[screen.len() - 1])] {
            let Some(d) = shown.map(|q| q.distance(pos)) else { continue };
            if d <= CORNER_REACH && seen(*p) && corner.is_none_or(|(best, _)| d < best) {
                corner = Some((d, *p));
            }
        }
    }
    if let Some((_, p)) = corner {
        return Some((Spot::Corner(kv(p)), kv(p)));
    }
    if let Some((_, index, p)) = edge {
        return Some((Spot::Edge(index), kv(p)));
    }
    Some((Spot::Face(face?), kv(from + along * hit?)))
}

/// Runs after the assembly's view each frame while Measure is open: lights what is under the
/// pointer, takes the click and shows the answer.
pub(crate) fn frame(ui: &mut egui::Ui, state: &mut AppState, events: &ViewportEvents) {
    let rect = state.assembly.session.as_ref().map_or(Rect::NOTHING, |s| s.viewport.rect);
    let pointer = ui.input(|i| i.pointer.latest_pos()).filter(|p| rect.contains(*p));
    let aimed = state.assembly.session.as_ref().and_then(|s| {
        let texel = events.clicked_texel.flatten().or(events.hover_texel)?;
        let picked = s.scene.lock().expect("the scene lock").decode(texel)?;
        let (spot, near) = aim(s, picked.occurrence, picked.face, pointer?, rect)?;
        Some((picked.occurrence, spot, near))
    });
    let hovered = events.hover_texel.is_some() || events.clicked_texel.is_some();
    if let Some((row, spot, near)) = aimed.filter(|_| hovered)
        && let Some(s) = &state.assembly.session
    {
        let path = s.doc.table().path(row);
        if events.clicked_texel.is_some() {
            state.measure.pick(Pick::Component { path, spot, near }, pointer);
        } else if let Some(mesh) = mesh(s, row) {
            let at = s.doc.table().world(row);
            let stand = Stand { rotation: at.rotation.to_array(), translation: at.translation.to_array() };
            let camera = &s.viewport.camera;
            super::card::glow(ui, rect, &drawn(&mesh, spot), spot, stand, |p| camera.project(p, rect));
        }
    } else if events.clicked_texel.is_some() {
        state.measure.clear();
    }
    let dragging = ui.input(|i| i.pointer.primary_down()) && events.clicked_texel.is_none();
    super::session::update(state, ui.ctx(), dragging);
    if let Some(s) = &state.assembly.session {
        let camera = s.viewport.camera.clone();
        super::card::show(ui, state, rect, |p| camera.project(p, rect));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ray_meets_a_triangle_in_front_of_it() {
        let t = [DVec3::ZERO, DVec3::X * 4.0, DVec3::Y * 4.0];
        assert_eq!(meets(DVec3::new(1.0, 1.0, 5.0), -DVec3::Z, t), Some(5.0));
        assert_eq!(meets(DVec3::new(3.0, 3.0, 5.0), -DVec3::Z, t), None);
        assert_eq!(meets(DVec3::new(1.0, 1.0, 5.0), DVec3::Z, t), None);
    }
}

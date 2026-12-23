//! The mirror's preview: the copies where they would go, drawn over the view as ghosts,
//! and the mirror plane.

use super::Operation;
use super::panel::Draft;
use crate::assembly::AssemblySession;
use crate::theme;
use egui::{Pos2, Rect, Stroke};
use glam::DVec3;
use soliddraft_assembly::{
    Flags, MirrorAxis, MirrorChoice, MirrorPlane, OccurrenceIndex, PlannedCopy, mirrored_placement,
};
use soliddraft_document::ContentHash;

/// Above this many triangles a ghost shows as its edges alone.
const FILLED: usize = 40_000;

/// The last plan made, with what it was made from.
#[derive(Default)]
pub(crate) struct Preview {
    made_from: Option<(ContentHash, String)>,
    pub(crate) planned: Vec<PlannedCopy>,
}

/// Plans the copies again when anything they depend on changed.
fn plan(draft: &mut Draft, session: &mut AssemblySession) -> Option<MirrorPlane> {
    let plane = draft.mirror_plane();
    let request = draft.mirror_request(session).ok();
    let (Some(plane), Some((items, _))) = (plane, request) else {
        draft.preview = Preview::default();
        return plane;
    };
    let key = (session.doc.revision(), format!("{plane:?} {items:?}"));
    if draft.preview.made_from.as_ref() != Some(&key) {
        draft.preview.planned = session.doc.mirror_plan(&plane, &items).unwrap_or_default();
        draft.preview.made_from = Some(key);
    }
    Some(plane)
}

pub(crate) fn paint(ui: &egui::Ui, draft: &mut Draft, session: &mut AssemblySession, rect: Rect) {
    if draft.open != Some(Operation::Mirror) || session.doc.is_loading() {
        return;
    }
    let Some(plane) = plan(draft, session) else { return };
    let painter = ui.painter().with_clip_rect(rect);
    let camera = &session.viewport.camera;
    let project = |p: DVec3| camera.project(p.as_vec3(), rect);
    let stroke = Stroke::new(1.5, theme::accent());
    paint_plane(&painter, &plane, session, &project);
    let table = session.doc.table();
    for copy in &draft.preview.planned {
        let Some(source) = table.find(&copy.source.into()) else { continue };
        let back = table.world(source).inverse();
        let mut stack = vec![source];
        while let Some(row) = stack.pop() {
            let flags = table.flags(row);
            if flags.has(Flags::REMOVED) || flags.has(Flags::HIDDEN) || flags.has(Flags::SUPPRESSED) {
                continue;
            }
            if flags.has(Flags::ASSEMBLY) {
                stack.extend(table.children(row));
                continue;
            }
            let Some(mesh) = session.doc.store().get(table.definition(row)).mesh.clone() else { continue };
            let world = table.world(row);
            // Where this part of the copy is, from a point of its mesh.
            let place: Box<dyn Fn(DVec3) -> DVec3> = match &copy.choice {
                MirrorChoice::Same { .. } => {
                    let at = copy.placement.compose(&back.compose(&world));
                    Box::new(move |p| at.apply(p))
                }
                MirrorChoice::Opposite { .. } => match inner_flip(draft, session, source, row) {
                    Some(flip) => {
                        let middle = soliddraft_assembly::MeshBounds::bounds(&*mesh).center();
                        let at = mirrored_placement(&plane, &world, flip.vector(), middle);
                        Box::new(move |p| at.apply(p))
                    }
                    None => Box::new(move |p| plane.reflect(world.apply(p))),
                },
            };
            let point = |p: &[f32; 3]| project(place(glam::Vec3::from_array(*p).as_dvec3()));
            if mesh.indices.len() / 3 <= FILLED {
                paint_faces(&painter, &mesh.positions, &mesh.indices, &point);
            }
            for edge in &mesh.edges {
                let line: Vec<Pos2> = edge.iter().filter_map(point).collect();
                painter.add(egui::Shape::line(line, stroke));
            }
        }
    }
}

/// The axis a part inside an opposite-hand sub-assembly flips, when it is picked to be
/// the same part turned rather than its opposite hand.
fn inner_flip(
    draft: &Draft,
    session: &AssemblySession,
    source: OccurrenceIndex,
    row: OccurrenceIndex,
) -> Option<MirrorAxis> {
    if row == source {
        return None;
    }
    let table = session.doc.table();
    let choice = draft.choice(&table.path(row), true);
    let local = table.world(source).inverse().compose(&table.world(row));
    (!choice.opposite).then(|| choice.flip.unwrap_or_else(|| MirrorAxis::facing(&local, DVec3::X)))
}

fn paint_faces(
    painter: &egui::Painter,
    positions: &[[f32; 3]],
    indices: &[u32],
    point: &dyn Fn(&[f32; 3]) -> Option<Pos2>,
) {
    let mut ghost = egui::Mesh::default();
    let fill = theme::accent_alpha(40);
    for triangle in indices.as_chunks::<3>().0 {
        let corners: Vec<Pos2> = triangle.iter().filter_map(|i| point(&positions[*i as usize])).collect();
        let [a, b, c] = corners[..] else { continue };
        let first = ghost.vertices.len() as u32;
        for p in [a, b, c] {
            ghost.colored_vertex(p, fill);
        }
        ghost.add_triangle(first, first + 1, first + 2);
    }
    painter.add(ghost);
}

/// The mirror plane, as a square a little larger than the assembly.
fn paint_plane(
    painter: &egui::Painter,
    plane: &MirrorPlane,
    session: &AssemblySession,
    project: &dyn Fn(DVec3) -> Option<Pos2>,
) {
    let bounds = session.doc.table().bounds(OccurrenceIndex::ROOT);
    if bounds.is_empty() {
        return;
    }
    let n = plane.normal.normalize_or_zero();
    let centre = bounds.center() - n * (bounds.center() - plane.point).dot(n);
    let half = bounds.diagonal() * 0.55;
    let u = n.any_orthonormal_vector() * half;
    let v = n.cross(u);
    let corners: Vec<Pos2> = [u + v, u - v, -u - v, -u + v].iter().filter_map(|d| project(centre + *d)).collect();
    if corners.len() == 4 {
        painter.add(egui::Shape::convex_polygon(corners, theme::accent_alpha(18), Stroke::new(1.0, theme::accent())));
    }
}

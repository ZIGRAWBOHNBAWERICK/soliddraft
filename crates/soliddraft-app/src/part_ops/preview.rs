//! The mirror's preview: the copies where they would go, drawn over the view as ghosts,
//! and the mirror plane.

use super::Operation;
use super::panel::{Choice, Draft};
use crate::assembly::AssemblySession;
use crate::theme;
use egui::{Pos2, Rect, Stroke};
use glam::DVec3;
use soliddraft_assembly::{
    Flags, Hand, MirrorChoice, MirrorPlane, OccurrenceIndex, OccurrencePath, PlannedCopy, TurnedInside,
    mirrored_placement,
};
use soliddraft_document::ContentHash;

/// Above this many triangles a ghost shows as its edges alone.
const FILLED: usize = 40_000;

/// The last plan made, with what it was made from.
#[derive(Default)]
pub(crate) struct Preview {
    made_from: Option<(ContentHash, String)>,
    pub(crate) planned: Vec<PlannedCopy>,
    /// Why there is no plan.
    pub(crate) refused: Option<String>,
}

/// What the plan makes of one mirrored part.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Shown {
    pub opposite: bool,
    /// Whether it has a hand, where the plan asked.
    pub hand: Option<Hand>,
    pub mirrors: Option<bool>,
}

impl Preview {
    /// What the part at `path` is to be. Before there is a plan it is as `picked`.
    pub(crate) fn shown(&self, path: &OccurrencePath, picked: Option<&Choice>) -> Shown {
        let own = self.planned.iter().find(|copy| OccurrencePath::from(copy.source) == *path);
        if let Some(copy) = own {
            let opposite = matches!(copy.choice, MirrorChoice::Opposite { .. });
            return Shown { opposite, hand: Some(copy.hand), mirrors: copy.mirrors };
        }
        match self.planned.iter().flat_map(|copy| &copy.inside).find(|part| part.path == *path) {
            Some(part) => Shown { opposite: false, hand: Some(part.hand), mirrors: part.mirrors() },
            // Parts inside an opposite-hand sub-assembly are opposite hands unless picked.
            None => Shown {
                opposite: picked.map_or(path.steps().len() > 1, |choice| choice.opposite),
                hand: None,
                mirrors: None,
            },
        }
    }
}

/// Plans the copies again when anything they depend on changed.
pub(super) fn plan(draft: &mut Draft, session: &mut AssemblySession) -> Option<MirrorPlane> {
    let plane = draft.mirror_plane();
    let request = draft.mirror_request(session).ok();
    let (Some(plane), Some((items, inner))) = (plane, request) else {
        draft.preview = Preview::default();
        return plane;
    };
    let key = (session.doc.revision(), format!("{plane:?} {items:?} {inner:?}"));
    if draft.preview.made_from.as_ref() != Some(&key) {
        let (planned, refused) = match session.doc.mirror_plan(&plane, &items, &inner) {
            Ok(planned) => (planned, None),
            Err(why) => (Vec::new(), Some(super::refusal_words(why))),
        };
        draft.preview = Preview { made_from: Some(key), planned, refused };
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
                MirrorChoice::Automatic | MirrorChoice::Same { .. } => {
                    let at = copy.placement.compose(&back.compose(&world));
                    Box::new(move |p| at.apply(p))
                }
                MirrorChoice::Opposite { .. } => match turned_inside(copy, &table.path(row)) {
                    Some(part) => {
                        let held = table.find(&part.path).map_or(world, |holder| table.world(holder));
                        let at = mirrored_placement(&plane, &held, part.flip.vector(), part.middle);
                        let at = at.compose(&held.inverse().compose(&world));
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

/// What the part at `path`, inside an opposite-hand sub-assembly, turns with when it or a
/// sub-assembly holding it is the same file turned there.
fn turned_inside<'a>(copy: &'a PlannedCopy, path: &OccurrencePath) -> Option<&'a TurnedInside> {
    copy.inside.iter().find(|part| path.starts_with(&part.path))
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

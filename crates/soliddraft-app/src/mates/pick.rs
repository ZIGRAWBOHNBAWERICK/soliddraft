//! What a mate takes from the view: the face, round or straight edge or corner the pointer is
//! on. The nearest thing to the pointer is offered first and what lies under it after, so a
//! hole seen from above, whose wall shows no width, is taken by its edge.

use crate::assembly::AssemblySession;
use crate::document::Document;
use crate::theme;
use crate::viewport::pick::{EDGE_REACH, edge_through, edges_near};
use egui::{Pos2, Rect, Stroke};
use glam::{DVec3, Vec3};
use soliddraft_assembly::{
    Aabb, EndpointSelector, FaceSelector, KernelSource, Light, LitFace, OccurrenceIndex, OccurrencePath, Reference,
};
use soliddraft_model::{DatumPlane, FaceRef};

/// How near the pointer must come to a corner to take it before its edges, in points.
const CORNER_REACH: f32 = 5.0;

/// Something under the pointer, by what the display mesh of its part has. Points are in the
/// part's frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Under {
    Face { row: OccurrenceIndex, face: u32 },
    Edge { row: OccurrenceIndex, line: usize, at: Vec3 },
    Corner { row: OccurrenceIndex, at: Vec3 },
}

/// How a pick shows in the view.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Drawn {
    /// The face of this name in the part's display mesh.
    Face(String),
    /// A line in the part's frame.
    Edge(Vec<[f32; 3]>),
    Corner(Vec3),
    Plane(DatumPlane),
}

/// A picked face, edge, corner or plane.
#[derive(Clone, Debug, PartialEq)]
pub struct MatePick {
    /// The part's occurrence, placed in the root or inside a subassembly.
    pub path: OccurrencePath,
    /// What was picked, by its lasting name.
    pub face: FaceSelector,
    /// What the part calls it.
    pub label: String,
    /// What it is and where it stands, once a mate could take it.
    pub reference: Option<Reference>,
    pub(crate) drawn: Drawn,
}

impl MatePick {
    /// The face `name`, a face reference as JSON, of the part at `path`.
    pub(crate) fn face(path: OccurrencePath, name: &str) -> Option<MatePick> {
        let face = serde_json::from_str::<FaceRef>(name).ok()?;
        let label = face.label.clone();
        let drawn = Drawn::Face(name.to_owned());
        Some(MatePick { path, face: FaceSelector::Picked(face), label, reference: None, drawn })
    }

    /// One of the three planes through the origin of the part at `path`.
    pub(crate) fn plane(path: OccurrencePath, plane: DatumPlane) -> MatePick {
        let label = plane.label().to_owned();
        MatePick { path, face: FaceSelector::Plane(label.clone()), label, reference: None, drawn: Drawn::Plane(plane) }
    }

    pub(crate) fn selector(&self) -> EndpointSelector {
        EndpointSelector { path: self.path.clone(), face: self.face.clone() }
    }

    /// What it is, in the words the user would use.
    pub(crate) fn words(&self) -> &str {
        match (&self.drawn, &self.reference) {
            (Drawn::Plane(_), _) | (_, None) => &self.label,
            (_, Some(r)) => r.kind.words(),
        }
    }
}

/// What the pointer at `pos` is on, the likeliest first. `seen` is what the picture shows there.
pub(crate) fn under(
    s: &AssemblySession,
    seen: Option<soliddraft_assembly::Picked>,
    pos: Pos2,
    rect: Rect,
) -> Vec<Under> {
    let camera = &s.viewport.camera;
    let project = camera.projector(rect);
    let table = s.doc.table();
    let near_pointer = |b: Aabb| {
        let corner = |i: u32| {
            let pick = |bit: u32, lo: f64, hi: f64| if i & bit == 0 { lo } else { hi };
            DVec3::new(pick(1, b.min.x, b.max.x), pick(2, b.min.y, b.max.y), pick(4, b.min.z, b.max.z))
        };
        let mut around = Rect::NOTHING;
        for i in 0..8 {
            // A box that reaches behind the eye may be anywhere on screen.
            let Some(p) = project(corner(i).as_vec3()) else { return true };
            around.extend_with(p);
        }
        around.expand(EDGE_REACH).contains(pos)
    };
    let mut near: Vec<(f32, OccurrenceIndex, usize, Vec3)> = Vec::new();
    for row in (1..table.len() as u32).map(OccurrenceIndex) {
        if !table.flags(row).drawn_part() || !near_pointer(table.bounds(row)) {
            continue;
        }
        let Some(mesh) = &s.doc.store().get(table.definition(row)).mesh else { continue };
        let at = table.world(row);
        let found = edges_near(&mesh.edges, |p| project(at.apply(p.as_dvec3()).as_vec3()), pos);
        near.extend(found.into_iter().map(|(off, line, p)| (off, row, line, p)));
    }
    near.sort_by(|a, b| a.0.total_cmp(&b.0));
    // An edge is seen when no face of its own part, or of the part shown there, is before it.
    let visible = |row: OccurrenceIndex, p: Vec3| {
        let world = table.world(row).apply(p.as_dvec3());
        let Some(at) = project(world.as_vec3()) else { return false };
        let (origin, dir) = camera.ray(at, rect);
        let (origin, dir) = (origin.as_dvec3(), dir.as_dvec3());
        let far = (world - origin).dot(dir) / dir.length_squared();
        ![Some(row), seen.map(|p| p.occurrence)].into_iter().flatten().any(|other| {
            let Some(mesh) = &s.doc.store().get(table.definition(other)).mesh else { return false };
            let back = table.world(other).inverse();
            let met = mesh.ray(back.apply(origin).as_vec3(), back.rotate(dir).as_vec3());
            // The faces an edge bounds lie at its own depth, to the display's rounding.
            met.is_some_and(|(d, _)| f64::from(d) < far * (1.0 - 1e-3))
        })
    };
    let mut out = Vec::new();
    if let Some((_, row, line, at)) = near.into_iter().find(|(_, row, _, p)| visible(*row, *p)) {
        let mesh = s.doc.store().get(table.definition(row)).mesh.as_ref();
        let ends = mesh.and_then(|m| Some([*m.edges[line].first()?, *m.edges[line].last()?]));
        let world = table.world(row);
        let corner = ends.filter(|[a, b]| a != b).into_iter().flatten().map(Vec3::from_array).find(|end| {
            project(world.apply(end.as_dvec3()).as_vec3()).is_some_and(|p| p.distance(pos) <= CORNER_REACH)
        });
        out.extend(corner.map(|at| Under::Corner { row, at }));
        out.push(Under::Edge { row, line, at });
    }
    out.extend(seen.and_then(|p| Some(Under::Face { row: p.occurrence, face: p.face? })));
    out
}

/// `under` by its lasting name, when it has one.
pub(crate) fn named(s: &mut AssemblySession, part: &Document, under: Under) -> Option<MatePick> {
    let (Under::Face { row, .. } | Under::Edge { row, .. } | Under::Corner { row, .. }) = under;
    let definition = s.doc.table().definition(row);
    let path = s.doc.table().path(row);
    let (line, at) = match under {
        Under::Face { face, .. } => {
            let picked = soliddraft_assembly::Picked { occurrence: row, face: Some(face) };
            return MatePick::face(path, &s.doc.selection(&picked).face?);
        }
        Under::Edge { line, at, .. } => (Some(line), at),
        Under::Corner { at, .. } => (None, at),
    };
    let exact = s.doc.exact(definition, &KernelSource::new(part.kernel().clone())).ok()?;
    let exact = exact.lock().ok()?;
    let point = at.as_dvec3();
    let point = soliddraft_kernel_api::Vec3::new(point.x, point.y, point.z);
    let (face, label, drawn) = match line {
        Some(line) => {
            let edge = exact.edge_ref(edge_through(&exact, point)?).ok()?;
            let shown = s.doc.store().get(definition).mesh.as_ref()?.edges.get(line)?.clone();
            let label = edge.label.to_string();
            (FaceSelector::PickedEdge(edge), label, Drawn::Edge(shown))
        }
        None => {
            let corners = exact.live_bodies().into_iter().filter_map(|(_, body)| exact.kernel().topology(body).ok());
            let corners = corners.flat_map(|t| t.vertices.clone());
            let nearest = corners
                .min_by(|a, b| a.position.distance(point).total_cmp(&b.position.distance(point)))
                .map(|v| v.id)?;
            let corner = exact.vertex_ref(nearest).ok()?;
            let label = corner.label.clone();
            (FaceSelector::PickedVertex(corner), label, Drawn::Corner(at))
        }
    };
    Some(MatePick { path, face, label, reference: None, drawn })
}

/// What the pointer is on, for the line under the view.
pub(crate) fn words(s: &AssemblySession, under: Under) -> String {
    let (row, what) = match under {
        Under::Face { row, face } => {
            let mesh = s.doc.store().get(s.doc.table().definition(row)).mesh.as_ref();
            let name = mesh.and_then(|m| serde_json::from_str::<FaceRef>(&m.faces.get(face as usize)?.name).ok());
            (row, name.map(|n| n.label).filter(|l| !l.is_empty()).unwrap_or_else(|| "face".into()))
        }
        Under::Edge { row, .. } => (row, "edge".into()),
        Under::Corner { row, .. } => (row, "corner".into()),
    };
    format!("{} · {what}", s.doc.listed_label(row))
}

/// The faces to light for what is held and what is under the pointer.
pub(crate) fn lights<'a>(
    s: &AssemblySession,
    held: impl Iterator<Item = &'a MatePick>,
    hovered: Option<Under>,
) -> Vec<LitFace> {
    let table = s.doc.table();
    let held = held.filter_map(|pick| {
        let Drawn::Face(name) = &pick.drawn else { return None };
        let row = table.find(&pick.path)?;
        let mesh = s.doc.store().get(table.definition(row)).mesh.as_ref()?;
        let face = mesh.faces.iter().position(|f| f.name == *name)?;
        Some((row, face as u32, Light::Picked))
    });
    let hovered = match hovered {
        Some(Under::Face { row, face }) => Some((row, face, Light::Hovered)),
        _ => None,
    };
    held.chain(hovered).collect()
}

/// Draws the edges, corners and planes that are held or under the pointer.
pub(crate) fn paint<'a>(
    painter: &egui::Painter,
    s: &AssemblySession,
    rect: Rect,
    held: impl Iterator<Item = &'a MatePick>,
    hovered: Option<Under>,
) {
    let painter = painter.with_clip_rect(rect);
    let project = s.viewport.camera.projector(rect);
    let table = s.doc.table();
    let line = |row: OccurrenceIndex, points: &[[f32; 3]], stroke: Stroke| {
        let at = table.world(row);
        let point = |p: &[f32; 3]| project(at.apply(Vec3::from_array(*p).as_dvec3()).as_vec3());
        painter.add(egui::Shape::line(points.iter().filter_map(point).collect(), stroke));
    };
    let corner = |row: OccurrenceIndex, p: Vec3, radius: f32, colour: egui::Color32| {
        if let Some(p) = project(table.world(row).apply(p.as_dvec3()).as_vec3()) {
            painter.circle(p, radius, colour, Stroke::new(1.5, theme::hud_bg()));
        }
    };
    for pick in held {
        let Some(row) = table.find(&pick.path) else { continue };
        match &pick.drawn {
            Drawn::Face(_) => {}
            Drawn::Edge(points) => line(row, points, Stroke::new(3.5, theme::highlight())),
            Drawn::Corner(at) => corner(row, *at, 5.5, theme::highlight()),
            Drawn::Plane(plane) => {
                let (at, plane) = (table.world(row), plane.plane());
                let v = |p: soliddraft_kernel_api::Vec3| DVec3::new(p.x, p.y, p.z);
                let (n, u) = (v(plane.normal), v(plane.x_dir));
                let reach = table.bounds(row).diagonal() * 0.4;
                let (u, w) = (u * reach, n.cross(u) * reach);
                let square = [u + w, u - w, -u - w, -u + w].map(|p| project(at.apply(p).as_vec3()));
                if let [Some(a), Some(b), Some(c), Some(d)] = square {
                    let fill = theme::highlight().gamma_multiply(0.18);
                    let stroke = Stroke::new(1.5, theme::highlight());
                    painter.add(egui::Shape::convex_polygon(vec![a, b, c, d], fill, stroke));
                }
            }
        }
    }
    match hovered {
        Some(Under::Edge { row, line: i, .. }) => {
            let mesh = s.doc.store().get(table.definition(row)).mesh.as_ref();
            if let Some(points) = mesh.and_then(|m| m.edges.get(i)) {
                line(row, points, Stroke::new(3.0, theme::highlight().gamma_multiply(0.8)));
            }
        }
        Some(Under::Corner { row, at }) => corner(row, at, 5.0, theme::highlight().gamma_multiply(0.8)),
        Some(Under::Face { .. }) | None => {}
    }
}

//! What of a component is under the pointer: a corner or an edge within reach, else the face.
//!
//! A pointer that moves asks at every frame, so the triangles and lines of a mesh are kept in
//! a tree of boxes. A large mesh's is made beside the window: on a thread, or in the browser,
//! which has none to spare, a little at every frame.

use super::session::Spot;
use crate::assembly::AssemblySession;
use egui::{Pos2, Rect};
use glam::{DVec3, Vec3};
use soliddraft_assembly::{DisplayMesh, OccurrenceIndex, Picked};
use std::sync::Arc;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::mpsc;

/// How close the pointer must be to an edge and to a corner, in points.
const EDGE_REACH: f32 = 6.0;
const CORNER_REACH: f32 = 8.0;
/// A mesh of more triangles and line pieces than this gets its tree beside the window.
const LARGE: usize = 50_000;
/// How many things the browser puts in boxes at one frame.
#[cfg(target_arch = "wasm32")]
const STEP: usize = 400_000;

/// Boxes around numbered things, halved until few are left in each.
struct Boxes {
    order: Vec<u32>,
    nodes: Vec<Node>,
    /// The box of each thing, and the nodes still to halve, until all are.
    bounds: Vec<(Vec3, Vec3)>,
    open: Vec<u32>,
}

struct Node {
    low: Vec3,
    high: Vec3,
    /// What it holds, in `order`.
    from: u32,
    to: u32,
    /// Its two halves, or 0 for a leaf.
    halves: [u32; 2],
}

const LEAF: u32 = 4;

impl Boxes {
    fn new(bounds: Vec<(Vec3, Vec3)>) -> Self {
        let count = bounds.len() as u32;
        let mut made = Self { order: (0..count).collect(), nodes: Vec::new(), bounds, open: Vec::new() };
        if count > 0 {
            made.add(0, count);
        }
        made
    }

    fn add(&mut self, from: u32, to: u32) -> u32 {
        let around = self.order[from as usize..to as usize].iter().map(|i| self.bounds[*i as usize]);
        let (low, high) = around.reduce(|a, b| (a.0.min(b.0), a.1.max(b.1))).expect("a box holds something");
        let index = self.nodes.len() as u32;
        self.nodes.push(Node { low, high, from, to, halves: [0; 2] });
        if to - from > LEAF {
            self.open.push(index);
        }
        index
    }

    /// Halves boxes until about `work` things were looked at. Whether the tree is made.
    fn grow(&mut self, mut work: usize) -> bool {
        while let Some(index) = self.open.pop() {
            let Node { low, high, from, to, .. } = self.nodes[index as usize];
            let (size, bounds) = (high - low, &self.bounds);
            let axis = (0..3).fold(0, |most, k| if size[k] > size[most] { k } else { most });
            let middle = |i: &u32| bounds[*i as usize].0[axis] + bounds[*i as usize].1[axis];
            let half = (to - from) / 2;
            self.order[from as usize..to as usize]
                .select_nth_unstable_by(half as usize, |a, b| middle(a).total_cmp(&middle(b)));
            self.nodes[index as usize].halves = [self.add(from, from + half), self.add(from + half, to)];
            work = work.saturating_sub((to - from) as usize);
            if work == 0 {
                break;
            }
        }
        if self.open.is_empty() {
            self.bounds = Vec::new();
        }
        self.open.is_empty()
    }

    /// Hands `met` everything in the boxes `enter` lets through, until it says it has enough.
    fn visit(&self, enter: impl Fn(Vec3, Vec3) -> bool, mut met: impl FnMut(u32) -> bool) {
        let mut open: Vec<u32> = if self.nodes.is_empty() { Vec::new() } else { vec![0] };
        while let Some(i) = open.pop() {
            let node = &self.nodes[i as usize];
            if !enter(node.low, node.high) {
                continue;
            }
            if node.halves == [0; 2] {
                if self.order[node.from as usize..node.to as usize].iter().any(|i| met(*i)) {
                    return;
                }
            } else {
                open.extend(node.halves);
            }
        }
    }
}

/// Whether the ray meets the box anywhere ahead of its start.
fn crosses(origin: DVec3, dir: DVec3, low: Vec3, high: Vec3) -> bool {
    let (mut near, mut far) = (0.0_f64, f64::INFINITY);
    for k in 0..3 {
        // A hair wider than the box, for a ray along its side.
        let (low, high) = (f64::from(low[k]) - 1e-6, f64::from(high[k]) + 1e-6);
        if dir[k] == 0.0 {
            if origin[k] < low || origin[k] > high {
                return false;
            }
            continue;
        }
        let (a, b) = ((low - origin[k]) / dir[k], (high - origin[k]) / dir[k]);
        (near, far) = (near.max(a.min(b)), far.min(a.max(b)));
    }
    near <= far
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

/// A mesh's triangles and line pieces in trees.
pub(super) struct Aimer {
    triangles: Boxes,
    /// Each line piece, by its line and its first point.
    pieces: Vec<[u32; 2]>,
    lines: Boxes,
}

fn at(p: [f32; 3]) -> DVec3 {
    Vec3::from_array(p).as_dvec3()
}

fn triangle(mesh: &DisplayMesh, t: u32) -> [DVec3; 3] {
    std::array::from_fn(|k| at(mesh.positions[mesh.indices[t as usize * 3 + k] as usize]))
}

impl Aimer {
    fn new(mesh: &DisplayMesh) -> Self {
        let around = |points: &[[f32; 3]]| {
            let points = points.iter().map(|p| Vec3::from_array(*p));
            points.fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(low, high), p| (low.min(p), high.max(p)))
        };
        let corners = |t: u32| -> [[f32; 3]; 3] {
            std::array::from_fn(|k| mesh.positions[mesh.indices[t as usize * 3 + k] as usize])
        };
        let triangles = Boxes::new((0..mesh.triangle_count() as u32).map(|t| around(&corners(t))).collect());
        let lines = mesh.edges.iter().enumerate();
        let pieces: Vec<_> =
            lines.flat_map(|(line, points)| (1..points.len() as u32).map(move |i| [line as u32, i - 1])).collect();
        let piece = |[line, from]: &[u32; 2]| around(&mesh.edges[*line as usize][*from as usize..*from as usize + 2]);
        let lines = Boxes::new(pieces.iter().map(piece).collect());
        Self { triangles, pieces, lines }
    }

    /// The whole tree at once.
    fn whole(mesh: &DisplayMesh) -> Self {
        let mut aimer = Self::new(mesh);
        aimer.grow(usize::MAX);
        aimer
    }

    /// Makes a part of the tree. Whether all of it is made.
    fn grow(&mut self, work: usize) -> bool {
        self.triangles.grow(work) && self.lines.grow(work)
    }

    /// Whether the mesh covers `from` along `dir`, farther off than `cover`.
    fn covers(&self, mesh: &DisplayMesh, from: DVec3, dir: DVec3, cover: f64) -> bool {
        let mut covered = false;
        self.triangles.visit(
            |low, high| crosses(from, dir, low, high),
            |t| {
                covered = meets(from, dir, triangle(mesh, t)).is_some_and(|t| t > cover);
                covered
            },
        );
        covered
    }
}

/// The trees of the meshes the pointer came near while Measure is open.
#[derive(Default)]
pub(super) struct Aimers(Vec<(Arc<DisplayMesh>, Made)>);

enum Made {
    Ready(Arc<Aimer>),
    /// By a thread.
    #[cfg(not(target_arch = "wasm32"))]
    Making(mpsc::Receiver<Aimer>),
    /// A little at every frame.
    #[cfg(target_arch = "wasm32")]
    Growing(Box<Aimer>),
}

impl Aimers {
    /// Lets go of the trees of meshes that nothing shows any more.
    pub fn prune(&mut self) {
        self.0.retain(|(mesh, _)| Arc::strong_count(mesh) > 1);
    }

    /// The tree of `mesh`: at once for a small one or with `wait`, else once it is made.
    pub fn of(&mut self, mesh: &Arc<DisplayMesh>, ctx: &egui::Context, wait: bool) -> Option<Arc<Aimer>> {
        let known = self.0.iter().position(|(of, _)| Arc::ptr_eq(of, mesh));
        let index = known.unwrap_or_else(|| {
            self.0.push((mesh.clone(), make(mesh, ctx)));
            self.0.len() - 1
        });
        let made = &mut self.0[index].1;
        #[cfg(not(target_arch = "wasm32"))]
        if let Made::Making(answer) = made {
            let arrived = match answer.try_recv() {
                Err(mpsc::TryRecvError::Empty) if !wait => return None,
                Err(mpsc::TryRecvError::Empty) => answer.recv().ok(),
                arrived => arrived.ok(),
            };
            // A maker that failed leaves the work to this thread.
            *made = Made::Ready(Arc::new(arrived.unwrap_or_else(|| Aimer::whole(mesh))));
        }
        #[cfg(target_arch = "wasm32")]
        if let Made::Growing(aimer) = made {
            if !aimer.grow(if wait { usize::MAX } else { STEP }) {
                ctx.request_repaint();
                return None;
            }
            let aimer = std::mem::replace(&mut **aimer, Aimer::new(&DisplayMesh::default()));
            *made = Made::Ready(Arc::new(aimer));
        }
        let Made::Ready(aimer) = made else { return None };
        Some(aimer.clone())
    }
}

fn make(mesh: &Arc<DisplayMesh>, ctx: &egui::Context) -> Made {
    let pieces: usize = mesh.edges.iter().map(Vec::len).sum();
    if mesh.triangle_count() + pieces <= LARGE {
        return Made::Ready(Arc::new(Aimer::whole(mesh)));
    }
    #[cfg(target_arch = "wasm32")]
    {
        ctx.request_repaint();
        Made::Growing(Box::new(Aimer::new(mesh)))
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let (send, answer) = mpsc::channel();
        let (of, ctx) = (mesh.clone(), ctx.clone());
        let work = move || {
            let _ = send.send(Aimer::whole(&of));
            ctx.request_repaint();
        };
        match std::thread::Builder::new().name("aim".into()).spawn(work) {
            Ok(_) => Made::Making(answer),
            Err(_) => Made::Ready(Arc::new(Aimer::whole(mesh))),
        }
    }
}

/// What the pointer is on, in the frame of its part.
pub(super) struct Aimed {
    pub row: OccurrenceIndex,
    pub mesh: Arc<DisplayMesh>,
    pub spot: Spot,
    pub near: DVec3,
}

/// The corners of a box on screen come within reach of `pos`, or it reaches behind the eye and
/// may be anywhere.
fn near(project: impl Fn(DVec3) -> Option<Pos2>, low: DVec3, high: DVec3, pos: Pos2) -> bool {
    let mut around = Rect::NOTHING;
    for i in 0..8_u32 {
        let pick = |bit: u32, k: usize| if i & bit == 0 { low[k] } else { high[k] };
        let Some(p) = project(DVec3::new(pick(1, 0), pick(2, 1), pick(4, 2))) else { return true };
        around.extend_with(p);
    }
    around.expand(CORNER_REACH).contains(pos)
}

/// What is under the pointer: a corner or an edge of any part within reach, else the face of
/// `front`, which the picture shows right there. An outline has nothing of its part on its far
/// side, so the part under the pointer alone does not tell. `tree` gives a mesh its tree; while
/// a large one's is still being made only its faces are known.
pub(super) fn aim(
    s: &AssemblySession,
    front: Option<Picked>,
    mut tree: impl FnMut(&Arc<DisplayMesh>) -> Option<Arc<Aimer>>,
    (pos, rect): (Pos2, Rect),
) -> Option<Aimed> {
    let table = s.doc.table();
    let camera = &s.viewport.camera;
    let (origin, dir) = camera.ray(pos, rect);
    let (origin, dir) = (origin.as_dvec3(), dir.as_dvec3());
    let on_screen = camera.projector(rect);
    let on_screen = |p: DVec3| on_screen(p.as_vec3());
    let mesh_of = |row: OccurrenceIndex| s.doc.store().get(table.definition(row)).mesh.clone();
    // The faces an edge lies on may cover it by less than a point, where they are drawn a little
    // off it.
    let cover = f64::from(camera.mm_per_point(rect.height())) + 1e-3;
    let covers = |row: OccurrenceIndex, mesh: &DisplayMesh, aimer: &Aimer, p: DVec3| {
        let back = table.world(row).inverse();
        let to_eye = if camera.orthographic { -dir } else { (origin - p).normalize_or(-dir) };
        aimer.covers(mesh, back.apply(p), back.rotate(to_eye), cover)
    };
    let shown = front.as_ref().and_then(|front| {
        let mesh = mesh_of(front.occurrence)?;
        let aimer = tree(&mesh)?;
        Some((front.occurrence, mesh, aimer))
    });
    let mut edge: Option<(f32, Aimed)> = None;
    let mut corner: Option<(f32, Aimed)> = None;
    for row in (1..table.len() as u32).map(OccurrenceIndex) {
        let bounds = table.bounds(row);
        if !table.flags(row).drawn_part() || !near(on_screen, bounds.min, bounds.max, pos) {
            continue;
        }
        let Some(mesh) = mesh_of(row) else { continue };
        let Some(aimer) = tree(&mesh) else { continue };
        let world = table.world(row);
        let project = |p: DVec3| on_screen(world.apply(p));
        // Only what neither its own part nor the one the picture shows here hides can be meant.
        let seen = |p: DVec3| {
            let p = world.apply(p);
            let other = shown.as_ref().filter(|(other, ..)| *other != row);
            !covers(row, &mesh, &aimer, p) && !other.is_some_and(|(row, mesh, aimer)| covers(*row, mesh, aimer, p))
        };
        let aimed = |spot: Spot, near: DVec3| Aimed { row, mesh: mesh.clone(), spot, near };
        let within = |low: Vec3, high: Vec3| near(project, low.as_dvec3(), high.as_dvec3(), pos);
        aimer.lines.visit(within, |piece| {
            let [line, first] = aimer.pieces[piece as usize];
            let points = &mesh.edges[line as usize];
            let ends = [points[first as usize], points[first as usize + 1]].map(at);
            let [Some(a), Some(b)] = ends.map(project) else { return false };
            let run = b - a;
            let t = if run.length_sq() > 0.0 { ((pos - a).dot(run) / run.length_sq()).clamp(0.0, 1.0) } else { 0.0 };
            let d = (a + run * t).distance(pos);
            let p = ends[0].lerp(ends[1], f64::from(t));
            if d <= EDGE_REACH && edge.as_ref().is_none_or(|(best, _)| d < *best) && seen(p) {
                edge = Some((d, aimed(Spot::Edge(line), p)));
            }
            // A closed edge starts where its loop happens to begin, which is no corner.
            if at(points[0]).distance(at(points[points.len() - 1])) < 1e-6 {
                return false;
            }
            let last = first as usize + 2 == points.len();
            for (is_end, p, shown, last) in [(first == 0, ends[0], a, false), (last, ends[1], b, true)] {
                let d = shown.distance(pos);
                if is_end && d <= CORNER_REACH && corner.as_ref().is_none_or(|(best, _)| d < *best) && seen(p) {
                    corner = Some((d, aimed(Spot::Corner { edge: line, last, at: [p.x, p.y, p.z].into() }, p)));
                }
            }
            false
        });
    }
    if let Some((_, aimed)) = corner.or(edge) {
        return Some(aimed);
    }
    let front = front?;
    let (row, face, mesh) = (front.occurrence, front.face?, mesh_of(front.occurrence)?);
    let back = table.world(row).inverse();
    let (from, along) = (back.apply(origin), back.rotate(dir));
    let drawn = mesh.faces.get(face as usize)?;
    let hits = (drawn.first..drawn.first + drawn.count).filter_map(|t| meets(from, along, triangle(&mesh, t)));
    let near = from + along * hits.min_by(f64::total_cmp)?;
    Some(Aimed { row, mesh, spot: Spot::Face(face), near })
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

    /// A field of 100 x 100 bumps: the tree says the same as trying every triangle, and looks at
    /// few of them.
    #[test]
    fn a_tree_finds_what_trying_every_triangle_does() {
        let mut mesh = DisplayMesh::default();
        for (i, j) in (0..100).flat_map(|i| (0..100).map(move |j| (i, j))) {
            let (x, y, z) = (i as f32, j as f32, ((i * 7 + j * 13) % 5) as f32);
            let base = mesh.positions.len() as u32;
            mesh.positions.extend([[x, y, z], [x + 1.0, y, 0.0], [x, y + 1.0, 0.0]]);
            mesh.indices.extend([base, base + 1, base + 2]);
        }
        let aimer = Aimer::whole(&mesh);
        // Made a little at a time it is the same tree.
        let mut slow = Aimer::new(&mesh);
        let steps = (0..).take_while(|_| !slow.grow(1000)).count();
        assert!(steps > 10 && slow.triangles.order == aimer.triangles.order, "{steps} steps");
        for k in 0..200 {
            let from = DVec3::new(f64::from(k * 37 % 97) + 0.21, f64::from(k * 53 % 89) + 0.33, -1.0);
            let dir = DVec3::new(f64::from(k % 7) * 0.05, f64::from(k % 5) * -0.05, 1.0).normalize();
            let every = (0..mesh.triangle_count() as u32)
                .any(|t| meets(from, dir, triangle(&mesh, t)).is_some_and(|t| t > 1.5));
            assert_eq!(aimer.covers(&mesh, from, dir, 1.5), every, "{from} {dir}");
        }
        let looked = std::cell::Cell::new(0);
        let (from, dir) = (DVec3::new(50.2, 50.3, 9.0), -DVec3::Z);
        aimer.triangles.visit(
            |low, high| crosses(from, dir, low, high),
            |_| {
                looked.set(looked.get() + 1);
                false
            },
        );
        assert!((1..100).contains(&looked.get()), "{} of 10000", looked.get());
    }
}

//! What of a component is under the pointer: a corner or an edge within reach, else the face.
//!
//! A pointer that moves asks at every frame, so the triangles and lines of a mesh are kept in
//! a tree of boxes. A large mesh's is made beside the window.

use super::session::Spot;
use crate::assembly::AssemblySession;
use egui::{Pos2, Rect};
use glam::{DVec3, Vec3};
use soliddraft_assembly::{DisplayMesh, OccurrenceIndex};
use std::sync::{Arc, mpsc};

/// How close the pointer must be to an edge and to a corner, in points.
const EDGE_REACH: f32 = 6.0;
const CORNER_REACH: f32 = 8.0;
/// A mesh of more triangles and line pieces than this gets its tree beside the window.
const LARGE: usize = 50_000;
/// How many meshes keep their tree.
const KEPT: usize = 8;

/// Boxes around numbered things, halved until few are left in each.
struct Boxes {
    order: Vec<u32>,
    nodes: Vec<Node>,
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
    fn new(count: usize, bounds: impl Fn(u32) -> (Vec3, Vec3)) -> Self {
        let boxes: Vec<_> = (0..count as u32).map(bounds).collect();
        let mut made = Self { order: (0..count as u32).collect(), nodes: Vec::new() };
        if count > 0 {
            made.build(&boxes, 0, count as u32);
        }
        made
    }

    fn build(&mut self, boxes: &[(Vec3, Vec3)], from: u32, to: u32) -> u32 {
        let held = &mut self.order[from as usize..to as usize];
        let around = held.iter().map(|i| boxes[*i as usize]);
        let (low, high) = around.reduce(|a, b| (a.0.min(b.0), a.1.max(b.1))).expect("a box holds something");
        let index = self.nodes.len();
        let mut node = Node { low, high, from, to, halves: [0; 2] };
        let half = (to - from) / 2;
        if to - from > LEAF {
            let size = high - low;
            let axis = if size.x >= size.y && size.x >= size.z {
                0
            } else if size.y >= size.z {
                1
            } else {
                2
            };
            let middle = |i: &u32| boxes[*i as usize].0[axis] + boxes[*i as usize].1[axis];
            held.select_nth_unstable_by(half as usize, |a, b| middle(a).total_cmp(&middle(b)));
        }
        self.nodes.push(Node { low, high, from, to, halves: [0; 2] });
        if to - from > LEAF {
            node.halves = [self.build(boxes, from, from + half), self.build(boxes, from + half, to)];
            self.nodes[index] = node;
        }
        index as u32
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
        let triangles = Boxes::new(mesh.triangle_count(), |t| around(&corners(t)));
        let lines = mesh.edges.iter().enumerate();
        let pieces: Vec<_> =
            lines.flat_map(|(line, points)| (1..points.len() as u32).map(move |i| [line as u32, i - 1])).collect();
        let lines = Boxes::new(pieces.len(), |i| {
            let [line, from] = pieces[i as usize];
            around(&mesh.edges[line as usize][from as usize..from as usize + 2])
        });
        Self { triangles, pieces, lines }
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

/// The trees of the meshes the pointer was on last.
#[derive(Default)]
pub(super) struct Aimers(Vec<(Arc<DisplayMesh>, Made)>);

enum Made {
    Ready(Arc<Aimer>),
    Making(mpsc::Receiver<Aimer>),
}

impl Aimers {
    /// The tree of `mesh`: at once for a small one or with `wait`, else once it is made.
    pub fn of(&mut self, mesh: &Arc<DisplayMesh>, ctx: &egui::Context, wait: bool) -> Option<Arc<Aimer>> {
        let known = self.0.iter().position(|(of, _)| Arc::ptr_eq(of, mesh));
        let index = known.unwrap_or_else(|| {
            if self.0.len() == KEPT {
                self.0.remove(0);
            }
            self.0.push((mesh.clone(), make(mesh, ctx, wait)));
            self.0.len() - 1
        });
        let made = &mut self.0[index].1;
        if let Made::Making(answer) = made {
            let arrived = if wait {
                answer.recv().ok()
            } else {
                match answer.try_recv() {
                    Ok(aimer) => Some(aimer),
                    Err(mpsc::TryRecvError::Empty) => return None,
                    Err(mpsc::TryRecvError::Disconnected) => None,
                }
            };
            // A maker that failed leaves the work to this thread.
            *made = Made::Ready(Arc::new(arrived.unwrap_or_else(|| Aimer::new(mesh))));
        }
        let Made::Ready(aimer) = made else { return None };
        Some(aimer.clone())
    }
}

fn make(mesh: &Arc<DisplayMesh>, ctx: &egui::Context, wait: bool) -> Made {
    let pieces: usize = mesh.edges.iter().map(Vec::len).sum();
    #[cfg(not(target_arch = "wasm32"))]
    if !wait && mesh.triangle_count() + pieces > LARGE {
        let (send, answer) = mpsc::channel();
        let (mesh, ctx) = (mesh.clone(), ctx.clone());
        let work = move || {
            let _ = send.send(Aimer::new(&mesh));
            ctx.request_repaint();
        };
        if std::thread::Builder::new().name("aim".into()).spawn(work).is_ok() {
            return Made::Making(answer);
        }
    }
    let _ = (ctx, wait, pieces, LARGE);
    Made::Ready(Arc::new(Aimer::new(mesh)))
}

/// What is under the pointer: a corner or an edge within reach, else the face, and where.
/// Without the tree of a large mesh, which is still being made, only the face is known.
pub(super) fn aim(
    s: &AssemblySession,
    row: OccurrenceIndex,
    mesh: &DisplayMesh,
    aimer: Option<&Aimer>,
    face: Option<u32>,
    (pos, rect): (Pos2, Rect),
) -> Option<(Spot, DVec3)> {
    let stand = s.doc.table().world(row);
    let camera = &s.viewport.camera;
    let (origin, dir) = camera.ray(pos, rect);
    let (origin, dir) = (origin.as_dvec3(), dir.as_dvec3());
    let back = stand.rotation.inverse();
    let (from, along) = (back * (origin - stand.translation), back * dir);
    let project = camera.projector(rect);
    let project = |p: DVec3| project((stand.rotation * p + stand.translation).as_vec3());
    let near = |low: Vec3, high: Vec3| {
        let mut around = Rect::NOTHING;
        for i in 0..8_u32 {
            let pick = |bit: u32, k: usize| if i & bit == 0 { low[k] } else { high[k] };
            // A box that reaches behind the eye may be anywhere on screen.
            let Some(p) = project(Vec3::new(pick(1, 0), pick(2, 1), pick(4, 2)).as_dvec3()) else { return true };
            around.extend_with(p);
        }
        around.expand(CORNER_REACH).contains(pos)
    };
    let mut edge: Option<(f32, u32, DVec3)> = None;
    let mut corner: Option<(f32, Spot, DVec3)> = None;
    if let Some(aimer) = aimer {
        // Only what the part itself does not hide can be meant. The faces an edge lies on may
        // cover it by less than a point, where they are drawn a little off it.
        let cover = f64::from(camera.mm_per_point(rect.height())) + 1e-3;
        let seen = |p: DVec3| {
            let back = if camera.orthographic { -along } else { (from - p).normalize_or(-along) };
            !aimer.covers(mesh, p, back, cover)
        };
        aimer.lines.visit(near, |piece| {
            let [line, first] = aimer.pieces[piece as usize];
            let points = &mesh.edges[line as usize];
            let ends = [points[first as usize], points[first as usize + 1]].map(at);
            let [Some(a), Some(b)] = ends.map(&project) else { return false };
            let run = b - a;
            let t = if run.length_sq() > 0.0 { ((pos - a).dot(run) / run.length_sq()).clamp(0.0, 1.0) } else { 0.0 };
            let d = (a + run * t).distance(pos);
            let p = ends[0].lerp(ends[1], f64::from(t));
            if d <= EDGE_REACH && edge.is_none_or(|(best, ..)| d < best) && seen(p) {
                edge = Some((d, line, p));
            }
            // A closed edge starts where its loop happens to begin, which is no corner.
            if at(points[0]).distance(at(points[points.len() - 1])) < 1e-6 {
                return false;
            }
            let last = first as usize + 2 == points.len();
            for (is_end, p, shown, last) in [(first == 0, ends[0], a, false), (last, ends[1], b, true)] {
                let d = shown.distance(pos);
                if is_end && d <= CORNER_REACH && corner.is_none_or(|(best, ..)| d < best) && seen(p) {
                    corner = Some((d, Spot::Corner { edge: line, last, at: [p.x, p.y, p.z].into() }, p));
                }
            }
            false
        });
    }
    if let Some((_, spot, p)) = corner {
        return Some((spot, p));
    }
    if let Some((_, line, p)) = edge {
        return Some((Spot::Edge(line), p));
    }
    let face = face?;
    let drawn = mesh.faces.get(face as usize)?;
    let hits = (drawn.first..drawn.first + drawn.count).filter_map(|t| meets(from, along, triangle(mesh, t)));
    Some((Spot::Face(face), from + along * hits.min_by(f64::total_cmp)?))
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
        let aimer = Aimer::new(&mesh);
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

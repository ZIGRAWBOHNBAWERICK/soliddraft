//! Which of a hole's positions lie off the face the holes start on.

use std::collections::HashMap;

use soliddraft_kernel_api::{BodyId, EdgeId, SurfaceKind, Topology, VertexId};
use soliddraft_sketch::P2;

use crate::document::Document;
use crate::reference::FaceRef;

/// How finely, in millimetres, a face's curved edges are followed.
const CHORD: f64 = 0.01;
/// How near a face's edge a position still counts as on the face, in millimetres.
const ON_EDGE: f64 = 0.02;

/// A closed boundary of a face, as points in the face's plane.
type Loop = Vec<P2>;

impl Document {
    /// The positions, by index into `points`, that do not start on the face `face`: beyond its
    /// outline, or inside an opening that the hole, `reach` millimetres across at its widest,
    /// does not touch. A position may also lie on another face of the body in the same plane,
    /// since the hole is drilled from that plane. `points` are in the plane's own coordinates,
    /// as a hole's positions are. Empty when the face is not a plane of the body, which the
    /// build of the hole says itself.
    pub fn hole_positions_off_face(&self, face: &FaceRef, points: &[P2], reach: f64) -> Vec<usize> {
        let Some(faces) = self.body().and_then(|body| self.start_plane_faces(face, body)) else {
            return Vec::new();
        };
        points
            .iter()
            .enumerate()
            .filter(|&(_, &p)| !faces.iter().any(|loops| starts_on(loops, p, reach)))
            .map(|(i, _)| i)
            .collect()
    }

    /// The boundaries of every face of `body` that lies in the plane of `face` and faces the
    /// same way.
    fn start_plane_faces(&self, face: &FaceRef, body: BodyId) -> Option<Vec<Vec<Loop>>> {
        let id = *self.resolve_face_pieces(face, body).ok()?.first()?;
        let topology = self.view_of(body).ok()?;
        let start = topology.face(id)?;
        let normal = start.normal?;
        // The frame the hole is built in.
        let plane = crate::plane_on_face(normal, start.centroid);
        let (x, y) = (plane.x_dir, plane.y_dir());
        let height = plane.origin.dot(normal);
        let found = topology
            .faces
            .iter()
            .filter(|f| {
                f.surface == SurfaceKind::Plane
                    && f.normal.is_some_and(|n| n.dot(normal) > 1.0 - 1e-9)
                    && (f.centroid.dot(normal) - height).abs() < 1e-6
            })
            .map(|f| {
                let flat =
                    |p: soliddraft_kernel_api::Vec3| P2::new((p - plane.origin).dot(x), (p - plane.origin).dot(y));
                self.boundaries(body, &topology, &f.edges)
                    .into_iter()
                    .map(|ring| ring.into_iter().map(flat).collect())
                    .collect()
            })
            .collect();
        Some(found)
    }

    /// The closed boundaries `edges` make, each as a run of points.
    fn boundaries(&self, body: BodyId, topology: &Topology, edges: &[EdgeId]) -> Vec<Vec<soliddraft_kernel_api::Vec3>> {
        let mut rings = Vec::new();
        // The open edges, by the vertex they start and end on.
        let mut open: Vec<([VertexId; 2], Vec<soliddraft_kernel_api::Vec3>)> = Vec::new();
        for edge in edges.iter().filter_map(|id| topology.edges.iter().find(|e| e.id == *id)) {
            let Ok(curve) = self.kernel().edge_curve(body, edge.id) else { continue };
            let run = curve.sample(CHORD);
            match edge.vertices[..] {
                [a, b] if a != b => open.push(([a, b], run)),
                _ => rings.push(run),
            }
        }
        let mut at: HashMap<VertexId, Vec<usize>> = HashMap::new();
        for (i, (ends, _)) in open.iter().enumerate() {
            for end in ends {
                at.entry(*end).or_default().push(i);
            }
        }
        let mut used = vec![false; open.len()];
        for first in 0..open.len() {
            if used[first] {
                continue;
            }
            used[first] = true;
            let ([start, mut end], ref run) = open[first];
            let mut ring = run.clone();
            // The sampled curve may run from either vertex, so each next run is joined by
            // whichever of its ends is nearer.
            while end != start {
                let Some(&next) = at.get(&end).and_then(|near| near.iter().find(|&&i| !used[i])) else { break };
                used[next] = true;
                let ([a, b], ref run) = open[next];
                let last = *ring.last().expect("a sampled curve has points");
                let forward =
                    run.first().is_some_and(|p| run.last().is_some_and(|q| p.distance(last) <= q.distance(last)));
                if forward {
                    ring.extend(run.iter().skip(1));
                } else {
                    ring.extend(run.iter().rev().skip(1));
                }
                end = if a == end { b } else { a };
            }
            rings.push(ring);
        }
        rings
    }
}

/// Whether a hole `reach` across at `p` starts on the face bounded by `loops`.
fn starts_on(loops: &[Loop], p: P2, reach: f64) -> bool {
    // Inside an odd number of the boundaries is inside the material.
    let crossings = loops.iter().filter(|ring| contains(ring, p)).count();
    let nearest = loops.iter().map(|ring| distance(ring, p)).fold(f64::INFINITY, f64::min);
    if crossings % 2 == 1 || nearest <= ON_EDGE {
        return true;
    }
    // Inside the outline but in an opening: a hole wider than the gap to the opening's rim
    // still cuts it.
    let outline = loops.iter().max_by(|a, b| area(a).total_cmp(&area(b)));
    outline.is_some_and(|ring| contains(ring, p)) && nearest < reach / 2.0
}

fn segments(ring: &Loop) -> impl Iterator<Item = (P2, P2)> + '_ {
    (0..ring.len()).map(|i| (ring[i], ring[(i + 1) % ring.len()]))
}

fn contains(ring: &Loop, p: P2) -> bool {
    segments(ring).fold(false, |inside, (a, b)| {
        let crosses = (a.v > p.v) != (b.v > p.v) && p.u < a.u + (p.v - a.v) / (b.v - a.v) * (b.u - a.u);
        inside != crosses
    })
}

fn distance(ring: &Loop, p: P2) -> f64 {
    segments(ring)
        .map(|(a, b)| {
            let (du, dv) = (b.u - a.u, b.v - a.v);
            let length = du * du + dv * dv;
            let t = if length > 0.0 { (((p.u - a.u) * du + (p.v - a.v) * dv) / length).clamp(0.0, 1.0) } else { 0.0 };
            (p.u - a.u - du * t).hypot(p.v - a.v - dv * t)
        })
        .fold(f64::INFINITY, f64::min)
}

/// The area a boundary encloses.
fn area(ring: &Loop) -> f64 {
    segments(ring).map(|(a, b)| a.u * b.v - b.u * a.v).sum::<f64>().abs() / 2.0
}

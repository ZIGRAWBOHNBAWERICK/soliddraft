//! Which of a hole's positions lie off the face the holes start on.

use soliddraft_kernel_api::{BodyId, EdgeId, SurfaceKind, Vec3};
use soliddraft_sketch::P2;

use crate::document::Document;
use crate::reference::FaceRef;

/// How finely, in millimetres, a face's curved edges are followed.
const CHORD: f64 = 0.01;
/// How near a face's edge a position still counts as on the face, in millimetres.
const ON_EDGE: f64 = 0.02;
/// How near two ends of edges are one corner, in millimetres.
const SAME: f64 = 1e-6;

/// A closed boundary of a face: its straight pieces in the face's plane, in no set order.
struct Boundary {
    pieces: Vec<(P2, P2)>,
}

impl Document {
    /// The positions, by index into `points`, that do not start on the face `face`: beyond its
    /// outline, or inside an opening that the hole, `reach` millimetres across at its widest,
    /// does not touch. A position may also lie on another face of the same body in the same
    /// plane, since the hole is drilled from that plane. `points` are in the plane's own
    /// coordinates, as a hole's positions are. Empty when no one body has the face as a plane,
    /// which the build of the hole says itself.
    pub fn hole_positions_off_face(&self, face: &FaceRef, points: &[P2], reach: f64) -> Vec<usize> {
        // The body the hole is drilled in is the one that has its face.
        let mut found = self
            .live_bodies()
            .into_iter()
            .filter_map(|(_, body)| Some((body, self.resolve_face_pieces(face, body).ok()?)))
            .filter_map(|(body, pieces)| self.start_plane_faces(body, *pieces.first()?));
        let (Some(faces), None) = (found.next(), found.next()) else { return Vec::new() };
        points
            .iter()
            .enumerate()
            .filter(|&(_, &p)| !faces.iter().any(|boundaries| starts_on(boundaries, p, reach)))
            .map(|(i, _)| i)
            .collect()
    }

    /// The boundaries of every face of `body` that lies in the plane of `face` and faces the
    /// same way.
    fn start_plane_faces(&self, body: BodyId, face: soliddraft_kernel_api::FaceId) -> Option<Vec<Vec<Boundary>>> {
        let topology = self.view_of(body).ok()?;
        let start = topology.face(face)?;
        let normal = start.normal?;
        // The frame the hole is built in.
        let plane = crate::plane_on_face(normal, start.centroid);
        let (x, y) = (plane.x_dir, plane.y_dir());
        let height = plane.origin.dot(normal);
        let flat = |p: Vec3| P2::new((p - plane.origin).dot(x), (p - plane.origin).dot(y));
        topology
            .faces
            .iter()
            .filter(|f| {
                f.surface == SurfaceKind::Plane
                    && f.normal.is_some_and(|n| n.dot(normal) > 1.0 - 1e-9)
                    && (f.centroid.dot(normal) - height).abs() < 1e-6
            })
            .map(|f| self.boundaries(body, &f.edges, flat))
            .collect()
    }

    /// The closed boundaries that `edges` make: the edges that share ends, together.
    fn boundaries(&self, body: BodyId, edges: &[EdgeId], flat: impl Fn(Vec3) -> P2) -> Option<Vec<Boundary>> {
        let mut corners: Vec<P2> = Vec::new();
        let mut corner = |p: P2| match corners.iter().position(|c| (c.u - p.u).hypot(c.v - p.v) <= SAME) {
            Some(i) => (i, corners[i]),
            None => {
                corners.push(p);
                (corners.len() - 1, p)
            }
        };
        // Each boundary found so far, with the corners on it.
        let mut found: Vec<(Vec<usize>, Boundary)> = Vec::new();
        for &edge in edges {
            let curve = self.kernel().edge_curve(body, edge).ok()?;
            let mut run: Vec<P2> = curve.sample(CHORD).into_iter().map(&flat).collect();
            let last = run.len().checked_sub(1)?;
            let ((a, at_a), (b, at_b)) = (corner(run[0]), corner(run[last]));
            (run[0], run[last]) = (at_a, at_b);
            let mut joined = (vec![a, b], Boundary { pieces: run.windows(2).map(|w| (w[0], w[1])).collect() });
            let mut i = 0;
            while i < found.len() {
                if found[i].0.iter().any(|c| joined.0.contains(c)) {
                    let (ends, boundary) = found.swap_remove(i);
                    joined.0.extend(ends);
                    joined.1.pieces.extend(boundary.pieces);
                } else {
                    i += 1;
                }
            }
            found.push(joined);
        }
        Some(found.into_iter().map(|(_, boundary)| boundary).collect())
    }
}

/// Whether a hole `reach` across at `p` starts on the face bounded by `boundaries`.
fn starts_on(boundaries: &[Boundary], p: P2, reach: f64) -> bool {
    // Inside an odd number of the boundaries is inside the material.
    let crossings = boundaries.iter().filter(|b| b.contains(p)).count();
    let nearest = boundaries.iter().map(|b| b.distance(p)).fold(f64::INFINITY, f64::min);
    if crossings % 2 == 1 || nearest <= ON_EDGE {
        return true;
    }
    // Inside the outline but in an opening: a hole wider than the gap to the opening's rim
    // still cuts it.
    let outline = boundaries.iter().max_by(|a, b| a.extent().total_cmp(&b.extent()));
    outline.is_some_and(|b| b.contains(p)) && nearest < reach / 2.0
}

impl Boundary {
    fn contains(&self, p: P2) -> bool {
        self.pieces.iter().fold(false, |inside, &(a, b)| {
            let crosses = (a.v > p.v) != (b.v > p.v) && p.u < a.u + (p.v - a.v) / (b.v - a.v) * (b.u - a.u);
            inside != crosses
        })
    }

    fn distance(&self, p: P2) -> f64 {
        self.pieces
            .iter()
            .map(|&(a, b)| {
                let (du, dv) = (b.u - a.u, b.v - a.v);
                let length = du * du + dv * dv;
                let t =
                    if length > 0.0 { (((p.u - a.u) * du + (p.v - a.v) * dv) / length).clamp(0.0, 1.0) } else { 0.0 };
                (p.u - a.u - du * t).hypot(p.v - a.v - dv * t)
            })
            .fold(f64::INFINITY, f64::min)
    }

    /// The area of the box around it: the outline's is the largest.
    fn extent(&self) -> f64 {
        let (mut low, mut high) =
            (P2::new(f64::INFINITY, f64::INFINITY), P2::new(f64::NEG_INFINITY, f64::NEG_INFINITY));
        for &(p, _) in &self.pieces {
            (low.u, low.v) = (low.u.min(p.u), low.v.min(p.v));
            (high.u, high.v) = (high.u.max(p.u), high.v.max(p.v));
        }
        (high.u - low.u) * (high.v - low.v)
    }
}

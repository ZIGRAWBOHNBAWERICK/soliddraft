//! Distances and angles between two faces or edges of an approximate body.
//!
//! The answers cover what the exact queries cover: straight edges, and flat faces that are
//! parallel. They come from the body's own faces and vertices, so they carry its tolerance
//! and are estimates.

use super::*;

/// Two directions closer than this, in radians, are parallel; as near to a right angle,
/// perpendicular. A rounded file states a direction far more closely.
const PARALLEL: f64 = 1e-7;

fn refuse(code: &'static str, detail: String) -> KernelError {
    crate::query_error("measure_pair", Refusal::new(code, detail))
}

type Triangle = [Vec3; 3];

/// What a pair is measured from: a body's faces and edges, each flat face's plane as a point
/// and its outward normal, and its display's triangles.
struct Pairs<'a> {
    body: BodyId,
    topology: &'a Topology,
    plane: &'a dyn Fn(FaceId) -> Option<(Vec3, Vec3)>,
    triangles: &'a dyn Fn(FaceId) -> Vec<Triangle>,
}

/// The two ends of a straight edge.
fn ends(topology: &Topology, body: BodyId, edge: EdgeId) -> KernelResult<[Vec3; 2]> {
    let info = topology.edge(edge).ok_or(KernelError::UnknownEdge { body, edge })?;
    let at = |id: &VertexId| topology.vertices.iter().find(|v| v.id == *id).map(|v| v.position);
    match (&info.curve, &info.vertices[..]) {
        (CurveKind::Line, [a, b]) => Some([at(a), at(b)]),
        _ => None,
    }
    .and_then(|[a, b]| Some([a?, b?]))
    .ok_or_else(|| refuse("measure.unsupported-curve", format!("{edge} is not a finite straight edge")))
}

impl Approximate {
    /// The middle of a straight edge.
    pub(crate) fn edge_midpoint(&self, body: BodyId, edge: EdgeId) -> KernelResult<PointProof> {
        let topology = self.topology()?;
        let [a, b] = ends(&topology, body, edge)?;
        let middle = (a + b) * 0.5;
        Ok(PointProof { coordinates: [middle.x, middle.y, middle.z].map(estimate) })
    }

    pub(crate) fn measure_pair(
        &self,
        body: BodyId,
        a: PairEndpoint,
        b: PairEndpoint,
        quantity: PairQuantity,
    ) -> KernelResult<Measurement> {
        let topology = self.topology()?;
        let reading = self.reading()?;
        let sample = self.sample(&catallax_mesh::MeshOptions::default())?;
        let key = |face: FaceId| self.faces.iter().find_map(|(key, id)| (*id == face).then_some(key.as_str()));
        let triangles = |face: FaceId| -> Vec<Triangle> {
            let key = key(face);
            let ranges = sample.faces.iter().filter(|f| Some(f.face.as_str()) == key);
            let corners = ranges.flat_map(|f| sample.triangles[f.triangles.clone()].iter());
            corners.map(|t| t.vertices.map(|v| Vec3::from(sample.positions[v]))).collect()
        };
        Pairs { body, topology: &topology, plane: &|face| reading.plane(key(face)?), triangles: &triangles }
            .measure(a, b, quantity)
    }
}

/// Measures a pair of an exact body read from a file. The file states directions to its last
/// digit, so faces and edges that are parallel in it need not be so exactly.
pub(crate) fn measure_import_pair(
    kernel: &dyn Kernel,
    body: BodyId,
    a: PairEndpoint,
    b: PairEndpoint,
    quantity: PairQuantity,
) -> KernelResult<Measurement> {
    let topology = kernel.topology(body)?;
    let carriers = kernel.face_carriers(body)?;
    let mesh = kernel.tessellate(body, &TessellationParams::default())?;
    let plane = |face: FaceId| {
        let carrier = carriers.iter().find(|carrier| carrier.id == face)?;
        Some((carrier.on_plane?, carrier.normal?))
    };
    let triangles = |face: FaceId| -> Vec<Triangle> {
        let corners = mesh.indices.as_chunks::<3>().0.iter().zip(&mesh.triangle_faces);
        let own = corners.filter(|(_, owner)| **owner == face);
        own.map(|(corners, _)| corners.map(|v| Vec3::from(mesh.positions[v as usize].map(f64::from)))).collect()
    };
    Pairs { body, topology: &topology, plane: &plane, triangles: &triangles }.measure(a, b, quantity)
}

impl Pairs<'_> {
    fn measure(&self, a: PairEndpoint, b: PairEndpoint, quantity: PairQuantity) -> KernelResult<Measurement> {
        use PairEndpoint::{Edge, EdgeMidpoint, Face};
        let ends = |edge: EdgeId| ends(self.topology, self.body, edge);
        let value = match (quantity, a, b) {
            (PairQuantity::MinimumDistance, Face(a), Face(b)) => self.face_gap(a, b)?,
            (PairQuantity::MinimumDistance, Edge(a), Edge(b)) => segment_gap(ends(a)?, ends(b)?),
            (PairQuantity::PointDistance, EdgeMidpoint(a), EdgeMidpoint(b)) => {
                let middle = |[p, q]: [Vec3; 2]| (p + q) * 0.5;
                middle(ends(a)?).distance(middle(ends(b)?))
            }
            (PairQuantity::DirectionAngle, Edge(first), Edge(second)) => {
                let along = |[p, q]: [Vec3; 2]| (q - p).normalized();
                let (Some(u), Some(v)) = (along(ends(first)?), along(ends(second)?)) else {
                    return Err(refuse("measure.degenerate-edge", "an edge has zero length".into()));
                };
                if u.cross(v).length() < PARALLEL {
                    0.0
                } else if u.dot(v).abs() < PARALLEL {
                    90.0
                } else {
                    return Err(refuse(
                        "measure.angle-domain",
                        format!("edges {first} and {second} are neither parallel nor perpendicular"),
                    ));
                }
            }
            _ => {
                return Err(KernelError::Unsupported(format!(
                    "measure.unsupported-pair: {} is not supported between {a:?} and {b:?}",
                    quantity.name()
                )));
            }
        };
        Ok(estimate(value))
    }

    /// The smallest distance between two parallel flat faces.
    fn face_gap(&self, a: FaceId, b: FaceId) -> KernelResult<f64> {
        let plane = |face: FaceId| {
            self.topology.face(face).ok_or(KernelError::UnknownFace { body: self.body, face })?;
            (self.plane)(face).ok_or_else(|| refuse("measure.nonplanar-face", format!("face {face} is not planar")))
        };
        let ((p, n), (q, m)) = (plane(a)?, plane(b)?);
        if n.cross(m).length() > PARALLEL {
            return Err(refuse("measure.nonparallel-faces", format!("faces {a} and {b} are not parallel")));
        }
        // No two points of the faces are nearer than their planes. Where the faces look at
        // each other the display's triangles reach that distance.
        let planes = (q - p).dot(n).abs();
        // The display's points are held to the chord, and an exact body's to 32 bits.
        let far = [p, q].map(|v| v.length()).into_iter().fold(0.0, f64::max);
        let reached = catallax_mesh::MeshOptions::default().chord_tolerance.to_f64_nearest() * 1e-3
            + far * f64::from(f32::EPSILON);
        let nearest = nearest(&(self.triangles)(a), &(self.triangles)(b), planes + reached);
        Ok(if nearest <= planes + reached { planes } else { nearest })
    }
}

/// The smallest distance between two sets of triangles, or the first found within `enough`.
fn nearest(a: &[Triangle], b: &[Triangle], enough: f64) -> f64 {
    let each = |a: Vec3, b: Vec3, pick: fn(f64, f64) -> f64| Vec3::new(pick(a.x, b.x), pick(a.y, b.y), pick(a.z, b.z));
    let low = |t: &Triangle| each(each(t[0], t[1], f64::min), t[2], f64::min);
    let high = |t: &Triangle| each(each(t[0], t[1], f64::max), t[2], f64::max);
    let boxes: Vec<_> = b.iter().map(|t| (low(t), high(t))).collect();
    let mut best = f64::INFINITY;
    for s in a {
        let (s_low, s_high) = (low(s), high(s));
        for (t, (t_low, t_high)) in b.iter().zip(&boxes) {
            let apart = each(each(*t_low - s_high, s_low - *t_high, f64::max), Vec3::ZERO, f64::max);
            if apart.length() >= best {
                continue;
            }
            best = best.min(triangle_gap(s, t));
            if best <= enough {
                return best;
            }
        }
    }
    best
}

/// The distance between two triangles that do not cross: it is reached at a corner of one
/// or between two sides.
fn triangle_gap(a: &Triangle, b: &Triangle) -> f64 {
    let sides = |t: &Triangle| [[t[0], t[1]], [t[1], t[2]], [t[2], t[0]]];
    let mut best = f64::INFINITY;
    for s in sides(a) {
        for t in sides(b) {
            best = best.min(segment_gap(s, t));
        }
    }
    for (corners, face) in [(a, b), (b, a)] {
        let normal = (face[1] - face[0]).cross(face[2] - face[0]);
        let Some(normal) = normal.normalized() else { continue };
        for corner in corners {
            let inside = sides(face).iter().all(|[p, q]| (*q - *p).cross(*corner - *p).dot(normal) >= 0.0);
            if inside {
                best = best.min((*corner - face[0]).dot(normal).abs());
            }
        }
    }
    best
}

/// The distance between two segments (Ericson, Real-Time Collision Detection, 5.1.9).
fn segment_gap([p1, q1]: [Vec3; 2], [p2, q2]: [Vec3; 2]) -> f64 {
    let (d1, d2, r) = (q1 - p1, q2 - p2, p1 - p2);
    let (a, e, f) = (d1.dot(d1), d2.dot(d2), d2.dot(r));
    let (b, c) = (d1.dot(d2), d1.dot(r));
    let clamp = |x: f64| x.clamp(0.0, 1.0);
    let ratio = |x: f64, y: f64| if y > 0.0 { x / y } else { 0.0 };
    let denominator = a * e - b * b;
    let mut s = if denominator > 1e-14 * a * e { clamp((b * f - c * e) / denominator) } else { 0.0 };
    let t = clamp(ratio(b * s + f, e));
    s = clamp(ratio(b * t - c, a));
    // One more pass settles the pair when a clamp moved it.
    let t = clamp(ratio(b * s + f, e));
    (p1 + d1 * s).distance(p2 + d2 * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segments_and_triangles_measure_their_gap() {
        let v = Vec3::new;
        assert_eq!(segment_gap([v(0., 0., 0.), v(4., 0., 0.)], [v(2., 3., -1.), v(2., 3., 5.)]), 3.0);
        assert_eq!(segment_gap([v(0., 0., 0.), v(1., 0., 0.)], [v(4., 4., 0.), v(9., 4., 0.)]), 5.0);
        let low = [v(0., 0., 0.), v(4., 0., 0.), v(0., 4., 0.)];
        let over = low.map(|p| p + v(0.5, 0.5, 2.0));
        assert_eq!(triangle_gap(&low, &over), 2.0);
        let beside = low.map(|p| p + v(7.0, 0.0, 4.0));
        assert_eq!(nearest(&[low], &[beside], 0.0), 5.0);
    }
}

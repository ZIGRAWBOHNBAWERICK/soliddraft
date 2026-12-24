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

impl Approximate {
    /// The two ends of a straight edge.
    fn ends(&self, topology: &Topology, body: BodyId, edge: EdgeId) -> KernelResult<[Vec3; 2]> {
        let info = topology.edge(edge).ok_or(KernelError::UnknownEdge { body, edge })?;
        let at = |id: &VertexId| topology.vertices.iter().find(|v| v.id == *id).map(|v| v.position);
        match (&info.curve, &info.vertices[..]) {
            (CurveKind::Line, [a, b]) => Some([at(a), at(b)]),
            _ => None,
        }
        .and_then(|[a, b]| Some([a?, b?]))
        .ok_or_else(|| refuse("measure.unsupported-curve", format!("{edge} is not a finite straight edge")))
    }

    /// The middle of a straight edge.
    pub(crate) fn edge_midpoint(&self, body: BodyId, edge: EdgeId) -> KernelResult<PointProof> {
        let [a, b] = self.ends(&self.topology()?, body, edge)?;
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
        use PairEndpoint::{Edge, EdgeMidpoint, Face};
        let topology = self.topology()?;
        let value = match (quantity, a, b) {
            (PairQuantity::MinimumDistance, Face(a), Face(b)) => self.face_gap(body, a, b)?,
            (PairQuantity::MinimumDistance, Edge(a), Edge(b)) => {
                segment_gap(self.ends(&topology, body, a)?, self.ends(&topology, body, b)?)
            }
            (PairQuantity::PointDistance, EdgeMidpoint(a), EdgeMidpoint(b)) => {
                let middle = |[p, q]: [Vec3; 2]| (p + q) * 0.5;
                middle(self.ends(&topology, body, a)?).distance(middle(self.ends(&topology, body, b)?))
            }
            (PairQuantity::DirectionAngle, Edge(first), Edge(second)) => {
                let along = |[p, q]: [Vec3; 2]| (q - p).normalized();
                let ends = [self.ends(&topology, body, first)?, self.ends(&topology, body, second)?];
                let (Some(u), Some(v)) = (along(ends[0]), along(ends[1])) else {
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
    fn face_gap(&self, body: BodyId, a: FaceId, b: FaceId) -> KernelResult<f64> {
        let key = |face: FaceId| {
            self.faces
                .iter()
                .find_map(|(key, id)| (*id == face).then_some(key.as_str()))
                .ok_or(KernelError::UnknownFace { body, face })
        };
        let (first, second) = (key(a)?, key(b)?);
        let reading = self.reading()?;
        let plane = |key: &str, face: FaceId| {
            reading.plane(key).ok_or_else(|| refuse("measure.nonplanar-face", format!("face {face} is not planar")))
        };
        let ((p, n), (q, m)) = (plane(first, a)?, plane(second, b)?);
        if n.cross(m).length() > PARALLEL {
            return Err(refuse("measure.nonparallel-faces", format!("faces {a} and {b} are not parallel")));
        }
        // No two points of the faces are nearer than their planes. Where the faces look at
        // each other the display's triangles reach that distance.
        let planes = (q - p).dot(n).abs();
        let sample = self.sample(&catallax_mesh::MeshOptions::default())?;
        let triangles = |key: &str| -> Vec<Triangle> {
            sample
                .faces
                .iter()
                .filter(|f| f.face == key)
                .flat_map(|f| sample.triangles[f.triangles.clone()].iter())
                .map(|t| t.vertices.map(|v| Vec3::from(sample.positions[v])))
                .collect()
        };
        let reached = catallax_mesh::MeshOptions::default().chord_tolerance.to_f64_nearest() * 1e-3;
        let nearest = nearest(&triangles(first), &triangles(second), planes + reached);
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

//! What a refused fillet or chamfer would run into, where the kernel names nothing.
//!
//! A rolling ball of radius `r` touches each of an edge's faces along a line `r tan(φ/2)`
//! from the edge, `φ` being the angle between the two faces' outward normals; a chamfer
//! meets each face its setback from the edge. Any other boundary of a flat face within that
//! distance, apart from the edges that meet this one at its ends, lies across that line.

use soliddraft_kernel_api::{
    BodyId, EdgeId, EdgeInfo, FaceInfo, FilletStyle, KernelError, SurfaceKind, Topology, Vec3,
};

use crate::document::{Document, RUNS_INTO};
use crate::feature::BlendFeature;

/// How finely, in millimetres, edges are followed to measure between them: finely enough
/// that a limit rounded to a thousandth is the true one.
const CHORD: f64 = 0.0001;

/// Refusals that say what they mean, and so take no other reason.
const OWN_REASONS: [&str; 8] = [
    "fillet.unsupported-end",
    "fillet.setback-too",
    "fillet.unsupported-corner",
    "fillet.unsupported-topology",
    "recipe.ambiguous-reference",
    "numbers.operation-budget",
    "radius limit ",
    "distances stay below ",
];

impl Document {
    /// `message`, the refusal of the fillet or chamfer `b` of `edges` on `body`, with what
    /// the blend would run into and the size it would have to stay under, where the faces
    /// show one. Left as it is otherwise.
    pub(crate) fn with_what_blocks(
        &self,
        message: String,
        error: &KernelError,
        body: BodyId,
        edges: &[EdgeId],
        b: &BlendFeature,
        chamfer: bool,
    ) -> String {
        let own = OWN_REASONS.iter().any(|reason| message.contains(reason))
            || message.contains(soliddraft_kernel_api::AFTER_APPROXIMATE_BODY);
        if matches!(error, KernelError::FilletReaches { .. }) || own {
            return message;
        }
        let size = match b.fillet_style {
            _ if chamfer => b.size.max(b.other_distance.unwrap_or(0.0)),
            FilletStyle::Circular => b.size,
            FilletStyle::Variable { end_radius, .. } => b.size.max(end_radius),
            _ => return message,
        };
        let Ok(topology) = self.view_of(body) else { return message };
        let Some((limit, faces)) = self.first_blocked(&topology, body, edges, chamfer) else { return message };
        if limit >= size {
            return message;
        }
        let mut names: Vec<String> = Vec::new();
        for label in faces.iter().filter_map(|face| self.face_label(*face)) {
            if !names.contains(&label.text) {
                names.push(label.text);
            }
        }
        if names.is_empty() {
            return message;
        }
        let limit = (limit * 1000.0).round() / 1000.0;
        format!("{message}; radius limit {limit} mm{RUNS_INTO}{}", names.join(" and "))
    }

    /// The smallest size at which a blend of `edges` reaches another boundary of one of its
    /// flat faces, with the faces beyond the boundaries reached there.
    fn first_blocked(
        &self,
        topology: &Topology,
        body: BodyId,
        edges: &[EdgeId],
        chamfer: bool,
    ) -> Option<(f64, Vec<soliddraft_kernel_api::FaceId>)> {
        let edge = |id: EdgeId| topology.edges.iter().find(|e| e.id == id);
        let run = |id: EdgeId| self.kernel().edge_curve(body, id).ok().map(|curve| curve.sample(CHORD));
        // How far from the edge the blend meets its faces, for each millimetre of size.
        let setback = |e: &EdgeInfo| -> Option<f64> {
            if chamfer {
                return Some(1.0);
            }
            let [a, b] = e.faces[..] else { return None };
            let (a, b) = (topology.face(a)?.normal?, topology.face(b)?.normal?);
            let angle = a.dot(b).clamp(-1.0, 1.0).acos();
            Some((angle / 2.0).tan()).filter(|t| t.is_finite() && *t > 1e-6)
        };
        let mut found: Option<(f64, Vec<soliddraft_kernel_api::FaceId>)> = None;
        for e in edges.iter().filter_map(|&id| edge(id)) {
            let (Some(own), Some(line)) = (setback(e), run(e.id)) else { continue };
            for face in e.faces.iter().filter_map(|&f| topology.face(f)).filter(|f| f.surface == SurfaceKind::Plane) {
                for other in face.edges.iter().filter_map(|&id| edge(id)) {
                    if other.id == e.id || other.vertices.iter().any(|v| e.vertices.contains(v)) {
                        continue;
                    }
                    let Some(&beyond) = other.faces.iter().find(|&&f| f != face.id) else { continue };
                    if topology.face(beyond).is_some_and(|b| continues(face, b)) {
                        continue;
                    }
                    // Another picked edge's blend comes to meet this one.
                    let toward = if edges.contains(&other.id) { setback(other).unwrap_or(0.0) } else { 0.0 };
                    let Some(there) = run(other.id) else { continue };
                    let limit = between(&line, &there) / (own + toward);
                    if limit <= 1e-6 {
                        continue;
                    }
                    match &mut found {
                        Some((least, faces)) if (limit - *least).abs() <= 1e-6 => faces.push(beyond),
                        Some((least, _)) if limit > *least => {}
                        _ => found = Some((limit, vec![beyond])),
                    }
                }
            }
        }
        found
    }
}

/// Whether `b` is the same plane as `a` going on, as a piece of a split face is.
fn continues(a: &FaceInfo, b: &FaceInfo) -> bool {
    match (a.normal, b.normal) {
        (Some(n), Some(m)) => n.dot(m) > 1.0 - 1e-9 && (b.centroid - a.centroid).dot(n).abs() < 1e-6,
        _ => false,
    }
}

/// The distance between two runs of points that do not cross.
fn between(a: &[Vec3], b: &[Vec3]) -> f64 {
    let to_run = |p: Vec3, run: &[Vec3]| {
        run.windows(2)
            .map(|w| {
                let along = w[1] - w[0];
                let length = along.dot(along);
                let t = if length > 0.0 { ((p - w[0]).dot(along) / length).clamp(0.0, 1.0) } else { 0.0 };
                p.distance(w[0] + along * t)
            })
            .fold(f64::INFINITY, f64::min)
    };
    let one = a.iter().map(|&p| to_run(p, b)).fold(f64::INFINITY, f64::min);
    b.iter().map(|&p| to_run(p, a)).fold(one, f64::min)
}

//! How far the faces of a body lean from a pull direction.
//!
//! The slope at a point of a face is the angle between the face and the pull direction
//! there: 90 degrees on a face square to the pull, 0 on one that runs along it. It is
//! positive where the outward normal looks along the pull and negative where it looks
//! against it. A face that leaves its mould in one piece keeps one sign.

use serde::{Deserialize, Serialize};

use crate::{FaceId, Mesh, Topology, Vec3};

/// How far one face leans, over the whole trimmed face.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct FaceSlope {
    /// The face.
    pub face: FaceId,
    /// The least signed slope on the face, in degrees.
    pub least: f64,
    /// The greatest signed slope on the face, in degrees.
    pub most: f64,
    /// Read from the face's own surface. False when only its display facets answer.
    pub exact: bool,
}

impl FaceSlope {
    /// The slope of a face from the sines of the angle at its points: the parts of the unit
    /// outward normals along the pull. None without a point.
    pub fn of(face: FaceId, sines: impl IntoIterator<Item = f64>, exact: bool) -> Option<FaceSlope> {
        let (least, most) = sines
            .into_iter()
            .filter(|s| s.is_finite())
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), s| (lo.min(s), hi.max(s)));
        let degrees = |s: f64| s.clamp(-1.0, 1.0).asin().to_degrees();
        (least <= most).then(|| FaceSlope { face, least: degrees(least), most: degrees(most), exact })
    }

    /// The smallest angle to the pull anywhere on the face, whichever way it looks: 0 where
    /// the face turns from one side to the other.
    pub fn smallest(&self) -> f64 {
        if self.least <= 0.0 && self.most >= 0.0 { 0.0 } else { self.least.abs().min(self.most.abs()) }
    }

    /// Whether the face looks along the pull rather than against it. None when it turns.
    pub fn along(&self) -> Option<bool> {
        if self.least > 0.0 {
            Some(true)
        } else if self.most < 0.0 {
            Some(false)
        } else {
            None
        }
    }
}

/// The slopes read from a display: a planar face from its stated normal, the others from
/// their facets.
pub fn of_display(topology: &Topology, mesh: &Mesh, pull: Vec3) -> Vec<FaceSlope> {
    let mut facets: std::collections::BTreeMap<FaceId, Vec<f64>> = std::collections::BTreeMap::new();
    for (face, corners) in mesh.triangle_faces.iter().zip(mesh.indices.chunks_exact(3)) {
        let [a, b, c] = [corners[0], corners[1], corners[2]].map(|i| {
            let [x, y, z] = mesh.positions[i as usize].map(f64::from);
            Vec3::new(x, y, z)
        });
        if let Some(normal) = (b - a).cross(c - a).normalized() {
            facets.entry(*face).or_default().push(normal.dot(pull));
        }
    }
    let mut slope = |face: &crate::FaceInfo| match face.normal {
        Some(normal) => FaceSlope::of(face.id, [normal.dot(pull)], false),
        None => FaceSlope::of(face.id, facets.remove(&face.id)?, false),
    };
    topology.faces.iter().filter_map(&mut slope).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_face_that_turns_past_the_pull_has_no_slope() {
        let face = FaceId::from_raw(1);
        let turning = FaceSlope::of(face, [-0.5, 0.2], true).unwrap();
        assert_eq!((turning.smallest(), turning.along()), (0.0, None));
        let leaning = FaceSlope::of(face, [-0.5, -(1f64.to_radians().sin())], true).unwrap();
        assert!((leaning.smallest() - 1.0).abs() < 1e-12);
        assert_eq!(leaning.along(), Some(false));
        assert_eq!(FaceSlope::of(face, [], true), None);
    }
}

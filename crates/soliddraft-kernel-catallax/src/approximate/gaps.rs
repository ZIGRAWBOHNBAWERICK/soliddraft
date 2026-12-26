//! How well the faces of a body that is not exact meet: at points along each edge, how far
//! the edge is from the surface of each face that joins there.
//!
//! A body's faces are held apart by no more than its largest such distance. It is measured
//! at the points the display draws the edge through, which lie closer together where the
//! curve bends, and is a finding, not a bound.

use std::collections::HashMap;

use soliddraft_kernel_api::EdgeGap;

use super::cover::Known;
use super::*;

impl Approximate {
    /// Each edge's largest distance from its faces and where that is, in topology order.
    pub(crate) fn edge_gaps(&self) -> KernelResult<Vec<EdgeGap>> {
        let sample = self.sample(&catallax_mesh::MeshOptions::default())?;
        let topology = self.topology()?;
        let paths: HashMap<EdgeId, &[usize]> =
            sample.edges.iter().filter_map(|e| Some((*self.edges.get(&e.edge)?, e.vertices.as_slice()))).collect();
        let start = |edge: &soliddraft_kernel_api::EdgeInfo| {
            paths
                .get(&edge.id)
                .and_then(|path| path.first())
                .map_or(edge.midpoint, |v| Vec3::from(sample.positions[*v]))
        };
        // A healed body is a checked model: its edges are where its faces meet.
        if let Geometry::Imported { opened, index } = &self.geometry
            && imported::healed(opened, *index)
        {
            return Ok(topology
                .edges
                .iter()
                .map(|e| EdgeGap { edge: e.id, gap_mm: Some(0.0), at: start(e) })
                .collect());
        }
        let keys: HashMap<FaceId, &str> = self.faces.iter().map(|(key, id)| (*id, key.as_str())).collect();
        // It ends with the edges, or on Cancel.
        let policy = RequestPolicy::Limited(crate::request::UNLIMITED_WORK);
        on_request_allowance(policy, "edge_gaps", |dec| {
            let surfaces = self.surfaces(dec)?;
            let mut known: HashMap<&str, Known> = HashMap::new();
            let mut gaps = Vec::with_capacity(topology.edges.len());
            for edge in &topology.edges {
                let mut faces: Vec<&str> = edge.faces.iter().filter_map(|f| keys.get(f).copied()).collect();
                faces.sort_unstable();
                faces.dedup();
                let mut worst = paths.get(&edge.id).map(|_| (0.0_f64, start(edge)));
                for v in paths.get(&edge.id).copied().unwrap_or_default() {
                    let point = Vec3::from(sample.positions[*v]);
                    for face in &faces {
                        let found = match surfaces.get(*face) {
                            Some(surface) => known.entry(face).or_default().find(surface, point, dec)?.0,
                            None => f64::INFINITY,
                        };
                        worst = worst.map(|(gap, at)| if found > gap { (found, point) } else { (gap, at) });
                    }
                }
                // An edge whose faces cannot all be read is not measured.
                let measured = worst.filter(|(gap, _)| gap.is_finite() && !faces.is_empty());
                gaps.push(EdgeGap {
                    edge: edge.id,
                    gap_mm: measured.map(|(gap, _)| gap),
                    at: measured.map_or_else(|| start(edge), |(_, at)| at),
                });
            }
            Ok(gaps)
        })
        .map_err(|refusal| crate::query_error("edge_gaps", refusal))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One vertex of the upper rim was written 0.1 mm outside the disc. The rim is off its
    /// faces there, by that much, and every other edge is on them.
    #[test]
    fn the_gap_is_found_where_the_faces_do_not_meet() {
        let disc = super::super::cover::tests::disc();
        let topology = disc.topology().unwrap();
        let gaps = disc.edge_gaps().unwrap();
        assert_eq!(
            gaps.iter().map(|g| g.edge).collect::<Vec<_>>(),
            topology.edges.iter().map(|e| e.id).collect::<Vec<_>>()
        );
        let worst = gaps.iter().max_by(|a, b| a.gap_mm.unwrap().total_cmp(&b.gap_mm.unwrap())).unwrap();
        assert!((worst.gap_mm.unwrap() - 0.1).abs() < 0.01, "{gaps:?}");
        assert!(worst.at.distance(Vec3::new(10.1, 0.0, 6.0)) < 0.2, "{worst:?}");
        let low = topology.edges.iter().min_by(|a, b| a.midpoint.z.total_cmp(&b.midpoint.z)).unwrap();
        let low = gaps.iter().find(|g| g.edge == low.id).unwrap();
        assert!(low.gap_mm.unwrap() < 1e-3, "{low:?}");
    }
}

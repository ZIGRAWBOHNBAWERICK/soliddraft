//! How well the faces of a body that is not exact meet.
//!
//! Catallax measures every edge of such a body when it opens or makes it: how far the edge's own
//! curve, and the corners at its ends, are from the surface of each face that joins there. What it
//! found is read here. It is a finding, not a bound.

use std::collections::HashMap;

use catallax_import::tolerant::healing::HealingChange;
use catallax_import::tolerant::opened::{BodyView, Gap, OpenedStep};
use catallax_numbers::NumericalCheck;
use catallax_topology::numerical::tolerance::{RECORDED_USE, RECORDED_VERTEX};
use soliddraft_kernel_api::EdgeGap;

use super::*;

/// What Catallax stores for a gap it measured on a numerical body, over the gap itself.
const STORED_OVER_MEASURED: f64 = 1.1;

/// Two distances this close, in millimetres, are one.
const SAME: f64 = 1e-9;

/// The largest gap of one edge.
pub(super) struct Reading {
    edge: EdgeId,
    faces: Vec<FaceId>,
    gap: Option<f64>,
    cause: GapCause,
    at: Option<Vec3>,
}

impl Reading {
    /// An edge that is where its faces meet.
    fn closed(edge: EdgeId) -> Self {
        Self { edge, faces: Vec::new(), gap: Some(0.0), cause: GapCause::Edge, at: None }
    }

    /// An edge of which nothing was measured.
    fn unmeasured(edge: EdgeId) -> Self {
        Self { gap: None, ..Self::closed(edge) }
    }
}

/// The distances found along one edge, as they are gathered.
#[derive(Default)]
struct Found {
    /// The largest distance from each face the edge joins, and where that is.
    faces: Vec<(FaceId, f64, Option<Vec3>)>,
    /// The same of the corners at its ends.
    corner: Option<(f64, Option<Vec3>)>,
}

impl Found {
    fn face(&mut self, face: FaceId, gap: f64, at: impl FnOnce() -> Option<Vec3>) {
        match self.faces.iter_mut().find(|(own, ..)| *own == face) {
            None => self.faces.push((face, gap, at())),
            Some((_, most, place)) if gap > *most => (*most, *place) = (gap, at()),
            Some(_) => {}
        }
    }

    fn corner(&mut self, gap: f64, at: impl FnOnce() -> Option<Vec3>) {
        if self.corner.is_none_or(|(most, _)| gap > most) {
            self.corner = Some((gap, at()));
        }
    }

    fn read(mut self, edge: EdgeId) -> Reading {
        self.faces.sort_by(|a, b| b.1.total_cmp(&a.1));
        let faces: Vec<FaceId> = self.faces.iter().map(|(face, ..)| *face).collect();
        let Some(&(face, gap, at)) = self.faces.first() else { return Reading::unmeasured(edge) };
        let (cause, gap, at) = match self.corner {
            Some((corner, at)) if corner > gap + SAME => (GapCause::Corner, corner, at),
            // The others hold the edge, or it is off them all.
            _ if self.faces.get(1).is_none_or(|(_, other, _)| *other < gap / 2.0) => (GapCause::Face(face), gap, at),
            _ => (GapCause::Edge, gap, at),
        };
        Reading { edge, faces, gap: Some(gap).filter(|gap| gap.is_finite()), cause, at }
    }
}

/// How far apart faces of the file were that opening it put together, in millimetres: the most
/// that an edge, a corner or a face of the body was moved for it.
pub(super) fn closed_by_opening(opened: &OpenedStep, index: usize) -> Option<f64> {
    let outcome = &opened.bodies()[index];
    let whole = matches!(opened.body(index), Some(BodyView::Certified { .. }));
    let moved = outcome.changes().iter().flat_map(|change| match change {
        HealingChange::CornerPlaced { distance_upper_mm, .. } => vec![distance_upper_mm],
        // In a body that is not exact these stay as far from their faces as they were found.
        HealingChange::VerticesJoined { distance_upper_mm, .. } if whole => vec![distance_upper_mm],
        HealingChange::EdgesSewn { endpoint_distance_upper_mm, .. } if whole => {
            endpoint_distance_upper_mm.iter().collect()
        }
        _ => Vec::new(),
    });
    let faces = outcome.moved().iter().map(|face| &face.deviation_upper_mm);
    // A distance is written as a whole number or a fraction.
    let read = |mm: &String| Rational::parse(mm).ok().map(|mm| mm.to_f64_nearest());
    moved.chain(faces).filter_map(read).filter(|mm| *mm > 0.0).max_by(f64::total_cmp)
}

impl Approximate {
    /// Each edge's largest distance from its faces and where that is, in topology order.
    pub(crate) fn edge_gaps(&self) -> KernelResult<Vec<EdgeGap>> {
        let of: HashMap<EdgeId, &Reading> = self.readings().iter().map(|reading| (reading.edge, reading)).collect();
        let edges = &self.topology()?.edges;
        let gap = |edge: &EdgeInfo| {
            let reading = of.get(&edge.id);
            EdgeGap {
                edge: edge.id,
                gap_mm: reading.and_then(|reading| reading.gap),
                at: reading.and_then(|reading| reading.at).unwrap_or(edge.midpoint),
            }
        };
        Ok(edges.iter().map(gap).collect())
    }

    /// The largest gap of the body.
    pub(crate) fn fit(&self) -> BodyFit {
        self.fit.get_or_init(|| self.summed(self.readings())).clone()
    }

    fn summed(&self, readings: &[Reading]) -> BodyFit {
        let mut fit = BodyFit {
            gap_mm: readings.is_empty().then_some(0.0),
            edge: None,
            faces: Vec::new(),
            cause: None,
            at: None,
            unmeasured: readings.iter().filter(|reading| reading.gap.is_none()).count(),
            file_mm: self.file_mm,
        };
        let measured = readings.iter().filter_map(|reading| Some((reading.gap?, reading)));
        let worst = measured.max_by(|a, b| a.0.total_cmp(&b.0));
        // Where the opening put faces together, they meet. Those of the file did not, by as much.
        let closed = match &self.geometry {
            Geometry::Opened(opened) if opened.written.is_none() => {
                opened.bodies.iter().filter_map(|index| closed_by_opening(&opened.file, *index)).max_by(f64::total_cmp)
            }
            _ => None,
        };
        if let Some(closed) = closed
            && worst.is_none_or(|(gap, _)| gap <= closed)
        {
            fit.gap_mm = Some(closed);
            fit.cause = Some(GapCause::Closed);
            return fit;
        }
        let Some((gap, worst)) = worst else { return fit };
        fit.gap_mm = Some(gap);
        fit.edge = Some(worst.edge);
        fit.faces.clone_from(&worst.faces);
        fit.cause = Some(worst.cause);
        fit.at = worst.at.filter(|_| fit.above_file());
        fit
    }

    fn readings(&self) -> &[Reading] {
        self.readings.get_or_init(|| match &self.geometry {
            Geometry::Opened(opened) => {
                opened.bodies.iter().flat_map(|index| self.of_opened(&opened.file, *index)).collect()
            }
            _ => self
                .body()
                .ok()
                .and_then(|body| self.of_numerical(body))
                .unwrap_or_else(|| self.edges.values().map(|edge| Reading::unmeasured(*edge)).collect()),
        })
    }

    /// What was measured of a body as its file was opened, or as the step that made it wrote it.
    fn of_opened(&self, opened: &OpenedStep, index: usize) -> Vec<Reading> {
        let (import, body) = match opened.body(index) {
            Some(BodyView::Tolerant { import, body }) => (import, body),
            // The edges of a checked model are where its faces meet.
            Some(BodyView::Certified { model, body }) => {
                let edges = model.edges_of_body(body).into_iter();
                let own = edges.filter_map(|edge| self.edges.get(&imported::entity_key(edge.index())));
                return own.map(|edge| Reading::closed(*edge)).collect();
            }
            _ => return Vec::new(),
        };
        let measured = opened.gaps(index).unwrap_or_default().iter();
        let measured: HashMap<&str, _> = measured.map(|edge| (edge.edge.as_str(), edge)).collect();
        let at = |gap: &Gap| Some(Vec3::from(gap.at_mm));
        let edges = import.bodies()[body].definition().edges().iter();
        edges
            .filter_map(|edge| {
                let own = *self.edges.get(&edge.name)?;
                // An edge that is one point, at a pole, has nothing to measure along it.
                if edge.degenerate {
                    return Some(Reading::closed(own));
                }
                let mut found = Found::default();
                if let Some(measured) = measured.get(edge.name.as_str()) {
                    for face in &measured.faces {
                        found.face(*self.faces.get(&face.face)?, face.widest.gap_mm, || at(&face.widest));
                    }
                    if let Some(corner) = &measured.corner {
                        found.corner(corner.gap_mm, || at(corner));
                    }
                }
                Some(found.read(own))
            })
            .collect()
    }

    /// What was measured of a numerical body as it was made. Its records are in the order of its
    /// definition: one for the ends of each edge, and one for each use of an edge by a face. That
    /// of a use is how far the edge's curve is from its trace on the face at the same parameter.
    /// Where the two run at different speeds both can be on the face and yet far apart, so it says
    /// how wide the gap is at most.
    fn of_numerical(&self, body: &NumericalBody) -> Option<Vec<Reading>> {
        let definition = body.definition();
        let on_curve = |edge: usize, parameters: &[Rational]| -> Option<Vec3> {
            let curve: &catallax_shapes::Curve = &definition.edges[edge].curve;
            let point = curve.sample(parameters.first()?, 64, &Decider::default()).ok()??;
            Some(Vec3::from(point.each_ref().map(|along| along.mid().to_f64_nearest())))
        };
        let mut found: Vec<Found> = definition.edges.iter().map(|_| Found::default()).collect();
        let mut ends = 0..definition.edges.len();
        let mut uses = definition.faces.iter().flat_map(|face| {
            let key = self.faces.get(&face.key);
            face.loops.iter().flatten().map(move |trim| (key, trim.edge))
        });
        for check in body.evidence().checks() {
            match check {
                NumericalCheck::Samples { name, .. } if [RECORDED_USE, RECORDED_VERTEX].contains(&name.as_str()) => {
                    return None;
                }
                NumericalCheck::Samples { name, samples, .. }
                    if matches!(name.as_str(), "edge.vertex-distance" | "edge.numerical-pair-vertex-distance") =>
                {
                    let edge = ends.next()?;
                    for sample in samples {
                        let gap = sample.distance_upper_mm.to_f64_nearest();
                        found[edge].corner(gap, || on_curve(edge, &sample.parameters));
                    }
                }
                NumericalCheck::Samples { name, samples, .. } if name.contains("edge-surface-") => {
                    let (face, edge) = uses.next()?;
                    let over = if name.ends_with("derived-bound") { 1.0 } else { STORED_OVER_MEASURED };
                    let ends = &definition.edges[edge].parameters;
                    for sample in samples {
                        let gap = sample.distance_upper_mm.to_f64_nearest() / over;
                        let place = || on_curve(edge, &sample.parameters);
                        // The place kept is where the edge is farthest off. At its end that is the corner.
                        if sample.parameters.first().is_some_and(|at| ends.contains(at)) {
                            found[edge].corner(gap, place);
                            found[edge].face(*face?, 0.0, || None);
                        } else {
                            found[edge].face(*face?, gap, place);
                        }
                    }
                }
                NumericalCheck::ProvedRange { range, upper_mm, .. } => {
                    let (face, edge) = uses.next()?;
                    let upper = upper_mm.to_f64_nearest();
                    found[edge].face(*face?, upper, || on_curve(edge, range));
                }
                _ => {}
            }
        }
        if ends.next().is_some() || uses.next().is_some() {
            return None;
        }
        let keyed = definition.edges.iter().zip(found);
        keyed.map(|(edge, found)| Some(found.read(*self.edges.get(&edge.key)?))).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A disc 20 mm across and 6 mm high with one rim vertex written 0.1 mm off its rim.
    fn disc() -> Arc<Approximate> {
        let kernel = crate::CatallaxKernel::new();
        let profile = Profile::circle(Plane::XY, [0.0, 0.0].into(), 10.0);
        let profile = kernel.create_body_from_profile(&OpTag::new("p"), &profile).unwrap().body;
        let extrude = Extrude { distance: 6.0, direction: None };
        let exact = kernel.extrude(&OpTag::new("e"), profile, &extrude).unwrap().body;
        let step = kernel.export_step(exact, &StepOptions::default()).unwrap().text;
        let moved = step.replacen("=CARTESIAN_POINT('',(10.,0.,6.))", "=CARTESIAN_POINT('',(10.1,0.,6.))", 1);
        assert_ne!(moved, step);
        opened(&moved)
    }

    fn opened(step: &str) -> Arc<Approximate> {
        let kernel = crate::CatallaxKernel::new();
        let request = ImportStepRequest {
            source_solid: None,
            name: "part.step",
            source: step.as_bytes(),
            sha256: &catallax_import::sha256_hex(step.as_bytes()),
            was_exact: None,
            prove: false,
            numbering: None,
            pose: None,
        };
        let imported = kernel.import_step(&OpTag::new("part"), &request).unwrap();
        kernel.approximate(imported.bodies[0].result.body).unwrap().unwrap()
    }

    /// One vertex of the upper rim was written 0.1 mm outside the disc. The rim is off its
    /// faces there, by that much, and every other edge is on them.
    #[test]
    fn the_gap_is_found_where_the_faces_do_not_meet() {
        let disc = disc();
        let topology = disc.topology().unwrap();
        let gaps = disc.edge_gaps().unwrap();
        assert_eq!(
            gaps.iter().map(|g| g.edge).collect::<Vec<_>>(),
            topology.edges.iter().map(|e| e.id).collect::<Vec<_>>()
        );
        let worst = gaps.iter().max_by(|a, b| a.gap_mm.unwrap().total_cmp(&b.gap_mm.unwrap())).unwrap();
        assert!((worst.gap_mm.unwrap() - 0.1).abs() < 1e-6, "{gaps:?}");
        assert!(worst.at.distance(Vec3::new(10.1, 0.0, 6.0)) < 0.2, "{worst:?}");
        let low = topology.edges.iter().min_by(|a, b| a.midpoint.z.total_cmp(&b.midpoint.z)).unwrap();
        let low = gaps.iter().find(|g| g.edge == low.id).unwrap();
        assert!(low.gap_mm.unwrap() < 1e-6, "{low:?}");

        let fit = disc.fit();
        assert_eq!((fit.gap_mm, fit.edge), (worst.gap_mm, Some(worst.edge)));
        assert_eq!((fit.cause, fit.unmeasured), (Some(GapCause::Corner), 0));
    }

    /// One edge runs 0.002 mm over a face between two places that are looked at. That is the gap.
    #[test]
    fn a_gap_in_the_middle_of_an_edge_is_found_with_its_place() {
        let block = include_str!("../../../soliddraft-app/tests/data/bored-block.step");
        let bump = include_str!("../../../soliddraft-app/tests/data/bumped-edge.step.txt");
        let text = block.replacen("6.003", "6.", 1).replacen("#40=LINE('',#39,#38);\n", bump, 1);
        assert!(text.contains("#304="));
        let fit = opened(&text).fit();
        assert!((fit.gap_mm.unwrap() - 0.002).abs() < 1e-6, "{fit:?}");
        assert!(fit.at.unwrap().distance(Vec3::new(-9.4, -8.0, 6.0)) < 0.1, "{fit:?}");
    }

    /// Where the round of the plate's edge runs out into its rounded corner, the edge and its trace
    /// on the face run at different speeds. Both are on the face, and that is no gap.
    #[test]
    fn an_edge_that_runs_unevenly_along_its_face_has_no_gap() {
        let plate = opened(include_str!("../../../soliddraft-app/tests/data/round-into-corner.step"));
        let gaps = plate.edge_gaps().unwrap();
        assert!(gaps.iter().all(|own| own.gap_mm.is_some_and(|gap| gap < 1e-8)), "{gaps:?}");
    }
}

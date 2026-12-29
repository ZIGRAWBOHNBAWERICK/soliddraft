//! How well the faces of a body that is not exact meet.
//!
//! Catallax measures every edge of such a body when it opens or makes it: how far the edge's
//! own curve, and the corners at its ends, are from the surface of each face that joins there.
//! What it found is read here. A body that was taken with the tolerance its file's header gives
//! was not measured, and what a step on a part within a tolerance wrote is one, so its edges are
//! followed here along the same curves, over the same surfaces ([`along`]). Either is a finding,
//! not a bound.

use std::collections::HashMap;

use catallax_import::numerical::StepImport;
use catallax_import::tolerant::admission::{TolerantEvidence, TolerantImport};
use catallax_import::tolerant::native::NativeLocation;
use catallax_import::tolerant::opened::BodyView;
use catallax_numbers::NumericalCheck;
use catallax_topology::numerical::tolerance::{RECORDED_USE, RECORDED_VERTEX};
use soliddraft_kernel_api::EdgeGap;

use super::along::{Follow, Path, on_curve};
use super::cover::Surfaces;
use super::facts::FileFacts;
use super::*;

/// What Catallax stores for a gap it measured on a numerical body, over the gap itself.
const STORED_OVER_MEASURED: f64 = 1.1;

/// Two distances this close, in millimetres, are one.
const SAME: f64 = 1e-9;

/// A gap this much wider than twice what the stations of an edge show, in millimetres, is at a
/// place between them.
const BETWEEN: f64 = 1e-6;

/// Where on an edge its largest gap is.
#[derive(Clone)]
enum Place {
    /// On the surface of a face of a body of the opened file.
    Face {
        body: usize,
        face: String,
        at: NativeLocation,
    },
    /// At a parameter of the curve of an edge of the numerical definition.
    Curve {
        edge: usize,
        at: Rational,
    },
    Point(Vec3),
    Unknown,
}

/// What was found of one edge.
pub(super) struct Reading {
    edge: EdgeId,
    faces: Vec<FaceId>,
    gap: Option<f64>,
    cause: GapCause,
    place: Place,
    /// The gap is known and not its place: Catallax keeps only how wide it is between stations.
    between: bool,
    /// The gap is only known to be no wider than this, and can be thousands of times narrower.
    bound: bool,
}

impl Reading {
    /// An edge that is where its faces meet.
    fn closed(edge: EdgeId) -> Self {
        let (cause, place) = (GapCause::Edge, Place::Unknown);
        Self { edge, faces: Vec::new(), gap: Some(0.0), cause, place, between: false, bound: false }
    }
}

/// The distances found along one edge, as they are gathered.
#[derive(Default)]
struct Found {
    /// The largest distance from each face the edge joins, and where that is.
    faces: Vec<(FaceId, f64, Option<Place>)>,
    /// The same of the corners at its ends.
    corner: Option<(f64, Place)>,
    /// The largest distance found, where it was sought between the places above too.
    widest: f64,
    /// One of the distances may be wider than the gap, by enough to matter.
    bound: bool,
}

impl Found {
    /// Looks along the edge over one of its faces. `ends` are the corners its curve runs between.
    fn follow(
        &mut self,
        face: FaceId,
        follow: Follow<'_, '_>,
        seeds: &[NativeLocation],
        ends: [Vec3; 2],
        dec: &mut Decider,
    ) -> Result<(), Refusal> {
        for spot in follow.spots(seeds, dec)? {
            let Some(end) = spot.end() else {
                self.face(face, spot.gap, || Place::Point(spot.point));
                continue;
            };
            // The curve must end in the corner, and both be on the face.
            let corner = ends[end];
            let off = follow.off(corner, &spot, dec)?;
            self.corner(spot.gap.max(off).max(spot.point.distance(corner)), || Place::Point(corner));
        }
        Ok(())
    }

    fn face(&mut self, face: FaceId, gap: f64, place: impl FnOnce() -> Place) {
        let at = self.faces.iter().position(|(own, ..)| *own == face).unwrap_or_else(|| {
            self.faces.push((face, 0.0, None));
            self.faces.len() - 1
        });
        let (_, most, held) = &mut self.faces[at];
        if held.is_none() || gap > *most {
            (*most, *held) = (gap, Some(place()));
        }
    }

    fn corner(&mut self, gap: f64, place: impl FnOnce() -> Place) {
        if self.corner.as_ref().is_none_or(|(most, _)| gap > *most) {
            self.corner = Some((gap, place()));
        }
    }

    fn read(mut self, edge: EdgeId) -> Reading {
        self.faces.sort_by(|a, b| b.1.total_cmp(&a.1));
        let faces = self.faces.iter().map(|(face, ..)| *face).collect();
        let curve = self.faces.first().map(|(face, gap, place)| (*face, *gap, place.clone()));
        let (cause, gap, place) = match (curve, self.corner) {
            (Some((_, curve, _)), Some((corner, place))) if corner > curve + SAME => (GapCause::Corner, corner, place),
            (Some((face, gap, place)), _) => {
                // The others hold the edge, or it is off them all.
                let alone = self.faces.get(1).is_none_or(|(_, other, _)| *other < gap / 2.0);
                let cause = if alone { GapCause::Face(face) } else { GapCause::Edge };
                (cause, gap, place.unwrap_or(Place::Unknown))
            }
            (None, _) => return Reading { faces, gap: None, ..Reading::closed(edge) },
        };
        let between = self.widest > 2.0 * gap + BETWEEN;
        let gap = Some(gap.max(self.widest)).filter(|gap| gap.is_finite());
        Reading { edge, faces, gap, cause, place, between, bound: self.bound }
    }
}

impl Approximate {
    /// Each edge's largest distance from its faces and where that is, in topology order.
    pub(crate) fn edge_gaps(&self) -> KernelResult<Vec<EdgeGap>> {
        let readings = self.readings()?;
        let topology = self.topology()?;
        let of: HashMap<EdgeId, &Reading> = readings.iter().map(|reading| (reading.edge, reading)).collect();
        let places = self.places(&readings.iter().collect::<Vec<_>>())?;
        Ok(topology
            .edges
            .iter()
            .map(|edge| EdgeGap {
                edge: edge.id,
                gap_mm: of.get(&edge.id).and_then(|reading| reading.gap),
                at: places.get(&edge.id).copied().unwrap_or(edge.midpoint),
            })
            .collect())
    }

    /// The largest gap of the body. `None` until its edges are measured, which
    /// [`Self::measure_gaps`] does where Catallax did not.
    pub(crate) fn fit(&self) -> Option<BodyFit> {
        if let Some(fit) = self.fit.get() {
            return Some(fit.clone());
        }
        let known = || self.measured_by_catallax().filter(|readings| readings.iter().all(|own| !own.bound));
        let readings = self.readings.get().cloned().or_else(|| known().map(Arc::new))?;
        let fit = self.summed(&readings);
        let _ = self.readings.set(readings);
        Some(self.fit.get_or_init(|| fit).clone())
    }

    /// Measures the edges, so that [`Self::fit`] has its answer.
    pub(crate) fn measure_gaps(&self) -> KernelResult<()> {
        self.readings()?;
        self.fit();
        Ok(())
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
        if let Some(closed) = self.closed_on_opening()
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
        // The place takes the surfaces, which an opening leaves unread until they are needed.
        if fit.above_file() {
            fit.at = self.places(&[worst]).ok().and_then(|places| places.get(&worst.edge).copied());
        }
        fit
    }

    /// How far apart faces of the file were that the opening put together. A flat that the record of
    /// a numerical body lists is one of a closed gap. The curved faces there were fitted instead.
    fn closed_on_opening(&self) -> Option<f64> {
        let Geometry::Opened(opened) = &self.geometry else { return None };
        let [index] = opened.bodies[..] else { return None };
        let healed = || {
            opened.healed()?;
            let healed = opened.file.bodies()[index].healing()?.bodies().first()?;
            healed.has_tolerance_repairs().then(|| healed.maximum_tolerance_mm().to_f64_nearest())
        };
        let settled = || {
            let Some(StepImport::Numerical(import)) = opened.file.admission(index) else { return None };
            let definition = opened.numerical()?.definition();
            let flat = |key: &str| {
                let own = definition.faces.iter().find(|face| face.key == key);
                own.is_some_and(|face| matches!(face.surface, catallax_shapes::Surface::Plane(_)))
            };
            let moved = import.record().face_tolerances.iter();
            let moved = moved.filter(|face| face.solid == definition.name && flat(&face.face));
            moved.filter_map(|face| face.deviation_upper_mm.parse::<f64>().ok()).max_by(f64::total_cmp)
        };
        healed().or_else(settled)
    }

    fn readings(&self) -> KernelResult<Arc<Vec<Reading>>> {
        if let Some(readings) = self.readings.get() {
            return Ok(readings.clone());
        }
        let readings = match self.measured_by_catallax() {
            Some(readings) => self.placed(readings)?,
            None => self.measured_here(None)?,
        };
        Ok(self.readings.get_or_init(|| Arc::new(readings)).clone())
    }

    /// Follows the edges whose widest gap has no place yet, to find it and its cause, and those
    /// of which only a bound is known, to find the gap.
    fn placed(&self, mut readings: Vec<Reading>) -> KernelResult<Vec<Reading>> {
        let hidden: BTreeSet<EdgeId> =
            readings.iter().filter(|own| own.between || own.bound).map(|own| own.edge).collect();
        if hidden.is_empty() {
            return Ok(readings);
        }
        let mut found: HashMap<EdgeId, Reading> =
            self.measured_here(Some(&hidden))?.into_iter().map(|reading| (reading.edge, reading)).collect();
        for own in readings.iter_mut().filter(|own| own.between || own.bound) {
            if let Some(found) = found.remove(&own.edge).filter(|found| found.gap.is_some()) {
                let gaps = own.gap.into_iter().chain(found.gap);
                let gap = if own.bound { gaps.min_by(f64::total_cmp) } else { gaps.max_by(f64::total_cmp) };
                *own = Reading { gap, ..found };
            }
        }
        Ok(readings)
    }

    /// What Catallax measured. `None` where it did not measure the whole body.
    fn measured_by_catallax(&self) -> Option<Vec<Reading>> {
        let Geometry::Opened(opened) = &self.geometry else { return self.of_numerical(self.body().ok()?) };
        let mut readings = Vec::new();
        for index in &opened.bodies {
            readings.extend(match opened.file.body(*index)? {
                BodyView::Tolerant { import, body } => {
                    self.of_admission(import, &self.facts_of(import.evidence()), body, *index)?
                }
                BodyView::Numerical(body) => self.of_numerical(body)?,
                BodyView::Certified { model, body } => self.of_model(model, body),
                BodyView::Surfaces { .. } => return None,
            });
        }
        Some(readings)
    }

    /// The edges of a checked model are where its faces meet.
    fn of_model(&self, model: &catallax_topology::Model, body: catallax_topology::BodyId) -> Vec<Reading> {
        let edges = model.edges_of_body(body).into_iter();
        edges
            .filter_map(|edge| self.edges.get(&imported::entity_key(edge.index())))
            .map(|edge| Reading::closed(*edge))
            .collect()
    }

    fn facts_of(&self, evidence: &TolerantEvidence) -> Arc<FileFacts> {
        self.facts.clone().unwrap_or_else(|| Arc::new(FileFacts::of_evidence(evidence)))
    }

    /// What was measured of a body as its file was opened. The widest gap of an edge is sought
    /// between the stations its distances are kept at too. That record may hold the slack of a
    /// face on top. Those of the edge's ends and of each face as a whole never do, so one of them
    /// that the edge's own record leaves room for is what was measured.
    fn of_admission(
        &self,
        import: &TolerantImport,
        facts: &FileFacts,
        body: usize,
        index: usize,
    ) -> Option<Vec<Reading>> {
        let solid = &import.bodies()[body];
        // The header's number stands in every place of such a body.
        if solid.recorded_tolerance_mm().is_some() {
            return None;
        }
        let evidence = import.evidence();
        let mut found: BTreeMap<&str, Found> = BTreeMap::new();
        for trim in facts.trims(evidence, solid.name()) {
            let Some(face) = self.faces.get(&trim.face) else { continue };
            let edge = found.entry(&trim.edge).or_default();
            for sample in &trim.samples {
                let place = || Place::Face { body: index, face: trim.face.clone(), at: sample.surface };
                match sample.vertex_residual_mm {
                    // What is off where an edge ends is the corner there.
                    Some(gap) => edge.corner(gap.max(sample.residual_mm), place),
                    None => edge.face(*face, sample.residual_mm, place),
                }
            }
        }
        let rows = || facts.tolerances(evidence, solid.name());
        let slack: HashMap<FaceId, f64> = rows()
            .filter(|row| row.kind == "face")
            .filter_map(|row| Some((*self.faces.get(&row.entity)?, row.tolerance_mm)))
            .collect();
        let mut ends: HashMap<&str, f64> = HashMap::new();
        let mut most: HashMap<FaceId, f64> = HashMap::new();
        for check in facts.checks(evidence, solid.name()) {
            let own = match self.faces.get(&check.scope) {
                Some(face) => most.entry(*face).or_default(),
                None => ends.entry(&check.scope).or_default(),
            };
            *own = own.max(check.maximum_residual_mm);
        }
        for row in rows().filter(|row| row.kind == "edge") {
            let Some(edge) = found.get_mut(row.entity.as_str()) else { continue };
            let of = |known: &HashMap<FaceId, f64>| -> Vec<f64> {
                edge.faces.iter().filter_map(|(face, ..)| known.get(face)).copied().collect()
            };
            let least = row.maximum_sample_residual_mm - of(&slack).into_iter().fold(0.0, f64::max);
            let measured = of(&most).into_iter().filter(|most| *most <= row.maximum_sample_residual_mm);
            let widest = measured.chain(ends.get(row.entity.as_str()).copied()).fold(least, f64::max);
            edge.widest = widest;
        }
        let edges = solid.definition().edges().iter();
        let read = edges.filter_map(|edge| {
            let mut reading = found.remove(edge.name.as_str()).unwrap_or_default().read(*self.edges.get(&edge.name)?);
            // An edge that is one point, at a pole, has nothing to measure along it.
            if edge.degenerate {
                reading.gap.get_or_insert(0.0);
            }
            Some(reading)
        });
        Some(read.collect())
    }

    /// What was measured of a numerical body as it was made. Its records are in the order of its
    /// definition: one for the ends of each edge, and one for each use of an edge by a face. That
    /// of a use is how far the edge's curve is from its trace on the face at the same parameter.
    /// Where the two run at different speeds both can be on the face and yet far apart, so it says
    /// how wide the gap is at most.
    fn of_numerical(&self, body: &NumericalBody) -> Option<Vec<Reading>> {
        let definition = body.definition();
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
                        found[edge].corner(gap, || curve_place(edge, &sample.parameters));
                    }
                }
                NumericalCheck::Samples { name, samples, .. } if name.contains("edge-surface-") => {
                    let (face, edge) = uses.next()?;
                    let over = if name.ends_with("derived-bound") { 1.0 } else { STORED_OVER_MEASURED };
                    let ends = &definition.edges[edge].parameters;
                    for sample in samples {
                        let gap = sample.distance_upper_mm.to_f64_nearest() / over;
                        found[edge].bound |= gap > BETWEEN;
                        let place = || curve_place(edge, &sample.parameters);
                        // The place kept is where the edge is farthest off. At its end that is the corner.
                        if sample.parameters.first().is_some_and(|at| ends.contains(at)) {
                            found[edge].corner(gap, place);
                            found[edge].face(*face?, 0.0, || Place::Unknown);
                        } else {
                            found[edge].face(*face?, gap, place);
                        }
                    }
                }
                NumericalCheck::ProvedRange { range, upper_mm, .. } => {
                    let (face, edge) = uses.next()?;
                    let upper = upper_mm.to_f64_nearest();
                    found[edge].bound |= upper > BETWEEN;
                    found[edge].face(*face?, upper, || curve_place(edge, range));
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

    /// Follows every edge along its own curve over the surfaces of its faces, or only these.
    fn measured_here(&self, only: Option<&BTreeSet<EdgeId>>) -> KernelResult<Vec<Reading>> {
        // It ends with the edges, or on Cancel.
        let policy = RequestPolicy::Limited(crate::request::UNLIMITED_WORK);
        let measured = on_request_allowance(policy, "edge_gaps", |dec| {
            let surfaces = self.surfaces(dec)?;
            let mut readings = Vec::new();
            match &self.geometry {
                Geometry::Opened(opened) => {
                    for index in &opened.bodies {
                        readings.extend(match opened.file.body(*index) {
                            Some(BodyView::Tolerant { import, body }) => {
                                self.follow_file(import, body, &surfaces, only, dec)?
                            }
                            Some(BodyView::Numerical(body)) => self.follow_numerical(body, &surfaces, only, dec)?,
                            Some(BodyView::Certified { model, body }) => self.of_model(model, body),
                            Some(BodyView::Surfaces { .. }) | None => Vec::new(),
                        });
                    }
                }
                _ => {
                    if let Ok(body) = self.body() {
                        readings = self.follow_numerical(body, &surfaces, only, dec)?;
                    }
                }
            }
            Ok(readings)
        });
        measured.map_err(|refusal| crate::query_error("edge_gaps", refusal))
    }

    /// Follows the edges of a body of a file. However the body was taken, it is kept where each
    /// station of an edge is on the edge's curve and on the face.
    fn follow_file(
        &self,
        import: &TolerantImport,
        body: usize,
        surfaces: &Surfaces<'_>,
        only: Option<&BTreeSet<EdgeId>>,
        dec: &mut Decider,
    ) -> Result<Vec<Reading>, Refusal> {
        let solid = &import.bodies()[body];
        let definition = solid.definition();
        let corner = |vertex: usize| position(&definition.vertices()[vertex].source.point);
        let named: HashMap<&str, _> = definition.edges().iter().map(|edge| (edge.name.as_str(), edge)).collect();
        let mut found: HashMap<EdgeId, Found> = HashMap::new();
        let evidence = import.evidence();
        for trim in self.facts_of(evidence).trims(evidence, solid.name()) {
            let (Some(face), Some(id), Some(edge)) =
                (self.faces.get(&trim.face), self.edges.get(&trim.edge), named.get(trim.edge.as_str()))
            else {
                continue;
            };
            if only.is_some_and(|only| !only.contains(id)) {
                continue;
            }
            let found = found.entry(*id).or_default();
            let ([first, .., last], Some(surface)) = (&trim.samples[..], surfaces.get(&trim.face)) else {
                found.face(*face, f64::INFINITY, || Place::Unknown);
                continue;
            };
            let range = [first, last].map(|sample| sample.curve.parameters[0]);
            let mut ends = edge.vertices.map(corner);
            if !trim.forward {
                ends.reverse();
            }
            let path = if edge.degenerate {
                Path::point(ends[0])
            } else if let Some(curve) =
                imported::written_curve(import, &edge.name, dec).and_then(|curve| import.native_curve(curve))
            {
                Path::native(curve, range)?
            } else if let catallax_import::Curve::Line(origin, direction) = &edge.curve {
                Path::line(position(origin), position(direction), range)
            } else {
                found.face(*face, f64::INFINITY, || Place::Unknown);
                continue;
            };
            let seeds: Vec<NativeLocation> = trim.samples.iter().map(|sample| sample.surface).collect();
            let follow = Follow { path: &path, surface };
            found.follow(*face, follow, &seeds, ends, dec)?;
        }
        let edges = definition.edges().iter().filter_map(|edge| self.edges.get(&edge.name));
        Ok(read(edges.copied(), found, only))
    }

    /// Follows the edges of a numerical body.
    fn follow_numerical(
        &self,
        body: &NumericalBody,
        surfaces: &Surfaces<'_>,
        only: Option<&BTreeSet<EdgeId>>,
        dec: &mut Decider,
    ) -> Result<Vec<Reading>, Refusal> {
        let definition = body.definition();
        let mut found: HashMap<EdgeId, Found> = HashMap::new();
        for face in &definition.faces {
            let Some(id) = self.faces.get(&face.key) else { continue };
            for trim in face.loops.iter().flatten() {
                let edge = &definition.edges[trim.edge];
                let Some(own) = self.edges.get(&edge.key).filter(|own| only.is_none_or(|only| only.contains(own)))
                else {
                    continue;
                };
                let found = found.entry(*own).or_default();
                let Some(surface) = surfaces.get(&face.key) else {
                    found.face(*id, f64::INFINITY, || Place::Unknown);
                    continue;
                };
                let path = Path::numerical(&edge.curve, &edge.parameters);
                let ends = edge.vertices.map(|vertex| position(&definition.vertices[vertex].position));
                let follow = Follow { path: &path, surface };
                found.follow(*id, follow, &[], ends, dec)?;
            }
        }
        let edges = definition.edges.iter().filter_map(|edge| self.edges.get(&edge.key));
        Ok(read(edges.copied(), found, only))
    }

    /// Where the largest gap of each of these edges is. One whose place cannot be read is left out.
    fn places(&self, readings: &[&Reading]) -> KernelResult<BTreeMap<EdgeId, Vec3>> {
        let opened = if let Geometry::Opened(opened) = &self.geometry { Some(opened) } else { None };
        let policy = RequestPolicy::Limited(crate::request::UNLIMITED_WORK);
        on_request_allowance(policy, "edge_gaps", |dec| {
            let mut places = BTreeMap::new();
            for reading in readings {
                let at = match &reading.place {
                    Place::Point(at) => Some(*at),
                    Place::Unknown => None,
                    Place::Curve { edge, at } => match self.body() {
                        Ok(body) => on_curve(&body.definition().edges[*edge].curve, at, dec)?,
                        Err(_) => None,
                    },
                    Place::Face { body, face, at } => match opened.and_then(|opened| opened.file.body(*body)) {
                        Some(BodyView::Tolerant { import, body }) => {
                            import.compile_carriers(body, dec).map_err(imported::error)?;
                            imported::written_surface(import, face, dec)
                                .and_then(|surface| import.native_surface(surface))
                                .and_then(|surface| surface.sample(*at, dec).ok())
                                .map(|sample| Vec3::from(sample.point_mm))
                        }
                        _ => None,
                    },
                };
                places.extend(at.map(|at| (reading.edge, at)));
            }
            Ok(places)
        })
        .map_err(|refusal| crate::query_error("edge_gaps", refusal))
    }
}

fn curve_place(edge: usize, parameters: &[Rational]) -> Place {
    parameters.first().map_or(Place::Unknown, |at| Place::Curve { edge, at: at.clone() })
}

/// The readings of these edges. One that nothing was found of is not measured.
fn read(
    edges: impl Iterator<Item = EdgeId>,
    mut found: HashMap<EdgeId, Found>,
    only: Option<&BTreeSet<EdgeId>>,
) -> Vec<Reading> {
    edges
        .filter(|edge| only.is_none_or(|only| only.contains(edge)))
        .map(|edge| found.remove(&edge).unwrap_or_default().read(edge))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One vertex of the upper rim was written 0.1 mm outside the disc. The rim is off its
    /// faces there, by that much, and every other edge is on them. Measuring the display's
    /// points says the same as what Catallax found when it opened the file.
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
        assert!((worst.gap_mm.unwrap() - 0.1).abs() < 1e-6, "{gaps:?}");
        assert!(worst.at.distance(Vec3::new(10.1, 0.0, 6.0)) < 0.2, "{worst:?}");
        let low = topology.edges.iter().min_by(|a, b| a.midpoint.z.total_cmp(&b.midpoint.z)).unwrap();
        let low = gaps.iter().find(|g| g.edge == low.id).unwrap();
        assert!(low.gap_mm.unwrap() < 1e-6, "{low:?}");

        let fit = disc.fit().unwrap();
        assert_eq!((fit.gap_mm, fit.edge), (worst.gap_mm, Some(worst.edge)));
        assert_eq!((fit.cause, fit.unmeasured), (Some(GapCause::Corner), 0));
        // Two edges end in that corner, as far off as each other.
        let here = disc.measured_here(None).unwrap();
        assert!(here.iter().all(|own| own.gap.unwrap() < 0.1 + 1e-6));
        let here = here.iter().find(|own| own.edge == worst.edge).unwrap();
        assert!((here.gap.unwrap() - 0.1).abs() < 1e-6, "{:?}", here.gap);
        assert_eq!(here.cause, GapCause::Corner);
    }

    /// One edge runs 0.002 mm over a face between two stations. When Catallax opens a file its
    /// record of that holds the slack of the face, and when it repairs one it does not. Either
    /// way the gap is what was measured, and following the edge finds the same.
    #[test]
    fn a_gap_between_stations_is_read_whole_from_either_record() {
        let block = include_str!("../../../soliddraft-app/tests/data/bored-block.step");
        let bump = include_str!("../../../soliddraft-app/tests/data/bumped-edge.step.txt");
        let text = block.replacen("6.003", "6.", 1).replacen("#40=LINE('',#39,#38);\n", bump, 1);
        assert!(text.contains("#304="));
        let opened = super::super::cover::tests::open(&text);
        let sha256 = catallax_import::sha256_hex(text.as_bytes());
        let repaired = catallax_import::tolerant::admission::import_step(
            text.as_bytes(),
            &sha256,
            Default::default(),
            &mut Decider::default(),
        )
        .unwrap();
        let widest = |readings: &[Reading]| readings.iter().filter_map(|own| own.gap).fold(0.0, f64::max);
        let facts = FileFacts::of_evidence(repaired.evidence());
        let read = widest(&opened.of_admission(&repaired, &facts, 0, 0).unwrap());
        assert!((read - 0.002).abs() < 1e-8, "{read}");
        let fit = opened.fit().unwrap();
        assert!((fit.gap_mm.unwrap() - 0.002).abs() < 1e-8, "{fit:?}");
        assert!(fit.at.unwrap().distance(Vec3::new(-9.4, -8.0, 6.0)) < 0.1, "{fit:?}");
        let here = widest(&opened.measured_here(None).unwrap());
        assert!((here - 0.002).abs() < 1e-8, "{here}");
    }

    /// Where a bore crosses a rod the edge is a spline, and its trace on either face runs at another
    /// speed. Both are on the faces, so how far apart they are at one parameter is no gap.
    #[test]
    fn an_edge_that_runs_at_another_speed_than_its_trace_is_no_gap() {
        let kernel = crate::CatallaxKernel::new();
        let profile = Profile::circle(Plane::XY, [0.0, 0.0].into(), 10.0);
        let profile = kernel.create_body_from_profile(&OpTag::new("p"), &profile).unwrap().body;
        let rod = kernel.extrude(&OpTag::new("e"), profile, &Extrude { distance: 30.0, direction: None }).unwrap().body;
        let placement =
            HolePlacement { point: Vec3::new(10.0, 0.0, 15.0), direction: Vec3::new(-1.0, 0.0, 0.0), on_face: None };
        let hole = Hole {
            placements: vec![placement],
            diameter: 8.0,
            depth: HoleDepth::Through,
            tip: HoleTip::Flat,
            head: None,
        };
        let crossed = kernel.hole(&OpTag::new("h"), rod, &hole).unwrap().body;
        let step = kernel.export_step(crossed, &StepOptions::default()).unwrap().text;
        let opened = super::super::cover::tests::open_by(Some(ImportRoute::Tolerant), &step);
        let recorded = opened.measured_by_catallax().unwrap();
        let most = recorded.iter().filter_map(|own| own.gap).fold(0.0, f64::max);
        assert!(recorded.iter().any(|own| own.bound), "no record is wide, so this proves nothing: {most}");
        opened.measure_gaps().unwrap();
        let fit = opened.fit().unwrap();
        assert!(fit.gap_mm.unwrap() < 1e-6 && fit.unmeasured == 0, "{fit:?}, recorded {most}");
    }
}

/// Temporary: which parts have edges at another speed than their traces, and what the gap is then.
#[cfg(test)]
mod zz {
    use super::super::cover::tests::open_by;
    use super::*;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::time::Instant;

    fn say(name: &str, step: &str) {
        for route in [None, Some(ImportRoute::Tolerant)] {
            let from = Instant::now();
            let Ok(opened) = catch_unwind(AssertUnwindSafe(|| open_by(route, step))) else {
                eprintln!("ZZ {name} {route:?}: opens exact, or not");
                continue;
            };
            let took = from.elapsed().as_secs_f64();
            let kind = match &opened.geometry {
                Geometry::Opened(own) => match own.file.body(own.bodies[0]) {
                    Some(BodyView::Certified { .. }) => "certified",
                    Some(BodyView::Numerical(_)) => "numerical",
                    Some(BodyView::Tolerant { .. }) => "tolerant",
                    _ => "surfaces",
                },
                _ => "made",
            };
            let recorded = opened.measured_by_catallax();
            let most = recorded.iter().flatten().filter_map(|own| own.gap).fold(0.0, f64::max);
            let wide = recorded.iter().flatten().filter(|own| own.bound).count();
            let here = opened.measured_here(None).map(|r| r.iter().filter_map(|own| own.gap).fold(0.0, f64::max));
            let _ = opened.measure_gaps();
            let fit = opened.fit().map(|fit| (fit.gap_mm, fit.unmeasured));
            eprintln!("ZZ {name} {route:?}: {kind}, opened in {took:.2} s, recorded {most:.3e}, {wide} wide, here {here:?}, told {fit:?}");
        }
    }

    /// Every number of a point or direction to so many digits after the point.
    fn rounded(step: &str, digits: usize) -> String {
        let round = |line: &str| {
            let start = line.find("CARTESIAN_POINT('',(").or_else(|| line.find("DIRECTION('',("))?;
            let open = start + line[start..].find(",(")? + 2;
            let close = open + line[open..].find("))")?;
            let v: Vec<String> =
                line[open..close].split(',').map(|x| format!("{:.digits$}", x.trim().parse::<f64>().unwrap())).collect();
            Some(format!("{}{}{}", &line[..open], v.join(","), &line[close..]))
        };
        step.lines().map(|line| round(line).unwrap_or_else(|| line.to_owned())).collect::<Vec<_>>().join("\n")
    }

    fn crossed(bore: f64, aside: f64, tilt: f64) {
        let kernel = crate::CatallaxKernel::new();
        let profile = Profile::circle(Plane::XY, [0.0, 0.0].into(), 10.0);
        let profile = kernel.create_body_from_profile(&OpTag::new("p"), &profile).unwrap().body;
        let rod = kernel.extrude(&OpTag::new("e"), profile, &Extrude { distance: 40.0, direction: None }).unwrap().body;
        let placement = HolePlacement {
            point: Vec3::new(12.0, aside, 20.0 + 12.0 * tilt),
            direction: Vec3::new(-1.0, 0.0, -tilt),
            on_face: None,
        };
        let hole = Hole {
            placements: vec![placement],
            diameter: bore,
            depth: HoleDepth::Through,
            tip: HoleTip::Flat,
            head: None,
        };
        let name = format!("bore {bore} aside {aside} tilt {tilt}");
        let made = match kernel.hole(&OpTag::new("h"), rod, &hole) {
            Ok(made) => made.body,
            Err(error) => return eprintln!("ZZ {name}: {error}"),
        };
        let step = kernel.export_step(made, &StepOptions::default()).unwrap().text;
        let curves = |what: &str| step.matches(what).count();
        eprintln!("ZZ {name}: {} spline curves, {} pcurves", curves("B_SPLINE_CURVE"), curves("PCURVE("));
        say(&name, &step);
        for digits in [8, 6, 5] {
            say(&format!("{name} to {digits} digits"), &rounded(&step, digits));
        }
    }

    #[test]
    fn zz_middle() {
        crossed(8.0, 0.0, 0.0);
    }

    #[test]
    fn zz_aside() {
        crossed(8.0, 3.0, 0.0);
    }

    #[test]
    fn zz_wide() {
        crossed(17.0, 1.0, 0.0);
    }

    #[test]
    fn zz_tilted() {
        crossed(8.0, 0.0, 0.75);
    }

    fn public(url: &str) {
        let got = std::process::Command::new("curl").args(["-sSfL", "-m", "60", url]).output().unwrap().stdout;
        say(url.rsplit('/').next().unwrap(), std::str::from_utf8(&got).unwrap());
    }

    #[test]
    fn zz_deck() {
        public("https://raw.githubusercontent.com/matthewyongenwang-coder/fence-without-barriers/f144b2e71330b144dd697f866331652602d22a59/cad/exports/step/deck.step");
    }

    #[test]
    fn zz_wattle() {
        public("https://raw.githubusercontent.com/Houraiji9/nirvana-phoenix/467b8b9ab4af63ef9c360819c3a9cdc2702caea6/cad/parts/NV-HD-09L_Wattle_L.step");
    }

    #[test]
    fn zz_eye() {
        public("https://raw.githubusercontent.com/Houraiji9/nirvana-phoenix/467b8b9ab4af63ef9c360819c3a9cdc2702caea6/cad/parts/NV-HD-05L_Eye_base_L.step");
    }
}

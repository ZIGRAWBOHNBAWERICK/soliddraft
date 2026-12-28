//! How well the faces of a body that is not exact meet.
//!
//! Catallax measures every edge of such a body when it opens or makes it: how far the edge's
//! own curve, and the corners at its ends, are from the surface of each face that joins there.
//! What it found is read here. A body that was taken with the tolerance its file's header gives
//! was not measured, and what a step on a part within a tolerance wrote is one, so its edges are
//! measured here, at the points the display draws them through. Either is a finding, not a bound.

use std::collections::HashMap;

use catallax_import::tolerant::admission::TolerantImport;
use catallax_import::tolerant::native::NativeLocation;
use catallax_import::tolerant::opened::BodyView;
use catallax_numbers::NumericalCheck;
use catallax_topology::numerical::tolerance::{RECORDED_USE, RECORDED_VERTEX};
use soliddraft_kernel_api::EdgeGap;

use super::cover::Known;
use super::facts::FileFacts;
use super::*;

/// What Catallax stores for a gap it measured on a numerical body, over the gap itself.
const STORED_OVER_MEASURED: f64 = 1.1;

/// Two distances this close, in millimetres, are one.
const SAME: f64 = 1e-9;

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
}

impl Found {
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
            (None, _) => return Reading { edge, faces, gap: None, cause: GapCause::Edge, place: Place::Unknown },
        };
        let gap = Some(gap.max(self.widest)).filter(|gap| gap.is_finite());
        Reading { edge, faces, gap, cause, place }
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
        let readings = self.readings.get().cloned().or_else(|| self.measured_by_catallax().map(Arc::new))?;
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
        // A healed body's faces meet. Its file's did not, by as much as healing closed.
        if let Some(closed) = self.closed_on_opening() {
            fit.gap_mm = Some(closed);
            fit.cause = Some(GapCause::Closed);
            return fit;
        }
        let measured = readings.iter().filter_map(|reading| Some((reading.gap?, reading)));
        let Some((gap, worst)) = measured.max_by(|a, b| a.0.total_cmp(&b.0)) else { return fit };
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

    fn closed_on_opening(&self) -> Option<f64> {
        let Geometry::Opened(opened) = &self.geometry else { return None };
        opened.healed()?;
        let healed = opened.file.bodies()[opened.bodies[0]].healing()?.bodies().first()?;
        healed.has_tolerance_repairs().then(|| healed.maximum_tolerance_mm().to_f64_nearest())
    }

    fn readings(&self) -> KernelResult<Arc<Vec<Reading>>> {
        if let Some(readings) = self.readings.get() {
            return Ok(readings.clone());
        }
        let readings = match self.measured_by_catallax() {
            Some(readings) => readings,
            None => self.measured_here()?,
        };
        Ok(self.readings.get_or_init(|| Arc::new(readings)).clone())
    }

    /// What Catallax measured. `None` where it did not measure the whole body.
    fn measured_by_catallax(&self) -> Option<Vec<Reading>> {
        let Geometry::Opened(opened) = &self.geometry else { return self.of_numerical(self.body().ok()?) };
        if opened.healed().is_some() {
            // A checked model: its edges are where its faces meet.
            let read = |edge: &EdgeId| Reading {
                edge: *edge,
                faces: Vec::new(),
                gap: Some(0.0),
                cause: GapCause::Edge,
                place: Place::Unknown,
            };
            return Some(self.edges.values().map(read).collect());
        }
        let mut readings = Vec::new();
        for index in &opened.bodies {
            readings.extend(match opened.file.body(*index)? {
                BodyView::Tolerant { import, body } => self.of_admission(import, body, *index)?,
                BodyView::Numerical(body) => self.of_numerical(body)?,
                _ => return None,
            });
        }
        Some(readings)
    }

    /// What was measured of a body as its file was opened. The widest gap of an edge is sought
    /// between the stations its distances are kept at, and is kept with the slack of the faces.
    fn of_admission(&self, import: &TolerantImport, body: usize, index: usize) -> Option<Vec<Reading>> {
        let solid = &import.bodies()[body];
        // The header's number stands in every place of such a body.
        if solid.recorded_tolerance_mm().is_some() {
            return None;
        }
        let evidence = import.evidence();
        let local;
        let facts = match &self.facts {
            Some(facts) => facts,
            None => {
                local = Arc::new(FileFacts::of_evidence(evidence));
                &local
            }
        };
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
        for row in rows().filter(|row| row.kind == "edge") {
            let Some(edge) = found.get_mut(row.entity.as_str()) else { continue };
            let most = edge.faces.iter().filter_map(|(face, ..)| slack.get(face)).copied().fold(0.0, f64::max);
            edge.widest = row.maximum_sample_residual_mm - most;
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
    /// definition: one for the ends of each edge, and one for each use of an edge by a face.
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
                    found[edge].face(*face?, upper_mm.to_f64_nearest(), || curve_place(edge, range));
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

    /// Measures every edge against the surfaces of its faces, at the points the display draws it
    /// through, which lie closer together where the curve bends.
    fn measured_here(&self) -> KernelResult<Vec<Reading>> {
        let sample = self.sample(&catallax_mesh::MeshOptions::default())?;
        let topology = self.topology()?;
        let paths: HashMap<EdgeId, &[usize]> =
            sample.edges.iter().filter_map(|e| Some((*self.edges.get(&e.edge)?, e.vertices.as_slice()))).collect();
        let keys: HashMap<FaceId, &str> = self.faces.iter().map(|(key, id)| (*id, key.as_str())).collect();
        // It ends with the edges, or on Cancel.
        let policy = RequestPolicy::Limited(crate::request::UNLIMITED_WORK);
        on_request_allowance(policy, "edge_gaps", |dec| {
            let surfaces = self.surfaces(dec)?;
            let mut known: HashMap<FaceId, Known> = HashMap::new();
            let mut readings = Vec::with_capacity(topology.edges.len());
            for edge in &topology.edges {
                let mut faces = edge.faces.clone();
                faces.sort_unstable();
                faces.dedup();
                let path = paths.get(&edge.id).copied().unwrap_or_default();
                let mut points: Vec<Vec3> = path.iter().map(|v| Vec3::from(sample.positions[*v])).collect();
                // A straight edge is drawn from end to end, and its middle tells it from its corners.
                if let [from, to] = points[..] {
                    points.insert(1, (from + to) * 0.5);
                }
                let mut found = Found::default();
                for (place, point) in points.iter().copied().enumerate() {
                    let end = place == 0 || place + 1 == points.len();
                    for face in &faces {
                        // An edge whose faces cannot all be read is not measured.
                        let gap = match keys.get(face).and_then(|key| surfaces.get(*key)) {
                            Some(surface) => known.entry(*face).or_default().find(surface, point, dec)?.0,
                            None => f64::INFINITY,
                        };
                        if end {
                            found.corner(gap, || Place::Point(point));
                        } else {
                            found.face(*face, gap, || Place::Point(point));
                        }
                    }
                }
                readings.push(found.read(edge.id));
            }
            Ok(readings)
        })
        .map_err(|refusal| crate::query_error("edge_gaps", refusal))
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
                    Place::Curve { edge, at } => {
                        self.body().ok().and_then(|body| on_curve(&body.definition().edges[*edge].curve, at, dec))
                    }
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

fn on_curve(curve: &catallax_shapes::Curve, at: &Rational, dec: &Decider) -> Option<Vec3> {
    let point = curve.sample(at, 64, dec).ok()??;
    Some(Vec3::from(point.each_ref().map(|along| along.mid().to_f64_nearest())))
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
        let here = disc.measured_here().unwrap();
        let here = here.iter().max_by(|a, b| a.gap.unwrap().total_cmp(&b.gap.unwrap())).unwrap();
        assert!((here.gap.unwrap() - 0.1).abs() < 1e-3 && here.edge == worst.edge, "{:?}", here.gap);
        assert_eq!(here.cause, GapCause::Corner);
    }
}

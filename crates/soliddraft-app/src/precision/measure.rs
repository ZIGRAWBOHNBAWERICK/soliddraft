//! What Precision measures of a part: how well its faces meet and where they meet worst, and
//! its volume and area with how sure those are. Nothing in the part changes.

use serde::{Deserialize, Serialize};
use soliddraft_kernel_api::{
    BodyAccuracy, BodyId, BodyKind, CurveKind, FaceAccuracy, FaceId, Interrupt, Kernel, MassEstimate, MassProperties,
    Mesh, SurfaceKind, TessellationParams, Topology, Vec3,
};
use soliddraft_model as model;
use std::collections::{BTreeMap, HashMap};

/// The work a bound on the edges of one body may take. What is over is measured only.
const BOUND_WORK: u64 = 4_096;
/// The most places the details list.
const LISTED: usize = 10;

/// A place where a part is off, and by how much.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Place {
    pub mm: f64,
    /// In the part's own frame.
    pub at: [f64; 3],
    pub name: String,
}

/// What was measured of one body.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct BodyReport {
    pub solid: bool,
    /// Its shape is given by a field, which is only as close as its export.
    pub field: bool,
    pub exact: bool,
    /// The places it is off, the worst first. Of an exact body, its fitted faces.
    pub places: Vec<Place>,
    /// No edge is farther than this from its faces, for certain, in millimetres.
    pub at_most_mm: Option<f64>,
    pub edges: usize,
    pub unmeasured: usize,
    pub surfaces: BTreeMap<SurfaceKind, usize>,
    pub curves: BTreeMap<CurveKind, usize>,
    pub mass: Result<MassProperties, String>,
    pub density_kg_m3: Option<f64>,
}

/// What was measured of one part.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct PartReport {
    pub bodies: Vec<BodyReport>,
    /// It has features of its own, whose steps a second method can build.
    pub built_here: bool,
}

/// The build steps a second method built too.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Steps {
    pub confirmed: usize,
    pub solid: usize,
    /// The steps only one method could build.
    pub open: Vec<String>,
}

impl PartReport {
    /// The place it is off most.
    pub fn worst(&self) -> Option<&Place> {
        self.bodies.iter().filter_map(|b| b.places.first()).max_by(|a, b| a.mm.total_cmp(&b.mm))
    }

    /// How far its faces are apart at most, in the bodies that are not exact, or how far off its
    /// fitted faces are, in those that are.
    pub fn most_off(&self, fitted: bool) -> Option<f64> {
        let bodies = self.bodies.iter().filter(|b| b.exact == fitted);
        bodies.filter_map(|b| Some(b.places.first()?.mm)).max_by(f64::total_cmp)
    }

    /// Whether how well its faces meet was measured everywhere.
    pub fn measured_whole(&self) -> bool {
        self.bodies.iter().all(|b| b.exact || b.field || (b.unmeasured == 0 && !b.places.is_empty()))
    }

    /// The bound that holds for the whole part, when every body that is not exact has one.
    pub fn at_most_mm(&self) -> Option<f64> {
        self.bodies.iter().filter(|b| !b.exact).try_fold(0.0_f64, |most, b| Some(most.max(b.at_most_mm?)))
    }

    pub fn unmeasured(&self) -> usize {
        self.bodies.iter().map(|b| b.unmeasured).sum()
    }

    /// Volume and area of all its solids, with how sure they are, or why they are not known.
    pub fn size(&self) -> Result<Size, String> {
        let mut bodies = Vec::new();
        for body in &self.bodies {
            bodies.push(*body.mass.as_ref().map_err(Clone::clone)?);
        }
        Ok(Size::total(bodies.into_iter().map(|m| Size { volume: m.volume, area: m.area, estimate: m.estimate })))
    }
}

/// A volume and an area, in millimetres.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Size {
    pub volume: f64,
    pub area: f64,
    /// Set when they are estimates.
    pub estimate: Option<MassEstimate>,
}

impl Size {
    pub fn total(sizes: impl Iterator<Item = Size>) -> Size {
        let sizes: Vec<Size> = sizes.collect();
        Size {
            volume: sizes.iter().map(|s| s.volume).sum(),
            area: sizes.iter().map(|s| s.area).sum(),
            estimate: MassEstimate::total(sizes.iter().map(|s| (s.volume, s.estimate))),
        }
    }

    /// This many of them.
    pub fn times(self, count: usize) -> Size {
        let n = count as f64;
        Size { volume: self.volume * n, area: self.area * n, ..self }
    }
}

fn stopped(interrupt: &Interrupt) -> Result<(), String> {
    if interrupt.stopped() { Err(super::CANCELLED.into()) } else { Ok(()) }
}

pub(crate) fn part(doc: &model::Document, interrupt: &Interrupt) -> Result<PartReport, String> {
    use model::FeatureStatus::{Blocked, Failed, RepairNeeded};
    let unbuilt = |status: &model::FeatureStatus| matches!(status, Blocked(_) | Failed(_) | RepairNeeded(_));
    if doc.is_dirty() || doc.statuses().iter().any(|(_, status)| unbuilt(status)) {
        return Err("Some of its features are not built. Repair them first.".into());
    }
    let bodies = doc.live_bodies();
    if bodies.is_empty() {
        return Err("It has no body yet.".into());
    }
    interrupt.run(|| {
        let field = doc.active_field().is_some();
        let mut measured = Vec::new();
        for (key, id) in bodies {
            stopped(interrupt)?;
            measured.push(body(doc, key, id, field, interrupt)?);
        }
        let imported = |f: &model::Feature| matches!(f.kind, model::FeatureKind::ImportStep(_));
        Ok(PartReport { bodies: measured, built_here: doc.features().iter().any(|f| !imported(f)) })
    })
}

fn body(doc: &model::Document, key: u32, id: BodyId, field: bool, interrupt: &Interrupt) -> Result<BodyReport, String> {
    let kernel = &**doc.kernel();
    let said = |error: soliddraft_kernel_api::KernelError| crate::geometry_message::for_user(&error.to_string());
    let exact = matches!(kernel.body_accuracy(id).map_err(said)?, BodyAccuracy::Exact);
    let topology = kernel.topology(id).map_err(said)?;
    let (mut places, at_most_mm, unmeasured) = if field {
        (Vec::new(), None, 0)
    } else if exact {
        (fitted(doc, kernel, id, &topology).map_err(said)?, None, 0)
    } else {
        gaps(doc, kernel, id, &topology, interrupt).map_err(said)?
    };
    stopped(interrupt)?;
    places.sort_by(|a, b| b.mm.total_cmp(&a.mm));
    places.truncate(LISTED);
    let (mut surfaces, mut curves) = (BTreeMap::new(), BTreeMap::new());
    topology.faces.iter().for_each(|f| *surfaces.entry(f.surface).or_insert(0) += 1);
    topology.edges.iter().for_each(|e| *curves.entry(e.curve).or_insert(0) += 1);
    let (mass, work) = soliddraft_kernel_catallax::with_request_allowance(crate::measure::MASS_WORK_LIMIT, || {
        kernel.mass_properties(id)
    });
    stopped(interrupt)?;
    let mass = if work.exhausted {
        Err("Its volume and area take too long to calculate.".into())
    } else {
        mass.map_err(|error| crate::measure::mass::refusal(&error.to_string()))
    };
    Ok(BodyReport {
        solid: matches!(kernel.body_kind(id), Ok(BodyKind::Solid)),
        field,
        exact,
        places,
        at_most_mm,
        edges: topology.edges.len(),
        unmeasured,
        surfaces,
        curves,
        mass,
        density_kg_m3: doc.body_material(key, doc.active_configuration()).and_then(|m| m.density_kg_m3),
    })
}

/// The faces of an exact body that stand for a shape no face can hold, with how far off.
fn fitted(
    doc: &model::Document,
    kernel: &dyn Kernel,
    id: BodyId,
    topology: &Topology,
) -> Result<Vec<Place>, soliddraft_kernel_api::KernelError> {
    let fitted = |f: &soliddraft_kernel_api::FaceInfo| match f.accuracy {
        FaceAccuracy::Fitted { max_deviation_mm } => Some(max_deviation_mm),
        _ => None,
    };
    if topology.faces.iter().all(|f| fitted(f).is_none()) {
        return Ok(Vec::new());
    }
    let mesh = kernel.tessellate(id, &TessellationParams::default())?;
    let faces = topology.faces.iter().filter_map(|f| {
        let name = doc.face_label(f.id).map_or_else(|| "A fitted face".into(), |l| l.text);
        // Where on the face it is off most is not known, so a point of it stands for the face.
        let at = on_face(&mesh, f.id, f.centroid).unwrap_or(f.centroid);
        Some(Place { mm: fitted(f)?, at: at.into(), name })
    });
    Ok(faces.collect())
}

/// The point of face `id` near `centre`, which for a bent face is beside it: the middle of a
/// round face is on its axis.
fn on_face(mesh: &Mesh, id: FaceId, centre: Vec3) -> Option<Vec3> {
    let corner = |i: u32| Vec3::from(mesh.positions[i as usize].map(f64::from));
    let triangles = mesh.indices.as_chunks::<3>().0.iter().zip(&mesh.triangle_faces).filter(|(_, f)| **f == id);
    let corners = triangles.flat_map(|(t, _)| t.map(corner));
    corners.min_by(|a, b| a.distance(centre).total_cmp(&b.distance(centre)))
}

type Gaps = (Vec<Place>, Option<f64>, usize);

/// Where the faces of a body that is not exact meet worst, the bound that holds for all its
/// edges, where there is one, and how many could not be measured.
fn gaps(
    doc: &model::Document,
    kernel: &dyn Kernel,
    id: BodyId,
    topology: &Topology,
    interrupt: &Interrupt,
) -> Result<Gaps, soliddraft_kernel_api::KernelError> {
    let gaps = kernel.edge_gaps(id)?;
    let unmeasured =
        topology.edges.len() - gaps.iter().filter(|g| g.gap_mm.is_some()).count().min(topology.edges.len());
    // A bound can be had only of a body built here.
    let bounded: HashMap<_, _> = match kernel.prove_edges(id, BOUND_WORK, interrupt) {
        Ok(run) => run.edges.into_iter().filter_map(|e| Some((e.edge, e.bound_mm?))).collect(),
        Err(_) => HashMap::new(),
    };
    let bounds: Option<Vec<f64>> = topology.edges.iter().map(|e| bounded.get(&e.id).copied()).collect();
    let at_most = bounds.filter(|all| !all.is_empty()).map(|all| all.into_iter().fold(0.0, f64::max));
    let mut found: Vec<_> = gaps.iter().filter_map(|g| Some((g.gap_mm?, g))).collect();
    found.sort_by(|a, b| b.0.total_cmp(&a.0));
    let places = found.into_iter().take(LISTED).map(|(mm, gap)| {
        let faces = topology.edge(gap.edge).map(|e| e.faces.clone()).unwrap_or_default();
        let mut names: Vec<String> = faces.iter().filter_map(|f| Some(doc.face_label(*f)?.text)).collect();
        names.dedup();
        let name = match names.as_slice() {
            [a, b, ..] => format!("The edge between {a} and {b}"),
            [a] => format!("An edge of {a}"),
            [] => "An edge".into(),
        };
        Place { mm, at: gap.at.into(), name }
    });
    Ok((places.collect(), at_most, unmeasured))
}

/// Builds the part's steps a second way, and says which came out both ways.
pub(crate) fn steps(doc: &model::Document) -> Result<Steps, String> {
    let report = doc.independent_check().map_err(|error| crate::geometry_message::for_user(&error))?;
    let solid: Vec<_> = report.steps.iter().filter(|step| !step.reference).collect();
    let both = |step: &&&soliddraft_kernel_api::IndependentStep| step.boundary_built && step.field_built;
    let confirmed = solid.iter().filter(both).count();
    let open = solid.iter().filter(|step| !both(step)).map(|step| step.step.clone()).collect();
    Ok(Steps { confirmed, solid: solid.len(), open })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::{Command, Document, ExtrudeParams, ProfileKind};

    #[test]
    fn the_place_of_a_round_face_is_on_it_and_not_on_its_axis() {
        let mut doc = Document::new("Pin", crate::startup::kernel());
        let params =
            ExtrudeParams { profile: ProfileKind::Circle { diameter: 20.0 }, depth: 6.0, ..Default::default() };
        doc.apply(Command::AddExtrude { params, via_assistant: false }).unwrap();
        let (kernel, body) = (doc.kernel().clone(), doc.model().body().unwrap());
        let topology = kernel.topology(body).unwrap();
        let round = topology.faces.iter().find(|f| f.surface == SurfaceKind::Cylinder).unwrap();
        assert!(round.centroid.x.hypot(round.centroid.y) < 1e-6);
        let mesh = kernel.tessellate(body, &TessellationParams::default()).unwrap();
        let at = on_face(&mesh, round.id, round.centroid).unwrap();
        assert!((at.x.hypot(at.y) - 10.0).abs() < 1e-4, "{at:?}");
    }
}

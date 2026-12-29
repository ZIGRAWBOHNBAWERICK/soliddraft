//! What is wrong with a robot model before a simulator finds it: parts that overlap at
//! the start, impossible or missing inertia, a unit or scale slip, and collision shapes
//! that start inside each other. Each finding is one sentence.

use std::collections::{BTreeSet, HashSet};

use glam::{DMat4, DQuat, DVec3};
use parry3d::math::{Pose, Rotation, Vector};
use parry3d::query::contact;
use parry3d::shape::{Ball, ConvexPolyhedron, Cuboid, Cylinder, SharedShape};
use serde::Serialize;
use soliddraft_assembly::AssemblyDocument;
use soliddraft_assembly::interference::{CheckRequest, CheckScope, Outcome, PairResult};

use super::{Articulation, ExportMesh, LinkPart, Shape};

/// A link this long, millimetres, is more likely a unit slip than a machine.
const LONGEST: f64 = 20_000.0;
/// A link this short, millimetres, likewise.
const SHORTEST: f64 = 0.5;
/// The densities materials have, kg/m³, from aerogel to beyond osmium.
const DENSITIES: [f64; 2] = [10.0, 25_000.0];
/// How far, millimetres, two bounding boxes share before their parts can share volume.
const SHARED: f64 = 1e-3;
/// How deep, millimetres, two collision shapes overlap before it is more than touching.
const DEEP: f64 = 0.05;

/// How bad a finding is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    /// A simulator will refuse or misbehave.
    Error,
    /// Worth a look.
    Warning,
}

/// One finding.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Finding {
    /// How bad.
    pub level: Level,
    /// What, in words.
    pub text: String,
    /// Why, in the words of whatever refused, when something did.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

impl Finding {
    pub(crate) fn error(text: String) -> Finding {
        Finding { level: Level::Error, text, why: None }
    }

    pub(crate) fn warning(text: String) -> Finding {
        Finding { level: Level::Warning, text, why: None }
    }

    /// The finding with the reason it was given.
    pub(crate) fn because(self, why: String) -> Finding {
        Finding { why: Some(why), ..self }
    }

    /// As a report line.
    pub fn line(&self) -> String {
        let level = match self.level {
            Level::Error => "Error",
            Level::Warning => "Warning",
        };
        match &self.why {
            Some(why) => format!("{level}: {}: {why}", self.text),
            None => format!("{level}: {}", self.text),
        }
    }
}

/// The eigenvalues of a symmetric matrix, largest first, and their unit eigenvectors, by
/// Jacobi rotations.
pub fn principal(mut m: [[f64; 3]; 3]) -> ([f64; 3], [DVec3; 3]) {
    let mut v = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    let scale = m.iter().flatten().fold(0.0_f64, |a, b| a.max(b.abs()));
    for _ in 0..64 {
        let (p, q) = [(0, 1), (0, 2), (1, 2)]
            .into_iter()
            .max_by(|a, b| m[a.0][a.1].abs().total_cmp(&m[b.0][b.1].abs()))
            .expect("three pairs");
        if m[p][q].abs() <= scale * 1e-14 {
            break;
        }
        let theta = 0.5 * (2.0 * m[p][q]).atan2(m[q][q] - m[p][p]);
        let (s, c) = theta.sin_cos();
        for row in &mut m {
            (row[p], row[q]) = (c * row[p] - s * row[q], s * row[p] + c * row[q]);
        }
        let (a, b) = (m[p], m[q]);
        for k in 0..3 {
            (m[p][k], m[q][k]) = (c * a[k] - s * b[k], s * a[k] + c * b[k]);
        }
        for row in &mut v {
            (row[p], row[q]) = (c * row[p] - s * row[q], s * row[p] + c * row[q]);
        }
    }
    let mut order = [0, 1, 2];
    order.sort_by(|&a, &b| m[b][b].total_cmp(&m[a][a]));
    let values = order.map(|i| m[i][i]);
    let vectors = order.map(|i| DVec3::new(v[0][i], v[1][i], v[2][i]));
    (values, vectors)
}

/// A link's mesh points in its frame.
fn points(a: &Articulation, link: usize) -> Vec<DVec3> {
    a.links[link]
        .parts
        .iter()
        .flat_map(|p| a.meshes[p.mesh].positions.iter().map(|q| p.visual.transform_point3(*q)))
        .collect()
}

/// Mass, inertia and size, link by link.
fn links(a: &Articulation, out: &mut Vec<Finding>) {
    for (k, link) in a.links.iter().enumerate().skip(1) {
        let name = &link.name;
        let points = points(a, k);
        let Some(first) = points.first().copied() else { continue };
        let (lo, hi) = points.iter().fold((first, first), |(l, h), p| (l.min(*p), h.max(*p)));
        let across = (hi - lo).max_element();
        if across > LONGEST {
            out.push(Finding::warning(format!("{name} is {:.1} m across: check the units", across / 1000.0)));
        } else if across < SHORTEST {
            out.push(Finding::warning(format!("{name} is {across:.3} mm across: check the units")));
        }
        let Some(i) = &link.inertial else { continue };
        if !(i.mass_kg > 0.0 && i.mass_kg.without_mark().is_finite()) {
            let mass = i.mass_kg;
            out.push(Finding::error(format!("{name} has a mass of {} kg{}", mass.without_mark(), mass.mark())));
            continue;
        }
        let density = i.mass_kg / (i.volume_mm3 * 1e-9);
        if !(DENSITIES[0]..=DENSITIES[1]).contains(&density) {
            let density = density.text(3, "kg/m³");
            out.push(Finding::warning(format!("{name} has a density of {density}: check the units of its material")));
        }
        let ([most, middle, least], _) = principal(i.inertia_kg_mm2);
        // No principal moment may be zero or exceed the other two together.
        if !(least > 0.0 && most.is_finite() && most <= (middle + least) * (1.0 + 1e-6)) {
            out.push(Finding::error(format!(
                "{name} has an impossible inertia: principal moments {most:.6}, {middle:.6} and {least:.6} kg·mm²"
            )));
            continue;
        }
        // All its mass at its farthest point would give no more than this.
        let centre = DVec3::from_array(i.centre_mm);
        let reach = points.iter().map(|p| p.distance_squared(centre)).fold(0.0, f64::max);
        if most > i.mass_kg * reach * (1.0 + 1e-3) {
            out.push(Finding::error(format!("{name} has more inertia than its size allows: check the units")));
        }
    }
}

/// The pairs of parts in different links whose bounding boxes share volume: the others
/// cannot overlap.
fn near(a: &Articulation) -> Vec<[(usize, &LinkPart); 2]> {
    let boxed: Vec<(usize, &LinkPart, DVec3, DVec3)> = a
        .links
        .iter()
        .enumerate()
        .flat_map(|(i, link)| {
            link.parts.iter().map(move |part| {
                let at = link.frame * part.visual;
                let (lo, hi) = a.meshes[part.mesh].positions.iter().fold((DVec3::MAX, DVec3::MIN), |(lo, hi), p| {
                    let p = at.transform_point3(*p);
                    (lo.min(p), hi.max(p))
                });
                (i, part, lo, hi)
            })
        })
        .collect();
    let mut out = Vec::new();
    for (n, (i, one, lo, hi)) in boxed.iter().enumerate() {
        for (j, other, from, to) in &boxed[n + 1..] {
            if i != j && (hi.min(*to) - lo.max(*from)).min_element() > SHARED {
                out.push([(*i, *one), (*j, *other)]);
            }
        }
    }
    out
}

/// What a checked pair of parts in different links says: that they overlap, or that
/// whether they do could not be decided.
fn overlap(pair: &PairResult, [one, other]: [&str; 2], [i, j]: [&str; 2]) -> Option<Finding> {
    let undecided = pair.outcome == Outcome::TouchingOrUndecided
        && (pair.overlap_mm3.is_none()
            || pair.exact_refused.iter().any(|r| r.code == "body-relation.overlap-undecided"));
    if pair.outcome == Outcome::Interferes {
        Some(Finding::error(format!("{one} and {other} overlap at the start, in the links {i} and {j}")))
    } else {
        undecided.then(|| {
            Finding::warning(format!(
                "whether {one} and {other} overlap at the start is undecided, in the links {i} and {j}"
            ))
        })
    }
}

/// Parts of different links that share volume where they start, by the exact check.
fn overlaps(doc: &mut AssemblyDocument, a: &Articulation, out: &mut Vec<Finding>) {
    // The check reads the assembled positions and leaves the view assembled.
    let exploded = doc.is_exploded();
    let mut unchecked = BTreeSet::new();
    for [(i, one), (j, other)] in near(a) {
        let request = CheckRequest {
            scope: CheckScope::Occurrences(vec![one.path.clone(), other.path.clone()]),
            include_hidden: true,
            outcome_only: true,
            ..CheckRequest::default()
        };
        match doc.check_interference(&request) {
            Ok(report) => {
                let parts = [one.name.as_str(), other.name.as_str()];
                let links = [a.links[i].name.as_str(), a.links[j].name.as_str()];
                out.extend(report.results.iter().find_map(|pair| overlap(pair, parts, links)));
                unchecked.extend(report.skipped.into_iter().map(|s| s.label));
            }
            Err(_) => unchecked.extend([one.name.clone(), other.name.clone()]),
        }
    }
    if exploded && let Err(e) = doc.set_exploded(true) {
        out.push(Finding::warning(format!("the exploded view could not be shown again: {e}")));
    }
    if !unchecked.is_empty() {
        let names = unchecked.into_iter().collect::<Vec<_>>().join(", ");
        out.push(Finding::warning(format!("whether these overlap at the start is unknown: {names}")));
    }
}

/// Where a shape sits in its link, as the overlap test takes it, and the shape.
fn placed(shape: &Shape, part: DMat4, hulls: &[ExportMesh]) -> Option<(Pose, SharedShape)> {
    let pose = |m: DMat4| {
        let (_, q, t) = m.to_scale_rotation_translation();
        let q = q.as_quat();
        Pose::from_parts(Vector::from_array(t.as_vec3().to_array()), Rotation::from_xyzw(q.x, q.y, q.z, q.w))
    };
    Some(match shape {
        Shape::Box { pose: at, size } => {
            let half = DVec3::from_array(*size).as_vec3() * 0.5;
            (pose(part * at.matrix()), SharedShape::new(Cuboid::new(Vector::from_array(half.to_array()))))
        }
        Shape::Cylinder { pose: at, radius, length } => {
            // The test's cylinders stand along Y.
            let stand = DMat4::from_quat(DQuat::from_rotation_arc(DVec3::Y, DVec3::Z));
            let shape = Cylinder::new((*length * 0.5) as f32, *radius as f32);
            (pose(part * at.matrix() * stand), SharedShape::new(shape))
        }
        Shape::Sphere { pose: at, radius } => (pose(part * at.matrix()), SharedShape::new(Ball::new(*radius as f32))),
        Shape::Convex { mesh } => {
            let mesh = &hulls[*mesh];
            let points = mesh.positions.iter().map(|p| Vector::from_array(p.as_vec3().to_array())).collect::<Vec<_>>();
            (pose(part), SharedShape::new(ConvexPolyhedron::from_convex_mesh(points, &mesh.triangles)?))
        }
    })
}

/// Collision shapes of links no joint ties that start inside each other: a simulator
/// throws such links apart. It leaves jointed neighbours alone.
fn collisions(a: &Articulation, out: &mut Vec<Finding>) {
    let jointed: HashSet<[usize; 2]> =
        a.joints.iter().chain(&a.loops).map(|j| [j.parent.min(j.child), j.parent.max(j.child)]).collect();
    let shapes: Vec<Vec<(Pose, SharedShape)>> = a
        .links
        .iter()
        .map(|l| {
            let parts = l.parts.iter();
            parts
                .flat_map(|p| p.collision.shapes.iter().filter_map(|s| placed(s, l.frame * p.visual, &a.hulls)))
                .collect()
        })
        .collect();
    for i in 1..a.links.len() {
        for j in i + 1..a.links.len() {
            if jointed.contains(&[i, j]) {
                continue;
            }
            let inside = shapes[i].iter().any(|(at, one)| {
                shapes[j].iter().any(|(by, other)| {
                    contact(at, &**one, by, &**other, 0.0).is_ok_and(|c| c.is_some_and(|c| f64::from(c.dist) < -DEEP))
                })
            });
            if inside {
                out.push(Finding::warning(format!(
                    "the collision shapes of {} and {} overlap at the start: choose closer shapes",
                    a.links[i].name, a.links[j].name
                )));
            }
        }
    }
}

/// Checks `a`, the articulation of `doc`, and adds what it finds.
pub(crate) fn run(doc: &mut AssemblyDocument, a: &mut Articulation) {
    let mut found = Vec::new();
    links(a, &mut found);
    overlaps(doc, a, &mut found);
    collisions(a, &mut found);
    for (joint, closes) in a.joints.iter().map(|j| (j, false)).chain(a.loops.iter().map(|j| (j, true))) {
        if let super::JointMotion::Unnamed { freedoms } = joint.motion {
            let (mates, child) = (joint.mates.join(", "), &a.links[joint.child].name);
            let then = if closes {
                format!("the joint between {} and {child} is left out", a.links[joint.parent].name)
            } else {
                format!("{child} is held fixed")
            };
            found.push(Finding::warning(format!("{mates} leave {freedoms} freedoms that no joint names, so {then}")));
        }
    }
    a.checks.extend(found);
}

#[cfg(test)]
mod tests {
    use soliddraft_assembly::OccurrencePath;
    use soliddraft_assembly::interference::{DistanceBounds, Outcome, PairResult};
    use soliddraft_kernel_api::{BodyQueryRefusal, Certainty, Measurement};

    use glam::DVec3;

    use super::{links, overlap};
    use crate::export::tests::robot;
    use crate::export::{Inertial, JointMotion};

    #[test]
    fn impossible_inertia_and_unit_slips_are_named() {
        // An aluminium cube of 10 mm: 2.7 g, and m (a² + a²) / 12 = 0.045 kg·mm² about each axis.
        let said = |side: f64, mass: f64, moments: [f64; 3]| {
            let mut a = robot(&[("part", JointMotion::Fixed, 0)]);
            a.meshes[0].positions = (0..8)
                .map(|i| DVec3::from_array([i & 1, i >> 1 & 1, i >> 2].map(|b| (f64::from(b) - 0.5) * side)))
                .collect();
            let mut inertia = [[0.0; 3]; 3];
            (0..3).for_each(|i| inertia[i][i] = moments[i]);
            a.links[1].inertial = Some(Inertial {
                mass_kg: mass.into(),
                volume_mm3: side.powi(3).into(),
                centre_mm: [0.0; 3],
                inertia_kg_mm2: inertia,
            });
            let mut out = Vec::new();
            links(&a, &mut out);
            out.iter().map(|f| f.text.clone()).collect::<Vec<_>>().join("; ")
        };
        assert_eq!(said(10.0, 0.0027, [0.045; 3]), "");
        // One moment above the other two together.
        assert!(said(10.0, 0.0027, [0.09, 0.04, 0.04]).contains("impossible inertia"));
        assert!(said(10.0, 0.0, [0.045; 3]).contains("has a mass of 0 kg"));
        // Grams taken for kilograms, and square millimetres for square metres.
        assert!(said(10.0, 2.7, [45.0; 3]).contains("density"));
        assert!(said(10.0, 0.0027, [45.0; 3]).contains("more inertia than its size allows"));
        // Metres taken for millimetres, and the other way round.
        assert!(said(30_000.0, 7.3e4, [1.0e13; 3]).contains("m across: check the units"));
        assert!(said(0.01, 2.7e-12, [4.5e-17; 3]).contains("mm across: check the units"));
    }

    #[test]
    fn an_overlap_that_cannot_be_decided_is_said() {
        let mut pair = PairResult {
            a: OccurrencePath::root(),
            b: OccurrencePath::root(),
            a_label: String::new(),
            b_label: String::new(),
            outcome: Outcome::TouchingOrUndecided,
            clearance: None,
            distance: DistanceBounds { lo: 0.0, hi: None },
            witness: None,
            faces: Vec::new(),
            contact: Vec::new(),
            depth_mm: None,
            overlap_mm3: None,
            contact_faces: None,
            exact_refused: Vec::new(),
            by_tolerance: false,
            about: false,
            why: String::new(),
        };
        let said = |pair: &PairResult| overlap(pair, ["pin", "bush"], ["arm", "base"]).map(|f| f.text);
        // The exact comparison was not made at all.
        assert!(said(&pair).is_some_and(|t| t.contains("undecided")));
        // It was made, and its volume takes in both nothing and something.
        pair.overlap_mm3 = Some(Measurement { value: 0.0, lo: 0.0, hi: 1.0, certainty: Certainty::Bounded });
        pair.exact_refused = vec![BodyQueryRefusal {
            query: "Overlap volume".into(),
            code: "body-relation.overlap-undecided".into(),
            message: String::new(),
        }];
        assert!(said(&pair).is_some_and(|t| t.contains("undecided")));
        // No overlap is proven, though the meshes come close: nothing to say.
        pair.exact_refused.clear();
        assert_eq!(said(&pair), None);
    }
}

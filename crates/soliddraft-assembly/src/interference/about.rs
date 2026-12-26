//! Parts that are not exact in a check: imported ones whose faces meet only to within a
//! tolerance, and ones a feature built within a stated one.
//!
//! The kernel gives such a part a mesh and how far that mesh was found to stray from its
//! faces. That distance stands where an exact part's chord bound does, so the comparison is
//! the same one. It is measured at points and proven nowhere, so what is said of a pair with
//! such a part in it is "about", and nothing finer can be asked: where the meshes come within
//! what they may stray, the parts touch as far as anyone can tell.

use std::collections::HashMap;

use glam::DVec3;
use soliddraft_kernel_api::Mesh;

use super::geometry::Solid;
use super::{ClearanceOutcome, DistanceBounds, Outcome, PairResult, certified, mm, point_text};

/// How far a mesh is taken to stray where it could not be measured, in millimetres: five
/// times what the screen asks for.
pub(super) const UNMEASURED_MM: f64 = 0.05;

/// Whether the mesh closes: every side of a triangle is another's the other way round.
pub(super) fn closes(mesh: &Mesh) -> bool {
    let mut corners: HashMap<[u32; 3], u32> = HashMap::new();
    let ids: Vec<u32> = mesh
        .positions
        .iter()
        .map(|p| {
            let next = corners.len() as u32;
            // Zero has two signs.
            *corners.entry(p.map(|v| (v + 0.0).to_bits())).or_insert(next)
        })
        .collect();
    let mut sides: HashMap<[u32; 2], i32> = HashMap::new();
    for t in mesh.indices.as_chunks::<3>().0 {
        let [a, b, c] = t.map(|i| ids[i as usize]);
        for [from, to] in [[a, b], [b, c], [c, a]] {
            *sides.entry([from.min(to), from.max(to)]).or_default() += if from < to { 1 } else { -1 };
        }
    }
    !sides.is_empty() && sides.values().all(|n| *n == 0)
}

/// A point of the surfaces `sheet` that is inside `solid`, deeper than the meshes may stray.
fn pierced(sheet: &Solid, solid: &Solid) -> Option<DVec3> {
    let reach = certified::add_up(sheet.slack(), solid.slack()) / solid.coarsest().max(f64::MIN_POSITIVE);
    (0..sheet.count() as u32).find_map(|t| {
        let [a, b, c] = sheet.triangle(t);
        [(a + b + c) / 3.0, a, b, c]
            .into_iter()
            .find(|p| solid.contains(*p) == Some(true) && solid.is_clear_of(*p, reach))
    })
}

/// Settles what [`super::compare`] left open of a pair with a part that is not exact, and
/// says that all of it is about.
pub(super) fn settle(result: &mut PairResult, a: &Solid, b: &Solid, clearance: Option<f64>) {
    result.about = true;
    let margin = certified::add_up(a.slack(), b.slack());
    let hollow = a.hollow || b.hollow;
    if result.outcome == Outcome::TouchingOrUndecided {
        let through = match (a.hollow, b.hollow) {
            (true, false) => pierced(a, b),
            (false, true) => pierced(b, a),
            _ => None,
        };
        let lies_in = |s: &Solid, other: &Solid| {
            s.pieces().iter().any(|t| other.contains(s.triangle(*t)[0]) == Some(true))
                && super::geometry::apart(a, b, margin)
        };
        if let Some(point) = through {
            result.outcome = Outcome::Interferes;
            result.witness = Some(point.to_array());
            result.why =
                format!("The surfaces of one part pass through the other at {}.", point_text(point.to_array()));
        } else if lies_in(a, b) || lies_in(b, a) {
            result.outcome = Outcome::Interferes;
            result.why = "One part lies inside the other.".into();
        } else if result.distance.hi.is_some() {
            result.outcome = Outcome::Touching;
            result.why = if hollow {
                format!(
                    "They meet, to within about {}. One of them is surfaces, so no overlap can be measured.",
                    mm(margin)
                )
            } else {
                format!("They touch, to within about {}.", mm(margin))
            };
        }
        if result.outcome == Outcome::Interferes {
            result.distance = DistanceBounds { lo: 0.0, hi: Some(0.0) };
        }
    }
    if let (Some(asked), Some(ClearanceOutcome::Undecided)) = (clearance, result.clearance) {
        // The meshes' own distance is the best there is.
        let Some(apart) = result.distance.hi.map(|hi| (hi - margin).max(0.0)) else { return };
        let below = matches!(result.outcome, Outcome::Interferes | Outcome::Touching) || apart <= asked;
        result.clearance = Some(if below { ClearanceOutcome::Below } else { ClearanceOutcome::Met });
        if result.outcome == Outcome::Clear {
            result.why = format!("They are about {} apart.", mm(apart));
        }
    }
}

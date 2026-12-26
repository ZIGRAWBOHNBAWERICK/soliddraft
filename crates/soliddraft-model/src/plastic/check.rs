//! The draft check: which faces of the part leave the mould along the pull.
//!
//! The pull is the parting plane's normal. Every face is asked how far its own surface leans
//! from it, and passes when it leans by the set angle all over. It does not ask which way: the
//! walls of a cavity leave one half of the mould and the outside the other, and telling a
//! wrong lean from a right one takes knowing which half reaches each face. The answer says so.
//!
//! The slope says nothing of what stands in a face's way. The catch of a snap hook is square
//! to the pull and still cannot leave the mould, since it looks back at the part it stands on,
//! so catches are listed for what they are, in every copy a pattern or a mirror makes.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use soliddraft_kernel_api::slopes::FaceSlope;
use soliddraft_kernel_api::{BodyId, FaceId, FaceRole, Origin, Vec3};

use super::PlasticPart;
use crate::document::Document;
use crate::feature::FeatureKind;
use crate::reference::{Generator, NamedFace};

/// A face passes at the set angle, not only above it. The angle is read from the built
/// surface, which can differ from the angle asked for in the 16th digit, from a solved sketch
/// in about the 10th and from a STEP file by its last decimals. This many degrees, a hundredth
/// of the last digit shown, covers them: 0.0002 mm over a metre.
pub const AT_ANGLE: f64 = 1e-5;
/// The same for a face read from its display facets.
const AT_ANGLE_ESTIMATED: f64 = 0.01;
/// A face square to the pull, in degrees from it.
const SQUARE: f64 = 90.0 - 1e-6;
/// What the check leaves out, for people.
pub const NOT_CHECKED: &str = "It reads how far each face leans, not which way, so a wall that narrows toward the wrong \
                               half passes. It does not look for places the mould cannot reach.";

/// What the check says of one face.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    /// It leans by the set angle or more.
    Passes,
    /// It leans by less somewhere.
    TooSteep,
    /// The catch of a snap hook. It looks back at the part, so the mould needs a slide or a
    /// window to form it.
    Catch,
}

/// One face of the part.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CheckedFace {
    /// The body it belongs to.
    pub body: BodyId,
    /// The face.
    pub face: FaceId,
    /// Its name for people.
    pub name: String,
    /// The least it leans from the pull anywhere, in degrees.
    pub angle: f64,
    /// Square to the pull, so it needs no draft.
    pub square: bool,
    /// The angle is read from the display, not from the surface.
    pub estimated: bool,
    /// What the check says.
    pub verdict: Verdict,
}

/// The check of every face at one angle.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DraftCheck {
    /// The angle asked for, in degrees.
    pub angle: f64,
    /// The pull direction.
    pub pull: Vec3,
    /// Every face, by body and then in the body's own order.
    pub faces: Vec<CheckedFace>,
}

impl DraftCheck {
    /// The faces to look at: too steep, or the catch of a snap hook.
    pub fn listed(&self) -> impl Iterator<Item = &CheckedFace> {
        self.faces.iter().filter(|f| f.verdict != Verdict::Passes)
    }

    /// The faces that need draft: all but those square to the pull.
    pub fn sloped(&self) -> impl Iterator<Item = &CheckedFace> {
        self.faces.iter().filter(|f| !f.square)
    }

    /// The result in one line.
    pub fn summary(&self) -> String {
        let count = |verdict| self.faces.iter().filter(|f| f.verdict == verdict).count();
        let (steep, catches) = (count(Verdict::TooSteep), count(Verdict::Catch));
        let sloped = self.sloped().count();
        let faces = |n: usize| if n == 1 { "1 face".to_owned() } else { format!("{n} faces") };
        let mut text = if steep == 0 {
            format!("All {} that need draft have {}° or more.", faces(sloped), self.angle)
        } else {
            format!("{steep} of {} that need draft have less than {}°.", faces(sloped), self.angle)
        };
        match catches {
            0 => {}
            1 => text.push_str(" 1 snap hook catch needs a slide or a window in the mould."),
            n => text.push_str(&format!(" {n} snap hook catches need a slide or a window in the mould.")),
        }
        text.push_str(" It does not tell which way they lean.");
        text
    }
}

fn verdict(slope: &FaceSlope, angle: f64) -> Verdict {
    let near = if slope.exact { AT_ANGLE } else { AT_ANGLE_ESTIMATED };
    if slope.smallest() >= angle - near { Verdict::Passes } else { Verdict::TooSteep }
}

impl Document {
    /// Checks the draft of every face of the part at `angle` degrees, or at the part's own
    /// draft. An error says why there is nothing to check.
    pub fn check_draft(&self, angle: Option<f64>) -> Result<DraftCheck, String> {
        let (id, parting) = self.parting().ok_or("Add a parting plane first. It says which way the mould opens.")?;
        let plane = self.reference_plane(id).ok_or("The parting plane is not built. Repair it first.")?;
        let angle = angle.unwrap_or(parting.draft_deg);
        if !(angle.is_finite() && (0.0..90.0).contains(&angle)) {
            return Err("Choose an angle from 0° to under 90°.".into());
        }
        let bodies = self.live_bodies();
        if bodies.is_empty() {
            return Err("There is no body to check.".into());
        }
        let catches = self.catch_faces();
        let mut faces = Vec::new();
        for (_, body) in bodies {
            let slopes = self.kernel.face_slopes(body, plane.normal).map_err(crate::evaluate::feature_error)?;
            let names: BTreeMap<FaceId, String> =
                self.face_labels(body).into_iter().filter_map(|(id, label)| Some((id, label?.text))).collect();
            faces.extend(slopes.iter().map(|slope| CheckedFace {
                body,
                face: slope.face,
                name: names.get(&slope.face).cloned().unwrap_or_else(|| "Face".into()),
                angle: slope.smallest(),
                square: slope.smallest() >= SQUARE,
                estimated: !slope.exact,
                verdict: if catches.contains(&slope.face) { Verdict::Catch } else { verdict(slope, angle) },
            }));
        }
        Ok(DraftCheck { angle, pull: plane.normal, faces })
    }

    /// The faces that are the catches of snap hooks, in every body from the first hook on. A
    /// face keeps its id through later features, and a copy names the face it copies.
    fn catch_faces(&self) -> BTreeSet<FaceId> {
        let mut catches = BTreeSet::new();
        let is_catch =
            |named: &&NamedFace| matches!(named.generator, Generator::Plastic { part: PlasticPart::Catch, .. });
        for feature in self.features() {
            let made: Vec<&Origin> =
                self.generated_faces(feature.id).iter().filter(is_catch).map(|n| &n.origin).collect();
            let copies =
                !catches.is_empty() && matches!(feature.kind, FeatureKind::Pattern(_) | FeatureKind::Mirror(_));
            if made.is_empty() && !copies {
                continue;
            }
            let Some(topology) = self.body_after(feature.id).and_then(|body| self.view_of(body).ok()) else { continue };
            let found = topology.faces.iter().filter(|face| {
                face.origins.iter().any(|origin| {
                    made.contains(&origin)
                        || matches!(origin.role, FaceRole::Copy { face, .. } if catches.contains(&face))
                })
            });
            let found: Vec<FaceId> = found.map(|face| face.id).collect();
            catches.extend(found);
        }
        catches
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_face_at_the_set_angle_passes() {
        let at = |degrees: f64, exact| {
            let slope = FaceSlope { face: FaceId::from_raw(1), least: -degrees, most: -degrees, exact };
            verdict(&slope, 1.0)
        };
        assert_eq!(
            (at(1.0, true), at(1.0 - 1e-13, true), at(0.9999, true)),
            (Verdict::Passes, Verdict::Passes, Verdict::TooSteep)
        );
        assert_eq!((at(0.995, false), at(0.98, false)), (Verdict::Passes, Verdict::TooSteep));
    }
}

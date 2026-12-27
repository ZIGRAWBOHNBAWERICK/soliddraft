//! Refine mesh results through the pinned exact solids, never their display copies.

use std::sync::{Arc, Mutex};

use soliddraft_kernel_api::{BodyQueryRefusal, BodyRelation, KernelError, PlacedBody};

use super::geometry::Solid;
use super::material::{PlacedMaterial, Related, relation, widest};
use super::{
    AssemblyDocument, ClearanceOutcome, DEFAULT_CHORD_MM, DistanceBounds, DocRef, Entry, ExactContactFaces, Outcome,
    PairResult, Placed, depth,
};

fn unavailable(error: KernelError) -> BodyQueryRefusal {
    let budget = error.to_string().contains("budget") || error.to_string().contains("work-limit");
    BodyQueryRefusal {
        query: "Exact body comparison".into(),
        code: if budget { "numbers.operation-budget" } else { "body-relation.unavailable" }.into(),
        message: if budget {
            "The exact body comparison reached its calculation limit."
        } else {
            "The exact body comparison is unavailable for these parts. Their saved solids could not be compared."
        }
        .into(),
    }
}

fn describe_undecided_clearance(result: &mut PairResult) {
    if result.outcome == Outcome::Clear && result.clearance == Some(ClearanceOutcome::Undecided) {
        result.why = "The parts are separated, but the exact clearance is undecided.".into();
    }
}

/// The chord bound of the meshes an overlap thinner than the usual ones leave open is measured on.
const THIN_CHORD_MM: f64 = 0.001;
/// Parts with more triangles than this in their usual meshes are not meshed that finely.
const THIN_TRIANGLES: usize = 20_000;

impl AssemblyDocument {
    /// How deep a pair that interferes is into each other: the width of the largest ball in what
    /// they share, whose `volume` is at most that when it is known. A thin overlap is measured on
    /// finer meshes, where the parts allow them, and one too thin for those by its volume alone:
    /// parts that touch, turned in space, share a little by the rounding of the turn. `sharing` are
    /// the pairs of their bodies that may share material, when that was settled.
    pub(super) fn measured(
        &mut self,
        a: (&Entry, &Placed),
        b: (&Entry, &Placed),
        thin: bool,
        volume: Option<f64>,
        sharing: Option<&[[usize; 2]]>,
    ) -> Option<DistanceBounds> {
        let most = volume.map_or(f64::INFINITY, depth::ball_of);
        if most <= 2.0 * THIN_CHORD_MM {
            return Some(DistanceBounds { lo: 0.0, hi: Some(most) });
        }
        let few = |p: &Placed| p.deep().iter().map(|s| s.count()).sum::<usize>() <= THIN_TRIANGLES;
        let mut finer = |(entry, placed): (&Entry, &Placed)| {
            let mesh = self.certified_mesh(&placed.source, THIN_CHORD_MM).ok()??;
            let at = self.checked_world(entry.row);
            Some(mesh.solids().iter().map(|solid| solid.placed(&at)).collect::<Vec<Solid>>())
        };
        let fine = if thin && few(a.1) && few(b.1) { finer(a).zip(finer(b)) } else { None };
        match &fine {
            Some((a, b)) => widest(&a.iter().collect::<Vec<_>>(), &b.iter().collect::<Vec<_>>(), sharing, most),
            None => widest(&a.1.deep(), &b.1.deep(), sharing, most),
        }
    }

    /// What the exact solids of a pair say of each other.
    pub(super) fn exact_relation(
        &mut self,
        a: (&Entry, &DocRef),
        b: (&Entry, &DocRef),
        clearance: Option<f64>,
    ) -> Result<ExactRelation, BodyQueryRefusal> {
        let mut part = |(entry, source): (&Entry, &DocRef)| {
            let document = self.proof_part(source).map_err(|_| unavailable(KernelError::Unavailable(String::new())))?;
            let part = document.lock().expect("the part lock");
            let kernel = part.kernel().clone();
            let bodies = part.solid_bodies();
            drop(part);
            if bodies.is_empty() {
                return Err(unavailable(KernelError::Unavailable(String::new())));
            }
            // The boxes its usual mesh gives its bodies, which say which of them can meet.
            let mesh = self.certified_mesh(source, DEFAULT_CHORD_MM).ok().flatten();
            let at = self.checked_world(entry.row);
            let placed = bodies.into_iter().map(|body| PlacedMaterial {
                body: PlacedBody { body, translation: at.translation.to_array(), rotation: at.rotation.to_array() },
                within: mesh.as_ref().and_then(|mesh| mesh.body_box(body, &at)),
            });
            Ok::<_, BodyQueryRefusal>((kernel, placed.collect::<Vec<_>>(), document))
        };
        let (ka, pa, ra) = part(a)?;
        let (kb, pb, rb) = part(b)?;
        if !Arc::ptr_eq(&ka, &kb) {
            return Err(unavailable(KernelError::Unavailable(String::new())));
        }
        let Related { relation, refused, sharing } = relation(&*ka, &pa, &pb, clearance).map_err(unavailable)?;
        Ok(ExactRelation { relation, refused, sharing, parts: [ra, rb] })
    }
}

/// What the exact solids of a pair say of each other, and the parts it was asked of.
pub(super) struct ExactRelation {
    relation: BodyRelation,
    /// What some of their bodies were not told of, though others were.
    refused: Vec<BodyQueryRefusal>,
    /// The pairs of their bodies that may share material, by place in each part.
    pub(super) sharing: Vec<[usize; 2]>,
    parts: [Arc<Mutex<soliddraft_model::Document>>; 2],
}

impl ExactRelation {
    /// Whether the parts share material, once that is settled.
    pub(super) fn overlaps(&self) -> Option<bool> {
        self.relation.overlap.as_ref().ok()?.positive
    }
}

/// Settles in `result` what the exact solids say of its pair.
pub(super) fn refine(result: &mut PairResult, said: Result<ExactRelation, BodyQueryRefusal>, clearance: Option<f64>) {
    let ExactRelation { relation, refused, sharing: _, parts: [a, b] } = match said {
        Ok(answer) => answer,
        Err(r) => {
            result.exact_refused.push(r);
            describe_undecided_clearance(result);
            return;
        }
    };
    result.exact_refused.extend(refused);
    let BodyRelation { overlap, contact, gap } = relation;
    let positive = match overlap {
        Ok(v) => {
            result.overlap_mm3 = Some(v.volume);
            if v.positive.is_none() {
                result.exact_refused.push(BodyQueryRefusal {
                    query: "Overlap volume".into(),
                    code: "body-relation.overlap-undecided".into(),
                    message: "Overlap was not determined. The volume range includes both zero and positive values."
                        .into(),
                });
            }
            v.positive
        }
        Err(r) => {
            result.exact_refused.push(r);
            None
        }
    };
    let has_contact = match contact {
        Ok(faces) => {
            let labels = |doc: &soliddraft_model::Document, faces: Vec<_>| {
                faces.into_iter().map(|f| doc.face_label(f).map(|l| l.text).unwrap_or_else(|| "Face".into())).collect()
            };
            let a = labels(&a.lock().expect("the part lock"), faces.first);
            let b = labels(&b.lock().expect("the part lock"), faces.second);
            let contact = ExactContactFaces { a, b };
            let found = !contact.a.is_empty() || !contact.b.is_empty();
            result.contact_faces = Some(contact);
            found
        }
        Err(r) => {
            result.exact_refused.push(r);
            false
        }
    };
    // Material that both share is an overlap, however thin: a press fit is one.
    if positive == Some(true) {
        result.outcome = Outcome::Interferes;
        result.distance = DistanceBounds { lo: 0.0, hi: Some(0.0) };
        result.clearance = clearance.map(|_| ClearanceOutcome::Below);
        result.why = "The exact solids share a positive volume of material.".into();
    } else if positive == Some(false) {
        result.witness = None;
        if has_contact {
            result.outcome = Outcome::Touching;
            result.why = "The exact solids touch at shared faces and have no overlap volume.".into();
        } else {
            if result.outcome != Outcome::Clear {
                result.outcome = Outcome::TouchingOrUndecided;
            }
            result.why = "The exact solids have no overlap volume.".into();
        }
    }
    match gap {
        Some(Ok(gap)) => {
            // A boundary distance alone cannot distinguish containment from separation.
            if positive == Some(false) || (result.outcome == Outcome::Clear && gap.distance.lo > 0.0) {
                result.distance = DistanceBounds { lo: gap.distance.lo, hi: Some(gap.distance.hi) };
                if gap.zero {
                    result.outcome = Outcome::Touching;
                    result.why = "The exact solids touch and have no overlap volume.".into();
                } else if gap.distance.lo > 0.0 {
                    result.outcome = Outcome::Clear;
                    result.why = "The exact solids are separated by a gap.".into();
                }
                result.clearance = clearance.map(|_| match gap.exceeds_clearance {
                    Some(true) => ClearanceOutcome::Met,
                    Some(false) => ClearanceOutcome::Below,
                    None => ClearanceOutcome::Undecided,
                });
            } else if gap.zero && result.outcome != Outcome::Clear {
                result.distance = DistanceBounds { lo: 0.0, hi: Some(0.0) };
                result.clearance = clearance.map(|_| ClearanceOutcome::Below);
            }
            if let Some(refusal) = gap.clearance_refusal {
                result.exact_refused.push(refusal);
            } else if clearance.is_some() && result.clearance == Some(ClearanceOutcome::Undecided) {
                result.exact_refused.push(BodyQueryRefusal {
                    query: "Clearance".into(),
                    code: "body-relation.clearance-undecided".into(),
                    message: "The clearance was not determined. The distance range crosses the requested clearance."
                        .into(),
                });
            }
        }
        Some(Err(r)) => result.exact_refused.push(r),
        None => {}
    }
    describe_undecided_clearance(result);
}

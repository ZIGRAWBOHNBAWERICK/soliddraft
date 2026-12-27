//! Putting the screws in: each with its washers and its nut, where the holes are, held by
//! ordinary Concentric and Coincident mates to the part it sits on. One undo step.

use std::collections::HashMap;

use glam::{DQuat, DVec3};
use soliddraft_document::DocRef;
use soliddraft_model::{Document as PartDocument, FaceRef};

use super::bores::dvec;
use super::offer::{Hold, Offer};
use crate::document::{AssemblyDocument, EditError};
use crate::mates::{EndpointSelector, FaceSelector};
use crate::path::{ComponentId, OccurrencePath};
use crate::placement::Placement;

/// A part a line of holes takes.
#[derive(Clone, Debug, PartialEq)]
pub enum Piece {
    /// A screw of this [`super::ScrewKind::id`].
    Screw {
        /// Which kind.
        kind: String,
        /// The thread's nominal size.
        size: f64,
        /// How long it is under its head.
        length: f64,
    },
    /// A plain washer.
    Washer {
        /// The thread's nominal size.
        size: f64,
    },
    /// A hexagon nut.
    Nut {
        /// The thread's nominal size.
        size: f64,
    },
}

/// A screw to put in, as it was offered.
#[derive(Clone, Debug, PartialEq)]
pub struct ScrewIn(pub Offer);

/// What was put in one line of holes.
#[derive(Clone, Debug, PartialEq)]
pub struct PlacedScrew {
    /// The screw.
    pub screw: OccurrencePath,
    /// Its washers and its nut.
    pub others: Vec<OccurrencePath>,
}

impl Offer {
    /// The parts this screw takes, itself first.
    pub fn pieces(&self) -> Vec<Piece> {
        let size = self.size;
        let mut out = vec![Piece::Screw { kind: self.kind.clone(), size, length: self.length }];
        if self.washer.is_some() || self.nut_washer.is_some() {
            out.push(Piece::Washer { size });
        }
        if self.hold == Hold::Nut {
            out.push(Piece::Nut { size });
        }
        out
    }
}

/// The faces a standard part is held by. Each stands on the plane of its own origin, along
/// its own z: a screw's head, a nut and a washer above it, a shank below.
struct Held {
    /// The narrowest round wall about z: a shank or a hole.
    round: FaceRef,
    /// The face it stands on.
    under: FaceRef,
    /// The face at its top.
    top: FaceRef,
}

/// Reads those faces from the part.
fn held(part: &PartDocument) -> Result<Held, String> {
    let mut round: Option<(f64, _)> = None;
    let (mut under, mut top): (Option<(f64, _)>, Option<(f64, _)>) = (None, None);
    for (_, body) in part.live_bodies() {
        for face in part.kernel().face_carriers(body).map_err(|e| e.to_string())? {
            if let Some(axis) = face.axis {
                let (at, way) = (dvec(axis.point), dvec(axis.direction));
                let about_z = way.cross(DVec3::Z).length() < 1e-9 && at.truncate().length() < 1e-9;
                if about_z && round.is_none_or(|(r, _)| axis.radius < r) {
                    round = Some((axis.radius, face.id));
                }
            }
            if let (Some(normal), Some(on)) = (face.normal, face.on_plane) {
                if normal.z < -1.0 + 1e-9 && on.z.abs() < 1e-9 {
                    under = Some((on.z, face.id));
                }
                if normal.z > 1.0 - 1e-9 && top.is_none_or(|(z, _)| on.z > z) {
                    top = Some((on.z, face.id));
                }
            }
        }
    }
    let named = |found: Option<(f64, _)>| {
        let (_, face) = found.ok_or("the standard part has no face to be held by")?;
        part.face_ref(face).map_err(|e| e.to_string())
    };
    Ok(Held { round: named(round)?, under: named(under)?, top: named(top)? })
}

/// Where a standard part stands whose own z points along `up` from `at`.
fn standing(at: DVec3, up: DVec3) -> Placement {
    Placement::new(DQuat::from_rotation_arc(DVec3::Z, up), at)
}

/// A part to be put in and what it is held to: the round wall it is centred on and the flat
/// face it stands on.
struct Standing {
    piece: Piece,
    at: Placement,
    round: On,
    flat: On,
}

enum On {
    /// A face of a part of the assembly.
    Part(Box<(OccurrencePath, FaceRef)>),
    /// The same kind of face of another part of this screw, by its number: its round wall, or
    /// its top.
    Own(usize),
}

/// What one line takes, the screw first. The screw is centred on its hole and all else on the
/// screw, so that they stay one screw where the holes are a little off one another.
fn standings(offer: &Offer) -> Vec<Standing> {
    let line = &offer.line;
    let (size, down) = (offer.size, line.direction);
    let part = |layer: &super::Layer, face: &FaceRef| On::Part(Box::new((layer.path.clone(), face.clone())));
    let (centre, first) = (&line.layers[offer.centre], &line.layers[0]);
    let seat = &first.flats[offer.seat];
    let screw = Piece::Screw { kind: offer.kind.clone(), size, length: offer.length };
    let under = line.at(seat.at - offer.washer.unwrap_or(0.0));
    let on_seat = part(first, &seat.face);
    let (flat, washer) = if offer.washer.is_some() { (On::Own(1), Some(on_seat)) } else { (on_seat, None) };
    let mut out = vec![Standing { piece: screw, at: standing(under, -down), round: part(centre, &centre.wall), flat }];
    let round = || On::Own(0);
    out.extend(washer.map(|flat| Standing {
        piece: Piece::Washer { size },
        at: standing(line.at(seat.at), -down),
        round: round(),
        flat,
    }));
    if let (Some(far), Some(last)) = (offer.far, line.layers.last()) {
        let far = &last.flats[far];
        let mut flat = part(last, &far.face);
        if offer.nut_washer.is_some() {
            let on = std::mem::replace(&mut flat, On::Own(out.len()));
            let at = standing(line.at(far.at), down);
            out.push(Standing { piece: Piece::Washer { size }, at, round: round(), flat: on });
        }
        let at = standing(line.at(far.at + offer.nut_washer.unwrap_or(0.0)), down);
        out.push(Standing { piece: Piece::Nut { size }, at, round: round(), flat });
    }
    out
}

impl AssemblyDocument {
    /// Puts a screw in each line as it was offered, with the washers and the nut it takes.
    /// `parts` has the file of every piece. One undo step.
    pub fn place_screws(
        &mut self,
        screws: &[ScrewIn],
        parts: &[(Piece, DocRef)],
    ) -> Result<Vec<PlacedScrew>, EditError> {
        let invalid = |why: String| EditError::Invalid(why);
        self.finish_loading();
        let mut truth = self.assembly.clone();
        let mut placed = Vec::new();
        let mut put: Vec<Vec<(ComponentId, usize, [On; 2])>> = Vec::new();
        for ScrewIn(offer) in screws {
            let mut own = Vec::new();
            for standing in standings(offer) {
                let which = parts.iter().position(|(piece, _)| *piece == standing.piece);
                let which = which.ok_or_else(|| invalid("a part of the screw was not made".into()))?;
                let source = truth.add_source(parts[which].1.clone());
                let id = truth.add_component(source, standing.at);
                own.push((id, which, [standing.round, standing.flat]));
            }
            let mut ids = own.iter().map(|(id, ..)| OccurrencePath::from(*id));
            let screw = ids.next().unwrap_or_else(OccurrencePath::root);
            placed.push(PlacedScrew { screw, others: ids.collect() });
            put.push(own);
        }
        truth.normalize();
        truth.format = truth.written_format().into();
        truth.validate().map_err(|e| invalid(e.0))?;
        let mut candidate = self.read_candidate(truth)?;

        // The parts are where the mates put them already; the solve only says that they hold.
        std::mem::swap(&mut self.proofs, &mut candidate.proofs);
        let mated = candidate.hold_screws(&put);
        std::mem::swap(&mut self.proofs, &mut candidate.proofs);
        mated?;
        self.solve_into(&mut candidate)?;
        let label = match screws.len() {
            1 => "Place a screw".to_owned(),
            n => format!("Place {n} screws"),
        };
        self.commit(&label, candidate, Vec::new())?;
        Ok(placed)
    }

    /// Adds the mates of the parts just put in to a candidate, each screw's together.
    fn hold_screws(&mut self, put: &[Vec<(ComponentId, usize, [On; 2])>]) -> Result<(), EditError> {
        let mut faces: HashMap<usize, Held> = HashMap::new();
        for (id, which, _) in put.iter().flatten() {
            if !faces.contains_key(which) {
                let source = self.placed_document(*id)?;
                let part = self.proof_part(&source)?;
                let part = part.lock().map_err(|_| EditError::Invalid("the part is busy".into()))?;
                faces.insert(*which, held(&part).map_err(EditError::Invalid)?);
            }
        }
        let end =
            |path: OccurrencePath, face: &FaceRef| EndpointSelector { path, face: FaceSelector::Picked(face.clone()) };
        let mut pairs = Vec::new();
        for own in put {
            // What a part is held to: its round wall and the face it stands on.
            let to = |on: &On, of: fn(&Held) -> &FaceRef| match on {
                On::Part(face) => end(face.0.clone(), &face.1),
                On::Own(i) => end(own[*i].0.into(), of(&faces[&own[*i].1])),
            };
            for (id, which, [round, flat]) in own {
                let held = &faces[which];
                pairs.push((true, [to(round, |h| &h.round), end((*id).into(), &held.round)]));
                pairs.push((false, [to(flat, |h| &h.top), end((*id).into(), &held.under)]));
            }
        }
        Ok(self.add_mates_in_place(&pairs)?)
    }
}

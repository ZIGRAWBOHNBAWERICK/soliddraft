//! What the exact solids of two parts say of each other, when a part may be several bodies.
//!
//! A part's material is what its bodies hold together, so two parts are as near as their nearest
//! bodies, touch where any two touch and share what any two share. Bodies of one part are never
//! asked about each other. A pair of bodies whose boxes stand farther apart than another pair is
//! known to be changes nothing, and is not asked.
//!
//! How deep parts are into each other is searched for body by body too. The search holds for closed
//! solids, where a point is always behind one of the solid's own faces; a face of one body that lies
//! inside another, or against it, bounds nothing of the part.

use soliddraft_kernel_api::{
    BodyContactFaces, BodyDistance, BodyQueryRefusal, BodyRelation, CONTACT_MM, Certainty, FaceId, Kernel, KernelError,
    KernelResult, Measurement, OverlapVolume, PlacedBody,
};

use super::geometry::{Bounds, Inside, Solid};
use super::sweep::Map;
use super::{DistanceBounds, depth};
use crate::placement::Placement;

/// A body where its part stands, and a box it is all in, when one is known.
pub(super) struct PlacedMaterial {
    pub body: PlacedBody,
    pub within: Option<Bounds>,
}

/// A body's mesh where its part stands, and in the part's own frame. What two bodies share is looked
/// for in the frame of one of them, so the answer is as soon there however the assembly is turned.
#[derive(Clone, Copy)]
pub(super) struct Body<'a> {
    pub placed: &'a Solid,
    pub own: &'a Solid,
    pub at: &'a Placement,
}

impl<'a> Body<'a> {
    /// All of a part's, which come in the same order placed and in its own frame.
    pub fn all(placed: impl IntoIterator<Item = &'a Solid>, own: &'a [Solid], at: &'a Placement) -> Vec<Body<'a>> {
        placed.into_iter().zip(own).map(|(placed, own)| Body { placed, own, at }).collect()
    }
}

impl Body<'_> {
    /// Where the other body is in this one's frame.
    pub fn sees(&self, other: &Body) -> Map {
        Map::seen(self.at, other.at)
    }

    /// A point both hold where they are into each other ([`depth`]).
    fn shares(&self, other: &Body) -> Option<glam::DVec3> {
        let known = self.own.inside == Inside::Known && other.own.inside == Inside::Known;
        let point = known.then(|| depth::shared(self.own, other.own, self.sees(other), depth::Level::Clash));
        Some(self.at.apply(point??))
    }
}

/// A point two parts of these bodies share where they are into each other.
pub(super) fn shared(a: &[Body], b: &[Body]) -> Option<glam::DVec3> {
    a.iter().find_map(|x| b.iter().find_map(|y| x.shares(y)))
}

/// How wide the largest ball is that fits in what two parts of these placed bodies share, where it
/// is known to be no wider than `most` ([`depth::widest`]). `sharing` are the pairs of bodies that may
/// share material, when that is known. None when no two bodies come near each other.
///
/// At least it is what two bodies hold of it. At most it can be more: a ball may lie across bodies
/// that touch or share space. It does not where only one pair shares material, nor across pairs that
/// share it in places apart. Where it may, it is no wider than the volume allows, nor than the largest
/// ball in the one body all those pairs have in common, nor than the box around them.
pub(super) fn widest(a: &[Body], b: &[Body], sharing: Option<&[[usize; 2]]>, most: f64) -> Option<DistanceBounds> {
    let every = || (0..a.len()).flat_map(|i| (0..b.len()).map(move |j| [i, j])).collect();
    let pairs: Vec<[usize; 2]> = sharing.map_or_else(every, <[_]>::to_vec);
    let mut groups: Vec<(Bounds, Vec<[usize; 2]>)> = Vec::new();
    for [i, j] in pairs {
        let around = |s: &Solid| s.bounds.grown(s.slack());
        let mut place = around(a[i].placed).common(&around(b[j].placed));
        if place.is_empty() {
            continue;
        }
        let mut group = vec![[i, j]];
        // One that comes near two groups makes them one.
        while let Some(k) = groups.iter().position(|(other, _)| !other.common(&place).is_empty()) {
            let (other, pairs) = groups.swap_remove(k);
            place = place.union(other);
            group.extend(pairs);
        }
        groups.push((place, group));
    }
    let of_group = |(place, pairs): (Bounds, Vec<[usize; 2]>)| -> Option<DistanceBounds> {
        let each = pairs.iter().map(|[i, j]| depth::widest(a[*i].own, b[*j].own, a[*i].sees(&b[*j]), most));
        let found =
            each.reduce(|x, y| DistanceBounds { lo: x.lo.max(y.lo), hi: x.hi.zip(y.hi).map(|(x, y)| x.max(y)) })?;
        let [first, second] = pairs[0];
        if pairs.len() == 1 {
            return Some(found);
        }
        let alone = |s: &Body| depth::widest(s.own, s.own, Map::STAY, most).hi;
        let common = [
            pairs.iter().all(|[i, _]| *i == first).then(|| alone(&a[first])).flatten(),
            pairs.iter().all(|[_, j]| *j == second).then(|| alone(&b[second])).flatten(),
        ];
        let hi = common.into_iter().flatten().fold(most.min((place.max - place.min).min_element()), f64::min);
        Some(DistanceBounds { lo: found.lo.min(hi), hi: Some(hi) })
    };
    groups
        .into_iter()
        .filter_map(of_group)
        .reduce(|x, y| DistanceBounds { lo: x.lo.max(y.lo), hi: x.hi.zip(y.hi).map(|(x, y)| x.max(y)) })
}

/// How two parts lie to each other, from what their bodies say.
#[derive(Debug)]
pub(super) struct Related {
    pub relation: BodyRelation,
    /// What was refused of some bodies, where the relation answers from the others.
    pub refused: Vec<BodyQueryRefusal>,
    /// The pairs of bodies that may share material, by place in each part.
    pub sharing: Vec<[usize; 2]>,
}

/// How two parts of these bodies lie to each other.
pub(super) fn relation(
    kernel: &dyn Kernel,
    a: &[PlacedMaterial],
    b: &[PlacedMaterial],
    clearance: Option<f64>,
) -> KernelResult<Related> {
    let apart = |x: &PlacedMaterial, y: &PlacedMaterial| {
        x.within.as_ref().zip(y.within.as_ref()).map_or(0.0, |(x, y)| x.distance(y))
    };
    let every = (0..a.len()).flat_map(|i| (0..b.len()).map(move |j| [i, j]));
    let mut pairs: Vec<_> = every.map(|[i, j]| (apart(&a[i], &b[j]), [i, j])).collect();
    pairs.sort_by(|p, q| p.0.total_cmp(&q.0));
    let mut said: Vec<(BodyRelation, f64)> = Vec::new();
    let mut sharing = Vec::new();
    // No pair farther apart than this says more: the least distance found, or none when a
    // distance is not to be had, and then only what may meet is asked.
    let mut enough = f64::INFINITY;
    for (apart, [i, j]) in pairs {
        if apart > enough {
            break;
        }
        let (x, y) = (&a[i], &b[j]);
        if crate::timeline::interrupted() {
            // A stopped check has no answer.
            break;
        }
        let answer = kernel.body_relation(x.body, y.body, clearance, contact_within(x, y))?;
        enough = enough.min(match &answer.gap {
            Some(Ok(gap)) => gap.distance.hi,
            Some(Err(_)) | None => 0.0,
        });
        if !answer.overlap.as_ref().is_ok_and(|shared| shared.positive == Some(false)) {
            sharing.push([i, j]);
        }
        said.push((answer, room(x, y)));
    }
    if said.is_empty() {
        return Err(KernelError::Unavailable("the check was stopped".into()));
    }
    let (relation, refused) = joined(said);
    Ok(Related { relation, refused, sharing })
}

/// How thick what two bodies share, or what is between them, may be for them to touch: one length for
/// all ([`CONTACT_MM`]), and what binary64 rounds of the coordinates where they meet. A placed point is
/// a turned one of the part, moved: each of the three is a few units in its last place off.
fn contact_within(x: &PlacedMaterial, y: &PlacedMaterial) -> f64 {
    /// Units in the last place: of the turn's four numbers, the turned point and the moved one.
    const PLACES: f64 = 8.0;
    let far = |v: glam::DVec3| v.abs().max_element();
    let shift = |m: &PlacedMaterial| far(glam::DVec3::from_array(m.body.translation));
    let place = match (x.within, y.within) {
        (Some(x), Some(y)) if !x.common(&y).is_empty() => x.common(&y),
        (Some(x), Some(y)) => x.union(y),
        (Some(one), None) | (None, Some(one)) => one,
        (None, None) => return CONTACT_MM,
    };
    let largest = far(place.min).max(far(place.max)) + shift(x).max(shift(y));
    if largest.is_finite() { CONTACT_MM + PLACES * f64::EPSILON * largest } else { CONTACT_MM }
}

/// The most two bodies can share: what their boxes do.
fn room(x: &PlacedMaterial, y: &PlacedMaterial) -> f64 {
    let common = match (x.within, y.within) {
        (Some(x), Some(y)) => x.common(&y),
        (Some(one), None) | (None, Some(one)) => one,
        (None, None) => return f64::INFINITY,
    };
    let size = common.max - common.min;
    if common.is_empty() { 0.0 } else { size.x * size.y * size.z * (1.0 + 1e-12) }
}

/// One answer for the parts from those of their bodies, each with the most that pair can share, and
/// what was refused beside it.
fn joined(mut said: Vec<(BodyRelation, f64)>) -> (BodyRelation, Vec<BodyQueryRefusal>) {
    if said.len() == 1
        && let Some((one, _)) = said.pop()
    {
        return (one, Vec::new());
    }
    let (mut volumes, mut contacts, mut gaps) = (Vec::new(), Vec::new(), Vec::new());
    let mut by_tolerance = false;
    for (BodyRelation { overlap, contact, gap, by_tolerance: own }, room) in said {
        by_tolerance |= own;
        volumes.push((overlap, room));
        contacts.push(contact);
        gaps.push(gap);
    }
    let (contact, refused) = contact_of(contacts);
    let overlap = overlap_of(volumes);
    // Said only of parts that touch: one that is into another is so whatever else is near it.
    by_tolerance &= overlap.as_ref().is_ok_and(|v| v.positive == Some(false));
    (BodyRelation { overlap, contact, gap: gap_of(gaps), by_tolerance }, refused)
}

/// What the parts share: at least the most one pair does, at most what all do, since bodies of
/// one part may share space too.
fn overlap_of(said: Vec<(Result<OverlapVolume, BodyQueryRefusal>, f64)>) -> Result<OverlapVolume, BodyQueryRefusal> {
    let certain = said.iter().any(|(v, _)| v.as_ref().is_ok_and(|v| v.positive == Some(true)));
    let (mut shared, mut unknown, mut positive) = (Vec::new(), 0.0, Some(certain));
    for (volume, room) in said {
        match volume {
            // A pair that shares nothing changes nothing.
            Ok(v) if v.positive == Some(false) => {}
            Ok(v) => {
                if !certain {
                    positive = None;
                }
                shared.push(v.volume);
            }
            // One pair that is into each other settles the parts, whatever the others do.
            Err(_) if certain => unknown += room,
            Err(refusal) => return Err(refusal),
        }
    }
    let volume = match shared[..] {
        [] => Measurement { value: 0.0, lo: 0.0, hi: 0.0, certainty: Certainty::Exact },
        [one] if unknown == 0.0 => one,
        _ => {
            let lo = shared.iter().map(|v| v.lo).fold(0.0, f64::max);
            let hi = shared.iter().map(|v| v.hi).sum::<f64>() + unknown;
            let hi = if shared.len() > 1 { hi.next_up() } else { hi };
            enclosed(lo, hi, shared.iter())
        }
    };
    Ok(OverlapVolume { volume, positive })
}

/// Every face any two bodies share a part of, and what was refused of others beside that.
fn contact_of(
    said: Vec<Result<BodyContactFaces, BodyQueryRefusal>>,
) -> (Result<BodyContactFaces, BodyQueryRefusal>, Vec<BodyQueryRefusal>) {
    let mut all = BodyContactFaces { first: Vec::new(), second: Vec::new() };
    let mut refused = None;
    let add = |to: &mut Vec<FaceId>, faces: Vec<FaceId>| {
        for face in faces {
            if !to.contains(&face) {
                to.push(face);
            }
        }
    };
    for contact in said {
        match contact {
            Ok(faces) => {
                add(&mut all.first, faces.first);
                add(&mut all.second, faces.second);
            }
            Err(refusal) => refused = refused.or(Some(refusal)),
        }
    }
    match refused {
        Some(refusal) if all.first.is_empty() && all.second.is_empty() => (Err(refusal), Vec::new()),
        refused => (Ok(all), refused.into_iter().collect()),
    }
}

/// The distance of the nearest two bodies.
fn gap_of(said: Vec<Option<Result<BodyDistance, BodyQueryRefusal>>>) -> Option<Result<BodyDistance, BodyQueryRefusal>> {
    let zero = |gap: &Option<Result<BodyDistance, _>>| matches!(gap, Some(Ok(gap)) if gap.zero);
    // Nothing is nearer than bodies that meet.
    if let Some(met) = said.iter().position(zero) {
        return said.into_iter().nth(met).flatten();
    }
    let mut known: Vec<BodyDistance> = Vec::new();
    let mut refused = None;
    let mut unasked = false;
    for gap in said {
        match gap {
            Some(Ok(gap)) => known.push(gap),
            Some(Err(refusal)) => refused = refused.or(Some(refusal)),
            None => unasked = true,
        }
    }
    if let Some(refusal) = refused {
        return Some(Err(refusal));
    }
    if unasked {
        return None;
    }
    let nearest = known.iter().min_by(|p, q| p.distance.hi.total_cmp(&q.distance.hi))?.clone();
    let lo = known.iter().map(|gap| gap.distance.lo).fold(nearest.distance.lo, f64::min);
    let distance = if lo < nearest.distance.lo {
        enclosed(lo, nearest.distance.hi, known.iter().map(|gap| &gap.distance))
    } else {
        nearest.distance
    };
    let exceeds_clearance = if known.iter().any(|gap| gap.exceeds_clearance == Some(false)) {
        Some(false)
    } else if known.iter().all(|gap| gap.exceeds_clearance == Some(true)) {
        Some(true)
    } else {
        None
    };
    let clearance_refusal = match exceeds_clearance {
        None => known.into_iter().find_map(|gap| gap.clearance_refusal),
        Some(_) => None,
    };
    Some(Ok(BodyDistance { distance, zero: false, exceeds_clearance, clearance_refusal }))
}

/// A quantity from `lo` to `hi`: about, when any it comes from is.
fn enclosed<'a>(lo: f64, hi: f64, mut from: impl Iterator<Item = &'a Measurement>) -> Measurement {
    let about = from.any(|m| m.certainty == Certainty::Approximate);
    let certainty = if about { Certainty::Approximate } else { Certainty::Bounded };
    Measurement { value: 0.5 * (lo + hi), lo, hi, certainty }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exact(value: f64) -> Measurement {
        Measurement { value, lo: value, hi: value, certainty: Certainty::Exact }
    }

    fn refused(query: &str) -> BodyQueryRefusal {
        BodyQueryRefusal { query: query.into(), code: "x".into(), message: "x".into() }
    }

    fn apart(by: f64) -> BodyRelation {
        BodyRelation {
            overlap: Ok(OverlapVolume { volume: exact(0.0), positive: Some(false) }),
            contact: Ok(BodyContactFaces { first: Vec::new(), second: Vec::new() }),
            gap: Some(Ok(BodyDistance {
                distance: exact(by),
                zero: false,
                exceeds_clearance: Some(by > 1.0),
                clearance_refusal: None,
            })),
            by_tolerance: false,
        }
    }

    fn sharing(volume: f64) -> BodyRelation {
        let gap =
            BodyDistance { distance: exact(0.0), zero: true, exceeds_clearance: Some(false), clearance_refusal: None };
        BodyRelation {
            overlap: Ok(OverlapVolume { volume: exact(volume), positive: Some(true) }),
            contact: Ok(BodyContactFaces { first: vec![FaceId::from_raw(7)], second: vec![FaceId::from_raw(9)] }),
            gap: Some(Ok(gap)),
            by_tolerance: false,
        }
    }

    fn unknown() -> BodyRelation {
        BodyRelation {
            overlap: Err(refused("Overlap volume")),
            contact: Err(refused("Contact faces")),
            gap: Some(Err(refused("Minimum distance"))),
            by_tolerance: false,
        }
    }

    /// The tolerance is one length wherever parts are drawn, but for the last digits of large numbers.
    #[test]
    fn the_contact_tolerance_grows_with_rounding_only() {
        let at = |far: f64| {
            let place = Bounds { min: glam::DVec3::splat(far), max: glam::DVec3::splat(far + 10.0) };
            let body = PlacedBody {
                body: soliddraft_kernel_api::BodyId::from_raw(1),
                translation: [0.0; 3],
                rotation: [0.0, 0.0, 0.0, 1.0],
            };
            let one = || PlacedMaterial { body, within: Some(place) };
            contact_within(&one(), &one())
        };
        assert!(at(0.0) < 1.000_001e-6 && at(1e4) < 1.0001e-6, "{} {}", at(0.0), at(1e4));
        // Ten kilometres out, where the numbers themselves are 2e-9 mm apart.
        assert!(at(1e7) > 1.0e-6 && at(1e7) < 1.05e-6, "{}", at(1e7));
    }

    #[test]
    fn the_nearest_bodies_say_how_far_apart_the_parts_are() {
        let (all, refused) = joined(vec![(apart(3.0), 0.0), (apart(0.5), 0.0), (apart(2.0), 0.0)]);
        assert!(refused.is_empty());
        let gap = all.gap.unwrap().unwrap();
        assert_eq!((gap.distance, gap.exceeds_clearance), (exact(0.5), Some(false)));
        assert_eq!(all.overlap.unwrap().positive, Some(false));
        // What one pair does not say leaves the parts open.
        let (all, _) = joined(vec![(apart(3.0), 0.0), (unknown(), 40.0)]);
        assert!(all.overlap.is_err() && all.gap.unwrap().is_err());
    }

    #[test]
    fn one_pair_that_shares_material_settles_the_parts() {
        let (all, _) = joined(vec![(apart(3.0), 0.0), (sharing(5.0), 90.0)]);
        assert_eq!(all.overlap.unwrap().volume, exact(5.0));
        assert_eq!(all.contact.unwrap().first, [FaceId::from_raw(7)]);
        // Two bodies of a part may hold the same space, so what they share is not added up.
        let (all, refused) = joined(vec![(sharing(5.0), 90.0), (sharing(8.0), 90.0), (unknown(), 40.0)]);
        // The faces found are not all there may be, and that is said.
        assert_eq!(refused.iter().map(|r| r.query.as_str()).collect::<Vec<_>>(), ["Contact faces"]);
        let overlap = all.overlap.unwrap();
        assert_eq!((overlap.positive, overlap.volume.lo), (Some(true), 8.0));
        assert!(overlap.volume.hi >= 53.0 && overlap.volume.hi < 53.001);
        assert!(all.gap.unwrap().unwrap().zero);
    }
}

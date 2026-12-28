//! Points that coincident relations make one.

use crate::{Constraint, ConstraintKind, Entity, EntityKind, P2, PointRef};
use std::collections::HashMap;

/// Which points are one point. Found once for all of a sketch's relations, so that asking about
/// each tangency does not search them all again.
#[derive(Default)]
pub(crate) struct Joints {
    /// The number of each joined point.
    places: HashMap<PointRef, usize>,
    /// The number that stands for all the points joined to each numbered one.
    joints: Vec<usize>,
    /// Where a joint has to be, when a point in it is held.
    held: Vec<Option<P2>>,
}

impl Joints {
    /// The joints that `constraints` make. `held` gives the place of a point nothing can move:
    /// a relation that would join two of those in different places joins nothing.
    pub(crate) fn new<'a>(
        constraints: impl IntoIterator<Item = &'a Constraint>,
        held: impl Fn(PointRef) -> Option<P2>,
    ) -> Self {
        let mut all = Joints::default();
        for c in constraints {
            let ConstraintKind::Coincident { a, b } = c.kind else { continue };
            let [a, b] = [a, b].map(|r| {
                let next = all.joints.len();
                let place = *all.places.entry(r).or_insert(next);
                if place == next {
                    all.joints.push(place);
                    all.held.push(held(r));
                }
                all.root(place)
            });
            let at = match (all.held[a], all.held[b]) {
                (Some(p), Some(q)) if p != q => continue,
                (p, q) => p.or(q),
            };
            let (first, second) = (a.min(b), a.max(b));
            all.joints[second] = first;
            all.held[first] = at;
        }
        for place in 0..all.joints.len() {
            all.joints[place] = all.root(place);
        }
        all
    }

    fn root(&mut self, mut place: usize) -> usize {
        while self.joints[place] != place {
            self.joints[place] = self.joints[self.joints[place]];
            place = self.joints[place];
        }
        place
    }

    /// The number of the joint `r` is in, the same for every point in it.
    pub(crate) fn of(&self, r: PointRef) -> Option<usize> {
        self.places.get(&r).map(|&place| self.joints[place])
    }

    /// Where a joint has to be, when a point in it is held.
    pub(crate) fn held(&self, joint: usize) -> Option<P2> {
        self.held[joint]
    }

    /// An end of `a` and an end of `b` that are joined, in that order.
    pub(crate) fn shared(&self, a: &Entity, b: &Entity) -> Option<(PointRef, PointRef)> {
        let ends = |e: &Entity| {
            let [first, last] = match e.kind {
                EntityKind::Spline { ref points, .. } if points.len() >= 2 => [0, points.len() - 1],
                EntityKind::Line { .. } => [0, 1],
                EntityKind::Arc { .. } => [1, 2],
                _ => return None,
            };
            Some([PointRef::new(e.id, first), PointRef::new(e.id, last)])
        };
        let (a, b) = (ends(a)?, ends(b)?);
        let mut pairs = a.into_iter().flat_map(|p| b.map(|q| (p, q)));
        pairs.find(|&(p, q)| self.of(p).is_some_and(|joint| self.of(q) == Some(joint)))
    }
}

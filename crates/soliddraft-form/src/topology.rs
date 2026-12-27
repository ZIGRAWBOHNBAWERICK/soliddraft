//! Which faces meet where.

use std::collections::{BTreeSet, HashMap};

use crate::cage::Cage;

/// The corner after `point` going round the face. The point is a corner of it.
pub(crate) fn next(face: &[u32; 4], point: u32) -> u32 {
    face[(corner(face, point) + 1) % 4]
}

/// Where `point` sits among the face's corners.
pub(crate) fn corner(face: &[u32; 4], point: u32) -> usize {
    face.iter().position(|&p| p == point).unwrap_or(0)
}

/// An edge as its two points, the smaller first.
pub(crate) fn edge(a: u32, b: u32) -> (u32, u32) {
    (a.min(b), a.max(b))
}

pub(crate) struct Topology {
    /// The first face that runs from one point to the next.
    along: HashMap<(u32, u32), usize>,
    /// The faces with a corner at each point.
    around: Vec<Vec<usize>>,
}

impl Topology {
    pub(crate) fn new(points: usize, faces: &[[u32; 4]]) -> Topology {
        let mut along = HashMap::with_capacity(faces.len() * 4);
        let mut around = vec![Vec::new(); points];
        for (index, face) in faces.iter().enumerate() {
            for corner in 0..4 {
                along.entry((face[corner], face[(corner + 1) % 4])).or_insert(index);
                around[face[corner] as usize].push(index);
            }
        }
        Topology { along, around }
    }

    pub(crate) fn face_along(&self, from: u32, to: u32) -> Option<usize> {
        self.along.get(&(from, to)).copied()
    }

    pub(crate) fn around(&self, point: usize) -> &[usize] {
        &self.around[point]
    }

    /// The faces met going round a point from one of them, each sharing an edge with the
    /// one before. In a legal cage this is every face at the point.
    pub(crate) fn ring(&self, faces: &[[u32; 4]], point: u32) -> Vec<usize> {
        let at = &self.around[point as usize];
        let Some(&first) = at.first() else {
            return Vec::new();
        };
        let mut ring = vec![first];
        let mut face = first;
        while ring.len() <= at.len() {
            match self.face_along(next(&faces[face], point), point) {
                Some(other) if other != first => {
                    ring.push(other);
                    face = other;
                }
                _ => break,
            }
        }
        ring
    }

    /// The edges a loop through `from`, `to` goes on to: straight through every point with
    /// four faces, until it closes or meets another kind of point.
    fn run(&self, faces: &[[u32; 4]], from: u32, to: u32, seen: &mut BTreeSet<(u32, u32)>) {
        let (mut from, mut to) = (from, to);
        while self.around(to as usize).len() == 4 {
            let beside: Vec<u32> = [
                self.face_along(from, to).map(|f| next(&faces[f], to)),
                self.face_along(to, from).map(|f| {
                    let face = &faces[f];
                    face[(corner(face, to) + 3) % 4]
                }),
            ]
            .into_iter()
            .flatten()
            .collect();
            let ahead = self
                .around(to as usize)
                .iter()
                .map(|&f| next(&faces[f], to))
                .find(|&p| p != from && !beside.contains(&p));
            let Some(ahead) = ahead else { return };
            if !seen.insert(edge(to, ahead)) {
                return;
            }
            (from, to) = (to, ahead);
        }
    }
}

impl Cage {
    /// The loop an edge belongs to, as pairs of point ids: the edges met going straight on
    /// through every point with four faces. Empty when the two points are not joined.
    pub fn edge_loop(&self, ends: [u32; 2]) -> Vec<[u32; 2]> {
        let (Some(a), Some(b)) = (self.point_index(ends[0]), self.point_index(ends[1])) else {
            return Vec::new();
        };
        let (a, b) = (a as u32, b as u32);
        let topology = Topology::new(self.points.len(), &self.faces);
        if topology.face_along(a, b).is_none() {
            return Vec::new();
        }
        let mut seen = BTreeSet::from([edge(a, b)]);
        topology.run(&self.faces, a, b, &mut seen);
        topology.run(&self.faces, b, a, &mut seen);
        seen.into_iter().map(|(a, b)| [self.point_ids[a as usize], self.point_ids[b as usize]]).collect()
    }
}

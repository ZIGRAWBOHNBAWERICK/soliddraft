//! Pulling faces out of the body.
//!
//! The chosen faces move as they are. Where they leave a face that stays, a new face joins
//! the two along each edge. A point where chosen faces meet only at that corner gets one
//! copy for each group of them, so the body stays one surface.

use std::collections::{BTreeMap, BTreeSet};

use crate::cage::{Cage, Point, Refusal, reflect, sorted};
use crate::edit::{Pull, norm};
use crate::number::Num;
use crate::topology::{Topology, next};

fn moved(point: Point, by: Point) -> Result<Point, Refusal> {
    let mut new = point;
    for (value, by) in new.iter_mut().zip(by) {
        *value = Num::from_units(value.units() + by.units()).ok_or_else(Refusal::out_of_range)?;
    }
    Ok(new)
}

impl Cage {
    pub(crate) fn pull_out(&self, ids: &[u32], by: Pull) -> Result<Cage, Refusal> {
        let chosen: Vec<usize> = ids.iter().map(|&id| self.face_position(id)).collect::<Result<_, _>>()?;
        if chosen.is_empty() {
            return Err(Refusal::edit("Choose a face to pull out."));
        }
        let group = self.mirror_group();
        let by_corners = self.faces_by_corners();
        let image_of =
            |face: usize, image: &[u32]| by_corners[&sorted(self.faces[face].map(|corner| image[corner as usize]))];
        let pulled: BTreeSet<usize> =
            chosen.iter().flat_map(|&face| group.iter().map(move |(_, image)| image_of(face, image))).collect();
        if pulled.len() == self.faces.len() {
            return Err(Refusal::edit("Leave at least one face out to pull against."));
        }
        let topology = Topology::new(self.points.len(), &self.faces);
        let original: BTreeSet<usize> = chosen.iter().copied().collect();

        // How far each pulled face goes: one answer for each patch of faces joined by
        // edges, mirrored onto its images.
        let mut offsets: BTreeMap<usize, Point> = BTreeMap::new();
        for &first in &chosen {
            if offsets.contains_key(&first) {
                continue;
            }
            let mut patch = BTreeSet::from([first]);
            let mut queue = vec![first];
            while let Some(face) = queue.pop() {
                for &corner in &self.faces[face] {
                    let beyond = topology.face_along(next(&self.faces[face], corner), corner);
                    if let Some(other) = beyond
                        && pulled.contains(&other)
                        && patch.insert(other)
                    {
                        queue.push(other);
                    }
                }
            }
            let offset = match by {
                Pull::By(by) => {
                    // As for points: chosen on both sides, it cannot cross the mirror.
                    let locked = group
                        .iter()
                        .filter(|(_, image)| patch.iter().any(|&f| original.contains(&image_of(f, image))))
                        .fold(0, |locked, (flips, _)| locked | flips);
                    std::array::from_fn(|axis| if locked & 1 << axis == 0 { by[axis] } else { Num::ZERO })
                }
                Pull::Along(distance) => {
                    let facing = self.facing(&patch)?;
                    let mut offset = [Num::ZERO; 3];
                    for (value, facing) in offset.iter_mut().zip(facing) {
                        *value = Num::round(distance.to_f64() * facing).ok_or_else(Refusal::out_of_range)?;
                    }
                    offset
                }
            };
            for (flips, image) in &group {
                for &face in &patch {
                    offsets.insert(image_of(face, image), reflect(*flips, offset));
                }
            }
        }

        let mut cage = self.clone();
        // The copy of a point each pulled face uses, and the face each copy came with.
        let mut copy: BTreeMap<(u32, usize), u32> = BTreeMap::new();
        let mut copies: Vec<(u32, usize)> = Vec::new();
        let touched: BTreeSet<u32> = pulled.iter().flat_map(|&f| self.faces[f]).collect();
        for &point in &touched {
            let mut ring = topology.ring(&self.faces, point);
            let Some(stays) = ring.iter().position(|face| !pulled.contains(face)) else {
                // Every face here moves, and the point with them.
                let by = offsets[&ring[0]];
                cage.points[point as usize] = moved(self.points[point as usize], by)?;
                continue;
            };
            ring.rotate_left(stays);
            for run in ring.split(|face| !pulled.contains(face)) {
                let Some(&first) = run.first() else { continue };
                let new = cage.points.len() as u32;
                cage.points.push(moved(self.points[point as usize], offsets[&first])?);
                let id = cage.take_id();
                cage.point_ids.push(id);
                copies.push((point, first));
                for &face in run {
                    copy.insert((point, face), new);
                }
            }
        }
        for &face in &pulled {
            let corners = self.faces[face];
            for (corner, &point) in corners.iter().enumerate() {
                if let Some(&new) = copy.get(&(point, face)) {
                    cage.faces[face][corner] = new;
                }
            }
            for corner in 0..4 {
                let (a, b) = (corners[corner], corners[(corner + 1) % 4]);
                if topology.face_along(b, a).is_some_and(|f| !pulled.contains(&f)) {
                    cage.faces.push([a, b, copy[&(b, face)], copy[&(a, face)]]);
                    let id = cage.take_id();
                    cage.face_ids.push(id);
                }
            }
        }
        for (mirror, kept) in cage.mirrors.iter_mut().zip(&self.mirrors) {
            for &(point, face) in &copies {
                let image = kept.image[point as usize];
                mirror.image.push(copy[&(image, image_of(face, &kept.image))]);
            }
        }
        Cage::checked(cage)
    }

    /// The direction a patch of faces points, from the area each covers.
    fn facing(&self, patch: &BTreeSet<usize>) -> Result<[f64; 3], Refusal> {
        let mut sum = [0i128; 3];
        for &face in patch {
            let [a, b, c, d] =
                self.faces[face].map(|corner| self.points[corner as usize].map(|v| i128::from(v.units())));
            // The cross product of the diagonals is twice the area, whatever the shape.
            let u: [i128; 3] = std::array::from_fn(|i| c[i] - a[i]);
            let v: [i128; 3] = std::array::from_fn(|i| d[i] - b[i]);
            for (i, sum) in sum.iter_mut().enumerate() {
                let (j, k) = ((i + 1) % 3, (i + 2) % 3);
                *sum += u[j] * v[k] - u[k] * v[j];
            }
        }
        let sum = sum.map(|v| v as f64);
        let length = norm(sum);
        if length == 0.0 {
            return Err(Refusal::edit("These faces point no one way. Drag them instead."));
        }
        Ok(sum.map(|v| v / length))
    }

    /// A new lasting id.
    pub(crate) fn take_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id = id.saturating_add(1);
        id
    }
}

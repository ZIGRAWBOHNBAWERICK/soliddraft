//! Pulling faces out of the body.
//!
//! The chosen faces leave the body. Where they leave a face that stays, a new face joins
//! the two along each edge. A point where chosen faces meet only at that corner gets one
//! copy for each group of them, so the body stays one surface.
//!
//! Pulled by a distance, each point goes where the pulled faces that meet there take it
//! (the `offset` module), so each face moves that far along its own normal, whichever way
//! the others face. Pulled by a vector, everything moves by it. Faces can also be pushed
//! along their normals where they are, which adds none.

use std::collections::{BTreeMap, BTreeSet};

use crate::cage::{Cage, Point, Refusal, reflect, sorted};
use crate::edit::Pull;
use crate::number::Num;
use crate::offset;
use crate::topology::{Topology, next};

/// The pulled faces that meet at a point and share edges there.
struct Run {
    point: u32,
    faces: Vec<usize>,
    /// The point itself moves: every face at it is pulled, or none leaves the body.
    whole: bool,
}

fn moved(point: Point, by: Point) -> Result<Point, Refusal> {
    let mut new = point;
    for (value, by) in new.iter_mut().zip(by) {
        *value = Num::from_units(value.units() + by.units()).ok_or_else(Refusal::out_of_range)?;
    }
    Ok(new)
}

/// The offset with nothing across the mirrors in `flips`.
fn kept_on(flips: u8, offset: Point) -> Point {
    std::array::from_fn(|axis| if flips & 1 << axis == 0 { offset[axis] } else { Num::ZERO })
}

impl Cage {
    /// `grows` says the faces leave the body and new ones join them to it. Without it they
    /// stay in it, and each point goes with all the pulled faces that meet there.
    pub(crate) fn pull_out(&self, ids: &[u32], by: Pull, grows: bool) -> Result<Cage, Refusal> {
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
        if grows && pulled.len() == self.faces.len() {
            return Err(Refusal::edit("Leave at least one face out to pull against."));
        }
        let topology = Topology::new(self.points.len(), &self.faces);

        let mut runs = Vec::new();
        let touched: BTreeSet<u32> = pulled.iter().flat_map(|&f| self.faces[f]).collect();
        for &point in &touched {
            let mut ring = topology.ring(&self.faces, point);
            if !grows {
                ring.retain(|face| pulled.contains(face));
            }
            match ring.iter().position(|face| !pulled.contains(face)) {
                None => runs.push(Run { point, faces: ring, whole: true }),
                Some(stays) => {
                    ring.rotate_left(stays);
                    let groups = ring.split(|face| !pulled.contains(face));
                    runs.extend(groups.filter(|run| !run.is_empty()).map(|run| Run {
                        point,
                        faces: run.to_vec(),
                        whole: false,
                    }));
                }
            }
        }

        let offsets: Vec<Point> = match by {
            Pull::By(by) => {
                let original: BTreeSet<usize> = chosen.iter().copied().collect();
                // One answer for each patch of faces joined by edges, mirrored onto its
                // images.
                let mut carried: BTreeMap<usize, Point> = BTreeMap::new();
                for &first in &chosen {
                    if carried.contains_key(&first) {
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
                    // As for points: chosen on both sides, it cannot cross the mirror.
                    let locked = group
                        .iter()
                        .filter(|(_, image)| patch.iter().any(|&f| original.contains(&image_of(f, image))))
                        .fold(0, |locked, (flips, _)| locked | flips);
                    for (flips, image) in &group {
                        for &face in &patch {
                            carried.insert(image_of(face, image), reflect(*flips, kept_on(locked, by)));
                        }
                    }
                }
                runs.iter().map(|run| carried[&run.faces[0]]).collect()
            }
            Pull::Along(distance) => {
                let run_at: BTreeMap<(u32, usize), usize> = runs
                    .iter()
                    .enumerate()
                    .flat_map(|(index, run)| run.faces.iter().map(move |&face| ((run.point, face), index)))
                    .collect();
                let mut offsets = vec![None; runs.len()];
                for (index, run) in runs.iter().enumerate() {
                    if offsets[index].is_some() {
                        continue;
                    }
                    let image_run = |image: &[u32]| run_at[&(image[run.point as usize], image_of(run.faces[0], image))];
                    // A run that is its own image stays on that mirror.
                    let locked = group
                        .iter()
                        .filter(|(_, image)| image_run(image) == index)
                        .fold(0, |locked, (flips, _)| locked | flips);
                    let offset = kept_on(locked, self.way_out(run, distance)?);
                    // Worked once and mirrored, so both sides are the same to the last digit.
                    for (flips, image) in &group {
                        offsets[image_run(image)] = Some(reflect(*flips, offset));
                    }
                }
                offsets.into_iter().flatten().collect()
            }
        };

        let mut cage = self.clone();
        // The copy of a point each pulled face uses, and the face each copy came with.
        let mut copy: BTreeMap<(u32, usize), u32> = BTreeMap::new();
        let mut copies: Vec<(u32, usize)> = Vec::new();
        for (run, offset) in runs.iter().zip(offsets) {
            let to = moved(self.points[run.point as usize], offset)?;
            if run.whole {
                cage.points[run.point as usize] = to;
                continue;
            }
            let new = cage.points.len() as u32;
            cage.points.push(to);
            let id = cage.take_id();
            cage.point_ids.push(id);
            copies.push((run.point, run.faces[0]));
            for &face in &run.faces {
                copy.insert((run.point, face), new);
            }
        }
        for &face in pulled.iter().filter(|_| grows) {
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

    /// How a run's point moves to take each of its faces `distance` along its normal.
    fn way_out(&self, run: &Run, distance: Num) -> Result<Point, Refusal> {
        let id = self.point_ids[run.point as usize];
        let normals: Vec<[f64; 3]> = run.faces.iter().filter_map(|&face| self.normal(face)).collect();
        if normals.is_empty() {
            return Err(Refusal::edit(format!(
                "The faces at point {id} have no area to point along. Drag them instead."
            )));
        }
        let way = offset::way(&normals)
            .ok_or_else(|| Refusal::edit(format!("The faces at point {id} face each other. Drag them instead.")))?;
        let mut moved = [Num::ZERO; 3];
        for (value, way) in moved.iter_mut().zip(way) {
            *value = Num::round(distance.to_f64() * way).ok_or_else(Refusal::out_of_range)?;
        }
        Ok(moved)
    }

    /// The unit normal of a face, from the area it covers. None for a face without area.
    fn normal(&self, face: usize) -> Option<[f64; 3]> {
        let [a, b, c, d] = self.faces[face].map(|corner| self.points[corner as usize].map(|v| i128::from(v.units())));
        // The cross product of the diagonals is twice the area, whatever the shape.
        let u: [i128; 3] = std::array::from_fn(|i| c[i] - a[i]);
        let v: [i128; 3] = std::array::from_fn(|i| d[i] - b[i]);
        let area: [f64; 3] = std::array::from_fn(|i| {
            let (j, k) = ((i + 1) % 3, (i + 2) % 3);
            (u[j] * v[k] - u[k] * v[j]) as f64
        });
        let length = offset::norm(area);
        (length > 0.0).then(|| area.map(|v| v / length))
    }

    /// A new lasting id.
    pub(crate) fn take_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id = id.saturating_add(1);
        id
    }
}

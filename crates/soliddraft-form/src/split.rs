//! Adding a loop of edges.
//!
//! An edge and the edges opposite it, face after face, make a strip that closes on itself.
//! A loop cuts every edge of one strip at the same place, so every face it passes becomes
//! two. With mirrors, the strips through the edge's images are cut at the mirrored places,
//! and a face that two cuts cross becomes a grid.

use std::collections::{BTreeMap, BTreeSet};

use crate::cage::{Cage, MAX_FACES, Point, Refusal};
use crate::number::{Num, SCALE};
use crate::topology::{Topology, corner, edge, next};

/// A whole edge, in units.
const WHOLE: i64 = SCALE;

/// A new point as shares of old ones, in `WHOLE` squared: what names it from every face
/// that meets it, and gives its image in a mirror.
type Shares = Vec<(u32, i128)>;

fn shares(of: impl IntoIterator<Item = (u32, i128)>) -> Shares {
    let mut shares: Shares = of.into_iter().filter(|&(_, share)| share != 0).collect();
    shares.sort_unstable();
    shares
}

impl Cage {
    pub(crate) fn add_loop(&self, ends: [u32; 2], at: Num) -> Result<Cage, Refusal> {
        let position = |id| {
            self.point_index(id).map(|p| p as u32).ok_or_else(|| Refusal::edit(format!("The cage has no point {id}.")))
        };
        let (a, b) = (position(ends[0])?, position(ends[1])?);
        let topology = Topology::new(self.points.len(), &self.faces);
        if topology.face_along(a, b).is_none() {
            return Err(Refusal::edit(format!("Points {} and {} have no edge between them.", ends[0], ends[1])));
        }
        if at <= Num::ZERO || at >= Num::ONE {
            return Err(Refusal::edit("A loop goes between the two ends of an edge."));
        }
        let cuts = self.cuts(&topology, a, b, at.units());
        // The cuts along a face's side, measured from its first point.
        let along = |from: u32, to: u32| -> Vec<i64> {
            let Some(cuts) = cuts.get(&edge(from, to)) else {
                return vec![0, WHOLE];
            };
            let mut places: Vec<i64> =
                cuts.iter().map(|&t| if from < to { t } else { WHOLE - t }).chain([0, WHOLE]).collect();
            places.sort_unstable();
            places
        };
        let grids: Vec<(Vec<i64>, Vec<i64>)> =
            self.faces.iter().map(|face| (along(face[0], face[1]), along(face[1], face[2]))).collect();
        if grids.iter().map(|(u, v)| (u.len() - 1) * (v.len() - 1)).sum::<usize>() > MAX_FACES {
            return Err(Refusal::too_large());
        }

        let mut cage = self.clone();
        let mut made: BTreeMap<Shares, u32> = BTreeMap::new();
        let mut order: Vec<Shares> = Vec::new();
        for (face, (u, v)) in grids.into_iter().enumerate() {
            if u.len() == 2 && v.len() == 2 {
                continue;
            }
            let [p0, p1, p2, p3] = self.faces[face];
            let mut grid = vec![vec![0u32; v.len()]; u.len()];
            for (i, &s) in u.iter().enumerate() {
                for (j, &t) in v.iter().enumerate() {
                    let (s, t) = (i128::from(s), i128::from(t));
                    let (rest_s, rest_t) = (i128::from(WHOLE) - s, i128::from(WHOLE) - t);
                    let key = shares([(p0, rest_s * rest_t), (p1, s * rest_t), (p2, s * t), (p3, rest_s * t)]);
                    grid[i][j] = if let [(old, _)] = key[..] {
                        old
                    } else if let Some(&new) = made.get(&key) {
                        new
                    } else {
                        let new = cage.points.len() as u32;
                        cage.points.push(self.shared_point(&key)?);
                        let id = cage.take_id();
                        cage.point_ids.push(id);
                        made.insert(key.clone(), new);
                        order.push(key);
                        new
                    };
                }
            }
            // Rounding must not put two of a line's points in one place.
            let rows = grid.clone();
            let columns = (0..v.len()).map(|j| grid.iter().map(|row| row[j]).collect::<Vec<_>>());
            for line in rows.into_iter().chain(columns) {
                let at = |point: u32| cage.points[point as usize];
                if at(line[0]) != at(line[line.len() - 1]) && line.windows(2).any(|pair| at(pair[0]) == at(pair[1])) {
                    return Err(Refusal::edit("A loop there would leave edges of no length. Choose another place."));
                }
            }
            for i in 0..u.len() - 1 {
                for j in 0..v.len() - 1 {
                    let cell = [grid[i][j], grid[i + 1][j], grid[i + 1][j + 1], grid[i][j + 1]];
                    // The part at the face's first point keeps its id.
                    if (i, j) == (0, 0) {
                        cage.faces[face] = cell;
                    } else {
                        cage.faces.push(cell);
                        let id = cage.take_id();
                        cage.face_ids.push(id);
                        cage.split_from.push([id, self.face_ids[face]]);
                    }
                }
            }
        }
        for (mirror, kept) in cage.mirrors.iter_mut().zip(&self.mirrors) {
            for key in &order {
                let image = shares(key.iter().map(|&(p, share)| (kept.image[p as usize], share)));
                let &image = made.get(&image).ok_or_else(|| Refusal::edit("That loop cannot keep the mirror."))?;
                mirror.image.push(image);
            }
        }
        Cage::checked(cage)
    }

    /// Where each edge is cut, from its smaller point, by a loop at `at` along the edge
    /// from `a` to `b` and by its images.
    fn cuts(&self, topology: &Topology, a: u32, b: u32, at: i64) -> BTreeMap<(u32, u32), BTreeSet<i64>> {
        let mut cuts: BTreeMap<(u32, u32), BTreeSet<i64>> = BTreeMap::new();
        for (_, image) in self.mirror_group() {
            let start = (image[a as usize], image[b as usize]);
            let mut seen = BTreeSet::from([edge(start.0, start.1)]);
            let mut queue = vec![start];
            // Each edge of the strip with its ends the same way round as the first.
            while let Some((a, b)) = queue.pop() {
                let t = if a < b { at } else { WHOLE - at };
                cuts.entry(edge(a, b)).or_default().insert(t);
                let opposite = [
                    topology.face_along(a, b).map(|f| {
                        let face = &self.faces[f];
                        let i = corner(face, a);
                        (face[(i + 3) % 4], face[(i + 2) % 4])
                    }),
                    topology.face_along(b, a).map(|f| {
                        let face = &self.faces[f];
                        let far = next(face, a);
                        (far, next(face, far))
                    }),
                ];
                for (c, d) in opposite.into_iter().flatten() {
                    if seen.insert(edge(c, d)) {
                        queue.push((c, d));
                    }
                }
            }
        }
        cuts
    }

    fn shared_point(&self, key: &Shares) -> Result<Point, Refusal> {
        let whole = i128::from(WHOLE) * i128::from(WHOLE);
        let mut point = [Num::ZERO; 3];
        for (axis, value) in point.iter_mut().enumerate() {
            let sum = key.iter().map(|&(p, share)| share * i128::from(self.points[p as usize][axis].units())).sum();
            *value = Num::from_ratio(sum, whole).ok_or_else(Refusal::out_of_range)?;
        }
        Ok(point)
    }
}

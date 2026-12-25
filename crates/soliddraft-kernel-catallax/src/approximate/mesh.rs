//! The mesh an imported body that is not exact is written with.
//!
//! The display divides the faces up and may stray from them. Here a side of a triangle that
//! leaves its face by more than the chord asked for is halved, and the new point carried onto
//! the face, or onto both faces of an edge. The mesh is then measured against them.

use std::collections::HashMap;

use catallax_import::tolerant::native::NativeLocation;
use catallax_numbers::{Decider, Refusal};

use super::cover::{Known, ON_FACE, Surfaces};
use super::*;

/// Past this many triangles no side is halved, and the mesh says how far it strays.
const MOST_TRIANGLES: usize = 2_000_000;
/// Each pass halves a side once, so this is far past any chord a file is written to.
const PASSES: usize = 24;
/// The inside of a triangle is measured at these weights of its corners.
const INSIDE: [[f64; 3]; 4] = [
    [1.0 / 3.0; 3],
    [2.0 / 3.0, 1.0 / 6.0, 1.0 / 6.0],
    [1.0 / 6.0, 2.0 / 3.0, 1.0 / 6.0],
    [1.0 / 6.0, 1.0 / 6.0, 2.0 / 3.0],
];

/// Triangles on their faces: the points, and each triangle's corners and face.
pub(super) struct Fitted {
    pub positions: Vec<[f64; 3]>,
    pub triangles: Vec<([usize; 3], String)>,
    /// The greatest distance found from the faces and edges, mm.
    pub stray: Option<f64>,
}

/// A side by its corners, lowest first.
type Side = [usize; 2];

fn side(a: usize, b: usize) -> Side {
    [a.min(b), a.max(b)]
}

struct Net<'a, 's> {
    surfaces: &'a Surfaces<'s>,
    keys: Vec<&'a str>,
    points: Vec<Vec3>,
    triangles: Vec<([usize; 3], usize)>,
    seeds: HashMap<(usize, usize), NativeLocation>,
    known: HashMap<usize, Known>,
    /// How far each corner is from each of its faces.
    corners: HashMap<(usize, usize), Option<f64>>,
    /// How far each side's middle, and each triangle's inside, was found to be.
    sided: HashMap<Side, Option<f64>>,
    inner: HashMap<[usize; 3], f64>,
    chord: f64,
}

impl Net<'_, '_> {
    /// The point of these faces nearest `point`: of one face, or where two or more meet.
    fn onto(
        &mut self,
        point: Vec3,
        faces: &[usize],
        near: &[usize],
        dec: &mut Decider,
    ) -> Result<Option<(Vec3, Vec<NativeLocation>)>, Refusal> {
        let mut seeds: Vec<Option<NativeLocation>> = faces
            .iter()
            .map(|face| {
                let near = near.iter().find_map(|corner| self.seeds.get(&(*corner, *face)));
                near.copied().or_else(|| self.known.get(face)?.near(point).1)
            })
            .collect();
        let mut on = point;
        // A foot found from the corners' own that is near for their distance apart is
        // theirs; only a farther one is worth searching the whole surface for.
        let mut span: f64 = 0.0;
        for a in near {
            for b in near {
                span = span.max(self.points[*a].distance(self.points[*b]));
            }
        }
        let reach = self.chord.max(span * 0.25);
        // Faces that meet take turns until the point stays on all of them.
        for _ in 0..32 {
            let mut moved: f64 = 0.0;
            for (face, seed) in faces.iter().zip(&mut seeds) {
                let Some(surface) = self.surfaces.get(self.keys[*face]) else { return Ok(None) };
                let Some(foot) = surface.foot(on, *seed, reach, dec)? else { return Ok(None) };
                moved = moved.max(foot.point.distance(on));
                on = foot.point;
                *seed = Some(foot.at);
            }
            if faces.len() == 1 || moved <= 1e-7 {
                break;
            }
        }
        Ok(seeds.into_iter().collect::<Option<Vec<_>>>().map(|at| (on, at)))
    }

    /// How far a point of a triangle of `face` is from it.
    fn off(&mut self, point: Vec3, face: usize, near: &[usize], dec: &mut Decider) -> Result<Option<f64>, Refusal> {
        Ok(self.onto(point, &[face], near, dec)?.map(|(on, _)| on.distance(point)))
    }

    fn corner(&mut self, corner: usize, face: usize, dec: &mut Decider) -> Result<Option<f64>, Refusal> {
        if let Some(off) = self.corners.get(&(corner, face)) {
            return Ok(*off);
        }
        let Some(surface) = self.surfaces.get(self.keys[face]) else { return Ok(None) };
        let point = self.points[corner];
        // A corner made here was carried onto the face, and its place is at hand.
        let made = match self.seeds.get(&(corner, face)) {
            Some(at) => surface.foot(point, Some(*at), ON_FACE, dec)?.map(|foot| (foot.point.distance(point), foot.at)),
            None => None,
        };
        let found = match made {
            Some(made) => Some(made),
            None => match self.known.entry(face).or_default().find(surface, point, dec)? {
                (off, Some(foot)) => Some((off, foot.at)),
                _ => None,
            },
        };
        let off = found.map(|(off, _)| off);
        if let Some((_, at)) = found {
            self.seeds.insert((corner, face), at);
        }
        self.corners.insert((corner, face), off);
        Ok(off)
    }

    /// Every side's faces.
    fn sides(&self) -> HashMap<Side, Vec<usize>> {
        let mut sides: HashMap<Side, Vec<usize>> = HashMap::new();
        for ([a, b, c], face) in &self.triangles {
            for pair in [side(*a, *b), side(*b, *c), side(*c, *a)] {
                let faces = sides.entry(pair).or_default();
                if !faces.contains(face) {
                    faces.push(*face);
                }
            }
        }
        sides
    }

    /// A corner written off its faces is carried onto them, where that moves it less than
    /// half of its shortest side.
    fn settle(&mut self, dec: &mut Decider) -> Result<(), Refusal> {
        let mut faces: Vec<Vec<usize>> = vec![Vec::new(); self.points.len()];
        let mut room = vec![f64::INFINITY; self.points.len()];
        for (corners, face) in &self.triangles {
            for (i, &at) in corners.iter().enumerate() {
                if !faces[at].contains(face) {
                    faces[at].push(*face);
                }
                let to = self.points[corners[(i + 1) % 3]].distance(self.points[at]);
                let from = self.points[corners[(i + 2) % 3]].distance(self.points[at]);
                room[at] = room[at].min(to.min(from) / 2.0);
            }
        }
        // One found off its face before any was found on it may lie on the surface's other sheet.
        for again in [false, true] {
            for (at, faces) in faces.iter().enumerate() {
                for &face in faces {
                    if again && self.corner(at, face, dec)?.is_some_and(|off| off > ON_FACE) {
                        self.corners.remove(&(at, face));
                        self.seeds.remove(&(at, face));
                    }
                    self.corner(at, face, dec)?;
                }
            }
        }
        for (at, faces) in faces.iter().enumerate() {
            let mut worst: f64 = 0.0;
            for &face in faces {
                worst = worst.max(self.corner(at, face, dec)?.unwrap_or(0.0));
            }
            if worst <= self.chord * 0.25 {
                continue;
            }
            let from = self.points[at];
            let Some((on, _)) = self.onto(from, faces, &[at], dec)? else { continue };
            if on.distance(from) > room[at] {
                continue;
            }
            self.points[at] = on;
            for &face in faces {
                self.corners.remove(&(at, face));
            }
        }
        Ok(())
    }

    /// The point that halves a side, carried onto its faces, and how far the side's own
    /// middle is from it.
    fn middle(
        &mut self,
        pair: Side,
        faces: &[usize],
        dec: &mut Decider,
    ) -> Result<Option<(Vec3, Vec<NativeLocation>, f64)>, Refusal> {
        let middle = (self.points[pair[0]] + self.points[pair[1]]) * 0.5;
        Ok(self.onto(middle, faces, &pair, dec)?.map(|(on, at)| (on, at, on.distance(middle))))
    }

    /// The farthest of a triangle's inner points from its face. It stops at the first past
    /// `most`, and keeps the answer only when it looked at all of them.
    fn inside(
        &mut self,
        corners: [usize; 3],
        face: usize,
        most: f64,
        dec: &mut Decider,
    ) -> Result<Option<f64>, Refusal> {
        if let Some(off) = self.inner.get(&corners) {
            return Ok(Some(*off));
        }
        let [a, b, c] = corners.map(|corner| self.points[corner]);
        let mut far: f64 = 0.0;
        for [u, v, w] in INSIDE {
            let Some(off) = self.off(a * u + b * v + c * w, face, &corners, dec)? else { return Ok(None) };
            far = far.max(off);
            if far > most {
                return Ok(Some(far));
            }
        }
        self.inner.insert(corners, far);
        Ok(Some(far))
    }

    /// Halves the sides that leave the faces, until none does or halving cannot help.
    fn refine(&mut self, dec: &mut Decider) -> Result<(), Refusal> {
        let target = self.chord * 0.9;
        for _ in 0..PASSES {
            dec.check_deadline()?;
            let sides = self.sides();
            let mut halved: HashMap<Side, usize> = HashMap::new();
            let triangles = self.triangles.clone();
            for (corners, face) in &triangles {
                let pairs: [Side; 3] = std::array::from_fn(|i| side(corners[i], corners[(i + 1) % 3]));
                for pair in pairs {
                    // A side kept in an earlier pass stays kept.
                    if self.sided.contains_key(&pair) || halved.contains_key(&pair) {
                        continue;
                    }
                    let faces = &sides[&pair];
                    let found = self.middle(pair, faces, dec)?;
                    let measured = found.as_ref().map(|(_, _, off)| *off);
                    let mut given: f64 = 0.0;
                    for &face in faces {
                        for corner in pair {
                            given = given.max(self.corner(corner, face, dec)?.unwrap_or(0.0));
                        }
                    }
                    match found {
                        // Halving cannot bring a side nearer than its own corners are.
                        Some((on, at, off)) if off > target && off > given * 0.75 => {
                            self.halve(&mut halved, pair, faces, on, &at, off);
                        }
                        _ => {}
                    }
                    if !halved.contains_key(&pair) {
                        self.sided.insert(pair, measured);
                    }
                }
                if pairs.iter().any(|pair| halved.contains_key(pair)) {
                    continue;
                }
                // Sides on a curved face can lie close to it while its inside does not.
                let mut given: f64 = 0.0;
                for &corner in corners {
                    given = given.max(self.corner(corner, *face, dec)?.unwrap_or(0.0));
                }
                let most = target.max(given * 1.25);
                let off = self.inside(*corners, *face, most, dec)?.unwrap_or(0.0);
                if off > most {
                    let longest = pairs
                        .into_iter()
                        .max_by(|p, q| {
                            let long = |s: &Side| self.points[s[0]].distance(self.points[s[1]]);
                            long(p).total_cmp(&long(q))
                        })
                        .expect("three sides");
                    let faces = &sides[&longest];
                    if let Some((on, at, _)) = self.middle(longest, faces, dec)? {
                        self.halve(&mut halved, longest, faces, on, &at, off);
                        self.sided.remove(&longest);
                    }
                }
            }
            if halved.is_empty() || self.triangles.len() + 2 * halved.len() > MOST_TRIANGLES {
                break;
            }
            self.split(&halved);
        }
        Ok(())
    }

    /// Adds the point that halves `pair`, unless the side is too short to matter or the
    /// point is so far off that it belongs to another part of the face.
    fn halve(
        &mut self,
        halved: &mut HashMap<Side, usize>,
        pair: Side,
        faces: &[usize],
        on: Vec3,
        at: &[NativeLocation],
        off: f64,
    ) {
        let [a, b] = pair.map(|corner| self.points[corner]);
        let length = a.distance(b);
        if length <= self.chord || off > length || on.distance(a) <= 1e-9 || on.distance(b) <= 1e-9 {
            return;
        }
        let new = self.points.len();
        self.points.push(on);
        for (&face, &at) in faces.iter().zip(at) {
            self.seeds.insert((new, face), at);
        }
        halved.insert(pair, new);
    }

    /// Cuts each triangle along its halved sides, so neighbours still meet corner to corner.
    fn split(&mut self, halved: &HashMap<Side, usize>) {
        let mut out = Vec::with_capacity(self.triangles.len() + 2 * halved.len());
        for &(corners, face) in &self.triangles {
            let middles: [Option<usize>; 3] =
                std::array::from_fn(|i| halved.get(&side(corners[i], corners[(i + 1) % 3])).copied());
            let count = middles.iter().flatten().count();
            // Turn the triangle so that side 0 is halved, and side 2 is not when one is not.
            let turn = match count {
                1 => (0..3).find(|&i| middles[i].is_some()),
                2 => (0..3).find(|&i| middles[(i + 2) % 3].is_none()),
                _ => None,
            }
            .unwrap_or(0);
            let [a, b, c]: [usize; 3] = std::array::from_fn(|i| corners[(i + turn) % 3]);
            let [ab, bc, ca]: [Option<usize>; 3] = std::array::from_fn(|i| middles[(i + turn) % 3]);
            let cut = match (ab, bc, ca) {
                (Some(ab), Some(bc), Some(ca)) => vec![[a, ab, ca], [ab, b, bc], [ca, bc, c], [ab, bc, ca]],
                (Some(ab), Some(bc), None) => {
                    let long = |p: usize, q: usize| self.points[p].distance(self.points[q]);
                    if long(a, bc) <= long(ab, c) {
                        vec![[ab, b, bc], [a, ab, bc], [a, bc, c]]
                    } else {
                        vec![[ab, b, bc], [a, ab, c], [ab, bc, c]]
                    }
                }
                (Some(ab), None, None) => vec![[a, ab, c], [ab, b, c]],
                _ => vec![[a, b, c]],
            };
            out.extend(cut.into_iter().map(|corners| (corners, face)));
        }
        self.triangles = out;
    }

    /// The greatest distance of the mesh from its faces and edges, or `None` where some
    /// point could not be measured.
    fn stray(&mut self, dec: &mut Decider) -> Result<Option<f64>, Refusal> {
        let sides = self.sides();
        let mut most: f64 = 0.0;
        for (pair, faces) in &sides {
            let off = match self.sided.get(pair) {
                Some(off) => *off,
                None => self.middle(*pair, faces, dec)?.map(|(_, _, off)| off),
            };
            let Some(off) = off else { return Ok(None) };
            most = most.max(off);
        }
        let triangles = self.triangles.clone();
        for (corners, face) in &triangles {
            dec.check_deadline()?;
            for &corner in corners {
                let Some(off) = self.corner(corner, *face, dec)? else { return Ok(None) };
                most = most.max(off);
            }
            let Some(off) = self.inside(*corners, *face, f64::INFINITY, dec)? else { return Ok(None) };
            most = most.max(off);
        }
        Ok(Some(most))
    }
}

/// The display's triangles brought to within `chord` of `surfaces` where they allow, and
/// measured there.
pub(super) fn fit(sample: &Sample, surfaces: &Surfaces<'_>, chord: f64, dec: &mut Decider) -> Result<Fitted, Refusal> {
    let positions: Vec<Vec3> = sample.positions.iter().copied().map(Vec3::from).collect();
    let corners: Vec<[usize; 3]> = sample.triangles.iter().map(|t| t.vertices).collect();
    // An open display is written whole.
    let (used, ids) = match closing(&positions, &corners) {
        Ok(closed) => closed,
        Err(_) => {
            let mut welded: BTreeMap<[u64; 3], usize> = BTreeMap::new();
            let ids = positions
                .iter()
                .map(|p| {
                    let next = welded.len();
                    *welded.entry([p.x, p.y, p.z].map(|v| (v + 0.0).to_bits())).or_insert(next)
                })
                .collect();
            ((0..corners.len()).collect(), ids)
        }
    };
    let mut points = vec![Vec3::ZERO; ids.iter().max().map_or(0, |most| most + 1)];
    for (at, &id) in ids.iter().enumerate() {
        points[id] = positions[at];
    }
    let mut keys: Vec<&str> = Vec::new();
    let mut known: HashMap<&str, usize> = HashMap::new();
    let triangles = used
        .into_iter()
        .filter_map(|t| {
            let [a, b, c] = corners[t].map(|v| ids[v]);
            let key = sample.triangles[t].face.as_str();
            let face = *known.entry(key).or_insert_with(|| {
                keys.push(key);
                keys.len() - 1
            });
            (a != b && b != c && c != a).then_some(([a, b, c], face))
        })
        .collect();
    let mut net = Net {
        surfaces,
        keys,
        points,
        triangles,
        seeds: HashMap::new(),
        known: HashMap::new(),
        corners: HashMap::new(),
        sided: HashMap::new(),
        inner: HashMap::new(),
        chord,
    };
    net.settle(dec)?;
    net.refine(dec)?;
    let stray = net.stray(dec)?;
    Ok(Fitted {
        positions: net.points.iter().map(|p| [p.x, p.y, p.z]).collect(),
        triangles: net.triangles.iter().map(|(corners, face)| (*corners, net.keys[*face].to_owned())).collect(),
        stray,
    })
}

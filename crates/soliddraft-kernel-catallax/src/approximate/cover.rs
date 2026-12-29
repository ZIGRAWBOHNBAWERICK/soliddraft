//! Mass properties of an imported body, measured on its real faces.
//!
//! The display's triangles only divide the faces up, and may stray from them. Each side and
//! centre of a triangle is carried to the face's own surface, and each side two faces share
//! to both, which puts it on their edge. The integrals are taken over the flat triangles and
//! over their quarters on the faces, and carried on from the two. Where walking every
//! triangle takes more than the allowance, a sample of them spread by area stands for all.

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use catallax_import::tolerant::native::{NativeLocation, NativeSurface};
use catallax_numbers::{Decider, Refusal};

use super::*;

/// The most of the volume that may be in doubt. Past it the display strays too far from the
/// faces to divide them up, and the part gets no numbers.
const MOST_IN_DOUBT: f64 = 0.005;

/// A surface the file holds, or one read back from a written body.
pub(crate) enum Source<'a> {
    Held(&'a NativeSurface),
    Read(Box<NativeSurface>),
}

/// Whether a refusal says the allowance ended, and nothing about the geometry.
pub(super) fn ran_out(refusal: &Refusal) -> bool {
    refusal.code.contains("budget") || refusal.code.contains("deadline")
}

/// A face's surface.
pub(crate) struct Surface<'a> {
    source: Source<'a>,
    /// Whether the face looks along the surface's normal.
    along: bool,
}

impl<'a> Surface<'a> {
    pub(crate) fn new(source: Source<'a>, along: bool) -> Self {
        Self { source, along }
    }

    fn native(&self) -> &NativeSurface {
        match &self.source {
            Source::Held(surface) => surface,
            Source::Read(surface) => surface,
        }
    }

    /// The point of the whole surface nearest `point`. A place near it saves work and keeps the
    /// parameters on the same turn.
    pub(super) fn foot(
        &self,
        point: Vec3,
        near: Option<NativeLocation>,
        dec: &mut Decider,
    ) -> Result<Option<Foot>, Refusal> {
        match self.native().project([point.x, point.y, point.z], near, dec).map_err(imported::error) {
            Ok(found) => {
                let on = Vec3::from(found.sample.point_mm);
                Ok(on.distance(point).is_finite().then_some(Foot { point: on, at: found.location }))
            }
            Err(refusal) if ran_out(&refusal) => Err(refusal),
            Err(_) => Ok(None),
        }
    }

    /// The face's outward direction at a foot, where the surface has one.
    pub(super) fn outward(&self, at: NativeLocation, dec: &mut Decider) -> Option<Vec3> {
        let normal = Vec3::from(self.native().sampled_normal(at, dec).ok()??).normalized()?;
        Some(if self.along { normal } else { -normal })
    }
}

/// Each face's surface by the face's key.
pub(crate) type Surfaces<'a> = BTreeMap<String, Surface<'a>>;

/// Why there is no measurement.
#[derive(Debug)]
pub(crate) enum Gap {
    /// The display does not follow the faces.
    Uncovered,
    /// The display is open or encloses nothing, in words.
    Display(&'static str),
    /// Measuring it closely enough takes more than the allowance.
    Costly,
    Refused(Refusal),
}

impl From<Refusal> for Gap {
    fn from(refusal: Refusal) -> Self {
        Self::Refused(refusal)
    }
}

/// A body measured on its faces.
#[derive(Clone, Debug)]
pub(crate) struct Measured {
    pub mass: MassProperties,
    pub faces: Faces,
    /// Whether more to spend would give the same numbers: they are not from a sample of the
    /// triangles, nor in place of a measurement that ended early.
    pub settled: bool,
}

/// Where each face's own area and centroid come from.
#[derive(Clone, Debug)]
pub(crate) enum Faces {
    /// The display sample: the body was not measured face by face.
    Display,
    /// Measured with the body, by face key. A face too detailed to measure is not there.
    Measured(BTreeMap<String, (f64, Vec3)>),
}

/// About how many triangles are walked first, spread over each face by area. They tell
/// whether the walk of every triangle fits the allowance, and are what is measured from
/// when it does not.
const SAMPLE: usize = 1500;

/// The fewest triangles of a face the sample takes, where the face has as many.
const PER_FACE: usize = 16;

/// The most one triangle of the sample may take, so that a few cannot spend the rest.
const TRIANGLE_WORK: u64 = crate::MASS_WORK / 200;

/// The most the walk of every triangle may take once the sample has been walked. A fixed
/// share, so that a caller with more to spare gets the same answer.
pub(crate) const WALK_WORK: u64 = crate::MASS_WORK / 4 * 3;

#[derive(Clone, Copy)]
pub(super) struct Foot {
    pub(super) point: Vec3,
    pub(super) at: NativeLocation,
}

/// Where a corner of the display lies on a face's surface.
struct Corner {
    /// How far it is from the surface, and the nearest point there.
    off: f64,
    foot: Option<Foot>,
}

/// Where one face's corners and sides lie on its surface.
#[derive(Default)]
struct Places {
    corners: HashMap<usize, Corner>,
    middles: HashMap<[usize; 2], NativeLocation>,
}

impl Places {
    fn corner(&mut self, surface: &Surface<'_>, id: usize, point: Vec3, dec: &mut Decider) -> Result<(), Refusal> {
        if let Entry::Vacant(unknown) = self.corners.entry(id) {
            let foot = surface.foot(point, None, dec)?;
            let off = foot.map_or(f64::INFINITY, |foot| foot.point.distance(point));
            unknown.insert(Corner { off, foot });
        }
        Ok(())
    }

    /// The foot of `point`, near those of these corners.
    fn near(
        &self,
        surface: &Surface<'_>,
        point: Vec3,
        corners: &[usize],
        dec: &mut Decider,
    ) -> Result<Option<Foot>, Refusal> {
        let near = corners.iter().find_map(|corner| self.corners.get(corner)?.foot);
        surface.foot(point, near.map(|foot| foot.at), dec)
    }
}

/// The walk over the display's triangles.
struct Walk<'a, 's> {
    surfaces: &'a Surfaces<'s>,
    chord: f64,
    places: HashMap<&'a str, Places>,
    /// The middle of each side, on its face or edge, by the corners it joins.
    middles: HashMap<[usize; 2], Vec3>,
}

impl<'a> Walk<'a, '_> {
    /// The middle of the side between two corners of `face`'s triangle, whose other triangle
    /// is of face `other`.
    fn middle(
        &mut self,
        side: [usize; 2],
        ends: [Vec3; 2],
        face: &'a str,
        other: &'a str,
        dec: &mut Decider,
    ) -> Result<Vec3, Gap> {
        if let Some(on) = self.middles.get(&side) {
            return Ok(*on);
        }
        let faces = if face == other { &[face][..] } else { &[face, other] };
        for face in faces {
            let surface = self.surfaces.get(*face).ok_or(Gap::Uncovered)?;
            let places = self.places.entry(face).or_default();
            for i in [0, 1] {
                places.corner(surface, side[i], ends[i], dec)?;
            }
        }
        let mut on = (ends[0] + ends[1]) * 0.5;
        // On an edge the two faces take turns until the point stays on both.
        for turn in 0..16 {
            let face = faces[turn % faces.len()];
            let surface = self.surfaces.get(face).ok_or(Gap::Uncovered)?;
            let places = self.places.entry(face).or_default();
            let next = match places.middles.get(&side) {
                Some(at) => surface.foot(on, Some(*at), dec)?,
                None => places.near(surface, on, &side, dec)?,
            }
            .ok_or(Gap::Uncovered)?;
            places.middles.insert(side, next.at);
            let moved = next.point.distance(on);
            on = next.point;
            if faces.len() == 1 || (turn > 0 && moved <= 1e-6) {
                break;
            }
        }
        self.middles.insert(side, on);
        Ok(on)
    }
}

/// The solid the display closes, and the surfaces to carry it onto.
struct Solid<'a> {
    sample: &'a Sample,
    positions: Vec<Vec3>,
    triangles: Vec<[usize; 3]>,
    /// The triangles that close it, and each point's welded id.
    used: Vec<usize>,
    ids: Vec<usize>,
    /// The face on each directed side.
    owner: HashMap<[usize; 2], &'a str>,
}

/// One triangle carried onto its face.
struct Patch {
    /// What the curved triangle adds to the flat one: the integrals over the thin solid
    /// between them. Its sides are closed, so it counts alike wherever it is taken from,
    /// and the sides of neighbours cancel.
    change: Moments,
    /// Its area along the face's own direction.
    covers: f64,
    centroid: Vec3,
    /// The volume its centre shows the quarters still miss.
    missed: f64,
    /// The most volume the display's corners add by being off the face.
    loose: f64,
}

/// What a walk adds to the flat triangles, each triangle by its weight.
struct Change<'a> {
    moments: Moments,
    missed: f64,
    loose: f64,
    /// Each face's added area and area moment.
    faces: BTreeMap<&'a str, (f64, Vec3)>,
}

impl<'a> Solid<'a> {
    fn new(sample: &'a Sample) -> Result<Self, Gap> {
        let positions: Vec<Vec3> = sample.positions.iter().copied().map(Vec3::from).collect();
        let triangles: Vec<[usize; 3]> = sample.triangles.iter().map(|t| t.vertices).collect();
        let (used, ids) = closing(&positions, &triangles).map_err(Gap::Display)?;
        let mut solid = Self { sample, positions, triangles, used, ids, owner: HashMap::new() };
        let owner = solid
            .used
            .iter()
            .flat_map(|&t| solid.sides(t).map(|side| (side, sample.triangles[t].face.as_str())))
            .collect();
        solid.owner = owner;
        Ok(solid)
    }

    fn corners(&self, t: usize) -> [Vec3; 3] {
        self.triangles[t].map(|v| self.positions[v])
    }

    fn area(&self, t: usize) -> f64 {
        let [a, b, c] = self.corners(t);
        (b - a).cross(c - a).length() * 0.5
    }

    fn sides(&self, t: usize) -> [[usize; 2]; 3] {
        let [a, b, c] = self.triangles[t].map(|v| self.ids[v]);
        [[a, b], [b, c], [c, a]]
    }

    fn face(&self, t: usize) -> &'a str {
        self.sample.triangles[t].face.as_str()
    }

    fn middle_of_box(&self) -> Vec3 {
        box_middle(self.used.iter().flat_map(|t| self.corners(*t)))
    }
}

impl<'a> Walk<'a, '_> {
    fn patch(&mut self, solid: &Solid<'a>, t: usize, dec: &mut Decider) -> Result<Patch, Gap> {
        let key = solid.face(t);
        let surface = self.surfaces.get(key).ok_or(Gap::Uncovered)?;
        let corner = solid.corners(t);
        let shared = solid.sides(t).map(|[a, b]| [a.min(b), a.max(b)]);
        let mut middle = [Vec3::ZERO; 3];
        for (i, [from, to]) in solid.sides(t).into_iter().enumerate() {
            let other = solid.owner.get(&[to, from]).copied().filter(|other| *other != key).unwrap_or(key);
            let (from_point, to_point) = (corner[i], corner[(i + 1) % 3]);
            let ends = if from <= to { [from_point, to_point] } else { [to_point, from_point] };
            middle[i] = self.middle(shared[i], ends, key, other, dec)?;
        }
        let places = self.places.entry(key).or_default();
        let outward = shared.map(|side| surface.outward(*places.middles.get(&side)?, dec));
        // How far each corner is off the face.
        let off = solid.triangles[t].map(|v| places.corners.get(&solid.ids[v]).map_or(0.0, |corner| corner.off));
        let [a, b, c] = corner;
        let [ab, bc, ca] = middle;
        // The centre of the curved triangle through the three middles and the corners' feet: a
        // corner off the face says nothing of how the face curves.
        let feet = [0, 1, 2].map(|i| {
            let foot = places.corners.get(&solid.ids[solid.triangles[t][i]]).and_then(|corner| corner.foot);
            foot.map_or(corner[i], |foot| foot.point)
        });
        let centre = (ab + bc + ca) * (4.0 / 9.0) - (feet[0] + feet[1] + feet[2]) * (1.0 / 9.0);
        let near = shared.iter().find_map(|side| places.middles.get(side)).copied();
        let area = solid.area(t);
        let on = surface.foot(centre, near, dec)?.ok_or(Gap::Uncovered)?;
        // The curved triangle's area, by its direction at the three middles. Measured along
        // the face's own, so what is folded or stands off the face does not add to it.
        let mut covers = 0.0;
        for (i, outward) in outward.into_iter().enumerate() {
            let [from, to, far] = [corner[i], corner[(i + 1) % 3], corner[(i + 2) % 3]];
            let inward = (middle[(i + 1) % 3] + middle[(i + 2) % 3] - middle[i]) * 2.0 - from - far;
            let patch = (to - from).cross(inward) * 0.5;
            covers += outward.map_or(patch.length(), |outward| patch.dot(outward)) / 3.0;
        }
        let quarters = [[a, ab, ca], [ab, b, bc], [ca, bc, c], [ab, bc, ca]];
        let middle_of = |[p, q, r]: [Vec3; 3]| (p + q + r) * (1.0 / 3.0);
        let across = |[p, q, r]: [Vec3; 3]| (q - p).cross(r - p) * 0.5;
        let area_of = |of: [Vec3; 3]| across(of).length();
        let mut change = Moments::about(middle_of(corner));
        let (mut fine_area, mut fine_moment) = (0.0, Vec3::ZERO);
        for quarter in quarters {
            change.add(quarter, 1.0);
            fine_area += area_of(quarter);
            fine_moment = fine_moment + middle_of(quarter) * area_of(quarter);
        }
        change.add(corner, -1.0);
        for [from, on, to] in [[a, ab, b], [b, bc, c], [c, ca, a]] {
            change.add([from, on, to], -1.0);
        }
        let flat_centroid = middle_of(corner);
        let fine_centroid = if fine_area > 0.0 { fine_moment * (1.0 / fine_area) } else { flat_centroid };
        Ok(Patch {
            change,
            covers,
            centroid: fine_centroid + (fine_centroid - flat_centroid) * (1.0 / 3.0),
            missed: area * on.point.distance(centre),
            loose: loose(off, across(corner), [across(quarters[0]), across(quarters[1]), across(quarters[2])], corner),
        })
    }
}

/// The most volume that corners `off` their face add to a triangle, by the areas of the
/// triangle and of the quarter at each corner, with their directions.
///
/// Moving a corner by `d` changes a flat triangle's volume by a third of `d` along its area.
/// The volume is four thirds of the quarters' less a third of the triangle's, so a corner
/// counts by how far four times its quarter is from the triangle. On a flat face they are
/// equal and the corner counts for nothing: the middles of the sides, which are on the
/// face, carry it all. What is left is the square of the distance along the longest side.
fn loose(off: [f64; 3], whole: Vec3, quarters: [Vec3; 3], [a, b, c]: [Vec3; 3]) -> f64 {
    // A corner that was not found may be anywhere.
    if off.iter().any(|off| !off.is_finite()) {
        return f64::INFINITY;
    }
    let first: f64 = off.iter().zip(quarters).map(|(off, quarter)| off * (quarter * 4.0 - whole).length()).sum();
    let longest = a.distance(b).max(b.distance(c)).max(c.distance(a));
    first / 9.0 + off.iter().sum::<f64>().powi(2) * longest / 54.0
}

impl<'a> Change<'a> {
    fn new(origin: Vec3) -> Self {
        Self { moments: Moments::about(origin), missed: 0.0, loose: 0.0, faces: BTreeMap::new() }
    }

    /// Adds what one face's walk found, `times` over.
    fn add_face(&mut self, face: &Change<'a>, times: f64) {
        self.moments.add_moved(&face.moments, times);
        self.missed += times * face.missed;
        self.loose += times * face.loose;
        for (key, (area, moment)) in &face.faces {
            let (total, sum) = self.faces.entry(key).or_insert((0.0, Vec3::ZERO));
            *total += times * area;
            *sum = *sum + *moment * times;
        }
    }

    fn add(&mut self, solid: &Solid<'a>, t: usize, patch: &Patch, weight: f64) {
        self.moments.add_moved(&patch.change, weight);
        self.missed += weight * patch.missed;
        self.loose += weight * patch.loose;
        let flat = solid.area(t);
        let [a, b, c] = solid.corners(t);
        let (area, moment) = self.faces.entry(solid.face(t)).or_insert((0.0, Vec3::ZERO));
        *area += weight * (patch.covers - flat);
        *moment = *moment + (patch.centroid * patch.covers - (a + b + c) * (flat / 3.0)) * weight;
    }
}

/// `count` picks from `of` spread by area, each with the weight that makes the picks stand
/// for all of them. A triangle wider than a pick's share is taken for itself.
fn spread(solid: &Solid<'_>, of: &[usize], count: usize) -> Vec<(usize, f64)> {
    if count >= of.len() {
        return of.iter().map(|t| (*t, 1.0)).collect();
    }
    let total: f64 = of.iter().map(|t| solid.area(*t)).sum();
    let wide = |t: usize| solid.area(t) * count as f64 >= total;
    let mut picks: Vec<(usize, f64)> = of.iter().filter(|t| wide(**t)).map(|t| (*t, 1.0)).collect();
    let rest: f64 = of.iter().filter(|t| !wide(**t)).map(|t| solid.area(*t)).sum();
    let step = rest / count.saturating_sub(picks.len()).max(1) as f64;
    let (mut reached, mut next) = (0.0, step * 0.5);
    for &t in of.iter().filter(|t| !wide(**t)) {
        reached += solid.area(t);
        if step > 0.0 && next < reached {
            let mut times = 0.0;
            while next < reached {
                times += 1.0;
                next += step;
            }
            picks.push((t, times * step / solid.area(t)));
        }
    }
    picks
}

/// Walks every triangle of `of`, widest first: a display that strays from its faces shows
/// it early.
fn walk_all<'a>(
    walk: &mut Walk<'a, '_>,
    solid: &Solid<'a>,
    mut of: Vec<usize>,
    most: f64,
    dec: &mut Decider,
) -> Result<Change<'a>, Gap> {
    of.sort_by(|a, b| solid.area(*b).total_cmp(&solid.area(*a)));
    let mut change = Change::new(solid.middle_of_box());
    for t in of {
        let patch = walk.patch(solid, t, dec)?;
        change.add(solid, t, &patch, 1.0);
        if change.missed > most {
            return Err(Gap::Uncovered);
        }
    }
    Ok(change)
}

/// One face of the sample: its triangles, and what the walk of the picked ones found.
struct Part<'a> {
    area: f64,
    of: Vec<usize>,
    change: Change<'a>,
    /// The area the walked picks stand for, and the volume each adds per area.
    stood: f64,
    shares: Vec<f64>,
}

impl Part<'_> {
    fn new(origin: Vec3) -> Self {
        Self { area: 0.0, of: Vec::new(), change: Change::new(origin), stood: 0.0, shares: Vec::new() }
    }

    /// How far in volume the picks may be off all of the face's triangles, which are drawn
    /// within `chord` of it: the variance of what they add, and where fewer than two were
    /// measured, which says nothing of how the others differ, the most there can be.
    fn doubt(&self, chord: f64) -> (f64, f64) {
        let n = self.shares.len() as f64;
        match self.shares.len() {
            all if all >= self.of.len() => (0.0, 0.0),
            0 | 1 => (0.0, self.area * chord),
            _ => {
                let mean = self.shares.iter().sum::<f64>() / n;
                let spread = self.shares.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / (n - 1.0);
                (self.area * self.area * spread / n, 0.0)
            }
        }
    }
}

/// What the walk of every triangle adds, or where that takes more than `walk_work`, a
/// sample of them, with how far in volume the sample may be off.
fn walk_or_sample<'a>(
    walk: &mut Walk<'a, '_>,
    solid: &Solid<'a>,
    most: f64,
    walk_work: u64,
    dec: &mut Decider,
) -> Result<(Change<'a>, Option<f64>), Gap> {
    if solid.used.len() <= SAMPLE {
        return Ok((walk_all(walk, solid, solid.used.clone(), most, dec)?, None));
    }
    let origin = solid.middle_of_box();
    let mut faces: BTreeMap<&str, Part<'a>> = BTreeMap::new();
    for &t in &solid.used {
        let face = faces.entry(solid.face(t)).or_insert_with(|| Part::new(origin));
        face.area += solid.area(t);
        face.of.push(t);
    }
    let total: f64 = faces.values().map(|face| face.area).sum();
    let mut picks: Vec<(usize, f64)> = faces
        .values()
        .flat_map(|face| spread(solid, &face.of, ((SAMPLE as f64 * face.area / total) as usize).max(PER_FACE)))
        .collect();
    // The widest triangles first: a display that strays from its faces shows it early.
    picks.sort_by(|a, b| solid.area(b.0).total_cmp(&solid.area(a.0)));
    let (mut costly, mut missed) = (0, 0.0);
    let before = catallax_numbers::current_operation_work().used;
    for &(t, weight) in &picks {
        // With less left than a triangle may take, running out is the caller's allowance
        // ending and says nothing about the triangle.
        let short = catallax_numbers::operation_work_left().is_some_and(|left| left < TRIANGLE_WORK);
        let (patch, ran_out) = catallax_numbers::shared_attempt(TRIANGLE_WORK, || walk.patch(solid, t, dec));
        if ran_out.is_some() {
            if short {
                return Err(Refusal::new("numbers.operation-budget", "the allowance ran out").into());
            }
            costly += 1;
            continue;
        }
        let patch = patch?;
        let Some(face) = faces.get_mut(solid.face(t)) else { continue };
        face.change.add(solid, t, &patch, weight);
        face.stood += weight * solid.area(t);
        face.shares.push(patch.change.volume * (4.0 / 3.0) / solid.area(t));
        missed += weight * patch.missed;
        if missed > most {
            return Err(Gap::Uncovered);
        }
    }
    let mut change = Change::new(origin);
    let (mut unmeasured, mut variance, mut unknown) = (0.0, 0.0, 0.0);
    for face in faces.values() {
        let (varies, most) = face.doubt(walk.chord);
        variance += varies;
        unknown += most;
        if face.stood <= 0.0 {
            unmeasured += face.area;
            continue;
        }
        change.add_face(&face.change, face.area / face.stood);
    }
    if change.missed > most {
        return Err(Gap::Uncovered);
    }
    let spent = catallax_numbers::current_operation_work().used - before;
    // Too much to leave out: the sample would not stand for the whole.
    if unmeasured * 100.0 > total {
        return Err(Gap::Costly);
    }
    // A triangle of the sample shares few sides with another, so the whole walk takes less
    // for each than the sample did. One that ran out took at least its cap.
    let whole = (spent + costly * TRIANGLE_WORK) / picks.len() as u64 * solid.used.len() as u64;
    if whole / 2 <= walk_work {
        let (answer, ran_out) =
            catallax_numbers::shared_attempt(walk_work, || walk_all(walk, solid, solid.used.clone(), most, dec));
        if ran_out.is_none() {
            return Ok((answer?, None));
        }
    }
    Ok((change, Some(3.0 * variance.sqrt() + unknown)))
}

/// Measures the solid the display closes, on `surfaces`: every triangle where that takes no
/// more than `walk_work`, and otherwise a sample.
pub(crate) fn measure(
    sample: &Sample,
    surfaces: &Surfaces<'_>,
    chord: f64,
    walk_work: u64,
    dec: &mut Decider,
) -> Result<Measured, Gap> {
    let solid = Solid::new(sample)?;
    let mut flat = Moments::about(solid.middle_of_box());
    for &t in &solid.used {
        flat.add(solid.corners(t), 1.0);
    }
    let most = flat.volume.abs() * MOST_IN_DOUBT;
    let mut walk = Walk { surfaces, chord, places: HashMap::new(), middles: HashMap::new() };
    let (change, spread) = walk_or_sample(&mut walk, &solid, most, walk_work, dec)?;
    // Chords miss a curved face by the square of their length, so halving them leaves a
    // quarter of the miss: a third of the change more takes it out.
    let mut whole = flat;
    whole.add_moved(&change.moments, 4.0 / 3.0);
    whole.area = (flat.area + change.faces.values().map(|(area, _)| area).sum::<f64>()).abs();
    // What the centres show the quarters still miss, a twentieth of all the faces changed,
    // what corners off their faces add, and three times how far a sample of the triangles
    // usually lies from all.
    let coarse = change.missed + (whole.volume - flat.volume).abs() / 20.0 + change.loose;
    if coarse > most {
        return Err(Gap::Uncovered);
    }
    let error = coarse + spread.unwrap_or(0.0);
    if error > most {
        return Err(Gap::Costly);
    }
    let mut mass = whole.properties().map_err(Gap::Display)?;
    mass.volume = mass.volume.marked(MassEstimate { volume_error: Some(error / mass.volume.without_mark()) });
    let faces = Faces::Measured(face_numbers(&solid, &change));
    Ok(Measured { mass, faces, settled: spread.is_none() })
}

/// The area and centroid of each walked face, its flat triangles and what the walk added.
fn face_numbers(solid: &Solid<'_>, change: &Change<'_>) -> BTreeMap<String, (f64, Vec3)> {
    let mut flat: BTreeMap<&str, (f64, Vec3)> = BTreeMap::new();
    for &t in &solid.used {
        let [a, b, c] = solid.corners(t);
        let area = solid.area(t);
        let (total, moment) = flat.entry(solid.face(t)).or_insert((0.0, Vec3::ZERO));
        *total += area;
        *moment = *moment + (a + b + c) * (area / 3.0);
    }
    flat.into_iter()
        .filter_map(|(key, (flat, moment))| {
            let (added, moved) = *change.faces.get(key)?;
            let area = flat + added;
            (area != 0.0).then(|| (key.to_owned(), (area.abs(), (moment + moved) * (1.0 / area))))
        })
        .collect()
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use catallax_import::tolerant::opened::BodyView;

    const RADIUS: f64 = 10.0;
    const HEIGHT: f64 = 6.0;

    /// A disc with one rim vertex written 0.1 mm off its rim, so it opens within tolerances.
    pub(in crate::approximate) fn disc() -> Arc<Approximate> {
        let kernel = crate::CatallaxKernel::new();
        let profile = Profile::circle(Plane::XY, [0.0, 0.0].into(), RADIUS);
        let profile = kernel.create_body_from_profile(&OpTag::new("p"), &profile).unwrap().body;
        let extrude = Extrude { distance: HEIGHT, direction: None };
        let exact = kernel.extrude(&OpTag::new("e"), profile, &extrude).unwrap().body;
        let step = kernel.export_step(exact, &StepOptions::default()).unwrap().text;
        let moved = step.replacen("=CARTESIAN_POINT('',(10.,0.,6.))", "=CARTESIAN_POINT('',(10.1,0.,6.))", 1);
        assert_ne!(moved, step);
        open(&moved)
    }

    pub(in crate::approximate) fn open(step: &str) -> Arc<Approximate> {
        let kernel = crate::CatallaxKernel::new();
        let sha256 = catallax_import::sha256_hex(step.as_bytes());
        let options = Default::default();
        let request = ImportStepRequest {
            source_solid: None,
            name: "part.step",
            source: step.as_bytes(),
            sha256: &sha256,
            options: &options,
            decisions: &[],
            route: None,
            was_exact: false,
            numbering: None,
            pose: None,
        };
        let imported = kernel.import_step(&OpTag::new("part"), &request).unwrap();
        kernel.approximate(imported.bodies[0].result.body).unwrap().unwrap()
    }

    #[test]
    fn a_coarsely_drawn_import_is_measured_on_its_faces() {
        use std::f64::consts::PI;

        let disc = disc();
        let Geometry::Opened(opened) = &disc.geometry else { unreachable!() };
        let mut dec = Decider::default();
        let surfaces = imported::surfaces(opened, &mut dec).unwrap();
        let coarse = catallax_mesh::MeshOptions {
            chord_tolerance: Rational::from_ratio(1, 4).unwrap(),
            angular_deviation: None,
            ..Default::default()
        };
        let sample = disc.sample(&coarse).unwrap();
        let volume = PI * RADIUS * RADIUS * HEIGHT;
        let positions: Vec<Vec3> = sample.positions.iter().copied().map(Vec3::from).collect();
        let triangles: Vec<_> = sample.triangles.iter().map(|t| t.vertices).collect();
        let off = |found: f64| (found / volume - 1.0).abs();
        let drawn = off(mass_of_closed(&positions, &triangles).unwrap().volume.without_mark());
        assert!(drawn > 0.001, "the display follows the disc, so it proves nothing: {drawn}");

        let measured = measure(&sample, &surfaces, 0.01, WALK_WORK, &mut dec).unwrap();
        let mass = measured.mass;
        let stated = mass.estimate().unwrap().volume_error.unwrap();
        assert!(
            off(mass.volume.without_mark()) <= stated
                && off(mass.volume.without_mark()) < drawn / 10.0
                && stated < 0.002,
            "{mass:?}"
        );
        let area = 2.0 * PI * RADIUS * (RADIUS + HEIGHT);
        assert!((mass.area / area - 1.0).abs() < 0.001, "{mass:?}");
        assert!(mass.centroid.distance(Vec3::new(0.0, 0.0, HEIGHT / 2.0)) < 0.01, "{mass:?}");
        let axial = volume * RADIUS * RADIUS / 2.0;
        assert!((mass.inertia.unwrap()[2][2] / axial - 1.0).abs() < 0.005, "{mass:?}");
        let round =
            disc.topology().unwrap().faces.clone().into_iter().find(|f| f.surface == SurfaceKind::Cylinder).unwrap();
        let side = 2.0 * PI * RADIUS * HEIGHT;
        assert!((disc.face_area(round.id).unwrap().value / side - 1.0).abs() < 0.001);
    }

    /// The disc's display with one point of the rim, wherever the faces repeat it, pulled
    /// well off the part.
    fn pulled(disc: &Approximate) -> Sample {
        let options = catallax_mesh::MeshOptions::default();
        let mut sample = (*disc.sample(&options).unwrap()).clone();
        let pulled = sample.positions[sample.triangles[0].vertices[0]];
        for point in sample.positions.iter_mut().filter(|point| **point == pulled) {
            point[2] += 4.0;
        }
        sample
    }

    /// A half circle turned about an axis 0.02 mm beside its centre makes two sheets 0.04 mm
    /// apart. Every search keeps to the one the corners are on.
    #[test]
    fn a_search_keeps_to_the_sheet_the_corners_are_on() {
        let text = "ISO-10303-21;\nHEADER;\nFILE_DESCRIPTION((''),'2;1');\nFILE_NAME('','',(''),(''),'','','');\n\
            FILE_SCHEMA(('AUTOMOTIVE_DESIGN'));\nENDSEC;\nDATA;\n\
            #1=CARTESIAN_POINT('',(-0.02,0.,0.));\n#2=DIRECTION('',(0.,1.,0.));\n#3=DIRECTION('',(0.,0.,1.));\n\
            #4=AXIS2_PLACEMENT_3D('',#1,#2,#3);\n#5=CIRCLE('',#4,2.);\n\
            #6=TRIMMED_CURVE('',#5,(PARAMETER_VALUE(0.02)),(PARAMETER_VALUE(3.12)),.T.,.PARAMETER.);\n\
            #7=CARTESIAN_POINT('',(0.,0.,0.));\n#8=AXIS1_PLACEMENT('',#7,#3);\n\
            #9=SURFACE_OF_REVOLUTION('',#6,#8);\nENDSEC;\nEND-ISO-10303-21;\n";
        let mut dec = Decider::default();
        let source = catallax_import::geometry_source::ParsedStep::read(text.as_bytes(), &mut dec).unwrap();
        let radians = catallax_import::geometry_source::AngleUnit::Radians;
        let one = Rational::from_ratio(1, 1).unwrap();
        let surface = NativeSurface::from_source(&source, 9, &one, radians, &mut dec).unwrap();
        let surface = Surface::new(Source::Read(Box::new(surface)), true);
        // The sheet nearer the axis, a turn of points on it.
        let on = |turn: f64, tilt: f64, inward: f64| {
            let radius = (2.0 - inward) * tilt.sin() - 0.02;
            Vec3::new(radius * turn.cos(), radius * turn.sin(), (2.0 - inward) * tilt.cos())
        };
        let mut places = Places::default();
        for i in 0..24 {
            let (turn, tilt) = (f64::from(i) * 2.4, 0.6 + f64::from(i % 7) * 0.3);
            places.corner(&surface, i as usize, on(turn, tilt, 0.0), &mut dec).unwrap();
            assert!(places.corners[&(i as usize)].off <= 1e-4, "corner {i}");
            let inside = on(turn + 0.1, tilt + 0.05, 0.01);
            let foot = places.near(&surface, inside, &[i as usize], &mut dec).unwrap().unwrap();
            assert!((foot.point.distance(inside) - 0.01).abs() < 1e-4, "corner {i}: {}", foot.point.distance(inside));
        }
    }

    #[test]
    fn a_display_that_strays_from_the_faces_gives_no_numbers() {
        let disc = disc();
        let sample = pulled(&disc);
        let Geometry::Opened(opened) = &disc.geometry else { unreachable!() };
        assert!(matches!(opened.file.body(opened.bodies[0]), Some(BodyView::Tolerant { .. })));
        let mut dec = Decider::default();
        let surfaces = imported::surfaces(opened, &mut dec).unwrap();
        let refused = measure(&sample, &surfaces, 0.01, WALK_WORK, &mut dec);
        assert!(matches!(refused, Err(Gap::Uncovered)));
    }

    #[test]
    fn a_refused_part_is_measured_once_and_its_faces_give_the_same_reason() {
        let disc = disc();
        let Geometry::Opened(opened) = &disc.geometry else { unreachable!() };
        let refused = Approximate::imported(
            opened.file.clone(),
            opened.bodies[0],
            Default::default(),
            &OpTag::new("disc"),
            &mut 0,
        )
        .unwrap();
        let sample = pulled(&disc);
        refused.samples.get(crate::display_key(&Default::default()), || Ok(sample)).unwrap();
        let first = refused.mass_properties().unwrap_err();
        assert!(first.to_string().contains("does not follow its faces"), "{first}");
        let (again, work) = crate::with_request_allowance(crate::MASS_WORK, || refused.mass_properties());
        assert_eq!((again.unwrap_err(), work.used), (first.clone(), 0));
        let face = *refused.faces.values().next().unwrap();
        assert_eq!(refused.face_numbers(face).unwrap_err(), first);
    }

    /// The window wraps its request in the mass allowance. A direct one, as an assistant's
    /// or the command line's is, is given the same.
    #[test]
    fn a_direct_mass_request_has_the_windows_allowance() {
        let limit = disc().on_faces(|_, _, _, _| Ok(crate::request::request_limit())).unwrap();
        assert_eq!(limit, crate::MASS_WORK);
    }

    /// The same surface, each triangle cut into four at the middles of its sides, on the
    /// face or the edge they lie on.
    fn quartered(sample: &Sample, surfaces: &Surfaces<'_>, dec: &mut Decider) -> Sample {
        let solid = Solid::new(sample).unwrap();
        let mut walk = Walk { surfaces, chord: 0.01, places: HashMap::new(), middles: HashMap::new() };
        let mut positions = sample.positions.clone();
        let mut made = HashMap::new();
        let mut triangles = Vec::new();
        for &t in &solid.used {
            let face = &sample.triangles[t].face;
            let [a, b, c] = sample.triangles[t].vertices;
            let corner = solid.corners(t);
            let sides = solid.sides(t);
            let [ab, bc, ca] = [0, 1, 2].map(|i| {
                let [from, to] = sides[i];
                let side = [from.min(to), from.max(to)];
                *made.entry(side).or_insert_with(|| {
                    let other = solid.owner.get(&[to, from]).copied().unwrap_or(solid.face(t));
                    let ends = [corner[i], corner[(i + 1) % 3]];
                    let on = walk.middle(side, ends, solid.face(t), other, dec).unwrap();
                    positions.push([on.x, on.y, on.z]);
                    positions.len() - 1
                })
            });
            for vertices in [[a, ab, ca], [ab, b, bc], [ca, bc, c], [ab, bc, ca]] {
                triangles.push(catallax_mesh::Triangle { vertices, face: face.clone() });
            }
        }
        Sample { positions, triangles, ..sample.clone() }
    }

    /// A face whose picks were too costly is still in doubt by as far as its display may stray.
    #[test]
    fn a_face_the_sample_missed_adds_to_the_stated_error() {
        let part = |shares: &[f64]| Part {
            area: 50.0,
            of: vec![0, 1, 2, 3],
            shares: shares.to_vec(),
            ..Part::new(Vec3::ZERO)
        };
        assert_eq!(part(&[]).doubt(0.01), (0.0, 0.5));
        assert_eq!(part(&[0.002]).doubt(0.01), (0.0, 0.5));
        assert_eq!(part(&[0.002, 0.002]).doubt(0.01), (0.0, 0.0));
        let (variance, most) = part(&[0.001, 0.003]).doubt(0.01);
        assert!((variance - 2500.0 * 2e-6 / 2.0).abs() < 1e-12 && most == 0.0, "{variance} {most}");
        assert_eq!(part(&[0.002; 4]).doubt(0.01), (0.0, 0.0), "every triangle was measured");
    }

    /// Corners off a flat face move nothing, since the middles of the sides carry it. On a
    /// curved one they count by how far it turns within the triangle.
    #[test]
    fn a_corner_off_its_face_counts_only_as_far_as_the_face_curves() {
        let at = |x: f64, y: f64, bend: f64| Vec3::new(x, y, -bend * x * x);
        let doubt = |bend: f64, off: f64| {
            let [a, b, c] = [at(0.0, 0.0, bend), at(2.0, 0.0, bend), at(0.0, 2.0, bend)];
            let [ab, bc, ca] = [at(1.0, 0.0, bend), at(1.0, 1.0, bend), at(0.0, 1.0, bend)];
            let across = |[p, q, r]: [Vec3; 3]| (q - p).cross(r - p) * 0.5;
            let quarters = [[a, ab, ca], [ab, b, bc], [ca, bc, c]];
            // What lifting each corner by `off` does to the volume measured under the triangle.
            let volume = |lift: f64| {
                let up = Vec3::new(0.0, 0.0, lift);
                let [a, b, c] = [a + up, b + up, c + up];
                let under = |of: [Vec3; 3]| (of[0].z + of[1].z + of[2].z) / 3.0 * across(of).z;
                let fine: f64 = [[a, ab, ca], [ab, b, bc], [ca, bc, c], [ab, bc, ca]].into_iter().map(under).sum();
                fine * (4.0 / 3.0) - under([a, b, c]) / 3.0
            };
            (loose([off; 3], across([a, b, c]), quarters.map(across), [a, b, c]), (volume(off) - volume(0.0)).abs())
        };
        let (flat, moved) = doubt(0.0, 0.02);
        assert!(moved < 1e-12 && flat < 0.0003, "{flat} {moved}");
        let (curved, moved) = doubt(0.1, 0.02);
        assert!(moved <= curved, "{curved} {moved}");
        assert!(curved > flat && curved < 2.0 * 0.02 / 3.0, "less than the whole triangle by the distance: {curved}");
        assert_eq!(loose([f64::INFINITY, 0.0, 0.0], Vec3::Z, [Vec3::Z * 0.25; 3], [Vec3::ZERO; 3]), f64::INFINITY);
    }

    #[test]
    fn a_walk_too_long_for_its_share_is_measured_from_a_sample() {
        use std::f64::consts::PI;

        let disc = disc();
        let Geometry::Opened(opened) = &disc.geometry else { unreachable!() };
        let mut dec = Decider::default();
        let surfaces = imported::surfaces(opened, &mut dec).unwrap();
        // The disc's display is too small to sample, so each triangle is cut into four.
        let sample = quartered(&disc.sample(&Default::default()).unwrap(), &surfaces, &mut dec);
        assert!(sample.triangles.len() > 2 * SAMPLE, "{}", sample.triangles.len());
        // The walk's share is only held inside an allowance.
        let (measured, _) = catallax_numbers::with_operation_budget(crate::MASS_WORK, || {
            measure(&sample, &surfaces, 0.01, 1, &mut dec)
        });
        let measured = measured.unwrap();
        assert!(!measured.settled);
        let stated = measured.mass.estimate().unwrap().volume_error.unwrap();
        let volume = PI * RADIUS * RADIUS * HEIGHT;
        assert!((measured.mass.volume / volume - 1.0).abs() <= stated && stated < 0.005, "{:?}", measured.mass);
        assert!(measured.mass.centroid.distance(Vec3::new(0.0, 0.0, HEIGHT / 2.0)) < 0.01);
        let round =
            disc.topology().unwrap().faces.clone().into_iter().find(|f| f.surface == SurfaceKind::Cylinder).unwrap();
        let key = disc.faces.iter().find(|(_, id)| **id == round.id).unwrap().0;
        let Faces::Measured(faces) = measured.faces else { panic!("every face is measured") };
        let (area, centroid) = faces[key];
        assert!((area / (2.0 * PI * RADIUS * HEIGHT) - 1.0).abs() < 0.001, "{area}");
        assert!(centroid.distance(Vec3::new(0.0, 0.0, HEIGHT / 2.0)) < 0.05, "{centroid:?}");
    }
}

/// Temporary: how a repaired body is measured, and where its box comes from.
#[cfg(test)]
mod zz {
    use super::*;
    use catallax_import::tolerant::opened::BodyView;
    use std::time::Instant;

    fn asked(name: &str, url: &str, only: Option<usize>) {
        let line = format!("curl -sSfL -m 100 '{url}' | gunzip");
        let source = std::process::Command::new("sh").args(["-c", &line]).output().unwrap().stdout;
        let k = crate::CatallaxKernel::new();
        let solids = k.source_solids(ImportFormat::Step, &source).unwrap();
        for (index, solid) in solids.iter().enumerate() {
            if only.is_some_and(|only| index < only) {
                continue;
            }
            let request = ImportStepRequest {
                source_solid: Some(solid),
                name: "part.step",
                source: &source,
                sha256: &catallax_import::sha256_hex(&source),
                options: &ImportOptions::default(),
                decisions: &[],
                route: None,
                was_exact: false,
                numbering: None,
                pose: None,
            };
            let Ok(read) = k.import_step(&OpTag::new(solid), &request) else { continue };
            let Some(own) = k.approximate(read.bodies[0].result.body).unwrap() else {
                eprintln!("ZZ {name} {index}: exact");
                continue;
            };
            let Geometry::Opened(opened) = &own.geometry else { continue };
            let options = catallax_mesh::MeshOptions::default();
            let sample = own.sample(&options).unwrap();
            let at = |v: usize| Vec3::from(sample.positions[v]);
            let all = bounds(sample.positions.iter().copied().map(Vec3::from), 0.0);
            let used = bounds(sample.triangles.iter().flat_map(|t| t.vertices).map(at), 0.0);
            let healed = opened.healed().is_some();
            eprintln!("ZZ {name} {index}: healed {healed}, {} triangles, box of all {all:?}, of used {used:?}", sample.triangles.len());
            let flat = own.display_mass().map(|m| (m.volume.without_mark(), m.area));
            let from = Instant::now();
            let walked = own.walk_faces().map(|m| (m.mass.volume, m.mass.area, m.settled));
            eprintln!("ZZ {name} {index}: flat {flat:?}, walked {walked:?} in {:.1} s", from.elapsed().as_secs_f64());
            if let Some((model, body)) = opened.healed() {
                for work in [1_000_000, 100_000_000] {
                    let from = Instant::now();
                    let (proof, _) = crate::request::within_share(work, || {
                        let accuracy = catallax_measure::Accuracy::default();
                        let found = catallax_measure::mass_properties(model, body, &accuracy, &mut Decider::default());
                        found.map(|m| format!("{:?}", m.value.volume)).map_err(|e| e.code)
                    });
                    let proof = proof.map(|p| p.map(|text| text.chars().take(300).collect::<String>()));
                    eprintln!("ZZ {name} {index}: proof within {work}: {proof:?} in {:.1} s", from.elapsed().as_secs_f64());
                }
                for chord in [10, 1] {
                    let mut asked = options.clone();
                    asked.chord_tolerance = Rational::from_ratio(chord, 1).unwrap();
                    let from = Instant::now();
                    let mesh = imported::healed_mesh(opened, &asked).map(|(mesh, _, stray)| {
                        let positions: Vec<Vec3> = mesh.positions.iter().copied().map(Vec3::from).collect();
                        let triangles: Vec<_> = mesh.triangles.iter().map(|t| t.vertices).collect();
                        let mass = mass_of_closed(&positions, &triangles).map(|m| (m.volume.without_mark(), m.area));
                        (triangles.len(), stray, mass)
                    });
                    eprintln!("ZZ {name} {index}: mesh at {chord} mm {mesh:?} in {:.1} s", from.elapsed().as_secs_f64());
                }
            }
        }
    }

    #[test]
    fn zz_ball() {
        asked("187", "https://concept-collection.github.io/abc-step-1000/step/00000187_6c4172e8a17140f89d3b1c0a_step_004.step.gz", None);
    }

    #[test]
    fn zz_box() {
        asked("85", "https://concept-collection.github.io/abc-step-1000/step/00000085_b4f9335a60a14cecaa599159_step_000.step.gz", Some(11));
    }

    fn request<'a>(
        source_solid: Option<&'a str>,
        source: &'a [u8],
        sha256: &'a str,
        options: &'a ImportOptions,
    ) -> ImportStepRequest<'a> {
        ImportStepRequest {
            source_solid,
            name: "part.step",
            source,
            sha256,
            options,
            decisions: &[],
            route: None,
            was_exact: false,
            numbering: None,
            pose: None,
        }
    }

    fn written(name: &str, url: &str, solid: &str) {
        let unpack = if url.ends_with(".gz") { "gunzip" } else { "cat" };
        let line = format!("curl -sSfL -m 100 '{url}' | {unpack}");
        let source = std::process::Command::new("sh").args(["-c", &line]).output().unwrap().stdout;
        let k = crate::CatallaxKernel::new();
        let sha = catallax_import::sha256_hex(&source);
        let options = ImportOptions::default();
        let first = request(Some(solid), &source, &sha, &options);
        let read = k.import_step(&OpTag::new("read"), &first).unwrap();
        let body = read.bodies[0].result.body;
        let own = k.approximate(body).unwrap().unwrap();
        let Geometry::Opened(opened) = &own.geometry else { panic!("not opened") };
        let view = match opened.file.body(opened.bodies[0]) {
            Some(BodyView::Certified { .. }) => "certified",
            Some(BodyView::Tolerant { .. }) => "tolerant",
            Some(BodyView::Numerical(_)) => "numerical",
            _ => "none",
        };
        eprintln!("ZZ {name}: {view}, healed {}, {:?}", opened.healed().is_some(), k.mass_properties(body).map(|m| m.volume));
        let from = Instant::now();
        let text = match (opened.healed(), opened.file.body(opened.bodies[0])) {
            (Some((model, body)), _) | (None, Some(BodyView::Certified { model, body })) => {
                on_request_allowance(RequestPolicy::Export, "write_body", |dec| {
                    let solid = catallax_import::tolerant::edit::EditSolid::of_model(model, body, dec)?;
                    solid.publish(dec).map(|written| written.bytes.to_vec())
                })
            }
            _ => return eprintln!("ZZ {name}: no model"),
        };
        eprintln!("ZZ {name}: published {:?} in {:.1} s", text.as_ref().map(Vec::len), from.elapsed().as_secs_f64());
        let Ok(text) = text else { return };
        let sha = catallax_import::sha256_hex(&text);
        let again = request(None, &text, &sha, &options);
        match k.import_step(&OpTag::new("again"), &again) {
            Ok(read) => {
                let body = read.bodies[0].result.body;
                let mass = k.mass_properties(body).map(|m| m.volume);
                let faces = k.topology(body).map(|t| t.faces.len());
                eprintln!("ZZ {name}: opens again {:?}, {faces:?} faces, {mass:?}", k.body_accuracy(body));
            }
            Err(why) => eprintln!("ZZ {name}: does not open again {why:?}"),
        }
    }

    #[test]
    fn zz_702() {
        written("702", "https://concept-collection.github.io/abc-step-1000/step/00000702_8f22a06b9f7d45968243494a_step_000.step.gz", "#3538");
    }

    #[test]
    fn zz_aut() {
        written("aut", "https://raw.githubusercontent.com/YiannisBourkelis/autoptis/e80df6249f36489d956e4a683973fff606d60412/hardware/case/step/autoptis_assembly.step", "#69913");
    }
}

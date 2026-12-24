//! Mass properties of an imported body, measured on its real faces.
//!
//! The display's triangles only divide the faces up, and may stray from them. Each side and
//! centre of a triangle is carried to the face's own surface, and each side two faces share
//! to both, which puts it on their edge. The integrals are taken over the flat triangles and
//! over their quarters on the faces, and carried on from the two.

use std::collections::HashMap;

use catallax_import::tolerant::native::{DisplaySurface, NativeLocation, NativeSurface};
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

/// A face's surface: sampled quickly near a known point, and searched whole at its source.
pub(crate) struct Surface<'a> {
    source: Source<'a>,
    shown: DisplaySurface,
    /// Whether the face looks along the surface's normal.
    along: bool,
}

impl<'a> Surface<'a> {
    pub(crate) fn new(source: Source<'a>, along: bool, dec: &mut Decider) -> Result<Self, Refusal> {
        let shown = match &source {
            Source::Held(surface) => surface.for_display(dec),
            Source::Read(surface) => surface.for_display(dec),
        }
        .map_err(imported::error)?;
        Ok(Self { source, shown, along })
    }

    /// The point nearest `point`, sought from `seed` first. One no further than `reach` is
    /// taken without searching the whole surface.
    pub(super) fn foot(
        &self,
        point: Vec3,
        seed: Option<NativeLocation>,
        reach: f64,
        dec: &mut Decider,
    ) -> Result<Option<Foot>, Refusal> {
        let target = [point.x, point.y, point.z];
        let mut best: Option<(f64, Foot)> = None;
        for whole in [false, true] {
            let answer = match &self.source {
                _ if !whole && seed.is_none() => continue,
                _ if !whole => self.shown.project(target, seed, dec),
                Source::Held(surface) => surface.project(target, None, dec),
                Source::Read(surface) => surface.project(target, None, dec),
            };
            match answer {
                Ok(found) => {
                    let on = Vec3::from(found.sample.point_mm);
                    let gap = on.distance(point);
                    if gap.is_finite() && best.is_none_or(|(old, _)| gap < old) {
                        best = Some((gap, Foot { point: on, at: found.location }));
                    }
                    if gap <= reach {
                        break;
                    }
                }
                Err(error) => {
                    let error = imported::error(error);
                    if error.code.contains("budget") || error.code.contains("deadline") {
                        return Err(error);
                    }
                }
            }
        }
        Ok(best.map(|(_, foot)| foot))
    }

    /// The face's outward direction at a foot, where the surface has one.
    fn outward(&self, at: NativeLocation, dec: &mut Decider) -> Option<Vec3> {
        let normal = Vec3::from(self.shown.sampled_normal(at, dec).ok()??).normalized()?;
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
    /// Each face's area by its key, mm². Empty where the faces were not measured apart.
    pub areas: BTreeMap<String, f64>,
}

#[derive(Clone, Copy)]
pub(super) struct Foot {
    pub(super) point: Vec3,
    pub(super) at: NativeLocation,
}

/// Feet found on one face, to start the next search from.
#[derive(Default)]
struct Seeds {
    corners: HashMap<usize, NativeLocation>,
    middles: HashMap<[usize; 2], NativeLocation>,
    last: Option<NativeLocation>,
}

/// The walk over the display's triangles.
struct Walk<'a, 's> {
    surfaces: &'a Surfaces<'s>,
    chord: f64,
    seeds: HashMap<&'a str, Seeds>,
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
        let reach = self.chord.max(0.2 * ends[0].distance(ends[1]));
        let mut on = (ends[0] + ends[1]) * 0.5;
        let alone = face == other;
        // On an edge the two faces take turns until the point stays on both.
        for turn in 0..16 {
            let face = if turn % 2 == 0 { face } else { other };
            let surface = self.surfaces.get(face).ok_or(Gap::Uncovered)?;
            let seeds = self.seeds.entry(face).or_default();
            let near = seeds.middles.get(&side).or_else(|| side.iter().find_map(|v| seeds.corners.get(v)));
            let next = surface.foot(on, near.copied().or(seeds.last), reach, dec)?.ok_or(Gap::Uncovered)?;
            seeds.last = Some(next.at);
            seeds.middles.insert(side, next.at);
            for corner in side {
                seeds.corners.entry(corner).or_insert(next.at);
            }
            let moved = next.point.distance(on);
            on = next.point;
            if alone || (turn > 0 && moved <= 1e-6) {
                break;
            }
        }
        self.middles.insert(side, on);
        Ok(on)
    }
}

/// Measures the solid the display closes, on `surfaces`.
pub(crate) fn measure(
    sample: &Sample,
    surfaces: &Surfaces<'_>,
    chord: f64,
    dec: &mut Decider,
) -> Result<Measured, Gap> {
    let positions: Vec<Vec3> = sample.positions.iter().copied().map(Vec3::from).collect();
    let triangles: Vec<[usize; 3]> = sample.triangles.iter().map(|t| t.vertices).collect();
    let (mut used, ids) = closing(&positions, &triangles, chord).map_err(Gap::Display)?;
    let corners = |t: usize| triangles[t].map(|v| positions[v]);
    let area = |t: usize| {
        let [a, b, c] = corners(t);
        (b - a).cross(c - a).length() * 0.5
    };
    let sides = |t: usize| {
        let [a, b, c] = triangles[t].map(|v| ids[v]);
        [[a, b], [b, c], [c, a]]
    };
    let mut flat = Moments::about(box_middle(used.iter().flat_map(|t| corners(*t))));
    let mut fine = flat;
    let mut owner: HashMap<[usize; 2], &str> = HashMap::new();
    for &t in &used {
        flat.add(corners(t));
        for side in sides(t) {
            owner.insert(side, &sample.triangles[t].face);
        }
    }
    let most = flat.volume.abs() * MOST_IN_DOUBT;
    // The widest triangles first: a display that strays from its faces shows it early.
    used.sort_by(|a, b| area(*b).total_cmp(&area(*a)));
    let mut walk = Walk { surfaces, chord, seeds: HashMap::new(), middles: HashMap::new() };
    let mut areas: BTreeMap<String, f64> = BTreeMap::new();
    let mut missed = 0.0;
    for &t in &used {
        let key = sample.triangles[t].face.as_str();
        let surface = surfaces.get(key).ok_or(Gap::Uncovered)?;
        let corner = corners(t);
        let shared = sides(t).map(|[a, b]| [a.min(b), a.max(b)]);
        let mut middle = [Vec3::ZERO; 3];
        for (i, [from, to]) in sides(t).into_iter().enumerate() {
            let other = owner.get(&[to, from]).copied().filter(|other| *other != key).unwrap_or(key);
            middle[i] = walk.middle(shared[i], [corner[i], corner[(i + 1) % 3]], key, other, dec)?;
        }
        let seeds = walk.seeds.entry(key).or_default();
        let outward = shared.map(|side| surface.outward(*seeds.middles.get(&side)?, dec));
        let [a, b, c] = corner;
        let [ab, bc, ca] = middle;
        // The centre of the curved triangle through the corners and the three middles.
        let centre = (ab + bc + ca) * (4.0 / 9.0) - (a + b + c) * (1.0 / 9.0);
        let near = shared.iter().find_map(|side| seeds.middles.get(side)).copied().or(seeds.last);
        let on = surface.foot(centre, near, chord.max(0.2 * area(t).sqrt()), dec)?.ok_or(Gap::Uncovered)?;
        missed += area(t) * on.point.distance(centre);
        if missed > most {
            return Err(Gap::Uncovered);
        }
        // The curved triangle's area, by its direction at the three middles. Measured along
        // the face's own, so what is folded or stands off the face does not add to it.
        let mut covers = 0.0;
        for (i, outward) in outward.into_iter().enumerate() {
            let [from, to, far] = [corner[i], corner[(i + 1) % 3], corner[(i + 2) % 3]];
            let inward = (middle[(i + 1) % 3] + middle[(i + 2) % 3] - middle[i]) * 2.0 - from - far;
            let patch = (to - from).cross(inward) * 0.5;
            covers += outward.map_or(patch.length(), |outward| patch.dot(outward)) / 3.0;
        }
        *areas.entry(key.to_owned()).or_default() += covers;
        for quarter in [[a, ab, ca], [ab, b, bc], [ca, bc, c], [ab, bc, ca]] {
            fine.add(quarter);
        }
    }
    // Chords miss a curved face by the square of their length, so halving them leaves a
    // quarter of the miss: a third of the change more takes it out.
    let on = |fine: f64, flat: f64| fine + (fine - flat) / 3.0;
    let whole = Moments {
        origin: fine.origin,
        volume: on(fine.volume, flat.volume),
        first: fine.first + (fine.first - flat.first) * (1.0 / 3.0),
        second: std::array::from_fn(|k| on(fine.second[k], flat.second[k])),
        area: areas.values().sum::<f64>().abs(),
    };
    // What the centres show the quarters still miss, and a twentieth of all the faces changed.
    let error = missed + (whole.volume - flat.volume).abs() / 20.0;
    if error > most {
        return Err(Gap::Uncovered);
    }
    let mut mass = whole.properties().map_err(Gap::Display)?;
    mass.estimate = Some(MassEstimate { volume_error: Some(error / mass.volume) });
    for area in areas.values_mut() {
        *area = area.abs();
    }
    Ok(Measured { mass, areas })
}

#[cfg(test)]
mod tests {
    use super::*;
    use catallax_import::tolerant::opened::BodyView;

    const RADIUS: f64 = 10.0;
    const HEIGHT: f64 = 6.0;

    /// A disc with one rim vertex written 0.1 mm off its rim, so it opens within tolerances
    /// and its display takes a few long chords round.
    fn disc() -> Arc<Approximate> {
        let kernel = crate::CatallaxKernel::new();
        let profile = Profile::circle(Plane::XY, [0.0, 0.0].into(), RADIUS);
        let profile = kernel.create_body_from_profile(&OpTag::new("p"), &profile).unwrap().body;
        let extrude = Extrude { distance: HEIGHT, direction: None };
        let exact = kernel.extrude(&OpTag::new("e"), profile, &extrude).unwrap().body;
        let step = kernel.export_step(exact, &StepOptions::default()).unwrap().text;
        let moved = step.replacen("=CARTESIAN_POINT('',(10.,0.,6.))", "=CARTESIAN_POINT('',(10.1,0.,6.))", 1);
        assert_ne!(moved, step);
        let sha256 = catallax_import::sha256_hex(moved.as_bytes());
        let options = Default::default();
        let request = ImportStepRequest {
            source_solid: None,
            name: "disc.step",
            source: moved.as_bytes(),
            sha256: &sha256,
            options: &options,
            decisions: &[],
            record: None,
        };
        let imported = kernel.import_step(&OpTag::new("disc"), &request).unwrap();
        kernel.approximate(imported.bodies[0].result.body).unwrap().unwrap()
    }

    #[test]
    fn a_coarsely_drawn_import_is_measured_on_its_faces() {
        use std::f64::consts::PI;

        let disc = disc();
        let volume = PI * RADIUS * RADIUS * HEIGHT;
        let drawn = disc.display_mass().unwrap().volume;
        assert!((drawn / volume - 1.0).abs() > 0.02, "the display follows the disc, so it proves nothing: {drawn}");

        let mass = disc.mass_properties().unwrap();
        let stated = mass.estimate.unwrap().volume_error.unwrap();
        assert!((mass.volume / volume - 1.0).abs() <= stated && stated < 0.002, "{mass:?}");
        let area = 2.0 * PI * RADIUS * (RADIUS + HEIGHT);
        assert!((mass.area / area - 1.0).abs() < 0.001, "{mass:?}");
        assert!(mass.centroid.distance(Vec3::new(0.0, 0.0, HEIGHT / 2.0)) < 0.01, "{mass:?}");
        let axial = volume * RADIUS * RADIUS / 2.0;
        assert!((mass.inertia.unwrap()[2][2] / axial - 1.0).abs() < 0.005, "{mass:?}");
        let round = disc.topology().unwrap().faces.into_iter().find(|f| f.surface == SurfaceKind::Cylinder).unwrap();
        let side = 2.0 * PI * RADIUS * HEIGHT;
        assert!((disc.face_area(round.id).unwrap().value / side - 1.0).abs() < 0.001);
    }

    #[test]
    fn a_display_that_strays_from_the_faces_gives_no_numbers() {
        let disc = disc();
        let options = catallax_mesh::MeshOptions::default();
        let mut sample = (*disc.sample(&options).unwrap()).clone();
        // One point of the rim, wherever the faces repeat it, is pulled well off the part.
        let pulled = sample.positions[sample.triangles[0].vertices[0]];
        for point in sample.positions.iter_mut().filter(|point| **point == pulled) {
            point[2] += 4.0;
        }
        let Geometry::Imported { opened, index } = &disc.geometry else { unreachable!() };
        assert!(matches!(opened.body(*index), Some(BodyView::Tolerant { .. })));
        let mut dec = Decider::default();
        let surfaces = imported::surfaces(opened, *index, &mut dec).unwrap();
        assert!(matches!(measure(&sample, &surfaces, 0.01, &mut dec), Err(Gap::Uncovered)));
    }
}

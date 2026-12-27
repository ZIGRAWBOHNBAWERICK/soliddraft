//! The proof that a check, a drag and a motion agree: pairs of parts of every kind of surface and
//! of many sizes, passing, pressing, turning and resting on each other, judged four times a
//! millisecond against the check of parts that stand still. A thin overlap, which the check tells and
//! a drag or a motion may pass, is no disagreement; one [`CLASH_MM`] thick is. More of them are tried with
//! `SOLIDDRAFT_AGREEMENT=<how many>`.

use std::rc::Rc;
use std::sync::Arc;

use glam::{DQuat, DVec3};
use soliddraft_kernel_api::Kernel;
use soliddraft_kernel_catallax::CatallaxKernel;
use soliddraft_model::sketch::{EntityKind, P2, Sketch, SplineMode, solve::solve};
use soliddraft_model::{
    Command, DatumPlane, Document, EndCondition, ExtrudeFeature, ExtrudeOp, FeatureKind, ProfileSource, RevolveFeature,
    SketchFeature, SketchPlane,
};

use super::clashes::{MotionClash, Timed, listed};
use super::depth::{CLASH_MM, Level, widest};
use super::geometry::near;
use super::sweep::{Course, Found, Gap, Map, Part, Sample, Stretch, Watch, into, search};
use super::{CheckRequest, Outcome};
use crate::placement::Placement;
use crate::{AssemblyDocument, KernelSource, OpenOptions};

/// What a part is made as, from about its own middle, before it is made as large as asked.
#[derive(Clone, Copy, Debug)]
enum Kind {
    Block,
    Disc,
    Cone,
    Ball,
    Ring,
    /// An extruded spline.
    Pebble,
    /// A block with a round hole through it.
    Pierced,
    /// An angle, with a corner that points in.
    Angle,
}

const KINDS: [Kind; 8] =
    [Kind::Block, Kind::Disc, Kind::Cone, Kind::Ball, Kind::Ring, Kind::Pebble, Kind::Pierced, Kind::Angle];

fn made(kind: Kind, size: f64, kernel: &Arc<dyn Kernel>) -> Vec<u8> {
    let mut doc = Document::new("Part", kernel.clone());
    let mut add = |kind| {
        let command = Command::AddFeature { kind, name: None, position: None, via_assistant: false };
        doc.execute(command).unwrap().created.unwrap()
    };
    let p = |x: f64, y: f64| P2::new(x * size, y * size);
    let mut sketch = Sketch::new();
    let line = |sketch: &mut Sketch, a: P2, b: P2| sketch.add(EntityKind::Line { a, b }, false);
    match kind {
        Kind::Block => drop(sketch.rectangle(p(0.0, 0.0), 1.0 * size, 0.7 * size).unwrap()),
        Kind::Disc => drop(sketch.circle_at(p(0.0, 0.0), size).unwrap()),
        Kind::Pierced => {
            sketch.rectangle(p(0.0, 0.0), size, 0.8 * size).unwrap();
            sketch.circle_at(p(0.0, 0.0), 0.5 * size).unwrap();
        }
        Kind::Angle => {
            let corners = [(-0.5, -0.5), (0.5, -0.5), (0.5, -0.1), (-0.1, -0.1), (-0.1, 0.5), (-0.5, 0.5)];
            sketch.polyline_loop(&corners.map(|(x, y)| p(x, y))).unwrap();
        }
        Kind::Cone => {
            let corners = [(0.0, -0.4), (0.5, -0.4), (0.2, 0.4), (0.0, 0.4)];
            sketch.polyline_loop(&corners.map(|(x, y)| p(x, y))).unwrap();
        }
        Kind::Ball => {
            line(&mut sketch, p(0.0, 0.5), p(0.0, -0.5));
            sketch.add(EntityKind::Arc { center: p(0.0, 0.0), start: p(0.0, -0.5), end: p(0.0, 0.5) }, false);
        }
        Kind::Ring => drop(sketch.circle_at(p(0.35, 0.0), 0.3 * size).unwrap()),
        Kind::Pebble => {
            let points = vec![p(-0.5, 0.0), p(-0.2, 0.35), p(0.1, 0.2), p(0.5, 0.1)];
            sketch.add(EntityKind::Spline { mode: SplineMode::Fit, points }, false);
            line(&mut sketch, p(0.5, 0.1), p(0.3, -0.3));
            line(&mut sketch, p(0.3, -0.3), p(-0.5, 0.0));
        }
    }
    let turned = matches!(kind, Kind::Cone | Kind::Ball | Kind::Ring);
    solve(&mut sketch, None, true);
    let plane = SketchPlane::Datum {
        datum: if turned { DatumPlane::Front } else { DatumPlane::Top },
        offset: if turned { 0.0 } else { -0.3 * size },
    };
    let feature = add(FeatureKind::Sketch(SketchFeature { plane, sketch }));
    add(if turned {
        FeatureKind::Revolve(RevolveFeature {
            sketch: feature,
            operation: ExtrudeOp::Boss,
            axis_origin: [0.0; 3],
            axis_direction: [0.0, 0.0, 1.0],
            angle_deg: 360.0,
        })
    } else {
        FeatureKind::Extrude(ExtrudeFeature {
            profile: ProfileSource::Sketch { feature },
            operation: ExtrudeOp::Boss,
            end: EndCondition::Blind { depth: 0.6 * size },
            reverse: false,
            options: Default::default(),
        })
    });
    doc.to_bytes().unwrap()
}

/// An assembly of these parts, each where it says.
fn assembled(parts: &[(Kind, f64, Placement)]) -> AssemblyDocument {
    let kernel: Arc<dyn Kernel> = Arc::new(CatallaxKernel::new());
    let store = Arc::new(soliddraft_document::CacheOnlyStore::new());
    let options = OpenOptions {
        display: Some(Arc::new(KernelSource::new(kernel.clone()))),
        revisions: Some(store.clone()),
        ..OpenOptions::default()
    };
    let mut doc = AssemblyDocument::new_with("Pairs", options);
    for (kind, size, at) in parts {
        let bytes = made(*kind, *size, &kernel);
        let known = soliddraft_document::identify(std::io::Cursor::new(&bytes)).unwrap();
        soliddraft_document::RevisionStore::record(&*store, known.id, &known.revision, &bytes);
        let reference = soliddraft_document::DocRef::new(known.id, known.kind, "part.dwprt", known.revision);
        doc.insert(reference, *at).unwrap();
    }
    doc.finish_loading();
    doc
}

/// The certified meshes of these parts, as a check or a motion of an assembly has them.
fn meshed(parts: &[(Kind, f64)]) -> Vec<Part> {
    let parts: Vec<_> = parts.iter().map(|(kind, size)| (*kind, *size, Placement::IDENTITY)).collect();
    let mut doc = assembled(&parts);
    let (parts, skipped) = doc.moving_parts().unwrap();
    assert!(skipped.is_empty(), "{skipped:?}");
    parts
}

/// The second of two parts moving as said, the first standing.
struct Scripted<'a> {
    way: &'a dyn Fn(f64) -> Placement,
    asked: usize,
}

impl Course for Scripted<'_> {
    type State = ();
    const MOMENT: f64 = 1e-4;

    fn at(&mut self, _: &Sample<()>, time: f64) -> Result<Rc<Sample<()>>, String> {
        self.place(time)
    }
}

impl Timed for Scripted<'_> {
    fn place(&mut self, time: f64) -> Result<Rc<Sample<()>>, String> {
        self.asked += 1;
        let poses = vec![Placement::IDENTITY, (self.way)(time)];
        Ok(Rc::new(Sample { time, poses, turns: Vec::new(), feet: Vec::new(), state: () }))
    }
}

/// Numbers that look random and are the same every time.
struct Dice(u64);

impl Dice {
    /// From 0 to 1.
    fn roll(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }

    fn from(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.roll()
    }

    fn way(&mut self) -> DVec3 {
        loop {
            let v = DVec3::new(self.from(-1.0, 1.0), self.from(-1.0, 1.0), self.from(-1.0, 1.0));
            if v.length() > 0.1 && v.length() < 1.0 {
                return v.normalize();
            }
        }
    }

    /// A turn, often one that lays flat faces on each other.
    fn turn(&mut self) -> DQuat {
        if self.roll() < 0.5 {
            let quarter = |k: f64| (k * 4.0).floor() * std::f64::consts::FRAC_PI_2;
            DQuat::from_rotation_x(quarter(self.roll())) * DQuat::from_rotation_z(quarter(self.roll()))
        } else {
            DQuat::from_axis_angle(self.way(), self.from(0.0, 3.0))
        }
    }
}

/// How far from the first part's middle, that way, the second first touches it coming in.
fn touch(parts: &[Part], turn: DQuat, aside: DVec3, way: DVec3) -> Option<f64> {
    let size = |i: usize| (parts[i].solid().bounds.max - parts[i].solid().bounds.min).length();
    let mut at = size(0) + size(1);
    for _ in 0..200 {
        let placed = parts[1].solid().placed(&Placement::new(turn, aside + way * at));
        let gap = near(parts[0].solid(), &placed, 0.0).upper?;
        if gap < 1e-9 {
            return Some(at);
        }
        at -= gap;
        if at < -size(0) - size(1) {
            return None;
        }
    }
    Some(at)
}

const QUARTER: f64 = 2.5e-4;

/// What the check of parts that stand says, four times a millisecond.
fn stood(parts: &[Part], course: &mut Scripted, seconds: f64) -> Vec<(f64, bool, bool)> {
    let steps = (seconds / QUARTER).round() as usize;
    let mut at = |k: usize| {
        let time = seconds.min(k as f64 * QUARTER);
        let sample = course.place(time).unwrap();
        let met = into(parts, [0, 1], &sample, Level::Clash).is_some();
        // The depth the check gives is the same measure: from the limit on it is a clash.
        if k.is_multiple_of(50) {
            let depth = widest(parts[0].solid(), &parts[1].solid().placed(&sample.poses[1]), f64::INFINITY);
            assert!(met || depth.lo < CLASH_MM, "{depth:?} at {time} and no clash");
            assert!(!met || depth.hi.is_some_and(|hi| hi > 0.0), "a clash at {time} with no depth");
        }
        (time, met, met || into(parts, [0, 1], &sample, Level::Lasting).is_some())
    };
    (0..=steps).map(&mut at).collect()
}

/// Where the list and the check disagree: into each other and not listed, or listed, by more than
/// the list says it may be off, and not into each other at all.
fn wrong(found: &[MotionClash], stood: &[(f64, bool, bool)]) -> Vec<(f64, bool)> {
    let listed = |t: f64, by: f64| found.iter().any(|c| t >= c.first - by && t <= c.last + by);
    let surely = |t: f64| found.iter().any(|c| t > c.first + c.within + 1e-3 && t < c.last - c.within - 1e-3);
    let off = |(t, met, lasting): &(f64, bool, bool)| {
        ((*met && !listed(*t, 1.1e-4)) || (!*lasting && surely(*t))).then_some((*t, *met))
    };
    stood.iter().filter_map(off).collect()
}

#[test]
fn random_pairs_clash_when_the_check_says_they_interfere() {
    let many = std::env::var("SOLIDDRAFT_AGREEMENT").ok().and_then(|n| n.parse().ok());
    let mut dice = Dice(0x9e37_79b9_7f4a_7c15);
    let sizes = [0.5, 2.0, 10.0, 40.0, 200.0];
    let only: Option<usize> = std::env::var("SOLIDDRAFT_CASE").ok().and_then(|n| n.parse().ok());
    let mut told = 0;
    let mut failed = Vec::new();
    for case in 0..many.unwrap_or(4) {
        let kinds = [KINDS[case % 8], KINDS[(dice.roll() * 8.0) as usize]];
        let size = [(); 2].map(|()| sizes[(dice.roll() * 5.0) as usize] * dice.from(0.8, 1.2));
        let parts = meshed(&[(kinds[0], size[0]), (kinds[1], size[1])]);
        let small = size[0].min(size[1]);
        let (turn, way) = (dice.turn(), dice.way());
        let way = if dice.roll() < 0.5 { [DVec3::X, DVec3::Y, DVec3::Z][(dice.roll() * 3.0) as usize] } else { way };
        let side = way.any_orthonormal_vector();
        let aside = side * dice.from(-0.3, 0.3) * small;
        let Some(met) = touch(&parts, turn, aside, way) else { continue };
        let at = aside + way * met;
        let seconds = 0.25;
        let deep = [0.0, 0.01, 0.03, 0.06, 0.1, 0.3, 1.0][(dice.roll() * 7.0) as usize];
        let (rate, about) = (dice.from(-6.0, 6.0), dice.way());
        let what = ["passing", "pressing", "turning", "resting"][(case / 2) % 4];
        let script: Box<dyn Fn(f64) -> Placement> = match what {
            // Across, that deep into it at the most, or past it.
            "passing" => {
                Box::new(move |t| Placement::new(turn, at - way * deep + side * (t / seconds - 0.5) * 2.5 * small))
            }
            // In as far and out again.
            "pressing" => Box::new(move |t| {
                Placement::new(turn, at + way * (0.02 - (deep + 0.02) * (std::f64::consts::PI * t / seconds).sin()))
            }),
            "turning" => Box::new(move |t| {
                Placement::new(DQuat::from_axis_angle(about, rate * t) * turn, at - way * deep.min(0.1 * small))
            }),
            // On it, sliding and turning about the way it rests.
            _ => Box::new(move |t| Placement::new(DQuat::from_axis_angle(way, rate * t) * turn, at + side * t * small)),
        };
        if only.is_some_and(|k| k != case) {
            continue;
        }
        let mut course = Scripted { way: &*script, asked: 0 };
        let times: Vec<f64> = (1..=15).map(|k| f64::from(k) / 60.0).collect();
        let begun = std::time::Instant::now();
        let (found, until, _) = listed(&mut course, &parts, &times, &|_| {}).unwrap();
        let took = begun.elapsed();
        assert_eq!(until, seconds);
        let asked = course.asked;
        let begun = std::time::Instant::now();
        let stood = stood(&parts, &mut course, seconds);
        let off = wrong(&found, &stood);
        told += found.len();
        let said: Vec<_> = found.iter().map(|c| (c.first, c.last, c.within)).collect();
        let into = stood.iter().filter(|s| s.1).count();
        let line = format!(
            "{case} {what} {kinds:?} {size:.2?} deep {deep}: {said:.5?}, {into}/{} into, {} off, {asked} places, {took:.1?}, judged {:.1?}",
            stood.len(),
            off.len(),
            begun.elapsed()
        );
        eprintln!("{line}");
        if !off.is_empty() {
            failed.push(format!("{line} at {:?}", &off[..off.len().min(4)]));
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
    assert!(told > 0 || only.is_some());
}

/// A drag of the second part from where it touches or is into the first goes as far as the check
/// lets it and no farther.
#[test]
fn random_drags_stop_where_the_check_says_the_parts_interfere() {
    let many = std::env::var("SOLIDDRAFT_AGREEMENT").ok().and_then(|n| n.parse().ok());
    let mut dice = Dice(0x2545_f491_4f6c_dd1d);
    let sizes = [0.5, 2.0, 10.0, 40.0, 200.0];
    let mut failed = Vec::new();
    let only: Option<usize> = std::env::var("SOLIDDRAFT_CASE").ok().and_then(|n| n.parse().ok());
    for case in 0..many.unwrap_or(4) {
        let kinds = [KINDS[(case * 3 + 1) % 8], KINDS[(dice.roll() * 8.0) as usize]];
        let size = [(); 2].map(|()| sizes[(dice.roll() * 5.0) as usize] * dice.from(0.8, 1.2));
        let parts = meshed(&[(kinds[0], size[0]), (kinds[1], size[1])]);
        let small = size[0].min(size[1]);
        let (turn, way) = (dice.turn(), dice.way());
        let Some(met) = touch(&parts, turn, DVec3::ZERO, way) else { continue };

        let deep = [0.0, 0.0, 0.1, 0.3][case % 4];
        let start = way * (met - deep * small.min(1.0));
        // In, along or out.
        let to = start + (dice.way() * 0.7 - way * [1.0, 0.0, -1.0][case % 3]) * small;
        if only.is_some_and(|k| k != case) {
            continue;
        }
        let script = move |t: f64| Placement::new(turn, start.lerp(to, t));
        let mut course = Scripted { way: &script, asked: 0 };
        let begun = std::time::Instant::now();
        let first = course.place(0.0).unwrap();
        let within = into(&parts, [0, 1], &first, Level::Clash).is_some();
        let watched: Vec<Watch> = if within {
            let seen = |i: usize, j: usize| Map::seen(&first.poses[i], &first.poses[j]);
            [(0, seen(0, 1)), (1, seen(1, 0))]
                .map(|(eye, from)| Watch { pair: [0, 1], gap: Gap::More { eye, from } })
                .into()
        } else {
            vec![Watch { pair: [0, 1], gap: Gap::Into }]
        };
        let rest = Stretch::of(&mut course, &first, 1.0).unwrap();
        let (reached, stopped) = match search(&mut course, &parts, &watched, rest).unwrap() {
            Found::Clear(_) => (1.0, false),
            Found::Met { stretch, .. } => (stretch.from.time, true),
        };
        let took = begun.elapsed();
        let met = |course: &mut Scripted, t: f64| {
            let sample = course.place(t).unwrap();
            into(&parts, [0, 1], &sample, Level::Clash).is_some()
        };
        let early = !within && (0..=400).any(|k| met(&mut course, reached * f64::from(k) / 400.0));
        let past = 1e-3 / start.distance(to);
        let needless = !within && stopped && !met(&mut course, reached + past);
        let line =
            format!("{case} {kinds:?} {size:.2?} deep {deep} within {within}: {reached:.6} {stopped} {took:.1?}");
        eprintln!("{line}");
        if early || needless {
            failed.push(format!("{line} early {early} needless {needless}"));
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

#[test]
#[ignore = "a measurement"]
fn how_long_standing_takes() {
    for (kinds, sizes) in [
        ([Kind::Disc, Kind::Ball], [41.94, 44.45]),
        ([Kind::Pebble, Kind::Ball], [10.39, 38.27]),
        ([Kind::Disc, Kind::Disc], [10.0, 10.0]),
        ([Kind::Disc, Kind::Disc], [193.0, 10.0]),
        ([Kind::Block, Kind::Block], [200.0, 10.0]),
        ([Kind::Cone, Kind::Pierced], [43.9, 10.51]),
        ([Kind::Ring, Kind::Ring], [40.0, 40.0]),
    ] {
        let parts = meshed(&[(kinds[0], sizes[0]), (kinds[1], sizes[1])]);
        for way in [DVec3::X, DVec3::new(0.6, 0.64, 0.48)] {
            let met = touch(&parts, DQuat::IDENTITY, DVec3::ZERO, way).unwrap();
            for deep in [0.0, 0.005, 0.01, 0.02, 0.021, 0.022, 0.03, 0.1, 1.0] {
                super::depth::SEEN.set([0; 4]);
                let begun = std::time::Instant::now();
                let at = Map::seen(&Placement::IDENTITY, &Placement::translation(way * (met - deep)));
                let found = super::depth::shared(parts[0].solid(), parts[1].solid(), at, Level::Clash);
                let took = begun.elapsed();
                let count = [0, 1].map(|i| parts[i].solid().count());
                eprintln!(
                    "{kinds:?} {sizes:?} {count:?} way {way:.1?} deep {deep}: {} in {took:.1?}, {:?}",
                    found.is_some(),
                    super::depth::SEEN.get()
                );
            }
        }
    }
}

/// The meshes are searched only for what the exact solids leave open: not at all where they only
/// touch, as mated parts do, and where they are into each other only to show where and how deep.
#[test]
fn parts_the_exact_solids_settle_are_not_searched() {
    let up = |z: f64| Placement::translation(DVec3::Z * z);
    not_searched(&[
        ([Kind::Pierced, Kind::Disc], [16.0, 8.0], up(0.0), Outcome::Touching),
        ([Kind::Block, Kind::Block], [10.0, 10.0], up(6.0), Outcome::Touching),
        ([Kind::Disc, Kind::Block], [10.0, 20.0], up(9.0), Outcome::Touching),
        ([Kind::Disc, Kind::Disc], [10.0, 10.0], up(5.0), Outcome::Interferes),
        // Thinner than the meshes can tell.
        ([Kind::Disc, Kind::Disc], [10.0, 10.0], up(5.995), Outcome::Interferes),
    ]);
}

/// A shaft in its hole, both leaning: what rounding leaves of it is no overlap.
#[test]
#[ignore = "waits for the Catallax relation query that takes the contact tolerance"]
fn a_leaning_shaft_in_its_hole_is_not_searched() {
    let leaning = |y: f64| Placement::new(DQuat::from_rotation_x(0.7), DVec3::new(0.0, y, 0.0));
    not_searched(&[([Kind::Pierced, Kind::Disc], [16.0, 8.0], leaning((-40.0_f64).next_up()), Outcome::Touching)]);
}

/// Two parts, their sizes, where the second is, and what they are to each other. The first is at the
/// origin, or turned as the second is.
type Settled = ([Kind; 2], [f64; 2], Placement, Outcome);

fn not_searched(pairs: &[Settled]) {
    for &(kinds, sizes, at, outcome) in pairs {
        let upright = at.rotation == DQuat::IDENTITY;
        let first = if upright { Placement::IDENTITY } else { Placement::new(at.rotation, DVec3::Y * -40.0) };
        let mut doc = assembled(&[(kinds[0], sizes[0], first), (kinds[1], sizes[1], at)]);
        let mut asked = |outcome_only: bool| {
            super::depth::SEEN.set([0; 4]);
            let report = doc.check_interference(&CheckRequest { outcome_only, ..CheckRequest::default() }).unwrap();
            let [pair] = &report.results[..] else { panic!("{kinds:?}: {report:?}") };
            assert_eq!(pair.outcome, outcome, "{kinds:?} at {at:?}: {pair:?}");
            (pair.depth_mm, super::depth::SEEN.get()[0])
        };
        assert_eq!(asked(true), (None, 0), "{kinds:?} at {at:?}: only the outcome is asked for");
        let (depth, boxes) = asked(false);
        let into = outcome == Outcome::Interferes;
        assert_eq!((depth.is_some(), boxes > 0), (into, into), "{kinds:?} at {at:?}: {depth:?}, {boxes} boxes");
        // One search to show where, and one for all the looks at how deep.
        assert!(boxes <= 2 * super::depth::STANDING, "{kinds:?} at {at:?}: {boxes} boxes");
    }
}

#[test]
#[ignore = "a measurement"]
fn how_long_a_shaft_turns_in_its_hole() {
    for size in [4.0, 40.0] {
        let parts = meshed(&[(Kind::Pierced, 2.0 * size), (Kind::Disc, size)]);
        let way = |t: f64| Placement::new(DQuat::from_rotation_z(720f64.to_radians() * t), DVec3::ZERO);
        let mut course = Scripted { way: &way, asked: 0 };
        super::depth::SEEN.set([0; 4]);
        let begun = std::time::Instant::now();
        let times: Vec<f64> = (1..=6).map(|k| f64::from(k) / 60.0).collect();
        let (found, ..) = listed(&mut course, &parts, &times, &|_| {}).unwrap();
        let count = [0, 1].map(|i| parts[i].solid().count());
        eprintln!(
            "deep {size} {count:?}: {} clashes, {} places in {:.1?}, {:?}",
            found.len(),
            course.asked,
            begun.elapsed(),
            super::depth::SEEN.get()
        );
    }
}

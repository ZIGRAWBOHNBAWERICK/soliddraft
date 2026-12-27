//! What a clash check says of parts that only touch, wherever the assembly holds them. A placement is
//! kept in binary64 and the mates are solved to 1e-9 mm, so a part is never quite on its seat. Parts
//! touch when what they share or what is between them where they meet is no thicker than 0.000001 mm,
//! and what rounding leaves of the coordinates there: the same for every shape, and no more for a part
//! drawn far out. A thicker overlap or gap is found.
//!
//! The tests that are ignored have the right answers. They wait for the Catallax relation query that
//! takes the tolerance; the pinned one takes a contact to be exact.

use std::sync::Arc;

use glam::{DQuat, DVec3};
use soliddraft_assembly::{
    Alignment, AssemblyDocument, CheckRequest, ComponentId, EndpointSelector, FaceSelector, KernelSource, OpenOptions,
    Outcome, PairResult, Placement,
};
use soliddraft_kernel_api::{FaceInfo, Kernel, SurfaceKind, Vec3};
use soliddraft_kernel_catallax::CatallaxKernel;
use soliddraft_model::sketch::{P2, Sketch, solve::solve};
use soliddraft_model::{
    Command, DatumPlane, Document, EndCondition, ExtrudeFeature, ExtrudeOp, FeatureKind, ProfileSource, SketchFeature,
    SketchPlane,
};

/// An outline on the top plane, the height it starts at and how far it is extruded.
type Step<'a> = (&'a dyn Fn(&mut Sketch), f64, f64);

fn part(kernel: &Arc<dyn Kernel>, steps: &[Step]) -> Document {
    let mut doc = Document::new("Part", kernel.clone());
    for (draw, from, height) in steps {
        let mut sketch = Sketch::new();
        draw(&mut sketch);
        solve(&mut sketch, None, true);
        let mut add = |kind| {
            let command = Command::AddFeature { kind, name: None, position: None, via_assistant: false };
            doc.execute(command).unwrap().created.unwrap()
        };
        let plane = SketchPlane::Datum { datum: DatumPlane::Top, offset: *from };
        let feature = add(FeatureKind::Sketch(SketchFeature { plane, sketch }));
        add(FeatureKind::Extrude(ExtrudeFeature {
            profile: ProfileSource::Sketch { feature },
            operation: ExtrudeOp::Boss,
            end: EndCondition::Blind { depth: *height },
            reverse: false,
            options: Default::default(),
        }));
        assert!(doc.statuses().iter().all(|(_, status)| status.is_ok()), "{:?}", doc.statuses());
    }
    doc
}

/// A box 40 x 30 with a hole of 16 mm through it, 12.3 mm high.
fn housing(kernel: &Arc<dyn Kernel>) -> Document {
    let outline = |s: &mut Sketch| {
        s.rectangle(P2::new(0.0, 0.0), 40.0, 30.0).unwrap();
        s.circle_at(P2::new(0.0, 0.0), 16.0).unwrap();
    };
    part(kernel, &[(&outline, 0.0, 12.3)])
}

/// A lid with a spigot below it, `wide` and `deep`.
fn lid(kernel: &Arc<dyn Kernel>, wide: f64, deep: f64) -> Document {
    let disc = |size: f64| move |s: &mut Sketch| drop(s.circle_at(P2::new(0.0, 0.0), size).unwrap());
    part(kernel, &[(&disc(26.0), 0.0, 4.0), (&disc(wide), -deep, deep)])
}

fn assembled(kernel: &Arc<dyn Kernel>, parts: &[(&Document, Placement)]) -> (AssemblyDocument, Vec<ComponentId>) {
    let store = Arc::new(soliddraft_document::CacheOnlyStore::new());
    let options = OpenOptions {
        display: Some(Arc::new(KernelSource::new(kernel.clone()))),
        revisions: Some(store.clone()),
        ..OpenOptions::default()
    };
    let mut doc = AssemblyDocument::new_with("Touching", options);
    let mut insert = |(part, at): &(&Document, Placement)| {
        let bytes = part.to_bytes().unwrap();
        let known = soliddraft_document::identify(std::io::Cursor::new(&bytes)).unwrap();
        soliddraft_document::RevisionStore::record(&*store, known.id, &known.revision, &bytes);
        let reference = soliddraft_document::DocRef::new(known.id, known.kind, "part.dwprt", known.revision);
        doc.insert(reference, *at).unwrap()
    };
    let ids = parts.iter().map(&mut insert).collect();
    doc.finish_loading();
    (doc, ids)
}

/// The one pair, whether it is listed or clear.
fn checked(doc: &mut AssemblyDocument) -> (Outcome, Option<PairResult>) {
    let report = doc.check_interference(&CheckRequest::default()).unwrap();
    assert_eq!(report.pairs, 1);
    let pair = report.results.into_iter().next();
    (pair.as_ref().map_or(Outcome::Clear, |pair| pair.outcome), pair)
}

/// Leaning every way.
fn lean() -> DQuat {
    DQuat::from_xyzw(0.34, -0.21, 0.6, 0.7).normalize()
}

/// A lid turned on its housing, both turned by `lean`: how high it is, and what the check says.
fn lids(lean: DQuat, cases: &[(&str, f64, Outcome)]) {
    let kernel: Arc<dyn Kernel> = Arc::new(CatallaxKernel::new());
    let housing = housing(&kernel);
    for &(fit, height, outcome) in cases {
        let wide = match fit {
            "fits" => 16.0,
            "press" => 16.02,
            _ => 15.99,
        };
        // The spigot fills the hole, and the lid lies on the top round it.
        let lid = lid(&kernel, wide, 9.1);
        let at = |z: f64, turn: f64| {
            let from = DVec3::new(0.1, 0.2, 0.3);
            Placement::new(lean * DQuat::from_rotation_z(turn), from + lean * (DVec3::Z * z))
        };
        let (mut doc, _) = assembled(&kernel, &[(&housing, at(0.0, 0.0)), (&lid, at(height, 0.7))]);
        is(&format!("{fit} at {height}, {lean:?}"), &mut doc, outcome);
    }
}

/// Checks the one pair, and that a pair that touches says no more than that.
fn is(case: &str, doc: &mut AssemblyDocument, outcome: Outcome) -> Option<PairResult> {
    let (found, pair) = checked(doc);
    assert_eq!(found, outcome, "{case}: {pair:#?}");
    if outcome == Outcome::Touching {
        let pair = pair.as_ref().unwrap();
        assert!(pair.why.ends_with(" touch and do not overlap."), "{case}: {}", pair.why);
    }
    pair
}

/// Overlaps and gaps that are meant: a lid pressed in or lifted by 0.1 micrometres, and a press fit.
#[test]
fn a_part_off_its_seat_does_not_touch() {
    lids(
        DQuat::IDENTITY,
        &[
            ("loose", 12.3001, Outcome::Clear),
            ("fits", 12.2999, Outcome::Interferes),
            ("press", 12.3, Outcome::Interferes),
        ],
    );
}

#[test]
#[ignore = "waits for the Catallax relation query that takes the contact tolerance"]
fn a_part_on_its_seat_touches_however_both_lean() {
    let near = [("fits", 12.3), ("fits", 12.3_f64.next_up()), ("fits", 12.3_f64.next_down()), ("loose", 12.3)];
    let near = near.map(|(fit, height)| (fit, height, Outcome::Touching));
    lids(DQuat::IDENTITY, &near);
    lids(lean(), &near);
    lids(
        lean(),
        &[
            ("loose", 12.3001, Outcome::Clear),
            ("fits", 12.2999, Outcome::Interferes),
            ("press", 12.3, Outcome::Interferes),
        ],
    );
}

/// Two 10 mm cubes drawn `far` from their origin, the second `off` its seat: below it for less than
/// nothing.
fn cubes(kernel: &Arc<dyn Kernel>, far: f64, off: f64) -> AssemblyDocument {
    let outline = move |s: &mut Sketch| {
        s.rectangle(P2::new(far, 0.0), 10.0, 10.0).unwrap();
    };
    let block = part(kernel, &[(&outline, 0.0, 10.0)]);
    let at = |z: f64| Placement::translation(DVec3::Z * z);
    assembled(kernel, &[(&block, at(0.0)), (&block, at(10.0 + off))]).0
}

/// A part drawn in site coordinates is held to the same tolerance as any other.
#[test]
fn an_overlap_or_a_gap_is_found_however_far_out_the_parts_are_drawn() {
    let kernel: Arc<dyn Kernel> = Arc::new(CatallaxKernel::new());
    for (far, off) in [(0.0, 2e-6), (1e4, 5e-5), (1e5, 5e-4), (1e6, 5e-3), (1e7, 0.05), (1e7, 2e-6)] {
        is(&format!("{far} out, {off} into it"), &mut cubes(&kernel, far, -off), Outcome::Interferes);
        is(&format!("{far} out, {off} off it"), &mut cubes(&kernel, far, off), Outcome::Clear);
    }
}

/// Under the tolerance a part touches, and the result says that it took the tolerance.
#[test]
#[ignore = "waits for the Catallax relation query that takes the contact tolerance"]
fn less_than_the_tolerance_is_touching_and_said_so() {
    let kernel: Arc<dyn Kernel> = Arc::new(CatallaxKernel::new());
    for far in [0.0, 1e4, 1e7] {
        for off in [-9e-7, -1e-9, 1e-9, 9e-7] {
            let case = format!("{far} out, {off} off it");
            let pair = is(&case, &mut cubes(&kernel, far, off), Outcome::Touching).unwrap();
            assert!(pair.by_tolerance, "{case}: {pair:#?}");
        }
        let exact = is("on it", &mut cubes(&kernel, far, 0.0), Outcome::Touching).unwrap();
        assert!(!exact.by_tolerance, "{exact:#?}");
    }
}

/// Two cubes that share a column 0.1 x 0.1 mm wide and 2e-6 mm deep: that is little, not nothing.
#[test]
fn a_tiny_overlap_is_not_said_to_be_nothing() {
    let kernel: Arc<dyn Kernel> = Arc::new(CatallaxKernel::new());
    let outline = |s: &mut Sketch| {
        s.rectangle(P2::new(0.0, 0.0), 10.0, 10.0).unwrap();
    };
    let cube = part(&kernel, &[(&outline, 0.0, 10.0)]);
    let at = Placement::translation(DVec3::new(9.9, 9.9, 10.0 - 2e-6));
    let (mut doc, _) = assembled(&kernel, &[(&cube, Placement::IDENTITY), (&cube, at)]);
    let pair = is("a tiny overlap", &mut doc, Outcome::Interferes).unwrap();
    assert!(pair.why.contains("less than 0.000001 mm³") && !pair.why.contains(" 0 mm"), "{}", pair.why);
}

/// Each way two parts stand together: upright, and leaning.
fn leans() -> [(&'static str, DQuat); 2] {
    [("straight", DQuat::IDENTITY), ("leaning", lean())]
}

/// Where the first part of the pairs below is: off the origin by numbers binary64 does not hold.
const FROM: DVec3 = DVec3::new(0.1, 0.2, 0.3);

/// Two round bars side by side touch along a line, wherever round the first the second stands.
#[test]
#[ignore = "waits for the Catallax relation query that takes the contact tolerance"]
fn round_bars_side_by_side_touch_at_any_angle() {
    let kernel: Arc<dyn Kernel> = Arc::new(CatallaxKernel::new());
    let disc = |s: &mut Sketch| drop(s.circle_at(P2::new(0.0, 0.0), 10.0).unwrap());
    let bar = part(&kernel, &[(&disc, 0.0, 20.0)]);
    for (name, lean) in leans() {
        for angle in [0.0_f64, 0.3, 1.0, 2.2] {
            for (off, outcome) in [(0.0, Outcome::Touching), (-1e-5, Outcome::Interferes), (1e-5, Outcome::Clear)] {
                let way = DVec3::new(angle.cos(), angle.sin(), 0.0) * (10.0 + off);
                let places = [Placement::new(lean, FROM), Placement::new(lean, FROM + lean * way)];
                let (mut doc, _) = assembled(&kernel, &[(&bar, places[0]), (&bar, places[1])]);
                is(&format!("{name}, {angle} round, {off} off"), &mut doc, outcome);
            }
        }
    }
}

/// A round bar a tangent mate lays on a plate touches it, wherever it was before.
#[test]
#[ignore = "waits for the Catallax relation query that takes the contact tolerance"]
fn a_bar_laid_on_a_plate_touches_it_wherever_it_came_from() {
    let kernel: Arc<dyn Kernel> = Arc::new(CatallaxKernel::new());
    let outline = |s: &mut Sketch| {
        s.rectangle(P2::new(0.0, 0.0), 80.0, 60.0).unwrap();
    };
    let plate = part(&kernel, &[(&outline, 0.0, 12.3)]);
    let disc = |s: &mut Sketch| drop(s.circle_at(P2::new(0.0, 0.0), 10.0).unwrap());
    let bar = part(&kernel, &[(&disc, 0.0, 20.0)]);
    for (name, lean) in leans() {
        for start in [DQuat::from_rotation_x(1.4), DQuat::from_xyzw(0.6, 0.3, 0.1, 0.7).normalize()] {
            let begin = Placement::new(lean * start, FROM + lean * DVec3::new(3.0, 4.0, 30.0));
            let (mut doc, ids) = assembled(&kernel, &[(&plate, Placement::new(lean, FROM)), (&bar, begin)]);
            doc.set_fixed(&ids[..1], true).unwrap();
            let top = face(&plate, ids[0], &|f| f.normal.is_some_and(|n| n.dot(Vec3::Z) > 0.999));
            let round = face(&bar, ids[1], &|f| f.surface == SurfaceKind::Cylinder);
            doc.mate_tangent("Lies", &top, &round, Alignment::Opposed, false).unwrap();
            is(&format!("{name}, from {start:?}"), &mut doc, Outcome::Touching);
        }
    }
}

/// A block flat on a 1:3 slope, whose normal has no length binary64 holds.
#[test]
#[ignore = "waits for the Catallax relation query that takes the contact tolerance"]
fn a_block_on_a_slope_touches_it() {
    let kernel: Arc<dyn Kernel> = Arc::new(CatallaxKernel::new());
    let wedge = |s: &mut Sketch| {
        s.polyline_loop(&[P2::new(0.0, 0.0), P2::new(30.0, 0.0), P2::new(0.0, 10.0)]).unwrap();
    };
    let ramp = part(&kernel, &[(&wedge, 0.0, 20.0)]);
    let outline = |s: &mut Sketch| {
        s.rectangle(P2::new(0.0, 0.0), 6.0, 4.0).unwrap();
    };
    let block = part(&kernel, &[(&outline, 0.0, 3.0)]);
    let onto = DQuat::from_rotation_arc(DVec3::Z, DVec3::new(1.0, 3.0, 0.0).normalize());
    for (name, lean) in leans() {
        for spin in [0.0, 0.3] {
            let turn = lean * onto * DQuat::from_rotation_z(spin);
            let on = Placement::new(turn, FROM + lean * DVec3::new(15.0, 5.0, 10.0));
            let (mut doc, _) = assembled(&kernel, &[(&ramp, Placement::new(lean, FROM)), (&block, on)]);
            is(&format!("{name}, spun {spin}"), &mut doc, Outcome::Touching);
        }
    }
}

/// Point `k` of `n` round a circle of radius `r`.
fn round_at(r: f64, k: usize, n: usize) -> P2 {
    let angle = std::f64::consts::TAU * k as f64 / n as f64;
    P2::new(r * angle.cos(), r * angle.sin())
}

/// A lid with three pins in three equal holes on a bolt circle, turned from hole to hole: seven faces
/// lie on each other at once, and no one place puts them all exactly so.
#[test]
#[ignore = "waits for the Catallax relation query that takes the contact tolerance"]
fn pins_on_a_bolt_circle_touch_in_every_hole() {
    let kernel: Arc<dyn Kernel> = Arc::new(CatallaxKernel::new());
    let ring = |s: &mut Sketch| {
        for k in 0..3 {
            s.circle_at(round_at(12.0, k, 3), 4.0).unwrap();
        }
    };
    let holes = |s: &mut Sketch| {
        s.rectangle(P2::new(0.0, 0.0), 40.0, 40.0).unwrap();
        ring(s);
    };
    let housing = part(&kernel, &[(&holes, 0.0, 12.3)]);
    let top = |s: &mut Sketch| drop(s.circle_at(P2::new(0.0, 0.0), 36.0).unwrap());
    let lid = part(&kernel, &[(&top, 0.0, 4.0), (&ring, -5.0, 5.0)]);
    for (name, lean) in leans() {
        for pitches in 0..3 {
            let turn = DQuat::from_rotation_z(std::f64::consts::TAU * f64::from(pitches) / 3.0);
            let on = Placement::new(lean * turn, FROM + lean * (DVec3::Z * 12.3));
            let (mut doc, _) = assembled(&kernel, &[(&housing, Placement::new(lean, FROM)), (&lid, on)]);
            is(&format!("{name}, turned {pitches} pitches"), &mut doc, Outcome::Touching);
        }
    }
}

/// A hexagon plug in its socket, turned from side to side.
#[test]
#[ignore = "waits for the Catallax relation query that takes the contact tolerance"]
fn a_hexagon_plug_touches_its_socket_at_every_side() {
    let kernel: Arc<dyn Kernel> = Arc::new(CatallaxKernel::new());
    let corners: Vec<P2> = (0..6).map(|k| round_at(5.0, k, 6)).collect();
    let hexagon = |s: &mut Sketch| drop(s.polyline_loop(&corners).unwrap());
    let socket = |s: &mut Sketch| {
        s.rectangle(P2::new(0.0, 0.0), 30.0, 30.0).unwrap();
        hexagon(s);
    };
    let housing = part(&kernel, &[(&socket, 0.0, 10.0)]);
    let top = |s: &mut Sketch| drop(s.circle_at(P2::new(0.0, 0.0), 16.0).unwrap());
    let plug = part(&kernel, &[(&top, 0.0, 4.0), (&hexagon, -6.0, 6.0)]);
    for sides in [0, 1, 3] {
        let turn = DQuat::from_rotation_z(std::f64::consts::TAU * f64::from(sides) / 6.0);
        let on = Placement::new(turn, DVec3::Z * 10.0);
        let (mut doc, _) = assembled(&kernel, &[(&housing, Placement::IDENTITY), (&plug, on)]);
        is(&format!("turned {sides} sides"), &mut doc, Outcome::Touching);
    }
}

/// The face of a part's component that `which` holds of.
fn face(part: &Document, id: ComponentId, which: &dyn Fn(&FaceInfo) -> bool) -> EndpointSelector {
    let topology = part.kernel().topology(part.body().unwrap()).unwrap();
    let face = topology.faces.iter().find(|f| which(f)).expect("the face").id;
    EndpointSelector { path: id.into(), face: FaceSelector::Picked(part.face_ref(face).unwrap()) }
}

/// The mates hold the lid on a housing that leans: where they leave it, it touches.
#[test]
#[ignore = "waits for the Catallax relation query that takes the contact tolerance"]
fn mates_on_a_leaning_part_leave_the_other_touching_it() {
    let kernel: Arc<dyn Kernel> = Arc::new(CatallaxKernel::new());
    let (housing, lid) = (housing(&kernel), lid(&kernel, 16.0, 9.1));
    let flat = |z: f64, up: Vec3| {
        move |f: &FaceInfo| f.normal.is_some_and(|n| n.dot(up) > 0.999) && (f.centroid.z - z).abs() < 1e-6
    };
    let round = |f: &FaceInfo| f.surface == SurfaceKind::Cylinder && f.bbox.max.x < 8.1;
    for lean in [DQuat::from_rotation_x(std::f64::consts::FRAC_PI_2), lean()] {
        let start = Placement::new(DQuat::from_rotation_y(0.4), DVec3::new(50.0, -20.0, 70.0));
        let (mut doc, ids) =
            assembled(&kernel, &[(&housing, Placement::new(lean, DVec3::new(0.1, 0.2, 0.3))), (&lid, start)]);
        doc.set_fixed(&ids[..1], true).unwrap();
        let ends = [face(&housing, ids[0], &round), face(&lid, ids[1], &round)];
        doc.mate_concentric("Axis", &ends[0], &ends[1], Alignment::Aligned, false, false).unwrap();
        let ends = [face(&housing, ids[0], &flat(12.3, Vec3::Z)), face(&lid, ids[1], &flat(0.0, -Vec3::Z))];
        doc.mate_coincident("Seat", &ends[0], &ends[1], Alignment::Opposed, false).unwrap();
        is(&format!("{lean:?}"), &mut doc, Outcome::Touching);
    }
}

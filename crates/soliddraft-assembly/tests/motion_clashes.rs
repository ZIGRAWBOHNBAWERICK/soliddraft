//! Every clash of a motion, with its parts and its first and last time, checked against each
//! mechanism's own closed form; and guarded drags, which use the same search.

use std::f64::consts::PI;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use glam::{DQuat, DVec2, DVec3};
use soliddraft_assembly::{
    Alignment, AssemblyDocument, ComponentId, EndpointSelector, FaceSelector, KernelSource, MotionClashes,
    OccurrencePath, OpenOptions, Placement,
};
use soliddraft_document::{CacheOnlyStore, DocRef, identify_file};
use soliddraft_kernel_api::{Interrupt, Kernel, SurfaceKind};
use soliddraft_kernel_catallax::CatallaxKernel;
use soliddraft_model::sketch::{P2, Sketch, solve::solve};
use soliddraft_model::{
    Command, DatumPlane, Document, EndCondition, ExtrudeFeature, ExtrudeOp, FeatureKind, ProfileSource, SketchFeature,
    SketchPlane,
};

fn kernel() -> Arc<dyn Kernel> {
    Arc::new(CatallaxKernel::new())
}

fn options() -> OpenOptions {
    OpenOptions {
        display: Some(Arc::new(KernelSource::new(kernel()))),
        revisions: Some(Arc::new(CacheOnlyStore::new())),
        check_freshness: true,
        ..OpenOptions::default()
    }
}

/// One extrusion of a part: from what height, how thick, its box by centre and size, or a disc
/// by centre and radius, and the round holes through it by place and radius.
#[derive(Clone, Copy)]
struct Solid<'a> {
    z: f64,
    thick: f64,
    shape: Shape,
    holes: &'a [(f64, f64)],
}

#[derive(Clone, Copy)]
enum Shape {
    Box([f64; 2], [f64; 2]),
    Disc([f64; 2], f64),
}

fn slab<'a>(z: f64, thick: f64, centre: [f64; 2], size: [f64; 2]) -> Solid<'a> {
    Solid { z, thick, shape: Shape::Box(centre, size), holes: &[] }
}

/// A 5 thick bar along X with Ø8 holes, ending 10 past the outer ones.
fn bar<'a>(z: f64, holes: &'a [(f64, f64)]) -> Solid<'a> {
    let (first, last) = (holes[0].0, holes[holes.len() - 1].0);
    Solid { holes, ..slab(z, 5.0, [(first + last) / 2.0, 0.0], [last - first + 20.0, 16.0]) }
}

fn part(path: &Path, solids: &[Solid]) {
    let mut doc = Document::new("Part", kernel());
    let mut add = |kind| {
        let command = Command::AddFeature { kind, name: None, position: None, via_assistant: false };
        doc.execute(command).unwrap().created.unwrap()
    };
    for s in solids {
        let mut sketch = Sketch::new();
        match s.shape {
            Shape::Box([x, y], [w, h]) => {
                sketch.rectangle(P2::new(x, y), w, h).unwrap();
            }
            Shape::Disc([x, y], r) => {
                sketch.circle_at(P2::new(x, y), 2.0 * r).unwrap();
            }
        }
        for (x, r) in s.holes {
            sketch.circle_at(P2::new(*x, 0.0), 2.0 * r).unwrap();
        }
        solve(&mut sketch, None, true);
        let plane = SketchPlane::Datum { datum: DatumPlane::Top, offset: s.z };
        let feature = add(FeatureKind::Sketch(SketchFeature { plane, sketch }));
        add(FeatureKind::Extrude(ExtrudeFeature {
            profile: ProfileSource::Sketch { feature },
            operation: ExtrudeOp::Boss,
            end: EndCondition::Blind { depth: s.thick },
            reverse: false,
            options: Default::default(),
        }));
    }
    doc.save(path).unwrap();
}

struct Rig {
    dir: PathBuf,
    doc: AssemblyDocument,
    ids: Vec<ComponentId>,
}

/// Parts, each where it is put; the first held on the origin.
fn rig(name: &str, parts: &[(&[Solid], Placement)]) -> Rig {
    let dir = std::env::temp_dir().join(format!("soliddraft-clashes-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("rig.dwasm");
    let mut doc = AssemblyDocument::new_with("Rig", options());
    doc.save(Some(&file)).unwrap();
    let mut ids = Vec::new();
    for (i, (solids, at)) in parts.iter().enumerate() {
        let to = dir.join(format!("p{i}.dwprt"));
        part(&to, solids);
        let known = identify_file(&to).unwrap();
        let mut reference = DocRef::new(known.id, known.kind, "", known.revision);
        reference.set_path(&file, &to);
        ids.push(doc.insert(reference, *at).unwrap());
    }
    doc.finish_loading();
    doc.mate_origin("O", ids[0], true, false).unwrap();
    Rig { dir, doc, ids }
}

impl Rig {
    fn plane(&self, i: usize, plane: &str) -> EndpointSelector {
        EndpointSelector { path: self.ids[i].into(), face: FaceSelector::Plane(plane.into()) }
    }

    /// The round face of part `i` about `x`.
    fn hole(&self, i: usize, x: f64) -> EndpointSelector {
        let part = Document::open(self.dir.join(format!("p{i}.dwprt")), kernel()).unwrap();
        let faces = part.kernel().topology(part.body().unwrap()).unwrap().faces;
        let round = faces.iter().filter(|f| f.surface == SurfaceKind::Cylinder);
        let away = |f: &&soliddraft_kernel_api::FaceInfo| (f.centroid.x - x).abs() + f.centroid.y.abs();
        let hole = round.min_by(|a, b| away(a).total_cmp(&away(b))).unwrap();
        EndpointSelector { path: self.ids[i].into(), face: FaceSelector::Picked(part.face_ref(hole.id).unwrap()) }
    }

    fn pin(&mut self, name: &str, (a, x): (usize, f64), (b, y): (usize, f64)) {
        let axes = [self.hole(a, x), self.hole(b, y)];
        let planes = [self.plane(a, "Top plane"), self.plane(b, "Top plane")];
        let (same, axes, planes) = (Alignment::Aligned, axes.each_ref(), planes.each_ref());
        self.doc.mate_hinge(name, axes, planes, same, same, false).unwrap();
    }

    fn drive(&mut self, name: &str, i: usize, degrees: f64) {
        let ends = [self.plane(0, "Right plane"), self.plane(i, "Right plane"), self.plane(0, "Top plane")];
        self.doc.mate_angle(name, &ends[0], &ends[1], &ends[2], degrees, false).unwrap();
    }

    fn flush(&mut self, i: usize, plane: &str) {
        let (a, b) = (self.plane(0, plane), self.plane(i, plane));
        self.doc.mate_coincident(&format!("{plane} {i}"), &a, &b, Alignment::Aligned, false).unwrap();
    }

    /// Lets part `i` slide along X only, `x` from the first part.
    fn slide(&mut self, name: &str, i: usize, x: f64) {
        self.flush(i, "Front plane");
        self.flush(i, "Top plane");
        let (a, b) = (self.plane(0, "Right plane"), self.plane(i, "Right plane"));
        self.doc.mate_distance(name, &a, &b, &format!("{x} mm"), Alignment::Aligned, false).unwrap();
    }

    fn fix(&mut self, i: usize) {
        self.doc.set_fixed(&[self.ids[i]], true).unwrap();
    }

    /// The motion's clashes, checked to change nothing.
    fn clashes(&mut self) -> MotionClashes {
        let (truth, depth) = (self.doc.assembly().clone(), self.doc.undo_depth());
        let found = self.doc.motion_clashes().unwrap();
        assert_eq!((self.doc.assembly(), self.doc.undo_depth()), (&truth, depth));
        assert!(found.skipped.is_empty() && found.stops.is_none(), "{found:?}");
        found
    }

    /// Checks that these are the clashes and no others, each by its parts and its two times.
    fn expect(&mut self, wanted: &[([usize; 2], f64, f64)]) -> MotionClashes {
        let found = self.clashes();
        let said: Vec<_> = found.clashes.iter().map(|c| (&c.a_label, &c.b_label, c.first, c.last, c.within)).collect();
        assert_eq!(found.clashes.len(), wanted.len(), "{said:?}");
        for (clash, (pair, first, last)) in found.clashes.iter().zip(wanted) {
            let paths = pair.map(|i| OccurrencePath::from(self.ids[i]));
            assert_eq!([&clash.a, &clash.b], paths.each_ref(), "{said:?}");
            for (found, wanted) in [(clash.first, first), (clash.last, last)] {
                assert!((found - wanted).abs() < 2e-4, "{pair:?} at {found}, not {wanted}: {said:?}");
                assert!((found - wanted).abs() <= clash.within + 1e-6, "{found} is not within {}", clash.within);
            }
            assert_eq!(clash.faces.iter().map(|f| &f.path).collect::<Vec<_>>(), [&clash.a, &clash.b]);
        }
        found
    }

    fn world(&self, i: usize) -> DVec3 {
        self.doc.table().world(self.doc.table().find(&self.ids[i].into()).unwrap()).translation
    }

    /// Drags part `i` to `x` as far as nothing meets, and says whether it stopped before.
    fn drag(&mut self, i: usize, to: DVec3) -> bool {
        self.doc.begin_guarded_drag(self.ids[i].into(), None).unwrap();
        self.doc.preview_drag(Placement::translation(to)).unwrap();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(120);
        while self.doc.drag_pending() {
            self.doc.poll_drag();
            assert!(std::time::Instant::now() < until, "the drag was never answered");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let report = self.doc.drag_report().unwrap();
        assert!(report.error.is_none(), "{report:?}");
        report.stopped
    }

    fn done(self) {
        std::fs::remove_dir_all(self.dir).unwrap();
    }
}

fn at(x: f64, y: f64, degrees: f64) -> Placement {
    Placement::new(DQuat::from_rotation_z(degrees.to_radians()), DVec3::new(x, y, 0.0))
}

const ROUND: f64 = 4.0;

/// A press: a crank of 30 with a thin pin under it, its rod of 90, the slider that pushes, a hand
/// wheel geared to turn twice for the crank's once, a stop in the slider's way and a thin tab in
/// the pin's. Every other part keeps clear, rod and slider flush on what carries them.
#[test]
fn a_press_hits_its_stop_and_a_thin_tab_between_two_frames() {
    let (bed, crank, rod) =
        ([(-80.0, ROUND), (0.0, ROUND)], [(0.0, ROUND), (30.0, ROUND)], [(0.0, ROUND), (90.0, ROUND)]);
    let one = [(0.0, ROUND)];
    let thin = Solid { z: 0.0, thick: 5.0, shape: Shape::Disc([38.0, 0.0], 0.25), holes: &[] };
    let tab = 271.5_f64;
    let mut r = rig(
        "press",
        &[
            (&[bar(-20.0, &bed)], Placement::IDENTITY),
            (&[bar(5.0, &crank), thin], at(0.0, 0.0, 180.0)),
            (&[bar(10.0, &rod)], at(-30.0, 0.0, 0.0)),
            (&[Solid { holes: &one, ..slab(15.0, 5.0, [3.0, 0.0], [26.0, 16.0]) }], at(60.0, 0.0, 0.0)),
            (&[bar(5.0, &one)], at(-80.0, 0.0, 0.0)),
            (&[slab(15.0, 5.0, [136.0, 0.0], [10.0, 16.0])], Placement::IDENTITY),
            (&[slab(0.0, 4.0, [38.0, 0.0], [6.0, 0.5])], at(0.0, 0.0, tab)),
        ],
    );
    r.pin("Crank", (0, 0.0), (1, 0.0));
    r.pin("Big end", (1, 30.0), (2, 0.0));
    r.pin("Small end", (2, 90.0), (3, 0.0));
    r.flush(3, "Front plane");
    r.pin("Wheel", (0, -80.0), (4, 0.0));
    r.doc.mate_gear("Gears", ["Crank", "Wheel"], [1.0, 2.0], false, false).unwrap();
    r.fix(5);
    r.fix(6);
    r.drive("Drive", 1, 180.0);
    r.doc.set_motion_keys("Drive", &[(0.0, 180.0), (4.0, 540.0)]).unwrap();
    // The slider's front is 16 ahead of its pin and the stop's face at 131.
    let stop = ((115.0_f64.powi(2) + 30.0_f64.powi(2) - 90.0_f64.powi(2)) / (2.0 * 115.0 * 30.0)).acos().to_degrees();
    // Pin and tab are each a quarter either side of their middles.
    let pin = (0.5_f64 / 38.0).asin().to_degrees();
    let when = |degrees: f64| (degrees - 180.0) / 90.0;
    let found =
        r.expect(&[([1, 6], when(tab - pin), when(tab + pin)), ([3, 5], when(360.0 - stop), when(360.0 + stop))]);
    let times: Vec<String> = found.clashes.iter().flat_map(|c| [c.first, c.last]).map(|t| format!("{t:.3}")).collect();
    assert_eq!(times, ["1.008", "1.025", "1.676", "2.324"]);
    assert_eq!((found.until, found.parts), (4.0, 7));

    // Somebody who no longer wants it stops it, and asked again it finds the same.
    let interrupt = Interrupt::new();
    interrupt.stop();
    let refused = interrupt.run(|| r.doc.motion_clashes()).unwrap_err();
    assert_eq!(refused.message, "the motion was cancelled");
    assert_eq!(r.clashes(), found);
    r.done();
}

/// Two jaws of a gripper close on a block of exactly their own section: face meets face, and
/// nothing of either sticks out past the other.
#[test]
fn a_gripper_touches_its_block_with_both_jaws() {
    let gear = [(0.0, ROUND)];
    for block in [true, false] {
        let jaw = |x: f64| [slab(0.0, 5.0, [x, 0.0], [10.0, 16.0])];
        let (left, right, held) = (jaw(-5.0), jaw(5.0), [slab(0.0, 5.0, [0.0, 0.0], [26.0, 16.0])]);
        let (base, wheel) = ([bar(-30.0, &gear)], [bar(-20.0, &gear)]);
        let mut parts: Vec<(&[Solid], Placement)> = vec![
            (&base, Placement::IDENTITY),
            (&wheel, Placement::IDENTITY),
            (&left, at(-20.0, 0.0, 0.0)),
            (&right, at(20.0, 0.0, 0.0)),
        ];
        if block {
            parts.push((&held, Placement::IDENTITY));
        }
        let mut r = rig(&format!("gripper-{block}"), &parts);
        r.pin("Gear", (0, 0.0), (1, 0.0));
        for (jaw, reverse) in [(2, false), (3, true)] {
            r.flush(jaw, "Front plane");
            r.flush(jaw, "Top plane");
            let rack = r.plane(jaw, "Right plane");
            r.doc.mate_rack_and_pinion(&format!("Rack {jaw}"), "Gear", &rack, None, 20.0 * PI, reverse, false).unwrap();
        }
        r.drive("Drive", 1, 0.0);
        r.doc.set_motion_keys("Drive", &[(0.0, 0.0), (1.0, 45.0)]).unwrap();
        if block {
            r.fix(4);
            let touch = 7.0 / (20.0 * PI) * 360.0 / 45.0;
            let found = r.expect(&[([2, 4], touch, 1.0), ([3, 4], touch, 1.0)]);
            assert!(found.clashes.iter().all(|c| format!("{:.3}", c.first) == "0.891"), "{found:?}");
        } else {
            r.expect(&[]);
        }
        r.done();
    }
}

/// A slider that rides flush on its bed all the way runs into an end stop that is part of the
/// same bed, twice, and only that is a clash. A plate as thin as a card and of one section with
/// the one it flies through does so between two frames.
#[test]
fn touching_parts_clash_only_where_they_run_into_each_other() {
    let bed = [slab(-5.0, 5.0, [50.0, 0.0], [200.0, 30.0]), slab(-5.0, 15.0, [110.0, 0.0], [10.0, 30.0])];
    let block = [slab(0.0, 6.0, [0.0, 0.0], [20.0, 20.0])];
    let card = [slab(20.0, 5.0, [0.0, 0.0], [0.5, 10.0])];
    let mut r = rig(
        "rail",
        &[
            (&bed, Placement::IDENTITY),
            (&block, Placement::IDENTITY),
            (&card, at(-60.0, 0.0, 0.0)),
            (&card, at(0.31, 0.0, 0.0)),
        ],
    );
    r.slide("Slide", 1, 0.0);
    r.slide("Fly", 2, -60.0);
    r.fix(3);
    // The stop's face is at 105 and the block's front 10 ahead of its middle.
    r.doc.set_motion_keys("Slide", &[(0.0, 0.0), (1.0, 100.0), (2.0, 0.0), (3.0, 100.0), (4.0, 20.0)]).unwrap();
    r.doc.set_motion_keys("Fly", &[(0.0, -60.0), (0.4, 140.0)]).unwrap();
    let card = |x: f64| (x + 60.0) / 500.0;
    r.expect(&[([2, 3], card(0.31 - 0.5), card(0.31 + 0.5)), ([0, 1], 0.95, 1.05), ([0, 1], 2.95, 3.0 + 5.0 / 80.0)]);
    r.done();
}

/// A shaft that fills its hole turns in it for a long time and clashes with nothing; a peg that
/// begins inside another part comes out of it at the time it should.
#[test]
fn a_shaft_in_its_hole_never_clashes_and_a_peg_comes_out_of_a_block() {
    let hole = [(0.0, 10.0)];
    let housing = [Solid { holes: &hole, ..slab(0.0, 20.0, [0.0, 0.0], [60.0, 40.0]) }];
    let shaft = [Solid { z: -10.0, thick: 50.0, shape: Shape::Disc([0.0, 0.0], 10.0), holes: &[] }];
    let (peg, block) = ([slab(50.0, 4.0, [0.0, 0.0], [4.0, 4.0])], [slab(40.0, 20.0, [0.0, 0.0], [30.0, 30.0])]);
    let mut r = rig(
        "shaft",
        &[
            (&housing, Placement::IDENTITY),
            (&shaft, Placement::IDENTITY),
            (&peg, at(100.0, 0.0, 0.0)),
            (&block, at(100.0, 0.0, 0.0)),
        ],
    );
    r.pin("Bearing", (0, 0.0), (1, 0.0));
    r.drive("Turn", 1, 0.0);
    r.slide("Out", 2, 100.0);
    r.fix(3);
    r.doc.set_motion_keys("Turn", &[(0.0, 0.0), (1.0, 720.0)]).unwrap();
    r.doc.set_motion_keys("Out", &[(0.0, 100.0), (1.0, 140.0)]).unwrap();
    r.expect(&[([2, 3], 0.0, 17.0 / 40.0)]);
    r.done();
}

/// How far two boxes of a plane are apart, by centre, half size and angle: less than zero when
/// they are into each other. Written for this test alone.
fn boxes_apart(boxes: [(DVec2, DVec2, f64); 2]) -> f64 {
    let axes = |turn: f64| [DVec2::from_angle(turn), DVec2::from_angle(turn).perp()];
    let reach = |(_, half, turn): (DVec2, DVec2, f64), n: DVec2| {
        let [u, v] = axes(turn);
        half.x * u.dot(n).abs() + half.y * v.dot(n).abs()
    };
    let gap = |n: DVec2| (boxes[1].0 - boxes[0].0).dot(n).abs() - reach(boxes[0], n) - reach(boxes[1], n);
    boxes.iter().flat_map(|b| axes(b.2)).map(gap).fold(f64::NEG_INFINITY, f64::max)
}

/// When between `a` and `b` the answer changes.
fn edge(apart: &mut dyn FnMut(f64) -> bool, mut a: f64, mut b: f64) -> f64 {
    let before = apart(a);
    while b - a > 1e-6 {
        let middle = 0.5 * (a + b);
        if apart(middle) == before {
            a = middle;
        } else {
            b = middle;
        }
    }
    a
}

/// A name, both paddles, the gears' ratio, how far the first turns and in how long.
type Case<'a> = (&'a str, &'a [Solid<'a>], &'a [Solid<'a>], [f64; 2], f64, f64);

/// Two paddles geared to each other sweep through one another again and again; and a paddle
/// geared forty to one passes a post in every turn. Their clashes are those found by asking where
/// the paddles are four times a millisecond and comparing them as plain boxes.
#[test]
fn geared_paddles_clash_whenever_plain_boxes_say_they_do() {
    let one = [(0.0, 3.0)];
    let paddle = |z: f64, length: f64| [Solid { holes: &one, ..slab(z, 5.0, [0.0, 0.0], [length, 8.0]) }];
    let two = [(0.0, 3.0), (50.0, 3.0)];
    let base = [Solid { holes: &two, ..slab(-30.0, 5.0, [25.0, 0.0], [80.0, 16.0]) }];
    let post = [slab(0.0, 5.0, [0.0, 0.0], [3.0, 3.0])];
    let (long, short) = (paddle(0.0, 60.0), paddle(0.0, 56.0));
    let low = paddle(-20.0, 20.0);
    let cases: [Case; 2] = [
        ("even", &long, &short, [1.0, 1.0], 360.0, 1.0),
        // More than a turn from one frame to the next.
        ("fast", &low, &short, [1.0, 40.0], 120.0, 0.3),
    ];
    for (name, first, second, ratio, degrees, seconds) in cases {
        let mut r = rig(
            name,
            &[
                (&base, Placement::IDENTITY),
                (first, at(0.0, 0.0, 0.0)),
                (second, at(50.0, 0.0, 90.0)),
                (&post, at(50.0, 26.0, 20.0)),
            ],
        );
        r.pin("A", (0, 0.0), (1, 0.0));
        r.pin("B", (0, 50.0), (2, 0.0));
        r.doc.mate_gear("Gears", ["A", "B"], ratio, false, false).unwrap();
        r.fix(3);
        r.drive("Drive", 1, 0.0);
        r.doc.set_motion_keys("Drive", &[(0.0, 0.0), (seconds, degrees)]).unwrap();
        let half = [DVec2::new(30.0, 4.0), DVec2::new(28.0, 4.0), DVec2::new(1.5, 1.5)];
        let pairs: &[[usize; 2]] = if name == "even" { &[[1, 2], [2, 3]] } else { &[[2, 3]] };
        let mut wanted = Vec::new();
        for &pair in pairs {
            let mut apart = |time: f64| {
                let moment = r.doc.place_at(time).unwrap();
                boxes_apart(pair.map(|i| {
                    let path = OccurrencePath::from(r.ids[i]);
                    let at = moment.parts.iter().find(|(p, _)| *p == path).unwrap().1;
                    let x = at.rotate(DVec3::X);
                    (at.translation.truncate(), half[i - 1], x.y.atan2(x.x))
                })) > 0.0
            };
            let (mut since, mut times) = (None, Vec::new());
            let steps = (seconds * 4000.0) as usize;
            for k in 0..=steps {
                let time = k as f64 / 4000.0;
                match (since, apart(time)) {
                    (None, false) => since = Some(if k == 0 { 0.0 } else { edge(&mut apart, time - 2.5e-4, time) }),
                    (Some(first), true) => {
                        times.push((pair, first, edge(&mut apart, time - 2.5e-4, time)));
                        since = None;
                    }
                    _ => {}
                }
            }
            times.extend(since.map(|first| (pair, first, seconds)));
            wanted.extend(times);
        }
        wanted.sort_by(|p: &([usize; 2], f64, f64), q| p.1.total_cmp(&q.1).then(p.0.cmp(&q.0)));
        assert!(wanted.len() >= 3, "{name}: {wanted:?}");
        r.expect(&wanted);
        r.done();
    }
}

/// Where the mates let a motion go no further, the clashes up to there are listed with why.
#[test]
fn a_motion_that_stops_lists_its_clashes_up_to_there() {
    let block = [slab(0.0, 6.0, [0.0, 0.0], [20.0, 20.0])];
    let base = [slab(-20.0, 5.0, [0.0, 0.0], [200.0, 30.0])];
    let mut r =
        rig("stops", &[(&base, Placement::IDENTITY), (&block, Placement::IDENTITY), (&block, at(50.0, 0.0, 0.0))]);
    r.slide("Slide", 1, 0.0);
    r.fix(2);
    let (a, b) = (r.plane(2, "Right plane"), r.plane(1, "Right plane"));
    r.doc.mate_limit_distance("Least", &a, &b, ["-60 mm", "-15 mm"], Alignment::Aligned, false).unwrap();
    r.doc.set_motion_keys("Slide", &[(0.0, 0.0), (1.0, 50.0)]).unwrap();
    let found = r.doc.motion_clashes().unwrap();
    assert!(found.stops.as_ref().is_some_and(|why| why.starts_with("the motion stops at 0.7")), "{found:?}");
    assert!((found.until - 0.7).abs() < 2e-3, "{found:?}");
    assert_eq!(found.clashes.len(), 1, "{found:?}");
    assert!((found.clashes[0].first - 0.6).abs() < 2e-4 && found.clashes[0].last == found.until, "{found:?}");
    r.done();
}

/// A guarded drag of a part that lies on another: it slides on it, stops at what stands in its
/// way, can go back from there, and does not go into what it lies on.
#[test]
fn a_guarded_drag_slides_a_part_on_the_one_it_lies_on() {
    let bed = [slab(-5.0, 5.0, [50.0, 0.0], [200.0, 30.0]), slab(-5.0, 15.0, [110.0, 0.0], [10.0, 30.0])];
    let block = [slab(0.0, 6.0, [0.0, 0.0], [20.0, 20.0])];
    let mut r = rig("drag", &[(&bed, Placement::IDENTITY), (&block, Placement::IDENTITY)]);
    assert!(!r.drag(1, DVec3::X * 60.0));
    assert!((r.world(1).x - 60.0).abs() < 1e-9);
    r.doc.preview_drag(Placement::translation(DVec3::X * 180.0)).unwrap();
    while r.doc.drag_pending() {
        r.doc.poll_drag();
    }
    assert!(r.doc.drag_report().unwrap().stopped);
    assert!((r.world(1).x - 95.0).abs() < 0.03, "{:?}", r.world(1));
    r.doc.commit_drag().unwrap();
    while r.doc.drag_pending() {
        r.doc.poll_drag();
    }
    assert!(!r.drag(1, DVec3::X * 20.0));
    r.doc.cancel_drag();
    assert!(r.drag(1, DVec3::new(20.0, 0.0, -3.0)));
    assert!(r.world(1).z > -0.03, "{:?}", r.world(1));
    r.doc.cancel_drag();
    r.done();
}

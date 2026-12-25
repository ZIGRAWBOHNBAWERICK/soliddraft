//! Motion on real parts: mate values driven over time, every part following its mates, checked
//! against each mechanism's own closed form.

use std::f64::consts::PI;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use glam::{DQuat, DVec3};
use soliddraft_assembly::{
    Alignment, AssemblyDocument, CameraKey, ComponentId, EndpointSelector, FaceSelector, KernelSource, MateEdit,
    Moment, MotionKey, OccurrencePath, OpenOptions, Placement, Step, TimelineEdit,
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

/// A 5 thick bar along X with a Ø8 hole at each of `holes`.
fn bar(path: &Path, holes: &[f64]) {
    let mut doc = Document::new("Bar", kernel());
    let mut add = |kind| {
        let command = Command::AddFeature { kind, name: None, position: None, via_assistant: false };
        doc.execute(command).unwrap().created.unwrap()
    };
    let (first, last) = (holes[0], holes[holes.len() - 1]);
    let mut sketch = Sketch::new();
    sketch.rectangle(P2::new((first + last) / 2.0, 0.0), last - first + 20.0, 16.0).unwrap();
    for x in holes {
        sketch.circle_at(P2::new(*x, 0.0), 4.0).unwrap();
    }
    solve(&mut sketch, None, true);
    let plane = SketchPlane::Datum { datum: DatumPlane::Top, offset: 0.0 };
    let feature = add(FeatureKind::Sketch(SketchFeature { plane, sketch }));
    add(FeatureKind::Extrude(ExtrudeFeature {
        profile: ProfileSource::Sketch { feature },
        operation: ExtrudeOp::Boss,
        end: EndCondition::Blind { depth: 5.0 },
        reverse: false,
        options: Default::default(),
    }));
    doc.save(path).unwrap();
}

fn reference(from: &Path, to: &Path) -> DocRef {
    let i = identify_file(to).unwrap();
    let mut r = DocRef::new(i.id, i.kind, "", i.revision);
    r.set_path(from, to);
    r
}

struct Rig {
    dir: PathBuf,
    file: PathBuf,
    doc: AssemblyDocument,
    ids: Vec<ComponentId>,
}

/// Bars with holes, each where it is put; the first held on the origin.
fn rig(name: &str, bars: &[(&[f64], Placement)]) -> Rig {
    let dir = std::env::temp_dir().join(format!("soliddraft-timeline-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("rig.dwasm");
    let mut doc = AssemblyDocument::new_with("Rig", options());
    doc.save(Some(&file)).unwrap();
    let mut ids = Vec::new();
    for (i, (holes, at)) in bars.iter().enumerate() {
        let part = dir.join(format!("p{i}.dwprt"));
        bar(&part, holes);
        ids.push(doc.insert(reference(&file, &part), *at).unwrap());
    }
    doc.finish_loading();
    doc.mate_origin("O", ids[0], true, false).unwrap();
    Rig { dir, file, doc, ids }
}

impl Rig {
    fn plane(&self, i: usize, plane: &str) -> EndpointSelector {
        EndpointSelector { path: self.ids[i].into(), face: FaceSelector::Plane(plane.into()) }
    }

    /// The hole of bar `i` at `x`.
    fn hole(&self, i: usize, x: f64) -> EndpointSelector {
        let part = Document::open(self.dir.join(format!("p{i}.dwprt")), kernel()).unwrap();
        let faces = part.kernel().topology(part.body().unwrap()).unwrap().faces;
        let holes = faces.iter().filter(|f| f.surface == SurfaceKind::Cylinder);
        let away = |f: &&soliddraft_kernel_api::FaceInfo| (f.centroid.x - x).abs();
        let hole = holes.min_by(|a, b| away(a).total_cmp(&away(b))).unwrap();
        EndpointSelector { path: self.ids[i].into(), face: FaceSelector::Picked(part.face_ref(hole.id).unwrap()) }
    }

    /// Pins bar `b` by its hole at `y` to bar `a`'s at `x`.
    fn pin(&mut self, name: &str, (a, x): (usize, f64), (b, y): (usize, f64)) {
        let axes = [self.hole(a, x), self.hole(b, y)];
        let planes = [self.plane(a, "Top plane"), self.plane(b, "Top plane")];
        let (same, axes, planes) = (Alignment::Aligned, axes.each_ref(), planes.each_ref());
        self.doc.mate_hinge(name, axes, planes, same, same, false).unwrap();
    }

    /// Holds bar `i` at a signed angle from the first bar.
    fn drive(&mut self, name: &str, i: usize, degrees: f64) {
        let ends = [self.plane(0, "Right plane"), self.plane(i, "Right plane"), self.plane(0, "Top plane")];
        self.doc.mate_angle(name, &ends[0], &ends[1], &ends[2], degrees, false).unwrap();
    }

    fn flush(&mut self, name: &str, i: usize, plane: &str) {
        let (a, b) = (self.plane(0, plane), self.plane(i, plane));
        self.doc.mate_coincident(name, &a, &b, Alignment::Aligned, false).unwrap();
    }

    fn placed(&self, i: usize) -> Placement {
        self.doc.assembly().component(self.ids[i]).unwrap().placement
    }

    /// Where bar `i` is at a moment.
    fn at(&self, moment: &Moment, i: usize) -> Placement {
        part_at(moment, &self.ids[i].into())
    }

    fn reopen(&mut self) {
        self.doc.save(None).unwrap();
        self.doc = AssemblyDocument::open(&self.file, options()).unwrap();
        self.doc.finish_loading();
    }
}

fn part_at(moment: &Moment, path: &OccurrencePath) -> Placement {
    moment.parts.iter().find(|(p, _)| p == path).unwrap().1
}

fn turned(x: f64, y: f64, degrees: f64) -> Placement {
    Placement::new(DQuat::from_rotation_z(degrees.to_radians()), DVec3::new(x, y, 0.0))
}

/// `found` is `wanted`, by two of its points.
fn near(found: Placement, wanted: Placement, what: &str) {
    for p in [DVec3::ZERO, DVec3::new(10.0, 0.0, 10.0)] {
        let miss = found.apply(p).distance(wanted.apply(p));
        assert!(miss < 1e-7, "{what} misses by {miss}: {found:?} against {wanted:?}");
    }
}

const CRANK: f64 = 30.0;
const ROD: f64 = 90.0;

/// Where a slider pushed by the crank at `degrees` is, and the way the rod points.
fn slider(degrees: f64) -> (f64, f64) {
    let (s, c) = degrees.to_radians().sin_cos();
    let x = CRANK * c + (ROD * ROD - CRANK * CRANK * s * s).sqrt();
    (x, (-CRANK * s).atan2(x - CRANK * c).to_degrees())
}

/// A bed, a crank, its rod, the slider it pushes along X, and a hand wheel geared to turn twice
/// for the crank's once. The crank starts at 180 degrees.
fn press(name: &str) -> Rig {
    press_with(name, &[])
}

/// The press with more bars beside it, on no mate.
fn press_with(name: &str, more: &[(&[f64], Placement)]) -> Rig {
    let mut bars: Vec<(&[f64], Placement)> = vec![
        (&[-80.0, 0.0], Placement::IDENTITY),
        (&[0.0, CRANK], turned(0.0, 0.0, 180.0)),
        (&[0.0, ROD], turned(-CRANK, 0.0, 0.0)),
        (&[0.0], turned(ROD - CRANK, 0.0, 0.0)),
        (&[0.0], turned(-80.0, 0.0, 0.0)),
    ];
    bars.extend_from_slice(more);
    let mut r = rig(name, &bars);
    r.pin("Crank", (0, 0.0), (1, 0.0));
    r.pin("Big end", (1, CRANK), (2, 0.0));
    r.pin("Small end", (2, ROD), (3, 0.0));
    r.flush("Rail", 3, "Front plane");
    r.pin("Wheel", (0, -80.0), (4, 0.0));
    r.doc.mate_gear("Gears", ["Crank", "Wheel"], [1.0, 2.0], false, false).unwrap();
    r
}

/// Every part of the press where the crank at `degrees`, from 180, puts it.
fn pressed(at: impl Fn(usize) -> Placement, degrees: f64) {
    let (x, rod) = slider(degrees);
    let (s, c) = degrees.to_radians().sin_cos();
    near(at(1), turned(0.0, 0.0, degrees), &format!("the crank at {degrees}"));
    near(at(2), turned(CRANK * c, CRANK * s, rod), &format!("the rod at {degrees}"));
    near(at(3), turned(x, 0.0, 0.0), &format!("the slider at {degrees}"));
    near(at(4), turned(-80.0, 0.0, -2.0 * (degrees - 180.0)), &format!("the wheel at {degrees}"));
}

#[test]
fn a_crank_press_turns_with_its_wheel_and_changes_nothing() {
    let mut r = press("press");
    r.drive("Drive", 1, 180.0);
    let (before, depth) = (r.doc.assembly().clone(), r.doc.undo_depth());
    r.doc.set_motion_keys("Drive", &[(4.0, 540.0), (0.0, 180.0)]).unwrap();
    assert_eq!(r.doc.undo_depth(), depth + 1);
    assert_eq!(r.doc.assembly().format, "soliddraft-assembly/11");
    assert!(r.doc.undo());
    assert_eq!(r.doc.assembly(), &before);
    assert!(r.doc.redo());

    let truth = r.doc.assembly().clone();
    let mut wheel = 0.0;
    let mut last = r.placed(4).rotation;
    for frame in 0..=120 {
        let time = f64::from(frame) / 30.0;
        let moment = r.doc.place_at(time).unwrap();
        pressed(|i| r.at(&moment, i), 180.0 + 90.0 * time);
        let now = r.at(&moment, 4).rotation;
        let step = (now * last.inverse()).normalize();
        wheel += 2.0 * (step.z * step.w.signum()).atan2(step.w.abs());
        last = now;
    }
    assert!((wheel + 4.0 * PI).abs() < 1e-6, "the wheel turns twice, not {}", wheel / (2.0 * PI));
    for (time, x) in [(1.0, 84.852_813_742), (2.0, 120.0), (4.0, 60.0)] {
        let moment = r.doc.place_at(time).unwrap();
        assert!((r.at(&moment, 3).translation.x - x).abs() < 1e-7);
    }

    // The window shows a moment; the truth and the undo steps stay as they were.
    let shown = r.doc.show_at(1.5).unwrap();
    let row = r.doc.table().find(&r.ids[3].into()).unwrap();
    near(r.doc.table().world(row), r.at(&shown, 3), "the shown slider");
    r.doc.end_pose();
    assert_eq!(r.doc.table().world(row), r.placed(3));
    assert_eq!((r.doc.assembly(), r.doc.undo_depth()), (&truth, depth + 1));

    // Between two frames, and asked first in another order after a reopen, the answer is the same.
    let between = r.doc.place_at(1.0083).unwrap();
    pressed(|i| r.at(&between, i), 180.0 + 90.0 * 1.0083);
    r.reopen();
    assert_eq!(r.doc.assembly(), &truth);
    assert_eq!(r.doc.place_at(1.5).unwrap(), shown);
    assert_eq!(r.doc.place_at(1.0083).unwrap(), between);
    std::fs::remove_dir_all(r.dir).unwrap();
}

fn camera(time: f64, yaw: f64) -> CameraKey {
    CameraKey { time, target: [0.0; 3], distance: 600.0, yaw, pitch: 30.0 }
}

/// How far each part of `paths` is from where it was, none of them turned.
fn shifts(before: &Moment, after: &Moment, paths: &[OccurrencePath]) -> Vec<DVec3> {
    let moved = |p| {
        let (was, is) = (part_at(before, p), part_at(after, p));
        assert_eq!(was.rotation, is.rotation, "{p} turned");
        is.translation - was.translation
    };
    paths.iter().map(moved).collect()
}

fn all_near(found: &[DVec3], wanted: &[DVec3], what: &str) {
    let close = found.iter().zip(wanted).all(|(a, b)| a.distance(*b) < 1e-9);
    assert!(close && found.len() == wanted.len(), "{what}: {found:?} is not {wanted:?}");
}

/// The press turns for 4 s, then comes apart in three steps while the camera goes round it.
#[test]
fn a_press_turns_and_comes_apart_while_the_camera_moves() {
    let lid = |z: f64| Placement::translation(DVec3::new(0.0, 60.0, z));
    let mut r = press_with("explode", &[(&[0.0], lid(20.0)), (&[0.0], lid(25.0))]);
    r.drive("Drive", 1, 180.0);
    let paths: Vec<OccurrencePath> = r.ids.iter().map(|id| (*id).into()).collect();
    let (rod, slide, cover, screw) = (2, 3, 5, 6);
    let lift = r.doc.add_explode_step(vec![paths[cover].clone(), paths[screw].clone()], DVec3::Z, 80.0).unwrap();
    let up = r.doc.add_explode_step(vec![paths[rod].clone()], DVec3::Z, 40.0).unwrap();
    let out = r.doc.add_explode_step(vec![paths[slide].clone()], DVec3::X, 60.0).unwrap();
    r.doc.set_motion_keys("Drive", &[(0.0, 180.0), (4.0, 540.0)]).unwrap();
    let turning = [3.0, 4.0].map(|t| r.doc.place_at(t).unwrap());
    let depth = r.doc.undo_depth();
    r.doc
        .edit_timeline(&TimelineEdit {
            explode: vec![(out, Some([6.0, 1.0])), (lift, Some([4.0, 1.0])), (up, Some([5.0, 1.0]))],
            camera: Some(vec![camera(7.0, 30.0), camera(0.0, -60.0)]),
            ..TimelineEdit::default()
        })
        .unwrap();
    assert_eq!((r.doc.undo_depth(), r.doc.timeline().length()), (depth + 1, 7.0));
    let truth = r.doc.assembly().clone();

    // Part by part: the cover and its screw 80 up, the rod 40 up, the slider 60 out.
    let apart = |lift: f64, rod: f64, out: f64| {
        let still = DVec3::ZERO;
        [still, still, DVec3::Z * rod, DVec3::X * out, still, DVec3::Z * lift, DVec3::Z * lift]
    };
    let cases = [
        (4.0, apart(0.0, 0.0, 0.0)),
        (4.5, apart(40.0, 0.0, 0.0)),
        (6.25, apart(80.0, 40.0, 15.0)),
        (7.0, apart(80.0, 40.0, 60.0)),
    ];
    for (time, wanted) in cases {
        let moment = r.doc.place_at(time).unwrap();
        all_near(&shifts(&turning[1], &moment, &paths), &wanted, &format!("at {time} s"));
    }
    let half = r.doc.place_at(3.5).unwrap();
    let seen = half.camera.unwrap();
    assert!((seen.yaw + 15.0).abs() < 1e-9 && seen.eye().distance(DVec3::new(501.91, -134.49, 300.0)) < 0.01);

    // The window shows the same, from the truth it leaves alone.
    let shown = r.doc.show_at(4.5).unwrap();
    let row = r.doc.table().find(&paths[cover]).unwrap();
    assert!((r.doc.table().world(row).translation.z - 60.0).abs() < 1e-9);
    r.doc.end_pose();
    assert_eq!((r.doc.table().world(row), r.doc.assembly()), (r.placed(cover), &truth));

    r.reopen();
    assert_eq!(r.doc.assembly(), &truth);
    assert_eq!((r.doc.place_at(3.5).unwrap(), r.doc.place_at(4.5).unwrap()), (half, shown));

    // Started at 2 s it overlaps the motion, and the rod comes off while it swings.
    let sooner = vec![(lift, Some([2.0, 1.0])), (up, Some([2.5, 1.0])), (out, Some([4.0, 1.0]))];
    r.doc.edit_timeline(&TimelineEdit { explode: sooner, ..TimelineEdit::default() }).unwrap();
    let at = r.doc.place_at(3.0).unwrap();
    assert!((r.at(&at, slide).translation.x - 84.852_813_742).abs() < 1e-7);
    all_near(&shifts(&turning[0], &at, &paths), &apart(80.0, 20.0, 0.0), "overlapping");
    std::fs::remove_dir_all(r.dir).unwrap();
}

/// The timeline is one for every configuration and times a step by its id: each configuration
/// moves things by its own copy of it, and a step it does not have moves nothing there.
#[test]
fn each_configuration_plays_its_own_steps_at_the_shared_times() {
    let bars: [(&[f64], Placement); 3] =
        [(&[0.0], Placement::IDENTITY), (&[0.0], turned(0.0, 40.0, 0.0)), (&[0.0], turned(0.0, 80.0, 0.0))];
    let mut r = rig("explode-configurations", &bars);
    let paths: Vec<OccurrencePath> = r.ids.iter().map(|id| (*id).into()).collect();
    // One camera key at the start is a timeline: a still view.
    let edit = |explode, camera| TimelineEdit { explode, camera, ..TimelineEdit::default() };
    assert!(r.doc.place_at(0.0).unwrap_err().message.contains("the timeline is empty"));
    r.doc.edit_timeline(&edit(vec![], Some(vec![camera(0.0, 45.0)]))).unwrap();
    let still = r.doc.place_at(5.0).unwrap();
    assert_eq!((still.time, still.camera), (0.0, Some(camera(0.0, 45.0))));

    let a = r.doc.add_explode_step(vec![paths[1].clone()], DVec3::Z, 80.0).unwrap();
    let b = r.doc.add_explode_step(vec![paths[2].clone()], DVec3::X, 20.0).unwrap();
    r.doc.edit_timeline(&edit(vec![(a, Some([0.0, 2.0])), (b, Some([0.0, 2.0]))], None)).unwrap();
    let open = r.doc.add_configuration("Open").unwrap();
    let home = r.doc.configuration_id("Default").unwrap();
    r.doc.activate_configuration(open).unwrap();
    r.doc.edit_explode_step(a, None, Some(60.0)).unwrap();
    r.doc.delete_explode_step(b).unwrap();
    let c = r.doc.add_explode_step(vec![paths[2].clone()], DVec3::Y, 10.0).unwrap();
    r.doc.edit_timeline(&edit(vec![(c, Some([1.0, 1.0]))], None)).unwrap();
    let timed = r.doc.timeline().clone();
    assert_eq!(timed.explode.iter().map(|s| s.step).collect::<Vec<_>>(), [a, b, c]);

    let moved = |r: &mut Rig| {
        let at = r.doc.place_at(1.5).unwrap();
        shifts(&still, &at, &paths)
    };
    let zero = DVec3::ZERO;
    all_near(&moved(&mut r), &[zero, DVec3::Z * 45.0, DVec3::Y * 5.0], "Open");
    r.doc.activate_configuration(home).unwrap();
    r.reopen();
    assert_eq!(r.doc.timeline(), &timed);
    all_near(&moved(&mut r), &[zero, DVec3::Z * 60.0, DVec3::X * 15.0], "Default");

    // A step goes off the timeline with the last configuration that has it, and comes back.
    r.doc.delete_explode_step(b).unwrap();
    assert_eq!(r.doc.timeline().explode.iter().map(|s| s.step).collect::<Vec<_>>(), [a, c]);
    assert!(r.doc.undo());
    assert_eq!(r.doc.timeline(), &timed);
    assert!(r.doc.edit_timeline(&edit(vec![(99, Some([0.0, 1.0]))], None)).is_err());
    std::fs::remove_dir_all(r.dir).unwrap();
}

/// One edit of the crank by half a turn takes the wheel a whole one, and a configuration kept
/// before it still opens.
#[test]
fn one_edit_may_turn_a_geared_part_a_whole_turn() {
    let mut r = press("press-edit");
    r.drive("Drive", 1, 180.0);
    let start = r.doc.add_configuration("Start").unwrap();
    for degrees in [0.0, 180.0, 0.0, -90.0] {
        r.doc.edit_mates(&[("Drive".into(), MateEdit::Degrees(degrees))]).unwrap();
        pressed(|i| r.placed(i), degrees);
    }
    r.doc.edit_mates(&[("Drive".into(), MateEdit::Degrees(0.0))]).unwrap();
    r.doc.activate_configuration(start).unwrap();
    pressed(|i| r.placed(i), 180.0);
    std::fs::remove_dir_all(r.dir).unwrap();
}

/// A Ø20 gear closes two jaws from 40 apart: 62.832 of travel for each turn.
#[test]
fn a_gripper_closes_both_jaws() {
    let mut r = rig(
        "gripper",
        &[
            (&[0.0], Placement::IDENTITY),
            (&[0.0], Placement::IDENTITY),
            (&[0.0], turned(-20.0, 0.0, 0.0)),
            (&[0.0], turned(20.0, 0.0, 0.0)),
        ],
    );
    r.pin("Gear", (0, 0.0), (1, 0.0));
    for (jaw, reverse) in [(2, false), (3, true)] {
        r.flush(&format!("Front {jaw}"), jaw, "Front plane");
        r.flush(&format!("Top {jaw}"), jaw, "Top plane");
        let rack = r.plane(jaw, "Right plane");
        r.doc.mate_rack_and_pinion(&format!("Rack {jaw}"), "Gear", &rack, None, 20.0 * PI, reverse, false).unwrap();
    }
    r.drive("Drive", 1, 0.0);
    r.doc.set_motion_keys("Drive", &[(0.0, 0.0), (1.0, 45.0)]).unwrap();
    for frame in 0..=30 {
        let moment = r.doc.place_at(f64::from(frame) / 30.0).unwrap();
        let degrees = 1.5 * f64::from(frame);
        let travel = 20.0 * PI * degrees / 360.0;
        near(r.at(&moment, 1), turned(0.0, 0.0, degrees), "the gear");
        near(r.at(&moment, 2), turned(travel - 20.0, 0.0, 0.0), "the left jaw");
        near(r.at(&moment, 3), turned(20.0 - travel, 0.0, 0.0), "the right jaw");
    }
    let end = r.doc.place_at(1.0).unwrap();
    let gap = r.at(&end, 3).translation.x - r.at(&end, 2).translation.x;
    assert!((gap - 24.292_036_732).abs() < 1e-7, "{gap}");
    std::fs::remove_dir_all(r.dir).unwrap();
}

/// The crank, coupler and rocker of a four-bar with its crank at `degrees`, its joint on the side
/// `side` of the line from the crank's pin to the rocker's.
fn four_bar([ground, crank, coupler, rocker]: [f64; 4], degrees: f64, side: f64) -> [Placement; 3] {
    let t = degrees.to_radians();
    let pin = DVec3::new(crank * t.cos(), crank * t.sin(), 0.0);
    let across = DVec3::X * ground - pin;
    let along = (coupler * coupler - rocker * rocker + across.length_squared()) / (2.0 * across.length());
    let up = (coupler * coupler - along * along).max(0.0).sqrt() * side;
    let u = across.normalize();
    let joint = pin + u * along + DVec3::new(-u.y, u.x, 0.0) * up;
    let way = |v: DVec3| v.y.atan2(v.x).to_degrees();
    [
        turned(0.0, 0.0, degrees),
        turned(pin.x, pin.y, way(joint - pin)),
        turned(ground, 0.0, way(joint - DVec3::X * ground)),
    ]
}

/// Its bars, pinned, with an Angle mate on the crank.
fn linkage(name: &str, size: [f64; 4], degrees: f64) -> Rig {
    let [ground, crank, coupler, rocker] = size;
    let [a, b, c] = four_bar(size, degrees, 1.0);
    let mut r = rig(
        name,
        &[(&[0.0, ground], Placement::IDENTITY), (&[0.0, crank], a), (&[0.0, coupler], b), (&[0.0, rocker], c)],
    );
    r.pin("A", (0, 0.0), (1, 0.0));
    r.pin("B", (1, crank), (2, 0.0));
    r.pin("C", (2, coupler), (3, rocker));
    r.pin("D", (0, ground), (3, 0.0));
    r.drive("Drive", 1, degrees);
    r
}

/// Two loops that lie flat at 180 degrees: a parallelogram, and one that is not. Played over it,
/// with a frame on it, a solve between two frames on it or neither, each goes smoothly on to its
/// other side, and a key that turns back there takes it back. The same by single edits, by an
/// undone and repeated one, and by a drag.
#[test]
fn a_loop_goes_smoothly_on_through_a_dead_centre() {
    for (name, size) in [("parallelogram", [80.0, 30.0, 80.0, 30.0]), ("deltoid", [100.0, 40.0, 90.0, 50.0])] {
        let mut r = linkage(name, size, 90.0);
        // Where it lies flat its mates hold a little off it too, and only there.
        let check = |at: &dyn Fn(usize) -> Placement, degrees: f64, what: &str| {
            let side = if degrees > 180.0 { -1.0 } else { 1.0 };
            let most = if (degrees - 180.0).abs() < 1e-6 { 1e-3 } else { 1e-6 };
            for (i, wanted) in four_bar(size, degrees, side).into_iter().enumerate() {
                let miss = at(i + 1).apply(DVec3::X * 10.0).distance(wanted.apply(DVec3::X * 10.0));
                assert!(miss < most, "{name} {what}: bar {} at {degrees} misses by {miss}", i + 1);
            }
        };
        for (seconds, end) in [(2.0, 270.0), (1.97, 270.0), (1.0 / 30.0, 270.0), (3.0, 181.0)] {
            r.doc.set_motion_keys("Drive", &[(0.0, 90.0), (seconds, end)]).unwrap();
            let frames = (seconds * 30.0 + 1e-6) as i32;
            for time in (0..=frames).map(|k| f64::from(k) / 30.0).chain([seconds * 0.513, seconds]) {
                let moment = r.doc.place_at(time).unwrap();
                let degrees = 90.0 + (end - 90.0) * (time / seconds).min(1.0);
                check(&|i| r.at(&moment, i), degrees, &format!("over {seconds} s"));
            }
        }
        // Up to it, a rest on it, and back.
        r.doc.set_motion_keys("Drive", &[(0.0, 120.0), (1.0, 180.0), (1.5, 180.0), (2.5, 120.0)]).unwrap();
        for k in (0..=75).rev() {
            let time = f64::from(k) / 30.0;
            let moment = r.doc.place_at(time).unwrap();
            let degrees = if time < 1.5 { (120.0 + 60.0 * time).min(180.0) } else { 180.0 - 60.0 * (time - 1.5) };
            check(&|i| r.at(&moment, i), degrees, "turning back");
        }

        let edit = |r: &mut Rig, degrees: f64| {
            r.doc.edit_mates(&[("Drive".into(), MateEdit::Degrees(degrees))]).unwrap();
        };
        for degrees in [168.0, 174.0, 180.0] {
            edit(&mut r, degrees);
            check(&|i| r.placed(i), degrees, "edited");
        }
        edit(&mut r, -174.0);
        check(&|i| r.placed(i), 186.0, "edited");
        assert!(r.doc.undo());
        edit(&mut r, -170.0);
        check(&|i| r.placed(i), 190.0, "edited after an undo");

        r.doc.delete_mate("Drive").unwrap();
        r.doc.begin_drag(r.ids[1].into()).unwrap();
        for degrees in [184.0, 180.0, 176.0, 160.0] {
            r.doc.preview_drag(turned(0.0, 0.0, degrees)).unwrap();
        }
        r.doc.commit_drag().unwrap();
        check(&|i| r.placed(i), 160.0, "dragged");
        std::fs::remove_dir_all(r.dir).unwrap();
    }
}

/// A crank-rocker through two turns: the rocker swings on the side it started on.
#[test]
fn a_four_bar_goes_round_twice_on_its_own_side() {
    let size = [100.0, 30.0, 90.0, 70.0];
    let posed = |degrees: f64| four_bar(size, degrees, 1.0);
    let mut r = linkage("four-bar", size, 60.0);
    r.doc.set_motion_keys("Drive", &[(0.0, 60.0), (2.0, 780.0)]).unwrap();
    for frame in 0..=60 {
        let moment = r.doc.place_at(f64::from(frame) / 30.0).unwrap();
        for (i, wanted) in posed(60.0 + 12.0 * f64::from(frame)).into_iter().enumerate() {
            near(r.at(&moment, i + 1), wanted, &format!("bar {} at frame {frame}", i + 1));
        }
    }
    // Asked past where the rocker's stop lets it go, the motion says when it stops.
    let stops = [r.plane(0, "Right plane"), r.plane(3, "Right plane"), r.plane(0, "Top plane")];
    r.doc.mate_limit_angle("Stop", &stops[0], &stops[1], &stops[2], [90.0, 125.0], false).unwrap();
    let refused = r.doc.place_at(2.0).unwrap_err();
    assert!(refused.message.starts_with("the motion stops at "), "{refused}");
    r.doc.place_at(0.0).unwrap();
    std::fs::remove_dir_all(r.dir).unwrap();
}

/// A loop whose crank cannot go round: asked for any time past the one it stops at, between two
/// frames or on one, the motion says that time and no share of a step.
#[test]
fn a_motion_that_stops_says_when() {
    // The coupler and the rocker are in line when the crank is at 82.8 degrees.
    let mut r = linkage("stops", [100.0, 60.0, 70.0, 40.0], 40.0);
    let stop = (100.0_f64.powi(2) + 60.0_f64.powi(2) - 110.0_f64.powi(2)) / (2.0 * 100.0 * 60.0);
    let stop = (stop.acos().to_degrees() - 40.0) / 100.0;
    r.doc.set_motion_keys("Drive", &[(0.0, 40.0), (1.0, 140.0)]).unwrap();
    let frame = (stop * 30.0).floor() / 30.0;
    r.doc.place_at(frame).unwrap();
    let said: Vec<String> =
        [stop + 0.004, frame + 1.0 / 30.0, 1.0].map(|t| r.doc.place_at(t).unwrap_err().message).into();
    assert!(said.iter().all(|m| *m == said[0] && !m.contains('%')), "{said:?}");
    let time: f64 = said[0].trim_start_matches("the motion stops at ").split(' ').next().unwrap().parse().unwrap();
    assert!((time - stop).abs() < 0.01, "{time} is not {stop}: {}", said[0]);
    // An edit says how far it got.
    let edit = r.doc.edit_mates(&[("Drive".into(), MateEdit::Degrees(140.0))]).unwrap_err();
    assert!(edit.message.ends_with("% of the way"), "{edit}");
    std::fs::remove_dir_all(r.dir).unwrap();
}

/// A motion somebody no longer wants ends at the next solve, and asked again it goes on to the
/// answer it would have given.
#[test]
fn a_motion_can_be_cancelled() {
    let mut r = linkage("cancel", [100.0, 30.0, 90.0, 70.0], 60.0);
    r.doc.set_motion_keys("Drive", &[(0.0, 60.0), (2.0, 780.0)]).unwrap();
    r.doc.place_at(0.2).unwrap();
    let interrupt = Interrupt::new();
    interrupt.stop();
    let refused = interrupt.run(|| r.doc.place_at(2.0)).unwrap_err();
    assert_eq!(refused.message, "the motion was cancelled");
    let found = r.doc.place_at(2.0).unwrap();
    r.reopen();
    assert_eq!(r.doc.place_at(2.0).unwrap(), found);
    std::fs::remove_dir_all(r.dir).unwrap();
}

/// Solved beside the window the motion is what `place_at` finds, also when it is stopped on the
/// way and when the mates stop it. It rests on what moves the parts: the view, the explode steps,
/// colours and what is hidden leave it solved, and a key of a mate does not.
#[test]
fn a_motion_is_solved_beside_the_window() {
    let mut r = press("beside");
    r.drive("Drive", 1, 180.0);
    let lift = r.doc.add_explode_step(vec![r.ids[2].into()], DVec3::Z, 40.0).unwrap();
    r.doc.set_motion_keys("Drive", &[(0.0, 180.0), (4.0, 540.0)]).unwrap();
    let wait = |r: &mut Rig, enough: fn(&soliddraft_assembly::MotionSolved) -> bool| {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(300);
        while !enough(&r.doc.motion_solved()) {
            assert!(std::time::Instant::now() < until, "the motion was not solved");
            r.doc.poll_motion().unwrap();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    };
    assert_eq!(r.doc.motion_solved().until, None);
    r.doc.begin_motion().unwrap();
    wait(&mut r, |now| now.until.is_some());
    r.doc.cancel_motion();
    let part = r.doc.motion_solved();
    assert!(part.until.is_some() && !part.working, "{part:?}");
    r.doc.begin_motion().unwrap();
    wait(&mut r, |now| !now.working);
    let whole = r.doc.motion_solved();
    assert!(whole.whole && whole.stops.is_none() && whole.until == Some(4.0), "{whole:?}");
    let beside = [0.0, 1.0, 1.0083, 4.0].map(|t| r.doc.place_at(t).unwrap());
    pressed(|i| r.at(&beside[2], i), 180.0 + 90.0 * 1.0083);

    let basis = r.doc.motion_basis();
    let timed = vec![(lift, Some([1.0, 1.0]))];
    r.doc.edit_timeline(&TimelineEdit { explode: timed, ..TimelineEdit::default() }).unwrap();
    let views = Some(vec![camera(0.0, 0.0), camera(4.0, 90.0)]);
    r.doc.edit_timeline(&TimelineEdit { camera: views, ..TimelineEdit::default() }).unwrap();
    r.doc.set_hidden(&[r.ids[4].into()], true).unwrap();
    assert!(r.doc.motion_solved() == whole && r.doc.moves_as(&basis));
    let lifted = r.doc.place_at(1.5).unwrap();
    assert!((r.at(&lifted, 2).translation.z - 20.0).abs() < 1e-9);
    r.doc.set_motion_keys("Drive", &[(0.0, 180.0), (3.0, 540.0)]).unwrap();
    assert!(r.doc.motion_solved().until.is_none() && !r.doc.moves_as(&basis));
    for _ in 0..4 {
        assert!(r.doc.undo());
    }
    assert_eq!([0.0, 1.0, 1.0083, 4.0].map(|t| r.doc.place_at(t).unwrap()), beside);
    std::fs::remove_dir_all(r.dir).unwrap();

    let mut r = linkage("beside-stops", [100.0, 60.0, 70.0, 40.0], 40.0);
    r.doc.set_motion_keys("Drive", &[(0.0, 40.0), (1.0, 140.0)]).unwrap();
    r.doc.begin_motion().unwrap();
    wait(&mut r, |now| !now.working);
    let stopped = r.doc.motion_solved();
    r.doc.begin_motion().unwrap();
    assert_eq!(r.doc.motion_solved(), stopped, "nothing more is tried");
    r.reopen();
    assert_eq!(stopped.stops, Some(r.doc.place_at(1.0).unwrap_err().message));
    assert_eq!((stopped.whole, stopped.until), (false, r.doc.motion_solved().until));
    std::fs::remove_dir_all(r.dir).unwrap();
}

/// Clearing the keys of a mate nothing drives changes nothing, and one the Mate Controller has
/// stays there.
#[test]
fn clearing_keys_adds_no_mate_and_takes_none_off_the_controller() {
    let mut r = linkage("clear", [100.0, 30.0, 90.0, 70.0], 60.0);
    let (truth, depth) = (r.doc.assembly().clone(), r.doc.undo_depth());
    r.doc.set_motion_keys("Drive", &[]).unwrap();
    assert_eq!((r.doc.assembly(), r.doc.undo_depth()), (&truth, depth));
    assert!(r.doc.set_motion_keys("Nothing", &[]).is_err());
    r.doc.set_controller_mates(&["Drive".into()]).unwrap();
    r.doc.save_controller_position("Home").unwrap();
    let truth = r.doc.assembly().clone();
    r.doc.set_motion_keys("Drive", &[(0.0, 60.0), (1.0, 90.0)]).unwrap();
    r.doc.set_motion_keys("Drive", &[]).unwrap();
    assert_eq!(r.doc.assembly(), &truth);
    std::fs::remove_dir_all(r.dir).unwrap();
}

/// A nut of 5 mm pitch: turned three times it climbs 15, and lifted 20 in one edit or over time
/// it turns four times.
#[test]
fn a_nut_climbs_its_screw_through_many_turns() {
    let mut r = rig("screw", &[(&[0.0], Placement::IDENTITY), (&[0.0], Placement::IDENTITY)]);
    let (bolt, nut) = (r.hole(0, 0.0), r.hole(1, 0.0));
    r.doc.mate_concentric("On", &bolt, &nut, Alignment::Aligned, false, false).unwrap();
    r.doc.mate_screw("Thread", "On", 5.0, false, false).unwrap();
    let up = |z: f64| {
        let turn = turned(0.0, 0.0, z / 5.0 * 360.0);
        Placement::new(turn.rotation, DVec3::Z * z)
    };
    r.drive("Turn", 1, 0.0);
    r.doc.set_motion_keys("Turn", &[(0.0, 0.0), (1.0, 1080.0)]).unwrap();
    for frame in 0..=30 {
        let moment = r.doc.place_at(f64::from(frame) / 30.0).unwrap();
        near(r.at(&moment, 1), up(f64::from(frame) / 2.0), &format!("the turned nut at frame {frame}"));
    }
    r.doc.delete_mate("Turn").unwrap();
    assert!(r.doc.timeline().is_empty());

    let (a, b) = (r.plane(0, "Top plane"), r.plane(1, "Top plane"));
    r.doc.mate_distance("Lift", &a, &b, "0 mm", Alignment::Aligned, false).unwrap();
    r.doc.edit_mates(&[("Lift".into(), MateEdit::Distance("20 mm".into()))]).unwrap();
    near(r.placed(1), up(20.0), "the lifted nut");
    r.doc.edit_mates(&[("Lift".into(), MateEdit::Distance("1 mm".into()))]).unwrap();
    near(r.placed(1), up(1.0), "the lowered nut");
    r.doc.set_motion_keys("Lift", &[(0.0, 1.0), (0.5, 21.0)]).unwrap();
    let moment = r.doc.place_at(0.5).unwrap();
    near(r.at(&moment, 1), up(21.0), "the nut lifted over time");

    // Dragged along the thread it turns as often as it has to.
    r.doc.delete_mate("Lift").unwrap();
    r.doc.begin_drag(r.ids[1].into()).unwrap();
    r.doc.preview_drag(Placement::new(up(1.0).rotation, DVec3::Z * 13.0)).unwrap();
    r.doc.commit_drag().unwrap();
    near(r.placed(1), up(13.0), "the dragged nut");
    std::fs::remove_dir_all(r.dir).unwrap();
}

/// A mate that is new turns a coupled part as often as an edit of one does: a Distance and a
/// Limit Distance on a nut, and an Angle on the slow one of two gears.
#[test]
fn a_new_mate_may_turn_a_coupled_part_many_times() {
    let mut r = rig("new-lift", &[(&[0.0], Placement::IDENTITY), (&[0.0], Placement::IDENTITY)]);
    let (bolt, nut) = (r.hole(0, 0.0), r.hole(1, 0.0));
    r.doc.mate_concentric("On", &bolt, &nut, Alignment::Aligned, false, false).unwrap();
    r.doc.mate_screw("Thread", "On", 5.0, false, false).unwrap();
    let up = |z: f64| Placement::new(turned(0.0, 0.0, z / 5.0 * 360.0).rotation, DVec3::Z * z);
    let (a, b) = (r.plane(0, "Top plane"), r.plane(1, "Top plane"));
    r.doc.mate_distance("Lift", &a, &b, "20 mm", Alignment::Aligned, false).unwrap();
    near(r.placed(1), up(20.0), "the nut a new mate lifts");
    r.doc.delete_mate("Lift").unwrap();
    r.doc.mate_limit_distance("Range", &a, &b, ["3 mm", "6 mm"], Alignment::Aligned, false).unwrap();
    // Anywhere inside a limit holds, so it stops a rounding past the edge.
    let on = |found: Placement, z: f64| {
        assert!((found.translation.z - z).abs() < 1e-5, "{found:?} is not at {z}");
        near(found, up(found.translation.z), "the nut on its thread");
    };
    on(r.placed(1), 6.0);
    // A limit has two values, so it is taken up like a new mate.
    let limits = [("Range".into(), MateEdit::Max("40 mm".into())), ("Range".into(), MateEdit::Min("33 mm".into()))];
    r.doc.edit_mates(&limits).unwrap();
    on(r.placed(1), 33.0);
    std::fs::remove_dir_all(r.dir).unwrap();

    let mut r = rig(
        "new-angle",
        &[(&[0.0, 60.0], Placement::IDENTITY), (&[0.0], Placement::IDENTITY), (&[0.0], turned(60.0, 0.0, 0.0))],
    );
    r.pin("Slow", (0, 0.0), (1, 0.0));
    r.pin("Fast", (0, 60.0), (2, 0.0));
    r.doc.mate_gear("Gears", ["Slow", "Fast"], [1.0, 9.0], false, false).unwrap();
    r.drive("Drive", 1, 130.0);
    near(r.placed(1), turned(0.0, 0.0, 130.0), "the slow gear");
    near(r.placed(2), turned(60.0, 0.0, -9.0 * 130.0), "the fast gear");
    std::fs::remove_dir_all(r.dir).unwrap();
}

/// A motion from here to a saved position ends where its last picture is: a nut that turned most
/// of the way round has climbed that far, and does not drop back a pitch.
#[test]
fn a_finished_motion_keeps_its_last_picture() {
    let mut r = rig("finish", &[(&[0.0], Placement::IDENTITY), (&[0.0], Placement::IDENTITY)]);
    let (bolt, nut) = (r.hole(0, 0.0), r.hole(1, 0.0));
    r.doc.mate_concentric("On", &bolt, &nut, Alignment::Aligned, false, false).unwrap();
    r.doc.mate_screw("Thread", "On", 5.0, false, false).unwrap();
    r.drive("Turn", 1, 0.0);
    r.doc.edit_mates(&[("Turn".into(), MateEdit::Degrees(-170.0))]).unwrap();
    let (before, depth) = (r.doc.assembly().clone(), r.doc.undo_depth());
    let id = r.doc.assembly().known_mates().find(|m| m.name() == "Turn").unwrap().id();
    let keys = [(0.0, -170.0), (0.5, 170.0)].map(|(time, value)| MotionKey { mate: id, time, value });
    let last = r.doc.show_motion(&keys, 0.5).unwrap();
    r.doc.finish_motion(&keys).unwrap();
    near(r.placed(1), r.at(&last, 1), "the nut that stops turning");
    assert!((r.placed(1).translation.z - 170.0 / 72.0).abs() < 1e-7, "{:?}", r.placed(1));
    assert_eq!(r.doc.undo_depth(), depth + 1);
    // It is an edit like any other: it can be edited on from there, and undone.
    r.doc.edit_mates(&[("Turn".into(), MateEdit::Degrees(-170.0))]).unwrap();
    assert!((r.placed(1).translation.z - 190.0 / 72.0).abs() < 1e-7, "{:?}", r.placed(1));
    assert!(r.doc.undo() && r.doc.undo());
    assert_eq!(r.doc.assembly(), &before);
    std::fs::remove_dir_all(r.dir).unwrap();
}

/// The press as a flexible sub-assembly, turned and set down elsewhere: driven from outside, its
/// own mates and gears move its parts and its frame stays.
#[test]
fn a_flexible_sub_assembly_moves_on_its_own_mates() {
    let mut r = press("flexible");
    r.doc.save(None).unwrap();
    let file = r.dir.join("line.dwasm");
    let mut line = AssemblyDocument::new_with("Line", options());
    line.save(Some(&file)).unwrap();
    let ground = line.insert(reference(&file, &r.dir.join("p0.dwprt")), Placement::IDENTITY).unwrap();
    let home = Placement::new(DQuat::from_rotation_z(0.7), DVec3::new(200.0, -40.0, 12.0));
    let sub = line.insert(reference(&file, &r.file), home).unwrap();
    line.finish_loading();
    line.mate_origin("Ground", ground, true, false).unwrap();
    line.set_flexible(&sub.into(), true).unwrap();
    let inside = |i: usize| OccurrencePath::from(sub).child(Step::component(r.ids[i]));
    let plane = |path: OccurrencePath, plane: &str| EndpointSelector { path, face: FaceSelector::Plane(plane.into()) };
    let (bed, crank) = (plane(inside(0), "Right plane"), plane(inside(1), "Right plane"));
    line.mate_angle("Drive", &bed, &crank, &plane(inside(0), "Top plane"), 180.0, false).unwrap();
    line.set_motion_keys("Drive", &[(0.0, 180.0), (1.0, 540.0)]).unwrap();
    let truth = line.assembly().clone();
    for frame in 0..=30 {
        let moment = line.place_at(f64::from(frame) / 30.0).unwrap();
        near(part_at(&moment, &inside(0)), home, "the bed");
        pressed(|i| home.inverse().compose(&part_at(&moment, &inside(i))), 180.0 + 12.0 * f64::from(frame));
    }
    assert_eq!(line.assembly(), &truth);

    // The whole of it lifted, and its crank taken out of it further at the same time, both the
    // way the line points, not the turned press.
    let paths: Vec<OccurrencePath> = (0..5).map(inside).chain([ground.into()]).collect();
    let before = line.place_at(0.5).unwrap();
    let lift = line.add_explode_step(vec![sub.into()], DVec3::Z, 100.0).unwrap();
    let out = line.add_explode_step(vec![inside(1)], DVec3::X, 40.0).unwrap();
    let explode = vec![(lift, Some([0.0, 1.0])), (out, Some([0.25, 0.5]))];
    line.edit_timeline(&TimelineEdit { explode, ..TimelineEdit::default() }).unwrap();
    let lifted = DVec3::Z * 50.0;
    let wanted = [lifted, lifted + DVec3::X * 20.0, lifted, lifted, lifted, DVec3::ZERO];
    all_near(&shifts(&before, &line.show_at(0.5).unwrap(), &paths), &wanted, "taken apart");
    let row = line.table().find(&inside(1)).unwrap();
    let crank = part_at(&before, &inside(1)).translation + wanted[1];
    assert!(line.table().world(row).translation.distance(crank) < 1e-9);
    std::fs::remove_dir_all(r.dir).unwrap();
}

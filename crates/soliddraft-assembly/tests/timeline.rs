//! Motion on real parts: mate values driven over time, every part following its mates, checked
//! against each mechanism's own closed form.

use std::f64::consts::PI;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use glam::{DQuat, DVec3};
use soliddraft_assembly::{
    Alignment, AssemblyDocument, ComponentId, EndpointSelector, FaceSelector, KernelSource, MateEdit, Moment,
    OccurrencePath, OpenOptions, Placement, Step,
};
use soliddraft_document::{CacheOnlyStore, DocRef, identify_file};
use soliddraft_kernel_api::{Kernel, SurfaceKind};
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
    let home = turned(-80.0, 0.0, 0.0);
    let mut r = rig(
        name,
        &[
            (&[-80.0, 0.0], Placement::IDENTITY),
            (&[0.0, CRANK], turned(0.0, 0.0, 180.0)),
            (&[0.0, ROD], turned(-CRANK, 0.0, 0.0)),
            (&[0.0], turned(ROD - CRANK, 0.0, 0.0)),
            (&[0.0], home),
        ],
    );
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

/// A crank-rocker through two turns: the rocker swings on the side it started on.
#[test]
fn a_four_bar_goes_round_twice_on_its_own_side() {
    let (ground, crank, coupler, rocker) = (100.0, 30.0, 90.0, 70.0_f64);
    let posed = |degrees: f64| {
        let t = degrees.to_radians();
        let pin = DVec3::new(crank * t.cos(), crank * t.sin(), 0.0);
        let across = DVec3::X * ground - pin;
        let along = (coupler * coupler - rocker * rocker + across.length_squared()) / (2.0 * across.length());
        let up = (coupler * coupler - along * along).sqrt();
        let u = across.normalize();
        let joint = pin + u * along + DVec3::new(-u.y, u.x, 0.0) * up;
        let way = |v: DVec3| v.y.atan2(v.x).to_degrees();
        [
            turned(0.0, 0.0, degrees),
            turned(pin.x, pin.y, way(joint - pin)),
            turned(ground, 0.0, way(joint - DVec3::X * ground)),
        ]
    };
    let [a, b, c] = posed(60.0);
    let mut r = rig(
        "four-bar",
        &[(&[0.0, ground], Placement::IDENTITY), (&[0.0, crank], a), (&[0.0, coupler], b), (&[0.0, rocker], c)],
    );
    r.pin("A", (0, 0.0), (1, 0.0));
    r.pin("B", (1, crank), (2, 0.0));
    r.pin("C", (2, coupler), (3, rocker));
    r.pin("D", (0, ground), (3, 0.0));
    r.drive("Drive", 1, 60.0);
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
    std::fs::remove_dir_all(r.dir).unwrap();
}

//! Whole journeys through an assembly, each a table of choices with its answer worked out by
//! hand: every kind of mate and what each of its settings does, what a coupled part does and
//! which way, slots, widths and paths by distance and percent, patterns, mirrors and
//! replacements, what is shown in nested assemblies, configurations, exploded views and the
//! timeline, Pack and Go, clashes standing still and moving, and the bill of materials. Undo
//! and redo follow each.
//!
//! The usual small block is 10 x 6 x 4 and stands off its own origin: x from -3 to 7, y from
//! -2 to 4 and z from 0 to 4, so a mirrored or turned part never looks like the original.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::f64::consts::FRAC_PI_2;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use glam::{DQuat, DVec3};
use soliddraft_assembly::{
    Aabb, Alignment, AssemblyDocument, BomView, CameraKey, CheckRequest, CheckScope, ComponentId, CutKind, CutProfile,
    CutScope, CutStart, Direction, DiskFiles, EndpointSelector, FaceSelector, GeneratorChoice, KernelSource, MateEdit,
    MateId, MateRefusal, MirrorAxis, MirrorChoice, MirrorPlane, NewCut, OccurrenceIndex, OccurrencePath, OpenOptions,
    PackRequest, PathOptions, PatternRule, Placement, SlotInput, Step, TimelineEdit, WidthInput, pack_and_go,
};
use soliddraft_document::manifest::{Manifest, write_package};
use soliddraft_document::{CacheOnlyStore, ContentHash, DocKind, DocRef, DocumentId, identify_file};
use soliddraft_kernel_api::{Kernel, SurfaceKind, Vec3};
use soliddraft_kernel_catallax::CatallaxKernel;
use soliddraft_model::configs::Edit;
use soliddraft_model::sketch::{P2, Sketch, solve::solve};
use soliddraft_model::{
    Command, DatumPlane, Document, EndCondition, ExtrudeFeature, ExtrudeOp, FeatureKind, ProfileSource, SketchFeature,
    SketchPlane,
};

use Alignment::{Aligned, Opposed};

const X: [f64; 3] = [1.0, 0.0, 0.0];
const NX: [f64; 3] = [-1.0, 0.0, 0.0];
const Y: [f64; 3] = [0.0, 1.0, 0.0];

fn kernel() -> Arc<dyn Kernel> {
    Arc::new(CatallaxKernel::new())
}

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("soliddraft-journeys-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn options() -> OpenOptions {
    OpenOptions {
        display: Some(Arc::new(KernelSource::new(kernel()))),
        revisions: Some(Arc::new(CacheOnlyStore::new())),
        check_freshness: true,
        ..OpenOptions::default()
    }
}

/// A part of one sketch extruded h up from its top plane.
fn prism(path: &Path, h: f64, draw: impl FnOnce(&mut Sketch)) {
    let mut doc = Document::new("Part", kernel());
    let mut sketch = Sketch::new();
    draw(&mut sketch);
    solve(&mut sketch, None, true);
    let mut add = |kind| {
        let command = Command::AddFeature { kind, name: None, position: None, via_assistant: false };
        doc.execute(command).unwrap().created.unwrap()
    };
    let plane = SketchPlane::Datum { datum: DatumPlane::Top, offset: 0.0 };
    let feature = add(FeatureKind::Sketch(SketchFeature { plane, sketch }));
    add(FeatureKind::Extrude(ExtrudeFeature {
        profile: ProfileSource::Sketch { feature },
        operation: ExtrudeOp::Boss,
        end: EndCondition::Blind { depth: h },
        reverse: false,
        options: Default::default(),
    }));
    doc.save(path).unwrap();
}

/// The usual small block.
fn small(path: &Path) {
    prism(path, 4.0, |s| drop(s.rectangle(P2::new(2.0, 1.0), 10.0, 6.0).unwrap()));
}

/// A 40 x 30 x 10 plate, centred in plan on its origin.
fn plate(path: &Path) {
    prism(path, 10.0, |s| drop(s.rectangle(P2::new(0.0, 0.0), 40.0, 30.0).unwrap()));
}

/// A plate 10 thick with a hole of 8 at the origin and one of 6 at (30, 5).
fn holed(path: &Path) {
    prism(path, 10.0, |s| {
        s.rectangle(P2::new(15.0, 0.0), 80.0, 30.0).unwrap();
        s.circle_at(P2::new(0.0, 0.0), 8.0).unwrap();
        s.circle_at(P2::new(30.0, 5.0), 6.0).unwrap();
    });
}

/// A plate 10 thick with a slot along X, 30 long and 8 wide about (3, 0): its round ends
/// stand about x = -8 and x = 14.
fn slotted(path: &Path) {
    prism(path, 10.0, |s| {
        s.rectangle(P2::new(3.0, 0.0), 60.0, 30.0).unwrap();
        s.slot(P2::new(3.0, 0.0), 30.0, 8.0).unwrap();
    });
}

/// A round bar 7 long.
fn bar(diameter: f64) -> impl Fn(&Path) {
    move |p| prism(p, 7.0, |s| drop(s.circle_at(P2::new(0.0, 0.0), diameter).unwrap()))
}

fn reference(from: &Path, to: &Path) -> DocRef {
    let i = identify_file(to).unwrap();
    let mut r = DocRef::new(i.id, i.kind, "", i.revision);
    r.set_path(from, to);
    r
}

fn at(x: f64, y: f64, z: f64) -> Placement {
    Placement::translation(DVec3::new(x, y, z))
}

/// Turned about +Z by degrees, then put at (x, y, z).
fn spun(degrees: f64, x: f64, y: f64, z: f64) -> Placement {
    Placement::new(DQuat::from_rotation_z(degrees.to_radians()), DVec3::new(x, y, z))
}

#[track_caller]
fn near(found: DVec3, wanted: [f64; 3], what: &str) {
    assert!(found.distance(DVec3::from_array(wanted)) < 1e-6, "{what}: {found}, not {wanted:?}");
}

#[track_caller]
fn number(found: f64, wanted: f64, what: &str) {
    assert!((found - wanted).abs() < 1e-6, "{what}: {found}, not {wanted}");
}

type Make<'a> = &'a dyn Fn(&Path);

struct Rig {
    dir: PathBuf,
    root: PathBuf,
    files: Vec<PathBuf>,
    doc: AssemblyDocument,
    ids: Vec<ComponentId>,
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Parts, each where it is put; the first is fixed there and the others float.
fn rig(name: &str, parts: &[(Make, Placement)]) -> Rig {
    let dir = folder(name);
    let root = dir.join("rig.dwasm");
    let mut doc = AssemblyDocument::new_with("Rig", options());
    doc.save(Some(&root)).unwrap();
    let (mut ids, mut files) = (Vec::new(), Vec::new());
    for (i, (make, placed)) in parts.iter().enumerate() {
        let file = dir.join(format!("p{i}.dwprt"));
        make(&file);
        ids.push(doc.insert(reference(&root, &file), *placed).unwrap());
        files.push(file);
    }
    doc.finish_loading();
    if let Some(first) = ids.first() {
        doc.set_fixed(&[*first], true).unwrap();
    }
    doc.save(None).unwrap();
    Rig { dir, root, files, doc, ids }
}

impl Rig {
    fn path(&self, i: usize) -> OccurrencePath {
        self.ids[i].into()
    }

    fn face(&self, i: usize, generator: GeneratorChoice, normal: Option<[f64; 3]>) -> EndpointSelector {
        let feature = "Boss-Extrude1".into();
        EndpointSelector { path: self.path(i), face: FaceSelector::Generator { feature, generator, normal } }
    }

    fn side(&self, i: usize, normal: [f64; 3]) -> EndpointSelector {
        self.face(i, GeneratorChoice::Side, Some(normal))
    }

    fn round(&self, i: usize) -> EndpointSelector {
        self.face(i, GeneratorChoice::Side, None)
    }

    fn top(&self, i: usize) -> EndpointSelector {
        self.face(i, GeneratorChoice::EndCap, None)
    }

    fn bottom(&self, i: usize) -> EndpointSelector {
        self.face(i, GeneratorChoice::StartCap, None)
    }

    fn datum(&self, i: usize, plane: &str) -> EndpointSelector {
        EndpointSelector { path: self.path(i), face: FaceSelector::Plane(plane.into()) }
    }

    /// The round face of part i nearest x along its X axis, picked as in the window.
    fn hole(&self, i: usize, x: f64) -> EndpointSelector {
        let part = Document::open(&self.files[i], kernel()).unwrap();
        let faces = part.kernel().topology(part.body().unwrap()).unwrap().faces;
        let hole = faces
            .iter()
            .filter(|f| f.surface == SurfaceKind::Cylinder)
            .min_by(|a, b| (a.centroid.x - x).abs().total_cmp(&(b.centroid.x - x).abs()))
            .unwrap();
        EndpointSelector { path: self.path(i), face: FaceSelector::Picked(part.face_ref(hole.id).unwrap()) }
    }

    /// The corner of part i at a point of its own frame.
    fn corner(&self, i: usize, x: f64, y: f64, z: f64) -> EndpointSelector {
        let part = Document::open(&self.files[i], kernel()).unwrap();
        let corners = part.kernel().topology(part.body().unwrap()).unwrap().vertices;
        let corner = corners.iter().find(|v| v.position.distance(Vec3::new(x, y, z)) < 1e-9).expect("a corner there");
        EndpointSelector { path: self.path(i), face: FaceSelector::PickedVertex(part.vertex_ref(corner.id).unwrap()) }
    }

    fn row(&self, i: usize) -> OccurrenceIndex {
        self.doc.table().find(&self.path(i)).unwrap()
    }

    /// Where part i is shown.
    fn world(&self, i: usize) -> Placement {
        self.doc.table().world(self.row(i))
    }

    fn bounds(&self, i: usize) -> Aabb {
        self.doc.table().bounds(self.row(i))
    }

    /// Which way the X axis of part i points in plan, in degrees to four places.
    fn spin(&self, i: usize) -> f64 {
        let x = self.world(i).rotate(DVec3::X);
        assert!(x.z.abs() < 1e-6, "part {i} leans: {x}");
        (x.y.atan2(x.x).to_degrees() * 1e4).round() / 1e4
    }

    fn drag(&mut self, i: usize, to: Placement) {
        self.doc.begin_drag(self.path(i)).unwrap();
        self.doc.preview_drag(to).unwrap();
        self.doc.commit_drag().unwrap();
    }

    fn edit(&mut self, mate: &str, edit: MateEdit) {
        self.doc.edit_mates(&[(mate.to_owned(), edit)]).unwrap();
    }

    /// Where every part is, as the images of its origin and axes.
    fn places(&self) -> Vec<[DVec3; 4]> {
        (0..self.ids.len())
            .map(|i| {
                let w = self.world(i);
                [w.translation, w.rotate(DVec3::X), w.rotate(DVec3::Y), w.rotate(DVec3::Z)]
            })
            .collect()
    }

    /// Does something, checks it, takes it back, does it again, checks it again and takes it
    /// back for the next case. Undo puts every part where it was.
    fn case(&mut self, what: &str, act: impl FnOnce(&mut Rig), check: impl Fn(&Rig, &str)) {
        let (before, depth) = (self.places(), self.doc.undo_depth());
        act(self);
        let steps = self.doc.undo_depth() - depth;
        assert!(steps > 0, "{what} is something to undo");
        check(self, what);
        let back = |r: &mut Rig| {
            for _ in 0..steps {
                assert!(r.doc.undo(), "{what}: undo");
            }
            // A step that changes which files are placed loads their meshes in the background.
            r.doc.finish_loading();
            for (now, was) in r.places().iter().flatten().zip(before.iter().flatten()) {
                near(*now, was.to_array(), &format!("{what}, undone"));
            }
        };
        back(self);
        for _ in 0..steps {
            assert!(self.doc.redo(), "{what}: redo");
        }
        self.doc.finish_loading();
        check(self, &format!("{what}, redone"));
        back(self);
    }
}

/// Where each drawn part of an assembly has its origin, in a fixed order.
fn drawn(doc: &AssemblyDocument) -> Vec<[f64; 3]> {
    let table = doc.table();
    let rows = (0..table.len() as u32).map(OccurrenceIndex).filter(|r| table.flags(*r).drawn_part());
    in_order(rows.map(|r| table.world(r).translation.to_array()).collect())
}

/// These paths, for a command that takes several.
fn named(paths: &[&OccurrencePath]) -> Vec<OccurrencePath> {
    paths.iter().map(|p| (*p).clone()).collect()
}

/// Points rounded to a millionth and sorted, so two lists of them compare in any order.
fn in_order(mut points: Vec<[f64; 3]>) -> Vec<[f64; 3]> {
    for v in points.iter_mut().flatten() {
        // Adding zero makes a negative zero a plain one.
        *v = (*v * 1e6).round() / 1e6 + 0.0;
    }
    points.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])).then(a[2].total_cmp(&b[2])));
    points
}

/// Something done to an assembly.
type Doing<'a> = &'a dyn Fn(&mut AssemblyDocument);

/// A mate being made.
type Mating = fn(&mut Rig) -> Result<MateId, MateRefusal>;

/// The block's underside against the plate's top at z = 10. The block stands beside the plate,
/// so the side of it that is up never matters.
#[test]
fn flat_faces_meet_at_each_distance_and_facing_and_each_edit_moves_them() {
    let mut r = rig("faces", &[(&plate, Placement::IDENTITY), (&small, at(60.0, 9.0, 30.0))]);
    // What is made, where the block starts, where its underside ends up, and which way it looks.
    let cases: [(&str, f64, Mating, f64, f64); 9] = [
        (
            "coincident, opposed",
            30.0,
            |r| r.doc.mate_coincident("M", &r.top(0), &r.bottom(1), Opposed, false),
            10.0,
            -1.0,
        ),
        (
            "coincident, aligned",
            30.0,
            |r| r.doc.mate_coincident("M", &r.top(0), &r.bottom(1), Aligned, false),
            10.0,
            1.0,
        ),
        (
            "5 out, opposed",
            30.0,
            |r| r.doc.mate_distance("M", &r.top(0), &r.bottom(1), "5 mm", Opposed, false),
            15.0,
            -1.0,
        ),
        (
            "5 out, aligned",
            30.0,
            |r| r.doc.mate_distance("M", &r.top(0), &r.bottom(1), "5 mm", Aligned, false),
            15.0,
            1.0,
        ),
        // The other way of the plate's top is down.
        (
            "3 in, opposed",
            30.0,
            |r| r.doc.mate_distance("M", &r.top(0), &r.bottom(1), "-3 mm", Opposed, false),
            7.0,
            -1.0,
        ),
        // The plate's underside looks down from z = 0, so 5 out of it is z = -5.
        ("5 under", 30.0, |r| r.doc.mate_distance("M", &r.bottom(0), &r.bottom(1), "5 mm", Aligned, false), -5.0, -1.0),
        (
            "at most 8 off",
            30.0,
            |r| r.doc.mate_limit_distance("M", &r.top(0), &r.bottom(1), ["5 mm", "8 mm"], Opposed, false),
            18.0,
            -1.0,
        ),
        (
            "at least 5 off",
            12.0,
            |r| r.doc.mate_limit_distance("M", &r.top(0), &r.bottom(1), ["5 mm", "8 mm"], Opposed, false),
            15.0,
            -1.0,
        ),
        (
            "within 5 to 8",
            16.5,
            |r| r.doc.mate_limit_distance("M", &r.top(0), &r.bottom(1), ["5 mm", "8 mm"], Opposed, false),
            16.5,
            -1.0,
        ),
    ];
    let underside = |z: f64, looks: f64| {
        move |r: &Rig, what: &str| {
            let w = r.world(1);
            number(w.apply(DVec3::new(2.0, 1.0, 0.0)).z, z, what);
            near(w.rotate(DVec3::NEG_Z), [0.0, 0.0, looks], what);
            near(r.world(0).translation, [0.0; 3], what);
        }
    };
    for (what, start, make, z, looks) in cases {
        let act = |r: &mut Rig| {
            if start != 30.0 {
                r.doc.move_to(&[(r.path(1), at(60.0, 9.0, start))]).unwrap();
            }
            make(r).unwrap();
        };
        r.case(what, act, underside(z, looks));
    }

    // Parallel only turns, and a right angle has no side.
    let act = |r: &mut Rig| {
        r.doc.mate_parallel("M", &r.top(0), &r.bottom(1), Opposed, false).unwrap();
    };
    r.case("parallel, opposed", act, |r, what| near(r.world(1).translation, [60.0, 9.0, 30.0], what));
    let act = |r: &mut Rig| {
        r.doc.mate_parallel("M", &r.top(0), &r.bottom(1), Aligned, false).unwrap();
    };
    r.case("parallel, aligned", act, |r, what| near(r.world(1).rotate(DVec3::Z), [0.0, 0.0, -1.0], what));
    let act = |r: &mut Rig| {
        r.doc.mate_perpendicular("M", &r.top(0), &r.bottom(1), false).unwrap();
    };
    r.case("perpendicular", act, |r, what| number(r.world(1).rotate(DVec3::Z).z, 0.0, what));

    // Each edit of a distance, on the one mate.
    r.doc.mate_distance("D", &r.top(0), &r.bottom(1), "5 mm", Opposed, false).unwrap();
    r.case("a longer distance", |r| r.edit("D", MateEdit::Distance("12 mm".into())), underside(22.0, -1.0));
    r.case("turned over", |r| r.edit("D", MateEdit::Alignment(Aligned)), underside(15.0, 1.0));
    // A value of the assembly drives it: 2 x 9 + 1 = 19 off the top.
    let act = |r: &mut Rig| {
        r.doc.set_value("step", "9 mm").unwrap();
        r.doc.drive_mate("D", "step * 2 + 1 mm", false).unwrap();
    };
    r.case("driven by a value", act, underside(29.0, -1.0));
    r.doc.delete_mate("D").unwrap();
    r.doc.mate_limit_distance("L", &r.top(0), &r.bottom(1), ["3 mm", "8 mm"], Opposed, false).unwrap();
    r.case("a greater least", |r| r.edit("L", MateEdit::Min("7 mm".into())), underside(17.0, -1.0));
    r.case("a smaller greatest", |r| r.edit("L", MateEdit::Max("4 mm".into())), underside(14.0, -1.0));
}

/// An angle is counted from the first face to the second about the way the reference looks.
/// Limits stop at the nearer end.
#[test]
fn angles_turn_the_way_their_reference_says_and_limits_stop_at_the_nearer_end() {
    let mut r = rig("angles", &[(&plate, Placement::IDENTITY), (&small, at(60.0, 9.0, 3.0))]);
    r.doc.mate_parallel("Flat", &r.top(0), &r.top(1), Aligned, false).unwrap();
    // Degrees, whether they are about the plate's top or its underside, and the block's turn.
    for (degrees, about_top, turn) in
        [(30.0, true, 30.0), (-45.0, true, -45.0), (120.0, true, 120.0), (30.0, false, -30.0)]
    {
        let act = |r: &mut Rig| {
            let about = if about_top { r.top(0) } else { r.bottom(0) };
            r.doc.mate_angle("A", &r.side(0, X), &r.side(1, X), &about, degrees, false).unwrap();
        };
        r.case(&format!("{degrees} about the top: {about_top}"), act, |r, what| number(r.spin(1), turn, what));
    }
    for (limits, turn) in [([20.0, 50.0], 20.0), ([-50.0, -25.0], -25.0), ([-10.0, 35.0], 0.0)] {
        let act = |r: &mut Rig| {
            r.doc.mate_limit_angle("A", &r.side(0, X), &r.side(1, X), &r.top(0), limits, false).unwrap();
        };
        r.case(&format!("limits {limits:?}"), act, |r, what| number(r.spin(1), turn, what));
    }
    let refused = r.doc.mate_limit_angle("A", &r.side(0, X), &r.side(1, X), &r.top(0), [50.0, 20.0], false);
    assert!(refused.is_err(), "the least is past the greatest");

    // The first face is the one counted from: swapped, the block turns the other way.
    let act = |r: &mut Rig| {
        r.doc.mate_angle("A", &r.side(1, X), &r.side(0, X), &r.top(0), 30.0, false).unwrap();
    };
    r.case("30 from the block's side", act, |r, what| number(r.spin(1), -30.0, what));
    r.doc.mate_angle("A", &r.side(0, X), &r.side(1, X), &r.top(0), 30.0, false).unwrap();
    r.case("an edited angle", |r| r.edit("A", MateEdit::Degrees(-75.0)), |r, what| number(r.spin(1), -75.0, what));
    r.doc.delete_mate("A").unwrap();
    r.doc.mate_limit_angle("L", &r.side(0, X), &r.side(1, X), &r.top(0), [20.0, 50.0], false).unwrap();
    let act = |r: &mut Rig| r.edit("L", MateEdit::AngleLimits([-90.0, -60.0]));
    // From 20 or wherever it stood in the old range, the nearer end is -60.
    r.case("edited limits", act, |r, what| number(r.spin(1), -60.0, what));
}

/// Round parts on an axis: which way up, held or free to spin, seated, and lying on a face.
/// An Origin and a Lock hold a whole part.
#[test]
fn round_parts_take_their_axis_facing_lock_and_seat() {
    let fat = bar(8.0);
    let mut r = rig("round", &[(&fat, Placement::IDENTITY), (&fat, at(25.0, 3.0, 20.0)), (&small, at(60.0, 9.0, 3.0))]);
    let axis = |up: f64| {
        move |r: &Rig, what: &str| {
            let w = r.world(1);
            near(w.rotate(DVec3::Z), [0.0, 0.0, up], what);
            near(DVec3::new(w.translation.x, w.translation.y, 0.0), [0.0; 3], what);
        }
    };
    for (facing, lock, up) in [(Aligned, false, 1.0), (Opposed, false, -1.0), (Aligned, true, 1.0)] {
        let what = format!("concentric {facing:?}, locked {lock}");
        let act = |r: &mut Rig| {
            r.doc.mate_concentric("C", &r.round(0), &r.round(1), facing, lock, false).unwrap();
            // The bar keeps its slide, and its spin unless that is locked; the block its six.
            assert_eq!(r.doc.solver().remaining_dof, if lock { 7 } else { 8 }, "{what}");
        };
        r.case(&what, act, axis(up));
    }
    r.doc.mate_concentric("C", &r.round(0), &r.round(1), Aligned, false, false).unwrap();
    number(r.world(1).translation.z, 20.0, "it slid only sideways");
    r.edit("C", MateEdit::LockRotation(true));
    assert_eq!(r.doc.solver().remaining_dof, 7);
    r.edit("C", MateEdit::LockRotation(false));
    assert_eq!(r.doc.solver().remaining_dof, 8);
    r.case("turned over", |r| r.edit("C", MateEdit::Alignment(Opposed)), axis(-1.0));
    r.doc.delete_mate("C").unwrap();

    // A hinge puts the second bar's underside on an end of the first: on its top at z = 7
    // standing up, or under its bottom at z = 0 hanging down.
    for (on_top, facing, seat, up) in [(true, Aligned, 7.0, 1.0), (false, Opposed, 0.0, -1.0)] {
        let act = |r: &mut Rig| {
            let end = if on_top { r.top(0) } else { r.bottom(0) };
            let (axes, planes) = ([r.round(0), r.round(1)], [end, r.bottom(1)]);
            r.doc.mate_hinge("H", axes.each_ref(), planes.each_ref(), facing, Opposed, false).unwrap();
        };
        r.case(&format!("hinged on top: {on_top}"), act, |r, what| {
            axis(up)(r, what);
            number(r.world(1).translation.z, seat, what);
        });
    }
    // The axes one way and the faces the other cannot both hold; nothing moves.
    let (before, axes, planes) = (r.places(), [r.round(0), r.round(1)], [r.top(0), r.bottom(1)]);
    assert!(r.doc.mate_hinge("H", axes.each_ref(), planes.each_ref(), Aligned, Aligned, false).is_err());
    assert_eq!(r.places(), before);

    // Two round ends centred on each other, 3 apart: 7 + 3.
    let act = |r: &mut Rig| {
        r.doc.mate_profile_center("P", &r.top(0), &r.bottom(1), Opposed, "3 mm", false, false).unwrap();
    };
    r.case("round ends centred", act, |r, what| near(r.world(1).translation, [0.0, 0.0, 10.0], what));

    // Locked together, the block goes wherever the bar goes. The bar stayed on the axis, at
    // (0, 0, 20), when the first mate was deleted; it goes 5 on, 3 back and 2 up.
    near(r.world(1).translation, [0.0, 0.0, 20.0], "before the lock");
    r.doc.mate_lock("K", r.ids[1], r.ids[2], false).unwrap();
    let act = |r: &mut Rig| r.drag(1, at(5.0, -3.0, 22.0));
    r.case("a locked pair moves", act, |r, what| {
        near(r.world(1).translation, [5.0, -3.0, 22.0], what);
        near(r.world(2).translation, [65.0, 6.0, 5.0], what);
    });

    // A bar of radius 4 lying along X on the plate's top at 10, or pressed on it from behind.
    let lying = Placement::new(DQuat::from_rotation_y(FRAC_PI_2), DVec3::new(60.0, 9.0, 30.0));
    let mut r = rig("lying", &[(&plate, at(0.0, 0.0, 0.0)), (&fat, lying)]);
    for (facing, z) in [(Opposed, 10.0 + 4.0), (Aligned, 10.0 - 4.0)] {
        let act = |r: &mut Rig| {
            r.doc.mate_tangent("T", &r.top(0), &r.round(1), facing, false).unwrap();
        };
        r.case(&format!("tangent {facing:?}"), act, |r, what| near(r.world(1).translation, [60.0, 9.0, z], what));
    }

    // An Origin with the axes undoes the turn; without them it only moves the part.
    let mut r = rig("origin", &[(&plate, at(200.0, 0.0, 0.0)), (&small, spun(90.0, 60.0, 9.0, 3.0))]);
    for (axes, turn) in [(true, 0.0), (false, 90.0)] {
        let act = |r: &mut Rig| {
            r.doc.mate_origin("O", r.ids[1], axes, false).unwrap();
        };
        r.case(&format!("origin with axes: {axes}"), act, |r, what| {
            near(r.world(1).translation, [0.0; 3], what);
            number(r.spin(1), turn, what);
        });
    }
    r.doc.mate_origin("O", r.ids[1], false, false).unwrap();
    r.case("axes asked for later", |r| r.edit("O", MateEdit::AlignAxes(true)), |r, what| number(r.spin(1), 0.0, what));
}

/// Places between two ends, by distance and by percent, from either end: a tab in a groove, a
/// pin in a slot and a corner on an outline. A mirror image stands across its plane.
#[test]
fn widths_slots_paths_and_mirror_images_count_from_the_end_they_name() {
    // The groove is the plate's sides at x = 20 and x = -20. The tab is the block, 10 wide, so
    // there are 30 of play. The first groove face is the one at x = 20.
    let mut r = rig("width", &[(&plate, Placement::IDENTITY), (&small, at(50.0, 40.0, 30.0))]);
    let width = |facing: Alignment, input: WidthInput| {
        move |r: &mut Rig| {
            let (groove, tab) = ([r.side(0, X), r.side(0, NX)], [r.side(1, X), r.side(1, NX)]);
            r.doc.mate_width("W", groove.each_ref(), tab.each_ref(), facing, &input, false).unwrap();
        }
    };
    let spans = |low: f64, high: f64| {
        move |r: &Rig, what: &str| {
            let b = r.bounds(1);
            number(b.min.x, low, what);
            number(b.max.x, high, what);
        }
    };
    let gap = |mm: f64, flipped| WidthInput::Dimension { distance: format!("{mm} mm"), flipped };
    for (input, low, high) in [
        (WidthInput::Free, 10.0, 20.0),
        (WidthInput::Centered, -5.0, 5.0),
        (gap(4.0, false), 6.0, 16.0),
        (gap(4.0, true), -16.0, -6.0),
        (WidthInput::Percent { percent: 0.0, flipped: false }, 10.0, 20.0),
        // 20% of 30 is 6 from the face it is counted from.
        (WidthInput::Percent { percent: 20.0, flipped: false }, 4.0, 14.0),
        (WidthInput::Percent { percent: 20.0, flipped: true }, -14.0, -4.0),
        (WidthInput::Percent { percent: 100.0, flipped: false }, -20.0, -10.0),
    ] {
        let what = format!("{input:?}");
        r.case(&what, width(Aligned, input), spans(low, high));
    }
    // The other way round, the tab's X looks back and the gap is still from x = 20.
    let turned = WidthInput::Percent { percent: 20.0, flipped: false };
    r.case("the tab turned about", width(Opposed, turned.clone()), |r, what| {
        spans(4.0, 14.0)(r, what);
        near(r.world(1).rotate(DVec3::X), NX, what);
    });
    width(Aligned, turned)(&mut r);
    r.case("40%", |r| r.edit("W", MateEdit::Percent(40.0)), spans(-2.0, 8.0));
    r.case("flipped", |r| r.edit("W", MateEdit::Flipped(true)), spans(-14.0, -4.0));
    r.doc.delete_mate("W").unwrap();
    let (groove, tab) = ([r.side(0, X), r.side(0, NX)], [r.side(1, X), r.side(1, NX)]);
    let over = WidthInput::Percent { percent: 101.0, flipped: false };
    let refused = r.doc.mate_width("W", groove.each_ref(), tab.each_ref(), Aligned, &over, false);
    assert!(refused.is_err(), "there is no 101%");

    // The pin runs 22 between the slot's round ends, from x = -8 to x = 14.
    let pin = bar(8.0);
    let mut r = rig("slot", &[(&slotted, Placement::IDENTITY), (&pin, at(40.0, 7.0, 30.0))]);
    let far = |mm: f64, flipped| SlotInput::Distance { distance: format!("{mm} mm"), flipped };
    let share = |percent: f64, flipped| SlotInput::Percent { percent, flipped };
    for (input, x) in [
        (SlotInput::Free, 14.0),
        (SlotInput::Center, 3.0),
        (far(5.0, false), -3.0),
        (far(5.0, true), 9.0),
        (share(0.0, false), -8.0),
        (share(30.0, false), -8.0 + 0.3 * 22.0),
        (share(30.0, true), 14.0 - 0.3 * 22.0),
    ] {
        let act = |r: &mut Rig| {
            r.doc.mate_slot("S", &r.hole(0, -11.0), &r.round(1), Aligned, &input, false, false).unwrap();
        };
        r.case(&format!("{input:?}"), act, |r, what| near(r.world(1).translation, [x, 0.0, 30.0], what));
    }
    r.doc.mate_slot("S", &r.hole(0, -11.0), &r.round(1), Aligned, &share(30.0, false), false, false).unwrap();
    // 25% of 22 is 5.5.
    r.case(
        "a new share",
        |r| r.edit("S", MateEdit::Percent(25.0)),
        |r, what| number(r.world(1).translation.x, -2.5, what),
    );
    r.case("flipped", |r| r.edit("S", MateEdit::Flipped(true)), |r, what| number(r.world(1).translation.x, 7.4, what));

    // The plate's top outline is 140 round, and starts at one of its corners. The block's
    // corner at (-3, -2, 0) runs along it.
    let mut r = rig("path", &[(&plate, Placement::IDENTITY), (&small, at(50.0, 3.0, 30.0))]);
    let found = RefCell::new(Vec::new());
    for (input, name) in [
        (share(0.0, false), "start"),
        (SlotInput::Center, "middle"),
        (share(25.0, false), "35 by percent"),
        (far(35.0, false), "35 on"),
        (far(10.0, false), "10 on"),
        (far(10.0, true), "10 back"),
        (share(75.0, true), "35 by percent from the end"),
    ] {
        let options = PathOptions { position: input, ..PathOptions::default() };
        let act = |r: &mut Rig| {
            let corner = r.corner(1, -3.0, -2.0, 0.0);
            r.doc.mate_path_with("P", &r.top(0), &corner, &options, false).unwrap();
            found.borrow_mut().push(r.world(1).apply(DVec3::new(-3.0, -2.0, 0.0)));
        };
        r.case(name, act, |r, what| {
            let p = r.world(1).apply(DVec3::new(-3.0, -2.0, 0.0));
            let on = (p.x.abs() - 20.0).abs() < 1e-6 && p.y.abs() < 15.0 + 1e-6
                || (p.y.abs() - 15.0).abs() < 1e-6 && p.x.abs() < 20.0 + 1e-6;
            assert!(on && (p.z - 10.0).abs() < 1e-6, "{what}: {p} is on the outline");
        });
    }
    let found = found.into_inner();
    let (start, on, back) = (found[0], found[4], found[5]);
    near(DVec3::new(start.x.abs(), start.y.abs(), start.z), [20.0, 15.0, 10.0], "it starts at a corner");
    // Half way round a rectangle is the corner across.
    near(found[1], [-start.x, -start.y, 10.0], "the middle");
    for i in [3, 6] {
        near(found[i], found[2].to_array(), "35 is a quarter of 140, and three quarters from the end");
    }
    // 10 along each of the two edges that meet at the start.
    number(start.distance(on), 10.0, "10 on");
    number(start.distance(back), 10.0, "10 back");
    number(on.distance(back), 200f64.sqrt(), "one on each edge");

    // The block's side at x = 45 + 7 = 52 is mirrored about the plate's side at x = 20, to
    // x = -12. The other block's low side, 3 before its origin, goes there.
    let blocks: [(Make, Placement); 3] =
        [(&plate, Placement::IDENTITY), (&small, at(45.0, 3.0, 30.0)), (&small, at(-60.0, 8.0, 50.0))];
    let mut r = rig("symmetric", &blocks);
    r.doc.set_fixed(&r.ids[1..2], true).unwrap();
    for (facing, looks) in [(Aligned, -1.0), (Opposed, 1.0)] {
        let act = |r: &mut Rig| {
            let ends = [r.side(1, X), r.side(2, NX), r.side(0, X)];
            r.doc.mate_symmetric("S", ends.each_ref(), facing, false).unwrap();
        };
        r.case(&format!("symmetric {facing:?}"), act, |r, what| {
            let w = r.world(2);
            number(w.apply(DVec3::new(-3.0, 1.0, 2.0)).x, -12.0, what);
            near(w.rotate(DVec3::NEG_X), [looks, 0.0, 0.0], what);
            near(r.world(1).translation, [45.0, 3.0, 30.0], what);
        });
    }
}

/// Two bars stand on the plate over its holes, each free to spin. A gear, a rack, a screw and a
/// linear coupler carry a move over by their ratio, the other way when reversed, from either end.
#[test]
fn coupled_parts_follow_by_their_ratio_and_the_way_they_are_told() {
    let (fat, thin) = (bar(8.0), bar(6.0));
    let parts: [(Make, Placement); 4] = [
        (&holed, Placement::IDENTITY),
        (&fat, at(0.0, 0.0, 10.0)),
        (&thin, at(30.0, 5.0, 10.0)),
        (&small, at(4.0, 40.0, 20.0)),
    ];
    let mut r = rig("coupled", &parts);
    for (name, bar, x) in [("H1", 1, 0.0), ("H2", 2, 30.0)] {
        let (axes, planes) = ([r.hole(0, x), r.round(bar)], [r.top(0), r.bottom(bar)]);
        r.doc.mate_hinge(name, axes.each_ref(), planes.each_ref(), Aligned, Opposed, false).unwrap();
    }
    number(r.spin(1), 0.0, "a hinge leaves the turn");

    // With a ratio of 2 to 1 the second turns half as far. Gears in mesh turn against each other.
    for (ratio, reverse, turned, by, other) in [
        ([2.0, 1.0], false, 1, 90.0, -45.0),
        ([2.0, 1.0], true, 1, 90.0, 45.0),
        ([1.0, 3.0], false, 1, -30.0, 90.0),
        ([2.0, 1.0], false, 2, 60.0, -120.0),
        ([2.0, 1.0], true, 2, -60.0, -120.0),
    ] {
        let act = |r: &mut Rig| {
            r.doc.mate_gear("G", ["H1", "H2"], ratio, reverse, false).unwrap();
            let p = r.world(turned).translation;
            r.drag(turned, spun(by, p.x, p.y, p.z));
        };
        r.case(&format!("gear {ratio:?}, reversed {reverse}, bar {turned} by {by}"), act, |r, what| {
            number(r.spin(turned), by, what);
            number(r.spin(3 - turned), other, what);
        });
    }
    // Edited where they stand, nothing jumps; the next turn follows the new setting.
    r.doc.mate_gear("G", ["H1", "H2"], [2.0, 1.0], false, false).unwrap();
    for (edit, other) in [(MateEdit::Reverse(true), 30.0), (MateEdit::Ratio([1.0, 2.0]), -120.0)] {
        let what = format!("{edit:?}");
        let act = |r: &mut Rig| {
            r.edit("G", edit);
            number(r.spin(2), 0.0, "an edit moves nothing");
            r.drag(1, spun(60.0, 0.0, 0.0, 10.0));
        };
        r.case(&what, act, |r, what| number(r.spin(2), other, what));
    }
    r.doc.delete_mate("G").unwrap();

    // The block is a rack along X: its travel for a turn, by the share of a turn.
    r.doc.mate_parallel("Flat", &r.top(0), &r.top(3), Aligned, false).unwrap();
    r.doc.mate_parallel("Square", &r.side(0, X), &r.side(3, X), Aligned, false).unwrap();
    for (along, travel, reverse, by, moved) in [
        (X, 40.0, false, 90.0, 10.0),
        (X, 40.0, true, 90.0, -10.0),
        (X, 12.0, false, -60.0, -2.0),
        // Its low side looks along -X, so that is on for it.
        (NX, 40.0, false, 90.0, -10.0),
    ] {
        let act = |r: &mut Rig| {
            let (rack, plate) = (r.side(3, along), r.path(0));
            r.doc.mate_rack_and_pinion("R", "H1", &rack, Some(plate), travel, reverse, false).unwrap();
            r.drag(1, spun(by, 0.0, 0.0, 10.0));
        };
        r.case(&format!("rack along {along:?}, {travel} a turn, reversed {reverse}"), act, |r, what| {
            near(r.world(3).translation, [4.0 + moved, 40.0, 20.0], what);
        });
    }
    // Pushed 5 on, a rack of 40 a turn turns its pinion an eighth.
    let act = |r: &mut Rig| {
        let (rack, plate) = (r.side(3, X), r.path(0));
        r.doc.mate_rack_and_pinion("R", "H1", &rack, Some(plate), 40.0, false, false).unwrap();
        r.drag(3, at(9.0, 40.0, 20.0));
    };
    r.case("the rack pushed", act, |r, what| number(r.spin(1), 45.0, what));

    // A screw of 8 a turn, high above its hole.
    let mut r = rig("screw", &[(&holed, Placement::IDENTITY), (&fat, at(0.0, 0.0, 40.0))]);
    r.doc.mate_concentric("C", &r.hole(0, 0.0), &r.round(1), Aligned, false, false).unwrap();
    for (pitch, reverse, by, up) in [(8.0, false, 90.0, 2.0), (8.0, true, 90.0, -2.0), (6.0, false, -120.0, -2.0)] {
        let act = |r: &mut Rig| {
            r.doc.mate_screw("S", "C", pitch, reverse, false).unwrap();
            r.drag(1, spun(by, 0.0, 0.0, 40.0));
        };
        r.case(&format!("screw of {pitch}, reversed {reverse}, by {by}"), act, |r, what| {
            number(r.spin(1), by, what);
            near(r.world(1).translation, [0.0, 0.0, 40.0 + up], what);
        });
    }
    r.doc.mate_screw("S", "C", 8.0, false, false).unwrap();
    r.case("pulled up a quarter", |r| r.drag(1, at(0.0, 0.0, 42.0)), |r, what| number(r.spin(1), 90.0, what));
    let act = |r: &mut Rig| {
        r.edit("S", MateEdit::Pitch(12.0));
        r.drag(1, spun(90.0, 0.0, 0.0, 40.0));
    };
    r.case("a new pitch", act, |r, what| number(r.world(1).translation.z, 43.0, what));

    // One block slides along X and the other along Y.
    let blocks: [(Make, Placement); 3] =
        [(&plate, Placement::IDENTITY), (&small, at(3.0, 40.0, 30.0)), (&small, at(50.0, -5.0, 2.0))];
    let mut r = rig("coupler", &blocks);
    for (ratio, reverse, moved, by, other) in [
        ([1.0, 2.0], false, 1, 5.0, 10.0),
        ([1.0, 2.0], true, 1, 5.0, -10.0),
        ([5.0, 2.0], false, 1, -5.0, -2.0),
        ([1.0, 2.0], false, 2, 5.0, 2.5),
        ([1.0, 2.0], true, 2, 5.0, -2.5),
    ] {
        let act = |r: &mut Rig| {
            r.doc.mate_linear_coupler("K", &r.side(1, X), &r.side(2, Y), [None, None], ratio, reverse, false).unwrap();
            let to = if moved == 1 { at(3.0 + by, 40.0, 30.0) } else { at(50.0, -5.0 + by, 2.0) };
            r.drag(moved, to);
        };
        let (first, second) = if moved == 1 { (by, other) } else { (other, by) };
        r.case(&format!("coupler {ratio:?}, reversed {reverse}, block {moved}"), act, |r, what| {
            near(r.world(1).translation, [3.0 + first, 40.0, 30.0], what);
            near(r.world(2).translation, [50.0, -5.0 + second, 2.0], what);
        });
    }
}

/// Copies in rows and rings with some left out, mirror images by each axis, and a part put in
/// place of another.
#[test]
fn copies_mirror_images_and_replacements_stand_where_they_belong() {
    let mut r = rig("copies", &[(&plate, at(300.0, 0.0, 0.0)), (&small, at(5.0, -3.0, 2.0))]);
    let row = |count| PatternRule::Linear { direction: [0.0, 2.0, 0.0], spacing: 12.0, count, second: None };
    let grid = PatternRule::Linear {
        direction: [0.0, 2.0, 0.0],
        spacing: 12.0,
        count: 3,
        second: Some(Direction { direction: NX, spacing: 15.0, count: 2 }),
    };
    // About a line through (5, 7) that looks up or down; the seed is 10 before it along Y.
    let ring =
        |z: f64, count| PatternRule::Circular { origin: [5.0, 7.0, 0.0], axis: [0.0, 0.0, z], angle: 90.0, count };
    // The rule, the copies left out, and where every copy but the seed is.
    type Places = [[f64; 2]];
    let cases: [(PatternRule, &[u32], &Places); 8] = [
        (row(1), &[], &[]),
        (row(3), &[], &[[5.0, 9.0], [5.0, 21.0]]),
        (row(3), &[1], &[[5.0, 21.0]]),
        (row(3), &[2], &[[5.0, 9.0]]),
        // Numbered along the first direction and then the second: 1 and 2, then 3, 4 and 5.
        (grid.clone(), &[], &[[5.0, 9.0], [5.0, 21.0], [-10.0, -3.0], [-10.0, 9.0], [-10.0, 21.0]]),
        (grid, &[2, 4], &[[5.0, 9.0], [-10.0, -3.0], [-10.0, 21.0]]),
        (ring(1.0, 4), &[2], &[[15.0, 7.0], [-5.0, 7.0]]),
        (ring(-1.0, 2), &[], &[[-5.0, 7.0]]),
    ];
    let everything = |copies: &[[f64; 2]]| {
        let mut all = vec![[300.0, 0.0, 0.0], [5.0, -3.0, 2.0]];
        all.extend(copies.iter().map(|[x, y]| [*x, *y, 2.0]));
        in_order(all)
    };
    for (rule, skipped, copies) in &cases {
        let what = format!("{rule:?} without {skipped:?}");
        let act = |r: &mut Rig| {
            r.doc.put_pattern(None, vec![r.ids[1]], rule.clone(), skipped.to_vec()).unwrap();
        };
        r.case(&what, act, |r, what| assert_eq!(drawn(&r.doc), everything(copies), "{what}"));
        assert_eq!(drawn(&r.doc), everything(&[]), "{what}, undone");
    }
    for wrong in [0, 3] {
        let refused = r.doc.put_pattern(None, vec![r.ids[1]], row(3), vec![wrong]);
        assert!(refused.is_err(), "a row of three has copies 1 and 2, and no {wrong}");
    }
    // A longer row keeps its gap, copies follow their seed, and without the pattern they go.
    let id = r.doc.put_pattern(None, vec![r.ids[1]], row(3), vec![1]).unwrap();
    let act = |r: &mut Rig| {
        r.doc.put_pattern(Some(id), vec![r.ids[1]], row(4), vec![1]).unwrap();
    };
    let longer = everything(&[[5.0, 21.0], [5.0, 33.0]]);
    r.case("a longer row", act, |r, what| assert_eq!(drawn(&r.doc), longer, "{what}"));
    let act = |r: &mut Rig| r.doc.move_to(&[(r.path(1), at(6.0, -1.0, 9.0))]).unwrap();
    let moved = in_order(vec![[300.0, 0.0, 0.0], [6.0, -1.0, 9.0], [6.0, 23.0, 9.0]]);
    r.case("the seed moved", act, |r, what| assert_eq!(drawn(&r.doc), moved, "{what}"));
    r.case(
        "no pattern",
        |r| r.doc.delete_pattern(id).unwrap(),
        |r, what| {
            assert_eq!(drawn(&r.doc), everything(&[]), "{what}");
        },
    );

    // The block fills x 22 to 32, y 2 to 8 and z 3 to 7. A block is its own mirror image
    // whichever of its axes is flipped, so the image always fills the mirrored box.
    let mut r = rig("mirror", &[(&plate, at(300.0, 0.0, 0.0)), (&small, at(25.0, 4.0, 3.0))]);
    let right_at_10 = MirrorPlane { point: DVec3::new(10.0, 50.0, -7.0), normal: DVec3::new(3.0, 0.0, 0.0) };
    let front = MirrorPlane::datum("Front plane").unwrap();
    let top = MirrorPlane::datum("Top").unwrap();
    let same = |flip| MirrorChoice::Same { flip };
    let left = r.dir.join("left.dwprt");
    let opposite = MirrorChoice::Opposite { file: Some(left.clone()) };
    let (across, along_y, under) = (
        ([-12.0, 2.0, 3.0], [-2.0, 8.0, 7.0]),
        ([22.0, -8.0, 3.0], [32.0, -2.0, 7.0]),
        ([22.0, 2.0, -7.0], [32.0, 8.0, -3.0]),
    );
    // The plane, the choice, the box, and where the copy's own X and Z look. The axis flipped is
    // mirrored twice when it is the plane's own.
    for (plane, choice, (min, max), x, z) in [
        (right_at_10, same(None), across, Some(1.0), 1.0),
        (right_at_10, same(Some(MirrorAxis::X)), across, Some(1.0), 1.0),
        (right_at_10, same(Some(MirrorAxis::Y)), across, Some(-1.0), 1.0),
        (right_at_10, same(Some(MirrorAxis::Z)), across, Some(-1.0), -1.0),
        (front, same(None), along_y, Some(1.0), 1.0),
        (front, same(Some(MirrorAxis::X)), along_y, Some(-1.0), 1.0),
        (top, same(None), under, Some(1.0), 1.0),
        (top, same(Some(MirrorAxis::Y)), under, Some(1.0), -1.0),
        (right_at_10, opposite, across, None, 1.0),
    ] {
        let what = format!("{plane:?} {choice:?}");
        let made = r.doc.mirror(&plane, &[(r.ids[1], choice.clone())], &BTreeMap::new(), &mut DiskFiles).unwrap();
        r.doc.finish_loading();
        assert_eq!(made.components.len(), 1, "{what}");
        let row = r.doc.table().find(&made.components[0].into()).unwrap();
        let (b, w) = (r.doc.table().bounds(row), r.doc.table().world(row));
        near(b.min, min, &what);
        near(b.max, max, &what);
        if let Some(x) = x {
            near(w.rotate(DVec3::X), [x, 0.0, 0.0], &what);
            near(w.rotate(DVec3::Z), [0.0, 0.0, z], &what);
            assert!(made.files.is_empty(), "{what}: the same part is no new file");
        } else {
            assert!(made.files == [left.clone()] && left.exists(), "{what}: {:?}", made.files);
        }
        assert_eq!(drawn(&r.doc).len(), 3, "{what}");
        assert!(r.doc.undo());
        assert_eq!(drawn(&r.doc), in_order(vec![[300.0, 0.0, 0.0], [25.0, 4.0, 3.0]]), "{what}, undone");
    }

    // The same block twice and another file of the same shape. A taller part goes in for one, or
    // for both of the same file.
    let mut r =
        rig("replace", &[(&plate, at(300.0, 0.0, 0.0)), (&small, at(5.0, -3.0, 2.0)), (&small, at(9.0, 40.0, 1.0))]);
    let again = r.doc.insert(reference(&r.root, &r.files[1]), at(-30.0, 2.0, 6.0)).unwrap();
    r.ids.push(again);
    let tall = r.dir.join("tall.dwprt");
    prism(&tall, 9.0, |s| drop(s.rectangle(P2::new(2.0, 1.0), 10.0, 6.0).unwrap()));
    for (every, heights) in [(false, [10.0, 9.0, 4.0, 4.0]), (true, [10.0, 9.0, 4.0, 9.0])] {
        let act = |r: &mut Rig| {
            let done = r.doc.replace(r.ids[1], reference(&r.root, &tall), every).unwrap();
            assert_eq!(done.components.len(), if every { 2 } else { 1 });
            r.doc.finish_loading();
        };
        r.case(&format!("replaced, every copy: {every}"), act, |r, what| {
            for (i, height) in heights.into_iter().enumerate() {
                number(r.bounds(i).size().z, height, what);
            }
            near(r.world(1).translation, [5.0, -3.0, 2.0], what);
            near(r.world(3).translation, [-30.0, 2.0, 6.0], what);
        });
        number(r.bounds(1).size().z, 4.0, "the old part is back");
    }
}

/// One sub-assembly of parts p and q placed twice, the first turned a quarter, and a part c
/// beside them. Hiding, isolating, suppressing and exploding reach just what they name.
#[test]
fn nested_parts_are_hidden_isolated_suppressed_and_pulled_apart_one_by_one() {
    let mut r = rig("nested", &[(&small, at(-30.0, 0.0, 0.0))]);
    let sub_file = r.dir.join("sub.dwasm");
    let mut sub = AssemblyDocument::new_with("Sub", options());
    sub.save(Some(&sub_file)).unwrap();
    let p = sub.insert(reference(&sub_file, &r.files[0]), Placement::IDENTITY).unwrap();
    let q = sub.insert(reference(&sub_file, &r.files[0]), at(0.0, 20.0, 0.0)).unwrap();
    sub.finish_loading();
    sub.save(None).unwrap();
    let first = r.doc.insert(reference(&r.root, &sub_file), spun(90.0, 100.0, 0.0, 5.0)).unwrap();
    let second = r.doc.insert(reference(&r.root, &sub_file), at(0.0, -100.0, 0.0)).unwrap();
    r.doc.finish_loading();
    r.ids.extend([first, second]);

    let c = r.path(0);
    let inside = |holder: ComponentId, part| OccurrencePath::from(holder).child(Step::component(part));
    let (p1, q1, p2, q2) = (inside(first, p), inside(first, q), inside(second, p), inside(second, q));
    // A quarter turn puts q, 20 along Y, 20 back along X.
    let where_is: [(&OccurrencePath, [f64; 3]); 5] = [
        (&c, [-30.0, 0.0, 0.0]),
        (&p1, [100.0, 0.0, 5.0]),
        (&q1, [80.0, 0.0, 5.0]),
        (&p2, [0.0, -100.0, 0.0]),
        (&q2, [0.0, -80.0, 0.0]),
    ];
    let only = |shown: &[&OccurrencePath]| {
        in_order(where_is.iter().filter(|(path, _)| shown.contains(path)).map(|(_, at)| *at).collect())
    };
    let everything = only(&[&c, &p1, &q1, &p2, &q2]);
    assert_eq!(drawn(&r.doc), everything);

    let (s1, s2) = (OccurrencePath::from(first), OccurrencePath::from(second));
    let cases: [(&str, Doing, Vec<[f64; 3]>); 11] = [
        ("hide p in the first", &|d| d.set_hidden(&named(&[&p1]), true).unwrap(), only(&[&c, &q1, &p2, &q2])),
        ("hide the second", &|d| d.set_hidden(&named(&[&s2]), true).unwrap(), only(&[&c, &p1, &q1])),
        ("hide two", &|d| d.set_hidden(&named(&[&c, &q2]), true).unwrap(), only(&[&p1, &q1, &p2])),
        (
            "show what holds a hidden part",
            &|d| {
                d.set_hidden(&named(&[&p1, &s1]), true).unwrap();
                d.set_hidden(&named(&[&s1]), false).unwrap();
            },
            only(&[&c, &q1, &p2, &q2]),
        ),
        ("isolate q in the first", &|d| d.isolate(&named(&[&q1])).unwrap(), only(&[&q1])),
        ("isolate two", &|d| d.isolate(&named(&[&c, &p2])).unwrap(), only(&[&c, &p2])),
        ("isolate the second", &|d| d.isolate(&named(&[&s2])).unwrap(), only(&[&p2, &q2])),
        (
            "isolate, then show one more",
            &|d| {
                d.isolate(&named(&[&c])).unwrap();
                d.set_hidden(&named(&[&s1]), false).unwrap();
            },
            only(&[&c, &p1, &q1]),
        ),
        ("suppress q in the second", &|d| d.set_suppressed(&named(&[&q2]), true).unwrap(), only(&[&c, &p1, &q1, &p2])),
        ("suppress the first", &|d| d.set_suppressed(&named(&[&s1]), true).unwrap(), only(&[&c, &p2, &q2])),
        (
            "unsuppress what holds a suppressed part",
            &|d| {
                d.set_suppressed(&named(&[&q1]), true).unwrap();
                d.set_suppressed(&named(&[&s1]), true).unwrap();
                d.set_suppressed(&named(&[&s1]), false).unwrap();
            },
            only(&[&c, &p1, &p2, &q2]),
        ),
    ];
    for (what, act, shown) in &cases {
        r.case(what, |r| act(&mut r.doc), |r, what| assert_eq!(&drawn(&r.doc), shown, "{what}"));
        assert_eq!(drawn(&r.doc), everything, "{what}, undone");
        assert!(r.doc.hidden().is_empty(), "{what}, undone");
    }
    r.doc.set_hidden(&named(&[&q1, &c]), true).unwrap();
    let mut hidden: Vec<String> = r.doc.hidden().iter().map(ToString::to_string).collect();
    hidden.sort();
    let mut wanted = vec![q1.to_string(), c.to_string()];
    wanted.sort();
    assert_eq!(hidden, wanted, "what is hidden is listed once each");
    assert!(r.doc.undo());

    // Fixed and floating again, and nobody else with it.
    let fixed = |r: &Rig| r.ids.iter().map(|c| r.doc.is_fixed(&(*c).into())).collect::<Vec<_>>();
    assert_eq!(fixed(&r), [true, false, false]);
    r.doc.set_fixed(&[second], true).unwrap();
    r.doc.set_fixed(&[r.ids[0]], false).unwrap();
    assert_eq!(fixed(&r), [false, false, true]);
    assert!(r.doc.is_grounded(&p2) && !r.doc.is_grounded(&p1), "a part is held by what holds it");
    assert!(r.doc.undo() && r.doc.undo());
    assert_eq!(fixed(&r), [true, false, false]);

    // Steps go along the whole assembly's axes, inside a turned sub-assembly too, and add up:
    // p goes 12 along X, and with the rest of the first 5 down.
    r.doc.add_explode_step(vec![p1.clone()], DVec3::new(4.0, 0.0, 0.0), 12.0).unwrap();
    r.doc.add_explode_step(vec![s1], DVec3::Z, -5.0).unwrap();
    r.doc.add_explode_step(vec![q2.clone(), c.clone()], DVec3::NEG_Y, 7.0).unwrap();
    r.doc.set_exploded(true).unwrap();
    let apart = vec![[-30.0, -7.0, 0.0], [112.0, 0.0, 0.0], [80.0, 0.0, 0.0], [0.0, -100.0, 0.0], [0.0, -87.0, 0.0]];
    assert_eq!(drawn(&r.doc), in_order(apart));
    r.doc.set_exploded(false).unwrap();
    assert_eq!(drawn(&r.doc), everything, "together again");
}

/// Two configurations of a plate with a block on it a driven gap up, a loose block and one more.
/// Each keeps its gap, its places, what is suppressed or hidden, and its own cut.
#[test]
fn each_configuration_keeps_its_own_gap_places_parts_and_cuts() {
    let parts: [(Make, Placement); 4] = [
        (&plate, Placement::IDENTITY),
        (&small, at(3.0, 2.0, 30.0)),
        (&small, at(60.0, 9.0, 3.0)),
        (&small, at(-60.0, 9.0, 3.0)),
    ];
    let mut r = rig("configurations", &parts);
    r.doc.mate_distance("Z", &r.top(0), &r.bottom(1), "5 mm", Opposed, false).unwrap();
    r.doc.set_value("gap", "6 mm").unwrap();
    r.doc.drive_mate("Z", "gap", false).unwrap();
    let cut = |r: &Rig, x: f64, y: f64, width: f64, height: f64, depth: Option<f64>| {
        let (normal, x_dir) = ([0.0, 0.0, 1.0], X);
        let start = CutStart { path: r.path(0), point: [x, y, 10.0], normal, x_dir, face: None };
        let kind = CutKind::Cut { profile: CutProfile::Rectangle { width, height }, depth };
        NewCut { name: None, start, kind, parts: vec![r.path(0)] }
    };

    let far = r.doc.add_configuration("Far").unwrap();
    let near_by = r.doc.configuration_id("Default").unwrap();
    r.doc.activate_configuration(far).unwrap();
    r.doc.set_value("gap", "25 mm").unwrap();
    r.doc.move_to(&[(r.path(2), at(70.0, -8.0, 4.0))]).unwrap();
    r.doc.set_suppressed(&[r.path(3)], true).unwrap();
    // 10 x 8, 4 deep, here only; and 4 x 5 right through everywhere.
    r.doc.add_cut(cut(&r, 5.0, 3.0, 10.0, 8.0, Some(4.0)), CutScope::ThisConfiguration).unwrap();
    r.doc.add_cut(cut(&r, -10.0, -5.0, 4.0, 5.0, None), CutScope::AllConfigurations).unwrap();

    let volume = |doc: &mut AssemblyDocument| {
        let source = KernelSource::new(kernel());
        let report = doc.mass_report(&source, &|k, b| k.mass_properties(b).map_err(|e| e.to_string()));
        report.volume_mm3.without_mark()
    };
    // The plate is 40 x 30 x 10 less 4 x 5 x 10 = 11800, and a block is 240.
    let state = |doc: &mut AssemblyDocument, ids: &[ComponentId], is_far: bool, what: &str| {
        let world = |i: usize| doc.table().world(doc.table().find(&ids[i].into()).unwrap()).translation;
        let (gap, loose, parts, removed) =
            if is_far { (25.0, [70.0, -8.0, 4.0], 3, 10.0 * 8.0 * 4.0) } else { (6.0, [60.0, 9.0, 3.0], 4, 0.0) };
        near(world(1), [3.0, 2.0, 10.0 + gap], what);
        near(world(2), loose, what);
        assert_eq!(drawn(doc).len(), parts, "{what}");
        let wanted = 11800.0 - removed + (parts - 1) as f64 * 240.0;
        let found = volume(doc);
        assert!((found - wanted).abs() < 0.5, "{what}: {found}, not {wanted}");
        assert_eq!(doc.assembly().active_configuration().unwrap().name, if is_far { "Far" } else { "Default" });
    };
    let ids = r.ids.clone();
    state(&mut r.doc, &ids, true, "as made");
    r.doc.activate_configuration(near_by).unwrap();
    state(&mut r.doc, &ids, false, "back");
    assert!(r.doc.undo());
    state(&mut r.doc, &ids, true, "undone");
    assert!(r.doc.redo());
    state(&mut r.doc, &ids, false, "redone");

    // Hidden in one is shown in the other.
    r.doc.set_hidden(&[r.path(2)], true).unwrap();
    r.doc.activate_configuration(far).unwrap();
    state(&mut r.doc, &ids, true, "what the other hides is shown");
    r.doc.activate_configuration(near_by).unwrap();
    assert_eq!(drawn(&r.doc).len(), 3, "and still hidden there");
    r.doc.set_hidden(&[r.path(2)], false).unwrap();

    r.doc.save(None).unwrap();
    let mut back = AssemblyDocument::open(&r.root, options()).unwrap();
    back.finish_loading();
    state(&mut back, &ids, false, "opened");
    back.activate_configuration(far).unwrap();
    back.finish_loading();
    state(&mut back, &ids, true, "opened and switched");
}

/// A timeline with a slide, two explode steps that overlap in time and a third that is on no
/// timeline, and a camera that goes a quarter round.
#[test]
fn the_timeline_plays_each_step_and_mate_at_its_time() {
    let parts: [(Make, Placement); 4] = [
        (&plate, Placement::IDENTITY),
        (&small, at(60.0, 0.0, 0.0)),
        (&small, at(0.0, 60.0, 0.0)),
        (&small, at(0.0, -60.0, 14.0)),
    ];
    let mut r = rig("timeline", &parts);
    r.doc.mate_distance("Lift", &r.top(0), &r.bottom(3), "4 mm", Opposed, false).unwrap();
    let out = r.doc.add_explode_step(vec![r.path(1)], DVec3::new(2.0, 0.0, 0.0), 30.0).unwrap();
    let down = r.doc.add_explode_step(vec![r.path(1), r.path(2)], DVec3::NEG_Y, 10.0).unwrap();
    r.doc.add_explode_step(vec![r.path(2)], DVec3::Z, 99.0).unwrap();
    let look =
        |time: f64, yaw: f64, distance: f64| CameraKey { time, target: [1.0, 2.0, 3.0], distance, yaw, pitch: 0.0 };
    let edit = TimelineEdit {
        motion: vec![("Lift".into(), vec![(4.0, 25.0), (0.0, 5.0)])],
        explode: vec![(down, Some([2.0, 4.0])), (out, Some([1.0, 2.0]))],
        camera: Some(vec![look(0.0, 0.0, 100.0), look(4.0, 90.0, 200.0)]),
    };
    r.doc.edit_timeline(&edit).unwrap();
    number(r.doc.timeline().length(), 6.0, "the later step is over at 2 + 4");

    // At a time: how far the first block is out, how far both are down, the lift, and the
    // camera's turn. The slide rises 5 a second from 5 to 25 at 4 seconds.
    for (time, out, down, lift, yaw) in [
        (0.0, 0.0, 0.0, 5.0, 0.0),
        (1.0, 0.0, 0.0, 10.0, 22.5),
        (1.5, 7.5, 0.0, 12.5, 33.75),
        (3.0, 30.0, 2.5, 20.0, 67.5),
        (5.0, 30.0, 7.5, 25.0, 90.0),
        (6.0, 30.0, 10.0, 25.0, 90.0),
        (60.0, 30.0, 10.0, 25.0, 90.0),
    ] {
        let what = format!("at {time} s");
        let moment = r.doc.show_at(time).unwrap();
        for (i, wanted) in [
            (0, [0.0, 0.0, 0.0]),
            (1, [60.0 + out, -down, 0.0]),
            (2, [0.0, 60.0 - down, 0.0]),
            (3, [0.0, -60.0, 10.0 + lift]),
        ] {
            near(r.world(i).translation, wanted, &what);
            let told: Vec<_> = moment.parts.iter().filter(|(p, _)| *p == r.path(i)).collect();
            assert_eq!(told.len(), 1, "{what}: each part once");
            near(told[0].1.translation, wanted, &what);
        }
        let camera = moment.camera.unwrap();
        number(camera.yaw, yaw, &what);
        number(camera.distance, 100.0 + 100.0 * yaw / 90.0, &what);
    }
    // At the end the viewer stands 200 along Y from what it looks at.
    near(r.doc.place_at(6.0).unwrap().camera.unwrap().eye(), [1.0, 202.0, 3.0], "the viewer");
    r.doc.end_pose();
    near(r.world(3).translation, [0.0, -60.0, 14.0], "playing leaves the mate at 4");

    // Taking one step off leaves the rest: the slide's last key is then the end.
    r.doc.edit_timeline(&TimelineEdit { explode: vec![(down, None)], ..TimelineEdit::default() }).unwrap();
    number(r.doc.timeline().length(), 4.0, "without the later step");
    let ends = r.doc.place_at(4.0).unwrap().parts;
    let first = ends.iter().find(|(p, _)| *p == r.path(1)).unwrap().1.translation;
    near(first, [90.0, 0.0, 0.0], "only the first step");
    assert!(r.doc.undo());
    number(r.doc.timeline().length(), 6.0, "undone");
    assert!(r.doc.undo());
    assert!(r.doc.timeline().is_empty(), "the whole timeline was one edit");
    assert!(r.doc.redo());
    number(r.doc.timeline().length(), 6.0, "redone");

    // What can be driven, with its value and unit, and driven from a list.
    r.doc.mate_parallel("Flat", &r.top(0), &r.top(1), Aligned, false).unwrap();
    r.doc.mate_angle("Turn", &r.side(0, X), &r.side(1, X), &r.top(0), 30.0, false).unwrap();
    let (groove, tab) = ([r.side(0, X), r.side(0, NX)], [r.side(3, X), r.side(3, NX)]);
    let share = WidthInput::Percent { percent: 20.0, flipped: false };
    r.doc.mate_width("Across", groove.each_ref(), tab.each_ref(), Aligned, &share, false).unwrap();
    let listed: Vec<(String, f64, &str)> =
        r.doc.drivable_mates().into_iter().map(|m| (m.name, m.value, m.unit)).collect();
    let wanted = [("Lift", 4.0, " mm"), ("Turn", 30.0, "°"), ("Across", 20.0, "%")];
    assert_eq!(listed, wanted.map(|(name, value, unit)| (name.to_owned(), value, unit)));
    r.doc.set_controller_mates(&["Across".into(), "Turn".into(), "Lift".into()]).unwrap();
    let act = |r: &mut Rig| r.doc.apply_controller_values(&[100.0, -60.0, 9.0]).unwrap();
    r.case("three values", act, |r, what| {
        // Against the second groove face, at x = -20.
        number(r.bounds(3).min.x, -20.0, what);
        number(r.world(3).translation.z, 19.0, what);
        number(r.spin(1), -60.0, what);
    });
    assert!(r.doc.apply_controller_values(&[100.0, -60.0]).is_err(), "one value for each");
}

/// Every file under a folder, by its path from there.
fn files_in(dir: &Path, below: &Path, found: &mut Vec<String>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files_in(&path, below, found);
        } else {
            found.push(path.strip_prefix(below).unwrap().to_string_lossy().replace('\\', "/"));
        }
    }
    found.sort();
}

/// An assembly with a part placed twice, a sub-assembly with that part and one of its own, and a
/// drawing of the assembly, packed under each kind of name.
#[test]
fn pack_and_go_names_every_file_once_and_the_copies_point_at_each_other() {
    let dir = folder("pack");
    let from = dir.join("from");
    for below in ["parts", "sub"] {
        std::fs::create_dir_all(from.join(below)).unwrap();
    }
    let (root, sub_file) = (from.join("rig.dwasm"), from.join("sub/sub.dwasm"));
    let (a, b) = (from.join("parts/a.dwprt"), from.join("sub/b.dwprt"));
    small(&a);
    plate(&b);
    let mut sub = AssemblyDocument::new_with("Sub", options());
    sub.save(Some(&sub_file)).unwrap();
    sub.insert(reference(&sub_file, &b), at(0.0, 0.0, 1.0)).unwrap();
    sub.insert(reference(&sub_file, &a), at(0.0, 0.0, 20.0)).unwrap();
    sub.finish_loading();
    sub.save(None).unwrap();
    let mut doc = AssemblyDocument::new_with("Rig", options());
    doc.save(Some(&root)).unwrap();
    doc.insert(reference(&root, &a), at(50.0, 2.0, 3.0)).unwrap();
    doc.insert(reference(&root, &a), at(-50.0, 7.0, 4.0)).unwrap();
    doc.insert(reference(&root, &sub_file), at(0.0, 80.0, 0.0)).unwrap();
    doc.finish_loading();
    doc.save(None).unwrap();
    let places = in_order(vec![[50.0, 2.0, 3.0], [-50.0, 7.0, 4.0], [0.0, 80.0, 1.0], [0.0, 80.0, 20.0]]);
    assert_eq!(drawn(&doc), places);
    let drawing = from.join("sheet.dwdrw");
    let mut manifest = Manifest::new(DocumentId::new(), DocKind::Drawing, ContentHash::of_bytes(b"sheet"));
    manifest.references.push(reference(&drawing, &root));
    std::fs::write(&drawing, write_package(&manifest, &[]).unwrap()).unwrap();

    // Prefix, suffix, all in one folder, with drawings, and the files that makes.
    let cases: [(&str, &str, bool, bool, [&str; 5]); 5] = [
        ("", "", false, true, ["rig.dwasm", "sheet.dwdrw", "parts/a.dwprt", "sub/b.dwprt", "sub/sub.dwasm"]),
        (
            "P-",
            "",
            false,
            true,
            ["P-rig.dwasm", "P-sheet.dwdrw", "parts/P-a.dwprt", "sub/P-b.dwprt", "sub/P-sub.dwasm"],
        ),
        ("", "-v2", true, true, ["rig-v2.dwasm", "sheet-v2.dwdrw", "a-v2.dwprt", "b-v2.dwprt", "sub-v2.dwasm"]),
        (
            "P-",
            "-v2",
            false,
            true,
            ["P-rig-v2.dwasm", "P-sheet-v2.dwdrw", "parts/P-a-v2.dwprt", "sub/P-b-v2.dwprt", "sub/P-sub-v2.dwasm"],
        ),
        ("P-", "", true, false, ["P-rig.dwasm", "", "P-a.dwprt", "P-b.dwprt", "P-sub.dwasm"]),
    ];
    for (i, (prefix, suffix, flatten, drawings, names)) in cases.into_iter().enumerate() {
        let into = dir.join(format!("into{i}"));
        let request = PackRequest {
            root: root.clone(),
            into: into.clone(),
            prefix: prefix.into(),
            suffix: suffix.into(),
            flatten,
            search: Vec::new(),
        };
        let pointed = RefCell::new(Vec::new());
        let repoint = |bytes: &[u8], model: &DocRef| -> Result<Vec<u8>, String> {
            pointed.borrow_mut().push(model.path.clone());
            Ok(bytes.to_vec())
        };
        let report = if drawings { pack_and_go(&request, Some(&repoint)) } else { pack_and_go(&request, None) };
        let report = report.unwrap();
        let mut wanted: Vec<String> = names.iter().filter(|n| !n.is_empty()).map(|n| (*n).to_owned()).collect();
        wanted.sort();
        let mut written = Vec::new();
        files_in(&into, &into, &mut written);
        assert_eq!(written, wanted, "case {i}");
        let mut told: Vec<PathBuf> = report.files.iter().map(|f| f.to.clone()).collect();
        told.sort();
        let mut each: Vec<PathBuf> = wanted.iter().map(|n| into.join(n)).collect();
        each.sort();
        assert_eq!(told, each, "case {i}: each file is told of once");
        assert_eq!(report.root, into.join(names[0]), "case {i}");
        // The drawing stands beside the assembly, so its model's path is the new name alone.
        assert_eq!(pointed.into_inner(), if drawings { vec![names[0].to_owned()] } else { Vec::new() }, "case {i}");

        let mut packed = AssemblyDocument::open(&report.root, options()).unwrap();
        packed.finish_loading();
        assert_eq!(drawn(&packed), places, "case {i}: everything is where it was");
        let sources: Vec<&str> = packed.assembly().sources.iter().map(|s| s.document.path.as_str()).collect();
        assert_eq!(sources, [names[2], names[4]], "case {i}: the copy names the copies");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// Blocks 10 wide side by side along X: apart, touching and into each other, on either side,
/// against a clearance, and with parts left out. Then a slide past two stops.
#[test]
fn clashes_and_clearances_are_told_for_the_parts_asked_and_the_times_they_meet() {
    let mut r = rig("checks", &[(&small, at(0.0, 0.0, 0.0)), (&small, at(13.0, 0.0, 0.0))]);
    let check = |r: &mut Rig, clearance| {
        r.doc.check_interference(&CheckRequest { clearance, ..CheckRequest::default() }).unwrap()
    };
    // The second block's place, and the pairs that are clear, touch and clash.
    for (x, counts) in [(13.0, [1, 0, 0]), (-13.0, [1, 0, 0]), (10.0, [0, 1, 0]), (9.0, [0, 0, 1]), (-9.0, [0, 0, 1])] {
        if x != 13.0 {
            r.doc.move_to(&[(r.path(1), at(x, 0.0, 0.0))]).unwrap();
        }
        let report = check(&mut r, None);
        assert!(report.complete && report.skipped.is_empty());
        assert_eq!([report.clear, report.touching, report.interferes], counts, "at {x}");
        if counts[2] == 1 {
            // 10 wide and 9 apart: 1 into each other.
            let depth = report.results[0].depth_mm.unwrap();
            assert!(depth.lo <= 1.0 + 1e-6 && depth.hi.unwrap() >= 1.0 - 1e-6, "at {x}: {depth:?}");
        }
    }
    r.doc.move_to(&[(r.path(1), at(13.0, 0.0, 0.0))]).unwrap();
    for (clearance, met, below) in [(2.0, 1, 0), (4.0, 0, 1)] {
        let report = check(&mut r, Some(clearance));
        assert_eq!((report.met, report.below), (Some(met), Some(below)), "3 apart against {clearance}");
    }

    // A third block into both: it is in the check only when it is there to see, or asked for.
    let third = r.doc.insert(reference(&r.root, &r.files[0]), at(6.0, 1.0, 1.0)).unwrap();
    r.ids.push(third);
    r.doc.finish_loading();
    assert_eq!(check(&mut r, None).interferes, 2);
    for (named, clashes) in [([0, 1], 0), ([0, 2], 1), ([1, 2], 1)] {
        let scope = CheckScope::Occurrences(named.map(|i| r.path(i)).to_vec());
        let report = r.doc.check_interference(&CheckRequest { scope, ..CheckRequest::default() }).unwrap();
        assert_eq!((report.pairs, report.interferes), (1, clashes), "{named:?}");
    }
    r.doc.set_hidden(&[r.path(2)], true).unwrap();
    assert_eq!(check(&mut r, None).interferes, 0, "hidden parts are left out");
    let all = CheckRequest { include_hidden: true, ..CheckRequest::default() };
    assert_eq!(r.doc.check_interference(&all).unwrap().interferes, 2, "unless asked for");
    r.doc.set_suppressed(&[r.path(2)], true).unwrap();
    assert_eq!(r.doc.check_interference(&all).unwrap().interferes, 0, "suppressed parts never count");

    // The slider goes from x = 12 to x = 62 at 10 a second. Blocks clash while they are under 10
    // apart: with the stop at 40 from 30 to 50, with the one at 70 from 60 on.
    let parts: [(Make, Placement); 4] = [
        (&small, Placement::IDENTITY),
        (&small, at(12.0, 0.0, 0.0)),
        (&small, at(70.0, 1.0, 0.0)),
        (&small, at(40.0, 0.0, 1.0)),
    ];
    let mut r = rig("slider", &parts);
    r.doc.set_fixed(&r.ids[2..], true).unwrap();
    for (name, plane) in [("Y", "Front plane"), ("Z", "Top plane")] {
        r.doc.mate_coincident(name, &r.datum(0, plane), &r.datum(1, plane), Aligned, false).unwrap();
    }
    let (from, to) = (r.datum(0, "Right plane"), r.datum(1, "Right plane"));
    r.doc.mate_distance("Slide", &from, &to, "12 mm", Aligned, false).unwrap();
    r.doc.set_motion_keys("Slide", &[(0.0, 12.0), (5.0, 62.0)]).unwrap();
    let expect = |r: &mut Rig, wanted: &[(usize, f64, f64)]| {
        let found = r.doc.motion_clashes().unwrap();
        assert!(found.stops.is_none(), "{:?}", found.stops);
        assert_eq!(found.clashes.len(), wanted.len(), "{:?}", found.clashes);
        for (clash, (stop, first, last)) in found.clashes.iter().zip(wanted) {
            assert_eq!((&clash.a, &clash.b), (&r.path(1), &r.path(*stop)), "the slider and the stop");
            assert!((clash.first - first).abs() < 1e-3 && (clash.last - last).abs() < 1e-3, "{clash:?}");
        }
        near(r.world(1).translation, [12.0, 0.0, 0.0], "looking for clashes moves nothing");
    };
    expect(&mut r, &[(3, 1.8, 3.8), (2, 4.8, 5.0)]);
    r.doc.set_suppressed(&[r.path(3)], true).unwrap();
    expect(&mut r, &[(2, 4.8, 5.0)]);
    assert!(r.doc.undo());
    // The same way in twice the time.
    r.doc.set_motion_keys("Slide", &[(0.0, 12.0), (10.0, 62.0)]).unwrap();
    expect(&mut r, &[(3, 3.6, 7.6), (2, 9.6, 10.0)]);
}

/// A saved part's configurations and part numbers: each configuration with its own number, or
/// none to take Default's. The file is saved showing the one named last.
fn numbered(path: &Path, default: &str, others: &[(&str, &str)], shown: &str) {
    small(path);
    let mut doc = Document::open(path, kernel()).unwrap();
    let number = |doc: &mut Document, configuration: &str, text: &str| {
        let (configuration, text) = (configuration.to_owned(), text.to_owned());
        let edit = Edit::Property { configuration, name: "Part number".into(), text };
        doc.execute(Command::EditParameters { edit }).unwrap();
    };
    number(&mut doc, "Default", default);
    for (name, text) in others {
        doc.execute(Command::AddConfiguration { name: (*name).to_owned() }).unwrap();
        if !text.is_empty() {
            number(&mut doc, name, text);
        }
    }
    doc.execute(Command::ActivateConfiguration { name: shown.to_owned() }).unwrap();
    doc.save(path).unwrap();
}

/// Each row of a bill: its item, name, part number and quantity, and how many places it stands
/// for when copies of what holds it make that more.
fn bill(doc: &mut AssemblyDocument, view: BomView) -> Vec<String> {
    let bom = doc.bom(view);
    assert_eq!((bom.view, bom.notes.len()), (view, 0), "{:?}", bom.notes);
    let mut rows = Vec::new();
    for (i, l) in bom.lines.iter().enumerate() {
        assert_eq!(l.row as usize, i + 1, "rows count on from 1");
        assert_eq!(l.level as usize, l.item.matches('.').count(), "{l:?}");
        assert_eq!(l.assembly, l.name.starts_with("sub"), "{l:?}");
        let file = format!("{}.{}", l.name.split(' ').next().unwrap(), if l.assembly { "dwasm" } else { "dwprt" });
        assert_eq!(l.file, file);
        let mut places: Vec<String> = l.occurrences.iter().map(ToString::to_string).collect();
        places.sort();
        places.dedup();
        assert_eq!(places.len(), l.occurrences.len(), "{l:?}: each place once");
        let all = if places.len() == l.quantity as usize { String::new() } else { format!(" of {}", places.len()) };
        rows.push(format!("{} {}, {}, {}{all}", l.item, l.name, l.part_number, l.quantity));
    }
    rows
}

/// A bolt, a nut and a pin placed loose and in a sub-assembly, in several configurations each
/// with its own part number. Every view counts them by hand.
#[test]
fn the_bill_counts_each_configuration_under_its_own_number_in_every_view() {
    for (view, name, label) in [
        (BomView::Parts, "parts", "Parts only"),
        (BomView::Top, "top", "Top level"),
        (BomView::All, "all", "All levels"),
    ] {
        assert_eq!((view.name(), view.label(), BomView::from_name(name)), (name, label, Some(view)));
    }

    let mut r = rig("bill", &[]);
    let [bolt, nut, pin, sub_file] = ["bolt.dwprt", "nut.dwprt", "pin.dwprt", "sub.dwasm"].map(|name| r.dir.join(name));
    // A Short bolt has no number of its own and takes Default's. The nut's file shows Zinc, so
    // that is what a nut is when nothing else is said. The pin has no number at all.
    numbered(&bolt, "A-100", &[("Long", "B-200"), ("Short", "")], "Default");
    numbered(&nut, "N-1", &[("Zinc", "N-9")], "Zinc");
    small(&pin);

    // The sub-assembly has a bolt, a Long bolt and a Zinc nut. In Open the first bolt is
    // suppressed and the second is a Short one.
    let mut sub = AssemblyDocument::new_with("Sub", options());
    sub.save(Some(&sub_file)).unwrap();
    let inner: Vec<ComponentId> = [(&bolt, None), (&bolt, Some("Long")), (&nut, Some("Zinc"))]
        .into_iter()
        .enumerate()
        .map(|(i, (file, shown))| {
            let id = sub.insert(reference(&sub_file, file), at(0.0, 20.0 * i as f64, 0.0)).unwrap();
            sub.set_configuration(id, shown).unwrap();
            id
        })
        .collect();
    let open = sub.add_configuration("Open").unwrap();
    let saved = sub.configuration_id("Default").unwrap();
    sub.activate_configuration(open).unwrap();
    sub.set_configuration(inner[1], Some("Short")).unwrap();
    sub.set_suppressed(&[inner[0].into()], true).unwrap();
    sub.activate_configuration(saved).unwrap();
    sub.finish_loading();
    sub.save(None).unwrap();

    for (i, (file, shown)) in [
        (&bolt, None),
        (&bolt, Some("Long")),
        (&nut, None),
        (&bolt, Some("Short")),
        (&bolt, Some("Default")),
        (&nut, Some("Default")),
        (&pin, None),
        (&pin, None),
        (&pin, None),
        (&sub_file, None),
        (&sub_file, Some("Open")),
        (&sub_file, None),
    ]
    .into_iter()
    .enumerate()
    {
        let id = r.doc.insert(reference(&r.root, file), at(40.0 * i as f64, 0.0, 0.0)).unwrap();
        r.doc.set_configuration(id, shown).unwrap();
        r.ids.push(id);
    }
    r.doc.finish_loading();
    // A hidden pin and a hidden sub-assembly count; a suppressed pin does not.
    r.doc.set_hidden(&[r.path(7), r.path(11)], true).unwrap();
    r.doc.set_suppressed(&[r.path(8)], true).unwrap();

    // Loose, then in the two sub-assemblies as saved, then in the one in Open:
    // plain bolts 2 + 2 + 0, Long 1 + 2 + 0, Zinc nuts 1 + 2 + 1, Short 1 + 0 + 1.
    let parts = [
        "1 bolt (Default), A-100, 4",
        "2 bolt (Long), B-200, 3",
        "3 nut (Zinc), N-9, 4",
        "4 bolt (Short), A-100, 2",
        "5 nut (Default), N-1, 1",
        "6 pin, pin, 2",
    ];
    let top = [
        "1 bolt (Default), A-100, 2",
        "2 bolt (Long), B-200, 1",
        "3 nut, N-9, 1",
        "4 bolt (Short), A-100, 1",
        "5 nut (Default), N-1, 1",
        "6 pin, pin, 2",
        "7 sub, sub, 2",
        "8 sub (Open), sub, 1",
    ];
    // Under a sub-assembly a quantity is for one of it, and items are the sub-assembly's own. Its
    // Long bolt keeps item 2 in Open too, where the Short one that took its place got the next
    // number, 4. The bolt suppressed there, 8.1, is not listed.
    let inside = ["7.1 bolt, A-100, 1 of 2", "7.2 bolt (Long), B-200, 1 of 2", "7.3 nut (Zinc), N-9, 1 of 2"];
    let inside_open = ["8.3 nut (Zinc), N-9, 1", "8.4 bolt (Short), A-100, 1"];
    let all = [&top[..7], &inside, &top[7..], &inside_open].concat();
    let as_made = |doc: &mut AssemblyDocument, what: &str| {
        doc.finish_loading();
        assert_eq!(bill(doc, BomView::Parts), parts, "{what}");
        assert_eq!(bill(doc, BomView::Top), top, "{what}");
        assert_eq!(bill(doc, BomView::All), all, "{what}");
    };
    as_made(&mut r.doc, "as made");
    // The rows name the very places they count.
    let within = |i: usize, k: usize| r.path(i).child(Step::component(inner[k]));
    let (long_ones, first_bolt) = ([r.path(1), within(9, 1), within(11, 1)], within(11, 0));
    let lines = r.doc.bom(BomView::Parts).lines;
    let mut told: Vec<String> = lines[1].occurrences.iter().map(ToString::to_string).collect();
    told.sort();
    let mut wanted = long_ones.map(|p| p.to_string());
    wanted.sort();
    assert_eq!(told, wanted, "the Long bolts");

    // One bolt suppressed in the last sub-assembly: it is no longer like the first, so it has a
    // row of its own, and there is one bolt fewer.
    r.doc.set_suppressed(&[first_bolt], true).unwrap();
    let mut fewer = parts;
    fewer[0] = "1 bolt (Default), A-100, 3";
    assert_eq!(bill(&mut r.doc, BomView::Parts), fewer);
    let mut apart = top.to_vec();
    apart[6] = "7 sub, sub, 1";
    apart.push("9 sub, sub, 1");
    assert_eq!(bill(&mut r.doc, BomView::Top), apart);
    let one_each = ["7.1 bolt, A-100, 1", "7.2 bolt (Long), B-200, 1", "7.3 nut (Zinc), N-9, 1"];
    let rest = ["9.2 bolt (Long), B-200, 1", "9.3 nut (Zinc), N-9, 1"];
    let apart = [&apart[..7], &one_each, &apart[7..8], &inside_open, &apart[8..], &rest].concat();
    assert_eq!(bill(&mut r.doc, BomView::All), apart);
    assert!(r.doc.undo());
    as_made(&mut r.doc, "unsuppressed");

    // Without the loose Long bolt its number stays free at the top; the two inside are left.
    r.doc.delete(&[r.ids[1]]).unwrap();
    let mut left = parts;
    left[1] = "2 bolt (Long), B-200, 2";
    assert_eq!(bill(&mut r.doc, BomView::Parts), left);
    assert_eq!(bill(&mut r.doc, BomView::Top), [&top[..1], &top[2..]].concat());
    assert!(r.doc.undo());
    as_made(&mut r.doc, "put back");

    // Another configuration of the whole assembly: the first bolt is Long, the last
    // sub-assembly is in Open, and the loose Zinc nut is left out. Every row that stays keeps
    // its item.
    let spare = r.doc.add_configuration("Spare").unwrap();
    let usual = r.doc.configuration_id("Default").unwrap();
    r.doc.activate_configuration(spare).unwrap();
    r.doc.set_configuration(r.ids[0], Some("Long")).unwrap();
    r.doc.set_configuration(r.ids[11], Some("Open")).unwrap();
    r.doc.set_suppressed(&[r.path(2)], true).unwrap();
    // Loose, in the one saved, in the two in Open: plain 1 + 1 + 0, Long 2 + 1 + 0,
    // Zinc 0 + 1 + 2, Short 1 + 0 + 2.
    let spare_parts = [
        "1 bolt (Default), A-100, 2",
        "2 bolt (Long), B-200, 3",
        "3 nut (Zinc), N-9, 3",
        "4 bolt (Short), A-100, 3",
        "5 nut (Default), N-1, 1",
        "6 pin, pin, 2",
    ];
    let spare_top = [
        "1 bolt (Default), A-100, 1",
        "2 bolt (Long), B-200, 2",
        "4 bolt (Short), A-100, 1",
        "5 nut (Default), N-1, 1",
        "6 pin, pin, 2",
        "7 sub, sub, 1",
        "8 sub (Open), sub, 2",
    ];
    let in_both = ["8.3 nut (Zinc), N-9, 1 of 2", "8.4 bolt (Short), A-100, 1 of 2"];
    let spare_all = [&spare_top[..6], &one_each, &spare_top[6..], &in_both].concat();
    let as_spare = |doc: &mut AssemblyDocument, what: &str| {
        doc.finish_loading();
        assert_eq!(bill(doc, BomView::Parts), spare_parts, "{what}");
        assert_eq!(bill(doc, BomView::Top), spare_top, "{what}");
        assert_eq!(bill(doc, BomView::All), spare_all, "{what}");
    };
    as_spare(&mut r.doc, "in Spare");
    r.doc.activate_configuration(usual).unwrap();
    as_made(&mut r.doc, "back in Default");
    r.doc.save(None).unwrap();
    let mut back = AssemblyDocument::open(&r.root, options()).unwrap();
    as_made(&mut back, "opened");
    back.activate_configuration(spare).unwrap();
    as_spare(&mut back, "opened in Spare");
}

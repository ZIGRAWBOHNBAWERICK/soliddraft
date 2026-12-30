//! Whole journeys through part modelling: each command is tried with its options on plain,
//! off-centre blocks, and every size, place and side is worked out by hand.

use std::f64::consts::PI;
use std::sync::Arc;

use soliddraft_document::ConfigScope;
use soliddraft_kernel_api::{
    ArcTurn, BooleanOp, CurveKind, EdgeId, FaceId, FilletStyle, HoleDepth, HoleHead, HoleTip, LoftShape, PathSegment,
    Sweep, SweepOrientation, ThickenSide, Vec3,
};
use soliddraft_kernel_catallax::CatallaxKernel;
use soliddraft_materials::Material;
use soliddraft_model::configs::Edit;
use soliddraft_model::hole_stack::{HoleSide, HoleStage, StageShape};
use soliddraft_model::hole_wizard::{
    CountersinkOption, HoleEndCondition, HoleFit, HoleOptions, HoleStandard, HoleType, HoleWizardSpec,
};
use soliddraft_model::plastic::{
    BossFeature, BossHole, LipFeature, PartingFeature, PlasticStart, RibEnds, RibFeature, RibThickness, SnapFeature,
    SnapPlace,
};
use soliddraft_model::sheet_metal::{
    BaseFlangeFeature, BendMeasure, BendRow, BendTable, EdgeFlangeFeature, FlangeLength, SheetSettings,
};
use soliddraft_model::sketch::{ConstraintKind, EntityKind, P2, PointRef, Sketch, solve::solve};
use soliddraft_model::thread::{HoleThread, metric};
use soliddraft_model::values::Input;
use soliddraft_model::{
    BlendFeature, Command, Contour, DatumAxis, DatumPlane, Document, DraftFeature, EndCondition, ExtrudeFeature,
    ExtrudeOp, ExtrudeOptions, ExtrudeStart, FaceRef, FeatureId, FeatureKind, FeatureStatus, FieldGrade, HoleFeature,
    LoftFeature, LoftProfile, MirrorFeature, PatternFeature, PatternRow, PatternSpec, PlaneRef, ProfileSource, PullRef,
    RevolveFeature, ShaftThread, ShapeEdit, ShellFeature, ShellOpenings, SketchFeature, SketchPlane, SweepFeature,
    ThickenFeature, ThinFeature, ThinSide,
};

fn part() -> Document {
    Document::new("Part1", Arc::new(CatallaxKernel::new()))
}

fn run(d: &mut Document, command: Command) {
    d.execute(command).unwrap();
}

/// Adds a feature to a body and says it built.
#[track_caller]
fn add_to(d: &mut Document, body: u32, kind: FeatureKind) -> FeatureId {
    let command = Command::AddFeatureInBody { body, via_assistant: false, kind, position: None };
    let id = d.execute(command).unwrap().created.unwrap();
    assert_eq!(d.status(id), Some(&FeatureStatus::Ok), "{}", d.feature(id).unwrap().name);
    id
}

/// Adds a feature, built or not.
fn try_add(d: &mut Document, kind: FeatureKind) -> FeatureId {
    let command = Command::AddFeatureInBody { body: 0, via_assistant: false, kind, position: None };
    d.execute(command).unwrap().created.unwrap()
}

/// Runs one case of a table and keeps what went wrong, so that every case gets its turn.
fn every(failed: &mut Vec<String>, what: &str, case: impl FnOnce()) {
    if let Err(why) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(case)) {
        let text = why.downcast_ref::<String>().cloned();
        failed.push(format!("{what}: {}", text.unwrap_or_else(|| "see the panic above".into())));
    }
}

#[track_caller]
fn add(d: &mut Document, kind: FeatureKind) -> FeatureId {
    add_to(d, 0, kind)
}

fn on(datum: DatumPlane, offset: f64) -> SketchPlane {
    SketchPlane::Datum { datum, offset }
}

fn top(offset: f64) -> SketchPlane {
    on(DatumPlane::Top, offset)
}

fn draw(d: &mut Document, plane: SketchPlane, build: impl FnOnce(&mut Sketch)) -> FeatureId {
    let mut sketch = Sketch::new();
    build(&mut sketch);
    solve(&mut sketch, None, true);
    add(d, FeatureKind::Sketch(SketchFeature { plane, sketch }))
}

/// A rectangle by its middle and size.
fn rect(d: &mut Document, plane: SketchPlane, middle: (f64, f64), size: (f64, f64)) -> FeatureId {
    draw(d, plane, |s| {
        s.rectangle(P2::new(middle.0, middle.1), size.0, size.1).unwrap();
    })
}

fn blind(depth: f64) -> EndCondition {
    EndCondition::Blind { depth }
}

fn extrusion(
    sketch: FeatureId,
    operation: ExtrudeOp,
    end: EndCondition,
    reverse: bool,
    options: ExtrudeOptions,
) -> FeatureKind {
    let profile = ProfileSource::Sketch { feature: sketch };
    FeatureKind::Extrude(ExtrudeFeature { profile, operation, end, reverse, options })
}

fn boss(sketch: FeatureId, depth: f64) -> FeatureKind {
    extrusion(sketch, ExtrudeOp::Boss, blind(depth), false, ExtrudeOptions::default())
}

/// The usual block: X 10 to 20, Y 5 to 11, Z 0 to the height.
fn block(height: f64) -> Document {
    let mut d = part();
    let s = rect(&mut d, top(0.0), (15.0, 8.0), (10.0, 6.0));
    add(&mut d, boss(s, height));
    d
}

fn close(got: f64, want: f64, what: &str) {
    assert!((got - want).abs() <= 1e-5 * want.abs().max(1.0), "{what}: {got} is not {want}");
}

fn close3(got: Vec3, want: [f64; 3], what: &str) {
    for (axis, got, want) in [("X", got.x, want[0]), ("Y", got.y, want[1]), ("Z", got.z, want[2])] {
        close(got, want, &format!("{what}, {axis}"));
    }
}

fn volume(d: &Document) -> f64 {
    d.kernel().mass_properties(d.body().unwrap()).unwrap().volume.without_mark()
}

/// The part's volume and the middle of its material.
fn weighs(d: &Document, want: f64, middle: [f64; 3], what: &str) {
    let props = d.kernel().mass_properties(d.body().unwrap()).unwrap();
    close(props.volume.without_mark(), want, &format!("{what}, volume"));
    close3(props.centroid, middle, &format!("{what}, middle"));
}

/// A box of material from one corner to the other: its volume and its middle.
type Piece = (f64, [f64; 3]);

fn cuboid(low: [f64; 3], high: [f64; 3]) -> Piece {
    let size = |i: usize| high[i] - low[i];
    (size(0) * size(1) * size(2), std::array::from_fn(|i| f64::midpoint(low[i], high[i])))
}

/// One piece with others taken away, or added when their volume is negative.
fn less(whole: Piece, taken: &[Piece]) -> Piece {
    let left = whole.0 - taken.iter().map(|t| t.0).sum::<f64>();
    let moment = |i: usize| whole.0 * whole.1[i] - taken.iter().map(|t| t.0 * t.1[i]).sum::<f64>();
    (left, std::array::from_fn(|i| moment(i) / left))
}

fn is_piece(d: &Document, piece: Piece, what: &str) {
    weighs(d, piece.0, piece.1, what);
}

/// The lowest and highest corner coordinates of a part with straight edges.
fn reach(d: &Document) -> (Vec3, Vec3) {
    let t = d.kernel().topology(d.body().unwrap()).unwrap();
    let ends = |of: fn(Vec3) -> f64| {
        let all = t.vertices.iter().map(|v| of(v.position));
        (all.clone().fold(f64::INFINITY, f64::min), all.fold(f64::NEG_INFINITY, f64::max))
    };
    let (x, y, z) = (ends(|p| p.x), ends(|p| p.y), ends(|p| p.z));
    (Vec3::new(x.0, y.0, z.0), Vec3::new(x.1, y.1, z.1))
}

fn spans(d: &Document, low: [f64; 3], high: [f64; 3], what: &str) {
    let (a, b) = reach(d);
    close3(a, low, &format!("{what}, low corner"));
    close3(b, high, &format!("{what}, high corner"));
}

/// The flat face that looks along a direction at this distance along it.
fn face(d: &Document, normal: Vec3, at: f64) -> FaceId {
    let t = d.kernel().topology(d.body().unwrap()).unwrap();
    let is = |f: &&soliddraft_kernel_api::FaceInfo| {
        f.normal.is_some_and(|n| n.dot(normal) > 1.0 - 1e-9) && (f.centroid.dot(normal) - at).abs() < 1e-5
    };
    t.faces.iter().find(is).unwrap_or_else(|| panic!("no face along {normal:?} at {at}")).id
}

fn face_ref(d: &Document, normal: Vec3, at: f64) -> FaceRef {
    d.face_ref(face(d, normal, at)).unwrap()
}

/// The edge whose middle is at this point.
fn edge(d: &Document, middle: [f64; 3]) -> EdgeId {
    let t = d.kernel().topology(d.body().unwrap()).unwrap();
    let at = Vec3::new(middle[0], middle[1], middle[2]);
    t.edges.iter().find(|e| (e.midpoint - at).length() < 1e-5).unwrap_or_else(|| panic!("no edge at {at:?}")).id
}

/// Middles of the flat faces that look up at this height.
fn tops(d: &Document, z: f64) -> Vec<(f64, f64)> {
    let t = d.kernel().topology(d.body().unwrap()).unwrap();
    let up = |f: &&soliddraft_kernel_api::FaceInfo| {
        f.normal.is_some_and(|n| n.z > 1.0 - 1e-9) && (f.centroid.z - z).abs() < 1e-5
    };
    t.faces.iter().filter(up).map(|f| (f.centroid.x, f.centroid.y)).collect()
}

fn same_places(got: &[(f64, f64)], want: &[(f64, f64)], what: &str) {
    assert_eq!(got.len(), want.len(), "{what}: {got:?} is not {want:?}");
    for w in want {
        let found = got.iter().filter(|g| (g.0 - w.0).abs() < 1e-5 && (g.1 - w.1).abs() < 1e-5).count();
        assert_eq!(found, 1, "{what}: {w:?} in {got:?}");
    }
}

#[test]
fn an_extrusion_goes_the_way_and_the_distance_each_option_says() {
    let one = ExtrudeOptions::default;
    let second = |depth| ExtrudeOptions { direction2: Some(blind(depth)), ..one() };
    let from = |distance, reverse| ExtrudeOptions { from: Some(ExtrudeStart::Offset { distance, reverse }), ..one() };
    let plane = PlaneRef::Datum { datum: DatumPlane::Top, offset: 10.0 };
    let at_ten = ExtrudeOptions { from: Some(ExtrudeStart::Surface { plane }), ..one() };
    // The sketch is 3 mm above the Top plane; the answers are the lowest and highest Z.
    let cases = [
        ("one way", 4.0, false, one(), 3.0, 7.0),
        ("reversed", 4.0, true, one(), -1.0, 3.0),
        ("two directions", 4.0, false, second(2.0), 1.0, 7.0),
        ("two directions reversed", 4.0, true, second(2.0), -1.0, 5.0),
        ("mid plane", 2.0, false, second(2.0), 1.0, 5.0),
        ("start offset", 4.0, false, from(5.0, false), 8.0, 12.0),
        ("start offset flipped", 4.0, false, from(5.0, true), -2.0, 2.0),
        ("reversed from an offset", 4.0, true, from(5.0, false), -6.0, -2.0),
        ("reversed from a flipped offset", 4.0, true, from(5.0, true), 4.0, 8.0),
        ("from a plane", 4.0, false, at_ten, 10.0, 14.0),
    ];
    let mut d = part();
    let s = rect(&mut d, top(3.0), (15.0, 8.0), (10.0, 6.0));
    let e = add(&mut d, boss(s, 1.0));
    for (what, depth, reverse, options, low, high) in cases {
        let kind = extrusion(s, ExtrudeOp::Boss, blind(depth), reverse, options);
        run(&mut d, Command::EditFeature { id: e, kind });
        assert_eq!(d.status(e), Some(&FeatureStatus::Ok), "{what}");
        spans(&d, [10.0, 5.0, low], [20.0, 11.0, high], what);
        close(volume(&d), 60.0 * (high - low), what);
    }

    // Front looks along -Y with Z up; Right looks along +X with Y across and Z up.
    for (datum, low, high) in [
        (DatumPlane::Front, [10.0, -7.0, 5.0], [20.0, -3.0, 11.0]),
        (DatumPlane::Right, [3.0, 10.0, 5.0], [7.0, 20.0, 11.0]),
    ] {
        let mut d = part();
        let s = rect(&mut d, on(datum, 3.0), (15.0, 8.0), (10.0, 6.0));
        add(&mut d, boss(s, 4.0));
        spans(&d, low, high, datum.label());
    }

    // A taper narrows both sizes by 2 z tan(angle), away from the sketch either way.
    for (angle, reverse) in [(10.0_f64, false), (10.0, true), (-10.0, false)] {
        let mut d = part();
        let s = rect(&mut d, top(0.0), (15.0, 8.0), (10.0, 6.0));
        let options = ExtrudeOptions { taper: Some(angle), ..one() };
        add(&mut d, extrusion(s, ExtrudeOp::Boss, blind(4.0), reverse, options));
        // Area at z is (10 - 2kz)(6 - 2kz) = 60 - 32kz + 4k²z².
        let (k, h) = (angle.to_radians().tan(), 4.0_f64);
        let v = 60.0 * h - 16.0 * k * h * h + 4.0 / 3.0 * k * k * h.powi(3);
        let m = 30.0 * h * h - 32.0 / 3.0 * k * h.powi(3) + k * k * h.powi(4);
        let z = if reverse { -m / v } else { m / v };
        weighs(&d, v, [15.0, 8.0, z], &format!("taper {angle}, reversed {reverse}"));
    }
}

/// A draft slopes the shape from where it starts, and only then does the shape meet the part. So
/// what is added or taken never hangs on which faces the part leaves of it.
#[test]
fn a_draft_slopes_the_shape_from_its_start_before_it_meets_the_part() {
    // The profile is 20 by 10, both 2kt less at a way t from the start: the integral of
    // (20 - 2kt)(10 - 2kt) from one way to another.
    let k = 10.0_f64.to_radians().tan();
    let slab = |k: f64, near: f64, far: f64| {
        let to = |t: f64| 200.0 * t - 30.0 * k * t * t + 4.0 / 3.0 * k * k * t.powi(3);
        to(far) - to(near)
    };
    let sloped = |draft: f64| ExtrudeOptions { draft: Some(draft), ..Default::default() };
    let from = |distance, reverse| Some(ExtrudeStart::Offset { distance, reverse });
    let started = |distance, reverse| ExtrudeOptions { from: from(distance, reverse), ..sloped(10.0) };
    let second = |end| ExtrudeOptions { direction2: Some(end), ..sloped(10.0) };
    let both = |distance, end| ExtrudeOptions { from: from(distance, false), ..second(end) };
    let (up, down, through) = (false, true, EndCondition::ThroughAll);
    let (boss, cut) = (ExtrudeOp::Boss, ExtrudeOp::Cut);
    // The block is 60 by 40 and its top is at 20. The last value is what is added or taken.
    let cases = [
        ("on the top", boss, 20.0, blind(5.0), up, sloped(10.0), slab(k, 0.0, 5.0)),
        ("on the top, from below", boss, 0.0, blind(5.0), up, started(20.0, false), slab(k, 0.0, 5.0)),
        ("sunk 3 deep", boss, 0.0, blind(8.0), up, started(17.0, false), slab(k, 3.0, 8.0)),
        ("outward", boss, 20.0, blind(5.0), up, sloped(-10.0), slab(-k, 0.0, 5.0)),
        ("down to the top", boss, 30.0, blind(12.0), down, sloped(10.0), slab(k, 0.0, 10.0)),
        ("both ways", boss, 30.0, blind(5.0), up, second(blind(12.0)), slab(k, 0.0, 5.0) + slab(k, 0.0, 10.0)),
        ("both ways, from below", boss, 0.0, blind(5.0), up, both(30.0, blind(12.0)), {
            slab(k, 0.0, 5.0) + slab(k, 0.0, 10.0)
        }),
        ("a cut from the top", cut, 20.0, blind(5.0), down, sloped(10.0), slab(k, 0.0, 5.0)),
        ("a cut from the air", cut, 25.0, blind(10.0), down, sloped(10.0), slab(k, 5.0, 10.0)),
        ("a cut from the air, from below", cut, 0.0, blind(10.0), down, started(25.0, true), slab(k, 5.0, 10.0)),
        ("a cut outward", cut, 20.0, blind(5.0), down, sloped(-10.0), slab(-k, 0.0, 5.0)),
        ("a cut through", cut, 20.0, through.clone(), down, sloped(10.0), slab(k, 0.0, 20.0)),
        ("a cut from inside, out at the top", cut, 0.0, through.clone(), up, started(17.0, false), slab(k, 0.0, 3.0)),
        ("a cut both ways", cut, 12.0, through, up, second(blind(4.0)), slab(k, 0.0, 8.0) + slab(k, 0.0, 4.0)),
    ];
    let plate = || {
        let mut d = part();
        let s = rect(&mut d, top(0.0), (30.0, 20.0), (60.0, 40.0));
        add(&mut d, extrusion(s, ExtrudeOp::Boss, blind(20.0), false, ExtrudeOptions::default()));
        d
    };
    let mut wrong = Vec::new();
    for (what, operation, height, end, reverse, options, want) in cases {
        let mut d = plate();
        let s = rect(&mut d, top(height), (30.0, 20.0), (20.0, 10.0));
        let e = try_add(&mut d, extrusion(s, operation, end, reverse, options));
        let changed = (volume(&d) - 48_000.0).abs();
        if d.status(e) != Some(&FeatureStatus::Ok) || (changed - want).abs() > 1e-3 {
            wrong.push(format!("{what}: {changed}, not {want}, {:?}", d.status(e)));
        }
    }
    // Up to a face: down from 30 to the top.
    let mut d = plate();
    let s = rect(&mut d, top(30.0), (30.0, 20.0), (20.0, 10.0));
    let end = EndCondition::UpToFace { face: face_ref(&d, Vec3::new(0.0, 0.0, 1.0), 20.0) };
    let e = try_add(&mut d, extrusion(s, ExtrudeOp::Boss, end, true, sloped(10.0)));
    let (added, want) = (volume(&d) - 48_000.0, slab(k, 0.0, 10.0));
    if d.status(e) != Some(&FeatureStatus::Ok) || (added - want).abs() > 1e-3 {
        wrong.push(format!("up to a face: {added}, not {want}, {:?}", d.status(e)));
    }
    // From a face that rises 1 in 10 along X: at a height t over it the shape is shorter by kt over
    // 1 - k/10 at its low end and over 1 + k/10 at its high end. The slope of its long walls is
    // measured straight across them, so each comes in by kt.
    let mut d = part();
    let wedge = draw(&mut d, on(DatumPlane::Front, -40.0), |s| {
        let [a, b, c] = [P2::new(0.0, 0.0), P2::new(60.0, 0.0), P2::new(60.0, 6.0)];
        for (from, to) in [(a, b), (b, c), (c, a)] {
            s.add(EntityKind::Line { a: from, b: to }, false);
        }
    });
    add(&mut d, extrusion(wedge, boss, blind(40.0), false, ExtrudeOptions::default()));
    let before = volume(&d);
    close(before, 7_200.0, "the wedge");
    let t = d.kernel().topology(d.body().unwrap()).unwrap();
    let rises = |n: Vec3| n.z > 0.9 && n.x < -0.05;
    let slope = t.faces.iter().find(|f| f.normal.is_some_and(rises)).expect("the rising face").id;
    let plane = PlaneRef::Face { face: d.face_ref(slope).unwrap() };
    let s = rect(&mut d, top(0.0), (30.0, 20.0), (20.0, 10.0));
    let options = ExtrudeOptions { from: Some(ExtrudeStart::Surface { plane }), ..sloped(10.0) };
    let e = try_add(&mut d, extrusion(s, ExtrudeOp::Boss, blind(5.0), false, options));
    let (short, narrow) = (k / (1.0 - k / 10.0) + k / (1.0 + k / 10.0), 2.0 * k);
    let want = 200.0 * 5.0 - (10.0 * short + 20.0 * narrow) * 12.5 + short * narrow * 125.0 / 3.0;
    let added = volume(&d) - before;
    if d.status(e) != Some(&FeatureStatus::Ok) || (added - want).abs() > 1e-3 {
        wrong.push(format!("from a rising face: {added}, not {want}, {:?}", d.status(e)));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");

    // A sloped side keeps its name: a sketch on it follows a change of depth. One
    // turned by many degrees is asked about, like any face that turns.
    let mut d = plate();
    let s = rect(&mut d, top(20.0), (30.0, 20.0), (20.0, 10.0));
    let e = add(&mut d, extrusion(s, ExtrudeOp::Boss, blind(5.0), false, sloped(10.0)));
    let out = Vec3::new(10.0_f64.to_radians().cos(), 0.0, 10.0_f64.to_radians().sin());
    let t = d.kernel().topology(d.body().unwrap()).unwrap();
    let side = t.faces.iter().find(|f| f.normal.is_some_and(|n| n.dot(out) > 1.0 - 1e-9)).expect("a sloped side").id;
    let on_side = SketchPlane::Face { face: d.face_ref(side).unwrap() };
    let follows = rect(&mut d, on_side, (0.0, 0.0), (1.0, 1.0));
    for (depth, angle) in [(8.0, 10.0), (3.0, 10.0), (12.0, 10.0)] {
        run(
            &mut d,
            Command::EditFeature { id: e, kind: extrusion(s, ExtrudeOp::Boss, blind(depth), false, sloped(angle)) },
        );
        assert_eq!(d.status(e), Some(&FeatureStatus::Ok), "{depth} at {angle}");
        assert_eq!(d.status(follows), Some(&FeatureStatus::Ok), "{depth} at {angle}, the sketch on its side");
    }

    // What cannot be sloped is refused with the reason, and the part stays.
    let thin = ThinFeature { thickness: 1.0, side: ThinSide::One { reverse: false } };
    for (options, depth, why) in [
        (ExtrudeOptions { taper: Some(5.0), ..sloped(10.0) }, 5.0, "either a draft or a sharp taper"),
        (ExtrudeOptions { thin: Some(thin), ..sloped(10.0) }, 5.0, "thin feature cannot take a draft"),
        (sloped(0.0), 5.0, "above 0°"),
        (sloped(60.0), 5.0, "closes the shape"),
    ] {
        let mut d = plate();
        let s = rect(&mut d, top(20.0), (30.0, 20.0), (20.0, 10.0));
        let e = try_add(&mut d, extrusion(s, ExtrudeOp::Boss, blind(depth), false, options));
        let Some(FeatureStatus::Failed(said)) = d.status(e) else { panic!("{why}: {:?}", d.status(e)) };
        assert!(said.contains(why), "{said}");
        close(volume(&d), 48_000.0, why);
    }
}

#[test]
fn a_cut_takes_only_the_side_it_points_at_and_ends_find_their_face() {
    // A notch over the front face Y 5: it takes X 12 to 14, Y 5 to 6, between two heights.
    let both = |end| ExtrudeOptions { direction2: Some(end), ..Default::default() };
    let from =
        |reverse| ExtrudeOptions { from: Some(ExtrudeStart::Offset { distance: 2.0, reverse }), ..Default::default() };
    let none = ExtrudeOptions::default;
    let cases = [
        ("blind", blind(3.0), false, none(), 4.0, 7.0),
        ("blind reversed", blind(3.0), true, none(), 1.0, 4.0),
        ("through all", EndCondition::ThroughAll, false, none(), 4.0, 10.0),
        ("through all reversed", EndCondition::ThroughAll, true, none(), 0.0, 4.0),
        ("through all both ways", EndCondition::ThroughAll, false, both(EndCondition::ThroughAll), 0.0, 10.0),
        ("blind and through", blind(3.0), false, both(EndCondition::ThroughAll), 0.0, 7.0),
        ("through and blind", EndCondition::ThroughAll, false, both(blind(1.0)), 3.0, 10.0),
        ("from an offset", blind(3.0), false, from(false), 6.0, 9.0),
        ("from an offset flipped", blind(3.0), false, from(true), 2.0, 5.0),
    ];
    let mut d = block(10.0);
    let s = rect(&mut d, top(4.0), (13.0, 5.0), (2.0, 2.0));
    let cut = add(&mut d, extrusion(s, ExtrudeOp::Cut, blind(1.0), false, none()));
    let whole = cuboid([10.0, 5.0, 0.0], [20.0, 11.0, 10.0]);
    for (what, end, reverse, options, low, high) in cases {
        let kind = extrusion(s, ExtrudeOp::Cut, end, reverse, options);
        run(&mut d, Command::EditFeature { id: cut, kind });
        assert_eq!(d.status(cut), Some(&FeatureStatus::Ok), "{what}");
        is_piece(&d, less(whole, &[cuboid([12.0, 5.0, low], [14.0, 6.0, high])]), what);
    }

    // A clamp: the block with X 13 to 20 taken out between Z 2 and 7. Posts of 2 by 2 stand in it.
    let mut clamp = block(10.0);
    let s = rect(&mut clamp, top(2.0), (18.0, 8.0), (10.0, 8.0));
    add(&mut clamp, extrusion(s, ExtrudeOp::Cut, blind(5.0), false, none()));
    let gap = cuboid([13.0, 5.0, 2.0], [20.0, 11.0, 7.0]);
    is_piece(&clamp, less(whole, &[gap]), "clamp");
    let ceiling = EndCondition::UpToFace { face: face_ref(&clamp, -Vec3::Z, -7.0) };
    let floor = EndCondition::UpToFace { face: face_ref(&clamp, Vec3::Z, 2.0) };
    let on_floor = ExtrudeOptions {
        from: Some(ExtrudeStart::Surface { plane: PlaneRef::Face { face: face_ref(&clamp, Vec3::Z, 2.0) } }),
        ..none()
    };
    let s = rect(&mut clamp, top(4.0), (17.0, 8.0), (2.0, 2.0));
    let post = add(&mut clamp, extrusion(s, ExtrudeOp::Boss, EndCondition::UpToNext, false, none()));
    for (what, end, reverse, options, low, high) in [
        ("up to next", EndCondition::UpToNext, false, none(), 4.0, 7.0),
        ("down to next", EndCondition::UpToNext, true, none(), 2.0, 4.0),
        ("up to the ceiling", ceiling.clone(), false, none(), 4.0, 7.0),
        ("down to the floor", floor.clone(), true, none(), 2.0, 4.0),
        ("both faces", ceiling, false, both(floor), 2.0, 7.0),
    ] {
        run(&mut clamp, Command::EditFeature { id: post, kind: extrusion(s, ExtrudeOp::Boss, end, reverse, options) });
        assert_eq!(clamp.status(post), Some(&FeatureStatus::Ok), "{what}");
        let (v, at) = cuboid([16.0, 7.0, low], [18.0, 9.0, high]);
        is_piece(&clamp, less(whole, &[gap, (-v, at)]), what);
    }
    // Drawn inside the base at Z 1, it starts where it meets the floor.
    let s = rect(&mut clamp, top(1.0), (17.0, 8.0), (2.0, 2.0));
    run(&mut clamp, Command::SetSuppressed { id: post, suppressed: true });
    add(&mut clamp, extrusion(s, ExtrudeOp::Boss, blind(3.0), false, on_floor));
    let (v, at) = cuboid([16.0, 7.0, 2.0], [18.0, 9.0, 5.0]);
    is_piece(&clamp, less(whole, &[gap, (-v, at)]), "from the floor");
}

#[test]
fn a_thin_wall_lies_on_the_chosen_side_and_only_chosen_regions_are_used() {
    // A circle of radius 5 at (15, 8): the answers are the wall's inner and outer radius.
    let mut d = part();
    let s = draw(&mut d, top(0.0), |s| {
        s.circle_at(P2::new(15.0, 8.0), 10.0).unwrap();
    });
    let thin = |side| ExtrudeOptions { thin: Some(ThinFeature { thickness: 1.0, side }), ..Default::default() };
    let e = add(&mut d, boss(s, 4.0));
    weighs(&d, 100.0 * PI, [15.0, 8.0, 2.0], "solid");
    for (what, side, inner, outer) in [
        ("outside", ThinSide::One { reverse: false }, 5.0_f64, 6.0_f64),
        ("inside", ThinSide::One { reverse: true }, 4.0, 5.0),
        ("mid plane", ThinSide::MidPlane, 4.5, 5.5),
        ("two sides", ThinSide::Two { other: 0.5 }, 4.5, 6.0),
    ] {
        run(&mut d, Command::EditFeature { id: e, kind: extrusion(s, ExtrudeOp::Boss, blind(4.0), false, thin(side)) });
        weighs(&d, PI * (outer * outer - inner * inner) * 4.0, [15.0, 8.0, 2.0], what);
    }

    // An open line at Y 5: the two sides are different walls, and mid plane is between them.
    let mut d = part();
    let s = draw(&mut d, top(0.0), |s| {
        s.add(EntityKind::Line { a: P2::new(10.0, 5.0), b: P2::new(20.0, 5.0) }, false);
    });
    let wall = |side| extrusion(s, ExtrudeOp::Boss, blind(4.0), false, thin(side));
    let e = add(&mut d, wall(ThinSide::MidPlane));
    spans(&d, [10.0, 4.5, 0.0], [20.0, 5.5, 4.0], "a line, mid plane");
    let mut lows = Vec::new();
    for reverse in [false, true] {
        run(&mut d, Command::EditFeature { id: e, kind: wall(ThinSide::One { reverse }) });
        close(volume(&d), 40.0, "a line, one side");
        lows.push(reach(&d).0.y);
    }
    lows.sort_by(f64::total_cmp);
    close(lows[0], 4.0, "a line, the lower side");
    close(lows[1], 5.0, "a line, the upper side");

    // Two regions: 2 by 2 at (3, 4) and 3 by 5 at (12, 6).
    let mut d = part();
    let s = draw(&mut d, top(0.0), |s| {
        s.rectangle(P2::new(3.0, 4.0), 2.0, 2.0).unwrap();
        s.rectangle(P2::new(12.0, 6.0), 3.0, 5.0).unwrap();
    });
    let names: Vec<Contour> = d.built_sketch(s).unwrap().regions.as_ref().unwrap().iter().map(Contour::of).collect();
    assert_eq!(names.len(), 2);
    let e = add(&mut d, boss(s, 2.0));
    let (small, large) = (cuboid([2.0, 3.0, 0.0], [4.0, 5.0, 2.0]), cuboid([10.5, 3.5, 0.0], [13.5, 8.5, 2.0]));
    is_piece(&d, less(small, &[(-large.0, large.1)]), "no choice uses both");
    let mut volumes = Vec::new();
    for name in names {
        let options = ExtrudeOptions { contours: vec![name], ..Default::default() };
        run(&mut d, Command::EditFeature { id: e, kind: extrusion(s, ExtrudeOp::Boss, blind(2.0), false, options) });
        let v = volume(&d);
        is_piece(&d, if v < 20.0 { small } else { large }, "one region");
        volumes.push(v);
    }
    volumes.sort_by(f64::total_cmp);
    close(volumes[0], 8.0, "the small region");
    close(volumes[1], 30.0, "the large region");
}

#[test]
fn revolves_sweeps_and_lofts_end_where_and_how_their_axis_or_path_says() {
    // X 3 to 5 and Z 1 to 3 on the Front plane. By Pappus a turn of a radians about Z holds
    // 2 * (25 - 9) / 2 * a = 16 a. The middle lies at R sin(a) / a and R (1 - cos a) / a, where
    // R = (125 - 27) / 3 / 8.
    let r = 98.0 / 24.0;
    for (what, up, degrees) in [
        ("a quarter", 1.0, 90.0_f64),
        ("a quarter the other way", -1.0, 90.0),
        ("a third", 1.0, 120.0),
        ("three quarters", 1.0, 270.0),
        ("a whole turn", 1.0, 360.0),
    ] {
        let mut d = part();
        let sketch = rect(&mut d, on(DatumPlane::Front, 0.0), (4.0, 2.0), (2.0, 2.0));
        let kind = FeatureKind::Revolve(RevolveFeature {
            sketch,
            axis_origin: [0.0; 3],
            axis_direction: [0.0, 0.0, up],
            angle_deg: degrees,
            operation: ExtrudeOp::Boss,
        });
        add(&mut d, kind);
        let a = degrees.to_radians();
        // Counter-clockwise about +Z takes +X towards +Y.
        weighs(&d, 16.0 * a, [r * a.sin() / a, up * r * (1.0 - a.cos()) / a, 2.0], what);
    }

    // A groove about an axis at X 15, Y 8 in the block: radius 1 to 2, from Z 3 up past the top at 4.
    let mut d = block(4.0);
    let sketch = rect(&mut d, on(DatumPlane::Front, -8.0), (16.5, 4.0), (1.0, 2.0));
    let kind = FeatureKind::Revolve(RevolveFeature {
        sketch,
        axis_origin: [15.0, 8.0, 0.0],
        axis_direction: [0.0, 0.0, 1.0],
        angle_deg: 360.0,
        operation: ExtrudeOp::Cut,
    });
    add(&mut d, kind);
    let groove = (3.0 * PI, [15.0, 8.0, 3.5]);
    is_piece(&d, less(cuboid([10.0, 5.0, 0.0], [20.0, 11.0, 4.0]), &[groove]), "a turned groove");

    // The profile is X -1 to 3 and Y -0.5 to 1, 6 mm² about (1, 0.25). The path starts at the origin.
    let sweep = |path: Sweep, guide: Option<Sweep>, twist_deg: f64| {
        let mut d = part();
        let sketch = rect(&mut d, top(0.0), (1.0, 0.25), (4.0, 1.5));
        add(&mut d, FeatureKind::Sweep(SweepFeature { sketch, path, guide, twist_deg }));
        d
    };
    let up = || Sweep::line([0.0; 3], [0.0, 0.0, 10.0], "p1");
    // The guide starts along +X from the path and ends along +Y or -Y: a quarter turn.
    let guide = |y| Some(Sweep::line([5.0, 0.0, 0.0], [0.0, y, 10.0], "g1"));
    for (what, guide, twist, end) in [
        ("straight", None, 0.0, (1.0, 0.25)),
        ("twisted", None, 90.0, (-0.25, 1.0)),
        ("twisted back", None, -90.0, (0.25, -1.0)),
        ("guided", guide(5.0), 0.0, (-0.25, 1.0)),
        ("guided back", guide(-5.0), 0.0, (0.25, -1.0)),
    ] {
        same_places(&tops(&sweep(up(), guide, twist), 10.0), &[end], what);
    }
    let slanted = sweep(Sweep::line([0.0; 3], [4.0, -3.0, 10.0], "p1"), None, 0.0);
    weighs(&slanted, 60.0, [1.0 + 2.0, 0.25 - 1.5, 5.0], "a slanted path, profile kept level");

    // An arc of radius 8 about X -8, starting upwards. The profile's middle runs at radius 9.
    for (turn, quarters, normal, at) in [
        (ArcTurn::Quarter, 1.0, -Vec3::X, 8.0),
        (ArcTurn::Half, 2.0, -Vec3::Z, 0.0),
        (ArcTurn::ThreeQuarter, 3.0, Vec3::X, -8.0),
    ] {
        let arc = PathSegment::Arc {
            id: "p1".into(),
            centre: [-8.0, 0.0, 0.0],
            axis: [0.0, -1.0, 0.0],
            turn,
            corner_axis: None,
        };
        let path =
            Sweep { start: [0.0; 3], segments: vec![arc], orientation: SweepOrientation::FollowPath, offset: None };
        let d = sweep(path, None, 0.0);
        close(volume(&d), 6.0 * 9.0 * quarters * PI / 2.0, "an arc's volume");
        face(&d, normal, at);
    }

    // From 10 by 6 up to 5 by 3: 4 / 3 * (60 + 15 + 30) = 140, and then straight up for 2 more.
    for reversed in [false, true] {
        let mut d = part();
        let sizes = [(0.0, (10.0, 6.0)), (4.0, (5.0, 3.0)), (6.0, (5.0, 3.0))];
        let mut profiles: Vec<LoftProfile> = sizes
            .into_iter()
            .map(|(z, size)| LoftProfile::Sketch { feature: rect(&mut d, top(z), (15.0, 8.0), size) })
            .collect();
        if reversed {
            profiles.reverse();
        }
        let two = if reversed { profiles[1..].to_vec() } else { profiles[..2].to_vec() };
        let loft = |profiles| FeatureKind::Loft(LoftFeature { profiles, shape: LoftShape::Ruled, rails: Vec::new() });
        let id = add(&mut d, loft(two));
        close(volume(&d), 140.0, "two profiles");
        spans(&d, [10.0, 5.0, 0.0], [20.0, 11.0, 4.0], "two profiles");
        run(&mut d, Command::EditFeature { id, kind: loft(profiles) });
        close(volume(&d), 140.0 + 15.0 * 2.0, "three profiles");
        spans(&d, [10.0, 5.0, 0.0], [20.0, 11.0, 6.0], "three profiles");
    }
}

#[test]
fn planes_stand_where_their_source_and_signed_offset_say() {
    let mut d = block(4.0);
    let low = add(&mut d, FeatureKind::ReferencePlane(top(5.0)));
    let side = face_ref(&d, Vec3::X, 20.0);
    let cases = [
        (SketchPlane::Feature { feature: low, offset: -2.0 }, [0.0, 0.0, 1.0], 3.0),
        (SketchPlane::Feature { feature: low, offset: 2.0 }, [0.0, 0.0, 1.0], 7.0),
        (on(DatumPlane::Front, 3.0), [0.0, -1.0, 0.0], 3.0),
        (on(DatumPlane::Right, -3.0), [1.0, 0.0, 0.0], -3.0),
        (SketchPlane::Face { face: side.clone() }, [1.0, 0.0, 0.0], 20.0),
        (SketchPlane::FaceOffset { face: side.clone(), offset: 1.5 }, [1.0, 0.0, 0.0], 21.5),
        (SketchPlane::FaceOffset { face: side, offset: -1.5 }, [1.0, 0.0, 0.0], 18.5),
    ];
    let mut made = Vec::new();
    for (source, normal, at) in cases {
        let what = format!("{source:?}");
        let id = add(&mut d, FeatureKind::ReferencePlane(source));
        let plane = d.reference_plane(id).unwrap();
        close3(plane.normal, normal, &what);
        close(plane.origin.dot(plane.normal), at, &what);
        made.push(id);
    }
    // A plane on a plane follows it, and other planes stay.
    run(&mut d, Command::EditFeature { id: low, kind: FeatureKind::ReferencePlane(top(9.0)) });
    for (id, at) in [(made[0], 7.0), (made[1], 11.0), (made[2], 3.0), (made[4], 20.0)] {
        let plane = d.reference_plane(id).unwrap();
        close(plane.origin.dot(plane.normal), at, "after its source moved");
    }

    // Tilting about X turns the normal towards -Y, and about Y towards +X.
    let (s, c) = 20.0_f64.to_radians().sin_cos();
    for (x, y, normal) in
        [(20.0, 0.0, [0.0, -s, c]), (-20.0, 0.0, [0.0, s, c]), (0.0, 20.0, [s, 0.0, c]), (0.0, -20.0, [-s, 0.0, c])]
    {
        let mut d = part();
        let tilted = PartingFeature { tilt_x_deg: x, tilt_y_deg: y, ..PartingFeature::on(top(2.0)) };
        let id = add(&mut d, FeatureKind::Parting(tilted));
        close3(d.reference_plane(id).unwrap().normal, normal, &format!("tilted {x} and {y}"));
    }
}

#[test]
fn edges_faces_and_walls_change_on_the_side_that_was_picked() {
    let mut failed = Vec::new();
    let whole = cuboid([10.0, 5.0, 0.0], [20.0, 11.0, 4.0]);
    let blend = |d: &Document, at: &[[f64; 3]], size: f64| BlendFeature {
        edges: at.iter().map(|p| d.edge_ref(edge(d, *p)).unwrap()).collect(),
        size,
        other_distance: None,
        fillet_style: FilletStyle::Circular,
    };
    // The upright edges at X 20 Y 5 and at X 10 Y 11.
    let (near, far) = ([20.0, 5.0, 2.0], [10.0, 11.0, 2.0]);
    // A radius r leaves (1 - pi/4) r² of a square corner out.
    let corner = 1.0 - PI / 4.0;
    for (what, picked, count) in [("one", vec![near], 1.0), ("two", vec![near, far], 2.0)] {
        every(&mut failed, what, || {
            let mut d = block(4.0);
            let round = blend(&d, &picked, 2.0);
            add(&mut d, FeatureKind::Fillet(round));
            close(volume(&d), 240.0 - count * corner * 4.0 * 4.0, &format!("{what} rounded"));
            let mut d = block(4.0);
            let bevel = blend(&d, &picked, 2.0);
            add(&mut d, FeatureKind::Chamfer(bevel));
            close(volume(&d), 240.0 - count * 2.0 * 4.0, &format!("{what} bevelled"));
        });
    }
    // From 1 mm at the lower end to 2 mm at the higher end, and swapped.
    for (reverse, low, high) in [(false, 1.0, 4.0), (true, 4.0, 1.0)] {
        every(&mut failed, &format!("variable fillet, reversed {reverse}"), || {
            let mut d = block(4.0);
            let style = FilletStyle::Variable { end_radius: 2.0, reverse };
            let round = BlendFeature { fillet_style: style, ..blend(&d, &[near], 1.0) };
            add(&mut d, FeatureKind::Fillet(round));
            let t = d.kernel().topology(d.body().unwrap()).unwrap();
            for (normal, at, squared) in [(-Vec3::Z, 0.0, low), (Vec3::Z, 4.0, high)] {
                let area = t.face(face(&d, normal, at)).unwrap().area;
                close(area, 60.0 - corner * squared, &format!("variable, reversed {reverse}, Z {at}"));
            }
        });
    }
    // Two distances: the first is measured on the face the chamfer names as its first.
    for (first, second) in [(1.0, 2.0), (2.0, 1.0)] {
        every(&mut failed, &format!("bevel {first} by {second}"), || {
            let mut d = block(4.0);
            let first_face = d.kernel().chamfer_first_face(d.body().unwrap(), edge(&d, near)).unwrap();
            // The front face runs along X and the right face along Y.
            let (x, y) = if first_face == face(&d, -Vec3::Y, -5.0) { (first, second) } else { (second, first) };
            let bevel = BlendFeature { other_distance: Some(second), ..blend(&d, &[near], first) };
            add(&mut d, FeatureKind::Chamfer(bevel));
            let wedge = (x * y / 2.0 * 4.0, [20.0 - x / 3.0, 5.0 + y / 3.0, 2.0]);
            is_piece(&d, less(whole, &[wedge]), &format!("bevel {first} by {second}"));
        });
    }

    // A wall of 1 mm, left out where a face is open.
    let (up, down, right) = ((Vec3::Z, 4.0), (-Vec3::Z, 0.0), (Vec3::X, 20.0));
    for (what, open, low, high) in [
        ("closed", vec![], [11.0, 6.0, 1.0], [19.0, 10.0, 3.0]),
        ("top", vec![up], [11.0, 6.0, 1.0], [19.0, 10.0, 4.0]),
        ("bottom", vec![down], [11.0, 6.0, 0.0], [19.0, 10.0, 3.0]),
        ("top and right", vec![up, right], [11.0, 6.0, 1.0], [20.0, 10.0, 4.0]),
        ("top, bottom and right", vec![up, down, right], [11.0, 6.0, 0.0], [20.0, 10.0, 4.0]),
    ] {
        every(&mut failed, &format!("shell open at {what}"), || {
            let mut d = block(4.0);
            let open_faces = ShellOpenings::Faces(open.iter().map(|(n, at)| face_ref(&d, *n, *at)).collect());
            add(&mut d, FeatureKind::Shell(ShellFeature { open_faces, thickness: FieldGrade::Constant(1.0) }));
            is_piece(&d, less(whole, &[cuboid(low, high)]), &format!("shell open at {what}"));
        });
    }

    // The right face leans in above the neutral plane: X = 20 - (z - neutral) tan(angle).
    for (angle, neutral, reverse, sign) in
        [(10.0_f64, 0.0, false, 1.0), (10.0, 0.0, true, -1.0), (-10.0, 0.0, false, -1.0), (10.0, 4.0, false, 1.0)]
    {
        every(&mut failed, &format!("draft {angle} from Z {neutral}, reversed {reverse}"), || {
            let mut d = block(4.0);
            let kind = FeatureKind::Draft(DraftFeature {
                faces: vec![face_ref(&d, Vec3::X, 20.0)],
                neutral: PlaneRef::Datum { datum: DatumPlane::Top, offset: neutral },
                pull: Some(PullRef::Axis { axis: DatumAxis::Z }),
                angle,
                reverse,
            });
            add(&mut d, kind);
            let lean = sign * angle.abs().to_radians().tan();
            let what = format!("draft {angle} from Z {neutral}, reversed {reverse}");
            close(volume(&d), 240.0 - 6.0 * lean * (8.0 - 4.0 * neutral), &what);
            let widest = 20.0 + (lean * neutral).max(lean * (neutral - 4.0));
            close(reach(&d).1.x, widest, &what);
        });
    }

    // The top face made into a plate of 1.5 mm, above or below it.
    for (side, low, high) in [(ThickenSide::Front, 4.0, 5.5), (ThickenSide::Back, 2.5, 4.0)] {
        every(&mut failed, &format!("thicken {side:?}"), || {
            let mut d = block(4.0);
            let faces = vec![face_ref(&d, Vec3::Z, 4.0)];
            add(&mut d, FeatureKind::Thicken(ThickenFeature { faces, thickness: FieldGrade::Constant(1.5), side }));
            is_piece(&d, cuboid([10.0, 5.0, low], [20.0, 11.0, high]), &format!("thicken {side:?}"));
        });
    }

    // Cut at X 13, keeping either side.
    for (normal, keep_above, low, high) in
        [(1.0, true, 13.0, 20.0), (1.0, false, 10.0, 13.0), (-1.0, true, 10.0, 13.0), (-1.0, false, 13.0, 20.0)]
    {
        every(&mut failed, &format!("split {normal}, above {keep_above}"), || {
            let mut d = block(4.0);
            let split = ShapeEdit::Split { point: [13.0, 0.0, 0.0], normal: [normal, 0.0, 0.0], keep_above };
            add(&mut d, FeatureKind::Shape(split));
            spans(&d, [low, 5.0, 0.0], [high, 11.0, 4.0], &format!("split {normal}, above {keep_above}"));
        });
    }

    // A box open at the bottom with its inside ceiling at Z 3. The rib hangs 2 mm down from it
    // along Y 7. Its line is drawn on the ceiling, which looks down, so there Y runs the other way.
    for (ends, low, high) in [(RibEnds::IntoWalls, 11.0, 19.0), (RibEnds::AsDrawn, 12.0, 17.0)] {
        every(&mut failed, &format!("rib {ends:?}"), || {
            for thickness in [RibThickness::Length { thickness: 0.5 }, RibThickness::Wall { percent: 25.0 }] {
                let mut d = part();
                let flat = PartingFeature { draft_deg: 0.0, wall: 2.0, ..PartingFeature::on(top(0.0)) };
                let parting = add(&mut d, FeatureKind::Parting(flat));
                let s = rect(&mut d, top(0.0), (15.0, 8.0), (10.0, 6.0));
                add(&mut d, boss(s, 4.0));
                let s = rect(&mut d, top(0.0), (15.0, 8.0), (8.0, 4.0));
                add(&mut d, extrusion(s, ExtrudeOp::Cut, blind(3.0), false, ExtrudeOptions::default()));
                let rib = FeatureKind::Rib(RibFeature {
                    parting,
                    start: PlasticStart::Face { face: face_ref(&d, -Vec3::Z, -3.0) },
                    from: P2::new(12.0, -7.0),
                    to: P2::new(17.0, -7.0),
                    height: 2.0,
                    thickness,
                    ends,
                    draft_deg: Some(0.0),
                });
                add(&mut d, rib);
                let (v, at) = cuboid([low, 6.75, 1.0], [high, 7.25, 3.0]);
                let hollow = cuboid([11.0, 6.0, 0.0], [19.0, 10.0, 3.0]);
                is_piece(&d, less(whole, &[hollow, (-v, at)]), &format!("rib {ends:?}, {thickness:?}"));
            }
        });
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

#[test]
fn copies_stand_in_every_place_but_the_skipped_ones() {
    let mut failed = Vec::new();
    // A plate X -25 to 35, Y -22 to 28, 2 mm thick, with a 2 by 3 post, 3 mm high, at (12, 4).
    let plate = || {
        let mut d = part();
        let s = rect(&mut d, top(0.0), (5.0, 3.0), (60.0, 50.0));
        add(&mut d, boss(s, 2.0));
        let s = rect(&mut d, top(2.0), (12.0, 4.0), (2.0, 3.0));
        let post = add(&mut d, boss(s, 3.0));
        (d, post)
    };
    let row = |direction, spacing, count| Some(PatternRow { direction, spacing, count });
    let line = |direction, count, second| PatternSpec::Linear { direction, spacing: 7.0, count, second };
    let cases = [
        ("a row", line(Vec3::X, 3, None), vec![], vec![(12.0, 4.0), (19.0, 4.0), (26.0, 4.0)]),
        ("a row reversed", line(-Vec3::X, 3, None), vec![], vec![(12.0, 4.0), (5.0, 4.0), (-2.0, 4.0)]),
        ("a longer direction", line(Vec3::Y * 5.0, 2, None), vec![], vec![(12.0, 4.0), (12.0, 11.0)]),
        ("last of a row skipped", line(Vec3::X, 3, None), vec![[2, 0]], vec![(12.0, 4.0), (19.0, 4.0)]),
        (
            "a grid",
            line(Vec3::X, 2, row(Vec3::Y, 6.0, 3)),
            vec![],
            vec![(12.0, 4.0), (19.0, 4.0), (12.0, 10.0), (19.0, 10.0), (12.0, 16.0), (19.0, 16.0)],
        ),
        (
            "a grid with its second way reversed and two skipped",
            line(Vec3::X, 2, row(-Vec3::Y, 6.0, 3)),
            vec![[1, 0], [0, 2]],
            vec![(12.0, 4.0), (12.0, -2.0), (19.0, -2.0), (19.0, -8.0)],
        ),
    ];
    for (what, layout, skipped, want) in cases {
        every(&mut failed, what, || {
            let (mut d, post) = plate();
            add(&mut d, FeatureKind::Pattern(PatternFeature { layout, source: Some(post), skipped }));
            same_places(&tops(&d, 5.0), &want, what);
            close(volume(&d), 6000.0 + 18.0 * f64::from(u32::try_from(want.len()).unwrap()), what);
        });
    }

    // A whole body goes in a row, and a second direction of one row changes nothing about it.
    for (what, second) in [("a row of blocks", None), ("with one row", row(Vec3::Y, 9.0, 1))] {
        every(&mut failed, what, || {
            let mut d = block(10.0);
            let layout = PatternSpec::Linear { direction: Vec3::X, spacing: 15.0, count: 3, second };
            add(&mut d, FeatureKind::Pattern(PatternFeature { layout, source: None, skipped: vec![] }));
            weighs(&d, 1_800.0, [30.0, 8.0, 5.0], what);
        });
    }

    // Around an axis at (2, 1): the post is (10, 3) from it. Counter-clockwise about +Z. A repeated
    // feature turns by quarter and half turns only; the angle is from one copy to the next.
    for (axis, sense, count, angle) in
        [(Vec3::Z, 1.0_f64, 3, 90.0_f64), (-Vec3::Z, -1.0, 3, 90.0), (Vec3::Z, 1.0, 2, 180.0), (Vec3::Z, 1.0, 4, 90.0)]
    {
        every(&mut failed, &format!("around {axis:?}, {angle} degrees"), || {
            let (mut d, post) = plate();
            let layout =
                PatternSpec::Circular { axis_origin: Vec3::new(2.0, 1.0, 0.0), axis_direction: axis, count, angle };
            add(&mut d, FeatureKind::Pattern(PatternFeature { layout, source: Some(post), skipped: Vec::new() }));
            let want: Vec<_> = (0..count)
                .map(|i| (sense * angle * f64::from(i)).to_radians().sin_cos())
                .map(|(s, c)| (2.0 + 10.0 * c - 3.0 * s, 1.0 + 10.0 * s + 3.0 * c))
                .collect();
            same_places(&tops(&d, 5.0), &want, &format!("around {axis:?}"));
        });
    }
    let (mut d, post) = plate();
    let all = PatternFeature { layout: line(Vec3::X, 2, None), source: Some(post), skipped: vec![[0, 0]] };
    let add_all =
        Command::AddFeature { kind: FeatureKind::Pattern(all), name: None, position: None, via_assistant: false };
    if let Ok(made) = d.execute(add_all) {
        let status = d.status(made.created.unwrap()).unwrap();
        assert!(!status.is_ok(), "the original cannot be left out");
    }

    // The whole body, 14 mm apart.
    let mut d = block(4.0);
    let layout = PatternSpec::Linear { direction: Vec3::X, spacing: 14.0, count: 2, second: None };
    add(&mut d, FeatureKind::Pattern(PatternFeature { layout, source: None, skipped: Vec::new() }));
    weighs(&d, 480.0, [15.0 + 7.0, 8.0, 2.0], "two whole bodies");

    // Mirrored in X 8 the block lies at X -4 to 6; in its own face X 10 it lies at X 0 to 10.
    for (what, own_face, keep_original, v, x) in [
        ("both", false, true, 480.0, 8.0),
        ("only the reflection", false, false, 240.0, 1.0),
        ("both in a face", true, true, 480.0, 10.0),
        ("only the reflection in a face", true, false, 240.0, 5.0),
    ] {
        every(&mut failed, what, || {
            let mut d = block(4.0);
            let plane = if own_face {
                PlaneRef::Face { face: face_ref(&d, -Vec3::X, -10.0) }
            } else {
                PlaneRef::Datum { datum: DatumPlane::Right, offset: 8.0 }
            };
            add(&mut d, FeatureKind::Mirror(MirrorFeature { plane, keep_original, sources: Vec::new() }));
            weighs(&d, v, [x, 8.0, 2.0], what);
        });
    }

    // The block and a second one at X 17 to 23, Y 8 to 12, Z 0 to 2. They share X 17 to 20, Y 8 to 11.
    let (a, b) = (cuboid([10.0, 5.0, 0.0], [20.0, 11.0, 4.0]), cuboid([17.0, 8.0, 0.0], [23.0, 12.0, 2.0]));
    let shared = cuboid([17.0, 8.0, 0.0], [20.0, 11.0, 2.0]);
    for (operation, want) in [
        (BooleanOp::Union, less(a, &[(-b.0, b.1), shared])),
        (BooleanOp::Subtract, less(a, &[shared])),
        (BooleanOp::Intersect, shared),
    ] {
        every(&mut failed, &format!("{operation:?}"), || {
            let mut d = block(4.0);
            let s = rect(&mut d, top(0.0), (20.0, 10.0), (6.0, 4.0));
            add_to(&mut d, 1, boss(s, 2.0));
            assert_eq!(d.live_bodies().len(), 2);
            add(&mut d, FeatureKind::Combine { operation, tool: 1 });
            assert_eq!(d.live_bodies().len(), 1, "the tool is used up");
            is_piece(&d, want, &format!("{operation:?}"));
        });
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// A round hole right through the face of `d` that looks up at Z 20.
fn drilled(d: &mut Document, at: (f64, f64), diameter: f64) -> FeatureId {
    let hole = HoleFeature {
        face: face_ref(d, Vec3::Z, 20.0),
        points: vec![P2::new(at.0, at.1)],
        diameter,
        depth: HoleDepth::Through,
        tip: HoleTip::Flat,
        head: None,
        thread: None,
        sketch: None,
        wizard: None,
        stages: Vec::new(),
    };
    add(d, FeatureKind::Hole(hole))
}

/// A mirror in the Right plane, moved `offset` along X.
fn reflect(d: &mut Document, offset: f64, sources: &[FeatureId]) -> FeatureId {
    let plane = PlaneRef::Datum { datum: DatumPlane::Right, offset };
    try_add(d, FeatureKind::Mirror(MirrorFeature { plane, keep_original: true, sources: sources.to_vec() }))
}

#[test]
fn a_mirror_copies_the_features_it_names_or_the_whole_body() {
    // A block X -30 to 30, Y -20 to 20, Z 0 to 20, with an 8 mm hole right through at (21, -10).
    let holed = || {
        let mut d = part();
        let s = rect(&mut d, top(0.0), (0.0, 0.0), (60.0, 40.0));
        add(&mut d, boss(s, 20.0));
        let hole = drilled(&mut d, (21.0, -10.0), 8.0);
        (d, hole)
    };
    let hole_volume = PI * 16.0 * 20.0;
    let one = 48_000.0 - hole_volume;

    // The hole alone gets its image at (-21, -10). It follows an edit of the hole.
    let (mut d, hole) = holed();
    reflect(&mut d, 0.0, &[hole]);
    let two = 48_000.0 - 2.0 * hole_volume;
    weighs(&d, two, [0.0, 20.0 * hole_volume / two, 10.0], "the hole mirrored");
    let FeatureKind::Hole(mut wider) = d.feature(hole).unwrap().kind.clone() else { panic!() };
    wider.diameter = 10.0;
    run(&mut d, Command::EditFeature { id: hole, kind: FeatureKind::Hole(wider) });
    close(volume(&d), 48_000.0 - 2.0 * PI * 25.0 * 20.0, "both holes widened");

    // Several: the hole, the chamfer round its rim, a pocket drawn on the top face, a post on
    // the top face and a rounded upright edge. Each is added once more on the other side.
    let (mut d, hole) = holed();
    let t = d.kernel().topology(d.body().unwrap()).unwrap();
    let rim = t.edges.iter().find(|e| e.curve == CurveKind::Circle && (e.midpoint.z - 20.0).abs() < 1e-6).unwrap();
    let bevel = BlendFeature {
        edges: vec![d.edge_ref(rim.id).unwrap()],
        size: 1.0,
        other_distance: None,
        fillet_style: FilletStyle::Circular,
    };
    let chamfer = add(&mut d, FeatureKind::Chamfer(bevel));
    let on_top = |d: &Document| SketchPlane::Face { face: face_ref(d, Vec3::Z, 20.0) };
    let plane = on_top(&d);
    let s = rect(&mut d, plane, (15.0, 8.0), (10.0, 6.0));
    let pocket = add(&mut d, extrusion(s, ExtrudeOp::Cut, blind(5.0), true, ExtrudeOptions::default()));
    let plane = on_top(&d);
    let s = rect(&mut d, plane, (22.0, 14.0), (4.0, 4.0));
    let post = add(&mut d, boss(s, 5.0));
    let round = BlendFeature {
        edges: vec![d.edge_ref(edge(&d, [30.0, -20.0, 10.0])).unwrap()],
        size: 3.0,
        other_distance: None,
        fillet_style: FilletStyle::Circular,
    };
    let round = add(&mut d, FeatureKind::Fillet(round));
    // The chamfer takes a right triangle of 1 mm legs, its middle 4 1/3 from the hole's axis.
    let ring = PI * 13.0 / 3.0;
    let corner = (1.0 - PI / 4.0) * 9.0 * 20.0;
    let taken = hole_volume + ring + 300.0 + corner - 80.0;
    close(volume(&d), 48_000.0 - taken, "the five features");
    // Named out of order, they are taken in the tree's.
    let mirror = reflect(&mut d, 0.0, &[round, chamfer, post, hole, pocket]);
    assert_eq!(d.status(mirror), Some(&FeatureStatus::Ok));
    close(volume(&d), 48_000.0 - 2.0 * taken, "the five features mirrored");
    close(d.kernel().mass_properties(d.body().unwrap()).unwrap().centroid.x, 0.0, "even about the plane");
    let saved = d.to_bytes().unwrap();
    let reopened = Document::from_bytes(&saved, Arc::new(CatallaxKernel::new())).unwrap();
    close(volume(&reopened), 48_000.0 - 2.0 * taken, "reopened");
    run(&mut d, Command::SetSuppressed { id: pocket, suppressed: true });
    assert!(!d.status(mirror).unwrap().is_ok(), "a source that is not there cannot be mirrored");

    // The whole body: half the block mirrored in its own face X 0.
    let mut d = part();
    let s = rect(&mut d, top(0.0), (15.0, 0.0), (30.0, 40.0));
    add(&mut d, boss(s, 20.0));
    drilled(&mut d, (21.0, -10.0), 8.0);
    reflect(&mut d, 0.0, &[]);
    close(volume(&d), 2.0 * (24_000.0 - hole_volume), "the half made whole");

    // An image that is not what was asked for is refused and the part stays.
    let refused = |mut d: Document, offset: f64, sources: &[FeatureId], before: f64, why: &str| {
        let mirror = reflect(&mut d, offset, sources);
        let status = d.status(mirror).unwrap();
        assert!(matches!(status, FeatureStatus::Failed(said) if said.contains(why)), "{why}: {status:?}");
        close(volume(&d), before, why);
    };
    // The whole body's image would fill the hole.
    let (d, _) = holed();
    refused(d, 0.0, &[], one, "fills Hole1");
    // The hole's image at X -71 misses the part.
    let (d, hole) = holed();
    refused(d, -25.0, &[hole], one, "it misses the part");
    // A hole in the mirror plane is its own image.
    let (mut d, _) = holed();
    let middle = drilled(&mut d, (0.0, 10.0), 8.0);
    refused(d, 0.0, &[middle], one - hole_volume, "changes nothing");
    // A post's image at X -72 stands on nothing.
    let (mut d, _) = holed();
    let plane = on_top(&d);
    let s = rect(&mut d, plane, (22.0, 14.0), (4.0, 4.0));
    let post = add(&mut d, boss(s, 5.0));
    refused(d, -25.0, &[post], one + 80.0, "does not touch the part");
    // The image of a pin through the block at (-21, -10) would fill the hole.
    let (mut d, _) = holed();
    let s = rect(&mut d, top(0.0), (-21.0, -10.0), (10.0, 10.0));
    let pin = add(&mut d, boss(s, 25.0));
    refused(d, 0.0, &[pin], one + 500.0, "fills Hole1");
}

#[test]
fn holes_take_their_shape_out_of_the_face_they_start_on() {
    // A plate X 10 to 40, Y 5 to 25, Z 0 to 10. Holes of radius 2 at (20, 12).
    let whole = cuboid([10.0, 5.0, 0.0], [40.0, 25.0, 10.0]);
    let round = |radius: f64, low: f64, high: f64| {
        (PI * radius * radius * (high - low), [20.0, 12.0, f64::midpoint(low, high)])
    };
    let hole = |d: &Document, from_top: bool| HoleFeature {
        face: if from_top { face_ref(d, Vec3::Z, 10.0) } else { face_ref(d, -Vec3::Z, 0.0) },
        // Seen from below, Y runs the other way.
        points: vec![P2::new(20.0, if from_top { 12.0 } else { -12.0 })],
        diameter: 4.0,
        depth: HoleDepth::Through,
        tip: HoleTip::Flat,
        head: None,
        thread: None,
        sketch: None,
        wizard: None,
        stages: Vec::new(),
    };
    let plate = || {
        let mut d = part();
        let s = rect(&mut d, top(0.0), (25.0, 15.0), (30.0, 20.0));
        add(&mut d, boss(s, 10.0));
        d
    };
    let six = HoleDepth::Blind { depth: 6.0 };
    let bore = Some(HoleHead::Counterbore { diameter: 8.0, depth: 3.0 });
    let sink = Some(HoleHead::Countersink { diameter: 8.0, angle_deg: 90.0 });
    // Beside the hole a 3 mm counterbore takes pi (16 - 4) 3. A 90 degree countersink is 2 mm
    // deep: the integral of (4 - t)² - 4 is 32/3, with its middle 0.625 mm down.
    let ring = (36.0 * PI, [20.0, 12.0, 8.5]);
    let cone = (32.0 / 3.0 * PI, [20.0, 12.0, 10.0 - 0.625]);
    for (what, from_top, depth, head, taken) in [
        ("through", true, HoleDepth::Through, None, vec![round(2.0, 0.0, 10.0)]),
        ("blind", true, six, None, vec![round(2.0, 4.0, 10.0)]),
        ("blind from below", false, six, None, vec![round(2.0, 0.0, 6.0)]),
        ("counterbored", true, HoleDepth::Through, bore, vec![round(2.0, 0.0, 10.0), ring]),
        ("blind and counterbored", true, six, bore, vec![round(2.0, 4.0, 10.0), ring]),
        ("countersunk", true, HoleDepth::Through, sink, vec![round(2.0, 0.0, 10.0), cone]),
    ] {
        let mut d = plate();
        let kind = FeatureKind::Hole(HoleFeature { depth, head, ..hole(&d, from_top) });
        add(&mut d, kind);
        is_piece(&d, less(whole, &taken), what);
    }

    // A 90 degree drill point is 2 mm high and lies below the full-size depth.
    let mut d = plate();
    let kind = FeatureKind::Hole(HoleFeature { depth: six, tip: HoleTip::Cone { angle_deg: 90.0 }, ..hole(&d, true) });
    add(&mut d, kind);
    let point = (PI * 4.0 * 2.0 / 3.0, [20.0, 12.0, 4.0 - 0.5]);
    is_piece(&d, less(whole, &[round(2.0, 4.0, 10.0), point]), "drill point");

    // Three points make three holes.
    let mut d = plate();
    let points = vec![P2::new(20.0, 12.0), P2::new(30.0, 12.0), P2::new(35.0, 20.0)];
    let kind = FeatureKind::Hole(HoleFeature { points, ..hole(&d, true) });
    add(&mut d, kind);
    let at = |x, y| (40.0 * PI, [x, y, 5.0]);
    is_piece(&d, less(whole, &[at(20.0, 12.0), at(30.0, 12.0), at(35.0, 20.0)]), "three holes");

    // ISO 261 coarse pitches, and the ISO 2306 tap drills: about the size less the pitch.
    for (size, drill, inside, outside) in [
        (6.0, 5.0, "M6x1-6H", "M6x1-6g"),
        (8.0, 6.8, "M8x1.25-6H", "M8x1.25-6g"),
        (10.0, 8.5, "M10x1.5-6H", "M10x1.5-6g"),
    ] {
        let thread = HoleThread::coarse(metric(size).unwrap());
        assert_eq!(thread.designation(), inside);
        assert_eq!(HoleThread::coarse_on_shaft(metric(size).unwrap()).designation(), outside);
        close(thread.tap_drill(), drill, inside);
        let mut d = plate();
        let tapped = FeatureKind::Hole(HoleFeature { diameter: drill, thread: Some(thread), ..hole(&d, true) });
        add(&mut d, tapped);
        is_piece(&d, less(whole, &[round(drill / 2.0, 0.0, 10.0)]), inside);
    }
}

#[test]
fn sheet_metal_folds_the_chosen_way_and_unfolds_to_its_bend_allowance() {
    // 2 mm sheet, inside radius 3, K factor 0.4: a bend of a radians is a (3 + 0.8) long, and
    // takes 5 tan(a / 2) off each outside length, but no more than at 90 degrees.
    let sheet = || SheetSettings { k_factor: 0.4, ..SheetSettings::new(2.0, 3.0) };
    let base = |sheet: SheetSettings, flip: bool| {
        let mut d = part();
        let sketch = rect(&mut d, top(0.0), (30.0, 20.0), (40.0, 20.0));
        add(&mut d, FeatureKind::BaseFlange(BaseFlangeFeature { sketch, sheet, width: None, flip }));
        d
    };
    spans(&base(sheet(), false), [10.0, 10.0, 0.0], [50.0, 30.0, 2.0], "plate");
    spans(&base(sheet(), true), [10.0, 10.0, -2.0], [50.0, 30.0, 0.0], "plate flipped");

    let flat_size = |d: &Document| {
        let mut size = d.flat_pattern().unwrap().unwrap().size;
        size.sort_by(f64::total_cmp);
        (size[1], size[0])
    };
    let bend = |degrees: f64, radius: f64| degrees.to_radians() * (radius + 0.8);
    let quarter = bend(90.0, 3.0);
    let back = 5.0 * 22.5_f64.to_radians().tan();
    let (s, c) = 45.0_f64.to_radians().sin_cos();
    // Each case: a change to a 15 mm flange, the top or bottom edge at X 50, then the highest X, the
    // lowest and highest Z, and the unfolded length.
    type Change = fn(&mut EdgeFlangeFeature);
    let cases: [(&str, bool, Change, f64, f64, f64, f64); 9] = [
        ("up", true, |_| (), 50.0, 0.0, 15.0, 45.0 + quarter),
        ("flipped", true, |f| f.flip = true, 50.0, -13.0, 2.0, 45.0 + quarter),
        ("bottom edge", false, |_| (), 50.0, -13.0, 2.0, 45.0 + quarter),
        ("bottom edge flipped", false, |f| f.flip = true, 50.0, 0.0, 15.0, 45.0 + quarter),
        ("flat length", true, |f| f.length_from = FlangeLength::Flat, 50.0, 0.0, 20.0, 50.0 + quarter),
        ("own radius", true, |f| f.radius = Some(1.0), 50.0, 0.0, 15.0, 49.0 + bend(90.0, 1.0)),
        ("no setback", true, |f| f.setback = Some(0.0), 55.0, 0.0, 15.0, 50.0 + quarter),
        (
            "45 degrees",
            true,
            |f| f.angle_deg = 45.0,
            50.0 + 15.0 * c,
            0.0,
            15.0 * s + 2.0 * c,
            55.0 - 2.0 * back + bend(45.0, 3.0),
        ),
        ("longer", true, |f| f.length = 21.0, 50.0, 0.0, 21.0, 51.0 + quarter),
    ];
    for (what, upper, change, x, low, high, unfolded) in cases {
        let mut d = base(sheet(), false);
        let picked = d.edge_ref(edge(&d, [50.0, 20.0, if upper { 2.0 } else { 0.0 }])).unwrap();
        let mut flange = EdgeFlangeFeature::new(picked, 15.0);
        change(&mut flange);
        let angle = flange.angle_deg;
        add(&mut d, FeatureKind::EdgeFlange(flange));
        spans(&d, [10.0, 10.0, low], [x, 30.0, high], what);
        let (long, wide) = flat_size(&d);
        close(long, unfolded, what);
        close(wide, 20.0, what);
        let bends = d.flat_pattern().unwrap().unwrap().bends;
        assert_eq!(bends.len(), 1, "{what}");
        close(bends[0].angle_deg, angle, what);
        assert_eq!(bends[0].up, high > 10.0, "{what}");
    }

    // Offset 4 and width 10 from the left end. Looking out over the edge along +X, left is +Y.
    let mut d = base(sheet(), false);
    let picked = d.edge_ref(edge(&d, [50.0, 20.0, 2.0])).unwrap();
    let narrow = EdgeFlangeFeature { offset: 4.0, width: Some(10.0), ..EdgeFlangeFeature::new(picked, 15.0) };
    add(&mut d, FeatureKind::EdgeFlange(narrow));
    let t = d.kernel().topology(d.body().unwrap()).unwrap();
    let tip = t.face(face(&d, Vec3::Z, 15.0)).unwrap();
    close(tip.area, 10.0 * 2.0, "the narrow flange's tip");
    close3(tip.centroid, [49.0, 21.0, 15.0], "the narrow flange's tip");
    close(flat_size(&d).0, 45.0 + quarter, "the narrow flange unfolded");

    // A bend table replaces the K factor: 40 + 15 - 8 by deduction, 40 + 15 - 10 + 7 by allowance.
    for (measure, value, unfolded) in [(BendMeasure::Deduction, 8.0, 47.0), (BendMeasure::Allowance, 7.0, 52.0)] {
        let rows = vec![BendRow { thickness: 2.0, radius: 3.0, angle_deg: 90.0, value }];
        let mut d = base(SheetSettings { table: Some(BendTable { measure, rows }), ..sheet() }, false);
        let picked = d.edge_ref(edge(&d, [50.0, 20.0, 2.0])).unwrap();
        add(&mut d, FeatureKind::EdgeFlange(EdgeFlangeFeature::new(picked, 15.0)));
        close(flat_size(&d).0, unfolded, &format!("{measure:?} table"));
    }

    // An L of 20 along X and 15 up, 12 wide. The sheet lies inside the drawn L, or outside it.
    for (flip, low, high, taken) in
        [(false, [0.0, -12.0, 0.0], [20.0, 0.0, 15.0], 5.0), (true, [0.0, -12.0, -2.0], [22.0, 0.0, 15.0], 3.0)]
    {
        let mut d = part();
        let sketch = draw(&mut d, on(DatumPlane::Front, 0.0), |s| {
            let a = s.add(EntityKind::Line { a: P2::new(0.0, 0.0), b: P2::new(20.0, 0.0) }, false);
            let b = s.add(EntityKind::Line { a: P2::new(20.0, 0.0), b: P2::new(20.0, 15.0) }, false);
            s.constrain(ConstraintKind::Coincident { a: PointRef::new(a, 1), b: PointRef::new(b, 0) });
        });
        let strip = BaseFlangeFeature { sketch, sheet: sheet(), width: Some(12.0), flip };
        add(&mut d, FeatureKind::BaseFlange(strip));
        let what = format!("an L, flipped {flip}");
        spans(&d, low, high, &what);
        close(flat_size(&d).0, 35.0 - 2.0 * taken + quarter, &what);
    }
}

#[test]
fn suppressing_rolling_back_and_reordering_change_the_part_and_come_back() {
    // The block (240), a notch of 2 by 1 through all of it, then 2 mm more on top (120).
    let mut d = block(4.0);
    let s = rect(&mut d, top(0.0), (13.0, 5.0), (2.0, 2.0));
    let cut = add(&mut d, extrusion(s, ExtrudeOp::Cut, EndCondition::ThroughAll, false, ExtrudeOptions::default()));
    let s = rect(&mut d, top(4.0), (15.0, 8.0), (10.0, 6.0));
    let lid = add(&mut d, boss(s, 2.0));
    let first = d.features()[1].id;
    close(volume(&d), 240.0 - 8.0 + 120.0, "in order");

    for (id, want) in [(cut, 360.0), (lid, 232.0)] {
        run(&mut d, Command::SetSuppressed { id, suppressed: true });
        assert_eq!(d.status(id), Some(&FeatureStatus::Suppressed));
        close(volume(&d), want, "one suppressed");
        run(&mut d, Command::SetSuppressed { id, suppressed: false });
        close(volume(&d), 352.0, "back again");
    }

    for (before, want) in [(lid, 232.0), (cut, 240.0)] {
        run(&mut d, Command::RollTo { before: Some(before) });
        assert_eq!(d.rollback(), Some(before));
        assert_eq!(d.status(lid), Some(&FeatureStatus::RolledBack));
        close(volume(&d), want, "rolled back");
    }
    run(&mut d, Command::RollTo { before: Some(first) });
    assert!(d.body().is_none(), "nothing is left before the first boss");
    run(&mut d, Command::RollTo { before: None });
    close(volume(&d), 352.0, "rolled to the end");

    // Moved to the end the notch goes through the lid too.
    run(&mut d, Command::MoveFeature { id: cut, position: 5 });
    assert_eq!(d.features().last().unwrap().id, cut);
    close(volume(&d), 360.0 - 2.0 * 6.0, "the notch last");
    d.undo().unwrap();
    close(volume(&d), 352.0, "undone");
    d.redo().unwrap();
    close(volume(&d), 348.0, "redone");
    let order: Vec<FeatureId> = d.features().iter().map(|f| f.id).collect();
    assert!(d.execute(Command::MoveFeature { id: cut, position: 0 }).is_err(), "a cut cannot come before its sketch");
    assert_eq!(d.features().iter().map(|f| f.id).collect::<Vec<_>>(), order);
    close(volume(&d), 348.0, "after the refusal");
    run(&mut d, Command::DeleteFeature { id: cut });
    close(volume(&d), 360.0, "deleted");
}

fn set(d: &mut Document, name: &str, expression: &str) {
    run(d, Command::SetValue { name: name.into(), expression: expression.into() });
}

fn value(d: &Document, name: &str) -> f64 {
    let all = d.values().summary();
    let found = all.as_array().unwrap().iter().find(|v| v["name"] == name).unwrap_or_else(|| panic!("no {name}"));
    found["value"].as_f64().unwrap()
}

#[test]
fn formulas_follow_the_rules_of_arithmetic_and_drive_each_configuration() {
    let mut d = part();
    set(&mut d, "w", "10");
    // As in a spreadsheet: powers go from the left, and a leading minus comes first.
    for (text, want) in [
        ("=2+3*4", 14.0),
        ("=(2+3)*4", 20.0),
        ("=10-4-3", 3.0),
        ("=24/4/2", 3.0),
        ("=24/4*2", 12.0),
        ("=2*3^2", 18.0),
        ("=2^3^2", 64.0),
        ("=-2^2", 4.0),
        ("2 cm + 5 mm", 25.0),
        ("1 in", 25.4),
        ("0.5 m - 1 cm", 490.0),
        ("w / 4 + 1", 3.5),
        ("=MAX(3,9,4)", 9.0),
        ("=MIN(3,9,4)", 3.0),
        ("=SUM(1,2,3)", 6.0),
        ("=ROUND(7/3,2)", 2.33),
        ("=IF(w>9,5,6)", 5.0),
        ("=IF(w>10,5,6)", 6.0),
    ] {
        set(&mut d, "answer", text);
        close(value(&d, "answer"), want, text);
    }
    set(&mut d, "a", "=w*2");
    set(&mut d, "b", "=a+1");
    for (name, text) in [
        ("a", "=b"),
        ("a", "=a"),
        ("w", "=b/2"),
        ("a", "=nobody+1"),
        ("a", "=(1+2"),
        ("a", "5 mm + 3 deg"),
        ("a", "4 xx"),
    ] {
        let refused = d.execute(Command::SetValue { name: name.into(), expression: text.into() });
        assert!(refused.is_err(), "{name} {text}");
        close(value(&d, "w"), 10.0, "w after a refusal");
        close(value(&d, "b"), 21.0, "b after a refusal");
    }
    run(&mut d, Command::RenameValue { name: "w".into(), to: "wide".into() });
    set(&mut d, "wide", "12");
    close(value(&d, "b"), 25.0, "b follows the renamed value");

    // A block of w by w - 4 by w / 5 + 2 with a notch that one configuration leaves out.
    let mut d = part();
    let mut dimensions = Vec::new();
    let sketch = draw(&mut d, top(0.0), |s| {
        dimensions = s.rectangle(P2::new(0.0, 0.0), 30.0, 20.0).unwrap().dimensions;
    });
    let body = add(&mut d, boss(sketch, 9.0));
    let s = rect(&mut d, top(0.0), (0.0, 0.0), (2.0, 1.0));
    let cut = add(&mut d, extrusion(s, ExtrudeOp::Cut, EndCondition::ThroughAll, false, ExtrudeOptions::default()));
    set(&mut d, "w", "10");
    let size = |i: usize| Input::Dimension { feature: sketch, constraint: dimensions[i] };
    for (input, text) in [(size(0), "=w"), (size(1), "=w-4"), (Input::Depth { feature: body }, "=w/5+2")] {
        run(&mut d, Command::Drive { input, expression: text.into() });
    }
    let sized = |d: &Document, x: f64, y: f64, z: f64, notch: bool, what: &str| {
        let (low, high) = reach(d);
        close3(high - low, [x, y, z], what);
        close(volume(d), (x * y - if notch { 2.0 } else { 0.0 }) * z, what);
    };
    sized(&d, 10.0, 6.0, 4.0, true, "driven");
    let turn_to = |d: &mut Document, name: &str| run(d, Command::ActivateConfiguration { name: name.into() });
    for name in ["Long", "Plain"] {
        run(&mut d, Command::AddConfiguration { name: name.into() });
    }
    let own =
        Command::SetConfigurationValue { configuration: "Long".into(), name: "w".into(), expression: "20".into() };
    run(&mut d, own);
    let without = Edit::Suppress { configuration: "Plain".into(), feature: cut, suppressed: Some(true) };
    run(&mut d, Command::EditParameters { edit: without });
    assert_eq!(d.values_table().columns, ["Default", "Long", "Plain"]);
    for _ in 0..2 {
        turn_to(&mut d, "Long");
        sized(&d, 20.0, 16.0, 6.0, true, "Long");
        turn_to(&mut d, "Plain");
        sized(&d, 10.0, 6.0, 4.0, false, "Plain");
        turn_to(&mut d, "Default");
        sized(&d, 10.0, 6.0, 4.0, true, "Default");
    }
    // The configuration without its own width follows the shared one.
    set(&mut d, "w", "15");
    sized(&d, 15.0, 11.0, 5.0, true, "Default, changed");
    turn_to(&mut d, "Plain");
    sized(&d, 15.0, 11.0, 5.0, false, "Plain, changed");
    turn_to(&mut d, "Long");
    sized(&d, 20.0, 16.0, 6.0, true, "Long, unchanged");
    turn_to(&mut d, "Default");
    run(&mut d, Command::EditParameters { edit: Edit::Delete { configuration: "Long".into() } });
    assert_eq!(d.values_table().columns, ["Default", "Plain"]);
}

#[test]
fn each_body_weighs_what_its_own_material_says() {
    // 240 mm³ about (15, 8, 2) and 6 * 4 * 5 = 120 mm³ about (43, -2, 2.5).
    let mut d = block(4.0);
    let s = rect(&mut d, top(0.0), (43.0, -2.0), (6.0, 4.0));
    add_to(&mut d, 1, boss(s, 5.0));
    let made_of = |name: &str, density: f64| {
        let mut material = Material::new(name.to_lowercase(), name);
        material.density_kg_m3 = Some(density);
        Some(material)
    };
    let whole = |material| Command::SetMaterial { material, default_appearance: None, scope: ConfigScope::All };
    let of_body =
        |body, material| Command::SetBodyMaterial { body, material, default_appearance: None, scope: ConfigScope::All };
    let weighs = |d: &Document, first: f64, second: f64, what: &str| {
        // 1 kg/m³ is 1e-9 kg/mm³.
        let (a, b) = (240.0 * first * 1e-9, 120.0 * second * 1e-9);
        let mass = d.mass(None).unwrap();
        close(mass.kg.without_mark() * 1e6, (a + b) * 1e6, what);
        close(mass.volume_mm3.without_mark(), 360.0, what);
        let at = |i: usize, p: f64, q: f64| close(mass.centre_mm[i], (a * p + b * q) / (a + b), what);
        at(0, 15.0, 43.0);
        at(1, 8.0, -2.0);
        at(2, 2.0, 2.5);
    };
    assert!(d.mass(None).is_err(), "no material, no mass");
    run(&mut d, whole(made_of("Steel", 7850.0)));
    weighs(&d, 7850.0, 7850.0, "all steel");
    run(&mut d, of_body(1, made_of("Aluminium", 2700.0)));
    weighs(&d, 7850.0, 2700.0, "the second in aluminium");
    run(&mut d, of_body(0, made_of("Brass", 8500.0)));
    weighs(&d, 8500.0, 2700.0, "the first in brass");
    run(&mut d, whole(made_of("Titanium", 4500.0)));
    weighs(&d, 8500.0, 2700.0, "bodies keep their own");
    run(&mut d, of_body(1, None));
    weighs(&d, 8500.0, 4500.0, "the second takes the part's again");
    d.undo().unwrap();
    weighs(&d, 8500.0, 2700.0, "undone");
}

/// A solid that rises from a height, up or down, about one upright line, by its area at each
/// distance from there. Simpson's rule is exact for areas that change with the square.
fn rise(from: f64, sense: f64, height: f64, at: (f64, f64), area: impl Fn(f64) -> f64) -> Piece {
    let (a, b, c) = (area(0.0), 4.0 * area(height / 2.0), area(height));
    let v = height / 6.0 * (a + b + c);
    let moment = height / 6.0 * (b * height / 2.0 + c * height);
    (v, [at.0, at.1, from + sense * moment / v])
}

/// Material that is added, for [less].
fn more((v, at): Piece) -> Piece {
    (-v, at)
}

/// The slope of a draft: how far a wall leans in over 1 mm.
fn lean(draft: f64) -> f64 {
    draft.to_radians().tan()
}

/// A plate X 10 to 50, Y 5 to 35 between two heights, one of them the parting plane at Z 0, with
/// a parting plane that states this draft and a wall of 2 mm.
fn moulded(draft: f64, low: f64, high: f64) -> (Document, FeatureId, Piece) {
    let mut d = part();
    let settings = PartingFeature { draft_deg: draft, wall: 2.0, ..PartingFeature::on(top(0.0)) };
    let parting = add(&mut d, FeatureKind::Parting(settings));
    let s = rect(&mut d, top(0.0), (30.0, 20.0), (40.0, 30.0));
    let down = low < 0.0;
    add(&mut d, extrusion(s, ExtrudeOp::Boss, blind(high - low), down, ExtrudeOptions::default()));
    (d, parting, cuboid([10.0, 5.0, low], [50.0, 35.0, high]))
}

/// The four flat walls of a rectangle this far inside the plate's outline. They look away from
/// its middle, or towards it.
fn walls_at(d: &Document, inside: f64, outwards: bool) {
    for (normal, at) in
        [(Vec3::X, 50.0 - inside), (-Vec3::X, -10.0 - inside), (Vec3::Y, 35.0 - inside), (-Vec3::Y, -5.0 - inside)]
    {
        if outwards {
            face(d, normal, at);
        } else {
            face(d, -normal, -at);
        }
    }
}

#[test]
fn a_lip_and_its_groove_leave_the_clearance_on_every_side() {
    // A lip 1.5 wide and 3 high. Left out, its inset is the wall of 2 and the clearance.
    let mut failed = Vec::new();
    for (what, inset, clearance, near) in [
        ("just inside the wall", None, 0.2, 2.2),
        ("with a wider gap", None, 0.5, 2.5),
        ("at its own inset", Some(1.0), 0.2, 1.0),
        ("without a gap", Some(3.0), 0.0, 3.0),
    ] {
        for (parts, own, draft) in
            [(0.0, None, 0.0_f64), (2.0, None, 2.0), (0.0, Some(2.0), 2.0), (2.0, Some(0.0), 0.0)]
        {
            every(&mut failed, &format!("{what}, draft {parts} and {own:?}"), || {
                let t = lean(draft);
                let room = |inside: f64| (40.0 - 2.0 * inside) * (30.0 - 2.0 * inside);
                // Both sides lean in towards the band's middle.
                let band = |near: f64, far: f64| move |h: f64| room(near + t * h) - room(far - t * h);
                let feature = |d: &Document, parting, groove| {
                    FeatureKind::Lip(LipFeature {
                        parting,
                        face: face_ref(d, Vec3::Z, 0.0),
                        inset,
                        width: 1.5,
                        height: 3.0,
                        clearance,
                        groove,
                        draft_deg: own,
                    })
                };
                let (mut d, parting, plate) = moulded(parts, -2.0, 0.0);
                let lip = feature(&d, parting, false);
                add(&mut d, lip);
                let raised = rise(0.0, 1.0, 3.0, (30.0, 20.0), band(near, near + 1.5));
                is_piece(&d, less(plate, &[more(raised)]), "lip");
                face(&d, Vec3::Z, 3.0);
                if draft < 0.1 {
                    walls_at(&d, near, true);
                    walls_at(&d, near + 1.5, false);
                }

                // The groove is wider by the clearance on each side, and deeper by it once.
                let (mut d, parting, plate) = moulded(parts, -10.0, 0.0);
                let groove = feature(&d, parting, true);
                add(&mut d, groove);
                let (near, far) = (near - clearance, near + 1.5 + clearance);
                let sunk = rise(0.0, -1.0, 3.0 + clearance, (30.0, 20.0), band(near, far));
                is_piece(&d, less(plate, &[sunk]), "groove");
                face(&d, Vec3::Z, -3.0 - clearance);
                if draft < 0.1 {
                    walls_at(&d, near, false);
                    walls_at(&d, far, true);
                }
            });
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

#[test]
fn bosses_ribs_hooks_and_windows_have_their_stated_sizes() {
    let mut failed = Vec::new();
    let drafts = [(0.0, None, 0.0_f64), (2.0, None, 2.0), (0.0, Some(2.0), 2.0), (2.0, Some(0.0), 0.0)];

    // Posts 6 across and 8 high at two places. A hole starts at the top and narrows going in; one
    // of 9 mm goes 1 mm into the plate.
    let places = [(18.0, 12.0), (40.0, 28.0)];
    for (parts, own, draft) in drafts {
        for hole in [None, Some(5.0), Some(9.0)] {
            for down in [false, true] {
                every(&mut failed, &format!("bosses {parts} {own:?}, hole {hole:?}, down {down}"), || {
                    let t = lean(draft);
                    let (sense, low, high) = if down { (-1.0, 0.0, 2.0) } else { (1.0, -2.0, 0.0) };
                    let (mut d, parting, plate) = moulded(parts, low, high);
                    let bosses = FeatureKind::Boss(BossFeature {
                        parting,
                        start: PlasticStart::Parting { flip: down },
                        points: places.iter().map(|p| P2::new(p.0, p.1)).collect(),
                        diameter: 6.0,
                        height: 8.0,
                        hole: hole.map(|depth| BossHole { diameter: 3.0, depth }),
                        draft_deg: own,
                    });
                    add(&mut d, bosses);
                    let round = |r: f64| move |h: f64| PI * (r - t * h) * (r - t * h);
                    let mut changes = Vec::new();
                    for at in places {
                        changes.push(more(rise(0.0, sense, 8.0, at, round(3.0))));
                        changes.extend(hole.map(|depth| rise(sense * 8.0, -sense, depth, at, round(1.5))));
                    }
                    is_piece(&d, less(plate, &changes), "bosses");
                });
            }
        }

        // A rib from (15, 10) to (27, 19), 15 long, 1.2 thick at its foot and 5 high.
        for thickness in [RibThickness::Length { thickness: 1.2 }, RibThickness::Wall { percent: 60.0 }] {
            every(&mut failed, &format!("rib {parts} {own:?}, {thickness:?}"), || {
                let t = lean(draft);
                let (mut d, parting, plate) = moulded(parts, -2.0, 0.0);
                let start = PlasticStart::Face { face: face_ref(&d, Vec3::Z, 0.0) };
                let rib = FeatureKind::Rib(RibFeature {
                    parting,
                    start,
                    from: P2::new(15.0, 10.0),
                    to: P2::new(27.0, 19.0),
                    height: 5.0,
                    thickness,
                    ends: RibEnds::AsDrawn,
                    draft_deg: own,
                });
                add(&mut d, rib);
                let area = |h: f64| (15.0 - 2.0 * t * h) * (1.2 - 2.0 * t * h);
                is_piece(&d, less(plate, &[more(rise(0.0, 1.0, 5.0, (21.0, 14.5), area))]), "rib");
            });
        }
    }

    // A hook: a beam 6 wide and 1.2 thick, its catch standing out 0.6 at 8 mm. The slope closes
    // over 0.6 / tan(lead). The window for it is wider by the gap on each side, and starts and
    // ends by the gap below and above the catch.
    let ways = [(0.0, Vec3::X), (90.0, Vec3::Y), (180.0, -Vec3::X), (270.0, -Vec3::Y)];
    let snap = |parting, start, places: &[(P2, f64)], lead_deg, clearance, window| SnapFeature {
        parting,
        start,
        places: places.iter().map(|&(point, angle_deg)| SnapPlace { point, angle_deg }).collect(),
        width: 6.0,
        thickness: 1.2,
        length: 8.0,
        catch: 0.6,
        lead_deg,
        clearance,
        window,
        draft_deg: None,
    };
    for (angle, way) in ways {
        for lead in [30.0_f64, 45.0] {
            every(&mut failed, &format!("hook at {angle}, lead {lead}"), || {
                let (mut d, parting, plate) = moulded(0.0, -2.0, 0.0);
                let start = PlasticStart::Face { face: face_ref(&d, Vec3::Z, 0.0) };
                let hook = snap(parting, start, &[(P2::new(24.0, 17.0), angle)], lead, 0.2, false);
                let (head, slope) = (hook.head(0.0), 0.6 / lead.to_radians().tan());
                assert!(head > slope, "the slope ends below the beam's top");
                add(&mut d, FeatureKind::Snap(hook));
                let beam = rise(0.0, 1.0, 8.0 + head, (24.0, 17.0), |_| 1.2 * 6.0);
                let out = 0.6 + 0.6 / 3.0;
                let catch = (6.0 * 0.6 * slope / 2.0, [24.0 + out * way.x, 17.0 + out * way.y, 8.0 + slope / 3.0]);
                is_piece(&d, less(plate, &[more(beam), more(catch)]), "hook");
                let foot = 24.0 * way.x + 17.0 * way.y;
                face(&d, -way, 0.6 - foot);
                let t = d.kernel().topology(d.body().unwrap()).unwrap();
                let ledge = t.face(face(&d, -Vec3::Z, -8.0)).unwrap();
                close(ledge.area, 6.0 * 0.6, "the catch's flat side");
            });
        }
    }

    // A box open at the parting plane: 12 high with walls and a ceiling of 2.
    let open_box = |draft: f64| {
        let (mut d, parting, whole) = moulded(draft, 0.0, 12.0);
        let s = rect(&mut d, top(0.0), (30.0, 20.0), (36.0, 26.0));
        add(&mut d, extrusion(s, ExtrudeOp::Cut, blind(10.0), false, ExtrudeOptions::default()));
        (d, parting, less(whole, &[cuboid([12.0, 7.0, 0.0], [48.0, 33.0, 10.0])]))
    };
    // Each window's place in front of its wall, and the middle of the wall it goes through.
    let windows = [
        (0.0, (47.2, 20.0), (49.0, 20.0)),
        (90.0, (30.0, 32.2), (30.0, 34.0)),
        (180.0, (12.8, 18.0), (11.0, 18.0)),
        (270.0, (26.0, 7.8), (26.0, 6.0)),
    ];
    for (lead, gap) in [(30.0_f64, 0.2), (30.0, 0.1), (45.0, 0.2), (45.0, 0.0)] {
        let slope = 0.6 / lead.to_radians().tan();
        let opening = |(x, y): (f64, f64)| (2.0 * (6.0 + 2.0 * gap) * (slope + 2.0 * gap), [x, y, 8.0 + slope / 2.0]);
        for (angle, at, wall) in windows {
            every(&mut failed, &format!("window at {angle}, lead {lead}, gap {gap}"), || {
                let (mut d, parting, walls) = open_box(0.0);
                let start = PlasticStart::Parting { flip: false };
                let window = snap(parting, start, &[(P2::new(at.0, at.1), angle)], lead, gap, true);
                add(&mut d, FeatureKind::Snap(window));
                is_piece(&d, less(walls, &[opening(wall)]), "window");
                face(&d, Vec3::Z, 8.0 - gap);
                face(&d, -Vec3::Z, -(8.0 + slope + gap));
            });
        }
    }
    every(&mut failed, "four windows at once", || {
        let (mut d, parting, walls) = open_box(0.0);
        let all = windows.map(|(angle, at, _)| (P2::new(at.0, at.1), angle));
        let window = snap(parting, PlasticStart::Parting { flip: false }, &all, 45.0, 0.2, true);
        add(&mut d, FeatureKind::Snap(window));
        let opening = |(x, y): (f64, f64)| (2.0 * 6.4 * 1.0, [x, y, 8.3]);
        is_piece(&d, less(walls, &windows.map(|(_, _, wall)| opening(wall))), "windows");
    });

    // Under the ceiling a drafted rib still fills the room from wall to wall, 26 mm.
    every(&mut failed, "a drafted rib into the walls", || {
        let (mut d, parting, walls) = open_box(0.0);
        let rib = FeatureKind::Rib(RibFeature {
            parting,
            start: PlasticStart::Face { face: face_ref(&d, -Vec3::Z, -10.0) },
            from: P2::new(28.0, -12.0),
            to: P2::new(28.0, -25.0),
            height: 4.0,
            thickness: RibThickness::Length { thickness: 1.2 },
            ends: RibEnds::IntoWalls,
            draft_deg: Some(2.0),
        });
        add(&mut d, rib);
        let filled = rise(10.0, -1.0, 4.0, (28.0, 20.0), |h| 26.0 * (1.2 - 2.0 * lean(2.0) * h));
        is_piece(&d, less(walls, &[more(filled)]), "rib");
    });
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// The ring between two radii over a stretch of a hole's depth: its volume and middle depth.
fn ring(outer: f64, inner: f64, from: f64, to: f64) -> (f64, f64) {
    (PI * (outer * outer - inner * inner) * (to - from), f64::midpoint(from, to))
}

/// What a 90 degree countersink takes outside a bore: from its mouth it narrows by 1 mm a side
/// over 1 mm of depth, until it meets the bore.
fn sunk(outer: f64, inner: f64, mouth: f64) -> (f64, f64) {
    let (v, [.., z]) = rise(mouth, 1.0, outer - inner, (0.0, 0.0), |h| PI * ((outer - h).powi(2) - inner * inner));
    (v, z)
}

/// The same at the far end of a hole through 10 mm: its mouth is there, and it narrows coming back.
fn far_sunk(outer: f64, inner: f64) -> (f64, f64) {
    let (v, depth) = sunk(outer, inner, 0.0);
    (v, 10.0 - depth)
}

/// What the part calls out for its threads.
fn callouts(d: &Document) -> Vec<String> {
    d.pmi_rows().iter().filter(|row| row.feature.is_some()).map(|row| row.callout()).collect()
}

/// A plate X 10 to 40, Y 5 to 25, Z 0 to 10.
fn plate() -> Document {
    let mut d = part();
    let s = rect(&mut d, top(0.0), (25.0, 15.0), (30.0, 20.0));
    add(&mut d, boss(s, 10.0));
    d
}

/// A plain hole at (20, 12) in the plate, from its upper or its lower face, for this wizard entry.
fn hole(d: &Document, from_top: bool, diameter: f64, spec: HoleWizardSpec) -> HoleFeature {
    HoleFeature {
        face: if from_top { face_ref(d, Vec3::Z, 10.0) } else { face_ref(d, -Vec3::Z, 0.0) },
        points: vec![P2::new(20.0, if from_top { 12.0 } else { -12.0 })],
        diameter,
        depth: spec.legacy_depth(),
        tip: HoleTip::Flat,
        head: None,
        thread: None,
        sketch: None,
        wizard: Some(spec),
        stages: Vec::new(),
    }
}

/// What such a hole takes out, given by depths from the face it starts on.
fn placed(from_top: bool, taken: &[(f64, f64)]) -> Vec<Piece> {
    taken.iter().map(|&(v, depth)| (v, [20.0, 12.0, if from_top { 10.0 - depth } else { depth }])).collect()
}

#[test]
fn each_head_step_and_slot_option_shows_in_the_hole_it_is_set_on() {
    let mut failed = Vec::new();
    let whole = cuboid([10.0, 5.0, 0.0], [40.0, 25.0, 10.0]);
    // The core is 4 across; heads, steps and countersinks lie outside it.
    let none = HoleOptions::default;
    let csk = |diameter| Some(CountersinkOption { diameter, angle_deg: 90.0 });
    let bore = Some(HoleHead::Counterbore { diameter: 8.0, depth: 3.0 });
    let sink = Some(HoleHead::Countersink { diameter: 8.0, angle_deg: 90.0 });
    let near = |shape| HoleStage { side: HoleSide::Near, shape };
    let far = |shape| HoleStage { side: HoleSide::Far, shape };
    let step = |diameter, depth| StageShape::Bore { diameter, depth };
    let cone = |diameter| StageShape::Cone { diameter, angle_deg: 90.0 };
    let face_off = StageShape::Spotface { diameter: 10.0, depth: 0.5 };
    let cases = [
        ("nothing", None, none(), vec![], vec![]),
        (
            "near countersink",
            None,
            HoleOptions { near_side_csk: csk(8.0), ..none() },
            vec![],
            vec![sunk(4.0, 2.0, 0.0)],
        ),
        ("far countersink", None, HoleOptions { far_side_csk: csk(8.0), ..none() }, vec![], vec![far_sunk(4.0, 2.0)]),
        (
            "near and far countersinks",
            None,
            HoleOptions { near_side_csk: csk(8.0), far_side_csk: csk(6.0), ..none() },
            vec![],
            vec![sunk(4.0, 2.0, 0.0), far_sunk(3.0, 2.0)],
        ),
        ("counterbore", bore, none(), vec![], vec![ring(4.0, 2.0, 0.0, 3.0)]),
        (
            "counterbore with clearance",
            bore,
            HoleOptions { head_clearance: Some(1.0), ..none() },
            vec![],
            vec![ring(4.0, 2.0, 0.0, 4.0)],
        ),
        (
            "counterbore with a near countersink",
            bore,
            HoleOptions { near_side_csk: csk(10.0), ..none() },
            vec![],
            vec![ring(4.0, 2.0, 0.0, 3.0), sunk(5.0, 4.0, 0.0)],
        ),
        (
            "counterbore with a countersink under the head",
            bore,
            HoleOptions { under_head_csk: csk(6.0), ..none() },
            vec![],
            vec![ring(4.0, 2.0, 0.0, 3.0), sunk(3.0, 2.0, 3.0)],
        ),
        ("countersink", sink, none(), vec![], vec![sunk(4.0, 2.0, 0.0)]),
        (
            "countersink with clearance",
            sink,
            HoleOptions { head_clearance: Some(1.5), ..none() },
            vec![],
            vec![ring(4.0, 2.0, 0.0, 1.5), sunk(4.0, 2.0, 1.5)],
        ),
        (
            "a step above a counterbore",
            bore,
            none(),
            vec![near(step(10.0, 1.0))],
            vec![ring(5.0, 2.0, 0.0, 1.0), ring(4.0, 2.0, 1.0, 4.0)],
        ),
        ("a spotface", None, none(), vec![near(face_off)], vec![ring(5.0, 2.0, 0.0, 0.5)]),
        ("a near cone", None, none(), vec![near(cone(8.0))], vec![sunk(4.0, 2.0, 0.0)]),
        ("a far step", None, none(), vec![far(step(6.0, 2.0))], vec![ring(3.0, 2.0, 8.0, 10.0)]),
        (
            "a far cone on a far step",
            None,
            none(),
            vec![far(cone(8.0)), far(step(6.0, 2.0))],
            vec![ring(3.0, 2.0, 8.0, 10.0), far_sunk(4.0, 3.0)],
        ),
    ];
    for (what, head, options, stages, taken) in cases {
        for from_top in [true, false] {
            every(&mut failed, &format!("{what}, from the top {from_top}"), || {
                let hole_type = match head {
                    None => HoleType::Simple,
                    Some(HoleHead::Counterbore { .. }) => HoleType::Counterbore,
                    Some(HoleHead::Countersink { .. }) => HoleType::Countersink,
                };
                let spec = HoleWizardSpec {
                    custom_sizing: true,
                    options: options.clone(),
                    ..HoleWizardSpec::new(HoleStandard::Iso, hole_type)
                };
                let mut d = plate();
                let kind = HoleFeature { head, stages: stages.clone(), ..hole(&d, from_top, 4.0, spec) };
                add(&mut d, FeatureKind::Hole(kind));
                let mut all = vec![ring(2.0, 0.0, 0.0, 10.0)];
                all.extend(&taken);
                is_piece(&d, less(whole, &placed(from_top, &all)), "hole");
            });
        }
    }

    // Slots 4 wide with 5 mm between their round ends, along X or Y, with and without a counterbore.
    // The counterbore, 8 wide, reaches 6.5 mm from the middle and stays inside the plate.
    for (head, clearance, deep) in [(None, None, 0.0), (bore, None, 3.0), (bore, Some(1.0), 4.0)] {
        for (angle, across, middle) in [(0.0, Vec3::Y, 12.0), (90.0, Vec3::X, 20.0)] {
            every(&mut failed, &format!("slot at {angle}, {deep} mm of counterbore"), || {
                let hole_type = if head.is_some() { HoleType::CounterboreSlot } else { HoleType::Slot };
                let spec = HoleWizardSpec {
                    custom_sizing: true,
                    slot_length: Some(5.0),
                    slot_angle_deg: angle,
                    options: HoleOptions { head_clearance: clearance, ..none() },
                    ..HoleWizardSpec::new(HoleStandard::Iso, hole_type)
                };
                let mut d = plate();
                let kind = HoleFeature { head, ..hole(&d, true, 4.0, spec) };
                add(&mut d, FeatureKind::Hole(kind));
                let mut all = vec![((4.0 * PI + 4.0 * 5.0) * 10.0, 5.0)];
                if head.is_some() {
                    all.push(((12.0 * PI + 4.0 * 5.0) * deep, deep / 2.0));
                }
                is_piece(&d, less(whole, &placed(true, &all)), "slot");
                face(&d, across, middle - 2.0);
                face(&d, -across, -(middle + 2.0));
            });
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

#[test]
fn a_hole_leaves_what_stands_in_front_of_its_face() {
    hole_in_a_clamp(&["down"]);
}

#[test]
#[ignore = "a hole drilled away from its own face, over a gap, is refused by the engine"]
fn a_hole_drilled_away_from_its_face_takes_what_is_across_the_gap() {
    hole_in_a_clamp(&["flipped", "flipped and blind"]);
}

fn hole_in_a_clamp(ways: &[&str]) {
    let mut failed = Vec::new();
    // In a clamp with a floor of 2 and a lid of 3 over a gap, a hole from the floor's face goes
    // down through the floor, or flipped up through the lid. Blind, it stops 6 mm from the face.
    let clamp = less(cuboid([10.0, 5.0, 0.0], [20.0, 11.0, 10.0]), &[cuboid([13.0, 5.0, 2.0], [20.0, 11.0, 7.0])]);
    for (what, flip_direction, end_condition, low, high) in [
        ("down", false, HoleEndCondition::ThroughAll, 0.0, 2.0),
        ("flipped", true, HoleEndCondition::ThroughAll, 7.0, 10.0),
        ("flipped and blind", true, HoleEndCondition::Blind { depth: 6.0 }, 7.0, 8.0),
    ]
    .into_iter()
    .filter(|(what, ..)| ways.contains(what))
    {
        every(&mut failed, what, || {
            let mut d = block(10.0);
            let s = rect(&mut d, top(2.0), (18.0, 8.0), (10.0, 8.0));
            add(&mut d, extrusion(s, ExtrudeOp::Cut, blind(5.0), false, ExtrudeOptions::default()));
            let spec = HoleWizardSpec {
                custom_sizing: true,
                flip_direction,
                end_condition,
                ..HoleWizardSpec::new(HoleStandard::Iso, HoleType::Simple)
            };
            let kind = HoleFeature {
                face: face_ref(&d, Vec3::Z, 2.0),
                points: vec![P2::new(17.0, 8.0)],
                diameter: 2.0,
                depth: spec.legacy_depth(),
                tip: HoleTip::Flat,
                head: None,
                thread: None,
                sketch: None,
                wizard: Some(spec),
                stages: Vec::new(),
            };
            add(&mut d, FeatureKind::Hole(kind));
            is_piece(&d, less(clamp, &[(PI * (high - low), [17.0, 8.0, f64::midpoint(low, high)])]), what);
        });
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

#[test]
fn threads_show_and_are_called_out_only_when_they_are_on() {
    let mut failed = Vec::new();
    let whole = cuboid([10.0, 5.0, 0.0], [40.0, 25.0, 10.0]);
    // Each type brings its own head, tip and thread, and switching type takes the old ones away.
    let mut spec = HoleWizardSpec::new(HoleStandard::Iso, HoleType::Simple);
    for (hole_type, head, threaded, pointed) in [
        (HoleType::Counterbore, "bore", false, true),
        (HoleType::StraightTap, "", true, true),
        (HoleType::Countersink, "sink", false, true),
        (HoleType::CounterboreSlot, "bore", false, false),
        (HoleType::TaperedTap, "", true, true),
        (HoleType::CountersinkSlot, "sink", false, false),
        (HoleType::Slot, "", false, false),
        (HoleType::Simple, "", false, true),
    ] {
        every(&mut failed, &format!("{hole_type:?}"), || {
            spec.set_hole_type(hole_type);
            for cosmetic_thread in [false, true] {
                spec.options.cosmetic_thread = cosmetic_thread;
                let made = spec.resolve_defaults();
                let got = match made.head {
                    None => "",
                    Some(HoleHead::Counterbore { .. }) => "bore",
                    Some(HoleHead::Countersink { .. }) => "sink",
                };
                assert_eq!(got, head);
                assert_eq!(made.thread.is_some(), threaded && cosmetic_thread, "cosmetic {cosmetic_thread}");
                assert_eq!(matches!(made.tip, HoleTip::Cone { .. }), pointed);
                assert_eq!(made.slot_length.is_some(), !pointed, "only slots have a length");
            }
        });
    }
    // ISO 273 clearance holes for M6: fine, medium and coarse.
    for (fit, diameter) in [(HoleFit::Close, 6.4), (HoleFit::Normal, 6.6), (HoleFit::Loose, 7.0)] {
        every(&mut failed, &format!("{fit:?}"), || {
            let plain = HoleWizardSpec { fit, ..HoleWizardSpec::new(HoleStandard::Iso, HoleType::Simple) };
            assert_eq!(plain.size, "M6");
            close(plain.resolve_defaults().diameter, diameter, "M6");
        });
    }

    // An M6 tap is a 5 mm drill whether its thread shows or not. The thread is marked on the wall
    // and called out only when it shows.
    let six = HoleEndCondition::Blind { depth: 6.0 };
    for (what, end_condition, length, end, callout) in [
        ("through", HoleEndCondition::ThroughAll, None, 10.0, "M6x1-6H THRU"),
        ("part of a through hole", HoleEndCondition::ThroughAll, Some(4.0), 4.0, "M6x1-6H DEEP 4"),
        ("blind", six.clone(), None, 6.0, "M6x1-6H DEEP 6"),
        ("part of a blind hole", six, Some(4.0), 4.0, "M6x1-6H DEEP 4"),
    ] {
        for from_top in [true, false] {
            for shown in [true, false] {
                let tip = if from_top { HoleTip::Cone { angle_deg: 90.0 } } else { HoleTip::Flat };
                every(&mut failed, &format!("tap {what}, from the top {from_top}, shown {shown}, {tip:?}"), || {
                    let spec = HoleWizardSpec {
                        end_condition: end_condition.clone(),
                        options: HoleOptions { cosmetic_thread: shown, ..HoleOptions::default() },
                        ..HoleWizardSpec::new(HoleStandard::Iso, HoleType::StraightTap)
                    };
                    let made = spec.resolve_defaults();
                    let thread = made.thread.map(|thread| HoleThread { length, ..thread });
                    let through = matches!(end_condition, HoleEndCondition::ThroughAll);
                    let mut d = plate();
                    let kind = HoleFeature { tip, thread, ..hole(&d, from_top, made.diameter, spec) };
                    let id = add(&mut d, FeatureKind::Hole(kind));
                    let mut taken = vec![ring(2.5, 0.0, 0.0, if through { 10.0 } else { 6.0 })];
                    if !through && matches!(tip, HoleTip::Cone { .. }) {
                        // The point is 2.5 deep; a cone's middle lies a quarter of the way in.
                        taken.push((PI * 2.5_f64.powi(3) / 3.0, 6.0 + 2.5 / 4.0));
                    }
                    is_piece(&d, less(whole, &placed(from_top, &taken)), "tap");

                    let walls = d.threaded_walls();
                    if !shown {
                        assert!(walls.is_empty(), "{walls:?}");
                        assert!(callouts(&d).is_empty(), "{:?}", callouts(&d));
                        return;
                    }
                    assert_eq!(callouts(&d), [callout]);
                    assert_eq!(walls.len(), 1);
                    let (z, down) = if from_top { (10.0, -1.0) } else { (0.0, 1.0) };
                    close3(walls[0].entry, [20.0, 12.0, z], "thread entry");
                    close3(walls[0].direction, [0.0, 0.0, down], "thread direction");
                    close(walls[0].radius, 2.5, "threaded wall");
                    close(walls[0].start(), 0.0, "thread start");
                    close(walls[0].end(), end, "thread end");
                    run(&mut d, Command::SetSuppressed { id, suppressed: true });
                    assert!(d.threaded_walls().is_empty() && callouts(&d).is_empty(), "suppressed");
                });
            }
        }
    }

    // A shaft of 8 across from Z 0 to 20, marked M8 from its upper or its lower end.
    for (upper, length, long, callout) in [
        (true, Some(12.0), 12.0, "M8x1.25-6g \u{d7} 12"),
        (false, Some(12.0), 12.0, "M8x1.25-6g \u{d7} 12"),
        (true, None, 20.0, "M8x1.25-6g \u{d7} 20"),
    ] {
        every(&mut failed, &format!("shaft, upper end {upper}, {length:?}"), || {
            let mut d = part();
            let s = draw(&mut d, top(0.0), |s| {
                s.circle_at(P2::new(15.0, 8.0), 8.0).unwrap();
            });
            add(&mut d, boss(s, 20.0));
            assert!(callouts(&d).is_empty(), "no thread yet");
            let z = if upper { 20.0 } else { 0.0 };
            let t = d.kernel().topology(d.body().unwrap()).unwrap();
            let end = face(&d, if upper { Vec3::Z } else { -Vec3::Z }, z);
            let rim = t.face(end).unwrap().edges[0];
            let thread = HoleThread { length, ..HoleThread::coarse_on_shaft(metric(8.0).unwrap()) };
            let mark = FeatureKind::Thread(ShaftThread { edge: Box::new(d.edge_ref(rim).unwrap()), thread });
            let id = add(&mut d, mark);
            close(volume(&d), PI * 16.0 * 20.0, "the shaft stays plain");
            for suppressed in [true, false] {
                run(&mut d, Command::SetSuppressed { id, suppressed });
                let walls = d.threaded_walls();
                assert_eq!(walls.len(), usize::from(!suppressed));
                assert_eq!(callouts(&d).len(), usize::from(!suppressed));
            }
            assert_eq!(callouts(&d), [callout]);
            let wall = &d.threaded_walls()[0];
            close3(wall.entry, [15.0, 8.0, z], "thread entry");
            close3(wall.direction, [0.0, 0.0, if upper { -1.0 } else { 1.0 }], "thread direction");
            close(wall.end() - wall.start(), long, "thread length");
        });
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

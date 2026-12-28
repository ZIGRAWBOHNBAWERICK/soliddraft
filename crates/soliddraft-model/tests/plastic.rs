//! Plastic part tools on the Catallax backend: the agreed housing and lid and a round housing
//! on a tilted parting plane, against volumes worked out by hand, through edits of the draft and
//! the wall, the draft check, a save and STEP.

use std::f64::consts::PI;
use std::sync::Arc;

use soliddraft_kernel_api::{FaceId, PlacedBody, Vec3};
use soliddraft_kernel_catallax::{CatallaxKernel, with_request_allowance};
use soliddraft_model::file::{FORMAT, PLASTIC_FORMAT};
use soliddraft_model::params::Parameter;
use soliddraft_model::plastic::{
    BossFeature, BossHole, LipFeature, PartingFeature, PlasticStart, RibEnds, RibFeature, RibThickness, SnapFeature,
    SnapPlace, Verdict,
};
use soliddraft_model::sketch::{EntityKind, P2, Sketch};
use soliddraft_model::values::Input;
use soliddraft_model::{
    Command, DatumPlane, Document, EndCondition, ExtrudeFeature, ExtrudeOp, ExtrudeOptions, FaceRef, FeatureId,
    FeatureKind, FeatureStatus, MirrorFeature, PartScript, PlaneRef, ProfileSource, ScriptCall, SketchFeature,
    SketchPlane,
};

fn tan(deg: f64) -> f64 {
    deg.to_radians().tan()
}

/// The integral of `f` from 0 to `h`, exact for the cubics here.
fn integral(h: f64, f: impl Fn(f64) -> f64) -> f64 {
    h / 6.0 * (f(0.0) + 4.0 * f(h / 2.0) + f(h))
}

/// A rounded rectangle's prism whose sides lean in by `t` per millimetre.
fn block(l: f64, w: f64, r: f64, h: f64, t: f64) -> f64 {
    integral(h, |z| (l - 2.0 * t * z) * (w - 2.0 * t * z) - (4.0 - PI) * (r - t * z).powi(2))
}

fn cone(r: f64, h: f64, t: f64) -> f64 {
    integral(h, |z| PI * (r - t * z).powi(2))
}

fn add(doc: &mut Document, kind: FeatureKind) -> FeatureId {
    let id = doc
        .execute(Command::AddFeature { kind, name: None, position: None, via_assistant: false })
        .unwrap()
        .created
        .unwrap();
    assert_eq!(doc.status(id), Some(&FeatureStatus::Ok), "{}", doc.feature(id).unwrap().name);
    id
}

fn edit(doc: &mut Document, id: FeatureId, change: impl FnOnce(&mut FeatureKind)) {
    let mut kind = doc.feature(id).unwrap().kind.clone();
    change(&mut kind);
    doc.execute(Command::EditFeature { id, kind }).unwrap();
}

fn set_parting(doc: &mut Document, change: impl FnOnce(&mut PartingFeature)) {
    let id = doc.parting().unwrap().0;
    edit(doc, id, |kind| {
        let FeatureKind::Parting(parting) = kind else { panic!("a parting plane") };
        change(parting);
    });
}

fn assert_built(doc: &Document) {
    for (id, status) in doc.statuses() {
        assert_eq!(status, &FeatureStatus::Ok, "{}", doc.feature(id).unwrap().name);
    }
}

fn volume(doc: &Document) -> f64 {
    assert_built(doc);
    doc.kernel().mass_properties(doc.body().unwrap()).unwrap().volume.without_mark()
}

#[track_caller]
fn assert_volume(doc: &Document, expected: f64) {
    let found = volume(doc);
    assert!((found - expected).abs() <= 1e-9 * expected, "{found} is not {expected}");
}

/// A part with a parting plane of this draft and wall.
fn part(name: &str, parting: PartingFeature) -> (Document, FeatureId) {
    let mut doc = Document::new(name, Arc::new(CatallaxKernel::new()));
    let id = add(&mut doc, FeatureKind::Parting(parting));
    (doc, id)
}

fn on_top(draft: f64, wall: f64) -> PartingFeature {
    let plane = SketchPlane::Datum { datum: DatumPlane::Top, offset: 0.0 };
    PartingFeature { draft_deg: draft, wall, ..PartingFeature::on(plane) }
}

/// Extrudes a sketch on the parting plane, its taper driven by the parting plane's draft.
fn wall(
    doc: &mut Document,
    parting: FeatureId,
    depth: f64,
    (operation, reverse): (ExtrudeOp, bool),
    draw: impl FnOnce(&mut Sketch),
) -> FeatureId {
    let mut sketch = Sketch::new();
    draw(&mut sketch);
    let plane = SketchPlane::Feature { feature: parting, offset: 0.0 };
    let profile = add(doc, FeatureKind::Sketch(SketchFeature { plane, sketch }));
    let draft = doc.parting().unwrap().1.draft_deg;
    let id = add(
        doc,
        FeatureKind::Extrude(ExtrudeFeature {
            profile: ProfileSource::Sketch { feature: profile },
            operation,
            end: EndCondition::Blind { depth },
            reverse,
            options: ExtrudeOptions { taper: Some(draft), ..Default::default() },
        }),
    );
    let input = Input::Parameter { feature: id, parameter: Parameter::Taper };
    doc.execute(Command::Drive { input, expression: "=PartingPlane1.Draft".into() }).unwrap();
    id
}

fn rounded(l: f64, w: f64, r: f64) -> impl FnOnce(&mut Sketch) {
    move |s| {
        let (x, y) = (l / 2.0, w / 2.0);
        let p = P2::new;
        for (a, b) in [
            (p(r - x, -y), p(x - r, -y)),
            (p(x, r - y), p(x, y - r)),
            (p(x - r, y), p(r - x, y)),
            (p(-x, y - r), p(-x, r - y)),
        ] {
            s.add(EntityKind::Line { a, b }, false);
        }
        for (center, start, end) in [
            (p(x - r, r - y), p(x - r, -y), p(x, r - y)),
            (p(x - r, y - r), p(x, y - r), p(x - r, y)),
            (p(r - x, y - r), p(r - x, y), p(-x, y - r)),
            (p(r - x, r - y), p(-x, r - y), p(r - x, -y)),
        ] {
            s.add(EntityKind::Arc { center, start, end }, false);
        }
    }
}

fn round(d: f64) -> impl FnOnce(&mut Sketch) {
    move |s| drop(s.circle_at(P2::ZERO, d).unwrap())
}

/// The planar face whose outward normal is `normal`, `along` it from the origin.
fn face(doc: &Document, normal: Vec3, along: f64) -> FaceRef {
    let topology = doc.kernel().topology(doc.body().unwrap()).unwrap();
    let is = |f: &&soliddraft_kernel_api::FaceInfo| {
        f.normal.is_some_and(|n| n.distance(normal) < 1e-9) && (f.centroid.dot(normal) - along).abs() < 1e-6
    };
    let id: FaceId = topology.faces.iter().find(is).unwrap_or_else(|| panic!("no face at {along}")).id;
    doc.plane_ref(id).unwrap()
}

const HOOKS: [SnapPlace; 2] = [
    SnapPlace { point: P2 { u: 0.0, v: 27.3 }, angle_deg: 90.0 },
    SnapPlace { point: P2 { u: 0.0, v: -27.3 }, angle_deg: 270.0 },
];

fn hooks(parting: FeatureId, start: PlasticStart, window: bool) -> FeatureKind {
    FeatureKind::Snap(SnapFeature {
        parting,
        start,
        places: HOOKS.to_vec(),
        width: 6.0,
        thickness: 1.2,
        length: 8.0,
        catch: 0.6,
        lead_deg: 30.0,
        clearance: 0.1,
        window,
        draft_deg: None,
    })
}

/// The agreed housing, open at the parting plane: 100 x 60 x 25, wall 2.
fn housing() -> (Document, FeatureId) {
    let (mut doc, parting) = part("Housing", on_top(1.0, 2.0));
    wall(&mut doc, parting, 25.0, (ExtrudeOp::Boss, false), rounded(100.0, 60.0, 6.0));
    wall(&mut doc, parting, 23.0, (ExtrudeOp::Cut, false), rounded(96.0, 56.0, 4.0));
    (doc, parting)
}

fn furnish(doc: &mut Document, parting: FeatureId) {
    let floor = face(doc, -Vec3::Z, -23.0);
    add(
        doc,
        FeatureKind::Boss(BossFeature {
            parting,
            start: PlasticStart::Face { face: floor.clone() },
            points: [(40.0, 20.0), (-40.0, 20.0), (-40.0, -20.0), (40.0, -20.0)].map(|(u, v)| P2::new(u, v)).to_vec(),
            diameter: 6.0,
            height: 15.0,
            hole: Some(BossHole { diameter: 2.5, depth: 12.0 }),
            draft_deg: None,
        }),
    );
    add(
        doc,
        FeatureKind::Rib(RibFeature {
            parting,
            start: PlasticStart::Face { face: floor },
            from: P2::new(0.0, -20.0),
            to: P2::new(0.0, 20.0),
            height: 12.0,
            thickness: RibThickness::Wall { percent: 60.0 },
            ends: RibEnds::IntoWalls,
            draft_deg: None,
        }),
    );
}

/// The furnished housing's volume at a draft, with this rib thickness.
fn housing_volume(draft: f64, rib: f64) -> f64 {
    let t = tan(draft);
    let shell = block(100.0, 60.0, 6.0, 25.0, t) - block(96.0, 56.0, 4.0, 23.0, t);
    let rib = integral(12.0, |h| (rib - 2.0 * t * h) * (56.0 - 2.0 * t * (23.0 - h)));
    shell + 4.0 * (cone(3.0, 15.0, t) - cone(1.25, 12.0, t)) + rib
}

#[test]
fn the_agreed_housing_follows_its_draft_and_wall_and_passes_the_check() {
    let (mut doc, parting) = housing();
    assert_volume(&doc, 25_578.934_097_518_59);
    furnish(&mut doc, parting);
    assert!(
        (housing_volume(1.0, 1.2) - 27_591.71).abs() < 0.005 && (housing_volume(2.0, 1.2) - 27_029.56).abs() < 0.005
    );
    assert_volume(&doc, housing_volume(1.0, 1.2));

    // At its own draft every sloped face passes; asked for more, every one is listed.
    let check = doc.check_draft(None).unwrap();
    assert_eq!((check.angle, check.sloped().count(), check.listed().count()), (1.0, 26, 0), "{}", check.summary());
    assert!(check.faces.iter().all(|f| !f.estimated && (f.square || (f.angle - 1.0).abs() < 1e-9)));
    let check = doc.check_draft(Some(1.5)).unwrap();
    assert_eq!(check.listed().count(), 26, "{}", check.summary());
    assert!(check.listed().all(|f| f.verdict == Verdict::TooSteep && f.name.contains('\u{b7}')), "{check:?}");

    set_parting(&mut doc, |p| p.draft_deg = 2.0);
    assert_volume(&doc, housing_volume(2.0, 1.2));
    assert_eq!(doc.check_draft(None).unwrap().listed().count(), 0);
    set_parting(&mut doc, |p| p.wall = 2.5);
    assert_volume(&doc, housing_volume(2.0, 1.5));
    doc.undo().unwrap();
    doc.undo().unwrap();
    assert_volume(&doc, housing_volume(1.0, 1.2));

    // Saved in its own format, and as before without the plastic features.
    let json = doc.part_json();
    assert!(json.contains(PLASTIC_FORMAT));
    let kernel = || Arc::new(CatallaxKernel::new());
    let refused = Document::from_part_json(&json.replace(PLASTIC_FORMAT, "soliddraft-part/19"), kernel());
    let refused = refused.err().unwrap().to_string();
    assert!(refused.contains("require soliddraft-part/21"), "{refused}");
    let again = Document::from_bytes(&doc.to_bytes().unwrap(), kernel()).unwrap();
    assert_eq!(again.part_json(), json);
    assert_volume(&again, housing_volume(1.0, 1.2));
    assert!(Document::new("Plain", kernel()).part_json().contains(FORMAT));

    let step = doc.export(soliddraft_exchange::Format::Step).unwrap();
    assert!(!step.bytes.is_empty());
}

#[test]
fn a_lid_takes_a_lip_and_hooks() {
    let t = tan(1.0);
    let (mut lid, parting) = part("Lid", on_top(1.0, 2.0));
    wall(&mut lid, parting, 2.0, (ExtrudeOp::Boss, true), rounded(100.0, 60.0, 6.0));
    let inner = face(&lid, Vec3::Z, 0.0);
    let lip = LipFeature {
        parting,
        face: inner.clone(),
        inset: None,
        width: 1.0,
        height: 1.5,
        clearance: 0.1,
        groove: false,
        draft_deg: None,
    };
    add(&mut lid, FeatureKind::Lip(lip));
    // The lip's inside leans the other way from its outside.
    let hollow = integral(1.5, |z| (93.8 + 2.0 * t * z) * (53.8 + 2.0 * t * z) - (4.0 - PI) * (2.9 + t * z).powi(2));
    let with_lip = block(100.0, 60.0, 6.0, 2.0, t) + block(95.8, 55.8, 3.9, 1.5, t) - hollow;
    assert_volume(&lid, with_lip);

    let snap = add(&mut lid, hooks(parting, PlasticStart::Face { face: inner }, false));
    let FeatureKind::Snap(hook) = lid.feature(snap).unwrap().kind.clone() else { panic!("hooks") };
    let width = |z: f64| 6.0 - 2.0 * t * z;
    let beam = integral(8.0 + hook.head(1.0), |z| (1.2 - 2.0 * t * z) * width(z));
    let in_lip = integral(1.5, |z| (1.0 - 2.0 * t * z) * width(z));
    // The catch outside the beam: it starts 0.6 out and closes on the beam's own lean.
    let close = tan(30.0) - t;
    let catch = integral(0.6 / close, |z| (0.6 - close * z) * width(8.0 + z));
    assert_volume(&lid, with_lip + 2.0 * (beam - in_lip + catch));

    // Each catch is listed at any angle, and nothing else is.
    for angle in [0.5, 1.0] {
        let check = lid.check_draft(Some(angle)).unwrap();
        let names: Vec<&str> = check.listed().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["Snap-Hook1 \u{b7} Catch", "Snap-Hook1 \u{b7} Catch 2"], "{}", check.summary());
        assert!(check.listed().all(|f| f.verdict == Verdict::Catch));
    }

    // A mirrored lid's catches are catches too.
    let datum = DatumPlane::Right;
    let plane = PlaneRef::Datum { datum, offset: 60.0 };
    add(&mut lid, FeatureKind::Mirror(MirrorFeature { plane, keep_original: false }));
    assert_eq!(lid.check_draft(None).unwrap().listed().filter(|f| f.verdict == Verdict::Catch).count(), 2);
    lid.undo().unwrap();
}

/// Whether the lid and the housing share material with the lid pulled up by this much.
fn the_lid_meets_the_housing(pulled: f64) -> bool {
    let (mut lid, parting) = part("Lid", on_top(1.0, 2.0));
    wall(&mut lid, parting, 2.0, (ExtrudeOp::Boss, true), rounded(100.0, 60.0, 6.0));
    let inner = face(&lid, Vec3::Z, 0.0);
    add(&mut lid, lip(parting, inner.clone(), None, false));
    add(&mut lid, hooks(parting, PlasticStart::Face { face: inner }, false));
    let (mut base, parting) = housing();
    add(&mut base, hooks(parting, PlasticStart::Parting { flip: false }, true));
    let shared = Arc::new(CatallaxKernel::new());
    let [lid, base] = [lid, base].map(|doc| Document::from_part_json(&doc.part_json(), shared.clone()).unwrap());
    let at = |doc: &Document, z: f64| PlacedBody {
        body: doc.body().unwrap(),
        translation: [0.0, 0.0, z],
        rotation: [0.0, 0.0, 0.0, 1.0],
    };
    let ask = || lid.kernel().body_relation(at(&lid, -pulled), at(&base, 0.0), None, 0.0);
    let (relation, _) = with_request_allowance(1_000_000_000, ask);
    relation.unwrap().overlap.unwrap().positive.unwrap()
}

#[test]
fn a_lid_with_a_lip_and_hooks_closes_the_housing() {
    // The windows let the hooks in.
    assert!(!the_lid_meets_the_housing(0.0));
}

#[test]
fn a_lid_pulled_up_by_more_than_the_play_is_held_by_its_hooks() {
    assert!(the_lid_meets_the_housing(0.15));
}

/// Not one of the agreed parts: round, draft 1.5, wall 2.5, its parting plane tilted both ways.
/// With the parting plane and the floor inside.
fn tilted_round_housing() -> (Document, FeatureId, FaceRef) {
    let parting = PartingFeature { tilt_x_deg: 12.0, tilt_y_deg: -7.0, ..on_top(1.5, 2.5) };
    let (mut doc, id) = part("Round housing", parting);
    wall(&mut doc, id, 30.0, (ExtrudeOp::Boss, false), round(80.0));
    wall(&mut doc, id, 27.5, (ExtrudeOp::Cut, false), round(75.0));
    let pull = doc.reference_plane(id).unwrap().normal;
    let floor = face(&doc, -pull, -27.5);
    (doc, id, floor)
}

#[test]
fn a_round_housing_on_a_tilted_parting_plane_takes_bosses() {
    let (mut doc, id, floor) = tilted_round_housing();
    let shell = |t: f64| cone(40.0, 30.0, t) - cone(37.5, 27.5, t);
    assert_volume(&doc, shell(tan(1.5)));
    let posts = [(20.0, 5.0), (-12.0, 17.0), (-9.0, -20.0)].map(|(u, v)| P2::new(u, v)).to_vec();
    let bosses = add(
        &mut doc,
        FeatureKind::Boss(BossFeature {
            parting: id,
            start: PlasticStart::Face { face: floor },
            points: posts,
            diameter: 7.0,
            height: 18.0,
            hole: Some(BossHole { diameter: 3.0, depth: 14.0 }),
            draft_deg: None,
        }),
    );
    let posts = |t: f64| 3.0 * (cone(3.5, 18.0, t) - cone(1.5, 14.0, t));
    for draft in [1.5, 1.0] {
        set_parting(&mut doc, |p| p.draft_deg = draft);
        assert_volume(&doc, shell(tan(draft)) + posts(tan(draft)));
        let check = doc.check_draft(None).unwrap();
        assert_eq!((check.sloped().count(), check.listed().count()), (8, 0), "{}", check.summary());
    }

    // The feature says what is wrong with it instead of building something else.
    edit(&mut doc, bosses, |kind| {
        let FeatureKind::Boss(boss) = kind else { panic!("bosses") };
        boss.draft_deg = Some(20.0);
    });
    let FeatureStatus::Failed(why) = doc.status(bosses).unwrap() else { panic!("{:?}", doc.status(bosses)) };
    assert!(why.contains("closes the boss"), "{why}");
}

#[test]
fn a_round_housing_on_a_tilted_parting_plane_takes_a_rib() {
    let (mut doc, id, floor) = tilted_round_housing();
    // Between two places on the round wall.
    add(
        &mut doc,
        FeatureKind::Rib(RibFeature {
            parting: id,
            start: PlasticStart::Face { face: floor },
            from: P2::new(-10.0, 0.0),
            to: P2::new(10.0, 0.0),
            height: 9.0,
            thickness: RibThickness::Length { thickness: 1.6 },
            ends: RibEnds::IntoWalls,
            draft_deg: Some(1.0),
        }),
    );
    // Its volume is worked out on a flat plane below; measured here it takes minutes. Its two
    // sides keep the draft it states, less than the part's, until the part's changes to it.
    assert_built(&doc);
    assert_eq!(doc.kernel().pieces(doc.body().unwrap()).unwrap(), 1);
    let check = doc.check_draft(None).unwrap();
    assert_eq!((check.sloped().count(), check.listed().count()), (4, 2), "{}", check.summary());
    assert!(check.listed().all(|f| (f.angle - 1.0).abs() < 1e-9 && f.name.contains("side")), "{check:?}");
    set_parting(&mut doc, |p| p.draft_deg = 1.0);
    assert_built(&doc);
    let check = doc.check_draft(None).unwrap();
    assert_eq!((check.sloped().count(), check.listed().count()), (4, 0), "{}", check.summary());
}

/// Adds a feature and answers how much material it added, or why it was refused.
fn try_add(doc: &mut Document, kind: FeatureKind) -> Result<f64, String> {
    let before = volume(doc);
    let add = Command::AddFeature { kind, name: None, position: None, via_assistant: false };
    let id = doc.execute(add).unwrap().created.unwrap();
    match doc.status(id).cloned() {
        Some(FeatureStatus::Ok) => Ok(volume(doc) - before),
        Some(FeatureStatus::Failed(why)) => {
            doc.undo().unwrap();
            Err(why)
        }
        other => panic!("{other:?}"),
    }
}

/// Adds a feature that must leave the part in one piece and add this much material.
#[track_caller]
fn adds(doc: &mut Document, kind: FeatureKind, expected: f64) {
    let whole = volume(doc);
    let added = try_add(doc, kind).unwrap_or_else(|why| panic!("{why}"));
    assert!((added - expected).abs() <= 1e-8 * whole, "added {added}, not {expected}");
    assert_eq!(doc.kernel().pieces(doc.body().unwrap()).unwrap(), 1);
}

#[track_caller]
fn refuses(doc: &mut Document, kind: FeatureKind, why: &str) {
    let said = try_add(doc, kind).expect_err("it was built");
    assert!(said.contains(why), "{said}");
}

/// The integral of a smooth `f` from 0 to `h`.
fn summed(h: f64, f: impl Fn(f64) -> f64) -> f64 {
    let n = 200;
    let step = h / f64::from(n);
    (0..n).map(|i| integral(step, |z| f(f64::from(i) * step + z))).sum()
}

fn rib(parting: FeatureId, start: &PlasticStart, line: [(f64, f64); 2], height: f64) -> FeatureKind {
    let [from, to] = line.map(|(u, v)| P2::new(u, v));
    FeatureKind::Rib(RibFeature {
        parting,
        start: start.clone(),
        from,
        to,
        height,
        thickness: RibThickness::Length { thickness: 1.2 },
        ends: RibEnds::IntoWalls,
        draft_deg: None,
    })
}

fn boss(
    parting: FeatureId,
    start: &PlasticStart,
    points: &[(f64, f64)],
    (diameter, height): (f64, f64),
    hole: Option<(f64, f64)>,
) -> FeatureKind {
    FeatureKind::Boss(BossFeature {
        parting,
        start: start.clone(),
        points: points.iter().map(|(u, v)| P2::new(*u, *v)).collect(),
        diameter,
        height,
        hole: hole.map(|(diameter, depth)| BossHole { diameter, depth }),
        draft_deg: None,
    })
}

fn lip(parting: FeatureId, face: FaceRef, inset: Option<f64>, groove: bool) -> FeatureKind {
    FeatureKind::Lip(LipFeature {
        parting,
        face,
        inset,
        width: 1.0,
        height: 1.5,
        clearance: 0.1,
        groove,
        draft_deg: None,
    })
}

/// The part of a disc of radius `r` further than `c` from its middle.
fn cap(r: f64, c: f64) -> f64 {
    if c >= r { 0.0 } else { r * r * (c / r).acos() - c * (r * r - c * c).sqrt() }
}

/// A strip of width `w` along the middle of a disc of radius `r`.
fn strip(r: f64, w: f64) -> f64 {
    PI * r * r - 2.0 * cap(r, w / 2.0)
}

/// A flat plate on its face at the parting plane, below it, with a hole through it for each
/// circle given.
fn plate(draw: impl FnOnce(&mut Sketch), thick: f64, holes: &[(f64, f64, f64)]) -> (Document, FeatureId, FaceRef) {
    let (mut doc, parting) = part("Plate", on_top(1.0, 2.0));
    let draw = |s: &mut Sketch| {
        draw(s);
        for (u, v, d) in holes {
            s.circle_at(P2::new(*u, *v), *d).unwrap();
        }
    };
    wall(&mut doc, parting, thick, (ExtrudeOp::Boss, true), draw);
    let top = face(&doc, Vec3::Z, 0.0);
    (doc, parting, top)
}

#[test]
fn a_rib_runs_from_its_drawn_ends_out_into_the_walls() {
    let t = tan(1.0);
    let wide = |h: f64| 1.2 - 2.0 * t * h;
    // Between the walls of the housing along and across, at a height above the floor.
    let (long, short) = (|h: f64| 96.0 - 2.0 * t * (23.0 - h), |h: f64| 56.0 - 2.0 * t * (23.0 - h));
    let floor = |doc: &Document| PlasticStart::Face { face: face(doc, -Vec3::Z, -23.0) };

    // Across a rib that stands already: through its middle and beside it, lower, as high and
    // higher. The crossing is counted once.
    for (line, height) in [
        ([(-30.0, 0.0), (30.0, 0.0)], 10.0),
        ([(-30.0, 0.0), (30.0, 0.0)], 12.0),
        ([(-30.0, 0.0), (30.0, 0.0)], 14.0),
        ([(25.0, 7.0), (-30.0, 7.0)], 12.0),
        ([(-40.0, -9.0), (-3.0, -9.0)], 12.0),
    ] {
        let (mut doc, parting) = housing();
        let floor = floor(&doc);
        adds(&mut doc, rib(parting, &floor, [(0.0, -20.0), (0.0, 20.0)], 12.0), summed(12.0, |h| wide(h) * short(h)));
        let crossing = summed(12f64.min(height), |h| wide(h).powi(2));
        // The last one ends in front of the first rib, which is the first wall it meets.
        let expected = if line[1].0 == -3.0 {
            summed(height, |h| wide(h) * (long(h) - wide(h)) / 2.0)
        } else {
            summed(height, |h| wide(h) * long(h)) - crossing
        };
        adds(&mut doc, rib(parting, &floor, line, height), expected);
    }
}

#[test]
fn a_rib_runs_through_bosses_and_walls_as_drawn() {
    let t = tan(1.0);
    let wide = |h: f64| 1.2 - 2.0 * t * h;
    let (long, short) = (|h: f64| 96.0 - 2.0 * t * (23.0 - h), |h: f64| 56.0 - 2.0 * t * (23.0 - h));
    let floor = |doc: &Document| PlasticStart::Face { face: face(doc, -Vec3::Z, -23.0) };

    // From inside a boss to the wall beside it, and through a boss from wall to wall.
    let (mut doc, parting) = housing();
    let stand = floor(&doc);
    adds(&mut doc, boss(parting, &stand, &[(40.0, 20.0), (10.0, 0.0)], (6.0, 15.0), None), 2.0 * cone(3.0, 15.0, t));
    let disc = |h: f64| strip(3.0 - t * h, wide(h));
    let gusset = summed(10.0, |h| wide(h) * (long(h) / 2.0 - 40.0) - disc(h) / 2.0);
    adds(&mut doc, rib(parting, &stand, [(40.0, 20.0), (44.0, 20.0)], 10.0), gusset);
    let through = summed(12.0, |h| wide(h) * long(h) - disc(h));
    adds(&mut doc, rib(parting, &stand, [(-30.0, 0.0), (30.0, 0.0)], 12.0), through);

    // Drawn out through a wall, it goes as far as it is drawn and to the wall at its other end.
    let (mut doc, parting) = housing();
    let stand = floor(&doc);
    let out = summed(12.0, |h| wide(h) * (short(h) + (100.0 - t * h) - (30.0 - t * (23.0 - h))));
    adds(&mut doc, rib(parting, &stand, [(0.0, -20.0), (0.0, 100.0)], 12.0), out);

    // Walls lower than the rib take in only the lower part of its ends, which show above them.
    let (mut doc, parting) = part("Tray", on_top(1.0, 2.0));
    wall(&mut doc, parting, 10.0, (ExtrudeOp::Boss, false), rounded(100.0, 60.0, 6.0));
    wall(&mut doc, parting, 8.0, (ExtrudeOp::Cut, false), rounded(96.0, 56.0, 4.0));
    let stand = PlasticStart::Face { face: face(&doc, -Vec3::Z, -8.0) };
    let line = [(20.0, -20.0), (20.0, 20.0)];
    // They end in the middle of the walls, to a hundredth: 28 inside at the floor, 30 outside at the rim.
    let inner = |h: f64| 28.0 - t * (8.0 - h);
    let end = (100.0 * (inner(0.0) + 30.0) / 2.0).round() / 100.0;
    let over = summed(8.0, |h| wide(h) * 2.0 * inner(h)) + summed(1.0, |h| wide(8.0 + h) * 2.0 * (end - t * (8.0 + h)));
    adds(&mut doc, rib(parting, &stand, line, 9.0), over);
    doc.undo().unwrap();
    adds(&mut doc, rib(parting, &stand, line, 7.0), summed(7.0, |h| wide(h) * (56.0 - 2.0 * t * (8.0 - h))));

    // One that stands on nothing is not left in the air.
    let air = PlasticStart::Parting { flip: false };
    let mut free = rib(parting, &air, [(-20.0, -20.0), (-20.0, 20.0)], 5.0);
    let FeatureKind::Rib(drawn) = &mut free else { panic!("a rib") };
    drawn.ends = RibEnds::AsDrawn;
    refuses(&mut doc, free, "stand apart");
}

fn a_rib_ends_in_the_first_thing_its_line_meets(line: [(f64, f64); 2]) {
    let t = tan(1.0);
    let wide = |h: f64| 1.2 - 2.0 * t * h;
    let stand = |doc: &Document| PlasticStart::Face { face: face(doc, -Vec3::Z, -23.0) };

    // Drawn to the middle of a lower rib and of a lower boss, it ends there and not at the far
    // wall.
    let (mut doc, parting) = housing();
    let floor = stand(&doc);
    add(&mut doc, rib(parting, &floor, [(0.0, -20.0), (0.0, 20.0)], 10.0));
    let half = |h: f64| wide(h) * (48.0 - t * (23.0 - h) - t * h);
    let shared = summed(10.0, |h| wide(h) * (wide(h) / 2.0 - t * h));
    adds(&mut doc, rib(parting, &floor, line, 12.0), summed(12.0, half) - shared);

    let (mut doc, parting) = housing();
    let floor = stand(&doc);
    add(&mut doc, boss(parting, &floor, &[(0.0, 0.0)], (6.0, 8.0), None));
    let shared = summed(8.0, |h| strip(3.0 - t * h, wide(h)) / 2.0 - wide(h) * t * h);
    adds(&mut doc, rib(parting, &floor, line, 10.0), summed(10.0, half) - shared);
}

#[test]
fn a_rib_ends_in_what_its_line_ends_on() {
    a_rib_ends_in_the_first_thing_its_line_meets([(20.0, 0.0), (0.0, 0.0)]);
}

#[test]
fn a_rib_ends_in_what_its_line_starts_on() {
    a_rib_ends_in_the_first_thing_its_line_meets([(0.0, 0.0), (20.0, 0.0)]);
}

#[test]
fn a_rib_on_a_plate_ends_in_a_lower_boss_or_rib() {
    let t = tan(1.0);
    let wide = |h: f64| 1.2 - 2.0 * t * h;
    // Drawn short of a lower boss, it runs on into the boss's near side.
    let (mut doc, parting, top) = plate(rounded(100.0, 60.0, 6.0), 2.0, &[]);
    let top = PlasticStart::Face { face: top };
    add(&mut doc, boss(parting, &top, &[(30.0, 0.0)], (6.0, 5.0), None));
    let end = 27.0 + 1.0 + ((2.0 * t * 8.0) * 100.0).round() / 100.0;
    let shared = summed(5.0, |h| strip(3.0 - t * h, wide(h)) / 2.0 - wide(h) * (30.0 - end + t * h));
    let whole = summed(8.0, |h| wide(h) * (end + 20.0 - 2.0 * t * h));
    adds(&mut doc, rib(parting, &top, [(-20.0, 0.0), (-3.0, 0.0)], 8.0), whole - shared);

    // Drawn to the far side of a lower rib, wherever the two stand.
    for at in [0.0, 7.3, -13.7, 11.9, -21.4, 0.7] {
        let (mut doc, parting, top) = plate(rounded(100.0, 60.0, 6.0), 2.0, &[]);
        let top = PlasticStart::Face { face: top };
        add(&mut doc, rib(parting, &top, [(at, -10.0), (at, 10.0)], 3.0));
        let whole = summed(8.0, |h| wide(h) * (20.6 - 2.0 * t * h));
        let shared = summed(3.0, |h| wide(h).powi(2));
        adds(&mut doc, rib(parting, &top, [(at + 20.0, 0.0), (at - 0.6, 0.0)], 8.0), whole - shared);
    }
}

#[test]
fn a_rib_fills_the_room_up_to_a_wall_that_leans_away() {
    // Walls that lean further over the rib's height than they are thick.
    for (draft, height) in [(10.0, 8.0), (10.0, 15.0), (10.0, 20.0), (12.0, 10.0), (12.0, 20.0)] {
        let (mut doc, parting) = part("Leaning", on_top(draft, 2.0));
        wall(&mut doc, parting, 25.0, (ExtrudeOp::Boss, false), rounded(100.0, 60.0, 10.0));
        wall(&mut doc, parting, 23.0, (ExtrudeOp::Cut, false), rounded(96.0, 56.0, 8.0));
        let floor = PlasticStart::Face { face: face(&doc, -Vec3::Z, -23.0) };
        let mut kind = rib(parting, &floor, [(3.0, -10.0), (3.0, 10.0)], height);
        let FeatureKind::Rib(drawn) = &mut kind else { panic!("a rib") };
        drawn.draft_deg = Some(1.0);
        let (s, t) = (tan(1.0), tan(draft));
        adds(&mut doc, kind, summed(height, |h| (1.2 - 2.0 * s * h) * (56.0 - 2.0 * t * (23.0 - h))));
    }
}

/// A round wall no thicker than the rib, met `off` from its middle.
fn a_rib_fills_the_room_up_to_a_round_wall(draft: f64, height: f64, off: f64) {
    let (mut doc, parting) = part("Round", on_top(draft, 1.0));
    wall(&mut doc, parting, 25.0, (ExtrudeOp::Boss, false), round(80.0));
    wall(&mut doc, parting, 23.0, (ExtrudeOp::Cut, false), round(78.0));
    let floor = PlasticStart::Face { face: face(&doc, -Vec3::Z, -23.0) };
    let t = tan(draft);
    let slice = |h: f64| {
        let (r, half) = (39.0 - t * (23.0 - h), 0.6 - t * h);
        cap(r, off - half) - cap(r, off + half)
    };
    let expected = if off == 0.0 {
        summed(height, |h| strip(39.0 - t * (23.0 - h), 1.2 - 2.0 * t * h))
    } else {
        summed(height, slice)
    };
    adds(&mut doc, rib(parting, &floor, [(-5.0, off), (5.0, off)], height), expected);
}

#[test]
fn a_rib_with_its_own_draft_fills_the_room_up_to_a_round_wall() {
    let (mut doc, parting) = part("Round", on_top(1.5, 2.5));
    wall(&mut doc, parting, 30.0, (ExtrudeOp::Boss, false), round(80.0));
    wall(&mut doc, parting, 27.5, (ExtrudeOp::Cut, false), round(75.0));
    let floor = PlasticStart::Face { face: face(&doc, -Vec3::Z, -27.5) };
    let mut kind = rib(parting, &floor, [(-10.0, 0.0), (10.0, 0.0)], 9.0);
    let FeatureKind::Rib(drawn) = &mut kind else { panic!("a rib") };
    (drawn.thickness, drawn.draft_deg) = (RibThickness::Length { thickness: 1.6 }, Some(1.0));
    let (s, t) = (tan(1.0), tan(1.5));
    adds(&mut doc, kind, summed(9.0, |h| strip(37.5 - t * (27.5 - h), 1.6 - 2.0 * s * h)));
}

#[test]
fn a_rib_through_the_middle_fills_the_room_up_to_a_round_wall() {
    a_rib_fills_the_room_up_to_a_round_wall(1.0, 10.0, 0.0);
}

#[test]
fn a_rib_beside_the_middle_fills_the_room_up_to_a_round_wall() {
    a_rib_fills_the_room_up_to_a_round_wall(1.0, 10.0, 34.0);
}

#[test]
fn a_rib_near_the_side_fills_the_room_up_to_a_round_wall() {
    a_rib_fills_the_room_up_to_a_round_wall(1.0, 10.0, 36.0);
}

#[test]
fn a_high_rib_fills_the_room_up_to_a_round_wall() {
    a_rib_fills_the_room_up_to_a_round_wall(1.5, 20.0, 0.0);
}

fn a_window_goes_through_a_curved_wall_at_any_angle(draft: f64, tilt: f64, round_wall: &[f64], corner: &[f64]) {
    // The hook's window: 3 wide with 0.1 room all round, from 0.1 under the catch to 0.1 over the lead-in.
    let windows = |parting: FeatureId, places: &[(f64, f64, f64)]| {
        let start = PlasticStart::Parting { flip: false };
        let FeatureKind::Snap(mut snap) = hooks(parting, start, true) else { panic!("hooks") };
        // Thick enough to keep its catch at the most draft below.
        (snap.width, snap.thickness) = (3.0, 2.0);
        let place = |(u, v, angle_deg): &(f64, f64, f64)| SnapPlace { point: P2::new(*u, *v), angle_deg: *angle_deg };
        snap.places = places.iter().map(place).collect();
        FeatureKind::Snap(snap)
    };
    // What one takes from between two circles that narrow with the draft.
    let taken = |inner: f64, outer: f64, t: f64| {
        summed(0.6 / tan(30.0) + 0.2, |h| {
            let (z, w) = (7.9 + h, 3.2 - 2.0 * t * h);
            (strip(outer - t * z, w) - strip(inner - t * z, w)) / 2.0
        })
    };
    let at = |(u, v): (f64, f64), r: f64, angle: f64| {
        let (s, c) = angle.to_radians().sin_cos();
        (u + r * c, v + r * s, angle)
    };
    let t = tan(draft);
    let tilted = || PartingFeature { tilt_x_deg: tilt, tilt_y_deg: -tilt / 2.0, ..on_top(draft, 2.0) };
    // Three hooks a third of a turn apart, first along an axis and then not.
    for first in round_wall {
        let (mut doc, parting) = part("Round", tilted());
        wall(&mut doc, parting, 25.0, (ExtrudeOp::Boss, false), round(80.0));
        wall(&mut doc, parting, 23.0, (ExtrudeOp::Cut, false), round(76.0));
        let places = [0.0, 120.0, 240.0].map(|on| at((0.0, 0.0), 37.0, *first + on));
        adds(&mut doc, windows(parting, &places), -3.0 * taken(38.0, 40.0, t));
    }
    // Through the round corner of the housing, and at 20 degrees partly through its flat side,
    // from where the hook stands clear of the wall at every draft.
    for angle in corner {
        let (mut doc, parting) = part("Housing", tilted());
        wall(&mut doc, parting, 25.0, (ExtrudeOp::Boss, false), rounded(100.0, 60.0, 6.0));
        wall(&mut doc, parting, 23.0, (ExtrudeOp::Cut, false), rounded(96.0, 56.0, 4.0));
        let kind = windows(parting, &[at((44.0, 24.0), 2.9, *angle)]);
        if *angle == 20.0 {
            let added = try_add(&mut doc, kind).unwrap();
            assert!((-9.0..-7.0).contains(&added), "{added}");
        } else {
            adds(&mut doc, kind, -taken(4.0, 6.0, t));
        }
    }
}

#[test]
fn a_window_goes_through_a_curved_wall_without_draft() {
    a_window_goes_through_a_curved_wall_at_any_angle(0.0, 0.0, &[0.0, 45.0, 77.7], &[20.0, 30.0, 45.0, 60.0]);
}

#[test]
fn a_window_goes_through_a_curved_wall_with_a_little_draft() {
    a_window_goes_through_a_curved_wall_at_any_angle(1.0, 0.0, &[0.0, 45.0, 77.7], &[20.0, 30.0, 45.0, 60.0]);
}

#[test]
fn a_window_goes_through_a_curved_wall_with_more_draft() {
    a_window_goes_through_a_curved_wall_at_any_angle(3.0, 0.0, &[0.0, 45.0, 77.7], &[20.0, 30.0, 45.0, 60.0]);
}

#[test]
fn a_window_goes_through_a_round_wall_on_a_tilted_plane() {
    a_window_goes_through_a_curved_wall_at_any_angle(1.0, 12.0, &[0.0, 77.7], &[]);
}

#[test]
fn a_window_goes_through_a_round_corner_on_a_tilted_plane() {
    a_window_goes_through_a_curved_wall_at_any_angle(1.0, 12.0, &[], &[30.0]);
}

#[test]
fn left_and_right_are_seen_from_the_top_of_the_feature_whichever_way_it_rises() {
    for flip in [false, true] {
        let up = if flip { -Vec3::Z } else { Vec3::Z };
        let start = PlasticStart::Parting { flip };
        // The sides named left and right lie on those sides of a direction, seen with `up` up.
        let sided = |doc: &Document, names: [&str; 2], ahead: Vec3| {
            let labels = doc.face_labels(doc.body().unwrap());
            let topology = doc.kernel().topology(doc.body().unwrap()).unwrap();
            for (name, side) in names.into_iter().zip([-1.0, 1.0]) {
                let named = |id: FaceId| {
                    labels.iter().any(|(face, l)| *face == id && l.as_ref().is_some_and(|l| l.text.ends_with(name)))
                };
                let faces: Vec<f64> = topology
                    .faces
                    .iter()
                    .filter(|face| named(face.id))
                    .map(|face| side * face.centroid.dot(ahead.cross(up)))
                    .collect();
                assert!(!faces.is_empty() && faces.iter().all(|at| *at > 0.1), "{flip} {name}: {faces:?}");
            }
        };

        // A plate on the other side of the parting plane carries them.
        let base = || {
            let (mut doc, parting) = part("Plate", on_top(1.0, 2.0));
            wall(&mut doc, parting, 2.0, (ExtrudeOp::Boss, !flip), rounded(100.0, 60.0, 6.0));
            (doc, parting)
        };
        let (mut doc, parting) = base();
        add(&mut doc, rib(parting, &start, [(-20.0, 0.0), (20.0, 0.0)], 5.0));
        sided(&doc, ["\u{b7} Left side", "\u{b7} Right side"], Vec3::X);
        let one = |window: bool, at: f64| {
            let FeatureKind::Snap(mut snap) = hooks(parting, start.clone(), window) else { panic!("hooks") };
            snap.places = vec![SnapPlace { point: P2::new(0.0, at), angle_deg: 90.0 }];
            FeatureKind::Snap(snap)
        };
        let (mut doc, _) = base();
        add(&mut doc, one(false, 0.0));
        sided(&doc, ["\u{b7} Left side", "\u{b7} Right side"], Vec3::Y);

        // The window for that hook, in a housing open at the parting plane.
        let (mut doc, parting) = part("Housing", on_top(1.0, 2.0));
        wall(&mut doc, parting, 25.0, (ExtrudeOp::Boss, flip), rounded(100.0, 60.0, 6.0));
        wall(&mut doc, parting, 23.0, (ExtrudeOp::Cut, flip), rounded(96.0, 56.0, 4.0));
        add(&mut doc, one(true, 27.3));
        sided(&doc, ["Window left side", "Window right side"], Vec3::Y);
    }
}

// A volume of a part whose round drafted walls or bosses a rib or boss runs through takes the
// kernel long, so no test below asks for more than two of those.

#[test]
fn a_boss_on_a_rib_keeps_its_hole_open() {
    let t = tan(1.0);
    let wide = |h: f64| 1.2 - 2.0 * t * h;
    // On a rib, with a hole inside the boss and one on into the floor.
    for depth in [12.0, 16.0] {
        let (mut doc, parting) = housing();
        let floor = PlasticStart::Face { face: face(&doc, -Vec3::Z, -23.0) };
        add(&mut doc, rib(parting, &floor, [(-30.0, 0.0), (30.0, 0.0)], 12.0));
        let post = cone(3.0, 15.0, t) - summed(12.0, |h| strip(3.0 - t * h, wide(h)));
        let kind = boss(parting, &floor, &[(10.0, 0.0)], (6.0, 15.0), Some((2.5, depth)));
        adds(&mut doc, kind, post - cone(1.25, depth, t));
    }
}

#[test]
fn bosses_that_overlap_keep_their_holes_open() {
    // In one feature.
    let t = tan(1.0);
    let (mut doc, parting) = housing();
    let floor = PlasticStart::Face { face: face(&doc, -Vec3::Z, -23.0) };
    let shared = summed(15.0, |h| 2.0 * cap(3.0 - t * h, 2.0));
    let pair = 2.0 * (cone(3.0, 15.0, t) - cone(1.25, 12.0, t)) - shared;
    let kind = boss(parting, &floor, &[(-2.0, 0.0), (2.0, 0.0)], (6.0, 15.0), Some((2.5, 12.0)));
    adds(&mut doc, kind, pair);
}

#[test]
fn a_boss_with_something_over_its_hole_is_refused() {
    let t = tan(1.0);
    let (mut doc, parting) = housing();
    let floor = PlasticStart::Face { face: face(&doc, -Vec3::Z, -23.0) };
    // Partly in a wall, with its hole clear of the wall. Nearer, the wall stands over the hole.
    let inside = summed(15.0, |h| {
        let r = 2.5 - t * h;
        PI * r * r - cap(r, 2.0 - t * (23.0 - h))
    });
    let kind = boss(parting, &floor, &[(30.0, 26.0)], (5.0, 15.0), Some((2.5, 12.0)));
    adds(&mut doc, kind, inside - cone(1.25, 12.0, t));
    let kind = boss(parting, &floor, &[(-30.0, 27.0)], (5.0, 15.0), Some((2.5, 12.0)));
    refuses(&mut doc, kind, "stands over the boss's hole");

    // Under a rib higher than the boss no screw reaches the hole.
    add(&mut doc, rib(parting, &floor, [(-30.0, -10.0), (30.0, -10.0)], 14.0));
    let kind = boss(parting, &floor, &[(10.0, -10.0)], (6.0, 10.0), Some((2.5, 8.0)));
    refuses(&mut doc, kind, "stands over the boss's hole");
}

#[test]
fn a_hook_keeps_its_catch_at_every_draft_it_allows() {
    let size = |width, thickness, length, catch, lead_deg| SnapFeature {
        parting: FeatureId(1),
        start: PlasticStart::Parting { flip: false },
        places: vec![SnapPlace { point: P2::new(7.3, 4.1), angle_deg: 90.0 }],
        width,
        thickness,
        length,
        catch,
        lead_deg,
        clearance: 0.1,
        window: false,
        draft_deg: None,
    };
    for hook in [
        size(6.0, 1.2, 8.0, 0.6, 30.0),
        size(3.0, 2.0, 12.0, 1.5, 45.0),
        size(10.0, 1.5, 5.0, 0.3, 15.0),
        size(1.5, 3.0, 6.0, 2.0, 60.0),
    ] {
        // The most draft it takes, to a thousandth of a degree.
        let (mut fits, mut closes) = (0.0, 40.0);
        while closes - fits > 1e-3 {
            let middle = (fits + closes) / 2.0;
            if hook.draft_fits(middle).is_none() { fits = middle } else { closes = middle }
        }
        let most = (fits * 1000.0_f64).floor() / 1000.0;
        assert!(most > 1.0, "{hook:?}");
        for draft in [0.0, 1.0, (most / 2.0 * 1000.0).round() / 1000.0, most] {
            let (mut doc, parting, top) = plate(rounded(100.0, 60.0, 6.0), 2.0, &[]);
            let (t, close) = (tan(draft), tan(hook.lead_deg) - tan(draft));
            let across = |z: f64| hook.width - 2.0 * t * z;
            let beam = integral(hook.length + hook.head(draft), |z| (hook.thickness - 2.0 * t * z) * across(z));
            let catch = integral(hook.catch / close, |z| (hook.catch - close * z) * across(hook.length + z));
            let start = PlasticStart::Face { face: top };
            let kind = SnapFeature { parting, start, draft_deg: Some(draft), ..hook.clone() };
            adds(&mut doc, FeatureKind::Snap(kind), beam + catch);
        }
    }
}

#[test]
fn what_does_not_meet_the_part_is_refused() {
    let (mut doc, parting) = housing();
    let t = tan(1.0);
    let floor = PlasticStart::Face { face: face(&doc, -Vec3::Z, -23.0) };
    let hook = |start: &PlasticStart, at: (f64, f64), window: bool| {
        let FeatureKind::Snap(mut snap) = hooks(parting, start.clone(), window) else { panic!("hooks") };
        snap.places = vec![SnapPlace { point: P2::new(at.0, at.1), angle_deg: 90.0 }];
        FeatureKind::Snap(snap)
    };
    refuses(&mut doc, boss(parting, &floor, &[(70.0, 0.0)], (6.0, 15.0), None), "stand apart");
    refuses(&mut doc, hook(&floor, (70.0, 0.0), false), "stand apart");
    let open = PlasticStart::Parting { flip: false };
    refuses(&mut doc, hook(&open, (0.0, 0.0), true), "takes nothing away");
    refuses(&mut doc, hook(&open, (0.0, 25.8), true), "does not go through the wall");
    // The opening, narrowing upward from 0.1 under the catch to 0.1 over the lead-in's end.
    let opening = |wall: f64| -wall * integral(0.6 / tan(30.0) + 0.2, |z| 2.0 * (3.1 - t * z));
    adds(&mut doc, hook(&open, (0.0, 27.3), true), opening(2.0));

    // A foot partly over an edge is a choice, as long as the part stays in one piece.
    let (mut slab, on, top) = plate(rounded(100.0, 60.0, 6.0), 2.0, &[]);
    let foot = PlasticStart::Face { face: top };
    adds(&mut slab, boss(on, &foot, &[(50.0, 0.0)], (6.0, 8.0), None), cone(3.0, 8.0, t));

    // A side of the slab leans from the pull by the draft, so it is not parallel to the parting plane.
    let faces = slab.kernel().topology(slab.body().unwrap()).unwrap().faces;
    let side = faces.iter().find(|f| f.normal.is_some_and(|n| n.z.abs() < 0.5)).unwrap().id;
    let side = PlasticStart::Face { face: slab.plane_ref(side).unwrap() };
    refuses(&mut slab, boss(on, &side, &[(0.0, 0.0)], (1.0, 1.0), None), "not parallel to the parting plane");

    // A wall thicker than the part's, which the window does not get through.
    let (mut thick, parting) = part("Thick", on_top(1.0, 2.0));
    wall(&mut thick, parting, 25.0, (ExtrudeOp::Boss, false), rounded(100.0, 60.0, 6.0));
    wall(&mut thick, parting, 20.0, (ExtrudeOp::Cut, false), rounded(90.0, 50.0, 2.0));
    let FeatureKind::Snap(mut snap) = hooks(parting, open.clone(), true) else { panic!("hooks") };
    snap.places = vec![SnapPlace { point: P2::new(0.0, 24.3), angle_deg: 90.0 }];
    refuses(&mut thick, FeatureKind::Snap(snap.clone()), "does not go through the wall");
    set_parting(&mut thick, |p| p.wall = 5.0);
    adds(&mut thick, FeatureKind::Snap(snap), opening(5.0));
}

/// What a lip adds or its groove takes, `near` from the edge of a face with this area left when
/// it is moved in.
fn band(area: &dyn Fn(f64) -> f64, near: f64, groove: bool) -> f64 {
    let t = tan(1.0);
    let (room, height, sign) = if groove { (0.1, 1.6, -1.0) } else { (0.0, 1.5, 1.0) };
    sign * summed(height, |z| area(near - room + t * z) - area(near + 1.0 + room - t * z))
}

#[test]
fn a_lip_and_its_groove_keep_to_their_face() {
    // On the 2 mm rim of the housing the default inset lies over the opening.
    let (mut doc, parting) = housing();
    let rim = face(&doc, -Vec3::Z, 0.0);
    for groove in [false, true] {
        refuses(&mut doc, lip(parting, rim.clone(), None, groove), "does not fit inside this face");
    }
    adds(&mut doc, lip(parting, rim.clone(), Some(0.5), false), band(&moved_in, 0.5, false));
    doc.undo().unwrap();
    adds(&mut doc, lip(parting, rim, Some(0.5), true), band(&moved_in, 0.5, true));

    // A hole beside its way changes nothing.
    for groove in [false, true] {
        let (mut doc, parting, top) = plate(rounded(100.0, 60.0, 6.0), 4.0, &[(0.0, 0.0, 20.0)]);
        adds(&mut doc, lip(parting, top, None, groove), band(&moved_in, 2.1, groove));
    }

    // On a ring: wide enough, and too narrow.
    let ring = |b: f64| PI * (30.0 - b).powi(2);
    let (mut doc, parting, top) = plate(round(60.0), 4.0, &[(0.0, 0.0, 40.0)]);
    adds(&mut doc, lip(parting, top, None, false), band(&ring, 2.1, false));
    for bore in [54.0, 58.0] {
        let (mut doc, parting, top) = plate(round(60.0), 4.0, &[(0.0, 0.0, bore)]);
        for groove in [false, true] {
            refuses(&mut doc, lip(parting, top.clone(), None, groove), "does not fit inside this face");
        }
    }

    // Two pads on a neck narrower than two insets.
    let pads = |s: &mut Sketch| {
        let corners = [(-20.0, -10.0), (-5.0, -10.0), (-5.0, -3.0), (5.0, -3.0), (5.0, -10.0), (20.0, -10.0)];
        let back = corners.iter().rev().map(|(u, v)| (*u, -*v));
        let corners: Vec<P2> = corners.iter().copied().chain(back).map(|(u, v)| P2::new(u, v)).collect();
        for i in 0..corners.len() {
            s.add(EntityKind::Line { a: corners[i], b: corners[(i + 1) % corners.len()] }, false);
        }
    };
    let (mut doc, parting, top) = plate(pads, 2.0, &[]);
    for inset in [None, Some(2.5), Some(3.5)] {
        refuses(&mut doc, lip(parting, top.clone(), inset, false), "does not fit inside this face");
    }

    // An outline of anything but lines and circular arcs.
    let (mut oval, parting) = part("Oval", on_top(1.0, 2.0));
    let mut sketch = Sketch::new();
    let [center, major, minor] = [(0.0, 0.0), (30.0, 0.0), (0.0, 20.0)].map(|(u, v)| P2::new(u, v));
    sketch.add(EntityKind::Ellipse { center, major, minor }, false);
    let plane = SketchPlane::Feature { feature: parting, offset: 0.0 };
    let profile =
        ProfileSource::Sketch { feature: add(&mut oval, FeatureKind::Sketch(SketchFeature { plane, sketch })) };
    let end = EndCondition::Blind { depth: 4.0 };
    let (operation, options) = (ExtrudeOp::Boss, ExtrudeOptions::default());
    add(&mut oval, FeatureKind::Extrude(ExtrudeFeature { profile, operation, end, reverse: true, options }));
    let top = face(&oval, Vec3::Z, 0.0);
    refuses(&mut oval, lip(parting, top, None, false), "cannot follow the outline of this face");

    // A groove as deep as the plate would cut it in two.
    let (mut thin, parting, top) = plate(rounded(100.0, 60.0, 6.0), 1.5, &[]);
    refuses(&mut thin, lip(parting, top, None, true), "cut the part in two");
}

/// Past a hole in its way, which stays clear by as much as the edge does.
fn it_goes_round_a_hole(groove: bool) {
    let past_hole = |b: f64| {
        let (r, c) = (2.0 + b, 5.0 - b);
        moved_in(b) - (PI * r * r - cap(r, c))
    };
    let (mut doc, parting, top) = plate(rounded(100.0, 60.0, 6.0), 4.0, &[(0.0, 25.0, 4.0)]);
    adds(&mut doc, lip(parting, top, None, groove), band(&past_hole, 2.1, groove));
}

#[test]
fn a_lip_goes_round_a_hole_in_its_way() {
    it_goes_round_a_hole(false);
}

#[test]
fn a_groove_goes_round_a_hole_in_its_way() {
    it_goes_round_a_hole(true);
}

#[test]
fn a_file_with_any_name_of_the_plastic_tools_says_so() {
    let kernel = || Arc::new(CatallaxKernel::new());
    let mut doc = Document::new("Tapered", kernel());
    let plane = SketchPlane::Datum { datum: DatumPlane::Top, offset: 0.0 };
    let mut sketch = Sketch::new();
    rounded(20.0, 10.0, 2.0)(&mut sketch);
    let profile = add(&mut doc, FeatureKind::Sketch(SketchFeature { plane, sketch }));
    let options = ExtrudeOptions { taper: Some(1.0), ..Default::default() };
    let extrude = add(
        &mut doc,
        FeatureKind::Extrude(ExtrudeFeature {
            profile: ProfileSource::Sketch { feature: profile },
            operation: ExtrudeOp::Boss,
            end: EndCondition::Blind { depth: 5.0 },
            reverse: false,
            options,
        }),
    );
    let new = |doc: &Document| doc.part_json().contains(PLASTIC_FORMAT);
    assert!(!new(&doc), "a taper by itself is as old as tapers");

    // A formula that drives the taper, and one that only reads it.
    let input = Input::Parameter { feature: extrude, parameter: Parameter::Taper };
    doc.execute(Command::Drive { input, expression: "=2+1".into() }).unwrap();
    assert!(new(&doc));
    // The hashes do not count the format: worked out without it, they are the ones the file gets.
    let written = doc.manifest();
    assert_eq!((written.semantic_hash, written.geometry_hash), (doc.semantic_hash(), Some(doc.geometry_hash())));
    let json = doc.part_json();
    let earlier = json.replace(PLASTIC_FORMAT, "soliddraft-part/19");
    let refused = Document::from_part_json(&earlier, kernel()).err().unwrap().to_string();
    assert!(refused.contains("require soliddraft-part/21"), "{refused}");
    assert_eq!(Document::from_part_json(&json, kernel()).unwrap().part_json(), json);
    doc.undo().unwrap();
    assert!(!new(&doc));
    let taper = format!("{}.Taper", doc.feature(extrude).unwrap().name.replace('-', ""));
    doc.execute(Command::SetValue { name: "Slope".into(), expression: format!("={taper}*2") }).unwrap();
    assert!(new(&doc), "a value reads it");
    doc.undo().unwrap();

    // A script that ran one of the commands, whatever is left of what it made.
    let call = |op: &str, input: serde_json::Value| ScriptCall {
        op: op.into(),
        input,
        call: None,
        made: Vec::new(),
        changed: None,
        named: Vec::new(),
    };
    let scripted = |calls: Vec<ScriptCall>| {
        let mut doc = Document::from_part_json(&doc.part_json(), kernel()).unwrap();
        doc.execute(Command::SetScript { script: Some(PartScript::new("", "part", calls)) }).unwrap();
        doc
    };
    assert!(!new(&scripted(vec![call("extrude", serde_json::json!({ "depth": 5 }))])));
    for op in soliddraft_model::plastic::COMMANDS {
        assert!(new(&scripted(vec![call(op, serde_json::json!({}))])), "{op}");
    }
    assert!(new(&scripted(vec![call("drive", serde_json::json!({ "parameter": "taper" }))])));

    // Every name the tools gave to features and faces.
    let (housing, parting) = {
        let (mut doc, parting) = housing();
        furnish(&mut doc, parting);
        (doc, parting)
    };
    for feature in housing.features() {
        let tag = serde_json::to_value(&feature.kind).unwrap()["type"].clone();
        let own = matches!(feature.kind, FeatureKind::Parting(_) | FeatureKind::Rib(_) | FeatureKind::Boss(_));
        assert_eq!(["parting", "rib", "boss", "lip", "snap"].contains(&tag.as_str().unwrap()), own, "{tag}");
    }
    let lip = lip(parting, face(&housing, -Vec3::Z, 0.0), None, false);
    let snap = hooks(parting, PlasticStart::Parting { flip: false }, false);
    let tags = [lip, snap].map(|kind| serde_json::to_value(&kind).unwrap()["type"].clone());
    assert_eq!(tags, [serde_json::json!("lip"), serde_json::json!("snap")]);
}

#[test]
fn the_least_lean_of_a_curved_wall_is_found_between_the_corners_of_its_display() {
    // A cone that leans 5° from its axis, and a pull 4° or so from that axis, turned so that
    // the least lean falls between the display's corners.
    let mut doc = Document::new("Cone", Arc::new(CatallaxKernel::new()));
    let plane = SketchPlane::Datum { datum: DatumPlane::Top, offset: 0.0 };
    let mut sketch = Sketch::new();
    round(20.0)(&mut sketch);
    let profile = add(&mut doc, FeatureKind::Sketch(SketchFeature { plane: plane.clone(), sketch }));
    add(
        &mut doc,
        FeatureKind::Extrude(ExtrudeFeature {
            profile: ProfileSource::Sketch { feature: profile },
            operation: ExtrudeOp::Boss,
            end: EndCondition::Blind { depth: 10.0 },
            reverse: false,
            options: ExtrudeOptions { taper: Some(5.0), ..Default::default() },
        }),
    );
    let tilts = [(2.3, 3.1), (-3.7, 1.3), (0.4, -3.9)];
    add(&mut doc, FeatureKind::Parting(PartingFeature::on(plane)));
    for (x, y) in tilts {
        set_parting(&mut doc, |p| (p.tilt_x_deg, p.tilt_y_deg) = (x, y));
        let between = (x.to_radians().cos() * y.to_radians().cos()).acos().to_degrees();
        let least = 5.0 - between;
        let check = doc.check_draft(Some(least + 2e-5)).unwrap();
        let wall = check.faces.iter().find(|f| f.angle < 45.0).unwrap();
        assert!((wall.angle - least).abs() < 1e-9 && !wall.estimated, "{wall:?}, not {least}");
        assert_eq!(wall.verdict, Verdict::TooSteep);
        assert_eq!(doc.check_draft(Some(least)).unwrap().listed().count(), 0);
        assert!(check.summary().ends_with("It does not tell which way they lean."), "{}", check.summary());
    }
}

/// A parting plane tilted about both its axes, and how far it lies from the Top plane. The
/// sketch frame of a face is turned against the parting plane's by an angle no two decimals
/// share, and so is everything placed in it.
type Tilt = (f64, f64, f64);
const TILTS: [Tilt; 2] = [(12.0, -7.0, 0.0), (-31.0, 44.0, 3.7)];

fn tilted((x, y, offset): Tilt) -> PartingFeature {
    let plane = SketchPlane::Datum { datum: DatumPlane::Top, offset };
    PartingFeature { tilt_x_deg: x, tilt_y_deg: y, plane, ..on_top(1.0, 2.0) }
}

/// The face looking along the pull times `sense`, `up` it from the parting plane.
fn face_up(doc: &Document, parting: FeatureId, sense: f64, up: f64) -> FaceRef {
    let pull = doc.reference_plane(parting).unwrap();
    let normal = pull.normal * sense;
    face(doc, normal, (pull.origin + pull.normal * up).dot(normal))
}

/// A place on the parting plane, as the sketch frame of the face has it.
fn placed(doc: &Document, parting: FeatureId, face: &FaceRef, (u, v): (f64, f64)) -> (f64, f64) {
    let pull = doc.reference_plane(parting).unwrap();
    let own = doc.plane_of(&PlaneRef::Face { face: face.clone() }, doc.body().unwrap()).unwrap();
    let p = pull.to_world(soliddraft_kernel_api::Point2::new(u, v)) - own.origin;
    (p.dot(own.x_dir), p.dot(own.y_dir()))
}

/// What is left of the outline of the housing and lid moved in by `b`.
fn moved_in(b: f64) -> f64 {
    (100.0 - 2.0 * b) * (60.0 - 2.0 * b) - (4.0 - PI) * (6.0 - b).powi(2)
}

fn tilted_housing(tilt: Tilt) -> (Document, FeatureId) {
    let (mut doc, parting) = part("Housing", tilted(tilt));
    wall(&mut doc, parting, 25.0, (ExtrudeOp::Boss, false), rounded(100.0, 60.0, 6.0));
    wall(&mut doc, parting, 23.0, (ExtrudeOp::Cut, false), rounded(96.0, 56.0, 4.0));
    (doc, parting)
}

fn a_tilted_lid_takes_its_lip_and_bosses(tilt: Tilt) {
    let t = tan(1.0);
    let (mut lid, parting) = part("Lid", tilted(tilt));
    wall(&mut lid, parting, 2.0, (ExtrudeOp::Boss, true), rounded(100.0, 60.0, 6.0));
    let inner = face_up(&lid, parting, 1.0, 0.0);
    let ring = summed(1.5, |z| moved_in(2.1 + t * z) - moved_in(3.1 - t * z));
    adds(&mut lid, lip(parting, inner.clone(), None, false), ring);
    lid.undo().unwrap();
    let start = PlasticStart::Face { face: inner.clone() };
    let at = placed(&lid, parting, &inner, (5.0, 10.0));
    // Concentric with a corner of the lid.
    let corner = placed(&lid, parting, &inner, (44.0, 24.0));
    let posts = 2.0 * (cone(3.0, 8.0, t) - cone(1.25, 6.0, t));
    adds(&mut lid, boss(parting, &start, &[at, corner], (6.0, 8.0), Some((2.5, 6.0))), posts);
}

fn a_tilted_housing_takes_ribs(tilt: Tilt) {
    let t = tan(1.0);
    let (mut doc, parting) = tilted_housing(tilt);
    let floor = face_up(&doc, parting, -1.0, 23.0);
    let start = PlasticStart::Face { face: floor.clone() };
    let wide = |h: f64| 1.2 - 2.0 * t * h;
    // One straight across and one that slants, beside it.
    for (from, to) in [((0.0, -20.0), (0.0, 20.0)), ((10.0, -20.0), (22.0, 20.0))] {
        let slope = f64::hypot(to.0 - from.0, to.1 - from.1) / (to.1 - from.1);
        let line = [from, to].map(|p| placed(&doc, parting, &floor, p));
        let across = summed(12.0, |h| slope * wide(h) * (56.0 - 2.0 * t * (23.0 - h)));
        adds(&mut doc, rib(parting, &start, line, 12.0), across);
    }
}

fn a_tilted_housing_takes_a_groove(tilt: Tilt) {
    let t = tan(1.0);
    let (mut doc, parting) = tilted_housing(tilt);
    let rim = face_up(&doc, parting, -1.0, 0.0);
    let groove = -summed(1.6, |z| moved_in(0.4 + t * z) - moved_in(1.6 - t * z));
    adds(&mut doc, lip(parting, rim, Some(0.5), true), groove);
}

// One test for each, so that none runs for minutes.

#[test]
fn a_tilted_lid_takes_its_lip_and_bosses_at_one_tilt() {
    a_tilted_lid_takes_its_lip_and_bosses(TILTS[0]);
}

#[test]
fn a_tilted_lid_takes_its_lip_and_bosses_at_another() {
    a_tilted_lid_takes_its_lip_and_bosses(TILTS[1]);
}

#[test]
fn a_tilted_housing_takes_ribs_at_one_tilt() {
    a_tilted_housing_takes_ribs(TILTS[0]);
}

#[test]
fn a_tilted_housing_takes_ribs_at_another() {
    a_tilted_housing_takes_ribs(TILTS[1]);
}

#[test]
fn a_tilted_housing_takes_a_groove_at_one_tilt() {
    a_tilted_housing_takes_a_groove(TILTS[0]);
}

#[test]
fn a_tilted_housing_takes_a_groove_at_another() {
    a_tilted_housing_takes_a_groove(TILTS[1]);
}

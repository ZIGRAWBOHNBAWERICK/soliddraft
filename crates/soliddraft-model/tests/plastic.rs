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
    FeatureKind, FeatureStatus, MirrorFeature, PlaneRef, ProfileSource, SketchFeature, SketchPlane,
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
    doc.kernel().mass_properties(doc.body().unwrap()).unwrap().volume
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
    assert!(refused.contains("require soliddraft-part/20"), "{refused}");
    let again = Document::from_bytes(&doc.to_bytes().unwrap(), kernel()).unwrap();
    assert_eq!(again.part_json(), json);
    assert_volume(&again, housing_volume(1.0, 1.2));
    assert!(Document::new("Plain", kernel()).part_json().contains(FORMAT));

    let step = doc.export(soliddraft_exchange::Format::Step).unwrap();
    assert!(!step.bytes.is_empty());
}

#[test]
fn a_lid_with_a_lip_and_hooks_closes_the_housing() {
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

    // The windows let the hooks in, and the two parts share no material.
    let (mut base, parting) = housing();
    add(&mut base, hooks(parting, PlasticStart::Parting { flip: false }, true));
    let shared = Arc::new(CatallaxKernel::new());
    let [lid, base] = [lid, base].map(|doc| Document::from_part_json(&doc.part_json(), shared.clone()).unwrap());
    let at = |doc: &Document, z: f64| PlacedBody {
        body: doc.body().unwrap(),
        translation: [0.0, 0.0, z],
        rotation: [0.0, 0.0, 0.0, 1.0],
    };
    let overlap = |z: f64| {
        let ask = || lid.kernel().body_relation(at(&lid, z), at(&base, 0.0), None);
        let (relation, _) = with_request_allowance(1_000_000_000, ask);
        relation.unwrap().overlap.unwrap().positive
    };
    assert_eq!(overlap(0.0), Some(false));
    // Pulled up by more than the play, the catches hold.
    assert_eq!(overlap(-0.15), Some(true));
}

#[test]
fn a_round_housing_on_a_tilted_parting_plane_builds_the_same_way() {
    // Not one of the agreed parts: round, draft 1.5, wall 2.5, its parting plane tilted both ways.
    let parting = PartingFeature { tilt_x_deg: 12.0, tilt_y_deg: -7.0, ..on_top(1.5, 2.5) };
    let (mut doc, id) = part("Round housing", parting);
    wall(&mut doc, id, 30.0, (ExtrudeOp::Boss, false), round(80.0));
    wall(&mut doc, id, 27.5, (ExtrudeOp::Cut, false), round(75.0));
    let t = tan(1.5);
    let shell = |t: f64| cone(40.0, 30.0, t) - cone(37.5, 27.5, t);
    assert_volume(&doc, shell(t));

    let pull = doc.reference_plane(id).unwrap().normal;
    let floor = face(&doc, -pull, -27.5);
    let posts = [(20.0, 5.0), (-12.0, 17.0), (-9.0, -20.0)].map(|(u, v)| P2::new(u, v)).to_vec();
    let bosses = add(
        &mut doc,
        FeatureKind::Boss(BossFeature {
            parting: id,
            start: PlasticStart::Face { face: floor.clone() },
            points: posts,
            diameter: 7.0,
            height: 18.0,
            hole: Some(BossHole { diameter: 3.0, depth: 14.0 }),
            draft_deg: None,
        }),
    );
    let posts = |t: f64| 3.0 * (cone(3.5, 18.0, t) - cone(1.5, 14.0, t));
    assert_volume(&doc, shell(t) + posts(t));
    let check = doc.check_draft(None).unwrap();
    assert_eq!((check.sloped().count(), check.listed().count()), (8, 0), "{}", check.summary());

    // A rib between two places on the round wall.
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
    let s = tan(1.0);
    let rib = |t: f64| {
        // Across the rib the round wall lies further out toward its middle.
        let n = 4000;
        let slice = |h: f64| {
            let (half, r) = (0.8 - s * h, 37.5 - t * (27.5 - h));
            half * (r * r - half * half).sqrt() + r * r * (half / r).asin()
        };
        (0..n).map(|i| 2.0 * slice(9.0 * (f64::from(i) + 0.5) / f64::from(n)) * 9.0 / f64::from(n)).sum::<f64>()
    };
    assert_volume(&doc, shell(t) + posts(t) + rib(t));
    // The rib keeps the draft it states when the part's changes.
    set_parting(&mut doc, |p| p.draft_deg = 1.0);
    assert_volume(&doc, shell(s) + posts(s) + rib(s));
    assert_eq!(doc.check_draft(None).unwrap().listed().count(), 0);

    // The feature says what is wrong with it instead of building something else.
    edit(&mut doc, bosses, |kind| {
        let FeatureKind::Boss(boss) = kind else { panic!("bosses") };
        boss.draft_deg = Some(20.0);
    });
    let FeatureStatus::Failed(why) = doc.status(bosses).unwrap() else { panic!("{:?}", doc.status(bosses)) };
    assert!(why.contains("closes the boss"), "{why}");
}

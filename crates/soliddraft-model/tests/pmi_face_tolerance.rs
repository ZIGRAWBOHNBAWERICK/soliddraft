//! How a face stands under its tolerances: each control compared with a design size the
//! part states apart from the body, worked out again after an edit, and never passing
//! without a stated design size, a resolved datum or a kind SolidDraft evaluates.

use std::sync::Arc;

use soliddraft_kernel_api::pmi::{
    Anchor, DatumRef, Decimal, GdtCharacteristic, MaterialCondition, PmiItem, PmiKind, PositionControl, PositionFrame,
    PositionSegment, SizeKind, Tolerance,
};
use soliddraft_kernel_api::{FaceId, SurfaceKind, Vec3};
use soliddraft_kernel_catallax::CatallaxKernel;
use soliddraft_model::pmi::{FaceTolerance, Outcome};
use soliddraft_model::sketch::{P2, Sketch, solve::solve};
use soliddraft_model::{
    Command, DatumPlane, Document, EndCondition, ExtrudeFeature, ExtrudeOp, FaceRef, FeatureId, FeatureKind,
    ProfileSource, SketchFeature, SketchPlane,
};

fn add(doc: &mut Document, kind: FeatureKind) -> FeatureId {
    doc.execute(Command::AddFeature { kind, name: None, position: None, via_assistant: false })
        .unwrap()
        .created
        .unwrap()
}

fn sketch(draw: impl FnOnce(&mut Sketch)) -> FeatureKind {
    let mut sketch = Sketch::new();
    draw(&mut sketch);
    solve(&mut sketch, None, true);
    FeatureKind::Sketch(SketchFeature { sketch, plane: SketchPlane::Datum { datum: DatumPlane::Top, offset: 0.0 } })
}

fn bore(x: f64, diameter: f64) -> FeatureKind {
    sketch(|s| {
        s.circle_at(P2::new(x, 3.0), diameter).unwrap();
    })
}

/// A 40 by 30 by 10 plate about the origin with a bore of 8 mm through it at (5, 3):
/// 18 mm from the side at y = -15 and 25 mm from the side at x = -20.
fn bracket() -> (Document, FeatureId) {
    let mut doc = Document::new("Status bracket", Arc::new(CatallaxKernel::new()));
    let plate = add(
        &mut doc,
        sketch(|s| {
            s.rectangle(P2::new(0.0, 0.0), 40.0, 30.0).unwrap();
        }),
    );
    let hole = add(&mut doc, bore(5.0, 8.0));
    for (feature, operation, end) in [
        (plate, ExtrudeOp::Boss, EndCondition::Blind { depth: 10.0 }),
        (hole, ExtrudeOp::Cut, EndCondition::ThroughAll),
    ] {
        add(
            &mut doc,
            FeatureKind::Extrude(ExtrudeFeature {
                profile: ProfileSource::Sketch { feature },
                operation,
                end,
                reverse: false,
                options: Default::default(),
            }),
        );
    }
    (doc, hole)
}

/// The one face that looks along `normal`, or the bore's wall for `None`.
fn face(doc: &Document, normal: Option<Vec3>) -> FaceId {
    let topology = doc.kernel().topology(doc.body().unwrap()).unwrap();
    let ids: Vec<_> = topology
        .faces
        .iter()
        .filter(|face| match normal {
            Some(normal) => face.normal.is_some_and(|n| n.dot(normal) > 0.9999),
            None => face.surface == SurfaceKind::Cylinder,
        })
        .map(|face| face.id)
        .collect();
    assert_eq!(ids.len(), 1);
    ids[0]
}

fn named(doc: &Document, normal: Option<Vec3>) -> Vec<FaceRef> {
    doc.pmi_feature(&[face(doc, normal)]).unwrap()
}

fn put(doc: &mut Document, id: &str, kind: PmiKind<FaceRef>) {
    let replaces = doc.pmi().item(id).map(|item| item.id.clone());
    doc.execute(Command::PutPmiItem { item: Box::new(PmiItem { id: id.into(), kind }), replaces }).unwrap();
}

fn diameter(wall: &[FaceRef], tolerance: Tolerance, nominal: Option<f64>) -> PmiKind<FaceRef> {
    PmiKind::Size {
        size: SizeKind::Diameter,
        features: vec![wall.to_vec()],
        tolerance,
        through: true,
        thread: None,
        nominal,
    }
}

fn basic(from: Vec<FaceRef>, to: Vec<FaceRef>, nominal: f64) -> PmiKind<FaceRef> {
    PmiKind::Location {
        from: Anchor { feature: from, at: Default::default() },
        to: Anchor { feature: to, at: Default::default() },
        tolerance: Tolerance::Basic,
        nominal: Some(nominal),
    }
}

/// Each control as (item, what, outcome), in the part's order.
fn controls(status: &FaceTolerance) -> Vec<(&str, &str, Outcome)> {
    status.controls.iter().map(|c| (c.item.as_str(), c.what.as_str(), c.outcome)).collect()
}

fn close(actual: Option<f64>, expected: f64) {
    assert!(actual.is_some_and(|actual| (actual - expected).abs() < 1e-9), "{actual:?} is not {expected}");
}

#[test]
fn a_size_needs_a_stated_design_size_and_follows_an_edit() {
    let (mut doc, hole) = bracket();
    let wall = named(&doc, None);
    let top = face(&doc, Some(Vec3::Z));

    // No tolerance names the top: that is no outcome, not a pass.
    assert_eq!(doc.face_tolerance(top), FaceTolerance::default());

    // A tolerance with no design size is not determined, and says what would settle it.
    put(&mut doc, "Bore diameter", diameter(&wall, Tolerance::Symmetric { value: 0.1 }, None));
    let status = doc.face_tolerance(face(&doc, None));
    assert_eq!(status.outcome, Some(Outcome::NotDetermined));
    assert_eq!(controls(&status), [("Bore diameter", "Diameter", Outcome::NotDetermined)]);
    assert!(status.controls[0].reason.as_deref().is_some_and(|reason| reason.starts_with("No design size is stated.")));
    assert_eq!((status.controls[0].measured_mm, status.controls[0].member), (None, None));

    // With its design size the model is compared: 8 in 7.9 to 8.1.
    put(&mut doc, "Bore diameter", diameter(&wall, Tolerance::Symmetric { value: 0.1 }, Some(8.0)));
    let status = doc.face_tolerance(face(&doc, None));
    assert_eq!(status.outcome, Some(Outcome::InTolerance));
    let control = &status.controls[0];
    close(control.measured_mm, 8.0);
    close(control.lower_mm, 7.9);
    close(control.upper_mm, 8.1);
    assert_eq!(control.summary(), "Bore diameter, Diameter: In tolerance, 8 in 7.9 to 8.1 mm");

    // The bore is edited to 8.3 mm: the same item now reads out of tolerance.
    doc.execute(Command::EditFeature { id: hole, kind: bore(5.0, 8.3) }).unwrap();
    let status = doc.face_tolerance(face(&doc, None));
    assert_eq!(status.outcome, Some(Outcome::OutOfTolerance));
    close(status.controls[0].measured_mm, 8.3);
    assert_eq!(status.controls[0].summary(), "Bore diameter, Diameter: Out of tolerance, 8.3 in 7.9 to 8.1 mm");
    doc.undo().unwrap();
    assert_eq!(doc.face_tolerance(face(&doc, None)).outcome, Some(Outcome::InTolerance));

    // A fit class with no limits the part knows is not determined either.
    put(&mut doc, "Bore diameter", diameter(&wall, Tolerance::parse("H7").unwrap(), Some(8.0)));
    let status = doc.face_tolerance(face(&doc, None));
    assert_eq!(status.outcome, Some(Outcome::NotDetermined));
    assert_eq!(status.controls[0].reason.as_deref(), Some("The fit class has no known numerical limits."));
}

#[test]
fn several_controls_on_one_face_stay_apart_and_the_worst_decides() {
    let (mut doc, hole) = bracket();
    let wall = named(&doc, None);
    let datums = [named(&doc, Some(-Vec3::Z)), named(&doc, Some(-Vec3::Y)), named(&doc, Some(-Vec3::X))];
    for (letter, feature) in ["A", "B", "C"].into_iter().zip(&datums) {
        put(&mut doc, &format!("Datum {letter}"), PmiKind::Datum { letter: letter.into(), feature: feature.clone() });
    }
    put(&mut doc, "Bore diameter", diameter(&wall, Tolerance::Symmetric { value: 0.1 }, Some(8.0)));
    let position = PmiKind::Gdt {
        characteristic: GdtCharacteristic::Position,
        tolerance: 0.2,
        diameter: true,
        material: MaterialCondition::Regardless,
        datums: ["A", "B", "C"].map(DatumRef::new).to_vec(),
        features: vec![wall.clone()],
    };
    put(&mut doc, "Bore position", position);
    let wall_face = |doc: &Document| face(doc, None);

    // The position has no design position yet: the size passes, the face does not.
    let status = doc.face_tolerance(wall_face(&doc));
    assert_eq!(
        controls(&status),
        [("Bore diameter", "Diameter", Outcome::InTolerance), ("Bore position", "Position", Outcome::NotDetermined)]
    );
    assert_eq!(status.outcome, Some(Outcome::NotDetermined));
    assert!(
        status.controls[1].reason.as_deref().is_some_and(|reason| reason.starts_with("No design position is stated."))
    );

    // Basic distances from B and C state where the bore belongs.
    put(&mut doc, "Bore from B", basic(datums[1].clone(), wall.clone(), 18.0));
    put(&mut doc, "Bore from C", basic(datums[2].clone(), wall.clone(), 25.0));
    let status = doc.face_tolerance(wall_face(&doc));
    assert_eq!(status.outcome, Some(Outcome::InTolerance));
    assert_eq!(status.controls[1].summary(), "Bore position, Position: In tolerance, 0 in 0 to 0.2 mm");
    // A basic dimension is a target, not a control of its own.
    assert_eq!(status.controls.len(), 2);

    // Moved 0.05 mm, the axis is 0.1 mm across from where it belongs: inside the zone.
    doc.execute(Command::EditFeature { id: hole, kind: bore(5.05, 8.0) }).unwrap();
    let status = doc.face_tolerance(wall_face(&doc));
    assert_eq!(status.outcome, Some(Outcome::InTolerance));
    close(status.controls[1].measured_mm, 0.1);

    // Moved 0.5 mm, the position fails while the size still passes: the face is out.
    doc.execute(Command::EditFeature { id: hole, kind: bore(5.5, 8.0) }).unwrap();
    let status = doc.face_tolerance(wall_face(&doc));
    assert_eq!(
        controls(&status),
        [("Bore diameter", "Diameter", Outcome::InTolerance), ("Bore position", "Position", Outcome::OutOfTolerance)]
    );
    assert_eq!(status.outcome, Some(Outcome::OutOfTolerance));
    close(status.controls[1].measured_mm, 1.0);
    close(status.controls[1].upper_mm, 0.2);

    // The datum faces carry no tolerance of their own.
    assert_eq!(doc.face_tolerance(face(&doc, Some(-Vec3::Y))).outcome, None);
}

#[test]
fn what_soliddraft_does_not_evaluate_never_passes() {
    let (mut doc, _) = bracket();
    let wall = named(&doc, None);
    let top = named(&doc, Some(Vec3::Z));
    let datums = [named(&doc, Some(-Vec3::Z)), named(&doc, Some(-Vec3::Y)), named(&doc, Some(-Vec3::X))];
    for (letter, feature) in ["A", "B", "C"].into_iter().zip(&datums) {
        put(&mut doc, &format!("Datum {letter}"), PmiKind::Datum { letter: letter.into(), feature: feature.clone() });
    }
    put(&mut doc, "Bore from B", basic(datums[1].clone(), wall.clone(), 18.0));
    put(&mut doc, "Bore from C", basic(datums[2].clone(), wall.clone(), 25.0));
    let flatness = PmiKind::Gdt {
        characteristic: GdtCharacteristic::Flatness,
        tolerance: 0.05,
        diameter: false,
        material: MaterialCondition::Regardless,
        datums: Vec::new(),
        features: vec![top.clone()],
    };
    put(&mut doc, "Top flatness", flatness);
    let status = doc.face_tolerance(face(&doc, Some(Vec3::Z)));
    assert_eq!(controls(&status), [("Top flatness", "Flatness", Outcome::NotDetermined)]);
    assert_eq!(
        status.controls[0].reason.as_deref(),
        Some("SolidDraft does not evaluate this geometric characteristic.")
    );

    let segment = |value: &str, letters: &[&str]| PositionSegment {
        value_mm: Decimal::parse(value).unwrap(),
        diameter_zone: true,
        material: MaterialCondition::Regardless,
        datums: letters.iter().map(|letter| DatumRef::new(letter)).collect(),
    };
    let composite = PositionControl {
        features: vec![wall.clone()],
        frame: PositionFrame::Composite { upper: segment("0.2", &["A", "B", "C"]), lower: segment("0.1", &["A"]) },
    };
    put(&mut doc, "Composite", PmiKind::PositionControl(composite));
    let single = PositionControl {
        features: vec![wall.clone()],
        frame: PositionFrame::Single { segment: segment("0.2", &["A", "B", "C"]), projected_zone: None },
    };
    put(&mut doc, "Single", PmiKind::PositionControl(single));
    let status = doc.face_tolerance(face(&doc, None));
    assert_eq!(
        controls(&status),
        [("Composite", "Position", Outcome::NotDetermined), ("Single", "Position", Outcome::InTolerance)]
    );
    assert_eq!(status.controls[0].reason.as_deref(), Some("SolidDraft does not evaluate composite position frames."));
    // One control that cannot be evaluated keeps the face from passing.
    assert_eq!(status.outcome, Some(Outcome::NotDetermined));
}

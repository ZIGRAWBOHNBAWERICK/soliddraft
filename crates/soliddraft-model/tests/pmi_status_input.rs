//! Checked geometry and stored design targets through model rebuilds.

use std::sync::Arc;

use soliddraft_kernel_api::pmi::{
    Anchor, At, DatumRef, Decimal, MaterialCondition, PmiItem, PmiKind, PositionControl, PositionFrame,
    PositionSegment, ProjectedZone, SizeKind, Tolerance,
};
use soliddraft_kernel_api::{SurfaceKind, Vec3};
use soliddraft_kernel_catallax::CatallaxKernel;
use soliddraft_model::sketch::{P2, Sketch, solve::solve};
use soliddraft_model::{
    Command, DatumPlane, Document, EndCondition, ExtrudeFeature, ExtrudeOp, FaceRef, FeatureId, FeatureKind,
    ProfileSource, SketchFeature, SketchPlane,
};

#[path = "../src/pmi/status.rs"]
mod status;
#[path = "../src/pmi/status_input.rs"]
mod status_input;

use status_input::{DimensionInput, InputProblem, PositionInput, StatusInput};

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

fn feature(doc: &Document, normal: Option<Vec3>) -> Vec<FaceRef> {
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
    doc.pmi_feature(&ids).unwrap()
}

fn put(doc: &mut Document, id: &str, kind: PmiKind<FaceRef>) {
    doc.execute(Command::PutPmiItem { item: Box::new(PmiItem { id: id.into(), kind }), replaces: None }).unwrap();
}

fn anchor(feature: Vec<FaceRef>) -> Anchor<FaceRef> {
    Anchor { feature, at: Default::default() }
}

#[test]
fn a_bore_edit_changes_the_checked_size_but_not_its_basic_target() {
    let (mut doc, hole) = bracket();
    let wall = feature(&doc, None);
    let measure = |doc: &Document| StatusInput::new(doc, doc.body().unwrap()).cylinder(SizeKind::Diameter, &wall, None);
    assert_eq!(measure(&doc), Err(InputProblem::MissingNominal));
    put(
        &mut doc,
        "Basic diameter",
        PmiKind::Size {
            size: SizeKind::Diameter,
            features: vec![wall.clone()],
            tolerance: Tolerance::Basic,
            through: true,
            thread: None,
            nominal: Some(8.0),
        },
    );
    assert_eq!(measure(&doc), Ok(DimensionInput { measured_mm: 8.0, nominal_mm: 8.0 }));
    doc.execute(Command::EditFeature { id: hole, kind: bore(5.0, 10.0) }).unwrap();
    assert_eq!(measure(&doc), Ok(DimensionInput { measured_mm: 10.0, nominal_mm: 8.0 }));
    doc.execute(Command::EditFeature { id: hole, kind: bore(50.0, 10.0) }).unwrap();
    assert_eq!(measure(&doc), Err(InputProblem::UnresolvedFace));
}

#[test]
fn a_slot_checks_only_the_selected_dimension_against_a_matching_basic_anchor() {
    let (mut doc, _) = bracket();
    let slot = add(
        &mut doc,
        sketch(|s| {
            s.slot(P2::new(0.0, -7.0), 20.0, 6.0).unwrap();
        }),
    );
    add(
        &mut doc,
        FeatureKind::Extrude(ExtrudeFeature {
            profile: ProfileSource::Sketch { feature: slot },
            operation: ExtrudeOp::Cut,
            end: EndCondition::ThroughAll,
            reverse: false,
            options: Default::default(),
        }),
    );
    let topology = doc.kernel().topology(doc.body().unwrap()).unwrap();
    let flat = |y: f64| {
        let face =
            topology.faces.iter().find(|f| f.surface == SurfaceKind::Plane && (f.centroid.y - y).abs() < 1e-6).unwrap();
        doc.pmi_feature(&[face.id]).unwrap()
    };
    let flats = [flat(-10.0), flat(-4.0)];
    let width = |doc: &Document| StatusInput::new(doc, doc.body().unwrap()).slot(&flats, true);
    assert_eq!(width(&doc), Err(InputProblem::MissingNominal));
    put(
        &mut doc,
        "Basic slot width",
        PmiKind::Location {
            from: anchor(flats[1].clone()),
            to: anchor(flats[0].clone()),
            tolerance: Tolerance::Basic,
            nominal: Some(5.9),
        },
    );
    assert_eq!(width(&doc), Ok(DimensionInput { measured_mm: 6.0, nominal_mm: 5.9 }));
    put(
        &mut doc,
        "Opposed width",
        PmiKind::Width { flats: flats.clone(), tolerance: Tolerance::Symmetric { value: 0.05 } },
    );
    let from = anchor(flats[0].clone());
    let to = anchor(flats[1].clone());
    put(
        &mut doc,
        "Distance across flats",
        PmiKind::Location {
            from: from.clone(),
            to: to.clone(),
            tolerance: Tolerance::Symmetric { value: 0.2 },
            nominal: Some(6.1),
        },
    );
    let status = StatusInput::new(&doc, doc.body().unwrap());
    assert_eq!(status.width(&flats), Ok(DimensionInput { measured_mm: 6.0, nominal_mm: 5.9 }));
    assert_eq!(status.width(&[flats[0].clone(), feature(&doc, Some(Vec3::Z))]), Err(InputProblem::UnsupportedWidth));
    // The nominal an item is written with is the one it is judged by.
    let stated = |name: &str, measured: &[f64]| status.stated(&doc.pmi().item(name).unwrap().kind, measured);
    assert_eq!(stated("Opposed width", &[6.0]), [5.9], "by the basic distance");
    assert_eq!(stated("Distance across flats", &[6.0]), [6.1], "its own comes first");
    let slot = PmiKind::Slot { flats: flats.clone(), ends: flats.clone(), tolerance: Tolerance::None };
    assert_eq!(status.stated(&slot, &[20.0, 6.0, 3.0]), [20.0, 5.9, 3.0], "what nothing states is measured");
    let ids = flats.each_ref().map(|flat| doc.resolve_face(&flat[0], doc.body().unwrap()).unwrap());
    let between = |[a, b]: [soliddraft_kernel_api::FaceId; 2]| PmiKind::Location {
        from: Anchor { feature: vec![a], at: At::Feature },
        to: Anchor { feature: vec![b], at: At::Feature },
        tolerance: Tolerance::Basic,
        nominal: None,
    };
    assert_eq!(status.stated_distance(&between(ids)), Some(5.9));
    assert_eq!(status.stated_distance(&between([ids[0], ids[0]])), None);
    let face_status = status::face_status(
        doc.pmi(),
        &flats[0][0],
        |item, request| {
            let input = match request {
                status::DimensionCheck::Width(flats) => status.width(flats),
                status::DimensionCheck::Location { from, to } => {
                    let PmiKind::Location { nominal, .. } = item.kind else { panic!("expected a location item") };
                    status.distance(from, to, nominal)
                }
                _ => panic!("unexpected dimension check"),
            }
            .unwrap();
            Ok(status::DimensionMeasurement { measured_mm: input.measured_mm, nominal_mm: Some(input.nominal_mm) })
        },
        |_, _| panic!("no position control"),
    );
    assert_eq!(face_status.verdict(), Some(status::Verdict::OutOfTolerance));
    let [width, distance] = face_status.contributors.as_slice() else { panic!("expected both controls") };
    assert_eq!(width.item_id, "Opposed width");
    assert!(matches!(width.status, status::Status::OutOfTolerance(_)));
    assert_eq!(distance.item_id, "Distance across flats");
    assert!(matches!(distance.status, status::Status::InTolerance(_)));
    assert_eq!(status.distance(&Anchor { at: At::Outer, ..from }, &to, None), Err(InputProblem::MissingNominal));
}

#[test]
fn unsupported_typed_position_controls_stay_visible_on_their_own_member() {
    let segment = PositionSegment {
        value_mm: Decimal::parse("0.2").unwrap(),
        diameter_zone: true,
        material: MaterialCondition::Regardless,
        datums: ["A", "B", "C"].map(DatumRef::new).to_vec(),
    };
    let composite = PositionFrame::Composite { upper: segment.clone(), lower: segment.clone() };
    let projected = PositionFrame::Single {
        segment,
        projected_zone: Some(ProjectedZone {
            height_mm: Decimal::parse("10").unwrap(),
            direction: [0.0, 0.0, 1.0],
            entry_faces: vec![3, 4],
        }),
    };
    let pmi = soliddraft_kernel_api::pmi::Pmi {
        items: [("Composite", composite), ("Projected", projected)]
            .into_iter()
            .map(|(id, frame)| PmiItem {
                id: id.into(),
                kind: PmiKind::PositionControl(PositionControl { features: vec![vec![1], vec![2]], frame }),
            })
            .collect(),
        part: Default::default(),
    };
    let checked = |face| status::face_status(&pmi, &face, |_, _| panic!("no size"), |_, _| panic!("unsupported frame"));
    let selected = checked(2);
    assert_eq!(selected.verdict(), Some(status::Verdict::Indeterminate));
    let details: Vec<_> = selected
        .contributors
        .iter()
        .map(|control| {
            let status::Status::Indeterminate(reason) = control.status else { panic!("expected a refusal") };
            (control.item_id, control.member, reason.message())
        })
        .collect();
    assert_eq!(
        details,
        [
            ("Composite", Some(1), "SolidDraft does not evaluate composite position frames."),
            ("Projected", Some(1), "SolidDraft does not evaluate projected position zones."),
        ]
    );
    assert_eq!(checked(3).verdict(), None);
}

#[test]
fn position_reads_basic_distances_in_datum_order_and_refuses_missing_inputs() {
    let (mut doc, hole) = bracket();
    let wall = feature(&doc, None);
    let datums = [feature(&doc, Some(-Vec3::Z)), feature(&doc, Some(-Vec3::Y)), feature(&doc, Some(-Vec3::X))];
    let position = |doc: &Document| StatusInput::new(doc, doc.body().unwrap()).position(&wall, ["A", "B", "C"]);
    assert_eq!(position(&doc), Err(InputProblem::UnresolvedDatum));
    for (letter, feature) in ["A", "B", "C"].into_iter().zip(&datums) {
        put(&mut doc, letter, PmiKind::Datum { letter: letter.into(), feature: feature.clone() });
    }
    let distance = |from: Vec<FaceRef>, to: Vec<FaceRef>, nominal| PmiKind::Location {
        from: anchor(from),
        to: anchor(to),
        tolerance: Tolerance::Basic,
        nominal: Some(nominal),
    };
    put(&mut doc, "B to hole", distance(datums[1].clone(), wall.clone(), 18.0));
    assert_eq!(position(&doc), Err(InputProblem::MissingNominal));
    put(&mut doc, "Hole to C", distance(wall.clone(), datums[2].clone(), 25.0));
    let checked = |doc: &Document, measured_distances_mm| {
        assert_eq!(position(doc), Ok(PositionInput { measured_distances_mm, basic_distances_mm: [18.0, 25.0] }));
    };
    checked(&doc, [18.0, 25.0]);
    doc.execute(Command::EditFeature { id: hole, kind: bore(6.0, 8.0) }).unwrap();
    checked(&doc, [18.0, 26.0]);
    put(&mut doc, "Conflicting target", distance(datums[2].clone(), wall.clone(), 26.0));
    assert_eq!(position(&doc), Err(InputProblem::AmbiguousNominal));
    let inputs = StatusInput::new(&doc, doc.body().unwrap());
    assert_eq!(inputs.position(&datums[0], ["A", "B", "C"]), Err(InputProblem::UnsupportedPosition));
}

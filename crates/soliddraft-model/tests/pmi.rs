//! A part's manufacturing information on the Catallax backend: items follow their faces
//! through edits, travel in STEP and back, survive save and reopen, and undo.

use std::sync::Arc;

use soliddraft_kernel_api::pmi::{
    Anchor, At, DatumRef, DatumTarget, Decimal, DimensioningStandard, GdtCharacteristic, HoleHead as PmiHead,
    HoleHeadKind, HoleHeadNominals, HoleThread, MaterialCondition, PartNotes, PmiItem, PmiKind, PositionControl,
    PositionFrame, PositionSegment, ProjectedZone, SizeKind, StepPmi, TargetArea, TargetKind, Tolerance,
};
use soliddraft_kernel_api::{
    FaceId, FaceRole, HoleDepth, HoleHead, HolePart, HoleTip, OpTag, StepOptions, SurfaceKind, Vec3,
};
use soliddraft_kernel_catallax::CatallaxKernel;
use soliddraft_model::pmi::{
    Located, PmiImport,
    inspection::{Applicability, InspectionKind, InspectionPlan, InspectionUnit},
};
use soliddraft_model::sketch::{P2, Sketch, SolveStatus, solve::solve};
use soliddraft_model::{
    Command, CommandError, DatumPlane, Document, EndCondition, ExtrudeFeature, ExtrudeOp, FaceRef, FeatureId,
    FeatureKind, HoleFeature, ImportStepFeature, ProfileSource, SketchFeature, SketchPlane,
};

fn doc() -> Document {
    Document::new("Part1", Arc::new(CatallaxKernel::new()))
}

fn add(doc: &mut Document, kind: FeatureKind) -> FeatureId {
    doc.execute(Command::AddFeature { kind, name: None, position: None, via_assistant: false })
        .unwrap()
        .created
        .unwrap()
}

fn sketch(build: impl FnOnce(&mut Sketch)) -> FeatureKind {
    let mut s = Sketch::new();
    build(&mut s);
    solve(&mut s, None, true);
    assert_eq!(s.status, SolveStatus::FullyDefined);
    FeatureKind::Sketch(SketchFeature { plane: SketchPlane::Datum { datum: DatumPlane::Top, offset: 0.0 }, sketch: s })
}

fn extrude(sketch: FeatureId, operation: ExtrudeOp, end: EndCondition) -> FeatureKind {
    // Every sketch is on the plate's underside, so bosses and cuts both run upwards.
    FeatureKind::Extrude(ExtrudeFeature {
        profile: ProfileSource::Sketch { feature: sketch },
        operation,
        end,
        reverse: false,
        options: Default::default(),
    })
}

fn bore_sketch(diameter: f64) -> FeatureKind {
    sketch(|s| {
        s.circle_at(P2::new(0.0, 0.0), diameter).unwrap();
    })
}

/// A 40 x 30 x 10 block centred on the z axis with a bore of `diameter` through its
/// middle. Returns the bore's sketch.
fn bored_block(doc: &mut Document, diameter: f64) -> FeatureId {
    let plate = add(
        doc,
        sketch(|s| {
            s.rectangle(P2::new(0.0, 0.0), 40.0, 30.0).unwrap();
        }),
    );
    add(doc, extrude(plate, ExtrudeOp::Boss, EndCondition::Blind { depth: 10.0 }));
    let bore = add(doc, bore_sketch(diameter));
    add(doc, extrude(bore, ExtrudeOp::Cut, EndCondition::ThroughAll));
    bore
}

fn faces(doc: &Document, wanted: impl Fn(&soliddraft_kernel_api::FaceInfo) -> bool) -> Vec<FaceId> {
    let topology = doc.kernel().topology(doc.body().unwrap()).unwrap();
    topology.faces.iter().filter(|face| wanted(face)).map(|face| face.id).collect()
}

fn facing(doc: &Document, normal: Vec3) -> Vec<FaceRef> {
    let found = faces(doc, |face| face.normal.is_some_and(|n| n.dot(normal) > 1.0 - 1e-9));
    assert_eq!(found.len(), 1, "one face facing {normal:?}");
    doc.pmi_feature(&found).unwrap()
}

fn cylinders(doc: &Document) -> Vec<FaceRef> {
    let found = faces(doc, |face| face.surface == SurfaceKind::Cylinder);
    assert!(!found.is_empty(), "the bore's faces");
    doc.pmi_feature(&found).unwrap()
}

fn datums(letters: &[&str]) -> Vec<DatumRef> {
    letters.iter().map(|letter| DatumRef::new(letter)).collect()
}

fn put(doc: &mut Document, id: &str, kind: PmiKind<FaceRef>) {
    doc.execute(Command::PutPmiItem { item: Box::new(PmiItem { id: id.to_owned(), kind }), replaces: None }).unwrap();
}

/// Datums on the underside and one side, the bore's diameter with a fit, its position
/// and its finish, the plate's thickness, and the notes of the part.
/// The surface and centroid of every face an item is on, in micrometres.
fn place(doc: &Document, id: &str) -> Vec<(SurfaceKind, [i64; 3])> {
    let row = doc.pmi_rows().into_iter().find(|row| row.item.id == id).unwrap_or_else(|| panic!("no item {id}"));
    let topology = doc.kernel().topology(doc.body().unwrap()).unwrap();
    let mut places = Vec::new();
    let on_body = row.on_body.unwrap_or_else(|| panic!("{id} is not on the body: {:?}", row.problem));
    let _ = on_body.try_map(|face| {
        let info = topology.faces.iter().find(|f| f.id == *face).unwrap();
        let c = info.centroid;
        places.push((info.surface, [c.x, c.y, c.z].map(|v| (v * 1e6).round() as i64)));
        Ok::<_, ()>(())
    });
    places.sort_by_key(|place| place.1);
    places
}

/// Exports the part with its information and opens the file in a new part: the body,
/// then the items on the faces the file names, and the file's notes.
fn through_step(doc: &Document) -> (Document, StepPmi, PmiImport) {
    let out = doc.export(soliddraft_exchange::Format::Step).unwrap();
    let exported = out.pmi.as_ref().expect("the file carries the part's information");
    assert_eq!(exported.left_out, Vec::new());
    let mut other = self::doc();
    let import = add(&mut other, FeatureKind::ImportStep(ImportStepFeature::new("part.step", out.bytes.clone())));
    let read = other.kernel().read_step_pmi(&out.bytes).unwrap();
    let (items, report) = other.pmi_from_step(&[import], &read);
    for item in items {
        other.execute(Command::PutPmiItem { item: Box::new(item), replaces: None }).unwrap();
    }
    other.execute(Command::SetPartNotes { notes: read.pmi.part.clone() }).unwrap();
    (other, read, report)
}

fn annotate(doc: &mut Document) {
    let bottom = facing(doc, Vec3::new(0.0, 0.0, -1.0));
    let top = facing(doc, Vec3::Z);
    let side = facing(doc, Vec3::new(-1.0, 0.0, 0.0));
    let bore = cylinders(doc);
    put(doc, "Datum A", PmiKind::Datum { letter: "A".into(), feature: bottom.clone() });
    put(doc, "Datum B", PmiKind::Datum { letter: "B".into(), feature: side });
    put(
        doc,
        "Bore diameter",
        PmiKind::Size {
            size: SizeKind::Diameter,
            features: vec![bore.clone()],
            tolerance: Tolerance::parse("H7").unwrap(),
            through: true,
            thread: None,
            nominal: None,
        },
    );
    put(
        doc,
        "Bore position",
        PmiKind::Gdt {
            characteristic: GdtCharacteristic::Position,
            tolerance: 0.05,
            diameter: true,
            material: MaterialCondition::Regardless,
            datums: datums(&["A", "B"]),
            features: vec![bore.clone()],
        },
    );
    put(
        doc,
        "Bore finish",
        PmiKind::SurfaceFinish {
            text: "Ra 1.6".into(),
            process: Default::default(),
            method: String::new(),
            lay: None,
            allowance: String::new(),
            all_around: false,
            feature: bore,
        },
    );
    put(
        doc,
        "Thickness",
        PmiKind::Location {
            from: Anchor { feature: bottom, at: At::Feature },
            to: Anchor { feature: top, at: At::Feature },
            tolerance: Tolerance::Symmetric { value: 0.1 },
            nominal: None,
        },
    );
    doc.execute(Command::SetPartNotes {
        notes: PartNotes {
            standard: None,
            general_tolerance: Some("ISO 2768-m".into()),
            material: Some("6061-T6".into()),
            notes: vec!["Break sharp edges".into()],
        },
    })
    .unwrap();
}

fn callouts(doc: &Document) -> Vec<(String, String, Option<String>)> {
    doc.pmi_rows().into_iter().map(|row| (row.item.id.clone(), row.callout(), row.problem)).collect()
}

fn expected(bore: &str) -> Vec<(String, String, Option<String>)> {
    [
        ("Datum A", "Datum A".to_owned()),
        ("Datum B", "Datum B".to_owned()),
        ("Bore diameter", format!("\u{d8}{bore} H7 THRU")),
        ("Bore position", "Position \u{d8}0.05 A|B".to_owned()),
        ("Bore finish", "Ra 1.6".to_owned()),
        ("Thickness", "10 \u{b1}0.1".to_owned()),
    ]
    .into_iter()
    .map(|(id, callout)| (id.to_owned(), callout, None))
    .collect()
}

#[test]
fn dimensions_read_the_size_the_part_has() {
    let mut d = doc();
    bored_block(&mut d, 8.0);
    annotate(&mut d);
    assert_eq!(callouts(&d), expected("8"));

    // The bore is located from the datum its axis runs along: 20 mm from the side.
    // Its axis crosses the underside, so no distance is measured from that.
    let rows = d.pmi_rows();
    let position = rows.iter().find(|row| row.item.id == "Bore position").unwrap();
    assert_eq!(position.located, [Located { datum: "B".into(), feature: 0, value: 20.0, measured: None }]);
    assert!(rows.iter().filter(|row| row.item.id != "Bore position").all(|row| row.located.is_empty()));
}

#[test]
fn an_edited_bore_keeps_its_fit_and_its_position_tolerance() {
    let mut d = doc();
    let bore = bored_block(&mut d, 8.0);
    annotate(&mut d);
    d.execute(Command::EditFeature { id: bore, kind: bore_sketch(10.0) }).unwrap();
    assert_eq!(callouts(&d), expected("10"));
    d.undo().unwrap();
    assert_eq!(callouts(&d), expected("8"));
}

#[test]
fn step_carries_the_items_to_another_part_and_back_onto_the_same_faces() {
    let mut d = doc();
    bored_block(&mut d, 8.0);
    annotate(&mut d);
    let on_body = d.pmi_on_body();
    assert_eq!(on_body.left_out, Vec::new());
    // The six items, and the distance that locates the bore from datum B.
    assert_eq!((on_body.items, on_body.pmi.items.len()), (6, 7));
    assert_eq!(on_body.pmi.items[6].id, "Bore position/1 from B");
    let step =
        d.kernel().export_step_with_pmi(d.body().unwrap(), &StepOptions::default(), &on_body.for_step()).unwrap();

    // Another part opens the file: the body, then what the file says about it.
    let mut other = doc();
    let import =
        add(&mut other, FeatureKind::ImportStep(ImportStepFeature::new("block.step", step.text.clone().into_bytes())));
    let read = other.kernel().read_step_pmi(step.text.as_bytes()).unwrap();
    assert_eq!(read.skipped, Vec::new());
    let (items, report) = other.pmi_from_step(&[import], &read);
    assert_eq!(report.left_out, Vec::new());
    // The locating distance is in the file and is not an item: the part measures its own.
    assert!(read.pmi.item("Bore position/1 from B").is_some());
    assert_eq!(report.added, ["Datum A", "Datum B", "Bore diameter", "Bore position", "Bore finish", "Thickness"]);
    for item in items {
        other.execute(Command::PutPmiItem { item: Box::new(item), replaces: None }).unwrap();
    }
    other.execute(Command::SetPartNotes { notes: read.pmi.part.clone() }).unwrap();
    assert_eq!(callouts(&other), expected("8"));
    assert_eq!(other.pmi().part, d.pmi().part);

    // Each item sits on the face of the same shape and place as in the first part.
    let place = |doc: &Document, id: &str| -> Vec<(SurfaceKind, [i64; 3])> {
        let row = doc.pmi_rows().into_iter().find(|row| row.item.id == id).unwrap();
        let topology = doc.kernel().topology(doc.body().unwrap()).unwrap();
        let mut places: Vec<_> = row
            .on_body
            .unwrap()
            .features()
            .into_iter()
            .flatten()
            .map(|face| {
                let info = topology.faces.iter().find(|f| f.id == *face).unwrap();
                let c = info.centroid;
                (info.surface, [c.x, c.y, c.z].map(|v| (v * 1e6).round() as i64))
            })
            .collect();
        places.sort_by_key(|place| place.1);
        places
    };
    for id in ["Datum A", "Datum B", "Bore diameter", "Bore position", "Bore finish", "Thickness"] {
        assert_eq!(place(&other, id), place(&d, id), "{id}");
    }

    // Saved and reopened, the imported part still has every item on its face.
    let reopened = Document::from_bytes(&other.to_bytes().unwrap(), Arc::new(CatallaxKernel::new())).unwrap();
    assert_eq!(reopened.pmi(), other.pmi());
    assert_eq!(callouts(&reopened), expected("8"));

    // And it writes the same information again.
    let again = reopened.pmi_on_body();
    assert_eq!(again.left_out, Vec::new());
    let second = reopened
        .kernel()
        .export_step_with_pmi(reopened.body().unwrap(), &StepOptions::default(), &again.for_step())
        .unwrap();
    let reread = reopened.kernel().read_step_pmi(second.text.as_bytes()).unwrap();
    assert_eq!(reread.pmi.items.len(), read.pmi.items.len());
    assert_eq!(reread.pmi.part, read.pmi.part);

    // A typed reader may return a damaged target even when its declaration is valid.
    // The dependent frame cannot fall back to using the datum as a whole face.
    let mut damaged = read.clone();
    damaged.pmi.items.insert(
        0,
        PmiItem {
            id: "A1".into(),
            kind: PmiKind::DatumTarget(DatumTarget {
                datum: "A".into(),
                number: 1,
                face: "missing-face".into(),
                point_mm: [10.0, 0.0, 0.0],
                kind: TargetKind::Point,
            }),
        },
    );
    let mut clean = doc();
    let import = add(&mut clean, FeatureKind::ImportStep(ImportStepFeature::new("block.step", step.text.into_bytes())));
    let (surviving, report) = clean.pmi_from_step(&[import], &damaged);
    assert!(surviving.iter().any(|item| item.id == "Bore diameter"));
    assert!(surviving.iter().all(|item| item.id != "A1" && item.id != "Bore position"));
    assert!(report.left_out.iter().any(|(id, problem)| id == "A1" && problem.contains("was not imported")));
    assert!(report.left_out.iter().any(|(id, problem)| id == "Bore position" && problem.contains("Datum A")));
}

#[test]
fn a_saved_part_reopens_with_its_items() {
    let mut d = doc();
    bored_block(&mut d, 8.0);
    annotate(&mut d);
    let before = d.semantic_hash();
    let shape = d.geometry_hash();
    let back = Document::from_bytes(&d.to_bytes().unwrap(), Arc::new(CatallaxKernel::new())).unwrap();
    assert_eq!(back.pmi(), d.pmi());
    assert_eq!(back.semantic_hash(), before);
    assert_eq!(callouts(&back), expected("8"));

    // Manufacturing information is part of the revision and not of the shape.
    let mut plain = doc();
    bored_block(&mut plain, 8.0);
    assert_ne!(plain.semantic_hash(), before);
    assert_eq!(plain.geometry_hash(), shape);
}

#[test]
fn an_item_whose_face_is_gone_stays_with_its_problem() {
    let mut d = doc();
    let bore = bored_block(&mut d, 8.0);
    annotate(&mut d);
    let cut = d.features().iter().find(|f| f.id.0 == bore.0 + 1).unwrap().id;
    d.execute(Command::SetSuppressed { id: cut, suppressed: true }).unwrap();
    let rows = d.pmi_rows();
    for id in ["Bore diameter", "Bore position", "Bore finish"] {
        let row = rows.iter().find(|row| row.item.id == id).unwrap();
        assert!(row.problem.is_some(), "{id} has lost its face");
    }
    assert!(rows.iter().find(|row| row.item.id == "Thickness").unwrap().applies());
    let on_body = d.pmi_on_body();
    let left: Vec<&str> = on_body.left_out.iter().map(|(id, _)| id.as_str()).collect();
    assert_eq!(left, ["Bore diameter", "Bore position", "Bore finish"]);
    assert_eq!(on_body.pmi.items.len(), 3);

    // The face comes back and so do the items.
    d.execute(Command::SetSuppressed { id: cut, suppressed: false }).unwrap();
    assert_eq!(callouts(&d), expected("8"));
}

#[test]
fn commands_refuse_what_does_not_fit_and_undo_what_they_did() {
    let mut d = doc();
    bored_block(&mut d, 8.0);
    annotate(&mut d);
    let bore = cylinders(&d);
    let invalid = |result: Result<_, CommandError>| match result {
        Err(CommandError::Invalid(message)) => message,
        other => panic!("refused as invalid, got {:?}", other.map(|_: soliddraft_model::Executed| ())),
    };

    // A datum letter taken, a datum nobody defined, a name taken.
    let again = PmiItem { id: "Datum A2".into(), kind: PmiKind::Datum { letter: "A".into(), feature: bore.clone() } };
    assert_eq!(
        invalid(d.execute(Command::PutPmiItem { item: Box::new(again), replaces: None })),
        "Datum A is already defined."
    );
    let orphan = PmiItem {
        id: "Runout".into(),
        kind: PmiKind::Gdt {
            characteristic: GdtCharacteristic::TotalRunout,
            tolerance: 0.1,
            diameter: false,
            material: MaterialCondition::Regardless,
            datums: datums(&["D"]),
            features: vec![bore.clone()],
        },
    };
    assert_eq!(
        invalid(d.execute(Command::PutPmiItem { item: Box::new(orphan), replaces: None })),
        "Datum D is not defined."
    );
    // A datum in use stays.
    assert!(
        invalid(d.execute(Command::RemovePmiItem { id: "Datum A".into() }))
            .starts_with("Datum A is used by Bore position")
    );

    // A renamed datum takes its tolerance along, and undo puts both back.
    let renamed = PmiItem {
        id: "Datum A".into(),
        kind: PmiKind::Datum { letter: "D".into(), feature: facing(&d, Vec3::new(0.0, 0.0, -1.0)) },
    };
    d.execute(Command::PutPmiItem { item: Box::new(renamed), replaces: Some("Datum A".into()) }).unwrap();
    let position = d.pmi().item("Bore position").unwrap().callout(&[]);
    assert_eq!(position, "Position \u{d8}0.05 D|B");
    d.undo().unwrap();
    assert_eq!(callouts(&d), expected("8"));

    d.execute(Command::RemovePmiItem { id: "Bore finish".into() }).unwrap();
    assert!(d.pmi().item("Bore finish").is_none());
    d.undo().unwrap();
    assert_eq!(callouts(&d), expected("8"));
}

#[test]
fn position_edit_preserves_the_ordered_datum_frame_on_rejection() {
    let mut d = doc();
    bored_block(&mut d, 8.0);
    annotate(&mut d);
    let side = facing(&d, Vec3::new(0.0, -1.0, 0.0));
    put(&mut d, "Datum C", PmiKind::Datum { letter: "C".into(), feature: side });
    let bore = cylinders(&d);
    let edit = |letters: &[&str]| Command::PutPmiItem {
        item: Box::new(PmiItem {
            id: "Bore position".into(),
            kind: PmiKind::Gdt {
                characteristic: GdtCharacteristic::Position,
                tolerance: 0.05,
                diameter: true,
                material: MaterialCondition::Regardless,
                datums: datums(letters),
                features: vec![bore.clone()],
            },
        }),
        replaces: Some("Bore position".into()),
    };
    d.execute(edit(&["A", "B", "C"])).unwrap();
    let valid = d.pmi().item("Bore position").unwrap().clone();
    assert_eq!(valid.callout(&[]), "Position \u{d8}0.05 A|B|C");

    for (letters, diagnostic) in
        [(["A", "B", "A"], "A datum is referred to twice"), (["A", "B", "D"], "Datum D is not defined")]
    {
        let Err(CommandError::Invalid(message)) = d.execute(edit(&letters)) else {
            panic!("position edit with {letters:?} should be invalid");
        };
        assert!(message.contains(diagnostic), "{message}");
        assert_eq!(d.pmi().item("Bore position"), Some(&valid));
    }
}

#[test]
fn targets_and_position_frames_reopen_and_reject_invalid_edits() {
    let mut d = doc();
    let bore_sketch_id = bored_block(&mut d, 8.0);
    annotate(&mut d);
    let p = |s| Decimal::parse(s).unwrap();
    let underside = facing(&d, Vec3::new(0.0, 0.0, -1.0)).pop().unwrap();
    let top = facing(&d, Vec3::Z).pop().unwrap();
    let side = facing(&d, Vec3::new(0.0, -1.0, 0.0));
    put(&mut d, "Datum C", PmiKind::Datum { letter: "C".into(), feature: side });

    let target = |number, kind| {
        PmiKind::DatumTarget(DatumTarget {
            datum: "A".into(),
            number,
            face: underside.clone(),
            point_mm: [10.0, 0.0, 0.0],
            kind,
        })
    };
    for (number, kind) in [
        (1, TargetKind::Point),
        (2, TargetKind::Line { length_mm: p("4"), direction: [1.0, 0.0, 0.0] }),
        (3, TargetKind::Area { area: TargetArea::Circular { diameter_mm: p("2") } }),
        (
            4,
            TargetKind::Area {
                area: TargetArea::Rectangular { length_mm: p("4"), width_mm: p("2"), direction: [1.0, 0.0, 0.0] },
            },
        ),
    ] {
        put(&mut d, &format!("A{number}"), target(number, kind));
    }

    let segment = |value, material, letters: &[&str]| PositionSegment {
        value_mm: p(value),
        diameter_zone: true,
        material,
        datums: datums(letters),
    };
    let upper = segment("0.08", MaterialCondition::Maximum, &["A", "B", "C"]);
    let lower = segment("0.02", MaterialCondition::Least, &["A", "B"]);
    let bore = cylinders(&d);
    let control = |frame| PmiKind::PositionControl(PositionControl { features: vec![bore.clone()], frame });
    put(&mut d, "Composite", control(PositionFrame::Composite { upper: upper.clone(), lower: lower.clone() }));
    let projection = |height, direction, entry_faces| {
        control(PositionFrame::Single {
            segment: upper.clone(),
            projected_zone: Some(ProjectedZone { height_mm: p(height), direction, entry_faces }),
        })
    };
    put(&mut d, "Projected", projection("5", [0.0, 0.0, 2.0], vec![top.clone()]));

    let saved = d.to_bytes().unwrap();
    let mut back = Document::from_bytes(&saved, Arc::new(CatallaxKernel::new())).unwrap();
    assert_eq!(back.pmi(), d.pmi());
    let rows = back.pmi_rows();
    for (id, text) in [
        ("A1", "TARGET A1"),
        ("A2", "TARGET A2 LINE 4"),
        ("A3", "TARGET A3 Ø2"),
        ("A4", "TARGET A4 4×2"),
        ("Composite", "Position Ø0.08 (M)|A|B|C\nØ0.02 (L)|A|B"),
        ("Projected", "Position Ø0.08 (M)|A|B|C Ⓟ5"),
    ] {
        let row = rows.iter().find(|row| row.item.id == id).unwrap();
        assert!(row.applies(), "{id}: {:?}", row.problem);
        assert_eq!(row.callout(), text);
    }
    let reject = |doc: &mut Document, id: &str, kind, message: &str| {
        let before = doc.pmi().clone();
        let Err(CommandError::Invalid(error)) = doc.execute(Command::PutPmiItem {
            item: Box::new(PmiItem { id: id.into(), kind }),
            replaces: before.item(id).map(|item| item.id.clone()),
        }) else {
            panic!("{id} should be invalid: {message}");
        };
        assert!(error.contains(message), "{id}: {error}");
        assert_eq!(doc.pmi(), &before);
    };
    for (kind, message) in [
        (target(0, TargetKind::Point), "positive"),
        (target(2, TargetKind::Point), "already defined"),
        (target(1, TargetKind::Line { length_mm: p("1"), direction: [0.0, 0.0, 1.0] }), "tangent"),
        (target(1, TargetKind::Area { area: TargetArea::Circular { diameter_mm: p("13") } }), "trim"),
        (
            PmiKind::DatumTarget(DatumTarget {
                datum: "A".into(),
                number: 1,
                face: top.clone(),
                point_mm: [10.0, 0.0, 10.0],
                kind: TargetKind::Point,
            }),
            "must belong",
        ),
        (
            PmiKind::DatumTarget(DatumTarget {
                datum: "A".into(),
                number: 1,
                face: underside.clone(),
                point_mm: [0.0, 0.0, 0.0],
                kind: TargetKind::Point,
            }),
            "off",
        ),
    ] {
        reject(&mut back, "A1", kind, message);
    }
    for (kind, message) in [
        (projection("0", [0.0, 0.0, 1.0], vec![top.clone()]), "height must be positive"),
        (projection("5", [0.0; 3], vec![top.clone()]), "nonzero"),
        (projection("5", [0.0, 0.0, -1.0], vec![top.clone()]), "outward"),
        (projection("5", [1.0, 0.0, 1.0], vec![top.clone()]), "outward"),
        (projection("5", [0.0, 0.0, 1.0], vec![]), "entry face per"),
    ] {
        reject(&mut back, "Projected", kind, message);
    }
    for (lower, message) in [
        (segment("0.02", MaterialCondition::Least, &["B", "A"]), "ordered prefix"),
        (segment("0.12", MaterialCondition::Least, &["A", "B"]), "cannot exceed"),
        (PositionSegment { diameter_zone: false, ..lower.clone() }, "cylindrical"),
        (
            PositionSegment {
                datums: vec![DatumRef { letter: "A".into(), material: MaterialCondition::Maximum }],
                ..lower.clone()
            },
            "material boundary modifier",
        ),
    ] {
        reject(&mut back, "Composite", control(PositionFrame::Composite { upper: upper.clone(), lower }), message);
    }

    let rename =
        PmiItem { id: "Datum A".into(), kind: PmiKind::Datum { letter: "D".into(), feature: vec![underside] } };
    back.execute(Command::PutPmiItem { item: Box::new(rename), replaces: Some("Datum A".into()) }).unwrap();
    for id in ["A1", "A2", "A3", "A4", "Composite", "Projected"] {
        assert!(back.pmi().item(id).unwrap().references_datum("D"), "{id}");
    }
    assert!(back.execute(Command::RemovePmiItem { id: "Datum A".into() }).is_err());
    back.undo().unwrap();
    assert_eq!(back.pmi(), d.pmi());

    // A file states a composite frame under ASME Y14.5-2018, and the part names its
    // standard itself: none is chosen for it.
    let refused = back.export(soliddraft_exchange::Format::Step).unwrap_err();
    assert!(refused.starts_with("Composite: a composite position frame goes into a STEP file under ASME Y14.5-2018"));
    let mut notes = back.pmi().part.clone();
    notes.standard = Some(DimensioningStandard::AsmeY14_5_2018);
    back.execute(Command::SetPartNotes { notes }).unwrap();

    // The targets, both segments of the composite and the projected zone travel in the
    // file and come back onto the same faces with the same values.
    let (other, read, report) = through_step(&back);
    assert_eq!((read.skipped.clone(), report.left_out.clone()), (Vec::new(), Vec::new()));
    assert_eq!(other.pmi().part.standard, Some(DimensioningStandard::AsmeY14_5_2018));
    let (ours, theirs) = (back.pmi_rows(), other.pmi_rows());
    for id in ["A1", "A2", "A3", "A4", "Composite", "Projected"] {
        let ours = ours.iter().find(|row| row.item.id == id).unwrap();
        let theirs = theirs.iter().find(|row| row.item.id == id).unwrap_or_else(|| panic!("{id} came back"));
        assert!(theirs.applies(), "{id}: {:?}", theirs.problem);
        assert_eq!(theirs.callout(), ours.callout(), "{id}");
        assert_eq!(place(&other, id), place(&back, id), "{id}");
    }
    let kind = |id: &str| &other.pmi().item(id).unwrap().kind;
    let PmiKind::PositionControl(PositionControl { frame: PositionFrame::Composite { upper: up, lower: low }, .. }) =
        kind("Composite")
    else {
        panic!("a composite frame");
    };
    assert_eq!((up, low), (&upper, &lower), "each segment keeps its own value, modifier and datums, in order");
    let PmiKind::PositionControl(PositionControl {
        frame: PositionFrame::Single { projected_zone: Some(zone), .. },
        ..
    }) = kind("Projected")
    else {
        panic!("a projected zone");
    };
    assert_eq!((zone.height_mm.as_str(), zone.entry_faces.len()), ("5", 1));
    assert!(zone.direction[0] == 0.0 && zone.direction[1] == 0.0 && zone.direction[2] > 0.0, "{:?}", zone.direction);
    for (id, number) in [("A1", 1), ("A2", 2), ("A3", 3), ("A4", 4)] {
        let PmiKind::DatumTarget(target) = kind(id) else { panic!("{id} is a target") };
        assert_eq!((target.datum.as_str(), target.number, target.point_mm), ("A", number, [10.0, 0.0, 0.0]));
    }

    back.execute(Command::EditFeature { id: bore_sketch_id, kind: bore_sketch(22.0) }).unwrap();
    let rows = back.pmi_rows();
    let problem = |id| rows.iter().find(|row| row.item.id == id).unwrap().problem.as_deref();
    assert!(problem("A1").is_some());
    assert!(problem("Composite").is_some_and(|problem| problem.contains("Datum A")));
    assert!(problem("Bore finish").is_none());
}

#[test]
fn hole_roles_checked_nominals_and_independent_depths_survive_native_reopen() {
    let mut d = doc();
    let plate = add(
        &mut d,
        sketch(|s| {
            s.rectangle(P2::new(0.0, 0.0), 60.0, 30.0).unwrap();
        }),
    );
    add(&mut d, extrude(plate, ExtrudeOp::Boss, EndCondition::Blind { depth: 10.0 }));
    let cases = [
        ("Counterbore", -21.0, Some(HoleHead::Counterbore { diameter: 10.0, depth: 3.0 }), true),
        ("Countersink", -7.0, Some(HoleHead::Countersink { diameter: 8.0, angle_deg: 90.0 }), true),
        ("Blind", 7.0, None, false),
        ("Blind thread", 21.0, None, false),
    ];
    let mut hole_ids = Vec::new();
    for (id, x, head, through) in cases {
        let entry = faces(&d, |face| face.normal == Some(Vec3::Z) && (face.centroid.z - 10.0).abs() < 1e-7);
        let [entry] = entry.as_slice() else { panic!("expected one plate top face") };
        let face = d.face_ref(*entry).unwrap();
        let feature = add(
            &mut d,
            FeatureKind::Hole(HoleFeature {
                face,
                points: vec![P2::new(x, 0.0)],
                diameter: 4.0,
                depth: if through { HoleDepth::Through } else { HoleDepth::Blind { depth: 7.0 } },
                tip: HoleTip::Flat,
                head,
                thread: None,
                sketch: None,
                wizard: None,
                stages: Vec::new(),
            }),
        );
        assert!(d.status(feature).unwrap().is_ok(), "{id}: {:?}", d.status(feature));
        hole_ids.push(feature);
    }
    for ((id, _, head, through), feature) in cases.into_iter().zip(hole_ids.iter().copied()) {
        let tag = OpTag::new(format!("{feature}.hole"));
        let wall = |part| {
            d.pmi_feature(&faces(&d, |face| {
                face.origins.iter().any(|origin| {
                    origin.tag == tag && matches!(origin.role, FaceRole::Hole { part: role, .. } if role == part)
                })
            }))
            .unwrap()
        };
        let head = head.map(|head| match head {
            HoleHead::Counterbore { .. } => {
                PmiHead { kind: HoleHeadKind::Counterbore, faces: wall(HolePart::CounterboreWall) }
            }
            HoleHead::Countersink { .. } => {
                PmiHead { kind: HoleHeadKind::Countersink, faces: wall(HolePart::Countersink) }
            }
        });
        let kind = PmiKind::Hole {
            pilot: wall(HolePart::Wall),
            head,
            tolerance: Tolerance::None,
            through,
            drill_depth: (id == "Blind thread").then(|| Decimal::parse("7").unwrap()),
            thread: (id == "Blind thread")
                .then(|| HoleThread { designation: "M5x0.8-6H".into(), depth: Decimal::parse("5.12345") }),
        };
        put(&mut d, id, kind);
        assert!(d.status(feature).unwrap().is_ok());
    }
    let exact = |actual: f64, expected: f64| assert!((actual - expected).abs() < 1e-7, "{actual} != {expected}");
    let check = |d: &Document| {
        let rows = d.pmi_rows();
        assert_eq!(rows.len(), 4);
        for (row, (id, _, head, through)) in rows.iter().zip(cases) {
            assert_eq!(row.item.id, id);
            assert_eq!(row.problem, None, "{id}: {row:?}");
            let faces = row.on_body.as_ref().unwrap().features();
            assert_eq!(faces.len(), 1 + usize::from(head.is_some()));
            assert!(faces.iter().all(|faces| !faces.is_empty()));
            let values = row.hole.unwrap();
            exact(values.pilot_diameter_mm, 4.0);
            assert_eq!(values.drill_depth_mm.is_none(), through);
            match (head, values.head) {
                (
                    Some(HoleHead::Counterbore { diameter, depth }),
                    Some(HoleHeadNominals::Counterbore { diameter_mm, depth_mm }),
                ) => {
                    exact(diameter_mm, diameter);
                    exact(depth_mm, depth);
                }
                (
                    Some(HoleHead::Countersink { diameter, angle_deg }),
                    Some(HoleHeadNominals::Countersink { diameter_mm, included_angle_deg }),
                ) => {
                    exact(diameter_mm, diameter);
                    exact(included_angle_deg, angle_deg);
                }
                (None, None) => exact(values.drill_depth_mm.unwrap(), 7.0),
                other => panic!("{id}: {other:?}"),
            }
            assert!(matches!(row.item.kind, PmiKind::Hole { tolerance: Tolerance::None, .. }));
        }
        assert_eq!(rows[3].callout(), "Ø4 DRILL DEEP 7\nM5x0.8-6H THREAD DEEP 5.12345");
        let plan = InspectionPlan::from_document(d, Some("B"));
        let expected = [
            ("Counterbore", InspectionKind::CounterboreDepth, "counterbore_depth", InspectionUnit::Millimetre, 3.0, 1),
            ("Countersink", InspectionKind::CountersinkAngle, "countersink_angle", InspectionUnit::Degree, 90.0, 1),
            ("Blind", InspectionKind::DrillDepth, "drill_depth", InspectionUnit::Millimetre, 7.0, 0),
            ("Blind thread", InspectionKind::ThreadDepth, "thread_depth", InspectionUnit::Millimetre, 5.12345, 0),
        ];
        for (id, kind, key, unit, value, face) in expected {
            let group = plan.groups.iter().find(|group| group.item_id.as_deref() == Some(id)).unwrap();
            let row = group.rows.iter().find(|row| row.kind == kind).unwrap();
            assert_eq!(row.id, format!("pmi/{id}/1/{key}"));
            assert_eq!(row.applicability(group), Applicability::Inspect);
            assert_eq!(row.unit, Some(unit));
            exact(row.nominal.unwrap(), value);
            assert_eq!((row.lower_limit, row.upper_limit), (None, None));
            assert_eq!(row.faces(group), &[d.pmi().item(id).unwrap().features()[face].to_vec()]);
        }
    };
    check(&d);
    let reopened = Document::from_bytes(&d.to_bytes().unwrap(), Arc::new(CatallaxKernel::new())).unwrap();
    assert_eq!(reopened.pmi(), d.pmi());
    check(&reopened);

    let on_body = reopened.pmi_on_body();
    assert_eq!((on_body.left_out.len(), on_body.holes.len()), (0, 4));
    // A file holds each hole as one item: its pilot, its head on the head's own faces
    // and its depths. It states the depths, and a part that reads them keeps them as
    // stated: a value from a file is the file's, not a measurement.
    let out = reopened.export(soliddraft_exchange::Format::Step).unwrap();
    assert_eq!(out.pmi.as_ref().unwrap().left_out, Vec::new());
    let read = reopened.kernel().read_step_pmi(&out.bytes).unwrap();
    assert_eq!(read.skipped, Vec::new());
    let stated = |id: &str| read.pmi.item(id).unwrap_or_else(|| panic!("{id} is in the file")).kind.clone();
    assert!(matches!(
        stated("Counterbore"),
        PmiKind::Hole {
            head: Some(PmiHead { kind: HoleHeadKind::Counterbore, .. }),
            through: true,
            drill_depth: None,
            ..
        }
    ));
    assert!(matches!(
        stated("Countersink"),
        PmiKind::Hole {
            head: Some(PmiHead { kind: HoleHeadKind::Countersink, .. }),
            through: true,
            drill_depth: None,
            ..
        }
    ));
    let PmiKind::Hole { head: None, through: false, drill_depth: Some(depth), thread: None, .. } = stated("Blind")
    else {
        panic!("a blind hole");
    };
    assert_eq!(depth.as_str(), "7");
    let PmiKind::Hole { through: false, drill_depth: Some(drill), thread: Some(thread), .. } = stated("Blind thread")
    else {
        panic!("a blind threaded hole");
    };
    assert_eq!(
        (drill.as_str(), thread.designation.as_str(), thread.depth.as_ref().map(Decimal::as_str)),
        ("7", "M5x0.8-6H", Some("5.12345"))
    );
    // The head sizes are in the file as the part measured them.
    let text = String::from_utf8(out.bytes).unwrap();
    for stated in ["LENGTH_MEASURE(10.)", "LENGTH_MEASURE(3.)", "LENGTH_MEASURE(8.)", "PLANE_ANGLE_MEASURE(90.)"] {
        assert!(text.contains(stated), "the file states {stated}");
    }

    // In another part the holes sit on the same faces and measure the same, the
    // countersink on its cone among them.
    let (other, read, report) = through_step(&reopened);
    assert_eq!((read.skipped.clone(), report.left_out.clone()), (Vec::new(), Vec::new()));
    assert_eq!(report.added, ["Counterbore", "Countersink", "Blind", "Blind thread"]);
    for (ours, theirs) in reopened.pmi_rows().iter().zip(&other.pmi_rows()) {
        let id = ours.item.id.as_str();
        assert!(theirs.applies(), "{id}: {:?}", theirs.problem);
        assert_eq!(theirs.callout(), ours.callout(), "{id}");
        assert_eq!(place(&other, id), place(&reopened, id), "{id}");
        let (ours, theirs) = (ours.hole.unwrap(), theirs.hole.unwrap());
        exact(theirs.pilot_diameter_mm, ours.pilot_diameter_mm);
        assert_eq!(theirs.head.is_some(), ours.head.is_some(), "{id}");
    }

    // A different cylinder is not interchangeable with the counterbore's head.
    let mut mismatched = reopened.pmi().item("Counterbore").unwrap().clone();
    let PmiKind::Hole { head: Some(head), .. } = &mut mismatched.kind else { panic!("counterbore") };
    head.faces = reopened.pmi().item("Blind").unwrap().features()[0].to_vec();
    let mut reopened = reopened;
    reopened.execute(Command::PutPmiItem { item: Box::new(mismatched), replaces: Some("Counterbore".into()) }).unwrap();
    let row = &reopened.pmi_rows()[0];
    assert!(
        row.problem.as_ref().is_some_and(|problem| problem.contains("circular rims") || problem.contains("same axis"))
    );
    assert!(row.hole.is_none());
}

#[test]
fn face_annotations_remain_text_and_travel_in_step() {
    let mut doc = doc();
    bored_block(&mut doc, 8.0);
    let bore = cylinders(&doc).remove(0);
    let side = facing(&doc, Vec3::new(-1.0, 0.0, 0.0)).remove(0);
    let cases = [
        ("Grip", PmiKind::Knurl { designation: "DIN 82 RGE 0.8".into(), face: bore }, "KNURL DIN 82 RGE 0.8"),
        (
            "Mask",
            PmiKind::FaceNote { text: "Mask this face\nDo not coat".into(), face: side },
            "Mask this face\nDo not coat",
        ),
    ];
    for (name, kind, callout) in cases.clone() {
        put(&mut doc, name, kind.clone());
        let item = doc.pmi().item(name).unwrap();
        assert_eq!(item.kind, kind);
        let row = doc.pmi_rows().into_iter().find(|row| row.item.id == name).unwrap();
        assert!(row.applies(), "{:?}", row.problem);
        assert!(row.measured.is_empty());
        assert_eq!(row.callout(), callout);

        let plan = InspectionPlan::from_document(&doc, None);
        let group = plan.groups.iter().find(|group| group.item_id.as_deref() == Some(name)).unwrap();
        let [check] = group.rows.as_slice() else { panic!("expected one note row") };
        assert_eq!(check.kind, InspectionKind::Note);
        assert_eq!(check.applicability(group), Applicability::Reference);
        assert_eq!((check.unit, check.nominal, check.lower_limit, check.upper_limit), (None, None, None, None));
        assert_eq!(check.faces(group)[0], item.features()[0]);
    }

    // A file holds each as text on its own face, the knurl under a name of its own.
    // Neither is a measured requirement there.
    let out = doc.export(soliddraft_exchange::Format::Step).unwrap();
    let text = String::from_utf8(out.bytes).unwrap();
    assert!(text.contains("'knurl designation'") && text.contains("DIN 82 RGE 0.8"), "the knurl is named as one");
    let (other, read, report) = through_step(&doc);
    assert_eq!((read.skipped.clone(), report.left_out.clone()), (Vec::new(), Vec::new()));
    assert_eq!(report.added, ["Grip", "Mask"]);
    for (name, kind, callout) in cases {
        let row = other.pmi_rows().into_iter().find(|row| row.item.id == name).unwrap();
        assert!(row.applies(), "{name}: {:?}", row.problem);
        assert_eq!(row.callout(), callout);
        assert_eq!(place(&other, name), place(&doc, name), "{name}");
        assert_eq!(std::mem::discriminant(&row.item.kind), std::mem::discriminant(&kind));
    }
}

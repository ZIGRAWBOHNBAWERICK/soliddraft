//! The part format as one chain after the branches that each claimed `soliddraft-part/4`
//! were joined: each kind of new data writes the newest tag it needs, every older tag
//! still opens, and a file that holds data its tag cannot carry is refused.
//!
//! Tags: `/2` plain, `/3` several bodies, `/4` development files of the extrusion-option,
//! part-option and Hole Wizard work (read only), `/5` parameter, configuration and
//! appearance data, `/6` extrusion options, `/7` Hole Wizard features, `/8` graded walls,
//! `/9` slots and grids, `/10` surface tools, `/11` offset paths, `/12` opposite-hand parts,
//! `/13` sheet metal, opposite hands of it included, `/18` an import that turns its solid.

use std::sync::Arc;

use soliddraft_document::manifest::{self, Entry};
use soliddraft_kernel_api::{FaceId, Kernel, PathOffset, ShapeEdit, Sweep, Vec3};
use soliddraft_kernel_catallax::CatallaxKernel;
use soliddraft_model::file::{
    FORMAT, HOLE_WIZARD_FORMAT, NEWEST_FORMAT, OFFSET_PATHS_FORMAT, OPTIONS_FORMAT, PART_OPTIONS_FORMAT,
};
use soliddraft_model::hole_wizard::{HoleStandard, HoleType, HoleWizardSpec};
use soliddraft_model::sketch::{P2, Sketch, solve::solve};
use soliddraft_model::{
    Command, DatumPlane, Document, EndCondition, ExtrudeFeature, ExtrudeOp, ExtrudeOptions, FeatureId, FeatureKind,
    FileError, HoleFeature, ProfileSource, SketchFeature, SketchPlane, values::Input,
};

fn kernel() -> Arc<dyn Kernel> {
    Arc::new(CatallaxKernel::new())
}

fn add(doc: &mut Document, kind: FeatureKind) -> FeatureId {
    doc.execute(Command::AddFeature { kind, name: None, position: None, via_assistant: false })
        .unwrap()
        .created
        .unwrap()
}

fn all_ok(doc: &Document) {
    for (id, status) in doc.statuses() {
        assert!(status.is_ok(), "{id}: {status:?}");
    }
}

fn extrude(sketch: FeatureId, options: ExtrudeOptions) -> FeatureKind {
    FeatureKind::Extrude(ExtrudeFeature {
        profile: ProfileSource::Sketch { feature: sketch },
        operation: ExtrudeOp::Boss,
        end: EndCondition::Blind { depth: 10.0 },
        reverse: false,
        options,
    })
}

/// A 60 x 40 x 10 plate on the Top plane: its sketch and its extrusion.
fn plate(doc: &mut Document) -> (FeatureId, FeatureId) {
    let mut s = Sketch::new();
    s.rectangle(P2::ZERO, 60.0, 40.0).unwrap();
    solve(&mut s, None, true);
    let sketch = add(
        doc,
        FeatureKind::Sketch(SketchFeature {
            plane: SketchPlane::Datum { datum: DatumPlane::Top, offset: 0.0 },
            sketch: s,
        }),
    );
    (sketch, add(doc, extrude(sketch, ExtrudeOptions::default())))
}

/// A parameter written as a spreadsheet formula, which only format 5 and later carry.
fn formula(doc: &mut Document) {
    doc.execute(Command::SetValue { name: "edge".into(), expression: "=ROUND(10.4,0)".into() }).unwrap();
}

/// The extrusion goes a second direction, which only format 6 and later carry.
fn second_direction(doc: &mut Document, sketch: FeatureId, extrusion: FeatureId) {
    let options = ExtrudeOptions { direction2: Some(EndCondition::Blind { depth: 2.0 }), ..Default::default() };
    doc.execute(Command::EditFeature { id: extrusion, kind: extrude(sketch, options) }).unwrap();
}

/// A Hole Wizard hole in the plate's top, which only format 7 carries.
fn wizard_hole(doc: &mut Document) {
    let topology = doc.kernel().topology(doc.body().unwrap()).unwrap();
    let top: FaceId = topology
        .faces
        .iter()
        .find(|f| f.normal.is_some_and(|n| n.dot(Vec3::Z) > 1.0 - 1e-6) && (f.centroid.z - 10.0).abs() < 1e-4)
        .expect("the plate's top")
        .id;
    let face = doc.face_ref(top).unwrap();
    let spec = HoleWizardSpec::new(HoleStandard::Iso, HoleType::Simple);
    let resolved = spec.resolve_defaults();
    add(
        doc,
        FeatureKind::Hole(HoleFeature {
            face,
            points: vec![P2::new(10.0, 5.0)],
            diameter: resolved.diameter,
            depth: spec.legacy_depth(),
            tip: resolved.tip,
            head: resolved.head,
            thread: resolved.thread,
            sketch: None,
            wizard: Some(spec),
            stages: Vec::new(),
        }),
    );
}

/// Saves and opens `doc`: the same truth and shape come back.
fn round_trip(doc: &Document) -> Document {
    let back = Document::from_bytes(&doc.to_bytes().unwrap(), kernel()).unwrap();
    all_ok(&back);
    assert_eq!(back.part_json(), doc.part_json(), "the truth round-trips");
    assert_eq!(back.geometry_hash(), doc.geometry_hash());
    back
}

/// A plate with every kind of new data: a formula, a second direction and a wizard hole.
fn everything() -> Document {
    let mut d = Document::new("Chain", kernel());
    let (sketch, extrusion) = plate(&mut d);
    formula(&mut d);
    second_direction(&mut d, sketch, extrusion);
    wizard_hole(&mut d);
    all_ok(&d);
    d
}

#[test]
fn each_kind_of_data_writes_the_newest_tag_it_needs_and_round_trips() {
    let mut d = Document::new("Chain", kernel());
    let (sketch, extrusion) = plate(&mut d);
    assert_eq!(d.truth()["format"], FORMAT, "a plain part stays at format 2");
    formula(&mut d);
    assert_eq!(d.truth()["format"], PART_OPTIONS_FORMAT);
    round_trip(&d);
    second_direction(&mut d, sketch, extrusion);
    assert_eq!(d.truth()["format"], OPTIONS_FORMAT, "extrusion options outrank part options");
    round_trip(&d);
    wizard_hole(&mut d);
    all_ok(&d);
    assert_eq!(d.truth()["format"], HOLE_WIZARD_FORMAT, "a Hole Wizard hole outranks both");
    assert_eq!(d.manifest().format, HOLE_WIZARD_FORMAT);
    let back = round_trip(&d);
    assert_eq!(back.to_bytes().unwrap(), d.to_bytes().unwrap(), "saving the opened part gives the same bytes");
}

#[test]
fn historical_format_four_opens_and_incompatible_tags_are_refused() {
    let d = everything();
    let json = d.part_json();
    let historical = json.replace(HOLE_WIZARD_FORMAT, "soliddraft-part/4");
    let opened = Document::from_part_json(&historical, kernel()).unwrap();
    all_ok(&opened);
    assert_eq!(opened.part_json(), json);
    assert_eq!(opened.geometry_hash(), d.geometry_hash());
    for tag in ["soliddraft-part/2", "soliddraft-part/3", PART_OPTIONS_FORMAT, OPTIONS_FORMAT] {
        let old = json.replace(HOLE_WIZARD_FORMAT, tag);
        assert!(matches!(Document::from_part_json(&old, kernel()), Err(FileError::Invalid(_))), "{tag}");
    }
    // The number kept for a change this version does not have is refused as a newer one is.
    let kept = json.replace(HOLE_WIZARD_FORMAT, "soliddraft-part/22");
    assert!(matches!(Document::from_part_json(&kept, kernel()), Err(FileError::Format { .. })));
    let next = format!("soliddraft-part/{}", NEWEST_FORMAT + 1);
    let later = json.replace(HOLE_WIZARD_FORMAT, &next);
    let Err(error) = Document::from_part_json(&later, kernel()) else { panic!("{next} opened") };
    assert!(matches!(error, FileError::Format { .. }), "{error}");
    assert!(
        error
            .to_string()
            .starts_with(&format!("the file is {next}, this version reads soliddraft-part/{NEWEST_FORMAT},"))
    );
    assert!(
        error.to_string().ends_with(
            "soliddraft-part/10, soliddraft-part/9, soliddraft-part/8, soliddraft-part/7, soliddraft-part/6, soliddraft-part/5, \
             soliddraft-part/4, soliddraft-part/3, soliddraft-part/2 and soliddraft-part/1"
        ),
        "{error}"
    );
}

/// A split by an offset path writes format 11, and an older tag, which cannot carry the
/// offset, is refused.
#[test]
fn an_offset_path_writes_format_11() {
    let mut d = Document::new("Offset", kernel());
    plate(&mut d);
    let mut path = Sweep::line([-100.0, 5.0, 20.0], [100.0, 5.0, 20.0], "travel");
    path.offset = Some(PathOffset { distance: 2.0, direction: [0.0, 0.0, 1.0] });
    add(&mut d, FeatureKind::Shape(ShapeEdit::SplitBySheet { path, direction: [0.0, 0.0, 1.0], keep_above: true }));
    all_ok(&d);
    assert_eq!(d.truth()["format"], OFFSET_PATHS_FORMAT);
    let back = round_trip(&d);
    assert_eq!(back.to_bytes().unwrap(), d.to_bytes().unwrap(), "saving the opened part gives the same bytes");
    let older = d.part_json().replace(OFFSET_PATHS_FORMAT, "soliddraft-part/10");
    let Err(error) = Document::from_part_json(&older, kernel()) else { panic!("format 10 carried an offset") };
    assert!(error.to_string().contains("offset paths require soliddraft-part/11"), "{error}");
}

#[test]
fn part_manifest_and_truth_must_agree_on_the_major_version() {
    let d = everything();
    let mut manifest = d.manifest();
    manifest.format = OPTIONS_FORMAT.into();
    let truth = d.part_json();
    let bytes = manifest::write_package(&manifest, &[Entry::new("part.json", truth.as_bytes())]).unwrap();
    let error = Document::from_bytes(&bytes, kernel()).unwrap_err();
    assert!(matches!(error, FileError::Invalid(_)), "{error}");
    assert!(error.to_string().contains("does not match part.json"), "{error}");
}

#[test]
fn each_new_kind_alone_needs_format_4_or_later() {
    let mut extruded = Document::new("Options", kernel());
    let (sketch, extrusion) = plate(&mut extruded);
    second_direction(&mut extruded, sketch, extrusion);
    let mut drilled = Document::new("Wizard", kernel());
    plate(&mut drilled);
    wizard_hole(&mut drilled);
    let mut valued = Document::new("Values", kernel());
    plate(&mut valued);
    formula(&mut valued);
    for (doc, tag) in [(&extruded, OPTIONS_FORMAT), (&drilled, HOLE_WIZARD_FORMAT), (&valued, PART_OPTIONS_FORMAT)] {
        assert_eq!(doc.truth()["format"], tag);
        let json = doc.part_json();
        let dev = json.replace(tag, "soliddraft-part/4");
        assert_eq!(Document::from_part_json(&dev, kernel()).unwrap().part_json(), json, "{tag} from format 4");
        let old = json.replace(tag, "soliddraft-part/3");
        assert!(matches!(Document::from_part_json(&old, kernel()), Err(FileError::Invalid(_))), "{tag} as format 3");
    }
    let wrong_tag = extruded.part_json().replace(OPTIONS_FORMAT, PART_OPTIONS_FORMAT);
    assert!(matches!(Document::from_part_json(&wrong_tag, kernel()), Err(FileError::Invalid(_))));
}
/// Collects every `depth` number in a part's truth.
fn depths(value: &serde_json::Value, out: &mut Vec<f64>) {
    match value {
        serde_json::Value::Object(map) => {
            for (key, v) in map {
                match v.as_f64() {
                    Some(depth) if key == "depth" => out.push(depth),
                    _ => depths(v, out),
                }
            }
        }
        serde_json::Value::Array(items) => items.iter().for_each(|v| depths(v, out)),
        _ => {}
    }
}

/// Formulas compare numbers as Excel does (`0.1+0.2=0.3` is true), but a part saved before
/// that compared them exactly and stored the answer. Such a file still opens with the
/// values it saved, and keeps them through another save.
#[test]
fn formulas_saved_before_excel_comparison_keep_their_values() {
    let mut d = Document::new("Older", kernel());
    let (_, extrusion) = plate(&mut d);
    let rule = "=IF(0.1+0.2=0.3,20 mm,10 mm)";
    d.execute(Command::Drive { input: Input::Depth { feature: extrusion }, expression: rule.into() }).unwrap();
    let mut found = Vec::new();
    depths(&d.truth(), &mut found);
    assert_eq!(found, [20.0], "a new part follows Excel");
    assert_eq!(round_trip(&d).truth(), d.truth());

    // The same part as the release before Excel comparison wrote it.
    let mut older = d.truth();
    older["values"].as_object_mut().unwrap().remove("excel_numbers");
    let text = older.to_string().replace("\"depth\":20.0", "\"depth\":10.0");
    let opened = Document::from_part_json(&text, kernel()).expect("an older part with a formula opens");
    all_ok(&opened);
    let mut found = Vec::new();
    depths(&opened.truth(), &mut found);
    assert_eq!(found, [10.0], "the saved value holds");
    let again = round_trip(&opened);
    assert_eq!(again.truth()["values"].get("excel_numbers"), None);
    assert_eq!(again.values().driver(&Input::Depth { feature: extrusion }), Some(rule));
}

/// A part without formulas saves as it did before the number rule existed.
#[test]
fn parts_without_formulas_write_no_number_rule() {
    let mut d = Document::new("Plain", kernel());
    plate(&mut d);
    d.execute(Command::SetValue { name: "edge".into(), expression: "10 mm".into() }).unwrap();
    assert_eq!(d.truth()["values"].get("excel_numbers"), None);
    let mut back = round_trip(&d);
    let extrusion = back.features().iter().find(|f| matches!(f.kind, FeatureKind::Extrude(_))).unwrap().id;
    let rule = "=IF(0.1+0.2=0.3,20 mm,10 mm)";
    back.execute(Command::Drive { input: Input::Depth { feature: extrusion }, expression: rule.into() }).unwrap();
    let mut found = Vec::new();
    depths(&back.truth(), &mut found);
    assert_eq!(found, [20.0], "a formula added after opening follows Excel");
}

//! The phase D1 exit test, through the `soliddraft draw` binary as separate processes:
//!
//! - `soliddraft draw bracket.json --template iso-a3` writes a drawing file, an SVG, a PDF
//!   and a DXF;
//! - the SVG matches `recipes/golden/catallax-bracket-a3.svg`;
//! - the DXF re-reads with the `dxf` crate with the entity counts per layer in
//!   `recipes/golden/catallax-bracket-a3-dxf.json` and no splines;
//! - the PDF has one A3 page and the embedded text "Bracket";
//! - `soliddraft draw --update` after changing the plate thickness in the recipe reports
//!   one changed value and none dangling; after deleting the slot it reports two
//!   dangling, and the drawing file still opens.
//!
//! Set `SOLIDDRAFT_BLESS=1` to rewrite the golden files after a deliberate change.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;
use soliddraft_drawing::{AnnotationState, Drawing, apply, file};
use soliddraft_kernel_api::Point2;

/// 2026-10-14, so the title block's date is fixed.
const DATE_EPOCH: &str = "1791936000";

fn recipes_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../recipes")
}

fn bless() -> bool {
    std::env::var_os("SOLIDDRAFT_BLESS").is_some()
}

fn soliddraft(dir: &Path, args: &[&str]) -> String {
    let out = run(dir, args);
    assert!(out.status.success(), "soliddraft {args:?} failed: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}

fn run(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_soliddraft"))
        .args(args)
        .current_dir(dir)
        .env("SOURCE_DATE_EPOCH", DATE_EPOCH)
        .output()
        .expect("running soliddraft")
}

fn shortened_box(case: &str) -> (PathBuf, Drawing) {
    use soliddraft_drawing::Command;

    let dir = std::env::temp_dir().join(format!("soliddraft-draw-{case}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let recipe = dir.join("box.json");
    std::fs::copy(recipes_dir().join("box.json"), &recipe).unwrap();
    soliddraft(
        &dir,
        &[
            "draw",
            "box.json",
            "--views",
            "front,top",
            "--hidden",
            "visible",
            "--broken-out",
            "top:0,0,10:4:7",
            "--out",
            "box.dwdrw",
        ],
    );
    let path = dir.join("box.dwdrw");
    let (mut drawing, meta) = file::read(&path).unwrap();
    let cut = drawing.sheets[0].views.iter().find(|v| !v.broken_out.is_empty()).unwrap().id;
    apply(&mut drawing, &Command::AddSheet { name: "Cut".into(), template: "iso-a3".into() }).unwrap();
    apply(&mut drawing, &Command::MoveViewToSheet { view: cut, sheet: 1, to: Point2::new(140.0, 100.0) }).unwrap();
    let mut annotation = drawing.sheets[0].annotations.iter().find(|a| !a.anchors.is_empty()).unwrap().clone();
    annotation.id = drawing.next_annotation_id();
    annotation.view = cut;
    apply(&mut drawing, &Command::AddAnnotation { annotation }).unwrap();
    file::write(&path, &drawing, &meta).unwrap();
    edit_recipe(&recipe, |v| v["steps"][1]["distance"] = 5.into());
    (dir, drawing)
}

fn assert_partial_box_saved(dir: &Path, before: &Drawing) -> Drawing {
    let (after, _) = file::read(&dir.join("box.dwdrw")).unwrap();
    assert_ne!(after.model.pinned, before.model.pinned);
    assert_eq!(after.sheets[0].views[0].geometry.source_digest, after.model.pinned.as_str());
    assert_eq!(after.sheets[1].views[0].geometry, before.sheets[1].views[0].geometry);
    let list = soliddraft_drawing::display::layout_sheet(&after, 0);
    assert_shortened_box_outline(&soliddraft_drawing::export::svg(&list), &after);
    after
}

fn assert_shortened_box_outline(svg: &str, drawing: &Drawing) {
    let visible = svg.split_once("<g id=\"VISIBLE\"").unwrap().1.split_once("</g>").unwrap().0;
    let (low, high) = visible
        .lines()
        .filter_map(|line| line.trim().strip_prefix("<path d=\""))
        .flat_map(|path| {
            let coordinates = path.split_once('"').unwrap().0;
            coordinates
                .split(['M', 'L', 'Z'])
                .filter(|pair| !pair.trim().is_empty())
                .map(|pair| pair.split_whitespace().nth(1).unwrap().parse::<f64>().unwrap())
        })
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), y| (low.min(y), high.max(y)));
    let sheet = &drawing.sheets[0];
    let scale = soliddraft_drawing::project::effective_scale(sheet, &sheet.views[0]);
    assert!((high - low - 5.0 * scale).abs() < 0.002, "front outline spans {} paper mm", high - low);
}

#[test]
fn pdf_refusal_allows_healthy_svg_before_a_later_legacy_cache_error() {
    let (dir, mut drawing) = shortened_box("pdf-refusal");
    let path = dir.join("box.dwdrw");
    let (_, meta) = file::read(&path).unwrap();
    let mut legacy = drawing.sheets[0].clone();
    legacy.name = "Legacy".into();
    let view = &mut legacy.views[0];
    view.id = drawing.next_view_id();
    view.label = Some("Legacy view".into());
    view.excluded_from_update = true;
    view.geometry.catallax = false;
    legacy.annotations.clear();
    drawing.sheets.push(legacy);
    file::write(&path, &drawing, &meta).unwrap();

    let out = run(
        &dir,
        &["draw", "--update", "box.dwdrw", "--out", "all.pdf", "--out", "sheet.svg", "--out", "later.dxf", "--json"],
    );
    assert!(!out.status.success());
    let error = String::from_utf8(out.stderr).unwrap();
    assert!(
        error.contains("all.pdf: Top view:") && error.contains("the cutting plane is behind the whole body"),
        "{error}"
    );
    assert!(error.contains("sheet-3.svg: Legacy view must be redrawn first"), "{error}");
    assert!(error.find("all.pdf:").unwrap() < error.find("sheet-3.svg:").unwrap());
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    let exports = report["exports"].as_array().unwrap();
    assert_eq!(exports.len(), 1);
    assert_eq!(exports[0]["path"], "sheet.svg");
    let after = assert_partial_box_saved(&dir, &drawing);
    assert_shortened_box_outline(&std::fs::read_to_string(dir.join("sheet.svg")).unwrap(), &after);
    for name in ["all.pdf", "sheet-2.svg", "sheet-3.svg", "later.dxf"] {
        assert!(!dir.join(name).exists(), "{name}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn update_text_names_a_drawing_copy_written_before_an_output_error() {
    let (dir, before) = shortened_box("written-copy");
    let out = run(&dir, &["draw", "--update", "box.dwdrw", "--out", "copy.dwdrw", "--out", "typo.exe"]);
    assert!(!out.status.success());
    let error = String::from_utf8(out.stderr).unwrap();
    assert!(error.contains("typo.exe"), "{error}");
    let report = String::from_utf8(out.stdout).unwrap();
    assert!(report.lines().any(|line| line.trim() == "copy.dwdrw"), "{report}");
    let (copy, _) = file::read(&dir.join("copy.dwdrw")).unwrap();
    assert_ne!(copy.model.pinned, before.model.pinned);
    assert_eq!(copy.sheets[1].views[0].geometry, before.sheets[1].views[0].geometry);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn accept_saves_repairs_to_a_partial_rebuild() {
    use soliddraft_drawing::{AnnotationKind, DimValue};

    let (dir, mut before) = shortened_box("accept");
    soliddraft(&dir, &["draw", "box.json", "--views", "front,top", "--out", "short-box.dwdrw"]);
    let (short, _) = file::read(&dir.join("short-box.dwdrw")).unwrap();
    let height = |annotation: &soliddraft_drawing::Annotation, expected| {
        matches!(&annotation.body, AnnotationKind::Dimension(dim)
            if matches!(dim.value, DimValue::Measured { value } if value == expected))
    };
    let short_height = short.sheets[0].annotations.iter().find(|a| height(a, 5.0)).unwrap();
    let old_height = before.sheets[0].annotations.iter_mut().find(|a| height(a, 10.0)).unwrap();
    // Keep the old value and use unambiguous anchors so this exercises acceptance.
    old_height.anchors.clone_from(&short_height.anchors);
    let id = old_height.id;
    let path = dir.join("box.dwdrw");
    let (_, meta) = file::read(&path).unwrap();
    file::write(&path, &before, &meta).unwrap();

    let report: Value =
        serde_json::from_str(&soliddraft(&dir, &["draw", "--update", "box.dwdrw", "--accept", "--json"])).unwrap();
    assert_eq!(report["repairs"], serde_json::json!([format!("accepted {id}")]), "{report}");
    assert_eq!(report["dangling_views"][0]["name"], "Top view");
    let after = assert_partial_box_saved(&dir, &before);
    let accepted = after.annotation(id).unwrap();
    assert!(height(accepted, 5.0));
    assert_eq!(accepted.state, AnnotationState::Ok);
    std::fs::remove_dir_all(dir).unwrap();
}

fn assert_failed_repair_keeps_rebuild(dir: &Path, before: &Drawing, flag: &str, argument: &str) {
    let out = run(dir, &["draw", "--update", "box.dwdrw", flag, argument, "--json"]);
    assert!(!out.status.success());
    let error = String::from_utf8(out.stderr).unwrap();
    assert!(error.contains("Annotation repair failed") && error.contains("Top view:"), "{error}");
    assert!(error.contains("the cutting plane is behind the whole body"), "{error}");
    assert_partial_box_saved(dir, before);
}

#[test]
fn reattach_refusal_keeps_the_partial_rebuild() {
    let (dir, before) = shortened_box("reattach");
    let annotation = before.sheets[1].annotations.last().unwrap().id.0;
    assert_failed_repair_keeps_rebuild(&dir, &before, "--reattach", &format!("{annotation}:0:20,0,5"));
    std::fs::remove_dir_all(dir).unwrap();
}

fn assert_invalid_repair_leaves_drawing_untouched(dir: &Path, repairs: &[&str]) -> String {
    let path = dir.join("box.dwdrw");
    let before = std::fs::read(&path).unwrap();
    let mut args = vec!["draw", "--update", "box.dwdrw", "--out", "unexpected.svg"];
    args.extend_from_slice(repairs);
    let out = run(dir, &args);
    assert!(!out.status.success());
    let error = String::from_utf8(out.stderr).unwrap();
    assert!(error.contains("Annotation repair failed"), "{error}");
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert!(!dir.join("unexpected.svg").exists());
    error
}

#[test]
fn unknown_keep_as_note_leaves_drawing_untouched() {
    let (dir, _) = shortened_box("keep-as-note");
    assert_invalid_repair_leaves_drawing_untouched(&dir, &["--keep-as-note", "999999"]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn unknown_delete_leaves_a_healthy_drawing_untouched() {
    let (dir, mut drawing) = shortened_box("delete");
    let path = dir.join("box.dwdrw");
    let (_, meta) = file::read(&path).unwrap();
    drawing.sheets[1].views[0].broken_out.clear();
    file::write(&path, &drawing, &meta).unwrap();
    assert_invalid_repair_leaves_drawing_untouched(&dir, &["--delete", "999999"]);
    let id = drawing.sheets[0].annotations[0].id.0.to_string();
    assert_invalid_repair_leaves_drawing_untouched(&dir, &["--delete", &id, "--delete", &id]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn invalid_reattach_arguments_leave_drawing_untouched() {
    let (dir, drawing) = shortened_box("invalid-reattach");
    let id = drawing.sheets[1].annotations.last().unwrap().id.0;
    for argument in [format!("{id}:999:20,0,5"), format!("{id}:0:NaN,0,5"), "999999:0:20,0,5".into()] {
        assert_invalid_repair_leaves_drawing_untouched(&dir, &["--accept", "--reattach", &argument]);
    }
    // A reattach that the refused view would turn down does not hide later invalid arguments.
    let reattach = format!("{id}:0:20,0,5");
    let error = assert_invalid_repair_leaves_drawing_untouched(
        &dir,
        &["--reattach", &reattach, "--keep-as-note", "999999", "--delete", "999998"],
    );
    assert!(error.contains("no annotation 999999") && error.contains("no annotation 999998"), "{error}");
    std::fs::remove_dir_all(dir).unwrap();
}

fn golden(name: &str, got: &str) {
    let path = recipes_dir().join("golden").join(name);
    if bless() {
        std::fs::write(&path, got).unwrap();
        return;
    }
    let want =
        std::fs::read_to_string(&path).unwrap_or_else(|_| panic!("{}; run with SOLIDDRAFT_BLESS=1", path.display()));
    if want != got {
        let line = want.lines().zip(got.lines()).position(|(a, b)| a != b).unwrap_or(0);
        panic!(
            "{} differs at line {}:\n  want {}\n  got  {}",
            path.display(),
            line + 1,
            want.lines().nth(line).unwrap_or(""),
            got.lines().nth(line).unwrap_or("")
        );
    }
}

fn edit_recipe(path: &Path, f: impl FnOnce(&mut Value)) {
    let mut v: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    f(&mut v);
    std::fs::write(path, serde_json::to_string_pretty(&v).unwrap()).unwrap();
}

#[test]
fn bracket_drawing_exports_and_follows_the_part() {
    let dir = std::env::temp_dir().join(format!("soliddraft-draw-exit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let recipe = dir.join("bracket.json");
    std::fs::copy(recipes_dir().join("bracket.json"), &recipe).unwrap();

    soliddraft(&dir, &["draw", "bracket.json", "--template", "iso-a3"]);
    for ext in ["dwdrw", "svg", "pdf", "dxf"] {
        assert!(dir.join(format!("bracket.{ext}")).is_file(), "bracket.{ext} not written");
    }

    // SVG: the golden file.
    golden("catallax-bracket-a3.svg", &std::fs::read_to_string(dir.join("bracket.svg")).unwrap());

    // DXF: re-reads, golden counts per layer, no splines.
    let dxf = dxf::Drawing::load_file(dir.join("bracket.dxf")).expect("the DXF re-reads");
    let mut counts: BTreeMap<String, BTreeMap<String, usize>> = BTreeMap::new();
    for e in dxf.entities() {
        let kind = match &e.specific {
            dxf::entities::EntityType::Line(_) => "line",
            dxf::entities::EntityType::Arc(_) => "arc",
            dxf::entities::EntityType::Circle(_) => "circle",
            dxf::entities::EntityType::Solid(_) => "solid",
            dxf::entities::EntityType::Text(_) => "text",
            dxf::entities::EntityType::Spline(_) => panic!("a spline in the DXF"),
            _ => "other",
        };
        *counts.entry(e.common.layer.clone()).or_default().entry(kind.to_owned()).or_default() += 1;
    }
    for layer in ["VISIBLE", "DIMENSION", "TEXT", "FORMAT"] {
        assert!(counts.contains_key(layer), "no {layer} entities: {counts:?}");
    }
    golden("catallax-bracket-a3-dxf.json", &(serde_json::to_string_pretty(&counts).unwrap() + "\n"));

    // PDF: one A3 page with the title in it.
    let pdf = lopdf::Document::load(dir.join("bracket.pdf")).expect("the PDF loads");
    let pages = pdf.get_pages();
    assert_eq!(pages.len(), 1);
    let page = pdf.get_dictionary(pages[&1]).unwrap();
    let mbox: Vec<f32> =
        page.get(b"MediaBox").unwrap().as_array().unwrap().iter().map(|v| v.as_float().unwrap()).collect();
    assert!((mbox[2] - 1190.55).abs() < 0.1 && (mbox[3] - 841.89).abs() < 0.1, "A3 landscape: {mbox:?}");
    let text = pdf.extract_text(&[1]).unwrap();
    assert!(text.contains("Bracket"), "no Bracket in the PDF text: {text}");

    // The plate gets thicker: one value changes, nothing dangles.
    edit_recipe(&recipe, |v| {
        let plate = v["steps"].as_array_mut().unwrap().iter_mut().find(|s| s["id"] == "plate").unwrap();
        plate["distance"] = 12.into();
        // The holes are drilled deeper too, so that they still go through.
        for tool in v["steps"].as_array_mut().unwrap() {
            let id = tool["id"].as_str().unwrap();
            if id.starts_with("hole") && id.ends_with("_tool") {
                tool["distance"] = 14.into();
            }
        }
    });
    let report: Value =
        serde_json::from_str(&soliddraft(&dir, &["draw", "--update", "bracket.dwdrw", "--json"])).unwrap();
    let changed = report["changed"].as_array().unwrap();
    assert_eq!(changed.len(), 1, "{report:#}");
    assert_eq!((changed[0]["previous"].as_str(), changed[0]["now"].as_str()), (Some("10"), Some("12")));
    assert_eq!(report["dangling"].as_array().unwrap().len(), 0, "{report:#}");

    // The slot goes: its two dimensions dangle, and the file still opens.
    edit_recipe(&recipe, |v| {
        let steps = v["steps"].as_array_mut().unwrap();
        steps.retain(|s| !s["id"].as_str().unwrap().starts_with("slot"));
        v["result"] = "hole4".into();
    });
    let report: Value =
        serde_json::from_str(&soliddraft(&dir, &["draw", "--update", "bracket.dwdrw", "--json"])).unwrap();
    assert_eq!(report["changed"].as_array().unwrap().len(), 0, "{report:#}");
    let dangling = report["dangling"].as_array().unwrap();
    assert_eq!(dangling.len(), 2, "{report:#}");
    assert!(dangling.iter().all(|d| d["cause"].as_str().unwrap().contains("slot")), "{report:#}");
    let (drawing, _) = soliddraft_drawing::file::read(&dir.join("bracket.dwdrw")).expect("the file still opens");
    assert_eq!(drawing.annotations_needing_attention().count(), 3, "two dangling and the changed thickness");

    // Repairs: keep one as a note, delete the other, accept the thickness.
    let ids: Vec<String> = dangling.iter().map(|d| d["annotation"].to_string()).collect();
    let report: Value = serde_json::from_str(&soliddraft(
        &dir,
        &["draw", "--update", "bracket.dwdrw", "--keep-as-note", &ids[0], "--delete", &ids[1], "--json"],
    ))
    .unwrap();
    assert_eq!(report["dangling"].as_array().unwrap().len(), 0, "{report:#}");
    let (after, _) = soliddraft_drawing::file::read(&dir.join("bracket.dwdrw")).unwrap();
    assert_eq!(after.sheets[0].annotations.len(), drawing.sheets[0].annotations.len() - 1);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A plate with two like holes and one rounded corner, as a recipe.
fn strip(width: f64, first: f64, second: f64, round: f64) -> Value {
    let base = serde_json::json!({ "base": "XY", "origin": [0, 0, -1] });
    let hole = |name: &str, x: f64, target: &str| {
        let (sketch, tool) = (format!("{name}_sketch"), format!("{name}_tool"));
        [
            serde_json::json!({ "id": sketch, "op": "profile", "plane": base,
                "circle": { "center": [x, 20], "radius": 4 } }),
            serde_json::json!({ "id": tool, "op": "extrude", "profile": sketch, "distance": 12 }),
            serde_json::json!({ "id": name, "op": "boolean", "kind": "subtract", "target": target, "tool": tool }),
        ]
    };
    let mut steps = vec![
        serde_json::json!({ "id": "sketch", "op": "profile", "plane": "XY",
            "rectangle": { "center": [width / 2.0, 20], "width": width, "height": 40 } }),
        serde_json::json!({ "id": "plate", "op": "extrude", "profile": "sketch", "distance": 10 }),
    ];
    steps.extend(hole("one", first, "plate"));
    steps.extend(hole("two", second, "one"));
    steps.push(serde_json::json!({ "id": "round", "op": "fillet", "body": "two",
        "edges": { "nearest": [width, 40, 5] }, "radius": round }));
    serde_json::json!({ "format": "soliddraft-recipe/1", "name": "strip", "steps": steps, "result": "round" })
}

/// A recipe's plate gets longer, its two like holes pass each other and its corner gets a
/// larger round. The distance between the holes is still from the one to the other; a note a
/// quarter along an edge, one a third along the round and one beside an edge keep their
/// places on them. No note says where on the sheet it was: each is found by what the recipe's
/// steps made.
#[test]
fn notes_on_a_recipes_drawing_keep_their_places_on_its_edges() {
    use soliddraft_drawing::{AnnotationKind, Attach, ViewId};
    use soliddraft_kernel_api::Vec3;

    let dir = std::env::temp_dir().join(format!("soliddraft-draw-places-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let recipe = dir.join("strip.json");
    // A third of the way round a corner of radius `r`, on the top face.
    let on_round = |width: f64, r: f64| {
        let (sin, cos) = 30.0_f64.to_radians().sin_cos();
        Vec3::new(width - r + r * cos, 40.0 - r + r * sin, 10.0)
    };
    std::fs::write(&recipe, strip(100.0, 20.0, 70.0, 6.0).to_string()).unwrap();
    let at = on_round(100.0, 6.0);
    let finish = format!("top:{},{},10:Ra 1.6", at.x, at.y);
    soliddraft(
        &dir,
        &[
            "draw",
            "strip.json",
            "--views",
            "top",
            "--dims",
            "none",
            "--out",
            "strip.dwdrw",
            "--chain",
            "top:h:20,20,10;70,20,10",
            "--datum",
            "top:25,0,10:A",
            "--finish",
            &finish,
            "--revision-symbol",
            "top:50,3,10:B",
        ],
    );
    let path = dir.join("strip.dwdrw");
    let placed = |drawing: &Drawing, want: [Vec3; 3]| {
        let sheet = &drawing.sheets[0];
        let xf = drawing.view(ViewId(1)).unwrap().geometry.transform.unwrap();
        let find = |wanted: fn(&AnnotationKind) -> bool| sheet.annotations.iter().find(|a| wanted(&a.body)).unwrap();
        let notes = [
            find(|b| matches!(b, AnnotationKind::Datum { .. })),
            find(|b| matches!(b, AnnotationKind::SurfaceFinish { .. })),
            find(|b| matches!(b, AnnotationKind::RevisionSymbol { .. })),
        ];
        for (note, want) in notes.iter().zip(want) {
            assert_eq!(note.state, AnnotationState::Ok);
            let (got, want) = (note.anchors[0].cached, xf.point(want));
            assert!((got.u - want.u).hypot(got.v - want.v) < 1e-3, "{:?}: {got:?}, not {want:?}", note.body);
        }
        let set = find(|b| matches!(b, AnnotationKind::DimensionSet(_)));
        let AnnotationKind::DimensionSet(values) = &set.body else { unreachable!() };
        assert!(!matches!(set.state, AnnotationState::Dangling { .. }), "{:?}", set.state);
        (values.values.clone(), notes.map(|note| note.anchors[0].attach))
    };
    let (drawing, meta) = file::read(&path).unwrap();
    assert_eq!(meta.format, file::PLACES_FORMAT);
    let (apart, places) = placed(&drawing, [Vec3::new(25.0, 0.0, 10.0), at, Vec3::new(50.0, 3.0, 10.0)]);
    assert_eq!(apart, [50.0]);
    assert!(matches!(places, [Attach::EdgeParameter { .. }, Attach::EdgeParameter { .. }, Attach::Beside { .. }]));

    std::fs::write(&recipe, strip(160.0, 90.0, 70.0, 9.0).to_string()).unwrap();
    soliddraft(&dir, &["draw", "--update", "strip.dwdrw"]);
    let (drawing, _) = file::read(&path).unwrap();
    let want = [Vec3::new(40.0, 0.0, 10.0), on_round(160.0, 9.0), Vec3::new(80.0, 3.0, 10.0)];
    let (apart, _) = placed(&drawing, want);
    assert_eq!(apart, [20.0]);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A leader on the outline of a round part has no edge to be on. It stays on that side of the
/// round face, as far up it, when the part gets wider and taller.
#[test]
fn a_leader_on_a_round_outline_keeps_its_place_on_the_face() {
    use soliddraft_drawing::measure::retained_leader;
    use soliddraft_drawing::{
        Annotation, AnnotationKind, Attach, ContentHash, CurveKind, DocKind, DocRef, DocumentId, HiddenLines,
        NamedBody, NewDrawing, Part, PartIndex, Template, ViewId, make_drawing, update_from_model,
    };
    use soliddraft_kernel_api::Vec3;
    use soliddraft_kernel_api::drawing::StandardView;
    use soliddraft_kernel_catallax::CatallaxKernel;

    let kernel = CatallaxKernel::new();
    let sides = std::cell::RefCell::new(soliddraft_kernel_api::MadeSides::default());
    let pin = |radius: f64, height: f64| {
        let recipe = serde_json::json!({ "format": "soliddraft-recipe/1", "name": "pin", "steps": [
            { "id": "sketch", "op": "profile", "plane": "XY", "circle": { "center": [0, 0], "radius": radius } },
            { "id": "pin", "op": "extrude", "profile": "sketch", "distance": height },
        ], "result": "pin" });
        let recipe = soliddraft_recipe::parse(&recipe.to_string()).unwrap();
        let built = soliddraft_recipe::build_named(&kernel, &recipe, &sides.borrow()).unwrap();
        sides.replace(built.sides.clone());
        Part {
            geometry: Box::new(NamedBody {
                body: soliddraft_drawing::KernelBody::new(&kernel, built.body),
                names: built.names,
                sides: built.sides,
            }),
            digest: ContentHash::of_bytes(format!("{radius} {height}").as_bytes()),
            dimensions: Vec::new(),
            namer: None,
            preview: false,
            source: Default::default(),
            requirements: Default::default(),
        }
    };
    let part = pin(10.0, 40.0);
    let new = NewDrawing {
        views: vec![StandardView::Front],
        template: Template::by_id("iso-a3").unwrap(),
        model: DocRef::new(DocumentId::new(), DocKind::Part, "pin.json", ContentHash::of_bytes(b"")),
        meta: Default::default(),
        hidden: HiddenLines::Removed,
        model_items: false,
        centre_marks: false,
        requirements: false,
        scale: None,
    };
    let mut drawing = make_drawing(&part, &new).unwrap().drawing;
    let index = PartIndex::build(&part).unwrap();
    let view = drawing.view(ViewId(1)).unwrap();
    let xf = view.geometry.transform.unwrap();
    // The right outline, seen from the front.
    let at = xf.point(Vec3::new(10.0, 0.0, 30.0));
    let outline = view.geometry.curves.iter().find(|c| {
        let mut points = c.path.elements().iter().filter_map(|e| e.end_point());
        c.kind == CurveKind::Silhouette && points.all(|p| (p.x - at.u).abs() < 1e-6)
    });
    let anchor = retained_leader(outline.expect("an outline"), &xf, Some(&index), at).unwrap();
    assert!(matches!(anchor.attach, Attach::OnFace { .. }), "{anchor:?}");
    let id = drawing.next_annotation_id();
    let annotation = Annotation {
        id,
        view: ViewId(1),
        body: AnnotationKind::Note { text: "Grind".into(), leader: Vec::new() },
        anchors: vec![anchor],
        placement: Point2::new(30.0, 30.0),
        style: Default::default(),
        state: AnnotationState::Ok,
        source: None,
    };
    apply(&mut drawing, &soliddraft_drawing::Command::AddAnnotation { annotation }).unwrap();
    update_from_model(&mut drawing, &pin(16.0, 60.0)).unwrap();
    let note = drawing.annotation(id).unwrap();
    assert_eq!(note.state, AnnotationState::Ok);
    let xf = drawing.view(ViewId(1)).unwrap().geometry.transform.unwrap();
    let (got, want) = (note.anchors[0].cached, xf.point(Vec3::new(16.0, 0.0, 45.0)));
    // The box of a round face is a little larger than the face.
    assert!((got.u - want.u).abs() < 1e-3 && (got.v - want.v).abs() < 0.05, "{got:?}, not {want:?}");
}

/// A plate drawn as an outline of points with round holes, each a centre and a radius, and with
/// its corner at (100, 40) rounded when asked.
fn drawn_plate(outer: &[[f64; 2]], holes: &[(f64, f64)], round: bool) -> Value {
    let line = |i: usize| serde_json::json!({ "type": "line", "from": outer[i], "to": outer[(i + 1) % outer.len()] });
    let hole = |(x, r): &(f64, f64)| serde_json::json!([{ "type": "circle", "center": [x, 20], "radius": r }]);
    let outer: Vec<Value> = (0..outer.len()).map(line).collect();
    let holes: Vec<Value> = holes.iter().map(hole).collect();
    let mut steps = vec![
        serde_json::json!({ "id": "sketch", "op": "profile", "plane": "XY",
            "loops": { "outer": outer, "holes": holes } }),
        serde_json::json!({ "id": "plate", "op": "extrude", "profile": "sketch", "distance": 10 }),
    ];
    if round {
        steps.push(serde_json::json!({ "id": "round", "op": "fillet", "body": "plate",
            "edges": { "nearest": [100, 40, 5] }, "radius": 6 }));
    }
    let result = if round { "round" } else { "plate" };
    serde_json::json!({ "format": "soliddraft-recipe/1", "name": "plate", "steps": steps, "result": result })
}

/// The lists of a sketch say nothing of which hole or edge is which. With its holes listed the
/// other way round, one taken out, or a segment put in before the ones that notes are on, every
/// note stays on its own hole or edge, and one whose hole is gone is marked and not moved.
#[test]
fn a_recipes_notes_stay_on_their_holes_and_edges_when_its_sketch_is_edited() {
    use soliddraft_drawing::{AnnotationKind, ViewId};
    use soliddraft_kernel_api::Vec3;

    const RECT: [[f64; 2]; 4] = [[0.0, 0.0], [100.0, 0.0], [100.0, 40.0], [0.0, 40.0]];
    const CHAMFERED: [[f64; 2]; 5] = [[0.0, 0.0], [90.0, 0.0], [100.0, 10.0], [100.0, 40.0], [0.0, 40.0]];
    // The side at x = 60 has the turn in the list that the one at x = 100 had.
    const NOTCHED: [[f64; 2]; 6] = [[0.0, 0.0], [60.0, 0.0], [60.0, 10.0], [100.0, 10.0], [100.0, 40.0], [0.0, 40.0]];
    let (a, b) = ((20.0, 4.0), (70.0, 6.0));
    let on_holes =
        ["--datum", "top:20,24,10:A", "--finish", "top:70,26,10:Ra 1.6", "--chain", "top:h:0,40,10;20,24,10"];
    let on_edges = ["--datum", "top:30,40,10:A", "--finish", "top:0,30,10:Ra 1.6", "--chain", "top:h:0,0,10;30,40,10"];
    let corner = 6.0 * (1.0 - std::f64::consts::FRAC_1_SQRT_2);
    let on_round = format!("top:{},{},10:Ra 1.6", 100.0 - corner, 40.0 - corner);
    let round = ["--datum", "top:100,20,10:A", "--finish", &on_round, "--chain", "top:h:0,0,10;30,40,10"];
    let is = |x: f64, y: f64| Some([x, y]);
    type Case<'a> = (&'a str, Value, Value, &'a [&'a str], [Option<[f64; 2]>; 2], Option<f64>);
    let cases: [Case; 5] = [
        (
            "other-order",
            drawn_plate(&RECT, &[a, b], false),
            drawn_plate(&RECT, &[b, a], false),
            &on_holes,
            [is(20.0, 24.0), is(70.0, 26.0)],
            Some(20.0),
        ),
        (
            "hole-gone",
            drawn_plate(&RECT, &[a, b], false),
            drawn_plate(&RECT, &[b], false),
            &on_holes,
            [None, is(70.0, 26.0)],
            None,
        ),
        (
            "chamfered",
            drawn_plate(&RECT, &[], false),
            drawn_plate(&CHAMFERED, &[], false),
            &on_edges,
            [is(30.0, 40.0), is(0.0, 30.0)],
            Some(30.0),
        ),
        // A name made from another: the round's, from the two sides it lies between. The datum
        // is as far along its side as it was, from the bottom to the round.
        (
            "notched",
            drawn_plate(&RECT, &[], true),
            drawn_plate(&NOTCHED, &[], true),
            &round,
            [is(100.0, 10.0 + 20.0 * 24.0 / 34.0), is(100.0 - corner, 40.0 - corner)],
            Some(30.0),
        ),
        (
            "back-again",
            drawn_plate(&NOTCHED, &[b], true),
            drawn_plate(&RECT, &[(45.0, 4.0), b], true),
            &["--datum", "top:60,5,10:A", "--finish", "top:70,26,10:Ra 1.6", "--chain", "top:h:0,0,10;30,40,10"],
            [None, is(70.0, 26.0)],
            Some(30.0),
        ),
    ];
    for (name, before, after, args, wanted, apart) in cases {
        let dir = std::env::temp_dir().join(format!("soliddraft-draw-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("plate.json"), before.to_string()).unwrap();
        let mut draw = vec!["draw", "plate.json", "--views", "top", "--dims", "none", "--out", "plate.dwdrw"];
        draw.extend_from_slice(args);
        soliddraft(&dir, &draw);
        std::fs::write(dir.join("plate.json"), after.to_string()).unwrap();
        // The second update finds what the first one wrote.
        for round in 1..=2 {
            soliddraft(&dir, &["draw", "--update", "plate.dwdrw"]);
            let (drawing, _) = file::read(&dir.join("plate.dwdrw")).unwrap();
            let xf = drawing.view(ViewId(1)).unwrap().geometry.transform.unwrap();
            let find = |kind: fn(&AnnotationKind) -> bool| {
                drawing.sheets[0].annotations.iter().find(|a| kind(&a.body)).unwrap()
            };
            let notes = [
                find(|b| matches!(b, AnnotationKind::Datum { .. })),
                find(|b| matches!(b, AnnotationKind::SurfaceFinish { .. })),
            ];
            for (note, want) in notes.into_iter().zip(wanted) {
                let Some([x, y]) = want else {
                    assert!(matches!(note.state, AnnotationState::Dangling { .. }), "{name} {round}: {note:?}");
                    continue;
                };
                assert_eq!(note.state, AnnotationState::Ok, "{name} {round}: {note:?}");
                let (got, want) = (note.anchors[0].cached, xf.point(Vec3::new(x, y, 10.0)));
                assert!((got.u - want.u).hypot(got.v - want.v) < 2e-3, "{name} {round}: {got:?}, not {want:?}");
            }
            let chain = find(|b| matches!(b, AnnotationKind::DimensionSet(_)));
            let AnnotationKind::DimensionSet(set) = &chain.body else { unreachable!() };
            match apart {
                Some(apart) => {
                    assert_eq!((&chain.state, &set.values[..]), (&AnnotationState::Ok, &[apart][..]), "{name}")
                }
                None => assert!(matches!(chain.state, AnnotationState::Dangling { .. }), "{name}: {chain:?}"),
            }
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

/// A leader on any line of a round part, its outlines and its round edges, is where it was after
/// a rebuild with nothing changed: near an end or in the middle, seen square or from a corner.
/// So is one saved before places were kept, which has only the middle of its edge or face and
/// where it was shown.
#[test]
fn a_leader_on_a_round_part_is_where_it_was_after_a_rebuild_with_nothing_changed() {
    use soliddraft_drawing::measure::retained_leader;
    use soliddraft_drawing::{
        Anchor, Annotation, AnnotationKind, Attach, ContentHash, CurveKind, DocKind, DocRef, DocumentId, HiddenLines,
        NamedBody, NewDrawing, Part, PartIndex, Template, make_drawing, update_from_model,
    };
    use soliddraft_kernel_api::drawing::StandardView;
    use soliddraft_kernel_catallax::CatallaxKernel;

    let recipe = |steps: Value| {
        let recipe = serde_json::json!({ "format": "soliddraft-recipe/1", "name": "round", "steps": steps,
            "result": "round" });
        soliddraft_recipe::parse(&recipe.to_string()).unwrap()
    };
    let pin = recipe(serde_json::json!([
        { "id": "sketch", "op": "profile", "plane": "XY", "circle": { "center": [0, 0], "radius": 10 } },
        { "id": "round", "op": "extrude", "profile": "sketch", "distance": 200 },
    ]));
    let corners = [[0, 0], [60, 0], [60, 4], [0, 12]];
    let line = |i: usize| serde_json::json!({ "type": "line", "from": corners[i], "to": corners[(i + 1) % 4] });
    let cone = recipe(serde_json::json!([
        { "id": "sketch", "op": "profile", "plane": "ZX", "loops": { "outer": (0..4).map(line).collect::<Vec<_>>() } },
        { "id": "round", "op": "revolve", "profile": "sketch", "axis_origin": [0, 0, 0],
            "axis_direction": [0, 0, 1], "angle_deg": 360 },
    ]));
    for (name, recipe) in [("pin", pin), ("cone", cone)] {
        let kernel = CatallaxKernel::new();
        let built = soliddraft_recipe::build_named(&kernel, &recipe, &Default::default()).unwrap();
        let part = Part {
            geometry: Box::new(NamedBody {
                body: soliddraft_drawing::KernelBody::new(&kernel, built.body),
                names: built.names,
                sides: built.sides,
            }),
            digest: ContentHash::of_bytes(name.as_bytes()),
            dimensions: Vec::new(),
            namer: None,
            preview: false,
            source: Default::default(),
            requirements: Default::default(),
        };
        let new = NewDrawing {
            views: vec![StandardView::Front, StandardView::Isometric],
            template: Template::by_id("iso-a3").unwrap(),
            model: DocRef::new(DocumentId::new(), DocKind::Part, "round.json", ContentHash::of_bytes(b"")),
            meta: Default::default(),
            hidden: HiddenLines::Removed,
            model_items: false,
            centre_marks: false,
            requirements: false,
            scale: None,
        };
        let mut drawing = make_drawing(&part, &new).unwrap().drawing;
        let index = PartIndex::build(&part).unwrap();
        let views = drawing.sheets[0].views.clone();
        let mut placed = Vec::new();
        for (view, c) in views.iter().flat_map(|v| v.geometry.curves.iter().map(move |c| (v, c))) {
            let outline = c.kind == CurveKind::Silhouette;
            let points: Vec<_> = c.path.elements().iter().filter_map(|e| e.end_point()).collect();
            let xf = view.geometry.transform.unwrap();
            for share in [0.1, 0.5, 0.85] {
                let last = points.len() - 1;
                let at = if last == 1 {
                    points[0].lerp(points[1], share)
                } else {
                    points[(share * last as f64).round() as usize]
                };
                let at = Point2::new(at.x, at.y);
                let new = retained_leader(c, &xf, Some(&index), at).unwrap();
                // As the window saved it, in a drawing with no names for a recipe's edges.
                let mut entity = c.source.clone();
                entity.model = None;
                for anchor in [new, Anchor { entity, attach: Attach::Mid, cached: at }] {
                    let id = drawing.next_annotation_id();
                    let annotation = Annotation {
                        id,
                        view: view.id,
                        body: AnnotationKind::Note { text: "Grind".into(), leader: Vec::new() },
                        anchors: vec![anchor],
                        placement: Point2::new(30.0, 30.0),
                        style: Default::default(),
                        state: AnnotationState::Ok,
                        source: None,
                    };
                    apply(&mut drawing, &soliddraft_drawing::Command::AddAnnotation { annotation }).unwrap();
                    placed.push((id, at, outline));
                }
            }
        }
        assert!(placed.iter().filter(|p| p.2).count() >= 24, "both outlines in both views: {}", placed.len());
        for round in 1..=2 {
            update_from_model(&mut drawing, &part).unwrap();
            for (id, at, _) in &placed {
                let note = drawing.annotation(*id).unwrap();
                assert_eq!(note.state, AnnotationState::Ok, "{name} {round}");
                let got = note.anchors[0].cached;
                let off = (got.u - at.u).hypot(got.v - at.v);
                assert!(off < 0.02, "{name} {round} {:?}: {at:?} went to {got:?}", note.anchors[0]);
            }
        }
    }
}

/// A recipe's drawing from before edges had names keeps its auxiliary view: one update names the
/// view's edge, which is then found when the part gets longer.
#[test]
fn an_old_recipe_drawing_keeps_its_auxiliary_view() {
    use soliddraft_drawing::ViewKind;

    let dir = std::env::temp_dir().join(format!("soliddraft-draw-old-aux-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let plate = |width: f64| {
        let corners = [[0.0, 0.0], [width, 0.0], [width, 40.0], [0.0, 40.0]];
        std::fs::write(dir.join("plate.json"), drawn_plate(&corners, &[], false).to_string()).unwrap();
    };
    plate(100.0);
    soliddraft(
        &dir,
        &["draw", "plate.json", "--views", "top", "--dims", "none", "--aux", "top:50,0,10", "--out", "plate.dwdrw"],
    );
    let path = dir.join("plate.dwdrw");
    let (mut drawing, meta) = file::read(&path).unwrap();
    drawing.made_sides = Default::default();
    for view in &mut drawing.sheets[0].views {
        if let ViewKind::Auxiliary { edge, .. } = &mut view.kind {
            edge.model = None;
        }
    }
    file::write(&path, &drawing, &meta).unwrap();
    for width in [100.0, 160.0] {
        plate(width);
        soliddraft(&dir, &["draw", "--update", "plate.dwdrw"]);
        let (drawing, _) = file::read(&path).unwrap();
        assert!(drawing.refused_views.is_empty(), "{width}: {:?}", drawing.refused_views);
        let edge = drawing.sheets[0].views.iter().find_map(|view| match &view.kind {
            ViewKind::Auxiliary { edge, .. } => Some(edge),
            _ => None,
        });
        let edge = edge.unwrap();
        assert!(edge.model.is_some());
        assert!((edge.fingerprint.size - width).abs() < 1e-6, "{edge:?}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

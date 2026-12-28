//! Default STEP admission keeps sampled imports distinct from certified solids.

use std::sync::Arc;

use egui_kittest::{Harness, kittest::Queryable};
use serde_json::{Value, json};
use soliddraft_app::{
    app::{Automation, SolidDraftApp},
    command_tools::{CommandTools, ProposalBook, Surface},
    document::{Command, Document, ExtrudeParams, ProfileKind, Selection},
    import::{
        Preview, Review, commit,
        report::{self, Tier},
    },
    state::AppAction,
};
use soliddraft_assistant::{Caller, ToolHost};
use soliddraft_kernel_api::{
    BodyAccuracy, Hole, HoleDepth, HolePlacement, HoleTip, OpTag, PairEndpoint, PairQuantity, StepOptions, Vec3,
};
use soliddraft_model::{DirectFaceFeature, DirectFaceOperation};

#[path = "support/import_open.rs"]
mod import_open;
#[path = "support/render_steps.rs"]
mod render_steps;

fn box_step() -> String {
    let mut doc = Document::new("Source", soliddraft_app::startup::kernel());
    doc.apply(Command::AddExtrude {
        params: ExtrudeParams {
            profile: ProfileKind::Rectangle { width: 10.0, height: 8.0 },
            depth: 6.0,
            ..Default::default()
        },
        via_assistant: false,
    })
    .unwrap();
    doc.kernel().export_step(doc.display_body().unwrap(), &StepOptions::default()).unwrap().text
}

/// Two bodies of one file share one copy of its evidence in memory, and the part holds
/// none of it. A reply leaves the evidence out unless asked.
fn holds_the_evidence_once(doc: &Document) {
    let recorded: Vec<_> = doc
        .features
        .iter()
        .map(|f| doc.model().import_record(soliddraft_model::FeatureId(f.id as u32)).unwrap().tolerant.clone().unwrap())
        .collect();
    assert!(Arc::ptr_eq(&recorded[0].0, &recorded[1].0));
    let saved = doc.model().part_json();
    assert!(saved.contains("soliddraft-part/17"));
    assert!(!saved.contains("\"native\"") && !saved.contains("import_evidence"), "the part keeps no evidence");

    let mut doc = Document::new("Replies", soliddraft_app::startup::kernel());
    let path = std::env::temp_dir().join(format!("soliddraft-evidence-{}.step", std::process::id()));
    std::fs::write(&path, include_str!("../../../ci/fixtures/import/healed-and-tolerant.step")).unwrap();
    let mut book = ProposalBook::default();
    let mut call = |name: &str, input: Value| {
        let mut tools = CommandTools { doc: &mut doc, book: &mut book, surface: Surface::Mcp, drawing: None };
        let output = tools.call(name, input, &Caller::Mcp { client: "evidence".into() });
        assert!(!output.is_error, "{name}: {}", output.content);
        serde_json::from_str::<Value>(&output.content).unwrap()
    };
    let token = call("preview_import", json!({ "path": path }))["token"].clone();
    let summary = call("import_step", json!({ "path": path, "preview_token": token }));
    let record = &summary["features"][0]["record"];
    assert!(record["tolerant"]["controls"].is_object() && record["tolerant"].get("native").is_none());
    let name = summary["features"][0]["name"].clone();
    let asked = call("feature", json!({ "name": name, "import_evidence": true }));
    assert!(asked["record"]["tolerant"].get("native").is_some());
    std::fs::remove_file(path).unwrap();
}

/// A plate whose rounded corners meet its sides only to the file's last digit opens exact,
/// draws, and opens again the same from its saved part.
#[test]
fn a_part_rounded_to_its_last_digit_opens_exact_draws_and_reopens() {
    let plate = include_bytes!("data/rounded-plate.step");
    let mut doc = Document::new("Plate", soliddraft_app::startup::kernel());
    let preview = Preview::from_bytes(&doc, "rounded-plate.step", plate.to_vec()).unwrap();
    commit(&mut doc, &preview, &Review::default()).unwrap();
    let drawn = |doc: &Document| {
        let body = doc.display_body().expect("the plate has a body");
        assert_eq!(doc.kernel().body_accuracy(body).unwrap(), BodyAccuracy::Exact);
        assert_eq!(doc.kernel().topology(body).unwrap().faces.len(), 10);
        assert!(doc.meshes.values().all(|mesh| mesh.triangle_count() > 0) && !doc.meshes.is_empty());
    };
    drawn(&doc);
    let part = doc.model().to_bytes().unwrap();
    let path = std::env::temp_dir().join(format!("soliddraft-rounded-plate-{}.dwprt", std::process::id()));
    std::fs::write(&path, part).unwrap();
    drawn(&soliddraft_app::file::open(&path, soliddraft_app::startup::kernel(), None).unwrap());
    std::fs::remove_file(path).unwrap();
}

/// A 20 x 16 x 6 mm block with a 6 mm bore and one corner 0.003 mm high, imported.
fn bored_block(source: &str) -> Document {
    let mut doc = Document::new("Bored", soliddraft_app::startup::kernel());
    let preview = Preview::from_bytes(&doc, "bored-block.step", source.as_bytes().to_vec()).unwrap();
    commit(&mut doc, &preview, &Review::default()).unwrap();
    assert_eq!(doc.kernel().body_accuracy(doc.display_body().unwrap()).unwrap(), BodyAccuracy::Tolerant);
    doc
}

fn tool(doc: &mut Document, name: &str, input: Value) -> Result<Value, String> {
    let mut book = ProposalBook::default();
    let mut tools = CommandTools { doc, book: &mut book, surface: Surface::Mcp, drawing: None };
    let out = tools.call(name, input, &Caller::Mcp { client: "tolerant".into() });
    if out.is_error { Err(out.content) } else { Ok(serde_json::from_str(&out.content).unwrap()) }
}

/// An imported part that is not exact is measured, read for features and written as a mesh
/// from its own faces. Both arcs of its split rim have a name.
#[test]
fn a_tolerant_part_is_measured_read_and_written_as_a_mesh() {
    let root = std::env::temp_dir().join(format!("soliddraft-tolerant-work-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    for source in [include_str!("data/bored-block.step"), include_str!("data/bored-block-split-rim.step")] {
        let mut doc = bored_block(source);
        let doc = &mut doc;
        let found = tool(doc, "pmi_recognise", json!({})).unwrap();
        let [hole] = found["features"].as_array().unwrap().as_slice() else { panic!("one hole: {found}") };
        assert_eq!((&hole["kind"], &hole["through"]), (&json!("hole"), &json!(true)), "{found}");
        assert_eq!(hole["sizes_mm"]["diameter"], 6.0, "{found}");

        let summary = tool(doc, "feature", json!({ "name": "Import1" })).unwrap();
        let faces = summary["faces"].as_array().unwrap();
        let facing = |z: f64| {
            let face = faces.iter().find(|f| f["normal"] == json!([0.0, 0.0, z])).unwrap();
            face["name"].as_str().unwrap().to_owned()
        };
        let (top, bottom) = (facing(1.0), facing(-1.0));
        let thickness = tool(doc, "measure", json!({ "a": top, "b": bottom })).unwrap();
        assert_eq!(thickness["certainty"], "approximate", "{thickness}");
        assert!((thickness["distance_mm"].as_f64().unwrap() - 6.0).abs() < 1e-9, "{thickness}");
        let side = faces.iter().find(|f| f["normal"] == json!([1.0, 0.0, 0.0])).unwrap()["name"].clone();
        // The two meet at an edge, and stand square to each other.
        let meet = tool(doc, "measure", json!({ "a": top, "b": side })).unwrap();
        assert!(meet["certainty"] == "approximate" && meet["distance_mm"].as_f64().unwrap() < 1e-9, "{meet}");
        let square = json!({ "a": top, "b": side, "quantity": "direction_angle" });
        let square = tool(doc, "measure", square).unwrap();
        assert!((square["value"].as_f64().unwrap() - 90.0).abs() < 1e-6, "{square}");
        // A command that needs an exact body says so and what works instead, and changes nothing.
        let mirror = json!({ "plane": "right", "keep_original": false });
        let refused = tool(doc, "mirror", mirror).unwrap_err();
        assert!(
            refused.contains("this imported body is approximate, so use an exact body") && doc.features.len() == 1,
            "{refused}"
        );
        for edge in summary["edges"].as_array().unwrap() {
            tool(doc, "measure_entity", json!({ "entity": edge["name"] })).unwrap();
        }

        let stl = doc.model().export_at(soliddraft_exchange::Format::Stl, None).unwrap();
        let soliddraft_exchange::Report::Mesh(report) = &stl.report else { panic!("a mesh report") };
        assert!(report.sampled && report.closed && report.triangles > 0, "{report:?}");
        assert!(stl.report.summary().contains("approximate part"), "{}", stl.report.summary());
        let report = tool(doc, "export_3d_pdf", json!({ "path": root.join("block.pdf") })).unwrap();
        assert_eq!(report["accuracy"], "approximate");
    }
    std::fs::remove_dir_all(root).unwrap();
}

/// A through hole in a tolerant part takes out a cylinder, leaves the part tolerant with its
/// other faces, and comes back the same from the saved part.
#[test]
fn a_hole_in_a_tolerant_part_keeps_its_label_and_reopens() {
    let mut doc = bored_block(include_str!("data/bored-block.step"));
    let facts = |doc: &Document| {
        let body = doc.display_body().unwrap();
        let kernel = doc.kernel();
        assert_eq!(kernel.body_accuracy(body).unwrap(), BodyAccuracy::Tolerant);
        assert!(kernel.validate(body).unwrap().valid);
        let topology = kernel.topology(body).unwrap();
        (kernel.mass_properties(body).unwrap().volume.without_mark(), topology.faces.len(), topology.edges.len())
    };
    let before = facts(&doc);
    let summary = tool(&mut doc, "feature", json!({ "name": "Import1" })).unwrap();
    let top = summary["faces"].as_array().unwrap().iter().find(|f| f["normal"] == json!([0.0, 0.0, 1.0])).unwrap();
    let hole = |diameter: f64| json!({ "face": top["name"], "points": [[7.0, 5.0, 6.0]], "diameter": diameter });
    tool(&mut doc, "hole", hole(2.0)).unwrap();
    let drilled = facts(&doc);
    let removed = before.0 - drilled.0;
    assert!((removed - 6.0 * std::f64::consts::PI).abs() < 1e-3, "removed {removed} mm3");
    let found = tool(&mut doc, "pmi_recognise", json!({})).unwrap();
    assert_eq!(found["features"].as_array().unwrap().len(), 2, "{found}");
    let step = doc.kernel().export_step(doc.display_body().unwrap(), &StepOptions::default()).unwrap();
    assert!(step.report.tolerant);

    let path = std::env::temp_dir().join(format!("soliddraft-tolerant-hole-{}.dwprt", std::process::id()));
    soliddraft_app::file::save(&mut doc, &path).unwrap();
    let reopened = soliddraft_app::file::open(&path, soliddraft_app::startup::kernel(), None).unwrap();
    std::fs::remove_file(path).unwrap();
    assert_eq!(facts(&reopened), drilled);
}

#[test]
fn tolerant_and_certified_imports_display_with_their_own_authority_and_reopen() {
    let kept = std::env::var_os("SOLIDDRAFT_TOLERANT_IMPORT_PROOF_DIR").map(std::path::PathBuf::from);
    let root = kept
        .clone()
        .unwrap_or_else(|| std::env::temp_dir().join(format!("soliddraft-tolerant-import-{}", std::process::id())));
    std::fs::create_dir_all(&root).unwrap();
    soliddraft_app::file::set_config_dir(Some(root.join("config")));
    let certified = box_step();
    let tolerant = include_str!("../../../ci/fixtures/import/block-seam-4um.step").to_owned();
    // This generated box has one vertex 0.1 mm off its unchanged curves. It needs the
    // native tolerant path, not an exact-model cast or a whole-body certificate.
    let native = include_str!("data/native-tolerant-vertex.step").to_owned();
    let healed = include_str!("../../../ci/fixtures/import/healed-and-tolerant.step").to_owned();
    for (name, source, tier, body_count) in [
        ("certified", certified, Tier::Exact, 1),
        ("certified-repaired", tolerant, Tier::Repaired, 1),
        ("native-tolerant", native, Tier::Tolerant, 1),
        ("healed-checked", healed, Tier::Tolerant, 2),
    ] {
        let path = root.join(format!("{name}.step"));
        std::fs::write(&path, &source).unwrap();
        let mut app = Harness::builder()
            .with_size(egui::vec2(1440.0, 900.0))
            .with_step_dt(0.1)
            .renderer(render_steps::renderer())
            .build_eframe(|cc| {
                SolidDraftApp::new(
                    cc,
                    Document::new("Imported", soliddraft_app::startup::kernel()),
                    Automation::default(),
                )
            });
        app.run_steps(3);
        app.state_mut().state.push(AppAction::ImportStep(Some(path.clone())));
        import_open::settle(&mut app);
        assert!(app.state().state.import_dialog.is_some());
        app.get_by_role_and_label(egui::accesskit::Role::Button, "Accept").click();
        import_open::settle(&mut app);
        render_steps::settle_display(&mut app);
        let doc = &app.state().state.doc;
        let body = doc.display_body().unwrap_or_else(|| {
            panic!(
                "{name}: {:?}; refusals: {:?}; review: {:?}",
                doc.proof_message(),
                app.state().state.import_refusals,
                app.state().state.import_dialog.as_ref().map(|preview| preview.summary())
            )
        });
        let topology = doc.kernel().topology(body).unwrap();
        assert_eq!((topology.faces.len(), topology.edges.len(), topology.vertices.len()), (6, 12, 8));
        assert_eq!(doc.features.len(), body_count);
        let rows = report::rows(doc, &[]);
        assert_eq!(rows.len(), body_count);
        assert!(rows.iter().all(|row| row.tier == tier));
        assert_eq!(doc.meshes.len(), body_count);
        assert!(doc.meshes.values().all(|mesh| mesh.triangle_count() > 0));
        let imported_volumes: std::collections::BTreeMap<_, _> = doc
            .model()
            .live_bodies()
            .into_iter()
            .map(|(key, body)| (key, doc.kernel().mass_properties(body).unwrap().volume.without_mark()))
            .collect();
        if tier == Tier::Tolerant {
            assert_eq!(doc.kernel().body_accuracy(body).unwrap(), BodyAccuracy::Tolerant);
            for (key, body) in doc.model().live_bodies() {
                assert_eq!(doc.kernel().body_accuracy(body).unwrap(), BodyAccuracy::Tolerant);
                assert!(doc.body_name(key).starts_with("Tolerant"));
                assert!(doc.body_tolerance(key).is_none(), "local fits are not a whole-body deviation bound");
            }
            let feature = doc.describe(Selection::Feature(doc.features[0].id)).unwrap();
            for row in ["Volume", "Surface area", "Centre of mass"] {
                let (_, value) = feature.details.iter().find(|(key, _)| key == row).unwrap();
                assert!(value.contains("(estimate"), "{row}: {value}");
            }
            let details = doc.describe(Selection::Body).unwrap();
            assert!(details.details.iter().any(|(key, value)| key == "Accuracy" && value.contains("Tolerant")));
            assert!(
                doc.model()
                    .proof_report()
                    .features
                    .iter()
                    .all(|feature| feature.answer_kind != soliddraft_exchange::proof::AnswerKind::Proved)
            );
            if body_count == 1 {
                let export = doc.model().export_at(soliddraft_exchange::Format::Step, None).unwrap();
                let soliddraft_exchange::Report::Step(report) = &export.report else { panic!("STEP report") };
                assert!(report.tolerant && report.approximate.is_none() && !report.within_tolerance);
                assert_eq!((report.faces, report.edges, report.vertices), (6, 12, 8));
                assert!(export.report.summary().contains("distance from the part is unknown"));
            } else {
                for (_, body) in doc.model().live_bodies() {
                    let export = doc.kernel().export_step(body, &StepOptions::default()).unwrap();
                    assert!(export.report.tolerant && !export.report.within_tolerance);
                    assert!(export.report.approximate.is_none());
                    assert_eq!((export.report.faces, export.report.edges, export.report.vertices), (6, 12, 8));
                }
            }
        } else {
            assert_eq!(doc.kernel().body_accuracy(body).unwrap(), BodyAccuracy::Exact);
            assert!(report::rows(doc, &[])[0].tier.label().starts_with("Solid"));
            let feature = doc.describe(Selection::Feature(doc.features[0].id)).unwrap();
            assert!(feature.details.iter().all(|(_, value)| !value.contains("estimate")), "{:?}", feature.details);
            let expected_volume = if name == "certified" { 480.0 } else { 10004.0 };
            assert!((doc.kernel().mass_properties(body).unwrap().volume.without_mark() - expected_volume).abs() < 1e-6);
        }
        // The frame shows the numbers and, on an approximate part, their label.
        let measured = Selection::Feature(app.state().state.doc.features[0].id);
        app.state_mut().state.doc.selection = Some(measured);
        app.state_mut().state.options_details = true;
        app.run_steps(3);
        app.render().unwrap().save(root.join(format!("{name}.png"))).unwrap();
        let part = root.join(format!("{name}.dwprt"));
        soliddraft_app::file::save(&mut app.state_mut().state.doc, &part).unwrap();
        let reopened = soliddraft_app::file::open(&part, soliddraft_app::startup::kernel(), None).unwrap();
        let rows = report::rows(&reopened, &[]);
        assert_eq!(rows.len(), body_count);
        assert!(rows.iter().all(|row| row.tier == tier));
        let soliddraft_app::document::FeatureKind::ImportStep(import) = &reopened.features[0].kind else {
            panic!("import feature")
        };
        assert_eq!(import.source, source.as_bytes());
        assert_eq!(std::fs::read(&path).unwrap(), source.as_bytes());
        if body_count > 1 {
            holds_the_evidence_once(&reopened);
        }
        let bodies = reopened.model().live_bodies();
        assert_eq!(bodies.len(), body_count);
        for (key, body) in bodies {
            let topology = reopened.kernel().topology(body).unwrap();
            assert_eq!((topology.faces.len(), topology.edges.len(), topology.vertices.len()), (6, 12, 8));
            let accuracy = if tier == Tier::Tolerant { BodyAccuracy::Tolerant } else { BodyAccuracy::Exact };
            assert_eq!(reopened.kernel().body_accuracy(body).unwrap(), accuracy);
            let before = imported_volumes[&key];
            let after = reopened.kernel().mass_properties(body).unwrap().volume.without_mark();
            assert!((after - before).abs() < 1e-6, "{name} body {key}: {before} -> {after}");
        }
        app.state_mut().state.doc = reopened;
        app.run_steps(3);
        app.render().unwrap().save(root.join(format!("{name}-reopened.png"))).unwrap();
        if name == "certified" {
            app.state_mut()
                .state
                .doc
                .apply(Command::AddExtrude {
                    params: ExtrudeParams {
                        profile: ProfileKind::Rectangle { width: 12.0, height: 6.0 },
                        depth: 8.0,
                        ..Default::default()
                    },
                    via_assistant: false,
                })
                .unwrap();
            app.run_steps(3);
            let doc = &app.state().state.doc;
            assert!(
                (doc.kernel().mass_properties(doc.display_body().unwrap()).unwrap().volume.without_mark() - 696.0)
                    .abs()
                    < 1e-6
            );
            app.render().unwrap().save(root.join("certified-follow-on.png")).unwrap();
        }
    }
    if kept.is_none() {
        std::fs::remove_dir_all(root).unwrap();
    }
}

fn open(name: &str, source: &str) -> Document {
    let mut doc = Document::new(name, soliddraft_app::startup::kernel());
    let preview = Preview::from_bytes(&doc, "part.step", source.as_bytes().to_vec()).unwrap();
    commit(&mut doc, &preview, &Review::default()).unwrap();
    doc
}

/// The STL's triangles and the figure its report states for an asked chord height.
fn stl(doc: &Document, asked: f64) -> (Vec<[Vec3; 3]>, f64) {
    let out = doc.model().export_at(soliddraft_exchange::Format::Stl, Some(asked)).unwrap();
    let soliddraft_exchange::Report::Mesh(report) = &out.report else { panic!("a mesh report") };
    assert!(report.sampled && report.closed, "{report:?}");
    let triangles = out.bytes[84..].chunks(50).map(|record| {
        let at = |i: usize| f64::from(f32::from_le_bytes(record[i..i + 4].try_into().unwrap()));
        std::array::from_fn(|v| Vec3::new(at(12 + v * 12), at(16 + v * 12), at(20 + v * 12)))
    });
    (triangles.collect(), report.chord_height.expect("a measured figure"))
}

/// The farthest a corner, side middle or centre of a triangle lies from a surface.
fn stray(triangles: &[[Vec3; 3]], off: impl Fn(Vec3) -> f64) -> f64 {
    let points = triangles
        .iter()
        .flat_map(|&[a, b, c]| [a, b, c, (a + b) * 0.5, (b + c) * 0.5, (c + a) * 0.5, (a + b + c) * (1.0 / 3.0)]);
    points.map(off).fold(0.0, f64::max)
}

/// The figure a mesh export states holds for the file, whatever chord was asked: round a
/// bore the display draws coarsely, and round a rim with one corner written off it.
#[test]
fn a_mesh_of_a_tolerant_part_stays_within_the_figure_it_states() {
    let block = open("Block", include_str!("data/bored-block.step"));
    // A 20 x 16 x 6 block with a 3 mm bore along z.
    let off = |p: Vec3| {
        [p.z, p.z - 6.0, p.x.abs() - 10.0, p.y.abs() - 8.0, p.x.hypot(p.y) - 3.0]
            .map(f64::abs)
            .into_iter()
            .fold(f64::INFINITY, f64::min)
    };
    for asked in [0.01, 0.001] {
        let (triangles, stated) = stl(&block, asked);
        let found = stray(&triangles, off);
        assert!(stated <= asked && found <= stated + 1e-5, "asked {asked}, stated {stated}, found {found}");
    }

    let kernel = soliddraft_app::startup::kernel();
    let circle = soliddraft_kernel_api::Profile::circle(soliddraft_kernel_api::Plane::XY, [0.0, 0.0].into(), 10.0);
    let circle = kernel.create_body_from_profile(&OpTag::new("p"), &circle).unwrap().body;
    let extrude = soliddraft_kernel_api::Extrude { distance: 6.0, direction: None };
    let exact = kernel.extrude(&OpTag::new("e"), circle, &extrude).unwrap().body;
    let step = kernel.export_step(exact, &StepOptions::default()).unwrap().text;
    let moved = step.replacen("=CARTESIAN_POINT('',(10.,0.,6.))", "=CARTESIAN_POINT('',(10.05,0.,6.))", 1);
    assert_ne!(moved, step);
    let (triangles, stated) = stl(&open("Disc", &moved), 0.01);
    countersunk_part_keeps_its_figure();
    let off = |p: Vec3| {
        let round = p.x.hypot(p.y);
        let side = (round - 10.0).abs().max((-p.z).max(p.z - 6.0));
        let cap = p.z.abs().min((p.z - 6.0).abs()).max(round - 10.0);
        side.min(cap)
    };
    let found = stray(&triangles, off);
    assert!(stated <= 0.01 && found <= stated + 1e-5, "stated {stated}, found {found}");
}

/// A turned block with a countersunk hole, asked for a tenth of the usual chord: the mesh
/// gets there, and holds the exact volume within its area times the figure.
fn countersunk_part_keeps_its_figure() {
    let mut source = Document::new("Source", soliddraft_app::startup::kernel());
    let profile = ProfileKind::Rectangle { width: 30.0, height: 20.0 };
    let params = ExtrudeParams { profile, depth: 10.0, ..Default::default() };
    source.apply(Command::AddExtrude { params, via_assistant: false }).unwrap();
    let hole = Hole {
        placements: vec![HolePlacement {
            point: Vec3::new(1.3, -2.7, 10.0),
            direction: Vec3::new(0.0, 0.0, -1.0),
            on_face: None,
        }],
        diameter: 6.0,
        depth: HoleDepth::Through,
        tip: HoleTip::Flat,
        head: Some(soliddraft_kernel_api::HoleHead::Countersink { diameter: 11.0, angle_deg: 90.0 }),
    };
    let kernel = source.kernel();
    let body = kernel.hole(&OpTag::new("h"), source.display_body().unwrap(), &hole).unwrap().body;
    let exact = kernel.mass_properties(body).unwrap();
    let step = kernel.export_step(body, &StepOptions::default()).unwrap().text;
    let (triangles, stated) = stl(&open("Sunk", &turned(&step, 53.0, 11.0)), 0.001);
    let volume: f64 = triangles.iter().map(|[a, b, c]| a.dot(b.cross(*c)) / 6.0).sum();
    assert!(stated <= 0.001, "stated {stated}");
    assert!((volume - exact.volume).abs() <= exact.area * stated, "{volume} against {}", exact.volume);
}

/// Turns every point and direction of a STEP text about Y, then about X.
fn turned(step: &str, about_y: f64, about_x: f64) -> String {
    let (sy, cy) = about_y.to_radians().sin_cos();
    let (sx, cx) = about_x.to_radians().sin_cos();
    let turn = |line: &str| {
        let start = line.find("CARTESIAN_POINT('',(").or_else(|| line.find("DIRECTION('',("))?;
        let open = start + line[start..].find(",(")? + 2;
        let close = open + line[open..].find("))")?;
        let v: Vec<f64> = line[open..close].split(',').map(|x| x.trim().parse().unwrap()).collect();
        let [x, y, z] = <[f64; 3]>::try_from(v).ok()?;
        let [x, z] = [cy * x + sy * z, -sy * x + cy * z];
        let out =
            [x, cx * y - sx * z, sx * y + cx * z].map(|a| format!("{:.15}", if a.abs() < 1e-12 { 0.0 } else { a }));
        Some(format!("{}{}{}", &line[..open], out.join(","), &line[close..]))
    };
    step.lines().map(|line| turn(line).unwrap_or_else(|| line.to_owned())).collect::<Vec<_>>().join("\n")
}

/// The finder reads a turned part as it reads the exact one: a drill point still closes a
/// blind hole, a pocket is still a pocket, and so is a hole at an angle to the part.
#[test]
fn a_turned_part_reads_as_the_part_does() {
    let mut source = Document::new("Source", soliddraft_app::startup::kernel());
    let profile = ProfileKind::Rectangle { width: 40.0, height: 40.0 };
    let params = ExtrudeParams { profile, depth: 20.0, ..Default::default() };
    source.apply(Command::AddExtrude { params, via_assistant: false }).unwrap();
    let hole = Hole {
        placements: vec![HolePlacement {
            point: Vec3::new(1.3, -2.7, 20.0),
            direction: Vec3::new(0.0, 0.0, -1.0),
            on_face: None,
        }],
        diameter: 6.0,
        depth: HoleDepth::Blind { depth: 8.0 },
        tip: HoleTip::Cone { angle_deg: 118.0 },
        head: None,
    };
    let kernel = source.kernel();
    let block = source.display_body().unwrap();
    let prism = |tag: &str, profile: soliddraft_kernel_api::Profile, distance: f64| {
        let profile = kernel.create_body_from_profile(&OpTag::new(format!("{tag}p")), &profile).unwrap().body;
        let extrude = soliddraft_kernel_api::Extrude { distance, direction: None };
        kernel.extrude(&OpTag::new(tag), profile, &extrude).unwrap().body
    };
    let cut = |tag: &str, tool| {
        let op = soliddraft_kernel_api::BooleanOp::Subtract;
        kernel.boolean(&OpTag::new(tag), op, block, tool).unwrap().body
    };
    let at = |x, y, z| soliddraft_kernel_api::Plane { origin: Vec3::new(x, y, z), ..soliddraft_kernel_api::Plane::XY };
    let pocket = soliddraft_kernel_api::Profile::rectangle(at(2.0, 1.0, 14.0), [0.0, 0.0].into(), 12.0, 8.0);
    let lean = soliddraft_kernel_api::Plane { normal: Vec3::new(0.6, 0.0, 0.8), x_dir: Vec3::Y, ..at(-3.0, 1.0, 14.0) };
    let angled = soliddraft_kernel_api::Profile::circle(lean, [0.0, 0.0].into(), 3.0);
    for (name, body) in [
        ("drilled", kernel.hole(&OpTag::new("h"), block, &hole).unwrap().body),
        ("pocket", cut("a", prism("pocket", pocket, 6.0))),
        ("angled hole", cut("b", prism("angled", angled, 16.0))),
    ] {
        let read = |doc: &Document, body| {
            let found = doc.kernel().recognise(body).unwrap();
            let holes: Vec<_> = found.holes.iter().map(|h| (h.through, h.bottoms.len(), h.opens_onto.len())).collect();
            (holes, found.recesses.len(), found.channels.len())
        };
        let exact = kernel.recognise(body).unwrap();
        assert_eq!((exact.holes.len(), exact.recesses.len()), if name == "pocket" { (0, 1) } else { (1, 0) });
        let step = kernel.export_step(body, &StepOptions::default()).unwrap().text;
        let expected = (
            exact.holes.iter().map(|h| (h.through, h.bottoms.len(), h.opens_onto.len())).collect::<Vec<_>>(),
            exact.recesses.len(),
            exact.channels.len(),
        );
        for (about_y, about_x) in [(37.0, 0.0), (53.0, 11.0), (29.0, -41.0)] {
            let doc = open(name, &turned(&step, about_y, about_x));
            let body = doc.display_body().unwrap();
            // Some open exact and some do not, and both read alike.
            let facing = |normal: Vec3| {
                let topology = doc.kernel().topology(body).unwrap();
                let mut faces: Vec<_> =
                    topology.faces.iter().filter(|f| f.normal.is_some_and(|n| n.distance(normal) < 1e-9)).collect();
                faces.sort_by(|a, b| b.area.total_cmp(&a.area));
                faces[0].id
            };
            let ((sy, cy), (sx, cx)) = (about_y.to_radians().sin_cos(), about_x.to_radians().sin_cos());
            let up = Vec3::new(sy, -sx * cy, cx * cy);
            let [top, bottom] = [up, -up].map(|normal| PairEndpoint::Face(facing(normal)));
            let height = doc.kernel().measure_pair(body, top, bottom, PairQuantity::MinimumDistance);
            assert!(height.as_ref().is_ok_and(|height| (height.value - 20.0).abs() < 1e-9), "{name}: {height:?}");
            assert_eq!(read(&doc, body), expected, "{name} turned {about_y}, {about_x}");
        }
    }
}

/// A healed body is read from its healed faces, under the ids the window picks them by.
#[test]
fn a_healed_import_is_measured_and_read() {
    let doc = open("Healed", include_str!("../../../ci/fixtures/import/healed-and-tolerant.step"));
    for (_, body) in doc.model().live_bodies() {
        let kernel = doc.kernel();
        let topology = kernel.topology(body).unwrap();
        let face = |x: f64| topology.faces.iter().find(|f| f.normal == Some(Vec3::new(x, 0.0, 0.0))).unwrap().id;
        let (a, b) = (PairEndpoint::Face(face(1.0)), PairEndpoint::Face(face(-1.0)));
        let gap = kernel.measure_pair(body, a, b, PairQuantity::MinimumDistance).unwrap().value;
        // Both bodies are blocks, so their x sides are as far apart as the body is wide.
        let wide = topology.bbox.max.x - topology.bbox.min.x;
        assert!((gap - wide).abs() < 0.05, "{gap} of {wide}");
        kernel.recognise(body).unwrap();
        let carriers = kernel.face_carriers(body).unwrap();
        assert!(carriers.iter().all(|c| c.on_plane.is_some() && c.normal.is_some()), "{carriers:?}");
    }
}

/// A straight edge its file writes as a spline is the line its control points lie on.
#[test]
fn a_straight_spline_edge_of_an_import_has_a_direction() {
    let line = "#35=LINE('',#34,#33);";
    let spline = "#35=B_SPLINE_CURVE_WITH_KNOTS('',1,(#34,#9001),.UNSPECIFIED.,.F.,.F.,(2,2),(0.,16.),.UNSPECIFIED.);\n\
                  #9001=CARTESIAN_POINT('',(-10.,-8.,0.));";
    let source = include_str!("data/bored-block.step");
    assert!(source.contains(line));
    let doc = bored_block(&source.replace(line, spline));
    let (kernel, body) = (doc.kernel(), doc.display_body().unwrap());
    let edges = kernel.topology(body).unwrap().edges;
    let along = |x: f64| edges.iter().find(|e| e.midpoint.distance(Vec3::new(x, 0.0, 0.0)) < 1e-3).unwrap();
    assert_ne!(along(-10.0).curve, soliddraft_kernel_api::CurveKind::Line);
    let pair = [along(-10.0).id, along(10.0).id].map(PairEndpoint::Edge);
    let read = |quantity| kernel.measure_pair(body, pair[0], pair[1], quantity).unwrap();
    assert!(read(PairQuantity::DirectionAngle).value < 1e-9);
    let gap = read(PairQuantity::MinimumDistance);
    assert!((gap.value - 20.0).abs() < 1e-9 && gap.hi - gap.lo < 0.02, "{gap:?}");
    // It has a middle like any straight edge.
    let middle = kernel.edge_midpoint(body, along(-10.0).id).unwrap().coordinates.map(|c| c.value);
    assert!(Vec3::from(middle).distance(Vec3::new(-10.0, 0.0, 0.0)) < 1e-9, "{middle:?}");
}

/// A hole an imported part cannot take says its own reason. Moving a blind hole never helps, so
/// only a hole that is too near something is told to move.
#[test]
fn a_hole_refused_in_a_tolerant_part_says_the_cause_it_has() {
    let mut doc = bored_block(include_str!("data/bored-block.step"));
    let summary = tool(&mut doc, "feature", json!({ "name": "Import1" })).unwrap();
    let top = summary["faces"].as_array().unwrap().iter().find(|f| f["normal"] == json!([0.0, 0.0, 1.0])).unwrap();
    let mut refused = |more: Value| {
        let mut input = json!({ "face": top["name"], "points": [[7.0, 5.0, 6.0]], "diameter": 2.0 });
        input.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        let why = tool(&mut doc, "hole", input.clone()).expect_err(&input.to_string());
        soliddraft_app::geometry_message::for_user(&why)
    };
    let plain = "Only a plain through hole can be drilled in this imported body";
    let blind = refused(json!({ "depth": 3.0 }));
    assert!(blind.contains(plain) && !blind.contains("move it"), "{blind}");
    let near = refused(json!({ "diameter": 9.0 }));
    assert!(near.contains("too close to an edge or a corner") && near.contains("move it"), "{near}");
}

/// Moves the side facing +x out by 1 mm.
fn offset_side(doc: &mut Document) -> Result<(), String> {
    let body = doc.display_body().unwrap();
    let faces = doc.kernel().topology(body).unwrap().faces;
    let side = faces.iter().find(|f| f.normal == Some(Vec3::new(1.0, 0.0, 0.0))).unwrap();
    let face = doc.any_face_ref(side.id);
    let edit = DirectFaceOperation::Offset { distance: 1.0 };
    let command =
        Command::AddFeature(soliddraft_app::document::FeatureKind::DirectFace(DirectFaceFeature { face, edit }));
    doc.apply_form(command).map(|_| ()).map_err(|error| soliddraft_app::geometry_message::for_user(&error))
}

fn drill(doc: &mut Document) {
    let summary = tool(doc, "feature", json!({ "name": "Import1" })).unwrap();
    let top = summary["faces"].as_array().unwrap().iter().find(|f| f["normal"] == json!([0.0, 0.0, 1.0])).unwrap();
    tool(doc, "hole", json!({ "face": top["name"], "points": [[7.0, 5.0, 6.0]], "diameter": 2.0 })).unwrap();
}

/// A face edit after a hole says where it goes instead.
#[test]
fn a_face_edit_after_a_hole_says_to_move_it() {
    let mut doc = bored_block(include_str!("data/bored-block.step"));
    drill(&mut doc);
    let features = doc.features.len();
    let refused = offset_side(&mut doc).unwrap_err();
    assert!(refused.contains("move the face edit above the hole"), "{refused}");
    assert_eq!(doc.features.len(), features);
}

/// The tolerance a face edit states stays with the part through a hole.
#[test]
fn a_hole_keeps_the_tolerance_of_a_face_edited_import() {
    let mut doc = bored_block(include_str!("data/bored-block.step"));
    offset_side(&mut doc).unwrap();
    let accuracy = |doc: &Document| doc.kernel().body_accuracy(doc.display_body().unwrap()).unwrap();
    let stated = BodyAccuracy::Approximate { tolerance_mm: "0.01".into() };
    assert_eq!(accuracy(&doc), stated);
    drill(&mut doc);
    assert_eq!(accuracy(&doc), stated);
}

#[test]
fn a_tool_refusal_says_which_format_to_use() {
    let mut state = soliddraft_app::state::AppState::new(bored_block(include_str!("data/bored-block.step")));
    let path = std::env::temp_dir().join(format!("soliddraft-tolerant-{}.igs", std::process::id()));
    let mut tools = soliddraft_app::app_tools::AppTools { state: &mut state };
    let out = tools.call("export_iges", json!({ "path": path }), &Caller::Mcp { client: "iges".into() });
    assert!(out.is_error && out.content.contains("export it as STEP"), "{}", out.content);
}

/// SolidDraft 0.11.2 saved this part: a box beside a stepped block read from a closed shell,
/// with a sketch on five of the block's twelve faces. That version ranked those faces by
/// their places as text (1, 10, 11, 12, 2, ...), and the file lists them out of number order.
#[test]
fn a_part_the_released_app_saved_keeps_its_references_on_the_same_faces() {
    let saved = include_bytes!("data/healed-shell-0.11.2.dwprt");
    let revision = soliddraft_document::manifest::Package::from_bytes(saved).unwrap();
    let revision = revision.manifest().unwrap().semantic_hash.clone();
    let folder = std::env::temp_dir().join(format!("soliddraft-saved-import-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("stepped.dwprt");
    std::fs::write(&path, saved).unwrap();
    let on_their_faces = |doc: &Document| {
        assert!(doc.features.iter().all(|f| f.status == soliddraft_app::document::FeatureStatus::Ok));
        let refs = doc.model().stored_face_refs();
        assert_eq!(refs.len(), 5);
        for (owner, face) in refs {
            let named = doc.faces.iter().find(|named| {
                soliddraft_model::FeatureId(named.feature as u32) == face.feature
                    && face.label == format!("Import2 · {}", named.label)
            });
            let named = named.expect("the face has its name");
            let (now, was) = (named.centroid, face.fingerprint.centroid);
            let apart = [now.x as f64 - was.x, now.y as f64 - was.y, now.z as f64 - was.z];
            let apart = apart.iter().map(|d| d * d).sum::<f64>().sqrt();
            assert!(apart < 0.02 && (named.area - face.fingerprint.area).abs() < 0.1, "{owner}: {} moved", face.label);
        }
        assert_eq!(doc.model().semantic_hash(), revision, "nothing about the part changed");
    };

    let mut app = Harness::builder().build_eframe(|cc| {
        SolidDraftApp::new(cc, Document::new("Empty", soliddraft_app::startup::kernel()), Automation::default())
    });
    app.state_mut().state.push(AppAction::Open(Some(path.clone())));
    app.run_steps(4);
    let state = &mut app.state_mut().state;
    on_their_faces(&state.doc);
    let note = state.note.as_ref().unwrap();
    assert!(note.report && note.text.contains("was saved by another version of SolidDraft"), "{}", note.text);
    assert!(report::rows(&state.doc, &[]).iter().all(|row| row.why.contains("another version of SolidDraft")));

    // Saved again, the part holds the short record and has nothing left to say.
    soliddraft_app::file::save(&mut state.doc, &path).unwrap();
    let again = soliddraft_app::file::open(&path, soliddraft_app::startup::kernel(), None).unwrap();
    on_their_faces(&again);
    assert!(again.model().import_notes().is_empty());
    assert!(!again.model().part_json().contains("checked:"));
    drop(app);
    std::fs::remove_dir_all(folder).unwrap();
}

/// SolidDraft 0.11.2 saved this part and could not open it again: two imported bodies, with
/// planes on eight of their faces, and a configuration added before the part was first
/// reopened. That version kept what it read of the file in one copy of the features only.
#[test]
fn a_configured_part_the_released_app_could_not_reopen_opens_whole() {
    let saved = include_bytes!("data/configured-import-0.11.2.dwprt");
    let open = |bytes: &[u8]| {
        soliddraft_app::file::open_bytes("two.dwprt", bytes, soliddraft_app::startup::kernel(), None).unwrap()
    };
    let whole = |doc: &Document| {
        assert!(doc.features.iter().all(|f| f.status == soliddraft_app::document::FeatureStatus::Ok));
        assert_eq!((doc.features.len(), doc.model().live_bodies().len()), (10, 2));
        let refs = doc.model().stored_face_refs();
        assert_eq!(refs.len(), 8);
        for (owner, face) in refs {
            let named = doc.faces.iter().find(|named| {
                soliddraft_model::FeatureId(named.feature as u32) == face.feature
                    && face.label.ends_with(&format!(" · {}", named.label))
            });
            let (now, was) = (named.expect("the face has its name").centroid, face.fingerprint.centroid);
            let apart = Vec3::new(now.x.into(), now.y.into(), now.z.into()).distance(was);
            assert!(apart < 0.02, "{owner}: {} moved {apart} mm", face.label);
        }
    };
    let configuration = |doc: &Document| doc.model().active_configuration().cloned();
    let mut doc = open(saved);
    whole(&doc);
    assert!(configuration(&doc).is_some(), "the part opens in the configuration it was saved in");
    assert_eq!(doc.model().configuration_names().len(), 2);
    assert_eq!(doc.model().import_notes().len(), 2);

    // It saves and opens in either configuration, and has nothing left to say.
    doc = open(&doc.model().to_bytes().unwrap());
    whole(&doc);
    assert!(doc.model().import_notes().is_empty());
    doc.apply(Command::ActivateConfiguration { name: "Default".into() }).unwrap();
    whole(&doc);
    doc = open(&doc.model().to_bytes().unwrap());
    whole(&doc);
    assert_eq!((configuration(&doc), doc.model().configuration_names().len()), (None, 2));
}

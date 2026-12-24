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
use soliddraft_kernel_api::{BodyAccuracy, StepOptions};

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

/// Two bodies of one file share one copy of its evidence, in memory and in the part. A
/// part saved with a copy in each record still opens, and a reply leaves the evidence out
/// unless asked.
fn holds_the_evidence_once(doc: &Document) {
    let recorded: Vec<_> = doc
        .features
        .iter()
        .map(|f| doc.model().import_record(soliddraft_model::FeatureId(f.id as u32)).unwrap().tolerant.clone().unwrap())
        .collect();
    assert!(Arc::ptr_eq(&recorded[0].0, &recorded[1].0));
    let saved = doc.model().part_json();
    assert_eq!(saved.matches("\"native\"").count(), 1);
    assert!(saved.contains("soliddraft-part/14"));

    let mut inline: Value = serde_json::from_str(&saved).unwrap();
    let table = inline.as_object_mut().unwrap().remove("import_evidence").unwrap();
    inline["format"] = "soliddraft-part/3".into();
    for feature in inline["features"].as_array_mut().unwrap() {
        let record = &mut feature["kind"]["record"];
        let sha256 = record["source"]["sha256"].as_str().unwrap().to_owned();
        record["tolerant"] = table[&sha256].clone();
    }
    let kernel = soliddraft_app::startup::kernel();
    let before = soliddraft_model::Document::from_part_json(&inline.to_string(), kernel.clone()).unwrap();
    assert_eq!(before.part_json(), saved);

    let mut doc = Document::new("Replies", kernel);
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

/// A plate whose rounded corners meet its sides only to rounding. Proving exactly that it
/// does not cross itself takes far more than an edit may spend, so it opens approximate,
/// draws, and opens again from its saved part.
#[test]
fn a_part_whose_exact_proof_runs_long_still_opens_draws_and_reopens() {
    let plate = include_bytes!("data/rounded-plate.step");
    let mut doc = Document::new("Plate", soliddraft_app::startup::kernel());
    let preview = Preview::from_bytes(&doc, "rounded-plate.step", plate.to_vec()).unwrap();
    commit(&mut doc, &preview, &Review::default()).unwrap();
    let drawn = |doc: &Document| {
        let body = doc.display_body().expect("the plate has a body");
        assert_ne!(doc.kernel().body_accuracy(body).unwrap(), BodyAccuracy::Exact);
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
        let refused = tool(doc, "measure", json!({ "a": top, "b": side })).unwrap_err();
        assert!(!refused.contains("Coming soon"), "two faces at an angle have no gap: {refused}");
        // Work Catallax cannot do on such a body yet says that and no more, and changes nothing.
        let mirror = json!({ "plane": "right", "keep_original": false });
        let refused = tool(doc, "mirror", mirror).unwrap_err();
        assert!(refused.ends_with("Coming soon") && doc.features.len() == 1, "{refused}");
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
        (kernel.mass_properties(body).unwrap().volume, topology.faces.len(), topology.edges.len())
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
            .map(|(key, body)| (key, doc.kernel().mass_properties(body).unwrap().volume))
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
            assert!((doc.kernel().mass_properties(body).unwrap().volume - expected_volume).abs() < 1e-6);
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
            let after = reopened.kernel().mass_properties(body).unwrap().volume;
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
            assert!((doc.kernel().mass_properties(doc.display_body().unwrap()).unwrap().volume - 696.0).abs() < 1e-6);
            app.render().unwrap().save(root.join("certified-follow-on.png")).unwrap();
        }
    }
    if kept.is_none() {
        std::fs::remove_dir_all(root).unwrap();
    }
}

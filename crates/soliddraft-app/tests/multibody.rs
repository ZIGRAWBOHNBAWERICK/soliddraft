//! Several-body modelling through application commands and the Combine dialog.

#[path = "support/ui.rs"]
mod ribbon;

use egui_kittest::kittest::Queryable;
use soliddraft_app::document::{Command, Document, ExtrudeParams, FeatureStatus, ProfileKind, Selection};
use soliddraft_kernel_api::BooleanOp;

fn block(doc: &mut Document, width: f64, depth: f64) -> u64 {
    doc.apply(Command::AddExtrude {
        params: ExtrudeParams { profile: ProfileKind::Rectangle { width, height: 10.0 }, depth, ..Default::default() },
        via_assistant: false,
    })
    .unwrap()
    .unwrap()
}

fn pair() -> Document {
    let mut doc = Document::new("Several bodies", soliddraft_app::startup::kernel());
    block(&mut doc, 10.0, 10.0);
    doc.new_body();
    block(&mut doc, 20.0, 5.0);
    doc
}

fn volume(doc: &Document, key: u32) -> f64 {
    let body = doc.model().live_bodies().into_iter().find(|(body, _)| *body == key).unwrap().1;
    doc.kernel().mass_properties(body).unwrap().volume.without_mark()
}

#[test]
fn editing_combine_refuses_export_until_the_dialog_is_finished() {
    use soliddraft_app::state::AppAction;
    use soliddraft_exchange::Format;

    let case = ribbon::case("combine-export-gate");
    let mut doc = pair();
    let id = doc.combine(0, 1, BooleanOp::Union).unwrap().unwrap();
    let name = doc.feature(id).unwrap().name.clone();
    let mut app = ribbon::app(doc);
    case.run(&mut app, |app| {
        assert!(!app.state().state.export_part(Format::Stl).unwrap().bytes.is_empty());
        app.state_mut().state.push(AppAction::Editor(soliddraft_app::app::EditorAction::EditFeature(id)));
        app.run_steps(8);
        assert!(app.state().state.editor.is_none());
        assert!(app.state().state.doc.combine_form.is_some());
        app.render().unwrap();
        let error = app.state().state.export_part(Format::Stl).expect_err("the live Combine dialog gates export");
        assert!(error.contains("Finish or cancel"), "{error}");
        assert!(app.query_all_by_label(&format!("{name} status: Working")).next().is_some());
        let path = case.path("part.stl");
        std::fs::write(&path, b"previous export").unwrap();
        app.state_mut().state.push(AppAction::Export { format: Format::Stl, path: Some(path.clone()) });
        app.run_steps(8);
        assert_eq!(std::fs::read(&path).unwrap(), b"previous export");
        assert!(app.state().state.note.as_ref().unwrap().text.contains("Finish or cancel"));
        app.get_by_label("Combine bodies").get_by_label("Combine").click();
        app.run_steps(8);
        assert!(app.state().state.doc.combine_form.is_none());
        assert!(!app.state().state.export_part(Format::Stl).unwrap().bytes.is_empty());
        assert!(app.query_all_by_label_contains(&format!("{name} status:")).next().is_none());
    });
}

fn assert_picks(doc: &Document) {
    for face in &doc.faces {
        let pick = doc.pick_of_face(face.id).expect("each visible face can be picked");
        assert!(matches!(doc.pick(pick), Some(soliddraft_app::document::PickEntry::Face(_, id)) if id == face.id));
    }
}

#[test]
fn selecting_a_body_or_its_face_targets_only_that_body_and_reopens() {
    let mut doc = pair();
    assert_eq!(doc.meshes.len(), 2);
    assert_picks(&doc);
    let first = doc.model().live_bodies()[0].1;
    let first_face = doc.kernel().topology(first).unwrap().faces[0].id;
    doc.target_selection(Some(Selection::Face(first_face)));
    assert_eq!(doc.active_body, 0);
    doc.select_body(1);
    let id = doc.features[1].id;
    let mut params = match &doc.features[1].kind {
        soliddraft_app::document::FeatureKind::Extrude(params) => params.clone(),
        _ => panic!("extrusion"),
    };
    params.depth = 6.0;
    doc.apply(Command::EditExtrude { id, params }).unwrap();
    assert_eq!(doc.model().live_bodies()[0].1, first);
    assert!((volume(&doc, 1) - 1200.0).abs() < 1e-6);
    assert_eq!(doc.features[1].body_key, 1);
    let saved = doc.model().to_bytes().unwrap();
    let back = Document::from_model(
        soliddraft_model::Document::from_bytes(&saved, soliddraft_app::startup::kernel()).unwrap(),
    );
    assert_eq!(back.meshes.len(), 2);
    assert!((volume(&back, 0) - 1000.0).abs() < 1e-6);
    assert!((volume(&back, 1) - 1200.0).abs() < 1e-6);
    assert_picks(&back);
}

#[test]
fn combine_checks_refusals_before_changing_geometry_or_history() {
    let mut doc = pair();
    let before = doc.model().truth();
    let depth = doc.model().undo_depth();
    assert_eq!(doc.combine(0, 0, BooleanOp::Union).unwrap_err(), "Choose two different bodies to combine.");
    assert_eq!(doc.combine(0, 7, BooleanOp::Union).unwrap_err(), "Combine needs two available solid bodies.");
    let mut empty = Document::new("Empty result", soliddraft_app::startup::kernel());
    block(&mut empty, 10.0, 5.0);
    empty.new_body();
    block(&mut empty, 20.0, 10.0);
    let empty_truth = empty.model().truth();
    let empty_depth = empty.model().undo_depth();
    // The target is entirely inside the tool, so subtraction leaves no solid.
    let error = empty.combine(0, 1, BooleanOp::Subtract).unwrap_err();
    assert_eq!(error, "This combine would leave no solid body.");
    assert_eq!(empty.model().truth(), empty_truth);
    assert_eq!(empty.model().undo_depth(), empty_depth);
    assert_eq!(doc.model().truth(), before);
    assert_eq!(doc.model().undo_depth(), depth);
    assert_eq!(empty.meshes.len(), 2);
}

#[test]
fn every_boolean_is_one_undo_step_and_its_operation_can_be_edited() {
    for (operation, expected) in
        [(BooleanOp::Union, 1500.0), (BooleanOp::Subtract, 500.0), (BooleanOp::Intersect, 500.0)]
    {
        let mut doc = pair();
        let depth = doc.model().undo_depth();
        let id = doc.combine(0, 1, operation).unwrap().unwrap();
        assert_eq!(doc.model().undo_depth(), depth + 1);
        assert_eq!(doc.features.last().unwrap().status, FeatureStatus::Ok);
        assert_eq!(doc.meshes.len(), 1);
        assert!((volume(&doc, 0) - expected).abs() < 1e-6);
        doc.undo().unwrap();
        assert_eq!(doc.meshes.len(), 2);
        assert_picks(&doc);
        doc.redo().unwrap();
        doc.edit_combine(id, 1, BooleanOp::Union).unwrap();
        assert!((volume(&doc, 0) - 1500.0).abs() < 1e-6);
    }
}

#[test]
fn new_body_and_combine_are_available_in_the_application() {
    use egui::{Key, Modifiers, accesskit::Role};
    use soliddraft_app::state::AppAction;

    let case = ribbon::case("multibody-combine");
    let mut doc = Document::new("Several bodies", soliddraft_app::startup::kernel());
    block(&mut doc, 10.0, 10.0);
    let mut app = ribbon::app(doc);
    case.run(&mut app, |app| {
        ribbon::run_command(app, "new_body");
        assert_eq!(app.state().state.doc.active_body, 1);
        block(&mut app.state_mut().state.doc, 20.0, 5.0);
        app.run_steps(8);
        assert_eq!(app.state().state.doc.meshes.len(), 2);
        assert_picks(&app.state().state.doc);
        app.state_mut().state.show_tree(true);
        app.run_steps(8);
        assert!(app.query_by_label("Solid Bodies (2)").is_some());
        app.get_by_label("Body 1").click();
        app.run_steps(4);
        assert_eq!(app.state().state.doc.active_body, 0);
        app.get_by_label("Body 2").click();
        app.run_steps(4);
        assert_eq!(app.state().state.doc.active_body, 1);
        let selected = app.state().state.doc.features[1].id;
        assert!(!app.state().state.viewport.dimensions.is_empty());
        assert!(
            app.state().state.viewport.dimensions.iter().all(|dimension| dimension.target
                == soliddraft_app::viewport::dimensions::DimensionTarget::Feature(selected))
        );
        app.key_press(Key::F2);
        app.run_steps(4);
        app.key_press_modifiers(Modifiers::COMMAND, Key::A);
        app.get_by_role_and_label(Role::TextInput, "Body name").type_text("Flange");
        app.key_press(Key::Enter);
        app.run_steps(6);
        assert!(app.query_by_role_and_label(Role::Button, "Flange").is_some());
        app.get_by_label("Hide Body 1").click();
        app.run_steps(4);
        let visible = soliddraft_app::tree_visibility::visible(&app.state().state);
        assert!(visible.body, "the selected flange stays visible");
        assert_eq!(visible.hidden_bodies.len(), 1);
        case.frame(app, "two-bodies");

        let path = case.path("several-bodies.dwprt");
        app.state_mut().state.push(AppAction::SaveAs(Some(path.clone())));
        app.run_steps(8);
        assert!(path.is_file());
        app.state_mut().state.push(AppAction::Open(Some(path.clone())));
        app.run_steps(8);
        assert!(app.query_by_label("Solid Bodies (2)").is_some());
        assert!(app.query_by_label("Show Body 1").is_some(), "the first body opens hidden");
        app.get_by_role_and_label(Role::Button, "Flange").click();
        app.run_steps(4);
        ribbon::run_command(app, "combine");
        app.run_steps(4);
        app.get_by_label("Combine bodies").get_by_label("Combine").click();
        app.run_steps(8);
        assert_eq!(app.state().state.doc.model().live_bodies().len(), 1);
        assert!((volume(&app.state().state.doc, 1) - 1500.0).abs() < 1e-6);
        assert!(app.query_by_label("Solid Bodies (1)").is_some());
        assert!(app.query_by_role_and_label(Role::Button, "Flange").is_some());
        case.frame(app, "combined");
        ribbon::run_command(app, "undo");
        ribbon::until(app, "undo rebuild", |app| !app.state().state.doc.proof_pending());
        assert_eq!(app.state().state.doc.meshes.len(), 2);
        assert!(app.query_by_label("Show Body 1").is_some(), "undo restores the consumed body hidden");
        ribbon::run_command(app, "redo");
        ribbon::until(app, "redo rebuild", |app| !app.state().state.doc.proof_pending());
        let path = path.with_file_name("combined.dwprt");
        app.state_mut().state.push(AppAction::SaveAs(Some(path.clone())));
        app.run_steps(8);
        app.state_mut().state.push(AppAction::Open(Some(path)));
        app.run_steps(8);
        assert!(app.query_by_label("Solid Bodies (1)").is_some());
        app.get_by_role_and_label(Role::Button, "Flange").click();
        app.run_steps(4);
        let doc = &mut app.state_mut().state.doc;
        let later = block(doc, 10.0, 12.0);
        assert_eq!(doc.feature(later).unwrap().status, FeatureStatus::Ok);
        assert_eq!(doc.feature(later).unwrap().body_key, 1);
        assert!((volume(doc, 1) - 1700.0).abs() < 1e-6);
    });
}

fn settle(doc: &mut Document) {
    let start = std::time::Instant::now();
    while doc.proof_pending() {
        assert!(start.elapsed() < std::time::Duration::from_secs(120), "background proof timed out");
        doc.poll_proof();
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

#[test]
fn background_edits_and_failures_keep_the_whole_scene_and_its_picks() {
    let mut doc = pair();
    let id = doc.features[0].id;
    doc.select_body(0);
    let mut params = match &doc.features[0].kind {
        soliddraft_app::document::FeatureKind::Extrude(params) => params.clone(),
        _ => panic!("extrusion"),
    };
    params.depth = 12.0;
    doc.apply_interactive(Command::EditExtrude { id, params: params.clone() }).unwrap();
    settle(&mut doc);
    assert_eq!(doc.meshes.len(), 2);
    assert!((volume(&doc, 0) - 1200.0).abs() < 1e-6);
    assert_picks(&doc);
    doc.new_body();
    block(&mut doc, 3.0, 2.0);
    doc.combine(0, 1, BooleanOp::Subtract).unwrap();
    assert_eq!(doc.meshes.len(), 2);
    let meshes = doc.meshes.clone();
    // Shrinking the target below its tool makes the existing Combine leave no solid. The scene
    // shows the bodies as they are without it: the lower target, its tool and the other body.
    params.depth = 4.0;
    doc.apply_interactive(Command::EditExtrude { id, params }).unwrap();
    settle(&mut doc);
    assert_eq!(doc.meshes.len(), 3);
    assert!((volume(&doc, 0) - 400.0).abs() < 1e-6);
    assert!(doc.view_notice().is_some_and(|said| said.contains("needs repair")));
    assert_picks(&doc);
    doc.undo().unwrap();
    assert_eq!(doc.meshes, meshes, "undo brings back the scene as it was");
}

#[test]
fn suppressing_the_first_body_removes_it_when_the_last_body_is_unchanged() {
    let mut doc = pair();
    let id = doc.features[0].id;
    for _ in 0..2 {
        doc.apply(Command::Suppress { id, suppressed: true }).unwrap();
        assert_eq!(doc.model().live_bodies().len(), 1);
        assert_eq!(doc.meshes.len(), 1);
        assert_eq!(doc.faces.len(), 6);
        doc.undo().unwrap();
        assert_eq!(doc.meshes.len(), 2);
        assert_picks(&doc);
    }
}

#[test]
fn export_writes_every_body_in_step_and_never_drops_one() {
    let mut doc = pair();
    // Two bodies may share a name; the products they leave as never share an id.
    doc.set_body_name(0, "Ring");
    doc.set_body_name(1, "Ring");
    let written = doc.model().export(soliddraft_exchange::Format::Step).unwrap();
    let step = String::from_utf8(written.bytes).unwrap();
    assert_eq!(step.matches("MANIFOLD_SOLID_BREP").count(), 2);
    for product in ["'Several bodies Ring','Ring'", "'Several bodies Ring 2','Ring'"] {
        assert!(step.contains(product), "{product}: {step}");
    }
    let soliddraft_exchange::Report::Step(report) = written.report else { panic!("not a STEP report") };
    assert_eq!((report.solids, report.faces), (2, 12));
    // A mesh file holds every body too, each closed by itself.
    use soliddraft_exchange::{Format, Report};
    for format in [Format::Stl, Format::ThreeMf, Format::Obj] {
        let written = doc.model().export_at(format, Some(0.01)).unwrap();
        let Report::Mesh(report) = written.report else { panic!("not a mesh report") };
        assert_eq!((report.triangles, report.closed), (24, true), "{format:?}");
        if format == Format::Stl {
            assert_eq!(written.bytes.len(), 84 + 50 * 24);
        }
    }
}

#[test]
fn a_new_body_can_start_on_an_existing_bodys_face_without_joining_it() {
    let mut doc = Document::new("Face-based body", soliddraft_app::startup::kernel());
    block(&mut doc, 10.0, 10.0);
    let body = doc.display_body().unwrap();
    let face = doc.kernel().topology(body).unwrap().faces.into_iter().find(|f| f.centroid.z > 9.9).unwrap().id;
    let reference = doc.face_ref(face).unwrap();
    doc.new_body();
    doc.target_selection(Some(Selection::Face(face)));
    assert_eq!(doc.active_body, 1, "choosing a plane preserves the pending new body");
    let sketch = doc
        .apply(Command::AddSketch { plane: soliddraft_app::document::SketchPlane::Face { face: reference } })
        .unwrap()
        .unwrap();
    assert_eq!(doc.active_body, 1);
    let mut drawing = soliddraft_app::sketch::Sketch::new();
    drawing.rectangle(soliddraft_app::sketch::P2::ZERO, 5.0, 5.0).unwrap();
    doc.apply(Command::EditSketch { id: sketch, sketch: drawing }).unwrap();
    doc.apply(Command::AddExtrude {
        params: ExtrudeParams { sketch: Some(sketch), depth: 2.0, ..Default::default() },
        via_assistant: false,
    })
    .unwrap();
    assert_eq!(doc.meshes.len(), 2);
    assert!((volume(&doc, 0) - 1000.0).abs() < 1e-6);
    assert!((volume(&doc, 1) - 50.0).abs() < 1e-6);
    assert_eq!(doc.features.last().unwrap().body_key, 1);
}

#[test]
fn assemblies_and_drawings_show_both_bodies() {
    use soliddraft_assembly::source::{DisplaySource, KernelSource};
    let doc = pair();
    let bytes = doc.model().to_bytes().unwrap();
    let source = KernelSource::new(soliddraft_app::startup::kernel());
    let (mesh, _) = source.part_mesh(&bytes).unwrap();
    assert_eq!(mesh.triangle_count(), 24, "both rectangular solids are tessellated");
    assert_eq!(mesh.faces.len(), 12);
    let (cached, _) =
        soliddraft_model::display::read(&bytes, soliddraft_tessellation::Level::Standard).unwrap().unwrap();
    assert_eq!(cached, mesh, "the assembly can also load both bodies from the part's cache");
    let state = soliddraft_app::state::AppState::new(doc);
    assert!(soliddraft_app::commands::get("make_drawing").unwrap().is_enabled(&state));

    // The drawing of the part shows both blocks: 10 wide and 20 wide, on one centre.
    let session = soliddraft_app::drawing::create_drawing(&state, &soliddraft_app::drawing::NewDrawing::new()).unwrap();
    let context = soliddraft_app::drawing::part::PartContext::new(&state.doc).unwrap();
    assert_eq!((context.bodies.len(), context.topology.faces.len(), context.topology.edges.len()), (2, 12, 24));
    let faces: std::collections::HashSet<_> = context.topology.faces.iter().map(|face| face.id).collect();
    let edges: std::collections::HashSet<_> = context.topology.edges.iter().map(|edge| edge.id).collect();
    assert_eq!((faces.len(), edges.len()), (12, 24), "no two bodies share an id");
    let front = &session.doc.drawing.sheets[0].views[0].geometry;
    let mut across: Vec<f64> = front
        .curves
        .iter()
        .map(|curve| kurbo::Shape::bounding_box(&curve.path))
        .flat_map(|bounds| [bounds.x0, bounds.x1])
        .collect();
    across.sort_by(f64::total_cmp);
    across.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
    // The sides of both: the narrower block's between the wider's.
    assert_eq!(across.len(), 4, "{across:?}");
    assert!(((across[3] - across[0]) - 2.0 * (across[2] - across[1])).abs() < 1e-6, "{across:?}");
}

#[test]
fn a_drawing_of_a_part_shows_its_surface_bodies_too() {
    use soliddraft_app::import::{Preview, commit};
    let mut doc = Document::new("Solid and surface", soliddraft_app::startup::kernel());
    block(&mut doc, 10.0, 10.0);
    let surface = include_bytes!("data/surface-square.step").to_vec();
    let preview = Preview::from_bytes(&doc, "surface-square.step", surface).unwrap();
    commit(&mut doc, &preview).unwrap();
    assert_eq!(doc.model().live_bodies().len(), 2);
    let state = soliddraft_app::state::AppState::new(doc);
    let session = soliddraft_app::drawing::create_drawing(&state, &soliddraft_app::drawing::NewDrawing::new()).unwrap();
    let context = soliddraft_app::drawing::part::PartContext::new(&state.doc).unwrap();
    assert_eq!((context.bodies.len(), context.topology.faces.len()), (2, 7));
    // Every view is drawn, and keeps line work that an export takes.
    let views = &session.doc.drawing.sheets[0].views;
    assert!(views.iter().all(|view| !view.geometry.curves.is_empty() && view.has_saved_catallax_linework()));
}

#[test]
fn a_refused_first_feature_in_a_new_body_keeps_the_existing_body_visible() {
    let mut doc = Document::new("Refused new body", soliddraft_app::startup::kernel());
    block(&mut doc, 10.0, 10.0);
    let before = doc.meshes.clone();
    doc.new_body();
    let sketch = doc
        .apply(Command::AddSketch {
            plane: soliddraft_app::document::SketchPlane::Reference {
                plane: soliddraft_app::document::PlaneKind::Top,
                offset: 0.0,
            },
        })
        .unwrap()
        .unwrap();
    assert_eq!(doc.meshes, before, "an empty new body keeps existing geometry visible");
    let error = doc
        .apply(Command::AddExtrude {
            params: ExtrudeParams { sketch: Some(sketch), depth: 2.0, ..Default::default() },
            via_assistant: false,
        })
        .unwrap_err();
    assert!(error.contains("no closed region"), "{error}");
    assert_eq!(doc.meshes, before);
}

#[test]
fn a_body_context_menu_targets_the_body_that_was_clicked() {
    let case = ribbon::case("multibody-context-target");
    let mut app = ribbon::app(pair());
    app.state_mut().state.show_tree(true);
    app.state_mut().state.doc.select_body(1);
    app.run_steps(8);
    case.run(&mut app, |app| {
        let pos = app.get_by_label("Body 1").rect().center();
        for pressed in [true, false] {
            app.event(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Secondary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
            app.step();
        }
        app.run_steps(4);
        assert_eq!(app.state().state.doc.active_body, 0);
    });
}

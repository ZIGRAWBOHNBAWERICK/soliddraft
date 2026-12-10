//! The P1 bracket's manufacturing information in the part viewport, in the real app.
//!
//! With the panel's switch on, every item is drawn beside the face it is on: the bore's
//! fit, finish and position on the bore, datum A on the underside. Two views are saved,
//! one of the bore's three items from close by and one of everything from above. The part
//! is saved and opened again, and each view puts the camera back where it was and shows
//! its own items and no others. An item a view names that the part no longer has is listed
//! under the view and is not given to the item that took its place.
//!
//! The views as the viewport saved them then go through a STEP file: a new part opens
//! the file and has both views, each with its camera and the items the file draws in it.
//!
//! A second walk imports a bracket file and presses Update imported STEP in the panel:
//! with nothing changed it says so, and with a tolerance the file draws it says in full
//! why the file was not updated.
//!
//! Frames land under `target/ribbon-acceptance/ux-pmi-views/` and
//! `target/ribbon-acceptance/ux-pmi-step-update/`.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::vec2;
use egui_kittest::kittest::{NodeT, Queryable, by};
use glam::Vec3;
use serde_json::{Value, json};
use soliddraft_app::app_tools::AppTools;
use soliddraft_app::document::Document;
use soliddraft_app::pmi::overlay::ShownCallout;
use soliddraft_assistant::{Caller, tools::call_checked};
use soliddraft_kernel_api::{FaceId, SurfaceKind};

#[path = "support/bracket_pmi.rs"]
mod bracket;
#[path = "support/ui.rs"]
mod ribbon;

use ribbon::App;

const HANG_GUARD: Duration = Duration::from_secs(600);
const BORE_ITEMS: [&str; 3] = ["Bore diameter", "Bore finish", "Bore position"];
/// The items a STEP file draws a callout for.
const DRAWN: [&str; 7] =
    ["Datum A", "Datum B", "Datum C", "Bore diameter", "Bore finish", "Bore position", "Hole position"];

/// A part with nothing in it, on the kernel the bracket is built on.
fn empty(name: &str) -> Document {
    let mut state = bracket::state(name);
    let kernel = Arc::new(soliddraft_kernel_catallax::CatallaxKernel::new());
    std::mem::replace(&mut state.doc, Document::new("Empty", kernel))
}

fn import(app: &mut App, path: &std::path::Path) {
    let preview = tool(app, "preview_import", json!({ "path": path }));
    tool(app, "import_step", json!({"path": path, "decline": [], "preview_token": preview["token"]}));
    settle(app);
}

/// The bracket with its fourteen items, built and annotated through the tools.
fn annotated() -> Document {
    let mut state = bracket::state("P1 bracket");
    bracket::build(&mut state);
    bracket::annotate(&mut state);
    let kernel = Arc::new(soliddraft_kernel_catallax::CatallaxKernel::new());
    std::mem::replace(&mut state.doc, Document::new("Empty", kernel))
}

fn settle(app: &mut App) {
    let start = Instant::now();
    while app.state().state.doc.proof_pending() {
        assert!(start.elapsed() < HANG_GUARD, "still rebuilding");
        app.step();
    }
    app.run_steps(20);
}

fn tool(app: &mut App, name: &str, arguments: Value) -> Value {
    let caller = Caller::Mcp { client: "ux-pmi-views".into() };
    let out = call_checked(&mut AppTools { state: &mut app.state_mut().state }, name, arguments, &caller);
    assert!(!out.is_error, "{name}: {}", out.content);
    serde_json::from_str(&out.content).unwrap_or(Value::Null)
}

/// The one face of `surface` whose centroid is at `at`; `None` is any value.
fn face(app: &App, surface: SurfaceKind, at: [Option<f64>; 3]) -> FaceId {
    let found: Vec<FaceId> = app
        .state()
        .state
        .doc
        .faces
        .iter()
        .filter(|f| f.surface == surface)
        .filter(|f| {
            let c = [f.centroid.x, f.centroid.y, f.centroid.z].map(f64::from);
            at.iter().zip(c).all(|(want, have)| want.is_none_or(|want| (want - have).abs() < 1e-3))
        })
        .map(|f| f.id)
        .collect();
    assert_eq!(found.len(), 1, "one {surface:?} face at {at:?}, found {}", found.len());
    found[0]
}

fn callouts(app: &App) -> Vec<ShownCallout> {
    app.state().state.viewport.pmi_callouts.clone()
}

fn names(shown: &[ShownCallout]) -> BTreeSet<String> {
    shown.iter().map(|callout| callout.item.clone()).collect()
}

/// Every callout's leader ends on its own face: at the face's middle, or at a point of
/// the face's own mesh. It is drawn where that point is on screen.
fn on_their_faces(app: &App, shown: &[ShownCallout]) {
    let state = &app.state().state;
    for callout in shown {
        let named = state.doc.named_face(callout.face).expect("the callout's face is on the body");
        let centroid = Vec3::new(named.centroid.x, named.centroid.y, named.centroid.z);
        let pick = state.doc.pick_of_face(callout.face).expect("the face is drawn");
        let on_mesh = state.doc.meshes.values().any(|mesh| {
            mesh.positions
                .iter()
                .zip(&mesh.face_picks)
                .any(|(position, face)| *face == pick && (*position - callout.anchor).length() < 1e-4)
        });
        assert!(on_mesh || (callout.anchor - centroid).length() < 1e-4, "{} ends on its face", callout.item);
        let at = state.viewport.camera.project(callout.anchor, state.viewport.rect).expect("in front of the eye");
        assert!((callout.anchor_at - at).length() < 0.5, "{} is drawn at its face", callout.item);
        assert!(state.viewport.rect.contains_rect(callout.rect), "{} is inside the viewport", callout.item);
    }
}

fn clear_of_each_other(shown: &[ShownCallout]) {
    for (index, one) in shown.iter().enumerate() {
        for other in &shown[index + 1..] {
            assert!(!one.rect.intersects(other.rect), "{} and {} overlap", one.item, other.item);
        }
    }
}

/// Every text on screen: egui gives a label's words as its value.
fn texts(app: &App) -> Vec<String> {
    app.query_all(by())
        .flat_map(|n| {
            let node = n.accesskit_node();
            [node.label(), node.value()]
        })
        .flatten()
        .collect()
}

fn click_named(app: &mut App, label: &str) {
    let rect = app.get_by_label(label).rect();
    ribbon::click_at(app, rect.left_center() + vec2(9.0, 0.0));
    app.run_steps(6);
}

#[test]
fn the_bracket_shows_its_items_on_their_faces_and_keeps_two_views() {
    let case = ribbon::case("ux-pmi-views");
    let mut app = ribbon::app(annotated());
    settle(&mut app);
    case.run(&mut app, |app| {
        ribbon::switch_workspace(app, "inspect");
        ribbon::run_command(app, "manufacturing_information");
        ribbon::run_command(app, "view_isometric");
        ribbon::run_command(app, "zoom_fit");
        settle(app);
        assert!(callouts(app).is_empty(), "nothing is drawn until it is asked for");

        // The pane's switch draws every item beside the face it is on.
        ribbon::pmi_sections(app, &["Views"]);
        click_named(app, "Show in viewport");
        assert!(app.state().state.pmi.overlay, "the switch is on");
        settle(app);
        let shown = callouts(app);
        assert_eq!(shown.len(), 14, "{:?}", names(&shown));
        on_their_faces(app, &shown);
        let bore = face(app, SurfaceKind::Cylinder, [Some(30.0), Some(25.0), Some(7.5)]);
        let underside = face(app, SurfaceKind::Plane, [None, None, Some(0.0)]);
        let of =
            |name: &str| shown.iter().find(|callout| callout.item == name).unwrap_or_else(|| panic!("{name} is drawn"));
        for (name, text, on) in [
            ("Bore diameter", "\u{d8}8 H7", bore),
            ("Bore finish", "Ra 1.6", bore),
            ("Bore position", "Position \u{d8}0.05 A|B|C", bore),
            ("Datum A", "Datum A", underside),
            ("Flatness of A", "Flatness 0.05", underside),
        ] {
            assert_eq!((of(name).text.as_str(), of(name).face), (text, on), "{name}");
        }
        case.frame(app, "01-every-item-on-its-face");

        // The first view: the bore's three items, from close by. It is saved through the
        // tool with the pose it keeps.
        let pose = json!({"target": [30, 25, 7.5], "distance": 95, "yaw": -0.9, "pitch": 0.62,
                          "fov_y": 0.6632251, "orthographic": false});
        let saved_bore =
            tool(app, "pmi_views", json!({"action": "save", "name": "Bore", "items": BORE_ITEMS, "camera": pose}));
        assert_eq!(saved_bore["shown"], "Bore");
        assert_eq!(saved_bore["in_view"], json!(BORE_ITEMS));
        settle(app);
        let shown = callouts(app);
        assert_eq!(names(&shown), BORE_ITEMS.map(str::to_owned).into());
        on_their_faces(app, &shown);
        clear_of_each_other(&shown);
        assert!(shown.iter().all(|callout| callout.face == bore));
        case.frame(app, "02-view-bore");
        let f = bracket::faces(&app.state().state, 30.0);
        tool(
            app,
            "pmi_add",
            json!({"kind": "finish", "name": "Boss finish", "faces": [f.boss_top], "roughness": "Ra 0.8"}),
        );
        assert_eq!(tool(app, "pmi_views", json!({}))["in_view"], json!(BORE_ITEMS));
        settle(app);
        assert_eq!(names(&callouts(app)), BORE_ITEMS.map(str::to_owned).into());
        tool(app, "pmi_views", json!({"action": "save", "name": "Boss", "items": ["Boss finish"]}));
        tool(app, "undo", json!({}));
        assert_eq!(tool(app, "pmi_views", json!({}))["views"][1]["missing"], json!(["Boss finish"]));
        tool(app, "redo", json!({}));
        assert_eq!(tool(app, "pmi_views", json!({}))["in_view"], json!(["Boss finish"]));
        tool(app, "pmi_views", json!({"action": "remove", "name": "Boss"}));
        tool(app, "undo", json!({}));
        tool(app, "pmi_views", json!({"action": "show", "name": "Bore"}));

        // The second view: everything, from above, saved with the panel's own controls.
        ribbon::click_button(app, "Show all items", ribbon::window(app));
        ribbon::run_command(app, "view_top");
        ribbon::run_command(app, "zoom_fit");
        settle(app);
        // The view takes the first free name.
        ribbon::click_button(app, "Save view", ribbon::window(app));
        app.run_steps(6);
        let saved = app.state().state.doc.saved_views().to_vec();
        assert_eq!(saved.iter().map(|view| view.name.as_str()).collect::<Vec<_>>(), ["Bore", "View 1"]);
        assert_eq!(saved[0].visible_pmi_ids, BORE_ITEMS.map(str::to_owned).into());
        assert_eq!(saved[1].visible_pmi_ids.len(), 14);
        assert!((saved[0].camera.yaw + 0.9).abs() < 1e-6 && (saved[0].camera.distance - 95.0).abs() < 1e-4);
        assert!(saved[1].camera.pitch > 1.5, "the second view looks down: {:?}", saved[1].camera);
        assert_ne!(saved[0].camera, saved[1].camera);
        case.frame(app, "03-view-everything-from-above");
        // The views as the viewport saved them, into a STEP file for later.
        let step = case.path("bracket-views.step");
        let exported = tool(app, "export_step", json!({ "path": step }));
        assert_eq!(exported["manufacturing_information"]["views"][1]["drawn"], json!(DRAWN), "{exported}");

        // Saved and opened again, the part has both views as they were.
        let part = case.path("bracket-views.dwprt");
        tool(app, "save", json!({ "path": part }));
        tool(app, "pmi_views", json!({"action": "show", "name": "Bore"}));
        tool(app, "open", json!({ "path": part }));
        let reopened = tool(app, "pmi_views", json!({}));
        assert!(reopened["shown"].is_null());
        assert_eq!(reopened["in_view"].as_array().unwrap().len(), 14);
        tool(app, "pmi_views", json!({"action": "show", "name": "Bore"}));
        tool(app, "new_part", json!({}));
        let new_part = tool(app, "pmi_views", json!({}));
        assert!(new_part["shown"].is_null());
        assert_eq!(new_part["in_view"], json!([]));
        settle(app);
        assert!(app.state().state.doc.saved_views().is_empty());
        tool(app, "open", json!({ "path": part }));
        settle(app);
        assert_eq!(app.state().state.doc.saved_views(), saved.as_slice());

        // Each view, chosen in the panel, puts the camera back and shows its own items.
        for (view, frame) in saved.iter().zip(["04-reopened-bore", "05-reopened-everything"]) {
            click_named(app, &view.name);
            settle(app);
            let state = &app.state().state;
            assert_eq!(state.pmi.active_view.as_deref(), Some(view.name.as_str()));
            let camera = &state.viewport.camera;
            let kept = &view.camera;
            assert!((camera.target - Vec3::from_array(kept.target)).length() < 1e-4, "{}: target", view.name);
            for (now, then) in [(camera.distance, kept.distance), (camera.yaw, kept.yaw), (camera.pitch, kept.pitch)] {
                assert!((now - then).abs() < 1e-5, "{}: {now} is not {then}", view.name);
            }
            let shown = callouts(app);
            assert_eq!(names(&shown), view.visible_pmi_ids, "{}", view.name);
            on_their_faces(app, &shown);
            case.frame(app, frame);
        }

        // The finish is removed and another takes its place under a new name. The view
        // still names the old one, shows nothing for it and does not show the new one.
        tool(app, "pmi_remove", json!({"name": "Bore finish"}));
        let f = bracket::faces(&app.state().state, 30.0);
        let caller = Caller::Mcp { client: "ux-pmi-views".into() };
        let mut reuse = json!({"kind": "finish", "name": "Bore finish", "faces": [f.boss_top], "roughness": "Ra 0.8"});
        let add = call_checked(&mut AppTools { state: &mut app.state_mut().state }, "pmi_add", reuse.clone(), &caller);
        assert!(
            add.is_error && add.content.contains("The saved view `Bore` still names `Bore finish`."),
            "{}",
            add.content
        );
        tool(
            app,
            "pmi_add",
            json!({"kind": "finish", "name": "Bore roughness", "faces": [f.bore], "roughness": "Ra 0.8"}),
        );
        reuse["replaces"] = json!("Bore roughness");
        let rename = call_checked(&mut AppTools { state: &mut app.state_mut().state }, "pmi_add", reuse, &caller);
        assert!(
            rename.is_error && rename.content.contains("The saved view `Bore` still names `Bore finish`."),
            "{}",
            rename.content
        );
        let listed = tool(app, "pmi_views", json!({"action": "show", "name": "Bore"}));
        assert_eq!(listed["views"][0]["missing"], json!(["Bore finish"]), "{listed}");
        assert_eq!(listed["views"][0]["items"], json!(BORE_ITEMS));
        settle(app);
        assert_eq!(names(&callouts(app)), ["Bore diameter", "Bore position"].map(str::to_owned).into());
        assert!(texts(app).iter().any(|text| text == "Not in the part: Bore finish"), "the panel names the lost item");
        case.frame(app, "06-a-lost-item-is-not-replaced");

        // Undone twice, the finish is back under its own name and the view shows it again.
        tool(app, "undo", json!({}));
        tool(app, "undo", json!({}));
        tool(app, "pmi_views", json!({"action": "show", "name": "Bore"}));
        settle(app);
        assert_eq!(names(&callouts(app)), BORE_ITEMS.map(str::to_owned).into());

        // A new part opens the STEP file: both views are back, each with the camera the
        // viewport saved and the items the file draws in it, on their faces.
        tool(app, "new_part", json!({}));
        settle(app);
        import(app, &step);
        let back = app.state().state.doc.saved_views().to_vec();
        assert_eq!(back.iter().map(|view| view.name.as_str()).collect::<Vec<_>>(), ["Bore", "View 1"]);
        assert_eq!(back[0].visible_pmi_ids, BORE_ITEMS.map(str::to_owned).into());
        assert_eq!(back[1].visible_pmi_ids, DRAWN.map(str::to_owned).into());
        for (view, sent) in back.iter().zip(&saved) {
            let (now, then) = (view.camera, sent.camera);
            assert!((Vec3::from_array(now.target) - Vec3::from_array(then.target)).length() < 1e-3, "{}", view.name);
            for (now, then) in
                [(now.distance, then.distance), (now.yaw, then.yaw), (now.pitch, then.pitch), (now.fov_y, then.fov_y)]
            {
                assert!((now - then).abs() < 1e-4, "{}: {now} is not {then}", view.name);
            }
            assert_eq!(now.orthographic, then.orthographic, "{}", view.name);
        }
        click_named(app, "View 1");
        settle(app);
        let shown = callouts(app);
        assert_eq!(names(&shown), DRAWN.map(str::to_owned).into());
        on_their_faces(app, &shown);
        case.frame(app, "07-views-from-the-step-file");
    });
}

#[test]
fn the_panel_says_why_an_imported_file_cannot_take_a_change() {
    let case = ribbon::case("ux-pmi-step-update");
    // The bracket with its bore view, as a STEP file.
    let mut source = bracket::state("P1 bracket");
    bracket::build(&mut source);
    bracket::annotate(&mut source);
    let pose = json!({"target": [30, 25, 7.5], "distance": 95, "yaw": -0.9, "pitch": 0.62,
                      "fov_y": 0.6632251, "orthographic": false});
    bracket::call(
        &mut source,
        "pmi_views",
        json!({"action": "save", "name": "Bore", "items": BORE_ITEMS, "camera": pose}),
    );
    let step = case.path("p1-bracket-bore-view.step");
    bracket::call(&mut source, "export_step", json!({ "path": step }));

    let mut app = ribbon::app(empty("Received bracket"));
    settle(&mut app);
    import(&mut app, &step);
    case.run(&mut app, |app| {
        ribbon::switch_workspace(app, "inspect");
        ribbon::run_command(app, "manufacturing_information");
        ribbon::run_command(app, "view_isometric");
        ribbon::run_command(app, "zoom_fit");
        settle(app);
        ribbon::pmi_sections(app, &["Items"]);
        assert!(
            texts(app).iter().any(|text| text == "Imported from p1-bracket-bore-view.step"),
            "the panel names the file"
        );

        // Nothing changed: the panel says there is nothing to write.
        ribbon::click_button(app, "Update imported STEP", ribbon::window(app));
        app.run_steps(6);
        let nothing = "The part states what p1-bracket-bore-view.step states. There is nothing to write.";
        assert!(texts(app).iter().any(|text| text == nothing), "{:?}", app.state().state.pmi.imported);
        case.frame(app, "01-nothing-to-write");

        // The bore's position is tightened. The file draws it, so the file cannot take
        // the new value: the panel says so in full, and what to do instead.
        let f = bracket::faces(&app.state().state, 30.0);
        tool(
            app,
            "pmi_add",
            json!({"kind": "tolerance", "name": "Bore position", "characteristic": "position", "value": "0.02",
                   "diameter_zone": true, "datums": ["A", "B", "C"], "faces": [f.bore], "replaces": "Bore position"}),
        );
        settle(app);
        assert!(!texts(app).iter().any(|text| text == nothing), "what was said of the part as it was is gone");
        ribbon::click_button(app, "Update imported STEP", ribbon::window(app));
        app.run_steps(6);
        let said = texts(app)
            .into_iter()
            .find(|text| text.starts_with("The imported file was not updated."))
            .expect("the panel says why the file was not updated");
        // The reason names a drawing the file has on the bore's face.
        assert!(
            said.contains("Bore position was not written into the imported file: the file's drawing of Bore ")
                && said.contains("is tied to this tolerance or to its face and may still show the old value")
                && said.contains("Export a new STEP file instead."),
            "{said}"
        );
        case.frame(app, "02-refused-with-the-reason");
    });
}

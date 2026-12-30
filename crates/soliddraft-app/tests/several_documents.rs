//! Two parts, two assemblies of them and two drawings of those are open side by side, each in a tab of
//! its own. They are edited in turn through their tabs, undone, saved, closed and opened again, and
//! an app that is killed with all of them unsaved offers every one at the next start.

use egui::{Key, Modifiers};
use egui_kittest::kittest::Queryable;
use serde_json::{Value, json};
use soliddraft_app::app_tools::AppTools;
use soliddraft_app::state::AppAction;
use soliddraft_app::tabs;
use soliddraft_assistant::Caller;
use soliddraft_assistant::tools::call_checked;
use soliddraft_document::{AutosavePolicy, DocKind};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[path = "support/ui.rs"]
mod ribbon;

use ribbon::App;

/// The variable that turns this test binary into the app that is killed.
const CHILD: &str = "SOLIDDRAFT_SEVERAL_DOCUMENTS_DIR";
const TITLES: [&str; 6] =
    ["left.dwprt", "left-rig.dwasm", "left-sheet.dwdrw", "right.dwprt", "right-rig.dwasm", "right-sheet.dwdrw"];

fn asked(app: &mut App, name: &str, input: Value) -> Result<Value, String> {
    let state = &mut app.state_mut().state;
    let out = call_checked(&mut AppTools { state }, name, input, &Caller::Mcp { client: "test".into() });
    settle(app);
    if out.is_error { Err(out.content) } else { Ok(serde_json::from_str(&out.content).unwrap_or(Value::Null)) }
}

fn tool(app: &mut App, name: &str, input: Value) -> Value {
    asked(app, name, input).unwrap_or_else(|why| panic!("{name}: {why}"))
}

fn push(app: &mut App, action: AppAction) {
    app.state_mut().state.push(action);
    settle(app);
}

fn settle(app: &mut App) {
    app.run_steps(4);
    ribbon::until(app, "the documents rest", |app| {
        let state = &app.state().state;
        !state.doc.proof_pending()
            && state.assembly.opening.is_empty()
            && state.assembly.drawing_job.is_none()
            && state.assembly.session.as_ref().is_none_or(|s| !s.doc.is_loading() && !s.doc.check_pending())
    });
    app.run_steps(4);
}

/// The titles of the tabs, those with unsaved work marked, and the one in front.
fn shown(app: &App) -> (Vec<String>, String) {
    let tabs = tabs::list(&app.state().state);
    let front = tabs.iter().find(|tab| tab.in_front).expect("a tab is in front").title.clone();
    (tabs.iter().map(|tab| format!("{}{}", tab.title, if tab.unsaved { " *" } else { "" })).collect(), front)
}

fn marked(unsaved: &[&str]) -> Vec<String> {
    TITLES.map(|title| format!("{title}{}", if unsaved.contains(&title) { " *" } else { "" })).to_vec()
}

/// A saved part of this width in a new tab, a saved assembly of it and a saved drawing of that.
/// Returns the assembly as it is drawn.
fn set(app: &mut App, dir: &Path, name: &str, width: f64) -> Vec<u8> {
    push(app, AppAction::NewPart);
    let shape = json!({ "shape": "rectangle", "center": [0, 0, 0], "width": width, "height": 20 });
    tool(app, "sketch", json!({ "plane": "top", "shapes": [shape] }));
    tool(app, "extrude", json!({ "sketch": "Sketch1", "depth": 10, "flip": false }));
    tool(app, "save", json!({ "path": dir.join(format!("{name}.dwprt")) }));
    tool(app, "make_assembly", json!({}));
    tool(app, "assembly_save", json!({ "path": dir.join(format!("{name}-rig.dwasm")) }));
    let drawn = view(app);
    tool(app, "assembly_make_drawing", json!({}));
    tool(app, "drawing_save", json!({ "path": dir.join(format!("{name}-sheet.dwdrw")) }));
    drawn
}

fn both(app: &mut App, dir: &Path) -> [Vec<u8>; 2] {
    [set(app, dir, "left", 40.0), set(app, dir, "right", 60.0)]
}

/// The middle of the window as it is drawn.
fn view(app: &mut App) -> Vec<u8> {
    // The camera comes to rest first.
    app.run_steps(90);
    image::imageops::crop_imm(&app.render().expect("the window draws"), 330, 180, 1000, 600).to_image().into_raw()
}

/// The share of two pictures that differs.
fn differs(a: &[u8], b: &[u8]) -> f64 {
    let off = a.chunks(4).zip(b.chunks(4)).filter(|(a, b)| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > 16)).count();
    off as f64 / (a.len() / 4) as f64
}

/// Changes the document in front.
fn change(app: &mut App, dir: &Path, title: &str) {
    if title.ends_with("dwprt") {
        tool(app, "edit_extrude", json!({ "feature": "Boss-Extrude1", "depth": 14, "flip": false }));
    } else if title.ends_with("dwasm") {
        let part = dir.join(title.replace("-rig.dwasm", ".dwprt"));
        let at = json!({ "translation": [0, 60, 0] });
        tool(app, "insert_component", json!({ "paths": [part], "placement": at }));
    } else {
        tool(app, "drawing_add_sheet", json!({}));
    }
}

/// How many components the assembly in hand has, and how many sheets the drawing.
fn sizes(app: &App) -> (usize, usize) {
    let state = &app.state().state;
    let components = state.assembly.session.as_ref().map_or(0, |s| s.doc.assembly().components.len());
    (components, state.drawing.session.as_ref().map_or(0, |s| s.doc.drawing.sheets.len()))
}

#[test]
fn every_assembly_and_drawing_has_a_tab_of_its_own() {
    let case = ribbon::case("several-documents");
    let mut app = ribbon::app(ribbon::blank());
    case.run(&mut app, |app| {
        let dir = case.path("files");
        std::fs::create_dir_all(&dir).unwrap();
        // Parts go to the graphics card once, so every frame is drawn here.
        let drawn = ribbon::render_steps::rendered(app, |app| both(app, &dir));
        assert_eq!(shown(app), (marked(&[]), "right-sheet.dwdrw".into()));
        case.frame(app, "six-tabs");
        let button = |app: &App, name| app.get_by_role_and_label(egui::accesskit::Role::Button, name).rect();
        assert!(button(app, "New tab").right() < button(app, "Donate").left(), "six tabs leave room for a new one");
        // Each view shows its own assembly again, however often the tab changes.
        assert!(differs(&drawn[0], &drawn[1]) > 0.01, "the two assemblies look different");
        for (title, before) in ["left-rig.dwasm", "right-rig.dwasm", "left-rig.dwasm"].iter().zip([0, 1, 0]) {
            let again = ribbon::render_steps::rendered(app, |app| {
                go_to(app, title);
                settle(app);
                view(app)
            });
            let off = differs(&again, &drawn[before]);
            assert!(off < 0.002, "{title} differs in {off} of its view");
        }

        // Each is edited in its tab, and no other changes with it.
        let mut unsaved = Vec::new();
        for title in ["left-rig.dwasm", "right-sheet.dwdrw", "right-rig.dwasm", "left-sheet.dwdrw"] {
            go_to(app, title);
            settle(app);
            assert_eq!(shown(app), (marked(&unsaved), title.into()));
            change(app, &dir, title);
            unsaved.push(title);
            assert_eq!(shown(app), (marked(&unsaved), title.into()));
        }
        case.frame(app, "edited");

        // Undo takes back the edit of the one in front, and redo brings that back.
        go_to(app, "left-rig.dwasm");
        app.key_press_modifiers(Modifiers::COMMAND, Key::Z);
        settle(app);
        assert_eq!(sizes(app).0, 1);
        go_to(app, "right-rig.dwasm");
        assert_eq!(sizes(app).0, 2, "the other assembly kept its edit");
        go_to(app, "left-rig.dwasm");
        app.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z);
        settle(app);
        assert_eq!(sizes(app).0, 2);

        // A drawing shows its own assembly, whichever was looked at last.
        go_to(app, "right-sheet.dwdrw");
        settle(app);
        let state = &app.state().state;
        let drawn = state.drawing.session.as_ref().unwrap().doc.drawing.model.id;
        assert_eq!(state.assembly.session.as_ref().map(|s| s.doc.id()), drawn);

        // Ctrl+S saves the one in front and no other.
        for title in ["left-rig.dwasm", "right-rig.dwasm", "left-sheet.dwdrw", "right-sheet.dwdrw"] {
            go_to(app, title);
            settle(app);
            app.key_press_modifiers(Modifiers::COMMAND, Key::S);
            settle(app);
            unsaved.retain(|other| *other != title);
            assert_eq!(shown(app).0, marked(&unsaved));
        }

        // A tool for "the assembly" does not guess between two.
        go_to(app, "left.dwprt");
        settle(app);
        let which = asked(app, "assembly_update", json!({})).unwrap_err();
        assert!(which.contains("left-rig.dwasm") && which.contains("right-rig.dwasm"), "{which}");
        tool(app, "show_document", json!({ "name": "right-rig" }));
        assert_eq!(shown(app).1, "right-rig.dwasm");

        // A file that is open is gone to, however it is asked for.
        push(app, AppAction::Open(Some(dir.join("left-rig.dwasm"))));
        assert_eq!(shown(app), (marked(&[]), "left-rig.dwasm".into()));
        push(app, AppAction::Open(Some(dir.join("right-sheet.dwdrw"))));
        assert_eq!(shown(app), (marked(&[]), "right-sheet.dwdrw".into()));

        // A part changed in its tab reaches the assembly in another one, which says so.
        go_to(app, "left.dwprt");
        settle(app);
        change(app, &dir, "left.dwprt");
        go_to(app, "left-rig.dwasm");
        settle(app);
        let of = soliddraft_app::behind::Shown::Assembly;
        let behind = |app: &App| soliddraft_app::behind::notice(&app.state().state, of).map(|n| n.text());
        assert_eq!(behind(app).as_deref(), Some("left has changed. The assembly shows it as it was."));
        go_to(app, "right-rig.dwasm");
        settle(app);
        assert_eq!(behind(app), None, "the other assembly does not place it");

        // Closing one asks about its own changes, and leaves the others where they are.
        change(app, &dir, "right-rig.dwasm");
        close(app, "right-rig.dwasm");
        assert!(app.query_by_label("Save changes to right-rig.dwasm?").is_some());
        app.get_by_role_and_label(egui::accesskit::Role::Button, "Discard").click();
        settle(app);
        close(app, "right-sheet.dwdrw");
        close(app, "left-sheet.dwdrw");
        let (left, _) = shown(app);
        assert_eq!(left, ["left.dwprt *", "left-rig.dwasm", "right.dwprt"]);

        // They come back from their files as they were saved.
        for name in ["right-rig.dwasm", "right-sheet.dwdrw", "left-sheet.dwdrw"] {
            push(app, AppAction::Open(Some(dir.join(name))));
            assert_eq!(shown(app).1, name);
        }
        assert_eq!(shown(app).0.len(), 6);
        assert_eq!(sizes(app).1, 2);
        go_to(app, "right-rig.dwasm");
        settle(app);
        assert_eq!(sizes(app).0, 3 - 1, "the discarded part is gone");
    });
}

/// Clicks a tab, which goes by its whole name also where that is cut short.
fn go_to(app: &mut App, title: &str) {
    let named = app.query_all_by_role_and_label(egui::accesskit::Role::Button, title);
    let bar = ribbon::window(app).top() + 36.0;
    let at = named.map(|tab| tab.rect().center()).find(|at| at.y < bar).expect("the tab");
    ribbon::click_at(app, at);
    app.run_steps(4);
}

fn close(app: &mut App, title: &str) {
    let rect = app.get_by_role_and_label(egui::accesskit::Role::Button, &format!("Close {title}")).rect();
    ribbon::click_at(app, rect.center());
    settle(app);
}

/// The app this test kills: it has all six open with changes in no file. Does nothing unless the
/// parent test started it.
#[test]
fn killed_app_holds_six_unsaved_documents() {
    let Some(dir) = std::env::var_os(CHILD).map(PathBuf::from) else { return };
    soliddraft_app::file::set_config_dir(Some(dir.join("config")));
    let mut app = ribbon::app(ribbon::blank());
    let policy = AutosavePolicy { enabled: true, interval_seconds: 1, edits: 1 };
    app.state_mut().start_recovery(&dir.join("recovery"), policy);
    both(&mut app, &dir);
    for title in TITLES {
        go_to(&mut app, title);
        settle(&mut app);
        change(&mut app, &dir, title);
    }
    loop {
        app.run_steps(3);
        if copies(&dir.join("recovery")) == TITLES.len() && !dir.join("ready").exists() {
            std::fs::write(dir.join("ready"), b"").unwrap();
        }
        std::thread::sleep(Duration::from_millis(30));
    }
}

fn copies(root: &Path) -> usize {
    let folders = std::fs::read_dir(root).into_iter().flatten().flatten().map(|entry| entry.path());
    folders.map(|folder| soliddraft_document::recovery::scan(&folder).copies.len()).sum()
}

#[test]
fn a_killed_app_offers_every_open_document() {
    let case = ribbon::case("several-documents-killed");
    let dir = case.path("run");
    std::fs::create_dir_all(dir.join("config")).unwrap();
    let child = format!("{}::killed_app_holds_six_unsaved_documents", module_path!().split_once("::").unwrap().1);
    let mut killed = std::process::Command::new(std::env::current_exe().unwrap())
        .args([&child, "--exact", "--nocapture", "--test-threads=1"])
        .env(CHILD, &dir)
        .stdout(std::process::Stdio::null())
        .spawn()
        .expect("the app starts");
    let until = Instant::now() + Duration::from_secs(300);
    while !dir.join("ready").exists() {
        if let Some(status) = killed.try_wait().unwrap() {
            panic!("the app stopped by itself: {status}");
        }
        assert!(Instant::now() < until, "{} of six documents have a copy", copies(&dir.join("recovery")));
        std::thread::sleep(Duration::from_millis(50));
    }
    killed.kill().unwrap();
    assert!(!killed.wait().unwrap().success(), "it was killed, not ended");

    let mut app = ribbon::app(ribbon::blank());
    case.run(&mut app, |app| {
        let ctx = app.ctx.clone();
        app.state_mut().start_recovery(&dir.join("recovery"), AutosavePolicy::default());
        app.state_mut().show_start_page(&ctx);
        app.run_steps(6);
        // The window stays until each is restored.
        for _ in TITLES {
            app.query_all_by_label("Restore").next().expect("a document to restore").click();
            settle(app);
        }
        let recovery = app.state().state.recovery.as_ref().unwrap();
        assert!(recovery.offers.is_empty() && !recovery.show);
        let mut back: Vec<_> = tabs::list(&app.state().state);
        back.sort_by(|a, b| a.title.cmp(&b.title));
        assert!(back.iter().all(|tab| tab.unsaved), "what was in no file is still in none: {back:?}");
        let mut names = TITLES;
        names.sort();
        assert_eq!(back.iter().map(|tab| tab.title.as_str()).collect::<Vec<_>>(), names);
        for name in ["left", "right"] {
            go_to(app, &format!("{name}-rig.dwasm"));
            settle(app);
            assert_eq!(sizes(app).0, 2, "{name}: the part inserted last is there");
            go_to(app, &format!("{name}-sheet.dwdrw"));
            settle(app);
            assert_eq!(sizes(app).1, 2, "{name}: the sheet added last is there");
        }
        case.frame(app, "restored");
        assert_eq!(back.iter().filter(|tab| tab.kind == DocKind::Assembly).count(), 2);
    });
}

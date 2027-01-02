//! The start page, autosave and crash recovery in the real app on a real adapter, driven
//! as a user drives them: the start page lists the documents saved before with their
//! pictures and opens one on a click, its buttons make documents, Preferences sets the
//! autosave interval, and an app killed in the middle of editing offers its unsaved work
//! at the next start. The kill is real: the editing app is a child process of this test,
//! and it is ended with SIGKILL (TerminateProcess on Windows).
//!
//! Frames land under `target/ribbon-acceptance/<case>/`.

#[path = "support/ui.rs"]
mod ribbon;

use egui::vec2;
use egui_kittest::kittest::Queryable;
use ribbon::{App, app_at, blank, case, plate};
use soliddraft_app::assembly::{AssemblyAction, AssemblySession};
use soliddraft_app::document::{Command, Document, ExtrudeParams, PlaneKind, ProfileKind};
use soliddraft_app::drawing::DrawingAction;
use soliddraft_app::file;
use soliddraft_app::state::AppAction;
use soliddraft_assembly::{AssemblyDocument, KernelSource, OccurrenceIndex, Placement};
use soliddraft_document::{AutosavePolicy, DocKind};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const WINDOW: egui::Vec2 = vec2(1440.0, 900.0);

/// The variable that turns this test binary into the app that is killed.
const CHILD: &str = "SOLIDDRAFT_KILLED_APP_DIR";

fn block(depth: f64) -> Command {
    Command::AddExtrude {
        params: ExtrudeParams {
            sketch: None,
            profile: ProfileKind::Rectangle { width: 40.0, height: 30.0 },
            plane: PlaneKind::Top,
            depth,
            flip: false,
            end: Default::default(),
            draft: None,
            ..Default::default()
        },
        via_assistant: false,
    }
}

/// Shows the start page and waits for its recent list.
fn start_page(app: &mut App) {
    let ctx = app.ctx.clone();
    app.state_mut().show_start_page(&ctx);
    let until = Instant::now() + Duration::from_secs(30);
    while app.state().state.start.as_ref().is_some_and(|p| p.docs.is_none()) {
        assert!(Instant::now() < until, "the recent list is read");
        app.run_steps(2);
        std::thread::sleep(Duration::from_millis(20));
    }
    app.run_steps(4);
}

fn click(app: &mut App, label: &str) {
    app.get_by_label(label).click();
    app.run_steps(4);
}

fn texts(app: &App) -> Vec<String> {
    use egui_kittest::kittest::NodeT;
    app.query_all(egui_kittest::kittest::by())
        .flat_map(|n| [n.accesskit_node().label(), n.accesskit_node().value()])
        .flatten()
        .collect()
}

#[test]
fn the_start_page_lists_saved_documents_with_their_pictures_and_opens_one() {
    let case = case("start-page-recent");
    let folder = case.path("documents");
    std::fs::create_dir_all(&folder).unwrap();
    // Two parts saved the way the user saves them, so they carry the picture a save makes.
    for (name, doc) in [("Bracket", plate()), ("Spacer", plate())] {
        let mut app = app_at(doc, WINDOW, 1.0);
        app.state_mut().state.push(AppAction::SaveAs(Some(folder.join(format!("{name}.dwprt")))));
        app.run_steps(4);
    }
    for name in ["Bracket", "Spacer"] {
        let file = folder.join(format!("{name}.dwprt"));
        assert!(soliddraft_document::thumbnail(&file).unwrap().is_some(), "{name} was saved with its picture");
    }

    // The next start, with no document asked for.
    let mut app = app_at(blank(), WINDOW, 1.0);
    case.run(&mut app, |app| {
        start_page(app);
        for label in ["New part", "New assembly", "New drawing", "Open…", "Bracket.dwprt", "Spacer.dwprt"] {
            assert!(app.query_by_label(label).is_some(), "the start page offers {label}");
        }
        let docs = app.state().state.start.as_ref().unwrap().docs.clone().unwrap();
        let names: Vec<&str> = docs.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["Spacer.dwprt", "Bracket.dwprt"], "newest first");
        assert!(docs.iter().all(|d| d.thumbnail.is_some()), "each card shows the part's picture");
        assert!(docs.iter().all(|d| d.kind == Some(DocKind::Part)));
        let shown = texts(app);
        let location = std::fs::canonicalize(&folder).unwrap().display().to_string();
        assert!(shown.contains(&location), "the card says where the file is: {location}");
        assert!(shown.iter().any(|t| t.starts_with("Part · Today ")), "and when it was saved: {shown:?}");
        assert!(app.query_by_label("Solid").is_none(), "the ribbon waits for a document");
        assert!(
            !shown.iter().any(|t| t.ends_with(".dwprt") && !t.starts_with("Bracket") && !t.starts_with("Spacer")),
            "the title bar names no document: {shown:?}"
        );
        case.frame(app, "start-page");

        click(app, "Bracket.dwprt");
        app.run_steps(6);
        let state = &app.state().state;
        assert!(state.start.is_none(), "opening a document leaves the start page");
        assert_eq!(state.doc.name, "Bracket");
        assert_eq!(state.doc.features.len(), 1);
        case.frame(app, "opened-from-start-page");
    });
}

#[test]
fn the_start_page_buttons_make_documents_and_an_edit_leaves_it() {
    let _case = case("start-page-buttons");
    let mut app = app_at(blank(), WINDOW, 1.0);
    start_page(&mut app);
    assert!(texts(&app).iter().any(|t| t == "Documents you open or save appear here."), "an empty list says so");
    click(&mut app, "New part");
    assert!(app.state().state.start.is_none(), "New part shows the new part");

    start_page(&mut app);
    click(&mut app, "New assembly");
    app.run_steps(4);
    assert!(app.state().state.assembly.session.is_some(), "New assembly opens an assembly");
    assert!(app.state().state.start.is_none());

    // New drawing on a part with a body starts the drawing's setup at once.
    let mut app = app_at(plate(), WINDOW, 1.0);
    start_page(&mut app);
    click(&mut app, "New drawing");
    app.run_steps(4);
    assert!(app.state().state.drawing.new.is_some(), "New drawing starts the drawing setup");
    assert!(app.state().state.start.is_none(), "and the setup shows instead of the start page");

    // A command typed or run elsewhere edits the empty part: the part shows.
    let mut app = app_at(blank(), WINDOW, 1.0);
    start_page(&mut app);
    app.state_mut().state.doc.apply(block(10.0)).unwrap();
    app.run_steps(2);
    assert!(app.state().state.start.is_none(), "an edit leaves the start page");
    app.state_mut().state.push(AppAction::ShowStartPage);
    app.run_steps(4);
    assert!(app.state().state.start.is_some(), "File > Start page shows it again");
    assert!(app.query_by_label("Solid").is_none());
}

/// `ci/browser-documents.mjs` edits a new part with E, a click on Extrude's Rectangle
/// button at a fixed point of a 1400 x 813 page, and Enter.
#[test]
fn the_browser_checks_find_extrude_rectangle_where_they_click() {
    let _case = case("extrude-rectangle-point");
    let mut app = app_at(blank(), vec2(1400.0, 813.0), 1.0);
    app.state_mut().state.push(AppAction::Profile(soliddraft_app::app::ProfileAction::Extrude));
    app.run_steps(4);
    let button = app.get_by_role_and_label(egui::accesskit::Role::Button, "Rectangle").rect();
    assert!(button.shrink(4.0).contains(egui::pos2(99.0, 355.0)), "Rectangle is at {button:?}");
}

/// The app this test kills: edits a part called Bracket without saving, and keeps editing
/// after autosave's first copy is on disk. Does nothing unless the parent test started it.
#[test]
fn killed_app_edits_until_it_is_killed() {
    let Some(dir) = std::env::var_os(CHILD).map(PathBuf::from) else { return };
    soliddraft_app::file::set_config_dir(Some(dir.join("config")));
    let mut app = app_at(Document::new("Bracket", soliddraft_app::startup::kernel()), WINDOW, 1.0);
    let policy = AutosavePolicy { enabled: true, interval_seconds: 1, edits: 1 };
    app.state_mut().start_recovery(&dir.join("recovery"), policy);
    let mut depth = 10.0;
    loop {
        app.state_mut().state.doc.apply(block(depth)).unwrap();
        depth += 1.0;
        app.run_steps(3);
        let copies = sessions(&dir.join("recovery")).iter().flat_map(|s| copies(s)).count();
        if copies > 0 && !dir.join("ready").exists() {
            std::fs::write(dir.join("ready"), b"").unwrap();
        }
        std::thread::sleep(Duration::from_millis(30));
    }
}

fn sessions(root: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(root)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| p.file_name().unwrap().to_string_lossy().starts_with("session-"))
                .collect()
        })
        .unwrap_or_default()
}

fn copies(folder: &Path) -> Vec<PathBuf> {
    soliddraft_document::recovery::scan(folder).copies.into_iter().map(|c| c.file).collect()
}

/// Starts the editing app in a child process, waits for its first recovery copy, lets it
/// edit a little longer and kills it.
fn kill_while_editing(dir: &Path) {
    kill(dir, "killed_app_edits_until_it_is_killed");
}

/// Runs the test `app` of this file as a process of its own until it says it is ready, and
/// kills it a little later.
fn kill(dir: &Path, app: &str) {
    let _ = std::fs::remove_file(dir.join("ready"));
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            &format!("{}::{app}", module_path!().split_once("::").unwrap().1),
            "--exact",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(CHILD, dir)
        .stdout(std::process::Stdio::null())
        .spawn()
        .expect("the editing app starts");
    let until = Instant::now() + Duration::from_secs(180);
    while !dir.join("ready").exists() {
        if let Some(status) = child.try_wait().unwrap() {
            panic!("the editing app stopped by itself: {status}");
        }
        assert!(Instant::now() < until, "the editing app wrote no recovery copy");
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_millis(500));
    child.kill().expect("the editing app is killed");
    let status = child.wait().unwrap();
    assert!(!status.success(), "it was killed, not ended: {status}");
}

#[test]
fn an_app_killed_mid_edit_offers_its_work_at_the_next_start() {
    let case = case("killed-mid-edit");
    let dir = case.path("run");
    std::fs::create_dir_all(dir.join("config")).unwrap();
    let root = dir.join("recovery");

    // First kill: the next start offers the part, and Discard throws it away.
    kill_while_editing(&dir);
    let left: Vec<PathBuf> = sessions(&root).iter().flat_map(|s| copies(s)).collect();
    assert_eq!(left.len(), 1, "the killed app's copy survived it");
    let mut app = app_at(blank(), WINDOW, 1.0);
    case.run(&mut app, |app| {
        app.state_mut().start_recovery(&root, AutosavePolicy::default());
        start_page(app);
        let recovery = app.state().state.recovery.as_ref().unwrap();
        assert!(recovery.show, "the Recover documents window opens by itself");
        assert_eq!(recovery.offers.len(), 1);
        assert_eq!(recovery.offers[0].record.name, "Bracket");
        assert!(app.query_by_label("Recover documents").is_some());
        let shown = texts(app);
        assert!(shown.iter().any(|t| t == "Bracket · Part"), "what: {shown:?}");
        assert!(shown.iter().any(|t| t == "Never saved"), "where");
        assert!(shown.iter().any(|t| t.starts_with("Today ") && t.ends_with("(just now)")), "when: {shown:?}");
        case.frame(app, "offered-after-kill");
        // The offer belongs to the start page: once a part is open it waits for File >
        // Recover documents, and never pops up over the part to take its clicks.
        app.state_mut().state.push(AppAction::NewPart);
        app.run_steps(6);
        assert!(app.state().state.start.is_none());
        assert!(app.query_by_label("Recover documents").is_none(), "no window over the new part");
        assert!(!app.state().state.recovery.as_ref().unwrap().show);
        app.state_mut().state.push(AppAction::ShowRecovery);
        app.run_steps(6);
        assert!(app.query_by_label("Recover documents").is_some(), "File > Recover documents still opens it");
        click(app, "Discard");
        assert!(app.state().state.recovery.as_ref().unwrap().offers.is_empty());
        assert!(!app.state().state.recovery.as_ref().unwrap().show, "with nothing left, the window closes");
        assert!(!left[0].exists(), "Discard deletes the copy");
    });
    drop(app);

    // Second kill: Restore brings the part back, unsaved.
    kill_while_editing(&dir);
    let mut app = app_at(blank(), WINDOW, 1.0);
    case.run(&mut app, |app| {
        app.state_mut().start_recovery(&root, AutosavePolicy::default());
        start_page(app);
        assert_eq!(app.state().state.recovery.as_ref().unwrap().offers.len(), 1, "a discarded copy is not offered");
        assert!(app.query_by_label("Recover documents…").is_some(), "the start page points at the unsaved work");
        click(app, "Restore");
        app.run_steps(6);
        let state = &app.state().state;
        assert!(state.start.is_none(), "the restored part shows");
        assert_eq!(state.doc.name, "Bracket");
        assert!(state.doc.dirty, "restored work is still unsaved");
        assert!(!state.doc.features.is_empty(), "with the edits made before the kill");
        assert_eq!(state.doc.path, None);
        assert!(!state.recovery.as_ref().unwrap().show, "with nothing left, the window closes");
        case.frame(app, "restored-after-kill");
    });
}

/// The app the next test kills: an assembly with a standard part made for it, moved, in front of
/// two parts in tabs, none of them ever saved.
#[test]
fn killed_app_holds_an_assembly_until_it_is_killed() {
    let Some(dir) = std::env::var_os(CHILD).map(PathBuf::from) else { return };
    soliddraft_app::file::set_config_dir(Some(dir.join("config")));
    soliddraft_app::script::use_engine(env!("CARGO_BIN_EXE_soliddraft-app"));
    let mut app = app_at(Document::new("One", soliddraft_app::startup::kernel()), WINDOW, 1.0);
    let policy = AutosavePolicy { enabled: true, interval_seconds: 1, edits: 1 };
    app.state_mut().start_recovery(&dir.join("recovery"), policy);
    app.state_mut().state.doc.apply(block(10.0)).unwrap();
    app.state_mut().state.push(AppAction::NewPart);
    app.run_steps(4);
    app.state_mut().state.doc.apply(block(20.0)).unwrap();
    assembly(&mut app, AssemblyAction::New);
    let generators = &mut app.state_mut().state.generators;
    generators.panel.pick(soliddraft_app::generators::get("washer").unwrap());
    generators.panel.open = true;
    soliddraft_app::generators::place(&mut app.state_mut().state);
    ribbon::until(&mut app, "the washer", |app| session(app).components().len() == 1);
    move_first(&mut app);
    std::thread::sleep(Duration::from_secs(1));
    loop {
        app.run_steps(3);
        if let Some(recovery) = app.state_mut().state.recovery.as_mut() {
            recovery.flush();
        }
        let copies = sessions(&dir.join("recovery")).iter().flat_map(|s| copies(s)).count();
        if copies >= 2 && !dir.join("ready").exists() {
            std::fs::write(dir.join("ready"), b"").unwrap();
        }
        std::thread::sleep(Duration::from_millis(30));
    }
}

const MOVED: glam::DVec3 = glam::DVec3::new(10.0, 20.0, 30.0);

fn assembly(app: &mut App, action: AssemblyAction) {
    app.state_mut().state.push(AppAction::Assembly(action));
    app.run_steps(4);
}

fn session(app: &App) -> &AssemblySession {
    app.state().state.assembly.session.as_ref().expect("an assembly is open")
}

/// Moves the first part, which an assembly holds where it was placed until it is floated.
fn move_first(app: &mut App) {
    let first = session(app).doc.table().path(session(app).components()[0]);
    assembly(app, AssemblyAction::SetFixed(Some(first.clone()), false));
    assembly(app, AssemblyAction::Place(first, Placement::translation(MOVED)));
    assert_eq!(session(app).doc.table().local(session(app).components()[0]).translation, MOVED);
}

/// The volume of the solid the component is built from, at the revision the assembly pins.
fn volume(app: &mut App, index: usize) -> f64 {
    let kernel = soliddraft_app::startup::kernel();
    let session = app.state_mut().state.assembly.session.as_mut().unwrap();
    let definition = session.doc.table().definition(session.components()[index]);
    let part = session.doc.exact(definition, &KernelSource::new(kernel)).unwrap();
    let part = part.lock().unwrap();
    let bodies = part.live_bodies();
    bodies.iter().map(|(_, body)| part.kernel().mass_properties(*body).unwrap().volume.without_mark()).sum()
}

/// Starts the app again after a crash and restores the assembly, which has to be offered.
fn restore_assembly(root: &Path) -> App {
    let mut app = app_at(blank(), WINDOW, 1.0);
    app.state_mut().start_recovery(root, AutosavePolicy { enabled: true, interval_seconds: 1, edits: 1 });
    start_page(&mut app);
    let offers = &app.state().state.recovery.as_ref().unwrap().offers;
    let copy = offers.iter().find(|copy| copy.record.kind == DocKind::Assembly).expect("the assembly is offered");
    let file = copy.file.clone();
    // Drawn at each step, so that the parts reach the picture, until the view has come to them.
    ribbon::render_steps::rendered(&mut app, |app| {
        app.state_mut().state.push(AppAction::RestoreRecovery(file));
        app.run_steps(4);
        ribbon::until(app, "the assembly", |app| !session(app).doc.is_loading());
        app.run_steps(60);
    });
    assert!(app.state().state.start.is_none(), "the restored assembly shows");
    assert!(session(&app).doc.is_unsaved(), "restored work is still unsaved");
    app
}

#[test]
fn an_app_killed_with_an_unsaved_assembly_brings_it_back_with_its_parts() {
    let case = case("killed-with-an-assembly");
    let dir = case.path("run");
    std::fs::create_dir_all(dir.join("config")).unwrap();
    let root = dir.join("recovery");
    kill(&dir, "killed_app_holds_an_assembly_until_it_is_killed");

    let mut app = restore_assembly(&root);
    case.run(&mut app, |app| {
        let left = &app.state().state.recovery.as_ref().unwrap().offers;
        let kinds: Vec<DocKind> = left.iter().map(|copy| copy.record.kind).collect();
        assert_eq!(kinds, [DocKind::Part, DocKind::Part], "the parts in the other tabs are offered beside it");
        case.frame(app, "restored");
        let seen = session(app).doc.table().bounds(OccurrenceIndex::ROOT);
        let near = |a: glam::DVec3, b: [f64; 3]| (a - glam::DVec3::from_array(b)).abs().max_element() < 0.1;
        assert!(near(seen.min, [2.0, 12.0, 30.0]) && near(seen.max, [18.0, 28.0, 31.6]), "it is drawn there: {seen:?}");
        let doc = &session(app).doc;
        assert_eq!(doc.path(), None);
        let washer = session(app).components()[0];
        assert_eq!(doc.tree_label(washer), "Plain washer M8<1>");
        assert_eq!(doc.table().local(washer).translation, MOVED);
        let expected = std::f64::consts::PI / 4.0 * (16.0f64.powi(2) - 8.4f64.powi(2)) * 1.6;
        assert!((volume(app, 0) - expected).abs() < 0.01, "the washer is the solid it was");

        // A save writes what was in no file, and the copy goes.
        let out = dir.join("saved/stack.dwasm");
        std::fs::create_dir_all(dir.join("saved")).unwrap();
        assembly(app, AssemblyAction::Save(Some(out.clone())));
        assert!(dir.join("saved/stack.parts/Plain washer.dwprt").is_file());
        let recovery = app.state_mut().state.recovery.as_mut().unwrap();
        recovery.flush();
        assert!(copies(recovery.folder()).is_empty());
        let saved = AssemblyDocument::open(&out, Default::default()).unwrap();
        assert_eq!(
            saved.table().local(saved.table().children(OccurrenceIndex::ROOT).next().unwrap()).translation,
            MOVED
        );
    });
}

/// A pin twice in a sub-assembly that is placed twice, as another program's STEP file has it.
fn nested_step() -> Vec<u8> {
    use soliddraft_kernel_api::{StepComponent, StepContent, StepDefinition, StepStructure};
    let kernel = soliddraft_app::startup::kernel();
    let mut pin = Document::new("Pin", kernel.clone());
    pin.apply(block(10.0)).unwrap();
    let step = pin.model().export(soliddraft_exchange::Format::Step).unwrap().bytes;
    let at = |name: &str, definition: usize, x: f64| StepComponent {
        name: name.into(),
        definition,
        translation_mm: [x, 0.0, 0.0],
        rotation: [0.0, 0.0, 0.0, 1.0],
    };
    let of = |name: &str, content| StepDefinition { name: name.into(), part_number: name.into(), content };
    let definitions = vec![
        of("Pin", StepContent::Part { step, colour: None }),
        of("Pair", StepContent::Assembly(vec![at("a", 0, 0.0), at("b", 0, 90.0)])),
        of("Rig", StepContent::Assembly(vec![at("left", 1, 0.0), at("right", 1, 300.0)])),
    ];
    kernel
        .write_step_structure(&StepStructure { root: 2, definitions, problems: Vec::new(), ..Default::default() })
        .unwrap()
}

/// The app with autosave on, and what it holds let go as a crash leaves it.
fn crashed(root: &Path, work: impl FnOnce(&mut App)) {
    let mut app = app_at(blank(), WINDOW, 1.0);
    app.state_mut().start_recovery(root, AutosavePolicy { enabled: true, interval_seconds: 1, edits: 1 });
    work(&mut app);
    app.run_steps(3);
    app.state_mut().state.recovery.as_mut().unwrap().flush();
}

#[test]
fn an_imported_assembly_that_was_never_saved_comes_back_with_its_sub_assemblies() {
    let case = case("recovered-import");
    let (root, input) = (case.path("recovery"), case.path("rig.step"));
    std::fs::write(&input, nested_step()).unwrap();
    crashed(&root, |app| {
        app.state_mut().state.push(AppAction::Open(Some(input.clone())));
        ribbon::until(app, "the import", |app| {
            app.state().state.assembly.session.as_ref().is_some_and(|s| !s.doc.is_loading())
        });
    });
    let mut app = restore_assembly(&root);
    let session = session(&app);
    let table = session.doc.table();
    let pairs = session.components();
    assert_eq!(pairs.len(), 2);
    let pins: Vec<_> = pairs.iter().flat_map(|pair| table.children(*pair)).collect();
    let mut at: Vec<f64> = pins.iter().map(|pin| table.world(*pin).translation.x).collect();
    at.sort_by(f64::total_cmp);
    assert_eq!(at, [0.0, 90.0, 300.0, 390.0]);
    let saved = case.path("saved");
    std::fs::create_dir_all(&saved).unwrap();
    assembly(&mut app, AssemblyAction::Save(Some(saved.join("rig.dwasm"))));
    let mut files: Vec<String> = std::fs::read_dir(saved.join("rig.parts"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    files.sort();
    assert_eq!(files, ["Pair.dwasm", "Pin.dwprt"]);
}

#[test]
fn what_a_saved_assembly_was_changed_to_comes_back_over_its_file() {
    let case = case("recovered-changes");
    let kernel = soliddraft_app::startup::kernel();
    let part = case.path("plate.dwprt");
    let file = case.path("rig.dwasm");
    let mut plate = Document::new("plate", kernel);
    plate.apply(block(10.0)).unwrap();
    soliddraft_app::file::save(&mut plate, &part).unwrap();
    let set_up = |app: &mut App| {
        let _ = std::fs::remove_file(&file);
        assembly(app, AssemblyAction::New);
        assembly(app, AssemblyAction::Save(Some(file.clone())));
        assembly(app, AssemblyAction::Insert(Some(vec![part.clone()])));
        ribbon::until(app, "the plate", |app| session(app).components().len() == 1);
        assembly(app, AssemblyAction::Save(None));
        assert!(!session(app).doc.is_unsaved());
    };
    let kept = |root: &Path| {
        let copy = sessions(root).iter().flat_map(|s| copies(s)).find(|c| c.to_string_lossy().contains(".dwasm"));
        soliddraft_document::recovery::read(&copy.expect("a copy of the assembly")).unwrap().0.files
    };

    // A part moved.
    let root = case.path("moved");
    crashed(&root, |app| {
        set_up(app);
        move_first(app);
    });
    assert_eq!(kept(&root), [], "its part is in its own file");
    let app = restore_assembly(&root);
    let doc = &session(&app).doc;
    assert_eq!(doc.path(), Some(file.as_path()));
    assert_eq!(doc.table().local(session(&app).components()[0]).translation, MOVED);
    drop(app);

    // Only how it is shown, which is in no revision.
    let root = case.path("shown");
    let fine = soliddraft_tessellation::Quality::Slider { value: 10 };
    crashed(&root, |app| {
        set_up(app);
        let doc = &mut app.state_mut().state.assembly.session.as_mut().unwrap().doc;
        doc.set_viewport_quality(fine).unwrap();
    });
    let app = restore_assembly(&root);
    assert_eq!(session(&app).doc.settings().viewport, fine);
    drop(app);

    // A part as it was changed and not saved, taken in by the assembly.
    let root = case.path("pinned");
    crashed(&root, |app| {
        set_up(app);
        app.state_mut().state.push(AppAction::Open(Some(part.clone())));
        app.run_steps(4);
        app.state_mut().state.doc.apply(block(25.0)).unwrap();
        app.run_steps(4);
        assembly(app, AssemblyAction::Update);
        ribbon::until(app, "the update", |app| session(app).doc.is_unsaved());
    });
    assert_eq!(kept(&root).len(), 1, "no file has the part as the assembly shows it");
    let mut app = restore_assembly(&root);
    assert!((volume(&mut app, 0) - 40.0 * 30.0 * 25.0).abs() < 1e-6);
}

#[test]
fn preferences_set_the_autosave_interval() {
    let case = case("autosave-preferences");
    let mut app = app_at(plate(), WINDOW, 1.0);
    let root = case.path("recovery");
    app.state_mut().start_recovery(&root, AutosavePolicy::default());
    case.run(&mut app, |app| {
        app.state_mut().state.push(AppAction::ShowPreferences);
        app.run_steps(4);
        click(app, "Autosave and recovery");
        assert!(app.query_by_label("General and documents > Autosave and recovery").is_some());
        let minutes = app.get_by_label("Minutes between recovery copies");
        minutes.click();
        app.run_steps(2);
        app.get_by_label("Minutes between recovery copies").type_text("5");
        app.run_steps(2);
        app.key_press(egui::Key::Enter);
        app.run_steps(4);
        case.frame(app, "autosave-preferences");
        let policy = app.state().state.recovery.as_ref().unwrap().policy;
        assert_eq!(policy.interval_seconds, 300, "the running autosave follows the new interval");
        assert_eq!(soliddraft_app::settings::documents().autosave.interval_seconds, 300, "and it is saved");
        // Enter in a value box is the window's OK.
        assert!(app.query_by_label("Minutes between recovery copies").is_none(), "Enter closed Preferences");
        app.state_mut().state.push(AppAction::ShowPreferences);
        app.run_steps(4);
        click(app, "Autosave and recovery");
        click(app, "Keep recovery copies of unsaved work");
        assert!(!app.state().state.recovery.as_ref().unwrap().policy.enabled);
        assert!(!soliddraft_app::settings::documents().autosave.enabled);
    });
}

/// A saved document is called by its file: the untouched part the window starts with takes
/// no tab beside an assembly, a copy a browser numbered opens under its own name while a
/// name the user types stands, and a drawing's title follows the name its part is saved
/// under next.
#[test]
fn documents_are_called_by_their_files() {
    let _case = case("file-names");
    let folder = std::env::temp_dir().join(format!("soliddraft-file-names-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let kernel = soliddraft_app::startup::kernel;

    let mut app = app_at(blank(), WINDOW, 1.0);
    ribbon::run_command(&mut app, "new_assembly");
    app.run_steps(4);
    assert!(app.query_by_label("Assembly1.dwasm").is_some());
    assert!(app.query_by_label("Ribbon acceptance.dwprt").is_none(), "the blank part has no tab");

    let [arm, again, copy, typed, lever] =
        ["arm", "arm (13)", "arm (14)", "arm (2)", "lever"].map(|n| folder.join(format!("{n}.dwprt")));
    let mut doc = plate();
    file::save(&mut doc, &arm).unwrap();
    std::fs::copy(&arm, &again).unwrap();
    let mut numbered = file::open(&again, kernel(), None).unwrap();
    assert_eq!(numbered.name, "arm");
    // Saved where it is, it keeps the name; the copy of that save still says it.
    file::save(&mut numbered, &again).unwrap();
    std::fs::copy(&again, &copy).unwrap();
    assert_eq!(file::open(&copy, kernel(), None).unwrap().name, "arm");
    file::save(&mut numbered, &typed).unwrap();
    assert_eq!(numbered.name, "arm (2)", "a name the user types is the name");
    assert_eq!(file::open(&typed, kernel(), None).unwrap().name, "arm (2)");

    // The blank part also goes when a file is opened into a tab of its own.
    let mut app = app_at(blank(), WINDOW, 1.0);
    app.state_mut().state.push(AppAction::Open(Some(arm.clone())));
    app.run_steps(6);
    assert_eq!(app.state().state.tabs.parts().count() + 1, 1);
    assert!(app.query_by_label("arm.dwprt").is_some());

    let mut app = app_at(file::open(&arm, kernel(), None).unwrap(), WINDOW, 1.0);
    app.state_mut().state.push(AppAction::NewDrawing);
    app.run_steps(4);
    app.state_mut().state.push(AppAction::Drawing(DrawingAction::CreateDrawing));
    app.run_steps(8);
    assert!(app.query_by_label("arm.dwdrw").is_some());
    app.state_mut().state.save_part(&lever, &Default::default()).unwrap();
    app.run_steps(8);
    let session = app.state().state.drawing.session.as_ref().unwrap();
    assert_eq!((session.title(), session.doc.drawing.meta.title.as_str()), ("lever".to_owned(), "lever"));
    let _ = std::fs::remove_dir_all(&folder);
}

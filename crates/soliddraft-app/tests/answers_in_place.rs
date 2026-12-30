//! The six improvements chosen for this release, driven through the real window:
//! answers where the user is looking, file names on imports, the whole File menu, tool
//! tiles that keep their place in a sketch, export names in search, and notices clear of
//! the bars and panels around them.

#[path = "support/ui.rs"]
mod ribbon;

use egui::{Key, Modifiers, Rect, vec2};
use egui_kittest::kittest::Queryable;
use soliddraft_app::commands::{self, History};
use soliddraft_app::document::Selection;
use soliddraft_app::import::{self, Preview};
use soliddraft_app::panels::Pane;
use soliddraft_app::state::{AppState, NoteKind};
use soliddraft_kernel_api::ImportFormat;

const STEP: &[u8] = include_bytes!("../../../ci/fixtures/import/block-closed.step");
const STEP_TWO: &[u8] = include_bytes!("../../../ci/fixtures/import/two-blocks-5um.step");
const IGES: &[u8] = include_bytes!("../../../ci/fixtures/import/occt-box.igs");
const MESH: &[u8] = include_bytes!("../../../ci/fixtures/import/tetrahedron.obj");

fn near(a: Rect, b: Rect) -> bool {
    (a.min - b.min).length() <= 1.0 && (a.max - b.max).length() <= 1.0
}

#[test]
fn a_refusal_shows_beside_the_tile_or_in_the_open_panel_and_on_the_bar() {
    let said = "Select a planar face, a plane or a sketch first";
    for (width, height) in [(1440.0, 900.0), (960.0, 600.0)] {
        let size = format!("{}x{}", width as u32, height as u32);
        let case = ribbon::case(&format!("answers-in-place-{size}"));
        let mut app = ribbon::app_at(ribbon::plate(), vec2(width, height), 1.0);
        case.run(&mut app, |app| {
            ribbon::switch_workspace(app, "view");
            ribbon::click_button(app, "Normal to", ribbon::palette_region(app));
            ribbon::until(app, "the refusal shows beside Normal to", |app| {
                app.query_all_by_label(said).next().is_some()
            });
            let answer = app.get_by_label(said).rect();
            let palette = egui::PanelState::load(&app.ctx, egui::Id::new("tool_palette")).unwrap().outer_rect;
            let bar = ribbon::band(app);
            assert!(!palette.intersects(answer), "{size}: the answer covers the tools: {answer:?} in {palette:?}");
            assert!(!bar.intersects(answer), "{size}: the answer covers the bottom bar: {answer:?} in {bar:?}");
            assert!(ribbon::window(app).contains_rect(answer), "{size}: the answer is off screen: {answer:?}");
            let note = app.state().state.note.as_ref().expect("the status bar keeps a copy");
            assert_eq!((note.text.as_str(), note.kind), (said, NoteKind::Refused));
            let bar_text: Vec<String> = ribbon::painted_in(app, bar).into_iter().map(|p| p.text).collect();
            assert!(
                bar_text.iter().any(|line| line.contains("Select a planar face")),
                "{size}: the status bar shows the refusal: {bar_text:?}"
            );
            app.run_steps(3);
            assert!(app.query_all_by_label(said).next().is_some(), "{size}: the refusal stays until the next input");
            case.frame(app, &format!("answer-beside-tile-{size}"));

            ribbon::show_pane(app, Pane::Props);
            app.run_steps(8);
            app.key_press(Key::N);
            ribbon::until(app, "the refusal shows in Props", |app| app.query_all_by_label(said).next().is_some());
            let answer = app.get_by_label(said).rect();
            let view = app.state().state.viewport.rect;
            assert!(
                answer.center().x < view.left(),
                "{size}: the answer is inside the side panel: {answer:?} vs {view:?}"
            );
            app.run_steps(3);
            assert!(
                app.query_all_by_label(said).next().is_some(),
                "{size}: the refusal stays in Props until the next input"
            );
            case.frame(app, &format!("answer-in-panel-{size}"));
        });
    }
}

#[test]
fn imports_take_their_file_name_keep_body_names_and_do_not_clash() {
    fn opened(name: &str, format: ImportFormat, bytes: &[u8]) -> AppState {
        let mut state = AppState::new(soliddraft_app::startup::new_document());
        let preview = Preview::from_source(&state.doc, name, bytes.to_vec(), format).unwrap();
        import::commit_in(&mut state, &preview).unwrap();
        state
    }

    let step = opened("knob.step", ImportFormat::Step, STEP);
    assert_eq!(step.doc.name, "knob");
    assert_eq!(step.doc.file_name(), "knob");
    assert_eq!(step.doc.body_name(0), "block");

    let two = opened("pair.step", ImportFormat::Step, STEP_TWO);
    let names: Vec<String> = two.doc.model().live_bodies().into_iter().map(|(key, _)| two.doc.body_name(key)).collect();
    assert_eq!(names, ["left", "right"]);

    let iges = opened("plate.igs", ImportFormat::Iges, IGES);
    assert_eq!((iges.doc.name.as_str(), iges.doc.file_name().as_str()), ("plate", "plate"));

    let mesh = opened("nut.obj", ImportFormat::Mesh, MESH);
    assert_eq!((mesh.doc.name.as_str(), mesh.doc.file_name().as_str()), ("nut", "nut"));

    let first = opened("knob.step", ImportFormat::Step, STEP);
    let mut second = AppState::new(soliddraft_app::startup::new_document());
    second.parked.push(first.open_part());
    let preview = Preview::from_source(&second.doc, "knob.step", STEP.to_vec(), ImportFormat::Step).unwrap();
    import::commit_in(&mut second, &preview).unwrap();
    assert_eq!(second.doc.name, "knob 2");
    assert_eq!(second.doc.file_name(), "knob 2");

    for (width, height) in [(1440.0, 900.0), (960.0, 600.0)] {
        let size = format!("{}x{}", width as u32, height as u32);
        let case = ribbon::case(&format!("import-name-{size}"));
        let opened = opened("knob.step", ImportFormat::Step, STEP);
        let mut app = ribbon::app_at(opened.doc, vec2(width, height), 1.0);
        case.run(&mut app, |app| {
            app.run_steps(8);
            let painted: Vec<String> = ribbon::painted(app).into_iter().map(|p| p.text).collect();
            assert!(painted.iter().any(|text| text.contains("knob.dwprt")), "{size}: the tab names knob: {painted:?}");
            assert!(
                painted.iter().any(|text| text == "block"),
                "{size}: the file's body name stays block: {painted:?}"
            );
            case.frame(app, &format!("import-name-{size}"));
        });
    }
}

#[test]
fn the_file_menu_is_as_tall_as_it_needs_up_to_the_window() {
    for (width, height) in [(1440.0, 900.0), (960.0, 600.0)] {
        let case = ribbon::case(&format!("file-menu-{}x{}", width as u32, height as u32));
        let mut app = ribbon::app_at(ribbon::plate(), vec2(width, height), 1.0);
        case.run(&mut app, |app| {
            ribbon::click_button(app, "File", ribbon::window(app));
            app.run_steps(4);
            let export =
                app.query_all_by_label_contains("Export STEP AP242").next().expect("Export is in the File menu").rect();
            assert!(
                ribbon::window(app).contains_rect(export),
                "{width}x{height}: Export is below the fold: {export:?}"
            );
            assert!(export.bottom() > 400.0, "the menu is taller than the old 400 px cap");
            if width > 1000.0 {
                let quit = app.query_all_by_label_contains("Quit").next().expect("Quit in the File menu").rect();
                assert!(ribbon::window(app).contains_rect(quit), "the whole menu shows: Quit at {quit:?}");
            }
            case.frame(app, &format!("file-menu-{}x{}", width as u32, height as u32));
        });
    }
}

#[test]
fn sketch_tools_keep_their_place_and_close_sketch_takes_start_sketchs_place() {
    for (width, height) in [(1440.0, 900.0), (960.0, 600.0)] {
        let case = ribbon::case(&format!("sketch-tools-{}x{}", width as u32, height as u32));
        let mut app = ribbon::app_at(ribbon::blank(), vec2(width, height), 1.0);
        case.run(&mut app, |app| {
            ribbon::switch_workspace(app, "sketch");
            let palette = ribbon::palette_region(app);
            ribbon::click_button(app, "Start sketch", palette);
            ribbon::until(app, "the plane picker opens", |app| app.state().state.editor.is_some());
            let before = ribbon::buttons_in(app, ribbon::palette_region(app));
            let start = before.iter().find(|(label, _)| label == "Start sketch").expect("Start sketch").1;
            case.frame(app, &format!("sketch-tools-{}x{}-before", width as u32, height as u32));

            let plane = ribbon::control(app, "Top plane", ribbon::feature_panel(app));
            ribbon::click_at(app, plane.rect.center());
            ribbon::until(app, "the sketch opens", |app| app.state().state.in_sketch());
            let after = ribbon::buttons_in(app, ribbon::palette_region(app));
            let close = after.iter().find(|(label, _)| label == "Close sketch").expect("Close sketch").1;
            assert!(near(start, close), "{width}x{height}: Close sketch {close:?} took Start sketch's place {start:?}");
            for (label, rect) in &before {
                if label == "Start sketch" {
                    continue;
                }
                if let Some((_, now)) = after.iter().find(|(name, _)| name == label) {
                    assert!(near(*rect, *now), "{width}x{height}: {label} moved from {rect:?} to {now:?}");
                }
            }
            case.frame(app, &format!("sketch-tools-{}x{}-after", width as u32, height as u32));
            app.key_press(Key::Escape);
        });
    }
}

#[test]
fn export_commands_say_export_in_the_search_and_in_the_ribbon() {
    let history = History::default();
    let expected = [
        ("drawing_export_pdf", "Export drawing as PDF", "PDF"),
        ("drawing_export_dxf", "Export drawing as DXF", "DXF"),
        ("drawing_export_svg", "Export drawing as SVG", "SVG"),
        ("export_step", "Export STEP", "Export STEP"),
        ("export_iges", "Export IGES", "Export IGES"),
        ("export_stl", "Export STL", "Export STL"),
        ("export_3mf", "Export 3MF", "Export 3MF"),
        ("export_obj", "Export OBJ", "Export OBJ"),
        ("export_stand_in", "Export mass stand-in", "Export mass stand-in"),
        ("export_flat_dxf", "Export flat pattern as DXF", "Flat DXF"),
        ("manufacturing_package", "Export drawing and files", "Drawing and files"),
        ("assembly_robot_export", "Export robot", "Robot export"),
        ("assembly_export_step", "Export STEP", "Export STEP"),
        ("assembly_export_glb", "Export for Blender", "Export for Blender"),
        ("assembly_export_urdf", "Export URDF", "Export URDF"),
        ("assembly_export_mjcf", "Export MJCF", "Export MJCF"),
        ("assembly_export_sdf", "Export SDF", "Export SDF"),
        ("assembly_export_usd", "Export USD", "Export USD"),
        ("assembly_export_bom", "Export bill of materials", "Export bill of materials"),
        ("export_render", "Export picture or video", "Export picture or video"),
    ];
    for (id, label, tile) in expected {
        let command = commands::get(id).unwrap_or_else(|| panic!("missing export command {id}"));
        assert_eq!(command.label, label, "{id} name in the command search");
        assert_eq!(command.tile.unwrap_or(command.label), tile, "{id} name on its tile");
        let word = label.split_whitespace().last().unwrap();
        let found = commands::search(word, &history);
        assert!(found.iter().any(|m| m.command.id == id), "searching {word} finds {id}");
    }
    for (query, id) in [("PDF", "drawing_export_pdf"), ("DXF", "drawing_export_dxf"), ("SVG", "drawing_export_svg")] {
        let found = commands::search(query, &history);
        assert_eq!(found.first().map(|m| m.command.id), Some(id), "typing {query} lists {id} first");
        assert_eq!(found[0].command.label, format!("Export drawing as {query}"));
    }
    let earlier = commands::search("Drawing and files", &history);
    assert_eq!(
        earlier.first().map(|m| m.command.id),
        Some("manufacturing_package"),
        "the old search words still find it"
    );
    for (width, height) in [(1440.0, 900.0), (960.0, 600.0)] {
        let size = format!("{}x{}", width as u32, height as u32);
        let case = ribbon::case(&format!("export-search-{size}"));
        let mut app = ribbon::app_at(ribbon::plate(), vec2(width, height), 1.0);
        case.run(&mut app, |app| {
            ribbon::run_command(app, "make_drawing");
            ribbon::click_option(app, "Create drawing");
            ribbon::until(app, "the drawing opens", |app| app.state().state.drawing.is_active());
            app.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::P);
            app.run_steps(4);
            app.event(egui::Event::Text("export drawing".to_owned()));
            app.run_steps(6);
            let painted: Vec<String> = ribbon::painted(app).into_iter().map(|p| p.text).collect();
            for label in ["Export drawing as PDF", "Export drawing as DXF", "Export drawing as SVG"] {
                assert!(painted.iter().any(|text| text == label), "{size}: search shows {label}: {painted:?}");
            }
            case.frame(app, &format!("export-search-{size}"));
        });
    }
}

#[test]
fn notices_stay_clear_of_bars_and_panels_at_both_sizes() {
    for (width, height) in [(1440.0, 900.0), (960.0, 600.0)] {
        let case = ribbon::case(&format!("notices-{}x{}", width as u32, height as u32));
        let mut app = ribbon::app_at(ribbon::plate(), vec2(width, height), 1.0);
        case.run(&mut app, |app| {
            app.state_mut().state.doc.selection = Some(Selection::Body);
            app.run_steps(8);
            ribbon::open_options(app);
            assert!(app.state().state.options_details, "the options sheet is open");
            let sheet = ribbon::options_region(app);
            app.state_mut().state.note_import(
                "knob.step opened as: Solid, repaired. 4 faces repaired within a stated deviation from the source.",
                NoteKind::Info,
            );
            app.run_steps(6);
            let notice = egui::AreaState::load(&app.ctx, egui::Id::new("import notice"))
                .expect("the import notice is drawn")
                .rect();
            let palette = egui::PanelState::load(&app.ctx, egui::Id::new("tool_palette")).unwrap().outer_rect;
            let bar = ribbon::band(app);
            let view = app.state().state.viewport.rect;
            assert!(!notice.intersects(sheet), "{width}x{height}: notice {notice:?} covers the sheet {sheet:?}");
            assert!(!notice.intersects(palette), "{width}x{height}: notice covers the tools");
            assert!(!notice.intersects(bar), "{width}x{height}: notice covers the bottom bar");
            assert!(
                notice.bottom() <= view.bottom() - 48.0,
                "{width}x{height}: notice {notice:?} covers the view buttons"
            );
            assert!(ribbon::window(app).contains_rect(notice), "{width}x{height}: notice is off screen");
            app.run_steps(3);
            case.frame(app, &format!("notices-{}x{}", width as u32, height as u32));
        });
    }
}

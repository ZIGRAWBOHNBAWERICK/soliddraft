//! Edit Suite palette acceptance through the real app, pointer and renderer.

#[path = "support/ui.rs"]
mod ribbon;

use egui::{Key, Rect, vec2};
use egui_kittest::kittest::Queryable;
use ribbon::App;
use soliddraft_app::commands::{self, KeyChord, ShortcutPreset, Shortcuts};
use soliddraft_app::document::{PlaneKind, Reference, Selection, ViewItem};

use soliddraft_app::state::{RibbonTab, Tool};
use soliddraft_app::theme::{self, Mode};

fn palette(app: &App) -> Rect {
    egui::PanelState::load(&app.ctx, egui::Id::new("tool_palette")).expect("the palette is laid out").outer_rect
}

/// Clicks a tool of the strip, in its group's More menu when the strip has no room for it.
fn click(app: &mut App, label: &str) {
    ribbon::click_button(app, label, palette(app));
    app.run_steps(8);
}

fn start_sketch(app: &mut App) {
    app.state_mut().state.doc.selection = Some(Selection::Reference(Reference::Plane(PlaneKind::Top)));
    click(app, "Start sketch");
    assert!(app.state().state.in_sketch());
}

#[test]
fn a_sketch_tool_asks_for_a_plane_then_arms_itself() {
    let case = ribbon::case("tool-palette-plane-pick");
    let mut app = ribbon::app(ribbon::blank());

    app.state_mut().state.viewport.references.show_origin_planes = false;
    app.run_steps(8);
    case.run(&mut app, |app| {
        app.get_by_label("Sketch tab").click();
        app.run_steps(8);
        click(app, "Line");
        assert!(!app.state().state.in_sketch());
        assert!(matches!(
            app.state().state.editor.as_ref().map(|e| &e.params),
            Some(soliddraft_app::state::EditorParams::PickPlane)
        ));
        case.frame(app, "choose-plane");
        let plane = ribbon::control(app, "Top plane", plane_bar(app));
        ribbon::click_at(app, plane.rect.center());
        app.run_steps(8);
        assert!(app.state().state.in_sketch());
        assert_eq!(app.state().state.sketch.as_ref().unwrap().tool, Tool::Line);
        assert!(app.state().state.editor.is_none());
        let center = app.state().state.viewport.rect.center();
        ribbon::click_at(app, center - vec2(50.0, 30.0));
        ribbon::click_at(app, center + vec2(50.0, 30.0));
        app.run_steps(8);
        assert_eq!(app.state().state.sketch.as_ref().unwrap().sketch.drawn().count(), 1);
        case.frame(app, "line-armed");
    });
}

/// The feature panel, where the plane picker's choices are.
fn plane_bar(app: &App) -> Rect {
    ribbon::feature_panel(app)
}

#[test]
fn plane_picking_is_temporary_and_cancel_drops_the_pending_tool() {
    let case = ribbon::case("tool-palette-plane-cancel");
    let mut app = ribbon::app(ribbon::blank());

    app.state_mut().state.viewport.references.show_origin_planes = false;
    for plane in PlaneKind::ALL {
        app.state_mut().state.doc.set_view_choice(ViewItem::Plane(plane), Some(false));
    }
    app.run_steps(8);
    case.run(&mut app, |app| {
        app.get_by_label("Sketch tab").click();
        app.run_steps(8);
        click(app, "Line");
        assert!(soliddraft_app::tree_visibility::visible(&app.state().state).planes.into_iter().all(|p| p));
        app.key_press(Key::Escape);
        app.run_steps(8);
        assert!(app.state().state.editor.is_none());
        assert!(!app.state().state.in_sketch());
        assert!(app.state().state.doc.features.is_empty());
        assert_eq!(soliddraft_app::tree_visibility::visible(&app.state().state).planes, [false; 3]);
        click(app, "Start sketch");
        let plane = ribbon::control(app, "Front plane", plane_bar(app));
        ribbon::click_at(app, plane.rect.center());
        app.run_steps(8);
        assert_eq!(app.state().state.sketch.as_ref().unwrap().tool, Tool::Select);
        assert!(!app.state().state.viewport.references.show_origin_planes);
        case.frame(app, "front-sketch");
    });
}

#[test]
fn sketch_tools_accept_viewport_planes_and_flat_faces() {
    let case = ribbon::case("tool-palette-viewport-plane");
    let mut app = ribbon::app(ribbon::blank());
    assert!(commands::get("sketch_circle").unwrap().is_enabled(&app.state().state));

    app.state_mut().state.viewport.references.show_origin_planes = false;
    app.run_steps(8);
    case.run(&mut app, |app| {
        app.get_by_label("Sketch tab").click();
        app.run_steps(8);
        click(app, "Circle");
        ribbon::click_world(app, glam::Vec3::new(0.0, -40.0, 40.0));
        app.run_steps(8);
        let session = app.state().state.sketch.as_ref().expect("the viewport plane starts a sketch");
        assert_eq!(session.tool, Tool::Circle);
        assert!(matches!(
            app.state().state.doc.feature(session.feature).unwrap().sketch().unwrap().plane,
            soliddraft_app::document::SketchPlane::Reference { plane: PlaneKind::Right, .. }
        ));
        case.frame(app, "right-plane");
    });
    let mut app = ribbon::app(ribbon::plate());

    app.state_mut().state.doc.selection = None;
    app.run_steps(8);
    case.run(&mut app, |app| {
        app.get_by_label("Sketch tab").click();
        app.run_steps(8);
        click(app, "Circle");
        ribbon::click_world(app, glam::Vec3::new(10.0, 5.0, 20.0));
        app.run_steps(8);
        let session = app.state().state.sketch.as_ref().expect("the flat face starts a sketch");
        assert_eq!(session.tool, Tool::Circle);
        assert!(matches!(
            app.state().state.doc.feature(session.feature).unwrap().sketch().unwrap().plane,
            soliddraft_app::document::SketchPlane::Face { .. }
        ));
        case.frame(app, "flat-face");
    });
}

#[test]
fn sketch_workspace_locks_and_smart_dimension_leads_the_palette() {
    let case = ribbon::case("tool-palette-sketch-takeover");
    let mut app = ribbon::app(ribbon::blank());

    app.run_steps(8);
    case.run(&mut app, |app| {
        start_sketch(app);
        let dimension = ribbon::control(app, "Smart Dimension", palette(app)).rect;
        let line = ribbon::control(app, "Line", palette(app)).rect;
        assert!(dimension.right() <= line.left(), "Smart Dimension leads the strip");
        for tab in ["Solid", "Inspect", "View"] {
            let control = ribbon::tab(app, tab);
            assert!(!control.enabled, "{tab} is locked during the sketch");
            ribbon::click_at(app, control.rect.center());
            app.run_steps(8);
            assert_eq!(app.state().state.ribbon_tab, RibbonTab::Sketch);
        }
        let bar = egui::PanelState::load(&app.ctx, egui::Id::new("options_bar")).unwrap().outer_rect;
        let painted = ribbon::painted_in(app, bar);
        assert!(painted.iter().any(|p| p.text.contains("Sketch1") && p.text.contains("Top plane")));
        assert!(ribbon::control(app, "Extrude", palette(app)).rect.left() > line.right(), "Extrude ends the strip");
        case.frame(app, "locked-workspace");
        app.get_by_label("Close sketch").click();
        app.run_steps(8);
        assert!(!app.state().state.in_sketch());
        assert!(ribbon::tab(app, "Solid").enabled);
    });
}

#[test]
fn sketch_keys_follow_every_preset_and_keep_custom_bindings() {
    let case = ribbon::case("tool-palette-sketch-keys");
    let mut app = ribbon::app(ribbon::blank());

    app.run_steps(8);
    case.run(&mut app, |app| {
        start_sketch(app);
        for preset in ShortcutPreset::ALL {
            app.state_mut().state.shortcuts = Shortcuts::for_preset(preset);
            for (key, tool) in [
                (Key::L, Tool::Line),
                (Key::R, Tool::Rectangle),
                (Key::C, Tool::Circle),
                (Key::A, Tool::Arc),
                (Key::D, Tool::Dimension),
                (Key::T, Tool::Trim),
                (Key::O, Tool::Offset),
                (Key::M, Tool::Move),
            ] {
                app.key_press(key);
                app.run_steps(8);
                assert_eq!(app.state().state.sketch.as_ref().unwrap().tool, tool, "{preset:?}: {key:?}");
            }
        }
        // Offset's number box has the keyboard. Once a number is begun in it, a letter is typed.
        app.key_press(Key::O);
        app.run_steps(8);
        app.event(egui::Event::Text("5".into()));
        app.run_steps(4);
        app.key_press(Key::M);
        app.run_steps(8);
        assert_eq!(app.state().state.sketch.as_ref().unwrap().tool, Tool::Offset, "typing keeps the tool");
        app.ctx.memory_mut(|m| m.stop_text_input());
        app.state_mut().state.shortcuts.assign("sketch_move", KeyChord::plain(Key::B)).unwrap();
        app.key_press(Key::L);
        app.run_steps(8);
        app.key_press(Key::M);
        app.run_steps(8);
        assert_eq!(app.state().state.sketch.as_ref().unwrap().tool, Tool::Line);
        app.key_press(Key::B);
        app.run_steps(8);
        assert_eq!(app.state().state.sketch.as_ref().unwrap().tool, Tool::Move);
        let input = ribbon::input_rect(app);
        ribbon::click_at(app, input.center());
        app.key_press(Key::C);
        app.run_steps(8);
        assert_eq!(app.state().state.sketch.as_ref().unwrap().tool, Tool::Move, "typing keeps the tool");
    });
}

/// The label a tool carries for assistive technology, on the strip and in a More menu.
fn tool_label(app: &App, command: &commands::CommandSpec) -> String {
    if command.id == "smart_dimension" { "Smart Dimension".to_owned() } else { command.label_in(&app.state().state) }
}

/// The Sketch tab's tools as the registry lists them, without the two the strip leaves out.
fn sketch_tools(app: &App) -> Vec<&'static commands::CommandSpec> {
    commands::ribbon(RibbonTab::Sketch)
        .into_iter()
        .flat_map(|(_, items)| items)
        .map(|(command, _)| command)
        .filter(|command| (command.shown)(&app.state().state) && !matches!(command.id, "sketch" | "exit_sketch"))
        .collect()
}

#[test]
fn registry_tools_are_named_on_the_strip_or_in_a_more_menu_and_run_from_there() {
    let case = ribbon::case("tool-palette-registry");
    let mut app = ribbon::app_at(ribbon::blank(), vec2(1440.0, 900.0), 1.0);

    app.run_steps(8);
    case.run(&mut app, |app| {
        let start = ribbon::control(app, "Start sketch", palette(app));
        assert!(start.rect.left() < palette(app).left() + 24.0, "the starter begins the strip");
        start_sketch(app);
        let bounds = palette(app);
        let mut on_strip = 0;
        for command in sketch_tools(app) {
            let label = tool_label(app, command);
            // On the strip, or in its group's More menu, which this opens.
            let control = ribbon::reveal_command(app, command.id);
            assert_eq!(control.enabled, command.is_enabled(&app.state().state), "{label} follows the registry");
            if bounds.contains_rect(control.rect) {
                on_strip += 1;
            } else {
                let text = ribbon::painted_in(app, control.rect).into_iter().find(|p| p.text == label);
                assert!(text.is_some(), "the More menu names {label} in full");
            }
        }
        assert!(on_strip >= 8, "the strip keeps cards from every group: {on_strip}");
        app.key_press(Key::Escape);
        app.run_steps(8);
        if !app.state().state.in_sketch() {
            start_sketch(app);
        }
        let painted = ribbon::painted_in(app, bounds);
        for forbidden in ["Modify", "Transform"] {
            assert!(!painted.iter().any(|p| p.text == forbidden));
        }
        for (label, tool) in [("Circle", Tool::Circle), ("Trim", Tool::Trim), ("Smart Dimension", Tool::Dimension)] {
            click(app, label);
            assert_eq!(app.state().state.sketch.as_ref().unwrap().tool, tool);
            assert!(ribbon::control(app, label, bounds).selected);
        }
        click(app, "Relations");
        assert!(app.state().state.sketch.as_ref().unwrap().relations_open);
        assert!(app.query_all_by_label("Show all relations").next().is_some(), "the Relations menu is visible");
        case.frame(app, "relations");
        app.key_press(Key::Escape);
        app.run_steps(8);
        assert!(!app.state().state.sketch.as_ref().unwrap().relations_open);
        assert!(app.query_all_by_label("Show all relations").next().is_none());
        case.frame(app, "sketch-palette");
    });
}

#[test]
fn palette_tiles_pin_command_chips_by_id() {
    let case = ribbon::case("tool-palette-chips");
    // Wide enough for Shell's card beside the Create menu: a tool is dragged from the
    // strip, not from a More menu.
    let mut app = ribbon::app_at(ribbon::plate(), ribbon::EXPANDED_WINDOW, 1.0);

    app.run_steps(8);
    case.run(&mut app, |app| {
        let shell = ribbon::control(app, "Shell", palette(app)).rect;
        let chip = app.get_by_label("Normal to on the command bar").rect();
        let (from, to) = (shell.center(), chip.right_center() - vec2(3.0, 0.0));
        app.hover_at(from);
        app.run_steps(2);
        app.drag_at(from);
        app.run_steps(2);
        for step in 1..=6 {
            app.hover_at(from + (to - from) * (step as f32 / 6.0));
            app.run_steps(2);
        }
        app.drop_at(to);
        app.run_steps(8);
        assert_eq!(app.state().state.command_line.settings.tools.iter().filter(|id| *id == "shell").count(), 1);
        let chip = app.get_by_label("Shell on the command bar").rect();
        ribbon::click_at(app, chip.center());
        app.run_steps(8);
        assert!(matches!(
            app.state().state.editor.as_ref().map(|e| &e.params),
            Some(soliddraft_app::state::EditorParams::Shell(_))
        ));
        case.frame(app, "pinned-shell");
    });
}

#[test]
fn short_windows_keep_every_tool_in_reach_without_scrolling_in_both_themes() {
    let case = ribbon::case("tool-palette-short");
    for mode in [Mode::Light, Mode::Dark] {
        for scale in [1.0, 2.0] {
            let mut app = ribbon::app_at(ribbon::blank(), vec2(1280.0, 600.0), scale);
            theme::set_mode(&app.ctx, mode);

            app.run_steps(8);
            case.run(&mut app, |app| {
                start_sketch(app);
                assert!(app.state().state.viewport.rect.width() >= 300.0);
                case.frame(app, &format!("{mode:?}-{scale}x-top"));
                let window = ribbon::window(app);
                for command in sketch_tools(app) {
                    let label = tool_label(app, command);
                    // A card on the strip, or a row of its group's More menu.
                    let control = ribbon::reveal_command(app, command.id);
                    assert!(
                        window.intersects(control.rect),
                        "{label} can be reached at {scale}x in {mode:?}: {:?}",
                        control.rect
                    );
                }
                case.frame(app, &format!("{mode:?}-{scale}x"));
            });
        }
    }
}

/// The tools of a tab the strip shows as cards and those it folded, by rank.
fn cards(app: &App, tab: commands::Tab) -> (Vec<&'static commands::CommandSpec>, Vec<&'static commands::CommandSpec>) {
    let state = &app.state().state;
    let bounds = palette(app);
    let hidden = |id: &str| matches!(id, "sketch" | "exit_sketch" | "smart_dimension");
    commands::ribbon(tab)
        .into_iter()
        .filter(|(group, _)| *group != "Assistant")
        .flat_map(|(_, tools)| tools)
        .map(|(command, _)| command)
        .filter(|command| (command.shown)(state) && !hidden(command.id))
        .partition(|command| {
            app.query_all_by_role_and_label(egui::accesskit::Role::Button, &command.label_in(state))
                .any(|node| bounds.contains_rect(node.rect()))
        })
}

/// Opens a new drawing of the part.
fn open_drawing(app: &mut App) {
    use soliddraft_app::drawing::DrawingAction;
    use soliddraft_app::state::AppAction;
    app.state_mut().state.push(AppAction::Drawing(DrawingAction::MakeDrawing));
    app.run_steps(6);
    app.state_mut().state.push(AppAction::Drawing(DrawingAction::CreateDrawing));
    app.run_steps(12);
    assert!(app.state().state.drawing.is_active());
}

/// At every width a folded tool is never needed more often than one that kept its card, and
/// at 1280 every core tool of every tab has its card.
#[test]
fn the_least_used_tools_fold_first_on_every_tab_at_every_width() {
    use commands::{Rank, Tab};
    let case = ribbon::case("tool-palette-ranks");
    let rank = |command: &commands::CommandSpec, tab: Tab| {
        command.ribbon.iter().find(|p| p.tab == tab).expect("it is on this tab").rank
    };
    let part = |_: &mut App| {};
    let assembly = |app: &mut App| {
        ribbon::menu(app, "File", "New assembly");
        app.run_steps(30);
        assert!(app.state().state.assembly.is_active());
    };
    type Open<'a> = (&'a str, &'a dyn Fn(&mut App));
    let opens: [Open; 4] =
        [("part", &part), ("sketch", &start_sketch), ("assembly", &assembly), ("drawing", &open_drawing)];
    for (name, open) in opens {
        let mut app = ribbon::app(ribbon::plate());
        open(&mut app);
        case.run(&mut app, |app| {
            let tabs =
                if name == "sketch" { vec![Tab::Part(RibbonTab::Sketch)] } else { app.state().state.workspaces() };
            for tab in tabs {
                app.state_mut().state.select_workspace(tab);
                for width in [1024.0, 1280.0, 1440.0, 1920.0] {
                    app.set_size(vec2(width, 800.0));
                    app.run_steps(8);
                    let at = format!("{name}, {} tab at {width}", tab.label());
                    let (shown, folded) = cards(app, tab);
                    let least = shown.iter().map(|c| rank(c, tab)).min().unwrap_or(Rank::Core);
                    for tool in &folded {
                        assert!(rank(tool, tab) <= least, "{at}: {} folded before a rarer tool", tool.id);
                        assert!(width < 1280.0 || rank(tool, tab) < Rank::Core, "{at}: {} has no card", tool.id);
                    }
                    case.frame(app, &format!("{name}-{}-{width}", tab.id()));
                }
            }
        });
    }
}

/// A tile whose label changes keeps its width, so picking a view, or switching what a tile
/// says, moves no card and folds none.
#[test]
fn the_strip_stays_still_when_a_label_changes() {
    use soliddraft_app::drawing::{DrawingSel, DrawingTab};
    let case = ribbon::case("tool-palette-steady");
    let mut app = ribbon::app(ribbon::plate());
    open_drawing(&mut app);
    case.run(&mut app, |app| {
        let tab = commands::Tab::Drawing(DrawingTab::Views);
        app.state_mut().state.select_workspace(tab);
        let places = |app: &mut App| {
            app.run_steps(4);
            let bounds = palette(app);
            let shown = cards(app, tab).0;
            let left = |label: String| {
                let mut nodes = app.query_all_by_role_and_label(egui::accesskit::Role::Button, &label);
                let card = nodes.find(|n| bounds.contains_rect(n.rect())).expect("it has a card").rect();
                card.left().round() as i32
            };
            shown.iter().map(|c| (c.id, left(c.label_in(&app.state().state)))).collect::<Vec<_>>()
        };
        for width in (1100..=1500).step_by(16) {
            app.set_size(vec2(width as f32, 800.0));
            app.run_steps(4);
            let session = app.state_mut().state.drawing.session.as_mut().unwrap();
            let view = session.doc.drawing.sheets[0].views[0].id;
            session.selection = None;
            let before = places(app);
            app.state_mut().state.drawing.session.as_mut().unwrap().selection = Some(DrawingSel::View(view));
            assert_eq!(places(app), before, "a view is picked at {width}");
            for id in ["drawing_tangent_edges", "drawing_tangent_edges", "drawing_auto_update"] {
                app.state_mut().state.run_command(commands::get(id).unwrap());
                assert_eq!(places(app), before, "{id} at {width}");
            }
        }
        case.frame(app, "view-picked");
    });
}

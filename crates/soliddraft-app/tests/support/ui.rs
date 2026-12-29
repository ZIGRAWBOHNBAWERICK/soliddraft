//! Input and observation shared by the native UI tests: the real app on the real
//! wgpu pipeline and the real kernel, driven with registry commands, pointer and keyboard
//! events, and read back from the frame it painted. Layout expectations stay in the tests; nothing here
//! repeats how the app lays itself out.
//!
//! A test file brings this in with `#[path = "support/ui.rs"] mod ribbon;`.

#![allow(dead_code)]

use egui::{Color32, Key, Modifiers, Pos2, Rect, Shape, Vec2, pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{By, NodeT, Queryable};
use soliddraft_app::app::{Automation, SolidDraftApp};
use soliddraft_app::command_line;
use soliddraft_app::document::{
    Command, Document, ExtrudeParams, FeatureId, PlaneKind, ProfileKind, Selection, SketchPlane,
};
use soliddraft_app::state::{EditorParams, Tool};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};
use std::time::Instant;

#[path = "render_steps.rs"]
pub mod render_steps;

use render_steps::HANG_GUARD;

pub type App = Harness<'static, SolidDraftApp>;

/// Containment and same-row comparisons, in logical points.
pub const TOLERANCE: f32 = 1.0;

pub const WINDOW: Vec2 = vec2(1440.0, 900.0);
/// Full-ribbon inspection without responsive group folding.
pub const EXPANDED_WINDOW: Vec2 = vec2(2240.0, 900.0);

/// The rendered harnesses share one adapter and the process-wide config; one at a time.
static GPU: Mutex<()> = Mutex::new(());

/// One acceptance case: the GPU to itself, a fresh config directory and a place for frames.
pub struct Case {
    dir: PathBuf,
    _gpu: MutexGuard<'static, ()>,
}

/// `name` with the characters Windows refuses in a file name replaced, so a frame named after
/// a `Debug` value, such as a layout, saves on every platform.
pub fn file_stem(name: &str) -> String {
    name.chars()
        .map(|c| if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') { '_' } else { c })
        .collect()
}

/// The caller's Cargo output directory, including external build targets.
pub fn target_dir() -> PathBuf {
    std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target"))
}

/// Starts a case. A missing renderer fails it: an acceptance run that skips is not one.
pub fn case(name: &str) -> Case {
    let gpu = GPU.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let _ = env_logger::try_init();
    let instance = egui_wgpu::wgpu::Instance::default();
    let adapters = pollster::block_on(instance.enumerate_adapters(egui_wgpu::wgpu::Backends::all()));
    assert!(!adapters.is_empty(), "this acceptance test requires a renderer");
    let dir = target_dir().join("ribbon-acceptance").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("config")).unwrap();
    soliddraft_app::file::set_config_dir(Some(dir.join("config")));
    Case { dir, _gpu: gpu }
}

impl Case {
    /// Runs the steps, and keeps the frame they failed on.
    pub fn run(&self, app: &mut App, steps: impl FnOnce(&mut App)) {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| steps(app)));
        if let Err(panic) = result {
            self.frame(app, "failure");
            std::panic::resume_unwind(panic);
        }
    }

    /// Where a named artefact of this case goes.
    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    /// Writes the current frame as `<name>.png`, and returns where.
    pub fn frame(&self, app: &mut App, name: &str) -> PathBuf {
        let path = self.dir.join(format!("{}.png", file_stem(name)));
        app.render().expect("the frame renders").save(&path).expect("the frame is written");
        path
    }
}

impl Drop for Case {
    fn drop(&mut self) {
        soliddraft_app::file::set_config_dir(None);
    }
}

/// The real app on a document, one window of 1440 by 900 at 1.0, drawing on demand.
pub fn app(doc: Document) -> App {
    app_at(doc, WINDOW, 1.0)
}

pub fn app_at(doc: Document, size: Vec2, pixels_per_point: f32) -> App {
    let mut app = Harness::builder()
        .with_size(size)
        .with_pixels_per_point(pixels_per_point)
        .with_step_dt(1.0 / 60.0)
        .renderer(render_steps::renderer())
        .build_eframe(move |cc| SolidDraftApp::new(cc, doc, Automation::default()));
    app.run_steps(10);
    render_steps::settle_display(&mut app);
    app
}

// ---------------------------------------------------------------------------
// Fixtures.

/// The real app without a GPU pass per step, for walks of thousands of frames that read
/// the shapes and never the pixels. [`Case::frame`] still renders on request.
pub fn app_unrendered(doc: Document, size: Vec2, pixels_per_point: f32) -> App {
    app_at(doc, size, pixels_per_point)
}

/// No features, body, selection, editor or sketch session.
pub fn blank() -> Document {
    Document::new("Ribbon acceptance", soliddraft_app::startup::kernel())
}

/// One extrusion, 60 by 40 by 20: volume 48000, six faces, twelve edges.
pub fn plate() -> Document {
    let mut doc = blank();
    doc.apply(Command::AddExtrude {
        params: ExtrudeParams {
            profile: ProfileKind::Rectangle { width: 60.0, height: 40.0 },
            depth: 20.0,
            ..Default::default()
        },
        via_assistant: false,
    })
    .unwrap();
    doc
}

/// One Top-plane sketch of a closed 60 by 40 rectangle, with nothing extruded from it.
pub fn sketch() -> Document {
    let mut doc = blank();
    let plane = SketchPlane::Reference { plane: PlaneKind::Top, offset: 0.0 };
    let sketch = doc.apply(Command::AddSketch { plane }).unwrap().unwrap();
    let mut drawing = soliddraft_sketch::Sketch::new();
    drawing.rectangle(soliddraft_sketch::P2::new(0.0, 0.0), 60.0, 40.0).unwrap();
    doc.apply(Command::EditSketch { id: sketch, sketch: drawing }).unwrap();
    doc
}

/// Leaves the field being typed in, which keeps its value. Enter would accept its form.
pub fn leave_field(app: &mut App) {
    let typed = app.ctx.memory(|m| m.focused()).expect("a field has the keyboard");
    app.ctx.memory_mut(|m| m.surrender_focus(typed));
}

/// Steps until a condition holds, with the ten-minute hang guard.
pub fn until(app: &mut App, what: &str, done: impl Fn(&App) -> bool) {
    let start = Instant::now();
    while !done(app) {
        assert!(start.elapsed() < HANG_GUARD, "still waiting for {what}");
        app.step();
    }
    render_steps::settle_display(app);
}

/// Like [`until`], for a condition that takes the GPU to come true.
pub fn until_rendered(app: &mut App, what: &str, done: impl Fn(&App) -> bool) {
    render_steps::rendered(app, |app| until(app, what, done));
}

// ---------------------------------------------------------------------------
// Input.

/// A press and release at a point, as a pointer makes them. Unlike a toolkit click it
/// reaches a disabled control too.
pub fn click_at(app: &mut App, point: Pos2) {
    app.hover_at(point);
    app.run_steps(3);
    press_and_release(app, point);
    app.run_steps(3);
}

fn press_and_release(app: &mut App, point: Pos2) {
    for pressed in [true, false] {
        app.event(egui::Event::PointerButton {
            pos: point,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::default(),
        });
        app.step();
    }
}

/// A click on what the viewport's id buffer shows at a point, once it is current. Menus,
/// rows and the widgets over the viewport are [`click_at`]: nothing tells them apart by
/// where they are on screen.
pub fn pick_at(app: &mut App, point: Pos2) {
    render_steps::rendered(app, |app| {
        let steps = render_steps::await_pick(app, point);
        app.run_steps(3_usize.saturating_sub(steps));
        press_and_release(app, point);
    });
    app.run_steps(3);
}

/// Clicks the one button of that name in a region.
pub fn click_button(app: &mut App, label: &str, within: Rect) {
    if app.query_all_by_role_and_label(egui::accesskit::Role::Button, label).next().is_none() {
        if label == "File" && app.query_by_label("Menu").is_some() {
            app.get_by_label("Menu").click();
            app.run_steps(8);
            app.get_by_label_contains("File").click();
            app.run_steps(8);
            return;
        } else if app.state().state.doc.features.iter().any(|f| f.name == label) && !app.state().state.tree_shown() {
            app.key_press(Key::F9);
            app.run_steps(8);
        }
    }
    let shown =
        app.query_all_by_role_and_label(egui::accesskit::Role::Button, label).any(|n| within.intersects(n.rect()));
    if !shown && open_more_menu(app, label) {
        let rect = button_rect(app, label, window(app));
        click_at(app, rect.center());
        return;
    }
    let rect = button_rect(app, label, within);
    click_at(app, rect.center());
}

/// Opens the tool strip's More menu that lists the tool named `label`, when the strip had
/// no room for its card. Returns whether a menu now shows it.
pub fn open_more_menu(app: &mut App, label: &str) -> bool {
    if app.query_all_by_role_and_label(egui::accesskit::Role::Button, label).next().is_some() {
        // A menu opened for an earlier tool still shows this one.
        return true;
    }
    let menus: Vec<Rect> = app
        .query_all(By::new().role(egui::accesskit::Role::Button))
        .filter(|n| n.accesskit_node().label().is_some_and(|l| l.starts_with("More ") && l.ends_with(" tools")))
        .map(|n| n.rect())
        .collect();
    for menu in menus {
        click_at(app, menu.center());
        app.run_steps(8);
        if app.query_all_by_role_and_label(egui::accesskit::Role::Button, label).next().is_some() {
            return true;
        }
        app.key_press(Key::Escape);
        app.run_steps(8);
    }
    false
}

/// Closes an open menu and leaves the tool in hand. An open More menu covers part of the view, so
/// a click meant for the view would land on it.
pub fn close_menu(app: &mut App) {
    if egui::Popup::is_any_open(&app.ctx) {
        app.key_press(Key::Escape);
        app.run_steps(8);
    }
    assert!(!egui::Popup::is_any_open(&app.ctx), "the menu closed");
}

/// The bounds of the one button of that name in a region.
pub fn button_rect(app: &App, label: &str, within: Rect) -> Rect {
    let found: Vec<Rect> = app
        .get_all_by_role_and_label(egui::accesskit::Role::Button, label)
        .map(|n| n.rect())
        .filter(|r| within.intersects(*r))
        .collect();
    assert_eq!(found.len(), 1, "one button {label} in {within:?}: {found:?}");
    found[0]
}

/// Every button in a region, by name, as assistive technology reads them.
pub fn buttons_in(app: &App, within: Rect) -> Vec<(String, Rect)> {
    app.query_all(By::new().role(egui::accesskit::Role::Button))
        .filter(|n| within.expand(TOLERANCE).contains_rect(n.rect()))
        .map(|n| (n.accesskit_node().label().map(|l| l.to_string()).unwrap_or_default(), n.rect()))
        .collect()
}

/// The whole window, as a region.
pub fn window(app: &App) -> Rect {
    app.ctx.content_rect()
}

/// A button as assistive technology reads it.
#[derive(Clone, Copy, Debug)]
pub struct Control {
    pub rect: Rect,
    pub enabled: bool,
    pub selected: bool,
}

/// The one button of that name in a region.
pub fn control(app: &App, label: &str, within: Rect) -> Control {
    let found: Vec<Control> = app
        .get_all_by_role_and_label(egui::accesskit::Role::Button, label)
        .filter(|n| within.intersects(n.rect()))
        .map(|n| {
            let node = n.accesskit_node();
            let selected = node.toggled() == Some(egui::accesskit::Toggled::True);
            Control { rect: n.rect(), enabled: !node.is_disabled(), selected }
        })
        .collect();
    assert_eq!(found.len(), 1, "one button {label} in {within:?}: {found:?}");
    found[0]
}

/// A ribbon tab, by the name it shows.
pub fn tab(app: &App, name: &str) -> Control {
    control(app, &format!("{name} tab"), window(app))
}

/// Selects a workspace by its stable id, independently of the tab strip.
pub fn switch_workspace(app: &mut App, id: &str) {
    use soliddraft_app::drawing::{DrawingAction, DrawingTab};
    use soliddraft_app::state::{AppAction, RibbonTab};

    let state = &mut app.state_mut().state;
    if state.drawing.is_active() {
        let tab = match id {
            "views" => DrawingTab::Views,
            "annotate" => DrawingTab::Annotate,
            "sheet" => DrawingTab::Sheet,
            "view" => DrawingTab::View,
            "assistant" => DrawingTab::Assistant,
            _ => panic!("unknown drawing workspace {id}"),
        };
        state.push(AppAction::Drawing(DrawingAction::SetTab(tab)));
    } else if state.assembly.is_active() {
        assert_eq!(id, "assembly", "the active assembly has one workspace");
    } else {
        let tab =
            RibbonTab::ALL.into_iter().find(|tab| tab.id() == id).unwrap_or_else(|| panic!("unknown workspace {id}"));
        state.ribbon_tab = tab;
    }
    settle_command(app);
}

/// The visible command palette at the left of the viewport.
pub fn palette_region(app: &App) -> Rect {
    let palette =
        egui::PanelState::load(&app.ctx, egui::Id::new("tool_palette")).expect("the tool palette is open").outer_rect;
    // The open side area starts on the palette's right edge; its rows are not the palette's.
    palette.shrink2(vec2(0.5, 0.0))
}

/// Reveals a palette command by stable id without running it.
pub fn reveal_command(app: &mut App, id: &str) -> Control {
    let command = soliddraft_app::commands::get(id).unwrap_or_else(|| panic!("unregistered command {id}"));
    let label = match id {
        "sketch" if !app.state().state.in_sketch() => "Start sketch".to_owned(),
        "smart_dimension" => "Smart Dimension".to_owned(),
        _ => command.label_in(&app.state().state),
    };
    let palette = palette_region(app);
    let on_strip = app
        .query_all_by_role_and_label(egui::accesskit::Role::Button, &label)
        .any(|node| palette.contains(node.rect().center()));
    if !on_strip {
        // The strip had no room for this tool's card: it is in its group's More menu.
        assert!(open_more_menu(app, &label), "missing palette command {id}");
        return control(app, &label, window(app));
    }
    app.get_all_by_role_and_label(egui::accesskit::Role::Button, &label)
        .find(|node| palette.contains(node.rect().center()))
        .unwrap_or_else(|| panic!("missing palette command {id}"))
        .scroll_to_me();
    app.run_steps(24);
    control(app, &label, palette_region(app))
}

/// The feature property panel's area in the side area, above the tree.
pub fn feature_panel(app: &App) -> Rect {
    if !soliddraft_app::feature_panel::active(&app.state().state) {
        return Rect::NOTHING;
    }
    soliddraft_app::feature_panel::area(&app.ctx).expect("the feature panel is drawn")
}

/// Opens the active tool's detailed controls using the options bar.
pub fn open_options(app: &mut App) {
    if app.state().state.in_sketch() {
        if !app.state().state.options_details {
            app.get_by_label("Sketch options").click();
            app.run_steps(8);
        }
    } else if app.state().state.editor.is_some() {
        // The feature panel's folded sections hold the rest of the form: unfold them all.
        // A section below the panel's fold takes a click once scrolled into view.
        for _ in 0..16 {
            let Some(label) =
                app.query_all_by_label_contains("Unfold ").next().and_then(|n| n.accesskit_node().label())
            else {
                break;
            };
            app.get_by_label(&label).scroll_to_me();
            app.run_steps(24);
            app.get_by_label(&label).click();
            app.run_steps(6);
        }
    } else if !app.state().state.options_details {
        let label = if app.state().state.assembly.is_active() {
            "Assembly options"
        } else if app.query_by_label("Sheet properties").is_some() {
            "Sheet properties"
        } else if app.state().state.drawing.is_active() || app.state().state.drawing.new.is_some() {
            "Drawing options"
        } else {
            "Details"
        };
        app.get_by_label(label).click();
        app.run_steps(8);
    }
}

/// Closes the details sheet before interacting with geometry beneath it.
pub fn close_options(app: &mut App) {
    // The feature panel sits beside the viewport and covers none of it.
    if app.query_by_label("Close options").is_some() {
        app.get_by_label("Close options").click();
        app.run_steps(8);
    }
}

/// Bounds of the painted sketch options sheet.
pub fn options_region(app: &App) -> Rect {
    let close = app.get_by_label("Close options").rect();
    fn visit(shape: &Shape, close: Rect, found: &mut Vec<Rect>) {
        match shape {
            Shape::Vec(shapes) => {
                for shape in shapes {
                    visit(shape, close, found);
                }
            }
            Shape::Rect(rect) if rect.rect.contains_rect(close) && rect.rect.height() > close.height() * 2.0 => {
                found.push(rect.rect)
            }
            _ => {}
        }
    }
    let mut found = Vec::new();
    for shape in &app.output().shapes {
        visit(&shape.shape, close, &mut found);
    }
    found.into_iter().min_by(|a, b| a.area().total_cmp(&b.area())).expect("the options sheet is painted")
}

pub fn click_option(app: &mut App, label: &str) {
    if app.query_all_by_label(label).next().is_none() && app.query_by_value(label).is_none() {
        open_options(app);
    }
    // What the bar has no room for is under its More button.
    if app.query_all_by_label(label).next().is_none() && app.query_by_value(label).is_none() {
        let more = app.query_all_by_label_contains("More (").next().map(|node| node.rect().center());
        more.into_iter().for_each(|at| click_at(app, at));
        app.run_steps(8);
    }
    for scroll in [true, false] {
        {
            let node = app
                .query_all_by_role_and_label(egui::accesskit::Role::CheckBox, label)
                .next()
                .or_else(|| app.query_all_by_label(label).next())
                .or_else(|| app.query_by_value(label))
                .unwrap_or_else(|| panic!("missing option {label}"));
            if scroll {
                node.scroll_to_me();
            } else {
                node.click();
            }
        }
        app.run_steps(if scroll { 24 } else { 8 });
    }
}

pub fn run_command(app: &mut App, id: &str) {
    let command = soliddraft_app::commands::get(id).unwrap_or_else(|| panic!("unregistered command {id}"));
    app.state_mut().state.run_command(command);
    settle_command(app);
    if matches!(id, "sketch_diagnostics" | "check_sketch_feature") && app.state().state.in_sketch() {
        open_options(app);
    }
}

// Projection-based clicks must use the camera pose that will receive them.
fn settle_command(app: &mut App) {
    app.run_steps(4);
    let pose = |app: &App| {
        let camera = &app.state().state.viewport.camera;
        [camera.target.x, camera.target.y, camera.target.z, camera.distance, camera.yaw, camera.pitch]
    };
    let mut last = pose(app);
    let mut quiet = 0;
    let start = Instant::now();
    while quiet < 4 {
        assert!(start.elapsed() < HANG_GUARD, "the command's view transition never settles");
        app.step();
        let now = pose(app);
        quiet = if now == last { quiet + 1 } else { 0 };
        last = now;
    }
    render_steps::settle_display(app);
}

/// Clicks a quick-access command above the ribbon tabs.
pub fn click_quick_access(app: &mut App, label: &str) {
    let bounds = window(app);
    let bar = Rect::from_min_max(bounds.min, pos2(bounds.right(), bounds.top() + soliddraft_app::theme::MENU_HEIGHT));
    click_button(app, label, bar);
}

/// Rests the pointer on a control and reads only that control's tooltip node.
pub fn tooltip(app: &mut App, rect: Rect) -> String {
    let (control, tree) = app
        .get_all(By::new().role(egui::accesskit::Role::Button))
        .find(|n| n.rect() == rect)
        .expect("the control has an accessibility node")
        .accesskit_node()
        .locate();
    app.hover_at(rect.center());
    app.run_steps(36);
    let hovered = app.ctx.interaction_snapshot(|s| s.contains_pointer.iter().copied().collect::<Vec<_>>());
    let widget = hovered.into_iter().find(|id| id.accesskit_id() == control).expect("the control is hovered");
    let tooltip_id = egui::Tooltip::tooltip_id(widget, 0).accesskit_id();
    let tooltip = app.get(By::new().predicate(move |n| n.locate() == (tooltip_id, tree)));
    let said: Vec<String> = tooltip
        .query_all(By::new().role(egui::accesskit::Role::Label))
        .filter_map(|n| n.accesskit_node().value())
        .collect();
    let rest = window(app).center();
    app.hover_at(rest);
    app.run_steps(2);
    said.join("\n")
}

/// Where an entry of an open top menu is.
pub fn menu_entry(app: &App, name: &str, entry: &str) -> Rect {
    let found: Vec<Rect> = app.query_all(By::new().label_contains(entry)).map(|n| n.rect()).collect();
    assert_eq!(found.len(), 1, "one entry {entry} in {name}: {found:?}");
    found[0]
}

/// Opens a top menu and clicks an entry.
pub fn menu(app: &mut App, name: &str, entry: &str) {
    let area = window(app);
    click_button(app, name, area);
    click_at(app, menu_entry(app, name, entry).center());
    app.run_steps(4);
}

pub fn open_tree(app: &mut App) {
    if !app.state().state.tree_shown() {
        app.key_press(Key::F9);
        app.run_steps(8);
    }
}

/// Closes the side area, for a check that clicks or measures the viewport at the width it
/// has without the tree beside it.
pub fn close_tree(app: &mut App) {
    if app.state().state.tree_shown() {
        app.key_press(Key::F9);
        app.run_steps(8);
    }
}

/// Clicks a document tab. "Tree" and "Values" are panes of the side area, chosen by
/// their icons in the left strip (see [`show_pane`]).
pub fn document_tab(app: &mut App, title: &str) {
    match title {
        "Tree" => return show_pane(app, soliddraft_app::panels::Pane::Tree),
        "Values" => return show_pane(app, soliddraft_app::panels::Pane::Values),
        _ => {}
    }
    let rect = title_rect(app, title);
    click_at(app, rect.center());
    app.run_steps(4);
}

/// The icon strip at the window's left edge.
pub fn left_bar(app: &App) -> Rect {
    egui::PanelState::load(&app.ctx, egui::Id::new("left_bar")).expect("the left bar is laid out").outer_rect
}

/// Shows `pane` in the side area by clicking its icon in the left strip, unless it
/// already shows there.
pub fn show_pane(app: &mut App, pane: soliddraft_app::panels::Pane) {
    if app.state().state.pane_shown(pane) {
        return;
    }
    let label = soliddraft_app::left_bar::pane_label(&app.state().state, pane);
    let rect = control(app, label, left_bar(app)).rect;
    click_at(app, rect.center());
    app.run_steps(8);
    assert!(app.state().state.pane_shown(pane), "the {label} icon shows its pane");
}

/// Gives the Manufacturing information pane most of the side column, under a short tree
/// that keeps the column's width while the pane is closed, with only the named sections
/// of it unfolded, so what a check clicks is on screen.
pub fn pmi_sections(app: &mut App, sections: &[&str]) {
    use soliddraft_app::panels::{Pane, SidePanes};
    let state = &mut app.state_mut().state;
    state.layout.panes = SidePanes { tree: true, pmi: true, ..SidePanes::NONE };
    state.layout.split_weights[Pane::Tree.index()] = 0.1;
    state.layout.split_weights[Pane::Pmi.index()] = 4.0;
    state.show_pane(Pane::Pmi);
    for title in ["Add item", "Change item", "Items", "Part notes", "Views", "Interview", "Stack"] {
        state.feature_panel.set_open("pmi", title, sections.contains(&title));
    }
    app.run_steps(8);
}

/// A press and release that stops on the frame the click lands in: the next `render` is
/// the first paint of whatever it changed.
pub fn click_for_first_paint(app: &mut App, point: Pos2) {
    app.hover_at(point);
    app.run_steps(3);
    for pressed in [true, false] {
        app.event(egui::Event::PointerButton {
            pos: point,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::default(),
        });
        app.step();
    }
}

/// Two quick presses at a point, as a pointer makes them.
pub fn double_click_at(app: &mut App, point: Pos2) {
    app.hover_at(point);
    app.run_steps(3);
    for pressed in [true, false, true, false] {
        app.event(egui::Event::PointerButton {
            pos: point,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::default(),
        });
        app.step();
    }
    app.run_steps(3);
}

/// Clicks a world point in the viewport, as a user picks a face or an edge.
pub fn click_world(app: &mut App, world: glam::Vec3) {
    let point = {
        let state = &app.state().state;
        state.viewport.camera.project(world, state.viewport.rect).expect("the point is on screen")
    };
    pick_at(app, point);
}

/// Types a value into a numeric field: click, select all, type, Enter.
pub fn type_field(app: &mut App, label: &str, value: &str) {
    open_form_sheet_for(app, label);
    let rect = app.get_by_label(label).rect();
    click_at(app, rect.center());
    app.key_press_modifiers(Modifiers::COMMAND, Key::A);
    app.get_by_label(label).type_text(value);
    app.run_steps(3);
    // Enter would accept the form: leave the field, as a click elsewhere does.
    app.ctx.memory_mut(|m| m.focused().into_iter().for_each(|id| m.surrender_focus(id)));
    app.run_steps(4);
}

/// A node's accessible name, or nothing.
pub fn label_of(node: &egui_kittest::Node<'_>) -> String {
    node.accesskit_node().label().map(|l| l.to_string()).unwrap_or_default()
}

/// Opens the form's More sheet when the bar has no room for the field named `label`.
pub fn open_form_sheet_for(app: &mut App, label: &str) {
    if app.query_all_by_label(label).next().is_some() {
        return;
    }
    let more = app
        .query_all(By::new().role(egui::accesskit::Role::Button))
        .find(|n| n.accesskit_node().label().is_some_and(|l| l.starts_with("More (")))
        .map(|n| n.rect());
    if let Some(more) = more {
        click_at(app, more.center());
        app.run_steps(8);
    }
}

/// The command line's field.
pub fn input_rect(app: &App) -> Rect {
    app.get_by_label("Command line").rect()
}

/// Clicks the command line, types a line and presses Enter.
pub fn type_command(app: &mut App, line: &str) {
    let rect = input_rect(app);
    click_at(app, rect.center());
    assert!(app.get_by_label("Command line").is_focused(), "the pointer focuses the command line");
    app.get_by_label("Command line").type_text(line);
    app.run_steps(3);
    app.key_press(Key::Enter);
    app.run_steps(6);
}

// ---------------------------------------------------------------------------
// Reading the frame.

/// A piece of text the last frame painted, with the part of it that can be seen.
#[derive(Clone, Debug)]
pub struct Painted {
    pub text: String,
    /// What shows: the ink, cut to the clip and the window.
    pub rect: Rect,
    /// All the ink, however much of it shows.
    pub full: Rect,
    /// The text of each row, as it wrapped.
    pub rows: Vec<String>,
    pub color: Color32,
}

fn walk(shape: &Shape, clip: Rect, found: &mut Vec<Painted>) {
    match shape {
        Shape::Vec(shapes) => shapes.iter().for_each(|s| walk(s, clip, found)),
        Shape::Text(text) => {
            let full = text.visual_bounding_rect();
            let rect = full.intersect(clip);
            if rect.is_positive() {
                let rows = text.galley.rows.iter().map(|row| row.text().trim_end().to_owned()).collect();
                let format = text.galley.job.sections.first().map(|s| s.format.color);
                let color = text.override_text_color.or(format).filter(|c| *c != Color32::PLACEHOLDER);
                let color = color.unwrap_or(text.fallback_color).gamma_multiply(text.opacity_factor);
                found.push(Painted { text: text.galley.text().to_owned(), rect, full, rows, color });
            }
        }
        _ => {}
    }
}

fn walk_images(shape: &Shape, found: &mut Vec<Rect>) {
    match shape {
        Shape::Vec(shapes) => shapes.iter().for_each(|s| walk_images(s, found)),
        Shape::Rect(rect) if rect.fill_texture_id() != egui::TextureId::default() => found.push(rect.rect),
        Shape::Mesh(mesh) if mesh.texture_id != egui::TextureId::default() => found.push(mesh.calc_bounds()),
        _ => {}
    }
}

/// The images in a frame's shapes, in paint order, as opposed to its text and lines.
pub fn images(shapes: &[egui::epaint::ClippedShape]) -> Vec<Rect> {
    let mut found = Vec::new();
    for clipped in shapes {
        walk_images(&clipped.shape, &mut found);
    }
    found
}

/// The images the last frame drew in a region.
pub fn images_in(app: &App, region: Rect) -> Vec<Rect> {
    let mut found = images(&app.output().shapes);
    found.retain(|r| region.expand(TOLERANCE).contains_rect(*r));
    found
}

fn walk_order(shape: &Shape, found: &mut Vec<(Option<String>, Rect)>) {
    match shape {
        Shape::Vec(shapes) => shapes.iter().for_each(|s| walk_order(s, found)),
        Shape::Noop => {}
        Shape::Text(text) => found.push((Some(text.galley.text().to_owned()), text.visual_bounding_rect())),
        art => found.push((None, art.visual_bounding_rect())),
    }
}

/// The art of a button: whatever was drawn on it, raster or strokes, in the run of shapes
/// up to its label. Paint order keeps out what a row covers on the layers underneath.
pub fn art_on(app: &App, button: Rect, label: &str) -> Rect {
    let mut shapes = Vec::new();
    for clipped in &app.output().shapes {
        walk_order(&clipped.shape, &mut shapes);
    }
    let on = |r: &Rect| button.expand(TOLERANCE).contains_rect(*r);
    let Some(end) = shapes.iter().rposition(|(text, r)| text.as_deref() == Some(label) && button.intersects(*r)) else {
        return Rect::NOTHING;
    };
    let run = shapes[..end].iter().rev().take_while(|(text, r)| text.is_none() && on(r));
    let art = run.map(|(_, r)| *r).filter(|r| (r.size() - button.size()).length() > 2.0 * TOLERANCE);
    art.fold(Rect::NOTHING, Rect::union)
}

/// The text in the last frame that a user can see, cut to its clip and to the window.
pub fn painted(app: &App) -> Vec<Painted> {
    let window = window(app);
    let mut found = Vec::new();
    for clipped in &app.output().shapes {
        walk(&clipped.shape, clipped.clip_rect.intersect(window), &mut found);
    }
    found
}

/// The painted text inside a region.
pub fn painted_in(app: &App, region: Rect) -> Vec<Painted> {
    painted(app).into_iter().filter(|p| region.expand(TOLERANCE).contains_rect(p.rect)).collect()
}

/// The collapsed bottom bar, as the frame laid it out.
pub fn band(app: &App) -> Rect {
    egui::PanelState::load(&app.ctx, command_line::bar_id()).expect("the bar was laid out").outer_rect
}

/// Clicks the status on the bar at its right end, which stays where it is when a message
/// leaves the bar and the rest of the status moves over.
pub fn click_status(app: &mut App) {
    let status = button_rect(app, "Status details", band(app));
    click_at(app, status.right_center() - egui::vec2(4.0, 0.0));
}

/// Everything the status says: what the bar paints, then the details behind it, opened
/// and closed again with the pointer.
pub fn status_lines(app: &mut App) -> Vec<String> {
    let band = band(app);
    let mut lines: Vec<String> = painted_in(app, band).into_iter().map(|p| p.text).collect();
    click_status(app);
    app.run_steps(3);
    let opened = painted(app);
    lines.extend(opened.iter().filter(|p| p.rect.bottom() <= band.top() + TOLERANCE).map(|p| p.text.clone()));
    click_status(app);
    app.run_steps(3);
    lines
}

/// The group captions of the open ribbon tab, left to right: the lowest row of its text.
pub fn title_rect(app: &App, title: &str) -> Rect {
    let with_ext = format!("{title}.dwprt");
    painted(app)
        .into_iter()
        .find(|p| p.text == title || p.text == with_ext)
        .unwrap_or_else(|| panic!("no title {title} in the frame"))
        .rect
}

// ---------------------------------------------------------------------------
// The state a no-op must leave alone.

/// The document and the session around it, for comparing before and after.
#[derive(Clone, Debug, PartialEq)]
pub struct Fingerprint {
    pub features: Vec<String>,
    pub body: Option<String>,
    pub selection: Option<Selection>,
    pub undo_depth: usize,
    pub redo_depth: usize,
    pub dirty: bool,
    pub camera: [f32; 6],
    pub workspace: (bool, bool),
    pub editor: Option<(Option<FeatureId>, EditorParams)>,
    pub sketch_tool: Option<Tool>,
    pub history: Vec<String>,
    pub recent: Vec<String>,
}

impl Fingerprint {
    /// For a start that really ran and was cancelled: the same part and session, with the
    /// recent commands free to have recorded it.
    pub fn without_history(mut self) -> Self {
        self.history.clear();
        self.recent.clear();
        self
    }
}

pub fn fingerprint(app: &App) -> Fingerprint {
    let state = &app.state().state;
    let doc = &state.doc;
    let c = &state.viewport.camera;
    Fingerprint {
        features: doc.features.iter().map(|f| format!("{:?} {} {:?}", f.id, f.name, f.kind)).collect(),
        body: doc.display_body().map(|b| format!("{b:?}")),
        selection: doc.selection,
        undo_depth: doc.undo_depth(),
        redo_depth: doc.redo_depth(),
        dirty: doc.dirty,
        camera: [c.target.x, c.target.y, c.target.z, c.distance, c.yaw, c.pitch],
        workspace: (state.drawing.is_active(), state.assembly.is_active()),
        editor: state.editor.as_ref().map(|e| (e.target, e.params.clone())),
        sketch_tool: state.sketch.as_ref().map(|s| s.tool),
        history: state.command_line.history.clone(),
        recent: state.commands.recent.clone(),
    }
}

/// Reopening recomputes curve coordinates; topology and values must survive within 1e-9 mm.
pub fn assert_sketch_close(actual: &soliddraft_app::sketch::Sketch, expected: &soliddraft_app::sketch::Sketch) {
    assert_values_close(actual, expected, 1e-9);
}

pub fn assert_values_close<T: serde::Serialize>(actual: &T, expected: &T, tolerance: f64) {
    fn compare(actual: &serde_json::Value, expected: &serde_json::Value, tolerance: f64) {
        match (actual, expected) {
            (serde_json::Value::Number(a), serde_json::Value::Number(b)) => {
                assert!((a.as_f64().unwrap() - b.as_f64().unwrap()).abs() <= tolerance, "{a} != {b}");
            }
            (serde_json::Value::Array(a), serde_json::Value::Array(b)) => {
                assert_eq!(a.len(), b.len());
                for (a, b) in a.iter().zip(b) {
                    compare(a, b, tolerance);
                }
            }
            (serde_json::Value::Object(a), serde_json::Value::Object(b)) => {
                assert_eq!(a.keys().collect::<Vec<_>>(), b.keys().collect::<Vec<_>>());
                for (key, value) in a {
                    compare(value, &b[key], tolerance);
                }
            }
            _ => assert_eq!(actual, expected),
        }
    }
    compare(&serde_json::to_value(actual).unwrap(), &serde_json::to_value(expected).unwrap(), tolerance);
}

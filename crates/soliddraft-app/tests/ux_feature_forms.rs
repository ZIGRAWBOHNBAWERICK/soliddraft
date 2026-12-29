//! Edit Suite forms, pane access and sketch completion through the real app.

#[path = "support/ui.rs"]
mod ribbon;
#[path = "support/ux_tools.rs"]
mod ux_tools;

use egui::{Key, Rect, vec2};
use egui_kittest::kittest::Queryable;
use ribbon::App;
use soliddraft_app::{
    document::{FeatureKind, PlaneKind, Reference, Selection},
    state::{AppAction, EditorParams},
};
use ux_tools::{Case, Look, STANDARD, launch, settle};

fn bar(app: &App) -> Rect {
    soliddraft_app::options_bar::shown_rect(&app.ctx).expect("the options bar is drawn")
}

fn suite(app: &mut App) {
    settle(app);
}

/// The side area, which is the feature's property panel while a form is open.
fn panel(app: &App) -> Rect {
    ribbon::feature_panel(app)
}

fn click_panel(app: &mut App, label: &str) {
    let rect = ribbon::control(app, label, panel(app)).rect;
    ribbon::click_at(app, rect.center());
    settle(app);
}

fn click(app: &mut App, label: &str) {
    let rect = app.get_by_label(label).rect();
    ribbon::click_at(app, rect.center());
    settle(app);
}

#[test]
fn every_feature_form_opens_in_the_panel_with_its_actions_on_top() {
    let mut case = Case::new("feature-forms");
    for (id, sketch) in [
        ("extrude", true),
        ("revolve", true),
        ("sweep", true),
        ("loft", true),
        ("cut", true),
        ("fillet", false),
        ("chamfer", false),
        ("hole", false),
        ("linear_pattern", false),
        ("circular_pattern", false),
        ("reference_plane", false),
        ("mirror", false),
        ("draft", false),
        ("shell", false),
        ("offset", false),
        ("thicken", false),
        ("lattice", false),
        ("gyroid", false),
        ("fill", false),
    ] {
        let mut doc = if sketch { ribbon::sketch() } else { ribbon::plate() };
        if id == "cut" {
            doc.apply(soliddraft_app::document::Command::AddExtrude {
                params: soliddraft_app::document::ExtrudeParams::default(),
                via_assistant: false,
            })
            .unwrap();
        }
        let mut app = launch(doc, STANDARD);
        suite(&mut app);
        // The bar's whole width: with the side column beside it more forms need their sheet.
        ribbon::close_tree(&mut app);
        case.run(&mut app, |case, app| {
            if sketch {
                let id = app.state().state.doc.features[0].id;
                app.state_mut().state.doc.selection = Some(Selection::Feature(id));
            }
            ribbon::run_command(app, id);
            settle(app);
            assert!(app.state().state.editor.is_some(), "{id} opens a form");
            let title = app.state().state.editor.as_ref().unwrap().title();
            assert!(app.query_all_by_label(&format!("Active tool: {title}")).next().is_some());
            assert!(app.query_all_by_label(&format!("Feature panel: {title}")).next().is_some(), "{id}: the panel");
            let top = |app: &App| {
                ["OK", "Cancel"].map(|label| {
                    let button = ribbon::control(app, label, panel(app)).rect;
                    assert!(panel(app).contains_rect(button), "{id}: {label} is in the panel");
                    button
                })
            };
            let before_unfold = top(app);
            assert!(before_unfold.iter().all(|r| r.top() < panel(app).top() + 80.0), "{id}: OK and Cancel lead");
            assert!(!ribbon::painted(app).iter().any(|p| p.text == "Properties"));
            case.frame(app, id);
            // Unfolding every section keeps OK and Cancel where they were.
            ribbon::open_options(app);
            assert_eq!(top(app), before_unfold, "{id}: unfolding moves no action");
            case.frame(app, &format!("{id}-unfolded"));
            let before = ribbon::fingerprint(app);
            click_panel(app, "Cancel");
            assert!(app.state().state.editor.is_none());
            assert_eq!(ribbon::fingerprint(app).features, before.features);
        });
    }
}

/// A filled path is a sheet in a body of its own, beside the part's solid.
#[test]
fn a_filled_path_shows_as_a_sheet_beside_the_solid() {
    use soliddraft_kernel_api::{PathSegment, ShapeEdit, Sweep, SweepOrientation};
    let mut case = Case::new("fill");
    let mut doc = ribbon::plate();
    let corners = [[60.0, 0.0, 30.0], [60.0, 40.0, 45.0], [0.0, 40.0, 30.0], [0.0, 0.0, 30.0]];
    let path = Sweep {
        start: [0.0, 0.0, 30.0],
        segments: corners
            .iter()
            .enumerate()
            .map(|(i, to)| PathSegment::Line { id: format!("side{}", i + 1), to: *to, corner_axis: None })
            .collect(),
        orientation: SweepOrientation::Fixed,
        offset: None,
    };
    doc.apply(soliddraft_app::document::Command::AddFeature(FeatureKind::Shape(ShapeEdit::Fill { path }))).unwrap();
    let mut app = launch(doc, STANDARD);
    suite(&mut app);
    case.run(&mut app, |case, app| {
        assert_eq!(app.state().state.doc.model().live_bodies().len(), 2, "the sheet is a body of its own");
        case.frame(app, "filled-path");
    });
}

#[test]
fn typed_feature_edits_commit_once_and_refused_sizes_survive_resizing() {
    let mut case = Case::new("feature-form-edits");
    let mut app = launch(ribbon::plate(), STANDARD);
    suite(&mut app);
    case.run(&mut app, |case, app| {
        let feature = app.state().state.doc.features[0].id;
        app.state_mut().state.push(AppAction::Editor(soliddraft_app::app::EditorAction::EditFeature(feature)));
        settle(app);
        let before = ribbon::fingerprint(app);
        ribbon::type_field(app, "Depth value", "24");
        settle(app);
        if app.state().state.editor.is_some() {
            click_panel(app, "OK");
        }
        assert!(app.state().state.editor.is_none());
        assert!(matches!(&app.state().state.doc.features[0].kind, FeatureKind::Extrude(p) if p.depth == 24.0));
        assert_eq!(ribbon::fingerprint(app).undo_depth, before.undo_depth + 1);
        ribbon::run_command(app, "undo");
        settle(app);
        assert!(matches!(&app.state().state.doc.features[0].kind, FeatureKind::Extrude(p) if p.depth == 20.0));

        ribbon::run_command(app, "fillet");
        settle(app);
        let at = app.get_by_label("Radius value").rect();
        ribbon::click_at(app, at.center());
        app.key_press_modifiers(egui::Modifiers::COMMAND, Key::A);
        app.get_by_label("Radius value").type_text("-2");
        settle(app);
        app.key_press(Key::Enter);
        settle(app);
        assert!(app.state().state.editor.is_some(), "Enter takes no size below nothing");
        assert!(ribbon::painted(app).iter().any(|p| p.text == "Enter a value above 0 mm"));
        assert!(
            matches!(&app.state().state.editor.as_ref().unwrap().params, EditorParams::Fillet(p) if p.radius > 0.0)
        );
        case.frame(app, "refused-radius");
        app.set_size(vec2(640.0, 600.0));
        settle(app);
        ribbon::open_options(app);
        assert!(app.get_by_label("Radius value").value().is_some_and(|v| v.contains("-2")));
        assert!(panel(app).contains_rect(app.get_by_label("OK").rect()));
        case.frame(app, "refused-radius-small");
        click_panel(app, "Cancel");
    });
}

#[test]
fn hole_positions_and_blind_depth_are_in_the_sheet_without_moving_ok() {
    let mut case = Case::new("feature-form-hole");
    let mut app = launch(ribbon::plate(), STANDARD);
    suite(&mut app);
    case.run(&mut app, |case, app| {
        ribbon::run_command(app, "hole");
        settle(app);
        let ok = app.get_by_label("OK").rect();
        click_panel(app, "Hole Wizard Positions tab");
        app.get_by_label("Add hole point").scroll_to_me();
        app.run_steps(24);
        click(app, "Add hole point");
        assert!(
            matches!(&app.state().state.editor.as_ref().unwrap().params, EditorParams::Hole(p) if p.points.len() == 2)
        );
        assert_eq!(app.get_by_label("OK").rect(), ok, "the positions open below OK without moving it");
        assert!(panel(app).contains_rect(ok));
        case.frame(app, "positions");
        click_panel(app, "Cancel");
        assert!(app.state().state.editor.is_none());
    });
}

#[test]
fn tree_and_values_are_one_optional_pane_and_sketch_closes_from_the_bar() {
    let mut case = Case::new("edit-suite-panes-sketch");
    let mut app = launch(ribbon::blank(), Look { size: vec2(960.0, 600.0), pixels_per_point: 2.0, ..STANDARD });
    suite(&mut app);
    case.run(&mut app, |case, app| {
        assert!(app.state().state.tree_shown(), "part starts with its tree shown");
        assert!(!ribbon::painted(app).iter().any(|p| p.text == "Properties"));
        ribbon::run_command(app, "configuration_grid");
        settle(app);
        assert!(app.state().state.tree_shown());
        assert!(app.query_all_by_label("New global name").next().is_some(), "Values content is active");
        assert!(!ribbon::painted(app).iter().any(|p| p.text == "Properties"));
        case.frame(app, "values");
        app.key_press(Key::F9);
        settle(app);
        assert!(!app.state().state.tree_shown());
        app.state_mut().state.doc.selection = Some(Selection::Reference(Reference::Plane(PlaneKind::Top)));
        ribbon::run_command(app, "sketch");
        settle(app);
        assert!(app.state().state.in_sketch());
        let palette = egui::PanelState::load(&app.ctx, egui::Id::new("tool_palette")).unwrap().outer_rect;
        assert!(palette.contains_rect(app.get_by_label("Close sketch").rect()), "Close sketch is on the tool strip");
        assert!(!ribbon::painted_in(app, palette).iter().any(|p| p.text == "Exit"));
        let actions = ribbon::buttons_in(app, bar(app));
        assert!(!actions.iter().any(|(label, _)| matches!(label.as_str(), "OK" | "Cancel")));
        ribbon::run_command(app, "sketch_line");
        let canvas = app.state().state.viewport.rect;
        for at in [canvas.center() + vec2(-40.0, 40.0), canvas.center() + vec2(40.0, 40.0)] {
            assert!(canvas.contains(at));
            ribbon::click_at(app, at);
        }
        settle(app);
        assert!(app.state().state.sketch.as_ref().unwrap().sketch.drawn().count() > 0);
        // The sketch's status is beside Close sketch on the tool strip.
        let status = ribbon::painted_in(app, palette).into_iter().find(|p| p.text == "Under defined").unwrap();
        assert_eq!(status.color, soliddraft_app::theme::edit_suite::UNDER_DEFINED_LABEL);
        let image = case.frame(app, "close-sketch");
        let close = app.get_by_label("Close sketch").rect();
        let ppp = app.ctx.pixels_per_point();
        assert_eq!(
            image.get_pixel(((close.left() + 6.0) * ppp) as u32, (close.center().y * ppp) as u32).0,
            soliddraft_app::theme::edit_suite::DANGER.to_array(),
            "Close sketch keeps the approved red fill on charcoal chrome"
        );
        ribbon::click_button(app, "Close sketch", palette);
        settle(app);
        assert!(!app.state().state.in_sketch());
        assert!(app.state().state.editor.is_none());
        assert_eq!(app.state().state.doc.features.len(), 1, "closing saves the sketch without adding a feature");
        ribbon::show_pane(app, soliddraft_app::panels::Pane::Tree);
        let row = ribbon::control(app, "Sketch1", ribbon::window(app)).rect;
        assert!(ribbon::painted_in(app, row).iter().any(|p| p.text == "(-) Sketch1"));
        assert_eq!(app.state().state.doc.features[0].name, "Sketch1", "the prefix is display only");
        case.frame(app, "closed-sketch");
        assert!(!ribbon::painted(app).iter().any(|p| p.text == "Properties"));
    });
}

#[test]
fn face_and_edge_selection_show_the_dimensions_of_every_built_feature() {
    use soliddraft_app::document::{Command, ExtrudeParams, ProfileKind};
    use soliddraft_app::viewport::dimensions::DimensionTarget;
    let mut case = Case::new("edit-suite-all-dimensions");
    let mut doc = ribbon::plate();
    let first = doc.features[0].id;
    let second = doc
        .apply(Command::AddExtrude {
            params: ExtrudeParams {
                profile: ProfileKind::Rectangle { width: 30.0, height: 20.0 },
                depth: 30.0,
                ..Default::default()
            },
            via_assistant: false,
        })
        .unwrap()
        .unwrap();
    let mut app = launch(doc, STANDARD);
    suite(&mut app);
    case.run(&mut app, |case, app| {
        app.state_mut().state.doc.selection = None;
        settle(app);
        ribbon::click_world(app, glam::Vec3::new(0.0, 0.0, 30.0));
        settle(app);
        assert!(matches!(app.state().state.doc.selection, Some(Selection::Face(_))));
        for feature in [first, second] {
            assert!(
                app.state().state.viewport.dimensions.iter().any(|d| d.target == DimensionTarget::Feature(feature)),
                "dimensions include feature {feature}"
            );
        }
        case.frame(app, "face-all-dimensions");
        let edge = app.state().state.doc.edges.iter().find(|e| (e.midpoint.z - 30.0).abs() < 1e-9).unwrap().clone();
        ribbon::click_world(app, edge.midpoint);
        settle(app);
        assert_eq!(app.state().state.doc.selection, Some(Selection::Edge(edge.id)));
        for feature in [first, second] {
            assert!(
                app.state().state.viewport.dimensions.iter().any(|d| d.target == DimensionTarget::Feature(feature))
            );
        }
        case.frame(app, "edge-all-dimensions");
    });
}

#[test]
fn plane_picker_and_repair_use_the_same_bar_and_sheet() {
    use soliddraft_app::{
        document::{RefKind, RepairItem},
        state::FeatureEditor,
    };
    let mut case = Case::new("feature-form-picks-repair");
    let mut app = launch(ribbon::blank(), STANDARD);
    suite(&mut app);
    case.run(&mut app, |case, app| {
        ribbon::run_command(app, "sketch");
        settle(app);
        assert!(matches!(app.state().state.editor.as_ref().map(|e| &e.params), Some(EditorParams::PickPlane)));
        assert!(app.query_all_by_label("OK").next().is_none());
        let options = panel(app);
        assert_eq!(
            app.get_all_by_role_and_label(egui::accesskit::Role::Button, "Top plane")
                .filter(|n| options.intersects(n.rect()))
                .count(),
            1,
            "plane selection has one set of controls in the panel"
        );
        case.frame(app, "plane-picker");
        click_panel(app, "Cancel");
        app.state_mut().state.editor = Some(FeatureEditor::new(
            None,
            EditorParams::Repair {
                items: vec![
                    RepairItem { index: 0, kind: RefKind::Edge, label: "Missing edge".into() },
                    RepairItem { index: 1, kind: RefKind::Face, label: "Missing face".into() },
                ],
                chosen: vec![None, None],
                active: 0,
            },
            None,
        ));
        settle(app);
        click_panel(app, "Next");
        assert!(matches!(
            app.state().state.editor.as_ref().map(|e| &e.params),
            Some(EditorParams::Repair { active: 1, .. })
        ));
        ribbon::open_options(app);
        case.frame(app, "repair-list");
        click_panel(app, "Cancel");
        assert!(app.state().state.editor.is_none());
    });
}

#[test]
fn assembly_and_drawing_panes_start_open_and_keep_part_visibility_separate() {
    use soliddraft_app::{assembly::AssemblyAction, drawing::DrawingAction};
    let mut case = Case::new("edit-suite-document-panes");
    let mut app = launch(ribbon::plate(), STANDARD);
    suite(&mut app);
    case.run(&mut app, |case, app| {
        assert!(app.state().state.tree_shown(), "part starts with its tree shown");
        app.key_press(Key::F9);
        settle(app);
        assert!(!app.state().state.tree_shown());
        app.state_mut().state.push(AppAction::Assembly(AssemblyAction::New));
        settle(app);
        assert!(app.state().state.assembly.is_active());
        assert!(app.state().state.tree_shown());
        assert!(!ribbon::painted(app).iter().any(|p| p.text == "Properties"));
        case.frame(app, "assembly-pane");
        let part = app.state().state.doc.name.clone();
        ribbon::document_tab(app, &part);
        settle(app);
        assert!(!app.state().state.assembly.is_active());
        assert!(!app.state().state.tree_shown(), "part keeps its hidden pane");
        app.state_mut().state.push(AppAction::Drawing(DrawingAction::MakeDrawing));
        settle(app);
        app.state_mut().state.push(AppAction::Drawing(DrawingAction::CreateDrawing));
        settle(app);
        assert!(app.state().state.drawing.is_active());
        assert!(app.state().state.tree_shown());
        assert!(!ribbon::painted(app).iter().any(|p| p.text == "Properties"));
        case.frame(app, "drawing-pane");
    });
}

/// Wrap asks for its sketch, then for the face. A click on the plate's top fills the form,
/// and OK raises the sketched rectangle off it by 1.
#[test]
fn a_wrap_takes_its_sketch_then_a_face_and_raises_the_outline() {
    use soliddraft_assistant::ToolHost;
    let mut case = Case::new("wrap");
    let mut doc = ribbon::plate();
    let rectangle = serde_json::json!({"shape":"rectangle","center":[0,0,12],"width":24,"height":12});
    let answer = soliddraft_app::command_tools::CommandTools {
        doc: &mut doc,
        book: &mut soliddraft_app::command_tools::ProposalBook::default(),
        surface: soliddraft_app::command_tools::Surface::Mcp,
        drawing: None,
    }
    .call(
        "sketch",
        serde_json::json!({"plane":"top","offset":12,"shapes":[rectangle]}),
        &soliddraft_assistant::Caller::Mcp { client: "wrap form".into() },
    );
    assert!(!answer.is_error, "{}", answer.content);
    let sketch = doc.features.last().unwrap().id;
    let body = doc.display_body().unwrap();
    let before = doc.kernel().mass_properties(body).unwrap().volume.without_mark();
    let top = doc
        .kernel()
        .topology(body)
        .unwrap()
        .faces
        .into_iter()
        .find(|f| f.surface == soliddraft_kernel_api::SurfaceKind::Plane && f.bbox.min.z > 19.9)
        .expect("the plate's top")
        .id;
    let mut app = launch(doc, STANDARD);
    suite(&mut app);
    case.run(&mut app, |case, app| {
        app.state_mut().state.doc.selection = Some(Selection::Feature(sketch));
        ribbon::run_command(app, "wrap");
        settle(app);
        assert!(matches!(
            app.state().state.editor.as_ref().map(|e| &e.params),
            Some(EditorParams::Wrap(w)) if w.face.is_none()
        ));
        case.frame(app, "wrap-form");
        app.state_mut().state.push(AppAction::Select(Some(Selection::Face(top))));
        settle(app);
        let Some(EditorParams::Wrap(w)) = app.state().state.editor.as_ref().map(|e| &e.params) else {
            panic!("the wrap form stays open")
        };
        assert!(w.face.is_some(), "the click picks the face");
        case.frame(app, "wrap-face-picked");
        click_panel(app, "OK");
        assert!(app.state().state.editor.is_none());
        let doc = &app.state().state.doc;
        let after = doc.kernel().mass_properties(doc.display_body().unwrap()).unwrap().volume.without_mark();
        assert!((after - before - 24.0 * 12.0).abs() < 1e-6, "{before} -> {after}");
        assert!(doc.features.iter().any(|f| f.name == "Wrap1"));
        case.frame(app, "wrapped-plate");
    });
}

/// A label 10 round a 40 mm rod and 6 along it, raised 1 mm off the rod's wall.
#[test]
fn a_label_wraps_round_a_rod() {
    use soliddraft_assistant::ToolHost;
    let mut case = Case::new("wrap-rod");
    let mut doc = soliddraft_app::document::Document::new("Wrapped rod", soliddraft_app::startup::kernel());
    let call = |doc: &mut soliddraft_app::document::Document, verb: &str, input: serde_json::Value| {
        let answer = soliddraft_app::command_tools::CommandTools {
            doc,
            book: &mut soliddraft_app::command_tools::ProposalBook::default(),
            surface: soliddraft_app::command_tools::Surface::Mcp,
            drawing: None,
        }
        .call(verb, input, &soliddraft_assistant::Caller::Mcp { client: "wrap rod".into() });
        assert!(!answer.is_error, "{verb}: {}", answer.content);
    };
    let circle = serde_json::json!({"shape":"circle","center":[0,0,0],"diameter":40});
    call(&mut doc, "sketch", serde_json::json!({"plane":"top","shapes":[circle]}));
    call(&mut doc, "extrude", serde_json::json!({"sketch":"Sketch1","depth":40,"flip":false}));
    let label = serde_json::json!({"shape":"rectangle","center":[20,0,20],"width":10,"height":6});
    call(&mut doc, "sketch", serde_json::json!({"plane":"right","offset":20,"shapes":[label]}));
    let wall = format!(
        "Boss-Extrude1 · {}",
        doc.faces.iter().find(|f| !f.label.contains("cap")).map(|f| f.label.clone()).expect("the rod's wall")
    );
    call(&mut doc, "wrap", serde_json::json!({"sketch":"Sketch2","face":wall,"mode":"emboss","height":1}));
    let mut app = launch(doc, STANDARD);
    suite(&mut app);
    case.run(&mut app, |case, app| {
        assert!(app.state().state.doc.features.iter().any(|f| f.name == "Wrap1"));
        case.frame(app, "wrapped-rod");
    });
}

/// A form longer than the window: Tab goes on to the value boxes below the fold, bringing
/// each into view, and Enter there is OK. The drill point stays on offer for an end that
/// takes none, so a set one can be taken off.
#[test]
fn keys_reach_the_boxes_below_the_fold_and_the_drill_point_stays_on_offer() {
    use soliddraft_app::document::HoleParams;
    let mut case = Case::new("feature-form-long");
    let look = Look { size: vec2(1280.0, 720.0), pixels_per_point: 1.0, theme: None };
    let mut app = launch(ribbon::plate(), look);
    suite(&mut app);
    case.run(&mut app, |case, app| {
        let body = app.state().state.doc.display_body().unwrap();
        let topology = app.state().state.doc.kernel().topology(body).unwrap();
        let top = topology.faces.iter().find(|f| f.normal.is_some_and(|n| n.z > 0.9)).unwrap().id;
        app.state_mut().state.push(AppAction::Select(Some(Selection::Face(top))));
        settle(app);
        ribbon::run_command(app, "hole");
        settle(app);
        let hole = |app: &mut App, change: &dyn Fn(&mut HoleParams)| {
            let editor = app.state_mut().state.editor.as_mut().expect("the hole form is open");
            let EditorParams::Hole(params) = &mut editor.params else { panic!("a hole") };
            change(params);
            settle(app);
        };
        hole(app, &|p| {
            p.head = Some(soliddraft_kernel_api::HoleHead::Counterbore { diameter: 11.0, depth: 6.0 });
            p.show_custom_sizing = true;
        });
        let in_view = |app: &App, label: &str| panel(app).contains_rect(app.get_by_label(label).rect());
        assert!(!in_view(app, "Wizard counterbore depth"), "the box starts below the fold");
        app.get_by_label("Diameter value").focus();
        settle(app);
        for label in ["Wizard counterbore diameter", "Wizard counterbore depth"] {
            app.key_press(Key::Tab);
            app.run_steps(40);
            assert!(app.get_by_label(label).is_focused(), "Tab reaches {label}");
            assert!(in_view(app, label), "{label} is scrolled into view");
        }
        case.frame(app, "tabbed-below-the-fold");
        app.key_press(Key::Enter);
        settle(app);
        assert!(app.state().state.editor.is_none(), "Enter accepted the form");

        app.state_mut().state.push(AppAction::Select(Some(Selection::Face(top))));
        settle(app);
        ribbon::run_command(app, "hole");
        settle(app);
        hole(app, &|p| {
            p.ensure_wizard().end_condition = soliddraft_model::hole_wizard::HoleEndCondition::UpToNext;
            p.depth = soliddraft_kernel_api::HoleDepth::Through;
            p.tip = soliddraft_kernel_api::HoleTip::Cone { angle_deg: 118.0 };
        });
        assert!(app.query_by_label("Drill-point tip").is_some());
    });
}

/// The owner's case: in the Extrude form Tab from Depth reaches the Draft box. Enter there
/// accepts the form and leaves the box alone, Space ticks, and Tab goes from value to
/// value.
#[test]
fn enter_accepts_a_form_from_any_field_and_space_ticks() {
    let mut case = Case::new("feature-form-keys");
    let mut app = launch(ribbon::sketch(), STANDARD);
    suite(&mut app);
    case.run(&mut app, |case, app| {
        let drafted = |app: &App| match &app.state().state.editor.as_ref().expect("the form is open").params {
            EditorParams::Extrude(p) => p.draft.is_some(),
            other => panic!("{other:?}"),
        };
        let made = |app: &App| {
            assert!(app.state().state.editor.is_none(), "Enter accepted the form");
            // A draft adds its own feature after the extrude.
            let extrude = app.state().state.doc.features.iter().rev().find_map(|f| match &f.kind {
                FeatureKind::Extrude(p) => Some(p),
                _ => None,
            });
            let p = extrude.expect("an extrude");
            (p.depth, p.draft.as_ref().map(|d| (d.angle, d.outward)))
        };
        let press = |app: &mut App, key: Key| {
            app.key_press(key);
            settle(app);
        };
        let type_in = |app: &mut App, text: &str| {
            app.key_press_modifiers(egui::Modifiers::COMMAND, Key::A);
            app.event(egui::Event::Text(text.into()));
            settle(app);
        };
        let depth = |app: &mut App, text: &str| {
            // Extrude asks for a sketch unless one is selected.
            let sketch = app.state().state.doc.features[0].id;
            app.state_mut().state.doc.selection = Some(Selection::Feature(sketch));
            ribbon::run_command(app, "extrude");
            settle(app);
            click(app, "Depth value");
            type_in(app, text);
        };

        // Depth is the only value: Tab goes on to the Draft box, where Enter is OK.
        depth(app, "25");
        press(app, Key::Tab);
        press(app, Key::Enter);
        assert_eq!(made(app), (25.0, None));
        ribbon::run_command(app, "undo");
        settle(app);

        depth(app, "25");
        press(app, Key::Tab);
        press(app, Key::Space);
        assert!(drafted(app), "Space ticks");
        case.frame(app, "draft-ticked");
        // With Draft on, Tab goes from Depth to its angle and Shift+Tab back.
        click(app, "Depth value");
        press(app, Key::Tab);
        type_in(app, "5");
        app.key_press_modifiers(egui::Modifiers::SHIFT, Key::Tab);
        settle(app);
        type_in(app, "30");
        // Enter in a value box takes the value and accepts the form.
        press(app, Key::Enter);
        assert_eq!(made(app), (30.0, Some((5.0, false))));
    });
}

#[test]
fn zz_mirror_pictures() {
    use soliddraft_app::app_tools::AppTools;
    use soliddraft_assistant::tools::call_checked;
    let mut case = Case::new("mirror-source");
    let mut app = launch(ribbon::blank(), STANDARD);
    suite(&mut app);
    {
        let state = &mut app.state_mut().state;
        for (name, input) in [
            (
                "sketch",
                serde_json::json!({ "plane": "top", "shapes": [{ "shape": "rectangle", "center": [0, 0, 0], "width": 60, "height": 40 }] }),
            ),
            ("extrude", serde_json::json!({ "sketch": "Sketch1", "depth": 20, "flip": false })),
            (
                "hole",
                serde_json::json!({ "face": "Boss-Extrude1 · End cap", "points": [[21, -10, 20]], "diameter": 8 }),
            ),
        ] {
            let caller = soliddraft_assistant::Caller::Mcp { client: "test".into() };
            let out = call_checked(&mut AppTools { state }, name, input, &caller);
            assert!(!out.is_error, "{name}: {}", out.content);
        }
    }
    settle(&mut app);
    rebuilt_now(&mut app);
    let pi = std::f64::consts::PI;
    case.run(&mut app, |case, app| {
        ribbon::open_tree(app);
        let row = ribbon::control(app, "Hole1", ribbon::left_bar(app)).rect;
        ribbon::click_at(app, row.center());
        settle(app);
        ribbon::run_command(app, "mirror");
        settle(app);
        ribbon::open_options(app);
        settle(app);
        print_picture(case, app, "form-hole-source");
        click_panel(app, "OK");
        rebuilt_now(app);
        let volume = ux_tools::facts(app).volume;
        assert!((volume - (48_000.0 - 640.0 * pi)).abs() < 0.01, "{volume}");
        print_picture(case, app, "after-two-holes");
        ux_tools::undo(app);
        app.state_mut().state.doc.selection = None;
        settle(app);
        ribbon::run_command(app, "mirror");
        settle(app);
        ribbon::open_options(app);
        settle(app);
        print_picture(case, app, "form-whole-body");
        let source = app.get_by_label("Mirror source").rect();
        ribbon::click_at(app, source.center());
        settle(app);
        print_picture(case, app, "form-source-list");
        ribbon::close_menu(app);
        click_panel(app, "OK");
        rebuilt_now(app);
        print_picture(case, app, "whole-body-refused");
    });
}

fn rebuilt_now(app: &mut App) {
    ux_tools::rebuilt(app);
    settle(app);
}

fn print_picture(case: &mut Case, app: &mut App, name: &str) {
    let image = case.frame(app, name);
    let mut png = std::io::Cursor::new(Vec::new());
    image.write_to(&mut png, image::ImageFormat::Png).unwrap();
    for chunk in png.into_inner().chunks(1500) {
        let hex: String = chunk.iter().map(|byte| format!("{byte:02x}")).collect();
        eprintln!("PIC {name} {hex}");
    }
}

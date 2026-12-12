//! Phase 6 command cases. Dimensions and profiles follow the linked kernel evidence.

use serde_json::{Value, json};
use soliddraft_app::command_tools::{CommandTools, ProposalBook, Surface};
use soliddraft_app::document::Document;
use soliddraft_app::import::{Preview, Review, commit};
use soliddraft_assistant::{Caller, ToolHost, ToolOutput};
use soliddraft_kernel_api::{BodyAccuracy, BodyKind, ShapeEdit, SurfaceKind};

fn blank() -> Document {
    Document::new("Shapes", soliddraft_app::startup::kernel())
}

fn invoke(doc: &mut Document, verb: &str, input: Value) -> ToolOutput {
    CommandTools { doc, book: &mut ProposalBook::default(), surface: Surface::Mcp, drawing: None }.call(
        verb,
        input,
        &Caller::Mcp { client: "shape cases".into() },
    )
}

fn apply(doc: &mut Document, verb: &str, input: Value) {
    let answer = invoke(doc, verb, input);
    assert!(!answer.is_error, "{verb}: {}", answer.content);
    let reply: Value = serde_json::from_str(&answer.content).unwrap();
    assert_eq!(reply["status"], "applied", "{verb}: {reply}");
}

fn refused(doc: &mut Document, verb: &str, input: Value, message: &str) {
    let before = doc.model().part_json();
    let answer = invoke(doc, verb, input);
    assert!(answer.is_error && answer.content.contains(message), "{verb}: {}", answer.content);
    assert!(!answer.content.contains("features.") && !answer.content.contains("Catallax"), "{}", answer.content);
    assert_eq!(doc.model().part_json(), before);
}

fn rectangle(doc: &mut Document, width: f64, height: f64, centre: [f64; 3]) {
    apply(
        doc,
        "sketch",
        json!({"plane":"top","offset":centre[2],"shapes":[
        {"shape":"rectangle","center":centre,"width":width,"height":height}]}),
    );
}

fn extrude(doc: &mut Document, depth: f64) {
    let name = doc.features.last().unwrap().name.clone();
    apply(doc, "extrude", json!({"sketch":name,"depth":depth,"flip":false}));
}

fn checked(doc: &Document, kind: BodyKind) -> BodyAccuracy {
    let body = doc.display_body().expect("the edit must reach the viewport");
    let kernel = doc.kernel();
    let check = kernel.validate(body).unwrap();
    assert!(check.valid, "{:?}", check.issues);
    assert_eq!(check.kind, kind);
    let topology = kernel.topology(body).unwrap();
    assert_eq!(topology.kind, kind);
    assert!(!topology.faces.is_empty());
    kernel.body_accuracy(body).unwrap()
}

#[test]
fn profile_sweeps_and_screw_motion() {
    for (plane, centre, start, segments, fitted) in [
        (
            "top",
            [0, 0, 0],
            [0, 0, 0],
            json!([
            {"kind":"line","to":[0,0,4]},
            {"kind":"arc","centre":[0,5,4],"axis":[-1,0,0],"turn":"quarter"},
            {"kind":"line","to":[0,9,9]}]),
            false,
        ),
        (
            "front",
            [8, 0, 0],
            [8, 0, 0],
            json!([
            {"kind":"helix","centre":[0,0,0],"axis":[0,0,1],"angle":720,"rise":3}]),
            true,
        ),
    ] {
        let mut doc = blank();
        apply(
            &mut doc,
            "sketch",
            json!({"plane":plane,"shapes":[{"shape":"circle","center":centre,"diameter":if fitted {1} else {2}}]}),
        );
        apply(&mut doc, "sweep", json!({"sketch":"Sketch1","start":start,"segments":segments}));
        assert_eq!(matches!(checked(&doc, BodyKind::Solid), BodyAccuracy::Approximate { .. }), fitted);
    }
}

#[test]
fn spline_sketch_sweeps_as_a_closed_profile() {
    let mut doc = blank();
    apply(
        &mut doc,
        "sketch_geometry",
        json!({"plane":"top","operations":[
            {"tool":"add","kind":{"type":"spline","mode":"control","points":[
                {"u":0,"v":0},{"u":1,"v":2},{"u":3,"v":2},{"u":4,"v":0}]},"construction":false},
            {"tool":"add","kind":{"type":"line","a":{"u":4,"v":0},"b":{"u":0,"v":0}},"construction":false}
        ]}),
    );
    apply(&mut doc, "sweep", json!({"sketch":"Sketch1","start":[0,0,0],"end":[0,0,3]}));
    assert_eq!(checked(&doc, BodyKind::Solid), BodyAccuracy::Exact);
}

#[test]
fn loft_rail_edit_preserves_the_unguided_path() {
    let mut doc = blank();
    for (size, z) in [(2.0, 0.0), (4.0, 10.0)] {
        rectangle(&mut doc, size, size, [0.0, 0.0, z]);
    }
    let profiles = ["Sketch1", "Sketch2"];
    apply(&mut doc, "loft", json!({"profiles":profiles}));
    let before = doc.kernel().mass_properties(doc.display_body().unwrap()).unwrap().volume;
    let rail = json!({"start":[1,-1,0],"end":[2,-2,10]});
    for (rails, guided) in [(json!([rail]), true), (json!([]), false)] {
        apply(&mut doc, "edit_loft", json!({"feature":"Loft1","profiles":profiles,"shape":"ruled","rails":rails}));
        assert_eq!(matches!(checked(&doc, BodyKind::Solid), BodyAccuracy::Approximate { .. }), guided);
        let volume = doc.kernel().mass_properties(doc.display_body().unwrap()).unwrap().volume;
        assert!((volume - before).abs() < if guided { 0.05 } else { 1e-9 });
    }
}

#[test]
fn extent_and_taper_examples() {
    for angle in [-45, 45] {
        let mut doc = blank();
        apply(
            &mut doc,
            "sketch",
            json!({"plane":"top","shapes":[
            {"shape":"rectangle","center":[20,15,0],"width":40,"height":30},
            {"shape":"circle","center":[20,15,0],"diameter":10}]}),
        );
        apply(&mut doc, "extrude", json!({"sketch":"Sketch1","depth":2,"flip":false,"taper":angle}));
        assert_eq!(checked(&doc, BodyKind::Solid), BodyAccuracy::Exact);
        let volume = doc.kernel().mass_properties(doc.display_body().unwrap()).unwrap().volume;
        assert_eq!(volume < 2.0 * (1200.0 - 25.0 * std::f64::consts::PI), angle > 0);
    }
    let mut doc = blank();
    apply(&mut doc, "sketch", json!({"plane":"top","shapes":[{"shape":"circle","center":[0,0,0],"diameter":20}]}));
    extrude(&mut doc, 10.0);
    let face = doc.faces.iter().find(|face| face.surface == SurfaceKind::Cylinder).unwrap();
    let stop = format!("{} · {}", doc.feature(face.feature).unwrap().name, face.label);
    apply(
        &mut doc,
        "sketch",
        json!({"plane":"front","shapes":[{"shape":"rectangle","center":[0,0,5],"width":2,"height":2}]}),
    );
    apply(&mut doc, "cut", json!({"sketch":"Sketch2","depth":1,"flip":false,"through_all":false,"up_to_face":stop}));
    assert_eq!(checked(&doc, BodyKind::Solid), BodyAccuracy::Exact);
}

#[test]
fn changing_the_retained_side_in_the_property_panel() {
    use egui_kittest::{Harness, kittest::Queryable};
    use soliddraft_app::state::{AppState, EditorParams, FeatureEditor};

    let mut doc = blank();
    rectangle(&mut doc, 20.0, 20.0, [0.0; 3]);
    extrude(&mut doc, 10.0);
    let mut state = AppState::new(doc);
    let edit = ShapeEdit::Split { point: [0.0, 0.0, 3.0], normal: [0.0, 0.0, 1.0], keep_above: true };
    state.editor = Some(FeatureEditor::new(None, EditorParams::Shape(edit), None));
    let mut install_fonts = true;
    let mut panel = Harness::builder().with_size(egui::vec2(450.0, 760.0)).build_ui_state(
        move |ui, state| {
            if install_fonts {
                install_fonts = false;
                soliddraft_app::theme::install(ui.ctx(), soliddraft_app::theme::Mode::Light);
            } else {
                soliddraft_app::feature_panel::show(ui, state);
            }
        },
        state,
    );
    panel.run_steps(3);
    panel.get_by_label("Keep below").click();
    panel.run_steps(3);
    assert!(matches!(
        panel.state().editor.as_ref().unwrap().params,
        EditorParams::Shape(ShapeEdit::Split { keep_above: false, .. })
    ));
}

#[test]
fn split_then_imprint_rebuilds_with_the_same_tool() {
    let mut doc = blank();
    rectangle(&mut doc, 20.0, 20.0, [10.0, 10.0, 0.0]);
    extrude(&mut doc, 10.0);
    apply(&mut doc, "split", json!({"point":[0,0,5],"normal":[0,0,1],"keep_above":true}));
    let target = doc.active_body;
    doc.new_body();
    let tool = doc.active_body;
    apply(
        &mut doc,
        "sketch",
        json!({"plane":"top","offset":-10,"shapes":[{"shape":"circle","center":[10,10,-10],"diameter":6}]}),
    );
    extrude(&mut doc, 30.0);
    doc.select_body(target);
    apply(&mut doc, "imprint", json!({"tool_body":tool}));
    for (z, above) in [(5, true), (7, false)] {
        if !above {
            apply(&mut doc, "split", json!({"feature":"Split1","point":[0,0,z],"normal":[0,0,1],"keep_above":above}));
        }
        let body = doc.display_body().unwrap();
        assert_eq!(doc.kernel().topology(body).unwrap().faces.len(), 8);
        assert!(doc.model().live_bodies().iter().any(|(key, _)| *key == tool));
        assert_eq!(checked(&doc, BodyKind::Solid), BodyAccuracy::Exact);
    }
}

#[test]
fn bends_and_twists_go_through_the_feature_editor() {
    for (verb, size, y, depth, inputs) in [
        ("bend", [30.0, 2.0], 20.0, 20.0, json!({"point":[0,0,0],"axis":[0,0,1],"toward":[0,1,0],"radius":20})),
        ("twist", [10.0, 10.0], 0.0, 100.0, json!({"point":[0,0,0],"axis":[0,0,1],"angle":15,"length":100})),
    ] {
        let mut doc = blank();
        rectangle(&mut doc, size[0], size[1], [0.0, y, 0.0]);
        extrude(&mut doc, depth);
        let mut invalid = inputs.clone();
        invalid["axis"] = json!([0, 0, 0]);
        refused(&mut doc, verb, invalid, "nonzero direction");
        apply(&mut doc, verb, inputs);
        assert!(matches!(checked(&doc, BodyKind::Solid), BodyAccuracy::Approximate { .. }));
    }
}

#[test]
fn spline_sheet_extensions_and_signed_offsets() {
    let square = include_str!("data/surface-square.step");
    let sheet = square.replace("#9=PLANE('',#8);", "#36=CARTESIAN_POINT('',(0.,1.5,0.));
#37=CARTESIAN_POINT('',(1.,0.,0.));
#38=CARTESIAN_POINT('',(1.,1.5,0.1));
#39=CARTESIAN_POINT('',(1.,3.,0.));
#40=CARTESIAN_POINT('',(2.,1.5,0.));
#9=B_SPLINE_SURFACE_WITH_KNOTS('',2,2,((#1,#36,#4),(#37,#38,#39),(#2,#40,#3)),.UNSPECIFIED.,.F.,.F.,.U.,(3,3),(3,3),(0.,1.),(0.,1.),.UNSPECIFIED.);");
    let mut doc = blank();
    let source = Preview::from_bytes(&doc, "surface.step", sheet.into_bytes()).unwrap();
    commit(&mut doc, &source, &Review::default()).unwrap();
    refused(&mut doc, "extend_surface", json!({"along_v":false,"target":0.5}), "Choose a boundary");
    apply(&mut doc, "extend_surface", json!({"along_v":false,"target":1.25}));
    checked(&doc, BodyKind::Sheet);
    let size = doc.kernel().topology(doc.display_body().unwrap()).unwrap().bbox;
    assert!(size.max.x > 2.0);
    doc.undo().unwrap();
    for distance in [-0.1, 0.1] {
        apply(&mut doc, "offset", json!({"distance":distance}));
        assert!(matches!(checked(&doc, BodyKind::Sheet), BodyAccuracy::Approximate { .. }));
        let bbox = doc.kernel().topology(doc.display_body().unwrap()).unwrap().bbox;
        assert_eq!(bbox.min.z > 0.0, distance > 0.0);
        doc.undo().unwrap();
    }
}

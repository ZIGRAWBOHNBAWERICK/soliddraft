//! Drawings of sheet metal parts (ROADMAP 8.3): agreed parts S1 and S3 drawn with the
//! flat pattern beside the formed part. The view is the model's own flat pattern, the one
//! the flat DXF is written from, its dimensions hang on the body's named edges and bends,
//! and all of it follows the part through edits, configurations, save and reopen.

use egui_kittest::Harness;
use serde_json::{Value, json};
use soliddraft_app::app::{Automation, SolidDraftApp};
use soliddraft_app::app_tools::AppTools;
use soliddraft_app::document::Document;
use soliddraft_app::drawing::part::PartContext;
use soliddraft_app::drawing::{self, DrawingAction, DrawingSel, DrawingTool, NewDrawing, PlaceKind};
use soliddraft_app::state::AppAction;
use soliddraft_app::state::AppState;
use soliddraft_assistant::Caller;
use soliddraft_assistant::tools::call_checked;
use soliddraft_drawing::measure::{Pick, propose};
use soliddraft_drawing::{
    Annotation, AnnotationKind, AnnotationState, CurveKind, DimValue, Dimension, DimensionKind, LinearOrientation,
    PartIndex, SetKind, TableKind, View, ViewKind, annotate, derived, project,
};
use soliddraft_kernel_api::Vec3;
use soliddraft_kernel_api::drawing::StandardView;
use std::path::PathBuf;

/// A scratch folder, kept when `SHEET_DRAWING_PROOF` names it so the sheets can be
/// looked at.
struct Folder(PathBuf, bool);

impl Folder {
    fn new(name: &str) -> Folder {
        let kept = std::env::var_os("SHEET_DRAWING_PROOF").map(PathBuf::from);
        let root = kept.clone().unwrap_or_else(std::env::temp_dir);
        let path = root.join(format!("sheet-drawing-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Folder(path, kept.is_some())
    }

    fn path(&self, name: &str) -> Value {
        json!(self.0.join(name))
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        if !self.1 {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

fn call(state: &mut AppState, tool: &str, input: Value) -> Value {
    let caller = Caller::Mcp { client: "sheet drawing".into() };
    let answer = call_checked(&mut AppTools { state }, tool, input, &caller);
    assert!(!answer.is_error, "{tool}: {}", answer.content);
    serde_json::from_str(&answer.content).unwrap()
}

fn blank() -> AppState {
    AppState::new(Document::new("Sheet drawing", soliddraft_app::startup::kernel()))
}

/// The name of the edge with its middle at `middle`.
fn edge(doc: &Document, middle: [f32; 3]) -> String {
    let near = |e: &&soliddraft_app::document::NamedEdge| e.midpoint.distance(middle.into()) < 0.01;
    let edge = doc.edges.iter().find(near).expect("an edge there");
    format!("{} · {}", doc.feature(edge.feature).unwrap().name, edge.label)
}

/// The name of the flat face facing `normal` with its middle nearest `near`.
fn face(doc: &Document, normal: [f64; 3], near: [f32; 3]) -> String {
    let faces =
        doc.faces.iter().filter(|f| doc.face_plane(f.id).is_some_and(|p| p.normal.distance(normal.into()) < 1e-6));
    let face = faces.min_by(|a, b| a.centroid.distance(near.into()).total_cmp(&b.centroid.distance(near.into())));
    let face = face.expect("a face that way");
    format!("{} · {}", doc.feature(face.feature).unwrap().name, face.label)
}

fn plate(state: &mut AppState, width: f64, height: f64, sheet: Value) {
    let shape = json!({"shape":"rectangle","center":[width / 2.0, height / 2.0, 0.0],"width":width,"height":height});
    call(state, "sketch", json!({"plane":"top","shapes":[shape]}));
    let mut flange = json!({"sketch":"Sketch1"});
    flange.as_object_mut().unwrap().extend(sheet.as_object().unwrap().clone());
    call(state, "base_flange", flange);
}

/// A call that is refused, with the drawing as it was before it.
fn refused(state: &mut AppState, tool: &str, input: Value) -> String {
    let before = drawing(state).clone();
    let caller = Caller::Mcp { client: "sheet drawing".into() };
    let answer = call_checked(&mut AppTools { state }, tool, input, &caller);
    assert!(answer.is_error, "{tool}: {}", answer.content);
    assert_eq!(drawing(state), &before, "{tool} changed the drawing it refused");
    answer.content.to_string()
}

/// S1: one bend, legs 50 and 30, two 6.6 holes in each leg.
fn angle_bracket(folder: &Folder) -> AppState {
    let mut state = blank();
    plate(&mut state, 50.0, 40.0, json!({"thickness":2,"radius":2}));
    let fold = edge(&state.doc, [50.0, 20.0, 2.0]);
    call(&mut state, "edge_flange", json!({"edge":fold,"length":30}));
    let base = face(&state.doc, [0.0, 0.0, 1.0], [20.0, 20.0, 2.0]);
    let leg = face(&state.doc, [1.0, 0.0, 0.0], [50.0, 20.0, 18.0]);
    call(&mut state, "hole", json!({"face":base,"points":[[12.0, 20.0, 2.0],[30.0, 20.0, 2.0]],"diameter":6.6}));
    call(&mut state, "hole", json!({"face":leg,"points":[[50.0, 10.0, 18.0],[50.0, 30.0, 18.0]],"diameter":6.6}));
    call(&mut state, "save", json!({"path": folder.path("s1.dwprt")}));
    state
}

/// S3: an open tray, 120 x 80 x 25, with square corner reliefs.
fn tray(folder: &Folder) -> AppState {
    let mut state = blank();
    plate(&mut state, 120.0, 80.0, json!({"thickness":1,"radius":1,"k_factor":0.4}));
    for y in [0.0, 80.0] {
        let long = edge(&state.doc, [60.0, y, 1.0]);
        let relief = json!({"width":3,"depth":3});
        call(&mut state, "edge_flange", json!({"edge":long,"length":25,"offset":3,"width":114,"relief":relief}));
    }
    for x in [0.0, 120.0] {
        let short = edge(&state.doc, [x, 40.0, 1.0]);
        call(&mut state, "edge_flange", json!({"edge":short,"length":25}));
    }
    call(&mut state, "save", json!({"path": folder.path("s3.dwprt")}));
    state
}

fn drawing(state: &AppState) -> &soliddraft_drawing::Drawing {
    &state.drawing.session.as_ref().expect("an open drawing").doc.drawing
}

fn flat_view(state: &AppState) -> &View {
    let mut views = drawing(state).sheets[0].views.iter();
    views.find(|v| matches!(v.kind, ViewKind::Flat { .. })).expect("a flat pattern view")
}

#[track_caller]
fn close(found: f64, agreed: f64) {
    assert!((found - agreed).abs() < 6e-4, "{found} is not {agreed}");
}

/// The flat view's size across and up, at full scale.
#[track_caller]
fn size_is(state: &AppState, across: f64, up: f64) {
    let view = flat_view(state);
    let scale = project::view_scale(drawing(state), view.id).unwrap();
    let [x0, y0, x1, y1] = view.geometry.bbox;
    close((x1 - x0) / scale, across);
    close((y1 - y0) / scale, up);
}

fn notes(state: &AppState) -> Vec<&str> {
    flat_view(state).geometry.labels.iter().map(|label| label.text.as_str()).collect()
}

fn lines(state: &AppState, kind: CurveKind) -> usize {
    flat_view(state).geometry.curves.iter().filter(|c| c.kind == kind).count()
}

/// The values of the flat view's dimensions and dimension sets, least first; every one
/// still on its edges.
#[track_caller]
fn measured(state: &AppState) -> Vec<f64> {
    let view = flat_view(state).id;
    let mut values = Vec::new();
    for annotation in drawing(state).sheets[0].annotations.iter().filter(|a| a.view == view) {
        assert!(!matches!(annotation.state, AnnotationState::Dangling { .. }), "{annotation:?}");
        match &annotation.body {
            AnnotationKind::Dimension(d) => {
                let DimValue::Measured { value } = d.value else { panic!("a measured value") };
                values.push(value);
            }
            AnnotationKind::DimensionSet(set) => values.extend(&set.values),
            _ => {}
        }
    }
    values.sort_by(f64::total_cmp);
    values
}

#[track_caller]
fn measures(state: &AppState, agreed: &[f64]) {
    let found = measured(state);
    assert_eq!(found.len(), agreed.len(), "{found:?}");
    found.iter().zip(agreed).for_each(|(found, agreed)| close(*found, *agreed));
}

fn execute(state: &mut AppState, command: soliddraft_drawing::Command) {
    let input = json!({"op":"execute","command":command});
    call(state, "drawing_command", json!({"command_json": input.to_string()}));
}

/// A baseline set on the flat view from its left edge to the bend line and to its right
/// edge: the distances a press brake is set to.
fn dimension_bend(state: &mut AppState, bend_at: f64, across: f64) {
    let command = {
        let ctx = PartContext::new(&state.doc).unwrap();
        let part = ctx.part();
        let index = PartIndex::build(&part).unwrap();
        let drawing = drawing(state);
        let view = derived::context(drawing, &part, &index, flat_view(state).id).unwrap();
        let at = |u: f64| Vec3::new(u, 20.0, 0.0);
        let annotation = annotate::dimension_set(
            drawing,
            &index,
            &view,
            SetKind::Baseline,
            LinearOrientation::Horizontal,
            &[at(0.0), at(bend_at), at(across)],
            -34.0,
        )
        .unwrap();
        soliddraft_drawing::Command::AddAnnotation { annotation }
    };
    execute(state, command);
}

/// The flat view's size dimensions stand inside the A3 sheet's drawing area, which is
/// 15 mm in from each edge, values and all.
fn inside_the_frame(state: &AppState) {
    let view = flat_view(state);
    let placed = drawing(state).sheets[0].annotations.iter();
    let placed = placed.filter(|a| a.view == view.id && matches!(a.body, AnnotationKind::Dimension(_)));
    let mut count = 0;
    for a in placed {
        let (u, v) = (view.position.u + a.placement.u, view.position.v + a.placement.v);
        assert!((19.0..=401.0).contains(&u) && (19.0..=278.0).contains(&v), "a dimension at {u}, {v}");
        count += 1;
    }
    assert_eq!(count, 2, "its width and its height");
}

/// Smart dimension as the canvas runs it: the flat view's left edge and its bend line
/// are clicked, and the distance between them is placed above the view.
fn smart_dimension_to_the_bend(state: &mut AppState) {
    let view = flat_view(state);
    let curves = || view.geometry.curves.iter().enumerate();
    let pick = |curve: usize| Pick { view: view.id, curve, end: None, at: None };
    let (bend, _) = curves().find(|(_, c)| c.kind == CurveKind::BendUp).expect("a bend line");
    let left = view.geometry.bbox[0];
    let on_left = |c: &soliddraft_drawing::Curve2| {
        let size = kurbo::Shape::bounding_box(&c.path);
        size.width() < 1e-6 && (size.x0 - left).abs() < 1e-3
    };
    let (edge, _) = curves().find(|(_, c)| on_left(c)).expect("the left edge");
    let proposal = propose(view, &[pick(edge), pick(bend)], &[]).expect("a distance");
    let across = LinearOrientation::Horizontal;
    let value = proposal.distance(across, project::view_scale(drawing(state), view.id).unwrap());
    let annotation = Annotation {
        id: drawing(state).next_annotation_id(),
        view: view.id,
        body: AnnotationKind::Dimension(Dimension::measured(DimensionKind::Linear { orientation: across }, value, 3)),
        anchors: proposal.anchors,
        placement: soliddraft_kernel_api::Point2::new(left + 10.0, view.geometry.bbox[1] - 30.0),
        style: Default::default(),
        state: AnnotationState::Ok,
        source: None,
    };
    execute(state, soliddraft_drawing::Command::AddDimension { annotation });
}

/// The lines of a DXF file on `layer`, each by its two ends.
fn dxf_lines(path: &std::path::Path, layer: &str) -> Vec<[[f64; 2]; 2]> {
    let text = std::fs::read_to_string(path).unwrap();
    let mut pairs = Vec::new();
    let mut lines = text.lines().map(str::trim);
    while let (Some(code), Some(value)) = (lines.next(), lines.next()) {
        pairs.push((code.parse::<i32>().unwrap(), value.to_owned()));
    }
    let entities = pairs.split(|(code, _)| *code == 0).filter(|group| {
        group.iter().any(|(code, value)| *code == 8 && value == layer) && group.iter().any(|(code, _)| *code == 11)
    });
    let number = |group: &[(i32, String)], at: i32| {
        group.iter().find(|(code, _)| *code == at).unwrap().1.parse::<f64>().unwrap()
    };
    entities.map(|g| [[number(g, 10), number(g, 20)], [number(g, 11), number(g, 21)]]).collect()
}

/// The flat view draws, line for line, what Flat DXF writes: each file's lines and the
/// view's at full size, measured from their own lower left corner.
fn same_lines_as_the_flat_dxf(state: &mut AppState, folder: &Folder) {
    call(state, "export_flat_dxf", json!({"path": folder.path("flat.dxf")}));
    let written = folder.0.join("flat.dxf");
    let exported = ["OUTLINE", "BEND_UP", "BEND_DOWN"].iter().flat_map(|layer| dxf_lines(&written, layer)).collect();
    let view = flat_view(state);
    let scale = project::view_scale(drawing(state), view.id).unwrap();
    let drawn = view.geometry.curves.iter().map(|c| {
        let points: Vec<_> = c.path.elements().iter().filter_map(|e| e.end_point()).collect();
        assert_eq!(points.len(), 2, "a straight line: {:?}", c.path);
        [points[0], points[1]].map(|p| [p.x / scale, p.y / scale])
    });
    let settled = |lines: Vec<[[f64; 2]; 2]>| {
        let low = |axis: usize| lines.iter().flatten().map(|p| p[axis]).fold(f64::INFINITY, f64::min);
        let (x, y) = (low(0), low(1));
        let micron = |p: [f64; 2]| [((p[0] - x) * 1e3).round() as i64, ((p[1] - y) * 1e3).round() as i64];
        let mut ends: Vec<_> = lines.iter().map(|[a, b]| [micron(*a), micron(*b)]).collect();
        ends.iter_mut().for_each(|line| line.sort());
        ends.sort();
        ends
    };
    let exported = settled(exported);
    assert!(!exported.is_empty(), "the DXF has lines");
    assert_eq!(settled(drawn.collect()), exported);
}

#[test]
fn s1_is_drawn_flat_beside_the_formed_part_and_follows_it() {
    let folder = Folder::new("s1");
    let mut state = angle_bracket(&folder);
    call(&mut state, "make_drawing", json!({"template":"iso-a3"}));
    call(&mut state, "drawing_export_pdf", json!({"path": folder.path("s1-default.pdf")}));

    // Beside the formed part, at full size, with its bend line, note and overall sizes.
    let flat = flat_view(&state);
    let flat_left = flat.position.u + flat.geometry.bbox[0];
    let front = &drawing(&state).sheets[0].views[0];
    assert!(flat_left > front.position.u + front.geometry.bbox[2], "the flat pattern stands clear of the front view");
    inside_the_frame(&state);
    size_is(&state, 76.524, 40.0);
    assert_eq!(notes(&state), ["UP 90° R2"]);
    assert_eq!((lines(&state, CurveKind::BendUp), lines(&state, CurveKind::Edge)), (1, 8), "4 sides and 4 holes");
    measures(&state, &[40.0, 76.524]);
    dimension_bend(&mut state, 48.262, 76.524);
    measures(&state, &[40.0, 48.262, 76.524, 76.524]);
    smart_dimension_to_the_bend(&mut state);
    measures(&state, &[40.0, 48.262, 48.262, 76.524, 76.524]);

    // A second view from the tool, with its bend table, which holds the allowance.
    call(&mut state, "drawing_flat_pattern", json!({"component":null,"bend_table":true}));
    let allowance = |state: &AppState| drawing(state).sheets[0].tables.last().unwrap().bends[0].allowance;
    close(allowance(&state), 4.524);

    let pdf = call(&mut state, "drawing_export_pdf", json!({"path": folder.path("s1.pdf")}));
    assert_eq!(pdf["method"], "catallax", "{pdf}");
    call(&mut state, "drawing_export_dxf", json!({"path": folder.path("s1.dxf")}));
    let bends = dxf_lines(&folder.0.join("s1.dxf"), "BEND_UP");
    assert_eq!(bends.len(), 2, "one bend line on each flat view: {bends:?}");
    let scale = project::view_scale(drawing(&state), flat_view(&state).id).unwrap();
    close((bends[0][0][1] - bends[0][1][1]).abs() / scale, 40.0);

    // Thicker sheet: the view, its dimensions, its note and the table follow.
    call(&mut state, "edit_base_flange", json!({"feature":"Base-Flange1","thickness":2.5}));
    call(&mut state, "drawing_rebuild", json!({}));
    size_is(&state, 75.869, 40.0);
    measures(&state, &[40.0, 47.935, 47.935, 75.869, 75.869]);
    close(allowance(&state), 4.869);
    // A tighter bend is in the note.
    call(&mut state, "edit_base_flange", json!({"feature":"Base-Flange1","radius":1}));
    call(&mut state, "drawing_rebuild", json!({}));
    assert_eq!(notes(&state), ["UP 90° R1"]);
    call(&mut state, "edit_base_flange", json!({"feature":"Base-Flange1","radius":2}));

    // Another configuration's sheet unfolds to its own size.
    call(&mut state, "add_configuration", json!({"name":"Thick"}));
    let thick = json!({"configuration":"Thick","name":"BaseFlange1.Thickness","expression":"3 mm"});
    call(&mut state, "set_configuration_value", thick);
    call(&mut state, "activate_configuration", json!({"name":"Thick"}));
    call(&mut state, "drawing_rebuild", json!({}));
    size_is(&state, 75.215, 40.0);
    measures(&state, &[40.0, 47.608, 47.608, 75.215, 75.215]);
    call(&mut state, "activate_configuration", json!({"name":"Default"}));
    call(&mut state, "drawing_rebuild", json!({}));
    size_is(&state, 75.869, 40.0);

    // Saved as format 4 and reopened as it was, still on its edges.
    call(&mut state, "drawing_save", json!({"path": folder.path("s1.dwdrw")}));
    let (_, meta) = soliddraft_drawing::file::read(&folder.0.join("s1.dwdrw")).unwrap();
    assert_eq!(meta.format, soliddraft_drawing::file::FLAT_PATTERN_FORMAT);
    let before = flat_view(&state).geometry.clone();
    call(&mut state, "drawing_close", json!({}));
    call(&mut state, "save", json!({"path": folder.path("s1.dwprt")}));
    call(&mut state, "open", json!({"path": folder.path("s1.dwdrw")}));
    assert_eq!(flat_view(&state).geometry.labels, before.labels);
    assert_eq!(flat_view(&state).geometry.curves.len(), before.curves.len());
    call(&mut state, "drawing_rebuild", json!({}));
    measures(&state, &[40.0, 47.935, 47.935, 75.869, 75.869]);

    // A pocket cannot be unfolded: the view says why where the pattern was.
    let window = json!({"shape":"rectangle","center":[20.0, 8.0, 2.5],"width":8,"height":6});
    call(&mut state, "sketch", json!({"plane":"top","offset":2.5,"shapes":[window]}));
    let pocket = json!({"sketch":"Sketch2","through_all":false,"depth":1,"flip":false});
    call(&mut state, "cut", pocket);
    call(&mut state, "drawing_rebuild", json!({}));
    assert_eq!(flat_view(&state).geometry.curves.len(), 0);
    assert!(
        notes(&state)[0].starts_with("The flat pattern shows only cuts that go straight through"),
        "{:?}",
        notes(&state)
    );
}

#[test]
fn s3_is_drawn_as_a_cross_with_four_bend_notes() {
    let folder = Folder::new("s3");
    let mut state = tray(&folder);
    call(&mut state, "make_drawing", json!({"template":"iso-a3"}));
    size_is(&state, 166.398, 126.398);
    assert_eq!(notes(&state), ["UP 90° R1"; 4]);
    assert_eq!((lines(&state, CurveKind::BendUp), lines(&state, CurveKind::Edge)), (4, 12));
    measures(&state, &[126.398, 166.398]);
    call(&mut state, "drawing_export_pdf", json!({"path": folder.path("s3.pdf")}));
    same_lines_as_the_flat_dxf(&mut state, &folder);

    // A longer flange moves the edge the width hangs on.
    call(&mut state, "edit_edge_flange", json!({"feature":"Edge-Flange4","length":30}));
    call(&mut state, "drawing_rebuild", json!({}));
    size_is(&state, 171.398, 126.398);
    measures(&state, &[126.398, 171.398]);
}

#[test]
fn an_assembly_drawing_unfolds_its_sheet_metal_part() {
    let folder = Folder::new("assembly");
    let mut state = angle_bracket(&folder);
    call(&mut state, "make_assembly", json!({}));
    call(&mut state, "assembly_save", json!({"path": folder.path("rig.dwasm")}));
    call(&mut state, "assembly_make_drawing", json!({}));
    call(&mut state, "drawing_flat_pattern", json!({"component":null,"bend_table":false}));
    size_is(&state, 76.524, 40.0);
    assert_eq!(notes(&state), ["UP 90° R2"]);
    assert_eq!((lines(&state, CurveKind::BendUp), lines(&state, CurveKind::Edge)), (1, 8));
    let named = |state: &AppState| {
        let ViewKind::Flat { component } = &flat_view(state).kind else { unreachable!() };
        flat_view(state).geometry.curves.iter().all(|c| c.source.feature.starts_with(&format!("{component}/")))
    };
    assert!(named(&state), "every line is named on its component");
    // A component the assembly does not have is refused, not drawn as a view about it.
    let said = refused(&mut state, "drawing_flat_pattern", json!({"component":"nope","bend_table":false}));
    assert!(said.contains("nope"), "{said}");
    // A bend table is for a part's drawing, and asking for one adds nothing.
    let said = refused(&mut state, "drawing_flat_pattern", json!({"component":null,"bend_table":true}));
    assert!(said.contains("part's drawing"), "{said}");
    call(&mut state, "drawing_rebuild", json!({}));
    size_is(&state, 76.524, 40.0);
    call(&mut state, "drawing_export_pdf", json!({"path": folder.path("rig.pdf")}));
}

#[test]
fn a_sheet_with_no_bends_is_drawn_flat_and_refuses_a_bend_table_whole() {
    let folder = Folder::new("plate");
    let mut state = blank();
    plate(&mut state, 50.0, 40.0, json!({"thickness":1.5,"radius":1.5}));
    call(&mut state, "save", json!({"path": folder.path("plate.dwprt")}));
    call(&mut state, "make_drawing", json!({"template":"iso-a4"}));
    size_is(&state, 50.0, 40.0);
    let said = refused(&mut state, "drawing_flat_pattern", json!({"component":null,"bend_table":true}));
    assert!(said.contains("no bends"), "{said}");
    call(&mut state, "drawing_flat_pattern", json!({"component":null,"bend_table":false}));
}

type App = Harness<'static, SolidDraftApp>;

fn action(app: &mut App, action: DrawingAction) {
    app.state_mut().state.push(AppAction::Drawing(action));
    app.run_steps(2);
}

/// Clicks the drawing canvas at the fraction `across`, `down` of it.
fn click(app: &mut App, across: f32, down: f32) {
    let canvas = app.state().state.drawing.session.as_ref().expect("a drawing").canvas_rect;
    let at = canvas.min + egui::vec2(canvas.width() * across, canvas.height() * down);
    app.hover_at(at);
    app.run_steps(2);
    app.drag_at(at);
    app.run_steps(1);
    app.drop_at(at);
    app.run_steps(2);
}

#[test]
fn the_canvas_places_a_flat_pattern_refuses_views_off_it_and_deletes_its_bend_table() {
    let folder = Folder::new("canvas");
    let doc = angle_bracket(&folder).doc;
    soliddraft_app::file::set_config_dir(Some(folder.0.join("config")));
    let mut app = Harness::builder()
        .with_size(egui::vec2(1440.0, 900.0))
        .build_eframe(|cc| SolidDraftApp::new(cc, doc, Automation::default()));
    let state = &mut app.state_mut().state;
    state.drawing.session = Some(drawing::create_drawing(state, &NewDrawing::new()).unwrap());
    action(&mut app, DrawingAction::ShowDrawing);
    app.run_steps(4);
    let count = |app: &App| drawing(&app.state().state).sheets[0].views.len();
    let before = count(&app);

    action(&mut app, DrawingAction::SetTool(DrawingTool::PlaceView(PlaceKind::FlatPattern)));
    click(&mut app, 0.5, 0.6);
    assert_eq!(count(&app), before + 1, "the click places the flat pattern");
    let placed = drawing(&app.state().state).sheets[0].views.last().unwrap().clone();
    assert!(matches!(placed.kind, ViewKind::Flat { .. }));
    let said: Vec<_> = placed.geometry.labels.iter().map(|label| label.text.as_str()).collect();
    assert_eq!(said, ["UP 90° R2"], "it draws the pattern, not the folded part");

    let off_it = PlaceKind::Projected { parent: placed.id };
    action(&mut app, DrawingAction::SetTool(DrawingTool::PlaceView(off_it)));
    click(&mut app, 0.8, 0.6);
    assert_eq!(count(&app), before + 1, "a flat pattern has no side to project");
    action(&mut app, DrawingAction::SetTool(DrawingTool::Select));

    call(&mut app.state_mut().state, "drawing_flat_pattern", json!({"component":null,"bend_table":true}));
    let tables = |app: &App| drawing(&app.state().state).sheets[0].tables.clone();
    let bend = tables(&app).iter().position(|t| t.kind == TableKind::Bend).expect("a bend table");
    app.state_mut().state.drawing.session.as_mut().unwrap().selection = Some(DrawingSel::HoleTable(bend));
    action(&mut app, DrawingAction::DeleteSelection);
    assert!(tables(&app).iter().all(|t| t.kind != TableKind::Bend), "Delete removes the bend table");
}

#[test]
fn a_new_drawing_with_no_top_view_sections_the_body_not_the_flat_pattern() {
    let folder = Folder::new("requirements");
    let mut state = angle_bracket(&folder);
    // A toleranced hole through the base: the drawing cuts a section through it, from a
    // view that looks along the hole.
    let faces = call(&mut state, "feature", json!({"name":"Hole1"}))["faces"].clone();
    let bore = faces.as_array().unwrap().iter().find(|f| f["normal"].is_null()).expect("a bore")["name"].clone();
    call(&mut state, "pmi_add", json!({"kind":"diameter","faces":[bore],"tolerance":"\u{b1}0.1"}));
    let mut new = NewDrawing::new();
    for (view, on) in &mut new.views {
        *on &= *view != StandardView::Top;
    }
    let made = drawing::create_drawing(&state, &new).unwrap();
    let sheet = &made.doc.drawing.sheets[0];
    assert!(sheet.views.iter().any(|v| matches!(v.kind, ViewKind::Flat { .. })));
    assert!(sheet.views.iter().all(|v| !matches!(v.kind, ViewKind::Section { .. })));
}

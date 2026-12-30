//! Phase 6 cases through the same commands as the app and MCP clients.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use soliddraft_app::{app_tools::AppTools, document::Document, interference, state::AppState};
use soliddraft_assistant::{
    Caller,
    tools::{ToolOutput, call_checked},
};
use soliddraft_kernel_api::{BodyKind, CurveKind, SurfaceKind, TessellationParams};

const CANONICAL: [&str; 5] = [
    include_str!("../../../ci/scenarios/canonical-p1.json"),
    include_str!("../../../ci/scenarios/canonical-p2.json"),
    include_str!("../../../ci/scenarios/canonical-p3.json"),
    include_str!("../../../ci/scenarios/canonical-p4.json"),
    include_str!("../../../ci/scenarios/canonical-p5.json"),
];

static CONFIG: std::sync::Mutex<()> = std::sync::Mutex::new(());
struct Scratch {
    dir: PathBuf,
    _config: std::sync::MutexGuard<'static, ()>,
}
impl Scratch {
    fn new() -> Self {
        let config = CONFIG.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let dir = std::env::temp_dir()
            .join(format!("soliddraft-analysis-exchange-{}", soliddraft_document::DocumentId::new()));
        std::fs::create_dir(&dir).unwrap();
        soliddraft_app::file::set_config_dir(Some(dir.join("config")));
        Self { dir, _config: config }
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn blank(name: &str) -> AppState {
    AppState::new(Document::new(name, soliddraft_app::startup::kernel()))
}

fn call(state: &mut AppState, name: &str, arguments: Value) -> ToolOutput {
    call_checked(&mut AppTools { state }, name, arguments, &Caller::Mcp { client: "p6-analysis-exchange".into() })
}

fn tool(state: &mut AppState, name: &str, arguments: Value) -> Value {
    let answer = call(state, name, arguments);
    assert!(!answer.is_error, "{name}: {}", answer.content);
    serde_json::from_str(&answer.content).expect("command returned a structured result")
}

fn replay(state: &mut AppState, scenario: &str, last: &str) {
    let scenario: Value = serde_json::from_str(scenario).unwrap();
    for step in scenario["steps"].as_array().unwrap() {
        let name = step["tool"].as_str().unwrap();
        tool(state, name, step["arguments"].clone());
        if name == last {
            return;
        }
    }
    panic!("{} has no {last} step", scenario["name"]);
}

fn circle(state: &mut AppState, plane: &str, center: [f64; 3], diameter: f64, depth: f64, sketch: &str) {
    tool(state, "sketch", json!({"plane":plane,"shapes":[{"shape":"circle","center":center,"diameter":diameter}]}));
    tool(state, "extrude", json!({"sketch":sketch,"depth":depth,"flip":false}));
}

fn crossed_cylinders(state: &mut AppState, boss_diameter: f64) {
    circle(state, "top", [0., 0., 0.], 20., 40., "Sketch1");
    circle(state, "front", [0., 0., 20.], boss_diameter, 20., "Sketch2");
}

fn fitted_ring(state: &mut AppState) {
    crossed_cylinders(state, 8.);
    let doc = &state.doc;
    let topology = doc.kernel().topology(doc.display_body().unwrap()).unwrap();
    let edge = topology.edges.iter().find(|edge| edge.curve == CurveKind::Other).unwrap();
    let named = doc.named_edge(edge.id).unwrap();
    let edge = format!("{} · {}", doc.feature(named.feature).unwrap().name, named.label);
    tool(state, "fillet", json!({"edges":[edge],"radius":1}));
}

fn inertia(state: &mut AppState) {
    let name = state.doc.features.last().unwrap().name.clone();
    let (measured, work) =
        soliddraft_kernel_catallax::with_request_allowance(soliddraft_app::measure::MASS_WORK_LIMIT, || {
            tool(state, "mass_properties", json!({"name":name}))
        });
    assert!(!work.exhausted);
    let tensor: [[[f64; 2]; 3]; 3] = serde_json::from_value(measured["inertia_enclosure_mm5"].clone()).unwrap();
    for (i, row) in tensor.iter().enumerate() {
        assert!(row[i][0] > 0.0, "{name}: {tensor:?}");
        assert!(row.iter().all(|[lo, hi]| lo.is_finite() && hi.is_finite() && lo <= hi));
    }
}

fn drawing(state: &mut AppState, dir: &Path, name: &str) -> Value {
    tool(state, "make_drawing", json!({"template":"iso-a3"}));
    let path = dir.join(format!("{name}.svg"));
    let output = tool(state, "drawing_export_svg", json!({"path":path}));
    assert!(std::fs::read_to_string(path).unwrap().contains("<path"));
    output
}

fn crossing_pipes() -> AppState {
    let mut state = blank("Crossing pipes");
    for (i, (plane, center)) in [("top", [0, 0, -10]), ("right", [-10, 0, 0])].into_iter().enumerate() {
        if i == 1 {
            state.doc.new_body();
        }
        tool(
            &mut state,
            "sketch",
            json!({"plane":plane,"offset":-10,"shapes":[
                {"shape":"circle","center":center,"diameter":10},
                {"shape":"circle","center":center,"diameter":6}
            ]}),
        );
        tool(&mut state, "extrude", json!({"sketch":format!("Sketch{}", i + 1),"depth":20,"flip":false}));
    }
    state.doc.combine(0, 1, soliddraft_kernel_api::BooleanOp::Union).unwrap();
    state
}

fn model_cases(dir: &Path) {
    let mut countersink = blank("Countersink");
    replay(&mut countersink, include_str!("../../../ci/scenarios/countersink.json"), "hole");
    let mass = tool(&mut countersink, "mass_properties", json!({"name":"Hole1"}));
    assert!((mass["volume_mm3"].as_f64().unwrap() - 11807.315651).abs() < 0.005);

    let mut crossing = blank("Crossing cylinders");
    crossed_cylinders(&mut crossing, 20.);
    let body = crossing.doc.display_body().unwrap();
    assert!(crossing.doc.kernel().validate(body).unwrap().manifold_solid);

    let mut ring = blank("Ring fillet");
    fitted_ring(&mut ring);
    inertia(&mut ring);

    let mut housing = blank("Flanged housing");
    replay(&mut housing, CANONICAL[4], "fillet");
    inertia(&mut housing);
    let output = drawing(&mut housing, dir, "housing");
    assert_eq!(output["approximate"], true, "{output}");
    let session = housing.drawing.session.as_ref().unwrap();
    assert!(
        session.doc.drawing.sheets[0].views.iter().any(|view| view.geometry.curves.iter().any(|curve| curve.uncertain))
    );

    let analytic = drawing(&mut countersink, dir, "countersink");
    assert!(analytic["accuracy"]["exact"].as_u64().is_some_and(|count| count > 0), "{analytic}");
    let result = drawing(&mut crossing_pipes(), dir, "crossing-pipes");
    assert_eq!(result["views"], 4, "{result}");
    assert_eq!(result["approximate"], true, "{result}");
}

fn interference_case(dir: &Path) {
    let mut rig = None;
    for (i, part) in CANONICAL.into_iter().enumerate() {
        let scenario: Value = serde_json::from_str(part).unwrap();
        let mut state = blank(&format!("P{}", i + 1));
        for step in scenario["steps"].as_array().unwrap() {
            let name = step["tool"].as_str().unwrap();
            if matches!(name, "drive" | "lattice") || name.starts_with("edit_") {
                break;
            }
            tool(&mut state, name, step["arguments"].clone());
        }
        tool(&mut state, "save", json!({"path":dir.join(format!("p{}.dwprt", i + 1))}));
        if i == 3 {
            tool(&mut state, "make_assembly", json!({}));
            tool(&mut state, "assembly_save", json!({"path":dir.join("clash.dwasm")}));
            rig = Some(state);
        }
    }
    let mut rig = rig.unwrap();
    let mut lattice = blank("Lattice bracket region");
    tool(
        &mut lattice,
        "sketch",
        json!({"plane":"top","shapes":[{"shape":"rectangle","center":[6,4,0],"width":12,"height":8}]}),
    );
    tool(&mut lattice, "extrude", json!({"sketch":"Sketch1","depth":8,"flip":false}));
    tool(&mut lattice, "lattice", json!({"cell":"cubic","cell_size":2,"radius":0.3,"accuracy":0.1,"min_detail":0.1}));
    tool(&mut lattice, "save", json!({"path":dir.join("p6.dwprt")}));

    for (name, diameter, depth) in [("pin7", 14., 34.), ("pin35", 7., 20.), ("bolt", 5., 9.)] {
        let mut state = blank(name);
        circle(&mut state, "top", [0., 0., 0.], diameter, depth, "Sketch1");
        tool(&mut state, "save", json!({"path":dir.join(format!("{name}.dwprt"))}));
    }
    let mut ball = blank("Ball");
    let pole = |v: f64| json!({"u":0,"v":v});
    tool(
        &mut ball,
        "sketch_geometry",
        json!({"plane":"top","operations":[
            {"tool":"add","construction":false,"kind":{"type":"arc","center":pole(0.),"start":pole(-0.1),"end":pole(0.1)}},
            {"tool":"add","construction":false,"kind":{"type":"line","a":pole(0.1),"b":pole(-0.1)}}
        ]}),
    );
    tool(
        &mut ball,
        "revolve",
        json!({"sketch":"Sketch1","axis_origin":[0,0,0],"axis_direction":[0,1,0],"angle_deg":360}),
    );
    tool(&mut ball, "save", json!({"path":dir.join("ball.dwprt")}));

    let mut block = blank("Block");
    tool(
        &mut block,
        "sketch",
        json!({"plane":"top","shapes":[{"shape":"rectangle","center":[4,4,0],"width":8,"height":8}]}),
    );
    tool(&mut block, "extrude", json!({"sketch":"Sketch1","depth":4,"flip":false}));
    tool(&mut block, "save", json!({"path":dir.join("block.dwprt")}));

    let identity = [0, 0, 0, 1];
    for (part, translation, rotation) in [
        ("p2", [0., 0., 3.], [1, 0, 0, 1]),
        ("p6", [21., -4., 0.], identity),
        ("p5", [0., 46., 0.], [1, 0, 0, 1]),
        ("pin7", [0., 46., -2.], identity),
        ("p3", [-30., -60., 0.], [0, 0, 1, 2]),
        ("p3", [-10., -50., 0.], [0, 0, 1, 2]),
        ("p1", [-30., -130., 0.], identity),
        ("pin35", [0., -105., -2.], identity),
        ("bolt", [-20., -118., -2.], identity),
        ("block", [10., -110., 5.], identity),
        ("p6", [30., 46., 10.], [1, 1, 1, 2]),
        ("ball", [27.25, 0.75, 1.5], identity),
    ] {
        tool(
            &mut rig,
            "insert_component",
            json!({"paths":[dir.join(format!("{part}.dwprt"))], "placement":{ "translation":translation,"rotation":rotation }}),
        );
    }
    interference::apply(&mut rig, interference::InterferenceAction::Check);
    while interference::poll(&mut rig) {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let panel = &rig.assembly.interference;
    let (report, _) = panel.report.as_ref().unwrap_or_else(|| panic!("{:?}", panel.error));
    assert_eq!(report.pairs, 78);
    assert!(rig.note.as_ref().unwrap().text.starts_with("78 pairs:"));
    let undecided =
        report.results.iter().filter(|pair| pair.outcome == soliddraft_assembly::Outcome::TouchingOrUndecided);
    for pair in undecided.clone() {
        assert!(!pair.a_label.is_empty() && !pair.b_label.is_empty() && !pair.why.is_empty(), "{pair:?}");
    }
    assert_eq!(undecided.count(), report.touching_or_undecided);
    // Every line the panel shows for a pair is plain: no codes, kernel names or proof words.
    for pair in &report.results {
        let shown = std::iter::once(pair.why.as_str()).chain(pair.exact_refused.iter().map(|r| r.message.as_str()));
        for text in shown {
            eprintln!("{:?} {} and {}: {text}", pair.outcome, pair.a_label, pair.b_label);
            let lower = text.to_lowercase();
            for word in ["catallax", "kernel", " tier", "stage", "certif", "proved", "proven", "verified"] {
                assert!(!lower.contains(word), "{} and {}: {text}", pair.a_label, pair.b_label);
            }
            assert!(
                !text.split_whitespace().any(|w| {
                    let w = w.trim_matches(|c: char| !c.is_ascii_alphanumeric());
                    w.contains('.')
                        && w.contains('-')
                        && w.chars().all(|c| c.is_ascii_lowercase() || c == '.' || c == '-')
                }),
                "a code reaches the panel: {text}"
            );
        }
    }
}

fn iges_cases(dir: &Path) {
    const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../ci/fixtures/import/p6-iges");
    let mut files: Vec<_> = std::fs::read_dir(FIXTURES)
        .unwrap()
        .map(|item| item.unwrap().path())
        .filter(|p| p.extension().is_some_and(|ext| ext == "igs"))
        .collect();
    files.sort();
    assert_eq!(files.len(), 7);
    for mut path in files {
        let name = path.file_stem().unwrap().to_str().unwrap().to_owned();
        let case = &name[..4];
        if case == "3912" {
            // Put a standard colour and a level on the fixture's one trimmed face.
            let source = std::fs::read_to_string(&path).unwrap();
            let mut lines: Vec<_> = source.lines().map(str::to_owned).collect();
            let entity = lines
                .iter()
                .position(|line| line.as_bytes().get(72) == Some(&b'D') && line[..8].trim() == "144")
                .unwrap();
            lines[entity].replace_range(32..40, "      12");
            lines[entity + 1].replace_range(16..24, "       2");
            path = dir.join("coloured-sheet.igs");
            std::fs::write(&path, lines.join("\n") + "\n").unwrap();
        }
        let mut state = blank(&name);
        let candidate = call(&mut state, "preview_import", json!({"path":path,"format":"iges"}));
        if matches!(case, "3806" | "3845") && candidate.is_error {
            assert!(candidate.content.contains("STEP"), "{case}: {}", candidate.content);
            continue;
        }
        assert!(!candidate.is_error, "{case}: {}", candidate.content);
        let preview: Value = serde_json::from_str(&candidate.content).unwrap();
        let imported = call(&mut state, "import_iges", json!({"path":path,"preview_token":preview["token"]}));
        if matches!(case, "3806" | "3845") {
            assert!(imported.is_error && imported.content.contains("STEP"), "{case}: {}", imported.content);
            continue;
        }
        assert!(!imported.is_error, "{case}: {}", imported.content);
        let bodies = state.doc.model().live_bodies();
        assert_eq!(bodies.len(), if case == "3972" { 2 } else { 1 });
        for (_, body) in bodies {
            let topology = state.doc.kernel().topology(body).unwrap();
            if case == "3912" {
                assert_eq!(topology.kind, BodyKind::Sheet);
                assert_eq!(topology.faces.len(), 1);
            } else {
                // Flat spline sheets are planes, so the box takes the user's finest curve setting.
                assert!(topology.faces.iter().all(|face| face.surface == SurfaceKind::Plane));
                assert_eq!(topology.faces.len(), 6);
                let finest = TessellationParams {
                    chord_height: 0.0001 * topology.bbox.diagonal(),
                    curve_angle_deg: 7.5,
                    surface_angle_deg: 7.5,
                    max_edge_length: 0.0,
                    max_aspect_ratio: 0.0,
                };
                let mesh = state.doc.kernel().tessellate(body, &finest).unwrap();
                assert!(!mesh.indices.is_empty(), "{case}");
                let mass = state.doc.kernel().mass_properties(body).unwrap();
                assert!((mass.volume - 6000.).abs() < 0.001 && (mass.area - 2200.).abs() < 0.001, "{case}: {mass:?}");
            }
        }
        let export = dir.join(format!("{case}.igs"));
        let exported = tool(&mut state, "export_iges", json!({"path":export}));
        assert_eq!(exported["evidence"]["kind"], "iges", "{exported}");
        assert_eq!(exported["evidence"]["within_tolerance"], true, "{exported}");
        if case == "3912" {
            let written = std::fs::read_to_string(&export).unwrap();
            let entries: Vec<_> = written.lines().filter(|line| line.as_bytes().get(72) == Some(&b'D')).collect();
            assert!(
                entries
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .any(|entry| { entry[0][32..40].trim() == "12" && entry[1][16..24].trim() == "2" }),
                "export lost the face colour or layer"
            );
        }
        let mut reopened = blank("IGES round trip");
        let preview = tool(&mut reopened, "preview_import", json!({"path":export,"format":"iges"}));
        tool(&mut reopened, "import_iges", json!({"path":export,"preview_token":preview["token"]}));
        assert_eq!(reopened.doc.model().live_bodies().len(), if case == "3972" { 2 } else { 1 });
    }
}

#[test]
fn modeling_and_drawing_cases() {
    model_cases(&Scratch::new().dir);
}

#[test]
fn clash_case() {
    interference_case(&Scratch::new().dir);
}

#[test]
fn iges_exchange_cases() {
    iges_cases(&Scratch::new().dir);
}

/// The countersink scenario's last hole stands 6 mm off the R8 boss's axis, so its 90°
/// countersink runs out through the boss wall: a cone and a cylinder on parallel axes.
/// The countersink cuts only where the boss has material; the expected volume integrates
/// the cone's overlap with the boss in closed-form circle sections.
#[test]
fn countersink_through_the_boss_wall_builds_exactly() {
    let _scratch = Scratch::new();
    let mut state = blank("Countersink beside the boss wall");
    replay(&mut state, include_str!("../../../ci/scenarios/countersink.json"), "feature");
    let hole = tool(
        &mut state,
        "hole",
        json!({"face":"Boss-Extrude2 · End cap","points":[[30,26,15]],"diameter":3,
            "countersink":{"diameter":8,"angle":90}}),
    );
    let doc = &state.doc;
    let body = doc.display_body().unwrap();
    assert!(!doc.faces.is_empty(), "{hole}");
    assert!(doc.kernel().validate(body).unwrap().manifold_solid);
    assert_eq!(doc.kernel().body_accuracy(body).unwrap(), soliddraft_kernel_api::BodyAccuracy::Exact, "{hole}");
    let volume = doc.kernel().mass_properties(body).unwrap().volume.without_mark();
    assert!((volume - 13472.321416).abs() < 0.001, "{volume}");
    // A bore of no width is refused and leaves the part as it was.
    let refused = call(&mut state, "edit_hole", json!({"feature":"Hole3","diameter":0}));
    eprintln!("countersink with no bore: {}", refused.content);
    assert!(refused.is_error, "{}", refused.content);
    let doc = &state.doc;
    assert!(
        (doc.kernel().mass_properties(doc.display_body().unwrap()).unwrap().volume.without_mark() - volume).abs()
            < 1e-9
    );
    let faces = tool(&mut state, "feature", json!({"name":"Hole3"}));
    let surfaces: Vec<_> = faces["faces"].as_array().unwrap().iter().map(|f| f["surface"].clone()).collect();
    assert!(surfaces.contains(&json!("cone")) && surfaces.contains(&json!("cylinder")), "{faces}");
    let dir = std::env::temp_dir().join(format!("soliddraft-countersink-wall-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("countersink-wall.step");
    tool(&mut state, "export_step", json!({"path":path}));
    assert!(std::fs::read_to_string(&path).unwrap().contains("CONICAL_SURFACE"));
    std::fs::remove_dir_all(dir).unwrap();
}

/// The collar scenario's hole that runs from the top annulus into the outer bevel. Before
/// Catallax 522948f6 its mesher could not triangulate the result and the app refused the
/// hole; now the hole builds and shows, its wall is a named cylinder, and undo returns
/// the collar. The holed part's exact mass takes far longer than a click in a debug
/// build, so only the collar before and after is measured.
#[test]
fn a_hole_into_the_collar_bevel_builds_and_shows() {
    let _scratch = Scratch::new();
    let mut state = blank("Collar hole into the bevel");
    let scenario: Value = serde_json::from_str(include_str!("../../../ci/scenarios/collar.json")).unwrap();
    for step in scenario["steps"].as_array().unwrap().iter().take(9) {
        tool(&mut state, step["tool"].as_str().unwrap(), step["arguments"].clone());
    }
    let volume = |state: &AppState| {
        state.doc.kernel().mass_properties(state.doc.display_body().unwrap()).unwrap().volume.without_mark()
    };
    let before = volume(&state);
    let features = state.doc.features.len();
    let answer =
        call(&mut state, "hole", json!({"face":"Revolve1 · Side of line 3","points":[[-10.5,12,0]],"diameter":2}));
    assert!(!answer.is_error, "{}", answer.content);
    assert_eq!(state.doc.features.len(), features + 1);
    assert_eq!(state.doc.display_failure(), None, "the holed collar shows");
    let body = state.doc.display_body().expect("the holed collar reaches the viewport");
    assert!(!state.doc.meshes[&body].indices.is_empty());
    let wall = tool(&mut state, "feature", json!({"name":"Hole2"}));
    assert_eq!(wall["faces"][0]["name"], "Hole2 · Hole 1 wall", "{wall}");
    assert_eq!(wall["faces"][0]["surface"], "cylinder", "{wall}");
    tool(&mut state, "undo", json!({}));
    assert_eq!(state.doc.features.len(), features);
    assert!((volume(&state) - before).abs() < 1e-9);
}

use serde_json::{Value, json};
use soliddraft_app::app_tools::AppTools;
use soliddraft_app::document::Document;
use soliddraft_app::state::AppState;
use soliddraft_assistant::{Caller, ToolHost};
use soliddraft_kernel_api::{StepOptions, Vec3};

const BLOCK: &str = include_str!("data/bored-block.step");

fn probe_dir() -> std::path::PathBuf {
    let dir = std::env::var_os("PROBE_DIR").map_or_else(|| std::env::temp_dir().join("sd-probe"), Into::into);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn call(state: &mut AppState, name: &str, input: Value) -> Result<String, String> {
    let mut tools = AppTools { state };
    let out = tools.call(name, input, &Caller::Mcp { client: "probe".into() });
    if out.is_error { Err(out.content) } else { Ok(out.content) }
}

fn open(name: &str, source: &str) -> AppState {
    let path = std::env::temp_dir().join(format!("probe-{name}.step"));
    std::fs::write(&path, source).unwrap();
    let mut state = AppState::new(Document::new(name, soliddraft_app::startup::kernel()));
    let preview: Value =
        serde_json::from_str(&call(&mut state, "preview_import", json!({ "path": path, "format": "step" })).unwrap())
            .unwrap();
    call(&mut state, "import_step", json!({ "path": path, "preview_token": preview["token"], "decline": [] })).unwrap();
    state
}

fn top(state: &AppState) -> String {
    let body = state.doc.display_body().unwrap();
    let topology = state.doc.kernel().topology(body).unwrap();
    let face = topology
        .faces
        .iter()
        .filter(|f| f.normal.is_some_and(|n| n.distance(Vec3::Z) < 1e-6))
        .max_by(|a, b| a.area.total_cmp(&b.area))
        .unwrap();
    state.doc.any_face_ref(face.id).unwrap().label
}

fn dump(name: &str, path: &std::path::Path) {
    if let Ok(bytes) = std::fs::read(path) {
        let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        println!("ZZFILE {name} {hex}");
    }
}

fn probe(name: &str, state: &mut AppState) {
    let body = state.doc.display_body().unwrap();
    println!(
        "== {name}: accuracy {:?} volume {:?}",
        state.doc.kernel().body_accuracy(body),
        state.doc.kernel().mass_properties(body).map(|m| m.volume.without_mark())
    );
    let found = call(state, "pmi_recognise", json!({}));
    println!("{name} recognise: {:?}", found.map(|f| f.replace(['\n', ' '], "")));
    for (tool, ext) in [("export_iges", "iges"), ("export_stl", "stl"), ("export_3d_pdf", "pdf")] {
        let path = std::env::temp_dir().join(format!("probe-{name}.{ext}"));
        let _ = std::fs::remove_file(&path);
        println!("{name} {tool}: {:?}", call(state, tool, json!({ "path": path })).map(|f| f.replace(['\n', ' '], "")));
        dump(&format!("{name}.{ext}"), &path);
    }
}

#[test]
fn zz_probe() {
    let two = include_str!("../../../ci/fixtures/import/two-blocks-5um.step")
        .replace("(0.,0.,10.)", "(0.,0.,10.003)")
        .replace("(20.005,0.,10.)", "(20.005,0.,10.003)");
    let mut state = open("two", &two);
    probe("two", &mut state);
    let body = state.doc.display_body().unwrap();
    let bbox = state.doc.kernel().topology(body).unwrap().bbox;
    let middle = (bbox.min + bbox.max) * 0.5;
    let face = top(&state);
    let drilled =
        call(&mut state, "hole", json!({ "face": face, "points": [[middle.x, middle.y, bbox.max.z]], "diameter": 1 }));
    println!("two hole: {:?}", drilled.map(|_| ()));
    probe("two-drilled", &mut state);

    probe("bored", &mut open("bored", BLOCK));
    for (name, open_one) in [("cup", true), ("sealed", false)] {
        let mut state = open(name, BLOCK);
        let open_faces = if open_one { vec![top(&state)] } else { vec![] };
        if let Err(why) = call(&mut state, "shell", json!({ "open_faces": open_faces, "thickness": 1 })) {
            println!("{name}: shell refused {why}");
            continue;
        }
        probe(name, &mut state);
        let body = state.doc.display_body().unwrap();
        let step = state.doc.kernel().export_step(body, &StepOptions::default()).unwrap().text;
        probe(&format!("{name}-file"), &mut open(&format!("{name}-file"), &step));
    }
}

use serde_json::{Value, json};
use soliddraft_app::command_tools::{CommandTools, ProposalBook, Surface};
use soliddraft_app::document::Document;
use soliddraft_assistant::{Caller, ToolHost};
use soliddraft_kernel_api::Vec3;

const BLOCK: &str = include_str!("data/bored-block.step");

fn probe_dir() -> std::path::PathBuf {
    let dir = std::env::var_os("PROBE_DIR").map_or_else(|| std::env::temp_dir().join("sd-probe"), Into::into);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn call(doc: &mut Document, book: &mut ProposalBook, name: &str, input: Value) -> Result<String, String> {
    let mut tools = CommandTools { doc, book, surface: Surface::Mcp, drawing: None };
    let out = tools.call(name, input, &Caller::Mcp { client: "probe".into() });
    if out.is_error { Err(out.content) } else { Ok(out.content) }
}

fn open(name: &str, source: &str) -> (Document, ProposalBook) {
    let path = std::env::temp_dir().join(format!("probe-{name}.step"));
    std::fs::write(&path, source).unwrap();
    let mut doc = Document::new(name, soliddraft_app::startup::kernel());
    let mut book = ProposalBook::default();
    let preview: Value =
        serde_json::from_str(&call(&mut doc, &mut book, "preview_import", json!({ "path": path, "format": "step" })).unwrap()).unwrap();
    call(&mut doc, &mut book, "import_step", json!({ "path": path, "preview_token": preview["token"], "decline": [] })).unwrap();
    (doc, book)
}

fn top(doc: &Document) -> String {
    let body = doc.display_body().unwrap();
    let topology = doc.kernel().topology(body).unwrap();
    let face = topology.faces.iter().filter(|f| f.normal.is_some_and(|n| n.distance(Vec3::Z) < 1e-6))
        .max_by(|a, b| a.area.total_cmp(&b.area)).unwrap();
    doc.any_face_ref(face.id).unwrap().label
}

fn probe(name: &str, doc: &mut Document, book: &mut ProposalBook) {
    let body = doc.display_body().unwrap();
    println!("== {name}: accuracy {:?} volume {:?}", doc.kernel().body_accuracy(body),
        doc.kernel().mass_properties(body).map(|m| m.volume.without_mark()));
    let dir = probe_dir();
    let found = call(doc, book, "pmi_recognise", json!({}));
    println!("{name} recognise: {found:?}");
    for (tool, ext) in [("export_iges", "iges"), ("export_stl", "stl"), ("export_3d_pdf", "pdf"), ("export_step", "step")] {
        let path = dir.join(format!("{name}.{ext}"));
        println!("{name} {tool}: {:?}", call(doc, book, tool, json!({ "path": path })));
    }
}

#[test]
fn zz_probe() {
    let (mut doc, mut book) = open("bored", BLOCK);
    probe("bored", &mut doc, &mut book);
    for (name, faces) in [("cup", true), ("closed", false)] {
        let (mut doc, mut book) = open(name, BLOCK);
        let open_faces = if faces { vec![top(&doc)] } else { vec![] };
        match call(&mut doc, &mut book, "shell", json!({ "open_faces": open_faces, "thickness": 1 })) {
            Ok(_) => probe(name, &mut doc, &mut book),
            Err(why) => println!("{name}: shell refused {why}"),
        }
    }
    for entry in std::fs::read_dir(probe_dir()).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "step") && path.file_stem().unwrap().to_str().unwrap().starts_with("in-") {
            let name = path.file_stem().unwrap().to_str().unwrap().to_owned();
            let (mut doc, mut book) = open(&name, &std::fs::read_to_string(&path).unwrap());
            probe(&name, &mut doc, &mut book);
        }
    }
}

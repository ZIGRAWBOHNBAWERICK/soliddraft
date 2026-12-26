//! A mesh part opens, saves and imports in work that grows with its faces and not with their
//! square. The count is of the comparisons of ids and origins, which every search through a list of
//! faces makes, so it is the same on any machine.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use soliddraft_app::app_tools::AppTools;
use soliddraft_app::state::AppState;
use soliddraft_assistant::Caller;
use soliddraft_assistant::tools::call_checked;
use soliddraft_document::ConfigScope;
use soliddraft_kernel_api::comparisons;
use soliddraft_materials::{Appearance, Srgb};
use soliddraft_model::{AppearanceTarget, Command, FaceRef};

fn state() -> AppState {
    AppState::new(soliddraft_app::startup::new_document())
}

fn tool(state: &mut AppState, name: &str, arguments: Value) -> Value {
    let caller = Caller::Mcp { client: "test".into() };
    let out = call_checked(&mut AppTools { state }, name, arguments, &caller);
    assert!(!out.is_error, "{name}: {}", out.content);
    serde_json::from_str(&out.content).unwrap()
}

/// Rough ground on a flat base, `n` by `n` cells, as a binary STL. Each triangle on top is a face
/// of its own, as on a scan.
fn ground(n: usize) -> Vec<u8> {
    let height = |i: usize, j: usize| 20.0 + ((i * 7919 + j * 104_729 + i * j * 31) % 97) as f32 / 32.0;
    let top = |(i, j): (usize, usize)| [i as f32, j as f32, height(i, j)];
    let low = |(i, j): (usize, usize)| [i as f32, j as f32, 0.0];
    let mut triangles: Vec<[[f32; 3]; 3]> = Vec::new();
    for (i, j) in (0..n).flat_map(|i| (0..n).map(move |j| (i, j))) {
        triangles.push([top((i, j)), top((i + 1, j)), top((i + 1, j + 1))]);
        triangles.push([top((i, j)), top((i + 1, j + 1)), top((i, j + 1))]);
    }
    let sides = [|k, _| (k, 0), |k, n| (n, k), |k, n| (n - k, n), |k, n| (0, n - k)];
    let rim: Vec<(usize, usize)> =
        sides.iter().flat_map(|side: &fn(usize, usize) -> (usize, usize)| (0..n).map(move |k| side(k, n))).collect();
    let middle = [n as f32 / 2.0, n as f32 / 2.0, 0.0];
    for (k, a) in rim.iter().enumerate() {
        let b = rim[(k + 1) % rim.len()];
        triangles.extend([[low(*a), low(b), top(b)], [low(*a), top(b), top(*a)], [low(b), low(*a), middle]]);
    }
    let mut out = vec![0u8; 80];
    out.extend((triangles.len() as u32).to_le_bytes());
    for triangle in triangles {
        out.extend([0u8; 12]);
        triangle.iter().flatten().for_each(|x| out.extend(x.to_le_bytes()));
        out.extend([0u8; 2]);
    }
    out
}

/// The comparisons of each step, by its name.
#[derive(Default)]
struct Counts(BTreeMap<&'static str, u64>);

impl Counts {
    fn of<T>(&mut self, step: &'static str, run: impl FnOnce() -> T) -> T {
        let before = comparisons::made();
        let out = run();
        self.0.insert(step, comparisons::made() - before);
        out
    }

    /// Every face and edge of the open part by its reference and its label, and a colour of its own
    /// on each face, put there, shown and taken off again.
    fn names_and_colours(&mut self, st: &mut AppState, steps: [&'static str; 5]) {
        let model = st.doc.model();
        let topology = model.kernel().topology(model.body().unwrap()).unwrap();
        let refs: Vec<FaceRef> =
            self.of(steps[0], || model.body_face_refs(&topology).into_iter().map(Result::unwrap).collect());
        self.of(steps[1], || {
            topology.faces.iter().for_each(|face| assert!(model.face_ref(face.id).is_ok()));
            // Two faces of a mesh can share several edges, and then an edge may have no name.
            topology.edges.iter().for_each(|edge| drop(model.edge_ref(edge.id)));
        });
        let colours = refs.iter().enumerate().map(|(i, face)| {
            let colour = Srgb::new(i as u8, (i >> 8) as u8, 200);
            Command::SetAppearance {
                target: AppearanceTarget::Face { face: face.clone() },
                appearance: Some(Appearance::new(format!("c{i:05}"), format!("Colour {i}"), colour)),
                scope: ConfigScope::All,
            }
        });
        let colours = Command::Batch { label: "Colours".into(), commands: colours.collect() };
        let before = model.materials().clone();
        let mut part = model.fork();
        self.of(steps[2], || part.execute(colours).unwrap());
        let table = self.of(steps[3], || part.appearance_table(None));
        assert!(table.lost.is_empty(), "{:?}", table.lost.first());
        for (i, face) in topology.faces.iter().enumerate() {
            assert_eq!(table.of(face.id).id.as_str(), format!("c{i:05}"));
        }
        self.of(steps[4], || part.undo().unwrap());
        assert_eq!(*part.materials(), before);
    }
}

fn scratch() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("soliddraft-large-mesh-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The faces of a part from `n` by `n` cells of ground, and what each step on it took. With
/// `copied`, a pattern copies the body, so that half the faces are named by the ones they copy.
fn steps(dir: &Path, n: usize, copied: bool) -> (usize, Counts) {
    let mut counts = Counts::default();
    let source = dir.join("ground.stl");
    std::fs::write(&source, ground(n)).unwrap();
    let mut st = state();
    let mut input = json!({ "path": source, "format": "mesh" });
    let preview = counts.of("preview", || tool(&mut st, "preview_import", input.clone()));
    input["preview_token"] = preview["token"].clone();
    counts.of("import", || tool(&mut st, "import_mesh", input));
    if copied {
        let pattern = json!({ "direction": [1, 0, 0], "spacing": 100, "count": 2 });
        counts.of("pattern", || tool(&mut st, "linear_pattern", pattern));
    }
    let faces = st.doc.faces.len();
    assert!(faces >= 2 * n * n, "{faces} faces");
    counts.names_and_colours(&mut st, ["names", "picks", "colours", "colours shown", "colours undone"]);
    counts.of("undo", || tool(&mut st, "undo", json!({})));
    counts.of("redo", || tool(&mut st, "redo", json!({})));
    let saved = dir.join("ground.dwprt");
    let said = counts.of("save", || tool(&mut st, "save", json!({ "path": saved })));
    assert_eq!(said["warning"], Value::Null, "{said}");
    let mut again = state();
    counts.of("open", || tool(&mut again, "open", json!({ "path": saved })));
    assert_eq!(again.doc.faces.len(), faces);
    let opened = ["opened names", "opened picks", "opened colours", "opened colours shown", "opened colours undone"];
    counts.names_and_colours(&mut again, opened);
    (faces, counts)
}

/// Four times the faces may take a little over four times the comparisons. A step that goes through
/// all of them for each would take sixteen times.
#[test]
fn no_step_goes_through_every_face_for_each_face() {
    let dir = scratch();
    for (copied, sizes) in [(false, [10, 20]), (true, [6, 12])] {
        let [(few, small), (many, large)] = sizes.map(|n| steps(&dir, n, copied));
        let growth = many as f64 / few as f64;
        for (step, now) in &large.0 {
            let was = small.0[step];
            eprintln!("{step}: {was} for {few} faces, {now} for {many}");
            // A step that compares next to nothing has no growth to speak of.
            let allowed = 1.5 * growth * was.max(few as u64) as f64;
            assert!((*now as f64) < allowed, "{step}: {was} for {few} faces and {now} for {many}");
        }
    }
    let _ = std::fs::remove_dir_all(dir);
}

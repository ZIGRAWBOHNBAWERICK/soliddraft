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
use soliddraft_kernel_api::{FaceInfo, Topology, comparisons};
use soliddraft_materials::{Appearance, Srgb};
use soliddraft_model::query::{EdgeQuery, FaceQuery};
use soliddraft_model::{AppearanceTarget, Candidate, Command, FaceRef};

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
struct Counts(BTreeMap<String, u64>);

impl Counts {
    fn of<T>(&mut self, step: impl Into<String>, run: impl FnOnce() -> T) -> T {
        let before = comparisons::made();
        let out = run();
        self.0.insert(step.into(), comparisons::made() - before);
        out
    }

    /// Every face and edge of the open part by its reference and its label, those of its first
    /// feature by a search, and a colour of its own on each face, put there, shown and taken off
    /// again. Then as many colours on faces the part no longer has.
    fn names_and_colours(&mut self, st: &AppState, when: &str) {
        let model = st.doc.model();
        let topologies: Vec<Topology> =
            model.live_bodies().into_iter().map(|(_, body)| model.kernel().topology(body).unwrap()).collect();
        let faces: Vec<&FaceInfo> = topologies.iter().flat_map(|topology| &topology.faces).collect();
        let refs: Vec<FaceRef> = self.of(format!("{when} names"), || {
            topologies.iter().flat_map(|topology| model.body_face_refs(topology)).map(Result::unwrap).collect()
        });
        self.of(format!("{when} picks"), || {
            faces.iter().for_each(|face| assert!(model.face_ref(face.id).is_ok()));
            // Two faces of a mesh can share several edges, and then an edge may have no name.
            topologies.iter().flat_map(|t| &t.edges).for_each(|edge| drop(model.edge_ref(edge.id)));
        });
        let feature = Some(model.features()[0].id);
        let found = self.of(format!("{when} found"), || {
            model.find_edges(&EdgeQuery { feature, ..Default::default() });
            model.find_faces(&FaceQuery { feature, ..Default::default() })
        });
        assert!(found.len() * 2 >= topologies[0].faces.len(), "{} faces", found.len());
        let paint = |(i, face): (usize, FaceRef)| {
            let colour = Srgb::new(i as u8, (i >> 8) as u8, 200);
            Command::SetAppearance {
                target: AppearanceTarget::Face { face },
                appearance: Some(Appearance::new(format!("c{i:05}"), format!("Colour {i}"), colour)),
                scope: ConfigScope::All,
            }
        };
        let colours = |refs: Vec<FaceRef>| Command::Batch {
            label: "Colours".into(),
            commands: refs.into_iter().enumerate().map(paint).collect(),
        };
        let before = model.materials().clone();
        let mut part = model.fork();
        self.of(format!("{when} colours"), || part.execute(colours(refs.clone())).unwrap());
        let table = self.of(format!("{when} colours shown"), || part.appearance_table(None));
        assert!(table.lost.is_empty(), "{:?}", table.lost.first());
        for (i, face) in faces.iter().enumerate() {
            assert_eq!(table.of(face.id).id.as_str(), format!("c{i:05}"));
        }
        self.of(format!("{when} colours undone"), || part.undo().unwrap());
        assert_eq!(*part.materials(), before);

        // Numbers past all the part has given, as a cut or another file leaves them.
        let gone =
            |face: &FaceRef| FaceRef { ordinal: face.ordinal + 1_000_000, of: Default::default(), ..face.clone() };
        part.execute(colours(refs.iter().map(gone).collect())).unwrap();
        let table = self.of(format!("{when} lost colours"), || part.appearance_table(None));
        assert_eq!(table.lost.len(), refs.len());
        let body = part.live_bodies()[0].1;
        let repair = part.resolve_face(&gone(&refs[0]), body).unwrap_err();
        assert_eq!(repair.candidates.first(), Some(&Candidate::Face(faces[0].id)), "a repair still offers the face");
    }
}

fn scratch() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("soliddraft-large-mesh-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// What is made of the ground.
#[derive(Clone, Copy)]
enum Part {
    /// One body.
    Ground,
    /// One body with a copy of itself, so that half the faces are named by the ones they copy.
    Copied,
    /// Two bodies. Whatever is asked of one of them, the other has not got.
    TwoBodies,
}

/// The faces of a part from `n` by `n` cells of ground, and what each step on it took.
fn steps(dir: &Path, n: usize, part: Part) -> (usize, Counts) {
    let mut counts = Counts::default();
    let source = dir.join("ground.stl");
    std::fs::write(&source, ground(n)).unwrap();
    let saved = dir.join("ground.dwprt");
    let mut st = state();
    let mut input = json!({ "path": source, "format": "mesh" });
    let preview = counts.of("preview", || tool(&mut st, "preview_import", input.clone()));
    input["preview_token"] = preview["token"].clone();
    counts.of("import", || tool(&mut st, "import_mesh", input));
    match part {
        Part::Ground => {}
        Part::Copied => {
            let pattern = json!({ "direction": [1, 0, 0], "spacing": 100, "count": 2 });
            counts.of("pattern", || tool(&mut st, "linear_pattern", pattern));
        }
        Part::TwoBodies => {
            let mut two = st.doc.model().fork();
            let kind = two.features()[0].kind.clone();
            two.execute(Command::AddFeatureInBody { body: 1, kind, via_assistant: false, position: None }).unwrap();
            assert_eq!(two.live_bodies().len(), 2);
            std::fs::write(&saved, two.to_bytes().unwrap()).unwrap();
            tool(&mut st, "open", json!({ "path": saved }));
        }
    }
    let faces = st.doc.faces.len();
    assert!(faces >= 2 * n * n, "{faces} faces");
    counts.names_and_colours(&st, "made");
    if !matches!(part, Part::TwoBodies) {
        counts.of("undo", || tool(&mut st, "undo", json!({})));
        counts.of("redo", || tool(&mut st, "redo", json!({})));
    }
    let said = counts.of("save", || tool(&mut st, "save", json!({ "path": saved })));
    assert_eq!(said["warning"], Value::Null, "{said}");
    let mut again = state();
    counts.of("open", || tool(&mut again, "open", json!({ "path": saved })));
    assert_eq!(again.doc.faces.len(), faces);
    counts.names_and_colours(&again, "opened");
    (faces, counts)
}

/// Four times the faces may take a little over four times the comparisons. A step that goes through
/// all of them for each would take sixteen times.
#[test]
fn no_step_goes_through_every_face_for_each_face() {
    let dir = scratch();
    for (part, sizes) in [(Part::Ground, [10, 20]), (Part::Copied, [6, 12]), (Part::TwoBodies, [8, 16])] {
        let [(few, small), (many, large)] = sizes.map(|n| steps(&dir, n, part));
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

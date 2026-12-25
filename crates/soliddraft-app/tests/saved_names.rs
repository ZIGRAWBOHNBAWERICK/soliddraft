//! What a saved reference to a face means. The parts in `data/saved-names` were saved by earlier
//! builds with a colour of its own on every face those could name; the file beside each says
//! where every face and edge was that a reference of that build meant.

use serde_json::{Value, json};
use soliddraft_app::app_tools::AppTools;
use soliddraft_app::state::AppState;
use soliddraft_assistant::Caller;
use soliddraft_assistant::tools::call_checked;
use soliddraft_document::ConfigScope;
use soliddraft_kernel_api::{BodyId, FaceInfo, Vec3};
use soliddraft_materials::{Appearance, Srgb};
use soliddraft_model::{AppearanceTarget, Command, Document as Part, EdgeRef, FaceRef};
use std::path::{Path, PathBuf};

fn state() -> AppState {
    AppState::new(soliddraft_app::startup::new_document())
}

fn tool(state: &mut AppState, name: &str, arguments: Value) -> Value {
    let caller = Caller::Mcp { client: "test".into() };
    let out = call_checked(&mut AppTools { state }, name, arguments, &caller);
    assert!(!out.is_error, "{name}: {}", out.content);
    serde_json::from_str(&out.content).unwrap()
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("soliddraft-saved-names-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn bodies(part: &Part) -> Vec<(BodyId, Vec<FaceInfo>)> {
    let faces = |body| part.kernel().topology(body).unwrap().faces;
    part.live_bodies().into_iter().map(|(_, body)| (body, faces(body))).collect()
}

/// Whether `face` is where a recorded one was.
fn there(face: &FaceInfo, at: Vec3, area: f64) -> bool {
    face.centroid.distance(at) < 1e-6 && (face.area - area).abs() < 1e-6 * area.max(1.0)
}

/// The face `r` finds, in whichever body has it.
fn found(part: &Part, r: &FaceRef) -> Result<FaceInfo, String> {
    let mut why = String::new();
    for (body, faces) in bodies(part) {
        match part.resolve_face(r, body) {
            Ok(id) => return Ok(faces.into_iter().find(|face| face.id == id).unwrap()),
            Err(repair) => why = repair.message,
        }
    }
    Err(why)
}

/// Every name an earlier build gave a face or an edge means the same one after the part opens
/// here: by the reference, by its label and by the colour saved with it. The parts are copies of
/// a mesh with a boss and a hole on it, some copied twice, with a hole and a sketch on copied
/// faces, and a mesh turned in its scene that was made a part and copied.
#[test]
fn every_saved_name_means_the_face_it_meant() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/saved-names");
    let mut parts = 0;
    for file in std::fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().path()) {
        if file.extension().is_none_or(|extension| extension != "dwprt") {
            continue;
        }
        parts += 1;
        let name = file.file_stem().unwrap().to_string_lossy().into_owned();
        let saved: Value = serde_json::from_slice(&std::fs::read(file.with_extension("json")).unwrap()).unwrap();
        let part = Part::from_bytes(&std::fs::read(&file).unwrap(), soliddraft_app::startup::kernel()).unwrap();
        for f in part.features() {
            assert!(part.status(f.id).unwrap().is_ok(), "{name}, {}: {:?}", f.name, part.status(f.id));
        }
        let count: usize = bodies(&part).iter().map(|(_, faces)| faces.len()).sum();
        assert_eq!(count, saved["faces"].as_array().unwrap().len(), "{name}");

        let table = part.appearance_table(None);
        assert!(table.lost.is_empty(), "{name}: {:?}", table.lost);
        let point = |v: &Value| Vec3::new(v[0].as_f64().unwrap(), v[1].as_f64().unwrap(), v[2].as_f64().unwrap());
        let mut named = 0;
        for face in saved["faces"].as_array().unwrap() {
            let (at, area) = (point(&face["centroid"]), face["area"].as_f64().unwrap());
            let now = bodies(&part).into_iter().flat_map(|(_, faces)| faces).find(|f| there(f, at, area));
            let now = now.unwrap_or_else(|| panic!("{name}: no face at {at:?}"));
            let c = table.of(now.id).base_color;
            assert_eq!(json!([c.r, c.g, c.b]), face["colour"], "{name}: the colour of {}", face["label"]);
            // A name for all the pieces of a face, kept beside the others only where it is another.
            let pieces = if face["pieces"].is_null() { &face["reference"] } else { &face["pieces"] };
            if let Ok(pieces) = serde_json::from_value::<FaceRef>(pieces.clone()) {
                let all = bodies(&part).into_iter().find_map(|(b, _)| part.resolve_face_pieces(&pieces, b).ok());
                assert!(all.is_some_and(|all| all.contains(&now.id)), "{name}: the pieces of {}", face["label"]);
            }
            let Ok(r) = serde_json::from_value::<FaceRef>(face["reference"].clone()) else { continue };
            named += 1;
            assert_eq!(found(&part, &r).map(|f| f.id), Ok(now.id), "{name}: {}", face["label"]);
            assert_eq!(part.face_label(now.id).map(|l| l.text).as_deref(), face["label"].as_str(), "{name}");
        }
        for edge in saved["edges"].as_array().unwrap() {
            let r: EdgeRef = serde_json::from_value(edge["reference"].clone()).unwrap();
            let edges = bodies(&part).into_iter().find_map(|(body, _)| {
                let id = part.resolve_edge(&r, body).ok()?;
                part.kernel().topology(body).unwrap().edge(id).cloned()
            });
            let now = edges.unwrap_or_else(|| panic!("{name}: no edge for {r:?}"));
            assert!(now.midpoint.distance(point(&edge["midpoint"])) < 1e-6, "{name}: {now:?} for {edge}");
        }
        eprintln!(
            "{name}: {named} faces and {} edges by name, {:?}",
            saved["edges"].as_array().unwrap().len(),
            started.elapsed()
        );
        assert!(named > 0, "{name}");
    }
    assert_eq!(parts, 8);
}

/// A box as a binary STL, its triangles from the `first` on. With `cut`, its top slopes down to
/// one side.
fn box_stl(first: usize, cut: bool) -> Vec<u8> {
    let (low, high) = ([0f32, 0.0, 0.0], [40f32, 30.0, 10.0]);
    let mut corners: Vec<[f32; 3]> =
        (0..8usize).map(|i| std::array::from_fn(|k| if i >> k & 1 == 1 { high[k] } else { low[k] })).collect();
    if cut {
        (corners[5][2], corners[7][2]) = (6.0, 6.0);
    }
    let quads = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5usize]];
    let mut triangles: Vec<[usize; 3]> = quads.iter().flat_map(|[a, b, c, d]| [[*a, *b, *c], [*a, *c, *d]]).collect();
    triangles.rotate_left(first);
    let mut out = vec![0u8; 80];
    out.extend((triangles.len() as u32).to_le_bytes());
    for t in triangles {
        out.extend([0u8; 12]);
        t.iter().flat_map(|v| corners[*v]).for_each(|x| out.extend(x.to_le_bytes()));
        out.extend([0u8; 2]);
    }
    out
}

/// A part of the box with a boss and a hole.
fn bossed(dir: &Path) -> AppState {
    let mut st = state();
    let source = dir.join("box.stl");
    std::fs::write(&source, box_stl(0, false)).unwrap();
    let preview = tool(&mut st, "preview_import", json!({ "path": source, "format": "mesh" }));
    let accept = json!({ "path": source, "format": "mesh", "preview_token": preview["token"] });
    tool(&mut st, "import_mesh", accept);
    let boss = json!({ "shape": "rectangle", "center": [12, 15, 10], "width": 12, "height": 10 });
    tool(&mut st, "sketch", json!({ "plane": "top", "offset": 10, "shapes": [boss] }));
    tool(&mut st, "extrude", json!({ "sketch": "Sketch1", "depth": 6, "flip": false }));
    let hole = json!({ "face": "Boss-Extrude1 · End cap", "points": [[12, 15, 16]], "diameter": 4, "depth": 4 });
    tool(&mut st, "hole", hole);
    st
}

/// A reference taken now names a copied face by the face it copies, so it stays on that face when
/// an earlier edit changes how many faces there are. A number alone, as earlier builds saved,
/// finds its face too or asks for it again; it never settles on another one.
#[test]
fn a_reference_to_a_copied_face_stays_there_when_faces_come_and_go() {
    let dir = scratch("edits");
    let mut st = bossed(&dir);
    let boss = json!({ "shape": "rectangle", "center": [30, 15, 10], "width": 8, "height": 6 });
    tool(&mut st, "sketch", json!({ "plane": "top", "offset": 10, "shapes": [boss] }));
    tool(&mut st, "extrude", json!({ "sketch": "Sketch2", "depth": 4, "flip": false }));
    tool(&mut st, "linear_pattern", json!({ "direction": [1, 0, 0], "spacing": 100, "count": 2 }));
    tool(&mut st, "mirror", json!({ "plane": "right", "keep_original": true }));
    let saved = dir.join("part.dwprt");
    tool(&mut st, "save", json!({ "path": saved }));

    // A colour by number on every copied face, as an earlier build kept them.
    let kernel = soliddraft_app::startup::kernel();
    let mut part = Part::from_bytes(&std::fs::read(&saved).unwrap(), kernel).unwrap();
    let named = |face: FaceInfo| Some((part.face_ref(face.id).ok()?, face));
    let faces = bodies(&part).into_iter().flat_map(|(_, faces)| faces);
    let taken: Vec<(FaceRef, FaceInfo)> = faces.filter_map(named).filter(|(r, _)| !r.of.is_empty()).collect();
    assert!(taken.len() > 24, "{}", taken.len());
    let number = |r: &FaceRef| FaceRef { of: Default::default(), ..r.clone() };
    let look = Appearance::new("blue", "Blue", Srgb::new(30, 60, 200));
    let paint = |(r, _): &(FaceRef, FaceInfo)| Command::SetAppearance {
        target: AppearanceTarget::Face { face: number(r) },
        appearance: Some(look.clone()),
        scope: ConfigScope::All,
    };
    let commands = taken.iter().map(paint).collect();
    part.execute(Command::Batch { label: "Colours".into(), commands }).unwrap();
    std::fs::write(&saved, part.to_bytes().unwrap()).unwrap();
    let mut st = state();
    tool(&mut st, "open", json!({ "path": saved }));
    assert_eq!(soliddraft_app::import::report::read_again(&st.doc), None);

    // Without the first boss the faces of the second have other numbers.
    for feature in ["Hole1", "Boss-Extrude1"] {
        tool(&mut st, "suppress", json!({ "feature": feature, "suppressed": true }));
    }
    let part = st.doc.model();
    let (mut held, mut asked) = (0, 0);
    for (r, was) in &taken {
        let stayed = bodies(part).iter().flat_map(|(_, faces)| faces).any(|now| there(now, was.centroid, was.area));
        match found(part, r) {
            // The plate's top has grown where the boss was.
            Ok(now) => {
                assert!(now.centroid.distance(was.centroid) < if stayed { 1e-6 } else { 2.0 }, "{}: {now:?}", r.label);
                assert_eq!(now.normal, was.normal, "{}", r.label);
                held += 1;
            }
            Err(why) => assert!(!stayed, "{}: {why}", r.label),
        }
        if stayed {
            match found(part, &number(r)) {
                Ok(now) => assert!(there(&now, was.centroid, was.area), "{} by number: {now:?}", r.label),
                Err(_) => asked += 1,
            }
        }
    }
    assert!(held > 12 && asked > 0, "{held} of {} by name, {asked} asked for by number", taken.len());
    let (said, warns) = soliddraft_app::import::report::read_again(&st.doc).unwrap();
    assert!(warns && said.contains("so they are not shown"), "{said}");
    let _ = std::fs::remove_dir_all(dir);
}

/// A replaced mesh keeps what is on its faces when they are the same, in whatever order its
/// triangles come, and the preview lists what a changed one loses before it is accepted.
#[test]
fn a_replaced_mesh_keeps_its_faces_or_says_what_is_lost() {
    let dir = scratch("replace");
    let mut st = bossed(&dir);
    let top = |st: &AppState| {
        let part = st.doc.model();
        let faces = bodies(part).into_iter().flat_map(|(_, faces)| faces);
        let top = faces.into_iter().find(|f| f.area > 800.0 && f.normal.is_some_and(|n| n.z > 0.999)).unwrap();
        part.face_ref(top.id).unwrap().label
    };
    let face = top(&st);
    tool(&mut st, "hole", json!({ "face": face, "points": [[32, 8, 10]], "diameter": 5, "depth": 4 }));
    tool(&mut st, "linear_pattern", json!({ "direction": [0, 1, 0], "spacing": 60, "count": 2 }));
    let volume = |st: &AppState| {
        let part = st.doc.model();
        for f in part.features() {
            assert!(part.status(f.id).unwrap().is_ok(), "{}: {:?}", f.name, part.status(f.id));
        }
        bodies(part).iter().map(|(b, _)| part.kernel().mass_properties(*b).unwrap().volume).sum::<f64>()
    };
    let before = volume(&st);
    let replace = |st: &mut AppState, name: &str, bytes: Vec<u8>, accept: bool| {
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        let preview = tool(st, "preview_import", json!({ "path": path, "format": "mesh", "feature": "Import1" }));
        if accept {
            let token = &preview["token"];
            let input = json!({ "path": path, "format": "mesh", "feature": "Import1", "preview_token": token });
            tool(st, "replace_import", input);
        }
        preview["needs_repair"].clone()
    };
    // The same box, its triangles in another order.
    assert_eq!(replace(&mut st, "turned-over.stl", box_stl(5, false), true), json!([]));
    assert!((volume(&st) / before - 1.0).abs() < 1e-9, "{} for {before}", volume(&st));
    assert_eq!(top(&st), face);

    // A sloping top is another plane, so what lies on it is named first.
    let lost = replace(&mut st, "sloped.stl", box_stl(0, true), false);
    let owners: Vec<&str> = lost.as_array().unwrap().iter().map(|item| item["owner"].as_str().unwrap()).collect();
    assert!(owners.contains(&"Hole2"), "{lost}");
    let _ = std::fs::remove_dir_all(dir);
}

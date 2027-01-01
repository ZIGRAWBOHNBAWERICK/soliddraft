//! Convert to solid, as agents and the window run it: meshes of an imported scene become parts
//! with real faces where they were, keep their names, colours and mates, come back with undo and
//! open again from their files. Frames are kept in `SOLIDDRAFT_SCENE_SOLIDS_PROOF_DIR` (default
//! `target/scene-solids-test`).

use egui::vec2;
use egui_kittest::{Harness, kittest::Queryable};
use glam::{DQuat, DVec3};
use serde_json::{Value, json};
use soliddraft_app::app::{Automation, SolidDraftApp};
use soliddraft_app::app_tools::AppTools;
use soliddraft_app::assembly::{AssemblyAction, AssemblySession};
use soliddraft_app::state::{AppAction, AppState};
use soliddraft_app::viewport::camera::StandardView;
use soliddraft_assistant::Caller;
use soliddraft_assistant::tools::call_checked;
use soliddraft_kernel_api::{BodyAccuracy, SurfaceKind};
use soliddraft_model::Document as Part;
use std::collections::BTreeMap;
use std::f64::consts::{PI, TAU};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The bored block: its side, its height, its bore and how many sides the mesh gives that.
const SIDE: f64 = 40.0;
const HEIGHT: f64 = 20.0;
const BORE: f64 = 8.0;
const SIDES: usize = 24;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("soliddraft-scene-solids-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn state() -> AppState {
    AppState::new(soliddraft_app::startup::new_document())
}

fn attempt(state: &mut AppState, name: &str, arguments: Value) -> Result<Value, String> {
    let caller = Caller::Mcp { client: "test".into() };
    let out = call_checked(&mut AppTools { state }, name, arguments, &caller);
    if out.is_error { Err(out.content) } else { Ok(serde_json::from_str(&out.content).unwrap()) }
}

fn tool(state: &mut AppState, name: &str, arguments: Value) -> Value {
    attempt(state, name, arguments).unwrap_or_else(|why| panic!("{name}: {why}"))
}

/// A closed mesh of the bored block, each face turned and moved by `place`, and which of its
/// triangles are the bore's.
fn bored_block(place: impl Fn(DVec3) -> DVec3) -> (Vec<DVec3>, Vec<[usize; 3]>, Vec<usize>) {
    let mut points = Vec::new();
    for z in [0.0, HEIGHT] {
        for q in 0..4 {
            let turn = PI / 4.0 + PI / 2.0 * q as f64;
            let half = SIDE / 2.0;
            points.push(DVec3::new(half * turn.cos().signum(), half * turn.sin().signum(), z));
        }
        for i in 0..SIDES {
            let turn = TAU * i as f64 / SIDES as f64;
            points.push(DVec3::new(BORE * turn.cos(), BORE * turn.sin(), z));
        }
    }
    let corner = |top: usize, q: usize| top * (4 + SIDES) + q % 4;
    let rim = |top: usize, i: usize| top * (4 + SIDES) + 4 + i % SIDES;
    let (mut triangles, mut bore) = (Vec::new(), Vec::new());
    for q in 0..4 {
        for i in q * SIDES / 4..(q + 1) * SIDES / 4 {
            triangles.push([corner(1, q), rim(1, i + 1), rim(1, i)]);
            triangles.push([corner(0, q), rim(0, i), rim(0, i + 1)]);
        }
        let i = (q + 1) * SIDES / 4;
        triangles.push([corner(1, q), corner(1, q + 1), rim(1, i)]);
        triangles.push([corner(0, q), rim(0, i), corner(0, q + 1)]);
        triangles.push([corner(0, q), corner(0, q + 1), corner(1, q + 1)]);
        triangles.push([corner(0, q), corner(1, q + 1), corner(1, q)]);
    }
    for i in 0..SIDES {
        for t in [[rim(0, i + 1), rim(0, i), rim(1, i)], [rim(0, i + 1), rim(1, i), rim(1, i + 1)]] {
            bore.push(triangles.len());
            triangles.push(t);
        }
    }
    (points.into_iter().map(place).collect(), triangles, bore)
}

fn usd_mesh(name: &str, points: &[DVec3], triangles: &[[usize; 3]], more: &str) -> String {
    let points: Vec<String> = points.iter().map(|p| format!("({:.9}, {:.9}, {:.9})", p.x, p.y, p.z)).collect();
    let indices: Vec<String> = triangles.iter().flatten().map(usize::to_string).collect();
    format!(
        "def Mesh \"{name}\" (prepend apiSchemas = [\"MaterialBindingAPI\"])\n{{\nuniform token subdivisionScheme = \"none\"\n\
         point3f[] points = [{}]\nint[] faceVertexCounts = [{}]\nint[] faceVertexIndices = [{}]\n{more}\n}}\n",
        points.join(", "),
        vec!["3"; triangles.len()].join(", "),
        indices.join(", ")
    )
}

fn material(name: &str, [r, g, b]: [f64; 3]) -> String {
    format!(
        "def Material \"{name}\"\n{{\ntoken outputs:surface.connect = </World/Looks/{name}/S.outputs:surface>\n\
         def Shader \"S\"\n{{\nuniform token info:id = \"UsdPreviewSurface\"\n\
         color3f inputs:diffuseColor = ({r}, {g}, {b})\ntoken outputs:surface\n}}\n}}\n"
    )
}

/// A cube cage from -20 to 20 mm as a USD subdivision surface, which USD's default scheme
/// rounds.
fn subdivision_cube(name: &str, x: f64, more: &str) -> String {
    let points: Vec<String> =
        [(-1, -1, -1), (1, -1, -1), (1, 1, -1), (-1, 1, -1), (-1, -1, 1), (1, -1, 1), (1, 1, 1), (-1, 1, 1)]
            .iter()
            .map(|(a, b, c)| {
                format!("({}, {}, {})", x + f64::from(*a) * 20.0, f64::from(*b) * 20.0, f64::from(*c) * 20.0)
            })
            .collect();
    format!(
        "def Mesh \"{name}\"\n{{\n{more}int[] faceVertexCounts = [4, 4, 4, 4, 4, 4]\n\
         int[] faceVertexIndices = [0, 3, 2, 1, 4, 5, 6, 7, 0, 1, 5, 4, 1, 2, 6, 5, 2, 3, 7, 6, 3, 0, 4, 7]\n\
         point3f[] points = [{}]\n}}\n",
        points.join(", ")
    )
}

/// A subdivision surface with a closed cage becomes a freeform part of the engine's smooth
/// faces; a creased one, which the cage cannot say, becomes the flat faces it refines to.
#[test]
fn a_subdivision_surface_converts_to_the_smooth_faces_of_its_cage() {
    let dir = scratch("subdivision");
    let creases = "int[] creaseIndices = [0, 1, 2, 3, 0, 4, 5, 6, 7, 4, 0, 4, 1, 5, 2, 6, 3, 7]\n\
                   int[] creaseLengths = [5, 5, 2, 2, 2, 2]\nfloat[] creaseSharpnesses = [10, 10, 10, 10, 10, 10]\n";
    let text = format!(
        "#usda 1.0\n(\ndefaultPrim = \"World\"\nmetersPerUnit = 0.001\nupAxis = \"Z\"\n)\ndef Xform \"World\"\n{{\n{}{}}}\n",
        subdivision_cube("Pebble", 0.0, ""),
        subdivision_cube("Block", 60.0, creases)
    );
    std::fs::write(dir.join("round.usda"), text).unwrap();
    let mut s = state();
    tool(&mut s, "import_scene", json!({ "path": dir.join("round.usda"), "out": dir.join("round.dwasm") }));
    let paths = [path_of(&s, "Pebble"), path_of(&s, "Block")];
    let made = tool(&mut s, "assembly_parts", json!({ "action": "to_solid", "paths": paths }));
    let converted = made["converted"].as_array().unwrap();
    assert_eq!(converted.len(), 2, "{made}");
    let of = |name: &str| converted.iter().find(|p| p["name"] == name).unwrap_or_else(|| panic!("{made}"));
    let (pebble, block) = (of("Pebble"), of("Block"));
    assert_eq!((&pebble["faces"], &pebble["fitted"]["freeform"]), (&json!(6), &json!(6)), "{pebble}");
    // The surface lies on the limit the mesh was refined to, well within what is allowed.
    let (apart, allowed) = (pebble["distance_mm"].as_f64().unwrap(), pebble["within_mm"].as_f64().unwrap());
    assert!(apart < 0.2 && apart <= allowed, "{pebble}");
    assert_eq!((&block["faces"], &block["fitted"]["freeform"]), (&json!(6), &json!(0)), "{block}");
    assert!(block["distance_mm"].as_f64().unwrap() < 1e-6, "{block}");
    // The smooth part is a freeform feature, so its cage can be pulled.
    let files = made["files"].as_array().unwrap();
    let smooth = files.iter().filter_map(Value::as_str).find(|f| f.ends_with("Pebble.dwprt")).unwrap();
    let part = Part::open(Path::new(smooth), soliddraft_app::startup::kernel()).unwrap();
    let forms = part.features().iter().filter(|f| matches!(f.kind, soliddraft_model::FeatureKind::Form(_))).count();
    assert_eq!(forms, 1);
    let body = part.live_bodies()[0].1;
    let faces = part.kernel().topology(body).unwrap().faces;
    assert_eq!(faces.len(), 6);
    assert!(faces.iter().all(|f| matches!(f.surface, SurfaceKind::Spline | SurfaceKind::Other)), "{faces:?}");
    // The smooth cube holds less than its cage and more than a ball that fits in it.
    let volume = part.kernel().mass_properties(body).unwrap().volume.without_mark();
    assert!(volume > 4.0 / 3.0 * PI * 1000.0 && volume < 64_000.0, "{volume}");
    let _ = std::fs::remove_dir_all(dir);
}

/// `BrepArray` files another program wrote, NVIDIA's usd-brep, open as parts whose volumes
/// and areas are those of the shapes they hold; one the engine cannot take is named.
#[test]
fn brep_files_another_program_wrote_open_as_the_shapes_they_hold() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ci/fixtures/scene-import/usd-brep");
    let dir = scratch("usd-brep");
    let (cube, face) = (1000.0, 600.0);
    // A cube with a ball of 2 mm radius hollowed out of it.
    let (ball, skin) = (4.0 / 3.0 * PI * 8.0, 4.0 * PI * 4.0);
    // A cone 30 mm in radius and 50 mm tall, and a ball of 63.5548585652638 mm.
    let (r, h): (f64, f64) = (30.0, 50.0);
    let cone = (PI * r * r * h / 3.0, PI * r * (r + r.hypot(h)));
    let big: f64 = 63.554_858_565_263_8;
    let sphere = (4.0 / 3.0 * PI * big.powi(3), 4.0 * PI * big * big);
    let cases: [(&str, &[(f64, f64)]); 6] = [
        ("Cube", &[(cube, face)]),
        ("CubeFaceMaterials", &[(cube, face)]),
        ("cubeWithVoid", &[(cube - ball, face + skin)]),
        ("Cone_SmConnect_Brep", &[cone]),
        ("sphere_nurbs", &[sphere]),
        // Two cubes that share an edge.
        ("nonManifoldCubes", &[(cube, face), (cube, face)]),
    ];
    for (name, shapes) in cases {
        let mut s = state();
        let out = dir.join(format!("{name}.dwasm"));
        tool(&mut s, "import_scene", json!({ "path": fixtures.join(format!("{name}.usda")), "out": out }));
        let mut found = Vec::new();
        let files = std::fs::read_dir(dir.join(format!("{name}.parts"))).unwrap().map(|f| f.unwrap().path());
        for file in files.filter(|f| f.extension().is_some_and(|e| e == "dwprt")) {
            let part = Part::open(&file, soliddraft_app::startup::kernel()).unwrap();
            for (_, body) in part.live_bodies() {
                let mass = part.kernel().mass_properties(body).unwrap();
                found.push((mass.volume.without_mark(), mass.area));
            }
        }
        assert_eq!(found.len(), shapes.len(), "{name}: {found:?}");
        for ((volume, area), (v, a)) in found.iter().zip(shapes) {
            assert!(
                (volume - v).abs() < 1e-5 * v && (area - a).abs() < 1e-5 * a,
                "{name}: {volume} {area}, not {v} {a}"
            );
        }
    }
    // Its faces and edges miss each other by a little more than the file's own tolerance.
    let mut s = state();
    let call = json!({ "path": fixtures.join("mouse.usda"), "out": dir.join("mouse.dwasm") });
    let why = attempt(&mut s, "import_scene", call).unwrap_err();
    assert!(why.contains("/World/mouse") && why.contains("miss each other"), "{why}");
    let _ = std::fs::remove_dir_all(dir);
}

/// How the block is turned in its file.
fn turned(p: DVec3) -> DVec3 {
    DQuat::from_axis_angle(DVec3::new(1.0, 2.0, 2.0) / 3.0, 0.4) * p + DVec3::new(3.0, -4.0, 5.0)
}

/// A scene of three groups: a blue block with a red bore, turned in its own file, placed twice; a
/// green one of the same shape under another name; and an open sheet.
fn scene(dir: &Path) -> PathBuf {
    let (points, triangles, bore) = bored_block(turned);
    let faces: Vec<String> = bore.iter().map(usize::to_string).collect();
    let red = format!(
        "rel material:binding = </World/Looks/blue>\ndef GeomSubset \"bore\" (prepend apiSchemas = [\"MaterialBindingAPI\"])\n\
         {{\nuniform token elementType = \"face\"\nuniform token familyName = \"materialBind\"\n\
         int[] indices = [{}]\nrel material:binding = </World/Looks/red>\n}}",
        faces.join(", ")
    );
    let block = usd_mesh("Block", &points, &triangles, &red);
    let twin = usd_mesh("Twin", &points, &triangles, "rel material:binding = </World/Looks/green>");
    let sheet = usd_mesh("Sheet", &[DVec3::ZERO, DVec3::X * 9.0, DVec3::Y * 9.0], &[[0, 1, 2]], "");
    let at = |x: f64, y: f64| {
        format!("double3 xformOp:translate = ({x}, {y}, 0)\nuniform token[] xformOpOrder = [\"xformOp:translate\"]\n")
    };
    let looks =
        material("blue", [0.0, 0.0, 1.0]) + &material("red", [1.0, 0.0, 0.0]) + &material("green", [0.0, 1.0, 0.0]);
    let text = format!(
        "#usda 1.0\n(\ndefaultPrim = \"World\"\nmetersPerUnit = 0.001\nupAxis = \"Z\"\n)\ndef Xform \"World\"\n{{\n\
         def Scope \"Looks\"\n{{\n{looks}}}\n\
         def Xform \"Left\"\n{{\n{}{block}}}\n\
         def Xform \"Right\"\n{{\n{}{block}}}\n\
         def Xform \"Rack\"\n{{\n{}{twin}{sheet}}}\n}}\n",
        at(-100.0, 0.0),
        at(100.0, 0.0),
        at(0.0, 100.0),
    );
    let file = dir.join("rig.usda");
    std::fs::write(&file, text).unwrap();
    file
}

fn session(state: &AppState) -> &AssemblySession {
    state.assembly.session.as_ref().expect("an open assembly")
}

/// Every part and mesh by the names on its path: its kind and its box.
fn placed(state: &AppState) -> BTreeMap<String, (soliddraft_document::DocKind, [DVec3; 2])> {
    let doc = &session(state).doc;
    let table = doc.table();
    let mut out = BTreeMap::new();
    for row in table.subtree(soliddraft_assembly::OccurrenceIndex::ROOT).into_iter().skip(1) {
        let kind = doc.store().get(table.definition(row)).kind;
        if table.flags(row).has(soliddraft_assembly::Flags::REMOVED) || kind == soliddraft_document::DocKind::Assembly {
            continue;
        }
        let mut names = vec![doc.tree_label(row)];
        let mut at = row;
        while let Some(up) = table.parent(at).filter(|up| *up != soliddraft_assembly::OccurrenceIndex::ROOT) {
            names.push(doc.tree_label(up));
            at = up;
        }
        names.reverse();
        // From the corners drawn: the box of a turned component is only the turned box of its part.
        let world = table.world(row);
        let mesh = doc.store().get(table.definition(row)).mesh.clone().expect("a drawn part");
        let corners = mesh.positions.iter().map(|p| world.apply(DVec3::from_array(p.map(f64::from))));
        let [mut low, mut high] = [DVec3::INFINITY, DVec3::NEG_INFINITY];
        corners.for_each(|p| (low, high) = (low.min(p), high.max(p)));
        out.insert(names.join("/"), (kind, [low, high]));
    }
    out
}

fn path_of(state: &AppState, name: &str) -> String {
    let doc = &session(state).doc;
    let table = doc.table();
    let mut rows = table.subtree(soliddraft_assembly::OccurrenceIndex::ROOT).into_iter().skip(1);
    let leaf = |r: &soliddraft_assembly::OccurrenceIndex| {
        !table.flags(*r).has(soliddraft_assembly::Flags::ASSEMBLY) && doc.tree_label(*r) == name
    };
    table.path(rows.find(leaf).unwrap_or_else(|| panic!("no {name}"))).to_string()
}

fn same_places(
    a: &BTreeMap<String, (soliddraft_document::DocKind, [DVec3; 2])>,
    b: &BTreeMap<String, (soliddraft_document::DocKind, [DVec3; 2])>,
    within: f64,
) {
    assert_eq!(a.keys().collect::<Vec<_>>(), b.keys().collect::<Vec<_>>());
    for (name, (_, was)) in a {
        let now = &b[name].1;
        assert!((0..2).all(|i| was[i].abs_diff_eq(now[i], within)), "{name} moved from {was:?} to {now:?}");
    }
}

fn files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let entries = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path());
    entries.map(|p| (p.file_name().unwrap().to_string_lossy().into_owned(), std::fs::read(p).unwrap())).collect()
}

#[test]
fn meshes_of_one_shape_become_parts_where_they_were() {
    use soliddraft_document::DocKind;
    let dir = scratch("tools");
    let mut st = state();
    let out = dir.join("rig.dwasm");
    tool(&mut st, "import_scene", json!({ "path": scene(&dir), "out": out }));
    let before = placed(&st);
    let parts = dir.join("rig.parts");
    let on_disk = files(&parts);
    assert_eq!(before.len(), 4, "{:?}", before.keys());

    // One mesh, and every other of its shape: the block's other placement and the twin.
    let block = path_of(&st, "Block");
    let call = json!({ "action": "to_solid", "paths": [block], "every_copy": true });
    let done = tool(&mut st, "assembly_parts", call);
    let made = done["converted"].as_array().unwrap();
    assert_eq!((made.len(), done["paths"].as_array().unwrap().len()), (made.len(), 3), "{done}");
    let height = BORE * (1.0 - (PI / SIDES as f64).cos());
    for part in made {
        assert_eq!((&part["fitted"]["planes"], &part["fitted"]["cylinders"]), (&json!(6), &json!(1)), "{part}");
        assert_eq!((&part["exact"], &part["stayed_flat"]), (&json!(true), &json!([])), "{part}");
        let [distance, within] = ["distance_mm", "within_mm"].map(|key| part[key].as_f64().unwrap());
        assert!(distance <= within && (distance - height).abs() < 0.01, "{distance} of {within} for {height}");
    }
    let after = placed(&st);
    same_places(&before, &after, 0.01);
    for (name, (kind, _)) in &after {
        let expected = if name.ends_with("Sheet") { DocKind::Mesh } else { DocKind::Part };
        assert_eq!(*kind, expected, "{name}");
    }

    // The bore is red and the rest blue in the block; the twin is green all over.
    let read = |name: &str| {
        let bytes = std::fs::read(parts.join(name)).unwrap();
        Part::from_bytes(&bytes, soliddraft_app::startup::kernel()).unwrap()
    };
    for (file, bore, rest) in [("Block.dwprt", [255, 0, 0], [0, 0, 255]), ("Twin.dwprt", [0, 255, 0], [0, 255, 0])] {
        let part = read(file);
        let (_, body) = part.live_bodies()[0];
        assert_eq!(part.kernel().body_accuracy(body).unwrap(), BodyAccuracy::Exact);
        let colours = part.appearance_table(None);
        let topology = part.kernel().topology(body).unwrap();
        assert_eq!(topology.faces.len(), 7, "{file}");
        for face in &topology.faces {
            let c = colours.of(face.id).base_color;
            let expected = if face.surface == SurfaceKind::Cylinder { bore } else { rest };
            assert_eq!([c.r, c.g, c.b], expected, "{file} {:?}", face.surface);
        }
        // The part has the mesh's frame, so its flat faces are turned as the mesh's are.
        let up = turned(DVec3::Z) - turned(DVec3::ZERO);
        let caps = topology.faces.iter().filter_map(|f| f.normal);
        let caps = caps.filter(|n| (DVec3::new(n.x, n.y, n.z).dot(up).abs() - 1.0).abs() < 1e-6).count();
        assert_eq!((caps, &part.truth()["format"]), (2, &json!("soliddraft-part/18")), "{file}");
        let volume = part.kernel().mass_properties(body).unwrap().volume.without_mark();
        let expected = SIDE * SIDE * HEIGHT - PI * BORE * BORE * HEIGHT;
        assert!((volume - expected).abs() < 0.05, "{file}: {volume} for {expected}");
    }

    // One undo step puts every file back; redo makes them again.
    tool(&mut st, "undo", json!({}));
    assert_eq!(files(&parts), on_disk);
    assert!(placed(&st).values().all(|(kind, _)| *kind == DocKind::Mesh));
    same_places(&before, &placed(&st), 0.0);
    tool(&mut st, "redo", json!({}));
    same_places(&after, &placed(&st), 0.0);

    // Saved and opened by another session, it shows and weighs the same parts.
    tool(&mut st, "assembly_save", json!({ "path": out }));
    let mut again = state();
    tool(&mut again, "open", json!({ "path": out }));
    same_places(&after, &placed(&again), 0.0);
    let summary = tool(&mut again, "model_summary", json!({}));
    for occurrence in summary["assembly"]["occurrences"].as_object().unwrap().values() {
        assert_eq!((&occurrence["status"], &occurrence["warning"]), (&json!("current"), &Value::Null), "{occurrence}");
    }
    let weighed = tool(&mut again, "assembly_mass_properties", json!({}));
    let volume = weighed["mass_properties"]["volume_mm3"].as_f64().unwrap();
    let expected = 3.0 * (SIDE * SIDE * HEIGHT - PI * BORE * BORE * HEIGHT);
    assert!((volume - expected).abs() < 0.2, "{volume} for {expected}");

    // A part made of a mesh takes a hole like any other.
    let part = read("Twin.dwprt");
    let (_, body) = part.live_bodies()[0];
    let topology = part.kernel().topology(body).unwrap();
    let side = topology.faces.iter().find(|f| f.normal.is_some() && (f.area - SIDE * HEIGHT).abs() < 0.01).unwrap();
    let hole = json!({
        "face": part.face_ref(side.id).unwrap().label,
        "points": [[side.centroid.x, side.centroid.y, side.centroid.z]], "diameter": 4, "depth": 6,
    });
    tool(&mut again, "open", json!({ "path": parts.join("Twin.dwprt") }));
    tool(&mut again, "hole", hole);
    let (_, body) = again.doc.model().live_bodies()[0];
    let drilled = again.doc.model().kernel().mass_properties(body).unwrap().volume.without_mark();
    let expected = expected / 3.0 - PI * 4.0 * 6.0;
    assert!((drilled - expected).abs() < 0.1, "{drilled} for {expected}");

    // A mesh that encloses nothing stays, and the answer says why.
    let sheet = path_of(&st, "Sheet");
    let why = attempt(&mut st, "assembly_parts", json!({ "action": "to_solid", "paths": [sheet] })).unwrap_err();
    assert!(why.contains("Sheet: Its surface has open edges"), "{why}");

    // A direct edit starts from the solid where the part has it: without its bore the block is
    // whole, in the same place.
    let mut part = read("Twin.dwprt");
    let (_, body) = part.live_bodies()[0];
    let faces = part.kernel().topology(body).unwrap().faces;
    let bore = faces.iter().find(|f| f.surface == SurfaceKind::Cylinder).unwrap();
    let edit = soliddraft_model::DirectFaceFeature {
        face: Some(part.face_ref(bore.id).unwrap()),
        edit: soliddraft_model::DirectFaceOperation::DeleteHole,
    };
    let kind = soliddraft_model::FeatureKind::DirectFace(edit);
    let add = soliddraft_model::Command::AddFeature { kind, name: None, position: None, via_assistant: false };
    let id = part.execute(add).unwrap().created.unwrap();
    assert!(part.status(id).unwrap().is_ok(), "{:?}", part.status(id));
    let whole = part.kernel().mass_properties(part.live_bodies()[0].1).unwrap();
    let c = whole.centroid;
    let middle = turned(DVec3::new(0.0, 0.0, HEIGHT / 2.0));
    assert!((whole.volume - SIDE * SIDE * HEIGHT).abs() < 0.05, "{}", whole.volume);
    assert!(DVec3::new(c.x, c.y, c.z).distance(middle) < 1e-3, "{c:?} for {middle}");
    let _ = std::fs::remove_dir_all(dir);
}

/// Corners and triangles.
type Mesh = (Vec<DVec3>, Vec<[usize; 3]>);

/// Which cells of the slab's top, by column and row.
type Cells = fn(usize, usize) -> bool;

/// A slab with a 10 x 10 grid of cells on its top and the triangles of those `red` picks. With
/// `pin`, a loose pin beside it, so that a round face is fitted. Without it the part is all flat.
fn slab(pin: bool, red: Cells) -> (Mesh, Vec<usize>) {
    let mut mesh = (Vec::new(), Vec::new());
    mesh.0.extend((0..121).map(|i| DVec3::new(10.0 * (i % 11) as f64, 10.0 * (i / 11) as f64, 10.0)));
    mesh.0.extend([[0.0, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]].map(|[x, y]| DVec3::new(x, y, 0.0)));
    let mut cells = Vec::new();
    for (i, j) in (0..100).map(|k| (k % 10, k / 10)) {
        let at = |i: usize, j: usize| j * 11 + i;
        for t in [[at(i, j), at(i + 1, j), at(i + 1, j + 1)], [at(i, j), at(i + 1, j + 1), at(i, j + 1)]] {
            if red(i, j) {
                cells.push(mesh.1.len());
            }
            mesh.1.push(t);
        }
    }
    let rims: [fn(usize) -> usize; 4] = [|k| k, |k| k * 11 + 10, |k| 120 - k, |k| (10 - k) * 11];
    for (side, rim) in rims.iter().enumerate() {
        let (a, b) = (121 + side, 121 + (side + 1) % 4);
        mesh.1.extend((0..10).map(|k| [a, rim(k + 1), rim(k)]));
        mesh.1.push([a, b, rim(10)]);
    }
    mesh.1.extend([[121, 123, 122], [121, 124, 123]]);
    if pin {
        let first = mesh.0.len();
        prism(&mut mesh, [10.0, 0.0, 6.0], 48, false);
        mesh.0[first..].iter_mut().for_each(|p| *p += DVec3::new(200.0, 50.0, 0.0));
    }
    (mesh, cells)
}

/// The colour of the slab's top in a part.
fn top_colour(part: &Part) -> [u8; 3] {
    let faces = part.live_bodies().into_iter().flat_map(|(_, body)| part.kernel().topology(body).unwrap().faces);
    let top = faces.into_iter().find(|f| f.area > 5000.0 && f.normal.is_some_and(|n| n.z > 0.99)).unwrap();
    let c = part.appearance_table(None).of(top.id).base_color;
    [c.r, c.g, c.b]
}

/// Converts the slab, blue with the cells of its top that `red` picks in red. Answers the part's
/// file and its report.
fn painted_slab(dir: &Path, pin: bool, red: Cells) -> (PathBuf, Vec<String>) {
    let ((points, triangles), cells) = slab(pin, red);
    let cells: Vec<String> = cells.iter().map(usize::to_string).collect();
    let subset = format!(
        "rel material:binding = </World/Looks/blue>\ndef GeomSubset \"red\" (prepend apiSchemas = [\"MaterialBindingAPI\"])\n\
         {{\nuniform token elementType = \"face\"\nuniform token familyName = \"materialBind\"\n\
         int[] indices = [{}]\nrel material:binding = </World/Looks/red>\n}}",
        cells.join(", ")
    );
    let looks = material("blue", [0.0, 0.0, 1.0]) + &material("red", [1.0, 0.0, 0.0]);
    let text = format!(
        "#usda 1.0\n(\ndefaultPrim = \"World\"\nmetersPerUnit = 0.001\nupAxis = \"Z\"\n)\ndef Xform \"World\"\n{{\n\
         def Scope \"Looks\"\n{{\n{looks}}}\n{}}}\n",
        usd_mesh("Slab", &points, &triangles, &subset)
    );
    std::fs::write(dir.join("slab.usda"), text).unwrap();
    let mut st = state();
    tool(&mut st, "import_scene", json!({ "path": dir.join("slab.usda"), "out": dir.join("slab.dwasm") }));
    let mesh = path_of(&st, "Slab");
    let done = tool(&mut st, "assembly_parts", json!({ "action": "to_solid", "paths": [mesh] }));
    let report: soliddraft_assembly::SolidReport = serde_json::from_value(done["converted"][0].clone()).unwrap();
    (dir.join("slab.parts/Slab.dwprt"), report.lines())
}

fn read_part(file: &Path) -> Part {
    Part::from_bytes(&std::fs::read(file).unwrap(), soliddraft_app::startup::kernel()).unwrap()
}

/// A face whose colour changes inside it takes the one that covers most of its area, wherever
/// the other lies on it and whether the part is fitted or all flat, and the report says that
/// there was another.
#[test]
fn a_face_takes_the_colour_of_most_of_its_area() {
    let (red, blue) = ([255, 0, 0], [0, 0, 255]);
    type Case = (&'static str, Cells, [u8; 3], bool);
    let cases: [Case; 6] = [
        ("part", |i, _| i < 4, blue, true),
        ("few-inside", |i, j| (i == 3 || i == 6) && (j == 3 || j == 6), blue, true),
        ("few-left", |i, j| !((i == 3 || i == 6) && (j == 3 || j == 6)), red, true),
        ("corners", |i, j| (i == 0 || i == 9) && (j == 0 || j == 9), blue, true),
        ("one-cell", |i, j| i == 5 && j == 5, blue, true),
        ("whole", |_, _| true, red, false),
    ];
    for ((name, picked, expected, crossed), pin) in cases.into_iter().flat_map(|case| [(case, true), (case, false)]) {
        let dir = scratch(name);
        let (file, lines) = painted_slab(&dir, pin, picked);
        assert_eq!(top_colour(&read_part(&file)), expected, "{name}, pin {pin}");
        let said = lines.iter().any(|line| line.starts_with("The mesh has more than one colour on 1 face"));
        assert_eq!(said, crossed, "{name}, pin {pin}: {lines:?}");
        assert_eq!(lines[0].starts_with("Every face is flat: 6 faces"), !pin, "{lines:?}");
        assert!(!lines.iter().any(|line| line.contains("colours of its") || line.contains("its faces")), "{lines:?}");
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// Puts a boss on a sketch on the open slab's top, a hole in its top and a round on one of its
/// upright edges, then saves it, opens it again and edits the hole. The slab came from a mesh.
fn the_slab_takes_features(st: &mut AppState, file: &Path) {
    let volume = |st: &AppState| {
        let part = st.doc.model();
        part.kernel().mass_properties(part.live_bodies()[0].1).unwrap().volume.without_mark()
    };
    let faces = |st: &AppState| {
        let part = st.doc.model();
        part.kernel().topology(part.live_bodies()[0].1).unwrap()
    };
    let label = |st: &AppState, normal: DVec3| {
        let topology = faces(st);
        let that_way = |n: soliddraft_kernel_api::Vec3| DVec3::new(n.x, n.y, n.z).dot(normal) > 0.999;
        let mut found = topology.faces.iter().filter(|f| f.area > 500.0 && f.normal.is_some_and(that_way));
        let face = found.next().expect("a face that way");
        st.doc.model().face_ref(face.id).unwrap().label
    };
    let slab = 100.0 * 100.0 * 10.0;
    assert!((volume(st) - slab).abs() < 1e-6, "{}", volume(st));
    let top = label(st, DVec3::Z);

    let disc = json!({ "shape": "circle", "center": [30, 30, 10], "diameter": 20 });
    tool(st, "sketch", json!({ "plane": top, "shapes": [disc] }));
    tool(st, "extrude", json!({ "sketch": "Sketch1", "depth": 5, "flip": false }));
    let boss = PI * 100.0 * 5.0;
    assert!((volume(st) - slab - boss).abs() < 0.01, "{}", volume(st));
    assert_eq!(label(st, DVec3::Z), top, "the top keeps its name round the boss");

    tool(st, "hole", json!({ "face": top, "points": [[70, 70, 10]], "diameter": 8, "depth": 6 }));
    let hole = PI * 16.0 * 6.0;
    assert!((volume(st) - slab - boss + hole).abs() < 0.01, "{}", volume(st));

    let sides = [label(st, DVec3::X), label(st, DVec3::Y)].map(Value::from);
    let import = top.split(" · ").next().unwrap();
    let edges = tool(st, "feature", json!({ "name": import }))["edges"].as_array().unwrap().clone();
    let upright = edges.iter().find(|e| sides.iter().all(|side| e["faces"].as_array().unwrap().contains(side)));
    tool(st, "fillet", json!({ "edges": [upright.expect("an upright edge")["name"]], "radius": 3 }));
    let round = (1.0 - PI / 4.0) * 9.0 * 10.0;
    let expected = slab + boss - hole - round;
    assert!((volume(st) - expected).abs() < 0.01, "{} for {expected}", volume(st));

    tool(st, "save", json!({ "path": file }));
    let mut again = state();
    tool(&mut again, "open", json!({ "path": file }));
    assert!((volume(&again) - expected).abs() < 0.01, "{} for {expected}", volume(&again));
    assert_eq!(label(&again, DVec3::Z), top);
    tool(&mut again, "edit_hole", json!({ "feature": "Hole1", "diameter": 10, "depth": 6 }));
    let wider = expected + hole - PI * 25.0 * 6.0;
    assert!((volume(&again) - wider).abs() < 0.01, "{} for {wider}", volume(&again));
}

/// The faces of a part that stayed all flat take a sketch, a hole and a round like any others, and
/// keep their colours through them.
#[test]
fn a_flat_part_takes_features_on_its_faces() {
    let dir = scratch("flat");
    let (file, _) = painted_slab(&dir, false, |i, _| i < 4);
    let mut st = state();
    tool(&mut st, "open", json!({ "path": file }));
    the_slab_takes_features(&mut st, &file);
    let part = read_part(&file);
    assert_eq!(top_colour(&part), [0, 0, 255]);
    // Named all at once, the faces have the names they have one by one.
    let topology = part.kernel().topology(part.live_bodies()[0].1).unwrap();
    for (face, name) in topology.faces.iter().zip(part.body_face_refs(&topology)) {
        assert_eq!(name, part.face_ref(face.id));
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// So do the faces of an STL and of an OBJ opened as parts, with no scene in between.
#[test]
fn a_mesh_opened_as_a_part_takes_features_on_its_faces() {
    let dir = scratch("meshes");
    let ((points, triangles), _) = slab(false, |_, _| false);
    let mut stl = vec![0u8; 80];
    stl.extend((triangles.len() as u32).to_le_bytes());
    let mut obj: String = points.iter().map(|p| format!("v {} {} {}\n", p.x, p.y, p.z)).collect();
    for t in &triangles {
        stl.extend([0u8; 12]);
        for p in t.map(|v| points[v]) {
            stl.extend(p.to_array().iter().flat_map(|v| (*v as f32).to_le_bytes()));
        }
        stl.extend([0u8; 2]);
        obj.push_str(&format!("f {} {} {}\n", t[0] + 1, t[1] + 1, t[2] + 1));
    }
    for (name, bytes) in [("slab.stl", stl), ("slab.obj", obj.into_bytes())] {
        let source = dir.join(name);
        std::fs::write(&source, bytes).unwrap();
        let mut st = state();
        let preview = tool(&mut st, "preview_import", json!({ "path": source, "format": "mesh" }));
        let accept = json!({ "path": source, "format": "mesh", "preview_token": preview["token"] });
        tool(&mut st, "import_mesh", accept);
        the_slab_takes_features(&mut st, &dir.join("slab.dwprt"));
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// The volume and the centroid of a closed mesh.
fn bulk((points, triangles): &Mesh) -> (f64, DVec3) {
    let (mut volume, mut moment) = (0.0, DVec3::ZERO);
    for [a, b, c] in triangles.iter().map(|t| t.map(|v| points[v])) {
        let part = a.dot(b.cross(c)) / 6.0;
        volume += part;
        moment += part * (a + b + c) / 4.0;
    }
    (volume, moment / volume)
}

/// Converts `mesh`, placed in a sub-assembly that a second assembly shares and moves it in. The
/// part has the mesh's frame, so the second assembly shows it where it was, turned as it was.
/// Answers what the part became.
fn keeps_its_place_in_two_assemblies(name: &str, mesh: &Mesh) -> soliddraft_assembly::SolidReport {
    use soliddraft_assembly::placement::Placement;
    use soliddraft_assembly::schema::Override;
    let dir = scratch(name);
    let body = usd_mesh("Piece", &mesh.0, &mesh.1, "");
    let group = |name: &str, x: f64| {
        format!(
            "def Xform \"{name}\"\n{{\ndouble3 xformOp:translate = ({x}, 0, 0)\n\
             uniform token[] xformOpOrder = [\"xformOp:translate\"]\n{body}}}\n"
        )
    };
    let head = "#usda 1.0\n(\ndefaultPrim = \"World\"\nmetersPerUnit = 0.001\nupAxis = \"Z\"\n)\n";
    let text = format!("{head}def Xform \"World\"\n{{\n{}{}}}\n", group("Left", -100.0), group("Right", 100.0));
    std::fs::write(dir.join("rig.usda"), text).unwrap();
    let mut st = state();
    let (out, second) = (dir.join("rig.dwasm"), dir.join("second.dwasm"));
    tool(&mut st, "import_scene", json!({ "path": dir.join("rig.usda"), "out": out }));
    let first = placed(&st);
    let piece = path_of(&st, "Piece");
    let package = soliddraft_assembly::AssemblyPackage::from_bytes(std::fs::read(&out).unwrap()).unwrap();
    let mut truth = (**package.assembly()).clone();
    let mut moved = Override::at(piece.parse().unwrap());
    moved.placement = Some(Placement::new(DQuat::from_rotation_z(0.7), DVec3::new(0.0, 0.0, 100.0)));
    truth.overrides.push(moved);
    truth.save(&second, soliddraft_document::DocumentId::new(), None, &[]).unwrap();
    let mut other = state();
    tool(&mut other, "open", json!({ "path": second }));
    let before = placed(&other);
    assert_ne!(before, first, "{name}: the second assembly has it elsewhere");

    let done = tool(&mut st, "assembly_parts", json!({ "action": "to_solid", "paths": [piece] }));
    assert_eq!(done["notes"], json!([]), "{name}: every record holds, so there is nothing to look at");
    same_places(&first, &placed(&st), 0.1);
    let mut other = state();
    tool(&mut other, "open", json!({ "path": second }));
    tool(&mut other, "assembly_update", json!({}));
    let after = placed(&other);
    assert!(after.values().any(|(kind, _)| *kind == soliddraft_document::DocKind::Part), "{name}: {after:?}");
    same_places(&before, &after, 0.1);

    let files = done["files"].as_array().unwrap().iter().map(|file| Path::new(file.as_str().unwrap()));
    let part = read_part(files.into_iter().find(|file| file.extension().is_some_and(|e| e == "dwprt")).unwrap());
    let weighed = part.kernel().mass_properties(part.live_bodies()[0].1).unwrap();
    let (volume, middle) = bulk(mesh);
    let at = DVec3::new(weighed.centroid.x, weighed.centroid.y, weighed.centroid.z);
    assert!((weighed.volume / volume - 1.0).abs() < 0.01, "{name}: {} for {volume}", weighed.volume);
    assert!(at.distance(middle) < 0.05, "{name}: {at} for {middle}");
    let _ = std::fs::remove_dir_all(dir);
    serde_json::from_value(done["converted"][0].clone()).unwrap()
}

/// A record on the mesh in another file still holds once the mesh is a part, however the part
/// opens: an exact block, an exact drum with a closed cavity, and a bar whose boss is known only
/// within a tolerance, each turned in its file.
#[test]
fn a_second_assembly_keeps_the_place_it_gave_a_converted_part() {
    let (points, triangles, _) = bored_block(turned);
    let block = keeps_its_place_in_two_assemblies("two-blocks", &(points, triangles));
    assert!(block.exact, "{block:?}");

    let mut drum = (Vec::new(), Vec::new());
    prism(&mut drum, [20.0, 0.0, 30.0], 48, false);
    prism(&mut drum, [8.0, 10.0, 20.0], 32, true);
    drum.0.iter_mut().for_each(|p| *p = turned(*p));
    let drum = keeps_its_place_in_two_assemblies("two-drums", &drum);
    assert!(drum.exact && drum.fitted.cylinders == 2, "{drum:?}");

    let dir = scratch("two-bosses-mesh");
    let boss = keeps_its_place_in_two_assemblies("two-bosses", &bar_with_a_boss(&dir).0);
    assert!(!boss.exact && boss.fitted.cylinders == 2, "{boss:?}");
    let _ = std::fs::remove_dir_all(dir);
}

/// A part locked to another, replaced by a mesh turned in its file and then converted, is held
/// again where it is: the part has the mesh's frame, so the lock's relative place still holds.
#[test]
fn a_lock_holds_a_converted_part_where_the_mesh_was() {
    let dir = scratch("lock");
    let mut st = state();
    let shape = json!({ "shape": "rectangle", "center": [0, 0, 0], "width": 10, "height": 10 });
    tool(&mut st, "sketch", json!({ "plane": "top", "shapes": [shape] }));
    tool(&mut st, "extrude", json!({ "sketch": "Sketch1", "depth": 5, "flip": false }));
    let pin = dir.join("pin.dwprt");
    tool(&mut st, "save", json!({ "path": pin }));
    tool(&mut st, "import_scene", json!({ "path": scene(&dir), "out": dir.join("rig.dwasm") }));

    let rig = dir.join("lock.dwasm");
    soliddraft_assembly::AssemblyDocument::new("Lock").save(Some(&rig)).unwrap();
    tool(&mut st, "open", json!({ "path": rig }));
    let insert = |st: &mut AppState, x: f64| {
        let placement = json!({ "translation": [x, 0, 0], "rotation": [0, 0, 0, 1] });
        let inserted = tool(st, "insert_component", json!({ "paths": [pin], "placement": placement }));
        inserted["inserted"].as_str().unwrap().to_owned()
    };
    let (a, b) = (insert(&mut st, 0.0), insert(&mut st, 70.0));
    tool(&mut st, "assembly_mate_lock", json!({ "name": "Held", "a": a, "b": b }));
    let with = dir.join("rig.parts/Block.dwmsh");
    let replaced = tool(&mut st, "assembly_replace", json!({ "path": b, "with": with }));
    assert_eq!(replaced["unresolved_mates"], json!(["Held"]));
    let before = placed(&st);
    let done = tool(&mut st, "assembly_parts", json!({ "action": "to_solid", "paths": [b] }));
    assert_eq!(done["unresolved_mates"], json!([]));
    assert_eq!(done["assembly"]["unresolved_mates"], json!([]), "the lock holds the part again");
    same_places(&before, &placed(&st), 0.01);
    let row = session(&st).doc.table().find(&b.parse().unwrap()).unwrap();
    let turn = session(&st).doc.table().local(row).rotation;
    assert_eq!(turn, DQuat::IDENTITY, "the part has the mesh's frame");
    let _ = std::fs::remove_dir_all(dir);
}

/// Adds a closed prism of `sides` on a circle of `radius` about Z, from `low` to `high`, facing out,
/// or in for a cavity.
fn prism(mesh: &mut Mesh, [radius, low, high]: [f64; 3], sides: usize, cavity: bool) {
    let first = mesh.0.len();
    for z in [low, high] {
        mesh.0.extend((0..sides).map(|i| {
            let turn = TAU * i as f64 / sides as f64;
            DVec3::new(radius * turn.cos(), radius * turn.sin(), z)
        }));
    }
    let at = |top: usize, i: usize| first + top * sides + i % sides;
    let mut faces: Vec<[usize; 3]> = Vec::new();
    for i in 0..sides {
        faces.extend([[at(0, i), at(0, i + 1), at(1, i + 1)], [at(0, i), at(1, i + 1), at(1, i)]]);
    }
    for i in 1..sides - 1 {
        faces.extend([[at(1, 0), at(1, i), at(1, i + 1)], [at(0, 0), at(0, i + 1), at(0, i)]]);
    }
    mesh.1.extend(faces.into_iter().map(|[a, b, c]| if cavity { [a, c, b] } else { [a, b, c] }));
}

/// A solid that features cannot all follow, a drum with a closed cavity and a loose pin beside it,
/// still becomes a part: it is drawn, weighs, measures, saves and opens again.
#[test]
fn a_solid_with_a_cavity_opens_and_weighs() {
    let dir = scratch("cavity");
    let mut mesh = (Vec::new(), Vec::new());
    prism(&mut mesh, [20.0, 0.0, 30.0], 48, false);
    prism(&mut mesh, [8.0, 10.0, 20.0], 32, true);
    prism(&mut mesh, [3.0, 0.0, 12.0], 24, false);
    let pin = mesh.0.len() - 48;
    mesh.0[pin..].iter_mut().for_each(|p| p.x += 40.0);
    let file = dir.join("drum.usda");
    let body = usd_mesh("Drum", &mesh.0, &mesh.1, "");
    let head = "#usda 1.0\n(\ndefaultPrim = \"World\"\nmetersPerUnit = 0.001\nupAxis = \"Z\"\n)\n";
    std::fs::write(&file, format!("{head}def Xform \"World\"\n{{\n{body}}}\n")).unwrap();
    let out = dir.join("drum.dwasm");
    let mut st = state();
    tool(&mut st, "import_scene", json!({ "path": file, "out": out }));
    let before = placed(&st);
    let drum = path_of(&st, "Drum");
    let done = tool(&mut st, "assembly_parts", json!({ "action": "to_solid", "paths": [drum] }));
    eprintln!("{}", done["converted"]);
    let part = &done["converted"][0];
    assert_eq!((&part["solids"], &part["fitted"]["cylinders"]), (&json!(2), &json!(3)), "{part}");
    same_places(&before, &placed(&st), 0.05);
    tool(&mut st, "assembly_save", json!({ "path": out }));
    let mut again = state();
    tool(&mut again, "open", json!({ "path": out }));
    let weighed = tool(&mut again, "assembly_mass_properties", json!({}));
    let volume = weighed["mass_properties"]["volume_mm3"].as_f64().unwrap();
    let expected = PI * (20.0 * 20.0 * 30.0 - 8.0 * 8.0 * 10.0 + 3.0 * 3.0 * 12.0);
    assert!((volume - expected).abs() < 1e-3 * expected, "{volume} for {expected}");
    let _ = std::fs::remove_dir_all(dir);
}

/// A bar with a round boss on its side, turned in its own points, and its volume. The two meet
/// along a curve with no closed form.
fn bar_with_a_boss(dir: &Path) -> (Mesh, f64) {
    let mut st = state();
    let circle = |r: f64, at: [f64; 3]| json!([{ "shape": "circle", "center": at, "diameter": 2.0 * r }]);
    tool(&mut st, "sketch", json!({ "plane": "top", "shapes": circle(15.0, [0.0, 0.0, 0.0]) }));
    tool(&mut st, "extrude", json!({ "sketch": "Sketch1", "depth": 40, "flip": false }));
    tool(&mut st, "sketch", json!({ "plane": "right", "shapes": circle(6.0, [0.0, 0.0, 20.0]) }));
    tool(&mut st, "extrude", json!({ "sketch": "Sketch2", "depth": 25, "flip": false }));
    let (_, body) = st.doc.model().live_bodies()[0];
    let volume = st.doc.model().kernel().mass_properties(body).unwrap().volume.without_mark();
    let stl = dir.join("boss.stl");
    tool(&mut st, "export_stl", json!({ "path": stl, "accuracy_mm": 0.02 }));
    let mut mesh: Mesh = (Vec::new(), Vec::new());
    for record in std::fs::read(&stl).unwrap()[84..].as_chunks::<50>().0 {
        let first = mesh.0.len();
        mesh.0.extend(record[12..48].as_chunks::<12>().0.iter().map(|corner| {
            let at = |k: usize| f64::from(f32::from_le_bytes(corner[4 * k..4 * k + 4].try_into().unwrap()));
            turned(DVec3::new(at(0), at(1), at(2)))
        }));
        mesh.1.push([first, first + 1, first + 2]);
    }
    (mesh, volume)
}

/// A solid that is known only to a tolerance still opens as a part that is drawn, weighs,
/// measures, saves and opens again where the mesh was, and the report says what it cannot do.
#[test]
fn a_solid_that_is_not_exact_opens_within_a_tolerance() {
    let dir = scratch("boss");
    let ((points, triangles), expected) = bar_with_a_boss(&dir);
    let file = dir.join("bar.usda");
    let body = usd_mesh("Bar", &points, &triangles, "");
    let head = "#usda 1.0\n(\ndefaultPrim = \"World\"\nmetersPerUnit = 0.001\nupAxis = \"Z\"\n)\n";
    std::fs::write(&file, format!("{head}def Xform \"World\"\n{{\n{body}}}\n")).unwrap();
    let out = dir.join("bar.dwasm");
    let mut st = state();
    tool(&mut st, "import_scene", json!({ "path": file, "out": out }));
    let before = placed(&st);
    let bar = path_of(&st, "Bar");
    let done = tool(&mut st, "assembly_parts", json!({ "action": "to_solid", "paths": [bar] }));
    let part: soliddraft_assembly::SolidReport = serde_json::from_value(done["converted"][0].clone()).unwrap();
    eprintln!("{part:?}");
    assert!(!part.exact && part.fitted.cylinders == 2, "{part:?}");
    assert_eq!(done["notes"], json!([]));
    assert!(part.lines().iter().any(|line| line.contains("opened within a tolerance")), "{:?}", part.lines());
    same_places(&before, &placed(&st), 0.05);
    let row = session(&st).doc.table().find(&bar.parse().unwrap()).unwrap();
    let turn = session(&st).doc.table().local(row).rotation;
    assert_eq!(turn, DQuat::IDENTITY, "the part has the mesh's frame");
    tool(&mut st, "assembly_save", json!({ "path": out }));
    let mut again = state();
    tool(&mut again, "open", json!({ "path": out }));
    same_places(&before, &placed(&again), 0.05);
    let weighed = tool(&mut again, "assembly_mass_properties", json!({}));
    let volume = weighed["mass_properties"]["volume_mm3"].as_f64().unwrap();
    assert!((volume - expected).abs() < 1e-3 * expected, "{volume} for {expected}");
    let _ = std::fs::remove_dir_all(dir);
}

/// The scene files of other programs: every mesh of sand3d's washer becomes a part in its place.
/// So does the tape of NVIDIA's SimReady box. That box's other meshes are open sheets, and sand3d's
/// bracket passes through itself where its corners are rounded: they stay as they are, and the
/// answer says why.
#[test]
fn meshes_other_programs_wrote_become_parts() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ci/fixtures/scene-import");
    let dir = scratch("others");
    for (file, parts, sheets) in [
        ("sand3d-washer/washer.glb", 7, 0),
        ("sand3d-bracket/bracket.stl", 0, 1),
        ("omniverse-cubebox/cubebox_a02.usd", 1, 3),
    ] {
        let mut st = state();
        let name = Path::new(file).file_stem().unwrap().to_string_lossy().into_owned();
        tool(&mut st, "import_scene", json!({ "path": fixtures.join(file), "out": dir.join(format!("{name}.dwasm")) }));
        let before = placed(&st);
        let roots: Vec<String> =
            session(&st).components().iter().map(|r| session(&st).doc.table().path(*r).to_string()).collect();
        let started = Instant::now();
        let done = attempt(&mut st, "assembly_parts", json!({ "action": "to_solid", "paths": roots }));
        let done = match done {
            Ok(done) => done,
            Err(said) => {
                eprintln!("{file}: {said}");
                assert!(parts == 0 && said.contains("plate: Its surface crosses or touches itself."), "{file}: {said}");
                assert_eq!(placed(&st), before);
                continue;
            }
        };
        let (made, stayed) = (done["converted"].as_array().unwrap(), done["stayed_meshes"].as_array().unwrap());
        eprintln!("{file}: {:?}", started.elapsed());
        for part in made {
            let part: soliddraft_assembly::SolidReport = serde_json::from_value(part.clone()).unwrap();
            eprintln!("  {}: {} (exact: {})", part.name, part.lines().join(" "), part.exact);
            assert!(part.distance_mm <= part.within_mm, "{part:?}");
        }
        for mesh in stayed {
            eprintln!("  stayed: {mesh}");
            assert!(mesh["why"].as_str().unwrap().contains("open edges"), "{mesh}");
        }
        assert_eq!((made.len(), stayed.len()), (parts, sheets), "{file}");
        same_places(&before, &placed(&st), 0.1);
    }
    let _ = std::fs::remove_dir_all(dir);
}

type App<'a> = Harness<'a, SolidDraftApp>;

fn settle(h: &mut App<'_>) {
    let until = Instant::now() + Duration::from_secs(600);
    loop {
        h.run_steps(4);
        if !session(&h.state().state).doc.is_loading() {
            break;
        }
        assert!(Instant::now() < until, "the assembly did not settle");
    }
    h.run_steps(12);
}

fn snapshot(h: &mut App<'_>, name: &str) {
    let dir = std::env::var_os("SOLIDDRAFT_SCENE_SOLIDS_PROOF_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/scene-solids-test"));
    std::fs::create_dir_all(&dir).unwrap();
    h.render().unwrap().save(dir.join(format!("{name}.png"))).unwrap();
}

fn button(h: &mut App<'_>, name: &str) {
    let role = egui::accesskit::Role::Button;
    assert!(h.query_all_by_role_and_label(role, name).next().is_some(), "no button {name}");
    h.get_all_by_role_and_label(role, name).next().unwrap().click();
    h.run_steps(8);
}

/// In the window: the right-click menu of a mesh opens the panel, and a conversion ends in a report
/// of what was fitted.
#[test]
fn the_window_converts_a_mesh_from_its_menu() {
    let instance = egui_wgpu::wgpu::Instance::default();
    let adapters = pollster::block_on(instance.enumerate_adapters(egui_wgpu::wgpu::Backends::all()));
    if adapters.is_empty() {
        assert!(std::env::var_os("SOLIDDRAFT_REQUIRE_GPU").is_none(), "required GPU unavailable");
        eprintln!("no GPU adapter; skipping");
        return;
    }
    let dir = scratch("window");
    soliddraft_app::file::set_config_dir(Some(dir.join("config")));
    let mut h: App<'static> = Harness::builder()
        .with_size(vec2(1600.0, 1000.0))
        .with_pixels_per_point(1.0)
        .with_render_every_step(true)
        .with_step_dt(1.0 / 60.0)
        .wgpu()
        .build_eframe(|cc| SolidDraftApp::new(cc, soliddraft_app::startup::new_document(), Automation::default()));
    h.run_steps(3);
    let out = dir.join("rig.dwasm");
    tool(&mut h.state_mut().state, "import_scene", json!({ "path": scene(&dir), "out": out }));
    h.state_mut().state.push(AppAction::Assembly(AssemblyAction::Show));
    settle(&mut h);
    h.state_mut().state.assembly.session.as_mut().unwrap().viewport.camera.set_view(StandardView::Isometric);
    h.state_mut().state.push(AppAction::Assembly(AssemblyAction::ZoomFit));
    settle(&mut h);
    let group = path_of(&h.state().state, "Block").parse::<soliddraft_assembly::OccurrencePath>().unwrap();
    let group = group.parent().unwrap();
    h.state_mut().state.assembly.session.as_mut().unwrap().expanded.insert(group);
    settle(&mut h);
    let before = placed(&h.state().state);
    let step = session(&h.state().state).doc.undo_depth();

    let ask = |h: &mut App<'_>| {
        let row = egui::accesskit::Role::Button;
        h.get_all_by_role_and_label(row, "Block").next().expect("the mesh's row").click_secondary();
        h.run_steps(8);
        button(h, "Convert to solid…");
        assert!(h.query_all_by_label_contains("Every part of the same shape (3)").next().is_some());
    };
    ask(&mut h);
    snapshot(&mut h, "1-panel");
    h.get_all_by_label_contains("Every part of the same shape (3)").next().unwrap().click();
    h.run_steps(4);
    button(&mut h, "Convert");
    let until = Instant::now() + Duration::from_secs(600);
    while h.query_all_by_label("Converted to solid").next().is_none() {
        assert!(Instant::now() < until, "the conversion did not end");
        h.run_steps(2);
        std::thread::sleep(Duration::from_millis(5));
    }
    settle(&mut h);
    snapshot(&mut h, "2-report");
    assert!(h.query_all_by_label("Fitted 6 flat faces, 1 cylinder. The part has 7 faces.").next().is_some());
    assert!(h.query_all_by_label_contains("It lies at most 0.06").next().is_some());
    assert_eq!(session(&h.state().state).doc.undo_depth(), step + 1);
    button(&mut h, "Close");
    settle(&mut h);
    same_places(&before, &placed(&h.state().state), 0.01);
    snapshot(&mut h, "3-parts");
    let _ = std::fs::remove_dir_all(dir);
}

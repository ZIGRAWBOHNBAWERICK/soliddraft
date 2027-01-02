//! Whole journeys through the files others read and the numbers read off a part: part and
//! assembly files, robot files, imports in each unit, mass and Measure, against sums done by hand.

use std::collections::BTreeSet;
use std::f64::consts::{PI, TAU};
use std::io::Read;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use egui_kittest::Harness;
use glam::{DMat3, DQuat, DVec2, DVec3};
use serde_json::{Value, json};
use soliddraft_app::app_tools::AppTools;
use soliddraft_app::document::{Command, Selection};
use soliddraft_app::measure::{self, Pick};
use soliddraft_app::state::{AppState, DisplayUnit};
use soliddraft_app::viewport::ViewportEvents;
use soliddraft_assembly::{AssemblyDocument, OccurrencePath};
use soliddraft_assistant::{Caller, tools::call_checked};
use soliddraft_drawing::ViewKind;
use soliddraft_materials::{Appearance, Srgb};
use soliddraft_model::AppearanceTarget;
use soliddraft_model::configs::Edit;

struct Shop {
    state: AppState,
    dir: PathBuf,
}

impl Drop for Shop {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn rectangle(center: [f64; 2], width: f64, height: f64) -> Value {
    json!({ "shape": "rectangle", "center": [center[0], center[1], 0], "width": width, "height": height })
}

fn circle(center: [f64; 2], diameter: f64) -> Value {
    json!({ "shape": "circle", "center": [center[0], center[1], 0], "diameter": diameter })
}

/// The block most tests use: x 7 to 17, y -10 to -4, z 0 to 4, so its middle is (12, -7, 2).
fn block() -> Value {
    rectangle([12.0, -7.0], 10.0, 6.0)
}
const BLOCK_MIDDLE: DVec3 = DVec3::new(12.0, -7.0, 2.0);

impl Shop {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("soliddraft-journeys-files-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self { state: AppState::new(soliddraft_app::startup::new_document()), dir }
    }

    fn attempt(&mut self, name: &str, input: Value) -> Result<Value, String> {
        let caller = Caller::Mcp { client: "journeys files".into() };
        let out = call_checked(&mut AppTools { state: &mut self.state }, name, input, &caller);
        if out.is_error { Err(out.content) } else { Ok(serde_json::from_str(&out.content).unwrap()) }
    }

    fn call(&mut self, name: &str, input: Value) -> Value {
        let shown = input.to_string();
        self.attempt(name, input).unwrap_or_else(|why| panic!("{name} {shown}: {why}"))
    }

    fn path(&self, name: &str) -> String {
        self.dir.join(name).to_string_lossy().into_owned()
    }

    fn text(&self, name: &str) -> String {
        std::fs::read_to_string(self.path(name)).unwrap()
    }

    /// A new open part: the shapes on the top plane, extruded up by `depth`.
    fn part(&mut self, shapes: &[Value], depth: f64) {
        self.call("assembly_show_part", json!({}));
        self.call("new_part", json!({}));
        self.call("sketch", json!({ "plane": "top", "shapes": shapes }));
        self.call("extrude", json!({ "sketch": "Sketch1", "depth": depth, "flip": false }));
    }

    fn density(&mut self, kg_m3: f64) {
        self.call("set_material", json!({ "material": "Test stock", "density_kg_m3": kg_m3 }));
    }

    fn save(&mut self, name: &str) -> String {
        let path = self.path(name);
        self.call("save", json!({ "path": path }));
        path
    }

    fn doc(&mut self) -> &mut AssemblyDocument {
        &mut self.state.assembly.session.as_mut().unwrap().doc
    }

    /// Makes an assembly of the open part and gives that component's path.
    fn assemble(&mut self) -> String {
        self.call("make_assembly", json!({}));
        self.doc().placed_occurrences()[0].path.to_string()
    }

    fn insert(&mut self, file: &str, at: [f64; 3], turn: DQuat) -> String {
        let placement = json!({ "translation": at, "rotation": turn.to_array() });
        let placed = self.call("insert_component", json!({ "paths": [file], "placement": placement }));
        placed["inserted"].as_str().unwrap().to_owned()
    }

    /// Every placed part whose file is named so, with its path and where it stands.
    fn placed(&mut self, part: &str) -> Vec<(OccurrencePath, DQuat, DVec3)> {
        let doc = self.doc();
        let rows = doc.placed_occurrences();
        rows.into_iter()
            .filter(|o| o.definition_label.contains(part))
            .map(|o| {
                let world = doc.table().world(o.row);
                (o.path, world.rotation, world.translation)
            })
            .collect()
    }
}

fn path(text: &str) -> OccurrencePath {
    text.parse().unwrap()
}

/// 10 degrees about x, then 20 about y, then 30 about z, all fixed axes.
fn skew() -> DQuat {
    let [x, y, z] = [10.0_f64, 20.0, 30.0].map(f64::to_radians);
    DQuat::from_rotation_z(z) * DQuat::from_rotation_y(y) * DQuat::from_rotation_x(x)
}

fn close(found: f64, wanted: f64, tolerance: f64, what: &str) {
    assert!((found - wanted).abs() <= tolerance, "{what}: {found}, not {wanted}");
}

fn near(found: DVec3, wanted: DVec3, tolerance: f64, what: &str) {
    assert!(found.distance(wanted) <= tolerance, "{what}: {found}, not {wanted}");
}

fn point(v: &Value) -> DVec3 {
    DVec3::from_array(std::array::from_fn(|i| v[i].as_f64().unwrap_or_else(|| panic!("no point: {v}"))))
}

/// Every number in the text, whatever stands between them.
fn numbers(text: &str) -> Vec<f64> {
    text.split(|c: char| c.is_whitespace() || "(),".contains(c)).filter_map(|n| n.parse().ok()).collect()
}

fn vec3(text: &str) -> DVec3 {
    DVec3::from_slice(&numbers(text))
}

/// The value of an XML attribute, the first of that name in the text.
fn attr<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    between(text, &format!(" {name}=\""), "\"")
}

fn between<'a>(text: &'a str, open: &str, shut: &str) -> Option<&'a str> {
    let rest = &text[text.find(open)? + open.len()..];
    Some(&rest[..rest.find(shut)?])
}

/// The pieces of text from each `open` to the `shut` after it.
fn pieces<'a>(text: &'a str, open: &str, shut: &str) -> Vec<&'a str> {
    text.split(open).skip(1).map(|t| t.split(shut).next().unwrap()).collect()
}

type Triangles = Vec<[DVec3; 3]>;

/// Binary STL: 80 bytes, a count, then 50 bytes a triangle, its normal first.
fn stl(bytes: &[u8]) -> Triangles {
    let number = |at: usize| f64::from(f32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()));
    let vector = |at: usize| DVec3::new(number(at), number(at + 4), number(at + 8));
    let count = u32::from_le_bytes(bytes[80..84].try_into().unwrap()) as usize;
    assert_eq!(bytes.len(), 84 + 50 * count, "the count is the number of triangles");
    (0..count)
        .map(|i| {
            let at = 84 + 50 * i;
            let [a, b, c] = [12, 24, 36].map(|step| vector(at + step));
            near(vector(at), (b - a).cross(c - a).normalize(), 1e-4, "the normal goes round the corners");
            [a, b, c]
        })
        .collect()
}

/// OBJ counts its corners from one.
fn obj(text: &str) -> Triangles {
    let lines = |key: &'static str| text.lines().filter_map(move |l| l.strip_prefix(key));
    let corners: Vec<DVec3> = lines("v ").map(vec3).collect();
    lines("f ")
        .map(|face| {
            let of: Vec<usize> =
                face.split_whitespace().map(|c| c.split('/').next().unwrap().parse().unwrap()).collect();
            assert_eq!(of.len(), 3, "{face}");
            [corners[of[0] - 1], corners[of[1] - 1], corners[of[2] - 1]]
        })
        .collect()
}

fn three_mf(bytes: Vec<u8>) -> Triangles {
    let mut package = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut model = String::new();
    package.by_name("3D/3dmodel.model").unwrap().read_to_string(&mut model).unwrap();
    assert_eq!(attr(&model, "unit"), Some("millimeter"));
    let number = |t: &str, name: &str| attr(t, name).unwrap().parse::<f64>().unwrap();
    let corners: Vec<DVec3> = pieces(&model, "<vertex", "/>")
        .iter()
        .map(|v| DVec3::new(number(v, "x"), number(v, "y"), number(v, "z")))
        .collect();
    pieces(&model, "<triangle ", "/>")
        .iter()
        .map(|t| ["v1", "v2", "v3"].map(|v| corners[number(&format!(" {t}"), v) as usize]))
        .collect()
}

/// The volume and middle a closed mesh has. The volume is negative when its faces look inwards.
fn weigh(mesh: &[[DVec3; 3]]) -> (f64, DVec3) {
    let (mut volume, mut moment) = (0.0, DVec3::ZERO);
    for [a, b, c] in mesh {
        let v = a.dot(b.cross(*c)) / 6.0;
        volume += v;
        moment += v * (*a + *b + *c) / 4.0;
    }
    (volume, moment / volume)
}

fn bounds(mesh: &[[DVec3; 3]]) -> [DVec3; 2] {
    let all = || mesh.iter().flatten().copied();
    [all().reduce(DVec3::min).unwrap(), all().reduce(DVec3::max).unwrap()]
}

/// The block with a 2 x 2 window right through it at (14, -6), away from its middle:
/// 10*6*4 - 2*2*4 = 224 mm3, and its middle moves away from the window.
fn windowed() -> [Value; 2] {
    [block(), rectangle([14.0, -6.0], 2.0, 2.0)]
}
const WINDOWED: f64 = 224.0;
fn windowed_middle() -> DVec3 {
    DVec3::new((240.0 * 12.0 - 16.0 * 14.0) / 224.0, (240.0 * -7.0 - 16.0 * -6.0) / 224.0, 2.0)
}

#[test]
fn every_mesh_file_has_the_part_in_place_in_millimetres_with_its_faces_outwards() {
    let mut s = Shop::new("meshes");
    s.part(&windowed(), 4.0);
    for extension in ["stl", "obj", "3mf"] {
        let tool = format!("export_{extension}");
        // Without an accuracy, and with one of the caller's own: a flat part is the same.
        for (name, accuracy) in [("plain", None), ("coarse", Some(0.5))] {
            let file = format!("{name}.{extension}");
            let mut input = json!({ "path": s.path(&file) });
            if let Some(mm) = accuracy {
                input["accuracy_mm"] = json!(mm);
            }
            s.call(&tool, input);
            let bytes = std::fs::read(s.path(&file)).unwrap();
            let mesh = match extension {
                "stl" => stl(&bytes),
                "obj" => obj(std::str::from_utf8(&bytes).unwrap()),
                _ => three_mf(bytes),
            };
            let [low, high] = bounds(&mesh);
            near(low, DVec3::new(7.0, -10.0, 0.0), 1e-4, &file);
            near(high, DVec3::new(17.0, -4.0, 4.0), 1e-4, &file);
            let (volume, middle) = weigh(&mesh);
            close(volume, WINDOWED, 1e-2, &file);
            near(middle, windowed_middle(), 1e-3, &file);
        }
    }
    // A name of another kind is refused, and nothing is written.
    for tool in ["export_stl", "export_obj", "export_3mf", "export_step", "export_iges"] {
        let wrong = s.path(&format!("{tool}.txt"));
        assert!(s.attempt(tool, json!({ "path": wrong })).is_err(), "{tool} took a .txt name");
        assert!(!std::path::Path::new(&wrong).exists());
    }
}

#[test]
fn several_bodies_go_to_step_each_in_place_and_all_into_one_mesh_file() {
    let mut s = Shop::new("bodies");
    s.part(&[block()], 4.0);
    // A second body that runs into the block: x 15 to 21, y -7 to -5, z 0 to 8, so 96 mm3.
    s.call("sketch", json!({ "plane": "top", "shapes": [rectangle([18.0, -6.0], 6.0, 2.0)] }));
    s.call("extrude", json!({ "sketch": "Sketch2", "depth": 8, "flip": false, "merge": false }));
    let second_middle = DVec3::new(18.0, -6.0, 4.0);
    let meshes = ["stl", "obj", "3mf"];
    // A mesh file holds both, each closed by itself, so what they share counts twice.
    for extension in meshes {
        let name = format!("two.{extension}");
        s.call(&format!("export_{extension}"), json!({ "path": s.path(&name) }));
        let bytes = std::fs::read(s.path(&name)).unwrap();
        let mesh = match extension {
            "stl" => stl(&bytes),
            "obj" => obj(std::str::from_utf8(&bytes).unwrap()),
            _ => three_mf(bytes),
        };
        close(weigh(&mesh).0, 240.0 + 96.0, 1e-2, &name);
    }

    // STEP takes both, each a part of its own where it was.
    let step = s.path("two.step");
    s.call("export_step", json!({ "path": step }));
    let mut reader = Shop::new("bodies-back");
    let out = reader.path("two.dwasm");
    let read = reader.call("import_step_assembly", json!({ "path": step, "out": out }));
    assert_eq!((&read["parts"], &read["problems"]), (&json!(2), &json!([])), "{read}");
    let mut wanted = vec![(240.0, BLOCK_MIDDLE), (96.0, second_middle)];
    for entry in std::fs::read_dir(reader.path("two.parts")).unwrap() {
        let file = entry.unwrap().path();
        let stem = file.file_stem().unwrap().to_string_lossy().into_owned();
        // Placements are read before the part takes the assembly's place in the window.
        let mut place = Shop::new("bodies-place");
        place.call("open", json!({ "path": out }));
        let stands = place.placed(&stem);
        assert_eq!(stands.len(), 1, "{stem}: {stands:?}");
        let mut part = Shop::new("bodies-part");
        part.call("open", json!({ "path": file }));
        let name = part.state.doc.features[0].name.clone();
        let mass = part.call("mass_properties", json!({ "name": name }));
        let volume = mass["volume_mm3"].as_f64().unwrap();
        let middle = stands[0].1 * point(&mass["centre_of_mass"]) + stands[0].2;
        let found = wanted
            .iter()
            .position(|(v, at)| (v - volume).abs() < 1e-2 && at.distance(middle) < 1e-2)
            .unwrap_or_else(|| panic!("{stem}: {volume} mm3 about {middle} is neither body, or came twice"));
        wanted.swap_remove(found);
    }
    assert!(wanted.is_empty(), "left out: {wanted:?}");

    // Joined, they share x 15 to 17, y -7 to -5, z 0 to 4, which counts once: 16 mm3 about (16, -6, 2).
    s.call("combine", json!({ "body": "Boss-Extrude1", "with": "Boss-Extrude2", "operation": "join" }));
    for extension in meshes {
        let name = format!("one.{extension}");
        s.call(&format!("export_{extension}"), json!({ "path": s.path(&name) }));
        let bytes = std::fs::read(s.path(&name)).unwrap();
        let mesh = match extension {
            "stl" => stl(&bytes),
            "obj" => obj(std::str::from_utf8(&bytes).unwrap()),
            _ => three_mf(bytes),
        };
        let (volume, middle) = weigh(&mesh);
        close(volume, 240.0 + 96.0 - 16.0, 1e-2, &name);
        let moment = 240.0 * BLOCK_MIDDLE + 96.0 * second_middle - 16.0 * DVec3::new(16.0, -6.0, 2.0);
        near(middle, moment / 320.0, 1e-3, &name);
        let [low, high] = bounds(&mesh);
        near(low, DVec3::new(7.0, -10.0, 0.0), 1e-4, &name);
        near(high, DVec3::new(21.0, -4.0, 8.0), 1e-4, &name);
    }
}

/// Imports the file as the one feature of a new part, and gives its volume and middle.
fn read_back(s: &mut Shop, tool: &str, format: &str, file: &str) -> (f64, DVec3) {
    s.call("new_part", json!({}));
    let source = s.path(file);
    let preview = s.call("preview_import", json!({ "path": source, "format": format }));
    s.call(tool, json!({ "path": source, "preview_token": preview["token"] }));
    let mass = s.call("mass_properties", json!({ "name": "Import1" }));
    (mass["volume_mm3"].as_f64().unwrap_or_else(|| panic!("{file}: {mass}")), point(&mass["centre_of_mass"]))
}

#[test]
fn a_part_comes_back_from_step_iges_and_mesh_files_the_same_size_in_every_unit() {
    let mut s = Shop::new("round");
    s.part(&windowed(), 4.0);
    for name in ["part.step", "part.stp", "part.iges", "part.igs", "part.stl", "part.obj"] {
        let tool = match name.rsplit('.').next().unwrap() {
            "step" | "stp" => "export_step",
            "iges" | "igs" => "export_iges",
            "stl" => "export_stl",
            _ => "export_obj",
        };
        s.call(tool, json!({ "path": s.path(name) }));
    }
    for (file, tool, format) in [
        ("part.step", "import_step", "step"),
        ("part.stp", "import_step", "step"),
        ("part.iges", "import_iges", "iges"),
        ("part.igs", "import_iges", "iges"),
        ("part.stl", "import_mesh", "mesh"),
        ("part.obj", "import_mesh", "mesh"),
    ] {
        let (volume, middle) = read_back(&mut s, tool, format, file);
        close(volume, WINDOWED, 1e-2, file);
        near(middle, windowed_middle(), 1e-2, file);
    }

    // The same numbers in a file that says another length unit are that many times larger.
    let millimetres = s.text("part.step");
    let unit = "SI_UNIT(.MILLI.,.METRE.)";
    assert!(millimetres.contains(unit), "the file says it is in millimetres");
    for (says, scale) in [("SI_UNIT(.CENTI.,.METRE.)", 10.0), ("SI_UNIT($,.METRE.)", 1000.0)] {
        std::fs::write(s.path("scaled.step"), millimetres.replace(unit, says)).unwrap();
        let (volume, middle) = read_back(&mut s, "import_step", "step", "scaled.step");
        let wanted = WINDOWED * scale * scale * scale;
        close(volume, wanted, wanted * 1e-5, says);
        near(middle, windowed_middle() * scale, 1e-3 * scale, says);
    }
}

#[test]
fn a_scene_file_opens_in_the_unit_and_the_way_up_it_is_told() {
    let mut s = Shop::new("units");
    // One solid with four corners: x 1 to 4, y 0 to 2, z 0 to 5.
    let corners = [[1, 0, 0], [4, 0, 0], [1, 2, 0], [1, 0, 5]];
    let faces = [[0, 2, 1], [0, 1, 3], [1, 2, 3], [2, 0, 3]];
    let mut as_stl = String::from("solid wedge\n");
    let mut as_obj = String::from("o wedge\n");
    for [x, y, z] in corners {
        as_obj += &format!("v {x} {y} {z}\n");
    }
    for face in faces {
        as_stl += "facet normal 0 0 0\nouter loop\n";
        for [x, y, z] in face.map(|i: usize| corners[i]) {
            as_stl += &format!("vertex {x} {y} {z}\n");
        }
        as_stl += "endloop\nendfacet\n";
        as_obj += &format!("f {} {} {}\n", face[0] + 1, face[1] + 1, face[2] + 1);
    }
    as_stl += "endsolid wedge\n";
    std::fs::write(s.path("wedge.stl"), as_stl).unwrap();
    std::fs::write(s.path("wedge.obj"), as_obj).unwrap();

    for (unit, mm) in [("m", 1000.0), ("cm", 10.0), ("mm", 1.0), ("in", 25.4)] {
        for (file, up) in [("wedge.stl", "z"), ("wedge.stl", "y"), ("wedge.obj", "z"), ("wedge.obj", "y")] {
            // With y up, the file's y is height and its z comes towards the reader, which is -y.
            let (low, high) = match up {
                "z" => (DVec3::new(1.0, 0.0, 0.0), DVec3::new(4.0, 2.0, 5.0)),
                _ => (DVec3::new(1.0, -5.0, 0.0), DVec3::new(4.0, 0.0, 2.0)),
            };
            let what = format!("{file} in {unit} with {up} up");
            let out = s.path(&format!("{}-{unit}-{up}.dwasm", &file[6..]));
            let input = json!({ "path": s.path(file), "out": out, "units": unit, "up": up });
            let bounds = s.call("import_scene", input)["import"]["bounds"].clone();
            near(point(&bounds["min"]), low * mm, 1e-3 * mm, &what);
            near(point(&bounds["max"]), high * mm, 1e-3 * mm, &what);
        }
    }
}

const PIN_COLOUR: [u8; 3] = [0, 51, 255];
const BLOCK_COLOUR: [u8; 3] = [255, 0, 51];

fn paint([r, g, b]: [u8; 3]) -> Appearance {
    Appearance::new(format!("paint-{r}-{g}-{b}"), "Paint", Srgb::new(r, g, b))
}

/// A tray of a pin at the origin and a pair, the pair being a block with a pin beside it. The
/// pin is 4 across and 9 high, its middle at (3, -5, 4.5). Gives the block's file and the pair's
/// path in the tray.
fn tray(s: &mut Shop) -> (String, String) {
    s.part(&[circle([3.0, -5.0], 4.0)], 9.0);
    s.state.doc.set_appearance(AppearanceTarget::Part, Some(paint(PIN_COLOUR))).unwrap();
    let pin = s.save("pin.dwprt");
    s.part(&[block()], 4.0);
    s.state.doc.set_appearance(AppearanceTarget::Part, Some(paint(BLOCK_COLOUR))).unwrap();
    let block = s.save("block.dwprt");
    s.assemble();
    s.insert(&pin, [20.0, 0.0, 3.0], DQuat::from_rotation_z(PI / 2.0));
    let pair = s.path("pair.dwasm");
    s.call("assembly_save", json!({ "path": pair }));
    s.call("assembly_show_part", json!({}));
    s.call("open", json!({ "path": pin }));
    s.assemble();
    let placed = s.insert(&pair, [100.0, 50.0, 25.0], DQuat::from_rotation_x(PI / 2.0));
    s.call("assembly_save", json!({ "path": s.path("tray.dwasm") }));
    (block, placed)
}

#[test]
fn a_nested_assembly_comes_back_from_step_with_each_part_named_and_in_place() {
    let mut s = Shop::new("nested");
    let (block, _) = tray(&mut s);
    let hidden = s.insert(&block, [-30.0, 8.0, -6.0], DQuat::IDENTITY);
    let suppressed = s.insert(&block, [-60.0, 0.0, 0.0], DQuat::IDENTITY);
    s.doc().set_hidden(&[path(&hidden)], true).unwrap();
    s.doc().set_suppressed(&[path(&suppressed)], true).unwrap();
    let step = s.path("tray.step");
    let written = s.call("assembly_export_step", json!({ "path": step }));
    assert_eq!(written["problems"], json!([]), "{written}");
    s.call("assembly_save", json!({ "path": s.path("tray.dwasm") }));

    let out = s.path("back.dwasm");
    let read = s.call("import_step_assembly", json!({ "path": step, "out": out }));
    assert_eq!(read["problems"], json!([]), "{read}");
    let quarter = DQuat::from_rotation_x(PI / 2.0);
    // The pair's pin stands at (20, 0, 3) in the pair, which a quarter turn about x takes to
    // (20, -3, 0), and the pair stands at (100, 50, 25). Hidden parts go out, suppressed do not.
    let wanted = [
        ("block", vec![(quarter, DVec3::new(100.0, 50.0, 25.0)), (DQuat::IDENTITY, DVec3::new(-30.0, 8.0, -6.0))]),
        (
            "pin",
            vec![
                (DQuat::IDENTITY, DVec3::ZERO),
                (quarter * DQuat::from_rotation_z(PI / 2.0), DVec3::new(120.0, 47.0, 25.0)),
            ],
        ),
    ];
    let check = |s: &mut Shop, when: &str| {
        for (part, places) in &wanted {
            let found = s.placed(part);
            assert_eq!(found.len(), places.len(), "{when}, {part}: {found:?}");
            for (turn, at) in places {
                // Two points off every axis fix where a part is and how it is turned.
                let stands = found.iter().any(|(_, r, t)| {
                    [BLOCK_MIDDLE, DVec3::new(3.0, -5.0, 4.5)]
                        .iter()
                        .all(|p| (*r * *p + *t).distance(*turn * *p + *at) < 1e-4)
                });
                assert!(stands, "{when}, {part} at {at}: {found:?}");
            }
        }
    };
    check(&mut s, "as read");
    s.call("assembly_save", json!({ "path": out }));
    let mut again = Shop::new("nested-again");
    again.call("open", json!({ "path": out }));
    check(&mut again, "opened again");

    // A file already there is replaced only when asked.
    assert!(again.attempt("import_step_assembly", json!({ "path": step, "out": out })).is_err());
    let mut last = Shop::new("nested-last");
    last.call("import_step_assembly", json!({ "path": step, "out": out, "replace": true }));
    check(&mut last, "replaced");
}

/// The colours a STEP file states, in steps of 1/255.
fn colours(step: &str) -> BTreeSet<[u8; 3]> {
    let flat: String = step.split_whitespace().collect();
    pieces(&flat, "COLOUR_RGB('',", ")")
        .iter()
        .map(|c| <[f64; 3]>::try_from(numbers(c)).unwrap().map(|v| (v * 255.0).round() as u8))
        .collect()
}

#[test]
fn a_step_file_has_the_colour_set_on_the_part_the_component_or_the_whole_sub_assembly() {
    let mut s = Shop::new("colours");
    let (_, pair) = tray(&mut s);
    let inside = |part: &str, s: &mut Shop| {
        s.placed(part).into_iter().map(|(p, ..)| p).find(|p| p.to_string().contains('/')).unwrap()
    };
    let (nested_block, nested_pin) = (inside("block", &mut s), inside("pin", &mut s));
    let top_pin = s.placed("pin").into_iter().map(|(p, ..)| p).find(|p| !p.to_string().contains('/')).unwrap();
    let [green, yellow, cyan] = [[0, 255, 0], [255, 204, 0], [0, 204, 204]];
    // Which components are given which colour, then what the file shows. Copies of a part in
    // different colours keep the part's own, so the pin of a coloured pair stays as it is.
    let cases = [
        ("parts' own", vec![], BLOCK_COLOUR, PIN_COLOUR),
        ("the whole pair", vec![(path(&pair), green)], green, PIN_COLOUR),
        ("one part inside the pair", vec![(nested_block, yellow)], yellow, PIN_COLOUR),
        ("every pin", vec![(top_pin, cyan), (nested_pin, cyan)], BLOCK_COLOUR, cyan),
        ("parts' own again", vec![], BLOCK_COLOUR, PIN_COLOUR),
    ];
    for (what, given, block, pin) in cases {
        for (at, colour) in &given {
            s.doc().set_colour(std::slice::from_ref(at), Some(paint(*colour))).unwrap();
        }
        s.call("assembly_export_step", json!({ "path": s.path("coloured.step") }));
        assert_eq!(colours(&s.text("coloured.step")), BTreeSet::from([block, pin]), "{what}");
        for (at, _) in &given {
            s.doc().set_colour(std::slice::from_ref(at), None).unwrap();
        }
    }
}

/// A block's inertia about its middle, turned: m/12 (b2 + c2) about the side a, and so on.
fn block_inertia(kg: f64, [a, b, c]: [f64; 3], turn: DQuat) -> DMat3 {
    let about = DVec3::new(b * b + c * c, a * a + c * c, a * a + b * b) * kg / 12.0;
    let r = DMat3::from_quat(turn);
    r * DMat3::from_diagonal(about) * r.transpose()
}

/// Moves a tensor about a part's own middle to a point `d` away: m (d.d I - d dT).
fn shifted(own: DMat3, kg: f64, d: DVec3) -> DMat3 {
    own + (DMat3::IDENTITY * d.length_squared() - DMat3::from_cols(d * d.x, d * d.y, d * d.z)) * kg
}

fn same_tensor(found: DMat3, wanted: DMat3, what: &str) {
    let largest = wanted.to_cols_array().into_iter().fold(0.0, |m: f64, v| m.max(v.abs()));
    for (f, w) in found.to_cols_array().into_iter().zip(wanted.to_cols_array()) {
        close(f, w, largest * 1e-4, &format!("{what}, inertia {found} for {wanted}"));
    }
}

#[test]
fn an_assembly_weighs_its_parts_where_they_stand_and_names_one_without_a_material() {
    let mut s = Shop::new("mass");
    s.part(&[block()], 4.0);
    let bare = s.save("bare.dwprt");
    s.part(&[block()], 4.0);
    s.density(8500.0);
    let brass = s.save("brass.dwprt");
    s.assemble();
    let at = DVec3::new(40.0, -15.0, 20.0);
    s.insert(&brass, at.to_array(), skew());
    let off = s.insert(&brass, [0.0, 90.0, 0.0], DQuat::IDENTITY);
    s.doc().set_suppressed(&[path(&off)], true).unwrap();
    let unknown = s.insert(&bare, [0.0, 0.0, 50.0], DQuat::IDENTITY);

    let report = s.call("assembly_mass_properties", json!({}))["mass_properties"].clone();
    assert_eq!(report["mass"], Value::Null, "no total while a part has no material: {report}");
    assert_eq!(report["unknown_mass"].as_array().unwrap().len(), 1, "{report}");
    assert!(report["unknown_mass"].to_string().contains("bare"), "{report}");
    close(report["volume_mm3"].as_f64().unwrap(), 3.0 * 240.0, 1e-6, "volume of the three that count");

    s.doc().set_suppressed(&[path(&unknown)], true).unwrap();
    let report = s.call("assembly_mass_properties", json!({}))["mass_properties"].clone();
    assert_eq!(report["unknown_mass"], json!([]), "{report}");
    let mass = &report["mass"];
    // 240 mm3 at 8500 kg/m3 is 240e-9 * 8500 = 0.00204 kg a block.
    let kg = 240e-9 * 8500.0;
    close(mass["mass_kg"].as_f64().unwrap(), 2.0 * kg, 1e-9, "mass");
    let second = skew() * BLOCK_MIDDLE + at;
    let middle = (BLOCK_MIDDLE + second) / 2.0;
    near(point(&mass["centre_mm"]), middle, 1e-6, "centre of mass");
    let size = [10.0, 6.0, 4.0];
    let wanted = shifted(block_inertia(kg, size, DQuat::IDENTITY), kg, BLOCK_MIDDLE - middle)
        + shifted(block_inertia(kg, size, skew()), kg, second - middle);
    let rows = &mass["inertia_kg_mm2"];
    same_tensor(DMat3::from_cols(point(&rows[0]), point(&rows[1]), point(&rows[2])), wanted, "assembly");
}

type Pose = (DQuat, DVec3);

fn then(a: Pose, b: Pose) -> Pose {
    (a.0 * b.0, a.1 + a.0 * b.1)
}

/// Roll, pitch and yaw as URDF and SDFormat define them: about fixed x, then y, then z.
fn fixed_turns(rpy: DVec3) -> DQuat {
    DQuat::from_rotation_z(rpy.z) * DQuat::from_rotation_y(rpy.y) * DQuat::from_rotation_x(rpy.x)
}

fn tensor([xx, yy, zz, xy, xz, yz]: [f64; 6]) -> DMat3 {
    DMat3::from_cols(DVec3::new(xx, xy, xz), DVec3::new(xy, yy, yz), DVec3::new(xz, yz, zz))
}

struct Weight {
    kg: f64,
    middle: DVec3,
    inertia: DMat3,
}

struct Moves {
    turns: bool,
    at: DVec3,
    axis: DVec3,
    limits: [f64; 2],
}

/// What a robot file says, in metres, radians and the assembly's own axes.
#[derive(Default)]
struct Robot {
    weights: Vec<Weight>,
    joints: Vec<Moves>,
}

impl Robot {
    fn weigh(&mut self, link: Pose, kg: f64, middle: DVec3, inertia: DMat3) {
        let r = DMat3::from_quat(link.0);
        let inertia = r * inertia * r.transpose();
        self.weights.push(Weight { kg, middle: link.1 + link.0 * middle, inertia });
    }
}

fn urdf_origin(text: &str) -> Pose {
    (fixed_turns(vec3(attr(text, "rpy").unwrap())), vec3(attr(text, "xyz").unwrap()))
}

/// Where a link stands: each joint's origin is in its parent's frame.
fn urdf_stands(joints: &[&str], link: &str) -> Pose {
    let Some(joint) = joints.iter().find(|j| between(j, "<child link=\"", "\"") == Some(link)) else {
        return (DQuat::IDENTITY, DVec3::ZERO);
    };
    let parent = between(joint, "<parent link=\"", "\"").unwrap();
    then(urdf_stands(joints, parent), urdf_origin(between(joint, "<origin", "/>").unwrap()))
}

fn read_urdf(text: &str) -> Robot {
    let mut robot = Robot::default();
    let joints = pieces(text, "<joint", "</joint>");
    for link in pieces(text, "<link", "</link>") {
        let Some(own) = between(link, "<inertial>", "</inertial>") else { continue };
        let of = |name: &str| attr(own, name).unwrap().parse::<f64>().unwrap();
        let inertia = tensor(["ixx", "iyy", "izz", "ixy", "ixz", "iyz"].map(of));
        let stands = urdf_stands(&joints, attr(link, "name").unwrap());
        robot.weigh(stands, of("value"), urdf_origin(own).1, inertia);
    }
    for joint in &joints {
        let turns = match attr(joint, "type").unwrap() {
            "revolute" => true,
            "prismatic" => false,
            other => {
                assert_eq!(other, "fixed");
                continue;
            }
        };
        let (turn, at) = urdf_stands(&joints, between(joint, "<child link=\"", "\"").unwrap());
        let axis = turn * vec3(attr(between(joint, "<axis", "/>").unwrap(), "xyz").unwrap());
        let limits = ["lower", "upper"].map(|l| attr(joint, l).unwrap().parse().unwrap());
        robot.joints.push(Moves { turns, at, axis, limits });
    }
    robot
}

fn sdf_pose(text: &str) -> Pose {
    let n = numbers(text);
    (fixed_turns(DVec3::from_slice(&n[3..])), DVec3::from_slice(&n))
}

fn sdf_tag(text: &str, name: &str) -> String {
    between(text, &format!("<{name}>"), "</").unwrap_or_else(|| panic!("no {name}: {text}")).trim().to_owned()
}

fn read_sdf(text: &str) -> Robot {
    let mut robot = Robot::default();
    let (pose, tag) = (sdf_pose, sdf_tag);
    for link in pieces(text, "<link", "</link>") {
        let Some(own) = between(link, "<inertial>", "</inertial>") else { continue };
        let of = |name: &str| tag(own, name).parse::<f64>().unwrap();
        let inertia = tensor(["ixx", "iyy", "izz", "ixy", "ixz", "iyz"].map(of));
        robot.weigh(pose(&tag(link, "pose")), of("mass"), pose(&tag(own, "pose")).1, inertia);
    }
    for joint in pieces(text, "<joint", "</joint>") {
        let turns = match attr(joint, "type").unwrap() {
            "revolute" => true,
            "prismatic" => false,
            _ => continue,
        };
        let at = pose(between(joint, "<pose relative_to=\"__model__\">", "</pose>").unwrap()).1;
        let axis = vec3(between(joint, "<xyz expressed_in=\"__model__\">", "</xyz>").unwrap());
        let limits = ["lower", "upper"].map(|l| tag(joint, l).parse().unwrap());
        robot.joints.push(Moves { turns, at, axis, limits });
    }
    robot
}

/// MJCF nests each body in the one it hangs from.
fn read_mjcf(text: &str) -> Robot {
    assert!(text.contains("angle=\"radian\""));
    let mut robot = Robot::default();
    let mut stands: Vec<Pose> = vec![(DQuat::IDENTITY, DVec3::ZERO)];
    let world = between(text, "<worldbody>", "</worldbody>").unwrap();
    for line in world.lines().map(str::trim) {
        let here = *stands.last().unwrap();
        if line.starts_with("<body") {
            let [w, x, y, z] = <[f64; 4]>::try_from(numbers(attr(line, "quat").unwrap())).unwrap();
            stands.push(then(here, (DQuat::from_xyzw(x, y, z, w), vec3(attr(line, "pos").unwrap()))));
        } else if line.starts_with("</body") {
            stands.pop();
        } else if line.starts_with("<inertial") {
            let six = <[f64; 6]>::try_from(numbers(attr(line, "fullinertia").unwrap())).unwrap();
            let kg = attr(line, "mass").unwrap().parse().unwrap();
            robot.weigh(here, kg, vec3(attr(line, "pos").unwrap()), tensor(six));
        } else if line.starts_with("<joint") {
            let turns = attr(line, "type").unwrap() == "hinge";
            assert!(turns || attr(line, "type") == Some("slide"), "{line}");
            let limits = <[f64; 2]>::try_from(numbers(attr(line, "range").unwrap())).unwrap();
            let axis = here.0 * vec3(attr(line, "axis").unwrap());
            robot.joints.push(Moves { turns, at: here.1, axis, limits });
        }
    }
    robot
}

/// The joints of a USD file and its masses. Its turning limits are in degrees. Every joint
/// here hangs from the world or from the base, whose frame is the world's.
fn read_usd(text: &str) -> (Vec<f64>, Vec<Moves>) {
    let after = |text: &str, key: &str| {
        numbers(between(text, &format!("{key} = "), "\n").unwrap_or_else(|| panic!("no {key}: {text}")))
    };
    let mut joints = Vec::new();
    for (kind, unit) in [("PhysicsRevoluteJoint", PI / 180.0), ("PhysicsPrismaticJoint", 1.0)] {
        for joint in pieces(text, &format!("def {kind} "), "\n        }") {
            let [w, x, y, z] = <[f64; 4]>::try_from(after(joint, "physics:localRot0")).unwrap();
            assert!(joint.contains("physics:axis = \"X\""));
            joints.push(Moves {
                turns: kind == "PhysicsRevoluteJoint",
                at: DVec3::from_slice(&after(joint, "physics:localPos0")),
                axis: DQuat::from_xyzw(x, y, z, w) * DVec3::X,
                limits: ["physics:lowerLimit", "physics:upperLimit"].map(|l| after(joint, l)[0] * unit),
            });
        }
    }
    let masses = pieces(text, "float physics:mass = ", "\n").iter().map(|m| m.parse().unwrap()).collect();
    (masses, joints)
}

/// A joint's limits read along +z, whichever way the file's axis runs.
fn upwards(joint: &Moves) -> [f64; 2] {
    let [low, high] = joint.limits;
    if joint.axis.z > 0.0 { [low, high] } else { [-high, -low] }
}

/// One joint that turns -50 to 30 degrees about the arm's axis and one that slides 7 mm down to
/// 13 mm up, both read along +z whichever way the file's axis runs.
fn check_joints(joints: &[Moves], what: &str) {
    assert_eq!(joints.len(), 2, "{what}: one turning and one sliding joint");
    for (turns, wanted) in [(true, [-50.0 * PI / 180.0, 30.0 * PI / 180.0]), (false, [-0.007, 0.013])] {
        let joint = joints.iter().find(|j| j.turns == turns).unwrap_or_else(|| panic!("{what}: turns {turns}"));
        close(joint.axis.z.abs(), 1.0, 1e-5, &format!("{what}: the axis {} is upright", joint.axis));
        for (found, wanted) in upwards(joint).into_iter().zip(wanted) {
            close(found, wanted, 1e-6, &format!("{what}: limit, turns {turns}"));
        }
        if turns {
            near(joint.at.with_z(0.0), DVec3::new(0.03, 0.02, 0.0), 1e-6, &format!("{what}: the axis is the arm's"));
        }
    }
}

#[test]
fn every_robot_file_has_the_joints_limits_and_weights_in_metres_and_kilograms() {
    let mut s = Shop::new("robot");
    // An arm 8 across and 30 high, and a block, each about its own origin's corner or axis.
    s.part(&[circle([0.0, 0.0], 8.0)], 30.0);
    s.density(2700.0);
    let arm = s.save("arm.dwprt");
    s.part(&[rectangle([5.0, 3.0], 10.0, 6.0)], 4.0);
    s.density(1200.0);
    let slider = s.save("slider.dwprt");
    // The base is a disc 20 across and 10 high, standing at (30, 20).
    s.part(&[circle([30.0, 20.0], 20.0)], 10.0);
    s.density(7850.0);
    s.save("base.dwprt");
    let base: u64 = s.assemble().parse().unwrap();
    s.call("assembly_mate_origin", json!({ "name": "Ground", "component": base, "align_axes": true }));

    // The arm stands on the base, turned 20 degrees, and may turn from -30 to 50: 50 degrees
    // back and 30 on from where it is.
    let twenty = DQuat::from_rotation_z(20.0_f64.to_radians());
    let arm: u64 = s.insert(&arm, [30.0, 20.0, 10.0], twenty).parse().unwrap();
    let side = |part: u64| json!({ "component": part, "feature": "Boss-Extrude1", "generator": "side" });
    let cap = |part: u64, which: &str| json!({ "component": part, "face": format!("Boss-Extrude1 · {which} cap") });
    s.call(
        "assembly_mate_hinge",
        json!({
            "name": "Elbow", "axes": [side(base), side(arm)], "planes": [cap(base, "End"), cap(arm, "Start")],
            "alignment": "aligned", "plane_alignment": "opposed", "angle_limits": [-30, 50]
        }),
    );

    // The slider goes up and down, 5 to 25 mm above the base's top, and is 12 above it now: 7
    // down and 13 up.
    let lift: u64 = s.insert(&slider, [0.0, 0.0, 22.0], DQuat::IDENTITY).parse().unwrap();
    for plane in ["Right plane", "Front plane"] {
        let on = |part: u64| json!({ "component": part, "plane": plane });
        let input = json!({ "name": plane, "a": on(base), "b": on(lift), "alignment": "aligned" });
        s.call("assembly_mate_coincident", input);
    }
    s.call(
        "assembly_mate_limit_distance",
        json!({
            "name": "Lift", "a": cap(base, "End"), "b": cap(lift, "Start"),
            "min": "5 mm", "max": "25 mm", "alignment": "opposed"
        }),
    );
    // One more block no mate holds, askew about all three axes, and one left out.
    let loose = DVec3::new(-40.0, 15.0, 7.0);
    s.insert(&slider, loose.to_array(), skew());
    let off = s.insert(&slider, [0.0, 80.0, 0.0], DQuat::IDENTITY);
    s.doc().set_suppressed(&[path(&off)], true).unwrap();

    let own_middle = DVec3::new(5.0, 3.0, 2.0);
    let round = |kg: f64, r: f64, h: f64| {
        let across = kg * (3.0 * r * r + h * h) / 12.0;
        DMat3::from_diagonal(DVec3::new(across, across, kg * r * r / 2.0))
    };
    let (disc, rod, brick) = (PI * 100.0 * 10.0 * 7850e-9, PI * 16.0 * 30.0 * 2700e-9, 240.0 * 1200e-9);
    let size = [10.0, 6.0, 4.0];
    // Each in kg, mm and kg mm2, in the assembly's axes.
    let wanted = [
        ("base", disc, DVec3::new(30.0, 20.0, 5.0), round(disc, 10.0, 10.0)),
        ("arm", rod, DVec3::new(30.0, 20.0, 25.0), round(rod, 4.0, 30.0)),
        ("lift", brick, DVec3::new(5.0, 3.0, 24.0), block_inertia(brick, size, DQuat::IDENTITY)),
        ("loose", brick, skew() * own_middle + loose, block_inertia(brick, size, skew())),
    ];
    type Reader = fn(&str) -> Robot;
    let readers: [(&str, &str, Reader); 3] =
        [("urdf", "urdf", read_urdf), ("sdf", "sdf", read_sdf), ("mjcf", "xml", read_mjcf)];
    for (format, extension, read) in readers {
        let file = format!("rig-{format}.{extension}");
        s.call(&format!("assembly_export_{format}"), json!({ "path": s.path(&file) }));
        let mut robot = read(&s.text(&file));
        for (name, kg, middle, inertia) in &wanted {
            let what = format!("{format}, {name}");
            let found = robot
                .weights
                .iter()
                .position(|w| (w.kg - kg).abs() < kg * 1e-5 && w.middle.distance(*middle * 1e-3) < 1e-6)
                .unwrap_or_else(|| panic!("{what}: nothing of {kg} kg at {middle} mm"));
            let weight = robot.weights.swap_remove(found);
            same_tensor(weight.inertia, *inertia * 1e-6, &what);
        }
        assert!(robot.weights.is_empty(), "{format} weighs something twice, or the part left out");
        check_joints(&robot.joints, format);
        // A name of another kind is refused.
        let wrong = json!({ "path": s.path("rig.step") });
        assert!(s.attempt(&format!("assembly_export_{format}"), wrong).is_err());
    }
    s.call("assembly_export_usd", json!({ "path": s.path("rig.usda") }));
    let text = s.text("rig.usda");
    for says in ["metersPerUnit = 1\n", "kilogramsPerUnit = 1\n", "upAxis = \"Z\"\n"] {
        assert!(text.contains(says), "{says}");
    }
    let (mut masses, joints) = read_usd(&text);
    masses.sort_by(f64::total_cmp);
    assert_eq!(masses.len(), 4, "{masses:?}");
    for (found, wanted) in masses.iter().zip([brick, brick, rod, disc]) {
        close(*found, wanted, wanted * 1e-5, "mass in USD");
    }
    check_joints(&joints, "usd");
}

#[test]
fn a_robot_part_gets_the_collision_shape_chosen_for_it_until_it_is_set_back() {
    let mut s = Shop::new("collision");
    s.part(&[block()], 4.0);
    s.density(1200.0);
    s.save("block.dwprt");
    let part = s.assemble();
    let mut write = |shape: Option<&str>| {
        if let Some(shape) = shape {
            s.call("assembly_set_collision", json!({ "part": part, "shape": shape }));
        }
        s.call("assembly_export_urdf", json!({ "path": s.path("one.urdf") }));
        s.text("one.urdf")
    };
    let unset = write(None);
    for (shape, geometry) in [
        ("box", Some("<box")),
        ("cylinder", Some("<cylinder")),
        ("sphere", Some("<sphere")),
        ("hull", Some("<mesh")),
        ("hulls", Some("<mesh")),
        ("none", None),
    ] {
        let text = write(Some(shape));
        let shapes = pieces(&text, "<collision>", "</collision>");
        let Some(geometry) = geometry else {
            assert!(shapes.is_empty(), "{shape}: {shapes:?}");
            continue;
        };
        assert!(!shapes.is_empty() && shapes.iter().all(|c| c.contains(geometry)), "{shape}: {shapes:?}");
        if shape == "hull" || shape == "hulls" {
            continue;
        }
        // The shape goes round the block's middle.
        let joints = pieces(&text, "<joint", "</joint>");
        let link = pieces(&text, "<link", "</link>").into_iter().find(|l| l.contains("<collision>")).unwrap();
        let (turn, at) = then(urdf_stands(&joints, attr(link, "name").unwrap()), urdf_origin(shapes[0]));
        near(at, BLOCK_MIDDLE * 1e-3, 1e-6, shape);
        if shape == "box" {
            let r = DMat3::from_quat(turn);
            let spans = DMat3::from_cols(r.x_axis.abs(), r.y_axis.abs(), r.z_axis.abs());
            near(spans * vec3(attr(shapes[0], "size").unwrap()), DVec3::new(0.01, 0.006, 0.004), 1e-6, "box");
        }
    }
    assert_eq!(write(Some("auto")), unset, "auto is what a part has before anything is chosen");
}

/// A disc 20 across and 10 high that stays put, and an arm 8 across and 30 high over it on the same
/// upright axis, its foot at `foot` and turned 20 degrees. Gives the two components' ids.
fn disc_and_arm(tag: &str, foot: f64) -> (Shop, u64, u64) {
    let mut s = Shop::new(tag);
    s.part(&[circle([0.0, 0.0], 8.0)], 30.0);
    s.density(2700.0);
    let arm = s.save("arm.dwprt");
    s.part(&[circle([30.0, 20.0], 20.0)], 10.0);
    s.density(7850.0);
    s.save("disc.dwprt");
    let disc: u64 = s.assemble().parse().unwrap();
    s.call("assembly_mate_origin", json!({ "name": "Ground", "component": disc, "align_axes": true }));
    let turned = DQuat::from_rotation_z(20.0_f64.to_radians());
    let arm: u64 = s.insert(&arm, [30.0, 20.0, foot], turned).parse().unwrap();
    (s, disc, arm)
}

fn round_side(part: u64) -> Value {
    json!({ "component": part, "feature": "Boss-Extrude1", "generator": "side" })
}

fn cap(part: u64, which: &str) -> Value {
    json!({ "component": part, "face": format!("Boss-Extrude1 · {which} cap") })
}

fn plane(part: u64, which: &str) -> Value {
    json!({ "component": part, "plane": format!("{which} plane") })
}

/// Adds the mates, writes the assembly in every robot format, checks the one joint's limits in
/// each, in radians or metres along +z, and takes the mates away again.
fn check_limits(s: &mut Shop, what: &str, mates: Vec<(&str, Value)>, turns: bool, wanted: [f64; 2]) -> Vec<String> {
    let mut misses = Vec::new();
    let mut added = Vec::new();
    for (tool, mate) in mates {
        let name = mate["name"].clone();
        match s.attempt(tool, mate) {
            Ok(_) => added.push(name),
            Err(why) => misses.push(format!("{what}, {name}: {why}")),
        }
    }
    for (format, extension) in [("urdf", "urdf"), ("sdf", "sdf"), ("mjcf", "xml"), ("usd", "usda")] {
        let file = format!("limits-{format}.{extension}");
        s.call(&format!("assembly_export_{format}"), json!({ "path": s.path(&file) }));
        let text = s.text(&file);
        let joints = match format {
            "urdf" => read_urdf(&text).joints,
            "sdf" => read_sdf(&text).joints,
            "mjcf" => read_mjcf(&text).joints,
            _ => read_usd(&text).1,
        };
        let found: Vec<(bool, [f64; 2])> = joints.iter().map(|j| (j.turns, upwards(j))).collect();
        let right = matches!(&found[..], [(t, limits)] if *t == turns
            && limits.iter().zip(wanted).all(|(f, w)| (f - w).abs() < 1e-6));
        if !right {
            misses.push(format!("{what}, {format}: {found:?}, not {wanted:?}"));
        }
    }
    for name in added.iter().rev() {
        s.call("assembly_delete_mate", json!({ "mate": name }));
    }
    misses
}

#[test]
fn a_turning_joint_keeps_the_range_that_all_of_its_limits_allow_in_every_robot_file() {
    // The arm stands on the disc and is turned 20 degrees now, so a stop at 50 leaves 30.
    let (mut s, disc, arm) = disc_and_arm("turn-limits", 10.0);
    let mut misses = Vec::new();
    // The hinge's own stops, then Limit Angle mates: from the disc to the arm, or from the arm to
    // the disc, which reads the same turn the other way round. Last, the turn all of them allow.
    let (on, back) = (false, true);
    let cases = [
        ("the angle cuts the low end", Some([-30, 50]), vec![(on, [-10, 90])], [-10.0, 50.0]),
        ("the angle cuts the high end", Some([-30, 50]), vec![(on, [-90, 35])], [-30.0, 35.0]),
        ("the angle cuts both ends", Some([-30, 50]), vec![(on, [-10, 35])], [-10.0, 35.0]),
        ("the angle cuts neither end", Some([-30, 50]), vec![(on, [-90, 90])], [-30.0, 50.0]),
        ("an angle from the arm to the disc", Some([-30, 50]), vec![(back, [-35, 60])], [-30.0, 35.0]),
        ("two angles, one for each end", None, vec![(on, [-10, 180]), (on, [-180, 35])], [-10.0, 35.0]),
        ("two angles, one each way", None, vec![(on, [-15, 170]), (back, [-40, 170])], [-15.0, 40.0]),
        ("only the low end is near", None, vec![(on, [15, 180])], [15.0, 180.0]),
        ("only the high end is near", None, vec![(on, [-180, 25])], [-180.0, 25.0]),
    ];
    for (what, stops, angles, [low, high]) in cases {
        let mut hinge = json!({
            "name": "Elbow", "axes": [round_side(disc), round_side(arm)],
            "planes": [cap(disc, "End"), cap(arm, "Start")], "alignment": "aligned", "plane_alignment": "opposed"
        });
        if let Some(stops) = stops {
            hinge["angle_limits"] = json!(stops);
        }
        let mut mates = vec![("assembly_mate_hinge", hinge)];
        for (n, (back, [min, max])) in angles.into_iter().enumerate() {
            let (a, b) = if back { (arm, disc) } else { (disc, arm) };
            let mate = json!({
                "name": format!("Angle {n}"), "a": plane(a, "Right"), "b": plane(b, "Right"),
                "reference": plane(disc, "Top"), "min_degrees": min, "max_degrees": max
            });
            mates.push(("assembly_mate_limit_angle", mate));
        }
        let left = [low, high].map(|stop: f64| (stop - 20.0).to_radians());
        misses.extend(check_limits(&mut s, what, mates, true, left));
    }
    assert!(misses.is_empty(), "{}", misses.join("\n"));
}

/// A Limit Distance between the disc's top at 10 and the arm's foot, from either one.
fn gap(name: &str, disc: u64, arm: u64, back: bool, [min, max]: [u32; 2]) -> (&'static str, Value) {
    let (top, foot) = (cap(disc, "End"), cap(arm, "Start"));
    let (a, b) = if back { (foot, top) } else { (top, foot) };
    let limits = json!({
        "name": name, "a": a, "b": b, "min": format!("{min} mm"), "max": format!("{max} mm"), "alignment": "opposed"
    });
    ("assembly_mate_limit_distance", limits)
}

/// A Limit Distance from the assembly's floor, the disc's Top plane, to the arm's upper end.
fn height(name: &str, disc: u64, arm: u64, [min, max]: [u32; 2]) -> (&'static str, Value) {
    let limits = json!({
        "name": name, "a": plane(disc, "Top"), "b": cap(arm, "End"),
        "min": format!("{min} mm"), "max": format!("{max} mm"), "alignment": "aligned"
    });
    ("assembly_mate_limit_distance", limits)
}

#[test]
fn a_sliding_joint_keeps_the_range_that_all_of_its_limits_allow_in_every_robot_file() {
    // The arm's foot is at 22, 12 above the disc, and its upper end at 52. It slides and cannot turn.
    let (mut s, disc, arm) = disc_and_arm("slide-limits", 22.0);
    let track = json!({ "name": "Track", "a": round_side(disc), "b": round_side(arm), "lock_rotation": true });
    s.call("assembly_mate_concentric", track);
    let own = gap("Gap", disc, arm, false, [5, 25]);
    let mut misses = Vec::new();
    // Each with how far down and up the arm may still go, in millimetres.
    let cases = [
        ("the height cuts the low end", vec![own.clone(), height("Height", disc, arm, [49, 99])], [-3.0, 13.0]),
        ("the height cuts the high end", vec![own.clone(), height("Height", disc, arm, [31, 56])], [-7.0, 4.0]),
        ("the height cuts both ends", vec![own.clone(), height("Height", disc, arm, [50, 57])], [-2.0, 5.0]),
        ("the height cuts neither end", vec![own.clone(), height("Height", disc, arm, [31, 99])], [-7.0, 13.0]),
        ("a gap from the arm to the disc", vec![own, gap("Back", disc, arm, true, [8, 40])], [-4.0, 13.0]),
        ("the gap from the arm alone", vec![gap("Back", disc, arm, true, [8, 14])], [-4.0, 2.0]),
        ("only the low end is near", vec![gap("Gap", disc, arm, false, [11, 500])], [-1.0, 488.0]),
        ("only the high end is near", vec![gap("Gap", disc, arm, false, [0, 14])], [-12.0, 2.0]),
    ];
    for (what, mates, left) in cases {
        misses.extend(check_limits(&mut s, what, mates, false, left.map(|mm: f64| mm / 1000.0)));
    }
    assert!(misses.is_empty(), "{}", misses.join("\n"));
}

#[test]
fn a_joint_that_turns_and_slides_keeps_each_range_its_own() {
    let (mut s, disc, arm) = disc_and_arm("both-limits", 22.0);
    let spin = json!({ "name": "Spin", "a": round_side(disc), "b": round_side(arm) });
    s.call("assembly_mate_concentric", spin);
    for (name, min, max) in [("Wide", -30, 50), ("Low", -10, 90)] {
        let angle = json!({
            "name": name, "a": plane(disc, "Right"), "b": plane(arm, "Right"), "reference": plane(disc, "Top"),
            "min_degrees": min, "max_degrees": max
        });
        s.call("assembly_mate_limit_angle", angle);
    }
    for (tool, mate) in [gap("Gap", disc, arm, false, [5, 25]), height("Height", disc, arm, [31, 56])] {
        s.call(tool, mate);
    }
    s.call("assembly_export_mjcf", json!({ "path": s.path("both.xml") }));
    let joints = read_mjcf(&s.text("both.xml")).joints;
    assert_eq!(joints.len(), 2, "MuJoCo has one joint that turns and one that slides");
    // Turns -10 to 50 from 20 now; slides 5 to 16 above the disc (56 - 30 - 10), from 12 now.
    for (turns, wanted) in [(true, [-30.0, 30.0].map(f64::to_radians)), (false, [-0.007, 0.004])] {
        let joint = joints.iter().find(|j| j.turns == turns).unwrap();
        for (found, wanted) in upwards(joint).into_iter().zip(wanted) {
            close(found, wanted, 1e-6, &format!("limit, turns {turns}"));
        }
    }
}

/// A collision shape in metres, where it stands in the assembly. A box has its three sides, a
/// cylinder its radius and length along its own z, a sphere its radius.
#[derive(Debug)]
struct Solid {
    kind: &'static str,
    sizes: DVec3,
    stands: Pose,
}

const SOLIDS: [&str; 3] = ["box", "cylinder", "sphere"];

fn urdf_solids(text: &str) -> Vec<Solid> {
    let joints = pieces(text, "<joint", "</joint>");
    let mut found = Vec::new();
    for link in pieces(text, "<link", "</link>") {
        let stands = urdf_stands(&joints, attr(link, "name").unwrap());
        for shape in pieces(link, "<collision>", "</collision>") {
            let of = |name: &str| attr(shape, name).unwrap().parse::<f64>().unwrap();
            let kind = SOLIDS.into_iter().find(|k| shape.contains(&format!("<{k}"))).expect("a plain shape");
            let sizes = match kind {
                "box" => vec3(attr(shape, "size").unwrap()),
                "cylinder" => DVec3::new(of("radius"), of("length"), 0.0),
                _ => DVec3::new(of("radius"), 0.0, 0.0),
            };
            found.push(Solid { kind, sizes, stands: then(stands, urdf_origin(shape)) });
        }
    }
    found
}

fn sdf_solids(text: &str) -> Vec<Solid> {
    let mut found = Vec::new();
    for link in pieces(text, "<link", "</link>") {
        let stands = sdf_pose(&sdf_tag(link, "pose"));
        for shape in pieces(link, "<collision ", "</collision>") {
            let of = |name: &str| sdf_tag(shape, name).parse::<f64>().unwrap();
            let kind = SOLIDS.into_iter().find(|k| shape.contains(&format!("<{k}"))).expect("a plain shape");
            let sizes = match kind {
                "box" => vec3(&sdf_tag(shape, "size")),
                "cylinder" => DVec3::new(of("radius"), of("length"), 0.0),
                _ => DVec3::new(of("radius"), 0.0, 0.0),
            };
            found.push(Solid { kind, sizes, stands: then(stands, sdf_pose(&sdf_tag(shape, "pose"))) });
        }
    }
    found
}

/// MuJoCo gives half of each side and half of a cylinder's length.
fn mjcf_solids(text: &str) -> Vec<Solid> {
    let mut found = Vec::new();
    let mut stands: Vec<Pose> = vec![(DQuat::IDENTITY, DVec3::ZERO)];
    let pose = |line: &str| -> Pose {
        let [w, x, y, z] = <[f64; 4]>::try_from(numbers(attr(line, "quat").unwrap())).unwrap();
        (DQuat::from_xyzw(x, y, z, w), vec3(attr(line, "pos").unwrap()))
    };
    for line in between(text, "<worldbody>", "</worldbody>").unwrap().lines().map(str::trim) {
        let here = *stands.last().unwrap();
        if line.starts_with("<body") {
            stands.push(then(here, pose(line)));
        } else if line.starts_with("</body") {
            stands.pop();
        } else if line.starts_with("<geom class=\"collision\"") {
            let kind = SOLIDS.into_iter().find(|k| attr(line, "type") == Some(*k)).expect("a plain shape");
            let half = numbers(attr(line, "size").unwrap());
            let sizes = match kind {
                "box" => DVec3::from_slice(&half) * 2.0,
                "cylinder" => DVec3::new(half[0], half[1] * 2.0, 0.0),
                _ => DVec3::new(half[0], 0.0, 0.0),
            };
            found.push(Solid { kind, sizes, stands: then(here, pose(line)) });
        }
    }
    found
}

#[test]
fn every_robot_file_has_each_collision_shape_in_metres_round_its_part() {
    let mut s = Shop::new("collision-sizes");
    s.part(&[block()], 4.0);
    s.density(1200.0);
    let block = s.save("block.dwprt");
    // A rod 7 across and 19 long, its middle at (3, -5, 9.5), and the block askew beside it.
    s.part(&[circle([3.0, -5.0], 7.0)], 19.0);
    s.density(2700.0);
    s.save("rod.dwprt");
    let rod = s.assemble();
    let at = DVec3::new(40.0, -15.0, 20.0);
    let block = s.insert(&block, at.to_array(), skew());
    let (rod_middle, block_middle) = (DVec3::new(3.0, -5.0, 9.5), skew() * BLOCK_MIDDLE + at);

    let sides = DVec3::new(10.0, 6.0, 4.0);
    // The least cylinder round the block runs along its 10: half the 6 by 4 end's diagonal is
    // sqrt(9 + 4), and pi * 13 * 10 is less than pi * 29 * 6 or pi * 34 * 4. A sphere goes through
    // its corners, sqrt(25 + 9 + 4) from its middle.
    let along = DVec3::new(13.0_f64.sqrt(), 10.0, 0.0);
    let ball = DVec3::new(38.0_f64.sqrt(), 0.0, 0.0);
    let round = DVec3::new(3.5, 19.0, 0.0);
    type Reader = fn(&str) -> Vec<Solid>;
    let readers: [(&str, &str, Reader); 3] =
        [("urdf", "urdf", urdf_solids), ("sdf", "sdf", sdf_solids), ("mjcf", "xml", mjcf_solids)];
    let mut misses = Vec::new();
    // What is chosen for the block and the rod, then what the block gets. The rod fills a cylinder,
    // so it gets one unasked too.
    for (for_block, for_rod, kind, sizes) in [
        ("auto", "auto", "box", sides),
        ("box", "cylinder", "box", sides),
        ("cylinder", "cylinder", "cylinder", along),
        ("sphere", "auto", "sphere", ball),
    ] {
        for (part, shape) in [(&block, for_block), (&rod, for_rod)] {
            s.call("assembly_set_collision", json!({ "part": part, "shape": shape }));
        }
        for (format, extension, read) in readers {
            let file = format!("shapes-{format}.{extension}");
            s.call(&format!("assembly_export_{format}"), json!({ "path": s.path(&file) }));
            let solids = read(&s.text(&file));
            let there = |middle: DVec3| solids.iter().find(|b| b.stands.1.distance(middle * 1e-3) < 1e-6);
            let same = |found: DVec3, mm: DVec3| found.distance(mm * 1e-3) < 1e-6;
            // A cylinder's own z lies along the rod's z, or along the block's x.
            let lies = |b: &Solid, way: DVec3| (b.stands.0 * DVec3::Z).dot(way).abs() > 1.0 - 1e-9;
            let rod_right =
                there(rod_middle).is_some_and(|b| b.kind == "cylinder" && same(b.sizes, round) && lies(b, DVec3::Z));
            let block_right = there(block_middle).is_some_and(|b| {
                b.kind == kind
                    && match kind {
                        // The box may have its sides in any order, as long as it is turned to suit.
                        "box" => {
                            let r = DMat3::from_quat(skew().inverse() * b.stands.0);
                            let spans = DMat3::from_cols(r.x_axis.abs(), r.y_axis.abs(), r.z_axis.abs());
                            same(spans * b.sizes, sizes)
                        }
                        "cylinder" => same(b.sizes, sizes) && lies(b, skew() * DVec3::X),
                        _ => same(b.sizes, sizes),
                    }
            });
            if solids.len() != 2 || !rod_right || !block_right {
                misses.push(format!("{for_block} and {for_rod} in {format}: {solids:?}"));
            }
        }

        // USD scales a cube of side 1, and gives a cylinder's whole height.
        s.call("assembly_export_usd", json!({ "path": s.path("shapes.usda") }));
        let text = s.text("shapes.usda");
        let after = |shape: &str, key: &str| numbers(between(shape, &format!("{key} = "), "\n").unwrap());
        let shapes = |of: &str| pieces(&text, &format!("def {of} \"collider_"), "}");
        let mut found: Vec<DVec3> = Vec::new();
        for cylinder in shapes("Cylinder") {
            found.push(DVec3::new(after(cylinder, "double radius")[0], after(cylinder, "double height")[0], 0.0));
        }
        for sphere in shapes("Sphere") {
            found.push(DVec3::new(after(sphere, "double radius")[0], 0.0, 0.0));
        }
        for cube in shapes("Cube") {
            let rows = after(cube, "matrix4d xformOp:transform");
            let mut sides = [0, 4, 8].map(|row| DVec3::from_slice(&rows[row..]).length());
            sides.sort_by(|a, b| b.total_cmp(a));
            found.push(DVec3::from_array(sides));
        }
        for wanted in [round, sizes] {
            if found.len() != 2 || !found.iter().any(|f| f.distance(wanted * 1e-3) < 1e-6) {
                misses.push(format!("{for_block} and {for_rod} in usd: {found:?}, not {wanted} mm"));
            }
        }
    }
    assert!(misses.is_empty(), "{}", misses.join("\n"));
}

#[test]
fn the_measure_tools_read_every_side_edge_and_middle_of_a_block() {
    let mut s = Shop::new("measure-tools");
    s.part(&[block()], 4.0);
    let face = |name: &str| format!("Boss-Extrude1 · {name}");
    // The sides go round from the front: y = -10, x = 17, y = -4, x = 7.
    let [front, right, back, left] = [1, 2, 3, 4].map(|n| face(&format!("Side of line {n}")));
    let (bottom, top) = (face("Start cap"), face("End cap"));
    for (name, area) in [(&front, 40.0), (&right, 24.0), (&back, 40.0), (&left, 24.0), (&bottom, 60.0), (&top, 60.0)] {
        let m = s.call("measure_entity", json!({ "entity": name }));
        assert_eq!(m["kind"], "face");
        close(m["value"].as_f64().unwrap(), area, 1e-6, name);
    }
    for (a, b, apart) in
        [(&bottom, &top, 4.0), (&top, &bottom, 4.0), (&front, &back, 6.0), (&left, &right, 10.0), (&front, &right, 0.0)]
    {
        let m = s.call("measure", json!({ "a": a, "b": b }));
        close(m["value"].as_f64().unwrap(), apart, 1e-6, &format!("{a} to {b}"));
    }
    for (a, b) in [(&front, &right), (&left, &top), (&bottom, &back)] {
        let m = s.call("measure", json!({ "a": a, "b": b, "quantity": "direction_angle" }));
        close(m["value"].as_f64().unwrap(), 90.0, 1e-6, &format!("angle of {a} to {b}"));
    }

    // The twelve edges, each by its length and where its middle is.
    let mut wanted = Vec::new();
    for (y, z) in [(-10.0, 0.0), (-10.0, 4.0), (-4.0, 0.0), (-4.0, 4.0)] {
        wanted.push((10.0, DVec3::new(12.0, y, z)));
    }
    for (x, z) in [(7.0, 0.0), (7.0, 4.0), (17.0, 0.0), (17.0, 4.0)] {
        wanted.push((6.0, DVec3::new(x, -7.0, z)));
    }
    for (x, y) in [(7.0, -10.0), (7.0, -4.0), (17.0, -10.0), (17.0, -4.0)] {
        wanted.push((4.0, DVec3::new(x, y, 2.0)));
    }
    let edge = |n: usize| face(&format!("Edge {n}"));
    let mut middles = Vec::new();
    for n in 1..=12 {
        let length = s.call("measure_entity", json!({ "entity": edge(n) }))["value"].as_f64().unwrap();
        let m = s.call("measure_entity", json!({ "entity": edge(n), "quantity": "midpoint" }));
        let middle = DVec3::from_array(std::array::from_fn(|i| m["coordinates"][i]["value"].as_f64().unwrap()));
        let found = wanted
            .iter()
            .position(|(l, at)| (l - length).abs() < 1e-6 && at.distance(middle) < 1e-6)
            .unwrap_or_else(|| panic!("edge {n}, {length} long about {middle}, is not the block's or came twice"));
        wanted.swap_remove(found);
        middles.push(middle);
    }
    assert!(s.attempt("measure_entity", json!({ "entity": edge(13) })).is_err(), "a block has twelve edges");
    let between_points = |b: usize| json!({ "a": edge(1), "b": edge(b), "quantity": "point_distance", "a_point": "midpoint", "b_point": "midpoint" });
    for b in 2..=12 {
        let m = s.call("measure", between_points(b));
        let wanted = middles[0].distance(middles[b - 1]);
        close(m["value"].as_f64().unwrap(), wanted, 1e-6, &format!("middle of edge 1 to that of edge {b}"));
    }
    // A distance between middles needs both, and a plain distance takes neither.
    let mut one = between_points(2);
    one.as_object_mut().unwrap().remove("b_point");
    assert!(s.attempt("measure", one).is_err());
    let plain = json!({ "a": edge(1), "b": edge(2), "a_point": "midpoint" });
    assert!(s.attempt("measure", plain).is_err());
}

type Window = Harness<'static, AppState>;

/// One number Measure shows.
#[derive(Debug)]
struct Shown {
    label: &'static str,
    value: f64,
    unit: String,
    /// How far off it says it may be, in the unit shown, when it says "about".
    within: f64,
}

/// Runs frames until Measure has its last answer, and gives the numbers shown.
fn answers(h: &mut Window) -> Result<Vec<Shown>, String> {
    h.run_steps(2);
    let until = Instant::now() + Duration::from_secs(60);
    while h.state().measure.is_working() {
        assert!(Instant::now() < until, "the answer never came");
        std::thread::sleep(Duration::from_millis(2));
        h.run_steps(1);
    }
    let m = &h.state().measure;
    let answer = m.answer().ok_or_else(|| format!("no answer: {}", m.bar()))?;
    let said = answer
        .lines
        .iter()
        .chain(&answer.along)
        .map(|line| {
            let said = line.value.trim_start_matches("about ").replace('−', "-");
            let end = said.find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-')).unwrap();
            let within = match &line.about {
                Some(measure::answer::About::Within(error, _)) => *error,
                _ => 0.0,
            };
            let (value, unit) = (said[..end].parse().unwrap(), said[end..].trim().to_owned());
            Shown { label: line.label, value, unit, within }
        })
        .collect();
    Ok(said)
}

#[test]
fn measure_says_sizes_distances_and_centres_in_the_unit_shown() {
    let mut s = Shop::new("measure-units");
    // A plate x 0 to 30, y -10 to 14, 5 thick, with a hole 6 across at (5, -4) and one 4 across
    // at (21, 8): 16 along and 12 up, so 20 between the centres and 20 - 3 - 2 = 15 between rims.
    s.part(&[rectangle([15.0, 2.0], 30.0, 24.0), circle([5.0, -4.0], 6.0), circle([21.0, 8.0], 4.0)], 5.0);
    let doc = &s.state.doc;
    let edge = |length: f64, x: Option<f32>| {
        let found = doc.edges.iter().find(|e| {
            (e.length - length).abs() < 0.1
                && e.midpoint.z.abs() < 1e-3
                && x.is_none_or(|x| (e.midpoint.x - x).abs() < 1e-3)
        });
        Pick::part(Selection::Edge(found.unwrap_or_else(|| panic!("no edge {length} long")).id))
    };
    let (wide, narrow) = (edge(6.0 * PI, None), edge(4.0 * PI, None));
    let (left, right) = (edge(24.0, Some(0.0)), edge(24.0, Some(30.0)));
    let bottom = soliddraft_app::command_tools::find_entity(doc, "Boss-Extrude1 · Start cap").unwrap();
    // The plate less both holes: 30 * 24 - 9 pi - 4 pi.
    let area = 720.0 - 13.0 * PI;
    // What is picked, then what is said in millimetres, square ones or degrees.
    type Said = Vec<(&'static str, f64)>;
    let cases: Vec<(Vec<Pick>, Said)> = vec![
        (vec![left.clone()], vec![("Length", 24.0)]),
        (vec![wide.clone()], vec![("Diameter", 6.0), ("Radius", 3.0)]),
        (vec![narrow.clone()], vec![("Diameter", 4.0), ("Radius", 2.0)]),
        (vec![Pick::part(bottom)], vec![("Area", area)]),
        (vec![left.clone(), right.clone()], vec![("Distance", 30.0), ("Angle", 0.0), ("X", 30.0)]),
        (
            vec![wide.clone(), narrow.clone()],
            vec![("Distance", 15.0), ("Centre to centre", 20.0), ("X", 12.0), ("Y", 9.0), ("Z", 0.0)],
        ),
        (vec![narrow.clone(), wide.clone()], vec![("Distance", 15.0), ("Centre to centre", 20.0)]),
        // The centre is 5 from the plate's left edge, and the rim 5 - 3 = 2.
        (vec![left.clone(), wide], vec![("Distance", 2.0), ("From the centre", 5.0)]),
        // A third pick takes the second's place: 30 - 21 - 2 = 7 from the narrow hole's rim.
        (vec![right, left, narrow], vec![("Distance", 7.0), ("From the centre", 9.0)]),
    ];
    let state = std::mem::replace(&mut s.state, AppState::new(soliddraft_app::startup::new_document()));
    let mut h: Window = Harness::new_ui_state(
        |ui, state: &mut AppState| measure::hover::frame(ui, state, &ViewportEvents::default()),
        state,
    );
    // What the window sets up before Measure shows: its fonts, and where the view is.
    soliddraft_app::theme::install(&h.ctx, soliddraft_app::theme::Mode::Light);
    h.state_mut().viewport.rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
    h.run_steps(1);
    h.state_mut().measure.toggle();
    let mut misses = Vec::new();
    // Each unit's millimetres and the last place it is shown to.
    let units = [
        (DisplayUnit::Mm, "mm", 1.0, 1e-3),
        (DisplayUnit::Cm, "cm", 10.0, 1e-4),
        (DisplayUnit::M, "m", 1000.0, 1e-6),
        (DisplayUnit::In, "in", 25.4, 1e-4),
        (DisplayUnit::Mm, "mm", 1.0, 1e-3),
    ];
    for (picks, wanted) in cases {
        h.state_mut().measure.clear();
        for pick in picks {
            h.state_mut().measure.pick(pick, None);
        }
        for (unit, name, mm, last) in units {
            h.state_mut().display_unit = unit;
            let found = answers(&mut h);
            for (label, size) in &wanted {
                let what = format!("{label} of {size} mm in {name}: {found:?}");
                let Some(shown) = found.iter().flatten().find(|s| s.label == *label) else {
                    misses.push(what);
                    continue;
                };
                let (scale, unit) = match *label {
                    "Angle" => (1.0, "°".to_owned()),
                    "Area" => (mm * mm, format!("{name}²")),
                    _ => (mm, name.to_owned()),
                };
                // A number that says "about" is rounded to the digits of the error it states. The
                // ends of a gap between round things are less sure than the gap is.
                let loosest = if ["X", "Y", "Z"].contains(label) { 2.0 } else { 0.1 };
                let allowed = f64::max(last, shown.within * 1.5);
                let sure = shown.within <= loosest / scale;
                // X, Y and Z are how far apart, so none is below zero.
                if shown.unit != unit || !sure || (shown.value - size / scale).abs() > allowed {
                    misses.push(what);
                }
            }
        }
    }
    assert!(misses.is_empty(), "{}", misses.join("\n"));
}

/// A straight piece of an outline, or an arc that runs counter-clockwise from the first end to the
/// second. A circle has both ends in one place.
#[derive(Clone, Copy, Debug)]
struct Curve {
    ends: [DVec2; 2],
    round: Option<(DVec2, f64)>,
}

impl Curve {
    fn line(from: [f64; 2], to: [f64; 2]) -> Self {
        Self { ends: [from.into(), to.into()], round: None }
    }

    fn arc(centre: [f64; 2], radius: f64, from: [f64; 2], to: [f64; 2]) -> Self {
        Self { ends: [from.into(), to.into()], round: Some((centre.into(), radius)) }
    }

    /// How far an arc turns, a whole turn when it ends where it starts.
    fn sweep(&self, centre: DVec2) -> f64 {
        let [from, to] = self.ends.map(|p| (p - centre).to_angle());
        let turn = (to - from).rem_euclid(TAU);
        if turn < 1e-9 || turn > TAU - 1e-9 { TAU } else { turn }
    }

    fn length(&self) -> f64 {
        self.round.map_or(self.ends[0].distance(self.ends[1]), |(centre, radius)| radius * self.sweep(centre))
    }

    fn holds(&self, p: DVec2, off: f64) -> bool {
        let [from, to] = self.ends;
        if let Some((centre, radius)) = self.round {
            let past = ((p - centre).to_angle() - (from - centre).to_angle()).rem_euclid(TAU);
            let spare = off / radius;
            return (p.distance(centre) - radius).abs() <= off
                && (past <= self.sweep(centre) + spare || past >= TAU - spare);
        }
        let along = ((p - from).dot(to - from) / (to - from).length_squared()).clamp(0.0, 1.0);
        p.distance(from + (to - from) * along) <= off
    }

    /// Points along it, close enough together to add up to its length. A line has its middle too,
    /// which tells it from an arc between the same two ends.
    fn points(&self) -> Vec<DVec2> {
        let [from, to] = self.ends;
        let Some((centre, radius)) = self.round else { return vec![from, (from + to) / 2.0, to] };
        let (start, sweep) = ((from - centre).to_angle(), self.sweep(centre));
        (0..=256).map(|i| centre + radius * DVec2::from_angle(start + sweep * f64::from(i) / 256.0)).collect()
    }
}

/// A plate with every way an arc can run round it. The outline goes counter-clockwise:
/// - a knob below the bottom edge and a bump on the right one, which it goes round
///   counter-clockwise, more and less than half a turn, and a round corner at the top right;
/// - a bite in the bottom edge and one in the left, which it goes round clockwise, less and more
///   than half a turn, and a notch in the top with both of its inner corners round.
///
/// Each arc is given counter-clockwise, so one the outline goes round clockwise has its ends
/// swapped. Every end is square to its centre or on a 3-4-5 triangle from it.
fn plate_outline() -> Vec<Curve> {
    vec![
        Curve::line([0.0, 0.0], [11.0, 0.0]),
        Curve::arc([15.0, -3.0], 5.0, [11.0, 0.0], [19.0, 0.0]),
        Curve::line([19.0, 0.0], [37.0, 0.0]),
        Curve::arc([45.0, -6.0], 10.0, [53.0, 0.0], [37.0, 0.0]),
        Curve::line([53.0, 0.0], [60.0, 0.0]),
        Curve::line([60.0, 0.0], [60.0, 12.0]),
        Curve::arc([54.0, 20.0], 10.0, [60.0, 12.0], [60.0, 28.0]),
        Curve::line([60.0, 28.0], [60.0, 35.0]),
        Curve::arc([55.0, 35.0], 5.0, [60.0, 35.0], [55.0, 40.0]),
        Curve::line([55.0, 40.0], [40.0, 40.0]),
        Curve::line([40.0, 40.0], [40.0, 33.0]),
        Curve::arc([37.0, 33.0], 3.0, [37.0, 30.0], [40.0, 33.0]),
        Curve::line([37.0, 30.0], [31.0, 30.0]),
        Curve::arc([31.0, 33.0], 3.0, [28.0, 33.0], [31.0, 30.0]),
        Curve::line([28.0, 33.0], [28.0, 40.0]),
        Curve::line([28.0, 40.0], [0.0, 40.0]),
        Curve::line([0.0, 40.0], [0.0, 24.0]),
        Curve::arc([3.0, 20.0], 5.0, [0.0, 16.0], [0.0, 24.0]),
        Curve::line([0.0, 16.0], [0.0, 0.0]),
    ]
}

/// A round hole, a hole that is more than half of a circle closed by its chord, one that is less
/// than half, and a slot with a half turn at each end.
fn plate_holes() -> Vec<Curve> {
    vec![
        Curve::arc([50.0, 22.0], 2.5, [52.5, 22.0], [52.5, 22.0]),
        Curve::arc([20.0, 20.0], 5.0, [17.0, 16.0], [17.0, 24.0]),
        Curve::line([17.0, 24.0], [17.0, 16.0]),
        Curve::arc([33.0, 16.0], 5.0, [36.0, 20.0], [30.0, 20.0]),
        Curve::line([30.0, 20.0], [36.0, 20.0]),
        Curve::arc([30.0, 10.0], 2.0, [30.0, 12.0], [30.0, 8.0]),
        Curve::line([30.0, 8.0], [36.0, 8.0]),
        Curve::arc([36.0, 10.0], 2.0, [36.0, 8.0], [36.0, 12.0]),
        Curve::line([36.0, 12.0], [30.0, 12.0]),
    ]
}

fn sketched(curves: &[Curve]) -> Vec<Value> {
    let at = |p: DVec2| json!({ "u": p.x, "v": p.y });
    let add = |curve: &Curve| {
        let [from, to] = curve.ends;
        let kind = match curve.round {
            None => json!({ "type": "line", "a": at(from), "b": at(to) }),
            Some((centre, radius)) if from == to => json!({ "type": "circle", "center": at(centre), "radius": radius }),
            Some((centre, _)) => json!({ "type": "arc", "center": at(centre), "start": at(from), "end": at(to) }),
        };
        json!({ "tool": "add", "kind": kind, "construction": false })
    };
    curves.iter().map(add).collect()
}

/// What is wrong with the lines a file has, each as the points along it: every one is on one of the
/// curves, each curve is covered once from end to end, and each open line's end meets one other.
fn drawing_faults(drawn: &[Vec<DVec2>], wanted: &[Curve], off: f64) -> Vec<String> {
    let mut faults = Vec::new();
    let mut covered = vec![0.0; wanted.len()];
    let mut ends = Vec::new();
    for points in drawn {
        let [first, last] = [points[0], points[points.len() - 1]];
        match wanted.iter().position(|curve| points.iter().all(|p| curve.holds(*p, off))) {
            Some(i) => covered[i] += points.windows(2).map(|p| p[0].distance(p[1])).sum::<f64>(),
            None => {
                faults.push(format!("a line from {first} by {} to {last} is not the plate's", points[points.len() / 2]))
            }
        }
        if first.distance(last) > off {
            ends.extend([first, last]);
        }
    }
    for (curve, covered) in wanted.iter().zip(covered) {
        // Short chords along an arc are a little shorter than it is.
        if (curve.length() - covered).abs() > 2e-3 + 4.0 * off {
            faults.push(format!("{covered} mm of the {} of {curve:?}", curve.length()));
        }
    }
    for end in &ends {
        let met = ends.iter().filter(|other| other.distance(*end) <= 2.0 * off).count();
        if met != 2 {
            faults.push(format!("{met} ends at {end}, where the outline has two"));
        }
    }
    faults
}

/// The lines, arcs and circles of a DXF file with their layers. An arc runs counter-clockwise from
/// its start angle (50) to its end angle (51), in degrees.
fn dxf_lines(text: &str) -> Vec<(String, Vec<DVec2>)> {
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    let mut pairs = lines.as_chunks::<2>().0.iter().map(|[code, value]| (code.parse::<i32>().unwrap(), *value));
    assert!(pairs.any(|pair| pair == (2, "ENTITIES")));
    let mut entities: Vec<Vec<(i32, &str)>> = Vec::new();
    for pair in pairs.take_while(|pair| *pair != (0, "ENDSEC")) {
        if pair.0 == 0 {
            entities.push(Vec::new());
        }
        entities.last_mut().unwrap().push(pair);
    }
    entities
        .iter()
        .map(|entity| {
            let said =
                |code: i32| entity.iter().find(|(c, _)| *c == code).unwrap_or_else(|| panic!("{code}: {entity:?}")).1;
            let number = |code: i32| said(code).parse::<f64>().unwrap();
            let at = |code: i32| DVec2::new(number(code), number(code + 10));
            let on = |degrees: f64| at(10) + number(40) * DVec2::from_angle(degrees.to_radians());
            let curve = match said(0) {
                "LINE" => Curve { ends: [at(10), at(11)], round: None },
                "ARC" => Curve { ends: [on(number(50)), on(number(51))], round: Some((at(10), number(40))) },
                "CIRCLE" => Curve { ends: [on(0.0); 2], round: Some((at(10), number(40))) },
                other => panic!("a {other} in the flat pattern"),
            };
            (said(8).to_owned(), curve.points())
        })
        .collect()
}

/// The strokes of an SVG path, each as the points along it: M moves, L is a line, C a cubic curve
/// with two handles and Z goes back to where the stroke began. A line has its middle too.
fn svg_strokes(d: &str) -> Vec<Vec<DVec2>> {
    let mut spaced = String::new();
    for c in d.chars() {
        if c.is_ascii_alphabetic() {
            spaced.extend([' ', c, ' ']);
        } else {
            spaced.push(c);
        }
    }
    let line_to = |stroke: &mut Vec<DVec2>, to: DVec2| {
        let from = stroke[stroke.len() - 1];
        stroke.extend([(from + to) / 2.0, to]);
    };
    let mut words = spaced.split_whitespace();
    let mut strokes: Vec<Vec<DVec2>> = Vec::new();
    while let Some(word) = words.next() {
        let mut next = || {
            let mut number = || words.next().unwrap().parse::<f64>().unwrap();
            DVec2::new(number(), number())
        };
        match word {
            "M" => strokes.push(vec![next()]),
            "L" => {
                let to = next();
                line_to(strokes.last_mut().unwrap(), to);
            }
            "C" => {
                let [b, c, d] = [next(), next(), next()];
                let stroke = strokes.last_mut().unwrap();
                let a = stroke[stroke.len() - 1];
                stroke.extend((1..=128).map(|i| {
                    let t = f64::from(i) / 128.0;
                    let s = 1.0 - t;
                    a * s * s * s + b * 3.0 * s * s * t + c * 3.0 * s * t * t + d * t * t * t
                }));
            }
            "Z" => {
                let stroke = strokes.last_mut().unwrap();
                if stroke[0].distance(stroke[stroke.len() - 1]) > 1e-9 {
                    let start = stroke[0];
                    line_to(stroke, start);
                }
            }
            other => panic!("{other} in the path {d}"),
        }
    }
    strokes
}

#[test]
fn a_flat_pattern_has_each_arc_and_hole_where_it_was_drawn_in_dxf_and_svg() {
    let mut s = Shop::new("flat");
    s.call("sketch_geometry", json!({ "plane": "top", "operations": sketched(&plate_outline()) }));
    s.call("base_flange", json!({ "sketch": "Sketch1", "thickness": 2, "radius": 2 }));
    s.call("sketch_geometry", json!({ "plane": "top", "operations": sketched(&plate_holes()) }));
    s.call("cut", json!({ "sketch": "Sketch2", "through_all": true, "depth": 1, "flip": true }));
    s.save("plate.dwprt");

    // The pattern is measured from its lower left corner: the knob goes down to -3 - 5 = -8, and the
    // bump out to 54 + 10 = 64.
    let mut wanted = plate_outline();
    wanted.extend(plate_holes());
    for curve in &mut wanted {
        let up = DVec2::new(0.0, 8.0);
        curve.ends = curve.ends.map(|p| p + up);
        curve.round = curve.round.map(|(centre, radius)| (centre + up, radius));
    }
    let (across, high) = (64.0, 48.0);
    let said = s.call("export_flat_dxf", json!({ "path": s.path("plate.dxf") }));
    for (i, wanted) in [across, high].into_iter().enumerate() {
        close(said["size"][i].as_f64().unwrap(), wanted, 1e-6, "size");
    }
    let mut faults = Vec::new();
    let mut lines = Vec::new();
    for (layer, points) in dxf_lines(&s.text("plate.dxf")) {
        if layer != "OUTLINE" {
            faults.push(format!("DXF: a line on {layer} in a plate without a bend"));
        }
        lines.push(points);
    }
    faults.extend(drawing_faults(&lines, &wanted, 1e-6).into_iter().map(|fault| format!("DXF: {fault}")));

    // On a sheet, with the views of the formed plate taken away.
    s.call("make_drawing", json!({ "template": "iso-a3" }));
    let views = |s: &Shop| {
        let views = &s.state.drawing.session.as_ref().unwrap().doc.drawing.sheets[0].views;
        views.iter().map(|v| (v.id.0, matches!(v.kind, ViewKind::Flat { .. }))).collect::<Vec<_>>()
    };
    // A view made from another comes after it on the sheet and has to go before it.
    for (id, flat) in views(&s).into_iter().rev() {
        if !flat {
            s.call("drawing_delete", json!({ "view": id, "annotation": null }));
        }
    }
    assert!(matches!(views(&s)[..], [(_, true)]), "the flat pattern alone is left");
    s.call("drawing_export_svg", json!({ "path": s.path("plate.svg") }));
    let svg = s.text("plate.svg");
    // Only the lines of a view say how accurate they are.
    let paths = pieces(&svg, "<path", "/>").into_iter().filter(|p| p.contains("data-accuracy="));
    let mut lines: Vec<Vec<DVec2>> = paths.flat_map(|p| svg_strokes(attr(p, "d").unwrap())).collect();
    let all = || lines.iter().flatten().copied();
    let (low, top) = (all().reduce(DVec2::min).unwrap(), all().reduce(DVec2::max).unwrap());
    // The sheet's y runs down, and the view has a scale of its own.
    let scale = (top.x - low.x) / across;
    for p in lines.iter_mut().flatten() {
        *p = DVec2::new(p.x - low.x, top.y - p.y) / scale;
    }
    // The cubic curves come within a few thousandths of an arc, and the file has three decimals.
    let off = 0.01 * (1.0 / scale).max(1.0);
    close((top.y - low.y) / scale, high, off, "height in SVG");
    faults.extend(drawing_faults(&lines, &wanted, off).into_iter().map(|fault| format!("SVG: {fault}")));
    assert!(faults.is_empty(), "{}", faults.join("\n"));
}

/// The block with a window right through it, a tower on its top and a pit in the tower's top. The
/// pit's sketch is on the tower, so it goes where the tower goes.
fn towered(s: &mut Shop) {
    s.part(&[block()], 4.0);
    let mut cut = |sketch: &str, plane: &str, shape: Value, through: bool| {
        s.call("sketch", json!({ "plane": plane, "shapes": [shape] }));
        if sketch == "Sketch3" {
            s.call("extrude", json!({ "sketch": sketch, "depth": 5, "flip": false }));
        } else {
            s.call("cut", json!({ "sketch": sketch, "through_all": through, "depth": 2, "flip": through }));
        }
    };
    let on = |x: f64, y: f64, z: f64, width: f64, height: f64| json!({ "shape": "rectangle", "center": [x, y, z], "width": width, "height": height });
    cut("Sketch2", "top", on(14.0, -6.0, 0.0, 2.0, 2.0), true);
    cut("Sketch3", "Boss-Extrude1 · End cap", on(10.0, -8.0, 4.0, 4.0, 2.0), false);
    cut("Sketch4", "Boss-Extrude2 · End cap", on(10.0, -8.0, 9.0, 2.0, 1.0), false);
}

/// Which of the window, the tower and the pit there are.
type Has = [bool; 3];
const WHOLE: Has = [true; 3];

/// What is wrong with the part's volume and middle, for what it should have.
fn towered_fault(s: &Shop, [window, tower, pit]: Has) -> Option<String> {
    // The block, less 2 x 2 x 4 for the window, more 4 x 2 x 5 for the tower, less 2 x 1 x 2.
    let mut parts = vec![(240.0, BLOCK_MIDDLE)];
    if window {
        parts.push((-16.0, DVec3::new(14.0, -6.0, 2.0)));
    }
    if tower {
        parts.push((40.0, DVec3::new(10.0, -8.0, 6.5)));
    }
    if pit {
        parts.push((-4.0, DVec3::new(10.0, -8.0, 8.0)));
    }
    let volume: f64 = parts.iter().map(|(v, _)| v).sum();
    let middle = parts.iter().map(|(v, at)| *at * *v).sum::<DVec3>() / volume;
    let doc = &s.state.doc;
    let Some(body) = doc.display_body() else { return Some("no body".into()) };
    let mass = doc.kernel().mass_properties(body).unwrap();
    let (found, at) = (mass.volume.without_mark(), DVec3::new(mass.centroid.x, mass.centroid.y, mass.centroid.z));
    ((found - volume).abs() > 1e-6 || at.distance(middle) > 1e-6)
        .then(|| format!("{found} mm3 about {at}, not {volume} about {middle}"))
}

fn suppressed(s: &Shop) -> BTreeSet<String> {
    s.state.doc.features.iter().filter(|f| f.suppressed).map(|f| f.name.clone()).collect()
}

#[test]
fn a_suppressed_feature_stays_out_after_reopening_and_comes_back_when_asked() {
    let mut s = Shop::new("suppressed");
    towered(&mut s);
    let base = s.save("base.dwprt");
    assert_eq!(towered_fault(&s, WHOLE), None);
    let mut misses = Vec::new();
    // What is suppressed, what is then marked so, and what the part still has.
    let cases: [(&[&str], &[&str], Has); 6] = [
        (&["Cut-Extrude1"], &["Cut-Extrude1"], [false, true, true]),
        (&["Cut-Extrude2"], &["Cut-Extrude2"], [true, true, false]),
        // The pit is not suppressed itself, but has nothing left to be in.
        (&["Boss-Extrude2"], &["Boss-Extrude2"], [true, false, false]),
        (&["Boss-Extrude2", "Cut-Extrude2"], &["Boss-Extrude2", "Cut-Extrude2"], [true, false, false]),
        (&["Cut-Extrude1", "Cut-Extrude2"], &["Cut-Extrude1", "Cut-Extrude2"], [false, true, false]),
        // What is made from a sketch goes with it.
        (&["Sketch2"], &["Cut-Extrude1", "Sketch2"], [false, true, true]),
    ];
    for (n, (names, marked, has)) in cases.into_iter().enumerate() {
        let marked: BTreeSet<String> = marked.iter().map(|m| (*m).to_owned()).collect();
        let mut check = |s: &Shop, when: &str, marked: &BTreeSet<String>, has: Has| {
            if suppressed(s) != *marked {
                misses.push(format!("{names:?} {when}: marked {:?}, not {marked:?}", suppressed(s)));
            }
            misses.extend(towered_fault(s, has).map(|fault| format!("{names:?} {when}: {fault}")));
        };
        s.call("open", json!({ "path": base }));
        for name in names {
            s.call("suppress", json!({ "feature": name, "suppressed": true }));
        }
        check(&s, "suppressed", &marked, has);
        let file = s.save(&format!("without-{n}.dwprt"));

        let mut again = Shop::new("suppressed-again");
        again.call("open", json!({ "path": file }));
        check(&again, "reopened", &marked, has);
        for name in names {
            again.call("suppress", json!({ "feature": name, "suppressed": false }));
        }
        check(&again, "brought back", &BTreeSet::new(), WHOLE);
        let whole = again.save("whole.dwprt");
        let mut last = Shop::new("suppressed-last");
        last.call("open", json!({ "path": whole }));
        check(&last, "brought back and reopened", &BTreeSet::new(), WHOLE);
    }
    assert!(misses.is_empty(), "{}", misses.join("\n"));
}

/// Suppresses the feature in one configuration, brings it back there, or with `None` lets it do as
/// it does in Default.
fn suppress_in(s: &mut Shop, configuration: &str, name: &str, suppressed: Option<bool>) {
    let feature = s.state.doc.model().features().iter().find(|f| f.name == name).unwrap().id;
    let edit = Edit::Suppress { configuration: configuration.into(), feature, suppressed };
    s.state.doc.apply(Command::EditParameters(edit)).unwrap();
}

#[test]
fn each_configuration_keeps_its_own_suppressed_features_after_reopening() {
    let mut s = Shop::new("configured");
    towered(&mut s);
    for name in ["Bare", "Windowed", "Plain"] {
        s.call("add_configuration", json!({ "name": name }));
    }
    // Default has no window, and so has every configuration that does not say otherwise. Windowed
    // says it has one. Bare has no tower either.
    suppress_in(&mut s, "Default", "Cut-Extrude1", Some(true));
    suppress_in(&mut s, "Windowed", "Cut-Extrude1", Some(false));
    suppress_in(&mut s, "Bare", "Boss-Extrude2", Some(true));
    // The pit would have nothing to stand on, so Bare is refused by name and Default stays as it was.
    let why = s.attempt("activate_configuration", json!({ "name": "Bare" })).unwrap_err();
    assert!(why.contains("Sketch4") && why.contains("Cut-Extrude2"), "{why}");
    assert!(s.state.doc.model().active_configuration().is_none(), "Default is still the one shown");
    assert_eq!(towered_fault(&s, [false, true, true]), None, "after a refused switch");
    // With the pit and its sketch left out too, Bare can be shown.
    for name in ["Sketch4", "Cut-Extrude2"] {
        suppress_in(&mut s, "Bare", name, Some(true));
    }
    let mut wanted: [(&str, Has); 4] = [
        ("Default", [false, true, true]),
        ("Bare", [false, false, false]),
        ("Windowed", WHOLE),
        ("Plain", [false, true, true]),
    ];
    let mut misses = Vec::new();
    let mut check = |s: &mut Shop, when: &str, wanted: &[(&str, Has)]| {
        for (name, has) in wanted {
            s.call("activate_configuration", json!({ "name": name }));
            misses.extend(towered_fault(s, *has).map(|fault| format!("{name} {when}: {fault}")));
        }
    };
    check(&mut s, "as made", &wanted);
    // Saved with each of two shown, which is the one that opens.
    for (shown, has) in [wanted[1], wanted[0]] {
        s.call("activate_configuration", json!({ "name": shown }));
        let file = s.save(&format!("{shown}.dwprt"));
        let mut again = Shop::new("configured-again");
        again.call("open", json!({ "path": file }));
        assert_eq!(towered_fault(&again, has), None, "{shown} is what was saved and what opens");
        check(&mut again, "reopened", &wanted);
        if shown == "Default" {
            // Bare does as Default again, and Default gets its window back, which Plain follows.
            for name in ["Boss-Extrude2", "Sketch4", "Cut-Extrude2"] {
                suppress_in(&mut again, "Bare", name, None);
            }
            suppress_in(&mut again, "Default", "Cut-Extrude1", Some(false));
            for (_, has) in &mut wanted {
                *has = WHOLE;
            }
            suppress_in(&mut again, "Plain", "Cut-Extrude2", Some(true));
            wanted[3].1 = [true, true, false];
            check(&mut again, "changed", &wanted);
            let file = again.save("changed.dwprt");
            let mut last = Shop::new("configured-last");
            last.call("open", json!({ "path": file }));
            check(&mut last, "changed and reopened", &wanted);
        }
    }
    assert!(misses.is_empty(), "{}", misses.join("\n"));
}

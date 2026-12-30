//! STL, IGES, 3D PDF and the feature finder on opened parts that are exact only within a
//! tolerance, hollow ones included. Volumes are worked out by hand.

use std::f64::consts::PI;
use std::path::PathBuf;

use serde_json::{Value, json};
use soliddraft_app::app_tools::AppTools;
use soliddraft_app::document::Document;
use soliddraft_app::state::AppState;
use soliddraft_assistant::{Caller, ToolHost};
use soliddraft_kernel_api::{BodyAccuracy, StepOptions, SurfaceKind, Vec3};

/// A 20 x 16 x 6 mm block with a 6 mm bore down its middle, one corner written 0.003 mm high.
const BLOCK: &str = include_str!("data/bored-block.step");
const WHOLE: f64 = 20.0 * 16.0 * 6.0 - 54.0 * PI;

type Triangles = Vec<[Vec3; 3]>;

/// The STEP text with the corner at `at` written `by` mm higher and its faces as they were,
/// which makes a part that is exact only within a tolerance.
fn off_corner(step: &str, at: [f64; 3], by: f64) -> String {
    let point = |line: &str| -> Option<(String, [f64; 3])> {
        let (name, rest) = line.split_once("=CARTESIAN_POINT('',(")?;
        let mut numbers = rest.split_once("))")?.0.split(',').map(|n| n.trim().parse::<f64>().unwrap());
        Some((name.to_owned(), [numbers.next()?, numbers.next()?, numbers.next()?]))
    };
    let corner = step.lines().find_map(|line| {
        let (name, found) = point(line)?;
        let used = format!("VERTEX_POINT('',{name})");
        (found == at && step.contains(&used)).then_some(used)
    });
    let corner = corner.unwrap_or_else(|| panic!("no corner at {at:?}"));
    let [x, y, z] = [at[0], at[1], at[2] + by];
    let last = step.lines().filter_map(|line| line.strip_prefix('#')?.split_once('=')?.0.parse::<u64>().ok()).max();
    let new = format!("#{}", last.expect("entities") + 1);
    let moved = format!("{new}=CARTESIAN_POINT('',({x:?},{y:?},{z:?}));\nENDSEC;");
    let data = step.rfind("ENDSEC;").expect("a data section");
    let step = format!("{}{moved}{}", &step[..data], &step[data + "ENDSEC;".len()..]);
    step.replacen(&corner, &format!("VERTEX_POINT('',{new})"), 1)
}

struct Part {
    state: AppState,
    dir: PathBuf,
}

impl Part {
    fn new(name: &str) -> Self {
        let own = format!("soliddraft-exports-{name}-{}", std::process::id());
        let dir = std::env::temp_dir().join(own);
        std::fs::create_dir_all(&dir).unwrap();
        let doc = Document::new(name, soliddraft_app::startup::kernel());
        Self { state: AppState::new(doc), dir }
    }

    fn call(&mut self, name: &str, input: Value) -> Result<Value, String> {
        let mut tools = AppTools { state: &mut self.state };
        let out = tools.call(name, input, &Caller::Mcp { client: "exports".into() });
        if out.is_error { Err(out.content) } else { Ok(serde_json::from_str(&out.content).unwrap_or(Value::Null)) }
    }

    fn ok(&mut self, name: &str, input: Value) -> Value {
        self.call(name, input.clone()).unwrap_or_else(|why| panic!("{name} {input}: {why}"))
    }

    fn import(&mut self, format: &str, source: &[u8]) {
        let path = self.dir.join(format!("in.{format}"));
        std::fs::write(&path, source).unwrap();
        let preview = self.ok("preview_import", json!({ "path": path, "format": format }));
        let tool = format!("import_{format}");
        self.ok(&tool, json!({ "path": path, "preview_token": preview["token"] }));
    }

    fn opened(name: &str) -> Self {
        let mut part = Self::new(name);
        part.import("step", BLOCK.as_bytes());
        part.tolerant();
        part
    }

    fn top(&self) -> String {
        let body = self.state.doc.display_body().unwrap();
        let faces = self.state.doc.kernel().topology(body).unwrap().faces;
        let up = faces.iter().filter(|face| face.normal.is_some_and(|n| n.distance(Vec3::Z) < 1e-6));
        let top = up.max_by(|a, b| a.area.total_cmp(&b.area)).expect("a face that looks up");
        self.state.doc.any_face_ref(top.id).unwrap().label
    }

    fn tolerant(&self) {
        for (_, body) in self.state.doc.model().live_bodies() {
            assert_eq!(self.state.doc.kernel().body_accuracy(body).unwrap(), BodyAccuracy::Tolerant);
        }
    }

    fn volume(&self) -> f64 {
        let bodies = self.state.doc.model().live_bodies();
        bodies
            .iter()
            .map(|&(_, body)| self.state.doc.kernel().mass_properties(body).unwrap().volume.without_mark())
            .sum()
    }

    fn export(&mut self, format: &str) -> (Vec<u8>, Value) {
        let extension = format.trim_start_matches("3d_");
        let path = self.dir.join(format!("out.{extension}"));
        let _ = std::fs::remove_file(&path);
        let report = self.ok(&format!("export_{format}"), json!({ "path": path }));
        (std::fs::read(&path).unwrap(), report)
    }

    fn step(&self) -> String {
        let body = self.state.doc.display_body().unwrap();
        self.state.doc.kernel().export_step(body, &StepOptions::default()).unwrap().text
    }

    /// The part's IGES with every solid and face of the part, which says that no deviation is
    /// established.
    fn iges(&mut self) -> Vec<u8> {
        let (bytes, report) = self.export("iges");
        assert!(report["report"].to_string().contains("not established"), "{report}");
        let bodies = self.state.doc.model().live_bodies();
        let faces: usize =
            bodies.iter().map(|&(_, body)| self.state.doc.kernel().topology(body).unwrap().faces.len()).sum();
        assert_eq!(report["evidence"]["solids"], bodies.len(), "{report}");
        assert_eq!(report["evidence"]["faces"], faces, "{report}");
        bytes
    }

    /// The part's IGES, read back into a new part, holds `volume`, and still does once that part
    /// was saved and opened again.
    fn iges_holds(&mut self, volume: f64) {
        let bytes = self.iges();
        let mut read = Self::new(&format!("{}-read", self.dir.file_name().unwrap().to_str().unwrap()));
        read.import("iges", &bytes);
        assert!((read.volume() - volume).abs() < 2e-3, "IGES holds {} of {volume}", read.volume());
        let path = read.dir.join("read.dwprt");
        soliddraft_app::file::save(&mut read.state.doc, &path).unwrap();
        read.state = AppState::new(soliddraft_app::file::open(&path, soliddraft_app::startup::kernel(), None).unwrap());
        assert!((read.volume() - volume).abs() < 2e-3, "reopened, IGES holds {} of {volume}", read.volume());
    }

    /// The STL and the 3D PDF hold closed meshes of `volume`, within their chords.
    fn meshes_hold(&mut self, volume: f64) {
        let area: f64 = {
            let body = self.state.doc.display_body().unwrap();
            self.state.doc.kernel().topology(body).unwrap().faces.iter().map(|face| face.area).sum()
        };
        let chord = self.state.doc.model().settings().export.chord_height;
        let (bytes, _) = self.export("stl");
        let stl = stl(&bytes);
        let (bytes, _) = self.export("3d_pdf");
        for (what, mesh) in [("STL", stl), ("3D PDF", u3d(&bytes))] {
            assert!(closed(&mesh), "{what}: not closed");
            let found: f64 = mesh.iter().map(|[a, b, c]| a.dot(b.cross(*c)) / 6.0).sum();
            assert!((found - volume).abs() <= area * chord, "{what} holds {found} of {volume}");
        }
    }
}

/// Binary STL: 80 bytes, a count, then 50 bytes a triangle, its normal first.
fn stl(bytes: &[u8]) -> Triangles {
    let count = u32::from_le_bytes(bytes[80..84].try_into().unwrap()) as usize;
    assert_eq!(bytes.len(), 84 + 50 * count);
    let number = |at: usize| f64::from(f32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()));
    let corner = |at: usize| Vec3::new(number(at), number(at + 4), number(at + 8));
    (0..count).map(|i| [12, 24, 36].map(|step| corner(84 + 50 * i + step))).collect()
}

/// The part's mesh from the U3D stream of a 3D PDF: the first mesh data block (ECMA-363),
/// which is the part; callouts come after it.
fn u3d(pdf: &[u8]) -> Triangles {
    let find = |from: usize, what: &[u8]| from + pdf[from..].windows(what.len()).position(|w| w == what).unwrap();
    let start = find(find(0, b"/Subtype /U3D"), b"stream\n") + 7;
    let word = |at: usize| u32::from_le_bytes(pdf[at..at + 4].try_into().unwrap());
    let mut at = start;
    while word(at) != 0xFFFF_FF3B {
        at += 12 + word(at + 4).next_multiple_of(4) as usize + word(at + 8).next_multiple_of(4) as usize;
    }
    // Its name, a chain index, then the counts of faces, positions and normals.
    let name = u16::from_le_bytes(pdf[at + 12..at + 14].try_into().unwrap()) as usize;
    let counts = at + 14 + name + 4;
    let [faces, positions, normals] = [0, 4, 8].map(|step| word(counts + step) as usize);
    let points = counts + 7 * 4 - 4;
    let number = |at: usize| f64::from(f32::from_le_bytes(pdf[at..at + 4].try_into().unwrap()));
    let point = |i: usize| {
        let at = points + 12 * i;
        Vec3::new(number(at), number(at + 4), number(at + 8))
    };
    // Each face is a shading number and then a position and a normal for each corner.
    let first = points + 12 * (positions + normals);
    (0..faces).map(|face| [1, 3, 5].map(|field| point(word(first + 28 * face + 4 * field) as usize))).collect()
}

/// Whether every side of a triangle is run once each way. One shorter than the rounding is a point.
fn closed(mesh: &[[Vec3; 3]]) -> bool {
    let at = |p: Vec3| [p.x, p.y, p.z].map(|v| (v * 1e4).round() as i64);
    let mut sides = std::collections::BTreeMap::new();
    for [a, b, c] in mesh {
        for (from, to) in [(a, b), (b, c), (c, a)] {
            let (from, to) = (at(*from), at(*to));
            if from == to {
                continue;
            }
            *sides.entry((from.min(to), from.max(to))).or_insert(0) += if from < to { 1 } else { -1 };
        }
    }
    sides.values().all(|&way| way == 0)
}

/// A cup and a box with no opening, both hollowed from the block: the bore is left standing in
/// each as a tube with a wall of 1 mm.
#[test]
fn a_hollow_opened_part_goes_into_iges_stl_and_3d_pdf() {
    let cavity = |deep: f64| (18.0 * 14.0 - 16.0 * PI) * deep;
    for (name, open, volume) in [("cup", true, WHOLE - cavity(5.0)), ("sealed", false, WHOLE - cavity(4.0))] {
        let mut part = Part::opened(name);
        let faces = if open { vec![part.top()] } else { vec![] };
        part.ok("shell", json!({ "open_faces": faces, "thickness": 1 }));
        part.tolerant();
        assert!((part.volume() - volume).abs() < 2e-3, "{name}: {} of {volume}", part.volume());
        part.meshes_hold(volume);
        part.iges_holds(volume);
        let mut opened = Part::new(&format!("{name}-file"));
        opened.import("step", off_corner(&part.step(), [10.0, 8.0, 0.0], 0.003).as_bytes());
        opened.tolerant();
        assert!((opened.volume() - volume).abs() < 2e-3, "{name} opened: {} of {volume}", opened.volume());
        opened.meshes_hold(volume);
        opened.iges_holds(volume);
    }
}

/// A part that opening leaves as its file has it.
#[test]
fn a_part_read_as_its_file_has_it_goes_into_iges_stl_and_3d_pdf() {
    // A 10 x 8 x 6 mm block with one corner written 0.1 mm off.
    let mut part = Part::new("as-filed");
    part.import("step", include_bytes!("data/native-tolerant-vertex.step"));
    part.tolerant();
    part.meshes_hold(480.0);
    part.iges();
    // The same file with a surface beside the block. A surface that closes nothing has no IGES.
    let solid = include_str!("data/native-tolerant-vertex.step");
    let end = "ENDSEC;\nEND-ISO-10303-21;";
    let mut beside = Part::new("as-filed-and-surface");
    let source = solid.replace(end, &format!("{}{end}", crate::surface_import::second_copy()));
    beside.import("step", source.as_bytes());
    let path = beside.dir.join("out.iges");
    let refusal = beside.call("export_iges", json!({ "path": path })).unwrap_err();
    assert!(refusal.starts_with("A surface body"), "{refusal}");
}

/// Two blocks of one file go into one IGES, as they were opened and after one was drilled, when
/// the two are no longer bodies of one file.
#[test]
fn two_bodies_go_into_one_iges() {
    // Two 20 x 25 x 10 mm blocks, one corner of each written 0.003 mm high.
    let source = include_str!("../../../ci/fixtures/import/two-blocks-5um.step");
    let source = off_corner(&off_corner(source, [0.0, 0.0, 10.0], 0.003), [20.005, 0.0, 10.0], 0.003);
    let mut part = Part::new("two");
    part.import("step", source.as_bytes());
    part.tolerant();
    let refusal = part.call("pmi_recognise", json!({})).unwrap_err();
    assert!(refusal.contains("this part has several"), "{refusal}");
    assert!((part.volume() - 10_000.0).abs() < 2e-3, "{}", part.volume());
    part.iges();
    let body = part.state.doc.display_body().unwrap();
    let topology = part.state.doc.kernel().topology(body).unwrap();
    let (top, high) = (part.top(), topology.bbox.max.z);
    let middle = (topology.bbox.min + topology.bbox.max) * 0.5;
    part.ok("hole", json!({ "face": top, "points": [[middle.x, middle.y, high]], "diameter": 1 }));
    part.tolerant();
    let drilled = 10_000.0 - PI * 0.25 * 10.0;
    assert!((part.volume() - drilled).abs() < 2e-3, "{} of {drilled}", part.volume());
    part.iges();
}

/// The feature finder says of the hollowed block that was opened what it says of the same part
/// made here, which is exact.
#[test]
fn the_feature_finder_reads_a_hollow_opened_part() {
    let found = |part: &mut Part| {
        let listed = part.ok("pmi_recognise", json!({}));
        assert!(listed.get("unread_faces").is_none(), "{listed}");
        let mut rows: Vec<String> = listed["features"]
            .as_array()
            .unwrap()
            .iter()
            .map(|feature| {
                let sizes = feature["sizes_mm"].as_object().unwrap().iter();
                let sizes: Vec<_> = sizes.map(|(name, v)| format!("{name} {:.2}", v.as_f64().unwrap())).collect();
                format!("{} {sizes:?} through {}", feature["kind"], feature["through"])
            })
            .collect();
        rows.sort();
        rows
    };
    for open in [true, false] {
        let mut made = Part::new(if open { "made-cup" } else { "made-sealed" });
        let block = json!({ "shape": "rectangle", "center": [0, 0, 0], "width": 20, "height": 16 });
        made.ok("sketch", json!({ "plane": "top", "shapes": [block] }));
        made.ok("extrude", json!({ "sketch": "Sketch1", "depth": 6, "flip": false }));
        made.ok("hole", json!({ "face": made.top(), "points": [[0, 0, 6]], "diameter": 6 }));
        let mut walls = Part::opened(if open { "walls-cup" } else { "walls-sealed" });
        for part in [&mut made, &mut walls] {
            let faces = if open { vec![part.top()] } else { vec![] };
            part.ok("shell", json!({ "open_faces": faces, "thickness": 1 }));
        }
        walls.tolerant();
        let expected = found(&mut made);
        assert!(expected.iter().any(|row| row.starts_with("\"hole\"")), "{expected:?}");
        assert_eq!(found(&mut walls), expected, "hollowed here, open: {open}");
        // The hollow part as a file, opened.
        let mut opened = Part::new(if open { "read-cup" } else { "read-sealed" });
        // A corner this far off its faces is more than opening puts right, so the part is read
        // as its file has it, both of its shells with it.
        opened.import("step", off_corner(&walls.step(), [10.0, 8.0, 0.0], 0.02).as_bytes());
        opened.tolerant();
        assert_eq!(found(&mut opened), expected, "opened hollow, open: {open}");
    }
}

/// A lofted vase with corners 0.003 mm off its faces, hollowed to a wall of 0.8 mm with its
/// curved side open, by the command and by a script. Only the two end plates can be left. It is
/// refused and the part stays as it was, or the plates come out whole, also in the files.
#[test]
fn a_loose_lofted_part_is_hollowed_whole_or_not_at_all() {
    const PLATES: f64 = 832.0;
    soliddraft_app::script::use_engine(env!("CARGO_BIN_EXE_soliddraft-app"));
    let mut refusal: Option<String> = None;
    for way in ["command", "script"] {
        let mut part = Part::new(&format!("loft-{way}"));
        part.import("step", include_bytes!("data/loose-loft.step"));
        let doc = &part.state.doc;
        let faces = doc.kernel().topology(doc.display_body().unwrap()).unwrap().faces;
        let side: Vec<_> = faces.iter().filter(|face| face.surface != SurfaceKind::Plane).collect();
        assert_eq!((faces.len(), side.len()), (3, 1));
        let side = doc.any_face_ref(side[0].id).unwrap().label;
        let before = doc.model().part_json();
        let hollow = json!({ "open_faces": [side], "thickness": 0.8 });
        let made = if way == "command" {
            part.call("shell", hollow).map(drop)
        } else {
            let source = format!("part.shell({hollow});");
            soliddraft_app::script::run(&mut part.state.doc, &source, "").map(drop).map_err(|why| why.to_string())
        };
        if let Err(why) = made {
            // Both name the line first. A script that does not run at all is no refusal of the part.
            let why = why.split_once(": ").expect("the line and the reason").1.to_owned();
            assert_eq!(*refusal.get_or_insert_with(|| why.clone()), why, "{way}");
            assert_eq!(part.state.doc.model().part_json(), before, "{way}: a refusal changes nothing");
            continue;
        }
        assert_eq!(refusal, None, "{way}: made, though the command was refused");
        assert!((part.volume() - PLATES).abs() < 1.0, "{way}: {} of {PLATES}", part.volume());
        part.meshes_hold(PLATES);
        let (step, _) = part.export("step");
        let mut read = Part::new(&format!("loft-{way}-read"));
        read.import("step", &step);
        assert!((read.volume() - PLATES).abs() < 1.0, "{way}: STEP holds {} of {PLATES}", read.volume());
    }
}

/// A cylinder with a spline side, one rim of which its file writes as a sliver of the circle, so
/// two of its faces have no boundary. An IGES file like that is refused. The same solid as STEP
/// opens, says which faces it misses, and gives no mesh, which would have holes.
#[test]
fn a_solid_that_misses_faces_is_no_iges_import_and_gives_no_mesh() {
    let mut part = Part::new("sliver");
    let path = part.dir.join("in.iges");
    std::fs::write(&path, include_bytes!("data/sliver-rim.iges")).unwrap();
    let preview = part.ok("preview_import", json!({ "path": path, "format": "iges" }));
    let refusal = part.call("import_iges", json!({ "path": path, "preview_token": preview["token"] })).unwrap_err();
    assert!(refusal.contains("This IGES file holds a kind of surface or curve that cannot be read"), "{refusal}");
    assert!(part.state.doc.features.is_empty());

    part.import("step", include_bytes!("data/sliver-rim.step"));
    let summary = part.ok("model_summary", json!({}));
    let missing = "Face 1 and Face 2 could not be drawn and are missing from the picture.";
    assert_eq!(summary["features"][0]["not_drawn"], missing, "{summary}");
    let (kernel, body) = (part.state.doc.kernel(), part.state.doc.display_body().unwrap());
    let sampled = kernel.sampled_mesh(body, &Default::default()).unwrap().unwrap();
    assert!(sampled.open.is_some_and(|faces| !faces.is_empty()), "the drawing is open beside the missing faces");
    for (format, file) in [("stl", "out.stl"), ("obj", "out.obj"), ("3mf", "out.3mf"), ("3d_pdf", "out.pdf")] {
        let path = part.dir.join(file);
        let refusal = part.call(&format!("export_{format}"), json!({ "path": path })).unwrap_err();
        assert!(
            refusal.contains("Face 1 and ") && refusal.contains("Face 2 could not be drawn, so a mesh"),
            "{format}: {refusal}"
        );
        assert!(!path.exists(), "{format}");
    }
}

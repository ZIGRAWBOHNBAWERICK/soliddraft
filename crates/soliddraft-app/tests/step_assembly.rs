//! A STEP assembly through the app: opened as part and assembly files, saved, opened
//! again and exported, it keeps its parts, counts, names, numbers, colours and places.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use glam::DVec3;
use serde_json::{Value, json};
use soliddraft_app::app_tools::AppTools;
use soliddraft_app::document::{Command, Document, ExtrudeParams, ProfileKind};
use soliddraft_app::state::AppState;
use soliddraft_assembly::{
    AssemblyDocument, DiskFiles, Flags, KernelSource, MirrorChoice, MirrorPlane, OccurrenceIndex, OpenOptions,
    PatternRule, Placement, StepImport, write_step,
};
use soliddraft_assistant::{Caller, tools::call_checked};
use soliddraft_document::{CacheOnlyStore, DocRef, identify_file};
use soliddraft_kernel_api::{Kernel, StepComponent, StepContent, StepDefinition, StepStructure};
use soliddraft_materials::Srgb;
use soliddraft_model::Document as PartDocument;

const TWO: &[u8] = include_bytes!("../../../ci/fixtures/import/two-blocks-5um.step");

fn kernel() -> Arc<dyn Kernel> {
    soliddraft_app::startup::kernel()
}

fn step_of(name: &str, profile: ProfileKind, depth: f64) -> Vec<u8> {
    let mut doc = Document::new(name, kernel());
    let params = ExtrudeParams { profile, depth, ..Default::default() };
    doc.apply(Command::AddExtrude { params, via_assistant: false }).unwrap();
    doc.model().export(soliddraft_exchange::Format::Step).unwrap().bytes
}

fn part(name: &str, number: &str, step: Vec<u8>, rgb: Option<[u8; 3]>) -> StepDefinition {
    let colour = rgb.map(|c| c.map(|v| f64::from(v) / 255.0));
    StepDefinition { name: name.into(), part_number: number.into(), content: StepContent::Part { step, colour } }
}

fn assembly(name: &str, number: &str, components: Vec<StepComponent>) -> StepDefinition {
    StepDefinition { name: name.into(), part_number: number.into(), content: StepContent::Assembly(components) }
}

/// An instance at `at`, turned a quarter about Z `turns` times.
fn at(name: &str, definition: usize, at: [f64; 3], turns: u8) -> StepComponent {
    let half = f64::from(turns) * std::f64::consts::FRAC_PI_4;
    StepComponent { name: name.into(), definition, translation_mm: at, rotation: [0.0, 0.0, half.sin(), half.cos()] }
}

/// A pin placed eight times, a block twice and a carriage of one block and three pins
/// placed twice, with one part whose geometry cannot be read.
fn rig() -> StepStructure {
    let pin = step_of("Pin", ProfileKind::Circle { diameter: 6.0 }, 20.0);
    let block = step_of("Block", ProfileKind::Rectangle { width: 40.0, height: 20.0 }, 10.0);
    let broken = String::from_utf8(block.clone()).unwrap().replace("PLANE(", "UNKNOWN_SURFACE(").into_bytes();
    let carriage = vec![
        at("Base", 1, [0.0; 3], 0),
        at("Pin:1", 0, [5.0, 5.0, 10.0], 0),
        at("Pin:2", 0, [20.0, 5.0, 10.0], 1),
        at("Pin:3", 0, [35.0, 5.0, 10.0], 0),
    ];
    let top = vec![
        at("Left", 2, [0.0; 3], 0),
        at("Right", 2, [100.0, 0.0, 5.0], 2),
        at("Dowel:1", 0, [0.0, 50.0, 0.0], 0),
        at("Dowel:2", 0, [10.0, 50.0, 0.0], 3),
        at("Spare", 3, [0.0, -50.0, 0.0], 0),
    ];
    StepStructure {
        root: 4,
        definitions: vec![
            part("Pin", "P-100", pin, Some([200, 40, 40])),
            part("Block", "B-7", block, Some([40, 80, 200])),
            assembly("Carriage", "C-1", carriage),
            part("Broken", "X-9", broken, None),
            assembly("Rig", "R-1", top),
        ],
        problems: Vec::new(),
        ..Default::default()
    }
}

/// Everything a round trip keeps, from the root down, the broken part left out.
fn kept(structure: &StepStructure, definition: usize) -> Value {
    let d = &structure.definitions[definition];
    match &d.content {
        StepContent::Part { colour, .. } => {
            let rgb = colour.map(|c| c.map(|v| (v * 255.0).round() as u8));
            json!({ "name": d.name, "number": d.part_number, "colour": rgb })
        }
        StepContent::Assembly(components) => {
            let round = |v: f64| (v * 1e6).round() as i64;
            let mut placed: Vec<Value> = components
                .iter()
                .filter(|c| structure.definitions[c.definition].name != "Broken")
                .map(|c| {
                    // A turn and its negation are the same turn.
                    let sign = if c.rotation[3] < 0.0 { -1.0 } else { 1.0 };
                    json!({
                        "name": c.name,
                        "at": c.translation_mm.map(round),
                        "turn": c.rotation.map(|v| round(sign * v)),
                        "of": kept(structure, c.definition),
                    })
                })
                .collect();
            placed.sort_by_key(|p| p["name"].as_str().map(str::to_owned));
            json!({ "name": d.name, "number": d.part_number, "placed": placed })
        }
    }
}

fn call(state: &mut AppState, name: &str, arguments: Value) -> Value {
    let caller = Caller::Mcp { client: "test".into() };
    let out = call_checked(&mut AppTools { state }, name, arguments, &caller);
    assert!(!out.is_error, "{name}: {}", out.content);
    serde_json::from_str(&out.content).unwrap()
}

fn refused(state: &mut AppState, name: &str, arguments: Value) -> String {
    let caller = Caller::Mcp { client: "test".into() };
    let out = call_checked(&mut AppTools { state }, name, arguments, &caller);
    assert!(out.is_error, "{name}: {}", out.content);
    out.content
}

/// An empty folder of this test's own.
fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("soliddraft-step-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Every file and folder under `dir`, by its path from there.
fn tree(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if path.is_dir() {
            out.extend(tree(&path).into_iter().map(|below| format!("{name}/{below}")));
        }
        out.push(name);
    }
    out.sort();
    out
}

/// A STEP file of `definitions`, the last one the root.
fn composed(definitions: Vec<StepDefinition>) -> Vec<u8> {
    let root = definitions.len() - 1;
    kernel()
        .write_step_structure(&StepStructure { root, definitions, problems: Vec::new(), ..Default::default() })
        .unwrap()
}

fn pin_step() -> Vec<u8> {
    step_of("Pin", ProfileKind::Circle { diameter: 6.0 }, 20.0)
}

/// Imports `source` as `out` without the app.
fn import(source: &[u8], out: &Path) -> Result<PathBuf, String> {
    let import = StepImport::read(kernel(), source)?.ok_or("read as one part")?;
    Ok(import.write(Path::new("source.step"), out, false)?.0)
}

fn options() -> OpenOptions {
    OpenOptions {
        display: Some(Arc::new(KernelSource::new(kernel()))),
        revisions: Some(Arc::new(CacheOnlyStore::new())),
        check_freshness: true,
        ..OpenOptions::default()
    }
}

/// What an export of the assembly at `root` holds: the file read back.
fn exported(root: &Path) -> (StepStructure, String) {
    let mut doc = AssemblyDocument::open(root, options()).unwrap();
    doc.finish_loading();
    // Takes up whatever was saved over a part since the assembly last was.
    doc.rebuild();
    doc.finish_loading();
    let written = write_step(&mut doc, &KernelSource::new(kernel())).unwrap();
    assert_eq!(written.notes, [], "nothing was left out");
    (kernel().read_step_structure(&written.bytes).unwrap(), String::from_utf8(written.bytes).unwrap())
}

/// Each definition's name and product id, sorted.
fn identities(structure: &StepStructure) -> Vec<(String, String)> {
    let mut out: Vec<_> = structure.definitions.iter().map(|d| (d.name.clone(), d.part_number.clone())).collect();
    out.sort();
    out
}

fn same(names: &[&str]) -> Vec<(String, String)> {
    names.iter().map(|n| ((*n).to_owned(), (*n).to_owned())).collect()
}

fn reference(from: &Path, to: &Path) -> DocRef {
    let identity = identify_file(to).unwrap();
    let mut reference = DocRef::new(identity.id, identity.kind, "", identity.revision);
    reference.set_path(from, to);
    reference
}

/// An assembly saved at `path` that places `files` in a row.
fn placing(path: &Path, files: &[&Path]) -> AssemblyDocument {
    let mut doc = AssemblyDocument::new_with("Assembly1", options());
    doc.save(Some(path)).unwrap();
    for (i, file) in files.iter().enumerate() {
        let at = Placement::translation(DVec3::new(60.0 * i as f64, 0.0, 0.0));
        doc.insert(reference(path, file), at).unwrap();
    }
    doc.finish_loading();
    doc.save(None).unwrap();
    doc
}

/// A new part as the app starts one: named Part1 whatever its file is called.
fn new_part(path: &Path, depth: f64) {
    let mut doc = Document::new("Part1", kernel());
    let params = ExtrudeParams { depth, ..Default::default() };
    doc.apply(Command::AddExtrude { params, via_assistant: false }).unwrap();
    doc.model().save(path).unwrap();
}

/// Every part placed, by its file's name, with the corners of its box to a hundredth.
fn places(doc: &AssemblyDocument) -> Vec<(String, [[i64; 3]; 2])> {
    let table = doc.table();
    let round = |v: DVec3| v.to_array().map(|v| (v * 100.0).round() as i64);
    let mut out: Vec<_> = table
        .subtree(OccurrenceIndex::ROOT)
        .into_iter()
        .skip(1)
        .filter(|r| !table.flags(*r).has(Flags::REMOVED) && !table.flags(*r).has(Flags::ASSEMBLY))
        .map(|r| {
            let bounds = table.bounds(r);
            (doc.store().get(table.definition(r)).label.clone(), [round(bounds.min), round(bounds.max)])
        })
        .collect();
    out.sort();
    out
}

/// A sheet metal bracket and a brick, each beside its opposite hand, and a line of four
/// bricks without its third: written as STEP and opened again, every part is where it was
/// and as often.
#[test]
fn mirrored_patterned_and_sheet_metal_parts_come_back_from_step() {
    let dir = folder("joined");
    let (bracket, brick) = (dir.join("bracket.dwprt"), dir.join("brick.dwprt"));
    let mut state = AppState::new(Document::new("Part1", kernel()));
    // A 50 x 40 x 2 plate with its corner at the origin and a 30 mm flange up on +X.
    call(&mut state, "new_part", json!({}));
    let plate = json!({ "shape": "rectangle", "center": [25, 20, 0], "width": 50, "height": 40 });
    call(&mut state, "sketch", json!({ "plane": "top", "shapes": [plate] }));
    call(&mut state, "base_flange", json!({ "sketch": "Sketch1", "thickness": 2, "radius": 2 }));
    let faces = call(&mut state, "feature", json!({ "name": "Base-Flange1" }))["faces"].clone();
    let rim = faces.as_array().unwrap().iter().find(|f| f["normal"] == json!([1.0, 0.0, 0.0])).unwrap();
    let edge = json!({ "between": ["Base-Flange1 · End cap", rim["name"]], "length": 30, "offset": 5, "width": 20 });
    call(&mut state, "edge_flange", edge);
    call(&mut state, "save", json!({ "path": bracket }));
    // A 10 x 6 x 8 block, its corner at the origin.
    call(&mut state, "new_part", json!({}));
    let shape = json!({ "shape": "rectangle", "center": [5, 3, 0], "width": 10, "height": 6 });
    call(&mut state, "sketch", json!({ "plane": "top", "shapes": [shape] }));
    call(&mut state, "extrude", json!({ "sketch": "Sketch1", "depth": 8, "flip": false }));
    call(&mut state, "save", json!({ "path": brick }));

    let root = dir.join("rig.dwasm");
    let mut doc = AssemblyDocument::new_with("Rig", options());
    doc.save(Some(&root)).unwrap();
    let place = |x, y| Placement::translation(DVec3::new(x, y, 0.0));
    let b = doc.insert(reference(&root, &bracket), place(100.0, 0.0)).unwrap();
    let w = doc.insert(reference(&root, &brick), place(20.0, 100.0)).unwrap();
    doc.finish_loading();
    let opposite = MirrorChoice::Opposite { file: None };
    let right = MirrorPlane::datum("right").unwrap();
    let both = [(b, opposite.clone()), (w, opposite)];
    doc.mirror(&right, &both, &Default::default(), &mut DiskFiles).unwrap();
    let line = PatternRule::Linear { direction: [1.0, 0.0, 0.0], spacing: 15.0, count: 4, second: None };
    doc.put_pattern(None, vec![w], line, vec![2]).unwrap();
    doc.finish_loading();
    doc.save(None).unwrap();
    let before = places(&doc);
    let at = |name: &str, low: [i64; 3], high: [i64; 3]| (name.to_owned(), [low, high].map(|c| c.map(|v| v * 100)));
    let mut wanted = vec![
        at("bracket", [100, 0, 0], [150, 40, 30]),
        at("bracket (mirrored)", [-150, 0, 0], [-100, 40, 30]),
        at("brick", [20, 100, 0], [30, 106, 8]),
        at("brick", [35, 100, 0], [45, 106, 8]),
        at("brick", [65, 100, 0], [75, 106, 8]),
        at("brick (mirrored)", [-30, 100, 0], [-20, 106, 8]),
    ];
    wanted.sort();
    assert_eq!(before, wanted);

    let written = write_step(&mut doc, &KernelSource::new(kernel())).unwrap();
    assert_eq!((written.parts, written.occurrences, written.notes), (4, 6, Vec::new()));
    let back = import(&written.bytes, &dir.join("back.dwasm")).unwrap();
    let mut back = AssemblyDocument::open(back, options()).unwrap();
    back.finish_loading();
    assert_eq!(places(&back), before);
    // The flange itself, not only the box, comes back on the mirrored side: both brackets
    // hold as much and their middles are mirror images.
    let source = KernelSource::new(kernel());
    let middle = |name: &str| {
        let part = std::fs::read(dir.join(format!("back.parts/{name}.dwprt"))).unwrap();
        let part = PartDocument::from_bytes(&part, source.kernel().clone()).unwrap();
        let mass = part.kernel().mass_properties(part.body().unwrap()).unwrap();
        (mass.volume, mass.centroid)
    };
    let ((v, c), (mirrored_v, m)) = (middle("bracket"), middle("bracket (mirrored)"));
    assert!((v - mirrored_v).abs() < 1e-3, "{v} {mirrored_v}");
    assert!((c.x + m.x).abs() < 1e-3 && (c.y - m.y).abs() < 1e-3 && (c.z - m.z).abs() < 1e-3, "{c:?} {m:?}");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_export_holds_the_bodies_the_part_has_now() {
    let dir = folder("bodies");
    let source = composed(vec![
        part("Two", "T-2", TWO.to_vec(), None),
        assembly("Top", "T", vec![at("Two:1", 0, [50.0, 0.0, 0.0], 0)]),
    ]);
    let root = import(&source, &dir.join("a.dwasm")).unwrap();
    assert_eq!(exported(&root).1.matches("MANIFOLD_SOLID_BREP(").count(), 2);

    let file = dir.join("a.parts/Two.dwprt");
    let mut doc = PartDocument::from_bytes(&std::fs::read(&file).unwrap(), kernel()).unwrap();
    let first = doc.features()[0].id;
    doc.execute(soliddraft_model::Command::DeleteFeature { id: first }).unwrap();
    doc.save(&file).unwrap();
    assert_eq!(exported(&root).1.matches("MANIFOLD_SOLID_BREP(").count(), 1);

    // A body's product id gives way to a part that has it: "Bracket 1" is a part here, and
    // would also name the first body of "Bracket".
    let (bracket, other) = (dir.join("Bracket.dwprt"), dir.join("Bracket 1.dwprt"));
    let mut two = Document::new("Part1", kernel());
    for body in 0..2 {
        if body > 0 {
            two.new_body();
        }
        two.apply(Command::AddExtrude { params: ExtrudeParams::default(), via_assistant: false }).unwrap();
    }
    two.model().save(&bracket).unwrap();
    new_part(&other, 5.0);
    let rig = dir.join("rig.dwasm");
    placing(&rig, &[&bracket, &other]);
    let mut numbers: Vec<String> = identities(&exported(&rig).0).into_iter().map(|(_, number)| number).collect();
    numbers.sort();
    assert_eq!(numbers, ["Bracket", "Bracket 1", "Bracket 1 2", "Bracket 2", "rig"]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_export_names_what_is_saved_under_another_name_after_its_file() {
    let dir = folder("names");
    let files = ["Part1 left.dwprt", "Part1 right.dwprt", "Part1 2.dwprt"].map(|f| dir.join(f));
    for (i, file) in files.iter().enumerate() {
        new_part(file, 5.0 + i as f64);
    }
    let gripper = dir.join("gripper.dwasm");
    placing(&gripper, &[&files[0], &files[1]]);
    let base = dir.join("base.dwasm");
    placing(&base, &[&files[2]]);
    let machine = dir.join("machine.dwasm");
    placing(&machine, &[&gripper, &base]);
    let named = ["Part1 2", "Part1 left", "Part1 right", "base", "gripper", "machine"];
    assert_eq!(identities(&exported(&machine).0), same(&named));

    // Two imported parts of one name keep it: the number on the second file is the import's.
    let source = composed(vec![
        part("Pin", "P-1", pin_step(), None),
        part("Pin", "P-2", step_of("Pin", ProfileKind::Circle { diameter: 8.0 }, 20.0), None),
        assembly("Pair", "R-1", vec![at("Pin:1", 0, [0.0; 3], 0), at("Pin:2", 1, [30.0, 0.0, 0.0], 0)]),
    ]);
    let root = import(&source, &dir.join("pair.dwasm")).unwrap();
    assert!(dir.join("pair.parts/Pin 2.dwprt").is_file());
    let with = |root: &str, number: &str| {
        let pins = [("Pin", "P-1"), ("Pin", "P-2")];
        let mut all: Vec<(String, String)> =
            pins.into_iter().chain([(root, number)]).map(|(n, p)| (n.to_owned(), p.to_owned())).collect();
        all.sort();
        all
    };
    // The root is still the file the import wrote; under another name it takes that one.
    assert_eq!(identities(&exported(&root).0), with("Pair", "R-1"));
    let renamed = dir.join("renamed.dwasm");
    std::fs::rename(&root, &renamed).unwrap();
    assert_eq!(identities(&exported(&renamed).0), with("renamed", "renamed"));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_export_gives_each_configuration_its_own_part_number() {
    let dir = folder("numbers");
    let file = dir.join("bolt.dwprt");
    new_part(&file, 14.0);
    let mut doc = PartDocument::from_bytes(&std::fs::read(&file).unwrap(), kernel()).unwrap();
    doc.execute(soliddraft_model::Command::AddConfiguration { name: "Long".into() }).unwrap();
    for (row, number) in [("Default", "BOLT-14"), ("Long", "BOLT-28")] {
        let edit = soliddraft_model::configs::Edit::Property {
            configuration: row.into(),
            name: "Part number".into(),
            text: number.into(),
        };
        doc.execute(soliddraft_model::Command::EditParameters { edit }).unwrap();
    }
    doc.save(&file).unwrap();
    let root = dir.join("rig.dwasm");
    let mut rig = placing(&root, &[&file, &file]);
    let second = rig.assembly().components[1].id;
    rig.set_configuration(second, Some("Long")).unwrap();
    rig.finish_loading();
    rig.save(None).unwrap();
    let numbers: Vec<String> = identities(&exported(&root).0).into_iter().map(|(_, number)| number).collect();
    assert_eq!(numbers, ["BOLT-14", "BOLT-28", "rig"]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_import_replaces_an_assembly_only_when_told_to_and_never_another_file() {
    let dir = folder("replace");
    let input = dir.join("model.step");
    let source = composed(vec![
        part("Pin", "P", pin_step(), None),
        assembly("Top", "T", vec![at("Pin:1", 0, [0.0; 3], 0), at("Pin:2", 0, [30.0, 0.0, 0.0], 0)]),
    ]);
    std::fs::write(&input, &source).unwrap();
    let mut state = AppState::new(Document::new("Part1", kernel()));
    let why = refused(&mut state, "import_step_assembly", json!({ "path": input, "out": input, "replace": true }));
    assert!(why.contains("must end in .dwasm"), "{why}");
    assert_eq!(std::fs::read(&input).unwrap(), source);

    let out = dir.join("a.dwasm");
    std::fs::write(&out, b"mine").unwrap();
    let why = refused(&mut state, "import_step_assembly", json!({ "path": input, "out": out }));
    assert!(why.contains("already exists"), "{why}");
    assert_eq!(
        (std::fs::read(&out).unwrap(), tree(&dir)),
        (b"mine".to_vec(), vec!["a.dwasm".into(), "model.step".into()])
    );
    call(&mut state, "import_step_assembly", json!({ "path": input, "out": out, "replace": true }));
    assert_ne!(std::fs::read(&out).unwrap(), b"mine");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_long_or_reserved_product_name_becomes_a_file_name() {
    let dir = folder("long");
    let long = "\u{9f7f}".repeat(90);
    let source = composed(vec![
        part(&long, "L", pin_step(), None),
        part("CON", "C", pin_step(), None),
        assembly("Top", "T", vec![at("a", 0, [0.0; 3], 0), at("b", 1, [30.0, 0.0, 0.0], 0)]),
    ]);
    let root = import(&source, &dir.join("a.dwasm")).unwrap();
    let cut = format!("a.parts/{}.dwprt", "\u{9f7f}".repeat(40));
    assert_eq!(tree(&dir), ["a.dwasm", "a.parts", "a.parts/_CON.dwprt", &cut]);
    let names = identities(&exported(&root).0);
    assert!(names.contains(&("CON".into(), "C".into())), "{names:?}");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_import_that_cannot_be_written_leaves_nothing() {
    let dir = folder("half");
    let source = composed(vec![
        part("Pin", "P", pin_step(), None),
        assembly("Top", "T", vec![at("Pin:1", 0, [0.0; 3], 0), at("Pin:2", 0, [30.0, 0.0, 0.0], 0)]),
    ]);
    // A folder stands where the root file goes.
    std::fs::create_dir(dir.join("b.dwasm")).unwrap();
    let read = || StepImport::read(kernel(), &source).unwrap().unwrap();
    let why = read().write(Path::new("source.step"), &dir.join("b.dwasm"), true).map(|_| ()).unwrap_err();
    assert!(why.starts_with("cannot write"), "{why}");
    assert_eq!(tree(&dir), ["b.dwasm"]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_part_wrapped_in_an_assembly_where_it_lies_opens_as_a_part() {
    let wrapped = |x: f64| {
        composed(vec![
            part("Pin", "P", pin_step(), None),
            assembly("Wrap", "W", vec![at("Pin:1", 0, [x, 0.0, 0.0], 0)]),
        ])
    };
    let opens_as_assembly = |source: Vec<u8>| StepImport::read(kernel(), &source).unwrap().is_some();
    assert!(!opens_as_assembly(wrapped(0.0)));
    assert!(opens_as_assembly(wrapped(10.0)));
}

/// A file that places a part twice and is imported into one part has both, each where it is placed,
/// and so has the part saved and opened again.
#[test]
fn a_part_placed_twice_is_imported_as_two_bodies_in_their_places() {
    let dir = std::env::temp_dir().join(format!("soliddraft-step-twice-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let pair = vec![at("Pin:1", 0, [0.0; 3], 0), at("Pin:2", 0, [50.0, 0.0, 7.0], 1)];
    let source = dir.join("pair.step");
    std::fs::write(&source, composed(vec![part("Pin", "P", pin_step(), None), assembly("Pair", "A", pair)])).unwrap();
    let mut state = AppState::new(Document::new("Pair", kernel()));
    let preview = call(&mut state, "preview_import", json!({ "path": source, "format": "step" }));
    call(&mut state, "import_step", json!({ "path": source, "preview_token": preview["token"] }));
    let apart = |doc: &PartDocument| {
        let middle = |body| doc.kernel().mass_properties(body).unwrap().centroid;
        let mut middles: Vec<_> = doc.live_bodies().into_iter().map(|(_, body)| middle(body)).collect();
        middles.sort_by(|a, b| a.x.total_cmp(&b.x));
        let [first, second] = middles[..] else { panic!("two pins, not {middles:?}") };
        second - first
    };
    let placed = soliddraft_kernel_api::Vec3::new(50.0, 0.0, 7.0);
    assert!((apart(state.doc.model()) - placed).length() < 1e-6, "{:?}", apart(state.doc.model()));
    let saved = PartDocument::from_bytes(&state.doc.model().to_bytes().unwrap(), kernel()).unwrap();
    assert!((apart(&saved) - placed).length() < 1e-6, "{:?}", apart(&saved));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_step_assembly_keeps_its_structure_through_open_save_and_export() {
    let dir = std::env::temp_dir().join(format!("soliddraft-step-assembly-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let source = rig();
    let input = dir.join("rig-in.step");
    std::fs::write(&input, kernel().write_step_structure(&source).unwrap()).unwrap();

    let mut state = AppState::new(Document::new("Part1", kernel()));
    let saved = dir.join("rig.dwasm");
    let opened = call(&mut state, "import_step_assembly", json!({ "path": input, "out": saved }));
    assert_eq!((&opened["parts"], &opened["occurrences"]), (&json!(2), &json!(10)), "{opened}");
    let problems = opened["problems"].as_array().unwrap();
    assert!(problems.iter().any(|p| p == "Broken: this part could not be read and was left out"), "{opened}");
    let mut files: Vec<String> = std::fs::read_dir(dir.join("rig.parts"))
        .unwrap()
        .map(|f| f.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    files.sort();
    assert_eq!(files, ["Block.dwprt", "Carriage.dwasm", "Pin.dwprt"], "one file for each distinct definition");

    // A fresh window opens what was saved, and exports it.
    let mut state = AppState::new(Document::new("Part1", kernel()));
    call(&mut state, "open", json!({ "path": saved }));
    assert!(state.assembly.session.as_ref().unwrap().doc.assembly().mates.is_empty());
    let output = dir.join("rig-out.step");
    let written = call(&mut state, "assembly_export_step", json!({ "path": output }));
    assert_eq!((&written["problems"], &written["occurrences"]), (&json!([]), &json!(10)), "{written}");
    let back = kernel().read_step_structure(&std::fs::read(&output).unwrap()).unwrap();
    assert_eq!(back.definitions.len(), 4, "each shared part and subassembly is written once");
    assert_eq!(kept(&back, back.root), kept(&source, source.root));
    std::fs::remove_dir_all(dir).unwrap();
}

/// The first entity whose record starts with `kind`.
fn entity_id(file: &str, kind: &str) -> String {
    file.lines()
        .find_map(|line| {
            let (id, record) = line.split_once('=')?;
            record.starts_with(kind).then(|| id.to_owned())
        })
        .unwrap_or_else(|| panic!("no {kind} in {file}"))
}

/// The first entity whose record contains `kind`.
fn entity_with(file: &str, kind: &str) -> String {
    file.lines()
        .find_map(|line| {
            let (id, record) = line.split_once('=')?;
            record.contains(kind).then(|| id.to_owned())
        })
        .unwrap_or_else(|| panic!("no {kind} in {file}"))
}

/// A pin's STEP file with a second product that places it by mapped items: once rigidly in a
/// metre context, once mirrored and once scaled.
fn mapped_assembly(pin: &[u8]) -> Vec<u8> {
    let file = std::str::from_utf8(pin).unwrap();
    let representation = entity_id(file, "ADVANCED_BREP_SHAPE_REPRESENTATION(");
    let origin = entity_id(file, "AXIS2_PLACEMENT_3D(");
    let context = entity_id(file, "PRODUCT_CONTEXT(");
    let definition = entity_id(file, "PRODUCT_DEFINITION_CONTEXT(");
    let added = format!(
        "#9000=(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT($,.METRE.));
#9001=(GEOMETRIC_REPRESENTATION_CONTEXT(3)GLOBAL_UNIT_ASSIGNED_CONTEXT((#9000))REPRESENTATION_CONTEXT('',''));
#9002=CARTESIAN_POINT('',(0.1,0.,0.));
#9003=DIRECTION('',(1.,0.,0.));
#9004=DIRECTION('',(0.,-1.,0.));
#9005=DIRECTION('',(0.,0.,1.));
#9006=AXIS2_PLACEMENT_3D('',#9002,#9003,#9005);
#9007=REPRESENTATION_MAP({origin},{representation});
#9008=MAPPED_ITEM('placed',#9007,#9006);
#9009=CARTESIAN_TRANSFORMATION_OPERATOR_3D('','','',$,$,#9002,-1.,$);
#9010=MAPPED_ITEM('mirrored',#9007,#9009);
#9011=CARTESIAN_TRANSFORMATION_OPERATOR_3D('','','',$,$,#9002,2.,$);
#9012=MAPPED_ITEM('scaled',#9007,#9011);
#9013=SHAPE_REPRESENTATION('',(#9008,#9010,#9012),#9001);
#9014=PRODUCT('TOP-1','Mapped top','',({context}));
#9015=PRODUCT_DEFINITION_FORMATION('','',#9014);
#9016=PRODUCT_DEFINITION('design','',#9015,{definition});
#9017=PRODUCT_DEFINITION_SHAPE('','',#9016);
#9018=SHAPE_DEFINITION_REPRESENTATION(#9017,#9013);
"
    );
    let at = file.rfind("ENDSEC;").expect("an ENDSEC");
    let mut out = String::with_capacity(file.len() + added.len());
    out.push_str(&file[..at]);
    out.push_str(&added);
    out.push_str(&file[at..]);
    out.into_bytes()
}

/// The STEP file with one surface colour painted on its solid.
fn painted_step(step: Vec<u8>, [r, g, b]: [u8; 3]) -> Vec<u8> {
    let file = String::from_utf8(step).unwrap();
    let solid = entity_id(&file, "MANIFOLD_SOLID_BREP(");
    let context = entity_with(&file, "GEOMETRIC_REPRESENTATION_CONTEXT(3)");
    let [rf, gf, bf] = [r, g, b].map(|v| f64::from(v) / 255.0);
    let added = format!(
        "#9100=COLOUR_RGB('',{rf},{gf},{bf});
#9101=FILL_AREA_STYLE_COLOUR('',#9100);
#9102=FILL_AREA_STYLE('',(#9101));
#9103=SURFACE_STYLE_FILL_AREA(#9102);
#9104=SURFACE_SIDE_STYLE('',(#9103));
#9105=SURFACE_STYLE_USAGE(.BOTH.,#9104);
#9106=PRESENTATION_STYLE_ASSIGNMENT((#9105));
#9107=STYLED_ITEM('',(#9106),{solid});
#9108=MECHANICAL_DESIGN_GEOMETRIC_PRESENTATION_REPRESENTATION('',(#9107),{context});
"
    );
    let at = file.rfind("ENDSEC;").expect("an ENDSEC");
    format!("{}{}{}", &file[..at], added, &file[at..]).into_bytes()
}

/// A pin whose circle is off the origin, coloured, extruded 40 mm up: its middle is
/// (10, 0, 20) and a mirror or scale of it is not symmetric.
fn offset_pin_step() -> Vec<u8> {
    let mut state = AppState::new(Document::new("Part1", kernel()));
    call(&mut state, "new_part", json!({}));
    let circle = json!({ "shape": "circle", "center": [10, 0, 0], "diameter": 6 });
    call(&mut state, "sketch", json!({ "plane": "top", "shapes": [circle] }));
    call(&mut state, "extrude", json!({ "sketch": "Sketch1", "depth": 40, "flip": false }));
    let raw = state.doc.model().export(soliddraft_exchange::Format::Step).unwrap().bytes;
    painted_step(raw, [200, 40, 40])
}

fn near(a: [f64; 3], b: [f64; 3]) -> bool {
    a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-3)
}

/// The product definition of the assembly named `name` in a STEP file.
fn product_definition_of(text: &str, name: &str) -> String {
    let product = text
        .lines()
        .find_map(|line| {
            let (id, record) = line.split_once('=')?;
            record.starts_with("PRODUCT(").then_some(id).filter(|_| record.contains(&format!("'{name}'")))
        })
        .expect("the product");
    let formation = text
        .lines()
        .find_map(|line| {
            let (id, record) = line.split_once('=')?;
            (record.starts_with("PRODUCT_DEFINITION_FORMATION") && record.contains(product)).then_some(id)
        })
        .expect("the product definition formation");
    text.lines()
        .find_map(|line| {
            let (id, record) = line.split_once('=')?;
            (record.starts_with("PRODUCT_DEFINITION(") && record.contains(formation)).then_some(id.to_owned())
        })
        .expect("the product definition")
}

/// Adds notes, a standard, a size and a geometric tolerance belonging to the assembly
/// itself to a STEP assembly.
fn with_root_pmi(source: Vec<u8>) -> Vec<u8> {
    let text = String::from_utf8(source).unwrap();
    let pd = product_definition_of(&text, "Root");
    let unit =
        entity_with(&text, "LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.)").trim_start_matches('#').to_owned();
    let context = entity_with(&text, "GEOMETRIC_REPRESENTATION_CONTEXT(3)").trim_start_matches('#').to_owned();
    let max = text
        .lines()
        .filter_map(|line| {
            let (id, _) = line.split_once('=')?;
            id.strip_prefix('#')?.trim().parse::<u64>().ok()
        })
        .max()
        .unwrap();
    let n = max + 10;
    let mut added = String::new();
    added.push_str(&format!(
        "#{p}=PRODUCT_DEFINITION_SHAPE('','Root shape',{pd});\n\
         #{a}=SHAPE_ASPECT('','',#{p},.T.);\n\
         #{d}=DIMENSIONAL_SIZE(#{a},'diameter');\n\
         #{m}=(LENGTH_MEASURE_WITH_UNIT()MEASURE_REPRESENTATION_ITEM()MEASURE_WITH_UNIT(POSITIVE_LENGTH_MEASURE(24.),#{unit})REPRESENTATION_ITEM('nominal value'));\n\
         #{r}=SHAPE_DIMENSION_REPRESENTATION('',(#{m}),#{context});\n\
         #{dcr}=DIMENSIONAL_CHARACTERISTIC_REPRESENTATION(#{d},#{r});\n\
         #{fit}=LIMITS_AND_FITS('H','hole','7','');\n\
         #{pm}=PLUS_MINUS_TOLERANCE(#{fit},#{d});\n\
         #{id}=ID_ATTRIBUTE('Mounting bore',#{d});\n\
         #{gm}=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(0.02),#{unit});\n\
         #{gt}=FLATNESS_TOLERANCE('Flatness.1','',#{gm},#{a});\n\
         #{id2}=ID_ATTRIBUTE('Seat flatness',#{gt});\n\
         #{posm}=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(0.05),#{unit});\n\
         #{ds}=DATUM_SYSTEM('A|B|C','',#{p},.F.,());\n\
         #{pt}=(GEOMETRIC_TOLERANCE('Position.1','',#{posm},#{a})GEOMETRIC_TOLERANCE_WITH_DATUM_REFERENCE((#{ds}))POSITION_TOLERANCE());\n\
         #{id3}=ID_ATTRIBUTE('Bore position',#{pt});\n",
        p = n,
        a = n + 1,
        d = n + 2,
        m = n + 3,
        r = n + 4,
        dcr = n + 5,
        fit = n + 6,
        pm = n + 7,
        id = n + 8,
        gm = n + 9,
        gt = n + 10,
        id2 = n + 11,
        posm = n + 12,
        ds = n + 13,
        pt = n + 14,
        id3 = n + 15,
    ));
    let base = n + 20;
    added.push_str(&format!(
        "#{app}=APPLICATION_CONTEXT('geometrical dimensioning and tolerancing representation');\n\
         #{dt}=DOCUMENT_TYPE('configuration controlled document version');\n\
         #{doc}=DOCUMENT('ASME Y14.5-2018','Geometrical tolerancing','',#{dt});\n\
         #{role}=PRODUCT_DEFINITION_CONTEXT_ROLE('additional context','');\n\
         #{ctx}=PRODUCT_DEFINITION_CONTEXT('',#{app},'design');\n\
         #{assoc}=PRODUCT_DEFINITION_CONTEXT_ASSOCIATION({pd},#{ctx},#{role});\n\
         #{ref}=APPLIED_DOCUMENT_REFERENCE(#{doc},'',(#{ctx}));\n",
        app = base,
        dt = base + 1,
        doc = base + 2,
        role = base + 3,
        ctx = base + 4,
        assoc = base + 5,
        ref = base + 6,
    ));
    let mut next = base + 10;
    for (label, value) in [
        ("general tolerance", "ISO 2768-mK"),
        ("material", "Aluminium 6061-T6"),
        ("note 1", "Assembly note: deburr all edges and check the fit"),
    ] {
        added.push_str(&format!(
            "#{p}=PROPERTY_DEFINITION('{label}','user defined attribute',{pd});\n\
             #{r}=REPRESENTATION('',(#{item}),#{context});\n\
             #{item}=DESCRIPTIVE_REPRESENTATION_ITEM('{label}','{value}');\n\
             #{gp}=GENERAL_PROPERTY('{label}','{label}','user defined attribute');\n\
             #{gpa}=GENERAL_PROPERTY_ASSOCIATION('','',#{gp},#{p});\n\
             #{pdr}=PROPERTY_DEFINITION_REPRESENTATION(#{p},#{r});\n",
            p = next,
            r = next + 1,
            item = next + 2,
            gp = next + 3,
            gpa = next + 4,
            pdr = next + 5,
        ));
        next += 10;
    }
    let at = text.rfind("ENDSEC;").unwrap();
    format!("{}{}{}", &text[..at], added, &text[at..]).into_bytes()
}

#[test]
fn a_step_assembly_imports_mirrored_and_scaled_copies() {
    let dir = folder("mapped");
    let input = dir.join("mapped.step");
    std::fs::write(&input, mapped_assembly(&offset_pin_step())).unwrap();
    let mut state = AppState::new(Document::new("Part1", kernel()));
    let out = dir.join("mapped.dwasm");
    let opened = call(&mut state, "import_step_assembly", json!({ "path": input, "out": out }));
    assert_eq!(&opened["problems"], &json!([]), "{opened}");
    assert_eq!(&opened["parts"], &json!(3), "{opened}");
    assert_eq!(&opened["occurrences"], &json!(3), "{opened}");
    let parts_dir = dir.join("mapped.parts");
    let mut files: Vec<String> =
        std::fs::read_dir(&parts_dir).unwrap().map(|f| f.unwrap().file_name().to_string_lossy().into_owned()).collect();
    files.sort();
    assert_eq!(files, ["Part1 (mirrored).dwprt", "Part1 (scale 2).dwprt", "Part1.dwprt"], "{opened}");

    // Each copy is its own part: the mirror is the mirror of the pin, the scaled copy has
    // its true size, and each keeps the pin's colour.
    let volume = std::f64::consts::PI * 9.0 * 40.0;
    let read_part = |name: &str| {
        let bytes = std::fs::read(parts_dir.join(format!("{name}.dwprt"))).unwrap();
        let doc = PartDocument::from_bytes(&bytes, kernel()).unwrap();
        let body = doc.live_bodies()[0].1;
        let mass = doc.kernel().mass_properties(body).unwrap();
        let colour = doc.part_appearance(None).base_color;
        ((mass.volume, [mass.centroid.x, mass.centroid.y, mass.centroid.z]), colour)
    };
    for (name, wanted_volume, wanted_middle) in [
        ("Part1", volume, [10.0, 0.0, 20.0]),
        ("Part1 (mirrored)", volume, [-10.0, 0.0, 20.0]),
        ("Part1 (scale 2)", 8.0 * volume, [20.0, 0.0, 40.0]),
    ] {
        let ((got_volume, middle), colour) = read_part(name);
        assert!((got_volume - wanted_volume).abs() < 1e-2, "{name}: {got_volume} not {wanted_volume}");
        assert!(near(middle, wanted_middle), "{name}: {middle:?} not {wanted_middle:?}");
        assert_eq!(colour, Srgb::new(200, 40, 40), "{name}: {colour:?}");
    }

    // The three occurrences stand where the file puts them, with the names it gives them.
    let places = |doc: &AssemblyDocument| {
        let truth = doc.assembly();
        let mut out: Vec<(String, String, [f64; 3], [f64; 4])> = truth
            .components
            .iter()
            .map(|c| {
                let source = truth.source(c.source).expect("a source");
                let file = source.document.path.rsplit('/').next().unwrap_or_default().to_owned();
                (
                    c.name.clone().unwrap_or_default(),
                    file,
                    c.placement.translation.to_array(),
                    c.placement.rotation.to_array(),
                )
            })
            .collect();
        out.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
        out
    };
    let mut doc = AssemblyDocument::open(&out, options()).unwrap();
    doc.finish_loading();
    let half = std::f64::consts::FRAC_1_SQRT_2;
    let expected: Vec<(String, String, [f64; 3], [f64; 4])> = vec![
        ("mirrored".into(), "Part1 (mirrored).dwprt".into(), [100.0, 0.0, 0.0], [1.0, 0.0, 0.0, 0.0]),
        ("placed".into(), "Part1.dwprt".into(), [100.0, 0.0, 0.0], [half, 0.0, half, 0.0]),
        ("scaled".into(), "Part1 (scale 2).dwprt".into(), [100.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0]),
    ];
    let got = places(&doc);
    assert_eq!(got.len(), expected.len(), "{got:?}");
    for (have, want) in got.iter().zip(&expected) {
        assert_eq!(&have.0, &want.0, "{got:?}");
        assert_eq!(&have.1, &want.1, "{got:?}");
        assert!(near(have.2, want.2), "{} at {:?}, wanted {:?}", have.0, have.2, want.2);
        let same_turn = have.3.iter().zip(&want.3).all(|(a, b)| (a - b).abs() < 1e-6)
            || have.3.iter().zip(&want.3).all(|(a, b)| (a + b).abs() < 1e-6);
        assert!(same_turn, "{} turn {:?}, wanted {:?}", have.0, have.3, want.3);
    }

    // Saved and opened again, then written back to STEP with the same structure.
    call(&mut state, "assembly_save", json!({ "path": out }));
    let step = dir.join("out.step");
    let written = call(&mut state, "assembly_export_step", json!({ "path": step }));
    assert_eq!(&written["problems"], &json!([]), "{written}");
    let structure = kernel().read_step_structure(&std::fs::read(&step).unwrap()).unwrap();
    let root = &structure.definitions[structure.root];
    let StepContent::Assembly(components) = &root.content else { panic!("the root is not an assembly") };
    let mut names: Vec<String> = components.iter().map(|c| structure.definitions[c.definition].name.clone()).collect();
    names.sort();
    assert_eq!(names, ["Part1", "Part1 (mirrored)", "Part1 (scale 2)"], "{names:?}");
    let mut placed: Vec<String> = components.iter().map(|c| c.name.clone()).collect();
    placed.sort();
    assert_eq!(placed, ["mirrored", "placed", "scaled"], "{placed:?}");

    let back = dir.join("back.dwasm");
    call(&mut state, "import_step_assembly", json!({ "path": step, "out": back }));
    let mut again = AssemblyDocument::open(&back, options()).unwrap();
    again.finish_loading();
    let got = places(&again);
    assert_eq!(got.len(), expected.len(), "{got:?}");
    for (have, want) in got.iter().zip(&expected) {
        assert_eq!(&have.0, &want.0, "{got:?}");
        assert_eq!(&have.1, &want.1, "{got:?}");
        assert!(near(have.2, want.2), "{} at {:?}, wanted {:?}", have.0, have.2, want.2);
        let same_turn = have.3.iter().zip(&want.3).all(|(a, b)| (a - b).abs() < 1e-6)
            || have.3.iter().zip(&want.3).all(|(a, b)| (a + b).abs() < 1e-6);
        assert!(same_turn, "{} turn {:?}, wanted {:?}", have.0, have.3, want.3);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn assembly_level_pmi_is_read_shown_saved_and_exported() {
    let dir = folder("assembly-pmi");
    let source = with_root_pmi(composed(vec![
        part("Pin", "P-1", pin_step(), Some([200, 40, 40])),
        assembly("Root", "R-1", vec![at("Pin:1", 0, [20.0, 0.0, 0.0], 0)]),
    ]));
    let input = dir.join("root.step");
    std::fs::write(&input, &source).unwrap();
    let out = dir.join("root.dwasm");
    let mut state = AppState::new(Document::new("Part1", kernel()));
    let opened = call(&mut state, "import_step_assembly", json!({ "path": input, "out": out }));
    let pmi = &opened["assembly"]["pmi"];
    assert_eq!(pmi["notes"]["standard"], "asme_y14_5_2018", "{pmi}");
    assert_eq!(pmi["notes"]["general_tolerance"], "ISO 2768-mK", "{pmi}");
    assert_eq!(pmi["notes"]["material"], "Aluminium 6061-T6", "{pmi}");
    assert_eq!(pmi["notes"]["notes"], json!(["Assembly note: deburr all edges and check the fit"]), "{pmi}");
    let items = pmi["items"].as_array().unwrap();
    assert_eq!(items.len(), 3, "{pmi}");
    let bore = items.iter().find(|i| i["name"] == "Mounting bore").expect("the bore");
    assert_eq!(
        (bore["kind"].as_str(), bore["nominal_mm"].as_f64(), bore["tolerance"].as_str()),
        (Some("size"), Some(24.0), Some("H7")),
        "{bore}"
    );
    let flat = items.iter().find(|i| i["name"] == "Seat flatness").expect("the flatness");
    assert_eq!(
        (flat["kind"].as_str(), flat["characteristic"].as_str(), flat["tolerance"].as_str()),
        (Some("tolerance"), Some("flatness"), Some("0.02")),
        "{flat}"
    );
    let position = items.iter().find(|i| i["name"] == "Bore position").expect("the position");
    assert_eq!(
        (position["characteristic"].as_str(), position["tolerance"].as_str(), &position["datums"]),
        (Some("position"), Some("0.05"), &json!(["A", "B", "C"])),
        "{position}"
    );

    // The open assembly's PMI pane lists the same notes.
    call(&mut state, "show_assembly", json!({}));
    let listed = call(&mut state, "pmi_list", json!({}));
    assert_eq!(listed["notes"], opened["assembly"]["pmi"]["notes"], "{listed}");

    // Saved and opened again, the notes and items stay on the assembly.
    let mut reopened = AppState::new(Document::new("Part1", kernel()));
    call(&mut reopened, "open", json!({ "path": out }));
    let summary = call(&mut reopened, "model_summary", json!({}));
    let pmi = &summary["assembly"]["pmi"];
    assert_eq!(pmi["notes"]["notes"], json!(["Assembly note: deburr all edges and check the fit"]), "{summary}");
    assert_eq!(pmi["items"].as_array().unwrap().len(), 3, "{summary}");

    // Export writes them back on the assembly product, and importing that file keeps them.
    let exported = dir.join("out.step");
    call(&mut reopened, "assembly_export_step", json!({ "path": exported }));
    let text = String::from_utf8(std::fs::read(&exported).unwrap()).unwrap();
    assert!(text.contains("Assembly note: deburr all edges and check the fit"), "the note is written");
    assert!(text.contains("Mounting bore") && text.contains("Seat flatness"), "the items are written");
    let again = dir.join("again.dwasm");
    let mut fresh = AppState::new(Document::new("Part1", kernel()));
    let back = call(&mut fresh, "import_step_assembly", json!({ "path": exported, "out": again }));
    let back_pmi = &back["assembly"]["pmi"];
    assert_eq!(back_pmi["notes"]["notes"], json!(["Assembly note: deburr all edges and check the fit"]), "{back_pmi}");
    assert_eq!(back_pmi["notes"]["general_tolerance"], "ISO 2768-mK", "{back_pmi}");
    let back_items = back_pmi["items"].as_array().unwrap();
    let bore = back_items.iter().find(|i| i["name"] == "Mounting bore").expect("the bore comes back");
    assert_eq!((bore["nominal_mm"].as_f64(), bore["tolerance"].as_str()), (Some(24.0), Some("H7")), "{bore}");
    let flat = back_items.iter().find(|i| i["name"] == "Seat flatness").expect("the flatness comes back");
    assert_eq!(
        (flat["characteristic"].as_str(), flat["tolerance"].as_str()),
        (Some("flatness"), Some("0.02")),
        "{flat}"
    );
    let position = back_items.iter().find(|i| i["name"] == "Bore position").expect("the position comes back");
    assert_eq!(
        (position["characteristic"].as_str(), position["tolerance"].as_str(), &position["datums"]),
        (Some("position"), Some("0.05"), &json!(["A", "B", "C"])),
        "{position}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

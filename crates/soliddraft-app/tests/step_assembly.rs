//! A STEP assembly through the app: opened as part and assembly files, saved, opened
//! again and exported, it keeps its parts, counts, names, numbers, colours and places.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use glam::DVec3;
use serde_json::{Value, json};
use soliddraft_app::app_tools::AppTools;
use soliddraft_app::document::{Command, Document, ExtrudeParams, ProfileKind};
use soliddraft_app::state::AppState;
use soliddraft_assembly::{AssemblyDocument, KernelSource, OpenOptions, Placement, StepImport, write_step};
use soliddraft_assistant::{Caller, tools::call_checked};
use soliddraft_document::{CacheOnlyStore, DocRef, identify_file};
use soliddraft_kernel_api::{Kernel, StepComponent, StepContent, StepDefinition, StepStructure};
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
    kernel().write_step_structure(&StepStructure { root, definitions, problems: Vec::new() }).unwrap()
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
fn an_import_that_cannot_be_written_or_is_stopped_leaves_nothing() {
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
    // Stopped at the last moment, before the root file.
    let stop = read().write_with(Path::new("source.step"), &dir.join("c.dwasm"), false, &|file| file.is_some());
    assert_eq!(stop.map(|_| ()).unwrap_err(), "Nothing was imported");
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

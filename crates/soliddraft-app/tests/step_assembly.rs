//! A STEP assembly through the app: opened as part and assembly files, saved, opened
//! again and exported, it keeps its parts, counts, names, numbers, colours and places.

use std::sync::Arc;

use serde_json::{Value, json};
use soliddraft_app::app_tools::AppTools;
use soliddraft_app::document::{Command, Document, ExtrudeParams, ProfileKind};
use soliddraft_app::state::AppState;
use soliddraft_assistant::{Caller, tools::call_checked};
use soliddraft_kernel_api::{Kernel, StepComponent, StepContent, StepDefinition, StepStructure};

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

//! How long an assembly takes to use, in the real window: opening, orbiting, selecting,
//! dragging, solving, configurations, cuts, checks, reports, drawings, saving and undo, on
//! the 201-part assembly of ci/scenarios/assembly-200.json, on one of 1,000 parts made here
//! from its parts, and on the public scenes in ci/fixtures.
//!
//! It measures, so it is ignored in the ordinary suite and wants a release build:
//!
//!     cargo test --release -p soliddraft-app --test suite assembly_speed:: -- --ignored --nocapture
//!
//! SPEED_OUT names a folder for the times (times.json), what each operation answered
//! (answers.json, the same bytes from two builds that agree) and the assemblies themselves.
//! SPEED_DRAW=1 also draws every frame on the GPU. SPEED_ONLY="clash,save" times only the steps
//! whose names hold one of those words. docs/assemblies.md holds the results.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use egui::vec2;
use egui_kittest::Harness;
use glam::{DQuat, DVec3};
use serde_json::{Value, json};
use soliddraft_app::app::{Automation, SolidDraftApp};
use soliddraft_app::app_tools::AppTools;
use soliddraft_app::assembly::{AssemblyAction, AssemblySession};
use soliddraft_app::state::{AppAction, AppState};
use soliddraft_app::timeline::TimelineAction;
use soliddraft_assembly::{OccurrencePath, Placement, Pull};
use soliddraft_assistant::Caller;
use soliddraft_assistant::tools::call_checked;

type App = Harness<'static, SolidDraftApp>;

const REPEATS: usize = 5;

fn call(state: &mut AppState, name: &str, input: Value) -> Result<Value, String> {
    let out = call_checked(&mut AppTools { state }, name, input, &Caller::Mcp { client: "speed".into() });
    if out.is_error { Err(out.content) } else { Ok(serde_json::from_str(&out.content).unwrap_or(Value::Null)) }
}

fn tool(state: &mut AppState, name: &str, input: Value) -> Value {
    call(state, name, input.clone()).unwrap_or_else(|e| panic!("{name} {input}: {e}"))
}

fn session(h: &mut App) -> &mut AssemblySession {
    h.state_mut().state.assembly.session.as_mut().expect("an open assembly")
}

/// A field of /proc/self/status in MiB.
fn memory(field: &str) -> f64 {
    let text = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let line = text.lines().find(|l| l.starts_with(field)).unwrap_or_default();
    line.split_whitespace().nth(1).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0) / 1024.0
}

struct Speed {
    h: App,
    out: PathBuf,
    assembly: String,
    times: Vec<Value>,
    answers: serde_json::Map<String, Value>,
}

impl Speed {
    fn state(&mut self) -> &mut AppState {
        &mut self.h.state_mut().state
    }

    fn frame(&mut self) -> f64 {
        let t = Instant::now();
        self.h.step();
        t.elapsed().as_secs_f64() * 1e3
    }

    /// Runs one operation REPEATS times, undoing between runs with `back`, and keeps every
    /// time, the frame after it and the most memory it held.
    fn time(
        &mut self,
        step: &str,
        repeats: usize,
        mut run: impl FnMut(&mut Speed, usize) -> Result<Value, String>,
        mut back: impl FnMut(&mut Speed),
    ) {
        let only = std::env::var("SPEED_ONLY").unwrap_or_default();
        if !only.is_empty() && !only.split(',').any(|word| step.contains(word)) {
            return;
        }
        let (mut ms, mut frames, mut answer) = (Vec::new(), Vec::new(), Value::Null);
        let _ = std::fs::write("/proc/self/clear_refs", "5");
        for i in 0..repeats {
            let t = Instant::now();
            let said = run(self, i);
            ms.push(t.elapsed().as_secs_f64() * 1e3);
            frames.push(self.frame());
            answer = said.unwrap_or_else(|e| {
                eprintln!("{} {step} was refused: {e}", self.assembly);
                json!({ "refused": e })
            });
            back(self);
            self.h.run_steps(2);
        }
        self.note(step, ms, json!({ "frame_after": frames }));
        self.answers.insert(format!("{}/{step}", self.assembly), answer);
    }

    /// Writes what is known so far, so a run that is stopped leaves what it measured.
    fn keep(&self) {
        let times = serde_json::to_string_pretty(&self.times).unwrap();
        std::fs::write(self.out.join("times.json"), times).unwrap();
        // What each operation answered, without the folder it ran in.
        let answers = serde_json::to_string_pretty(&self.answers).unwrap().replace(self.out.to_str().unwrap(), "");
        std::fs::write(self.out.join("answers.json"), answers).unwrap();
    }

    fn note(&mut self, step: &str, ms: Vec<f64>, more: Value) {
        let mut sorted = ms.clone();
        sorted.sort_by(f64::total_cmp);
        let row = json!({
            "assembly": self.assembly, "step": step, "min_ms": sorted[0], "median_ms": sorted[sorted.len() / 2],
            "max_ms": sorted[sorted.len() - 1], "runs": ms.len(), "peak_mib": memory("VmHWM:"), "resident_mib": memory("VmRSS:"),
            "more": more,
        });
        eprintln!(
            "{:<10} {:<34} min {:>10.2} ms  median {:>10.2}  max {:>10.2}  peak {:>6.0} MiB",
            self.assembly,
            step,
            sorted[0],
            sorted[sorted.len() / 2],
            sorted[sorted.len() - 1],
            memory("VmHWM:")
        );
        self.times.push(row);
        self.keep();
    }

    /// The accepted placements, freedoms and mates, what the cuts took from each part and the
    /// bill that tells the cut parts apart: what a faster build must leave as it was.
    fn accepted(&mut self) -> Value {
        let summary = tool(self.state(), "model_summary", json!({}));
        let bill = tool(self.state(), "assembly_bom", json!({}));
        let a = &summary["assembly"];
        json!({ "solver": a["solver"], "rows": a["accepted_state"]["rows"], "mates": a["mates"], "cuts": a["cuts"],
                "bill": bill["lines"] })
    }

    /// Opens a file the way File > Open does and draws until all of it shows.
    fn open(&mut self, step: &str, path: &Path) {
        let (mut first, mut whole, mut worst) = (Vec::new(), Vec::new(), Vec::new());
        let _ = std::fs::write("/proc/self/clear_refs", "5");
        for _ in 0..3 {
            self.state().assembly.session = None;
            self.h.run_steps(2);
            let t = Instant::now();
            self.state().push(AppAction::Assembly(AssemblyAction::Open(path.to_owned())));
            let (mut shown, mut slowest) = (None, 0f64);
            loop {
                slowest = slowest.max(self.frame());
                assert!(t.elapsed() < Duration::from_secs(600), "{} does not open", path.display());
                let Some(s) = self.h.state().state.assembly.session.as_ref() else {
                    std::thread::sleep(Duration::from_millis(1));
                    continue;
                };
                let some = s.doc.store().iter().any(|(_, d)| d.mesh.is_some());
                if some && shown.is_none() {
                    shown = Some(t.elapsed());
                }
                if !s.doc.is_loading() && s.scene.lock().unwrap().pending_meshes() == 0 {
                    break;
                }
            }
            whole.push(t.elapsed().as_secs_f64() * 1e3);
            first.push(shown.unwrap_or(t.elapsed()).as_secs_f64() * 1e3);
            worst.push(slowest);
            self.h.run_steps(30);
        }
        self.note(&format!("{step}: first picture"), first, Value::Null);
        self.note(&format!("{step}: whole"), whole, Value::Null);
        self.note(&format!("{step}: slowest frame"), worst, Value::Null);
    }

    fn frames(&mut self) {
        let rect = session(&mut self.h).viewport.rect;
        self.h.hover_at(rect.center());
        self.h.run_steps(10);
        let still: Vec<f64> = (0..60).map(|_| self.frame()).collect();
        self.note("frame at rest", still, Value::Null);
        let mut orbit = Vec::new();
        for _ in 0..120 {
            session(&mut self.h).viewport.camera.orbit(3.0, 0.5);
            orbit.push(self.frame());
        }
        self.note("orbit frame", orbit, Value::Null);
    }

    fn select(&mut self, part: &str) {
        let path: OccurrencePath = part.parse().unwrap();
        self.time(
            "select",
            REPEATS * 2,
            |s, _| {
                s.state().push(AppAction::Assembly(AssemblyAction::Select(Some(path.clone()))));
                s.h.step();
                Ok(json!(session(&mut s.h).selected))
            },
            |s| s.state().push(AppAction::Assembly(AssemblyAction::Select(None))),
        );
    }

    /// One tool, taken back with Undo each time.
    fn edit(&mut self, step: &str, repeats: usize, name: &str, input: impl Fn(usize) -> Value) {
        self.time(step, repeats, |s, i| Ok(tool(s.state(), name, input(i))), |_| {});
        let accepted = self.accepted();
        self.answers.insert(format!("{}/{step}", self.assembly), accepted);
        for i in 0..repeats {
            let t = Instant::now();
            self.state().push(AppAction::Assembly(AssemblyAction::Undo));
            self.h.step();
            let ms = t.elapsed().as_secs_f64() * 1e3;
            if i == repeats - 1 {
                self.note(&format!("undo of {step}"), vec![ms], Value::Null);
            }
        }
    }

    /// What reads the assembly and leaves it alone.
    fn reports(&mut self, root: &Path) {
        self.time(
            "model summary (tool only)",
            3,
            |s, _| call(s.state(), "model_summary", json!({})).map(|_| Value::Null),
            |_| {},
        );
        self.time(
            "clash check",
            3,
            |s, _| call(s.state(), "assembly_check_interference", json!({ "chord_mm": 0.1 })),
            |_| {},
        );
        self.time("parts list", 3, |s, _| call(s.state(), "assembly_bom", json!({})), |_| {});
        self.time("mass properties", 3, |s, _| call(s.state(), "assembly_mass_properties", json!({})), |_| {});
        self.time(
            "save",
            3,
            |s, _| call(s.state(), "assembly_save", json!({ "path": root })).map(|_| Value::Null),
            |_| {},
        );
        let drawing = root.with_extension("dwdrw");
        self.time(
            "drawing with hidden lines",
            2,
            |s, _| {
                call(s.state(), "assembly_make_drawing", json!({ "template": "iso-a0" }))?;
                call(s.state(), "drawing_save", json!({ "path": drawing }))?;
                let (d, _) = soliddraft_drawing::file::read(&drawing).map_err(|e| e.to_string())?;
                let views = d.sheets.iter().flat_map(|s| &s.views);
                Ok(json!(
                    views
                        .map(|v| json!({ "curves": v.geometry.curves.len(), "geometry": format!("{:?}", v.geometry) }))
                        .collect::<Vec<_>>()
                ))
            },
            |s| {
                let _ = call(s.state(), "drawing_close", json!({}));
                let _ = call(s.state(), "show_assembly", json!({}));
            },
        );
    }
}

/// The 201-part assembly, by its scenario's own steps up to the one where every station
/// turns: the parts, the station and the root in `dir`/work.
fn two_hundred(state: &mut AppState, dir: &Path) {
    let spec: Value = serde_json::from_str(include_str!("../../../ci/scenarios/assembly-200.json")).unwrap();
    std::fs::create_dir_all(dir.join("work/parts")).unwrap();
    for step in spec["steps"].as_array().unwrap() {
        if step["refused"].is_string() {
            continue;
        }
        if step["tool"] == "assembly_edit_mate" {
            break;
        }
        let text = step["arguments"].to_string().replace("{bundle}", dir.to_str().unwrap());
        tool(state, step["tool"].as_str().unwrap(), serde_json::from_str(&text).unwrap());
    }
    tool(state, "assembly_save", json!({ "path": dir.join("work/root.dwasm") }));
}

fn at(x: f64, y: f64, z: f64) -> Value {
    json!({ "translation": [x, y, z], "rotation": [0, 0, 0, 1] })
}

fn insert(state: &mut AppState, file: &Path, x: f64, y: f64, z: f64) -> u64 {
    let made = tool(state, "insert_component", json!({ "paths": [file], "placement": at(x, y, z) }));
    made["inserted"].as_str().unwrap().parse().unwrap()
}

/// Three mates that hold `b` at (x, y) and `gap` above `a`'s top.
fn stand(state: &mut AppState, name: &str, a: u64, b: &Value, [x, y, gap]: [f64; 3]) {
    let mut below = b.clone();
    below["feature"] = json!("Boss-Extrude1");
    below["generator"] = json!("start_cap");
    let top = json!({ "component": a, "feature": "Boss-Extrude1", "generator": "end_cap" });
    let up = json!({ "name": format!("{name} up"), "a": top, "b": below, "distance": format!("{gap} mm"), "alignment": "opposed" });
    tool(state, "assembly_mate_distance", up);
    for (along, plane, d) in [("across", "Right plane", x), ("along", "Front plane", -y)] {
        let mut to = b.clone();
        to["plane"] = json!(plane);
        let mate = json!({ "name": format!("{name} {along}"), "a": { "component": a, "plane": plane }, "b": to,
                           "distance": format!("{d} mm"), "alignment": "aligned" });
        tool(state, "assembly_mate_distance", mate);
    }
}

/// 1,000 parts: a floor, four lines of ten 20-part stations made by a pattern in a
/// subassembly, 50 mated posts and a pattern of 145 washers. Its file, and the first line.
fn thousand(state: &mut AppState, dir: &Path) -> (PathBuf, String) {
    let work = dir.join("work");
    let block = |state: &mut AppState, name: &str, w: f64, h: f64| {
        tool(state, "new_part", json!({}));
        let shape = json!({ "shape": "rectangle", "center": [0, 0, 0], "width": w, "height": h });
        tool(state, "sketch", json!({ "plane": "top", "shapes": [shape] }));
        tool(state, "extrude", json!({ "sketch": "Sketch1", "depth": 20, "flip": false }));
        tool(state, "save", json!({ "path": work.join("parts").join(name) }));
    };
    block(state, "beam.dwprt", 320.0, 1600.0);
    tool(state, "make_assembly", json!({}));
    let line = work.join("line.dwasm");
    tool(state, "assembly_save", json!({ "path": line }));
    tool(state, "assembly_mate_origin", json!({ "name": "Beam", "component": 2, "align_axes": true }));
    let station = insert(state, &work.join("station.dwasm"), -30.0, -700.0, 21.0);
    stand(state, "Station", 2, &json!({ "component": format!("{station}/2") }), [-30.0, -700.0, 1.0]);
    let row = json!({ "paths": [station.to_string()], "kind": "linear", "direction": [0, 1, 0], "spacing": 150, "count": 10 });
    tool(state, "assembly_pattern", row);
    tool(state, "assembly_save", json!({ "path": line }));
    block(state, "floor.dwprt", 2400.0, 2400.0);
    tool(state, "make_assembly", json!({}));
    let root = work.join("thousand.dwasm");
    tool(state, "assembly_save", json!({ "path": root }));
    tool(state, "assembly_mate_origin", json!({ "name": "Floor", "component": 2, "align_axes": true }));
    let mut lines = Vec::new();
    for n in 0..4 {
        let x = -900.0 + 400.0 * f64::from(n);
        let placed = insert(state, &line, x, 0.0, 21.0);
        lines.push(placed.to_string());
        stand(state, &format!("Line {n}"), 2, &json!({ "component": format!("{placed}/2") }), [x, 0.0, 1.0]);
    }
    for n in 0..50 {
        let (x, y) = (600.0 + 60.0 * f64::from(n % 5), -1100.0 + 60.0 * f64::from(n / 5));
        let post = insert(state, &work.join("parts/short-pin.dwprt"), x, y, 21.0);
        stand(state, &format!("Post {n}"), 2, &json!({ "component": post }), [x, y, 1.0]);
    }
    let washer = insert(state, &work.join("parts/washer.dwprt"), 600.0, -300.0, 21.0);
    stand(state, "Washer", 2, &json!({ "component": washer }), [600.0, -300.0, 1.0]);
    let second = json!({ "direction": [0, 1, 0], "spacing": 20, "count": 29 });
    let grid = json!({ "paths": [washer.to_string()], "kind": "linear", "direction": [1, 0, 0], "spacing": 20, "count": 5, "second": second });
    tool(state, "assembly_pattern", grid);
    tool(state, "assembly_set_value", json!({ "name": "gap", "expression": "1 mm" }));
    tool(state, "assembly_drive_mate", json!({ "mate": "Line 0 up", "parameter": "distance", "expression": "gap" }));
    tool(state, "assembly_add_configuration", json!({ "name": "Raised" }));
    tool(state, "assembly_activate_configuration", json!({ "name": "Raised" }));
    tool(state, "assembly_set_value", json!({ "name": "gap", "expression": "40 mm" }));
    tool(state, "assembly_activate_configuration", json!({ "name": "Default" }));
    tool(state, "assembly_save", json!({ "path": root }));
    (root, lines.remove(0))
}

/// Plays four seconds of `mate` through the Motion panel: how long the motion takes to solve beside
/// the window, the frames drawn meanwhile, and those drawn while it plays.
fn play(speed: &mut Speed, mate: &str, degrees: [f64; 2]) {
    let keys = json!([{ "time": 0, "value": degrees[0] }, { "time": 4, "value": degrees[1] }]);
    tool(speed.state(), "assembly_timeline", json!({ "action": "set", "mate": mate, "keys": keys }));
    let go = |action| AppAction::Assembly(AssemblyAction::Timeline(action));
    speed.state().push(go(TimelineAction::Toggle));
    let (t, mut meanwhile) = (Instant::now(), Vec::new());
    while meanwhile.is_empty() || !session(&mut speed.h).doc.motion_solved().whole {
        meanwhile.push(speed.frame());
        std::thread::sleep(Duration::from_millis(1));
        assert!(t.elapsed() < Duration::from_secs(600), "the motion is not solved");
    }
    speed.note("motion: solved beside the window", vec![t.elapsed().as_secs_f64() * 1e3], Value::Null);
    speed.note("motion: frame while it is solved", meanwhile, Value::Null);
    speed.state().push(go(TimelineAction::Play));
    let mut playing = vec![speed.frame()];
    while speed.state().assembly.timeline.is_playing() {
        playing.push(speed.frame());
    }
    speed.note("motion: frame while it plays", playing, Value::Null);
    speed.state().push(go(TimelineAction::Toggle));
    speed.state().push(AppAction::Assembly(AssemblyAction::Undo));
    speed.h.run_steps(2);
}

/// Drags `part` through ten places, as the pointer does, and lets go.
fn drag(speed: &mut Speed, step: &str, part: &str, place: impl Fn(usize) -> Placement) {
    let path: OccurrencePath = part.parse().unwrap();
    let t = Instant::now();
    session(&mut speed.h).doc.begin_drag(path).unwrap();
    speed.note(&format!("{step}: begin"), vec![t.elapsed().as_secs_f64() * 1e3], Value::Null);
    speed.time(
        &format!("{step}: each move"),
        10,
        |s, i| session(&mut s.h).doc.preview_drag(place(i)).map(|()| Value::Null).map_err(|e| format!("{e:?}")),
        |_| {},
    );
    let t = Instant::now();
    session(&mut speed.h).doc.commit_drag().unwrap();
    speed.note(&format!("{step}: let go"), vec![t.elapsed().as_secs_f64() * 1e3], Value::Null);
    let accepted = speed.accepted();
    speed.answers.insert(format!("{}/{step}", speed.assembly), accepted);
    speed.state().push(AppAction::Assembly(AssemblyAction::Undo));
    speed.h.run_steps(2);
}

/// Pulls `part` about by one point of it as the pointer does: each step solved on the window's
/// thread, then what is left of a frame when the steps are solved beside it.
fn pull(speed: &mut Speed, step: &str, part: &str) {
    let path: OccurrencePath = part.parse().unwrap();
    let doc = &session(&mut speed.h).doc;
    let row = doc.table().find(&path).unwrap();
    let (at, bounds) = (doc.table().world(row), doc.table().bounds(row));
    let held = bounds.center() + DVec3::new(bounds.size().x * 0.4, 0.0, 0.0);
    let grip = at.inverse().apply(held);
    let to = |i: usize| {
        let turn = DQuat::from_rotation_z((4.0 * (i % 30) as f64).to_radians());
        Pull::point(grip, bounds.center() + turn * (held - bounds.center()))
    };
    session(&mut speed.h).doc.begin_drag(path).unwrap();
    speed.time(
        &format!("{step}: each step"),
        20,
        |s, i| session(&mut s.h).doc.pull_drag(to(i)).map(|()| Value::Null).map_err(|e| format!("{e:?}")),
        |_| {},
    );
    session(&mut speed.h).doc.drag_beside();
    let (mut own, mut whole) = (Vec::new(), Vec::new());
    for i in 0..90 {
        let t = Instant::now();
        session(&mut speed.h).doc.pull_drag(to(i)).unwrap();
        own.push(t.elapsed().as_secs_f64() * 1e3);
        whole.push(own[i] + speed.frame());
        std::thread::sleep(Duration::from_millis(4));
    }
    speed.note(&format!("{step}: asking, solved beside"), own, Value::Null);
    speed.note(&format!("{step}: frame, solved beside"), whole, Value::Null);
    session(&mut speed.h).doc.cancel_drag();
    speed.h.run_steps(2);
}

#[test]
#[ignore = "measures for minutes; run it in a release build"]
fn assembly_speed() {
    let out =
        std::env::var_os("SPEED_OUT").map_or_else(|| std::env::temp_dir().join("soliddraft-speed"), PathBuf::from);
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(out.join("config")).unwrap();
    soliddraft_app::file::set_config_dir(Some(out.join("config")));
    let mut h = Harness::builder()
        .with_size(vec2(1440.0, 900.0))
        .with_step_dt(1.0 / 60.0)
        .wgpu()
        .build_eframe(|cc| SolidDraftApp::new(cc, soliddraft_app::startup::new_document(), Automation::default()));
    h.run_steps(10);
    let mut speed =
        Speed { h, out: out.clone(), assembly: "200".into(), times: Vec::new(), answers: serde_json::Map::new() };

    let t = Instant::now();
    two_hundred(speed.state(), &out);
    eprintln!("made the 201-part assembly in {:.1} s", t.elapsed().as_secs_f64());
    let t = Instant::now();
    let (thousand, line) = thousand(speed.state(), &out);
    eprintln!("made the 1,000-part assembly in {:.1} s", t.elapsed().as_secs_f64());
    speed.h.set_render_every_step(std::env::var_os("SPEED_DRAW").is_some());

    let root = out.join("work/root.dwasm");
    speed.open("open", &root);
    speed.frames();
    speed.select("5/4");
    speed.edit("drive a crank", REPEATS, "assembly_edit_mate", |i| json!({ "mate": "Drive", "degrees": 70 + 7 * i }));
    drag(&mut speed, "drag a crank", "9/4", |i| {
        Placement::new(DQuat::from_rotation_z((60.0 + 6.0 * (i + 1) as f64).to_radians()), DVec3::new(0.0, 0.0, 11.0))
    });
    pull(&mut speed, "pull a crank", "9/4");
    play(&mut speed, "Drive", [60.0, 420.0]);
    speed.reports(&root);
    speed.open("reopen", &root);
    // Through 15 parts and clear of every hole a mate holds, which a cut may not take away.
    let disc = json!({ "path": "2", "point": [0, 0, 0], "diameter": 140 });
    speed.edit("cut through many parts", 1, "assembly_cut", |_| disc.clone());

    speed.assembly = "1000".into();
    speed.open("open", &thousand);
    speed.frames();
    speed.select(&line);
    speed.edit(
        "change a distance",
        REPEATS,
        "assembly_edit_mate",
        |i| json!({ "mate": "Post 7 up", "distance": format!("{} mm", 2 + i) }),
    );
    drag(&mut speed, "drag a line", &line, |i| Placement::translation(DVec3::new(-900.0, 0.0, 22.0 + i as f64)));
    speed.edit(
        "change configuration",
        4,
        "assembly_activate_configuration",
        |i| json!({ "name": if i % 2 == 0 { "Raised" } else { "Default" } }),
    );
    speed.reports(&thousand);
    speed.open("reopen", &thousand);
    let slab = json!({ "path": "2", "point": [0, 0, 0], "width": 1500, "height": 1500 });
    speed.edit("cut through many parts", 1, "assembly_cut", |_| slab.clone());

    let repo = std::env::var_os("SPEED_REPO")
        .map_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."), PathBuf::from);
    for (name, source) in [("washer", "sand3d-washer/washer.usda"), ("cubebox", "omniverse-cubebox/cubebox_a02.usd")] {
        speed.assembly = name.into();
        let file = out.join("work").join(format!("{name}.dwasm"));
        let source = repo.join("ci/fixtures/scene-import").join(source);
        speed.time(
            "import",
            1,
            |s, _| call(s.state(), "import_scene", json!({ "path": source, "out": file })).map(|_| Value::Null),
            |_| {},
        );
        if !file.exists() {
            continue;
        }
        speed.open("open", &file);
        speed.frames();
        speed.select("2");
        speed.reports(&file);
    }
    soliddraft_app::file::set_config_dir(None);
}

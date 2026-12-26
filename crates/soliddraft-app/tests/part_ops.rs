//! Replace, mirror and pattern in the window: from the ribbon, the right-click menu and
//! the assistant's card, each one undo step, on parts whose places are worked by hand.

use egui::{Pos2, vec2};
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::{Value, json};
use soliddraft_app::app::{Automation, SolidDraftApp};
use soliddraft_app::app_tools::AppTools;
use soliddraft_app::assembly::{AssemblyAction, AssemblySession};
use soliddraft_app::chat::ChatState;
use soliddraft_app::command_tools::ProposalStatus;
use soliddraft_app::state::{AppAction, AppState};
use soliddraft_app::viewport::camera::StandardView;
use soliddraft_assembly::BomView;
use soliddraft_assistant::tools::call_checked;
use soliddraft_assistant::{Caller, MockProvider, MockTurn};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

const HANG: Duration = Duration::from_secs(600);

type App<'a> = Harness<'a, SolidDraftApp>;

fn tool(state: &mut AppState, name: &str, arguments: Value) -> Value {
    let caller = Caller::Mcp { client: "test".into() };
    let out = call_checked(&mut AppTools { state }, name, arguments, &caller);
    assert!(!out.is_error, "{name}: {}", out.content);
    serde_json::from_str(&out.content).unwrap()
}

/// A saved `w` x `d` x `h` block on the top plane, centred on the origin.
fn block(state: &mut AppState, file: &Path, [w, d, h]: [f64; 3]) {
    tool(state, "new_part", json!({}));
    let shape = json!({ "shape": "rectangle", "center": [0, 0, 0], "width": w, "height": d });
    tool(state, "sketch", json!({ "plane": "top", "shapes": [shape] }));
    tool(state, "extrude", json!({ "sketch": "Sketch1", "depth": h, "flip": false }));
    tool(state, "save", json!({ "path": file }));
}

fn session<'h>(h: &'h App<'_>) -> &'h AssemblySession {
    h.state().state.assembly.session.as_ref().expect("an open assembly")
}

fn settle(h: &mut App<'_>) {
    let until = Instant::now() + HANG;
    loop {
        h.run_steps(4);
        if !session(h).doc.is_loading() {
            break;
        }
        assert!(Instant::now() < until, "the assembly did not settle");
    }
    h.run_steps(12);
}

fn click_at(h: &mut App<'_>, pos: Pos2) {
    h.hover_at(pos);
    h.run_steps(6);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        });
        h.run_steps(2);
    }
    h.run_steps(3);
}

/// Scrolls the button called `name` into view and clicks it.
fn button(h: &mut App<'_>, name: &str) {
    let role = egui::accesskit::Role::Button;
    let find = |h: &App<'_>| h.query_all_by_role_and_label(role, name).next().is_some();
    assert!(find(h), "no button {name}");
    h.get_all_by_role_and_label(role, name).next().unwrap().scroll_to_me();
    h.run_steps(24);
    let pos = h.get_all_by_role_and_label(role, name).next().unwrap().rect().center();
    click_at(h, pos);
    settle(h);
}

fn row_menu(h: &mut App<'_>, row: &str, entry: &str) {
    h.get_all_by_role_and_label(egui::accesskit::Role::Button, row).next().expect("a tree row").click_secondary();
    h.run_steps(8);
    if h.get_by_label("Right-click menu").query_by_label(entry).is_none() {
        let more = h.get_by_label("Right-click menu").get_by_label("More part actions").rect().center();
        h.hover_at(more);
        h.run_steps(8);
    }
    button(h, entry);
}

/// The world boxes of the occurrences of parts, by path, rounded to a hundredth.
fn boxes(h: &App<'_>) -> Vec<(String, [[f64; 3]; 2])> {
    let t = session(h).doc.table();
    let round = |v: glam::DVec3| v.to_array().map(|v| (v * 100.0).round() / 100.0 + 0.0);
    let mut out: Vec<_> = t
        .subtree(soliddraft_assembly::OccurrenceIndex::ROOT)
        .into_iter()
        .skip(1)
        .filter(|r| !t.flags(*r).has(soliddraft_assembly::Flags::REMOVED))
        .map(|r| (t.path(r).to_string(), [round(t.bounds(r).min), round(t.bounds(r).max)]))
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn bill(h: &mut App<'_>) -> Vec<(String, u32)> {
    let doc = &mut h.state_mut().state.assembly.session.as_mut().unwrap().doc;
    doc.bom(BomView::Parts).lines.into_iter().map(|l| (l.name, l.quantity)).collect()
}

fn undo(h: &mut App<'_>) {
    h.state_mut().state.push(AppAction::Assembly(AssemblyAction::Undo));
    settle(h);
}

fn snapshot(h: &mut App<'_>, name: &str) {
    let dir = std::env::var_os("SOLIDDRAFT_PART_OPS_PROOF_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/part-ops-test"));
    std::fs::create_dir_all(&dir).unwrap();
    h.render().unwrap().save(dir.join(format!("{name}.png"))).unwrap();
}

#[test]
fn replace_mirror_and_pattern_from_the_ribbon_and_the_right_click_menu() {
    let instance = egui_wgpu::wgpu::Instance::default();
    let adapters = pollster::block_on(instance.enumerate_adapters(egui_wgpu::wgpu::Backends::all()));
    if adapters.is_empty() {
        assert!(std::env::var_os("SOLIDDRAFT_REQUIRE_GPU").is_none(), "required GPU unavailable");
        eprintln!("no GPU adapter; skipping");
        return;
    }
    let dir = std::env::temp_dir().join(format!("soliddraft-part-ops-app-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    soliddraft_app::file::set_config_dir(Some(dir.join("config")));
    let mut h: App<'static> = Harness::builder()
        .with_size(vec2(1600.0, 1000.0))
        .with_pixels_per_point(1.0)
        .with_step_dt(1.0 / 60.0)
        .with_render_every_step(true)
        .wgpu()
        .build_eframe(|cc| SolidDraftApp::new(cc, soliddraft_app::startup::new_document(), Automation::default()));
    h.run_steps(3);
    let (base, peg, cap) = (dir.join("base.dwprt"), dir.join("peg.dwprt"), dir.join("cap.dwprt"));
    {
        let st = &mut h.state_mut().state;
        block(st, &cap, [6.0, 6.0, 4.0]);
        block(st, &peg, [10.0, 10.0, 20.0]);
        block(st, &base, [100.0, 60.0, 5.0]);
        tool(st, "make_assembly", json!({}));
        let placement = json!({ "translation": [20.0, 10.0, 5.0] });
        tool(st, "insert_component", json!({ "paths": [peg], "placement": placement }));
        tool(st, "assembly_save", json!({ "path": dir.join("rig.dwasm") }));
    }
    h.state_mut().state.push(AppAction::Assembly(AssemblyAction::Show));
    settle(&mut h);
    let s = h.state_mut().state.assembly.session.as_mut().unwrap();
    s.viewport.camera.set_view(StandardView::Isometric);
    h.state_mut().state.push(AppAction::Assembly(AssemblyAction::ZoomFit));
    h.run_steps(60);
    let peg_path = boxes(&h)[1].0.clone();
    let row = session(&h).doc.table().find(&peg_path.parse().unwrap()).unwrap();
    let peg_row = session(&h).doc.label(row);

    // Pattern from the ribbon: three pegs 50 apart along X.
    h.get_all_by_role_and_label(egui::accesskit::Role::Button, &peg_row).next().expect("the peg's row").click();
    h.run_steps(8);
    button(&mut h, "Pattern parts");
    {
        let draft = &mut h.state_mut().state.assembly.part_ops;
        assert_eq!(draft.open, Some(soliddraft_app::part_ops::Operation::Pattern));
    }
    h.run_steps(4);
    snapshot(&mut h, "1-pattern-panel");
    button(&mut h, "Create pattern");
    assert_eq!(session(&h).doc.undo_label(), Some("Pattern"));
    let xs: Vec<f64> = boxes(&h).iter().skip(1).map(|(_, b)| b[0][0]).collect();
    assert_eq!(xs, [15.0, 65.0, 115.0]);
    assert_eq!(bill(&mut h), [("base".to_owned(), 1), ("peg".to_owned(), 3)]);
    snapshot(&mut h, "2-patterned");
    undo(&mut h);
    assert_eq!(boxes(&h).len(), 2, "one step");

    // Mirror from the right-click menu, across the Right plane: the peg at x 15..25 goes
    // to -25..-15, and the preview shows it before it is made.
    row_menu(&mut h, &peg_row, "Mirror…");
    h.run_steps(8);
    snapshot(&mut h, "3-mirror-preview");
    button(&mut h, "Create mirror");
    assert_eq!(session(&h).doc.undo_label(), Some("Mirror components"));
    assert_eq!(boxes(&h).last().unwrap().1, [[-25.0, 5.0, 5.0], [-15.0, 15.0, 25.0]]);
    assert_eq!(bill(&mut h), [("base".to_owned(), 1), ("peg".to_owned(), 2)]);
    snapshot(&mut h, "4-mirrored");
    undo(&mut h);
    assert_eq!(boxes(&h).len(), 2);

    // A flat face clicked in the view is a mirror plane too: the base's top, z = 5, takes
    // the peg from z 5..25 to z -15..5. The click picks the plane and keeps the choice.
    row_menu(&mut h, &peg_row, "Mirror…");
    h.run_steps(8);
    let s = session(&h);
    let top = s.viewport.camera.project(glam::Vec3::new(35.0, -20.0, 5.0), s.viewport.rect).unwrap();
    click_at(&mut h, top);
    settle(&mut h);
    button(&mut h, "Create mirror");
    assert_eq!(boxes(&h).last().unwrap().1, [[15.0, 5.0, -15.0], [25.0, 15.0, 5.0]]);
    undo(&mut h);

    // Replace from the right-click menu; the file is chosen as the dialog would.
    row_menu(&mut h, &peg_row, "Replace…");
    snapshot(&mut h, "5-replace-panel");
    h.state_mut().state.push(AppAction::Assembly(AssemblyAction::PartOps(
        soliddraft_app::part_ops::PartOpsAction::Replace(Some(cap.clone())),
    )));
    settle(&mut h);
    assert_eq!(session(&h).doc.undo_label(), Some("Replace"));
    assert_eq!(boxes(&h)[1].0, peg_path, "the component keeps its place in the tree");
    assert_eq!(boxes(&h)[1].1, [[17.0, 7.0, 5.0], [23.0, 13.0, 9.0]]);
    assert_eq!(bill(&mut h), [("base".to_owned(), 1), ("cap".to_owned(), 1)]);
    undo(&mut h);
    assert_eq!(boxes(&h)[1].1, [[15.0, 5.0, 5.0], [25.0, 15.0, 25.0]]);
    drop(h);
    let _ = std::fs::remove_dir_all(dir);
}

/// Sends `prompt` to an assistant that answers with one call of `name`.
fn ask(state: &mut AppState, provider: &MockProvider, name: &str, input: Value) {
    provider.push(vec![MockTurn::tools("", vec![(name, input)]), MockTurn::text("Done.")]);
    state.chat.draft = format!("please {name}");
    state.send_chat();
    state.wait_assistant();
}

/// The card the assistant's `assembly_parts` call leaves: its id, its line and its rows.
fn carded(state: &mut AppState, provider: &MockProvider, call: Value) -> (String, String, Vec<(String, String)>) {
    let before = state.chat.book.proposals.len();
    ask(state, provider, "assembly_parts", call);
    assert_eq!(state.chat.book.proposals.len(), before + 1, "one card");
    let card = state.chat.book.proposals.last().unwrap();
    assert!(card.pending(), "nothing changes until it is applied");
    (card.id.clone(), card.summary.clone(), card.rows.clone())
}

fn rows(said: &[(&str, &str)]) -> Vec<(String, String)> {
    said.iter().map(|(what, item)| ((*what).to_owned(), (*item).to_owned())).collect()
}

#[test]
fn the_assistants_change_waits_on_a_card_and_is_one_step() {
    let dir = std::env::temp_dir().join(format!("soliddraft-part-ops-assistant-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let provider = Arc::new(MockProvider::new(Vec::new()));
    let mut state = AppState::new(soliddraft_app::startup::new_document());
    state.chat = ChatState::connected(provider.clone(), "mock provider");
    let peg = dir.join("peg.dwprt");
    block(&mut state, &peg, [10.0, 10.0, 20.0]);
    tool(&mut state, "make_assembly", json!({}));
    let parts = |state: &mut AppState| tool(state, "assembly_bom", json!({}))["lines"][0]["quantity"].clone();

    let four = json!({ "action": "pattern", "paths": ["2"], "kind": "circular", "origin": [40, 0, 0], "axis": [0, 0, 1], "count": 4 });
    ask(&mut state, &provider, "assembly_parts", four);
    let card = state.chat.book.proposals.last().expect("a card").clone();
    assert!(card.pending(), "nothing changes until it is applied");
    let made =
        [("Components", "peg<2>"), ("Pattern", "4 round an axis, 90° apart"), ("Axis", "(0, 0, 1) through (40, 0, 0)")];
    assert_eq!(card.rows, rows(&made));
    assert_eq!(parts(&mut state), 1);
    state.apply_proposal(&card.id);
    assert_eq!(parts(&mut state), 4);
    let applied = state.chat.book.get(&card.id).unwrap();
    assert!(matches!(applied.status, ProposalStatus::Applied { .. }), "{:?}", applied.status);
    assert_eq!(applied.applied_text(), "Done. Undo in the assembly takes it back.");

    // A configuration waits on a card too.
    ask(&mut state, &provider, "assembly_parts", json!({ "action": "add_configuration", "configuration": "Four" }));
    let card = state.chat.book.proposals.last().expect("a card").clone();
    assert!(card.pending(), "nothing changes until it is applied");
    assert_eq!(card.summary, "Add configuration Four");
    state.apply_proposal(&card.id);
    let configured = tool(&mut state, "model_summary", json!({}))["assembly"]["configured"].clone();
    assert_eq!(configured["active_configuration"], "Default");
    assert_eq!(configured["configurations"][1]["name"], "Four");

    // Under auto-apply the change runs at once; a count alone keeps the circle spread.
    state.chat.book.auto_apply = true;
    let id = tool(&mut state, "model_summary", json!({}))["assembly"]["patterns"][0]["id"].clone();
    let six = json!({ "action": "pattern", "pattern_id": id, "count": 6 });
    ask(&mut state, &provider, "assembly_parts", six);
    assert_eq!(parts(&mut state), 6);
    ask(&mut state, &provider, "assembly_parts", json!({ "action": "delete_pattern", "pattern_id": id }));
    assert_eq!(parts(&mut state), 1);
    tool(&mut state, "undo", json!({}));
    assert_eq!(parts(&mut state), 6);

    state.chat.book.auto_apply = false;

    // A change of a pattern says what it was, the places it brings back among it.
    tool(&mut state, "assembly_pattern", json!({ "pattern_id": id, "skip": [2, 4] }));
    let fewer = json!({ "action": "pattern", "pattern_id": id, "count": 3, "skip": [] });
    let (_, _, said) = carded(&mut state, &provider, fewer);
    let changed = [
        ("Components", "peg<2>"),
        ("Pattern", "3 round an axis, 120° apart; was 6 round an axis, 60° apart"),
        ("Axis", "(0, 0, 1) through (40, 0, 0)"),
        ("Left out", "none; was members 2, 4"),
    ];
    assert_eq!(said, rows(&changed));
    tool(&mut state, "undo", json!({}));

    // Motion keys wait on a card; asking where the parts are at a time does not.
    let second = tool(&mut state, "insert_component", json!({ "paths": [peg] }))["inserted"].clone();
    let second: u32 = second.as_str().unwrap().parse().unwrap();
    let cap =
        |component: u32, side: &str| json!({ "component": component, "feature": "Boss-Extrude1", "generator": side });
    let on = json!({ "name": "Gap", "a": cap(2, "end_cap"), "b": cap(second, "start_cap"), "distance": "5 mm", "alignment": "opposed" });
    tool(&mut state, "assembly_mate_distance", on);
    let keys = json!([{ "time": 0, "value": 5 }, { "time": 0.1, "value": 8 }]);
    let set = json!({ "action": "timeline", "timeline": { "action": "set", "mate": "Gap", "keys": keys } });
    ask(&mut state, &provider, "assembly_parts", set);
    let card = state.chat.book.proposals.last().expect("a card").clone();
    assert!(card.pending(), "nothing changes until it is applied");
    assert_eq!(card.summary, "Drive Gap over time");
    assert_eq!(card.rows, rows(&[("Gap over time", "5 at 0 s; 8 at 0.1 s; was off the timeline")]));
    state.apply_proposal(&card.id);
    let step =
        tool(&mut state, "assembly_explode_step", json!({ "paths": ["2"], "direction": [0, 0, 1], "distance": 9 }));
    let step = step["added"].clone();
    let times = json!([{ "step": step, "start": 0, "length": 0.1 }]);
    let set = json!({ "action": "timeline", "timeline": { "action": "set", "explode": times } });
    ask(&mut state, &provider, "assembly_parts", set);
    let card = state.chat.book.proposals.last().expect("a card").clone();
    let timed = format!("Explode step {step}");
    assert_eq!(card.rows, rows(&[(&timed, "from 0 s for 0.1 s; was off the timeline")]));
    state.apply_proposal(&card.id);

    // Changed together, every track the call replaces or clears has its row, with what it was.
    let key = |time, x| json!({ "time": time, "target": [x, 0, 0], "distance": 600, "yaw": 0, "pitch": 30 });
    let set = |fields: Value| {
        let mut fields = fields;
        fields["action"] = json!("set");
        json!({ "action": "timeline", "timeline": fields })
    };
    let seen = "at 0 s 600 mm from (0, 0, 0), 0° round, 30° up";
    tool(&mut state, "assembly_timeline", set(json!({ "camera": [key(0, 0)] }))["timeline"].clone());
    let step_and_no_camera = json!({ "explode": [{ "step": step, "start": 0, "length": 1 }], "camera": [] });
    let (stale, summary, said) = carded(&mut state, &provider, set(step_and_no_camera));
    assert_eq!(summary, "Change the timeline");
    let gone = format!("off the timeline; was {seen}");
    assert_eq!(said, rows(&[(&timed, "from 0 s for 1 s; was from 0 s for 0.1 s"), ("Camera", &gone)]));

    let no_keys = json!({ "mate": "Gap", "keys": [], "camera": [key(0, 0)] });
    let (_, _, said) = carded(&mut state, &provider, set(no_keys));
    assert_eq!(said, rows(&[("Gap over time", "off the timeline; was 5 at 0 s; 8 at 0.1 s"), ("Camera", seen)]));

    let pan = json!({ "mate": "Gap", "keys": [{ "time": 0, "value": 6 }], "camera": [key(0, 0), key(2, 500)] });
    let (panned, _, said) = carded(&mut state, &provider, set(pan));
    let path = format!("{seen}; at 2 s 600 mm from (500, 0, 0), 0° round, 30° up; was {seen}");
    assert_eq!(said, rows(&[("Gap over time", "6 at 0 s; was 5 at 0 s; 8 at 0.1 s"), ("Camera", &path)]));

    // Applied, it leaves the first card out of date: that one would now clear a longer camera path.
    state.apply_proposal(&panned);
    state.apply_proposal(&stale);
    assert!(state.chat.book.get(&stale).unwrap().pending(), "refused");
    let left = tool(&mut state, "assembly_timeline", json!({ "action": "show" }));
    assert_eq!(left["camera"].as_array().unwrap().len(), 2, "{left}");
    tool(&mut state, "undo", json!({}));
    let cards = state.chat.book.proposals.len();
    let at = json!({ "action": "timeline", "timeline": { "action": "at", "times": [0.1] } });
    ask(&mut state, &provider, "assembly_parts", at.clone());
    assert_eq!(state.chat.book.proposals.len(), cards);
    let caller = Caller::Assistant { prompt: "where".into(), model: "mock".into() };
    let out = call_checked(&mut AppTools { state: &mut state }, "assembly_parts", at, &caller);
    let answer: Value = serde_json::from_str(&out.content).unwrap();
    assert_eq!(answer["moments"][0]["values"]["Gap"], 8.0, "{answer}");

    // What clashes on the way is worked out beside the window, and answered when it is done. A
    // third peg stands where the second goes.
    let third = tool(&mut state, "insert_component", json!({ "paths": [peg] }))["inserted"].clone();
    let session = state.assembly.session.as_mut().unwrap();
    let place = |at: &str| {
        let row = session.doc.table().find(&at.parse().unwrap()).unwrap();
        session.doc.table().world(row)
    };
    let mut above = place(&second.to_string());
    above.translation.z += 21.0;
    session.doc.move_to(&[(third.as_str().unwrap().parse().unwrap(), above)]).unwrap();
    let clashes = json!({ "action": "timeline", "timeline": { "action": "clashes" } });
    let asked = provider.requests().len();
    ask(&mut state, &provider, "assembly_parts", clashes.clone());
    let told = format!("{:?}", provider.requests()[asked + 1].messages.last().unwrap());
    assert!(told.contains("parts_checked"), "{told}");
    let found = tool(&mut state, "assembly_timeline", json!({ "action": "clashes" }));
    let wanted = [second.to_string(), third.as_str().unwrap().to_owned()];
    let clash = found["clashes"].as_array().unwrap().iter().find(|c| {
        let part = |i: usize| c["parts"][i]["path"].as_str().unwrap();
        [part(0), part(1)] == [&wanted[0], &wanted[1]]
    });
    let clash = clash.unwrap_or_else(|| panic!("{found}"));
    // It rises 30 a second and has 1 to go.
    assert!((clash["first"].as_f64().unwrap() - 1.0 / 30.0).abs() < 2e-4, "{found}");
    assert_eq!((clash["last"].as_f64(), found["complete"].as_bool()), (Some(0.1), Some(true)), "{found}");

    // The export for Blender writes a file, so it waits on a card too.
    let file = dir.join("pegs.glb");
    ask(&mut state, &provider, "assembly_parts", json!({ "action": "export_glb", "path": file }));
    let card = state.chat.book.proposals.last().expect("a card").clone();
    assert!(card.pending() && !file.exists(), "nothing is written until it is applied");
    assert_eq!(card.summary, format!("Export {} for Blender", file.display()));
    // Applied by the assistant under auto-apply, it runs beside the window and then answers.
    state.chat.book.auto_apply = true;
    ask(&mut state, &provider, "apply", json!({ "proposal_id": card.id }));
    assert!(std::fs::read(&file).unwrap().starts_with(b"glTF"));
    let applied = state.chat.book.get(&card.id).unwrap();
    assert!(matches!(applied.status, ProposalStatus::Applied { .. }), "{:?}", applied.status);
    let _ = std::fs::remove_dir_all(dir);
}

//! Mates made by picking, on the steps of the app review: a cover onto a bored block, by
//! pointer and keyboard in the real window. The face under the pointer lights and not its part,
//! the picks choose the type, the part moves before OK, and OK leaves the tool ready. Each case
//! counts its clicks and leaves its frames under `target/ribbon-acceptance/<case>/`.

#[path = "support/ui.rs"]
mod ribbon;

use egui::{Key, Pos2, Vec2, vec2};
use egui_kittest::{Harness, kittest::Queryable};
use glam::Vec3;
use ribbon::{App, Case, render_steps};
use serde_json::json;
use soliddraft_app::app::{Automation, SolidDraftApp};
use soliddraft_app::app_tools::AppTools;
use soliddraft_app::assembly::{AssemblyAction, AssemblySession};
use soliddraft_app::mates::Family;
use soliddraft_app::state::{AppAction, AppState};
use soliddraft_app::theme;
use soliddraft_assembly::{Alignment, Light, Mate, PickKind, Placement};
use soliddraft_assistant::{Caller, tools::call_checked};
use std::path::{Path, PathBuf};

fn tool(state: &mut AppState, name: &str, arguments: serde_json::Value) {
    let out = call_checked(&mut AppTools { state }, name, arguments, &Caller::Mcp { client: "test".into() });
    assert!(!out.is_error, "{name}: {}", out.content);
}

/// A part from its outline and holes, each a circle of a diameter at a point, all through.
fn part(state: &mut AppState, file: &Path, outline: serde_json::Value, depth: f64, holes: &[(f64, [f64; 2])]) {
    tool(state, "new_part", json!({}));
    tool(state, "sketch", json!({ "plane": "top", "shapes": [outline] }));
    tool(state, "extrude", json!({ "sketch": "Sketch1", "depth": depth, "flip": false }));
    if !holes.is_empty() {
        let circle = |(d, [x, y]): &(f64, [f64; 2])| json!({ "shape": "circle", "center": [x, y, 0], "diameter": d });
        let shapes: Vec<_> = holes.iter().map(circle).collect();
        tool(state, "sketch", json!({ "plane": "top", "shapes": shapes }));
        tool(state, "cut", json!({ "sketch": "Sketch2", "through_all": true, "depth": depth, "flip": true }));
    }
    tool(state, "save", json!({ "path": file }));
}

/// The window with a block, 60 x 40 x 50 with a bore of 20 and two holes of 8 in its top, and
/// beside it a cover, 60 x 40 x 8 with a hole of 10 over the bore and the same two of 8, and a
/// pin of 8 lying nowhere in particular.
struct Bench {
    app: App,
    case: Case,
    clicks: usize,
}

const COVER: usize = 1;
const PIN: usize = 2;
const HOLES: [(f64, [f64; 2]); 2] = [(8.0, [-22.0, 12.0]), (8.0, [22.0, -12.0])];

fn bench(name: &str, size: Vec2, mode: theme::Mode) -> Bench {
    let case = ribbon::case(name);
    let automation = Automation { theme: Some(mode), ..Automation::default() };
    let mut app = Harness::builder()
        .with_size(size)
        .with_pixels_per_point(1.0)
        .with_step_dt(1.0 / 60.0)
        .renderer(render_steps::renderer())
        .build_eframe(move |cc| SolidDraftApp::new(cc, soliddraft_app::startup::new_document(), automation));
    app.run_steps(4);
    let file = |name: &str| case.path(name);
    let (block, cover, pin): (PathBuf, PathBuf, PathBuf) =
        (file("block.dwprt"), file("cover.dwprt"), file("pin.dwprt"));
    let plan = json!({ "shape": "rectangle", "center": [0, 0, 0], "width": 60, "height": 40 });
    let round = json!({ "shape": "circle", "center": [0, 0, 0], "diameter": 8 });
    let bored = |d: f64| [vec![(d, [0.0, 0.0])], HOLES.to_vec()].concat();
    {
        let st = &mut app.state_mut().state;
        part(st, &cover, plan.clone(), 8.0, &bored(10.0));
        part(st, &pin, round, 30.0, &[]);
        part(st, &block, plan, 50.0, &bored(20.0));
        tool(st, "make_assembly", json!({}));
        tool(st, "assembly_save", json!({ "path": file("rig.dwasm") }));
        for (path, x) in [(&cover, 90.0), (&pin, 150.0)] {
            let placement = json!({ "translation": [x, 0, 0], "rotation": [0, 0, 0, 1] });
            tool(st, "insert_component", json!({ "paths": [path], "placement": placement }));
        }
        st.push(AppAction::Assembly(AssemblyAction::Show));
    }
    render_steps::set_eager(&mut app, true);
    let mut b = Bench { app, case, clicks: 0 };
    b.settle();
    b.look(-40.0, 32.0);
    b
}

impl Bench {
    fn session(&self) -> &AssemblySession {
        self.app.state().state.assembly.session.as_ref().expect("an open assembly")
    }

    fn mate(&self) -> &soliddraft_app::mates::Draft {
        &self.app.state().state.assembly.mate
    }

    fn settle(&mut self) {
        ribbon::until(&mut self.app, "the assembly", |a| {
            !a.state().state.assembly.session.as_ref().is_some_and(|s| s.doc.is_loading())
        });
        self.app.run_steps(12);
    }

    fn frame(&mut self, name: &str) {
        self.case.frame(&mut self.app, name);
    }

    /// Turns the view, as an orbit does.
    fn look(&mut self, yaw: f32, pitch: f32) {
        let s = self.app.state_mut().state.assembly.session.as_mut().unwrap();
        s.viewport.camera.turn_to("Bench", yaw, pitch);
        self.app.state_mut().state.push(AppAction::Assembly(AssemblyAction::ZoomFit));
        self.app.run_steps(60);
    }

    fn screen(&self, world: [f32; 3]) -> Pos2 {
        let s = self.session();
        s.viewport.camera.project(Vec3::from_array(world), s.viewport.rect).unwrap()
    }

    /// Rests the pointer on a point of the assembly until the view answers for it.
    fn hover(&mut self, world: [f32; 3]) {
        let at = self.screen(world);
        self.app.hover_at(at);
        self.app.run_steps(8);
    }

    fn pick(&mut self, world: [f32; 3]) {
        self.hover(world);
        let at = self.screen(world);
        self.press(at);
    }

    fn press(&mut self, at: Pos2) {
        self.clicks += 1;
        ribbon::click_at(&mut self.app, at);
        self.app.run_steps(6);
        self.come_to_rest();
    }

    /// Waits until what the mates bury is found out and moved clear.
    fn come_to_rest(&mut self) {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(120);
        while self.session().doc.reach_pending() {
            assert!(std::time::Instant::now() < until, "the parts never came to rest");
            std::thread::sleep(std::time::Duration::from_millis(5));
            self.app.run_steps(1);
        }
        self.app.run_steps(2);
    }

    fn button(&mut self, label: &str) {
        let at = self.app.get_all_by_role_and_label(egui::accesskit::Role::Button, label).next();
        let at = at.unwrap_or_else(|| panic!("no button {label}")).rect().center();
        self.press(at);
    }

    /// Where the view draws the `i`th component, and where the assembly has it.
    fn shown(&self, i: usize) -> [f64; 3] {
        let s = self.session();
        let at = s.doc.table().world(s.components()[i]).translation;
        at.to_array().map(|v| (v * 1e6).round() / 1e6)
    }

    fn accepted(&self) -> (Vec<Placement>, usize, usize) {
        let doc = &self.session().doc;
        let placed = doc.assembly().components.iter().map(|c| c.placement).collect();
        (placed, doc.assembly().mates.len(), doc.undo_depth())
    }

    fn kinds(&self) -> Vec<PickKind> {
        let d = self.mate();
        [&d.a, &d.b, &d.c, &d.d].into_iter().flatten().map(|p| p.reference.unwrap().kind).collect()
    }

    /// The lights in the view, and how many parts are tinted whole.
    fn lit(&self) -> (Vec<Light>, usize) {
        let scene = self.session().scene.lock().unwrap();
        let whole = soliddraft_assembly::Instance::SELECTED | soliddraft_assembly::Instance::HOVERED;
        let tinted = scene.instances().iter().filter(|i| i.flags & whole != 0).count();
        (scene.lit().iter().map(|l| l.2).collect(), tinted)
    }
}

/// The review's own steps: the cover onto the block, on centre and down on its top.
fn cover_onto_block(size: Vec2, mode: theme::Mode) {
    let name = format!("mate-by-picking-{}-{mode:?}", size.x);
    let mut b = bench(&name, size, mode);
    let start = b.accepted();
    b.frame("0-start");
    b.clicks = 0;
    b.button("Mate");
    assert!(b.mate().open);

    // The face under the pointer lights, and nothing else of its part.
    b.hover([-15.0, -12.0, 50.0]);
    assert_eq!(b.lit(), (vec![Light::Hovered], 0));
    b.frame("1-face-under-the-pointer");
    // A hole seen from above is taken by its edge.
    b.pick([0.0, -10.0, 50.0]);
    assert_eq!(b.kinds(), [PickKind::Circle]);
    b.hover([90.0, -5.0, 8.0]);
    b.frame("2-one-picked");
    b.pick([90.0, -5.0, 8.0]);

    // Two round ones: Concentric, shown before OK with the assembly as it was. The cover is not
    // left inside the block, where it could not be taken hold of.
    assert_eq!((b.kinds(), b.mate().family), (vec![PickKind::Circle; 2], Family::Concentric));
    assert!(b.session().doc.previewed() && b.mate().error.is_none(), "{:?}", b.mate().error);
    assert_eq!(b.accepted(), start);
    let [x, y, z] = b.shown(COVER);
    assert_eq!([x, y], [0.0, 0.0]);
    assert!(z >= 50.0 || z <= -8.0, "the cover is clear of the block: {z}");
    b.frame("3-shown-before-ok");
    b.button("OK");
    assert_eq!((b.accepted().1, b.accepted().2), (start.1 + 1, start.2 + 1));
    assert_eq!(b.shown(COVER), [x, y, z], "what was shown is what was kept");
    assert!(b.mate().open && b.kinds().is_empty(), "ready for the next mate");
    b.frame("4-ready-for-the-next");

    // Two flat ones: Coincident, faces meeting.
    b.pick([-15.0, -12.0, 50.0]);
    b.look(-40.0, -32.0);
    b.clicks += 1; // the orbit
    b.pick([-15.0, -12.0, z as f32]);
    assert_eq!((b.kinds(), b.mate().family), (vec![PickKind::Plane; 2], Family::Coincident));
    assert_eq!(b.mate().alignment, Alignment::Opposed);
    b.look(-40.0, 32.0);
    assert_eq!(b.shown(COVER), [0.0, 0.0, 50.0]);
    b.frame("5-second-mate-shown");
    b.app.key_press(Key::Enter);
    b.app.run_steps(8);
    let kinds: Vec<&str> = b.session().doc.assembly().known_mates().map(Mate::kind).collect();
    assert_eq!(kinds, ["concentric", "coincident"]);
    b.frame("6-done");
    println!("{name}: {} clicks and keys for two mates", b.clicks + 1);
    assert!(b.clicks < 9, "two mates take {} clicks", b.clicks);
}

#[test]
fn a_cover_goes_onto_a_block_in_the_large_light_window() {
    cover_onto_block(vec2(1440.0, 900.0), theme::Mode::Light);
}

#[test]
fn a_cover_goes_onto_a_block_in_the_small_dark_window() {
    cover_onto_block(vec2(1280.0, 720.0), theme::Mode::Dark);
}

/// The other choices the picks make, the list they leave, Flip, and Cancel.
#[test]
fn the_picks_offer_what_fits_and_cancel_puts_everything_back() {
    let mut b = bench("mate-by-picking-choices", vec2(1280.0, 720.0), theme::Mode::Light);
    let start = b.accepted();
    b.button("Mate");
    // Flat and round: Tangent, whichever is picked first.
    b.pick([146.0, 0.0, 15.0]);
    b.pick([-15.0, -12.0, 50.0]);
    assert_eq!((b.kinds(), b.mate().family), (vec![PickKind::Cylinder, PickKind::Plane], Family::Tangent));
    assert!(b.session().doc.previewed(), "{:?}", b.mate().error);
    assert!((b.shown(PIN)[2] - 54.0).abs() < 1e-6, "the pin lies on the block: {:?}", b.shown(PIN));
    b.frame("1-tangent");

    // The list has what fits, the likely one first, and the rest behind one entry.
    let list = b.app.get_by_value("Tangent").rect().center();
    b.press(list);
    b.app.run_steps(6);
    let listed = |b: &Bench, label: &str| b.app.query_all_by_label(label).next().is_some();
    for fits in ["Distance", "Limit Distance", "Lock"] {
        assert!(listed(&b, fits), "{fits} is listed");
    }
    for not in ["Coincident", "Concentric", "Parallel", "Perpendicular", "Gear", "Screw"] {
        assert!(!listed(&b, not), "{not} is not");
    }
    b.frame("2-types-that-fit");
    let more = b.app.get_by_label_contains("More types").rect().center();
    b.press(more);
    b.app.run_steps(6);
    for rare in ["Gear", "Rack and Pinion", "Screw", "Hinge", "Cam"] {
        assert!(listed(&b, rare), "{rare} is reached");
    }
    b.frame("3-more-types");
    // A type chosen by hand is shown at once, and a distance starts as it is.
    b.button("Distance");
    assert_eq!((b.mate().family, b.mate().by_hand), (Family::Distance, true));
    assert!(b.session().doc.previewed(), "{:?}", b.mate().error);

    // Escape closes the tool and leaves the assembly as it was, to the bit.
    b.app.key_press(Key::Escape);
    b.app.run_steps(8);
    assert!(!b.mate().open);
    assert_eq!(b.accepted(), start);
    let worlds = |b: &Bench| (0..3).map(|i| b.session().doc.table().world(b.session().components()[i])).collect();
    let before: Vec<Placement> = start.0.clone();
    let after: Vec<Placement> = worlds(&b);
    assert_eq!(after, before);

    // Two faces that look the same way: the part keeps its turn, and Flip turns it over.
    b.button("Mate");
    b.pick([-15.0, -12.0, 50.0]);
    b.pick([75.0, -12.0, 8.0]);
    assert_eq!((b.mate().family, b.mate().alignment), (Family::Coincident, Alignment::Aligned));
    let cover = |b: &Bench| b.session().doc.table().world(b.session().components()[COVER]).rotation;
    let upright = cover(&b);
    assert_eq!(upright, glam::DQuat::IDENTITY);
    b.frame("4-nearest-turn");
    b.button("Flip");
    assert_eq!(b.mate().alignment, Alignment::Opposed);
    assert!((cover(&b) * glam::DVec3::Z).z < -0.999, "{:?}", cover(&b));
    b.frame("5-flipped");
    b.button("Cancel");
    assert_eq!(b.accepted(), start);

    // The pin's round edge on the block's top: the edge itself lies in the face, so the pin
    // stands as it stood.
    b.button("Mate");
    b.pick([146.0, 0.0, 30.0]);
    b.pick([-15.0, -12.0, 50.0]);
    assert_eq!((b.kinds(), b.mate().family), (vec![PickKind::Circle, PickKind::Plane], Family::Coincident));
    assert!(b.session().doc.previewed(), "{:?}", b.mate().error);
    let pin = b.session().doc.table().world(b.session().components()[PIN]);
    assert_eq!(pin.rotation, glam::DQuat::IDENTITY);
    assert!((b.shown(PIN)[2] - 20.0).abs() < 1e-6, "its top edge is level with the face: {:?}", b.shown(PIN));
    b.frame("6-round-edge-on-a-face");
    b.button("Cancel");
    assert_eq!(b.accepted(), start);

    // The rim of the bore, picked from above, on the cover's top: the cover stays level.
    b.button("Mate");
    b.pick([0.0, -10.0, 50.0]);
    b.pick([75.0, -12.0, 8.0]);
    assert_eq!((b.kinds(), b.mate().family), (vec![PickKind::Circle, PickKind::Plane], Family::Coincident));
    assert!(b.session().doc.previewed(), "{:?}", b.mate().error);
    let level = (cover(&b) * glam::DVec3::Z).z;
    assert!((level.abs() - 1.0).abs() < 1e-12, "the cover is not tipped: {:?}", cover(&b));
    b.frame("7-bore-rim-on-a-face");
    b.button("Cancel");
    assert_eq!(b.accepted(), start);
}

/// Settings of one mate do not reach the next, a typed distance stays when a pick changes, Flip
/// is there only where it does something, and a type keeps the picks it can read.
#[test]
fn each_mate_starts_afresh_and_keeps_what_was_typed() {
    let mut b = bench("mate-by-picking-settings", vec2(1280.0, 720.0), theme::Mode::Light);
    let has_flip = |b: &Bench| b.app.query_by_role_and_label(egui::accesskit::Role::Button, "Flip").is_some();
    b.button("Mate");
    b.pick([0.0, -10.0, 50.0]);
    b.pick([90.0, -5.0, 8.0]);
    assert!(has_flip(&b));
    b.app.state_mut().state.assembly.mate.lock_rotation = true;
    b.app.run_steps(4);
    b.button("OK");
    assert!(b.kinds().is_empty() && !b.mate().lock_rotation && b.mate().distance == "0 mm");
    b.button("Cancel");
    b.app.state_mut().state.push(AppAction::Assembly(AssemblyAction::Undo));
    b.app.run_steps(12);

    // A corner points no way, so there is nothing to flip.
    b.button("Mate");
    b.pick([-15.0, -12.0, 50.0]);
    b.pick([60.0, -20.0, 8.0]);
    assert_eq!(b.kinds(), [PickKind::Plane, PickKind::Point]);
    assert!(!has_flip(&b));
    // A distance that is typed is not measured over when the second pick changes.
    let list = b.app.get_by_value("Coincident").rect().center();
    b.press(list);
    b.button("Distance");
    // The distance has the bar's number box at this width too, and the keyboard with it.
    let field = b.app.get_by_label("Mate value");
    assert!(field.is_focused(), "the distance is typed at once");
    let (from, bar) = (field.rect().left(), b.app.get_by_label("Active tool: Mate").rect());
    assert!(from > bar.right() && from < bar.right() + 100.0, "right after the tool's name: {from} {bar:?}");
    b.app.event(egui::Event::Text("12".into()));
    b.app.run_steps(6);
    // The cover shows where the mate would put it.
    let [x, y, z] = b.shown(COVER).map(|v| v as f32);
    b.pick([x - 15.0, y - 12.0, z + 8.0]);
    assert_eq!((b.kinds(), b.mate().distance.as_str()), (vec![PickKind::Plane; 2], "12 mm"));
    b.button("Cancel");
}

/// What is held is read where it is now when the type or a pick changes, and a part is inserted
/// beside where the others are, not beside where a mate that is not accepted shows them.
#[test]
fn picks_and_inserts_go_by_where_the_parts_are() {
    let mut b = bench("mate-by-picking-moved", vec2(1280.0, 720.0), theme::Mode::Light);
    b.button("Mate");
    b.pick([-15.0, -12.0, 50.0]);
    b.pick([75.0, -12.0, 8.0]);
    assert_eq!((b.mate().family, b.mate().alignment), (Family::Coincident, Alignment::Aligned));
    // The cover is turned over while both are held.
    let over = Placement::new(glam::DQuat::from_rotation_x(std::f64::consts::PI), glam::DVec3::new(90.0, 0.0, 8.0));
    let s = b.app.state_mut().state.assembly.session.as_mut().unwrap();
    let cover = s.doc.table().path(s.components()[COVER]);
    s.doc.move_to(&[(cover, over)]).unwrap();
    b.app.run_steps(12);
    let list = b.app.get_by_value("Coincident").rect().center();
    b.press(list);
    b.button("Parallel");
    assert_eq!((b.mate().family, b.mate().alignment), (Family::Parallel, Alignment::Opposed));
    b.button("Cancel");

    b.button("Mate");
    b.pick([0.0, -10.0, 50.0]);
    b.pick([146.0, 0.0, 30.0]);
    assert!(b.session().doc.previewed(), "{:?}", b.mate().error);
    assert_eq!(b.shown(PIN)[..2], [0.0, 0.0], "the pin shows in the bore");
    let pin = b.case.path("pin.dwprt");
    tool(&mut b.app.state_mut().state, "insert_component", json!({ "paths": [pin] }));
    b.app.run_steps(12);
    // The pin stands at 150, 4 mm to either side: the new one is past it.
    let new = b.session().doc.assembly().components.last().unwrap().placement.translation.x;
    assert!(new - 4.0 > 154.0, "{new}");
}

/// A pair that cannot be solved is said before OK, in plain words, and changes nothing.
#[test]
fn a_pair_that_cannot_hold_is_said_before_ok() {
    let mut b = bench("mate-by-picking-refused", vec2(1280.0, 720.0), theme::Mode::Dark);
    b.button("Mate");
    b.pick([0.0, -10.0, 50.0]);
    b.pick([90.0, -5.0, 8.0]);
    b.button("OK");
    let kept = b.accepted();
    // The cover's middle is held on the bore's centre, so it cannot go to a hole at the side.
    let z = b.shown(COVER)[2] as f32;
    b.pick([-22.0, 8.0, 50.0]);
    assert_eq!(b.kinds(), [PickKind::Circle]);
    b.look(-40.0, -32.0);
    b.pick([0.0, -5.0, z]);
    assert_eq!((b.kinds(), b.mate().family), (vec![PickKind::Circle; 2], Family::Concentric));
    let said = b.mate().error.clone().expect("said before OK");
    assert!(said.contains("Concentric1") && !said.contains('_'), "{said}");
    assert!(!b.session().doc.previewed());
    assert_eq!(b.accepted(), kept);
    b.frame("1-said-before-ok");
    b.button("OK");
    assert_eq!(b.accepted(), kept);
    assert_eq!(b.mate().error.as_deref(), Some(said.as_str()));
}

/// Two flat faces that look the same way, the second 42 mm below the first: the distance is 42 and
/// not -42, choosing it moves nothing, and Flip takes the part to the other side. The mate is then
/// changed where the tree lists it.
#[test]
fn a_distance_is_never_negative_and_flips_to_the_other_side() {
    let mut b = bench("mate-by-picking-distance", vec2(1440.0, 900.0), theme::Mode::Light);
    let start = b.accepted();
    b.button("Mate");
    b.pick([-15.0, -12.0, 50.0]);
    b.pick([75.0, -12.0, 8.0]);
    let list = b.app.get_by_value("Coincident").rect().center();
    b.press(list);
    b.button("Distance");
    assert_eq!((b.mate().distance.as_str(), b.mate().flipped), ("42 mm", true));
    assert_eq!(b.shown(COVER), [90.0, 0.0, 0.0], "a distance starts as it is");
    b.frame("1-as-it-is");
    b.app.event(egui::Event::Text("20".into()));
    b.app.run_steps(6);
    assert_eq!(b.shown(COVER)[2], 22.0, "its top is 20 mm below the block's");
    b.button("Flip");
    assert_eq!(b.shown(COVER)[2], 62.0, "and now 20 mm above it");
    b.frame("2-flipped");
    b.button("OK");
    assert_eq!((b.accepted().1, b.accepted().2), (start.1 + 1, start.2 + 1));

    // Mate pressed for the next one finds the tool open and empty, and leaves it so.
    b.button("Mate");
    assert!(b.mate().open && b.kinds().is_empty());
    b.button("Cancel");
    assert!(!b.mate().open);

    let row = b.app.get_by_role_and_label(egui::accesskit::Role::Button, "Distance1").rect().center();
    // Long enough after Cancel that the two clicks are no triple.
    b.app.run_steps(40);
    ribbon::double_click_at(&mut b.app, row);
    b.app.run_steps(6);
    assert_eq!((b.mate().open, b.mate().distance.as_str(), b.mate().flipped), (true, "20 mm", false));
    assert!(b.app.get_by_label("Mate value").is_focused(), "its value is typed at once");
    // A negative distance is the same distance on the other side.
    b.app.event(egui::Event::Text("-5".into()));
    b.app.run_steps(6);
    assert_eq!(b.shown(COVER)[2], 37.0);
    b.frame("3-edited-in-the-tree");
    b.app.key_press(Key::Enter);
    b.app.run_steps(8);
    assert!(!b.mate().open);
    let s = b.session();
    let Mate::Distance { distance, flipped, .. } = s.doc.assembly().known_mates().next().unwrap() else {
        panic!("one distance mate")
    };
    assert_eq!((distance.text(), *flipped), ("5 mm", true));
    assert_eq!((b.accepted().1, b.accepted().2), (start.1 + 1, start.2 + 2));
    // Opened and closed without a change it leaves no step to undo.
    ribbon::double_click_at(&mut b.app, row);
    b.app.run_steps(6);
    b.app.key_press(Key::Enter);
    b.app.run_steps(8);
    assert!(!b.mate().open);
    assert_eq!(b.accepted().2, start.2 + 2);
    b.app.state_mut().state.push(AppAction::Undo);
    b.app.run_steps(12);
    assert_eq!((b.shown(COVER)[2], b.accepted().1), (62.0, start.1 + 1), "one undo takes back one edit");
}

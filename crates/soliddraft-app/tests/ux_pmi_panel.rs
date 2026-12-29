//! The P1 bracket's fourteen items of manufacturing information put on the part by hand
//! in the real app. The Manufacturing information pane opens from its button on the side
//! rail, below Props, and stands in the side column beside the viewport; the Inspect
//! ribbon has no entry for it. Every face is picked in the viewport and every value is
//! picked from a list: nothing is typed but the material note, and every item takes its
//! name from its kind. The part then lists each item as a drawing writes it, with the
//! distances that locate the bore and the holes, and writes all fourteen into its STEP
//! file. Frames land under `target/ribbon-acceptance/ux-pmi-panel/`.

use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::Pos2;
use egui_kittest::kittest::Queryable;
use glam::Vec3;
use serde_json::{Value, json};
use soliddraft_app::app_tools::AppTools;
use soliddraft_app::document::{Document, Selection};
use soliddraft_app::state::{AppAction, AppState};
use soliddraft_assistant::{Caller, tools::call_checked};
use soliddraft_kernel_api::{FaceId, SurfaceKind};

#[path = "support/ui.rs"]
mod ribbon;

use ribbon::App;

const HANG_GUARD: Duration = Duration::from_secs(600);
const VIEWS: [&str; 7] =
    ["view_isometric", "view_front", "view_back", "view_left", "view_right", "view_top", "view_bottom"];

/// The bracket, built with the canonical scenario's steps.
fn bracket() -> Document {
    let kernel = Arc::new(soliddraft_kernel_catallax::CatallaxKernel::with_diagnostics(20_000_000));
    let mut state = AppState::new(Document::new("P1 bracket", kernel.clone()));
    let scenario: Value = serde_json::from_str(include_str!("../../../ci/scenarios/canonical-p1.json")).unwrap();
    for step in scenario["steps"].as_array().unwrap() {
        let tool = step["tool"].as_str().unwrap();
        let caller = Caller::Mcp { client: "ux-pmi-panel".into() };
        let out = call_checked(&mut AppTools { state: &mut state }, tool, step["arguments"].clone(), &caller);
        assert!(!out.is_error, "{tool}: {}", out.content);
        if step["label"] == "original" {
            break;
        }
    }
    std::mem::replace(&mut state.doc, Document::new("Empty", kernel))
}

fn settle(app: &mut App) {
    let start = Instant::now();
    while app.state().state.doc.proof_pending() {
        assert!(start.elapsed() < HANG_GUARD, "still rebuilding");
        app.step();
    }
    app.run_steps(20);
}

/// The one face of `surface` whose centroid is at `at`; `None` is any value.
fn face(app: &App, surface: SurfaceKind, at: [Option<f64>; 3]) -> FaceId {
    let found: Vec<FaceId> = app
        .state()
        .state
        .doc
        .faces
        .iter()
        .filter(|f| f.surface == surface)
        .filter(|f| {
            let c = [f.centroid.x, f.centroid.y, f.centroid.z].map(f64::from);
            at.iter().zip(c).all(|(want, have)| want.is_none_or(|want| (want - have).abs() < 1e-3))
        })
        .map(|f| f.id)
        .collect();
    assert_eq!(found.len(), 1, "one {surface:?} face at {at:?}, found {}", found.len());
    found[0]
}

/// A face to pick: which face, and points of it to try clicking.
struct Target {
    face: FaceId,
    points: Vec<Vec3>,
}

fn plane(app: &App, at: [Option<f64>; 3], points: &[[f32; 3]]) -> Target {
    Target { face: face(app, SurfaceKind::Plane, at), points: points.iter().copied().map(Vec3::from).collect() }
}

/// A round face about an axis along `axis` (0 for x, 1 for y, 2 for z) through `centre`:
/// points all round its wall at a few places along the axis.
fn round(app: &App, at: [Option<f64>; 3], axis: usize, centre: [f32; 3], radius: f32, along: &[f32]) -> Target {
    let mut points = Vec::new();
    for &place in along {
        for step in 0..12 {
            let angle = step as f32 * std::f32::consts::TAU / 12.0;
            let (a, b) = (radius * angle.cos(), radius * angle.sin());
            let mut point = centre;
            point[axis] = place;
            point[(axis + 1) % 3] += a;
            point[(axis + 2) % 3] += b;
            points.push(Vec3::from(point));
        }
    }
    Target { face: face(app, SurfaceKind::Cylinder, at), points }
}

/// A way to look at the part: a standard view, or the part turned by hand to a yaw and
/// a pitch in degrees.
#[derive(Clone, Copy, Debug)]
enum Look {
    View(&'static str),
    Turned(f32, f32),
}

fn look(app: &mut App, look: Look) {
    match look {
        Look::View(view) => ribbon::run_command(app, view),
        Look::Turned(yaw, pitch) => {
            let camera = &mut app.state_mut().state.viewport.camera;
            camera.orbit(0.0, 0.0);
            camera.yaw = yaw.to_radians();
            camera.pitch = pitch.to_radians();
        }
    }
    ribbon::run_command(app, "zoom_fit");
    settle(app);
}

/// The standard views, then the part turned to yaws and pitches in degrees.
fn ways() -> impl Iterator<Item = Look> {
    let turned = [-90.0_f32, 90.0, -45.0, -135.0, 45.0, 135.0, 0.0, 180.0]
        .into_iter()
        .flat_map(|yaw| [-25.0_f32, 25.0].map(|pitch| Look::Turned(yaw, pitch)));
    VIEWS.into_iter().map(Look::View).chain(turned)
}

/// The display mesh's triangles with the pick id of each one's face.
fn triangles(app: &App) -> Vec<([Vec3; 3], u32)> {
    let doc = &app.state().state.doc;
    doc.meshes
        .values()
        .flat_map(|mesh| {
            mesh.indices
                .as_chunks::<3>()
                .0
                .iter()
                .map(|tri| (tri.map(|i| mesh.positions[i as usize]), mesh.face_picks[tri[0] as usize]))
        })
        .collect()
}

/// The pick id of the nearest triangle the ray meets, and how far along it is.
fn first_hit(triangles: &[([Vec3; 3], u32)], origin: Vec3, along: Vec3) -> Option<(f32, u32)> {
    triangles
        .iter()
        .filter_map(|([a, b, c], pick)| hit(origin, along, *a, *b, *c).map(|t| (t, *pick)))
        .min_by(|x, y| x.0.total_cmp(&y.0))
}

/// How near an edge takes a click from the face beside it, in points, with a little over.
const EDGE_TAKES: f32 = 6.0;

/// Points all round a click, at the distance from which an edge would take it.
fn round_a_click() -> impl Iterator<Item = egui::Vec2> {
    (0..12).map(|step| EDGE_TAKES * egui::Vec2::angled(step as f32 * std::f32::consts::TAU / 12.0))
}

/// Turns of the part from which nothing hides `world` on `face` and the face is wide enough
/// there to click clear of its edges, nearest the face's outward normal there first.
fn sightlines(app: &App, face: FaceId, world: Vec3) -> Vec<Look> {
    let Some(pick) = app.state().state.doc.pick_of_face(face) else {
        return Vec::new();
    };
    let triangles = triangles(app);
    let viewport = &app.state().state.viewport;
    // The part is fitted to the view from every side, so this is near enough for all of them.
    let scale = viewport.camera.mm_per_point(viewport.rect.height());
    let normal = triangles
        .iter()
        .filter(|(_, p)| *p == pick)
        .min_by(|(x, _), (y, _)| {
            let centre = |t: &[Vec3; 3]| (t[0] + t[1] + t[2]) / 3.0;
            centre(x).distance(world).total_cmp(&centre(y).distance(world))
        })
        .map(|([a, b, c], _)| (*b - *a).cross(*c - *a).normalize_or_zero());
    let Some(normal) = normal else {
        return Vec::new();
    };
    let mut ways: Vec<(f32, f32, f32)> = (0..24)
        .flat_map(|yaw| (-5..=5).map(move |pitch| (yaw as f32 * 15.0, pitch as f32 * 15.0)))
        .map(|(yaw, pitch)| {
            let (y, p) = (yaw.to_radians(), pitch.to_radians());
            let from = Vec3::new(p.cos() * y.cos(), p.cos() * y.sin(), p.sin());
            (from.dot(normal), yaw, pitch)
        })
        .filter(|(facing, _, _)| *facing > 0.15)
        .collect();
    ways.sort_by(|x, y| y.0.total_cmp(&x.0));
    ways.into_iter()
        .filter(|(_, yaw, pitch)| {
            let (y, p) = (yaw.to_radians(), pitch.to_radians());
            let from = Vec3::new(p.cos() * y.cos(), p.cos() * y.sin(), p.sin());
            let reach = 1000.0;
            let right = Vec3::new(-y.sin(), y.cos(), 0.0);
            let up = from.cross(right);
            let on_face = |to: Vec3| first_hit(&triangles, to + from * reach, -from).filter(|(_, hit)| *hit == pick);
            on_face(world).is_some_and(|(t, _)| (t - reach).abs() < 0.5)
                && round_a_click().all(|at| on_face(world + (right * at.x + up * at.y) * scale).is_some())
        })
        .map(|(_, yaw, pitch)| Look::Turned(yaw, pitch))
        .collect()
}

/// Whether `world` is on screen and the display mesh's nearest triangle under it and all
/// round it, along the camera's rays, belongs to `face`.
fn shown(app: &App, face: FaceId, world: Vec3) -> bool {
    let state = &app.state().state;
    let (camera, rect) = (&state.viewport.camera, state.viewport.rect);
    let Some(at) = camera.project(world, rect).filter(|at| rect.shrink(4.0).contains(*at)) else {
        return false;
    };
    let Some(pick) = state.doc.pick_of_face(face) else {
        return false;
    };
    let triangles = triangles(app);
    std::iter::once(egui::Vec2::ZERO).chain(round_a_click()).all(|off| {
        let (origin, along) = camera.ray(at + off, rect);
        first_hit(&triangles, origin, along).is_some_and(|(_, hit)| hit == pick)
    })
}

/// Möller-Trumbore: the distance along the ray to the triangle, if it is hit.
fn hit(origin: Vec3, along: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Option<f32> {
    let (ab, ac) = (b - a, c - a);
    let p = along.cross(ac);
    let det = ab.dot(p);
    if det.abs() < 1e-12 {
        return None;
    }
    let s = origin - a;
    let u = s.dot(p) / det;
    let q = s.cross(ab);
    let v = along.dot(q) / det;
    let t = ac.dot(q) / det;
    (u >= 0.0 && v >= 0.0 && u + v <= 1.0 && t > 0.0).then_some(t)
}

/// Clicks a point of the part if it is on screen, and says whether that selected `face`.
fn try_point(app: &mut App, face: FaceId, world: Vec3) -> Option<(Pos2, bool)> {
    // Nothing selected: a selection shows its feature's dimensions over the part, and a
    // click on one of those is not a click on a face. The pause keeps two clicks from
    // reading as a double click.
    app.state_mut().state.push(AppAction::Select(None));
    app.run_steps(30);
    let rect = app.state().state.viewport.rect;
    let at = app.state().state.viewport.camera.project(world, rect).filter(|at| rect.contains(*at))?;
    ribbon::pick_at(app, at);
    app.run_steps(2);
    Some((at, app.state().state.doc.selection == Some(Selection::Face(face))))
}

thread_local! {
    /// Where each face was found last time, so a face picked twice is searched once.
    static FOUND: std::cell::RefCell<std::collections::BTreeMap<FaceId, (Look, Vec3)>> = Default::default();
}

/// Finds a view and a screen point where a click selects the target's face, and leaves
/// the app in that view.
fn find(app: &mut App, target: &Target) -> Pos2 {
    if let Some((known, world)) = FOUND.with(|found| found.borrow().get(&target.face).copied()) {
        look(app, known);
        if let Some((at, true)) = try_point(app, target.face, world) {
            return at;
        }
    }
    // Directly: for a point of the face, a direction the display mesh shows it from clear of
    // its edges, turned to and clicked once.
    for &world in &target.points {
        for way in sightlines(app, target.face, world) {
            look(app, way);
            if !shown(app, target.face, world) {
                continue;
            }
            if let Some((at, true)) = try_point(app, target.face, world) {
                FOUND.with(|found| found.borrow_mut().insert(target.face, (way, world)));
                return at;
            }
        }
    }
    // Should that miss: the standard views, then the part turned by hand to look into
    // what they hide, such as the underside of a slot, clicking every point.
    let mut seen = Vec::new();
    for way in ways() {
        look(app, way);
        for world in &target.points {
            match try_point(app, target.face, *world) {
                Some((at, true)) => {
                    FOUND.with(|found| found.borrow_mut().insert(target.face, (way, *world)));
                    return at;
                }
                Some((_, false)) => {
                    let doc = &app.state().state.doc;
                    let title = doc.selection.and_then(|s| doc.describe(s)).map_or("nothing".into(), |d| d.title);
                    seen.push(format!("{way:?}: {title}"));
                }
                None => {}
            }
        }
    }
    let wanted = app.state().state.doc.describe(Selection::Face(target.face)).map(|d| d.title);
    panic!("no view shows a point of {wanted:?}; the clicks selected {seen:?}");
}

/// The remove buttons of the pane's pick tables: one for each picked face.
fn picked(app: &App) -> usize {
    app.query_all(egui_kittest::kittest::By::new().predicate(|n| n.label().is_some_and(|l| l.starts_with("Remove "))))
        .count()
}

/// Picks the target's face in the viewport, as a person does.
fn pick(app: &mut App, target: &Target) {
    let before = picked(app);
    // The face is found with the pane closed, so a miss on the way picks nothing. The
    // rail's button hides the pane and shows it again.
    ribbon::click_button(app, "Manufacturing information", ribbon::left_bar(app));
    app.run_steps(4);
    assert!(!app.state().state.pmi.open);
    let at = find(app, target);
    app.state_mut().state.push(AppAction::Select(None));
    app.run_steps(4);
    ribbon::click_button(app, "Manufacturing information", ribbon::left_bar(app));
    app.run_steps(4);
    ribbon::pick_at(app, at);
    app.run_steps(4);
    assert_eq!(app.state().state.doc.selection, Some(Selection::Face(target.face)));
    assert_eq!(picked(app), before + 1, "the face joins the table taking picks");
}

fn press(app: &mut App, label: &str) {
    ribbon::click_button(app, label, ribbon::window(app));
    app.run_steps(4);
}

/// Ticks the box named `label`.
fn tick(app: &mut App, label: &str) {
    let rect = app.get_by_label(label).rect();
    ribbon::click_at(app, rect.left_center() + egui::vec2(9.0, 0.0));
    app.run_steps(4);
}

/// Picks `entry` from the pane's list named `list`.
fn choose(app: &mut App, list: &str, entry: &str) {
    let combo = app.get_by_label(list).rect();
    ribbon::click_at(app, combo.center());
    app.run_steps(6);
    // The list's entries are drawn last, over the pane. One far down a long list is
    // scrolled to first.
    let last = || egui_kittest::kittest::By::new().role(egui::accesskit::Role::Button).label(entry);
    app.query_all(last()).last().unwrap_or_else(|| panic!("{list} offers {entry}")).scroll_to_me();
    app.run_steps(24);
    let at = app.query_all(last()).last().unwrap().rect();
    ribbon::click_at(app, at.center());
    app.run_steps(4);
}

fn add(app: &mut App) {
    let before = app.state().state.doc.model().pmi().items.len();
    press(app, "Add");
    let state = &app.state().state;
    assert_eq!(state.doc.model().pmi().items.len(), before + 1, "the item is added");
    assert_eq!(picked(app), 0, "the form is empty again");
}

fn callouts(app: &App) -> Vec<(String, String)> {
    app.state()
        .state
        .doc
        .model()
        .pmi_rows()
        .into_iter()
        .map(|row| {
            assert_eq!(row.problem, None, "{}", row.item.id);
            (row.item.id.clone(), row.callout())
        })
        .collect()
}

/// The face an item was just put on stays selected. A click on it for the next item, or after
/// Clear, is a pick like any other: nothing has to be clicked in between.
#[test]
fn a_click_on_the_face_that_is_still_selected_is_taken() {
    let case = ribbon::case("ux-pmi-same-face");
    let mut app = ribbon::app(ribbon::plate());
    case.run(&mut app, |app| {
        settle(app);
        ribbon::switch_workspace(app, "inspect");
        let top = plane(app, [None, None, Some(20.0)], &[[12.0, 8.0, 20.0], [-12.0, 8.0, 20.0], [40.0, 30.0, 20.0]]);
        let at = find(app, &top);
        app.state_mut().state.push(AppAction::Select(None));
        app.run_steps(4);
        ribbon::click_button(app, "Manufacturing information", ribbon::left_bar(app));
        app.run_steps(8);
        ribbon::pmi_sections(app, &["Add item"]);
        let click = |app: &mut App| {
            // Long enough after the last click not to be the second of a double click.
            app.run_steps(30);
            ribbon::pick_at(app, at);
            app.run_steps(4);
            assert_eq!(app.state().state.doc.selection, Some(Selection::Face(top.face)));
            assert_eq!(picked(app), 1, "the face is in the form once");
        };
        click(app);
        add(app);
        choose(app, "Kind", "Geometric tolerance");
        assert_eq!(app.state().state.doc.selection, Some(Selection::Face(top.face)), "it is still selected");
        click(app);
        case.frame(app, "picked-again");
        press(app, "Clear");
        assert_eq!(picked(app), 0);
        click(app);
        click(app);
    });
}

#[test]
fn a_person_puts_the_bracket_s_fourteen_items_on_its_faces() {
    let case = ribbon::case("ux-pmi-panel");
    let mut app = ribbon::app(bracket());
    case.run(&mut app, |app| {
        settle(app);
        // The pane's button is on the side rail, below Props, and the Inspect ribbon has
        // no entry for it.
        ribbon::switch_workspace(app, "inspect");
        let rail = ribbon::left_bar(app);
        let button = ribbon::control(app, "Manufacturing information", rail).rect;
        let props = ribbon::control(app, "Props", rail).rect;
        assert!(button.top() >= props.bottom() - 1.0, "below Props: {button:?} under {props:?}");
        assert_eq!(app.query_all_by_label("Manufacturing information").count(), 1, "the rail's button only");
        ribbon::click_at(app, button.center());
        app.run_steps(8);
        assert!(app.state().state.pmi.open, "the button shows the pane");
        assert!(app.state().state.pane_shown(soliddraft_app::panels::Pane::Tree), "beside the panes already open");
        // The pane stands in the side column: the viewport begins where it ends.
        let kind = app.get_by_label("Kind").rect();
        assert!(kind.right() <= app.state().state.viewport.rect.left(), "the form is beside the viewport, not over it");
        case.frame(app, "00-pane-on-the-rail");
        ribbon::pmi_sections(app, &["Add item"]);

        let a = plane(app, [None, None, Some(0.0)], &[[20.0, 20.0, 0.0], [42.0, 8.0, 0.0]]);
        let b = plane(app, [None, Some(0.0), None], &[[10.0, 0.0, 15.0], [50.0, 0.0, 26.0], [8.0, 0.0, 2.0]]);
        let c = plane(
            app,
            [Some(0.0), None, None],
            &[[0.0, 20.0, 2.5], [0.0, 31.0, 3.5], [0.0, 2.5, 22.0], [0.0, 1.5, 12.0], [0.0, 36.0, 1.5]],
        );
        let bore = round(app, [Some(30.0), Some(25.0), Some(7.5)], 2, [30.0, 25.0, 0.0], 4.0, &[13.0, 9.0]);
        let boss = round(app, [Some(30.0), Some(25.0), Some(10.0)], 2, [30.0, 25.0, 0.0], 8.0, &[10.0]);
        let boss_top = plane(
            app,
            [Some(30.0), Some(25.0), Some(15.0)],
            &[[36.0, 25.0, 15.0], [30.0, 31.0, 15.0], [24.5, 25.0, 15.0]],
        );
        let holes: Vec<Target> = [[10.0, 12.0], [10.0, 32.0], [50.0, 12.0], [50.0, 32.0]]
            .into_iter()
            .map(|[x, y]| round(app, [Some(x), Some(y), Some(2.5)], 2, [x as f32, y as f32, 0.0], 2.0, &[4.0, 1.0]))
            .collect();
        let across = |z: f32| [[30.0, 0.6, z], [26.0, 2.5, z], [34.0, 4.2, z], [30.0, 4.4, z]];
        let slot_low = plane(app, [Some(30.0), Some(2.5), Some(15.0)], &across(15.0));
        let slot_high = plane(app, [Some(30.0), Some(2.5), Some(21.0)], &across(21.0));
        // The slot's ends are half cylinders about x = 23 and x = 37 at z = 18.
        let end = |app: &App, low: bool| {
            let found: Vec<FaceId> = app
                .state()
                .state
                .doc
                .faces
                .iter()
                .filter(|f| f.surface == SurfaceKind::Cylinder && (f.centroid.z - 18.0).abs() < 1e-3)
                .filter(|f| (f.centroid.x < 30.0) == low)
                .map(|f| f.id)
                .collect();
            assert_eq!(found.len(), 1, "one slot end");
            let x = if low { 23.0 } else { 37.0 };
            let points =
                [1.0_f32, 4.0].into_iter().map(|y| Vec3::new(if low { x - 3.0 } else { x + 3.0 }, y, 18.0)).collect();
            Target { face: found[0], points }
        };
        let slot_ends = [end(app, true), end(app, false)];

        // Datums A, B and C. The letter is the next free one; the kind is Datum until one
        // is chosen.
        for datum in [&a, &b, &c] {
            pick(app, datum);
            add(app);
        }
        case.frame(app, "01-datums");

        // The bore: its diameter with a fit, its finish and its position. A round face
        // picked first makes the form a diameter.
        pick(app, &bore);
        assert_eq!(
            app.state().state.pmi.kind,
            soliddraft_app::pmi::panel::Kind::Diameter,
            "a round face asks for its size"
        );
        choose(app, "Tolerance", "H7");
        add(app);
        choose(app, "Kind", "Surface finish");
        pick(app, &bore);
        choose(app, "Roughness", "Ra 1.6");
        add(app);
        choose(app, "Kind", "Geometric tolerance");
        pick(app, &bore);
        choose(app, "Characteristic", "Position");
        choose(app, "Value", "0.05");
        tick(app, "\u{d8} zone");
        for datum in ["A", "B", "C"] {
            press(app, &format!("Reference {datum}"));
        }
        add(app);

        // The boss: its diameter, and its top from datum A. From hands on to To.
        choose(app, "Kind", "Diameter");
        pick(app, &boss);
        choose(app, "Tolerance", "\u{b1}0.1");
        add(app);
        choose(app, "Kind", "Distance");
        pick(app, &a);
        pick(app, &boss_top);
        choose(app, "Tolerance", "\u{b1}0.1");
        add(app);
        case.frame(app, "02-bore-and-boss");

        // The four holes as a pattern: their diameter, through, and their position.
        choose(app, "Kind", "Diameter");
        for hole in &holes {
            pick(app, hole);
        }
        choose(app, "Tolerance", "+0.1/0");
        tick(app, "Through");
        add(app);
        choose(app, "Kind", "Geometric tolerance");
        for hole in &holes {
            pick(app, hole);
        }
        choose(app, "Characteristic", "Position");
        choose(app, "Value", "0.2");
        tick(app, "\u{d8} zone");
        for datum in ["A", "B", "C"] {
            press(app, &format!("Reference {datum}"));
        }
        add(app);

        // The slot as one item, and its centre from datum A.
        choose(app, "Kind", "Slot");
        for side in [&slot_low, &slot_high, &slot_ends[0], &slot_ends[1]] {
            pick(app, side);
        }
        choose(app, "Tolerance", "+0.1/0");
        add(app);
        choose(app, "Kind", "Distance");
        pick(app, &a);
        pick(app, &slot_low);
        pick(app, &slot_high);
        // The form has the choice twice: where the distance starts and, below it, where
        // it ends. The slot's centre is where it ends.
        let ends_at = app
            .get_all_by_role_and_label(egui::accesskit::Role::Button, "Middle")
            .map(|node| node.rect())
            .max_by(|a, b| a.top().total_cmp(&b.top()))
            .expect("the form offers the middle of two faces");
        ribbon::click_at(app, ends_at.center());
        app.run_steps(4);
        choose(app, "Tolerance", "\u{b1}0.1");
        add(app);

        // Flatness of A and perpendicularity of B to A.
        choose(app, "Kind", "Geometric tolerance");
        pick(app, &a);
        choose(app, "Characteristic", "Flatness");
        choose(app, "Value", "0.05");
        add(app);
        choose(app, "Kind", "Geometric tolerance");
        pick(app, &b);
        choose(app, "Characteristic", "Perpendicularity");
        choose(app, "Value", "0.1");
        press(app, "Reference A");
        add(app);

        // The notes of the part: the general tolerance and a common note are picked, and
        // the material, which the part has not been given, is typed.
        ribbon::pmi_sections(app, &["Part notes"]);
        choose(app, "General tolerance", "ISO 2768-m");
        choose(app, "Material note", "Other");
        ribbon::type_field(app, "Other material note", "6061-T6");
        choose(app, "Common note", "Break sharp edges");

        ribbon::run_command(app, "view_isometric");
        ribbon::run_command(app, "zoom_fit");
        settle(app);
        ribbon::pmi_sections(app, &["Items"]);
        case.frame(app, "03-fourteen-items");

        // Each name is the kind's, numbered from the second of a kind.
        let expected = [
            ("Datum A", "Datum A"),
            ("Datum B", "Datum B"),
            ("Datum C", "Datum C"),
            ("Diameter", "\u{d8}8 H7"),
            ("Surface finish", "Ra 1.6"),
            ("Position", "Position \u{d8}0.05 A|B|C"),
            ("Diameter 2", "\u{d8}16 \u{b1}0.1"),
            ("Distance", "15 \u{b1}0.1"),
            ("Diameter 3", "4\u{d7} \u{d8}4 +0.1/0 THRU"),
            ("Position 2", "Position \u{d8}0.2 A|B|C"),
            ("Slot", "20\u{d7}6 +0.1/0 R3"),
            ("Distance 2", "18 \u{b1}0.1"),
            ("Flatness", "Flatness 0.05"),
            ("Perpendicularity", "Perpendicularity 0.1 A"),
        ]
        .map(|(name, callout)| (name.to_owned(), callout.to_owned()));
        assert_eq!(callouts(app), expected);
        let doc = app.state().state.doc.model();
        let notes = doc.pmi().part.clone();
        assert_eq!(notes.general_tolerance.as_deref(), Some("ISO 2768-m"));
        assert_eq!(notes.material.as_deref(), Some("6061-T6"));
        assert_eq!(notes.notes, ["Break sharp edges"]);

        // All fourteen go into the STEP file, with the ten locating distances.
        let on_body = doc.pmi_on_body();
        assert_eq!(on_body.left_out, Vec::new());
        assert_eq!((on_body.items, on_body.pmi.items.len()), (14, 24));

        // C2 by hand is the same edit as anywhere else: the bore goes to 10 mm and the
        // panel reads it with its fit.
        let caller = Caller::Mcp { client: "ux-pmi-panel".into() };
        let edit = json!({"sketch": "Sketch4", "dimension": 1, "expression": "10"});
        let out = call_checked(&mut AppTools { state: &mut app.state_mut().state }, "drive", edit, &caller);
        assert!(!out.is_error, "{}", out.content);
        settle(app);
        assert_eq!(callouts(app)[3], ("Diameter".to_owned(), "\u{d8}10 H7".to_owned()));
        case.frame(app, "04-bore-edited");
    });
}

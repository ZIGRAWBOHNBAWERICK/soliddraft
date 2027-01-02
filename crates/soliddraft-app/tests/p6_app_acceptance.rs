//! Phase 6 acceptance through the app, on the agreed cases of these roadmap items:
//!
//! - P13: Delete, Move, Offset and Replace Face on imported STEP solids, healing the
//!   faces around the edit.
//! - P20: variable-radius and curvature-continuous (G2) fillets, with corner patches,
//!   setbacks and setback fits.
//! - P21: bend and twist on bodies that already carry holes, rounds, spline faces or
//!   an earlier deformation, and on imported solids.
//! - 6.14 A: holes with stages at both ends, and their drawing callouts.
//! - 6.14 B: two-direction grid patterns with left-out copies.
//! - 6.14 C: slots and straight-section recesses.
//!
//! Each case builds its part with the assistant tools and the feature commands a user's
//! clicks send, then checks what the user gets: a closed solid, the faces it keeps, its
//! STEP export and the part reopened from its saved bytes.

use serde_json::{Value, json};
use soliddraft_app::{
    app_tools::AppTools,
    document::{ChamferParams, Command, Document, FeatureKind, FeatureStatus, FilletParams},
    state::AppState,
};
use soliddraft_assistant::{Caller, tools::call_checked};
use soliddraft_kernel_api::{BodyAccuracy, CurveKind, FaceTurn, FilletStyle, SetbackFit, SurfaceKind, Topology, Vec3};
use soliddraft_model::{DirectFaceFeature, DirectFaceOperation, EdgeRef, FaceRef, PlaneRef};

/// A part in the app, driven as a user's actions drive it.
struct Part {
    state: AppState,
}

impl Part {
    /// A new part on the kernel the app starts with.
    fn new(name: &str) -> Self {
        Part { state: AppState::new(Document::new(name, soliddraft_app::startup::kernel())) }
    }

    /// Opens STEP bytes through the import dialog's commit, as Accept does.
    fn imported(name: &str, bytes: Vec<u8>) -> Self {
        let mut part = Part::new(name);
        let preview = soliddraft_app::import::Preview::from_bytes(part.doc(), "part.step", bytes).unwrap();
        soliddraft_app::import::commit(&mut part.state.doc, &preview).unwrap();
        part
    }

    /// Calls an assistant tool and fails the case on a refusal.
    fn tool(&mut self, tool: &str, arguments: Value) -> Value {
        let out = call_checked(
            &mut AppTools { state: &mut self.state },
            tool,
            arguments,
            &Caller::Mcp { client: "phase 6 acceptance".into() },
        );
        assert!(!out.is_error, "{tool}: {}", out.content);
        serde_json::from_str(&out.content).unwrap_or(Value::Null)
    }

    fn doc(&self) -> &Document {
        &self.state.doc
    }

    fn topology(&self) -> Topology {
        let doc = self.doc();
        doc.kernel().topology(doc.display_body().expect("the part has a body")).unwrap()
    }

    /// A rectangle sketched on the top plane at `z`, by its centre and size.
    fn block(&mut self, centre: [f64; 2], size: [f64; 2], z: f64, depth: f64) {
        self.tool(
            "sketch",
            json!({"plane":"top","offset":z,"shapes":[
                {"shape":"rectangle","center":[centre[0],centre[1],z],"width":size[0],"height":size[1]}]}),
        );
        let sketch = self.last_name();
        self.tool("extrude", json!({"sketch":sketch,"depth":depth,"flip":false}));
    }

    /// A circle sketched on the top plane at `z` and extruded.
    fn rod(&mut self, centre: [f64; 2], diameter: f64, z: f64, depth: f64, taper: Option<f64>) {
        self.tool(
            "sketch",
            json!({"plane":"top","offset":z,"shapes":[
                {"shape":"circle","center":[centre[0],centre[1],z],"diameter":diameter}]}),
        );
        let sketch = self.last_name();
        let mut args = json!({"sketch":sketch,"depth":depth,"flip":false});
        if let Some(taper) = taper {
            args["taper"] = json!(taper);
        }
        self.tool("extrude", args);
    }

    /// A circle cut through everything from the top plane at `z`.
    fn bore(&mut self, centre: [f64; 2], diameter: f64, z: f64) {
        self.tool(
            "sketch",
            json!({"plane":"top","offset":z,"shapes":[
                {"shape":"circle","center":[centre[0],centre[1],z],"diameter":diameter}]}),
        );
        let sketch = self.last_name();
        self.tool("cut", json!({"sketch":sketch,"through_all":true,"depth":1,"flip":false}));
    }

    fn last_name(&self) -> String {
        self.doc().features.last().unwrap().name.clone()
    }

    /// Adds a feature through its form's OK and fails the case unless it builds.
    fn command(&mut self, case: &str, command: Command) {
        let id = self
            .state
            .doc
            .apply_form(command)
            .unwrap_or_else(|error| panic!("{case}: {} [{error}]", soliddraft_app::geometry_message::for_user(&error)))
            .expect("the command adds a feature");
        assert_eq!(self.doc().feature(id).unwrap().status, FeatureStatus::Ok, "{case}");
    }

    /// Sends a command the kernel refuses: the form keeps the part as it was and shows
    /// this message.
    fn refused(&mut self, case: &str, command: Command) -> String {
        let before = self.doc().model().geometry_hash();
        let error = self.state.doc.apply_form(command).expect_err(case);
        assert_eq!(self.doc().model().geometry_hash(), before, "{case}: the part changed");
        soliddraft_app::geometry_message::for_user(&error)
    }

    fn edges(&self, keep: impl Fn(&soliddraft_kernel_api::EdgeInfo) -> bool) -> Vec<EdgeRef> {
        self.topology()
            .edges
            .iter()
            .filter(|e| keep(e))
            .map(|e| self.doc().edge_ref(e.id).expect("every edge is named"))
            .collect()
    }

    fn face(&self, case: &str, keep: impl Fn(&soliddraft_kernel_api::FaceInfo) -> bool) -> FaceRef {
        self.pick(case, keep).0
    }

    /// The one face `keep` matches, as a click names it, with the label the part shows.
    fn pick(&self, case: &str, keep: impl Fn(&soliddraft_kernel_api::FaceInfo) -> bool) -> (FaceRef, String) {
        let faces: Vec<_> = self.topology().faces.into_iter().filter(|f| keep(f)).collect();
        let [face] = faces.as_slice() else { panic!("{case}: {} faces match, not one", faces.len()) };
        let label = self.doc().faces.iter().find(|f| f.id == face.id).expect("every face is listed").label.clone();
        (self.doc().any_face_ref(face.id).expect("every face is named"), label)
    }

    /// The part's STEP export, as File > Export writes it.
    fn step(&self, case: &str) -> Vec<u8> {
        self.doc()
            .model()
            .export(soliddraft_exchange::Format::Step)
            .unwrap_or_else(|error| panic!("{case}: no STEP export: {error}"))
            .bytes
    }

    fn volume(&self) -> f64 {
        let doc = self.doc();
        doc.kernel().mass_properties(doc.display_body().unwrap()).unwrap().volume.without_mark()
    }

    /// Checks the finished part as a user meets it: one closed solid, every earlier face
    /// name kept, a STEP export, and the same geometry after saving and reopening.
    fn finished(&self, case: &str, labels: &[String], approximate: bool) {
        let doc = self.doc();
        let body = doc.display_body().unwrap_or_else(|| panic!("{case}: nothing to show"));
        assert!(doc.kernel().validate(body).unwrap().manifold_solid, "{case}: not a closed solid");
        let accuracy = doc.kernel().body_accuracy(body).unwrap();
        assert_eq!(matches!(accuracy, BodyAccuracy::Approximate { .. }), approximate, "{case}: {accuracy:?}");
        let lost: Vec<&String> =
            labels.iter().filter(|label| !doc.faces.iter().any(|face| &face.label == *label)).collect();
        assert!(lost.is_empty(), "{case}: lost {lost:?} of {labels:?}; the part has {:?}", self.labels());
        assert!(!self.step(case).is_empty(), "{case}: an empty STEP file");
        let bytes = doc.model().to_bytes().unwrap();
        let reopened = soliddraft_model::Document::from_bytes(&bytes, soliddraft_app::startup::kernel())
            .unwrap_or_else(|error| panic!("{case}: does not reopen: {error}"));
        for (id, status) in reopened.statuses() {
            assert!(status.is_ok(), "{case}: feature {id:?} is {status:?} after reopening");
        }
        assert_eq!(reopened.geometry_hash(), doc.model().geometry_hash(), "{case}: reopening changed the part");
        let body = reopened.body().expect("the reopened part has a body");
        let (before, after) = (self.topology(), reopened.kernel().topology(body).unwrap());
        assert_eq!(after.faces.len(), before.faces.len(), "{case}: reopening changed the faces");
        let volume = reopened.kernel().mass_properties(body).unwrap().volume.without_mark();
        assert!((volume - self.volume()).abs() <= 1e-6 * volume.abs().max(1.0), "{case}: reopened volume {volume}");
    }

    fn labels(&self) -> Vec<String> {
        self.doc().faces.iter().map(|face| face.label.clone()).collect()
    }
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

fn has_vertex(topology: &Topology, at: [f64; 3]) -> bool {
    topology.vertices.iter().any(|v| v.position.distance(Vec3::new(at[0], at[1], at[2])) < 1e-6)
}

// ------------------------------------------------------------------------------------
// P13: face edits on imported STEP solids
// ------------------------------------------------------------------------------------

fn direct(face: FaceRef, edit: DirectFaceOperation) -> Command {
    Command::AddFeature(FeatureKind::DirectFace(DirectFaceFeature { face: Some(face), edit }))
}

/// The labels of every face but these.
fn without(labels: &[String], gone: &[String]) -> Vec<String> {
    labels.iter().filter(|label| !gone.contains(label)).cloned().collect()
}

/// A part built in the app and exported to STEP, then opened as a user receives it.
fn received(case: &str, build: impl FnOnce(&mut Part)) -> Part {
    let mut source = Part::new(case);
    build(&mut source);
    Part::imported(case, source.step(case))
}

/// One of the agreed P13 solids, as Catallax's own tests write it, opened in the app.
fn agreed(case: &str, bytes: &[u8]) -> Part {
    Part::imported(case, bytes.to_vec())
}

#[test]
fn p13_delete_face_extends_the_planar_neighbours() {
    // The agreed boss: a three-sided facet at its south-west corner and a chamfer along
    // its north edge whose end walls are not parallel.
    let mut part = agreed("P13 boss", include_bytes!("fixtures/p13-boss-face-edits.step"));
    let labels = part.labels();
    let (facet, facet_label) = part.pick("facet", |f| f.normal.is_some_and(|n| n.x < -0.1 && n.y < -0.1 && n.z > 0.1));
    part.command("Delete the facet", direct(facet, DirectFaceOperation::Delete));
    assert!(has_vertex(&part.topology(), [10.0, 10.0, 16.0]), "the three planes meet at the sharp corner");
    let (chamfer, chamfer_label) =
        part.pick("chamfer", |f| f.normal.is_some_and(|n| n.x.abs() < 1e-9 && n.y > 0.1 && n.z > 0.1));
    part.command("Delete the chamfer", direct(chamfer, DirectFaceOperation::Delete));
    let healed = part.topology();
    assert!(
        has_vertex(&healed, [10.0, 20.0, 16.0]) && has_vertex(&healed, [30.0, 20.0, 16.0]),
        "the top meets the wall"
    );
    part.finished("P13 delete faces", &without(&labels, &[facet_label, chamfer_label]), true);
}

#[test]
fn p13_delete_face_leaves_a_ridge_on_a_drafted_boss() {
    // A 40 x 30 x 10 box with a 20 x 8 boss whose walls lean in at 45 degrees to a
    // 16 x 4 top at height 12. Deleting the top lets the long walls meet in a ridge.
    let mut part = received("Drafted boss", |source| {
        source.box_at([0.0; 3], [40.0, 30.0, 10.0]);
        source.tool(
            "sketch",
            json!({"plane":"top","offset":10,"shapes":[
                {"shape":"rectangle","center":[20,14,10],"width":20,"height":8}]}),
        );
        let sketch = source.last_name();
        source.tool("extrude", json!({"sketch":sketch,"depth":2,"flip":false,"taper":45}));
    });
    let labels = part.labels();
    let (top, top_label) = part.pick("boss top", |f| f.normal.is_some_and(|n| n.z > 0.99) && near(f.centroid.z, 12.0));
    part.command("Delete the boss top", direct(top, DirectFaceOperation::Delete));
    let ridge = part.topology();
    assert!(has_vertex(&ridge, [14.0, 14.0, 14.0]) && has_vertex(&ridge, [26.0, 14.0, 14.0]), "the long walls meet");
    part.finished("P13 ridge", &without(&labels, &[top_label]), true);
}

#[test]
fn p13_move_turns_a_cube_top_between_its_walls() {
    // transform-face-tilt: the top of a 10 mm cube turns 45 degrees about the x line at
    // y = 0, z = 10, then rises 2 mm. Its roof becomes z = 12 + y.
    let mut part = received("Cube", |source| source.box_at([0.0; 3], [10.0, 10.0, 10.0]));
    let labels = part.labels();
    let (top, _) = part.pick("top", |f| f.normal.is_some_and(|n| n.z > 0.99));
    let turn = FaceTurn { origin: Vec3::new(0.0, 0.0, 10.0), axis: Vec3::X, degrees: 45.0 };
    let edit = DirectFaceOperation::Move { translation: Vec3::new(0.0, 0.0, 2.0), turn: Some(turn) };
    part.command("Turn the top", direct(top, edit));
    let roof = part.topology();
    for at in [[0.0, 0.0, 12.0], [10.0, 0.0, 12.0], [0.0, 10.0, 22.0], [10.0, 10.0, 22.0]] {
        assert!(has_vertex(&roof, at), "no roof corner at {at:?}");
    }
    assert!(near(part.volume(), 1700.0), "{}", part.volume());
    part.finished("P13 turned top", &labels, true);
}

#[test]
fn p13_delete_hole_takes_its_chamfer_with_it() {
    // 5182: a 40 x 40 x 20 block with a 6 mm through hole whose top mouth has a 1 mm
    // chamfer. Picking the chamfer removes the whole hole.
    let mut part = received("Chamfered hole", |source| {
        source.box_at([0.0; 3], [40.0, 40.0, 20.0]);
        source.bore([20.0, 20.0], 6.0, 20.0);
        let mouth = source.edges(|e| e.curve == CurveKind::Circle && near(e.midpoint.z, 20.0));
        let params = ChamferParams { edges: mouth, distance: 1.0, other_distance: None };
        source.command("Chamfer the mouth", Command::AddChamfer { params });
    });
    let (chamfer, _) = part.pick("chamfer", |f| f.surface == SurfaceKind::Cone);
    part.command("Delete the hole", direct(chamfer, DirectFaceOperation::DeleteHole));
    assert_eq!(part.topology().faces.len(), 6, "the block closes");
    assert!(near(part.volume(), 32_000.0), "{}", part.volume());
    part.finished("P13 hole", &[], true);
}

#[test]
fn p13_delete_round_removes_its_whole_chain() {
    // 5368: a 35 x 25 x 25 block whose four top edges have mitred r2 rounds. Deleting
    // one round deletes all four and restores the sharp block.
    let mut part = received("Rounded top", |source| {
        source.box_at([0.0; 3], [35.0, 25.0, 25.0]);
        let top = source.edges(|e| e.curve == CurveKind::Line && near(e.bbox.min.z, 25.0) && near(e.bbox.max.z, 25.0));
        source.command("Round the top edges", round(top, 2.0, FilletStyle::Circular));
    });
    part.tool("make_exact", json!({"feature":"Import1"}));
    let body = part.doc().display_body().expect("the rounded top reopens");
    assert_eq!(
        part.doc().kernel().body_accuracy(body).unwrap(),
        BodyAccuracy::Exact,
        "it is exact once that is asked for"
    );
    let rounds = part.topology().faces.iter().filter(|f| f.surface == SurfaceKind::Cylinder).count();
    assert_eq!(rounds, 4);
    let round = part.topology().faces.into_iter().find(|f| f.surface == SurfaceKind::Cylinder).expect("a round");
    let round = part.doc().any_face_ref(round.id).unwrap();
    part.command("Delete the round", direct(round, DirectFaceOperation::DeleteRound));
    assert_eq!(part.topology().faces.len(), 6, "the sharp block");
    assert!(near(part.volume(), 21_875.0), "{}", part.volume());
    part.finished("P13 rounds", &[], true);
}

#[test]
fn p13_offset_slides_a_cap_along_its_cone() {
    // 14412: an r10 frustum 30 mm tall whose wall leans out 10 degrees. Its top moves
    // out 2 mm and its rim slides along the cone.
    let mut part = received("Frustum", |source| source.rod([0.0, 0.0], 20.0, 0.0, 30.0, Some(-10.0)));
    let labels = part.labels();
    let (top, _) = part.pick("top", |f| f.normal.is_some_and(|n| n.z > 0.99) && near(f.centroid.z, 30.0));
    part.command("Offset the top", direct(top, DirectFaceOperation::Offset { distance: 2.0 }));
    let grown = part.topology();
    let rim = 10.0 + 32.0 * (15.289809421253949 - 10.0) / 30.0;
    assert!((grown.bbox.max.z - 32.0).abs() < 0.02, "{:?}", grown.bbox);
    assert!((grown.bbox.max.x - rim).abs() < 0.02, "{:?}", grown.bbox);
    part.finished("P13 cone cap", &labels, true);
}

#[test]
fn p13_offset_carries_a_round_and_grows_a_base_fillet() {
    // 4492: a 40 x 30 x 10 block with one r3 round along its top edge at y = 0. Its top
    // goes up 19 mm and the round rides up with it.
    let mut part = received("One round", |source| {
        source.box_at([0.0; 3], [40.0, 30.0, 10.0]);
        let edge = source.edges(|e| {
            e.curve == CurveKind::Line
                && near(e.bbox.min.y, 0.0)
                && near(e.bbox.max.y, 0.0)
                && near(e.bbox.min.z, 10.0)
                && near(e.bbox.max.z, 10.0)
        });
        source.command("Round the front top edge", round(edge, 3.0, FilletStyle::Circular));
    });
    let labels = part.labels();
    let faces = part.topology().faces.len();
    let (top, _) = part.pick("top", |f| f.normal.is_some_and(|n| n.z > 0.99));
    part.command("Offset the top", direct(top, DirectFaceOperation::Offset { distance: 19.0 }));
    let raised = part.topology();
    assert_eq!(raised.faces.len(), faces);
    assert!((raised.bbox.max.z - 29.0).abs() < 0.02, "{:?}", raised.bbox);
    part.finished("P13 carried round", &labels, true);

    // 3468: a 60 x 40 x 10 box with an r10 boss whose base has an r2 fillet. The boss
    // wall moves out 1 mm and the fillet's rim on the box grows from r12 to r13.
    let mut part = received("Filleted boss", |source| {
        source.box_at([0.0; 3], [60.0, 40.0, 10.0]);
        source.rod([30.0, 20.0], 20.0, 10.0, 10.0, None);
        let root = source.edges(|e| e.curve == CurveKind::Circle && near(e.midpoint.z, 10.0));
        source.command("Round the boss root", round(root, 2.0, FilletStyle::Circular));
    });
    let labels = part.labels();
    let (wall, _) = part.pick("boss wall", |f| f.surface == SurfaceKind::Cylinder);
    part.command("Offset the boss wall", direct(wall, DirectFaceOperation::Offset { distance: 1.0 }));
    let grown = part.topology();
    let widest = |z: f64| {
        grown
            .edges
            .iter()
            .filter(|e| e.curve == CurveKind::Circle && near(e.midpoint.z, z))
            .map(|e| (e.bbox.max.x - e.bbox.min.x) / 2.0)
            .fold(0.0, f64::max)
    };
    assert!((widest(10.0) - 13.0).abs() < 0.02, "the fillet's rim on the box: {}", widest(10.0));
    assert!((widest(20.0) - 11.0).abs() < 0.02, "the boss top: {}", widest(20.0));
    part.finished("P13 grown fillet", &labels, true);
}

#[test]
fn p13_offset_two_adjacent_walls_out() {
    // 14412-offset-face-adjacent-walls-out: two offsets in a row move two walls of a
    // 20 x 20 x 10 box that share an edge.
    let mut part = received("Box", |source| source.box_at([0.0; 3], [20.0, 20.0, 10.0]));
    let labels = part.labels();
    for (axis, case) in [(0, "+X wall"), (1, "+Y wall")] {
        let (wall, _) = part.pick(case, |f| f.normal.is_some_and(|n| if axis == 0 { n.x > 0.99 } else { n.y > 0.99 }));
        part.command(case, direct(wall, DirectFaceOperation::Offset { distance: 1.0 }));
    }
    let bbox = part.topology().bbox;
    assert!((bbox.max.x - 21.0).abs() < 0.02 && (bbox.max.y - 21.0).abs() < 0.02, "{bbox:?}");
    assert!(near(part.volume(), 21.0 * 21.0 * 10.0), "{}", part.volume());
    part.finished("P13 two walls", &labels, true);
}

#[test]
fn p13_a_face_moves_past_what_stands_on_it() {
    // The top of a 20 x 20 x 10 block goes past the 5 mm boss on it, and takes it in. The next
    // edit goes on from there.
    let mut part = received("Bossed block", |source| {
        source.block([10.0, 10.0], [20.0, 20.0], 0.0, 10.0);
        source.block([10.0, 10.0], [6.0, 6.0], 10.0, 5.0);
    });
    let kept: Vec<String> =
        part.doc().faces.iter().filter(|f| f.centroid.z < 10.1).map(|face| face.label.clone()).collect();
    let top = part.face("block top", |f| f.normal.is_some_and(|n| n.z > 0.99) && near(f.centroid.z, 10.0));
    part.command("Past the boss", direct(top, DirectFaceOperation::Offset { distance: 7.0 }));
    assert_eq!((part.topology().faces.len(), kept.len()), (6, 6));
    assert!((part.volume() - 6800.0).abs() < 1e-3, "{}", part.volume());
    let (wall, _) = part.pick("+X wall", |f| f.normal.is_some_and(|n| n.x > 0.99));
    part.command("The wall out", direct(wall, DirectFaceOperation::Offset { distance: 1.0 }));
    assert!((part.volume() - 7140.0).abs() < 1e-3, "{}", part.volume());
    part.finished("P13 past a boss", &kept, true);
}

#[test]
fn p13_replace_puts_a_face_on_a_reference_plane() {
    // cov-replace-face-top-onto-a-plane: the box's top is rebuilt on z = 15, picked as
    // the Top plane with an offset or as a reference plane.
    for (case, datum) in [("datum", true), ("reference plane", false)] {
        let mut part = received("Block", |source| source.box_at([0.0; 3], [20.0, 20.0, 10.0]));
        let labels = part.labels();
        let plane = if datum {
            PlaneRef::Datum { datum: soliddraft_model::DatumPlane::Top, offset: 15.0 }
        } else {
            part.tool("reference_plane", json!({"plane":"top","offset":15}));
            let id = part.doc().features.last().unwrap().id;
            PlaneRef::Feature { feature: soliddraft_model::FeatureId(id as u32) }
        };
        let (top, _) = part.pick(case, |f| f.normal.is_some_and(|n| n.z > 0.99));
        part.command(case, direct(top, DirectFaceOperation::Replace { support: None, plane: Some(plane) }));
        assert!((part.topology().bbox.max.z - 15.0).abs() < 0.02, "{case}");
        assert!(near(part.volume(), 6000.0), "{case}: {}", part.volume());
        part.finished(case, &labels, true);
    }
}

#[test]
fn p13_refusals_say_what_to_change() {
    // cov-replace-face-step-onto-the-higher-face: raising the lower top of a step onto
    // the higher top would merge the two, which the edit refuses by name.
    let mut part = received("Step", |source| {
        source.block([10.0, 10.0], [20.0, 20.0], 0.0, 10.0);
        source.block([5.0, 10.0], [10.0, 20.0], 10.0, 10.0);
    });
    let low = part.face("lower top", |f| f.normal.is_some_and(|n| n.z > 0.99) && near(f.centroid.z, 10.0));
    let high = part.face("higher top", |f| f.normal.is_some_and(|n| n.z > 0.99) && near(f.centroid.z, 20.0));
    let message = part.refused(
        "Replace onto the higher top",
        direct(low.clone(), DirectFaceOperation::Replace { support: Some(high), plane: None }),
    );
    assert_eq!(message, "This change would make the face meet different faces. Try a smaller change.");
    let message = part.refused("A move of nothing", direct(low, DirectFaceOperation::Offset { distance: 0.0 }));
    assert!(!message.contains("direct.") && !message.is_empty(), "{message}");
}

// ------------------------------------------------------------------------------------
// P20: variable-radius and curvature-continuous fillets
// ------------------------------------------------------------------------------------

fn round(edges: Vec<EdgeRef>, radius: f64, style: FilletStyle) -> Command {
    Command::AddFillet { params: FilletParams { edges, radius, style } }
}

const G2: FilletStyle = FilletStyle::CurvatureContinuous;
const G2_CORNER: FilletStyle = FilletStyle::CurvatureContinuousCorner;

fn setback(setback: f64, fit: SetbackFit) -> FilletStyle {
    FilletStyle::CurvatureContinuousSetback { setback, fit }
}

impl Part {
    /// A box from `min` with the given size.
    fn box_at(&mut self, min: [f64; 3], size: [f64; 3]) {
        self.block([min[0] + size[0] / 2.0, min[1] + size[1] / 2.0], [size[0], size[1]], min[2], size[2]);
    }

    /// The last sketch extruded as a body of its own.
    fn separate(&mut self, depth: f64) {
        let sketch = self.doc().features.last().unwrap().id;
        self.command(
            "separate body",
            Command::AddExtrude {
                params: soliddraft_app::document::ExtrudeParams {
                    sketch: Some(sketch),
                    depth,
                    merge: false,
                    ..Default::default()
                },
                via_assistant: false,
            },
        );
    }

    /// Lines and arcs in a plane, as the sketch tools draw them.
    fn outline(&mut self, plane: &str, offset: f64, kinds: Vec<Value>) {
        let operations: Vec<Value> =
            kinds.into_iter().map(|kind| json!({"tool":"add","construction":false,"kind":kind})).collect();
        self.tool("sketch_geometry", json!({"plane":plane,"offset":offset,"operations":operations}));
    }

    /// Intersects every live body into the first.
    fn intersect_all(&mut self) {
        let bodies: Vec<_> = self.doc().model().live_bodies().into_iter().map(|(id, _)| id).collect();
        let (first, rest) = bodies.split_first().expect("a body");
        for other in rest {
            self.state.doc.combine(*first, *other, soliddraft_kernel_api::BooleanOp::Intersect).unwrap();
        }
    }

    /// Every edge that ends at the vertex at `at`.
    fn at_vertex(&self, at: [f64; 3]) -> Vec<EdgeRef> {
        let topology = self.topology();
        let vertex = topology
            .vertices
            .iter()
            .filter(|v| v.position.distance(Vec3::new(at[0], at[1], at[2])) < 0.05)
            .min_by(|a, b| {
                let at = Vec3::new(at[0], at[1], at[2]);
                a.position.distance(at).total_cmp(&b.position.distance(at))
            })
            .unwrap_or_else(|| {
                let all: Vec<_> = topology.vertices.iter().map(|v| v.position).collect();
                panic!("no vertex at {at:?}; the vertices are {all:?}")
            })
            .id;
        self.edges(|e| e.vertices.contains(&vertex))
    }

    fn corner_patches(&self) -> usize {
        use soliddraft_kernel_api::FaceRole;
        self.topology()
            .faces
            .iter()
            .filter(|f| f.origins.iter().any(|o| matches!(o.role, FaceRole::Corner { .. })))
            .count()
    }

    /// Adds a fillet and checks the user's part: built, closed, every earlier face kept,
    /// exported and reopened.
    fn rounded(&mut self, case: &str, command: Command, exact: bool, patches: usize) {
        let labels = self.labels();
        self.command(case, command);
        assert_eq!(self.corner_patches(), patches, "{case}: corner patches");
        self.finished(case, &labels, !exact);
    }

    /// Asks for a fillet the agreed answer refuses: the user reads plain words and the
    /// part keeps its solid.
    fn not_rounded(&mut self, case: &str, command: Command) -> String {
        let message = self.refused(case, command);
        assert!(!message.contains("fillet.") && !message.contains("features."), "{case}: {message}");
        message
    }
}

/// The agreed bar: a 40 mm run with a round nose, 10 mm thick, and a peg of radius 8
/// standing on the nose. The left end sits `left` mm off square.
fn peg(left: f64) -> Part {
    let mut part = Part::new("Peg");
    part.outline(
        "top",
        0.0,
        vec![
            json!({"type":"line","a":{"u":left,"v":0},"b":{"u":40,"v":0}}),
            json!({"type":"arc","center":{"u":40,"v":8},"start":{"u":40,"v":0},"end":{"u":40,"v":16}}),
            json!({"type":"line","a":{"u":40,"v":16},"b":{"u":0,"v":16}}),
            json!({"type":"line","a":{"u":0,"v":16},"b":{"u":left,"v":0}}),
        ],
    );
    let sketch = part.last_name();
    part.tool("extrude", json!({"sketch":sketch,"depth":10,"flip":false}));
    part.rod([40.0, 8.0], 16.0, 10.0, 10.0, None);
    part
}

/// A 40 x 10 x 15 block across y = 0 meeting a rod of radius 10 on the z axis, joined
/// or intersected.
fn block_and_rod(intersect: bool) -> Part {
    let mut part = Part::new("Block and rod");
    part.box_at([0.0, -5.0, 0.0], [40.0, 10.0, 15.0]);
    if intersect {
        part.tool("sketch", json!({"plane":"top","shapes":[{"shape":"circle","center":[0,0,0],"diameter":20}]}));
        part.separate(30.0);
        part.intersect_all();
    } else {
        part.rod([0.0, 0.0], 20.0, 0.0, 30.0, None);
    }
    part
}

/// A 60 x 40 x 10 plate with a 30 x 20 pocket 5 deep in its top.
fn pocket() -> Part {
    let mut part = Part::new("Pocket");
    part.box_at([0.0; 3], [60.0, 40.0, 10.0]);
    part.tool(
        "sketch",
        json!({"plane":"top","offset":10,"shapes":[{"shape":"rectangle","center":[30,20,10],"width":30,"height":20}]}),
    );
    let sketch = part.last_name();
    part.tool("cut", json!({"sketch":sketch,"through_all":false,"depth":5,"flip":false}));
    part
}

/// Triangular prisms that meet at an apex at (0, 0, 10): four ridges, or five when a
/// third prism clips one ridge.
fn apex(five: bool) -> Part {
    let triangle = || {
        vec![
            json!({"type":"line","a":{"u":0,"v":10},"b":{"u":-10,"v":0}}),
            json!({"type":"line","a":{"u":-10,"v":0},"b":{"u":10,"v":0}}),
            json!({"type":"line","a":{"u":10,"v":0},"b":{"u":0,"v":10}}),
        ]
    };
    let mut part = Part::new("Apex");
    if five {
        // The third prism's clipping wall is the plane 3x + 4y + 5z = 50 through the
        // apex. Its triangle lies in x = -27 and sweeps along (4, -3, 0).
        part.outline(
            "right",
            -27.0,
            vec![
                json!({"type":"line","a":{"u":39,"v":-5},"b":{"u":-11,"v":35}}),
                json!({"type":"line","a":{"u":-11,"v":35},"b":{"u":-11,"v":-5}}),
                json!({"type":"line","a":{"u":-11,"v":-5},"b":{"u":39,"v":-5}}),
            ],
        );
        let sketch = part.last_name();
        part.tool("sweep", json!({"sketch":sketch,"start":[-27,0,0],"end":[15,-31.5,0],"orientation":"fixed"}));
    }
    for (plane, offset) in [("front", -10.0), ("right", -10.0)] {
        part.outline(plane, offset, triangle());
        if five || plane == "right" {
            part.separate(20.0);
        } else {
            let sketch = part.last_name();
            part.tool("extrude", json!({"sketch":sketch,"depth":20,"flip":false}));
        }
    }
    part.intersect_all();
    part
}

#[test]
fn p20_straight_edges_build_exactly() {
    // cov-fillet-variable-box-edge-1-to-5-on-its-cone: a linear law along a box edge.
    let mut part = Part::new("Variable box edge");
    part.box_at([0.0; 3], [40.0, 30.0, 20.0]);
    let edge = part.edges(|e| near(e.midpoint.z, 20.0) && near(e.midpoint.x, 40.0));
    let style = FilletStyle::Variable { end_radius: 5.0, reverse: false };
    part.rounded("Variable 1 to 5", round(edge, 1.0, style), true, 0);
    // 862 and cov-fillet-section-curvature-box-edge-r3: G2 along a box edge.
    for radius in [2.0, 3.0] {
        let mut part = Part::new("G2 box edge");
        part.box_at([0.0; 3], [20.0, 20.0, 10.0]);
        let edge = part.edges(|e| near(e.midpoint.z, 10.0) && near(e.midpoint.x, 20.0));
        part.rounded(&format!("G2 box edge r{radius}"), round(edge, radius, G2), true, 0);
    }
}

#[test]
fn p20_strips_on_concave_oblique_and_curved_supports() {
    // every-l-bracket-inside-bend-r3-curvature: the concave edge of an L bracket.
    let mut part = Part::new("L bracket");
    part.outline(
        "front",
        0.0,
        vec![
            json!({"type":"line","a":{"u":0,"v":0},"b":{"u":40,"v":0}}),
            json!({"type":"line","a":{"u":40,"v":0},"b":{"u":40,"v":8}}),
            json!({"type":"line","a":{"u":40,"v":8},"b":{"u":8,"v":8}}),
            json!({"type":"line","a":{"u":8,"v":8},"b":{"u":8,"v":40}}),
            json!({"type":"line","a":{"u":8,"v":40},"b":{"u":0,"v":40}}),
            json!({"type":"line","a":{"u":0,"v":40},"b":{"u":0,"v":0}}),
        ],
    );
    let sketch = part.last_name();
    part.tool("extrude", json!({"sketch":sketch,"depth":30,"flip":false}));
    let bend = part.edges(|e| near(e.midpoint.x, 8.0) && near(e.midpoint.z, 8.0));
    assert_eq!(bend.len(), 1);
    part.rounded("L bracket bend", round(bend, 3.0, G2), false, 0);

    // 2708-fillet-curvature-continuous-angled-ends: a top edge between oblique ends.
    let mut part = Part::new("Angled ends");
    part.outline(
        "top",
        0.0,
        vec![
            json!({"type":"line","a":{"u":0,"v":0},"b":{"u":60,"v":0}}),
            json!({"type":"line","a":{"u":60,"v":0},"b":{"u":50,"v":30}}),
            json!({"type":"line","a":{"u":50,"v":30},"b":{"u":10,"v":30}}),
            json!({"type":"line","a":{"u":10,"v":30},"b":{"u":0,"v":0}}),
        ],
    );
    let sketch = part.last_name();
    part.tool("extrude", json!({"sketch":sketch,"depth":20,"flip":false}));
    let edge = part.edges(|e| near(e.midpoint.y, 0.0) && near(e.midpoint.z, 20.0));
    part.rounded("Angled ends", round(edge, 5.0, G2), false, 0);

    // cov-fillet-section-curvature-pipe-on-plate-r2: a pipe of radius 10 along x, its
    // axis at (y, z) = (20, 16), dipping 4 into a 60 x 40 x 10 plate.
    let mut part = Part::new("Pipe on plate");
    part.box_at([0.0; 3], [60.0, 40.0, 10.0]);
    part.tool("sketch", json!({"plane":"right","shapes":[{"shape":"circle","center":[0,20,16],"diameter":20}]}));
    let sketch = part.last_name();
    part.tool("extrude", json!({"sketch":sketch,"depth":60,"flip":false}));
    let root = part.edges(|e| near(e.midpoint.z, 10.0) && e.midpoint.y > 27.0 && e.midpoint.y < 29.0);
    assert_eq!(root.len(), 1);
    part.rounded("Pipe root", round(root, 2.0, G2), false, 0);
}

#[test]
fn p20_rings_round_hole_rims_boss_roots_and_rod_rims() {
    // every-hole-top-rim-r1-curvature: a 40 x 40 x 10 plate with a hole of radius 5.
    let mut part = Part::new("Hole rim");
    part.box_at([0.0; 3], [40.0, 40.0, 10.0]);
    part.bore([20.0, 20.0], 10.0, 10.0);
    let rim = part.edges(|e| e.curve == CurveKind::Circle && near(e.midpoint.z, 10.0));
    part.rounded("Hole rim", round(rim, 1.0, G2), false, 0);
    // cov-fillet-section-curvature-boss-root-r2: a boss of radius 8 on a plate.
    let mut part = Part::new("Boss root");
    part.box_at([0.0; 3], [60.0, 40.0, 10.0]);
    part.rod([30.0, 20.0], 16.0, 10.0, 10.0, None);
    let root = part.edges(|e| e.curve == CurveKind::Circle && near(e.midpoint.z, 10.0));
    part.rounded("Boss root", round(root, 2.0, G2), false, 0);
    // The rod's top rim over the block's stepped band.
    let mut part = block_and_rod(false);
    let rim = part.edges(|e| e.curve == CurveKind::Circle && near(e.midpoint.z, 30.0));
    part.rounded("Rod rim", round(rim, 2.0, G2), false, 0);
}

#[test]
fn p20_strips_running_into_curved_walls() {
    // every-block-cylinder-crease-block-top-edge-r2-curvature.
    let mut part = block_and_rod(false);
    let edge = part.edges(|e| near(e.midpoint.z, 15.0) && near(e.midpoint.y, 5.0) && e.midpoint.x > 10.0);
    part.rounded("Block into rod", round(edge, 2.0, G2), false, 0);
    // report-peg-front-curvature-round-r2: the bar's front edge runs into the peg.
    let mut part = peg(0.0);
    let front = part.edges(|e| near(e.midpoint.z, 10.0) && near(e.midpoint.y, 0.0) && e.curve == CurveKind::Line);
    part.rounded("Peg front", round(front, 2.0, G2), false, 0);
}

#[test]
fn p20_refusals_name_what_to_change() {
    // every-fillet-after-fillet-curvature-front-then-side-r3(-partial-chain): a second
    // G2 round whose edge runs on into the first round takes the chain, whether one edge of
    // it is picked or all of them.
    let after_front = || {
        let mut part = Part::new("Fillet after fillet");
        part.box_at([0.0; 3], [40.0, 30.0, 20.0]);
        let front = part.edges(|e| near(e.midpoint.z, 20.0) && near(e.midpoint.y, 0.0));
        part.command("Front round", round(front, 3.0, G2));
        part
    };
    let volume = |part: &Part| {
        let doc = part.doc();
        let body = doc.display_body().unwrap();
        doc.kernel().mass_properties(body).unwrap().volume.without_mark()
    };
    let mut taken = Vec::new();
    for whole in [false, true] {
        let mut part = after_front();
        let edges = part.edges(|e| {
            // The display pads a spline body's boxes by its chord.
            let on_chain = (e.bbox.min.x - 40.0).abs() < 0.02
                && (e.bbox.max.x - 40.0).abs() < 0.02
                && e.bbox.max.z > 1.0
                && (e.bbox.min.y < 3.0 || (e.midpoint.z - 20.0).abs() < 0.02);
            if whole { on_chain } else { near(e.midpoint.z, 20.0) && near(e.midpoint.x, 40.0) }
        });
        let before = volume(&part);
        part.command("Side after front", round(edges, 3.0, G2));
        assert!(part.doc().kernel().validate(part.doc().display_body().unwrap()).unwrap().manifold_solid);
        taken.push(before - volume(&part));
    }
    assert!(taken[0] > 50.0 && (taken[0] - taken[1]).abs() < 0.05, "{taken:?}");

    // 9-fillet-corner-setback-1-5/2-not-past-r2 and the box at r3 with setback 3: the
    // setback must clear the radius.
    for (radius, setback_mm) in [(2.0, 1.5), (2.0, 2.0), (3.0, 3.0)] {
        let mut part = Part::new("Short setback");
        part.box_at([0.0; 3], [40.0, 30.0, 20.0]);
        let corner = part.at_vertex([40.0, 30.0, 20.0]);
        let message = part.not_rounded("Short setback", round(corner, radius, setback(setback_mm, SetbackFit::Keep)));
        assert_eq!(message, "The setback must be greater than the fillet radius.");
    }
}

#[test]
fn p20_square_corners_close_on_curvature_patches() {
    // report-fillet-curvature-three-edges-at-bar-corner: the bar's corner beside its peg.
    let mut part = peg(0.0);
    let corner = part.at_vertex([0.0, 0.0, 10.0]);
    part.rounded("Bar corner", round(corner, 2.0, G2), false, 1);
    // cov-fillet-g2-pocket-corner: the inside corner of a pocket's floor.
    let mut part = pocket();
    let corner = part.at_vertex([15.0, 10.0, 5.0]);
    part.rounded("Pocket corner", round(corner, 2.0, G2), false, 1);
    // 9-fillet-corner-r5-curvature-default-setback: rolling-ball rounds with a curvature
    // corner.
    let mut part = Part::new("Box corner");
    part.box_at([0.0; 3], [60.0, 40.0, 20.0]);
    let corner = part.at_vertex([60.0, 40.0, 20.0]);
    part.rounded("Curvature corner r5", round(corner, 5.0, G2_CORNER), false, 1);
    // every-box-corner-three-edges-r3-curvature-setback-3-5.
    let mut part = Part::new("Setback corner");
    part.box_at([0.0; 3], [40.0, 30.0, 20.0]);
    let corner = part.at_vertex([40.0, 30.0, 20.0]);
    part.rounded("Setback 3.5", round(corner, 3.0, setback(3.5, SetbackFit::Keep)), false, 1);
}

#[test]
fn p20_fans_on_cylinders_oblique_and_mixed_corners() {
    // cov-fillet-g2-corner-beside-a-cylinder: a block cut back by a rod.
    let mut part = block_and_rod(true);
    let corner = part.at_vertex([75f64.sqrt(), 5.0, 15.0]);
    part.rounded("Corner beside a cylinder", round(corner, 2.0, G2), false, 1);
    // cov-fillet-g2-oblique-three-edge-corner: a prism on a triangle with a 45 degree
    // corner.
    let mut part = Part::new("Wedge");
    part.outline(
        "top",
        0.0,
        vec![
            json!({"type":"line","a":{"u":0,"v":0},"b":{"u":40,"v":0}}),
            json!({"type":"line","a":{"u":40,"v":0},"b":{"u":40,"v":40}}),
            json!({"type":"line","a":{"u":40,"v":40},"b":{"u":0,"v":0}}),
        ],
    );
    let sketch = part.last_name();
    part.tool("extrude", json!({"sketch":sketch,"depth":20,"flip":false}));
    let corner = part.at_vertex([0.0, 0.0, 20.0]);
    part.rounded("Oblique corner", round(corner, 2.0, G2), false, 1);
    // cov-fillet-g2-mixed-corner: the corner of a pocket's lip.
    let mut part = pocket();
    let corner = part.at_vertex([15.0, 10.0, 10.0]);
    part.rounded("Mixed corner", round(corner, 2.0, G2), false, 1);
}

#[test]
fn p20_apexes_of_four_and_five_edges() {
    // cov-fillet-g2-four-edge-apex-corner and cov-fillet-g2-five-edge-apex-corner.
    for (five, edges) in [(false, 4), (true, 5)] {
        let mut part = apex(five);
        let corner = part.at_vertex([0.0, 0.0, 10.0]);
        assert_eq!(corner.len(), edges);
        part.rounded(&format!("{edges}-edge apex"), round(corner, 0.5, G2), false, 1);
    }
}

#[test]
fn p20_rolling_corners_at_a_tangent_wall_take_a_later_bore() {
    // report-fillet-g2-corner-of-bar-running-into-cylinder(-outside-setback).
    rolling_corner_takes_a_later_bore(0.0, "Rolling bar");
}

#[test]
fn p20_rolling_corners_off_square_by_solver_residue_take_a_later_bore() {
    // The same with the bar's left end off square by solver residue:
    // report-fillet-curvature-three-edges-at-bar-corner-solver-residues(-outside-setback).
    rolling_corner_takes_a_later_bore(0.000_000_008, "Rolling bar, solver residue");
}

/// Closes the peg's bar corner with a fitted curvature patch, then drills a 4 mm hole
/// through the bar outside the setback.
fn rolling_corner_takes_a_later_bore(left: f64, case: &str) {
    let mut part = peg(left);
    let corner = part.at_vertex([left, 0.0, 10.0]);
    part.rounded(case, round(corner, 2.0, G2_CORNER), false, 1);
    let volume = part.volume();
    let labels = part.labels();
    // A circle sketched on the bar's top and cut through all, as a user draws it. The cut
    // starts on the top face, so Catallax drills it by its general Boolean, not its
    // fitted-corner bore (see docs/needs-catallax.md). The bar builds that Boolean twice,
    // here and on reopening, so ci/nextest.toml gives each of these cases a whole core.
    part.bore([20.0, 8.0], 4.0, 10.0);
    // A fitted body's volume is estimated on its display, so the bore is checked by
    // its wall: a cylinder of radius 2 through the bar's 10 mm.
    let removed = volume - part.volume();
    assert!(removed > 0.0, "{case}: the bore removed {removed}");
    // The wall may come in pieces: together they fill the bore's box.
    let wall: Vec<_> = part
        .topology()
        .faces
        .into_iter()
        .filter(|f| {
            f.normal.is_none()
                && f.bbox.min.x > 17.9
                && f.bbox.max.x < 22.1
                && f.bbox.min.y > 5.9
                && f.bbox.max.y < 10.1
        })
        .collect();
    let span = |get: fn(&soliddraft_kernel_api::FaceInfo) -> (f64, f64)| {
        wall.iter().map(get).fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), (a, b)| (lo.min(a), hi.max(b)))
    };
    let (x, y, z) = (
        span(|f| (f.bbox.min.x, f.bbox.max.x)),
        span(|f| (f.bbox.min.y, f.bbox.max.y)),
        span(|f| (f.bbox.min.z, f.bbox.max.z)),
    );
    let through = (x.0 - 18.0).abs() < 0.05
        && (x.1 - 22.0).abs() < 0.05
        && (y.0 - 6.0).abs() < 0.05
        && (y.1 - 10.0).abs() < 0.05
        && z.0 < 0.05
        && z.1 > 9.95;
    let summary: Vec<_> = wall.iter().map(|f| (f.surface, f.bbox)).collect();
    assert!(through, "{case}: no bore wall through the bar: {summary:?}");
    part.finished(&format!("{case}, bored"), &labels, true);
}

#[test]
fn p20_setback_fits_shorten_transitions_on_short_edges() {
    // 9-fillet-corner-curvature-with-reduce-fit and -taper-fit: an 8 mm setback fits the
    // long edges of a 60 x 40 x 5 block but not its 5 mm one.
    let mut part = Part::new("Thin block");
    part.box_at([0.0; 3], [60.0, 40.0, 5.0]);
    let corner = part.at_vertex([60.0, 40.0, 5.0]);
    let message = part.not_rounded("No fit", round(corner.clone(), 2.0, setback(8.0, SetbackFit::Keep)));
    assert_eq!(
        message,
        "The setback does not fit on the selected edges. Use a smaller setback, or shorten it on short edges."
    );
    let mut volumes = Vec::new();
    for fit in [SetbackFit::Reduce, SetbackFit::Taper] {
        let mut part = Part::new("Thin block");
        part.box_at([0.0; 3], [60.0, 40.0, 5.0]);
        let corner = part.at_vertex([60.0, 40.0, 5.0]);
        part.rounded(&format!("{fit:?}"), round(corner, 2.0, setback(8.0, fit)), false, 1);
        volumes.push(part.volume());
    }
    // Taper keeps the long edges' 8 mm, so it leaves more material than reduce.
    assert!(volumes[1] > volumes[0], "{volumes:?}");
}

#[test]
fn p20_several_corners_in_one_fillet() {
    let box_ = || {
        let mut part = Part::new("Two corners");
        part.box_at([0.0; 3], [60.0, 40.0, 20.0]);
        part
    };
    // Opposite corners in one operation.
    let mut part = box_();
    let mut edges = part.at_vertex([60.0, 40.0, 20.0]);
    edges.extend(part.at_vertex([0.0, 0.0, 0.0]));
    part.rounded("Opposite corners", round(edges, 2.0, G2), false, 2);
    // Two corners sharing the strip along their common edge.
    let mut part = box_();
    let mut edges = part.at_vertex([60.0, 40.0, 20.0]);
    for edge in part.at_vertex([60.0, 0.0, 20.0]) {
        if !edges.contains(&edge) {
            edges.push(edge);
        }
    }
    assert_eq!(edges.len(), 5);
    part.rounded("Corners sharing a strip", round(edges, 2.0, G2), false, 2);
}

// ------------------------------------------------------------------------------------
// P21: bend and twist on general bodies
// ------------------------------------------------------------------------------------

impl Part {
    fn bend(&mut self, point: [f64; 3], axis: [f64; 3], toward: [f64; 3], radius: f64) {
        self.tool("bend", json!({"point":point,"axis":axis,"toward":toward,"radius":radius}));
    }

    fn twist(&mut self, point: [f64; 3], axis: [f64; 3], angle: f64, length: f64) {
        self.tool("twist", json!({"point":point,"axis":axis,"angle":angle,"length":length}));
    }

    /// Deforms the part and checks it as a user meets it. A twist, and a bend whose
    /// neutral plane is the body's middle, keep the volume. A deformed body is measured on
    /// its display, whose facets cut a curved wall's chords, so the check allows 3%.
    fn deformed(&mut self, case: &str, keeps_volume: bool, deform: impl FnOnce(&mut Part)) {
        let (labels, volume) = (self.labels(), self.volume());
        deform(self);
        let after = self.volume();
        if keeps_volume {
            assert!((after - volume).abs() <= 0.03 * volume, "{case}: volume {volume} became {after}");
        }
        self.finished(case, &labels, true);
    }
}

/// A 30 x 2 x 20 plate standing at y = 19..21, with a hole of radius 3 through it.
fn drilled_plate() -> Part {
    let mut part = Part::new("Drilled plate");
    part.tool(
        "sketch",
        json!({"plane":"top","shapes":[{"shape":"rectangle","center":[0,20,0],"width":30,"height":2}]}),
    );
    let sketch = part.last_name();
    part.tool("extrude", json!({"sketch":sketch,"depth":20,"flip":false}));
    part.tool("sketch", json!({"plane":"front","shapes":[{"shape":"circle","center":[0,0,10],"diameter":6}]}));
    let sketch = part.last_name();
    part.tool("cut", json!({"sketch":sketch,"through_all":true,"depth":1,"flip":false}));
    part
}

/// A prism under a quadratic Bezier arch 6 wide and 6 high, 10 long along z.
fn arch() -> Part {
    let mut part = Part::new("Arch");
    part.outline(
        "top",
        0.0,
        vec![
            json!({"type":"line","a":{"u":-3,"v":0},"b":{"u":3,"v":0}}),
            json!({"type":"spline","mode":"control","points":[{"u":3,"v":0},{"u":0,"v":6},{"u":-3,"v":0}]}),
        ],
    );
    let sketch = part.last_name();
    part.tool("extrude", json!({"sketch":sketch,"depth":10,"flip":false}));
    part
}

#[test]
fn p21_bend_a_drilled_plate_across_its_hole() {
    let mut part = drilled_plate();
    part.deformed("Drilled plate bent", true, |p| p.bend([0.0; 3], [0.0, 0.0, 1.0], [0.0, 1.0, 0.0], 20.0));
}

#[test]
fn p21_bend_an_imported_solid() {
    let mut part = Part::imported("Imported plate", drilled_plate().step("drilled plate"));
    part.deformed("Imported plate bent", true, |p| p.bend([0.0; 3], [0.0, 0.0, 1.0], [0.0, 1.0, 0.0], 20.0));
}

#[test]
fn p21_twist_a_rod_beside_its_axis_and_a_rounded_bar() {
    let mut part = Part::new("Rod");
    part.rod([8.0, 0.0], 6.0, 0.0, 20.0, None);
    part.deformed("Rod twisted", true, |p| p.twist([0.0; 3], [0.0, 0.0, 1.0], 15.0, 20.0));

    // A bar with one vertical edge rounded before the twist.
    let mut part = Part::new("Rounded bar");
    part.box_at([-5.0, -5.0, 0.0], [10.0, 10.0, 40.0]);
    let edge = part.edges(|e| near(e.midpoint.x, 5.0) && near(e.midpoint.y, 5.0));
    part.command("Round", round(edge, 2.0, FilletStyle::Circular));
    part.deformed("Rounded bar twisted", true, |p| p.twist([0.0; 3], [0.0, 0.0, 1.0], 30.0, 40.0));
}

#[test]
fn p21_spline_faces_twist_and_bend() {
    let mut part = arch();
    part.deformed("Arch twisted", true, |p| p.twist([0.0; 3], [0.0, 0.0, 1.0], 30.0, 10.0));
    let mut part = arch();
    part.deformed("Arch bent", false, |p| p.bend([0.0, -20.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], 20.0));
}

#[test]
fn p21_a_twisted_bar_bends_again() {
    let mut part = Part::new("Bar");
    part.box_at([-5.0, -5.0, 0.0], [10.0, 10.0, 100.0]);
    part.deformed("Bar twisted", true, |p| p.twist([0.0; 3], [0.0, 0.0, 1.0], 90.0, 100.0));
    part.deformed("Twisted bar bent", true, |p| p.bend([-60.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0], 60.0));
}

#[test]
fn p21_a_bend_through_the_body_says_how_to_fix_it() {
    let mut part = Part::new("Bar on the axis");
    part.box_at([-5.0, -5.0, 0.0], [10.0, 10.0, 40.0]);
    let before = part.doc().model().geometry_hash();
    let out = call_checked(
        &mut AppTools { state: &mut part.state },
        "bend",
        json!({"point":[0,0,0],"axis":[0,0,1],"toward":[0,1,0],"radius":20}),
        &Caller::Mcp { client: "phase 6 acceptance".into() },
    );
    assert!(out.is_error && out.content.contains("Move the bend axis outside the body"), "{}", out.content);
    assert_eq!(part.doc().model().geometry_hash(), before);
}

// ------------------------------------------------------------------------------------
// 6.14 A: stepped holes with far-side stages, and their callouts
// ------------------------------------------------------------------------------------

use soliddraft_kernel_api::recognition::{HoleEnd, StageFound, SteppedHole};
use soliddraft_kernel_api::{HoleDepth, HoleTip};
use soliddraft_model::HoleFeature;
use soliddraft_model::hole_stack::{HoleSide, HoleStage, StageShape};
use soliddraft_model::hole_wizard::{CountersinkOption, HoleEndCondition, HoleStandard, HoleType, HoleWizardSpec};
use soliddraft_model::sketch::P2;

impl Part {
    /// Changes a feature through its form's OK and fails the case unless it builds.
    fn edited(&mut self, case: &str, id: u64, kind: FeatureKind) {
        self.state
            .doc
            .apply_form(Command::EditFeature { id, kind })
            .unwrap_or_else(|error| panic!("{case}: {}", soliddraft_app::geometry_message::for_user(&error)));
        assert_eq!(self.doc().feature(id).unwrap().status, FeatureStatus::Ok, "{case}");
    }

    fn recognised(&self) -> soliddraft_kernel_api::recognition::Recognised {
        let doc = self.doc();
        doc.kernel().recognise(doc.display_body().expect("the part has a body")).unwrap()
    }
}

/// An 80 x 40 x 20 plate with two holes in its top: a 6.6 mm core under a spotface and two
/// counterbores, and an M6 counterbore with the wizard's far side countersink.
fn stepped_plate() -> (Part, [u64; 2]) {
    let mut part = Part::new("Stepped holes");
    part.box_at([0.0; 3], [80.0, 40.0, 20.0]);
    let top = part.face("top", |f| f.normal.is_some_and(|n| n.z > 0.99));
    let stepped = HoleFeature {
        face: top.clone(),
        points: vec![P2::new(20.0, 20.0)],
        diameter: 6.6,
        depth: HoleDepth::Through,
        tip: HoleTip::Flat,
        head: None,
        thread: None,
        sketch: None,
        wizard: None,
        stages: vec![
            HoleStage { side: HoleSide::Near, shape: StageShape::Spotface { diameter: 20.0, depth: 0.5 } },
            HoleStage { side: HoleSide::Near, shape: StageShape::Bore { diameter: 14.0, depth: 6.0 } },
            HoleStage { side: HoleSide::Near, shape: StageShape::Bore { diameter: 10.0, depth: 4.0 } },
        ],
    };
    part.command("Two-stage counterbore with a spotface", Command::AddFeature(FeatureKind::Hole(stepped)));
    let first = part.doc().features.last().unwrap().id;
    let mut spec = HoleWizardSpec::new(HoleStandard::Iso, HoleType::Counterbore);
    spec.end_condition = HoleEndCondition::ThroughAll;
    spec.options.far_side_csk = Some(CountersinkOption { diameter: 10.0, angle_deg: 90.0 });
    let resolved = spec.resolve_defaults();
    let far = HoleFeature {
        face: top,
        points: vec![P2::new(60.0, 20.0)],
        diameter: resolved.diameter,
        depth: spec.legacy_depth(),
        tip: resolved.tip,
        head: resolved.head,
        thread: None,
        sketch: None,
        wizard: Some(spec),
        stages: Vec::new(),
    };
    part.command("Counterbore with a far side countersink", Command::AddFeature(FeatureKind::Hole(far)));
    let second = part.doc().features.last().unwrap().id;
    (part, [first, second])
}

/// Each stage as (bore or cone, diameter, depth or angle), from the mouth in.
fn stages(end: &HoleEnd) -> Vec<(char, f64, f64)> {
    end.stages
        .iter()
        .map(|stage| match stage.shape {
            StageFound::Bore { diameter, depth, .. } => ('B', diameter, depth),
            StageFound::Cone { diameter, angle_deg } => ('C', diameter, angle_deg),
        })
        .collect()
}

fn same_stages(case: &str, got: Vec<(char, f64, f64)>, want: &[(char, f64, f64)]) {
    let close = got.len() == want.len()
        && got.iter().zip(want).all(|(a, b)| a.0 == b.0 && (a.1 - b.1).abs() < 1e-6 && (a.2 - b.2).abs() < 1e-6);
    assert!(close, "{case}: stages {got:?}, want {want:?}");
}

/// The stepped hole at `x`, with its end at height `z`.
fn end_at(case: &str, holes: &[SteppedHole], x: f64, z: f64) -> (SteppedHole, HoleEnd) {
    let hole = holes
        .iter()
        .find(|hole| hole.ends.iter().any(|end| near(end.center.x, x)))
        .unwrap_or_else(|| panic!("{case}: no stepped hole at x = {x} in {holes:#?}"));
    let end = hole.ends.iter().find(|end| near(end.center.z, z)).unwrap_or_else(|| panic!("{case}: no end at z = {z}"));
    (hole.clone(), end.clone())
}

/// What the recogniser reads of both holes: each core, which end has which stages.
fn check_stacks(case: &str, holes: &[SteppedHole], second_bore: f64, head: (f64, f64), second_stage: f64) {
    assert_eq!(holes.len(), 2, "{case}: {holes:#?}");
    let (hole, top) = end_at(case, holes, 20.0, 20.0);
    assert!(near(hole.core_diameter, 6.6) && hole.through, "{case}: {hole:#?}");
    same_stages(case, stages(&top), &[('B', 20.0, 0.5), ('B', 14.0, second_stage), ('B', 10.0, 4.0)]);
    let (_, bottom) = end_at(case, holes, 20.0, 0.0);
    assert!(bottom.open && bottom.stages.is_empty(), "{case}: {bottom:#?}");
    let (hole, top) = end_at(case, holes, 60.0, 20.0);
    assert!(near(hole.core_diameter, second_bore) && hole.through, "{case}: {hole:#?}");
    same_stages(case, stages(&top), &[('B', head.0, head.1)]);
    let (_, bottom) = end_at(case, holes, 60.0, 0.0);
    same_stages(case, stages(&bottom), &[('C', 10.0, 90.0)]);
}

#[test]
fn a_stepped_holes_keep_core_ends_and_stage_faces_through_reopen_and_step() {
    let (mut part, [first, second]) = stepped_plate();
    let Some(FeatureKind::Hole(far)) = part.doc().feature(second).map(|f| f.kind.clone()) else { panic!() };
    let Some(soliddraft_kernel_api::HoleHead::Counterbore { diameter, depth }) = far.head else { panic!() };
    let (core2, head) = (far.diameter, (diameter, depth));

    // The volume the stack takes out: each bore and the far countersink's ring.
    let pi = std::f64::consts::PI;
    let disc = |d: f64, h: f64| pi * d * d / 4.0 * h;
    let ring = {
        let (big, small) = (5.0, core2 / 2.0);
        let h = big - small;
        pi * h / 3.0 * (big * big + big * small + small * small) - pi * small * small * h
    };
    let removed = disc(20.0, 0.5)
        + disc(14.0, 6.0)
        + disc(10.0, 4.0)
        + disc(6.6, 9.5)
        + disc(head.0, head.1)
        + disc(core2, 20.0 - head.1)
        + ring;
    let volume = part.volume();
    assert!((80.0 * 40.0 * 20.0 - removed - volume).abs() < 1e-6, "{volume}");

    // Every stage keeps a face of its own, named by the stage.
    let labels = part.labels();
    for part_name in
        ["stage 1 wall", "stage 2 wall", "stage 2 floor", "stage 3 wall", "stage 3 floor", "far countersink"]
    {
        assert!(labels.iter().any(|label| label.contains(part_name)), "no {part_name} in {labels:?}");
    }
    check_stacks("built", &part.recognised().stepped_holes, core2, head, 6.0);
    part.finished("Stepped holes", &labels, false);

    // An edit to the second counterbore keeps every stage's face, the one it changes too.
    let Some(FeatureKind::Hole(mut stepped)) = part.doc().feature(first).map(|f| f.kind.clone()) else { panic!() };
    stepped.stages[1].shape = StageShape::Bore { diameter: 14.0, depth: 5.0 };
    part.edited("Shallower second counterbore", first, FeatureKind::Hole(stepped));
    check_stacks("edited", &part.recognised().stepped_holes, core2, head, 5.0);
    part.finished("Edited stepped holes", &labels, false);

    // STEP keeps the stacks: a received file shows the same cores, ends and stages.
    let received = Part::imported("Stepped holes received", part.step("Stepped holes"));
    check_stacks("received", &received.recognised().stepped_holes, core2, head, 5.0);
}

#[test]
fn a_drawing_calls_out_the_authored_stack() {
    let (part, [_, second]) = stepped_plate();
    let Some(FeatureKind::Hole(far)) = part.doc().feature(second).map(|f| f.kind.clone()) else { panic!() };
    let Some(soliddraft_kernel_api::HoleHead::Counterbore { diameter: head, depth: head_depth }) = far.head else {
        panic!()
    };
    let mut top = soliddraft_app::drawing::NewDrawing::new();
    for (view, on) in &mut top.views {
        *on = *view == soliddraft_kernel_api::drawing::StandardView::Top;
    }
    let session = soliddraft_app::drawing::create_drawing(&part.state, &top).unwrap();
    let sheet = &session.doc.drawing.sheets[0];
    let projected = session.doc.projected_of(sheet.views[0].id).unwrap();
    let ctx = soliddraft_app::drawing::part::PartContext::new(&part.state.doc).unwrap();
    let s = &soliddraft_drawing::library::template(sheet.template.as_str()).style_file().symbols;
    let callout = |radius: f64| {
        let mut texts: Vec<_> = projected
            .circles
            .iter()
            .filter(|c| (c.model_radius - radius).abs() < 1e-6)
            .map(|c| soliddraft_app::drawing::part::hole_callout(&ctx, c, &projected, sheet.template.as_str()))
            .collect();
        texts.dedup();
        texts
    };
    let (d, deep, cb, csk) = (&s.diameter, &s.depth, &s.counterbore, &s.countersink);
    assert_eq!(
        callout(10.0),
        [format!("{d}6.6 {}\n{} {d}20 {deep} 0.5\n{cb} {d}14 {deep} 6\n{cb} {d}10 {deep} 4", s.through, s.spotface)]
    );
    assert_eq!(
        callout(head / 2.0),
        [format!(
            "{d}{} {}\n{cb} {d}{head} {deep} {head_depth}\n{} {csk} {d}10 {} 90{}",
            far.diameter, s.through, s.far_side, s.times, s.degree
        )]
    );
}

// ------------------------------------------------------------------------------------
// 6.14 B: two-direction grid patterns of one seed feature
// ------------------------------------------------------------------------------------

/// The circular top rim of the hole at (x, y).
fn rim_at(part: &Part, x: f64, y: f64) -> Vec<EdgeRef> {
    part.edges(|e| {
        e.curve == CurveKind::Circle
            && near(e.midpoint.z, 10.0)
            && ((e.bbox.min.x + e.bbox.max.x) / 2.0 - x).abs() < 0.05
            && ((e.bbox.min.y + e.bbox.max.y) / 2.0 - y).abs() < 0.05
    })
}

fn cones(part: &Part) -> usize {
    part.topology().faces.iter().filter(|f| f.surface == SurfaceKind::Cone).count()
}

#[test]
fn b_a_hole_grid_keeps_every_surviving_copy_reference() {
    let mut part = Part::new("Hole grid");
    part.box_at([0.0; 3], [100.0, 80.0, 10.0]);
    let top = part.face("top", |f| f.normal.is_some_and(|n| n.z > 0.99));
    let seed = HoleFeature {
        face: top,
        points: vec![P2::new(15.0, 15.0)],
        diameter: 6.0,
        depth: HoleDepth::Through,
        tip: HoleTip::Flat,
        head: None,
        thread: None,
        sketch: None,
        wizard: None,
        stages: Vec::new(),
    };
    part.command("Seed hole", Command::AddFeature(FeatureKind::Hole(seed)));
    let seed = part.last_name();
    // Three columns 20 apart and four rows 15 apart, through the assistant's verb.
    part.tool(
        "linear_pattern",
        json!({"source": seed, "direction": [1, 0, 0], "spacing": 20, "count": 3,
               "second_direction": [0, 1, 0], "second_spacing": 15, "second_count": 4}),
    );
    let grid = part.last_name();
    let hole = std::f64::consts::PI * 9.0 * 10.0;
    assert!((part.volume() - (80_000.0 - 12.0 * hole)).abs() < 1e-6, "{}", part.volume());
    let labels = part.labels();
    for copy in ["Copy 1 face", "Copy 0,1 face", "Copy 2,3 face"] {
        assert!(labels.iter().any(|label| label.contains(copy)), "no {copy} in {labels:?}");
    }

    // Every copy's rim but the corner one at (2, 3) takes a chamfer that names it.
    let mut rims = Vec::new();
    for j in 0..4 {
        for i in 0..3 {
            if (i, j) != (2, 3) {
                let rim = rim_at(&part, 15.0 + 20.0 * i as f64, 15.0 + 15.0 * j as f64);
                assert_eq!(rim.len(), 1, "the rim of copy {i},{j}");
                rims.extend(rim);
            }
        }
    }
    part.command(
        "Chamfer the rims",
        Command::AddChamfer {
            params: soliddraft_app::document::ChamferParams { edges: rims, distance: 0.5, other_distance: None },
        },
    );
    let chamfer = part.doc().features.last().unwrap().id;
    assert_eq!(cones(&part), 11);
    let labels = part.labels();
    part.finished("Hole grid", &labels, false);

    // Leave out the corner copy: the chamfer on every surviving copy holds.
    part.tool("edit_pattern", json!({"feature": grid, "count": 3, "step": 20, "skip": [[2, 3]]}));
    assert_eq!(part.doc().feature(chamfer).unwrap().status, FeatureStatus::Ok);
    assert_eq!(cones(&part), 11);
    assert!(rim_at(&part, 55.0, 60.0).is_empty(), "the corner copy is left out");
    // Rows 18 apart: the copies move and every chamfer follows its copy.
    part.tool("edit_pattern", json!({"feature": grid, "count": 3, "step": 20, "second_spacing": 18}));
    assert_eq!(part.doc().feature(chamfer).unwrap().status, FeatureStatus::Ok);
    assert_eq!(cones(&part), 11);
    assert_eq!(rim_at(&part, 35.0, 69.0).len(), 1, "copy 1,3 moved to y = 69");
    part.finished("Edited hole grid", &without(&labels, &["Copy 2,3 face".to_owned()]), false);
}

/// A 100 x 80 x 20 block, a seed cut, and a grid of it: the grid takes out the seed's
/// volume once per cell.
fn grid_of(case: &str, seed: impl FnOnce(&mut Part), grid: Value, cells: f64) {
    let mut part = Part::new(case);
    part.box_at([0.0; 3], [100.0, 80.0, 20.0]);
    let base = part.volume();
    seed(&mut part);
    let one = base - part.volume();
    assert!(one > 0.0, "{case}: the seed cuts");
    let mut grid = grid;
    grid["source"] = json!(part.last_name());
    part.tool("linear_pattern", grid);
    let volume = part.volume();
    assert!((base - cells * one - volume).abs() < 1e-6 * base, "{case}: {volume}");
    let labels = part.labels();
    part.finished(case, &labels, false);
}

#[test]
fn b_complete_grids_of_slots_pockets_and_section_recesses_build() {
    // A mounting slot through the block, three across and two up.
    grid_of(
        "Slot grid",
        |part| {
            part.tool(
                "sketch",
                json!({"plane":"top","offset":20,"shapes":[
                    {"shape":"slot","start":[10,10,20],"end":[22,10,20],"width":6}]}),
            );
            let sketch = part.last_name();
            part.tool("cut", json!({"sketch":sketch,"through_all":true,"depth":1,"flip":false}));
        },
        json!({"direction": [1, 0, 0], "spacing": 30, "count": 3,
               "second_direction": [0, 1, 0], "second_spacing": 25, "second_count": 2}),
        6.0,
    );
    // A 12 x 8 pocket 4 deep, two across and three up.
    grid_of(
        "Pocket grid",
        |part| {
            part.tool(
                "sketch",
                json!({"plane":"top","offset":20,"shapes":[
                    {"shape":"rectangle","center":[15,12,20],"width":12,"height":8}]}),
            );
            let sketch = part.last_name();
            part.tool("cut", json!({"sketch":sketch,"through_all":false,"depth":4,"flip":false}));
        },
        json!({"direction": [1, 0, 0], "spacing": 40, "count": 2,
               "second_direction": [0, 1, 0], "second_spacing": 20, "second_count": 3}),
        6.0,
    );
    // A recess drawn as a section on the front plane: a trapezoid notch in the top edge,
    // cut 10 mm in. Three across and two back.
    grid_of(
        "Section recess grid",
        |part| {
            part.outline(
                "front",
                0.0,
                vec![
                    json!({"type":"line","a":{"u":8,"v":20},"b":{"u":10,"v":16}}),
                    json!({"type":"line","a":{"u":10,"v":16},"b":{"u":16,"v":16}}),
                    json!({"type":"line","a":{"u":16,"v":16},"b":{"u":18,"v":20}}),
                    json!({"type":"line","a":{"u":18,"v":20},"b":{"u":8,"v":20}}),
                ],
            );
            let sketch = part.last_name();
            part.tool("cut", json!({"sketch":sketch,"through_all":false,"depth":10,"flip":false}));
        },
        json!({"direction": [1, 0, 0], "spacing": 30, "count": 3,
               "second_direction": [0, 1, 0], "second_spacing": 30, "second_count": 2}),
        6.0,
    );
}

// ------------------------------------------------------------------------------------
// 6.14 C: slots and straight-section recesses
// ------------------------------------------------------------------------------------

/// A slot cut with the assistant's slot verb, which makes what the Slot form makes.
fn slot(part: &mut Part, args: Value) -> u64 {
    part.tool("slot", args);
    part.doc().features.last().unwrap().id
}

/// A slot feature's faces: each label once, with the box round its faces.
fn slot_faces(part: &Part, id: u64) -> std::collections::BTreeMap<String, soliddraft_kernel_api::Aabb> {
    let topology = part.topology();
    let mut out = std::collections::BTreeMap::new();
    for face in part.doc().faces.iter().filter(|f| f.feature == id) {
        let bbox = topology.faces.iter().find(|t| t.id == face.id).unwrap().bbox;
        out.entry(face.label.clone())
            .and_modify(|b: &mut soliddraft_kernel_api::Aabb| {
                b.min = Vec3::new(b.min.x.min(bbox.min.x), b.min.y.min(bbox.min.y), b.min.z.min(bbox.min.z));
                b.max = Vec3::new(b.max.x.max(bbox.max.x), b.max.y.max(bbox.max.y), b.max.z.max(bbox.max.z));
            })
            .or_insert(bbox);
    }
    out
}

/// Face boxes are compared to 0.02 mm, as elsewhere in this file.
fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.02
}

fn slot_feature(part: &Part, id: u64) -> soliddraft_model::slot::SlotFeature {
    match &part.doc().feature(id).unwrap().kind {
        FeatureKind::Slot(s) => s.clone(),
        other => panic!("feature {id} is {other:?}"),
    }
}

fn labels_of(faces: &std::collections::BTreeMap<String, soliddraft_kernel_api::Aabb>) -> Vec<&str> {
    faces.keys().map(String::as_str).collect()
}

/// A 120 x 80 x 20 plate with a mounting slot through it, a recess that runs out of its
/// right end, a rounded-U slot and a half-round slot, all cut from its top.
fn slotted_plate() -> (Part, [u64; 4]) {
    let mut part = Part::new("Slotted plate");
    part.box_at([0.0; 3], [120.0, 80.0, 20.0]);
    // Tools name a face by its feature and label.
    let top = "Boss-Extrude1 · End cap";
    let base = part.volume();
    let mounting = slot(&mut part, json!({"plane": top, "start": [15, 15], "end": [35, 15], "width": 8}));
    let cut = base - part.volume();
    let pi = std::f64::consts::PI;
    assert!((cut - (160.0 + 16.0 * pi) * 20.0).abs() < 1e-6 * base, "mounting slot took {cut}");
    let base = part.volume();
    let recess = slot(
        &mut part,
        json!({"plane": top, "start": [100, 40], "end": [130, 40], "width": 16, "kind": "recess", "depth": 5}),
    );
    let cut = base - part.volume();
    assert!((cut - 20.0 * 16.0 * 5.0).abs() < 1e-6 * base, "recess took {cut}");
    let base = part.volume();
    let rounded = slot(
        &mut part,
        json!({"plane": top, "start": [20, 55], "end": [50, 55], "width": 10, "kind": "rounded_u",
               "depth": 6, "radius": 2}),
    );
    let cut = base - part.volume();
    assert!((cut - (52.0 + 2.0 * pi) * 30.0).abs() < 1e-6 * base, "rounded-U slot took {cut}");
    let base = part.volume();
    let half = slot(
        &mut part,
        json!({"plane": top, "start": [60, 65], "end": [90, 65], "width": 8, "kind": "half_round", "depth": 6}),
    );
    let cut = base - part.volume();
    assert!((cut - (16.0 + 8.0 * pi) * 30.0).abs() < 1e-6 * base, "half-round slot took {cut}");
    (part, [mounting, recess, rounded, half])
}

#[test]
fn c_slots_and_recesses_keep_face_roles_through_depth_and_stop_edits() {
    let (mut part, [mounting, recess, rounded, half]) = slotted_plate();
    // Each cut names its faces by the part of the slot they are.
    let mounting_faces = slot_faces(&part, mounting);
    assert_eq!(
        labels_of(&mounting_faces),
        ["Slot far end", "Slot left wall", "Slot right wall", "Slot start end"],
        "mounting slot"
    );
    let recess_faces = slot_faces(&part, recess);
    assert_eq!(
        labels_of(&recess_faces),
        ["Slot floor", "Slot left wall", "Slot right wall", "Slot start end"],
        "the recess runs out of the plate, so it has no far end"
    );
    let rounded_faces = slot_faces(&part, rounded);
    assert_eq!(
        labels_of(&rounded_faces),
        [
            "Slot far end",
            "Slot floor",
            "Slot left round",
            "Slot left wall",
            "Slot right round",
            "Slot right wall",
            "Slot start end"
        ],
        "rounded-U slot"
    );
    let half_faces = slot_faces(&part, half);
    assert_eq!(
        labels_of(&half_faces),
        ["Slot far end", "Slot floor", "Slot left wall", "Slot right wall", "Slot start end"],
        "half-round slot"
    );
    // The left wall of a run along +X is on its +Y side.
    assert!(close(rounded_faces["Slot left wall"].min.y, 60.0), "{rounded_faces:?}");
    assert!(close(rounded_faces["Slot right wall"].max.y, 50.0), "{rounded_faces:?}");
    let labels = part.labels();
    part.finished("Slotted plate", &labels, false);

    // Deeper: the same faces, the floor lower.
    let mut deeper = slot_feature(&part, rounded);
    deeper.depth = soliddraft_kernel_api::HoleDepth::Blind { depth: 8.0 };
    part.edited("Deeper rounded-U slot", rounded, FeatureKind::Slot(deeper));
    let after = slot_faces(&part, rounded);
    assert_eq!(labels_of(&after), labels_of(&rounded_faces), "a depth edit keeps the faces");
    assert!(close(after["Slot floor"].min.z, 12.0), "the floor moved down: {after:?}");
    assert!(close(after["Slot left round"].min.z, 12.0), "{after:?}");
    let mut deeper = slot_feature(&part, recess);
    deeper.depth = soliddraft_kernel_api::HoleDepth::Blind { depth: 7.0 };
    part.edited("Deeper recess", recess, FeatureKind::Slot(deeper));
    let after = slot_faces(&part, recess);
    assert_eq!(labels_of(&after), labels_of(&recess_faces));
    assert!(close(after["Slot floor"].min.z, 13.0), "{after:?}");

    // A later stop: the same faces, the far end further along.
    let mut longer = slot_feature(&part, half);
    longer.end = soliddraft_model::sketch::P2::new(100.0, 65.0);
    part.edited("Longer half-round slot", half, FeatureKind::Slot(longer));
    let after = slot_faces(&part, half);
    assert_eq!(labels_of(&after), labels_of(&half_faces), "a stop edit keeps the faces");
    assert!(close(after["Slot far end"].min.x, 100.0), "{after:?}");
    assert!(close(after["Slot floor"].max.x, 100.0), "{after:?}");
    let mut longer = slot_feature(&part, mounting);
    longer.end = soliddraft_model::sketch::P2::new(45.0, 15.0);
    part.edited("Longer mounting slot", mounting, FeatureKind::Slot(longer));
    assert_eq!(labels_of(&slot_faces(&part, mounting)), labels_of(&mounting_faces));
    part.finished("Edited slots", &labels, false);

    // What a user receives in STEP reads back as the same cuts.
    let received = Part::imported("Slotted plate STEP", part.step("Slotted plate"));
    let found = received.recognised();
    let [through] = found.slots.as_slice() else { panic!("one slot, not {:#?}", found.slots) };
    assert!(through.through == Some(true) && near(through.width, 8.0) && near(through.length, 38.0), "{through:?}");
    let open: Vec<_> = found.recesses.iter().filter(|r| r.open_sided).collect();
    let [open] = open.as_slice() else { panic!("one recess open at its end, not {:#?}", found.recesses) };
    assert!(near(open.depth, 7.0), "{open:?}");
    use soliddraft_kernel_api::recognition::ChannelSection;
    let rounded_found: Vec<_> =
        found.channels.iter().filter(|c| matches!(c.section, ChannelSection::RoundedU { .. })).collect();
    let [u] = rounded_found.as_slice() else { panic!("one rounded-U slot, not {:#?}", found.channels) };
    assert_eq!(u.section, ChannelSection::RoundedU { radius: 2.0 });
    assert!(near(u.width, 10.0) && near(u.depth, 8.0) && u.length.is_some_and(|l| near(l, 30.0)), "{u:?}");
    assert_eq!((u.open_ends, u.walls.len(), u.ends.len()), (0, 4, 2));
    let half_found: Vec<_> =
        found.channels.iter().filter(|c| matches!(c.section, ChannelSection::HalfRound { .. })).collect();
    let [h] = half_found.as_slice() else { panic!("one half-round slot, not {:#?}", found.channels) };
    assert_eq!(h.section, ChannelSection::HalfRound { radius: 4.0 });
    assert!(near(h.width, 8.0) && near(h.depth, 6.0) && h.length.is_some_and(|l| near(l, 40.0)), "{h:?}");
    assert_eq!((h.open_ends, h.walls.len(), h.ends.len()), (0, 2, 2));
    assert_eq!(found.channels.len(), 2, "{:#?}", found.channels);
    // The half round is a slot, not a hole.
    assert!(found.holes.is_empty(), "{:#?}", found.holes);
}

#[test]
fn c_a_recess_in_round_stock_keeps_its_faces_through_depth_and_stop_edits() {
    // A recess 8 wide along a 30 mm bar that stands 60 long up the Z axis, drawn on the
    // Right plane where it touches the bar.
    let recess = |from: f64, to: f64, depth: f64| {
        FeatureKind::Slot(soliddraft_model::slot::SlotFeature {
            plane: PlaneRef::Datum { datum: soliddraft_model::DatumPlane::Right, offset: 15.0 },
            start: soliddraft_model::sketch::P2::new(0.0, from),
            end: soliddraft_model::sketch::P2::new(0.0, to),
            width: 8.0,
            section: soliddraft_model::slot::SlotSection::Flat,
            ends: soliddraft_model::slot::SlotEnds::Square,
            depth: soliddraft_kernel_api::HoleDepth::Blind { depth },
            flip: false,
        })
    };
    // Across the recess the bar keeps what lies below x = 15 - depth.
    let segment = |depth: f64| {
        let floor: f64 = 15.0 - depth;
        let half = (225.0 - floor * floor).sqrt().min(4.0);
        half * (225.0 - half * half).sqrt() + 225.0 * (half / 15.0).asin() - 2.0 * half * floor
    };
    let mut part = Part::new("Recessed bar");
    part.rod([0.0, 0.0], 30.0, 0.0, 60.0, None);
    let base = part.volume();
    part.command("Bar recess", Command::AddFeature(recess(15.0, 45.0, 4.0)));
    let id = part.doc().features.last().unwrap().id;
    let cut = base - part.volume();
    assert!((cut - 30.0 * segment(4.0)).abs() < 1e-6 * base, "the recess took {cut}");
    let faces = slot_faces(&part, id);
    assert_eq!(
        labels_of(&faces),
        ["Slot far end", "Slot floor", "Slot left wall", "Slot right wall", "Slot start end"],
        "recess in round stock"
    );
    assert!(close(faces["Slot floor"].min.x, 11.0), "{faces:?}");
    let labels = part.labels();
    part.finished("Recessed bar", &labels, false);

    part.edited("Deeper and longer bar recess", id, recess(15.0, 50.0, 5.0));
    let after = slot_faces(&part, id);
    assert_eq!(labels_of(&after), labels_of(&faces), "depth and stop edits keep the faces");
    assert!(close(after["Slot floor"].min.x, 10.0), "{after:?}");
    assert!(close(after["Slot far end"].max.z, 50.0), "{after:?}");
    let cut = base - part.volume();
    assert!((cut - 35.0 * segment(5.0)).abs() < 1e-6 * base, "the edited recess took {cut}");
    part.finished("Edited bar recess", &labels, false);

    // What a user receives in STEP reads back as a channel that opens onto the bar.
    let received = Part::imported("Recessed bar STEP", part.step("Edited bar recess"));
    let found = received.recognised();
    let [channel] = found.channels.as_slice() else { panic!("one channel, not {found:#?}") };
    use soliddraft_kernel_api::recognition::ChannelSection;
    assert_eq!(channel.section, ChannelSection::Flat);
    assert!(near(channel.width, 8.0) && near(channel.depth, 5.0), "{channel:?}");
    assert!(channel.length.is_some_and(|l| near(l, 35.0)) && channel.open_ends == 0, "{channel:?}");
    assert!(near(channel.run.z.abs(), 1.0), "{channel:?}");
    assert_eq!(channel.opens_onto.len(), 1, "it opens onto the bar's round face");
}

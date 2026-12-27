//! A thread mark on a shaft and a turned cut on the Catallax backend: the shaft keeps its plain
//! cylinder and the part states the thread, as the user meets it: built, refused, shortened by
//! a later cut, saved in format 19 and reopened, and through STEP.

use std::sync::Arc;

use soliddraft_kernel_api::pmi::PmiKind;
use soliddraft_kernel_api::{CurveKind, EdgeId, StepOptions};
use soliddraft_kernel_catallax::CatallaxKernel;
use soliddraft_model::file::{FORMAT, THREAD_MARK_FORMAT};
use soliddraft_model::sketch::{P2, Sketch, solve::solve};
use soliddraft_model::thread::{HoleThread, metric};
use soliddraft_model::{
    Command, DatumPlane, Document, EndCondition, ExtrudeFeature, ExtrudeOp, FeatureId, FeatureKind, FeatureStatus,
    FileError, ProfileSource, RevolveFeature, ShaftThread, SketchFeature, SketchPlane,
};

fn add(doc: &mut Document, kind: FeatureKind) -> FeatureId {
    doc.execute(Command::AddFeature { kind, name: None, position: None, via_assistant: false })
        .unwrap()
        .created
        .unwrap()
}

fn sketch(doc: &mut Document, datum: DatumPlane, offset: f64, draw: impl FnOnce(&mut Sketch)) -> FeatureId {
    let mut s = Sketch::new();
    draw(&mut s);
    solve(&mut s, None, true);
    add(doc, FeatureKind::Sketch(SketchFeature { plane: SketchPlane::Datum { datum, offset }, sketch: s }))
}

/// A round boss or cut of diameter `d` from `offset` above the Top plane, `depth` upwards.
fn round(doc: &mut Document, offset: f64, d: f64, depth: f64, operation: ExtrudeOp) -> FeatureId {
    let profile = sketch(doc, DatumPlane::Top, offset, |s| drop(s.circle_at(P2::ZERO, d).unwrap()));
    add(
        doc,
        FeatureKind::Extrude(ExtrudeFeature {
            profile: ProfileSource::Sketch { feature: profile },
            operation,
            end: EndCondition::Blind { depth },
            reverse: false,
            options: Default::default(),
        }),
    )
}

/// The full circle of radius `r` at height `z`.
fn rim(doc: &Document, r: f64, z: f64) -> EdgeId {
    let topology = doc.kernel().topology(doc.body().unwrap()).unwrap();
    let is = |e: &&soliddraft_kernel_api::EdgeInfo| {
        e.curve == CurveKind::Circle
            && (e.midpoint.z - z).abs() < 1e-6
            && (e.length - std::f64::consts::TAU * r).abs() < 1e-3
    };
    topology.edges.iter().find(is).unwrap_or_else(|| panic!("no rim R{r} at {z}")).id
}

fn m8(length: Option<f64>) -> HoleThread {
    HoleThread { length, ..HoleThread::coarse_on_shaft(metric(8.0).unwrap()) }
}

fn mark(doc: &mut Document, edge: EdgeId, thread: HoleThread) -> FeatureId {
    let edge = Box::new(doc.edge_ref(edge).unwrap());
    add(doc, FeatureKind::Thread(ShaftThread { edge, thread }))
}

/// A Ø8 shank 30 long on a Ø13 head, marked M8 for 22 from its free end.
fn screw() -> (Document, FeatureId) {
    let mut d = Document::new("Screw", Arc::new(CatallaxKernel::new()));
    round(&mut d, 0.0, 13.0, 5.0, ExtrudeOp::Boss);
    round(&mut d, 5.0, 8.0, 30.0, ExtrudeOp::Boss);
    let edge = rim(&d, 4.0, 35.0);
    let thread = mark(&mut d, edge, m8(Some(22.0)));
    (d, thread)
}

fn volume(d: &Document) -> f64 {
    d.kernel().mass_properties(d.body().unwrap()).unwrap().volume.without_mark()
}

fn callouts(d: &Document) -> Vec<(String, Option<String>)> {
    d.pmi_rows().into_iter().filter(|row| row.feature.is_some()).map(|row| (row.callout(), row.problem)).collect()
}

fn failed(d: &Document, id: FeatureId, says: &str) {
    match d.status(id) {
        Some(FeatureStatus::Failed(why)) => assert!(why.contains(says), "{why}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_shaft_states_its_thread_and_keeps_its_cylinder() {
    let (mut d, thread) = screw();
    let before = volume(&d);
    assert!(d.status(thread).unwrap().is_ok(), "{:?}", d.status(thread));
    let walls = d.threaded_walls();
    assert_eq!(walls.len(), 1);
    let wall = &walls[0];
    assert!(wall.on_shaft && !wall.through && (wall.radius - 4.0).abs() < 1e-9, "{wall:?}");
    assert!((wall.entry.z - 35.0).abs() < 1e-9 && (wall.direction.z + 1.0).abs() < 1e-9, "{wall:?}");
    assert_eq!(wall.depth(), Some(22.0));
    assert_eq!(callouts(&d), [("M8x1.25-6g \u{d7} 22".to_owned(), None)]);

    // The whole wall, when no length is given.
    let edge = d.feature(thread).unwrap().kind.clone();
    let FeatureKind::Thread(marked) = edge else { panic!("a thread") };
    let whole = FeatureKind::Thread(ShaftThread { thread: m8(None), ..marked.clone() });
    d.execute(Command::EditFeature { id: thread, kind: whole }).unwrap();
    assert_eq!(callouts(&d)[0].0, "M8x1.25-6g \u{d7} 30");
    assert!((volume(&d) - before).abs() < 1e-9);
    d.undo().unwrap();

    // Turned shorter by a later cut, it is as long as what is left; without the shaft it says so.
    round(&mut d, 25.0, 20.0, 20.0, ExtrudeOp::Cut);
    assert_eq!(callouts(&d)[0].0, "M8x1.25-6g \u{d7} 12");
    round(&mut d, 4.0, 20.0, 40.0, ExtrudeOp::Cut);
    assert!(d.threaded_walls().is_empty());
    assert!(callouts(&d)[0].1.as_ref().unwrap().contains("no shaft any more"), "{:?}", callouts(&d));
}

#[test]
fn a_thread_stays_on_the_stretch_of_shaft_it_was_put_on() {
    // A rod 40 long with a collar from 15 to 18, or a groove there: its wall is in two pieces.
    for (d, operation) in [(16.0, ExtrudeOp::Boss), (6.0, ExtrudeOp::Cut)] {
        let mut rod = Document::new("Rod", Arc::new(CatallaxKernel::new()));
        round(&mut rod, 0.0, 8.0, 40.0, ExtrudeOp::Boss);
        if operation == ExtrudeOp::Boss {
            round(&mut rod, 15.0, d, 3.0, operation);
        } else {
            let ring = sketch(&mut rod, DatumPlane::Top, 15.0, |s| {
                s.circle_at(P2::ZERO, 12.0).unwrap();
                s.circle_at(P2::ZERO, d).unwrap();
            });
            add(
                &mut rod,
                FeatureKind::Extrude(ExtrudeFeature {
                    profile: ProfileSource::Sketch { feature: ring },
                    operation,
                    end: EndCondition::Blind { depth: 3.0 },
                    reverse: false,
                    options: Default::default(),
                }),
            );
        }
        let edge = rim(&rod, 4.0, 0.0);
        mark(&mut rod, edge, m8(None));
        assert_eq!(callouts(&rod), [("M8x1.25-6g \u{d7} 15".to_owned(), None)], "{operation:?}");
        let walls = rod.threaded_walls();
        assert_eq!((walls[0].spans.len(), walls[0].faces.len()), (1, 1), "{walls:?}");
        assert!((walls[0].end() - 15.0).abs() < 1e-9, "{walls:?}");
    }

    // From the collar on, with the first 2 mm turned off later: the piece behind does not count.
    let mut rod = Document::new("Rod", Arc::new(CatallaxKernel::new()));
    round(&mut rod, 0.0, 8.0, 40.0, ExtrudeOp::Boss);
    round(&mut rod, 10.0, 16.0, 3.0, ExtrudeOp::Boss);
    let edge = rim(&rod, 4.0, 13.0);
    mark(&mut rod, edge, m8(None));
    assert_eq!(callouts(&rod)[0].0, "M8x1.25-6g \u{d7} 27");
    let ring = sketch(&mut rod, DatumPlane::Top, 13.0, |s| {
        s.circle_at(P2::ZERO, 12.0).unwrap();
        s.circle_at(P2::ZERO, 6.0).unwrap();
    });
    add(
        &mut rod,
        FeatureKind::Extrude(ExtrudeFeature {
            profile: ProfileSource::Sketch { feature: ring },
            operation: ExtrudeOp::Cut,
            end: EndCondition::Blind { depth: 2.0 },
            reverse: false,
            options: Default::default(),
        }),
    );
    assert_eq!(callouts(&rod)[0].0, "M8x1.25-6g \u{d7} 25");
}

#[test]
fn a_thread_that_does_not_fit_is_refused() {
    let (mut d, thread) = screw();
    let FeatureKind::Thread(marked) = d.feature(thread).unwrap().kind.clone() else { panic!("a thread") };
    let mut edited = |thread_is: HoleThread, says: &str| {
        let kind = FeatureKind::Thread(ShaftThread { thread: thread_is, ..marked.clone() });
        match d.execute(Command::EditFeature { id: thread, kind }) {
            Ok(_) => failed(&d, thread, says),
            Err(why) => assert!(why.to_string().contains(says), "{why}"),
        }
    };
    edited(HoleThread::coarse_on_shaft(metric(10.0).unwrap()), "goes on a shaft from Ø9.026 to Ø10; this shaft is Ø8.");
    edited(m8(Some(31.0)), "31 mm long but this length of the shaft is 30 mm");
    edited(HoleThread { class: "6H".into(), ..m8(None) }, "not a tolerance class of an external thread");
    edited(HoleThread { pitch: 1.1, ..m8(None) }, "its pitches are 1.25, 1");

    // The rim of a hole is no end of a shaft.
    let mut plate = Document::new("Plate", Arc::new(CatallaxKernel::new()));
    round(&mut plate, 0.0, 40.0, 10.0, ExtrudeOp::Boss);
    round(&mut plate, 0.0, 8.0, 10.0, ExtrudeOp::Cut);
    let edge = rim(&plate, 4.0, 10.0);
    let thread = mark(&mut plate, edge, m8(None));
    failed(&plate, thread, "Give the hole a thread instead");
}

#[test]
fn a_turned_cut_takes_a_groove_out_and_both_need_format_19() {
    let (mut d, thread) = screw();
    let whole = volume(&d);
    d.execute(Command::DeleteFeature { id: thread }).unwrap();
    assert_eq!(d.truth()["format"], FORMAT, "a part without either stays as it was");

    // A groove 2 wide and 1 deep round the shank, from 10 to 12 up.
    let profile = sketch(&mut d, DatumPlane::Front, 0.0, |s| {
        s.rectangle(P2::new(4.0, 11.0), 2.0, 2.0).unwrap();
    });
    let revolve = |operation| {
        FeatureKind::Revolve(RevolveFeature {
            sketch: profile,
            axis_origin: [0.0; 3],
            axis_direction: [0.0, 0.0, 1.0],
            angle_deg: 360.0,
            operation,
        })
    };
    let groove = add(&mut d, revolve(ExtrudeOp::Cut));
    assert!(d.status(groove).unwrap().is_ok(), "{:?}", d.status(groove));
    assert_eq!(d.feature(groove).unwrap().name, "Cut-Revolve1");
    let taken = std::f64::consts::PI * (16.0 - 9.0) * 2.0;
    assert!((whole - volume(&d) - taken).abs() < 1e-6, "{}", whole - volume(&d));
    assert_eq!(d.truth()["format"], THREAD_MARK_FORMAT);
    // The same shape as a ring adds what sticks out.
    d.execute(Command::EditFeature { id: groove, kind: revolve(ExtrudeOp::Boss) }).unwrap();
    let added = std::f64::consts::PI * (25.0 - 16.0) * 2.0;
    assert!((volume(&d) - whole - added).abs() < 1e-6);
    assert_eq!(d.truth()["format"], FORMAT);

    let (d, _) = screw();
    let bytes = d.to_bytes().unwrap();
    let back = Document::from_bytes(&bytes, Arc::new(CatallaxKernel::new())).unwrap();
    assert_eq!((back.part_json(), callouts(&back)), (d.part_json(), callouts(&d)));
    assert_eq!(back.to_bytes().unwrap(), bytes);
    let json = d.part_json();
    assert!(json.contains(THREAD_MARK_FORMAT));
    // An older tag on it is a mistake, whatever that version was for.
    for tag in ["soliddraft-part/17", "soliddraft-part/18"] {
        let other = json.replace(THREAD_MARK_FORMAT, tag);
        let error: FileError = Document::from_part_json(&other, Arc::new(CatallaxKernel::new())).err().unwrap();
        assert!(error.to_string().contains("require soliddraft-part/19"), "{tag}: {error}");
    }
}

#[test]
fn step_carries_the_designation_of_a_shaft() {
    let (d, _) = screw();
    let on_body = d.pmi_on_body();
    assert_eq!(on_body.items, 1, "{:?}", on_body.left_out);
    let step =
        d.kernel().export_step_with_pmi(d.body().unwrap(), &StepOptions::default(), &on_body.for_step()).unwrap();
    let read = d.kernel().read_step_pmi(step.text.as_bytes()).unwrap();
    let mut other = Document::new("Read", Arc::new(CatallaxKernel::new()));
    let import = soliddraft_model::ImportStepFeature::new("screw.step", step.text.clone().into_bytes());
    let import = add(&mut other, FeatureKind::ImportStep(import));
    let (items, report) = other.pmi_from_step(&[import], &read);
    assert!(report.left_out.is_empty(), "{:?}", report.left_out);
    let PmiKind::Size { thread, .. } = &items[0].kind else { panic!("{:?}", items[0]) };
    assert_eq!(thread.as_deref(), Some("M8x1.25-6g"));
}

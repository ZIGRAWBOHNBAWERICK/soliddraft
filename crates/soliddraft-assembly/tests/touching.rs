//! What a clash check says of parts that only touch, wherever the assembly holds them. A placement is
//! kept in binary64 and the mates are solved to 1e-9 mm, so a part is never quite on its seat; that is
//! no overlap and no gap. An overlap or a gap that is meant, however small, is still found.

use std::sync::Arc;

use glam::{DQuat, DVec3};
use soliddraft_assembly::{
    Alignment, AssemblyDocument, CheckRequest, ComponentId, EndpointSelector, FaceSelector, KernelSource, OpenOptions,
    Outcome, PairResult, Placement,
};
use soliddraft_kernel_api::{FaceInfo, Kernel, SurfaceKind, Vec3};
use soliddraft_kernel_catallax::CatallaxKernel;
use soliddraft_model::sketch::{P2, Sketch, solve::solve};
use soliddraft_model::{
    Command, DatumPlane, Document, EndCondition, ExtrudeFeature, ExtrudeOp, FeatureKind, ProfileSource, SketchFeature,
    SketchPlane,
};

/// A part: outlines on the top plane, each extruded from a height.
fn part(kernel: &Arc<dyn Kernel>, steps: &[(&dyn Fn(&mut Sketch), f64, f64)]) -> Document {
    let mut doc = Document::new("Part", kernel.clone());
    for (draw, from, height) in steps {
        let mut sketch = Sketch::new();
        draw(&mut sketch);
        solve(&mut sketch, None, true);
        let mut add = |kind| {
            let command = Command::AddFeature { kind, name: None, position: None, via_assistant: false };
            doc.execute(command).unwrap().created.unwrap()
        };
        let plane = SketchPlane::Datum { datum: DatumPlane::Top, offset: *from };
        let feature = add(FeatureKind::Sketch(SketchFeature { plane, sketch }));
        add(FeatureKind::Extrude(ExtrudeFeature {
            profile: ProfileSource::Sketch { feature },
            operation: ExtrudeOp::Boss,
            end: EndCondition::Blind { depth: *height },
            reverse: false,
            options: Default::default(),
        }));
        assert!(doc.statuses().iter().all(|(_, status)| status.is_ok()), "{:?}", doc.statuses());
    }
    doc
}

/// A box 40 x 30 with a hole of 16 mm through it, 12.3 mm high.
fn housing(kernel: &Arc<dyn Kernel>) -> Document {
    let outline = |s: &mut Sketch| {
        s.rectangle(P2::new(0.0, 0.0), 40.0, 30.0).unwrap();
        s.circle_at(P2::new(0.0, 0.0), 16.0).unwrap();
    };
    part(kernel, &[(&outline, 0.0, 12.3)])
}

/// A lid with a spigot below it, `wide` and `deep`.
fn lid(kernel: &Arc<dyn Kernel>, wide: f64, deep: f64) -> Document {
    let disc = |size: f64| move |s: &mut Sketch| drop(s.circle_at(P2::new(0.0, 0.0), size).unwrap());
    part(kernel, &[(&disc(26.0), 0.0, 4.0), (&disc(wide), -deep, deep)])
}

fn assembled(kernel: &Arc<dyn Kernel>, parts: &[(&Document, Placement)]) -> (AssemblyDocument, Vec<ComponentId>) {
    let store = Arc::new(soliddraft_document::CacheOnlyStore::new());
    let options = OpenOptions {
        display: Some(Arc::new(KernelSource::new(kernel.clone()))),
        revisions: Some(store.clone()),
        ..OpenOptions::default()
    };
    let mut doc = AssemblyDocument::new_with("Touching", options);
    let mut insert = |(part, at): &(&Document, Placement)| {
        let bytes = part.to_bytes().unwrap();
        let known = soliddraft_document::identify(std::io::Cursor::new(&bytes)).unwrap();
        soliddraft_document::RevisionStore::record(&*store, known.id, &known.revision, &bytes);
        let reference = soliddraft_document::DocRef::new(known.id, known.kind, "part.dwprt", known.revision);
        doc.insert(reference, *at).unwrap()
    };
    let ids = parts.iter().map(&mut insert).collect();
    doc.finish_loading();
    (doc, ids)
}

/// The one pair, whether it is listed or clear.
fn checked(doc: &mut AssemblyDocument) -> (Outcome, Option<PairResult>) {
    let report = doc.check_interference(&CheckRequest::default()).unwrap();
    assert_eq!(report.pairs, 1);
    let pair = report.results.into_iter().next();
    (pair.as_ref().map_or(Outcome::Clear, |pair| pair.outcome), pair)
}

/// Lying straight, a quarter turn over, and leaning every way.
fn leans() -> [DQuat; 3] {
    let every_way = DQuat::from_xyzw(0.34, -0.21, 0.6, 0.7).normalize();
    [DQuat::IDENTITY, DQuat::from_rotation_x(std::f64::consts::FRAC_PI_2), every_way]
}

#[test]
fn a_part_on_its_seat_touches_however_both_lean() {
    let kernel: Arc<dyn Kernel> = Arc::new(CatallaxKernel::new());
    let housing = housing(&kernel);
    // The spigot fills the hole, and the lid lies on the top round it.
    let (fits, press, loose) = (lid(&kernel, 16.0, 9.1), lid(&kernel, 16.02, 9.1), lid(&kernel, 15.99, 9.1));
    for lean in leans() {
        let at = |z: f64, turn: f64| {
            let from = DVec3::new(0.1, 0.2, 0.3);
            Placement::new(lean * DQuat::from_rotation_z(turn), from + lean * (DVec3::Z * z))
        };
        for (lid, height, outcome) in [
            (&fits, 12.3, Outcome::Touching),
            (&fits, 12.3_f64.next_up(), Outcome::Touching),
            (&fits, 12.3_f64.next_down(), Outcome::Touching),
            (&loose, 12.3, Outcome::Touching),
            (&loose, 12.3001, Outcome::Clear),
            // Overlaps that are meant: a lid pressed in by 0.1 micrometres, and a press fit.
            (&fits, 12.2999, Outcome::Interferes),
            (&press, 12.3, Outcome::Interferes),
        ] {
            let (mut doc, _) = assembled(&kernel, &[(&housing, at(0.0, 0.0)), (lid, at(height, 0.7))]);
            let (found, pair) = checked(&mut doc);
            assert_eq!(found, outcome, "{height} at {lean:?}: {pair:#?}");
            if let Some(pair) = pair.filter(|pair| pair.outcome == Outcome::Touching) {
                assert_eq!(pair.distance.hi, Some(0.0), "{pair:#?}");
                assert!(pair.why.ends_with(" touch and do not overlap."), "{}", pair.why);
            }
        }
    }
}

/// The mates hold the lid on a housing that leans: where they leave it, it touches.
#[test]
fn mates_on_a_leaning_part_leave_the_other_touching_it() {
    let kernel: Arc<dyn Kernel> = Arc::new(CatallaxKernel::new());
    let (housing, lid) = (housing(&kernel), lid(&kernel, 16.0, 9.1));
    let face = |part: &Document, id: ComponentId, which: &dyn Fn(&FaceInfo) -> bool| {
        let topology = part.kernel().topology(part.body().unwrap()).unwrap();
        let face = topology.faces.iter().find(|f| which(f)).expect("the face").id;
        EndpointSelector { path: id.into(), face: FaceSelector::Picked(part.face_ref(face).unwrap()) }
    };
    let flat = |z: f64, up: Vec3| {
        move |f: &FaceInfo| f.normal.is_some_and(|n| n.dot(up) > 0.999) && (f.centroid.z - z).abs() < 1e-6
    };
    let round = |f: &FaceInfo| f.surface == SurfaceKind::Cylinder && f.bbox.max.x < 8.1;
    for lean in leans() {
        let start = Placement::new(DQuat::from_rotation_y(0.4), DVec3::new(50.0, -20.0, 70.0));
        let (mut doc, ids) =
            assembled(&kernel, &[(&housing, Placement::new(lean, DVec3::new(0.1, 0.2, 0.3))), (&lid, start)]);
        doc.set_fixed(&ids[..1], true).unwrap();
        let ends = [face(&housing, ids[0], &round), face(&lid, ids[1], &round)];
        doc.mate_concentric("Axis", &ends[0], &ends[1], Alignment::Aligned, false, false).unwrap();
        let ends = [face(&housing, ids[0], &flat(12.3, Vec3::Z)), face(&lid, ids[1], &flat(0.0, -Vec3::Z))];
        doc.mate_coincident("Seat", &ends[0], &ends[1], Alignment::Opposed, false).unwrap();
        let (found, pair) = checked(&mut doc);
        assert_eq!(found, Outcome::Touching, "{lean:?}: {pair:#?}");
    }
}

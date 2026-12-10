//! Sketch curves projected from the part follow it through rebuilds, close profiles, and
//! keep their last shape when their source is gone.
use std::sync::Arc;

use soliddraft_kernel_catallax::CatallaxKernel;
use soliddraft_model::sketch::{EntityKind, P2, Sketch};
use soliddraft_model::{
    Command, DatumPlane, Document, EndCondition, ExtrudeFeature, ExtrudeOp, FeatureId, FeatureKind, LinkSource,
    ProfileSource, SketchFeature, SketchPlane,
};

fn add(doc: &mut Document, kind: FeatureKind) -> FeatureId {
    let command = Command::AddFeature { kind, name: None, position: None, via_assistant: false };
    doc.execute(command).unwrap().created.unwrap()
}

fn sketch_on(doc: &mut Document, plane: SketchPlane, sketch: Sketch) -> FeatureId {
    add(doc, FeatureKind::Sketch(SketchFeature { plane, sketch }))
}

fn boss(sketch: FeatureId, depth: f64) -> FeatureKind {
    FeatureKind::Extrude(ExtrudeFeature {
        profile: ProfileSource::Sketch { feature: sketch },
        operation: ExtrudeOp::Boss,
        end: EndCondition::Blind { depth },
        reverse: false,
        options: Default::default(),
    })
}

/// Links `sources` into the sketch `id` as the app's Convert entities does.
fn link(doc: &mut Document, id: FeatureId, sources: &[LinkSource]) {
    let FeatureKind::Sketch(mut feature) = doc.feature(id).unwrap().kind.clone() else { panic!() };
    for source in sources {
        let kinds = doc.link_curves(id, source).unwrap();
        let ids = kinds.into_iter().map(|kind| feature.sketch.add(kind, false)).collect();
        feature.sketch.links.push(source.link(ids));
    }
    doc.execute(Command::EditFeature { id, kind: FeatureKind::Sketch(feature) }).unwrap();
}

/// The linked sketch as the last rebuild placed it, its lines sorted.
fn lines(doc: &Document, id: FeatureId) -> (Sketch, Vec<(P2, P2)>) {
    let linked = doc.built_sketch(id).unwrap().linked.clone().expect("a sketch with links");
    let mut out: Vec<(P2, P2)> = linked
        .drawn()
        .filter_map(|e| match e.kind {
            EntityKind::Line { a, b } if (a.u, a.v) <= (b.u, b.v) => Some((a, b)),
            EntityKind::Line { a, b } => Some((b, a)),
            _ => None,
        })
        .collect();
    out.sort_by(|x, y| (x.0.u, x.0.v).partial_cmp(&(y.0.u, y.0.v)).unwrap());
    (linked, out)
}

fn near(a: P2, u: f64, v: f64) -> bool {
    a.dist(P2::new(u, v)) < 1e-6
}

#[test]
fn projected_edges_and_outlines_follow_the_part_and_stay_when_it_goes() {
    let mut doc = Document::new("Linked sketch", Arc::new(CatallaxKernel::new()));
    let mut circle = Sketch::new();
    circle.add(EntityKind::Circle { center: P2::new(10.0, 0.0), radius: 5.0 }, false);
    let base = sketch_on(&mut doc, SketchPlane::Datum { datum: DatumPlane::Top, offset: 0.0 }, circle);
    let cylinder = add(&mut doc, boss(base, 8.0));

    let topology = doc.kernel().topology(doc.body().unwrap()).unwrap();
    let wall = topology.faces.iter().find(|f| f.normal.is_none()).unwrap().id;
    let top = topology.faces.iter().find(|f| f.normal.is_some_and(|n| n.z > 0.5)).unwrap().id;
    let rim = topology.edges.iter().find(|e| e.faces.contains(&wall) && e.faces.contains(&top)).unwrap().id;
    let (rim, wall, top) = (doc.edge_ref(rim).unwrap(), doc.face_ref(wall).unwrap(), doc.plane_ref(top).unwrap());

    // On the Front plane, X runs right and Z up: the rim is seen edge on, the wall as its
    // two outline lines.
    let front = sketch_on(&mut doc, SketchPlane::Datum { datum: DatumPlane::Front, offset: 0.0 }, Sketch::new());
    link(&mut doc, front, &[LinkSource::Edge(rim.clone()), LinkSource::Silhouette(wall)]);
    let (linked, found) = lines(&doc, front);
    assert_eq!(found.len(), 3, "{found:?}");
    assert!(near(found[0].0, 5.0, 0.0) && near(found[0].1, 5.0, 8.0), "{found:?}");
    assert!(near(found[1].0, 5.0, 8.0) && near(found[1].1, 15.0, 8.0), "{found:?}");
    assert!(near(found[2].0, 15.0, 0.0) && near(found[2].1, 15.0, 8.0), "{found:?}");
    assert!(linked.links.iter().all(|l| l.missing.is_none()));

    // On the cap itself, the rim is a whole circle: a closed profile.
    let cap = sketch_on(&mut doc, SketchPlane::Face { face: top }, Sketch::new());
    link(&mut doc, cap, &[LinkSource::Edge(rim)]);
    assert_eq!(doc.built_sketch(cap).unwrap().regions.as_ref().map(Vec::len), Ok(1));

    // A deeper boss moves the projections with it.
    doc.execute(Command::EditFeature { id: cylinder, kind: boss(base, 12.0) }).unwrap();
    let (_, found) = lines(&doc, front);
    assert!(near(found[1].0, 5.0, 12.0) && near(found[2].1, 15.0, 12.0), "{found:?}");

    // With the boss gone, the curves keep their last shape and say why, and the sketch
    // still builds.
    doc.execute(Command::SetSuppressed { id: cylinder, suppressed: true }).unwrap();
    let (linked, kept) = lines(&doc, front);
    assert_eq!(kept, found);
    assert_eq!(linked.missing_links().count(), 2);
    assert!(doc.status(front).is_some_and(|s| s.is_ok()), "{:?}", doc.status(front));
}

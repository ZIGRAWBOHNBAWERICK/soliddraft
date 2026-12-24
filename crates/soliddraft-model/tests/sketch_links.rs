//! Sketch curves projected from the part follow it through rebuilds, close profiles, and
//! keep their last shape when their source is gone.
use std::sync::Arc;

use soliddraft_kernel_catallax::CatallaxKernel;
use soliddraft_model::sketch::{ConstraintKind, DistanceKind, EntityKind, P2, PointRef, Sketch};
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

/// A round bar at `x`, and a sketch on the Top plane with its rim and a line hung on the
/// rim's centre at one end.
fn rimmed() -> (Document, FeatureId, FeatureId, FeatureId) {
    let mut doc = Document::new("Rim", Arc::new(CatallaxKernel::new()));
    let top = |offset| SketchPlane::Datum { datum: DatumPlane::Top, offset };
    let base = sketch_on(&mut doc, top(0.0), bar(3.0));
    let boss = add(&mut doc, boss(base, 8.0));
    let topology = doc.kernel().topology(doc.body().unwrap()).unwrap();
    let rim = topology.edges.iter().find(|e| (e.bbox.min.z - 8.0).abs() < 0.02).unwrap().id;
    let rim = LinkSource::Edge(doc.edge_ref(rim).unwrap());
    let sketch = sketch_on(&mut doc, top(20.0), Sketch::new());
    link(&mut doc, sketch, &[rim]);
    let FeatureKind::Sketch(mut feature) = doc.feature(sketch).unwrap().kind.clone() else { panic!() };
    let circle = feature.sketch.links[0].entities[0];
    let line = feature.sketch.add(EntityKind::Line { a: P2::new(3.0, 0.0), b: P2::new(30.0, 9.0) }, false);
    let (a, b) = (PointRef::new(line, 0), PointRef::new(circle, 0));
    feature.sketch.constrain(ConstraintKind::Coincident { a, b });
    doc.execute(Command::EditFeature { id: sketch, kind: FeatureKind::Sketch(feature) }).unwrap();
    (doc, base, boss, sketch)
}

fn bar(x: f64) -> Sketch {
    let mut s = Sketch::new();
    s.add(EntityKind::Circle { center: P2::new(x, 0.0), radius: 5.0 }, false);
    s
}

/// Moves the bar as an edit of its sketch does, its circle keeping its name.
fn move_bar(doc: &mut Document, base: FeatureId, x: f64) {
    let FeatureKind::Sketch(mut feature) = doc.feature(base).unwrap().kind.clone() else { panic!() };
    feature.sketch.entities.iter_mut().filter(|e| matches!(e.kind, EntityKind::Circle { .. })).for_each(|e| {
        e.kind = EntityKind::Circle { center: P2::new(x, 0.0), radius: 5.0 };
    });
    doc.execute(Command::EditFeature { id: base, kind: FeatureKind::Sketch(feature) }).unwrap();
}

/// The projected circle's centre, and both ends of the line hung on it, as the sketch shows.
fn shown(doc: &Document, id: FeatureId) -> [P2; 3] {
    let s = doc.built_sketch(id).unwrap().linked.as_ref().expect("a sketch with links");
    let circle = s.entity(s.links[0].entities[0]).unwrap();
    let line = s.entities.iter().find(|e| matches!(e.kind, EntityKind::Line { .. })).unwrap();
    [circle.point(0).unwrap(), line.point(0).unwrap(), line.point(1).unwrap()]
}

fn reopened(doc: &Document) -> Document {
    Document::from_bytes(&doc.to_bytes().unwrap(), Arc::new(CatallaxKernel::new())).unwrap()
}

#[test]
fn a_lost_edge_of_the_part_reopens_where_it_was_last_shown_and_undo_is_exact() {
    let (mut doc, base, boss, sketch) = rimmed();
    let (before, first) = (doc.part_json(), shown(&doc, sketch));
    move_bar(&mut doc, base, 8.0);
    let (moved, followed) = (doc.part_json(), shown(&doc, sketch));
    assert!(near(followed[0], 8.0, 0.0) && near(followed[1], 8.0, 0.0), "{followed:?}");
    doc.execute(Command::SetSuppressed { id: boss, suppressed: true }).unwrap();
    assert_eq!(shown(&doc, sketch), followed);
    let back = reopened(&doc);
    assert_eq!(shown(&back, sketch), followed, "the file holds the shape last shown");
    assert_eq!(back.built_sketch(sketch).unwrap().linked.as_ref().unwrap().missing_links().count(), 1);
    assert_eq!(back.semantic_hash(), doc.semantic_hash());

    let lost = doc.part_json();
    doc.undo().unwrap();
    assert_eq!((doc.part_json(), shown(&doc, sketch)), (moved.clone(), followed));
    doc.undo().unwrap();
    assert_eq!((doc.part_json(), shown(&doc, sketch)), (before, first));
    doc.redo().unwrap();
    assert_eq!(doc.part_json(), moved);
    doc.redo().unwrap();
    assert_eq!((doc.part_json(), shown(&doc, sketch)), (lost, followed));
}

/// Files saved before rebuilds wrote projected curves hold them where they were linked.
#[test]
fn an_older_file_opens_as_it_shows_today_and_opening_changes_nothing() {
    let (mut doc, base, boss, sketch) = rimmed();
    let FeatureKind::Sketch(linked) = doc.feature(sketch).unwrap().kind.clone() else { panic!() };
    move_bar(&mut doc, base, 8.0);
    let followed = shown(&doc, sketch);
    let mut part: serde_json::Value = serde_json::from_str(&doc.part_json()).unwrap();
    let old = part["features"].as_array_mut().unwrap().iter_mut().find(|f| f["id"] == sketch.0).unwrap();
    let text = serde_json::to_string(&FeatureKind::Sketch(linked)).unwrap();
    old["kind"] = serde_json::from_str(&text).unwrap();
    let mut older = Document::from_part_json(&part.to_string(), Arc::new(CatallaxKernel::new())).unwrap();
    assert_eq!(shown(&older, sketch), followed);
    let as_filed = older.semantic_hash();
    assert_ne!(as_filed, doc.semantic_hash(), "the old file has the circle where it was linked");
    older.rebuild();
    assert_eq!(older.semantic_hash(), as_filed);
    // The first command writes the curves, so losing the source keeps the shape shown.
    older.execute(Command::SetSuppressed { id: boss, suppressed: true }).unwrap();
    assert_eq!((shown(&older, sketch), shown(&reopened(&older), sketch)), (followed, followed));
    older.undo().unwrap();
    assert_eq!((older.semantic_hash(), shown(&older, sketch)), (as_filed, followed));
}

#[test]
fn a_configured_part_opens_again_after_its_projected_curves_moved() {
    let (mut doc, base, boss, sketch) = rimmed();
    // The line's length is configured, so each row solves the shared sketch its own way.
    let FeatureKind::Sketch(mut feature) = doc.feature(sketch).unwrap().kind.clone() else { panic!() };
    let line = feature.sketch.entities.iter().find(|e| matches!(e.kind, EntityKind::Line { .. })).unwrap().id;
    let (a, b) = (PointRef::new(line, 0), PointRef::new(line, 1));
    let length = ConstraintKind::Distance { a, b, value: 30.0, kind: DistanceKind::Aligned, label: Default::default() };
    feature.sketch.constrain(length);
    soliddraft_model::sketch::solve::solve(&mut feature.sketch, None, true);
    doc.execute(Command::EditFeature { id: sketch, kind: FeatureKind::Sketch(feature) }).unwrap();
    doc.execute(Command::AddConfiguration { name: "Long".into() }).unwrap();
    let table = doc.values_table();
    let group = table.groups.iter().find(|g| g.feature == sketch).unwrap();
    let name = group.rows.iter().find(|r| r.values[0] == Some(30.0)).unwrap().name.clone();
    let set = Command::SetConfigurationValue { configuration: "Long".into(), name, expression: "50 mm".into() };
    doc.execute(set).unwrap();
    doc.execute(Command::ActivateConfiguration { name: "Long".into() }).unwrap();
    move_bar(&mut doc, base, 8.0);
    let long = shown(&doc, sketch);
    assert!(near(long[1], 8.0, 0.0) && (long[1].dist(long[2]) - 50.0).abs() < 1e-6, "{long:?}");
    let same = |doc: &Document, want: [P2; 3]| {
        let got = shown(doc, sketch);
        assert!(got.iter().zip(want).all(|(p, q)| p.dist(q) < 1e-6), "{got:?} against {want:?}");
    };
    same(&reopened(&doc), long);
    // Lost in one row, the curve stays where every row last had it.
    doc.execute(Command::SetSuppressed { id: boss, suppressed: true }).unwrap();
    same(&doc, long);
    same(&reopened(&doc), long);
    doc.execute(Command::ActivateConfiguration { name: "Default".into() }).unwrap();
    let default = shown(&doc, sketch);
    assert!(near(default[1], 8.0, 0.0) && (default[1].dist(default[2]) - 30.0).abs() < 1e-6, "{default:?}");
    same(&reopened(&doc), default);
}

/// A fork builds and the part adopts it, as every edit in the app does.
#[test]
fn a_build_made_elsewhere_brings_the_projected_curves_with_it() {
    let (mut doc, base, _, sketch) = rimmed();
    let FeatureKind::Sketch(mut feature) = doc.feature(base).unwrap().kind.clone() else { panic!() };
    feature.sketch = {
        let mut s = feature.sketch;
        s.entities.iter_mut().filter(|e| matches!(e.kind, EntityKind::Circle { .. })).for_each(|e| {
            e.kind = EntityKind::Circle { center: P2::new(8.0, 0.0), radius: 5.0 };
        });
        s
    };
    doc.execute_deferred(Command::EditFeature { id: base, kind: FeatureKind::Sketch(feature) }).unwrap();
    let mut built = doc.fork();
    built.rebuild();
    doc.rebuild_reusing(&built).unwrap();
    assert!(near(shown(&doc, sketch)[0], 8.0, 0.0));
    assert_eq!(doc.part_json(), built.part_json());
    let work = doc.rebuild_cache_usage().0;
    doc.undo().unwrap();
    doc.redo().unwrap();
    assert_eq!(doc.rebuild_cache_usage().0, work, "undo and redo find the builds they had");
}

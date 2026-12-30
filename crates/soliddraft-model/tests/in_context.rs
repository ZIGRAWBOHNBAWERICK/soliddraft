//! In-context references in the part: a sketch on a face of another component builds on
//! the plane the part keeps, through save and reopen, follows a moved face as one undo
//! step, and keeps its last plane when the reference breaks.

use std::sync::Arc;

use soliddraft_kernel_api::drawing::Curve3;
use soliddraft_kernel_api::{Plane, Vec3};
use soliddraft_kernel_catallax::CatallaxKernel;
use soliddraft_model::file::{IN_CONTEXT_FORMAT, READINGS_FORMAT};
use soliddraft_model::query::{FaceQuery, Side};
use soliddraft_model::sketch::{
    ConstraintKind, EntityId, EntityKind, LinkContext, ModelLink, ModelLinkKind, P2, Sketch, solve::solve,
};
use soliddraft_model::{
    Command, ContextFace, DatumPlane, Document, EndCondition, ExtrudeFeature, ExtrudeOp, FeatureId, FeatureKind,
    FeatureStatus, ImportStepFeature, LinkSource, ProfileSource, SketchFeature, SketchPlane, context,
};

fn doc() -> Document {
    Document::new("Plate", Arc::new(CatallaxKernel::new()))
}

fn add(doc: &mut Document, kind: FeatureKind) -> FeatureId {
    doc.execute(Command::AddFeature { kind, name: None, position: None, via_assistant: false })
        .unwrap()
        .created
        .unwrap()
}

/// The top face of the base below, as the plate's frame sees it: `z` millimetres up.
fn base_top(z: f64) -> ContextFace {
    ContextFace::new(
        ("assembly-id", "Rig"),
        "2",
        ("1", "base<1>"),
        ("extrude1-end-cap", "Extrude1 · End cap"),
        Plane { origin: Vec3::new(0.0, 0.0, z), normal: Vec3::Z, x_dir: Vec3::X },
    )
}

fn sketch_on(plane: SketchPlane, shape: EntityKind) -> FeatureKind {
    let mut s = Sketch::new();
    s.add(shape, false);
    solve(&mut s, None, true);
    FeatureKind::Sketch(SketchFeature { plane, sketch: s })
}

fn circle() -> EntityKind {
    EntityKind::Circle { center: P2::ZERO, radius: 5.0 }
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

/// The part's body box along z.
fn heights(doc: &Document) -> (f64, f64) {
    let body = doc.body().expect("a body");
    let b = doc.kernel().topology(body).unwrap().bbox;
    (b.min.z, b.max.z)
}

/// The kernel pads the box of a body with curved faces by 0.01 mm; the planes are
/// checked exactly through [`plane_z`].
const BOX_PAD: f64 = 0.011;

fn close(a: (f64, f64), b: (f64, f64)) -> bool {
    (a.0 - b.0).abs() <= BOX_PAD && (a.1 - b.1).abs() <= BOX_PAD
}

/// Where the sketch was built, along z.
fn plane_z(doc: &Document, sketch: FeatureId) -> f64 {
    doc.built_sketch(sketch).expect("a built sketch").plane.origin.z
}

/// A peg sketched on the base's top face 20 mm below the plate's origin, 25 mm tall.
fn pegged() -> (Document, FeatureId, FeatureId) {
    let mut d = doc();
    let sketch = add(&mut d, sketch_on(SketchPlane::Context { context: base_top(-20.0), offset: 0.0 }, circle()));
    let peg = add(&mut d, boss(sketch, 25.0));
    (d, sketch, peg)
}

#[test]
fn a_sketch_on_another_components_face_builds_on_the_kept_plane_and_survives_reopening() {
    let (d, sketch, peg) = pegged();
    assert_eq!(d.status(sketch), Some(&FeatureStatus::Ok));
    assert_eq!(d.status(peg), Some(&FeatureStatus::Ok));
    assert!(close(heights(&d), (-20.0, 5.0)), "{:?}", heights(&d));
    assert_eq!(plane_z(&d, sketch), -20.0);
    let bytes = d.to_bytes().unwrap();
    let back = Document::from_bytes(&bytes, Arc::new(CatallaxKernel::new())).unwrap();
    assert_eq!(context::references(back.features()), context::references(d.features()));
    assert!(close(heights(&back), (-20.0, 5.0)));
    let refs = context::references(back.features());
    assert_eq!(refs.len(), 1);
    assert_eq!((refs[0].0, refs[0].1.label()), (sketch, "base<1> · Extrude1 · End cap".to_owned()));
}

#[test]
fn following_a_moved_face_rebuilds_and_undoes_as_one_step() {
    let (mut d, sketch, _) = pegged();
    let moved = base_top(-20.0).followed(
        "Rig",
        "base<1>",
        Plane { origin: Vec3::new(0.0, 0.0, -15.0), normal: Vec3::Z, x_dir: Vec3::X },
    );
    let kind = context::with_reference(&d.feature(sketch).unwrap().kind, moved).unwrap();
    let depth = d.undo_depth();
    d.execute(Command::EditFeature { id: sketch, kind }).unwrap();
    assert_eq!(d.undo_depth(), depth + 1);
    assert!(close(heights(&d), (-15.0, 10.0)), "{:?}", heights(&d));
    assert_eq!(plane_z(&d, sketch), -15.0);
    d.undo().unwrap();
    assert!(close(heights(&d), (-20.0, 5.0)));
    assert_eq!(plane_z(&d, sketch), -20.0);
    d.redo().unwrap();
    assert!(close(heights(&d), (-15.0, 10.0)));
    assert_eq!(plane_z(&d, sketch), -15.0);
}

#[test]
fn a_broken_reference_keeps_its_plane_and_a_later_feature_builds_on_top() {
    let (mut d, sketch, _) = pegged();
    let broken = base_top(-20.0).broken("base<1> is no longer in the assembly");
    let kind = context::with_reference(&d.feature(sketch).unwrap().kind, broken).unwrap();
    d.execute(Command::EditFeature { id: sketch, kind }).unwrap();
    assert_eq!(d.status(sketch), Some(&FeatureStatus::Ok));
    assert!(close(heights(&d), (-20.0, 5.0)));
    assert_eq!(plane_z(&d, sketch), -20.0);
    let refs = context::references(d.features());
    assert_eq!(refs[0].1.broken.as_deref(), Some("base<1> is no longer in the assembly"));
    // A later feature on the part's own Top plane builds over the kept plane.
    let mut square = Sketch::new();
    square.rectangle(P2::ZERO, 30.0, 30.0).unwrap();
    solve(&mut square, None, true);
    let plate = add(
        &mut d,
        FeatureKind::Sketch(SketchFeature {
            plane: SketchPlane::Datum { datum: DatumPlane::Top, offset: 0.0 },
            sketch: square,
        }),
    );
    let top = add(&mut d, boss(plate, 8.0));
    assert_eq!(d.status(top), Some(&FeatureStatus::Ok));
    assert!(close(heights(&d), (-20.0, 8.0)), "{:?}", heights(&d));
}

#[test]
fn a_kept_plane_that_is_not_a_plane_stops_the_sketch_with_its_reason() {
    let mut d = doc();
    let bad = ContextFace { normal: [0.0, 0.0, 2.0], ..base_top(-20.0) };
    let sketch = add(&mut d, sketch_on(SketchPlane::Context { context: bad, offset: 0.0 }, circle()));
    match d.status(sketch) {
        Some(FeatureStatus::Failed(why)) => assert!(why.contains("unusable") && why.contains("base<1>"), "{why}"),
        other => panic!("expected a failed sketch, got {other:?}"),
    }
}

#[test]
fn an_offset_from_the_kept_plane_moves_the_sketch_along_its_normal() {
    let mut d = doc();
    let sketch = add(&mut d, sketch_on(SketchPlane::Context { context: base_top(-20.0), offset: 4.0 }, circle()));
    add(&mut d, boss(sketch, 6.0));
    assert!(close(heights(&d), (-16.0, -10.0)), "{:?}", heights(&d));
    assert_eq!(plane_z(&d, sketch), -16.0);
}

#[test]
fn a_reference_plane_never_takes_a_face_of_another_component() {
    let mut d = doc();
    let taken = FeatureKind::ReferencePlane(SketchPlane::Context { context: base_top(-20.0), offset: 0.0 });
    let adding = Command::AddFeature { kind: taken.clone(), name: None, position: None, via_assistant: false };
    assert!(d.execute(adding).is_err(), "only a sketch takes another component's face");
    assert!(d.features().is_empty());
    let own = add(&mut d, FeatureKind::ReferencePlane(SketchPlane::Datum { datum: DatumPlane::Top, offset: 5.0 }));
    assert!(d.execute(Command::EditFeature { id: own, kind: taken.clone() }).is_err());
    assert!(context::references(d.features()).is_empty());
    assert!(context::of_feature(&taken).is_none());
}

/// The rim of a hole in the base, `radius` wide at `x`, as the plate last read it.
fn rim(x: f64, radius: f64) -> LinkContext {
    LinkContext {
        assembly: "assembly-id".into(),
        assembly_name: "Rig".into(),
        own: "2".into(),
        component: "1".into(),
        component_name: "base<1>".into(),
        document: "base-id".into(),
        find: None,
        curves: vec![Curve3::Circle { center: Vec3::new(x, 0.0, -20.0), normal: Vec3::Z, radius }],
        points: Vec::new(),
        broken: None,
    }
}

/// The circle the sketch's one link drew, as the last rebuild left it.
fn drawn(doc: &Document, sketch: FeatureId) -> (f64, f64) {
    let linked = doc.built_sketch(sketch).unwrap().linked.as_ref().expect("a linked sketch");
    let of = linked.links[0].entities[0];
    let EntityKind::Circle { center, radius } = linked.entity(of).unwrap().kind else { panic!("{linked:?}") };
    (center.u, radius)
}

#[test]
fn a_curve_of_another_part_is_kept_followed_lost_and_delinked() {
    let mut d = doc();
    let mut s = Sketch::new();
    let circle = s.add(EntityKind::Circle { center: P2::new(3.0, 0.0), radius: 5.0 }, false);
    s.links.push(ModelLink {
        entities: vec![circle],
        kind: ModelLinkKind::Edge,
        reference: "the rim's name on the base".into(),
        label: "base<1> · Rim".into(),
        attachment: false,
        context: Some(Box::new(rim(3.0, 5.0))),
        missing: None,
    });
    let plane = SketchPlane::Datum { datum: DatumPlane::Top, offset: 0.0 };
    let sketch = add(&mut d, FeatureKind::Sketch(SketchFeature { plane, sketch: s }));
    let peg = add(&mut d, boss(sketch, 25.0));

    // It saves in its own format, which an older tag cannot carry, and opens alone.
    let text = d.part_json();
    assert_eq!(d.truth()["format"], IN_CONTEXT_FORMAT);
    let older = text.replace(IN_CONTEXT_FORMAT, "soliddraft-part/13");
    let Err(refused) = Document::from_part_json(&older, Arc::new(CatallaxKernel::new())) else { panic!("opened") };
    assert!(refused.to_string().contains("in-context references require soliddraft-part/16"), "{refused}");
    let mut d = Document::from_bytes(&d.to_bytes().unwrap(), Arc::new(CatallaxKernel::new())).unwrap();
    assert_eq!(d.part_json(), text);
    assert_eq!((drawn(&d, sketch), d.status(peg)), ((3.0, 5.0), Some(&FeatureStatus::Ok)));

    // The base moved and its hole grew; then the base went.
    let read_as = |d: &mut Document, now: LinkContext| {
        let mut kind = d.feature(sketch).unwrap().kind.clone();
        let FeatureKind::Sketch(s) = &mut kind else { panic!() };
        s.sketch.links[0].context = Some(Box::new(now));
        d.execute(Command::EditFeature { id: sketch, kind }).unwrap();
    };
    read_as(&mut d, rim(8.0, 6.0));
    assert_eq!(drawn(&d, sketch), (8.0, 6.0));
    let gone = "base<1> is no longer in the assembly";
    read_as(&mut d, LinkContext { broken: Some(gone.into()), ..rim(8.0, 6.0) });
    let d2 = Document::from_bytes(&d.to_bytes().unwrap(), Arc::new(CatallaxKernel::new())).unwrap();
    assert_eq!((drawn(&d2, sketch), d2.status(peg)), ((8.0, 6.0), Some(&FeatureStatus::Ok)));
    let lost = d2.built_sketch(sketch).unwrap().linked.as_ref().unwrap();
    assert_eq!(lost.links[0].missing.as_deref(), Some(gone));
    assert_eq!(context::all(d2.features())[0].1.broken, Some(gone));

    // Delinked, the circle is the sketch's own, where it last was. The same path in another
    // assembly is another component.
    let feature = d.feature(sketch).unwrap();
    assert!(context::delinked(&feature.kind, Some(("assembly-id", "another component"))).is_none());
    assert!(context::delinked(&feature.kind, Some(("another assembly", "1"))).is_none());
    let kind = context::delinked(&feature.kind, Some(("assembly-id", "1"))).unwrap();
    d.execute(Command::EditFeature { id: sketch, kind }).unwrap();
    let FeatureKind::Sketch(s) = &d.feature(sketch).unwrap().kind else { panic!() };
    assert!(s.sketch.links.is_empty() && context::all(d.features()).is_empty());
    let EntityKind::Circle { center, radius } = s.sketch.entity(circle).unwrap().kind else { panic!() };
    assert_eq!((center.u, radius), (8.0, 6.0));
    assert_eq!(d.status(peg), Some(&FeatureStatus::Ok));
}

#[test]
fn a_delinked_plane_stays_and_follows_nothing() {
    let (mut d, sketch, peg) = pegged();
    let kind = context::delinked(&d.feature(sketch).unwrap().kind, None).unwrap();
    d.execute(Command::EditFeature { id: sketch, kind }).unwrap();
    assert!(context::references(d.features()).is_empty() && context::all(d.features()).is_empty());
    assert_eq!((plane_z(&d, sketch), d.status(peg)), (-20.0, Some(&FeatureStatus::Ok)));
    let back = Document::from_bytes(&d.to_bytes().unwrap(), Arc::new(CatallaxKernel::new())).unwrap();
    assert!(context::references(back.features()).is_empty() && close(heights(&back), (-20.0, 5.0)));
}

#[test]
fn a_query_finds_a_face_and_an_edge_again_when_their_names_are_gone() {
    let mut d = doc();
    let block = |w: f64, extra: usize| {
        let mut s = Sketch::new();
        // Spent ids, so a redrawn outline shares none with the one before it.
        for _ in 0..extra {
            let spent = s.add(circle(), false);
            s.remove_entity(spent);
        }
        s.rectangle(P2::ZERO, w, 20.0).unwrap();
        solve(&mut s, None, true);
        let plane = SketchPlane::Datum { datum: DatumPlane::Top, offset: 0.0 };
        FeatureKind::Sketch(SketchFeature { plane, sketch: s })
    };
    let sketch = add(&mut d, block(30.0, 0));
    let made = add(&mut d, boss(sketch, 10.0));
    let right = FaceQuery { feature: Some(made), side: Some(Side::Right), surface: None };
    let face = d.find_faces(&right)[0];
    assert_eq!(d.query_of_face(face), Some(right));
    let (body, topology) = (d.body().unwrap(), d.kernel().topology(d.body().unwrap()).unwrap());
    let on_top = |t: &soliddraft_kernel_api::Topology, x: f64| {
        let edges = t.edges.iter().filter(|e| (e.bbox.min.x - x).abs() < 0.02 && (e.bbox.min.z - 10.0).abs() < 0.02);
        edges.map(|e| e.id).next().unwrap()
    };
    let edge = on_top(&topology, 15.0);
    let (face_name, edge_name) = (d.face_ref(face).unwrap(), d.edge_ref(edge).unwrap());
    let query = d.query_of_edge(edge).expect("the edge is told apart");
    assert_eq!(d.find_edge_between(&query), Some(edge));
    assert!(d.resolve_edge(&edge_name, body).is_ok());

    d.execute(Command::EditFeature { id: sketch, kind: block(50.0, 9) }).unwrap();
    let (body, topology) = (d.body().unwrap(), d.kernel().topology(d.body().unwrap()).unwrap());
    assert!(d.resolve_face(&face_name, body).is_err() && d.resolve_edge(&edge_name, body).is_err());
    let moved = topology.face(d.find_faces(&right)[0]).unwrap().centroid.x;
    assert!((moved - 25.0).abs() < 1e-9, "{moved}");
    assert_eq!(d.find_edge_between(&query), Some(on_top(&topology, 25.0)));
}

/// A sketch whose one circle follows a rim read at (3, 0) with radius 5.
fn linked_circle(d: &mut Document) -> (FeatureId, EntityId) {
    let mut s = Sketch::new();
    let circle = s.add(EntityKind::Circle { center: P2::new(3.0, 0.0), radius: 5.0 }, false);
    s.links.push(ModelLink {
        entities: vec![circle],
        kind: ModelLinkKind::Edge,
        reference: "the rim".into(),
        label: "base<1> · Rim".into(),
        attachment: false,
        context: Some(Box::new(rim(3.0, 5.0))),
        missing: None,
    });
    let plane = SketchPlane::Datum { datum: DatumPlane::Top, offset: 0.0 };
    (add(d, FeatureKind::Sketch(SketchFeature { plane, sketch: s })), circle)
}

fn read_as(d: &mut Document, sketch: FeatureId, now: LinkContext) {
    let mut kind = d.feature(sketch).unwrap().kind.clone();
    let FeatureKind::Sketch(s) = &mut kind else { panic!() };
    s.sketch.links[0].context = Some(Box::new(now));
    d.execute(Command::EditFeature { id: sketch, kind }).unwrap();
}

/// The circle as the saved sketch has it.
fn saved(d: &Document, sketch: FeatureId, circle: EntityId) -> (f64, f64) {
    let FeatureKind::Sketch(s) = &d.feature(sketch).unwrap().kind else { panic!() };
    let EntityKind::Circle { center, radius } = s.sketch.entity(circle).unwrap().kind else { panic!() };
    (center.u, radius)
}

fn delink(d: &mut Document, sketch: FeatureId) {
    let kind = context::delinked(&d.feature(sketch).unwrap().kind, None).unwrap();
    d.execute(Command::EditFeature { id: sketch, kind }).unwrap();
}

#[test]
fn a_reading_with_another_number_of_curves_is_lost_and_the_last_shape_is_the_saved_one() {
    let mut d = doc();
    let (sketch, circle) = linked_circle(&mut d);
    let peg = add(&mut d, boss(sketch, 25.0));
    read_as(&mut d, sketch, rim(8.0, 6.0));
    assert_eq!(saved(&d, sketch, circle), (8.0, 6.0), "the sketch holds what was read");
    let mut two = rim(9.0, 7.0);
    two.curves.push(two.curves[0].clone());
    read_as(&mut d, sketch, two);
    let back = Document::from_bytes(&d.to_bytes().unwrap(), Arc::new(CatallaxKernel::new())).unwrap();
    for d in [&d, &back] {
        let why = d.built_sketch(sketch).unwrap().linked.as_ref().unwrap().links[0].missing.clone();
        assert_eq!(why.as_deref(), Some("it now gives 2 curves, not 1"));
        assert_eq!((drawn(d, sketch), d.status(peg)), ((8.0, 6.0), Some(&FeatureStatus::Ok)));
    }
}

#[test]
fn delink_keeps_the_last_shape_of_a_sketch_that_is_not_built() {
    for hide in [(|id| Command::SetSuppressed { id, suppressed: true }) as fn(FeatureId) -> Command, |id| {
        Command::RollTo { before: Some(id) }
    }] {
        let mut d = doc();
        let (sketch, circle) = linked_circle(&mut d);
        read_as(&mut d, sketch, rim(8.0, 6.0));
        d.execute(hide(sketch)).unwrap();
        assert!(d.built_sketch(sketch).is_none());
        delink(&mut d, sketch);
        assert_eq!(saved(&d, sketch, circle), (8.0, 6.0));
    }
}

/// The source outgrew a dimension on the linked curve. Delink leaves the curve as it is shown,
/// now and after the next solve, and the dimension measures it.
#[test]
fn delink_leaves_a_curve_a_dimension_disagrees_with_where_it_is() {
    let mut d = doc();
    let (sketch, circle) = linked_circle(&mut d);
    let mut kind = d.feature(sketch).unwrap().kind.clone();
    let FeatureKind::Sketch(s) = &mut kind else { panic!() };
    let radius = ConstraintKind::Radius { entity: circle, value: 5.0, diameter: false, label: Default::default() };
    s.sketch.constrain(radius);
    d.execute(Command::EditFeature { id: sketch, kind }).unwrap();
    read_as(&mut d, sketch, rim(3.0, 6.0));
    let shown = drawn(&d, sketch);
    assert!(shown.1 > 5.9, "{shown:?}");
    delink(&mut d, sketch);
    assert_eq!(saved(&d, sketch, circle), shown);
    let FeatureKind::Sketch(s) = &d.feature(sketch).unwrap().kind else { panic!() };
    let mut again = s.sketch.clone();
    solve(&mut again, None, true);
    let EntityKind::Circle { radius, .. } = again.entity(circle).unwrap().kind else { panic!() };
    assert!((radius - shown.1).abs() < 1e-6, "the next solve moved it to {radius}");
    assert!(s.sketch.constraints.iter().all(|c| c.is_reference()), "{:?}", s.sketch.constraints);
}

/// An imported block, a sketch that follows one of its edges and one that follows another
/// part, on a plane of that part, in a configuration added before the part was ever saved.
/// What the reader made of the file is kept beside the features. What was last read from the
/// other part stays in the sketch: this part holds nothing to read it from again, and it
/// decides the shape, so the revision, undo and both copies of a configured sketch hold it.
#[test]
fn an_import_a_configuration_and_an_in_context_link_save_reopen_and_undo_together() {
    let open = |bytes: &[u8]| Document::from_bytes(bytes, Arc::new(CatallaxKernel::new())).unwrap();
    let mut d = doc();
    let source = include_bytes!("../../../ci/fixtures/import/block-closed.step").to_vec();
    let import = add(&mut d, FeatureKind::ImportStep(ImportStepFeature::new("block.step", source)));
    let top = SketchPlane::Datum { datum: DatumPlane::Top, offset: 0.0 };
    let own = add(&mut d, FeatureKind::Sketch(SketchFeature { plane: top, sketch: Sketch::new() }));
    let edges = d.kernel().topology(d.body().unwrap()).unwrap().edges;
    let (follows, kinds) = edges
        .iter()
        .find_map(|e| {
            let follows = LinkSource::Edge(d.edge_ref(e.id).ok()?);
            let kinds = d.link_curves(own, &follows).ok()?;
            Some((follows, kinds))
        })
        .expect("an edge of the block shows on its Top plane");
    let mut s = Sketch::new();
    let entities = kinds.into_iter().map(|kind| s.add(kind, false)).collect();
    s.links.push(follows.link(entities));
    let kind = FeatureKind::Sketch(SketchFeature {
        plane: SketchPlane::Datum { datum: DatumPlane::Top, offset: 0.0 },
        sketch: s,
    });
    d.execute(Command::EditFeature { id: own, kind }).unwrap();
    let (other, _) = linked_circle(&mut d);
    let set = |d: &mut Document, plane: ContextFace, now: LinkContext| {
        let mut kind = d.feature(other).unwrap().kind.clone();
        let FeatureKind::Sketch(s) = &mut kind else { panic!() };
        s.plane = SketchPlane::Context { context: plane, offset: 0.0 };
        s.sketch.links[0].context = Some(Box::new(now));
        d.execute(Command::EditFeature { id: other, kind }).unwrap();
    };
    set(&mut d, base_top(-20.0), rim(3.0, 5.0));
    d.execute(Command::AddConfiguration { name: "Long".into() }).unwrap();
    d.execute(Command::ActivateConfiguration { name: "Long".into() }).unwrap();

    let whole = |d: &Document, at: (f64, f64), z: f64| {
        assert!([import, own, other].iter().all(|id| d.status(*id) == Some(&FeatureStatus::Ok)));
        assert_eq!((drawn(d, other), plane_z(d, other), d.configuration_names().len()), (at, z, 2));
        let links = &d.built_sketch(own).unwrap().linked.as_ref().unwrap().links;
        assert!(links[0].missing.is_none(), "the edge of the imported block is found: {links:?}");
    };
    // A saved part opens as it is, with the same revision, and saves the same again.
    let kept = |d: &Document| {
        let bytes = d.to_bytes().unwrap();
        let back = open(&bytes);
        assert_eq!((back.semantic_hash(), back.part_json()), (d.semantic_hash(), d.part_json()));
        assert_eq!(back.to_bytes().unwrap(), bytes);
        back
    };
    whole(&d, (3.0, 5.0), -20.0);
    assert_eq!(d.truth()["format"], READINGS_FORMAT);
    let first = d.semantic_hash();
    let mut d = kept(&d);
    whole(&d, (3.0, 5.0), -20.0);

    // The other part moved and its hole grew. That is a change to this part, in every
    // configuration, and one undo takes it back.
    set(&mut d, base_top(-15.0), rim(8.0, 6.0));
    whole(&d, (8.0, 6.0), -15.0);
    assert_ne!(d.semantic_hash(), first);
    whole(&kept(&d), (8.0, 6.0), -15.0);
    d.execute(Command::ActivateConfiguration { name: "Default".into() }).unwrap();
    whole(&d, (8.0, 6.0), -15.0);
    whole(&kept(&d), (8.0, 6.0), -15.0);
    d.undo().unwrap();
    d.undo().unwrap();
    whole(&d, (3.0, 5.0), -20.0);
    assert_eq!(d.semantic_hash(), first);
    whole(&kept(&d), (3.0, 5.0), -20.0);
    d.redo().unwrap();
    whole(&kept(&d), (8.0, 6.0), -15.0);

    // A part of format 16 kept what the reader made of the file in one copy of the feature.
    let mut earlier: serde_json::Value = serde_json::from_str(&d.part_json()).unwrap();
    earlier["format"] = IN_CONTEXT_FORMAT.into();
    let FeatureKind::ImportStep(file) = &d.feature(import).unwrap().kind else { panic!() };
    earlier["features"][0]["kind"]["record"] = serde_json::json!({
        "format": "catallax-import-repair/2", "source": {"name": "block.step", "sha256": file.sha256},
        "changes": [],
    });
    let earlier = Document::from_part_json(&earlier.to_string(), Arc::new(CatallaxKernel::new())).unwrap();
    assert_eq!(earlier.part_json(), d.part_json());
    whole(&kept(&earlier), (8.0, 6.0), -15.0);
}

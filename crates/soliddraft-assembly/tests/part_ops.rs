//! Replace, mirror and pattern on small assemblies of real parts, with every position and
//! count worked out by hand.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use glam::{DQuat, DVec3};
use soliddraft_assembly::{
    Alignment, AssemblyDocument, BomView, ComponentId, DiskFiles, EndpointSelector, FaceSelector, GeneratorChoice,
    KernelSource, MirrorChoice, MirrorPlane, OccurrenceIndex, OccurrencePath, OpenOptions, PatternRule, Placement,
};
use soliddraft_document::{CacheOnlyStore, DocRef, identify_file};
use soliddraft_kernel_api::{HoleDepth, HoleTip, Kernel};
use soliddraft_kernel_catallax::CatallaxKernel;
use soliddraft_model::sketch::{EntityKind, P2, Sketch, solve::solve};
use soliddraft_model::{
    Command, DatumPlane, Document, EndCondition, ExtrudeFeature, ExtrudeOp, FeatureKind, HoleFeature, PatternFeature,
    PatternSpec, ProfileSource, SketchFeature, SketchPlane,
};

fn kernel() -> Arc<dyn Kernel> {
    Arc::new(CatallaxKernel::new())
}

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("soliddraft-part-ops-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn options() -> OpenOptions {
    OpenOptions {
        display: Some(Arc::new(KernelSource::new(kernel()))),
        revisions: Some(Arc::new(CacheOnlyStore::new())),
        check_freshness: true,
        ..OpenOptions::default()
    }
}

fn add(doc: &mut Document, kind: FeatureKind) -> soliddraft_model::FeatureId {
    doc.execute(Command::AddFeature { kind, name: None, position: None, via_assistant: false })
        .unwrap()
        .created
        .unwrap()
}

/// `sketch` on the Top plane, extruded to height `h`, saved at `path`.
fn extruded(path: &Path, mut sketch: Sketch, h: f64) {
    solve(&mut sketch, None, true);
    let mut doc = Document::new("Part", kernel());
    let plane = SketchPlane::Datum { datum: DatumPlane::Top, offset: 0.0 };
    let s = add(&mut doc, FeatureKind::Sketch(SketchFeature { plane, sketch }));
    add(
        &mut doc,
        FeatureKind::Extrude(ExtrudeFeature {
            profile: ProfileSource::Sketch { feature: s },
            operation: ExtrudeOp::Boss,
            end: EndCondition::Blind { depth: h },
            reverse: false,
            options: Default::default(),
        }),
    );
    doc.save(path).unwrap();
}

fn block(path: &Path, w: f64, d: f64, h: f64) {
    let mut sketch = Sketch::new();
    sketch.rectangle(P2::new(0.0, 0.0), w, d).unwrap();
    extruded(path, sketch, h);
}

fn cylinder(path: &Path, diameter: f64, h: f64) {
    let mut sketch = Sketch::new();
    sketch.add(EntityKind::Circle { center: P2::ZERO, radius: diameter / 2.0 }, false);
    extruded(path, sketch, h);
}

/// An L: 30 along X by 10, and 20 along Y by 10, corner at the origin. No mirror image of
/// it in its own frame is the same shape.
fn ell(path: &Path, h: f64) {
    let at = [(0.0, 0.0), (30.0, 0.0), (30.0, 10.0), (10.0, 10.0), (10.0, 20.0), (0.0, 20.0)];
    let mut sketch = Sketch::new();
    for i in 0..at.len() {
        let (a, b) = (at[i], at[(i + 1) % at.len()]);
        sketch.add(EntityKind::Line { a: P2::new(a.0, a.1), b: P2::new(b.0, b.1) }, false);
    }
    extruded(path, sketch, h);
}

fn reference(from: &Path, to: &Path) -> DocRef {
    let i = identify_file(to).unwrap();
    let mut r = DocRef::new(i.id, i.kind, "", i.revision);
    r.set_path(from, to);
    r
}

fn assembly(root: &Path) -> AssemblyDocument {
    let mut doc = AssemblyDocument::new_with("Rig", options());
    doc.save(Some(root)).unwrap();
    doc
}

fn at(x: f64, y: f64, z: f64) -> Placement {
    Placement::translation(DVec3::new(x, y, z))
}

fn path(component: ComponentId) -> OccurrencePath {
    component.into()
}

fn face(component: ComponentId, generator: GeneratorChoice, normal: Option<[f64; 3]>) -> EndpointSelector {
    let feature = "Boss-Extrude1".into();
    EndpointSelector { path: path(component), face: FaceSelector::Generator { feature, generator, normal } }
}

/// Each part's name and quantity in the bill of materials.
fn bill(doc: &mut AssemblyDocument) -> Vec<(String, u32)> {
    let mut rows: Vec<_> = doc.bom(BomView::Parts).lines.into_iter().map(|l| (l.name, l.quantity)).collect();
    rows.sort();
    rows
}

fn volume(doc: &mut AssemblyDocument) -> f64 {
    let source = KernelSource::new(kernel());
    let report = doc.mass_report(&source, &|k, b| k.mass_properties(b).map_err(|e| e.to_string()));
    assert!(report.left_out.is_empty(), "{:?}", report.left_out);
    report.volume_mm3
}

/// The world boxes of every part occurrence under `path`, as min and max corners rounded
/// to a hundredth.
fn boxes(doc: &mut AssemblyDocument) -> BTreeMap<String, [[f64; 3]; 2]> {
    doc.finish_loading();
    let t = doc.table();
    let round = |v: DVec3| v.to_array().map(|v| (v * 100.0).round() / 100.0 + 0.0);
    t.subtree(OccurrenceIndex::ROOT)
        .into_iter()
        .skip(1)
        .filter(|r| {
            let f = t.flags(*r);
            !f.has(soliddraft_assembly::Flags::REMOVED) && !f.has(soliddraft_assembly::Flags::ASSEMBLY)
        })
        .map(|r| (t.path(r).to_string(), [round(t.bounds(r).min), round(t.bounds(r).max)]))
        .collect()
}

/// The world x range of the part at `path` over vertices with y above `y`: which side the
/// L's tall leg is on.
fn tall_leg(doc: &mut AssemblyDocument, path: &str, y: f64) -> (f64, f64) {
    doc.finish_loading();
    let row = doc.table().find(&path.parse().unwrap()).unwrap();
    let world = doc.table().world(row);
    let mesh = doc.store().get(doc.table().definition(row)).mesh.clone().unwrap();
    let xs = mesh.positions.iter().map(|p| world.apply(glam::Vec3::from_array(*p).as_dvec3())).filter(|p| p.y > y);
    xs.fold((f64::MAX, f64::MIN), |(lo, hi), p| (lo.min(p.x.round()), hi.max(p.x.round())))
}

/// A 40 x 30 x 10 base with two 20 x 10 x 6 blocks on it, one held by a mate to the
/// base's top and one to its +X side. Both blocks are replaced by a round part: the top
/// mate still finds its face, the side mate does not and stays listed.
#[test]
fn replace_keeps_the_mates_that_find_their_face_and_lists_the_rest() {
    let dir = folder("replace");
    let (base, tile, puck) = (dir.join("base.dwprt"), dir.join("tile.dwprt"), dir.join("puck.dwprt"));
    block(&base, 40.0, 30.0, 10.0);
    block(&tile, 20.0, 10.0, 6.0);
    cylinder(&puck, 8.0, 4.0);
    let root = dir.join("rig.dwasm");
    let mut doc = assembly(&root);
    let a = doc.insert(reference(&root, &base), Placement::IDENTITY).unwrap();
    let b = doc.insert(reference(&root, &tile), at(10.0, 10.0, 30.0)).unwrap();
    let c = doc.insert(reference(&root, &tile), at(-20.0, 0.0, 30.0)).unwrap();
    doc.mate_coincident(
        "seat",
        &face(a, GeneratorChoice::EndCap, None),
        &face(b, GeneratorChoice::StartCap, None),
        Alignment::Opposed,
        false,
    )
    .unwrap();
    // The block's +X side sits 5 beyond the base's: 20 + 5 - 10 puts it at x = 15.
    doc.mate_distance(
        "flush",
        &face(a, GeneratorChoice::Side, Some([1.0, 0.0, 0.0])),
        &face(b, GeneratorChoice::Side, Some([1.0, 0.0, 0.0])),
        "5 mm",
        Alignment::Aligned,
        false,
    )
    .unwrap();
    assert_eq!(boxes(&mut doc)[&b.to_string()], [[5.0, 5.0, 10.0], [25.0, 15.0, 16.0]]);

    let done = doc.replace(b, reference(&root, &puck), true).unwrap();
    assert_eq!(done.components, [b, c], "every copy of the tile");
    assert_eq!(done.unresolved, ["flush"]);
    assert_eq!(doc.assembly().mates.len(), 2, "no mate is dropped");
    // The puck sits on the base's top where the tile did; its x stays, no longer held.
    let now = boxes(&mut doc);
    assert_eq!(now[&b.to_string()], [[11.0, 6.0, 10.0], [19.0, 14.0, 14.0]]);
    assert_eq!(now[&c.to_string()], [[-24.0, -4.0, 30.0], [-16.0, 4.0, 34.0]]);
    assert_eq!(bill(&mut doc), [("base".into(), 1), ("puck".into(), 2)]);
    // The mate that was kept still solves: a move off the top is taken back.
    doc.move_to(&[(path(b), at(18.0, 10.0, 40.0))]).unwrap();
    assert_eq!(boxes(&mut doc)[&b.to_string()][0], [14.0, 6.0, 10.0]);
    assert!(doc.undo());

    doc.save(None).unwrap();
    let mut back = AssemblyDocument::open(&root, options()).unwrap();
    back.finish_loading();
    assert_eq!(back.assembly().format, "soliddraft-assembly/5");
    assert_eq!(back.assembly().unresolved_mates.len(), 1);
    assert_eq!(boxes(&mut back), boxes(&mut doc));

    assert!(doc.undo(), "one step undoes the replace");
    assert_eq!(bill(&mut doc), [("base".into(), 1), ("tile".into(), 2)]);
    assert!(doc.assembly().unresolved_mates.is_empty());
    assert_eq!(boxes(&mut doc)[&b.to_string()], [[5.0, 5.0, 10.0], [25.0, 15.0, 16.0]]);
    assert!(doc.redo());

    // This one only: the other copy goes back to the tile.
    let done = doc.replace(c, reference(&root, &tile), false).unwrap();
    assert_eq!((done.components, done.unresolved), (vec![c], vec!["flush".to_owned()]));
    assert_eq!(bill(&mut doc), [("base".into(), 1), ("puck".into(), 1), ("tile".into(), 1)]);
    // Back to the tile, the mate finds its face again.
    assert!(doc.replace(b, reference(&root, &tile), false).unwrap().unresolved.is_empty());
    assert_eq!(boxes(&mut doc)[&b.to_string()], [[5.0, 5.0, 10.0], [25.0, 15.0, 16.0]]);
    // A mate that needs fixing can simply be deleted, and the file still saves.
    doc.replace(b, reference(&root, &puck), false).unwrap();
    doc.delete_mate("flush").unwrap();
    assert!(doc.assembly().unresolved_mates.is_empty());
    doc.save(None).unwrap();
}

/// A sub-assembly of two 10 mm cubes 20 apart, placed at x = 100: rigid and flexible, it
/// is patterned, mirrored both ways and replaced.
#[test]
fn the_operations_work_on_rigid_and_flexible_subassemblies() {
    let dir = folder("subassembly");
    let (cube, post, ground) = (dir.join("cube.dwprt"), dir.join("post.dwprt"), dir.join("ground.dwprt"));
    block(&cube, 10.0, 10.0, 10.0);
    block(&post, 10.0, 10.0, 30.0);
    block(&ground, 10.0, 10.0, 10.0);
    let (pair_file, one_file) = (dir.join("pair.dwasm"), dir.join("one.dwasm"));
    let mut pair = assembly(&pair_file);
    let first = pair.insert(reference(&pair_file, &cube), Placement::IDENTITY).unwrap();
    let second = pair.insert(reference(&pair_file, &cube), at(20.0, 0.0, 0.0)).unwrap();
    pair.finish_loading();
    pair.save(None).unwrap();
    let mut one = assembly(&one_file);
    one.insert(reference(&one_file, &post), Placement::IDENTITY).unwrap();
    one.finish_loading();
    one.save(None).unwrap();

    let root = dir.join("rig.dwasm");
    let mut doc = assembly(&root);
    let g = doc.insert(reference(&root, &ground), at(-50.0, 100.0, 0.0)).unwrap();
    let s = doc.insert(reference(&root, &pair_file), at(100.0, 0.0, 0.0)).unwrap();
    doc.finish_loading();
    let inner = |c: ComponentId| format!("{s}/{c}");
    let (a, b) = (inner(first), inner(second));
    let line = PatternRule::Linear { direction: [0.0, 1.0, 0.0], spacing: 40.0, count: 2, second: None };
    let id = doc.put_pattern(None, vec![s], line, Vec::new()).unwrap();
    let copy = |c: ComponentId| format!("{s}:{id}.1/{c}");
    let rigid = boxes(&mut doc);
    assert_eq!(rigid[&copy(second)], [[115.0, 35.0, 0.0], [125.0, 45.0, 10.0]]);
    assert_eq!(bill(&mut doc), [("cube".into(), 4), ("ground".into(), 1)]);

    // Flexible, its second cube raised by 5: the pattern's copy stays as the file has it.
    doc.set_flexible(&path(s), true).unwrap();
    doc.move_to(&[(b.parse().unwrap(), at(20.0, 0.0, 5.0))]).unwrap();
    let posed = boxes(&mut doc);
    assert_eq!(posed[&b], [[115.0, -5.0, 5.0], [125.0, 5.0, 15.0]]);
    assert_eq!(posed[&copy(second)], rigid[&copy(second)]);

    // The same sub-assembly turned about the middle of its box, x = 10 in its own frame,
    // keeps the pose and stays flexible.
    let right = MirrorPlane::datum("right").unwrap();
    let none = BTreeMap::new();
    let same = doc.mirror(&right, &[(s, MirrorChoice::Same { flip: None })], &none, &mut DiskFiles).unwrap();
    let m = same.components[0];
    let now = boxes(&mut doc);
    assert_eq!(now[&format!("{m}/{first}")], [[-125.0, -5.0, 0.0], [-115.0, 5.0, 10.0]]);
    assert_eq!(now[&format!("{m}/{second}")], [[-105.0, -5.0, 5.0], [-95.0, 5.0, 15.0]]);
    assert!(!doc.assembly().component(m).unwrap().rigid);
    assert!(doc.undo());

    // Its opposite hand is the true mirror image of the shown pose.
    let made = doc.mirror(&right, &[(s, MirrorChoice::Opposite { file: None })], &none, &mut DiskFiles).unwrap();
    let m = made.components[0];
    let now = boxes(&mut doc);
    assert_eq!(now[&format!("{m}/{first}")], [[-105.0, -5.0, 0.0], [-95.0, 5.0, 10.0]]);
    assert_eq!(now[&format!("{m}/{second}")], [[-125.0, -5.0, 5.0], [-115.0, 5.0, 15.0]]);
    assert!(doc.undo());

    // Replaced by a sub-assembly with one post under the first cube's id: a mate on that
    // cube finds the post's face, one on the second finds nothing.
    doc.set_flexible(&path(s), false).unwrap();
    let part = |p: &str, generator| {
        let feature = "Boss-Extrude1".into();
        let face = FaceSelector::Generator { feature, generator, normal: None };
        EndpointSelector { path: p.parse().unwrap(), face }
    };
    let top = part(&g.to_string(), GeneratorChoice::EndCap);
    for (name, inside) in [("low", &a), ("high", &b)] {
        let bottom = part(inside, GeneratorChoice::StartCap);
        doc.mate_coincident(name, &top, &bottom, Alignment::Opposed, false).unwrap();
    }
    assert_eq!(boxes(&mut doc)[&a][0][2], 10.0, "the sub-assembly sits on the ground cube");
    let done = doc.replace(s, reference(&root, &one_file), false).unwrap();
    assert_eq!(done.unresolved, ["high"]);
    let now = boxes(&mut doc);
    assert_eq!(now[&a], [[95.0, -5.0, 10.0], [105.0, 5.0, 40.0]]);
    assert_eq!(now[&copy(first)], [[95.0, 35.0, 10.0], [105.0, 45.0, 40.0]]);
    assert_eq!(bill(&mut doc), [("ground".into(), 1), ("post".into(), 2)]);
    assert!(doc.undo());
    assert_eq!(bill(&mut doc), [("cube".into(), 4), ("ground".into(), 1)]);
}

/// An L at x = 50 mirrored across the Right plane, as itself and as its opposite hand; a
/// pair of them as a sub-assembly; then the source grows and the opposite hands follow.
#[test]
fn mirror_places_the_same_part_or_makes_an_opposite_hand_that_follows() {
    let dir = folder("mirror");
    let part = dir.join("ell.dwprt");
    ell(&part, 5.0);
    let root = dir.join("rig.dwasm");
    let mut doc = assembly(&root);
    let a = doc.insert(reference(&root, &part), at(50.0, 0.0, 0.0)).unwrap();
    assert_eq!(tall_leg(&mut doc, &a.to_string(), 11.0), (50.0, 60.0));
    let right = MirrorPlane::datum("right").unwrap();
    let none = BTreeMap::new();

    let same = doc.mirror(&right, &[(a, MirrorChoice::Same { flip: None })], &none, &mut DiskFiles).unwrap();
    let s = same.components[0].to_string();
    assert!(same.files.is_empty());
    assert_eq!(boxes(&mut doc)[&s], [[-80.0, 0.0, 0.0], [-50.0, 20.0, 5.0]]);
    // The same part turned is not the mirror image: its tall leg is on the far side.
    assert_eq!(tall_leg(&mut doc, &s, 11.0), (-80.0, -70.0));
    assert!(doc.undo());
    assert_eq!(boxes(&mut doc).len(), 1);

    let made = doc.mirror(&right, &[(a, MirrorChoice::Opposite { file: None })], &none, &mut DiskFiles).unwrap();
    let o = made.components[0].to_string();
    let opposite = dir.join("ell (mirrored).dwprt");
    assert_eq!(made.files, std::slice::from_ref(&opposite));
    assert_eq!(boxes(&mut doc)[&o], [[-80.0, 0.0, 0.0], [-50.0, 20.0, 5.0]]);
    assert_eq!(tall_leg(&mut doc, &o, 11.0), (-60.0, -50.0), "a true mirror image");
    assert_eq!(bill(&mut doc), [("ell".into(), 1), ("ell (mirrored)".into(), 1)]);
    // Two Ls of 400 mm2 by 5.
    assert!((volume(&mut doc) - 4000.0).abs() < 1e-6);

    // A sub-assembly of two Ls, mirrored as its opposite hand, inside one new file.
    let sub = dir.join("pair.dwasm");
    let mut pair = assembly(&sub);
    pair.insert(reference(&sub, &part), Placement::IDENTITY).unwrap();
    pair.insert(reference(&sub, &part), at(0.0, 30.0, 0.0)).unwrap();
    pair.finish_loading();
    pair.save(None).unwrap();
    let p = doc.insert(reference(&root, &sub), at(50.0, 100.0, 0.0)).unwrap();
    let made = doc.mirror(&right, &[(p, MirrorChoice::Opposite { file: None })], &none, &mut DiskFiles).unwrap();
    let m = made.components[0];
    assert_eq!(made.files, [dir.join("pair (mirrored).dwasm")], "the L's opposite hand is there already");
    let now = boxes(&mut doc);
    let inner: Vec<_> = now.iter().filter(|(k, _)| k.starts_with(&format!("{m}/"))).map(|(_, b)| *b).collect();
    assert_eq!(inner, [[[-80.0, 100.0, 0.0], [-50.0, 120.0, 5.0]], [[-80.0, 130.0, 0.0], [-50.0, 150.0, 5.0]],]);
    assert_eq!(bill(&mut doc), [("ell".into(), 3), ("ell (mirrored)".into(), 3)]);
    doc.save(None).unwrap();

    // The source grows to 8: its opposite hand is made again, under the same identity.
    let id = identify_file(&opposite).unwrap().id;
    let mut source = Document::open(&part, kernel()).unwrap();
    let extrude = source.features()[1].id;
    let FeatureKind::Extrude(mut kind) = source.feature(extrude).unwrap().kind.clone() else { panic!() };
    kind.end = EndCondition::Blind { depth: 8.0 };
    source.execute(Command::EditFeature { id: extrude, kind: FeatureKind::Extrude(kind) }).unwrap();
    source.save(&part).unwrap();
    let report = doc.rebuild();
    assert_eq!((report.refusal, report.notes), (None, Vec::<String>::new()));
    assert_eq!(identify_file(&opposite).unwrap().id, id);
    let now = boxes(&mut doc);
    assert_eq!(now[&o], [[-80.0, 0.0, 0.0], [-50.0, 20.0, 8.0]]);
    assert_eq!(tall_leg(&mut doc, &o, 11.0), (-60.0, -50.0));
}

/// The pin's copies in the plane of the plate, as (x, y) of each pin's axis.
fn pins(doc: &mut AssemblyDocument, pin: ComponentId) -> Vec<(f64, f64)> {
    let prefix = pin.to_string();
    let mut out: Vec<_> = boxes(doc)
        .into_iter()
        .filter(|(k, _)| *k == prefix || k.starts_with(&format!("{prefix}:")))
        .map(|(_, [lo, hi])| ((lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0))
        .collect();
    out.sort_by(|a, b| a.partial_cmp(b).unwrap());
    out
}

/// A plate with three holes at (10, 10), (40, 10) and (10, 30), and a linear pattern of
/// pins: the component pattern follows the holes, skips members and is edited.
#[test]
fn patterns_repeat_along_a_line_round_an_axis_and_after_a_parts_holes() {
    let dir = folder("pattern");
    let (plate, pin) = (dir.join("plate.dwprt"), dir.join("pin.dwprt"));
    cylinder(&pin, 4.0, 12.0);
    let mut sketch = Sketch::new();
    sketch.rectangle(P2::new(30.0, 25.0), 60.0, 50.0).unwrap();
    extruded(&plate, sketch, 5.0);
    let mut part = Document::open(&plate, kernel()).unwrap();
    let body = part.body().unwrap();
    let topology = part.kernel().topology(body).unwrap();
    let top = topology.faces.iter().find(|f| f.normal.is_some_and(|n| n.z > 0.9)).unwrap().id;
    let face = part.face_ref(top).unwrap();
    let points = vec![P2::new(10.0, 10.0), P2::new(40.0, 10.0), P2::new(10.0, 30.0)];
    let hole = HoleFeature {
        face,
        points,
        diameter: 4.0,
        depth: HoleDepth::Through,
        tip: HoleTip::Flat,
        head: None,
        thread: None,
        sketch: None,
        wizard: None,
        stages: Vec::new(),
    };
    let holes = add(&mut part, FeatureKind::Hole(hole));
    part.save(&plate).unwrap();

    let root = dir.join("rig.dwasm");
    let mut doc = assembly(&root);
    let p = doc.insert(reference(&root, &plate), at(100.0, 0.0, 0.0)).unwrap();
    // The seed stands in the hole at (110, 30).
    let s = doc.insert(reference(&root, &pin), at(110.0, 30.0, 0.0)).unwrap();
    let found = doc.follow_sources(p).unwrap();
    assert_eq!(found.iter().map(|f| (f.name.as_str(), f.places)).collect::<Vec<_>>(), [("Hole1", 3)]);
    let rule = doc.follow_rule(p, "Hole1", &[s], None).unwrap();
    let id = doc.put_pattern(None, vec![s], rule, Vec::new()).unwrap();
    assert_eq!(pins(&mut doc, s), [(110.0, 10.0), (110.0, 30.0), (140.0, 10.0)]);
    assert_eq!(bill(&mut doc), [("pin".into(), 3), ("plate".into(), 1)]);
    // Turned a quarter about Z the plate's holes lie at (-y, x): the copies go with it,
    // as far from the seed as their holes are from its hole.
    let turn = Placement::new(DQuat::from_rotation_z(std::f64::consts::FRAC_PI_2), DVec3::new(100.0, 0.0, 0.0));
    doc.move_to(&[(path(p), turn)]).unwrap();
    assert_eq!(pins(&mut doc, s), [(110.0, 30.0), (130.0, 30.0), (130.0, 60.0)]);
    assert!(doc.undo());

    // A fourth hole in the plate: Update adds a fourth pin.
    let mut part = Document::open(&plate, kernel()).unwrap();
    let FeatureKind::Hole(mut hole) = part.feature(holes).unwrap().kind.clone() else { panic!() };
    hole.points.push(P2::new(40.0, 30.0));
    part.execute(Command::EditFeature { id: holes, kind: FeatureKind::Hole(hole) }).unwrap();
    part.save(&plate).unwrap();
    let report = doc.rebuild();
    assert_eq!((report.refusal, report.notes), (None, Vec::<String>::new()));
    assert_eq!(pins(&mut doc, s), [(110.0, 10.0), (110.0, 30.0), (140.0, 10.0), (140.0, 30.0)]);
    assert!(doc.undo());
    assert_eq!(pins(&mut doc, s).len(), 3);
    assert!(doc.redo());

    // Edit the same pattern into a line of five, 15 apart, without its third and fourth.
    let line = |count, spacing| PatternRule::Linear { direction: [1.0, 0.0, 0.0], spacing, count, second: None };
    doc.put_pattern(Some(id), vec![s], line(5, 15.0), vec![2, 3]).unwrap();
    assert_eq!(pins(&mut doc, s), [(110.0, 30.0), (125.0, 30.0), (170.0, 30.0)]);
    assert_eq!(bill(&mut doc), [("pin".into(), 3), ("plate".into(), 1)]);
    let pin_volume = std::f64::consts::PI * 4.0 * 12.0;
    let plate_volume = 60.0 * 50.0 * 5.0 - 4.0 * std::f64::consts::PI * 4.0 * 5.0;
    assert!((volume(&mut doc) - (3.0 * pin_volume + plate_volume)).abs() < 0.01);
    doc.put_pattern(Some(id), vec![s], line(3, 20.0), Vec::new()).unwrap();
    assert_eq!(pins(&mut doc, s), [(110.0, 30.0), (130.0, 30.0), (150.0, 30.0)]);
    assert!(doc.undo(), "one step per edit");
    assert_eq!(pins(&mut doc, s), [(110.0, 30.0), (125.0, 30.0), (170.0, 30.0)]);

    // Round the Z axis at the origin, four at 90 degrees.
    let circle = PatternRule::Circular { origin: [0.0; 3], axis: [0.0, 0.0, 1.0], angle: 90.0, count: 4 };
    doc.put_pattern(Some(id), vec![s], circle, Vec::new()).unwrap();
    assert_eq!(pins(&mut doc, s), [(-110.0, -30.0), (-30.0, 110.0), (30.0, -110.0), (110.0, 30.0)]);
    doc.save(None).unwrap();
    let mut back = AssemblyDocument::open(&root, options()).unwrap();
    assert_eq!(boxes(&mut back), boxes(&mut doc));
    doc.delete_pattern(id).unwrap();
    assert_eq!(pins(&mut doc, s), [(110.0, 30.0)]);
    assert!(doc.undo());
    assert_eq!(pins(&mut doc, s).len(), 4);

    // Sketch points are followed like holes: two circles 20 apart along the plate's Y.
    let mut part = Document::open(&plate, kernel()).unwrap();
    let mut marks = Sketch::new();
    for y in [10.0, 30.0] {
        marks.add(EntityKind::Circle { center: P2::new(50.0, y), radius: 1.0 }, false);
    }
    let marked = SketchPlane::Datum { datum: DatumPlane::Top, offset: 5.0 };
    add(&mut part, FeatureKind::Sketch(SketchFeature { plane: marked, sketch: marks }));
    part.save(&plate).unwrap();
    doc.delete_pattern(id).unwrap();
    assert_eq!(doc.rebuild().refusal, None);
    let rule = doc.follow_rule(p, "Sketch2", &[s], None).unwrap();
    doc.put_pattern(None, vec![s], rule, Vec::new()).unwrap();
    // The seed at y = 30 is the second mark's place; the copy goes 20 back.
    assert_eq!(pins(&mut doc, s), [(110.0, 10.0), (110.0, 30.0)]);

    // A pattern of the part's own holes is followed the same way.
    let mut part = Document::open(&plate, kernel()).unwrap();
    let layout =
        PatternSpec::Linear { direction: soliddraft_kernel_api::Vec3::Y, spacing: 8.0, count: 2, second: None };
    add(&mut part, FeatureKind::Pattern(PatternFeature { layout, source: Some(holes), skipped: Vec::new() }));
    let names: Vec<_> = part.repeats().into_iter().map(|r| (r.name, r.places.len())).collect();
    assert_eq!(names, [("Hole1".to_owned(), 4), ("Sketch2".to_owned(), 2), ("LPattern1".to_owned(), 2)]);
}

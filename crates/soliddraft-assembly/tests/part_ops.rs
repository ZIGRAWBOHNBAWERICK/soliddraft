//! Replace, mirror and pattern on small assemblies of real parts, with every position and
//! count worked out by hand.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use glam::{DQuat, DVec3};
use soliddraft_assembly::{
    Alignment, AssemblyDocument, BomView, CollisionShape, ComponentId, Direction, DiskFiles, EndpointSelector,
    FaceSelector, GeneratorChoice, Hand, KernelSource, MirrorAxis, MirrorChoice, MirrorPlane, OccurrenceIndex,
    OccurrencePath, OpenOptions, PatternRule, Placement, Publish, Step,
};
use soliddraft_document::resolve::OpenDocument;
use soliddraft_document::{CacheOnlyStore, DocRef, RevisionStore, identify_file};
use soliddraft_kernel_api::{HoleDepth, HoleHead, HoleTip, Kernel};
use soliddraft_kernel_catallax::CatallaxKernel;
use soliddraft_materials::Appearance;
use soliddraft_model::sketch::{EntityKind, P2, Sketch, solve::solve};
use soliddraft_model::{
    Command, DatumPlane, Document, EndCondition, ExtrudeFeature, ExtrudeOp, FeatureId, FeatureKind, HoleFeature,
    PatternFeature, PatternSpec, ProfileSource, SketchFeature, SketchPlane,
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

/// An L: 30 along X by 10, and 20 along Y by 10, corner at the origin. It is its own mirror
/// image halfway up, and in no other plane.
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
    report.volume_mm3.without_mark()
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
    doc.set_fixed(&[a], false).unwrap();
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
fn parts_that_read_alike_are_told_apart_outside_the_tree() {
    let dir = folder("listed");
    let cube = dir.join("cube.dwprt");
    block(&cube, 10.0, 10.0, 10.0);
    let pair_file = dir.join("pair.dwasm");
    let mut pair = assembly(&pair_file);
    let inside = pair.insert(reference(&pair_file, &cube), Placement::IDENTITY).unwrap();
    pair.finish_loading();
    pair.save(None).unwrap();

    let root = dir.join("rig.dwasm");
    let mut doc = assembly(&root);
    let one = doc.insert(reference(&root, &pair_file), Placement::IDENTITY).unwrap();
    let two = doc.insert(reference(&root, &pair_file), at(40.0, 0.0, 0.0)).unwrap();
    doc.finish_loading();
    let cubes: Vec<OccurrencePath> = [one, two].map(|s| format!("{s}/{inside}").parse().unwrap()).into();
    let rows = cubes.iter().map(|path| doc.table().find(path).unwrap()).collect::<Vec<_>>();
    assert_eq!(rows.iter().map(|row| doc.tree_label(*row)).collect::<Vec<_>>(), ["cube<1>", "cube<1>"]);
    assert_eq!(doc.listed_names(&cubes), ["pair<1> / cube<1>", "pair<2> / cube<1>"]);
    assert_eq!(doc.listed_label(rows[1]), "pair<2> / cube<1>");
    // The assembly's own components keep their names, and a path that names nothing is written out.
    let gone: OccurrencePath = format!("{one}/999").parse().unwrap();
    assert_eq!(doc.listed_names([&path(one), &gone]), ["pair<1>".to_owned(), gone.to_string()]);
}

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

    // Posed so, the pair is still its own mirror image from front to back. The same sub-assembly
    // turned that way is the mirror image, keeps the pose and stays flexible.
    let right = MirrorPlane::datum("right").unwrap();
    let none = BTreeMap::new();
    let same = doc.mirror(&right, &[(s, MirrorChoice::Same { flip: None })], &none, &mut DiskFiles).unwrap();
    let m = same.components[0];
    let now = boxes(&mut doc);
    assert!(same.exact);
    assert_eq!(now[&format!("{m}/{first}")], [[-105.0, -5.0, 0.0], [-95.0, 5.0, 10.0]]);
    assert_eq!(now[&format!("{m}/{second}")], [[-125.0, -5.0, 5.0], [-115.0, 5.0, 15.0]]);
    assert!(!doc.assembly().component(m).unwrap().rigid);
    assert!(doc.undo());

    // So is its opposite hand.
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

    let x = MirrorChoice::Same { flip: Some(MirrorAxis::X) };
    let same = doc.mirror(&right, &[(a, x)], &none, &mut DiskFiles).unwrap();
    let s = same.components[0].to_string();
    assert!(same.files.is_empty());
    assert_eq!(boxes(&mut doc)[&s], [[-80.0, 0.0, 0.0], [-50.0, 20.0, 5.0]]);
    // Flipped along X it is not the mirror image: its tall leg is on the far side.
    assert_eq!(tall_leg(&mut doc, &s, 11.0), (-80.0, -70.0));
    assert!(!same.exact);
    assert_eq!(same.notes, ["ell<1> turned with its X axis flipped is not its mirror image; with Z flipped it is"]);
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

/// `sketch` drawn on the plane `up` above the Top plane of the part at `path`, raised by `h`.
fn raise(path: &Path, up: f64, h: f64, mut sketch: Sketch) {
    solve(&mut sketch, None, true);
    let mut part = Document::open(path, kernel()).unwrap();
    let plane = SketchPlane::Datum { datum: DatumPlane::Top, offset: up };
    let s = add(&mut part, FeatureKind::Sketch(SketchFeature { plane, sketch }));
    let boss = ExtrudeFeature {
        profile: ProfileSource::Sketch { feature: s },
        operation: ExtrudeOp::Boss,
        end: EndCondition::Blind { depth: h },
        reverse: false,
        options: Default::default(),
    };
    add(&mut part, FeatureKind::Extrude(boss));
    part.save(path).unwrap();
}

fn rectangle(x: f64, y: f64, w: f64, d: f64) -> Sketch {
    let mut sketch = Sketch::new();
    sketch.rectangle(P2::new(x, y), w, d).unwrap();
    sketch
}

/// Holes 6 deep with a head 8 wide at 90 degrees, at `at` on the top of the part at `path`.
fn countersink(path: &Path, at: &[(f64, f64)]) {
    let mut part = Document::open(path, kernel()).unwrap();
    let id = drill(&mut part, at);
    let FeatureKind::Hole(mut hole) = part.feature(id).unwrap().kind.clone() else { panic!() };
    hole.depth = HoleDepth::Blind { depth: 6.0 };
    hole.head = Some(HoleHead::Countersink { diameter: 8.0, angle_deg: 90.0 });
    part.execute(Command::EditFeature { id, kind: FeatureKind::Hole(hole) }).unwrap();
    part.save(path).unwrap();
}

/// Left to the mirror, every copy is the mirror image: the same file flipped along an axis the
/// part is symmetric in, or an opposite hand when there is none. Each part names points of
/// one kind on it, worked out by hand. The copy has to have the same kind of point wherever
/// the reflection of one is.
#[test]
fn a_mirrored_copy_is_the_mirror_image() {
    const X: Option<MirrorAxis> = Some(MirrorAxis::X);
    const Y: Option<MirrorAxis> = Some(MirrorAxis::Y);
    const Z: Option<MirrorAxis> = Some(MirrorAxis::Z);
    let dir = folder("image");
    type Part<'a> = (&'a str, &'a dyn Fn(&Path), Option<MirrorAxis>, &'a [[f64; 3]]);
    let parts: &[Part] = &[
        // An L halfway up, whichever way it faces the plane.
        ("ell", &|p| ell(p, 5.0), Z, &[[10.0, 10.0, 0.0], [10.0, 10.0, 5.0]]),
        // The same with a pad on one leg has no symmetry left.
        (
            "padded",
            &|p| {
                ell(p, 5.0);
                raise(p, 5.0, 2.0, rectangle(25.0, 5.0, 4.0, 4.0));
            },
            None,
            &[],
        ),
        ("block", &|p| block(p, 30.0, 20.0, 10.0), X, &[[15.0, 10.0, 0.0], [-15.0, 10.0, 0.0]]),
        // Two sunk holes on the middle line, one 0.01 further out than the other.
        (
            "sunk",
            &|p| {
                block(p, 40.0, 30.0, 10.0);
                countersink(p, &[(-10.0, 0.0), (10.01, 0.0)]);
            },
            Y,
            &[[10.01, 0.0, 10.0]],
        ),
        (
            "evenly-sunk",
            &|p| {
                block(p, 40.0, 30.0, 10.0);
                countersink(p, &[(-10.0, 3.0), (10.0, 3.0)]);
            },
            X,
            &[[-10.0, 3.0, 10.0], [10.0, 3.0, 10.0]],
        ),
        // Four arms round a square, each to the left of its middle, and a square on top. Its
        // middle, weight and inertia are those of a symmetric part.
        (
            "pinwheel",
            &|p| {
                let at = [
                    (2.0, 5.0),
                    (2.0, 20.0),
                    (-5.0, 20.0),
                    (-5.0, 5.0),
                    (-5.0, 2.0),
                    (-20.0, 2.0),
                    (-20.0, -5.0),
                    (-5.0, -5.0),
                    (-2.0, -5.0),
                    (-2.0, -20.0),
                    (5.0, -20.0),
                    (5.0, -5.0),
                    (5.0, -2.0),
                    (20.0, -2.0),
                    (20.0, 5.0),
                    (5.0, 5.0),
                ];
                let mut sketch = Sketch::new();
                for i in 0..at.len() {
                    let (a, b) = (at[i], at[(i + 1) % at.len()]);
                    sketch.add(EntityKind::Line { a: P2::new(a.0, a.1), b: P2::new(b.0, b.1) }, false);
                }
                extruded(p, sketch, 5.0);
                raise(p, 5.0, 3.0, rectangle(0.0, 0.0, 6.0, 6.0));
            },
            None,
            &[],
        ),
        (
            "pin",
            &|p| {
                cylinder(p, 12.0, 4.0);
                let mut shank = Sketch::new();
                shank.add(EntityKind::Circle { center: P2::ZERO, radius: 3.0 }, false);
                raise(p, 4.0, 20.0, shank);
            },
            X,
            &[[0.0, 0.0, 24.0]],
        ),
    ];
    let turned =
        Placement::new(DQuat::from_rotation_z(0.3) * DQuat::from_rotation_x(0.2), DVec3::new(70.0, 11.0, -6.0));
    let right = MirrorPlane::datum("right").unwrap();
    for (name, build, flip, points) in parts {
        let part = dir.join(format!("{name}.dwprt"));
        build(&part);
        for (how, placed) in [("straight", at(50.0, 0.0, 0.0)), ("turned", turned)] {
            let what = format!("{name}, {how}");
            let root = dir.join(format!("{name}-{how}.dwasm"));
            let mut doc = assembly(&root);
            let a = doc.insert(reference(&root, &part), placed).unwrap();
            doc.finish_loading();
            let hand = doc.component_hand(a).unwrap();
            assert_eq!(hand == Hand::Handed, flip.is_none(), "{what}: {hand:?}");
            let made = doc.mirror(&right, &[(a, MirrorChoice::Automatic)], &BTreeMap::new(), &mut DiskFiles).unwrap();
            assert!(made.exact && made.notes.is_empty(), "{what}: {:?}", made.notes);
            doc.finish_loading();
            let copy = doc.table().world(doc.table().find(&path(made.components[0])).unwrap());
            let original = doc.assembly().component(a).unwrap().placement;
            let image = |p: DVec3| right.reflect(original.apply(p));
            match flip {
                Some(flip) => {
                    assert_eq!(bill(&mut doc), [((*name).to_owned(), 2)], "{what}: the same file");
                    // Turned, another symmetric axis may face the plane; the image is what counts.
                    if how == "straight" {
                        assert_eq!(hand.flip(*flip), Some(*flip), "{what}: {hand:?}");
                    }
                    for p in *points {
                        let wanted = image(DVec3::from_array(*p));
                        let there = |q: &[f64; 3]| copy.apply(DVec3::from_array(*q)).distance(wanted) < 1e-6;
                        assert!(points.iter().any(there), "{what}: nothing is at the image of {p:?}");
                    }
                }
                None => {
                    // The opposite hand is made by reflecting the file, so its corners are those
                    // of the original, reflected.
                    let two = [((*name).to_owned(), 1), (format!("{name} (mirrored)"), 1)];
                    assert_eq!(bill(&mut doc), two, "{what}: an opposite hand");
                    let world = |doc: &mut AssemblyDocument, c: ComponentId| {
                        let row = doc.table().find(&path(c)).unwrap();
                        let (mesh, at) =
                            (doc.store().get(doc.table().definition(row)).mesh.clone(), doc.table().world(row));
                        let all = mesh.unwrap().positions.clone();
                        all.into_iter().map(|p| at.apply(glam::Vec3::from_array(p).as_dvec3())).collect::<Vec<_>>()
                    };
                    let (from, to) = (world(&mut doc, a), world(&mut doc, made.components[0]));
                    for p in &from {
                        let near = to.iter().any(|q| q.distance(right.reflect(*p)) < 1e-4);
                        assert!(near, "{what}: no corner at the image of {p}");
                    }
                }
            }
            // Kept the same part, a handed one is not passed off as its mirror image.
            assert!(doc.undo());
            let same = [(a, MirrorChoice::Same { flip: None })];
            let made = doc.mirror(&right, &same, &BTreeMap::new(), &mut DiskFiles).unwrap();
            assert_eq!(made.exact, flip.is_some(), "{what}");
            let warned = made.notes.iter().any(|n| n.contains("has a left and a right hand"));
            assert_eq!(warned, flip.is_none(), "{what}: {:?}", made.notes);
        }
    }

    // An L and its opposite hand side by side are symmetric together, though neither is alone.
    let part = dir.join("padded.dwprt");
    let sub = dir.join("matched.dwasm");
    let mut pair = assembly(&sub);
    let one = pair.insert(reference(&sub, &part), at(5.0, 0.0, 0.0)).unwrap();
    pair.finish_loading();
    pair.mirror(&right, &[(one, OPPOSITE)], &BTreeMap::new(), &mut DiskFiles).unwrap();
    pair.save(None).unwrap();
    let root = dir.join("matched-rig.dwasm");
    let mut doc = assembly(&root);
    let s = doc.insert(reference(&root, &sub), at(100.0, 0.0, 0.0)).unwrap();
    doc.finish_loading();
    let Hand::Either([Some(middle), None, None]) = doc.component_hand(s).unwrap() else {
        panic!("{:?}", doc.component_hand(s))
    };
    assert!(middle.abs() < 1e-9, "{middle}");
    let made = mirror_across(&mut doc, "right", s, MirrorChoice::Automatic);
    assert!(made.exact && made.files.is_empty(), "{made:?}");
    // One of them alone, kept the same part inside an opposite hand, is told of.
    let inner = BTreeMap::from([(format!("{s}/{one}").parse().unwrap(), MirrorChoice::Same { flip: None })]);
    let made = doc.mirror(&right, &[(s, OPPOSITE)], &inner, &mut DiskFiles).unwrap();
    assert!(!made.exact);
    assert!(made.notes[0].contains("padded<1> has a left and a right hand"), "{:?}", made.notes);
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

/// A 60 x 50 x 5 plate, corner at the origin, with 4 mm through holes at `at`. The hole
/// feature's id.
fn plate_with_holes(path: &Path, at: &[(f64, f64)]) -> FeatureId {
    let mut sketch = Sketch::new();
    sketch.rectangle(P2::new(30.0, 25.0), 60.0, 50.0).unwrap();
    extruded(path, sketch, 5.0);
    let mut part = Document::open(path, kernel()).unwrap();
    let id = drill(&mut part, at);
    part.save(path).unwrap();
    id
}

fn drill(part: &mut Document, at: &[(f64, f64)]) -> FeatureId {
    let topology = part.kernel().topology(part.body().unwrap()).unwrap();
    let top = topology.faces.iter().find(|f| f.normal.is_some_and(|n| n.z > 0.9)).unwrap().id;
    let hole = HoleFeature {
        face: part.face_ref(top).unwrap(),
        points: at.iter().map(|(x, y)| P2::new(*x, *y)).collect(),
        diameter: 4.0,
        depth: HoleDepth::Through,
        tip: HoleTip::Flat,
        head: None,
        thread: None,
        sketch: None,
        wizard: None,
        stages: Vec::new(),
    };
    add(part, FeatureKind::Hole(hole))
}

/// Puts the holes of `feature` of the part at `path` at `at`.
fn move_holes(path: &Path, feature: FeatureId, at: &[(f64, f64)]) {
    let mut part = Document::open(path, kernel()).unwrap();
    let FeatureKind::Hole(mut hole) = part.feature(feature).unwrap().kind.clone() else { panic!() };
    hole.points = at.iter().map(|(x, y)| P2::new(*x, *y)).collect();
    part.execute(Command::EditFeature { id: feature, kind: FeatureKind::Hole(hole) }).unwrap();
    part.save(path).unwrap();
}

/// Makes the extrusion of the part at `path` `h` high.
fn grow(path: &Path, h: f64) {
    let mut part = Document::open(path, kernel()).unwrap();
    let extrude = part.features()[1].id;
    let FeatureKind::Extrude(mut kind) = part.feature(extrude).unwrap().kind.clone() else { panic!() };
    kind.end = EndCondition::Blind { depth: h };
    part.execute(Command::EditFeature { id: extrude, kind: FeatureKind::Extrude(kind) }).unwrap();
    part.save(path).unwrap();
}

/// The corners of the part at `path`, in the world and in order.
fn corners(doc: &mut AssemblyDocument, path: &str) -> Vec<[i64; 3]> {
    doc.finish_loading();
    let row = doc.table().find(&path.parse().unwrap()).unwrap();
    let world = doc.table().world(row);
    let mesh = doc.store().get(doc.table().definition(row)).mesh.clone().unwrap();
    let at = mesh.positions.iter().map(|p| world.apply(glam::Vec3::from_array(*p).as_dvec3()));
    let mut out: Vec<_> = at.map(|p| p.to_array().map(|v| (v * 100.0).round() as i64)).collect();
    out.sort();
    out.dedup();
    out
}

fn painted(name: &str, rgb: &str) -> Option<Appearance> {
    Some(Appearance::new(name, name, rgb.parse().unwrap()))
}

/// The colour the assembly gives the occurrence at `path`, as it shows.
fn shown_colour(doc: &AssemblyDocument, path: &str) -> Option<String> {
    let row = doc.table().find(&path.parse().unwrap()).unwrap();
    doc.table().colour(row).map(|a| a.name.clone())
}

fn mirror_across(
    doc: &mut AssemblyDocument,
    plane: &str,
    component: ComponentId,
    choice: MirrorChoice,
) -> soliddraft_assembly::Mirrored {
    let plane = MirrorPlane::datum(plane).unwrap();
    doc.mirror(&plane, &[(component, choice)], &BTreeMap::new(), &mut DiskFiles).unwrap()
}

const OPPOSITE: MirrorChoice = MirrorChoice::Opposite { file: None };

/// Review 1 and 8: a peg stands on a base, held by its foot and its axis, with a copy
/// beside it. A square block has no axis, so that mate is listed and stops nothing, and
/// the copy goes up with the seed when the base gets thicker.
#[test]
fn a_mate_that_lost_its_axis_blocks_nothing_and_copies_follow_a_solve() {
    let dir = folder("lost-axis");
    let (base, peg, tile) = (dir.join("base.dwprt"), dir.join("peg.dwprt"), dir.join("tile.dwprt"));
    cylinder(&base, 40.0, 10.0);
    cylinder(&peg, 8.0, 12.0);
    block(&tile, 8.0, 8.0, 12.0);
    let root = dir.join("rig.dwasm");
    let mut doc = assembly(&root);
    let b = doc.insert(reference(&root, &base), Placement::IDENTITY).unwrap();
    let p = doc.insert(reference(&root, &peg), at(3.0, 4.0, 30.0)).unwrap();
    doc.finish_loading();
    doc.mate_origin("ground", b, true, false).unwrap();
    let side = |c| face(c, GeneratorChoice::Side, None);
    let (top, foot) = (face(b, GeneratorChoice::EndCap, None), face(p, GeneratorChoice::StartCap, None));
    doc.mate_coincident("seat", &top, &foot, Alignment::Opposed, false).unwrap();
    doc.mate_concentric("axis", &side(b), &side(p), Alignment::Aligned, false, false).unwrap();
    let line = |count| PatternRule::Linear { direction: [1.0, 0.0, 0.0], spacing: 15.0, count, second: None };
    let id = doc.put_pattern(None, vec![p], line(2), Vec::new()).unwrap();
    let copy = format!("{p}:{id}.1");
    assert_eq!(boxes(&mut doc)[&copy], [[11.0, -4.0, 10.0], [19.0, 4.0, 22.0]]);

    grow(&base, 20.0);
    assert_eq!(doc.rebuild().refusal, None);
    let now = boxes(&mut doc);
    assert_eq!(now[&p.to_string()], [[-4.0, -4.0, 20.0], [4.0, 4.0, 32.0]]);
    assert_eq!(now[&copy], [[11.0, -4.0, 20.0], [19.0, 4.0, 32.0]], "the copy follows the solved seed");

    let done = doc.replace(p, reference(&root, &tile), false).unwrap();
    assert_eq!(done.unresolved, ["axis"]);
    doc.put_pattern(Some(id), vec![p], line(3), Vec::new()).unwrap();
    grow(&base, 25.0);
    assert_eq!(doc.rebuild().refusal, None, "an unresolved mate does not stop Update");
    assert_eq!(boxes(&mut doc)[&format!("{p}:{id}.2")], [[26.0, -4.0, 25.0], [34.0, 4.0, 37.0]]);
    assert_eq!(doc.assembly().unresolved_mates.len(), 1, "and stays listed");
}

/// Review 2: the holes at (10, 10), (40, 10) and (10, 30) followed by a pin in the last and
/// one in the second. A place is known by where it is, not by its place in the list.
#[test]
fn a_followed_member_is_its_place_not_its_index() {
    let dir = folder("places");
    let (plate, pin) = (dir.join("plate.dwprt"), dir.join("pin.dwprt"));
    cylinder(&pin, 4.0, 12.0);
    let holes = plate_with_holes(&plate, &[(10.0, 10.0), (40.0, 10.0), (10.0, 30.0)]);
    let root = dir.join("rig.dwasm");
    let mut doc = assembly(&root);
    let p = doc.insert(reference(&root, &plate), Placement::IDENTITY).unwrap();
    let last = doc.insert(reference(&root, &pin), at(10.0, 30.0, 0.0)).unwrap();
    let second = doc.insert(reference(&root, &pin), at(40.0, 10.0, 0.0)).unwrap();
    let mut follow = |seed, skipped| {
        let rule = doc.follow_rule(p, "Hole1", &[seed], None).unwrap();
        doc.put_pattern(None, vec![seed], rule, skipped).unwrap()
    };
    let (a, _) = (follow(last, Vec::new()), follow(second, vec![2]));
    // The copy in the hole at (40, 10) is red, and stays so.
    doc.set_colour(&[format!("{last}:{a}.2").parse().unwrap()], painted("red", "#ff0000")).unwrap();
    assert_eq!(pins(&mut doc, last), [(10.0, 10.0), (10.0, 30.0), (40.0, 10.0)]);
    assert_eq!(pins(&mut doc, second), [(10.0, 10.0), (40.0, 10.0)], "without the one at (10, 30)");

    move_holes(&plate, holes, &[(40.0, 10.0), (10.0, 30.0)]);
    let report = doc.rebuild();
    assert_eq!((report.refusal, report.notes), (None, Vec::<String>::new()));
    assert_eq!(pins(&mut doc, last), [(10.0, 30.0), (40.0, 10.0)]);
    assert_eq!(shown_colour(&doc, &format!("{last}:{a}.2")).as_deref(), Some("red"));
    assert_eq!(pins(&mut doc, second), [(40.0, 10.0)], "the place left out stays left out");

    // The first pin's own hole goes: its copy stays, and Update says so.
    move_holes(&plate, holes, &[(40.0, 10.0)]);
    let report = doc.rebuild();
    assert_eq!(report.refusal, None);
    assert!(report.notes.iter().any(|n| n.contains("the original of pattern")), "{:?}", report.notes);
    assert!(report.notes.iter().any(|n| n.contains("left out")), "{:?}", report.notes);
    assert_eq!(pins(&mut doc, last), [(10.0, 30.0), (40.0, 10.0)]);
}

/// Every hole of a plate moves, by hand from (35, 20) and the rest to (30, 20) and the rest, or
/// each to where the next one was. A pin stands in one of them, held by a mate or by nothing, and
/// its copies in the others. The held pin goes with its hole and the copies are in the others.
/// One that nothing holds stays, and its copies lie from it as the holes lie from its own.
#[test]
fn copies_stay_in_their_holes_when_every_hole_moves() {
    let dir = folder("all-move");
    let (plate, pin) = (dir.join("plate.dwprt"), dir.join("pin.dwprt"));
    cylinder(&pin, 4.0, 12.0);
    let square = |x: f64, y: f64| [(-x, -y), (x, -y), (x, y), (-x, y)].map(|(a, b)| (30.0 + a, 25.0 + b));
    let row = |from: f64| [0.0, 10.0, 20.0, 30.0].map(|x| (from + x, 25.0));
    for (what, was, now) in [("inwards", square(25.0, 20.0), square(20.0, 15.0)), ("one along", row(10.0), row(20.0))] {
        for (seed, held) in [(0, true), (2, true), (2, false), (3, true)] {
            let what = format!("{what}, pin in hole {seed}, held: {held}");
            let holes = plate_with_holes(&plate, &was);
            let root = dir.join("rig.dwasm");
            let _ = std::fs::remove_file(&root);
            let mut doc = assembly(&root);
            let p = doc.insert(reference(&root, &plate), Placement::IDENTITY).unwrap();
            let s = doc.insert(reference(&root, &pin), at(was[seed].0, was[seed].1, 0.0)).unwrap();
            doc.finish_loading();
            if held {
                // The wall of its own hole, and the pin's side.
                let part = Document::open(&plate, kernel()).unwrap();
                let body = part.body().unwrap();
                let wall =
                    part.kernel().face_carriers(body).unwrap().into_iter().find(|f| {
                        f.axis.is_some_and(|a| (a.point.x - was[seed].0).hypot(a.point.y - was[seed].1) < 1e-6)
                    });
                let wall = FaceSelector::Picked(part.face_ref(wall.unwrap().id).unwrap());
                let hole = EndpointSelector { path: path(p), face: wall };
                doc.mate_concentric(
                    "in",
                    &hole,
                    &face(s, GeneratorChoice::Side, None),
                    Alignment::Aligned,
                    false,
                    false,
                )
                .unwrap();
            }
            let rule = doc.follow_rule(p, "Hole1", &[s], None).unwrap();
            doc.put_pattern(None, vec![s], rule, Vec::new()).unwrap();
            let in_order = |at: &[(f64, f64)]| {
                let mut at = at.to_vec();
                at.sort_by(|a, b| a.partial_cmp(b).unwrap());
                at
            };
            assert_eq!(pins(&mut doc, s), in_order(&was), "{what}");
            move_holes(&plate, holes, &now);
            let report = doc.rebuild();
            assert_eq!((report.refusal, report.notes), (None, Vec::<String>::new()), "{what}");
            // Not held, the pin is where it was: with holes one along, that is where a hole is.
            let own = if held || what.starts_with("one along") {
                (0.0, 0.0)
            } else {
                (was[seed].0 - now[seed].0, was[seed].1 - now[seed].1)
            };
            let wanted: Vec<_> = now.iter().map(|(x, y)| (x + own.0, y + own.1)).collect();
            assert_eq!(pins(&mut doc, s), in_order(&wanted), "{what}");
        }
    }
}

/// Review 9: a 3 x 2 grid at 20 mm without its member at (20, 20), given a fourth column;
/// and a part's own pattern that skips an instance the assembly's pattern follows.
#[test]
fn members_left_out_keep_their_places_when_the_count_changes() {
    let dir = folder("left-out");
    let (plate, pin) = (dir.join("plate.dwprt"), dir.join("pin.dwprt"));
    cylinder(&pin, 4.0, 12.0);
    let holes = plate_with_holes(&plate, &[(10.0, 10.0)]);
    let mut part = Document::open(&plate, kernel()).unwrap();
    let layout =
        PatternSpec::Linear { direction: soliddraft_kernel_api::Vec3::X, spacing: 10.0, count: 4, second: None };
    let row = add(&mut part, FeatureKind::Pattern(PatternFeature { layout, source: Some(holes), skipped: Vec::new() }));
    part.save(&plate).unwrap();
    let root = dir.join("rig.dwasm");
    let mut doc = assembly(&root);
    let s = doc.insert(reference(&root, &pin), Placement::IDENTITY).unwrap();
    let grid = |count| PatternRule::Linear {
        direction: [1.0, 0.0, 0.0],
        spacing: 20.0,
        count,
        second: Some(Direction { direction: [0.0, 1.0, 0.0], spacing: 20.0, count: 2 }),
    };
    let id = doc.put_pattern(None, vec![s], grid(3), vec![4]).unwrap();
    doc.set_colour(&[format!("{s}:{id}.3").parse().unwrap()], painted("red", "#ff0000")).unwrap();
    let left_out = doc.assembly().pattern(id).unwrap().left_out_under(&grid(4));
    doc.put_pattern(Some(id), vec![s], grid(4), left_out).unwrap();
    let mut wanted: Vec<_> = (0..4).flat_map(|x| [0.0, 20.0].map(|y| (20.0 * f64::from(x), y))).collect();
    wanted.retain(|at| *at != (20.0, 20.0));
    assert_eq!(pins(&mut doc, s), wanted);
    // The red one was at (0, 20), which is number 4 of a grid four wide.
    assert_eq!(shown_colour(&doc, &format!("{s}:{id}.4")).as_deref(), Some("red"));
    doc.delete_pattern(id).unwrap();

    let p = doc.insert(reference(&root, &plate), at(-10.0, -10.0, 0.0)).unwrap();
    let rule = doc.follow_rule(p, "LPattern1", &[s], None).unwrap();
    doc.put_pattern(None, vec![s], rule, vec![3]).unwrap();
    assert_eq!(pins(&mut doc, s), [(0.0, 0.0), (10.0, 0.0), (20.0, 0.0)]);
    let mut part = Document::open(&plate, kernel()).unwrap();
    let kind = FeatureKind::Pattern(PatternFeature { layout, source: Some(holes), skipped: vec![[1, 0]] });
    part.execute(Command::EditFeature { id: row, kind }).unwrap();
    part.save(&plate).unwrap();
    assert_eq!(doc.rebuild().refusal, None);
    assert_eq!(pins(&mut doc, s), [(0.0, 0.0), (20.0, 0.0)], "the fourth stays left out");
}

/// Review 12 and 17: a followed plate shown in a configuration without its holes, then
/// replaced by one whose feature of the same number is another, and by one with no holes.
#[test]
fn a_followed_part_is_read_again_when_its_configuration_or_file_changes() {
    let dir = folder("followed-part");
    let (plate, other, pin) = (dir.join("plate.dwprt"), dir.join("other.dwprt"), dir.join("pin.dwprt"));
    let bare = dir.join("bare.dwprt");
    cylinder(&pin, 4.0, 12.0);
    block(&bare, 60.0, 50.0, 5.0);
    let holes = plate_with_holes(&plate, &[(10.0, 10.0), (40.0, 10.0)]);
    // The plate's holes repeat 20 mm along Y in Default and 30 mm in Wide.
    let mut part = Document::open(&plate, kernel()).unwrap();
    let layout =
        PatternSpec::Linear { direction: soliddraft_kernel_api::Vec3::Y, spacing: 20.0, count: 2, second: None };
    add(&mut part, FeatureKind::Pattern(PatternFeature { layout, source: Some(holes), skipped: Vec::new() }));
    let table = part.values_table();
    let names: Vec<String> = table.groups.iter().flat_map(|g| &g.rows).map(|r| r.name.clone()).collect();
    let spacing = names.iter().find(|n| n.contains("LPattern1") && n.to_lowercase().contains("spacing"));
    let spacing = spacing.unwrap_or_else(|| panic!("no spacing in {names:?}")).clone();
    part.execute(Command::AddConfiguration { name: "Wide".into() }).unwrap();
    let wide = Command::SetValueCell { configuration: "Wide".into(), name: spacing, expression: Some("30".into()) };
    part.execute(wide).unwrap();
    part.save(&plate).unwrap();
    // In the other plate the first hole feature, with the same number, is a drain.
    let first = plate_with_holes(&other, &[(5.0, 45.0), (55.0, 45.0)]);
    assert_eq!(first, holes);
    let mut part = Document::open(&other, kernel()).unwrap();
    part.execute(Command::RenameFeature { id: first, name: "Drain".into() }).unwrap();
    let second = drill(&mut part, &[(10.0, 10.0), (50.0, 10.0)]);
    part.execute(Command::RenameFeature { id: second, name: "Hole1".into() }).unwrap();
    part.save(&other).unwrap();

    let root = dir.join("rig.dwasm");
    let mut doc = assembly(&root);
    let p = doc.insert(reference(&root, &plate), Placement::IDENTITY).unwrap();
    let s = doc.insert(reference(&root, &pin), at(10.0, 10.0, 0.0)).unwrap();
    let rule = doc.follow_rule(p, "LPattern1", &[s], None).unwrap();
    let up = doc.put_pattern(None, vec![s], rule, Vec::new()).unwrap();
    assert_eq!(pins(&mut doc, s), [(10.0, 10.0), (10.0, 30.0)]);
    assert_eq!(doc.set_configuration(p, Some("Wide")).unwrap(), Default::default());
    assert_eq!(pins(&mut doc, s), [(10.0, 10.0), (10.0, 40.0)]);
    assert!(doc.undo(), "one step");
    assert_eq!(pins(&mut doc, s), [(10.0, 10.0), (10.0, 30.0)]);
    doc.delete_pattern(up).unwrap();

    let rule = doc.follow_rule(p, "Hole1", &[s], None).unwrap();
    doc.put_pattern(None, vec![s], rule, Vec::new()).unwrap();
    assert_eq!(pins(&mut doc, s), [(10.0, 10.0), (40.0, 10.0)]);
    let done = doc.replace(p, reference(&root, &other), false).unwrap();
    assert!(done.notes.is_empty(), "{:?}", done.notes);
    assert_eq!(pins(&mut doc, s), [(10.0, 10.0), (50.0, 10.0)], "Hole1, not the drain");
    let done = doc.replace(p, reference(&root, &bare), false).unwrap();
    assert!(done.notes[0].contains("no longer finds Hole1"), "{:?}", done.notes);
    assert_eq!(pins(&mut doc, s), [(10.0, 10.0), (50.0, 10.0)], "the copies stay");
}

/// A plate with four holes in Default and two in Two, followed by a pin. What one
/// configuration says about a copy another does not place is its own, and a sub-assembly
/// placed in one has that one's copies.
#[test]
fn switching_configurations_keeps_what_each_says_about_its_copies() {
    let dir = folder("copies-per-configuration");
    let (plate, pin) = (dir.join("plate.dwprt"), dir.join("pin.dwprt"));
    cylinder(&pin, 4.0, 12.0);
    let holes = plate_with_holes(&plate, &[(10.0, 10.0)]);
    let mut part = Document::open(&plate, kernel()).unwrap();
    let layout =
        PatternSpec::Linear { direction: soliddraft_kernel_api::Vec3::X, spacing: 10.0, count: 4, second: None };
    add(&mut part, FeatureKind::Pattern(PatternFeature { layout, source: Some(holes), skipped: Vec::new() }));
    let table = part.values_table();
    let mut names = table.groups.iter().flat_map(|g| &g.rows).map(|r| r.name.clone());
    let count = names.find(|n| n.contains("LPattern1") && n.to_lowercase().contains("count")).unwrap();
    part.execute(Command::AddConfiguration { name: "Two".into() }).unwrap();
    let two = Command::SetValueCell { configuration: "Two".into(), name: count, expression: Some("2".into()) };
    part.execute(two).unwrap();
    part.save(&plate).unwrap();

    let sub = dir.join("sub.dwasm");
    let mut doc = assembly(&sub);
    let p = doc.insert(reference(&sub, &plate), Placement::IDENTITY).unwrap();
    let s = doc.insert(reference(&sub, &pin), at(10.0, 10.0, 0.0)).unwrap();
    let rule = doc.follow_rule(p, "LPattern1", &[s], None).unwrap();
    let id = doc.put_pattern(None, vec![s], rule, vec![1]).unwrap();
    let second: OccurrencePath = format!("{s}:{id}.2").parse().unwrap();
    doc.set_suppressed(std::slice::from_ref(&second), true).unwrap();
    doc.set_colour(&[format!("{s}:{id}.3").parse().unwrap()], painted("red", "#ff0000")).unwrap();
    let default_bill = [("pin".to_owned(), 2), ("plate".to_owned(), 1)];
    assert_eq!(bill(&mut doc), default_bill);

    let other = doc.add_configuration("Other").unwrap();
    let default = doc.configuration_id("Default").unwrap();
    doc.activate_configuration(other).unwrap();
    doc.set_configuration(p, Some("Two")).unwrap();
    assert_eq!(pins(&mut doc, s), [(10.0, 10.0)], "the copy left out stays out");
    doc.activate_configuration(default).unwrap();
    assert_eq!(bill(&mut doc), default_bill, "the suppressed and the left out copy");
    assert_eq!(shown_colour(&doc, &format!("{s}:{id}.3")).as_deref(), Some("red"));
    assert_eq!(doc.assembly().pattern(id).unwrap().skipped, [1]);
    doc.save(None).unwrap();

    let top = dir.join("top.dwasm");
    let mut above = assembly(&top);
    let placed = above.insert(reference(&top, &sub), Placement::IDENTITY).unwrap();
    assert_eq!(bill(&mut above), default_bill);
    above.set_configuration(placed, Some("Other")).unwrap();
    assert_eq!(bill(&mut above), [("pin".to_owned(), 1), ("plate (Two)".to_owned(), 1)]);
}

/// A hole that goes and comes back brings what was said about its copy with it, with no
/// assembly configurations, also when the pattern was made again in between.
#[test]
fn a_place_that_comes_back_keeps_what_was_said_about_it() {
    let dir = folder("place-comes-back");
    let (plate, pin) = (dir.join("plate.dwprt"), dir.join("pin.dwprt"));
    cylinder(&pin, 4.0, 12.0);
    let all = [(10.0, 10.0), (20.0, 10.0), (30.0, 10.0), (40.0, 10.0)];
    let holes = plate_with_holes(&plate, &all);
    let root = dir.join("rig.dwasm");
    let mut doc = assembly(&root);
    let p = doc.insert(reference(&root, &plate), Placement::IDENTITY).unwrap();
    let s = doc.insert(reference(&root, &pin), at(10.0, 10.0, 0.0)).unwrap();
    let rule = doc.follow_rule(p, "Hole1", &[s], None).unwrap();
    let id = doc.put_pattern(None, vec![s], rule, vec![3]).unwrap();
    let second: OccurrencePath = format!("{s}:{id}.2").parse().unwrap();
    doc.set_collision_shape(&second, Some(soliddraft_assembly::CollisionShape::Box)).unwrap();
    doc.set_suppressed(std::slice::from_ref(&second), true).unwrap();
    let before = [("pin".to_owned(), 2), ("plate".to_owned(), 1)];
    assert_eq!(bill(&mut doc), before);

    move_holes(&plate, holes, &[(10.0, 10.0), (20.0, 10.0)]);
    assert_eq!(doc.rebuild().refusal, None);
    assert_eq!(pins(&mut doc, s), [(10.0, 10.0), (20.0, 10.0)]);
    doc.save(None).unwrap();
    let mut doc = AssemblyDocument::open(&root, options()).unwrap();
    doc.finish_loading();
    let again = doc.follow_rule(p, "Hole1", &[s], None).unwrap();
    doc.put_pattern(Some(id), vec![s], again, Vec::new()).unwrap();

    move_holes(&plate, holes, &all);
    assert_eq!(doc.rebuild().refusal, None);
    assert_eq!(pins(&mut doc, s), [(10.0, 10.0), (20.0, 10.0), (30.0, 10.0)], "the fourth is still left out");
    assert_eq!(bill(&mut doc), before);
    let row = doc.table().find(&second).unwrap();
    assert!(doc.table().flags(row).has(soliddraft_assembly::Flags::SUPPRESSED));
    assert_eq!(doc.collision_shape(&second), Some(soliddraft_assembly::CollisionShape::Box), "chosen for robot export");
}

/// Review 10: Undo of deleting a followed plate brings its exploded step back too.
#[test]
fn undo_of_deleting_a_followed_part_restores_everything() {
    let dir = folder("undo-delete");
    let (plate, pin) = (dir.join("plate.dwprt"), dir.join("pin.dwprt"));
    cylinder(&pin, 4.0, 12.0);
    plate_with_holes(&plate, &[(10.0, 10.0), (40.0, 10.0)]);
    let root = dir.join("rig.dwasm");
    let mut doc = assembly(&root);
    let p = doc.insert(reference(&root, &plate), Placement::IDENTITY).unwrap();
    let s = doc.insert(reference(&root, &pin), at(10.0, 10.0, 0.0)).unwrap();
    let rule = doc.follow_rule(p, "Hole1", &[s], None).unwrap();
    doc.put_pattern(None, vec![s], rule, Vec::new()).unwrap();
    doc.add_configuration("Open").unwrap();
    doc.add_explode_step(vec![path(p)], DVec3::Z, 50.0).unwrap();
    let before = doc.assembly().clone();
    doc.delete(&[p]).unwrap();
    assert!(doc.assembly().explode.is_empty() && doc.assembly().patterns.is_empty());
    assert!(doc.undo());
    assert_eq!(*doc.assembly(), before);
    assert_eq!(pins(&mut doc, s), [(10.0, 10.0), (40.0, 10.0)]);
}

/// Two 10 mm cubes 20 apart as a sub-assembly file; the cubes' components.
fn pair_of_cubes(dir: &Path) -> (PathBuf, ComponentId, ComponentId) {
    let (cube, file) = (dir.join("cube.dwprt"), dir.join("pair.dwasm"));
    block(&cube, 10.0, 10.0, 10.0);
    let mut pair = assembly(&file);
    let first = pair.insert(reference(&file, &cube), Placement::IDENTITY).unwrap();
    let second = pair.insert(reference(&file, &cube), at(20.0, 0.0, 0.0)).unwrap();
    pair.set_fixed(&[first], false).unwrap();
    pair.finish_loading();
    pair.save(None).unwrap();
    (file, first, second)
}

/// Review 5 and 6: two flexible instances with the second cube raised by 5 and by 12 get an
/// opposite hand each, and each keeps its pose when the source file changes.
#[test]
fn each_pose_has_its_own_opposite_hand_and_keeps_it_on_update() {
    let dir = folder("poses");
    let (pair, first, second) = pair_of_cubes(&dir);
    let root = dir.join("rig.dwasm");
    let mut doc = assembly(&root);
    let mut raised = |y, z| {
        let s = doc.insert(reference(&root, &pair), at(100.0, y, 0.0)).unwrap();
        doc.set_fixed(&[s], false).unwrap();
        doc.finish_loading();
        doc.set_flexible(&path(s), true).unwrap();
        doc.move_to(&[(format!("{s}/{second}").parse().unwrap(), at(20.0, 0.0, z))]).unwrap();
        s
    };
    let (low, high) = (raised(0.0, 5.0), raised(100.0, 12.0));
    let right = MirrorPlane::datum("right").unwrap();
    let none = BTreeMap::new();
    let both = [(low, OPPOSITE), (high, OPPOSITE)];
    let planned = doc.mirror_plan(&right, &both, &none).unwrap();
    assert_ne!(planned[0].choice, planned[1].choice, "two files");
    let made = doc.mirror(&right, &both, &none, &mut DiskFiles).unwrap();
    let cubes: Vec<PathBuf> = ["cube (mirrored).dwprt", "pair (mirrored).dwasm", "pair (mirrored 2).dwasm"]
        .into_iter()
        .map(|name| dir.join(name))
        .collect();
    assert_eq!(made.files, cubes, "the cube's opposite hand serves both");
    let z = |doc: &mut AssemblyDocument, c: ComponentId| {
        let b = boxes(doc)[&format!("{c}/{second}")];
        (b[0][2], b[1][2])
    };
    let (a, b) = (made.components[0], made.components[1]);
    assert_eq!((z(&mut doc, a), z(&mut doc, b)), ((5.0, 15.0), (12.0, 22.0)));
    // Mirrored later on its own, the second finds its own file.
    let again = mirror_across(&mut doc, "front", high, OPPOSITE);
    assert!(again.files.is_empty());
    assert_eq!(z(&mut doc, again.components[0]), (12.0, 22.0));

    // The first cube moves 1 mm in the source file: the opposite hands take that and keep
    // their pose, as the instances they were made from do.
    doc.save(None).unwrap();
    let mut source = AssemblyDocument::open(&pair, options()).unwrap();
    source.move_to(&[(path(first), at(0.0, 1.0, 0.0))]).unwrap();
    source.save(None).unwrap();
    let report = doc.rebuild();
    assert_eq!((report.refusal, report.notes), (None, Vec::<String>::new()));
    assert_eq!((z(&mut doc, a), z(&mut doc, b)), ((5.0, 15.0), (12.0, 22.0)));
    assert_eq!(z(&mut doc, high), (12.0, 22.0));
    assert_eq!(boxes(&mut doc)[&format!("{a}/{first}")][0][1], -4.0);
}

/// Review 6: two copies of one L, a quarter turn apart and both kept as the same part. An
/// edit to the second alone leaves the first as it was mirrored.
#[test]
fn a_same_part_choice_belongs_to_its_copy() {
    let dir = folder("choices");
    let (part, sub) = (dir.join("ell.dwprt"), dir.join("pair.dwasm"));
    ell(&part, 5.0);
    let mut pair = assembly(&sub);
    let turned = |x| Placement::new(DQuat::from_rotation_z(std::f64::consts::FRAC_PI_2), DVec3::new(x, 0.0, 0.0));
    let first = pair.insert(reference(&sub, &part), Placement::IDENTITY).unwrap();
    let second = pair.insert(reference(&sub, &part), turned(80.0)).unwrap();
    pair.finish_loading();
    pair.save(None).unwrap();
    let root = dir.join("rig.dwasm");
    let mut doc = assembly(&root);
    let s = doc.insert(reference(&root, &sub), at(50.0, 0.0, 0.0)).unwrap();
    doc.finish_loading();
    let same = |c| (format!("{s}/{c}").parse().unwrap(), MirrorChoice::Same { flip: None });
    let inner = BTreeMap::from([same(first), same(second)]);
    let right = MirrorPlane::datum("right").unwrap();
    let made = doc.mirror(&right, &[(s, OPPOSITE)], &inner, &mut DiskFiles).unwrap();
    let m = made.components[0];
    let before = [first, second].map(|c| corners(&mut doc, &format!("{m}/{c}")));
    pair.move_to(&[(path(second), turned(90.0))]).unwrap();
    pair.save(None).unwrap();
    let report = doc.rebuild();
    assert_eq!((report.refusal, report.notes), (None, Vec::<String>::new()));
    assert_eq!(corners(&mut doc, &format!("{m}/{first}")), before[0]);
    let moved: Vec<_> = before[1].iter().map(|[x, y, z]| [x - 1000, *y, *z]).collect();
    assert_eq!(corners(&mut doc, &format!("{m}/{second}")), moved);
}

/// Review 7 and 13: the source renamed is still followed, one that is gone is named, and an
/// opposite hand the user has edited is not used for another mirror.
#[test]
fn an_opposite_hand_finds_a_renamed_source_and_an_edited_one_is_left_alone() {
    let dir = folder("renamed");
    let (part, renamed) = (dir.join("ell.dwprt"), dir.join("bracket.dwprt"));
    ell(&part, 5.0);
    let root = dir.join("rig.dwasm");
    let mut doc = assembly(&root);
    let a = doc.insert(reference(&root, &part), at(50.0, 0.0, 0.0)).unwrap();
    let o = mirror_across(&mut doc, "right", a, OPPOSITE).components[0].to_string();
    std::fs::rename(&part, &renamed).unwrap();
    grow(&renamed, 8.0);
    let report = doc.rebuild();
    assert_eq!((report.refusal, report.notes), (None, Vec::<String>::new()));
    assert_eq!(boxes(&mut doc)[&o], [[-80.0, 0.0, 0.0], [-50.0, 20.0, 8.0]]);

    grow(&dir.join("ell (mirrored).dwprt"), 25.0);
    let again = mirror_across(&mut doc, "front", a, OPPOSITE);
    // The source is "bracket" now, so its new opposite hand takes that name.
    assert_eq!(again.files, [dir.join("bracket (mirrored).dwprt")]);
    grow(&dir.join("bracket (mirrored).dwprt"), 25.0);
    let again = mirror_across(&mut doc, "front", a, OPPOSITE);
    assert_eq!(again.files, [dir.join("bracket (mirrored 2).dwprt")]);
    assert_eq!(again.notes, ["bracket (mirrored) has edits of its own, so a new opposite hand is made beside it"]);
    assert_eq!(boxes(&mut doc)[&again.components[0].to_string()], [[50.0, -20.0, 0.0], [80.0, 0.0, 8.0]]);

    doc.delete(&[a]).unwrap();
    std::fs::remove_file(&renamed).unwrap();
    let report = doc.rebuild();
    assert_eq!(report.refusal, None);
    assert!(report.notes.iter().any(|n| n.contains("bracket.dwprt cannot be found")), "{:?}", report.notes);
}

/// Review 15: an opposite hand keeps the colour the assembly gives the component, those it
/// gives parts inside, and those the sub-assembly gives its own.
#[test]
fn an_opposite_hand_keeps_the_colours() {
    let dir = folder("colours");
    let (pair, first, second) = pair_of_cubes(&dir);
    let mut source = AssemblyDocument::open(&pair, options()).unwrap();
    source.set_colour(&[path(first)], painted("red", "#ff0000")).unwrap();
    source.save(None).unwrap();
    let root = dir.join("rig.dwasm");
    let mut doc = assembly(&root);
    let s = doc.insert(reference(&root, &pair), at(100.0, 0.0, 0.0)).unwrap();
    let c = doc.insert(reference(&root, &dir.join("cube.dwprt")), at(50.0, 0.0, 0.0)).unwrap();
    doc.finish_loading();
    doc.set_colour(&[format!("{s}/{second}").parse().unwrap()], painted("blue", "#0000ff")).unwrap();
    doc.set_colour(&[path(c)], painted("green", "#00ff00")).unwrap();
    let m = mirror_across(&mut doc, "right", s, OPPOSITE).components[0];
    let n = mirror_across(&mut doc, "right", c, OPPOSITE).components[0];
    doc.finish_loading();
    assert_eq!(shown_colour(&doc, &format!("{m}/{first}")).as_deref(), Some("red"));
    assert_eq!(shown_colour(&doc, &format!("{m}/{second}")).as_deref(), Some("blue"));
    assert_eq!(shown_colour(&doc, &n.to_string()).as_deref(), Some("green"));
}

/// A page's files: named, with their bytes in the session's store and nothing on a disk.
#[derive(Default)]
struct Page(Vec<(PathBuf, Vec<u8>)>);

impl Publish for Page {
    fn publish(&mut self, path: &Path, bytes: &[u8]) -> Result<(), String> {
        self.0.push((path.to_path_buf(), bytes.to_vec()));
        Ok(())
    }

    fn withdraw(&mut self, path: &Path, _bytes: &[u8]) {
        self.0.retain(|(p, _)| p != path);
    }
}

/// Review 11: with no folder, as in the browser, a second mirror finds the opposite hand
/// the page holds, and Update makes it again and hands the new file back.
#[test]
fn opposite_hands_follow_among_files_held_for_the_session() {
    let dir = folder("held");
    let part = dir.join("held-ell.dwprt");
    ell(&part, 5.0);
    let store = Arc::new(CacheOnlyStore::new());
    let mut held: Vec<OpenDocument> = Vec::new();
    let hold = |held: &mut Vec<OpenDocument>, name: &Path, bytes: &[u8]| {
        let i = soliddraft_document::identify(std::io::Cursor::new(bytes)).unwrap();
        store.record(i.id, &i.revision, bytes);
        held.retain(|d| d.id != i.id);
        held.push(OpenDocument { id: i.id, kind: i.kind, path: Some(name.to_path_buf()), revision: i.revision });
    };
    let name = Path::new("held-ell.dwprt");
    let bytes = std::fs::read(&part).unwrap();
    hold(&mut held, name, &bytes);
    let mut doc = AssemblyDocument::new_with("Rig", OpenOptions { revisions: Some(store.clone()), ..options() });
    doc.refresh_references(held.clone());
    let from = doc.reference_to(name, &bytes).unwrap();
    let a = doc.insert(from, at(50.0, 0.0, 0.0)).unwrap();
    doc.finish_loading();
    let mut page = Page::default();
    let plane = MirrorPlane::datum("right").unwrap();
    let o = doc.mirror(&plane, &[(a, OPPOSITE)], &BTreeMap::new(), &mut page).unwrap().components[0];
    let [(file, made)] = &page.0[..] else { panic!("one new file") };
    assert_eq!(file.file_name().unwrap(), "held-ell (mirrored).dwprt");
    hold(&mut held, Path::new("held-ell (mirrored).dwprt"), made);
    doc.refresh_references(held.clone());
    let plane = MirrorPlane::datum("front").unwrap();
    let again = doc.mirror(&plane, &[(a, OPPOSITE)], &BTreeMap::new(), &mut Page::default()).unwrap();
    assert!(again.files.is_empty(), "{:?}", again.files);
    assert_eq!(bill(&mut doc), [("held-ell".into(), 1), ("held-ell (mirrored)".into(), 2)]);

    grow(&part, 8.0);
    hold(&mut held, name, &std::fs::read(&part).unwrap());
    doc.refresh_references(held.clone());
    let report = doc.rebuild();
    assert_eq!((report.refusal, report.notes), (None, Vec::<String>::new()));
    assert_eq!(report.files.len(), 1, "the page keeps the file made again");
    assert_eq!(boxes(&mut doc)[&o.to_string()], [[-80.0, 0.0, 0.0], [-50.0, 20.0, 8.0]]);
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
    doc.set_fixed(&[p], false).unwrap();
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

/// Collision shapes chosen for robot export follow the part operations, and a file that
/// holds them beside what those record is `/6` and reads both.
#[test]
fn collision_choices_follow_patterns_and_replacements() {
    let dir = folder("collision");
    let (tile, sub) = (dir.join("tile.dwprt"), dir.join("sub.dwasm"));
    block(&tile, 10.0, 10.0, 5.0);
    let mut inner = assembly(&sub);
    inner.insert(reference(&sub, &tile), Placement::IDENTITY).unwrap();
    inner.save(None).unwrap();
    let root = dir.join("rig.dwasm");
    let mut doc = assembly(&root);
    let s = doc.insert(reference(&root, &tile), Placement::IDENTITY).unwrap();
    // The first component starts fixed, which a later format than the one under test holds.
    doc.set_fixed(&[s], false).unwrap();
    let line = |count| PatternRule::Linear { direction: [1.0, 0.0, 0.0], spacing: 20.0, count, second: None };
    let id = doc.put_pattern(None, vec![s], line(4), vec![2]).unwrap();
    let copy = |n| OccurrencePath(vec![Step { component: s, member: Some((id, n)) }]);
    for p in [path(s), copy(1), copy(3)] {
        doc.set_collision_shape(&p, Some(CollisionShape::Sphere)).unwrap();
    }
    doc.save(None).unwrap();
    let mut back = AssemblyDocument::open(&root, options()).unwrap();
    back.finish_loading();
    assert_eq!(back.assembly().format, "soliddraft-assembly/6");
    assert_eq!(back.assembly().patterns[0].skipped, [2]);
    assert_eq!(back.assembly().collision.len(), 3);

    // Fewer members: the choice on the member that goes, goes with it.
    doc.put_pattern(Some(id), vec![s], line(3), Vec::new()).unwrap();
    assert_eq!(doc.assembly().collision.len(), 2);
    doc.delete_pattern(id).unwrap();
    assert_eq!(doc.assembly().collision.len(), 1);
    doc.save(None).unwrap();
    assert!(doc.undo());
    assert_eq!(doc.collision_shape(&copy(1)), Some(CollisionShape::Sphere));

    // A sub-assembly takes no choice of its own.
    doc.replace(s, reference(&root, &sub), true).unwrap();
    assert_eq!(doc.collision_shape(&path(s)), None);
    assert_eq!(doc.collision_shape(&copy(1)), None);
}

fn labels(doc: &AssemblyDocument) -> Vec<String> {
    doc.table().children(OccurrenceIndex::ROOT).map(|row| doc.tree_label(row)).collect()
}

/// Names follow the files: copies count for each part and keep their numbers, the assembly
/// takes its file's name, a copy a browser numbered keeps the name it was saved under
/// however it is written again, and Replace takes the new part's name while a stored name
/// stays. Mates hold ids through all of it.
#[test]
fn names_follow_the_files_and_copies_count_for_each_part() {
    let dir = folder("names");
    let (block_file, pin) = (dir.join("block.dwprt"), dir.join("pin.dwprt"));
    block(&block_file, 40.0, 30.0, 10.0);
    cylinder(&pin, 8.0, 20.0);
    // A browser's second download of a part saved as "block".
    let second = dir.join("block (13).dwprt");
    let mut saved = Document::from_bytes(&std::fs::read(&block_file).unwrap(), kernel()).unwrap();
    let extras = soliddraft_model::file::Extras { saved_as: Some("block"), ..Default::default() };
    std::fs::write(&second, saved.to_bytes_with(&extras).unwrap()).unwrap();
    saved.new_identity();

    let root = dir.join("bench.dwasm");
    let mut doc = AssemblyDocument::new_with("Assembly1", options());
    assert_eq!(doc.name(), "Assembly1");
    doc.save(Some(&root)).unwrap();
    assert_eq!((doc.name(), doc.tree_label(OccurrenceIndex::ROOT)), ("bench", "bench".to_owned()));

    let first = doc.insert(reference(&root, &block_file), Placement::IDENTITY).unwrap();
    let a = doc.insert(reference(&root, &pin), at(0.0, 0.0, 30.0)).unwrap();
    let b = doc.insert(reference(&root, &pin), at(20.0, 0.0, 30.0)).unwrap();
    let c = doc.insert(reference(&root, &pin), at(40.0, 0.0, 30.0)).unwrap();
    assert_eq!(labels(&doc), ["block<1>", "pin<1>", "pin<2>", "pin<3>"]);
    doc.mate_coincident(
        "seat",
        &face(first, GeneratorChoice::EndCap, None),
        &face(b, GeneratorChoice::StartCap, None),
        Alignment::Opposed,
        false,
    )
    .unwrap();

    // A copy keeps its number for life: a delete moves none, the file holds them, and no
    // later copy takes one that was used.
    doc.delete(&[a]).unwrap();
    assert_eq!(labels(&doc), ["block<1>", "pin<2>", "pin<3>"]);
    doc.save(None).unwrap();
    assert_eq!(labels(&AssemblyDocument::open(&root, options()).unwrap()), ["block<1>", "pin<2>", "pin<3>"]);
    let d = doc.insert(reference(&root, &pin), at(60.0, 0.0, 30.0)).unwrap();
    doc.delete(&[d]).unwrap();
    doc.insert(reference(&root, &pin), at(60.0, 0.0, 30.0)).unwrap();
    assert_eq!(labels(&doc), ["block<1>", "pin<2>", "pin<3>", "pin<5>"]);
    assert!(doc.undo() && doc.undo() && doc.undo() && doc.undo());
    assert_eq!(labels(&doc), ["block<1>", "pin<1>", "pin<2>", "pin<3>"]);

    // A file from before components kept numbers gets them on opening, unchanged otherwise.
    let mut bare = doc.assembly().clone();
    bare.numbers_used.clear();
    bare.components.iter_mut().for_each(|c| c.number = None);
    let old = dir.join("old.dwasm");
    bare.save(&old, doc.id(), None, &[]).unwrap();
    let opened = AssemblyDocument::open(&old, options()).unwrap();
    assert!(!opened.is_dirty() && opened.assembly().components.iter().all(|c| c.number.is_some()));
    assert_eq!(opened.revision(), bare.semantic_hash());
    assert_eq!(labels(&opened), ["block<1>", "pin<1>", "pin<2>", "pin<3>"]);

    // A stored name stays, whatever it looks like; the others take the new part's.
    doc.rename(b, Some("Left pin".into())).unwrap();
    doc.rename(c, Some("pin_3".into())).unwrap();
    doc.replace(b, reference(&root, &second), true).unwrap();
    doc.finish_loading();
    assert_eq!(labels(&doc), ["block<1>", "block<2>", "Left pin", "pin_3"]);

    // Every browser's bracketed number is left out; anything else was typed, and stays.
    let block = soliddraft_document::StatedName::saved("block");
    for (stem, called) in
        [("block(1)", "block"), ("block (1)", "block"), ("block-2", "block-2"), ("block  (1)", "block  (1)")]
    {
        assert_eq!(block.base_of(stem), called);
    }

    // Whoever writes a file again says the name it was saved under.
    let stated = |path: &std::path::Path| {
        soliddraft_document::stated_name(std::fs::File::open(path).unwrap()).map(|called| called.name)
    };
    doc.save(None).unwrap();
    let numbered = dir.join("bench (2).dwasm");
    std::fs::copy(&root, &numbered).unwrap();
    let into = dir.join("packed");
    let request = soliddraft_assembly::PackRequest {
        root: numbered,
        into: into.clone(),
        prefix: String::new(),
        suffix: String::new(),
        flatten: false,
        search: Vec::new(),
    };
    soliddraft_assembly::pack_and_go(&request, None).unwrap();
    assert_eq!(stated(&into.join("bench (2).dwasm")).as_deref(), Some("bench"));
    let rewritten = dir.join("rewritten.dwprt");
    Document::from_bytes(&std::fs::read(&second).unwrap(), kernel()).unwrap().save(&rewritten).unwrap();
    assert_eq!(stated(&rewritten).as_deref(), Some("block"));
    let _ = std::fs::remove_dir_all(dir);
}

/// Two plates' holes moved after a configuration was left, and one plate's file is missing. The
/// other plate's pins are right, those of the missing one stay and are said to, whichever of the
/// two it is; and the answer is not kept, so with the file back they are right too.
#[test]
fn a_missing_part_is_not_forgotten_when_another_pattern_is_read() {
    let dir = folder("two-patterns");
    let [p_file, q_file, pin] = ["p", "q", "pin"].map(|n| dir.join(format!("{n}.dwprt")));
    cylinder(&pin, 4.0, 12.0);
    let was = [(10.0, 10.0), (40.0, 10.0)];
    let holes = [&p_file, &q_file].map(|file| plate_with_holes(file, &was));
    let root = dir.join("sub.dwasm");
    let mut sub = assembly(&root);
    let p = sub.insert(reference(&root, &p_file), Placement::IDENTITY).unwrap();
    let q = sub.insert(reference(&root, &q_file), at(0.0, 100.0, 0.0)).unwrap();
    let seeds = [10.0, 110.0].map(|y| sub.insert(reference(&root, &pin), at(10.0, y, 0.0)).unwrap());
    for (plate, seed) in [p, q].into_iter().zip(seeds) {
        let rule = sub.follow_rule(plate, "Hole1", &[seed], None).unwrap();
        sub.put_pattern(None, vec![seed], rule, Vec::new()).unwrap();
    }
    sub.add_configuration("Raised").unwrap();
    sub.save(None).unwrap();
    for (file, hole) in [&p_file, &q_file].into_iter().zip(holes) {
        move_holes(file, hole, &[(10.0, 10.0), (25.0, 25.0)]);
    }
    assert_eq!(sub.rebuild().refusal, None);
    sub.save(None).unwrap();

    // The middles of the second pins, in plan.
    let second = |doc: &mut AssemblyDocument| -> Vec<(f64, f64)> {
        let all = boxes(doc);
        let copies = all.iter().filter(|(path, _)| path.contains('.'));
        copies.map(|(_, [low, high])| ((low[0] + high[0]) / 2.0, (low[1] + high[1]) / 2.0)).collect()
    };
    let (moved, stayed) = ([(25.0, 25.0), (25.0, 125.0)], [(40.0, 10.0), (40.0, 110.0)]);
    for (n, file) in [&p_file, &q_file].into_iter().enumerate() {
        let bytes = std::fs::read(file).unwrap();
        std::fs::remove_file(file).unwrap();
        let above = dir.join(format!("top{n}"));
        std::fs::create_dir_all(&above).unwrap();
        let top_file = above.join("top.dwasm");
        let mut top = assembly(&top_file);
        let s = top.insert(reference(&top_file, &root), Placement::IDENTITY).unwrap();
        top.finish_loading();
        let said = top.set_configuration(s, Some("Raised")).unwrap().messages();
        let name = ["p", "q"][n];
        assert!(said[0].starts_with(&format!("{name} in sub in configuration Raised cannot be read")), "{said:?}");
        let mut expected = moved;
        expected[n] = stayed[n];
        assert_eq!(second(&mut top), expected);
        top.save(None).unwrap();
        let mut again = AssemblyDocument::open(&top_file, options()).unwrap();
        assert_eq!((second(&mut again), again.doubts().len()), (expected.to_vec(), 1), "saved, it is still said");
        std::fs::write(file, bytes).unwrap();
        let mut back = AssemblyDocument::open(&top_file, options()).unwrap();
        assert_eq!((second(&mut back), back.doubts()), (moved.to_vec(), vec![]));
        assert_eq!(again.rebuild().refusal, None);
        assert_eq!((second(&mut again), again.doubts()), (moved.to_vec(), vec![]));
    }
}

/// An opposite hand of a configuration is not made again from half of what its source is now.
#[test]
fn an_opposite_hand_waits_for_a_part_that_cannot_be_read() {
    let dir = folder("opposite-waits");
    let (pair, first, second) = pair_of_cubes(&dir);
    let mut source = AssemblyDocument::open(&pair, options()).unwrap();
    source.add_configuration("Open").unwrap();
    source.save(None).unwrap();
    let root = dir.join("rig.dwasm");
    let mut doc = assembly(&root);
    let s = doc.insert(reference(&root, &pair), at(100.0, 0.0, 0.0)).unwrap();
    doc.finish_loading();
    doc.set_configuration(s, Some("Open")).unwrap();
    mirror_across(&mut doc, "right", s, OPPOSITE);
    doc.save(None).unwrap();

    let tops = [first, second].map(|c| face(c, GeneratorChoice::EndCap, None));
    source.mate_coincident("Level", &tops[0], &tops[1], Alignment::Aligned, false).unwrap();
    source.save(None).unwrap();
    let (cube, made) = (dir.join("cube.dwprt"), dir.join("pair (mirrored).dwasm"));
    let (cube_bytes, was) = (std::fs::read(&cube).unwrap(), std::fs::read(&made).unwrap());
    std::fs::remove_file(&cube).unwrap();
    let mut doc = AssemblyDocument::open(&root, options()).unwrap();
    let notes = doc.rebuild().notes;
    let waits = "pair (mirrored) was not updated from its source: cube cannot be read";
    assert!(notes.iter().any(|n| n == waits), "{notes:?}");
    assert_eq!(std::fs::read(&made).unwrap(), was);
    std::fs::write(&cube, cube_bytes).unwrap();
    let report = doc.rebuild();
    assert_eq!((report.refusal, report.notes), (None, vec![]));
    assert_ne!(std::fs::read(&made).unwrap(), was, "made again from its source now");
}

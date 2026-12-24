//! Configurations chosen per placement, as a user meets them: a part placed twice in two
//! of its configurations, and a sub-assembly placed in one of its own. Build, change,
//! save, reopen, and keep working on top.
//!
//! Block A is 40 x 30, 14 mm tall in its Default configuration and 28 mm in Tall. Block
//! B is 20 x 10 x 6. Both are centred in plan and rise along +Z.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use glam::DVec3;
use soliddraft_assembly::{
    Alignment, AssemblyDocument, BomView, ComponentId, EndpointSelector, FaceSelector, GeneratorChoice, KernelSource,
    OccurrencePath, OpenOptions, Placement, component_path, write_step,
};
use soliddraft_document::{CacheOnlyStore, DocRef, identify_file};
use soliddraft_kernel_api::Kernel;
use soliddraft_kernel_catallax::CatallaxKernel;
use soliddraft_model::configs::Edit;
use soliddraft_model::sketch::{P2, Sketch, solve::solve};
use soliddraft_model::{
    Command, DatumPlane, Document, EndCondition, ExtrudeFeature, ExtrudeOp, FeatureKind, ProfileSource, SketchFeature,
    SketchPlane,
};

fn kernel() -> Arc<dyn Kernel> {
    Arc::new(CatallaxKernel::new())
}

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("soliddraft-component-configurations-{}-{name}", std::process::id()));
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

fn block(w: f64, d: f64, h: f64) -> Document {
    let mut doc = Document::new("Block", kernel());
    let mut sketch = Sketch::new();
    sketch.rectangle(P2::new(0.0, 0.0), w, d).unwrap();
    solve(&mut sketch, None, true);
    let plane = SketchPlane::Datum { datum: DatumPlane::Top, offset: 0.0 };
    let add = |doc: &mut Document, kind| {
        doc.execute(Command::AddFeature { kind, name: None, position: None, via_assistant: false })
            .unwrap()
            .created
            .unwrap()
    };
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
    doc
}

/// Block A: 14 mm tall in Default, 28 mm in Tall, saved in Default.
fn new_block_a(path: &Path) {
    let mut doc = block(40.0, 30.0, 14.0);
    let table = doc.values_table();
    let depth = table.groups.iter().flat_map(|g| &g.rows).map(|r| r.name.clone()).find(|n| n.ends_with(".Depth"));
    let depth = depth.expect("the extrusion's depth is a parameter");
    doc.execute(Command::AddConfiguration { name: "Tall".into() }).unwrap();
    let tall = Command::SetValueCell { configuration: "Tall".into(), name: depth, expression: Some("28".into()) };
    doc.execute(tall).unwrap();
    doc.save(path).unwrap();
}

fn reference(from: &Path, to: &Path) -> DocRef {
    let i = identify_file(to).unwrap();
    let mut r = DocRef::new(i.id, i.kind, "", i.revision);
    r.set_path(from, to);
    r
}

fn face(component: ComponentId, generator: GeneratorChoice, normal: Option<[f64; 3]>) -> EndpointSelector {
    EndpointSelector {
        path: component.into(),
        face: FaceSelector::Generator { feature: "Boss-Extrude1".into(), generator, normal },
    }
}

fn z_of(doc: &AssemblyDocument, c: ComponentId) -> f64 {
    doc.assembly().component(c).unwrap().placement.translation.z
}

/// How tall the occurrence at `path` is shown.
fn height(doc: &AssemblyDocument, path: &OccurrencePath) -> f64 {
    let row = doc.table().find(path).unwrap();
    let b = doc.store().get(doc.table().definition(row)).bounds;
    b.max.z - b.min.z
}

#[test]
fn each_placement_shows_the_part_configuration_it_names() {
    let dir = folder("parts");
    let (a_file, b_file, root) = (dir.join("a.dwprt"), dir.join("b.dwprt"), dir.join("rig.dwasm"));
    new_block_a(&a_file);
    block(20.0, 10.0, 6.0).save(&b_file).unwrap();
    let mut doc = AssemblyDocument::new_with("Rig", options());
    doc.save(Some(&root)).unwrap();
    let a = doc.insert(reference(&root, &a_file), Placement::IDENTITY).unwrap();
    let b = doc.insert(reference(&root, &b_file), Placement::translation(DVec3::new(10.0, 10.0, 30.0))).unwrap();
    let twin = doc.insert(reference(&root, &a_file), Placement::translation(DVec3::new(80.0, 0.0, 0.0))).unwrap();
    doc.finish_loading();
    doc.mate_origin("O", a, true, false).unwrap();
    for (name, n) in [("X", [1.0, 0.0, 0.0]), ("Y", [0.0, 1.0, 0.0])] {
        let side = GeneratorChoice::Side;
        doc.mate_coincident(name, &face(a, side, Some(n)), &face(b, side, Some(n)), Alignment::Aligned, false).unwrap();
    }
    let (top, bottom) = (face(a, GeneratorChoice::EndCap, None), face(b, GeneratorChoice::StartCap, None));
    doc.mate_distance("Z", &top, &bottom, "5 mm", Alignment::Opposed, false).unwrap();
    assert!((z_of(&doc, b) - 19.0).abs() < 1e-9, "B sits 5 mm above A's 14 mm top");
    assert_eq!(doc.configurations_for(a).unwrap(), ["Default", "Tall"]);
    assert_eq!(doc.configuration_of(a).unwrap(), None);

    // A name the part does not have is refused, with the ones it has, and nothing changes.
    let (depth, revision) = (doc.undo_depth(), doc.assembly().semantic_hash());
    let refused = doc.set_configuration(a, Some("Short")).unwrap_err().to_string();
    assert!(refused.contains("Default, Tall"), "{refused}");
    assert_eq!((doc.undo_depth(), doc.assembly().semantic_hash()), (depth, revision));

    // Tall: A shows 28 mm, and the mate reads the exact Tall body, so B rises with it.
    doc.set_configuration(a, Some("Tall")).unwrap();
    doc.finish_loading();
    assert_eq!(doc.undo_depth(), depth + 1, "one undo step");
    assert_eq!(doc.configuration_of(a).unwrap().as_deref(), Some("Tall"));
    assert!((height(&doc, &component_path(a)) - 28.0).abs() < 1e-6);
    assert!((height(&doc, &component_path(twin)) - 14.0).abs() < 1e-6, "the other placement keeps its own");
    assert!((z_of(&doc, b) - 33.0).abs() < 1e-9, "B sits 5 mm above A's 28 mm top");
    assert_eq!(doc.solver().remaining_dof, 6, "A and B solved; the twin floats");

    // Undo and redo walk the change.
    doc.undo();
    doc.finish_loading();
    assert_eq!(doc.configuration_of(a).unwrap(), None);
    assert!((z_of(&doc, b) - 19.0).abs() < 1e-9);
    assert!((height(&doc, &component_path(a)) - 14.0).abs() < 1e-6);
    doc.redo();
    doc.finish_loading();
    assert!((z_of(&doc, b) - 33.0).abs() < 1e-9);

    // Save and reopen: the choice comes back, and the display copies of both shapes.
    doc.save(None).unwrap();
    let mut back = AssemblyDocument::open(&root, options()).unwrap();
    back.finish_loading();
    assert_eq!(back.assembly(), doc.assembly());
    assert_eq!(back.configuration_of(a).unwrap().as_deref(), Some("Tall"));
    assert!((height(&back, &component_path(a)) - 28.0).abs() < 1e-6);
    assert!((height(&back, &component_path(twin)) - 14.0).abs() < 1e-6);
    assert_eq!(back.solver().remaining_dof, 6);

    // A later feature on top: the twin goes Tall as well and a mate stacks it on A.
    back.set_configuration(twin, Some("Tall")).unwrap();
    back.finish_loading();
    assert!((height(&back, &component_path(twin)) - 28.0).abs() < 1e-6);
    let twin_bottom = face(twin, GeneratorChoice::StartCap, None);
    back.mate_distance("T", &face(a, GeneratorChoice::EndCap, None), &twin_bottom, "0 mm", Alignment::Opposed, false)
        .unwrap();
    assert!((z_of(&back, twin) - 28.0).abs() < 1e-9, "the twin stands on A's Tall top");

    // Back to the saved configuration.
    back.set_configuration(a, None).unwrap();
    back.finish_loading();
    assert!((z_of(&back, b) - 19.0).abs() < 1e-9);
    assert!((z_of(&back, twin) - 14.0).abs() < 1e-9);
}

/// B is fixed and A floats on mates to it: A's taller configuration is solved with B held
/// where it is, and with both fixed the change back is refused and nothing moves.
#[test]
fn a_change_of_configuration_is_solved_with_the_fixed_parts_held() {
    let dir = folder("fixed");
    let (a_file, b_file, root) = (dir.join("a.dwprt"), dir.join("b.dwprt"), dir.join("rig.dwasm"));
    new_block_a(&a_file);
    block(20.0, 10.0, 6.0).save(&b_file).unwrap();
    let mut doc = AssemblyDocument::new_with("Rig", options());
    doc.save(Some(&root)).unwrap();
    let a = doc.insert(reference(&root, &a_file), Placement::IDENTITY).unwrap();
    doc.set_fixed(&[a], false).unwrap();
    let b = doc.insert(reference(&root, &b_file), Placement::translation(DVec3::new(10.0, 10.0, 30.0))).unwrap();
    doc.set_fixed(&[b], true).unwrap();
    doc.finish_loading();
    for (name, n) in [("X", [1.0, 0.0, 0.0]), ("Y", [0.0, 1.0, 0.0])] {
        let side = GeneratorChoice::Side;
        doc.mate_coincident(name, &face(a, side, Some(n)), &face(b, side, Some(n)), Alignment::Aligned, false).unwrap();
    }
    let (top, bottom) = (face(a, GeneratorChoice::EndCap, None), face(b, GeneratorChoice::StartCap, None));
    doc.mate_distance("Z", &top, &bottom, "5 mm", Alignment::Opposed, false).unwrap();
    let held = doc.assembly().component(b).unwrap().placement;

    doc.set_configuration(a, Some("Tall")).unwrap();
    doc.finish_loading();
    assert!((z_of(&doc, a) + 3.0).abs() < 1e-9, "A's Tall top stays 5 mm under B: {}", z_of(&doc, a));
    assert_eq!(doc.assembly().component(b).unwrap().placement, held);

    doc.set_fixed(&[a], true).unwrap();
    let (depth, revision) = (doc.undo_depth(), doc.assembly().semantic_hash());
    let refused = doc.set_configuration(a, None).unwrap_err().to_string();
    assert!(refused.contains('Z'), "{refused}");
    assert_eq!((doc.undo_depth(), doc.assembly().semantic_hash()), (depth, revision));
    assert_eq!(doc.solver().remaining_dof, 0);
}

#[test]
fn a_sub_assembly_is_placed_in_the_configuration_the_assembly_above_names() {
    let dir = folder("sub");
    let (b_file, sub_file, root) = (dir.join("b.dwprt"), dir.join("sub.dwasm"), dir.join("top.dwasm"));
    block(20.0, 10.0, 6.0).save(&b_file).unwrap();

    // The sub-assembly: B at its origin in Default, 50 mm up in Raised; saved in Default.
    let mut sub = AssemblyDocument::new_with("Sub", options());
    sub.save(Some(&sub_file)).unwrap();
    let inner = sub.insert(reference(&sub_file, &b_file), Placement::IDENTITY).unwrap();
    sub.set_fixed(&[inner], false).unwrap();
    sub.finish_loading();
    let raised = sub.add_configuration("Raised").unwrap();
    sub.activate_configuration(raised).unwrap();
    sub.move_to(&[(component_path(inner), Placement::translation(DVec3::new(0.0, 0.0, 50.0)))]).unwrap();
    let default = sub.configuration_id("Default").unwrap();
    sub.activate_configuration(default).unwrap();
    sub.save(None).unwrap();

    let mut top = AssemblyDocument::new_with("Top", options());
    top.save(Some(&root)).unwrap();
    let low = top.insert(reference(&root, &sub_file), Placement::IDENTITY).unwrap();
    let high = top.insert(reference(&root, &sub_file), Placement::translation(DVec3::new(100.0, 0.0, 0.0))).unwrap();
    top.finish_loading();
    assert_eq!(top.configurations_for(high).unwrap(), ["Default", "Raised"]);
    let inside = |c: ComponentId| component_path(c).child(component_path(inner).steps()[0]);
    let shown_z = |doc: &AssemblyDocument, c: ComponentId| {
        let row = doc.table().find(&inside(c)).unwrap();
        doc.table().world(row).translation.z
    };
    assert!(shown_z(&top, high).abs() < 1e-9);
    assert!(top.set_configuration(high, Some("Lowered")).unwrap_err().to_string().contains("Default, Raised"));

    top.set_configuration(high, Some("Raised")).unwrap();
    top.finish_loading();
    assert!((shown_z(&top, high) - 50.0).abs() < 1e-9, "Raised puts B 50 mm up");
    assert!(shown_z(&top, low).abs() < 1e-9, "the other placement keeps the saved configuration");

    // Save and reopen: the file keeps one copy of the sub-assembly, and both placements.
    top.save(None).unwrap();
    let mut back = AssemblyDocument::open(&root, options()).unwrap();
    back.finish_loading();
    assert_eq!(back.configuration_of(high).unwrap().as_deref(), Some("Raised"));
    assert!((shown_z(&back, high) - 50.0).abs() < 1e-9);
    assert!(shown_z(&back, low).abs() < 1e-9);

    // A later change on top: the low placement takes Raised too, then undo puts it back.
    back.set_configuration(low, Some("Raised")).unwrap();
    back.finish_loading();
    assert!((shown_z(&back, low) - 50.0).abs() < 1e-9);
    back.undo();
    back.finish_loading();
    assert!(shown_z(&back, low).abs() < 1e-9);
}

/// A 20 x 20 block, 10 mm tall with a 4 x 4 x 2 pocket in its bottom face in Default, and
/// in each of `more` as tall as that says without the pocket.
fn pocketed(path: &Path, more: &[(&str, &str)]) {
    let mut doc = block(20.0, 20.0, 10.0);
    let add = |doc: &mut Document, kind| {
        let kind = Command::AddFeature { kind, name: None, position: None, via_assistant: false };
        doc.execute(kind).unwrap().created.unwrap()
    };
    let mut sketch = Sketch::new();
    sketch.rectangle(P2::new(0.0, 0.0), 4.0, 4.0).unwrap();
    solve(&mut sketch, None, true);
    let plane = SketchPlane::Datum { datum: DatumPlane::Top, offset: 0.0 };
    let s = add(&mut doc, FeatureKind::Sketch(SketchFeature { plane, sketch }));
    let cut = add(
        &mut doc,
        FeatureKind::Extrude(ExtrudeFeature {
            profile: ProfileSource::Sketch { feature: s },
            operation: ExtrudeOp::Cut,
            end: EndCondition::Blind { depth: 2.0 },
            reverse: false,
            options: Default::default(),
        }),
    );
    let table = doc.values_table();
    let mut names = table.groups.iter().flat_map(|g| &g.rows).map(|r| r.name.clone());
    let depth = names.find(|n| n.starts_with("Boss") && n.ends_with(".Depth")).unwrap();
    for (name, tall) in more {
        doc.execute(Command::AddConfiguration { name: (*name).into() }).unwrap();
        let value = Command::SetValueCell {
            configuration: (*name).into(),
            name: depth.clone(),
            expression: Some((*tall).into()),
        };
        doc.execute(value).unwrap();
        let edit = Edit::Suppress { configuration: (*name).into(), feature: cut, suppressed: Some(true) };
        doc.execute(Command::EditParameters { edit }).unwrap();
    }
    doc.save(path).unwrap();
}

/// A block placed once, in an assembly saved at `rig.dwasm`.
fn rig_of(dir: &Path, part: &Path) -> (AssemblyDocument, PathBuf, ComponentId) {
    let root = dir.join("rig.dwasm");
    let mut doc = AssemblyDocument::new_with("Rig", options());
    doc.save(Some(&root)).unwrap();
    let c = doc.insert(reference(&root, part), Placement::IDENTITY).unwrap();
    // The first component starts fixed, and these tests move it.
    doc.set_fixed(&[c], false).unwrap();
    doc.finish_loading();
    (doc, root, c)
}

fn shown_height(doc: &mut AssemblyDocument, c: ComponentId) -> f64 {
    doc.finish_loading();
    (height(doc, &component_path(c)) * 1000.0).round() / 1000.0
}

fn waiting(doc: &AssemblyDocument) -> usize {
    doc.assembly().unresolved_mates.len()
}

#[test]
fn unsuppressing_solves_the_mates_left_aside() {
    let dir = folder("unsuppress");
    let (a_file, b_file) = (dir.join("a.dwprt"), dir.join("b.dwprt"));
    new_block_a(&a_file);
    block(20.0, 10.0, 6.0).save(&b_file).unwrap();
    let (mut doc, root, a) = rig_of(&dir, &a_file);
    let b = doc.insert(reference(&root, &b_file), Placement::translation(DVec3::new(0.0, 0.0, 30.0))).unwrap();
    doc.finish_loading();
    doc.mate_origin("O", a, true, false).unwrap();
    let (top, bottom) = (face(a, GeneratorChoice::EndCap, None), face(b, GeneratorChoice::StartCap, None));
    doc.mate_distance("Z", &top, &bottom, "5 mm", Alignment::Opposed, false).unwrap();

    doc.set_suppressed(&[component_path(b)], true).unwrap();
    doc.set_configuration(a, Some("Tall")).unwrap();
    assert!((z_of(&doc, b) - 19.0).abs() < 1e-9, "a suppressed part is left where it is");
    let depth = doc.undo_depth();
    doc.set_suppressed(&[component_path(b)], false).unwrap();
    assert!((z_of(&doc, b) - 33.0).abs() < 1e-9, "5 mm above A's 28 mm top");
    assert_eq!(doc.undo_depth(), depth + 1, "one undo step");
    assert!(doc.undo());
    assert!((z_of(&doc, b) - 19.0).abs() < 1e-9);
}

#[test]
fn unsuppressing_inside_a_flexible_sub_assembly_solves_its_own_mates() {
    let dir = folder("unsuppress-flexible");
    let (cube, sub_file) = (dir.join("c.dwprt"), dir.join("rig.dwasm"));
    block(10.0, 10.0, 10.0).save(&cube).unwrap();
    let (mut sub, root, a) = rig_of(&dir, &cube);
    let b = sub.insert(reference(&root, &cube), Placement::translation(DVec3::new(0.0, 0.0, 30.0))).unwrap();
    sub.finish_loading();
    let (top, bottom) = (face(a, GeneratorChoice::EndCap, None), face(b, GeneratorChoice::StartCap, None));
    sub.mate_distance("Z", &top, &bottom, "5 mm", Alignment::Opposed, false).unwrap();
    sub.save(None).unwrap();
    let above = dir.join("above");
    std::fs::create_dir_all(&above).unwrap();
    let (mut doc, _, s) = rig_of(&above, &sub_file);
    doc.set_flexible(&component_path(s), true).unwrap();
    let inside = |c: ComponentId| component_path(s).child(component_path(c).steps()[0]);
    let z = |doc: &AssemblyDocument, c: ComponentId| {
        let row = doc.table().find(&inside(c)).unwrap();
        doc.table().world(row).translation.z
    };
    doc.set_suppressed(&[inside(b)], true).unwrap();
    doc.move_to(&[(inside(a), Placement::translation(DVec3::new(0.0, 0.0, 7.0)))]).unwrap();
    assert!((z(&doc, b) - 15.0).abs() < 1e-9, "left where it was");
    doc.set_suppressed(&[inside(b)], false).unwrap();
    doc.finish_loading();
    assert!((z(&doc, b) - z(&doc, a) - 15.0).abs() < 1e-9, "5 mm above the other cube's top again");
}

#[test]
fn a_mate_is_back_only_when_both_its_ends_are() {
    let dir = folder("both-ends");
    let (p_file, pin_file, sub_file) = (dir.join("p.dwprt"), dir.join("pin.dwprt"), dir.join("rig.dwasm"));
    pocketed(&p_file, &[("Tall", "30")]);
    block(2.0, 2.0, 2.0).save(&pin_file).unwrap();
    let (mut doc, root, p) = rig_of(&dir, &p_file);
    let pin = doc.insert(reference(&root, &pin_file), Placement::IDENTITY).unwrap();
    doc.finish_loading();
    doc.mate_origin("O", p, true, false).unwrap();
    let ceiling = EndpointSelector {
        path: p.into(),
        face: FaceSelector::Generator {
            feature: "Cut-Extrude1".into(),
            generator: GeneratorChoice::EndCap,
            normal: None,
        },
    };
    let pin_top = face(pin, GeneratorChoice::EndCap, None);
    doc.mate_coincident("Pz", &ceiling, &pin_top, Alignment::Opposed, false).unwrap();
    let sound = doc.add_configuration("Sound").unwrap();
    assert_eq!(doc.set_configuration(p, Some("Tall")).unwrap().broken_mates, ["Pz"]);
    let lost = doc.add_configuration("Lost").unwrap();

    // Only the pin changes on the way into Lost, and the pocket is still not there.
    doc.set_suppressed(&[component_path(pin)], true).unwrap();
    doc.activate_configuration(lost).unwrap();
    assert_eq!(waiting(&doc), 1);
    // Unsuppressing where the pocket is gone names the mate and stops nothing else.
    doc.set_suppressed(&[component_path(pin)], true).unwrap();
    doc.set_suppressed(&[component_path(pin)], false).unwrap();
    assert_eq!(waiting(&doc), 1);
    doc.activate_configuration(sound).unwrap();
    assert_eq!(waiting(&doc), 0);

    // A new revision of the part with the face back clears the mark at Update.
    let as_it_was = std::fs::read(&p_file).unwrap();
    doc.activate_configuration(lost).unwrap();
    let mut part = Document::open(&p_file, kernel()).unwrap();
    let cut = part.features().iter().find(|f| f.name.starts_with("Cut")).unwrap().id;
    let edit = Edit::Suppress { configuration: "Tall".into(), feature: cut, suppressed: Some(false) };
    part.execute(Command::EditParameters { edit }).unwrap();
    part.save(&p_file).unwrap();
    assert_eq!(doc.rebuild().refusal, None);
    assert_eq!(waiting(&doc), 0);
    std::fs::write(&p_file, as_it_was).unwrap();
    assert!(doc.undo());

    // A sub-assembly placed in a configuration has that one's broken mates, not those of
    // the one it was saved in.
    doc.activate_configuration(lost).unwrap();
    doc.save(None).unwrap();
    let above = dir.join("above");
    std::fs::create_dir_all(&above).unwrap();
    let (mut top, _, sub) = rig_of(&above, &sub_file);
    let inside = |top: &mut AssemblyDocument| {
        top.finish_loading();
        let row = top.table().find(&component_path(sub)).unwrap();
        let definition = top.store().get(top.table().definition(row));
        definition.assembly.as_ref().unwrap().unresolved_mates.len()
    };
    assert_eq!(inside(&mut top), 1);
    top.set_configuration(sub, Some("Sound")).unwrap();
    assert_eq!(inside(&mut top), 0);
}

#[test]
fn replace_keeps_every_configuration_on_its_own_choice_or_the_saved_one() {
    let dir = folder("replace-choice");
    let (old, new) = (dir.join("old.dwprt"), dir.join("new.dwprt"));
    pocketed(&old, &[("Tall", "30"), ("Short", "6")]);
    pocketed(&new, &[("Short", "6")]);
    let (mut doc, root, c) = rig_of(&dir, &old);
    let open = doc.add_configuration("Open").unwrap();
    let default = doc.configuration_id("Default").unwrap();
    doc.activate_configuration(open).unwrap();
    doc.set_configuration(c, Some("Tall")).unwrap();
    doc.activate_configuration(default).unwrap();
    doc.set_configuration(c, Some("Short")).unwrap();

    let done = doc.replace(c, reference(&root, &new), false).unwrap();
    assert!(done.notes[0].contains("no configuration Tall"), "{:?}", done.notes);
    assert_eq!(shown_height(&mut doc, c), 6.0);
    doc.activate_configuration(open).unwrap();
    assert_eq!(shown_height(&mut doc, c), 10.0, "the one the new file was saved in, not Default's choice");
}

#[test]
fn a_missing_part_with_a_chosen_configuration_can_be_replaced() {
    let dir = folder("replace-missing");
    let (old, new) = (dir.join("old.dwprt"), dir.join("new.dwprt"));
    pocketed(&old, &[("Tall", "30")]);
    block(20.0, 20.0, 12.0).save(&new).unwrap();
    let (mut doc, root, c) = rig_of(&dir, &old);
    doc.set_configuration(c, Some("Tall")).unwrap();
    doc.save(None).unwrap();
    std::fs::remove_file(&old).unwrap();

    let mut back = AssemblyDocument::open(&root, options()).unwrap();
    let done = back.replace(c, reference(&root, &new), false).unwrap();
    assert!(done.notes[0].contains("old file cannot be read"), "{:?}", done.notes);
    assert_eq!(shown_height(&mut back, c), 12.0);
}

#[test]
fn a_configuration_whose_part_configuration_was_deleted_can_still_be_shown() {
    let dir = folder("deleted-choice");
    let part = dir.join("p.dwprt");
    pocketed(&part, &[("Tall", "30")]);
    let (mut doc, _, c) = rig_of(&dir, &part);
    let open = doc.add_configuration("Open").unwrap();
    let default = doc.configuration_id("Default").unwrap();
    doc.activate_configuration(open).unwrap();
    doc.set_configuration(c, Some("Tall")).unwrap();
    doc.move_to(&[(component_path(c), Placement::translation(DVec3::new(50.0, 0.0, 0.0)))]).unwrap();
    doc.activate_configuration(default).unwrap();

    let mut edited = Document::open(&part, kernel()).unwrap();
    let edit = Edit::Delete { configuration: "Tall".into() };
    edited.execute(Command::EditParameters { edit }).unwrap();
    edited.save(&part).unwrap();
    assert_eq!(doc.rebuild().refusal, None);

    let done = doc.activate_configuration(open).unwrap();
    assert!(done.notes[0].contains("no longer has the configuration"), "{:?}", done.notes);
    assert_eq!(shown_height(&mut doc, c), 10.0);
    let moved = doc.assembly().component(c).unwrap().placement.translation.x;
    assert_eq!(moved, 50.0, "the rest of the configuration holds");
}

#[test]
fn a_sub_assembly_switched_and_switched_back_stays_one_row_of_the_bill() {
    let dir = folder("one-row");
    let (cube, sub_file) = (dir.join("cube.dwprt"), dir.join("rig.dwasm"));
    block(10.0, 10.0, 10.0).save(&cube).unwrap();
    let (mut sub, _, _) = rig_of(&dir, &cube);
    sub.add_configuration("Open").unwrap();
    sub.save(None).unwrap();
    let above = dir.join("above");
    std::fs::create_dir_all(&above).unwrap();
    let (mut top, root, one) = rig_of(&above, &sub_file);
    top.insert(reference(&root, &sub_file), Placement::translation(DVec3::new(100.0, 0.0, 0.0))).unwrap();
    top.finish_loading();
    let rows = |top: &mut AssemblyDocument| {
        top.finish_loading();
        top.bom(BomView::Top).lines.iter().map(|l| l.quantity).collect::<Vec<_>>()
    };
    assert_eq!(rows(&mut top), [2]);
    top.set_configuration(one, Some("Open")).unwrap();
    assert_eq!(rows(&mut top), [1, 1]);
    top.set_configuration(one, Some("Default")).unwrap();
    assert_eq!(rows(&mut top), [2]);
    // And one part of an exported file.
    top.finish_loading();
    let step = write_step(&mut top, &KernelSource::new(kernel())).unwrap();
    assert_eq!((step.parts, step.occurrences), (1, 2));
}

#[test]
fn a_part_file_put_back_shows_its_configurations_after_update() {
    let dir = folder("put-back");
    let part = dir.join("p.dwprt");
    pocketed(&part, &[("Tall", "30")]);
    let (mut doc, root, c) = rig_of(&dir, &part);
    doc.save(None).unwrap();
    drop(doc);
    let bytes = std::fs::read(&part).unwrap();
    std::fs::remove_file(&part).unwrap();
    let mut back = AssemblyDocument::open(&root, options()).unwrap();
    let names = |doc: &mut AssemblyDocument| {
        doc.finish_loading();
        let row = doc.table().find(&component_path(c)).unwrap();
        let definition = doc.table().definition(row);
        doc.shown_configuration(definition).map(|s| s.choices.clone())
    };
    assert_eq!(names(&mut back), None);
    std::fs::write(&part, bytes).unwrap();
    back.rebuild();
    assert_eq!(names(&mut back), Some(vec!["Default".to_owned(), "Tall".to_owned()]));
}

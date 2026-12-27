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
    Alignment, AssemblyDocument, BomView, CheckRequest, ComponentId, EndpointSelector, FaceSelector, GeneratorChoice,
    KernelSource, MateEdit, OccurrencePath, OpenOptions, Placement, RefusalCode, SolverState, Unsettled,
    component_path, write_step,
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

/// The path of the components `steps`, each inside the one before.
fn nested(steps: &[ComponentId]) -> OccurrencePath {
    steps.iter().fold(OccurrencePath::root(), |path, c| path.child(component_path(*c).steps()[0]))
}

fn world(doc: &mut AssemblyDocument, steps: &[ComponentId]) -> DVec3 {
    doc.finish_loading();
    let row = doc.table().find(&nested(steps)).unwrap();
    doc.table().world(row).translation
}

fn near(a: DVec3, b: [f64; 3]) {
    assert!(a.distance(DVec3::from_array(b)) < 1e-7, "{a} is not {b:?}");
}

fn unsettled(doc: &AssemblyDocument) -> Vec<Unsettled> {
    doc.store().iter().filter_map(|(_, d)| d.unsettled.clone()).collect()
}

fn set_height(path: &Path, depth: f64) {
    let mut part = Document::open(path, kernel()).unwrap();
    let id = part.features()[1].id;
    let FeatureKind::Extrude(mut extrude) = part.feature(id).unwrap().kind.clone() else { panic!("an extrusion") };
    extrude.end = EndCondition::Blind { depth };
    part.execute(Command::EditFeature { id, kind: FeatureKind::Extrude(extrude) }).unwrap();
    part.save(path).unwrap();
}

/// A sub-assembly's configuration was left before a mate was added and before a part changed.
/// Two assemblies up, it shows what activating it now would: without the files too, once
/// worked out, and saying so when a part it needs was never read.
#[test]
fn a_configuration_left_long_ago_is_worked_out_from_the_parts() {
    let dir = folder("left-long-ago");
    let (a_file, b_file, sub_file) = (dir.join("a.dwprt"), dir.join("b.dwprt"), dir.join("rig.dwasm"));
    block(40.0, 30.0, 14.0).save(&a_file).unwrap();
    block(20.0, 10.0, 6.0).save(&b_file).unwrap();
    let (mut sub, root, a) = rig_of(&dir, &a_file);
    let b = sub.insert(reference(&root, &b_file), Placement::translation(DVec3::new(0.0, 0.0, 30.0))).unwrap();
    sub.finish_loading();
    let raised = sub.add_configuration("Raised").unwrap();
    sub.activate_configuration(raised).unwrap();
    sub.move_to(&[(component_path(b), Placement::translation(DVec3::new(3.0, 0.0, 77.0)))]).unwrap();
    sub.activate_configuration(sub.configuration_id("Default").unwrap()).unwrap();
    sub.mate_origin("O", a, true, false).unwrap();
    let (top_face, bottom) = (face(a, GeneratorChoice::EndCap, None), face(b, GeneratorChoice::StartCap, None));
    sub.mate_distance("Z", &top_face, &bottom, "5 mm", Alignment::Opposed, false).unwrap();
    sub.save(None).unwrap();

    // The middle assembly shows it in Raised only in a configuration of its own, Up.
    let (middle_dir, top_dir) = (dir.join("middle"), dir.join("middle/top"));
    std::fs::create_dir_all(&top_dir).unwrap();
    let (mut middle, middle_file, s) = rig_of(&middle_dir, &sub_file);
    middle.set_configuration(s, Some("Raised")).unwrap();
    near(world(&mut middle, &[s, b]), [3.0, 0.0, 19.0]);
    middle.set_flexible(&component_path(s), true).unwrap();
    middle.set_flexible(&component_path(s), false).unwrap();
    middle.add_configuration("Up").unwrap();
    middle.set_configuration(s, None).unwrap();
    middle.save(None).unwrap();
    let (mut top, top_file, m) = rig_of(&top_dir, &middle_file);
    near(world(&mut top, &[m, s, b]), [0.0, 0.0, 19.0]);
    top.set_configuration(m, Some("Up")).unwrap();
    near(world(&mut top, &[m, s, b]), [3.0, 0.0, 19.0]);

    // A taller part, updated all the way up from the configuration each file is saved in.
    set_height(&a_file, 20.0);
    for file in [&sub_file, &middle_file] {
        let mut doc = AssemblyDocument::open(file, options()).unwrap();
        assert_eq!(doc.rebuild().refusal, None);
        doc.save(None).unwrap();
    }
    assert_eq!(top.rebuild().refusal, None);
    near(world(&mut top, &[m, s, b]), [3.0, 0.0, 25.0]);
    top.save(None).unwrap();

    let [a_bytes, b_bytes] = [&a_file, &b_file].map(|file| std::fs::read(file).unwrap());
    std::fs::remove_file(&a_file).unwrap();
    // Placed for the first time without the part it follows from.
    let late_dir = dir.join("late");
    std::fs::create_dir_all(&late_dir).unwrap();
    let (mut late, _, l) = rig_of(&late_dir, &sub_file);
    let said = late.set_configuration(l, Some("Raised")).unwrap().messages();
    assert!(
        said[0].contains("rig in configuration Raised") && said[0].contains("because a cannot be read"),
        "{said:?}"
    );
    near(world(&mut late, &[l, b]), [3.0, 0.0, 77.0]);
    assert!(matches!(unsettled(&late)[..], [Unsettled::Unread(_)]));
    let check = late.check_interference(&CheckRequest::default()).unwrap_err();
    assert!(check.message.contains("where its parts sit is not certain"), "{}", check.message);
    late.save(None).unwrap();

    // What was worked out before needs none of the files.
    for file in [&b_file, &middle_file] {
        std::fs::remove_file(file).unwrap();
    }
    let mut back = AssemblyDocument::open(&top_file, options()).unwrap();
    near(world(&mut back, &[m, s, b]), [3.0, 0.0, 25.0]);
    assert_eq!((unsettled(&back), back.parts_rebuilt_for_proofs()), (vec![], 0));

    // With the part back, Update puts the late one right.
    std::fs::write(&a_file, a_bytes).unwrap();
    std::fs::write(&b_file, b_bytes).unwrap();
    assert_eq!(late.rebuild().refusal, None);
    assert!(unsettled(&late).is_empty(), "{:?}", unsettled(&late));
    near(world(&mut late, &[l, b]), [3.0, 0.0, 25.0]);
}

/// A configuration whose mates cannot hold now is refused where it is chosen, by its mates, and
/// an assembly that shows it already opens and says so.
#[test]
fn a_configuration_whose_mates_cannot_hold_now_says_so() {
    let dir = folder("cannot-hold");
    let (cube, sub_file) = (dir.join("c.dwprt"), dir.join("rig.dwasm"));
    block(10.0, 10.0, 10.0).save(&cube).unwrap();
    let (mut sub, root, a) = rig_of(&dir, &cube);
    let b = sub.insert(reference(&root, &cube), Placement::translation(DVec3::new(0.0, 0.0, 30.0))).unwrap();
    sub.finish_loading();
    let apart = sub.add_configuration("Apart").unwrap();
    sub.save(None).unwrap();
    let above = dir.join("above");
    std::fs::create_dir_all(&above).unwrap();
    let (mut top, top_file, s) = rig_of(&above, &sub_file);
    top.set_configuration(s, Some("Apart")).unwrap();
    top.save(None).unwrap();

    // Both fixed 30 mm apart in Apart, and in Default where a mate holds them together.
    let (high, low) = (face(a, GeneratorChoice::EndCap, None), face(b, GeneratorChoice::StartCap, None));
    sub.mate_distance("Z", &high, &low, "5 mm", Alignment::Opposed, false).unwrap();
    sub.set_fixed(&[a, b], true).unwrap();
    assert!(sub.activate_configuration(apart).is_err());
    sub.save(None).unwrap();
    assert_eq!(top.rebuild().refusal, None);
    assert!(matches!(&unsettled(&top)[..], [Unsettled::Refused(why)] if why.contains('Z')), "{:?}", unsettled(&top));
    near(world(&mut top, &[s, b]), [0.0, 0.0, 30.0]);
    top.save(None).unwrap();
    let back = AssemblyDocument::open(&top_file, options()).unwrap();
    assert_eq!(unsettled(&back).len(), 1);
    top.set_configuration(s, None).unwrap();
    assert!(top.set_configuration(s, Some("Apart")).unwrap_err().to_string().contains('Z'));
}

/// The part two others are mated to is gone, inside a flexible sub-assembly. Everything else
/// solves, what is mated to it goes with it, and only a mate that would have to read it refuses.
#[test]
fn mates_solve_beside_a_part_that_cannot_be_read() {
    let dir = folder("beside-missing");
    let [a_file, b_file, m_file] = ["a", "b", "m"].map(|n| dir.join(format!("{n}.dwprt")));
    block(40.0, 30.0, 14.0).save(&a_file).unwrap();
    block(20.0, 10.0, 6.0).save(&b_file).unwrap();
    block(12.7, 12.7, 3.3).save(&m_file).unwrap();
    let sub_dir = dir.join("sub");
    std::fs::create_dir_all(&sub_dir).unwrap();
    let (mut sub, sub_file, m) = rig_of(&sub_dir, &m_file);
    let c = sub.insert(reference(&sub_file, &b_file), Placement::translation(DVec3::new(0.1, 0.3, 30.0))).unwrap();
    sub.finish_loading();
    let on = |a: ComponentId, b: ComponentId| {
        (face(a, GeneratorChoice::EndCap, None), face(b, GeneratorChoice::StartCap, None))
    };
    let (high, low) = on(m, c);
    sub.mate_distance("Lid", &high, &low, "4.1 mm", Alignment::Opposed, false).unwrap();
    sub.save(None).unwrap();

    let (mut doc, root, a) = rig_of(&dir, &a_file);
    let b = doc.insert(reference(&root, &b_file), Placement::translation(DVec3::new(0.0, 0.0, 30.0))).unwrap();
    let s = doc.insert(reference(&root, &sub_file), Placement::translation(DVec3::new(100.1, 0.0, 0.0))).unwrap();
    doc.finish_loading();
    doc.mate_origin("O", a, true, false).unwrap();
    let (high, low) = on(a, b);
    doc.mate_distance("Z", &high, &low, "5 mm", Alignment::Opposed, false).unwrap();
    doc.set_flexible(&component_path(s), true).unwrap();
    doc.save(None).unwrap();
    let m_bytes = std::fs::read(&m_file).unwrap();
    let edit = |name: &str, text: &str| [(name.to_owned(), MateEdit::Distance(text.into()))];

    // Gone, and moved on to a revision that is not the one placed: neither can be read.
    std::fs::remove_file(&m_file).unwrap();
    for (n, gap) in [9.0, 11.0].into_iter().enumerate() {
        let mut doc = AssemblyDocument::open(&root, options()).unwrap();
        let apart = world(&mut doc, &[s, c]) - world(&mut doc, &[s, m]);
        doc.edit_mates(&edit("Z", &format!("{gap} mm"))).unwrap();
        near(world(&mut doc, &[b]), [0.0, 0.0, 14.0 + gap]);
        let solver = doc.solver();
        assert_ne!(solver.state, SolverState::Error, "{solver:?}");
        assert!(solver.diagnostics[0].starts_with("m cannot be read, so Lid"), "{solver:?}");
        doc.set_suppressed(&[component_path(b)], true).unwrap();
        doc.set_suppressed(&[component_path(b)], false).unwrap();

        // A mate from outside brings the lid, and what it lies on comes with it.
        let side = |path: OccurrencePath| EndpointSelector {
            path,
            face: face(b, GeneratorChoice::Side, Some([0.0, 1.0, 0.0])).face,
        };
        doc.set_fixed(&[a, b], true).unwrap();
        doc.mate_distance("Y", &side(nested(&[b])), &side(nested(&[s, c])), "7.3 mm", Alignment::Aligned, false)
            .unwrap();
        assert!((world(&mut doc, &[s, c]).y - 7.3).abs() < 1e-7);
        near(world(&mut doc, &[s, c]) - world(&mut doc, &[s, m]), apart.to_array());
        // It cannot be mated itself.
        let refused = doc.mate_distance("M", &on(a, b).0, &side(nested(&[s, m])), "1 mm", Alignment::Aligned, false);
        assert_eq!(refused.unwrap_err().code, RefusalCode::ProofUnavailable);

        // In its own assembly the mate on it cannot ask anything new, and says which it is.
        let mut own = AssemblyDocument::open(&sub_file, options()).unwrap();
        own.finish_loading();
        let before = own.assembly().clone();
        let refused = own.edit_mates(&edit("Lid", "8 mm")).unwrap_err();
        assert_eq!((refused.code, &refused.mates[..]), (RefusalCode::ProofUnavailable, &["Lid".to_owned()][..]));
        assert_eq!(own.assembly(), &before);
        if n == 0 {
            std::fs::write(&m_file, &m_bytes).unwrap();
            set_height(&m_file, 6.0);
        }
    }

    // Moved and renamed, it is found and read again.
    std::fs::remove_file(&m_file).unwrap();
    std::fs::write(dir.join("renamed.dwprt"), &m_bytes).unwrap();
    let mut own = AssemblyDocument::open(&sub_file, OpenOptions { search: vec![dir.clone()], ..options() }).unwrap();
    own.edit_mates(&edit("Lid", "8 mm")).unwrap();
    let gap = world(&mut own, &[c]).z - world(&mut own, &[m]).z;
    assert!((gap - 11.3).abs() < 1e-7, "{gap}");
}

/// Block A with B 77 mm up in configuration Raised, which was left before mate Z put B 5 mm above
/// A, at z = 19. Saved in Default as `rig.dwasm`.
fn raised_rig(dir: &Path) -> (PathBuf, PathBuf, ComponentId) {
    let (a_file, b_file) = (dir.join("a.dwprt"), dir.join("b.dwprt"));
    block(40.0, 30.0, 14.0).save(&a_file).unwrap();
    block(20.0, 10.0, 6.0).save(&b_file).unwrap();
    let (mut sub, sub_file, a) = rig_of(dir, &a_file);
    let b = sub.insert(reference(&sub_file, &b_file), Placement::translation(DVec3::new(0.0, 0.0, 30.0))).unwrap();
    sub.finish_loading();
    let raised = sub.add_configuration("Raised").unwrap();
    sub.activate_configuration(raised).unwrap();
    sub.move_to(&[(component_path(b), Placement::translation(DVec3::new(0.0, 0.0, 77.0)))]).unwrap();
    sub.activate_configuration(sub.configuration_id("Default").unwrap()).unwrap();
    sub.mate_origin("O", a, true, false).unwrap();
    let (high, low) = (face(a, GeneratorChoice::EndCap, None), face(b, GeneratorChoice::StartCap, None));
    sub.mate_distance("Z", &high, &low, "5 mm", Alignment::Opposed, false).unwrap();
    sub.save(None).unwrap();
    (sub_file, a_file, b)
}

fn beside(dir: &Path, name: &str) -> PathBuf {
    let folder = dir.join(name);
    std::fs::create_dir_all(&folder).unwrap();
    folder
}

/// A cap stands 2 mm above B, which showed at z = 77 while A was missing. With A back B is at 19,
/// and the cap follows: on opening, two assemblies up, at Update and after Undo, and it stays so
/// in a file opened without the parts.
#[test]
fn mates_on_a_sub_assembly_follow_its_parts_when_they_are_worked_out_later() {
    let dir = folder("later");
    let (rig, a_file, b) = raised_rig(&dir);
    let cap_file = dir.join("cap.dwprt");
    block(8.0, 8.0, 3.0).save(&cap_file).unwrap();
    let a_bytes = std::fs::read(&a_file).unwrap();
    std::fs::remove_file(&a_file).unwrap();
    let (mut middle, middle_file, s) = rig_of(&beside(&dir, "middle"), &rig);
    middle.set_configuration(s, Some("Raised")).unwrap();
    let cap = reference(&middle_file, &cap_file);
    let k = middle.insert(cap, Placement::translation(DVec3::new(0.0, 0.0, 120.0))).unwrap();
    middle.finish_loading();
    middle.set_fixed(&[s], true).unwrap();
    let on_b = EndpointSelector { path: nested(&[s, b]), face: face(b, GeneratorChoice::EndCap, None).face };
    let under = face(k, GeneratorChoice::StartCap, None);
    middle.mate_distance("T", &on_b, &under, "2 mm", Alignment::Opposed, false).unwrap();
    near(world(&mut middle, &[k]), [0.0, 0.0, 85.0]);
    middle.save(None).unwrap();
    let (mut top, top_file, m) = rig_of(&beside(&dir, "top"), &middle_file);
    top.save(None).unwrap();
    std::fs::write(&a_file, a_bytes).unwrap();

    // Opened again: here, and one above, whose own file knows nothing of it.
    let mut back = AssemblyDocument::open(&middle_file, options()).unwrap();
    near(world(&mut back, &[s, b]), [0.0, 0.0, 19.0]);
    near(world(&mut back, &[k]), [0.0, 0.0, 27.0]);
    assert!(back.settled_on_open() && back.is_dirty() && back.undo_depth() == 0);
    let mut above = AssemblyDocument::open(&top_file, options()).unwrap();
    near(world(&mut above, &[m, k]), [0.0, 0.0, 27.0]);
    above.save(None).unwrap();

    // Open all the while: Update puts it right, and undoing that does not put the cap in the air.
    for (doc, path) in [(&mut middle, vec![k]), (&mut top, vec![m, k])] {
        assert_eq!(doc.rebuild().refusal, None);
        near(world(doc, &path), [0.0, 0.0, 27.0]);
        assert!(doc.undo());
        near(world(doc, &path), [0.0, 0.0, 27.0]);
        assert!(doc.redo());
        near(world(doc, &path), [0.0, 0.0, 27.0]);
        assert_eq!((doc.rebuild().refusal, doc.doubts()), (None, vec![]));
    }

    // Saved so, it opens as it is without a part to read.
    back.save(None).unwrap();
    std::fs::remove_dir_all(dir.join("middle")).ok();
    for file in [&a_file, &cap_file, &rig] {
        std::fs::remove_file(file).unwrap();
    }
    let mut alone = AssemblyDocument::open(&top_file, options()).unwrap();
    near(world(&mut alone, &[m, k]), [0.0, 0.0, 27.0]);
    assert_eq!((alone.settled_on_open(), alone.parts_rebuilt_for_proofs(), alone.doubts()), (false, 0, vec![]));
}

/// The mates of the assembly above cannot hold where the sub-assembly has its parts now: it opens
/// with its parts where they were, says so, and goes on saying so once saved.
#[test]
fn mates_that_cannot_follow_a_sub_assembly_are_named() {
    let dir = folder("cannot-follow");
    let (rig, a_file, b) = raised_rig(&dir);
    let a_bytes = std::fs::read(&a_file).unwrap();
    std::fs::remove_file(&a_file).unwrap();
    let (mut top, top_file, s) = rig_of(&beside(&dir, "top"), &rig);
    top.set_configuration(s, Some("Raised")).unwrap();
    let cap = reference(&top_file, &dir.join("b.dwprt"));
    let k = top.insert(cap, Placement::translation(DVec3::new(0.0, 0.0, 120.0))).unwrap();
    top.finish_loading();
    let on_b = EndpointSelector { path: nested(&[s, b]), face: face(b, GeneratorChoice::EndCap, None).face };
    let under = face(k, GeneratorChoice::StartCap, None);
    top.mate_distance("T", &on_b, &under, "2 mm", Alignment::Opposed, false).unwrap();
    top.set_fixed(&[s, k], true).unwrap();
    top.save(None).unwrap();
    std::fs::write(&a_file, a_bytes).unwrap();
    for _ in 0..2 {
        let mut back = AssemblyDocument::open(&top_file, options()).unwrap();
        near(world(&mut back, &[s, b]), [0.0, 0.0, 19.0]);
        assert_eq!(back.solver().state, SolverState::Error);
        assert!(back.doubts()[0].1.contains('T'), "{:?}", back.doubts());
        assert!(back.rebuild().refusal.unwrap().contains('T'));
        back.save(None).unwrap();
    }
}

/// A part that is missing keeps only what depends on it: the rest of the configuration is worked
/// out, here and an assembly further up, and all that reads the places says it is not certain.
#[test]
fn an_unrelated_missing_part_leaves_the_rest_worked_out() {
    let dir = folder("unrelated");
    let (rig, _, b) = raised_rig(&dir);
    let [c_file, d_file] = ["c", "d"].map(|n| dir.join(format!("{n}.dwprt")));
    block(12.0, 12.0, 4.0).save(&c_file).unwrap();
    block(8.0, 8.0, 3.0).save(&d_file).unwrap();
    let mut sub = AssemblyDocument::open(&rig, options()).unwrap();
    let raised = sub.configuration_id("Raised").unwrap();
    let c = sub.insert(reference(&rig, &c_file), Placement::translation(DVec3::new(90.0, 0.0, 0.0))).unwrap();
    let d = sub.insert(reference(&rig, &d_file), Placement::translation(DVec3::new(90.0, 0.0, 30.0))).unwrap();
    sub.finish_loading();
    let (high, low) = (face(c, GeneratorChoice::EndCap, None), face(d, GeneratorChoice::StartCap, None));
    sub.mate_distance("Y", &high, &low, "2 mm", Alignment::Opposed, false).unwrap();
    sub.save(None).unwrap();
    std::fs::remove_file(&d_file).unwrap();

    let mut own = AssemblyDocument::open(&rig, options()).unwrap();
    own.activate_configuration(raised).unwrap();
    near(world(&mut own, &[b]), [0.0, 0.0, 19.0]);
    let (mut middle, middle_file, s) = rig_of(&beside(&dir, "middle"), &rig);
    let said = middle.set_configuration(s, Some("Raised")).unwrap().messages();
    assert!(said[0].starts_with("d in rig in configuration Raised cannot be read"), "{said:?}");
    middle.save(None).unwrap();
    let (mut top, top_file, m) = rig_of(&beside(&dir, "top"), &middle_file);
    top.save(None).unwrap();
    let mut back = AssemblyDocument::open(&top_file, options()).unwrap();
    for (doc, path) in [(&mut middle, vec![s, b]), (&mut top, vec![m, s, b]), (&mut back, vec![m, s, b])] {
        near(world(doc, &path), [0.0, 0.0, 19.0]);
        assert!(unsettled(doc).iter().all(|u| matches!(u, Unsettled::Partly(_))), "{:?}", unsettled(doc));
        assert_eq!(doc.doubts().len(), 1);
        let step = write_step(doc, &KernelSource::new(kernel())).unwrap();
        assert!(step.notes.iter().any(|(_, why)| why.contains("d in rig")), "{:?}", step.notes);
        // The parts that are where they belong are compared, and the missing one is listed.
        let check = doc.check_interference(&CheckRequest::default()).unwrap();
        assert_eq!((check.complete, check.skipped.len()), (false, 1), "{:?}", check.skipped);
        assert!(check.pairs > 0);
        assert_eq!(check.skipped[0].path.steps().last(), component_path(d).steps().first());
    }

    // A view that reads no part files says that, and not that a file is gone.
    let old = beside(&dir, "old");
    let (placed, placed_file, p) = rig_of(&old, &rig);
    let mut truth = placed.assembly().clone();
    truth.sources[0].document.configuration = Some(soliddraft_document::ConfigurationId(raised.to_string()));
    truth.save(&placed_file, placed.id(), None, &[]).unwrap();
    let bare = AssemblyDocument::open(&placed_file, OpenOptions { display: None, ..options() }).unwrap();
    assert!(unsettled(&bare)[0].to_string().contains("does not read part files"), "{:?}", unsettled(&bare));
    assert!(bare.assembly().component(p).is_some());
}

/// What a missing part leaves uncertain is worked out once for each assembly in a chain of them,
/// not again for each one above it or for an edit, and again when Update is asked for.
#[test]
fn what_cannot_be_settled_is_worked_out_once() {
    let dir = folder("once");
    let (rig, a_file, _) = raised_rig(&dir);
    let b_file = dir.join("b.dwprt");
    let mut sub = AssemblyDocument::open(&rig, options()).unwrap();
    sub.add_configuration("Other").unwrap();
    sub.save(None).unwrap();
    std::fs::remove_file(&a_file).unwrap();
    let mut below = (rig, "Other");
    for level in 1..=4 {
        let (mut doc, file, s) = rig_of(&beside(&dir, &format!("l{level}")), &below.0);
        doc.set_configuration(s, Some(below.1)).unwrap();
        doc.save(None).unwrap();
        let fresh = options();
        let mut open = AssemblyDocument::open(&file, fresh.clone()).unwrap();
        assert_eq!((fresh.worked.attempts(), open.doubts().len()), (level, 1));
        open.insert(reference(&file, &b_file), Placement::IDENTITY).unwrap();
        open.finish_loading();
        assert_eq!(fresh.worked.attempts(), level, "an edit asks nothing again");
        open.rebuild();
        assert_eq!(fresh.worked.attempts(), 2 * level);
        doc.add_configuration("Up").unwrap();
        doc.set_configuration(s, None).unwrap();
        doc.save(None).unwrap();
        below = (file, "Up");
    }
}

/// The partner of a missing part comes back beside it: after a change of configuration, after
/// Suppress, and where the missing part was moved in between.
#[test]
fn a_suppressed_partner_of_a_missing_part_comes_back_beside_it() {
    let dir = folder("partner");
    let [m_file, c_file] = ["m", "c"].map(|n| dir.join(format!("{n}.dwprt")));
    block(40.0, 30.0, 14.0).save(&m_file).unwrap();
    block(20.0, 10.0, 6.0).save(&c_file).unwrap();
    let (mut doc, root, m) = rig_of(&dir, &m_file);
    let c = doc.insert(reference(&root, &c_file), Placement::translation(DVec3::new(0.1, 0.2, 30.0))).unwrap();
    doc.finish_loading();
    let (high, low) = (face(m, GeneratorChoice::EndCap, None), face(c, GeneratorChoice::StartCap, None));
    doc.mate_distance("Lid", &high, &low, "5 mm", Alignment::Opposed, false).unwrap();
    let no_lid = doc.add_configuration("NoLid").unwrap();
    let default = doc.configuration_id("Default").unwrap();
    doc.activate_configuration(no_lid).unwrap();
    doc.set_suppressed(&[component_path(c)], true).unwrap();
    doc.activate_configuration(default).unwrap();
    doc.save(None).unwrap();
    std::fs::remove_file(&m_file).unwrap();

    let mut back = AssemblyDocument::open(&root, options()).unwrap();
    let apart = world(&mut back, &[c]) - world(&mut back, &[m]);
    back.activate_configuration(no_lid).unwrap();
    back.activate_configuration(default).unwrap();
    near(world(&mut back, &[c]) - world(&mut back, &[m]), apart.to_array());
    back.set_suppressed(&[component_path(c)], true).unwrap();
    back.move_to(&[(component_path(m), Placement::translation(DVec3::new(7.3, 0.0, 11.0)))]).unwrap();
    back.set_suppressed(&[component_path(c)], false).unwrap();
    near(world(&mut back, &[c]) - world(&mut back, &[m]), apart.to_array());
}

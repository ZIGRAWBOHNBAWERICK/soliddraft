//! What a drag leaves when it is let go: every mate holds that held before, on whatever was dragged.
//!
//! A step of a drag solves only what the drag can move. These are the cases where that is more than
//! what was taken hold of: flexible sub-assemblies, which carry parts that mates hold from outside.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use glam::{DQuat, DVec3};
use soliddraft_assembly::{
    Alignment, AssemblyDocument, AssemblyPackage, ComponentId, EndpointSelector, FaceSelector, KernelSource,
    OccurrencePath, OpenOptions, Placement, Pull, SolverState, Step,
};
use soliddraft_document::{CacheOnlyStore, DocRef, identify_file};
use soliddraft_kernel_api::Kernel;
use soliddraft_kernel_catallax::CatallaxKernel;
use soliddraft_model::sketch::{P2, Sketch, solve::solve};
use soliddraft_model::{
    Command, DatumPlane, Document, EndCondition, ExtrudeFeature, ExtrudeOp, FeatureKind, ProfileSource, SketchFeature,
    SketchPlane,
};

fn kernel() -> Arc<dyn Kernel> {
    Arc::new(CatallaxKernel::new())
}

fn options() -> OpenOptions {
    OpenOptions {
        display: Some(Arc::new(KernelSource::new(kernel()))),
        revisions: Some(Arc::new(CacheOnlyStore::new())),
        check_freshness: true,
        ..OpenOptions::default()
    }
}

/// A block 40 x 30 x 10, centred in plan and rising from z = 0.
fn block(path: &Path) {
    let mut doc = Document::new("Block", kernel());
    let mut sketch = Sketch::new();
    sketch.rectangle(P2::new(0.0, 0.0), 40.0, 30.0).unwrap();
    solve(&mut sketch, None, true);
    let add = |doc: &mut Document, kind| {
        let made = doc.execute(Command::AddFeature { kind, name: None, position: None, via_assistant: false });
        made.unwrap().created.unwrap()
    };
    let plane = SketchPlane::Datum { datum: DatumPlane::Top, offset: 0.0 };
    let feature = add(&mut doc, FeatureKind::Sketch(SketchFeature { plane, sketch }));
    let extrude = ExtrudeFeature {
        profile: ProfileSource::Sketch { feature },
        operation: ExtrudeOp::Boss,
        end: EndCondition::Blind { depth: 10.0 },
        reverse: false,
        options: Default::default(),
    };
    add(&mut doc, FeatureKind::Extrude(extrude));
    doc.save(path).unwrap();
}

fn reference(from: &Path, to: &Path) -> DocRef {
    let id = identify_file(to).unwrap();
    let mut r = DocRef::new(id.id, id.kind, "", id.revision);
    r.set_path(from, to);
    r
}

fn top(path: &OccurrencePath) -> EndpointSelector {
    EndpointSelector { path: path.clone(), face: FaceSelector::Plane("Top plane".into()) }
}

fn right(path: &OccurrencePath) -> EndpointSelector {
    EndpointSelector { path: path.clone(), face: FaceSelector::Plane("Right plane".into()) }
}

fn at(x: f64, y: f64, z: f64) -> Placement {
    Placement::translation(DVec3::new(x, y, z))
}

fn world(doc: &AssemblyDocument, path: &OccurrencePath) -> Placement {
    doc.table().world(doc.table().find(path).unwrap())
}

/// Where `b` is in the frame of `a`.
fn between(doc: &AssemblyDocument, a: &OccurrencePath, b: &OccurrencePath) -> Placement {
    world(doc, a).inverse().compose(&world(doc, b))
}

fn same(a: &Placement, b: &Placement) -> bool {
    a.translation.distance(b.translation) < 1e-8 && a.rotation.dot(b.rotation).abs() > 1.0 - 1e-12
}

fn new_assembly(file: &Path) -> AssemblyDocument {
    let mut doc = AssemblyDocument::new_with("Assembly", options());
    doc.save(Some(file)).unwrap();
    doc
}

/// A block on the root's origin, and 40 mm above it a flexible sub-assembly of two loose blocks:
/// `inner`, and `other` 80 mm along x. With `nested` they are in a flexible sub-assembly of it.
struct Rig {
    dir: PathBuf,
    file: PathBuf,
    doc: AssemblyDocument,
    ground: OccurrencePath,
    sub: OccurrencePath,
    inner: OccurrencePath,
    other: OccurrencePath,
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn rig(name: &str, nested: bool, turned: f64) -> Rig {
    let dir = std::env::temp_dir().join(format!("soliddraft-drag-release-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let part = dir.join("block.dwprt");
    block(&part);
    let mut file = dir.join("sub.dwasm");
    let mut doc = new_assembly(&file);
    let ids = [0.0, 80.0].map(|x| doc.insert(reference(&file, &part), at(x, 0.0, 0.0)).unwrap());
    // The first one placed is fixed by itself.
    doc.set_fixed(&ids, false).unwrap();
    doc.finish_loading();
    doc.save(None).unwrap();
    let mut inside = OccurrencePath::root();
    if nested {
        let outer = dir.join("outer.dwasm");
        let mut doc = new_assembly(&outer);
        let id = doc.insert(reference(&outer, &file), Placement::IDENTITY).unwrap();
        doc.set_fixed(&[id], false).unwrap();
        doc.finish_loading();
        doc.save(None).unwrap();
        (file, inside) = (outer, inside.child(Step::component(id)));
    }
    let root = dir.join("root.dwasm");
    let mut doc = new_assembly(&root);
    let ground = doc.insert(reference(&root, &part), Placement::IDENTITY).unwrap();
    let place = Placement::new(DQuat::from_rotation_z(turned), DVec3::Z * 40.0);
    let sub = doc.insert(reference(&root, &file), place).unwrap();
    doc.finish_loading();
    doc.mate_origin("Ground", ground, true, false).unwrap();
    let sub = OccurrencePath::from(sub);
    doc.set_flexible(&sub, true).unwrap();
    let holder = OccurrencePath([sub.steps(), inside.steps()].concat());
    if nested {
        doc.set_flexible(&holder, true).unwrap();
    }
    let [inner, other] = ids.map(|id| holder.child(Step::component(id)));
    Rig { dir, file: root, doc, ground: ground.into(), sub, inner, other }
}

/// How a test moves the sub-assembly.
#[derive(Clone, Copy, Debug)]
enum By {
    Placement,
    Pull,
    Guarded,
    /// Solved beside the window.
    Beside,
}

fn settle(doc: &mut AssemblyDocument) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while doc.drag_pending() || doc.drag_released() {
        doc.poll_drag();
        assert!(std::time::Instant::now() < deadline, "the drag was not solved in a minute");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let failed = doc.drag_report().and_then(|report| report.error.clone());
    assert!(failed.is_none(), "{failed:?}");
}

/// Drags `path` by `shift` in three steps and lets go. `check` sees every step and what is left.
fn drag(doc: &mut AssemblyDocument, path: &OccurrencePath, shift: DVec3, by: By, check: impl Fn(&AssemblyDocument)) {
    let from = doc.table().local(doc.table().find(path).unwrap());
    match by {
        By::Guarded => doc.begin_guarded_drag(path.clone(), None).unwrap(),
        _ => doc.begin_drag(path.clone()).unwrap(),
    }
    if matches!(by, By::Beside) {
        doc.drag_beside();
    }
    for share in [0.3, 0.7, 1.0] {
        let to = from.translation + shift * share;
        match by {
            By::Pull => doc.pull_drag(Pull::point(DVec3::ZERO, to)).unwrap(),
            _ => doc.preview_drag(Placement::new(from.rotation, to)).unwrap(),
        }
        settle(doc);
        check(doc);
    }
    doc.commit_drag().unwrap();
    settle(doc);
    check(doc);
}

/// A flexible sub-assembly that is dragged carries what is loose in it. A block in it that is mated
/// to one outside stays where that mate has it, at every step, when it is let go, and after saving.
#[test]
fn a_dragged_sub_assembly_leaves_mated_parts_where_their_mates_have_them() {
    for (nested, turned) in [(false, 0.0), (false, 0.4), (true, 0.0), (true, 0.4)] {
        for by in [By::Placement, By::Pull, By::Guarded] {
            let mut r = rig(&format!("lock-{nested}-{turned}-{by:?}"), nested, turned);
            let (ground, inner, other) = (r.ground.clone(), r.inner.clone(), r.other.clone());
            r.doc.mate_lock("Link", ground.steps()[0].component, inner.clone(), false).unwrap();
            let held = between(&r.doc, &ground, &inner);
            let before = world(&r.doc, &other);
            let stays = |doc: &AssemblyDocument| {
                let now = between(doc, &ground, &inner);
                assert!(same(&now, &held), "nested {nested}, turned {turned}, {by:?}: {now:?} was {held:?}");
            };
            let shift = DVec3::new(50.0, 20.0, 15.0);
            drag(&mut r.doc, &r.sub, shift, by, stays);
            let went = world(&r.doc, &other).translation - before.translation;
            assert!(went.distance(shift) < 1e-8, "what is loose comes along: {went}");
            assert_eq!(r.doc.solver().diagnostics, [""; 0]);
            r.doc.save(None).unwrap();
            let mut again = AssemblyDocument::open(&r.file, options()).unwrap();
            again.finish_loading();
            stays(&again);
            assert_eq!(again.solver().diagnostics, [""; 0]);
        }
    }
}

/// The same of a mate that leaves the block some way to go, solved exactly: it goes along and keeps
/// its height.
#[test]
fn a_dragged_sub_assembly_keeps_a_distance_from_outside() {
    for by in [By::Placement, By::Pull] {
        let mut r = rig(&format!("distance-{by:?}"), false, 0.0);
        let (from, to) = (top(&r.ground), top(&r.inner));
        r.doc.mate_distance("Height", &from, &to, "40 mm", Alignment::Aligned, false).unwrap();
        let inner = r.inner.clone();
        let level = |doc: &AssemblyDocument| {
            let z = world(doc, &inner).translation.z;
            assert!((z - 40.0).abs() < 1e-9, "{by:?}: {z}");
        };
        drag(&mut r.doc, &r.sub, DVec3::new(10.0, 0.0, 25.0), by, level);
        assert!((world(&r.doc, &r.other).translation.z - 65.0).abs() < 1e-8);
        assert_eq!(r.doc.solver().diagnostics, [""; 0]);
    }
}

/// A coupler without a reference measures its part from the frame of the sub-assembly around it.
/// Dragging the sub-assembly moves that frame, and the coupler holds in the frame where it is then.
#[test]
fn a_coupler_measured_from_a_dragged_sub_assembly_holds() {
    let mut r = rig("coupler", false, 0.0);
    let pin = reference(&r.file, &r.dir.join("block.dwprt"));
    let slide: OccurrencePath = r.doc.insert(pin, at(0.0, 100.0, 0.0)).unwrap().into();
    r.doc.finish_loading();
    for (i, end) in [&r.inner, &slide].into_iter().enumerate() {
        for plane in [top, right] {
            let name = format!("Square {i} {:?}", plane(end).face);
            r.doc.mate_parallel(&name, &plane(&r.ground), &plane(end), Alignment::Aligned, false).unwrap();
        }
    }
    let ends = [right(&r.inner), right(&slide)];
    r.doc.mate_linear_coupler("K", &ends[0], &ends[1], [None, None], [1.0, 2.0], false, false).unwrap();
    let apart = |doc: &AssemblyDocument| {
        let [a, b] = [&r.inner, &slide].map(|path| between(doc, &r.sub, path).translation.x);
        b - 2.0 * a
    };
    let was = apart(&r.doc);
    drag(&mut r.doc, &r.sub, DVec3::new(17.0, 5.0, 0.0), By::Placement, |doc| {
        let now = apart(doc);
        assert!((now - was).abs() < 1e-8, "{now} was {was}");
    });
    assert_eq!(r.doc.solver().diagnostics, [""; 0]);
}

/// A sub-assembly file with one block fixed in it and another mated 20 mm over that.
fn pair(dir: &Path) -> (PathBuf, [ComponentId; 2]) {
    let (file, part) = (dir.join("pair.dwasm"), dir.join("block.dwprt"));
    let mut doc = new_assembly(&file);
    let ids = [0.0, 20.0].map(|z| doc.insert(reference(&file, &part), at(0.0, 0.0, z)).unwrap());
    doc.finish_loading();
    let ends = ids.map(|id| top(&id.into()));
    doc.mate_distance("On", &ends[0], &ends[1], "20 mm", Alignment::Aligned, false).unwrap();
    doc.save(None).unwrap();
    (file, ids)
}

/// A flexible sub-assembly in the one that is dragged goes along whole, though what is fixed and
/// mated in it hangs on its own frame.
#[test]
fn a_dragged_sub_assembly_takes_along_a_flexible_one_in_it() {
    for turned in [0.0, 0.4] {
        let mut r = rig(&format!("frames-{turned}"), false, turned);
        let ((pair, ids), part) = (pair(&r.dir), r.dir.join("block.dwprt"));
        let outer = r.dir.join("outer.dwasm");
        let mut doc = new_assembly(&outer);
        let inner = doc.insert(reference(&outer, &pair), at(0.0, 60.0, 0.0)).unwrap();
        let loose = doc.insert(reference(&outer, &part), at(80.0, 0.0, 0.0)).unwrap();
        doc.set_fixed(&[inner, loose], false).unwrap();
        doc.finish_loading();
        doc.save(None).unwrap();
        let place = Placement::new(DQuat::from_rotation_z(turned), DVec3::new(0.0, 300.0, 40.0));
        let outer = OccurrencePath::from(r.doc.insert(reference(&r.file, &outer), place).unwrap());
        r.doc.finish_loading();
        let inner = outer.child(Step::component(inner));
        for sub in [&outer, &inner] {
            r.doc.set_flexible(sub, true).unwrap();
        }
        let [base, on] = ids.map(|id| inner.child(Step::component(id)));
        let all = [base, on, outer.child(Step::component(loose))];
        for by in [By::Placement, By::Pull, By::Guarded, By::Beside] {
            let was = all.clone().map(|path| world(&r.doc, &path));
            let shift = DVec3::new(50.0, 20.0, 15.0);
            drag(&mut r.doc, &outer, shift, by, |_| {});
            for (path, was) in all.iter().zip(was) {
                let went = world(&r.doc, path);
                let wanted = Placement::new(was.rotation, was.translation + shift);
                assert!(same(&went, &wanted), "turned {turned}, {by:?}: {path} is at {went:?}, not {wanted:?}");
            }
            assert_eq!(r.doc.solver().diagnostics, [""; 0]);
        }
        r.doc.save(None).unwrap();
        let mut again = AssemblyDocument::open(&r.file, options()).unwrap();
        again.finish_loading();
        for path in &all {
            assert!(same(&world(&again, path), &world(&r.doc, path)), "{path}");
        }
        assert_eq!(again.solver().diagnostics, [""; 0]);
    }
}

/// Physical Dynamics pushes a flexible sub-assembly whose parts hang on its frame.
#[test]
fn a_pushed_sub_assembly_goes_with_what_is_fixed_in_it() {
    let mut r = rig("pushed-frame", false, 0.0);
    let (pair, ids) = pair(&r.dir);
    let sub = OccurrencePath::from(r.doc.insert(reference(&r.file, &pair), at(0.0, 300.0, 40.0)).unwrap());
    let block = reference(&r.file, &r.dir.join("block.dwprt"));
    let pusher = OccurrencePath::from(r.doc.insert(block, at(100.0, 300.0, 40.0)).unwrap());
    r.doc.finish_loading();
    r.doc.set_flexible(&sub, true).unwrap();
    r.doc.begin_dynamic_drag(pusher.clone(), None).unwrap();
    r.doc.preview_drag(at(20.0, 300.0, 40.0)).unwrap();
    settle(&mut r.doc);
    r.doc.commit_drag().unwrap();
    settle(&mut r.doc);
    assert!((world(&r.doc, &pusher).translation.x - 20.0).abs() < 1e-6, "{:?}", r.doc.drag_report());
    let [base, on] = ids.map(|id| world(&r.doc, &sub.child(Step::component(id))).translation);
    assert!(base.x < -19.9 && (base.x - on.x).abs() < 1e-8, "{base} {on}");
    assert_eq!(r.doc.solver().diagnostics, [""; 0]);
}

/// Physical Dynamics pushes a sub-assembly it meets: what is loose in it goes, and what is mated to
/// the ground stays.
#[test]
fn a_pushed_sub_assembly_leaves_mated_parts_where_their_mates_have_them() {
    let mut r = rig("pushed", false, 0.0);
    r.doc.mate_lock("Link", r.ground.steps()[0].component, r.inner.clone(), false).unwrap();
    let pusher = r.doc.insert(reference(&r.file, &r.dir.join("block.dwprt")), at(160.0, 0.0, 40.0)).unwrap();
    r.doc.finish_loading();
    let held = between(&r.doc, &r.ground, &r.inner);
    r.doc.begin_dynamic_drag(pusher.into(), None).unwrap();
    r.doc.preview_drag(at(100.0, 0.0, 40.0)).unwrap();
    settle(&mut r.doc);
    r.doc.commit_drag().unwrap();
    settle(&mut r.doc);
    assert!(same(&between(&r.doc, &r.ground, &r.inner), &held));
    let other = world(&r.doc, &r.other).translation.x;
    assert!(other < 79.0, "it was pushed: {other}");
    assert_eq!(r.doc.solver().diagnostics, [""; 0]);
}

/// A mate that already did not hold where the file has its parts does not keep others from being
/// dragged. It is named when the drag is let go, and stays named after an undo and in the saved file.
/// It is so for a lock solved exactly, one that is not, and a distance. Whether a distance holds in a
/// file that was just opened is told once its faces are read.
#[test]
fn a_mate_that_did_not_hold_before_a_drag_is_named_after_it() {
    for (turned, lock) in [(0.0, true), (0.3, true), (0.0, false)] {
        let mut r = rig(&format!("before-{turned}-{lock}"), false, 0.0);
        let part = reference(&r.file, &r.dir.join("block.dwprt"));
        let turn = Placement::new(DQuat::from_rotation_z(turned), DVec3::new(0.0, 200.0, 0.0));
        let [far, near] = [turn, at(0.0, -200.0, 0.0)].map(|at| r.doc.insert(part.clone(), at).unwrap());
        r.doc.finish_loading();
        let ground = r.ground.steps()[0].component;
        let level = |doc: &mut AssemblyDocument, name, to: ComponentId| {
            let ends = [top(&ground.into()), top(&to.into())];
            doc.mate_distance(name, &ends[0], &ends[1], "0 mm", Alignment::Aligned, false).unwrap();
        };
        if lock {
            r.doc.mate_lock("Far", ground, far, false).unwrap();
        } else {
            level(&mut r.doc, "Far", far);
        }
        level(&mut r.doc, "Near", near);
        assert_ne!(r.doc.solver().state, SolverState::Error);
        r.doc.save(None).unwrap();

        // The file with one block 5 mm from where its mate has it.
        let package = AssemblyPackage::open(&r.file).unwrap();
        let mut truth = soliddraft_assembly::Assembly::clone(package.assembly());
        truth.component_mut(far).unwrap().placement.translation.z += 5.0;
        truth.save(&r.file, package.id(), None, &[]).unwrap();
        let mut doc = AssemblyDocument::open(&r.file, options()).unwrap();
        doc.finish_loading();
        let named = |doc: &mut AssemblyDocument| {
            let status = doc.solver();
            assert_eq!((status.state, &status.broken[..]), (SolverState::Error, &["Far".to_owned()][..]), "{status:?}");
        };
        if lock {
            named(&mut doc);
        }

        doc.begin_drag(near.into()).unwrap();
        doc.preview_drag(at(30.0, -200.0, 7.0)).unwrap();
        doc.commit_drag().unwrap();
        assert_eq!(doc.known_solver().map(|s| s.broken.clone()), Some(vec!["Far".to_owned()]));
        let went = world(&doc, &near.into()).translation;
        assert!(went.distance(DVec3::new(30.0, -200.0, 0.0)) < 1e-8, "{went}");
        assert_eq!(world(&doc, &far.into()).translation.z, 5.0, "nothing moved it");
        doc.save(None).unwrap();
        let mut again = AssemblyDocument::open(&r.file, options()).unwrap();
        again.finish_loading();
        if lock {
            named(&mut again);
        }
        assert!(doc.undo());
        named(&mut doc);
    }
}

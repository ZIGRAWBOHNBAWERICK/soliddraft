//! Drags anything in any assembly, and checks by itself what comes of it.
//!
//! Each case is a random tree of assemblies: parts and sub-assemblies three levels deep and more, some
//! fixed and most loose, some turned, flexible or not, with mates inside each assembly and across
//! them. Something in it is dragged, in every way there is. Then, by where the parts are and nothing
//! the solver says:
//!
//! - every mate holds;
//! - what is in something that was moved, and is not mated to anything outside, sits in it as before;
//! - what is mated to nothing that was moved sits where it was in the assembly that holds it;
//! - what is mated to nothing outside itself goes exactly where it was dragged.
//!
//! `cargo test --release -p soliddraft-assembly --test suite drag_trees:: -- --ignored --nocapture` runs
//! thousands of them. A failure names its tree, and `DRAG_TREE=<number>` runs that one alone and tells how it goes;
//! `DRAG_TREE=<from>..<to>` runs some.

use std::collections::{BTreeMap, BTreeSet};
use std::f64::consts::FRAC_1_SQRT_2;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use glam::{DQuat, DVec3};
use soliddraft_assembly::{
    Alignment, AssemblyDocument, ComponentId, EndpointSelector, FaceSelector, GeneratorChoice, KernelSource,
    MateRefusal, OccurrenceIndex, OccurrencePath, OpenOptions, Placement, Pull, SolverState, Step,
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

/// The parts, read once for all the documents a thread opens.
fn options() -> OpenOptions {
    thread_local! {
        static SHARED: OpenOptions = OpenOptions {
            display: Some(Arc::new(KernelSource::new(kernel()))),
            revisions: Some(Arc::new(CacheOnlyStore::new())),
            check_freshness: true,
            ..OpenOptions::default()
        };
    }
    SHARED.with(Clone::clone)
}

/// 10 mm high from z = 0: a block 40 x 30, or a round 20 across on the Z axis.
fn part(path: &Path, round: bool) {
    let mut doc = Document::new("Part", kernel());
    let mut sketch = Sketch::new();
    if round {
        sketch.circle_at(P2::new(0.0, 0.0), 10.0).unwrap();
    } else {
        sketch.rectangle(P2::new(0.0, 0.0), 40.0, 30.0).unwrap();
    }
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

fn world(doc: &AssemblyDocument, path: &OccurrencePath) -> Placement {
    doc.table().world(doc.table().find(path).unwrap())
}

/// Random numbers that are the same everywhere.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let z = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        let z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }
    /// A whole number of millimetres, or of tenths now and then, up to `most` either way.
    fn length(&mut self, most: i32) -> f64 {
        let whole = f64::from(self.below(2 * most as usize + 1) as i32 - most);
        if self.chance(30) { whole + self.below(10) as f64 / 10.0 } else { whole }
    }
    fn point(&mut self, most: i32) -> DVec3 {
        DVec3::new(self.length(most), self.length(most), self.length(most))
    }
    fn turn(&mut self, most: f64) -> DQuat {
        let axis = self.point(10).try_normalize().unwrap_or(DVec3::Z);
        DQuat::from_axis_angle(axis, most * (self.below(2001) as f64 / 1000.0 - 1.0))
    }
    fn placement(&mut self) -> Placement {
        let turn = match self.below(10) {
            0..=4 => DQuat::IDENTITY,
            5 => DQuat::from_xyzw(0.0, 0.0, FRAC_1_SQRT_2, FRAC_1_SQRT_2),
            6 => DQuat::from_xyzw(FRAC_1_SQRT_2, 0.0, 0.0, FRAC_1_SQRT_2),
            7 => DQuat::from_rotation_z(self.length(3)),
            _ => self.turn(3.0),
        };
        Placement::new(turn, self.point(150))
    }
}

/// What a mate asks, as this file measures it.
#[derive(Clone, Copy, Debug)]
enum Asks {
    /// The second part sits here in the first.
    Lock(Placement),
    /// The planes with these normals look the same way, and are from one length to the other apart.
    Planes(DVec3, Option<[f64; 2]>),
    /// The Z axes are parallel and this far apart.
    Axes(f64),
}

#[derive(Clone, Debug)]
struct Tie {
    name: String,
    ends: [OccurrencePath; 2],
    asks: Asks,
}

impl Tie {
    fn holds(&self, doc: &AssemblyDocument) -> Result<(), String> {
        let [a, b] = [0, 1].map(|i| world(doc, &self.ends[i]));
        let off = match self.asks {
            Asks::Lock(at) => {
                let now = a.inverse().compose(&b);
                now.translation.distance(at.translation).max(turned(&now, &at) * 100.0)
            }
            Asks::Planes(normal, gap) => {
                let (n, m) = (a.rotate(normal), b.rotate(normal));
                let far = n.dot(b.translation - a.translation);
                let outside = gap.map_or(0.0, |[lo, hi]| (lo - far).max(far - hi).max(0.0));
                // The gap is measured where the mate measures it, square to both.
                outside.max(n.distance(m) * 100.0)
            }
            Asks::Axes(far) => {
                let (n, m) = (a.rotate(DVec3::Z), b.rotate(DVec3::Z));
                let across = (b.translation - a.translation).cross(n).length();
                (across - far).abs().max(n.distance(m) * 100.0)
            }
        };
        if off < 2e-6 { Ok(()) } else { Err(format!("{} is off by {off:.3e}: {:?} {a:?} {b:?}", self.name, self.asks)) }
    }
}

fn turned(a: &Placement, b: &Placement) -> f64 {
    (a.rotation - b.rotation).length().min((a.rotation + b.rotation).length())
}

fn same(a: &Placement, b: &Placement) -> bool {
    a.translation.distance(b.translation) < 1e-6 && turned(a, b) < 1e-8
}

/// One assembly of a tree while it is made: what is in it, by its paths.
#[derive(Clone, Default)]
struct Made {
    parts: Vec<OccurrencePath>,
    subs: Vec<OccurrencePath>,
    fixed: BTreeSet<OccurrencePath>,
    ties: Vec<Tie>,
}

impl Made {
    /// Takes in what is in the sub-assembly placed as `id`.
    fn take(&mut self, id: ComponentId, inside: Made) {
        let under = |path: &OccurrencePath| OccurrencePath([&[Step::component(id)], path.steps()].concat());
        self.subs.push(id.into());
        self.parts.extend(inside.parts.iter().map(under));
        self.subs.extend(inside.subs.iter().map(under));
        self.fixed.extend(inside.fixed.iter().map(under));
        self.ties.extend(inside.ties.into_iter().map(|t| Tie {
            name: format!("{id}/{}", t.name),
            ends: [under(&t.ends[0]), under(&t.ends[1])],
            asks: t.asks,
        }));
    }
}

/// A folder of its own for one tree.
struct Folder {
    dir: PathBuf,
    parts: [PathBuf; 2],
    files: usize,
}

impl Folder {
    fn new(name: &str) -> Folder {
        let dir = std::env::temp_dir().join(format!("soliddraft-drag-trees-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let parts = [dir.join("block.dwprt"), dir.join("round.dwprt")];
        part(&parts[0], false);
        part(&parts[1], true);
        Folder { dir, parts, files: 0 }
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn plane(path: &OccurrencePath, normal: DVec3) -> EndpointSelector {
    let name = if normal == DVec3::Z { "Top plane" } else { "Right plane" };
    EndpointSelector { path: path.clone(), face: FaceSelector::Plane(name.into()) }
}

fn side(path: &OccurrencePath) -> EndpointSelector {
    let face =
        FaceSelector::Generator { feature: "Boss-Extrude1".into(), generator: GeneratorChoice::Side, normal: None };
    EndpointSelector { path: path.clone(), face }
}

/// Mates two parts of `doc` in a random way, unless the mates it has do not let it.
fn mate(random: &mut Random, doc: &mut AssemblyDocument, made: &mut Made) {
    let any = |random: &mut Random| made.parts[random.below(made.parts.len())].clone();
    let ends = [any(random), any(random)];
    // Two of one component are for the assembly that has them to mate.
    if ends[0].steps()[0] == ends[1].steps()[0] {
        return;
    }
    let name = format!("M{}", made.ties.len());
    let normal = if random.chance(70) { DVec3::Z } else { DVec3::X };
    let [a, b] = [plane(&ends[0], normal), plane(&ends[1], normal)];
    let far = random.length(60);
    let aligned = Alignment::Aligned;
    let (done, asks) = match random.below(10) {
        0..=2 => {
            let at = world(doc, &ends[0]).inverse().compose(&world(doc, &ends[1]));
            (doc.mate_lock(&name, ends[0].clone(), ends[1].clone(), false), Asks::Lock(at))
        }
        3..=5 => (
            doc.mate_distance(&name, &a, &b, &format!("{far} mm"), aligned, false),
            Asks::Planes(normal, Some([far, far])),
        ),
        6 => (doc.mate_coincident(&name, &a, &b, aligned, false), Asks::Planes(normal, Some([0.0; 2]))),
        7 | 8 => {
            let most = far + 25.0;
            let limits = [&format!("{far} mm")[..], &format!("{most} mm")[..]];
            (doc.mate_limit_distance(&name, &a, &b, limits, aligned, false), Asks::Planes(normal, Some([far, most])))
        }
        _ => (doc.mate_parallel(&name, &a, &b, aligned, false), Asks::Planes(normal, None)),
    };
    if done.is_ok() {
        made.ties.push(Tie { name, ends, asks });
    }
}

/// Four rounds on one plane that are the pins of a four-bar with equal sides: a closed loop.
fn linkage(random: &mut Random, folder: &mut Folder, doc: &mut AssemblyDocument, file: &Path, made: &mut Made) {
    let t = 0.5 + random.below(70) as f64 / 100.0;
    let swung = DVec3::new(30.0 * t.cos(), 30.0 * t.sin(), 0.0);
    let round = reference(file, &folder.parts[1]);
    let at = [DVec3::ZERO, DVec3::X * 80.0, swung, swung + DVec3::X * 80.0];
    let ids = at.map(|at| doc.insert(round.clone(), Placement::translation(at)).unwrap());
    let grounded = random.chance(60);
    doc.set_fixed(&ids[..2], grounded).unwrap();
    doc.set_fixed(&ids[2..], false).unwrap();
    doc.finish_loading();
    let paths = ids.map(OccurrencePath::from);
    made.parts.extend(paths.clone());
    if grounded {
        made.fixed.extend(paths[..2].iter().cloned());
    } else {
        doc.mate_lock("Ground", ids[0], ids[1], false).unwrap();
        let asks = Asks::Lock(Placement::translation(at[1]));
        made.ties.push(Tie { name: "Ground".into(), ends: [paths[0].clone(), paths[1].clone()], asks });
    }
    for i in [2, 3] {
        let (name, ends) = (format!("Level{i}"), [&paths[0], &paths[i]]);
        let planes = ends.map(|end| plane(end, DVec3::Z));
        doc.mate_coincident(&name, &planes[0], &planes[1], Alignment::Aligned, false).unwrap();
        made.ties.push(Tie { name, ends: ends.map(Clone::clone), asks: Asks::Planes(DVec3::Z, Some([0.0; 2])) });
    }
    for (name, i, j, far) in [("Crank", 0, 2, 30.0), ("Rod", 2, 3, 80.0), ("Rocker", 1, 3, 30.0)] {
        let ends = [&paths[i], &paths[j]];
        let sides = ends.map(side);
        doc.mate_distance(name, &sides[0], &sides[1], &format!("{far} mm"), Alignment::Aligned, false).unwrap();
        made.ties.push(Tie { name: name.into(), ends: ends.map(Clone::clone), asks: Asks::Axes(far) });
    }
}

/// An assembly with assemblies in it `deep` levels down, saved.
fn grow(random: &mut Random, folder: &mut Folder, deep: usize) -> (PathBuf, AssemblyDocument, Made) {
    let file = folder.dir.join(format!("assembly{}.dwasm", folder.files));
    folder.files += 1;
    let mut doc = AssemblyDocument::new_with("Assembly", options());
    doc.save(Some(&file)).unwrap();
    let mut made = Made::default();
    if deep < 2 && random.chance(15) {
        linkage(random, folder, &mut doc, &file, &mut made);
    }
    for i in 0..2 + random.below(3) {
        let at = random.placement();
        // A branch goes all the way down, so every tree is as deep as it is asked to be.
        let id = if deep > 0 && (i == 0 || random.chance(35)) {
            let (inner, _, inside) = grow(random, folder, deep - 1);
            let id = doc.insert(reference(&file, &inner), at).unwrap();
            made.take(id, inside);
            id
        } else {
            let round = usize::from(random.chance(20));
            let id = doc.insert(reference(&file, &folder.parts[round]), at).unwrap();
            made.parts.push(id.into());
            id
        };
        let fixed = random.chance(35);
        doc.set_fixed(&[id], fixed).unwrap();
        if fixed {
            made.fixed.insert(id.into());
        }
    }
    doc.finish_loading();
    for sub in made.subs.clone() {
        if random.chance(70) {
            let _ = doc.set_flexible(&sub, true);
        }
    }
    for _ in 0..1 + random.below(4) {
        mate(random, &mut doc, &mut made);
    }
    doc.save(None).unwrap();
    (file, doc, made)
}

/// The movers that hang together by the mates and by what is fixed in a sub-assembly, each set by one
/// of them. What is fixed in the root holds, and joins nothing.
struct Together {
    of: BTreeMap<OccurrencePath, OccurrencePath>,
    held: BTreeSet<OccurrencePath>,
}

impl Together {
    /// By way of anything but `apart`.
    fn new(doc: &AssemblyDocument, made: &Made, apart: &BTreeSet<OccurrencePath>) -> Together {
        let mover = |path: &OccurrencePath| mover(doc, path);
        let mut out = Together { of: BTreeMap::new(), held: BTreeSet::new() };
        let above = |path: &OccurrencePath| OccurrencePath(path.steps()[..path.steps().len() - 1].to_vec());
        let ground = |path: &OccurrencePath| path.steps().len() == 1 && made.fixed.contains(path);
        let ties = made.ties.iter().map(|t| [mover(&t.ends[0]), mover(&t.ends[1])]);
        let fixed = made.fixed.iter().filter(|p| p.steps().len() > 1 && mover(p) == **p).map(|p| [p.clone(), above(p)]);
        for [a, b] in ties.chain(fixed) {
            match [&a, &b].map(ground) {
                _ if a == b => {}
                // One that goes elsewhere holds what is mated to it, but for what is in it.
                [_, false] if apart.contains(&a) => out.held.extend((!b.starts_with(&a)).then_some(b)),
                [false, _] if apart.contains(&b) => out.held.extend((!a.starts_with(&b)).then_some(a)),
                [false, false] => {
                    let (a, b) = (out.set(&a), out.set(&b));
                    out.of.insert(a, b);
                }
                [true, false] => drop(out.held.insert(b)),
                [false, true] => drop(out.held.insert(a)),
                [true, true] => {}
            }
        }
        out
    }

    fn set(&self, path: &OccurrencePath) -> OccurrencePath {
        let mut at = path;
        while let Some(next) = self.of.get(at).filter(|next| *next != at) {
            at = next;
        }
        at.clone()
    }

    /// Whether all that hangs together with `path` is `inside`, and nothing of it is held.
    fn only(&self, path: &OccurrencePath, inside: impl Fn(&OccurrencePath) -> bool) -> bool {
        let set = self.set(path);
        let all = self.of.keys().chain(self.of.values()).chain([path]).filter(|p| self.set(p) == set);
        inside(&set) && all.into_iter().all(inside) && !self.held.iter().any(|p| self.set(p) == set)
    }
}

/// What moves when `path` does: the outermost rigid sub-assembly it is in, or itself.
fn mover(doc: &AssemblyDocument, path: &OccurrencePath) -> OccurrencePath {
    let steps = path.steps();
    let above = (1..steps.len()).map(|n| OccurrencePath(steps[..n].to_vec()));
    above.into_iter().find(|sub| !doc.is_flexible(sub)).unwrap_or_else(|| path.clone())
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum By {
    Placement,
    Pull,
    Beside,
    Guarded,
    Pushing,
}

/// Until `doc` has solved what it was asked, for `seconds` at most.
fn wait(doc: &mut AssemblyDocument, seconds: u64) -> Result<(), String> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
    while doc.drag_pending() || doc.drag_released() {
        doc.poll_drag();
        if std::time::Instant::now() > deadline {
            return Err(format!("the drag was not solved in {seconds} seconds"));
        }
        std::thread::sleep(std::time::Duration::from_micros(200));
    }
    Ok(())
}

/// How many drags there were, and what they came to.
#[derive(Default)]
struct Counts {
    trees: AtomicU64,
    drags: AtomicU64,
    /// Steps the mates refused, which moved nothing.
    refused: AtomicU64,
    /// Those of them for mates at the edge of what they may miss.
    unsure: AtomicU64,
    /// Drags that had such a step though nothing outside held what was dragged.
    stuck: AtomicU64,
    /// What sat in something that moved and was checked to go along, frames of sub-assemblies apart.
    along: AtomicU64,
    frames: AtomicU64,
    /// Drags that went exactly where they were asked.
    exact: AtomicU64,
    pushed: AtomicU64,
    /// Drags with clash checks that took too long to wait for.
    given_up: AtomicU64,
}

/// Whether one tree was asked for, by its number.
fn told() -> bool {
    std::env::var("DRAG_TREE").is_ok_and(|asked| !asked.contains(".."))
}

fn count(n: &AtomicU64, by: usize) {
    n.fetch_add(by as u64, Ordering::Relaxed);
}

/// Where every occurrence is, in the assembly that holds it.
fn places(doc: &AssemblyDocument) -> BTreeMap<OccurrencePath, Placement> {
    let rows = (1..doc.table().len() as u32).map(OccurrenceIndex);
    rows.map(|row| (doc.table().path(row), doc.table().local(row))).collect()
}

/// The same in the frame of the whole.
fn worlds(doc: &AssemblyDocument) -> BTreeMap<OccurrencePath, Placement> {
    let rows = (1..doc.table().len() as u32).map(OccurrenceIndex);
    rows.map(|row| (doc.table().path(row), doc.table().world(row))).collect()
}

/// Drags something in `doc` and checks what is said at the top of this file.
fn drag(random: &mut Random, doc: &mut AssemblyDocument, made: &Made, counts: &Counts) -> Result<(), String> {
    let all: Vec<&OccurrencePath> = made.parts.iter().chain(&made.subs).collect();
    let free: Vec<&OccurrencePath> = all.into_iter().filter(|p| !made.fixed.contains(&mover(doc, p))).collect();
    if free.is_empty() {
        return Ok(());
    }
    let path = free[random.below(free.len())].clone();
    let moved = mover(doc, &path);
    let by = match random.below(100) {
        0..=39 => By::Placement,
        40..=64 => By::Pull,
        65..=84 => By::Beside,
        85..=90 => By::Guarded,
        _ if path.steps().len() == 1 => By::Pushing,
        _ => By::Placement,
    };
    let before = places(doc);
    let stood = worlds(doc);
    let from = before[&path];
    let guarded = matches!(by, By::Guarded | By::Pushing);
    let turns = by != By::Pull && !guarded && random.chance(35);
    let turn = if turns { random.turn(0.6) } else { DQuat::IDENTITY };
    // A push goes at something.
    let at = made.parts[random.below(made.parts.len())].clone();
    let shift = match by {
        By::Pushing => (world(doc, &at).translation - from.translation) * 0.9,
        _ => random.point(60),
    };
    let target = Placement::new((turn * from.rotation).normalize(), from.translation + shift);
    let frame = world(doc, &path).compose(&from.inverse());
    let what = format!("{by:?} of {path} by {} turned {turn}", target.translation - from.translation);
    let told = told();
    if told {
        println!("{what}");
    }
    match by {
        By::Guarded => doc.begin_guarded_drag(path.clone(), None),
        By::Pushing => doc.begin_dynamic_drag(path.clone(), None),
        _ => doc.begin_drag(path.clone()),
    }
    .map_err(|e| format!("{what} does not begin: {e}"))?;
    if by == By::Beside {
        doc.drag_beside();
    }
    let hangs = Together::new(doc, made, &BTreeSet::new());
    let alone = hangs.only(&moved, |p| p.starts_with(&moved));
    let mut pushed: BTreeSet<OccurrencePath> = BTreeSet::new();
    let (mut refused, mut stopped) = (Vec::new(), false);
    for share in [0.4, 1.0] {
        let to = Placement::new(
            from.rotation.slerp(target.rotation, share),
            from.translation.lerp(target.translation, share),
        );
        let step: Result<(), MateRefusal> = match by {
            By::Pull | By::Guarded | By::Pushing => {
                doc.pull_drag(Pull::point(DVec3::ZERO, frame.apply(to.translation)))
            }
            _ => doc.preview_drag(to),
        };
        let done = wait(doc, if guarded { 3 } else { 30 });
        if guarded && done.is_err() {
            // Following every part among many that lie in each other can take minutes. That is for the
            // tests of clashes; here it is only seen that nothing is kept of it.
            doc.cancel_drag();
            count(&counts.given_up, 1);
            let stands = worlds(doc);
            let moved = stood.iter().find(|(path, at)| !same(at, &stands[*path]));
            return moved.map_or(Ok(()), |(path, _)| Err(format!("{what} is cancelled, and {path} has moved")));
        }
        done.map_err(|e| format!("{what}: {e}"))?;
        refused.extend(step.err().map(|e| e.message));
        refused.extend(doc.pulls().refused.as_ref().map(|e| e.message.clone()));
        if let Some(report) = doc.drag_report() {
            refused.extend(report.error.clone());
            stopped |= report.stopped;
            pushed.extend(report.pushed.iter().cloned());
        }
        for tie in &made.ties {
            tie.holds(doc).map_err(|e| format!("{what} at {share}: {e}"))?;
        }
        if told {
            println!("at {share}: {:?} {refused:?} {:?}", world(doc, &moved), doc.drag_report());
        }
    }
    doc.commit_drag().map_err(|e| format!("{what} is not kept: {e}"))?;
    wait(doc, 30).map_err(|e| format!("{what}: {e}"))?;
    if let Some(why) = &doc.pulls().unkept {
        return Err(format!("{what} is not kept: {why}"));
    }
    count(&counts.drags, 1);
    count(&counts.refused, refused.len());
    count(&counts.pushed, pushed.len());
    // Mates that ask the same twice, and disagree by about as much as they may miss, refuse a place for
    // the last digits of its numbers. Nothing moves then, so it is only counted.
    let edge = ["rank is uncertain", "could not be placed within 1e-9", "aggregate residual"];
    let unsure = refused.iter().filter(|why| edge.iter().any(|said| why.contains(said))).count();
    count(&counts.unsure, unsure);
    count(&counts.stuck, usize::from(alone && !refused.is_empty()));
    if !guarded && alone && refused.len() > unsure {
        return Err(format!("{what} is refused, and nothing holds it: {refused:?}"));
    }
    for tie in &made.ties {
        tie.holds(doc).map_err(|e| format!("{what} let go: {e}"))?;
    }
    let status = doc.solver();
    if status.state == SolverState::Error || !status.diagnostics.is_empty() {
        return Err(format!("{what} leaves {status:?}"));
    }

    let stands = worlds(doc);
    let took: BTreeSet<OccurrencePath> = pushed.into_iter().chain([moved.clone()]).collect();
    // What sits elsewhere in what holds it: what was moved, and the sub-assemblies their mates kept
    // from going along or brought along. The outer ones come first.
    let mut shifted = took.clone();
    let around = |shifted: &BTreeSet<OccurrencePath>, p: &OccurrencePath| {
        shifted.iter().rfind(|s| *s != p && p.starts_with(s)).cloned()
    };
    let seen = |all: &BTreeMap<OccurrencePath, Placement>, by: &Option<OccurrencePath>, p: &OccurrencePath| match by {
        Some(by) => all[by].inverse().compose(&all[p]),
        None => all[p],
    };
    // One in a rigid sub-assembly goes with that.
    let gives = |p: &&OccurrencePath| made.subs.contains(*p) && !took.contains(*p) && mover(doc, p) == **p;
    for sub in stood.keys().filter(gives) {
        let by = around(&shifted, sub);
        if !same(&seen(&stood, &by, sub), &seen(&stands, &by, sub)) {
            shifted.insert(sub.clone());
        }
    }
    let ties = Together::new(doc, made, &took);
    let inside = |p: &OccurrencePath| took.iter().any(|by| p.starts_with(by));
    for one in stood.keys().filter(|one| !took.contains(*one)) {
        let moves = mover(doc, one);
        let rigid = moves != *one;
        // What is in a rigid sub-assembly always sits in it as it did.
        let by = if rigid { Some(moves.clone()) } else { around(&shifted, one) };
        let along = inside(one);
        // Mated to nothing that is anywhere else, and to no sub-assembly that had to give.
        let alike =
            |p: &OccurrencePath| around(&shifted, p) == by && (!shifted.contains(p) || made.fixed.contains(one));
        let stays = if rigid {
            true
        } else if along {
            ties.only(&moves, alike)
        } else if by.is_some() {
            hangs.only(&moves, |p| !inside(p) && alike(p))
        } else {
            hangs.only_or_held(&moves, |p| !inside(p) && alike(p))
        };
        if !stays {
            continue;
        }
        if along {
            count(if made.subs.contains(one) { &counts.frames } else { &counts.along }, 1);
        }
        let (was, now) = (seen(&stood, &by, one), seen(&stands, &by, one));
        if !same(&was, &now) {
            let how = if along { "does not go along" } else { "is moved" };
            return Err(format!("{what}: {one} {how}: it was at {was:?} and is at {now:?}"));
        }
    }
    // And no sub-assembly gives but for something it is mated to, or for what was dragged in it.
    for sub in shifted.difference(&took) {
        let by = around(&shifted, sub);
        let alike = |p: &OccurrencePath| around(&shifted, p) == by;
        let gives = if inside(sub) {
            !ties.only(sub, alike)
        } else if moved.starts_with(sub) {
            !hangs.only(&moved, |p| p != sub && p.starts_with(sub))
        } else {
            !hangs.only(sub, |p| !inside(p) && alike(p))
        };
        if !gives {
            return Err(format!("{what}: {sub} is left behind, and nothing holds it"));
        }
    }
    if alone && !stopped && refused.is_empty() {
        // Of a rigid sub-assembly everything moves, and in it nothing does.
        let (there, target) = (&world(doc, &path), frame.compose(&target));
        let reached = if guarded || by == By::Pull {
            there.translation.distance(target.translation) < 1e-6
        } else {
            same(there, &target)
        };
        if !reached {
            return Err(format!("{what} ends at {there:?}, not at {target:?}"));
        }
        count(&counts.exact, 1);
    }
    Ok(())
}

impl Together {
    /// Whether all that hangs together with `path` is `inside`, held or not.
    fn only_or_held(&self, path: &OccurrencePath, inside: impl Fn(&OccurrencePath) -> bool) -> bool {
        let set = self.set(path);
        let all = self.of.keys().chain(self.of.values()).chain([path]).filter(|p| self.set(p) == set);
        inside(&set) && all.into_iter().all(inside)
    }
}

/// Makes the tree `seed`, drags three things in it one after another, and opens it again.
fn check(seed: u64, folder: &mut Folder, counts: &Counts) -> Result<(), String> {
    let mut random = Random(seed.wrapping_mul(0x5851_f42d_4c95_7f2d));
    folder.files = 0;
    let deep = 1 + random.below(3);
    let (file, mut doc, made) = grow(&mut random, folder, deep);
    for tie in &made.ties {
        tie.holds(&doc).map_err(|e| format!("as it is made: {e}"))?;
    }
    count(&counts.trees, 1);
    if told() {
        for (path, at) in places(&doc) {
            let kind = if doc.is_flexible(&path) && made.subs.contains(&path) { "flexible" } else { "" };
            let fixed = if made.fixed.contains(&path) { "fixed" } else { "" };
            println!("{path} {kind} {fixed} {at:?}");
        }
        made.ties.iter().for_each(|tie| println!("{} {} {} {:?}", tie.name, tie.ends[0], tie.ends[1], tie.asks));
    }
    for n in 0..3 {
        drag(&mut random, &mut doc, &made, counts).map_err(|e| format!("drag {n}, {e}"))?;
    }
    if random.chance(20) {
        doc.save(None).unwrap();
        let mut again = AssemblyDocument::open(&file, options()).map_err(|e| e.to_string())?;
        again.finish_loading();
        for (path, at) in places(&doc) {
            let there = places(&again)[&path];
            if !same(&at, &there) {
                return Err(format!("{path} opens at {there:?}, not at {at:?}"));
            }
        }
        let status = again.solver();
        if status.state == SolverState::Error {
            return Err(format!("opened again: {status:?}"));
        }
    }
    Ok(())
}

/// Checks `trees` trees and says what failed.
fn run(name: &str, trees: std::ops::Range<u64>) {
    let number = |n: &str| n.parse::<u64>().expect("the number of a tree");
    let asked = std::env::var("DRAG_TREE").ok();
    let trees = asked.as_deref().map_or(trees, |asked| match asked.split_once("..") {
        Some((from, to)) => number(from)..number(to),
        None => number(asked)..number(asked) + 1,
    });
    let threads = std::thread::available_parallelism().map_or(2, usize::from).min(8);
    let (next, counts) = (AtomicU64::new(trees.start), Counts::default());
    let failed = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for thread in 0..threads {
            let (next, counts, failed, end) = (&next, &counts, &failed, trees.end);
            scope.spawn(move || {
                let mut folder = Folder::new(&format!("{name}-{thread}"));
                loop {
                    let seed = next.fetch_add(1, Ordering::Relaxed);
                    if seed >= end {
                        break;
                    }
                    if let Err(why) = check(seed, &mut folder, counts) {
                        failed.lock().unwrap().push(format!("tree {seed}: {why}"));
                    }
                }
            });
        }
    });
    let of = |n: &AtomicU64| n.load(Ordering::Relaxed);
    println!(
        "{} trees, {} drags; {} parts and {} sub-assemblies taken along, {} pushed; of what nothing held {} went \
         exactly where asked and {} were refused a step; {} steps refused in all ({} at the edge of what mates may \
         miss), {} clash checks given up",
        of(&counts.trees),
        of(&counts.drags),
        of(&counts.along),
        of(&counts.frames),
        of(&counts.pushed),
        of(&counts.exact),
        of(&counts.stuck),
        of(&counts.refused),
        of(&counts.unsure),
        of(&counts.given_up)
    );
    let mut failed = failed.into_inner().unwrap();
    failed.sort_by_key(|line| line.split(' ').nth(1).and_then(|n| n.trim_end_matches(':').parse::<u64>().ok()));
    let shown = failed.iter().take(40).cloned().collect::<Vec<_>>().join("\n");
    assert!(failed.is_empty(), "{} of the trees fail:\n{shown}", failed.len());
    if asked.is_none() {
        assert!(of(&counts.frames) > 0 && of(&counts.along) > 0 && of(&counts.exact) > 0, "nothing was checked");
        let free = of(&counts.exact) + of(&counts.stuck);
        assert!(of(&counts.stuck) * 100 <= free, "too much that nothing held was refused");
    }
}

#[test]
fn whatever_is_dragged_takes_along_what_is_in_it() {
    run("some", 0..150);
}

/// Some minutes in a release build.
#[test]
#[ignore = "thousands of assemblies; run it in a release build after a change to how parts are moved"]
fn whatever_is_dragged_in_thousands_of_assemblies() {
    run("many", 0..5000);
}

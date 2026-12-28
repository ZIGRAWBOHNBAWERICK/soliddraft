//! Keeps a part that a mate moves where it can be taken hold of.
//!
//! A mate says where a part's faces go and nothing about the rest of it, so the nearest answer
//! can put a cover inside the block it was meant to close. Real parts never fill the same
//! space, and a part can be taken hold of only when a straight line runs from somewhere on it
//! to the outside without meeting another part. Every edit of the mates compares each part it
//! moves before and after. One that comes to lie deeper in another part than it did, or behind
//! others from every side, is moved on along what the mates leave free, by the least that clears
//! it. Where they leave it no way out it stays where they say, and [`Reach`] tells of both. A
//! command from a tool or a script stays as it asked, and [`Reach`] tells what it buried.
//!
//! Every road on which mates place parts comes through [`AssemblyDocument::within_reach`]: an
//! edit of the mates or values, a mate that is shown, a motion that is kept, Update, another
//! configuration, a replaced part. Two parts are compared as a pair, so one that was in another
//! already hides nothing new, and what slides along with a part goes as one with it.
//!
//! Whether two parts share space is asked of their meshes as solids, as a guarded drag asks it
//! ([`sunk`]), and each mesh is made ready for that once. It is asked beside the window's thread
//! ([`AssemblyDocument::poll_reach`]), on the way guarded drags go.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

use glam::{DVec3, Vec3};

use serde::{Deserialize, Serialize};
use soliddraft_model::ValueTable;

use super::bodies::{self, Scope};
use super::command::Wanted;
use super::fit::directions;
use super::{MateEntry, MateId, MateRefusal};
use crate::bvh::{Ray, ray_box};
use crate::document::AssemblyDocument;
use crate::interference::geometry::{Solid, closed_solids};
use crate::interference::motion::{Answer, MotionAnswer, Task};
use crate::interference::{CLASH_MM, sunk};
use crate::mesh::{DisplayMesh, MeshBounds, SharedMesh};
use crate::occurrence::OccurrenceIndex;
use crate::path::OccurrencePath;
use crate::placement::{Aabb, Placement};
use crate::schema::Assembly;
use crate::timeline::{Frame, interrupted};

/// How far under its own surface a line of sight starts, in millimetres: a face that lies on
/// another part's face is then behind it.
const UNDER: f64 = 0.01;
/// The most triangles of a part that are looked at.
const SPOTS: usize = 128;
/// What a flat triangle is allowed at least, in millimetres: two parts are into each other from the
/// overlap a guarded drag stops at.
const ALLOWED: f64 = 0.5 * CLASH_MM;

/// How many slides are worked out for one part before it is said to have no way out.
const TRIES: usize = 24;
/// How much deeper two parts that were into each other have to be than before, as a share of it.
const DEEPER: f64 = 0.1;

/// What became of the parts the last edit of the mates would have left where nobody could take
/// hold of them.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Reach {
    /// Moved on, clear of the others.
    pub cleared: Vec<OccurrencePath>,
    /// Left inside or behind others: the mates leave them no way out.
    pub stuck: Vec<OccurrencePath>,
    /// Left inside or behind others, where the command put them: it did not come from the window.
    pub buried: Vec<OccurrencePath>,
    /// Where the parts were before the edit, while it is still to be found out what it buried.
    #[serde(skip)]
    from: Option<Poses>,
    /// Whether nothing is to be moved clear, only told of.
    #[serde(skip)]
    still: bool,
}

/// Where parts are, by occurrence.
type Poses = Vec<(OccurrencePath, Placement)>;

/// Asks what mates buried, of a copy of the document before they did: the mates and values that
/// placed the parts, where they put them and where the parts were.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ReachAsk {
    mates: Vec<MateEntry>,
    unresolved: Vec<MateId>,
    values: ValueTable,
    at: Frame,
    from: Poses,
    still: bool,
}

/// What came of it, and where the parts are then.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Reached {
    at: Frame,
    reach: Reach,
}

impl Reach {
    fn is_empty(&self) -> bool {
        self.cleared.is_empty() && self.stuck.is_empty() && self.buried.is_empty()
    }
}

/// A part as a candidate places it.
struct Placed {
    row: OccurrenceIndex,
    path: OccurrencePath,
    at: Placement,
    bounds: Aabb,
    mesh: SharedMesh,
}

/// A part's display mesh, and its bodies as closed solids.
type Known = (SharedMesh, Arc<Vec<Solid>>);

/// The bodies of the parts' display meshes as solids in their own frames, each made once: making one
/// takes far longer than asking it.
#[derive(Clone, Default)]
pub(crate) struct Solids(Arc<Mutex<HashMap<usize, Known>>>);

impl Solids {
    fn of(&self, mesh: &SharedMesh) -> Arc<Vec<Solid>> {
        // The mesh is kept with its solid, so its address stays its own.
        let key = Arc::as_ptr(mesh) as usize;
        let known = |all: &HashMap<usize, Known>| all.get(&key).map(|(_, solids)| solids.clone());
        if let Some(solid) = known(&self.0.lock().expect("the solids")) {
            return solid;
        }
        let solids = Arc::new(solids_of(mesh));
        self.0.lock().expect("the solids").insert(key, (mesh.clone(), solids.clone()));
        solids
    }

    /// Lets go of those no part shows any more.
    fn keep_shown(&self) {
        self.0.lock().expect("the solids").retain(|_, (mesh, _)| Arc::strong_count(mesh) > 1);
    }
}

fn solids_of(mesh: &DisplayMesh) -> Vec<Solid> {
    let corner = |i: u32| Vec3::from_array(mesh.positions[i as usize]).as_dvec3();
    let triangles: Vec<_> = mesh.indices.as_chunks::<3>().0.iter().map(|t| t.map(corner)).collect();
    let out = |t| flattened(mesh, t).max(0.0) + ALLOWED;
    let allowed: Vec<f64> = (0..triangles.len()).map(|t| if out(t).is_finite() { out(t) } else { ALLOWED }).collect();
    let faces = mesh.faces.iter().map(|f| f.first as usize..(f.first + f.count) as usize);
    let solid = |own: Vec<u32>| {
        let own_allowed: Vec<f64> = own.iter().map(|t| allowed[*t as usize]).collect();
        let most = own_allowed.iter().copied().fold(ALLOWED, f64::max);
        let triangles: Vec<_> = own.iter().map(|t| triangles[*t as usize]).collect();
        let faces = vec![0; triangles.len()];
        Solid::new(triangles, faces, most).known_to(own_allowed)
    };
    closed_solids(&triangles, faces).into_iter().map(solid).collect()
}

/// How far the flat triangles of a mesh cut inside the curved surface they stand for, in
/// millimetres: the height of an arc over its chord, from how far the surface turns along each
/// side of a triangle.
pub(crate) fn flattened(mesh: &DisplayMesh, triangle: usize) -> f64 {
    let corners = [0, 1, 2].map(|k| mesh.indices[triangle * 3 + k] as usize);
    let side = |a: usize, b: usize| {
        let at = |i: usize| Vec3::from_array(mesh.positions[i]);
        let way = |i: usize| Vec3::from_array(mesh.normals[i]);
        f64::from(at(a).distance(at(b))) * f64::from(way(a).angle_between(way(b))) / 8.0
    };
    let [a, b, c] = corners;
    side(a, b).max(side(b, c)).max(side(c, a))
}

impl Placed {
    /// Points spread over its surface, each with the way out of its material there.
    fn spots(&self) -> impl Iterator<Item = (DVec3, DVec3)> + '_ {
        let mesh = &self.mesh;
        // Every face has its share, so a large one does not leave a small one out.
        let each = (SPOTS / mesh.faces.len().max(1)).clamp(1, 8) as u32;
        let faces = mesh.faces.iter().step_by(mesh.faces.len().div_ceil(SPOTS).max(1));
        let triangles = faces.flat_map(move |f| {
            let n = each.min(f.count);
            (0..n).map(move |k| f.first + (2 * k + 1) * f.count / (2 * n))
        });
        triangles.filter_map(|t| {
            let corner = |k: u32| Vec3::from_array(mesh.positions[mesh.indices[(t * 3 + k) as usize] as usize]);
            let [a, b, c] = [corner(0), corner(1), corner(2)].map(Vec3::as_dvec3);
            let out = (b - a).cross(c - a).try_normalize()?;
            Some((self.at.apply((a + b + c) / 3.0), self.at.rotate(out)))
        })
    }
}

/// Every way along the edges, face diagonals and body diagonals of a cube.
fn ways_round() -> impl Iterator<Item = DVec3> {
    let steps = [-1.0, 0.0, 1.0];
    let all = steps
        .into_iter()
        .flat_map(move |x| steps.into_iter().flat_map(move |y| steps.into_iter().map(move |z| DVec3::new(x, y, z))));
    all.filter_map(DVec3::try_normalize)
}

/// How far `b` reaches along `way`.
fn reaches(b: &Aabb, way: DVec3) -> f64 {
    DVec3::select(way.cmpge(DVec3::ZERO), b.max, b.min).dot(way)
}

/// How far the boxes `own` go together along `way` to be clear of every box in `others`.
fn way_out(own: &[Aabb], others: &[Aabb], way: DVec3) -> Option<f64> {
    const TOUCHING: DVec3 = DVec3::splat(1e-6);
    let mut gone = 0.0;
    // Leaving one part can lead into the next.
    for _ in 0..64 {
        let on = own.iter().filter_map(|b| {
            let now = Aabb { min: b.min + way * gone, max: b.max + way * gone };
            // Parts side by side touch and are clear of each other.
            let within = Aabb { min: now.min + TOUCHING, max: now.max - TOUCHING };
            let far =
                others.iter().filter(|o| o.intersects(&within)).map(|o| reaches(o, way)).max_by(f64::total_cmp)?;
            Some(far + reaches(&now, -way))
        });
        let Some(on) = on.max_by(f64::total_cmp) else { return Some(gone) };
        gone += on;
    }
    None
}

impl AssemblyDocument {
    /// Every drawn part where `candidate` has it.
    fn placed_parts(&self, candidate: &Assembly) -> Vec<Placed> {
        let scope = Scope::new(candidate, &self.table, &self.store);
        (1..self.table.len() as u32)
            .map(OccurrenceIndex)
            .filter(|row| self.table.flags(*row).drawn_part())
            .filter_map(|row| {
                let path = self.table.path(row);
                let at = scope.world(&path)?;
                let mesh = self.store.get(self.table.definition(row)).mesh.clone()?;
                let still = at == self.table.world(row);
                let bounds = if still { self.table.bounds(row) } else { mesh.bounds().placed(&at) };
                Some(Placed { row, path, at, bounds, mesh })
            })
            .collect()
    }

    /// Whether what moves with `mover` is worse off in `now` than it was in `was`: into a part it was
    /// not in, or deeper in one it was, or hidden from every side where it was not. Two parts that
    /// moved as one are not asked about, whatever they share.
    fn worse(&self, was: &[Placed], now: &[Placed], mover: &OccurrencePath) -> bool {
        let (own, others): (Vec<&Placed>, Vec<&Placed>) = now.iter().partition(|p| p.path.starts_with(mover));
        let pairs = own.iter().flat_map(|a| others.iter().map(move |b| (*a, *b)));
        let near = pairs.filter(|(a, b)| a.bounds.intersects(&b.bounds));
        near.into_iter().any(|(a, b)| self.deeper(was, a, b)) || (self.hides(now, mover) && !self.hides(was, mover))
    }

    /// Whether `a` and `b` share space they did not in `was`, or are deeper into each other.
    fn deeper(&self, was: &[Placed], a: &Placed, b: &Placed) -> bool {
        let old = |p: &Placed| was.binary_search_by_key(&p.row, |w| w.row).ok().map(|i| &was[i]);
        let old = old(a).zip(old(b));
        let seen = |a: &Placed, b: &Placed| a.at.inverse().compose(&b.at);
        if old.is_some_and(|(x, y)| still(&seen(x, y), &seen(a, b))) {
            return false;
        }
        let (sa, sb) = (self.reach_solids.of(&a.mesh), self.reach_solids.of(&b.mesh));
        let Some(now) = sunk((&sa, &a.at), (&sb, &b.at)) else { return false };
        let old = old.filter(|(x, y)| x.bounds.intersects(&y.bounds));
        let before = old.and_then(|(x, y)| sunk((&sa, &x.at), (&sb, &y.at)));
        before.is_none_or(|before| now > before * (1.0 + DEEPER) + ALLOWED)
    }

    /// Whether what moves with `mover` shows from no side.
    fn hides(&self, parts: &[Placed], mover: &OccurrencePath) -> bool {
        let (own, others): (Vec<&Placed>, Vec<&Placed>) = parts.iter().partition(|p| p.path.starts_with(mover));
        let round = own.iter().fold(Aabb::EMPTY, |b, p| b.union(&p.bounds));
        if own.is_empty() || !others.iter().any(|o| o.bounds.intersects(&round)) {
            return false;
        }
        let far = parts.iter().fold(Aabb::EMPTY, |b, p| b.union(&p.bounds)).diagonal() + 1.0;
        let stops = |from: DVec3, way: DVec3| {
            others.iter().any(|o| {
                ray_box(&Ray { origin: from, direction: way }, &o.bounds).is_some() && {
                    let back = o.at.inverse();
                    let (from, to) = (back.apply(from), back.apply(from + way * far));
                    self.reach_solids.of(&o.mesh).iter().any(|solid| solid.stops(from, to))
                }
            })
        };
        let shows = |(at, out): (DVec3, DVec3)| {
            std::iter::once(out).chain(ways_round()).any(|way| !stops(at - out * UNDER, way))
        };
        !own.iter().any(|part| part.spots().any(shows))
    }

    /// What the last edit of the mates did to keep parts where they can be taken hold of. A mate
    /// that is shown counts.
    pub fn reach(&self) -> &Reach {
        &self.reach
    }

    /// Runs `edit`, an edit of the mates by someone at the window, who has to take hold of the
    /// parts afterwards: what it would bury is brought out where the mates leave it a way. A
    /// command from a tool or a script keeps the placement it asked for, and only tells.
    pub fn in_window<T>(&mut self, edit: impl FnOnce(&mut Self) -> T) -> T {
        let was = std::mem::replace(&mut self.in_window, true);
        let done = edit(self);
        self.in_window = was;
        done
    }

    /// From now on, whether what is done comes from someone at the window ([`Self::in_window`]).
    pub fn set_in_window(&mut self, on: bool) {
        self.in_window = on;
    }

    /// Has what edits at the window bury found out and moved clear beside this thread, by
    /// [`Self::poll_reach`]: comparing the parts can take long. The edit shows at once.
    pub fn set_reach_beside(&mut self, on: bool) {
        self.reach_beside = on;
    }

    /// Has `copy`, a copy of this document to work something out on, treat what mates bury as this
    /// one does, with the solids made here.
    pub(crate) fn share_reach(&self, copy: &mut AssemblyDocument) {
        (copy.in_window, copy.reach_beside) = (self.in_window, self.reach_beside);
        copy.reach_solids = self.reach_solids.clone();
    }

    /// Adds what an edit did to keep parts where they can be taken hold of.
    pub(crate) fn add_reach(&mut self, reach: Reach) {
        self.reach_news |= !self.previewing && !reach.is_empty();
        self.reach.cleared.extend(reach.cleared);
        self.reach.stuck.extend(reach.stuck);
        self.reach.buried.extend(reach.buried);
        if reach.from.is_some() {
            self.reach_turn += 1;
            // Where they were before the first of several edits is how they were put there.
            self.reach.still &= self.reach.from.is_some();
            self.reach.still |= reach.still;
            self.reach.from = self.reach.from.take().or(reach.from);
        }
    }

    /// Forgets what the last edit did, and what is still to be found out about it.
    pub(crate) fn forget_reach(&mut self) {
        (self.reach, self.reach_news) = Default::default();
        self.reach_turn += 1;
    }

    /// The same before another edit: what an earlier one buried is still to be found out.
    pub(crate) fn restart_reach(&mut self) {
        let (from, still) = (self.reach.from.take(), self.reach.still);
        self.forget_reach();
        (self.reach.from, self.reach.still) = (from, still);
    }

    /// Whether [`Self::poll_reach`] has an answer to come.
    pub fn reach_pending(&self) -> bool {
        self.reach.from.is_some() && !self.posed_otherwise()
    }

    /// Whether the view has the parts elsewhere for now: they are compared when that ends.
    fn posed_otherwise(&self) -> bool {
        self.drag.is_some() || self.exploded || self.posed
    }

    /// Finds out beside this thread what the last edit at the window buried, and moves it clear once
    /// that is known: in what is shown, or in the edit's own undo step. True when it was.
    pub fn poll_reach(&mut self) -> bool {
        if let Some((turn, job)) = &self.reach_job {
            let Some(answer) = job.take(&mut self.certified) else { return false };
            let asked = *turn == self.reach_turn;
            self.reach_job = None;
            if asked && self.reach_pending() {
                self.take_reached(match answer {
                    Ok(MotionAnswer(Answer::Reach(reached))) => Some(*reached),
                    _ => None,
                });
                return true;
            }
        }
        if !self.reach_pending() || self.is_loading() {
            return false;
        }
        let Some(ask) = self.reach_ask() else { return false };
        // A host takes the document once for all that is asked of it, such as each letter typed.
        let revision = self.revision();
        let mut rig = self.reach_rig.take().filter(|(of, _)| *of == revision).map(|(_, rig)| rig);
        let started = self.start_check(Task::Reach(Box::new(ask.clone())), &mut rig);
        self.reach_rig = rig.map(|rig| (revision, rig));
        match started {
            Ok(job) => {
                self.reach_job = Some((self.reach_turn, job));
                false
            }
            // Without a thread or a worker to do it, here.
            Err(_) => {
                let reached = self.reached(&ask).ok();
                self.take_reached(reached);
                true
            }
        }
    }

    fn reach_ask(&self) -> Option<ReachAsk> {
        let placed = self.preview.as_ref().map_or(&*self.assembly, |p| p.candidate());
        let mut base = self.assembly.clone();
        base.mates.clone_from(&placed.mates);
        Some(ReachAsk {
            mates: placed.mates.clone(),
            unresolved: placed.unresolved_mates.clone(),
            values: placed.values.clone(),
            at: Frame::of(&base, placed, Vec::new()),
            from: self.reach.from.clone()?,
            still: self.reach.still,
        })
    }

    /// Answers `ask`, here and now.
    pub(crate) fn reached(&mut self, ask: &ReachAsk) -> Result<Reached, MateRefusal> {
        let mut asked = self.assembly.clone();
        asked.mates.clone_from(&ask.mates);
        asked.unresolved_mates.clone_from(&ask.unresolved);
        asked.values.clone_from(&ask.values);
        let start = ask.at.onto(&asked)?;
        let (clear, reach) = self.compared(start.clone(), &ask.from, !ask.still);
        Ok(Reached { at: Frame::of(&start, &clear, Vec::new()), reach })
    }

    /// Takes the answer: nothing when it could not be found out.
    fn take_reached(&mut self, reached: Option<Reached>) {
        self.reach.from = None;
        let Some(Reached { at, mut reach }) = reached else { return };
        if !reach.cleared.is_empty() && self.move_clear(&at).is_err() {
            reach.stuck.append(&mut reach.cleared);
        }
        self.add_reach(reach);
    }

    /// Moves the parts where `at` has them, in the mate that is shown or in the last undo step.
    fn move_clear(&mut self, at: &Frame) -> Result<(), MateRefusal> {
        if let Some(shown) = self.preview.clone() {
            let mut clear = at.onto(shown.candidate())?;
            self.refresh_mechanical(&mut clear, None)?;
            self.show_instead(shown, clear);
            return Ok(());
        }
        let mut clear = at.onto(&self.assembly)?;
        self.refresh_mechanical(&mut clear, None)?;
        let status = self.solver_status.clone();
        if !self.publish_with_last(clear)? {
            self.solver_status = status;
        }
        Ok(())
    }

    /// Whether [`Self::reach`] has something of an edit that was not told yet. Asking tells it.
    pub fn take_reach_news(&mut self) -> bool {
        std::mem::take(&mut self.reach_news)
    }

    /// `candidate`, which mates have placed, with each part they buried brought out again where
    /// they leave it a way.
    pub(crate) fn within_reach(&mut self, candidate: Assembly) -> (Assembly, Reach) {
        // How a part lay before is how it was put there.
        let from: Poses = self.placed_parts(&self.assembly).into_iter().map(|p| (p.path, p.at)).collect();
        if !(self.in_window && self.reach_beside) {
            return self.compared(candidate, &from, self.in_window && !self.reach_still);
        }
        let parts = self.placed_parts(&candidate);
        let news = !moved(&placed_at(&parts, &from), &parts).is_empty();
        let reach = Reach { from: news.then_some(from), still: self.reach_still, ..Reach::default() };
        (candidate, reach)
    }

    /// The same found out here, with the parts at `from` before. Without `slide` it only tells.
    fn compared(&mut self, candidate: Assembly, from: &Poses, slide: bool) -> (Assembly, Reach) {
        let parts = self.placed_parts(&candidate);
        let before = placed_at(&parts, from);
        let movers = self.movers_of(&candidate, &moved(&before, &parts));
        self.reach_solids.keep_shown();
        let mut reach = Reach::default();
        let (mut out, mut parts) = (candidate, parts);
        for mover in movers {
            if !self.worse(&before, &parts, &mover) {
                continue;
            }
            if !slide {
                reach.buried.push(mover);
                continue;
            }
            match self.brought_out(&out, &before, &parts, &mover) {
                Some(clear) => {
                    out = clear;
                    parts = self.placed_parts(&out);
                    reach.cleared.push(mover);
                }
                None => reach.stuck.push(mover),
            }
        }
        (out, reach)
    }

    /// The ways what moves with `mover` might slide under the mates that hold it: along what they
    /// read and square to it. The solver says which it may.
    fn slides(&self, candidate: &Assembly, mover: &OccurrencePath) -> Vec<DVec3> {
        let scope = Scope::new(candidate, &self.table, &self.store);
        let own = candidate.known_mates().filter(|m| m.ends().iter().any(|e| scope.mover(e.path) == *mover));
        let mut ways: Vec<DVec3> = Vec::new();
        for read in own.flat_map(|m| directions(m, |path| scope.world(path))).chain([DVec3::Z]) {
            let across = [DVec3::X, DVec3::Y, DVec3::Z].into_iter().min_by(|a, b| {
                let along = |v: &DVec3| v.dot(read).abs();
                along(a).total_cmp(&along(b))
            });
            let u = read.cross(across.unwrap_or(DVec3::X)).normalize_or_zero();
            for way in [read, u, read.cross(u)] {
                if way != DVec3::ZERO && !ways.iter().any(|w| w.dot(way).abs() > 1.0 - 1e-9) {
                    ways.push(way);
                }
            }
        }
        ways.iter().flat_map(|w| [*w, -*w]).collect()
    }

    /// What moves the parts in `rows`.
    fn movers_of(&self, truth: &Assembly, rows: &BTreeSet<OccurrenceIndex>) -> BTreeSet<OccurrencePath> {
        let scope = Scope::new(truth, &self.table, &self.store);
        rows.iter().map(|row| scope.mover(&self.table.path(*row))).collect()
    }

    /// The parts that may come along when `mover` slides: its own, and those that mates tie to it,
    /// straight or through others, unless they are fixed.
    fn tied(&self, truth: &Assembly, parts: &[Placed], mover: &OccurrencePath) -> BTreeSet<OccurrenceIndex> {
        let scope = Scope::new(truth, &self.table, &self.store);
        let mates: Vec<BTreeSet<OccurrencePath>> =
            truth.known_mates().map(|m| m.ends().iter().map(|e| scope.mover(e.path)).collect()).collect();
        let mut all = BTreeSet::from([mover.clone()]);
        loop {
            let ends = mates.iter().filter(|ends| !ends.is_disjoint(&all)).flatten();
            let more: Vec<_> = ends.filter(|m| !all.contains(*m) && !scope.fixed(m)).cloned().collect();
            if more.is_empty() {
                break;
            }
            all.extend(more);
        }
        parts.iter().map(|p| p.row).filter(|row| all.contains(&scope.mover(&self.table.path(*row)))).collect()
    }

    /// `from` with `mover` slid by `by`, and what comes along where the mates take it, or nothing
    /// when they do not let it go there.
    fn slid(&mut self, from: &Assembly, mover: &OccurrencePath, by: DVec3) -> Option<Assembly> {
        let (frame, at) = {
            let scope = Scope::new(from, &self.table, &self.store);
            (scope.frame(mover)?, scope.world(mover)?)
        };
        let target = Placement { translation: at.translation + by, ..at };
        let mut wish = from.clone();
        let local = frame.inverse().compose(&target);
        match Self::owner(mover) {
            Ok(id) => wish.component_mut(id)?.placement = local,
            Err(path) => wish.override_mut(&path).placement = Some(local),
        }
        let moved = BTreeSet::from([mover.clone()]);
        let solved = self.solve_drag_truth(from, &wish, mover, &moved, Wanted::Place { previous: at }).ok()?;
        let scope = Scope::new(&wish, &self.table, &self.store);
        let kept = bodies::locals(&scope, &solved.poses);
        bodies::keep(&mut wish, kept);
        wish.heading = solved.heading;
        let there = Scope::new(&wish, &self.table, &self.store).world(mover)?;
        (there.translation.distance(target.translation) < 1e-6).then_some(wish)
    }

    /// `from` with `mover` slid the shortest free way out of the parts that hide it. What comes
    /// along goes as one with it: it is nothing to get clear of, and no part that moved may end up
    /// worse than it was `before` the edit. `parts` is where `from` has them.
    fn brought_out(
        &mut self,
        from: &Assembly,
        before: &[Placed],
        parts: &[Placed],
        mover: &OccurrencePath,
    ) -> Option<Assembly> {
        /// A way to try: how far it goes, with the parts taken to come along, and whether those
        /// are to be clear of the rest too.
        struct Try {
            way: DVec3,
            far: f64,
            along: BTreeSet<OccurrenceIndex>,
            whole: bool,
        }
        let own: BTreeSet<OccurrenceIndex> =
            parts.iter().filter(|p| p.path.starts_with(mover)).map(|p| p.row).collect();
        let far = |way: DVec3, along: &BTreeSet<OccurrenceIndex>, whole: bool| {
            let boxes = |of: &dyn Fn(&OccurrenceIndex) -> bool| -> Vec<Aabb> {
                parts.iter().filter(|p| of(&p.row)).map(|p| p.bounds).collect()
            };
            let clear = if whole { along } else { &own };
            way_out(&boxes(&|row| clear.contains(row)), &boxes(&|row| !along.contains(row)), way)
        };
        let aim = |way, along: BTreeSet<OccurrenceIndex>, whole| {
            Some(Try { way, far: far(way, &along, whole)?, along, whole })
        };
        // Taking all that may come along gives the least each way can be.
        let tied = self.tied(from, parts, mover);
        let mut tries: Vec<Try> =
            self.slides(from, mover).into_iter().filter_map(|way| aim(way, tied.clone(), false)).collect();
        for _ in 0..TRIES {
            if interrupted() {
                return None;
            }
            let next = (0..tries.len()).min_by(|a, b| tries[*a].far.total_cmp(&tries[*b].far))?;
            let Try { way, far, along, whole } = tries.swap_remove(next);
            let Some(wish) = self.slid(from, mover, way * far) else { continue };
            let there = self.placed_parts(&wish);
            let came: BTreeSet<OccurrenceIndex> = own.union(&moved(parts, &there)).copied().collect();
            if came != along {
                let again = aim(way, came.clone(), whole);
                if again.as_ref().is_none_or(|again| (again.far - far).abs() > 1e-9) {
                    tries.extend(again);
                    continue;
                }
            }
            let fine = self.movers_of(&wish, &came).iter().all(|m| {
                // One the edit buried itself has its own turn.
                !self.worse(before, &there, m) || (m != mover && !self.worse(parts, &there, m))
            });
            if fine {
                return Some(wish);
            }
            if !whole && came != own {
                tries.extend(aim(way, came, true));
            }
        }
        None
    }
}

/// `parts` where they were by `from`, those that were there.
fn placed_at(parts: &[Placed], from: &Poses) -> Vec<Placed> {
    let from: HashMap<&OccurrencePath, &Placement> = from.iter().map(|(path, at)| (path, at)).collect();
    let was = parts.iter().filter_map(|p| {
        let at = **from.get(&p.path)?;
        let bounds = if at == p.at { p.bounds } else { p.mesh.bounds().placed(&at) };
        Some(Placed { row: p.row, path: p.path.clone(), at, bounds, mesh: p.mesh.clone() })
    });
    was.collect()
}

/// The parts that are elsewhere in `now` than in `was`.
fn moved(was: &[Placed], now: &[Placed]) -> BTreeSet<OccurrenceIndex> {
    let old: BTreeMap<OccurrenceIndex, Placement> = was.iter().map(|p| (p.row, p.at)).collect();
    now.iter().filter(|p| old.get(&p.row).is_none_or(|at| !still(at, &p.at))).map(|p| p.row).collect()
}

/// Whether two placements are one, but for rounding.
fn still(a: &Placement, b: &Placement) -> bool {
    a.translation.distance(b.translation) <= 1e-9 && 1.0 - a.rotation.dot(b.rotation).abs() <= 1e-15
}

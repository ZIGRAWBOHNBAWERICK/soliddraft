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

use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};

use glam::{DVec3, Vec3};

use super::bodies::{self, Scope};
use super::fit::directions;
use crate::bvh::{Ray, ray_box};
use crate::document::AssemblyDocument;
use crate::interference::geometry::Solid;
use crate::mesh::{DisplayMesh, MeshBounds, SharedMesh};
use crate::occurrence::OccurrenceIndex;
use crate::path::OccurrencePath;
use crate::placement::{Aabb, Placement};
use crate::schema::Assembly;

/// How far under its own surface a line of sight starts, in millimetres: a face that lies on
/// another part's face is then behind it.
const UNDER: f64 = 0.01;
/// The most triangles of a part that are looked at.
const SPOTS: usize = 128;
/// How deep one part goes into another before the two are said to fill the same space, in
/// millimetres, over what flat triangles are out by on their curved faces.
const INTO: f64 = 0.05;

/// How many slides are worked out for one part before it is said to have no way out.
const TRIES: usize = 24;
/// How much more of a part has to lie in others than before to be deeper in them.
const DEEPER: f64 = 0.1;

/// What became of the parts the last edit of the mates would have left where nobody could take
/// hold of them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reach {
    /// Moved on, clear of the others.
    pub cleared: Vec<OccurrencePath>,
    /// Left inside or behind others: the mates leave them no way out.
    pub stuck: Vec<OccurrencePath>,
    /// Left inside or behind others, where the command put them: it did not come from the window.
    pub buried: Vec<OccurrencePath>,
}

impl Reach {
    fn is_empty(&self) -> bool {
        self.cleared.is_empty() && self.stuck.is_empty() && self.buried.is_empty()
    }
}

/// How what moves together lies among the other parts.
#[derive(Clone, Debug, Default, PartialEq)]
struct Buried {
    /// Each part of it with each other part that fills space it does too, and the share of the
    /// one, or of the other, that does.
    inside: Vec<([OccurrenceIndex; 2], f64)>,
    /// It shows from no side.
    hidden: bool,
}

impl Buried {
    fn deeper_than(&self, before: &Buried) -> bool {
        let was = |pair: &[OccurrenceIndex; 2]| before.inside.iter().find(|(p, _)| p == pair).map(|(_, share)| *share);
        let entered = self.inside.iter().any(|(pair, now)| was(pair).is_none_or(|was| *now > was + DEEPER));
        entered || (self.hidden && !before.hidden)
    }
}

/// A part as a candidate places it.
struct Placed {
    row: OccurrenceIndex,
    at: Placement,
    bounds: Aabb,
    mesh: SharedMesh,
    solid: OnceCell<Solid>,
}

/// How far the flat triangles of a mesh cut inside the curved surface they stand for, in
/// millimetres: the height of an arc over its chord, from how far the surface turns along each
/// side of a triangle.
fn flattened(mesh: &DisplayMesh, triangle: usize) -> f64 {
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
    /// Whether it stands in the way of the line from `from` along `way`.
    fn blocks(&self, from: DVec3, way: DVec3) -> bool {
        let back = self.at.inverse();
        ray_box(&Ray { origin: from, direction: way }, &self.bounds).is_some()
            && self.mesh.ray(back.apply(from).as_vec3(), back.rotate(way).as_vec3()).is_some()
    }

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

    /// The share of it that lies deeper in `other` than flat triangles can be out by.
    fn enters(&self, other: &Placed) -> f64 {
        let deep = INTO + self.solid().chord + other.solid().chord;
        let back = other.at.inverse();
        let (mut all, mut within) = (0.0, 0.0);
        for (at, _) in self.spots() {
            all += 1.0;
            let p = back.apply(at);
            if other.bounds.contains(at)
                && other.solid().contains(p) == Some(true)
                && other.solid().surface_distance(p, deep) >= deep
            {
                within += 1.0;
            }
        }
        if all > 0.0 { within / all } else { 0.0 }
    }

    /// Its mesh to measure in, in the part's frame, and how far that is from its true surface.
    fn solid(&self) -> &Solid {
        self.solid.get_or_init(|| {
            let mesh = &self.mesh;
            let corner = |i: u32| Vec3::from_array(mesh.positions[i as usize]).as_dvec3();
            let triangles = mesh.indices.as_chunks::<3>().0.iter().map(|t| t.map(corner)).collect();
            let flat = (0..mesh.triangle_count()).map(|t| flattened(mesh, t)).filter(|v| v.is_finite());
            Solid::new(triangles, vec![0; mesh.triangle_count()], flat.fold(0.0, f64::max))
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

/// How `own` lies among `others`.
fn buried(own: &[&Placed], others: &[&Placed]) -> Buried {
    let round = own.iter().fold(Aabb::EMPTY, |b, p| b.union(&p.bounds));
    let near: Vec<&Placed> = others.iter().copied().filter(|o| o.bounds.intersects(&round)).collect();
    if near.is_empty() {
        return Buried::default();
    }
    let pairs = own.iter().flat_map(|part| near.iter().map(move |o| (part, o)));
    let shares = pairs.map(|(part, o)| ([part.row, o.row], part.enters(o).max(o.enters(part))));
    let inside = shares.filter(|(_, share)| *share > 0.0).collect();
    let hidden = |from: DVec3, way: DVec3| others.iter().any(|o| o.blocks(from, way));
    let shows =
        |(at, out): (DVec3, DVec3)| std::iter::once(out).chain(ways_round()).any(|way| !hidden(at - out * UNDER, way));
    Buried { inside, hidden: !own.iter().any(|part| part.spots().any(shows)) }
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
                let at = scope.world(&self.table.path(row))?;
                let mesh = self.store.get(self.table.definition(row)).mesh.clone()?;
                let still = at == self.table.world(row);
                let bounds = if still { self.table.bounds(row) } else { mesh.bounds().placed(&at) };
                Some(Placed { row, at, bounds, mesh, solid: OnceCell::new() })
            })
            .collect()
    }

    /// How what moves with `mover` lies among the rest of `parts`.
    fn lies_among(&self, parts: &[Placed], mover: &OccurrencePath) -> Buried {
        let (own, others): (Vec<_>, Vec<_>) = parts.iter().partition(|p| self.table.path(p.row).starts_with(mover));
        if own.is_empty() { Buried::default() } else { buried(&own, &others) }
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

    /// Adds what an edit did to keep parts where they can be taken hold of.
    pub(crate) fn found(&mut self, reach: Reach) {
        self.reach_news |= !self.previewing && !reach.is_empty();
        self.reach.cleared.extend(reach.cleared);
        self.reach.stuck.extend(reach.stuck);
        self.reach.buried.extend(reach.buried);
    }

    /// Whether [`Self::reach`] has something of an edit that was not told yet. Asking tells it.
    pub fn take_reach_news(&mut self) -> bool {
        std::mem::take(&mut self.reach_news)
    }

    /// `candidate`, which mates have placed, with each part they buried brought out again where
    /// they leave it a way.
    pub(crate) fn within_reach(&mut self, candidate: Assembly) -> (Assembly, Reach) {
        let parts = self.placed_parts(&candidate);
        // How a part lay before is how it was put there.
        let before = self.placed_parts(&self.assembly);
        let movers = self.movers_of(&candidate, &moved(&before, &parts));
        let mut reach = Reach::default();
        let (mut out, mut parts) = (candidate, parts);
        for mover in movers {
            let now = self.lies_among(&parts, &mover);
            if now == Buried::default() {
                continue;
            }
            if !now.deeper_than(&self.lies_among(&before, &mover)) {
                continue;
            }
            if !self.in_window {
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
        let solved = self.solve_drag_truth(from, &wish, mover, at).ok()?;
        let scope = Scope::new(&wish, &self.table, &self.store);
        let kept = bodies::locals(&scope, &solved.placements);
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
            parts.iter().map(|p| p.row).filter(|row| self.table.path(*row).starts_with(mover)).collect();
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
                let now = self.lies_among(&there, m);
                // One the edit buried itself has its own turn.
                let of_its_own = || m != mover && !now.deeper_than(&self.lies_among(parts, m));
                !now.deeper_than(&self.lies_among(before, m)) || of_its_own()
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

/// The parts that are elsewhere in `now` than in `was`.
fn moved(was: &[Placed], now: &[Placed]) -> BTreeSet<OccurrenceIndex> {
    let still = |a: &Placement, b: &Placement| {
        a.translation.distance(b.translation) <= 1e-9 && 1.0 - a.rotation.dot(b.rotation).abs() <= 1e-15
    };
    let old: BTreeMap<OccurrenceIndex, Placement> = was.iter().map(|p| (p.row, p.at)).collect();
    now.iter().filter(|p| old.get(&p.row).is_none_or(|at| !still(at, &p.at))).map(|p| p.row).collect()
}

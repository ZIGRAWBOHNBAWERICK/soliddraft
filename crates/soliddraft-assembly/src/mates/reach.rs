//! Keeps a part that a mate moves where it can be taken hold of.
//!
//! A mate says where a part's faces go and nothing about the rest of it, so the nearest answer
//! can put a cover inside the block it was meant to close. Real parts never fill the same
//! space, and a part can be taken hold of only when a straight line runs from somewhere on it
//! to the outside without meeting another part. A part that a mate moves into another one, or
//! behind others from every side, is therefore moved on along what the mates leave free, by
//! the least that clears it. A part the mates place fully stays where they say.

use std::cell::OnceCell;
use std::collections::BTreeSet;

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

    /// Whether some of it lies deeper in `other` than flat triangles can be out by.
    fn enters(&self, other: &Placed) -> bool {
        let deep = INTO + self.solid().chord + other.solid().chord;
        let back = other.at.inverse();
        self.spots().filter(|(at, _)| other.bounds.contains(*at)).any(|(at, _)| {
            let p = back.apply(at);
            other.solid().contains(p) == Some(true) && other.solid().surface_distance(p, deep) >= deep
        })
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

/// Whether `own` fills space that is another part's, or shows from no side.
fn lost(own: &[&Placed], others: &[&Placed]) -> bool {
    let round = own.iter().fold(Aabb::EMPTY, |b, p| b.union(&p.bounds));
    let near: Vec<&Placed> = others.iter().copied().filter(|o| o.bounds.intersects(&round)).collect();
    if near.is_empty() {
        return false;
    }
    let inside = |part: &Placed| near.iter().any(|o| part.enters(o) || o.enters(part));
    let hidden = |from: DVec3, way: DVec3| others.iter().any(|o| o.blocks(from, way));
    let shows =
        |(at, out): (DVec3, DVec3)| std::iter::once(out).chain(ways_round()).any(|way| !hidden(at - out * UNDER, way));
    own.iter().any(|part| inside(part)) || !own.iter().any(|part| part.spots().any(shows))
}

/// How far `b` reaches along `way`.
fn reaches(b: &Aabb, way: DVec3) -> f64 {
    DVec3::select(way.cmpge(DVec3::ZERO), b.max, b.min).dot(way)
}

/// How far `own` goes along `way` to be clear of every box in `others`.
fn way_out(own: Aabb, others: &[&Placed], way: DVec3) -> Option<f64> {
    const TOUCHING: DVec3 = DVec3::splat(1e-6);
    let mut gone = 0.0;
    // Leaving one part can lead into the next.
    for _ in 0..16 {
        let now = Aabb { min: own.min + way * gone, max: own.max + way * gone };
        // Parts side by side touch and are clear of each other.
        let within = Aabb { min: now.min + TOUCHING, max: now.max - TOUCHING };
        let met = others.iter().filter(|o| o.bounds.intersects(&within));
        let Some(far) = met.map(|o| reaches(&o.bounds, way)).max_by(f64::total_cmp) else { return Some(gone) };
        gone += far + reaches(&now, -way);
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

    /// Whether what moves with `mover` is lost among the rest of `parts`.
    fn loses(&self, parts: &[Placed], mover: &OccurrencePath) -> bool {
        let (own, others): (Vec<_>, Vec<_>) = parts.iter().partition(|p| self.table.path(p.row).starts_with(mover));
        !own.is_empty() && lost(&own, &others)
    }

    /// `candidate` with each part that its new mate loses brought out again, where the mates
    /// leave it a way.
    pub(super) fn within_reach(&mut self, candidate: Assembly) -> Assembly {
        let parts = self.placed_parts(&candidate);
        let scope = Scope::new(&candidate, &self.table, &self.store);
        let moved = parts.iter().filter(|p| p.at != self.table.world(p.row));
        let movers: BTreeSet<OccurrencePath> = moved.map(|p| scope.mover(&self.table.path(p.row))).collect();
        if movers.is_empty() {
            return candidate;
        }
        let mut before = None;
        let mut out = candidate;
        for mover in movers {
            let parts = self.placed_parts(&out);
            if !self.loses(&parts, &mover) {
                continue;
            }
            // One that was there already was put there.
            let before = before.get_or_insert_with(|| self.placed_parts(&self.assembly));
            if self.loses(before, &mover) {
                continue;
            }
            if let Some(clear) = self.brought_out(&out, &parts, &mover) {
                out = clear;
            }
        }
        out
    }

    /// The ways a part might slide under the mates `candidate` adds: along what they read and
    /// square to it. The solver says which it may.
    fn slides(&self, candidate: &Assembly) -> Vec<DVec3> {
        let scope = Scope::new(candidate, &self.table, &self.store);
        let new = candidate.known_mates().filter(|m| !self.assembly.known_mates().any(|old| old.id() == m.id()));
        let mut ways: Vec<DVec3> = Vec::new();
        for read in new.flat_map(|m| directions(m, |path| scope.world(path))).chain([DVec3::Z]) {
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

    /// `from` with what moves with `mover` slid the shortest free way out of the parts that
    /// hide it.
    fn brought_out(&mut self, from: &Assembly, parts: &[Placed], mover: &OccurrencePath) -> Option<Assembly> {
        let (own, others): (Vec<_>, Vec<_>) = parts.iter().partition(|p| self.table.path(p.row).starts_with(mover));
        let round = own.iter().fold(Aabb::EMPTY, |b, p| b.union(&p.bounds));
        let ways = self.slides(from).into_iter();
        let mut ways: Vec<(f64, DVec3)> = ways.filter_map(|w| Some((way_out(round, &others, w)?, w))).collect();
        ways.sort_by(|a, b| a.0.total_cmp(&b.0));
        let (frame, at) = {
            let scope = Scope::new(from, &self.table, &self.store);
            (scope.frame(mover)?, scope.world(mover)?)
        };
        ways.into_iter().find_map(|(far, way)| {
            let target = Placement { translation: at.translation + way * far, ..at };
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
            let went = there.translation.distance(target.translation) < 1e-6;
            (went && !self.loses(&self.placed_parts(&wish), mover)).then_some(wish)
        })
    }
}

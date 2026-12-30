//! How deep two solids are into each other: the one answer behind the interference check, guarded
//! drags and the clashes of a motion.
//!
//! The depth is the radius of the largest ball that fits in the material two solids share, the
//! largest over all points of the lesser of the two distances to the solids' surfaces. It needs no
//! faces that cross, no convex pieces and no direction to push in, so it means the same for any
//! two solids. When every point of a mesh is within h of the solid it stands for, that distance is
//! off by at most h everywhere, so the depth of two meshes is that of their solids to within the
//! larger h, however fine or coarse the triangles are. That is what makes it an answer about the
//! solids and not about a pair of their triangles.
//!
//! The question asked is whether a point is inside both meshes and farther from every triangle than
//! that triangle may be from its face: whether the solids drawn in by what their meshes leave open
//! still meet. Such a point is proven to be in both solids, so parts that only touch never clash.
//! And a ball twice as large as what is left open is always found: [`CLASH_MM`].
//!
//! Penetration depth, the shortest way out (Cameron, *Enhancing GJK*, 1997, for convex solids;
//! Zhang, Kim, Varadhan and Manocha, *Generalized Penetration Depth Computation*, 2007), costs a
//! Minkowski sum for solids that are not convex and has no bound over a motion. Inner spheres
//! (Weller and Zachmann, *Inner Sphere Trees*, 2009, after Hubbard, 1996) see an overlap only where a
//! sphere was packed, which is not near a surface. The ball is what both are after for the question
//! asked here, and it can be bounded.
//!
//! The search divides space, as branch and bound does. A box is done with when a proof shows that
//! no such point is in it, at any time of a stretch of motion:
//!
//! - it is outside one of the solids, or within reach of one triangle of it;
//! - along some direction the two solids' material in the box overlaps by no more than is drawn in;
//! - neither reaches farther behind any face of the other than is drawn in of both. The way from a
//!   point of a solid to its surface leaves through the front of some face, so the point is behind
//!   one, and that holds in a corner where no one direction parts them, or along the rim of a hole
//!   that a bolt's head rests on.
//!
//! A flush face, a shaft in its hole or a block in its corner takes few boxes, as large as the
//! faces allow, since the proofs ask nothing of the triangles' size.
//!
//! Surfaces that enclose nothing are asked about too: their material is their own points, so the
//! same proofs hold, and what is looked for is a point of theirs that is that deep in the solid.

use std::collections::VecDeque;

use glam::DVec3;

use super::DistanceBounds;
use super::geometry::{Bounds, Inside, Solid, on_triangle};
use super::sweep::{Map, off};

/// The overlap from which a drag stops and a motion lists a clash, in millimetres: the width of a
/// ball that fits in what two parts share. One that is less may be passed over by both, as parts
/// that touch are; the interference check tells it all the same when it knows the exact solids'
/// overlap. It is four times what a mesh of [`super::DEFAULT_CHORD_MM`] leaves open, for parts up to a
/// metre.
pub const CLASH_MM: f64 = 0.05;

/// The most triangles of one solid that are weighed in one box; one with more is divided.
const WEIGHED: usize = 64;
/// And in a box through which the parts move farther than it is long, so many times more.
const PASSING: usize = 8;
/// So many times more triangles than that may have boxes that meet a box, some without being in it.
const CROWD: usize = 3;
/// A box no longer than this many times what is drawn in is weighed whatever is in it: no smaller
/// one has fewer of the triangles that meet in a point.
const POINT: f64 = 16.0;
/// The most pairs of a face and a corner that are compared to see what is behind the faces.
const COMPARED: usize = 200_000;
/// A box is looked at with so many times as much round it as is drawn in.
const WIDER: f64 = 1.0 + 1.0 / 64.0;
/// A box is not divided along an edge shorter than this share of what is drawn in. What is left
/// then is deeper by no more than that, if at all, and counts as not deep enough.
const SMALL: f64 = 1.0 / 64.0;
/// The most boxes looked at where the parts stand. Few places take more than a thousand.
pub(super) const STANDING: usize = 60_000;

/// How much of what the meshes leave open is drawn in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Level {
    /// All of it: the parts are into each other.
    Clash,
    /// Half of it, more than the meshes of two parts that touch are ever into each other: a clash
    /// that began lasts as long as this.
    Lasting,
    /// A tenth of it: about where the meshes begin to touch.
    Trace,
}

impl Level {
    fn share(self) -> f64 {
        match self {
            Level::Clash => 1.0,
            Level::Lasting => 0.5,
            Level::Trace => 0.1,
        }
    }
}

/// A solid as the search sees it, in the frame the boxes are in.
#[derive(Clone, Copy)]
pub(super) struct Shape<'a> {
    pub solid: &'a Solid,
    /// Whether the material is all that is outside the solid.
    pub hollow: bool,
    /// Where it is, at the middle of its movement.
    pub at: Map,
    /// How it moves, when it does.
    pub moves: Option<Moves>,
    /// How it moves as the one that moves sees it, when another does.
    pub seen: Option<Moves>,
}

impl<'a> Shape<'a> {
    pub fn standing(solid: &'a Solid, at: Map) -> Shape<'a> {
        Shape { solid, hollow: false, at, moves: None, seen: None }
    }

    /// Whether it is surfaces, whose only points are those on them.
    fn sheet(&self) -> bool {
        self.solid.inside == Inside::Nothing
    }
}

/// Where the points of a shape go from where they are halfway, by maps of the boxes' frame: a
/// point is always in the hull of the three it is taken to, but for a little.
#[derive(Clone, Copy)]
pub(super) struct Moves([Map; 3]);

impl Moves {
    /// From the start, the parabola's middle control point and the end.
    pub fn new(from_middle: [Map; 3]) -> Moves {
        Moves(from_middle)
    }

    /// Maps whose points' hull holds the parabola more closely than the three do, the more of them
    /// the more it bends in the box: its parts' own control points, by the parabola's blossom.
    fn closely(&self, b: &Bounds) -> Vec<Map> {
        let most = [DVec3::X, DVec3::Y, DVec3::Z].map(|n| self.0[1].along(n, b)).into_iter().fold(0.0, f64::max);
        // Halved once, what the hull adds is a quarter.
        let parts = if most <= 2e-3 {
            return self.0.into();
        } else if most <= 8e-3 {
            2
        } else {
            4
        };
        let blossom = |s: f64, t: f64| {
            let [a, q, z] = self.0;
            Map::sum(&[((1.0 - s) * (1.0 - t), a), ((1.0 - s) * t + s * (1.0 - t), q), (s * t, z)])
        };
        let at = |k: usize| k as f64 / parts as f64;
        let ends = (0..=parts).map(|k| blossom(at(k), at(k)));
        ends.chain((0..parts).map(|k| blossom(at(k), at(k + 1)))).collect()
    }

    /// How far a point is ever from the hull along the unit vector n, for any point of the box.
    fn off(&self, n: DVec3, b: &Bounds) -> f64 {
        let [back, bend, on] = self.0.each_ref().map(|m| m.along(n, b));
        off(bend, back + on)
    }

    /// How far any point of the box gets along the unit vector n, either way.
    pub fn along(&self, n: DVec3, b: &Bounds) -> f64 {
        let [back, bend, on] = self.0.each_ref().map(|m| m.along(n, b));
        back.max(on).max(bend) + off(bend, back + on)
    }

    /// The same along each axis.
    fn stray(&self, b: &Bounds) -> DVec3 {
        DVec3::new(self.along(DVec3::X, b), self.along(DVec3::Y, b), self.along(DVec3::Z, b))
    }

    /// Where it takes these points.
    fn take(&self, points: &[DVec3], b: &Bounds, out: &mut Cloud) {
        let maps = self.closely(b);
        for p in points {
            maps.iter().for_each(|m| out.push(*p + m.apply(*p)));
        }
    }
}

/// What a search found.
pub(super) enum Look {
    /// Nothing is that deep in all the shapes, at any time.
    Clear,
    /// It could not tell in these boxes.
    Open(Vec<Bounds>),
    /// This point is, at the middle of the movement. The boxes not looked at yet.
    At(DVec3, Vec<Bounds>),
}

/// A triangle in a box.
struct Piece {
    corners: [DVec3; 3],
    /// Outward, and how far along it the triangle lies.
    normal: DVec3,
    offset: f64,
    /// How far the material is drawn in from it.
    drawn: f64,
    /// Its part in the box, among the box's points.
    points: (usize, usize),
}

/// Many points, kept so that the farthest of them is found four at a time.
#[derive(Default)]
struct Cloud([Vec<f64>; 3]);

impl Cloud {
    fn clear(&mut self) {
        self.0.iter_mut().for_each(Vec::clear);
    }

    fn is_empty(&self) -> bool {
        self.0[0].is_empty()
    }

    fn push(&mut self, p: DVec3) {
        self.0.iter_mut().zip(p.to_array()).for_each(|(all, v)| all.push(v));
    }

    /// How far along n the farthest of them is.
    fn farthest(&self, n: DVec3) -> f64 {
        let [x, y, z] = self.0.each_ref().map(|all| all.as_chunks::<4>());
        let mut most = [f64::NEG_INFINITY; 4];
        for ((x, y), z) in x.0.iter().zip(y.0).zip(z.0) {
            for i in 0..4 {
                let d = x[i] * n.x + y[i] * n.y + z[i] * n.z;
                most[i] = if d > most[i] { d } else { most[i] };
            }
        }
        let rest = x.1.iter().zip(y.1).zip(z.1).map(|((x, y), z)| x * n.x + y * n.y + z * n.z);
        rest.chain(most).fold(f64::NEG_INFINITY, f64::max)
    }
}

/// One shape's material in a box.
#[derive(Default)]
struct Local {
    /// The triangles whose own boxes meet the box.
    near: Vec<u32>,
    pieces: Vec<Piece>,
    points: Vec<DVec3>,
    /// Where they are at any time.
    swept: Cloud,
    /// The same as the shape that moves sees it, once that was asked.
    seen: Cloud,
    /// Without a triangle in the box, whether it is all material.
    full: bool,
    /// The least that is drawn in.
    drawn: f64,
    /// Where the material that is in the box at any time is halfway.
    region: Bounds,
    /// Whether the region's corners are in the material, as far as was asked.
    corners: [Option<bool>; 8],
}

impl Shape<'_> {
    /// The most a triangle is drawn in by.
    fn most(&self, share: f64) -> f64 {
        self.solid.coarsest() * share
    }

    /// How far any of its points in the box moves along the unit vector n, from halfway.
    fn along(&self, n: DVec3, b: &Bounds) -> f64 {
        self.moves.map_or(0.0, |m| m.along(n, b))
    }

    /// The same along each axis.
    fn stray(&self, b: &Bounds) -> DVec3 {
        self.moves.map_or(DVec3::ZERO, |m| m.stray(b))
    }

    /// Fills local with the material in the box. None when there is more than is weighed.
    fn gather(&self, cell: &Bounds, share: f64, most: usize, local: &mut Local) -> Option<()> {
        local.pieces.clear();
        local.points.clear();
        local.corners = [None; 8];
        let back = self.at.inverse();
        let all = self.solid.bounds;
        let mut region = *cell;
        if self.moves.is_some() {
            // Twice: how far things move depends on where they are.
            let placed = self.at.of_box(&all);
            let mut from = placed;
            for _ in 0..2 {
                let stray = self.stray(&from);
                region = Bounds { min: cell.min - stray, max: cell.max + stray };
                from = region.common(&placed);
                if from.is_empty() {
                    break;
                }
            }
        }
        let own = back.of_box(&region);
        local.region = region;
        // Where most of what is in it comes by, a smaller box has no less.
        let long = |b: &Bounds| (b.max - b.min).max_element();
        let most = if long(&region) > 2.0 * long(cell) { most.saturating_mul(PASSING) } else { most };
        local.drawn = self.most(share);
        // By their boxes first, which is quick: a box with many of those has many triangles.
        local.near.clear();
        if !own.common(&all).is_empty() {
            self.solid.within(&own, &mut |t| {
                local.near.push(t);
                local.near.len() / CROWD <= most
            });
        }
        if local.near.len() / CROWD > most {
            return None;
        }
        for i in 0..local.near.len() {
            let t = local.near[i];
            let corners = self.solid.triangle(t).map(|p| self.at.apply(p));
            let from = local.points.len();
            if !clip(&corners, &region, &mut local.points) {
                continue;
            }
            if local.pieces.len() == most {
                return None;
            }
            let normal = (corners[1] - corners[0]).cross(corners[2] - corners[0]).normalize_or_zero();
            let normal = if self.hollow { -normal } else { normal };
            let drawn = self.solid.fine(t) * share;
            local.drawn = local.drawn.min(drawn);
            local.pieces.push(Piece {
                corners,
                normal,
                offset: normal.dot(corners[0]),
                drawn,
                points: (from, local.points.len()),
            });
        }
        local.swept.clear();
        local.seen.clear();
        if let Some(moves) = &self.moves {
            moves.take(&local.points, &local.region, &mut local.swept);
        }
        if local.pieces.is_empty() {
            local.full = self.holds((region.min + region.max) * 0.5);
        }
        Some(())
    }

    /// Whether a point is in the material halfway, asked of the whole solid. One no ray settles is
    /// taken to be.
    fn holds(&self, p: DVec3) -> bool {
        self.solid.contains(self.at.inverse().apply(p)).is_none_or(|inside| inside != self.hollow)
    }

    /// Whether a point is proven to be in the material halfway, drawn in all round.
    fn proves(&self, p: DVec3, share: f64) -> bool {
        let p = self.at.inverse().apply(p);
        self.solid.contains(p) == Some(!self.hollow) && self.solid.is_clear_of(p, share)
    }
}

impl Local {
    /// Whether a point of the region is in the material, by the first triangle on the way from it
    /// to one of the box's: every triangle on the way is in the box too.
    fn holds(&self, shape: &Shape, p: DVec3) -> bool {
        if shape.sheet() {
            return false;
        }
        if self.pieces.is_empty() {
            return self.full;
        }
        let scale = 1.0 + p.abs().max_element();
        let near = 1e-9 * scale;
        let stride = self.pieces.len().div_ceil(3);
        'aims: for aim in self.pieces.iter().step_by(stride) {
            let way = self.middle(aim) - p;
            let length = way.length();
            if length <= near {
                return false;
            }
            let mut first: Option<(f64, bool)> = None;
            for piece in &self.pieces {
                let (rate, left) = (piece.normal.dot(way), piece.offset - piece.normal.dot(p));
                if rate.abs() <= 1e-9 * length {
                    if left.abs() <= near && piece.normal != DVec3::ZERO {
                        continue 'aims;
                    }
                    continue;
                }
                let s = left / rate;
                if s * length < -near || first.is_some_and(|(least, _)| (s - least) * length > near) {
                    continue;
                }
                let inside = margin(&piece.corners, piece.normal, p + way * s);
                if inside < -near {
                    continue;
                }
                if inside < near || s * length < near {
                    continue 'aims;
                }
                if first.is_some_and(|(least, out)| (s - least).abs() * length <= near && out != (rate > 0.0)) {
                    continue 'aims;
                }
                if first.is_none_or(|(least, _)| s < least) {
                    first = Some((s, rate > 0.0));
                }
            }
            if let Some((_, out)) = first {
                return out;
            }
        }
        shape.holds(p)
    }

    /// The middle of the triangle's part in the box.
    fn middle(&self, piece: &Piece) -> DVec3 {
        let points = &self.points[piece.points.0..piece.points.1];
        points.iter().sum::<DVec3>() / points.len() as f64
    }

    /// How far along n the material ever reaches, or halfway when it is taken to stand `still` there.
    /// More than enough is not looked into.
    fn reach(&mut self, shape: &Shape, n: DVec3, still: bool, enough: f64) -> f64 {
        let moves = shape.moves.filter(|_| !still);
        let most = match moves {
            None => self.points.iter().map(|p| n.dot(*p)).fold(f64::NEG_INFINITY, f64::max),
            Some(moves) => self.swept.farthest(n) + moves.off(n, &self.region),
        };
        if most > enough {
            return most;
        }
        self.with_corner(shape, n, most, moves)
    }

    /// The same as the shape that moves sees it.
    fn reach_seen(&mut self, shape: &Shape, n: DVec3, enough: f64) -> f64 {
        let Some(seen) = shape.seen else { return f64::INFINITY };
        if self.seen.is_empty() {
            seen.take(&self.points, &self.region, &mut self.seen);
        }
        let most = self.seen.farthest(n) + seen.off(n, &self.region);
        if most > enough {
            return most;
        }
        self.with_corner(shape, n, most, Some(seen))
    }

    /// The farthest point of a solid in a box is on its surface, unless it is the box's own.
    fn with_corner(&mut self, shape: &Shape, n: DVec3, most: f64, moves: Option<Moves>) -> f64 {
        let high = n.cmpge(DVec3::ZERO);
        let corner = DVec3::select(high, self.region.max, self.region.min);
        let which = high.bitmask() as usize;
        let held = match self.corners[which] {
            Some(held) => held,
            None => {
                let held = self.holds(shape, corner);
                self.corners[which] = Some(held);
                held
            }
        };
        if held { most.max(n.dot(corner) + moves.map_or(0.0, |m| m.along(n, &self.region))) } else { most }
    }

    /// The mean direction its faces look in.
    fn facing(&self) -> DVec3 {
        self.pieces.iter().map(|p| p.normal).sum::<DVec3>().normalize_or_zero()
    }

    /// How far behind one of its faces in the box a point is at least that is as deep in the material
    /// as is drawn in.
    ///
    /// A ball that large round the point is all in the material, and in the box as it is gathered.
    /// The ball's farthest point the way u the faces look in is behind one of them too, and the
    /// middle is behind that one by as much more as the radius along u comes to along its normal: the
    /// radius for one plane, 0.7 of it where two meet square, and nothing where they face apart.
    fn behind(&self) -> f64 {
        let u = self.facing();
        let normals = self.pieces.iter().map(|p| p.normal).filter(|n| *n != DVec3::ZERO);
        normals.map(|n| n.dot(u)).reduce(f64::min).map_or(0.0, |least| least.max(0.0) * self.drawn)
    }

    /// Whether every point of the box is within reach of one triangle, or outside.
    fn covers(&self, shape: &Shape, cell: &Bounds) -> bool {
        let size = cell.max - cell.min;
        let centre = (cell.min + cell.max) * 0.5;
        let close = self.pieces.iter().any(|piece| {
            piece.drawn * 2.0 >= size.min_element()
                && (piece.normal.dot(centre) - piece.offset).abs() < piece.drawn
                && {
                    let moved = shape.stray(&self.region).length();
                    corners(cell).iter().all(|p| on_triangle(*p, &piece.corners).distance(*p) + moved <= piece.drawn)
                }
        });
        if close {
            return true;
        }
        // The box itself, without what was added round it.
        let stray = shape.stray(&self.region);
        let grown = Bounds { min: cell.min - stray, max: cell.max + stray };
        let mut scratch = Vec::new();
        let clear = self.pieces.iter().all(|piece| {
            scratch.clear();
            !clip(&piece.corners, &grown, &mut scratch)
        });
        clear && !self.holds(shape, centre)
    }

    /// Whether a point of the box is in the material halfway, drawn in all round.
    fn deep(&self, shape: &Shape, p: DVec3) -> bool {
        self.pieces.iter().all(|piece| {
            (piece.normal.dot(p) - piece.offset).abs() > piece.drawn
                || on_triangle(p, &piece.corners).distance(p) > piece.drawn
        }) && self.holds(shape, p)
    }
}

/// How much nearer to clear the halves of a box can be than the box, in millimetres, at most.
fn gain(cell: &Bounds, locals: &[Local]) -> f64 {
    let (size, middle) = (cell.max - cell.min, (cell.min + cell.max) * 0.5);
    // One of them may be all within reach of a face that the box is only partly near.
    let near = |p: &Piece| (p.normal.dot(middle) - p.offset).abs() < p.drawn;
    if locals.iter().flat_map(|l| &l.pieces).any(near) {
        return f64::INFINITY;
    }
    // Two flat faces that lean to each other are the nearer the smaller the box is.
    let ways: Vec<DVec3> = locals.iter().map(Local::facing).filter(|n| *n != DVec3::ZERO).collect();
    let pairs = (0..ways.len()).flat_map(|i| (i + 1..ways.len()).map(move |j| (i, j)));
    let lean = pairs.map(|(i, j)| (ways[i] + ways[j]).abs().dot(size)).fold(0.0, f64::max);
    // And faces that turn, or are not the same in both halves, along the edges it has.
    turning(cell, locals).dot(size) + lean
}

/// Whether some two of the shapes are shown to be apart in the box halfway.
fn parted_halfway(shapes: &[Shape], locals: &mut [Local]) -> bool {
    (0..shapes.len()).any(|i| {
        let (first, rest) = locals.split_at_mut(i + 1);
        let mut others = rest.iter_mut().zip(&shapes[i + 1..]);
        others.any(|(other, s)| parted((&shapes[i], &mut first[i]), (s, other), true, &mut Close::default()))
    })
}

/// How differently the faces in the two halves of a box look, for each way to halve it.
fn turning(cell: &Bounds, locals: &[Local]) -> DVec3 {
    let middle = (cell.min + cell.max) * 0.5;
    let mut most = DVec3::ZERO;
    for local in locals.iter().filter(|l| l.pieces.len() > 1) {
        let mut sides = [[(DVec3::ZERO, 0.0); 2]; 3];
        for piece in &local.pieces {
            let points = &local.points[piece.points.0..piece.points.1];
            let (lo, hi) =
                points.iter().fold((DVec3::INFINITY, DVec3::NEG_INFINITY), |(lo, hi), p| (lo.min(*p), hi.max(*p)));
            for (axis, side) in sides.iter_mut().enumerate() {
                if lo[axis] < middle[axis] {
                    side[0] = (side[0].0 + piece.normal, side[0].1 + 1.0);
                }
                if hi[axis] > middle[axis] {
                    side[1] = (side[1].0 + piece.normal, side[1].1 + 1.0);
                }
            }
        }
        for (axis, [low, high]) in sides.into_iter().enumerate() {
            let apart = if low.1 == 0.0 || high.1 == 0.0 { 1.0 } else { (low.0 / low.1).distance(high.0 / high.1) };
            most[axis] = most[axis].max(apart);
        }
    }
    most
}

/// How far a point of a triangle's plane is from its nearest edge, less than zero outside.
fn margin(t: &[DVec3; 3], n: DVec3, p: DVec3) -> f64 {
    let mut least = f64::INFINITY;
    let turned = (t[1] - t[0]).cross(t[2] - t[0]).dot(n) < 0.0;
    for k in 0..3 {
        let (a, b) = (t[k], t[(k + 1) % 3]);
        let inward = n.cross(b - a).normalize_or_zero();
        let d = inward.dot(p - a);
        least = least.min(if turned { -d } else { d });
    }
    least
}

fn corners(b: &Bounds) -> [DVec3; 8] {
    std::array::from_fn(|i| {
        let pick = |axis: usize| if i >> axis & 1 == 1 { b.max[axis] } else { b.min[axis] };
        DVec3::new(pick(0), pick(1), pick(2))
    })
}

/// Adds the corners of the triangle's part in the box to out (Sutherland and Hodgman, 1974).
/// Says whether there is any.
fn clip(t: &[DVec3; 3], b: &Bounds, out: &mut Vec<DVec3>) -> bool {
    let (lo, hi) = (t[0].min(t[1]).min(t[2]), t[0].max(t[1]).max(t[2]));
    if lo.cmpge(b.min).all() && hi.cmple(b.max).all() {
        out.extend(t);
        return true;
    }
    if lo.cmpgt(b.max).any() || hi.cmplt(b.min).any() {
        return false;
    }
    let mut from = [DVec3::ZERO; 12];
    from[..3].copy_from_slice(t);
    let mut count = 3;
    for axis in 0..3 {
        for (sign, limit, crossed) in
            [(1.0, b.max[axis], hi[axis] > b.max[axis]), (-1.0, -b.min[axis], lo[axis] < b.min[axis])]
        {
            if !crossed {
                continue;
            }
            let mut to = [DVec3::ZERO; 12];
            let mut kept = 0;
            for i in 0..count {
                let (p, q) = (from[i], from[(i + 1) % count]);
                let (dp, dq) = (limit - sign * p[axis], limit - sign * q[axis]);
                if dp >= 0.0 {
                    to[kept] = p;
                    kept += 1;
                }
                if (dp > 0.0 && dq < 0.0) || (dp < 0.0 && dq > 0.0) {
                    let mut x = p + (q - p) * (dp / (dp - dq));
                    x[axis] = sign * limit;
                    to[kept] = x;
                    kept += 1;
                }
            }
            if kept == 0 {
                return false;
            }
            (from, count) = (to, kept);
        }
    }
    out.extend(&from[..count]);
    true
}

/// How two shapes that are not shown to be apart in a box lie in it.
struct Close {
    /// The plane halfway between what is drawn in of them, along the first direction tried.
    between: Option<(DVec3, f64)>,
    /// The least that they are into each other beyond what is drawn in, along any direction tried.
    over: f64,
}

impl Default for Close {
    fn default() -> Self {
        Close { between: None, over: f64::INFINITY }
    }
}

/// Whether no point of the box is that deep in both shapes, at any time or, with `still`, halfway.
fn parted(x: (&Shape, &mut Local), y: (&Shape, &mut Local), still: bool, close: &mut Close) -> bool {
    let ((sx, lx), (sy, ly)) = (x, y);
    let drawn = lx.drawn + ly.drawn;
    // Along a direction from the first to the second.
    let mut try_along = |n: DVec3, lx: &mut Local, ly: &mut Local| {
        if n == DVec3::ZERO {
            return false;
        }
        let far = lx.reach(sx, n, still, f64::INFINITY);
        let near = -ly.reach(sy, -n, still, f64::INFINITY);
        if close.between.is_none() {
            close.between = Some((n, 0.5 * (far - lx.drawn + near + ly.drawn)));
        }
        close.over = close.over.min(far - near - drawn);
        far - near <= drawn
    };
    let (nx, ny) = (lx.facing(), ly.facing());
    if [(nx - ny).normalize_or_zero(), nx, -ny].into_iter().any(|n| try_along(n, lx, ly)) {
        return true;
    }
    // Edge over edge: neither face looks the way they part.
    if let (Some(u), Some(v)) = (edge(lx), edge(ly)) {
        let n = u.cross(v).normalize_or_zero();
        let n = if n.dot(nx - ny) < 0.0 { -n } else { n };
        if try_along(n, lx, ly) {
            return true;
        }
    }
    behind_none(sx, lx, sy, ly, still) || behind_none(sy, ly, sx, lx, still)
}

/// The edge a box's faces share, when they are two planes.
fn edge(local: &Local) -> Option<DVec3> {
    let first = local.pieces.first()?.normal;
    let mut other = None;
    for piece in &local.pieces {
        if piece.normal.dot(first) > 1.0 - 1e-9 {
            continue;
        }
        match other {
            None => other = Some(piece.normal),
            Some(n) if piece.normal.dot(n) > 1.0 - 1e-9 => {}
            Some(_) => return None,
        }
    }
    Some(first.cross(other?).normalize_or_zero()).filter(|e| *e != DVec3::ZERO)
}

/// Whether the second shape's material reaches no farther behind any face of the first than is drawn
/// in of both.
fn behind_none(sx: &Shape, lx: &Local, sy: &Shape, ly: &mut Local, still: bool) -> bool {
    let drawn = ly.drawn + lx.behind();
    let mut last: Option<(DVec3, f64)> = None;
    !lx.pieces.is_empty()
        && lx.pieces.len() * ly.points.len() <= COMPARED
        && lx.pieces.iter().all(|piece| {
            let n = piece.normal;
            if n == DVec3::ZERO || last.is_some_and(|(m, c)| m == n && c == piece.offset) {
                return true;
            }
            last = Some((n, piece.offset));
            // It starts no lower along the way the face looks than this. A face that moves is stood
            // still, and the other seen to move from it: then each point goes its own way past it.
            let least = piece.offset - drawn;
            if sx.moves.is_some() && !still {
                ly.reach_seen(sy, -n, -least) <= -least
            } else {
                ly.reach(sy, -n, still, -least) <= -least
            }
        })
}

/// The most different faces of one shape that are taken one by one in a box.
const FACES: usize = 12;

/// What is left of a box after cutting it with planes: a convex solid, by its faces' corners.
struct Rest(Vec<Vec<DVec3>>);

impl Rest {
    fn of(b: &Bounds) -> Rest {
        let c = corners(b);
        let face = |f: [usize; 4]| f.map(|i| c[i]).to_vec();
        Rest([[0, 2, 6, 4], [1, 5, 7, 3], [0, 4, 5, 1], [2, 3, 7, 6], [0, 1, 3, 2], [4, 6, 7, 5]].map(face).into())
    }

    /// Cuts off what is farther along n than that.
    fn cut(&mut self, n: DVec3, most: f64) {
        let over = |p: &DVec3| n.dot(*p) - most;
        if self.0.iter().flatten().all(|p| over(p) <= 0.0) {
            return;
        }
        let mut lid: Vec<DVec3> = Vec::new();
        self.0.retain_mut(|face| {
            let mut kept = Vec::with_capacity(face.len() + 1);
            for i in 0..face.len() {
                let (p, q) = (face[i], face[(i + 1) % face.len()]);
                let (a, b) = (over(&p), over(&q));
                if a <= 0.0 {
                    kept.push(p);
                }
                if (a < 0.0 && b > 0.0) || (a > 0.0 && b < 0.0) {
                    let x = p + (q - p) * (a / (a - b));
                    kept.push(x);
                    lid.push(x);
                } else if a == 0.0 {
                    lid.push(p);
                }
            }
            *face = kept;
            !face.is_empty()
        });
        if self.0.is_empty() || lid.len() < 3 {
            return;
        }
        let middle = lid.iter().sum::<DVec3>() / lid.len() as f64;
        let (u, v) = n.any_orthonormal_pair();
        let round = |p: &DVec3| libm::atan2((*p - middle).dot(v), (*p - middle).dot(u));
        lid.sort_by(|p, q| round(p).total_cmp(&round(q)));
        self.0.push(lid);
    }

    fn cut_by(&self, n: DVec3, most: f64) -> Rest {
        let mut rest = Rest(self.0.clone());
        rest.cut(n, most);
        rest
    }

    fn bounds(&self) -> Bounds {
        self.0.iter().map(|face| Bounds::of(face)).reduce(Bounds::union).unwrap_or_default()
    }

    fn middle(&self) -> DVec3 {
        let count = self.0.iter().map(Vec::len).sum::<usize>().max(1);
        self.0.iter().flatten().sum::<DVec3>() / count as f64
    }
}

/// What the shapes leave of the box for a point that is that deep in all of them: it is so far
/// behind the farthest each of them reaches in any direction, and behind some face of each.
/// None when they leave nothing.
fn left_of(cell: &Bounds, shapes: &[Shape], locals: &mut [Local]) -> Option<Rest> {
    // A rounding more than what is worked out.
    let loose = 1e-9 * (1.0 + cell.min.abs().max(cell.max.abs()).max_element());
    let mut rest = Rest::of(cell);
    let mut planes: Vec<Vec<(DVec3, f64)>> = Vec::new();
    for (shape, local) in shapes.iter().zip(locals.iter_mut()) {
        let mut faces: Vec<(DVec3, f64)> = Vec::new();
        for piece in local.pieces.iter().filter(|p| p.normal != DVec3::ZERO) {
            match faces.iter().position(|(n, _)| *n == piece.normal) {
                Some(i) => faces[i].1 = faces[i].1.max(piece.offset),
                None if faces.len() > FACES => break,
                None => faces.push((piece.normal, piece.offset)),
            }
        }
        let few = if faces.len() <= FACES { faces.len() } else { 0 };
        let ways: Vec<DVec3> = [local.facing()].into_iter().chain(faces[..few].iter().map(|f| f.0)).collect();
        for n in ways.into_iter().filter(|n| *n != DVec3::ZERO) {
            let most = local.reach(shape, n, false, f64::INFINITY) - local.drawn;
            rest.cut(n, most + loose);
            if rest.0.is_empty() {
                return None;
            }
        }
        let deep = local.behind();
        faces.iter_mut().for_each(|(_, offset)| *offset -= deep);
        planes.push(if few == faces.len() { faces } else { Vec::new() });
    }
    for ((shape, local), planes) in shapes.iter().zip(locals.iter()).zip(&planes) {
        let behind = |(n, offset): &(DVec3, f64)| rest.cut_by(*n, offset + shape.along(*n, &local.region) + loose);
        if !planes.is_empty() && planes.iter().all(|plane| behind(plane).0.is_empty()) {
            return None;
        }
    }
    Some(rest)
}

/// Everywhere the shapes can share material.
pub(super) fn everywhere(shapes: &[Shape]) -> Vec<Bounds> {
    let mut all: Option<Bounds> = None;
    for shape in shapes.iter().filter(|s| !s.hollow) {
        let stray = shape.stray(&shape.at.of_box(&shape.solid.bounds));
        let b = shape.at.of_box(&shape.solid.bounds);
        let b = Bounds { min: b.min - stray, max: b.max + stray };
        all = Some(all.map_or(b, |a| a.common(&b)));
    }
    all.filter(|b| !b.is_empty()).into_iter().collect()
}

#[cfg(test)]
thread_local! {
    /// Boxes looked at, those with too many triangles, and triangles weighed.
    pub(super) static SEEN: std::cell::Cell<[usize; 4]> = const { std::cell::Cell::new([0; 4]) };
}

/// Looks in the boxes for a point that is in every one of the shapes, drawn in as level says. Most
/// is how many boxes it looks at before it leaves the others open.
pub(super) fn look(shapes: &[Shape], boxes: Vec<Bounds>, level: Level, most: usize) -> Look {
    let mut left = most;
    drawn_in(shapes, boxes, level.share(), &mut left)
}

/// The same drawn in by this share of what each triangle may be from its face, with that many boxes
/// left to look at, which it counts down.
fn drawn_in(shapes: &[Shape], boxes: Vec<Bounds>, share: f64, left: &mut usize) -> Look {
    let moving = shapes.iter().any(|s| s.moves.is_some());
    // A little more than is drawn in: what is round a point that is deeper than that then reaches
    // farther than that in the box too, where the box is no more than a plane.
    let grow = shapes.iter().map(|s| s.most(share)).fold(0.0, f64::max) * WIDER;
    let mut locals: Vec<Local> = shapes.iter().map(|_| Local::default()).collect();
    // The largest first: what is deep shows in them, and what is not is done with sooner.
    let mut boxes = VecDeque::from(boxes);
    let mut open = Vec::new();
    'boxes: while let Some(mut cell) = boxes.pop_front() {
        if *left == 0 || (left.is_multiple_of(256) && crate::timeline::interrupted()) {
            boxes.push_front(cell);
            break;
        }
        *left -= 1;
        let grown = cell.grown(grow);
        let most = if (cell.max - cell.min).max_element() <= POINT * grow { usize::MAX } else { WEIGHED };
        let mut weighed = true;
        for (shape, local) in shapes.iter().zip(&mut locals) {
            if !weighed {
                break;
            }
            if shape.gather(&grown, share, most, local).is_none() {
                weighed = false;
            } else if local.pieces.is_empty() && !local.full {
                continue 'boxes;
            }
        }
        #[cfg(test)]
        SEEN.with(|seen| {
            let [boxes, over, pieces, looks] = seen.get();
            let more = locals.iter().map(|l| l.pieces.len()).sum::<usize>();
            seen.set([boxes + 1, over + usize::from(!weighed), pieces + more, looks]);
        });
        if weighed {
            if shapes.iter().zip(&locals).any(|(s, l)| l.covers(s, &cell)) {
                continue;
            }
            let mut close = Close::default();
            for i in 0..shapes.len() {
                let (first, rest) = locals.split_at_mut(i + 1);
                for (j, other) in rest.iter_mut().enumerate() {
                    if parted((&shapes[i], &mut first[i]), (&shapes[i + 1 + j], other), false, &mut close) {
                        continue 'boxes;
                    }
                }
            }
            let centre = (cell.min + cell.max) * 0.5;
            let halfway = close.between.map(|(n, d)| centre + n * (d - n.dot(centre))).filter(|p| cell.holds(*p));
            let Some(rest) = left_of(&cell, shapes, &mut locals) else { continue };
            let within = Some(rest.middle()).filter(|p| cell.holds(*p));
            // A point of surfaces is on them.
            let (sheets, solids): (Vec<_>, Vec<_>) = shapes.iter().zip(&locals).partition(|(s, _)| s.sheet());
            let mut tried = match sheets.first() {
                Some((_, sheet)) => sheet.pieces.iter().map(|piece| sheet.middle(piece)).collect(),
                None => [within, Some(centre), halfway].into_iter().flatten().collect::<Vec<_>>(),
            }
            .into_iter();
            let found = tried
                .find(|p| solids.iter().all(|(s, l)| l.deep(s, *p)) && solids.iter().all(|(s, _)| s.proves(*p, share)));
            if let Some(p) = found {
                open.push(cell);
                open.extend(boxes);
                return Look::At(p, open);
            }
            // The parts are apart halfway, and all that a smaller box would gain does not make up for
            // the way they go: a shorter one is needed, and nothing else in this one helps.
            if moving
                && close.over.is_finite()
                && 2.0 * gain(&cell, &locals) < close.over
                && parted_halfway(shapes, &mut locals)
            {
                boxes.push_front(cell);
                break;
            }
            // The rounding of the cuts is added again.
            cell = rest.bounds().grown(1e-9).common(&cell);
        }
        // In half, along an edge that is longer than the parts move.
        let size = cell.max - cell.min;
        let stray = if moving && weighed {
            shapes.iter().zip(&locals).map(|(s, l)| s.stray(&l.region)).fold(DVec3::ZERO, DVec3::max)
        } else {
            DVec3::ZERO
        };
        let axes = (0..3).filter(|i| size[*i] > (SMALL * grow).max(stray[*i]));
        // Where its faces turn the most, or are the most different.
        let turns = if weighed { turning(&cell, &locals) } else { DVec3::ZERO };
        let worth = |i: usize| size[i] * (1e-4 + turns[i]);
        let Some(axis) = axes.max_by(|i, j| worth(*i).total_cmp(&worth(*j))) else {
            open.push(cell);
            continue;
        };
        let middle = 0.5 * (cell.min[axis] + cell.max[axis]);
        let (mut low, mut high) = (cell, cell);
        (low.max[axis], high.min[axis]) = (middle, middle);
        boxes.extend([low, high]);
    }
    open.extend(boxes);
    if open.is_empty() { Look::Clear } else { Look::Open(open) }
}

/// A point the two solids share, drawn in as level says, where they stand: the second is at at
/// in the first's frame. The point is proven to be in both.
pub(super) fn shared(a: &Solid, b: &Solid, at: Map, level: Level) -> Option<DVec3> {
    let shapes = [Shape::standing(a, Map::STAY), Shape::standing(b, at)];
    match look(&shapes, everywhere(&shapes), level, STANDING) {
        Look::At(p, _) => Some(p),
        _ => None,
    }
}

/// A point of either solid that is farther inside the other than `margin`, however thin its own
/// solid is there: a foil through a block holds no ball that shows it. What is left open is only
/// what the search could not settle.
///
/// The second is at `at` in the first's frame, and the point is in that too. A part's faces lie along
/// its own axes more often than along any others, and boxes that do are as long as the faces.
pub(super) fn sunk(a: &Solid, b: &Solid, at: Map, margin: f64) -> Look {
    /// How far the solid that may be thin is drawn in, as a share of the margin.
    const THIN: f64 = 0.05;
    let mut open = Vec::new();
    for drawn in [[THIN * margin, margin], [margin, THIN * margin]] {
        match reached([a.clone(), b.clone()], at, drawn) {
            Look::At(p, rest) => return Look::At(p, rest),
            Look::Clear => {}
            Look::Open(rest) => open.extend(rest),
        }
    }
    if open.is_empty() { Look::Clear } else { Look::Open(open) }
}

/// The same for a point of whichever of the two is surfaces, whether or not they close.
pub(super) fn pierced(a: &Solid, b: &Solid, at: Map, margin: f64) -> Look {
    let both =
        [a, b].map(|s| if s.inside == Inside::Known { s.clone() } else { s.clone().with_inside(Inside::Nothing) });
    let drawn = both.each_ref().map(|s| if s.inside == Inside::Known { margin } else { 0.0 });
    reached(both, at, drawn)
}

/// A point that both hold when each is drawn in by so much.
fn reached(both: [Solid; 2], at: Map, drawn: [f64; 2]) -> Look {
    let mut drawn = drawn.into_iter();
    let [a, b] = both.map(|s| {
        let all = vec![drawn.next().unwrap_or_default(); s.count()];
        s.known_to(all)
    });
    let shapes = [Shape::standing(&a, Map::STAY), Shape::standing(&b, at)];
    let small = SMALL * a.coarsest().max(b.coarsest());
    let mut most = STANDING;
    match drawn_in(&shapes, everywhere(&shapes), 1.0, &mut most) {
        // A box too small to divide holds nothing deeper by more than its size.
        Look::Open(mut rest) => {
            rest.retain(|b| (b.max - b.min).max_element() > small);
            if rest.is_empty() { Look::Clear } else { Look::Open(rest) }
        }
        found => found,
    }
}

/// How wide a ball of that volume is: none that fits in the volume is wider.
pub(super) fn ball_of(volume: f64) -> f64 {
    (volume.max(0.0) * 6.0 / std::f64::consts::PI).cbrt() * (1.0 + 1e-12)
}

/// How wide the largest ball is that fits in what two placed solids share, in millimetres: at least
/// and at most, as far as their meshes say, where it is known to be no wider than `most`. It is the
/// measure of an overlap, however thin that is.
///
/// The meshes tell a radius to within what they leave open, so none smaller than that is looked
/// for: it would say nothing of the solids, and take ever smaller boxes to say it of the meshes.
/// What holds no ball of one radius holds no larger one, so each look goes on where the last left
/// off, and all of them together look at no more boxes than one search may.
///
/// The second is at `at` in the first's frame.
pub(super) fn widest(a: &Solid, b: &Solid, at: Map, most: f64) -> DistanceBounds {
    /// How closely the radius is found, as a share of it.
    const CLOSE: f64 = 1.02;
    let open = a.coarsest().max(b.coarsest());
    if most <= 2.0 * open {
        return DistanceBounds { lo: 0.0, hi: Some(most) };
    }
    // Drawn in by one millimetre, so that a share of it is a length.
    let even = |s: &Solid| s.clone().known_to(vec![1.0; s.count()]);
    let (a, b) = (even(a), even(b));
    let shapes = [Shape::standing(&a, Map::STAY), Shape::standing(&b, at)];
    let mut boxes = everywhere(&shapes);
    let top = boxes.first().map_or(0.0, |b| 0.5 * (b.max - b.min).min_element()).min(0.5 * most + open);
    let mut left = STANDING;
    // A ball that fits, one that was not found to, and one that is shown not to.
    let (mut fits, mut over, mut none) = (0.0_f64, top, top);
    let mut untold = Vec::new();
    while over > fits.max(open) * CLOSE {
        let radius = (fits.max(open) * over).sqrt();
        match drawn_in(&shapes, boxes.clone(), radius, &mut left) {
            Look::At(p, rest) => {
                fits = radius.max(a.surface_distance(p, over).min(b.surface_distance(at.inverse().apply(p), over)));
                boxes = rest;
            }
            Look::Clear => (over, none) = (radius, radius),
            Look::Open(rest) => (over, untold) = (radius, rest),
        }
    }
    // Where it could not tell, a little more is shown not to fit.
    while over < none && left > 0 && !crate::timeline::interrupted() {
        over = (over * CLOSE * CLOSE).min(none);
        match drawn_in(&shapes, untold, over, &mut left) {
            Look::Clear => {
                none = over;
                break;
            }
            Look::At(_, rest) | Look::Open(rest) => untold = rest,
        }
    }
    DistanceBounds { lo: 2.0 * (fits - open).max(0.0), hi: Some(most.min(2.0 * (none + open))) }
}

/// The triangles of two solids, the second at at in the first's frame, that bound what they
/// share at p: near it, and facing apart.
pub(super) fn faces_about(a: &Solid, b: &Solid, at: Map, p: DVec3) -> Option<[u32; 2]> {
    let near = |solid: &Solid, p: DVec3| -> Vec<(u32, f64, DVec3)> {
        let Some(closest) = solid.closest(p) else { return Vec::new() };
        let reach = 2.0 * on_triangle(p, &solid.triangle(closest)).distance(p) + CLASH_MM;
        let mut out = Vec::new();
        solid.within(&Bounds { min: p, max: p }.grown(reach), &mut |t| {
            let corners = solid.triangle(t);
            let normal = (corners[1] - corners[0]).cross(corners[2] - corners[0]).normalize_or_zero();
            out.push((t, on_triangle(p, &corners).distance(p), normal));
            true
        });
        out.sort_by(|x, y| x.1.total_cmp(&y.1).then(x.0.cmp(&y.0)));
        out.truncate(64);
        out
    };
    let (of_a, of_b) = (near(a, p), near(b, at.inverse().apply(p)));
    let mut best: Option<(f64, [u32; 2])> = None;
    for (ta, da, na) in &of_a {
        for (tb, db, nb) in &of_b {
            let score = (da + db) * (2.0 + na.dot(at.rotate(*nb)));
            if best.is_none_or(|(least, _)| score < least) {
                best = Some((score, [*ta, *tb]));
            }
        }
    }
    best.map(|(_, triangles)| triangles)
}

/// How much farther a point is inside both solids than is drawn in, at least, or less than zero.
/// The second is at at in the first's frame.
pub(super) fn room(a: &Solid, b: &Solid, at: Map, p: DVec3, level: Level) -> f64 {
    let q = at.inverse().apply(p);
    if a.contains(p) != Some(true) || b.contains(q) != Some(true) {
        return f64::NEG_INFINITY;
    }
    let room = |s: &Solid, p: DVec3| s.surface_distance(p, f64::MAX) - s.coarsest() * level.share();
    room(a, p).min(room(b, q))
}

/// The same for the point moved to where it is more, near it.
pub(super) fn deepest(a: &Solid, b: &Solid, at: Map, from: DVec3, level: Level) -> (DVec3, f64) {
    let widest = (a.bounds.max - a.bounds.min).min_element().min((b.bounds.max - b.bounds.min).min_element());
    let depth = |p: DVec3| room(a, b, at, p, level);
    let (mut best, mut step) = ((from, depth(from)), 0.25 * widest);
    for _ in 0..8 {
        for axis in [DVec3::X, DVec3::Y, DVec3::Z] {
            for way in [axis, -axis] {
                let p = best.0 + way * step;
                let d = depth(p);
                if d > best.1 {
                    best = (p, d);
                }
            }
        }
        step *= 0.5;
    }
    best
}

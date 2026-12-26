//! Catmull-Clark refinement of the part of a cage near its hard points.
//!
//! Everything here is connectivity. Which points a refined point is made of
//! does not depend on where they are, so it is worked out once and used for
//! every position of the cage.

use super::cage::FormCage;

const NONE: u32 = u32::MAX;

/// How often a face with a hard point is refined.
pub(super) const REFINEMENTS: u32 = 3;

/// The edges of a mesh that may be open.
struct Edges {
    /// End points, and the face on each side.
    all: Vec<([u32; 2], [u32; 2])>,
    /// The edge on each side of each face.
    of: Vec<[u32; 4]>,
}

impl Edges {
    fn new(faces: &[[u32; 4]]) -> Self {
        let mut uses: Vec<([u32; 2], u32, usize)> = Vec::with_capacity(4 * faces.len());
        for (f, face) in faces.iter().enumerate() {
            for side in 0..4 {
                let (a, b) = (face[side], face[(side + 1) % 4]);
                uses.push(([a.min(b), a.max(b)], f as u32, side));
            }
        }
        uses.sort_unstable();
        let mut all: Vec<([u32; 2], [u32; 2])> = Vec::with_capacity(uses.len() / 2 + 1);
        let mut of = vec![[NONE; 4]; faces.len()];
        for (ends, face, side) in uses {
            match all.last_mut() {
                Some((last, sides)) if *last == ends => sides[1] = face,
                _ => all.push((ends, [face, NONE])),
            }
            of[face as usize][side] = all.len() as u32 - 1;
        }
        Self { all, of }
    }

    fn across(&self, face: u32, side: usize) -> u32 {
        let faces = self.all[self.of[face as usize][side] as usize].1;
        faces[usize::from(faces[0] == face)]
    }
}

/// One round of refinement. The new points are the kept old points, then one
/// for each edge, then one for each face.
#[derive(Clone, Debug)]
pub(super) struct Round {
    /// Each face point, from the four corners.
    pub faces: Vec<[u32; 4]>,
    /// Each edge point, from the two ends and the two face points.
    pub edges: Vec<[u32; 4]>,
    /// Each kept point: the old one and its part of `rings`.
    pub kept: Vec<(u32, [u32; 2])>,
    /// The far end of an edge and the face that starts with it.
    pub rings: Vec<[u32; 2]>,
}

/// A cage face in the refined mesh: its points in rows, first along the
/// cage face's first side, and its cells.
struct Grid {
    cells: usize,
    points: Vec<u32>,
    faces: Vec<u32>,
}

impl Grid {
    fn point(&self, i: usize, j: usize) -> u32 {
        self.points[i * (self.cells + 1) + j]
    }
    fn face(&self, i: usize, j: usize) -> u32 {
        self.faces[i * self.cells + j]
    }
}

/// The points a spline face is made of: rows of `cells + 3`, one more on each
/// side than the face has. A corner outside a hard point has none.
#[derive(Clone, Debug)]
pub(super) struct Net {
    pub cells: usize,
    pub points: Vec<Option<u32>>,
}

/// A hard point in the refined mesh.
#[derive(Clone, Debug)]
pub(super) struct HardPoint {
    /// The point of the cage.
    pub cage_point: usize,
    /// Its place in the refined mesh.
    pub at: u32,
    /// The neighbours along its edges.
    pub beside: Vec<u32>,
    /// The far corners of its faces.
    pub far: Vec<u32>,
}

/// What every spline face is made of.
#[derive(Clone, Debug)]
pub(super) struct Refinement {
    pub rounds: Vec<Round>,
    /// For each cage face, over the refined points where the face has a hard
    /// point and over the cage's own points where it has none.
    pub nets: Vec<Net>,
    pub hard: Vec<HardPoint>,
}

fn place(face: [u32; 4], point: u32) -> usize {
    face.iter().position(|p| *p == point).expect("a corner of its own face")
}

/// Refines once. Points and faces whose surroundings are not all there are
/// left out.
fn round(points: usize, faces: &[[u32; 4]], grids: &mut [Grid]) -> (Round, Vec<[u32; 4]>, usize) {
    let edges = Edges::new(faces);
    let mut whole = vec![true; points];
    for (ends, sides) in &edges.all {
        if sides[1] == NONE {
            for p in ends {
                whole[*p as usize] = false;
            }
        }
    }
    let mut around = vec![Vec::new(); points];
    for (f, face) in faces.iter().enumerate() {
        for corner in 0..4 {
            around[face[corner] as usize].push([face[(corner + 1) % 4], f as u32]);
        }
    }
    let mut out = Round { faces: faces.to_vec(), edges: Vec::new(), kept: Vec::new(), rings: Vec::new() };
    let mut new_point = vec![NONE; points];
    for (p, ring) in around.iter().enumerate() {
        if whole[p] && !ring.is_empty() {
            new_point[p] = out.kept.len() as u32;
            let start = out.rings.len() as u32;
            out.rings.extend(ring);
            out.kept.push((p as u32, [start, out.rings.len() as u32]));
        }
    }
    let mut new_edge = vec![NONE; edges.all.len()];
    for (e, (ends, sides)) in edges.all.iter().enumerate() {
        if sides[1] != NONE {
            new_edge[e] = (out.kept.len() + out.edges.len()) as u32;
            out.edges.push([ends[0], ends[1], sides[0], sides[1]]);
        }
    }
    let first_face = (out.kept.len() + out.edges.len()) as u32;
    let mut children = Vec::new();
    let mut child = vec![[NONE; 4]; faces.len()];
    for (f, face) in faces.iter().enumerate() {
        for corner in 0..4 {
            let quad = [
                new_point[face[corner] as usize],
                new_edge[edges.of[f][corner] as usize],
                first_face + f as u32,
                new_edge[edges.of[f][(corner + 3) % 4] as usize],
            ];
            if !quad.contains(&NONE) {
                child[f][corner] = children.len() as u32;
                children.push(quad);
            }
        }
    }
    for grid in grids {
        let k = grid.cells;
        let mut points = vec![NONE; (2 * k + 1) * (2 * k + 1)];
        let mut cells = vec![NONE; 4 * k * k];
        for i in 0..k {
            for j in 0..k {
                let f = grid.face(i, j) as usize;
                for (di, dj) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let corner = place(faces[f], grid.point(i + di, j + dj));
                    let quad = child[f][corner];
                    cells[(2 * i + di) * 2 * k + 2 * j + dj] = quad;
                    let [own, next, middle, last] = children[quad as usize];
                    // From one corner the next side runs along a row or
                    // across it, by the corner's place in the grid.
                    let (along, across) = if di == dj { (next, last) } else { (last, next) };
                    let mut put = |a: usize, b: usize, p| points[a * (2 * k + 1) + b] = p;
                    put(2 * (i + di), 2 * (j + dj), own);
                    put(2 * i + 1, 2 * (j + dj), along);
                    put(2 * (i + di), 2 * j + 1, across);
                    put(2 * i + 1, 2 * j + 1, middle);
                }
            }
        }
        *grid = Grid { cells: 2 * k, points, faces: cells };
    }
    let count = first_face as usize + faces.len();
    (out, children, count)
}

/// The points round a face's grid, with the row outside each side.
fn net(grid: &Grid, faces: &[[u32; 4]], edges: &Edges, hard: [bool; 4]) -> Net {
    let k = grid.cells;
    let width = k + 3;
    let mut points = vec![None; width * width];
    for i in 0..=k {
        for j in 0..=k {
            points[(i + 1) * width + j + 1] = Some(grid.point(i, j));
        }
    }
    // The point beside `a` on the far side of the edge from `a` to `b`.
    let beyond = |a: u32, b: u32, face: u32| {
        let own = faces[face as usize];
        let at = place(own, a);
        let side = if own[(at + 1) % 4] == b { at } else { (at + 3) % 4 };
        let other = faces[edges.across(face, side) as usize];
        let at = place(other, a);
        if other[(at + 1) % 4] == b { other[(at + 3) % 4] } else { other[(at + 1) % 4] }
    };
    for q in 0..=k {
        let (next, cell) = (if q < k { q + 1 } else { q - 1 }, q.min(k - 1));
        for (at, b, face, i, j) in [
            (grid.point(0, q), grid.point(0, next), (0, cell), 0, q + 1),
            (grid.point(k, q), grid.point(k, next), (k - 1, cell), k + 2, q + 1),
            (grid.point(q, 0), grid.point(next, 0), (cell, 0), q + 1, 0),
            (grid.point(q, k), grid.point(next, k), (cell, k - 1), q + 1, k + 2),
        ] {
            points[i * width + j] = Some(beyond(at, b, grid.face(face.0, face.1)));
        }
    }
    for (corner, (i, j)) in [(0, 0), (k, 0), (k, k), (0, k)].into_iter().enumerate() {
        if hard[corner] {
            continue;
        }
        let point = grid.point(i, j);
        let mut face = grid.face(i.min(k - 1), j.min(k - 1));
        for _ in 0..2 {
            let side = (place(faces[face as usize], point) + 3) % 4;
            face = edges.across(face, side);
        }
        let far = faces[face as usize];
        let far = far[(place(far, point) + 2) % 4];
        let outside = |x: usize| if x == 0 { 0 } else { k + 2 };
        points[outside(i) * width + outside(j)] = Some(far);
    }
    Net { cells: k, points }
}

impl Refinement {
    pub fn new(cage: &FormCage) -> Self {
        let faces: Vec<[u32; 4]> = cage.faces().iter().map(|face| face.map(|p| p as u32)).collect();
        let corners = |f: usize| cage.faces()[f].map(|p| cage.is_hard(p));
        let is_hard: Vec<bool> = (0..faces.len()).map(|f| corners(f).contains(&true)).collect();
        // A refined face needs every face that shares a point with it.
        let mut near = vec![false; faces.len()];
        for fan in cage.fans() {
            if fan.iter().any(|[f, _]| is_hard[*f]) {
                for [f, _] in fan {
                    near[*f] = true;
                }
            }
        }
        let mut index = vec![NONE; faces.len()];
        let mut local = Vec::new();
        for f in (0..faces.len()).filter(|f| near[*f]) {
            index[f] = local.len() as u32;
            local.push(faces[f]);
        }
        let single = |face: [u32; 4], cell: u32| Grid {
            cells: 1,
            points: vec![face[0], face[3], face[1], face[2]],
            faces: vec![cell],
        };
        let owners: Vec<usize> = (0..faces.len()).filter(|f| is_hard[*f]).collect();
        let mut grids: Vec<Grid> = owners.iter().map(|f| single(faces[*f], index[*f])).collect();
        let mut rounds = Vec::new();
        let mut points = cage.points().len();
        if !owners.is_empty() {
            for _ in 0..REFINEMENTS {
                let (round, children, count) = round(points, &local, &mut grids);
                rounds.push(round);
                (local, points) = (children, count);
            }
        }
        let fine = Edges::new(&local);
        let coarse = Edges::new(&faces);
        let mut nets: Vec<Net> = vec![Net { cells: 1, points: Vec::new() }; faces.len()];
        for (f, grid) in owners.iter().zip(&grids) {
            nets[*f] = net(grid, &local, &fine, corners(*f));
        }
        for f in (0..faces.len()).filter(|f| !is_hard[*f]) {
            nets[f] = net(&single(faces[f], f as u32), &faces, &coarse, [false; 4]);
        }
        let mut around = vec![Vec::new(); points];
        for (f, face) in local.iter().enumerate() {
            for (corner, p) in face.iter().enumerate() {
                around[*p as usize].push((f, corner));
            }
        }
        let hard = (0..cage.points().len())
            .filter(|p| cage.is_hard(*p))
            .map(|p| {
                let [f, corner] = cage.fans()[p][0];
                let grid = &grids[owners.binary_search(&f).expect("a face with a hard point")];
                let k = grid.cells;
                let (i, j) = [(0, 0), (k, 0), (k, k), (0, k)][corner];
                let at = grid.point(i, j);
                let ring = &around[at as usize];
                HardPoint {
                    cage_point: p,
                    at,
                    beside: ring.iter().map(|(f, c)| local[*f][(c + 1) % 4]).collect(),
                    far: ring.iter().map(|(f, c)| local[*f][(c + 2) % 4]).collect(),
                }
            })
            .collect();
        Self { rounds, nets, hard }
    }
}

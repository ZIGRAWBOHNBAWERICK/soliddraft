//! USD's subdivision surfaces: a control mesh refined by Catmull and Clark's or Loop's
//! rules, with semi-sharp creases and corners (DeRose, Kass and Truong, "Subdivision
//! surfaces in character animation", SIGGRAPH 1998) and OpenSubdiv's boundary choices,
//! and its points moved onto the limit surface.

use std::collections::{BTreeMap, HashMap};

use glam::DVec3;

/// A sharpness that never wears off, as OpenSubdiv has it.
const SHARP: f64 = 10.0;
/// The refinements of a mesh that is small enough for them.
const LEVELS: u32 = 4;
/// The faces refinement stops short of, past the first.
const BUDGET: usize = 40_000;
/// The most faces a control mesh may have and still be refined.
const MOST: usize = 250_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Scheme {
    CatmullClark,
    Loop,
}

/// What the surface does at an open edge (`interpolateBoundary`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Boundary {
    /// Faces that touch it are not drawn.
    None,
    EdgeOnly,
    /// A corner of one face stays where it is.
    EdgeAndCorner,
}

/// A control mesh and how sharp its parts are.
#[derive(Clone, Debug)]
pub(crate) struct Control {
    pub(crate) points: Vec<DVec3>,
    /// Faces as point indices, counter-clockwise from outside.
    pub(crate) faces: Vec<Vec<u32>>,
    /// Texture coordinates of each face's corners.
    pub(crate) uvs: Option<Vec<Vec<[f64; 2]>>>,
    /// Sharpened edges, by their ends, the smaller first.
    pub(crate) creases: BTreeMap<(u32, u32), f64>,
    /// Sharpened points.
    pub(crate) corners: BTreeMap<u32, f64>,
    /// Faces refined but not drawn.
    pub(crate) holes: Vec<bool>,
}

/// The refined surface.
#[derive(Debug)]
pub(crate) struct Surface {
    /// Points on the limit surface.
    pub(crate) points: Vec<DVec3>,
    pub(crate) triangles: Vec<[u32; 3]>,
    /// The control face each triangle comes from.
    pub(crate) face_of: Vec<usize>,
    /// Normals of each triangle's corners, shared where the surface is smooth.
    pub(crate) normals: Vec<DVec3>,
    pub(crate) uvs: Option<Vec<[f64; 2]>>,
}

/// One level of refinement.
struct Mesh {
    points: Vec<DVec3>,
    faces: Vec<Vec<u32>>,
    uvs: Option<Vec<Vec<[f64; 2]>>>,
    creases: BTreeMap<(u32, u32), f64>,
    corners: Vec<f64>,
    /// The control face of each face, and whether it is drawn.
    from: Vec<(usize, bool)>,
}

fn key(a: u32, b: u32) -> (u32, u32) {
    (a.min(b), a.max(b))
}

struct Edge {
    ends: (u32, u32),
    faces: Vec<usize>,
    sharp: f64,
}

/// The edges of a mesh, numbered, with those of each face and of each point.
struct Edges {
    list: Vec<Edge>,
    of_face: Vec<Vec<usize>>,
    of_point: Vec<Vec<usize>>,
    faces_of_point: Vec<Vec<usize>>,
}

impl Edges {
    fn of(mesh: &Mesh) -> Result<Edges, &'static str> {
        let mut at: HashMap<(u32, u32), usize> = HashMap::new();
        let mut list: Vec<Edge> = Vec::new();
        let mut of_face = Vec::with_capacity(mesh.faces.len());
        let mut faces_of_point = vec![Vec::new(); mesh.points.len()];
        for (f, face) in mesh.faces.iter().enumerate() {
            let mut own = Vec::with_capacity(face.len());
            for (i, &a) in face.iter().enumerate() {
                let b = face[(i + 1) % face.len()];
                if a == b {
                    return Err("a face names one point twice in a row");
                }
                faces_of_point[a as usize].push(f);
                let e = *at.entry(key(a, b)).or_insert_with(|| {
                    let sharp = mesh.creases.get(&key(a, b)).copied().unwrap_or(0.0);
                    list.push(Edge { ends: key(a, b), faces: Vec::new(), sharp });
                    list.len() - 1
                });
                list[e].faces.push(f);
                if list[e].faces.len() > 2 {
                    return Err("an edge joins more than two faces");
                }
                own.push(e);
            }
            of_face.push(own);
        }
        let mut of_point = vec![Vec::new(); mesh.points.len()];
        for (e, edge) in list.iter_mut().enumerate() {
            if edge.faces.len() == 1 {
                edge.sharp = SHARP;
            }
            of_point[edge.ends.0 as usize].push(e);
            of_point[edge.ends.1 as usize].push(e);
        }
        Ok(Edges { list, of_face, of_point, faces_of_point })
    }
}

/// How a point moves.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Rule {
    Smooth,
    /// Along the curve through its two sharp neighbours.
    Crease(u32, u32),
    Corner,
}

/// The rule of a point with `corner` sharpness and edges to `sharp` neighbours.
fn rule(corner: f64, sharp: impl Iterator<Item = (u32, f64)>) -> Rule {
    let ends: Vec<u32> = sharp.filter(|(_, s)| *s > 0.0).map(|(end, _)| end).collect();
    match ends.as_slice() {
        _ if corner > 0.0 || ends.len() > 2 => Rule::Corner,
        &[a, b] => Rule::Crease(a, b),
        _ => Rule::Smooth,
    }
}

fn worn(sharp: f64) -> f64 {
    if sharp >= SHARP { sharp } else { (sharp - 1.0).max(0.0) }
}

fn other(edge: &Edge, point: u32) -> u32 {
    if edge.ends.0 == point { edge.ends.1 } else { edge.ends.0 }
}

/// Loop's weight of each neighbour of a smooth point with `n` of them.
fn beta(n: usize) -> f64 {
    let c = 3.0 / 8.0 + (std::f64::consts::TAU / n as f64).cos() / 4.0;
    (5.0 / 8.0 - c * c) / n as f64
}

fn centre(mesh: &Mesh, face: usize) -> DVec3 {
    let face = &mesh.faces[face];
    face.iter().map(|&p| mesh.points[p as usize]).sum::<DVec3>() / face.len() as f64
}

fn refine(mesh: &Mesh, scheme: Scheme) -> Result<Mesh, &'static str> {
    let edges = Edges::of(mesh)?;
    let at = |p: u32| mesh.points[p as usize];
    let quads = scheme == Scheme::CatmullClark;
    // The new points: one per old point, one per edge, and for quads one per face.
    let mut points = Vec::with_capacity(mesh.points.len() + edges.list.len() + mesh.faces.len());
    for (v, &p) in mesh.points.iter().enumerate() {
        let v = v as u32;
        let around = &edges.of_point[v as usize];
        let n = around.len();
        if n == 0 {
            points.push(p);
            continue;
        }
        let smooth = || {
            let ends = around.iter().map(|&e| at(other(&edges.list[e], v)));
            if quads {
                let faces = &edges.faces_of_point[v as usize];
                let f = faces.iter().map(|&f| centre(mesh, f)).sum::<DVec3>() / faces.len() as f64;
                let r = ends.map(|q| (p + q) / 2.0).sum::<DVec3>() / n as f64;
                (f + 2.0 * r + (n as f64 - 3.0) * p) / n as f64
            } else {
                let b = beta(n);
                (1.0 - n as f64 * b) * p + b * ends.sum::<DVec3>()
            }
        };
        let moved = |rule: Rule| match rule {
            Rule::Corner => p,
            Rule::Crease(a, b) => (at(a) + 6.0 * p + at(b)) / 8.0,
            Rule::Smooth => smooth(),
        };
        let sharp = |wear: fn(f64) -> f64| {
            let edges = &edges.list;
            around.iter().map(move |&e| (other(&edges[e], v), wear(edges[e].sharp)))
        };
        let corner = mesh.corners[v as usize];
        let before = rule(corner, sharp(|s| s));
        let after = rule(worn(corner), sharp(worn));
        points.push(if before == after {
            moved(before)
        } else {
            // Part of the way, by how much of the sharpness that runs out was left.
            let ending: Vec<f64> =
                sharp(|s| s).map(|(_, s)| s).chain([corner]).filter(|s| *s > 0.0 && *s <= 1.0).collect();
            let weight = ending.iter().sum::<f64>() / ending.len().max(1) as f64;
            moved(after).lerp(moved(before), weight)
        });
    }
    let first_edge = points.len() as u32;
    for edge in &edges.list {
        let (a, b) = (at(edge.ends.0), at(edge.ends.1));
        let mid = (a + b) / 2.0;
        points.push(if edge.sharp >= 1.0 {
            mid
        } else {
            let smooth = if quads {
                (a + b + centre(mesh, edge.faces[0]) + centre(mesh, edge.faces[1])) / 4.0
            } else {
                let opposite = |f: usize| {
                    let third = mesh.faces[f].iter().find(|&&p| p != edge.ends.0 && p != edge.ends.1);
                    third.map_or(mid, |&p| at(p))
                };
                (a + b) * (3.0 / 8.0) + (opposite(edge.faces[0]) + opposite(edge.faces[1])) / 8.0
            };
            smooth.lerp(mid, edge.sharp)
        });
    }
    let first_face = points.len() as u32;
    if quads {
        points.extend((0..mesh.faces.len()).map(|f| centre(mesh, f)));
    }
    let mut creases = BTreeMap::new();
    for (e, edge) in edges.list.iter().enumerate() {
        let sharp = worn(edge.sharp);
        if sharp > 0.0 && edge.faces.len() == 2 {
            let mid = first_edge + e as u32;
            creases.insert(key(edge.ends.0, mid), sharp);
            creases.insert(key(edge.ends.1, mid), sharp);
        }
    }
    let mut corners: Vec<f64> = mesh.corners.iter().map(|&s| worn(s)).collect();
    corners.resize(points.len(), 0.0);
    let mut faces = Vec::with_capacity(mesh.faces.len() * 4);
    let mut from = Vec::with_capacity(faces.capacity());
    let mut uvs = mesh.uvs.as_ref().map(|_| Vec::with_capacity(faces.capacity()));
    for (f, face) in mesh.faces.iter().enumerate() {
        let n = face.len();
        let own = &edges.of_face[f];
        let uv = mesh.uvs.as_ref().map(|all| &all[f]);
        let half = |a: [f64; 2], b: [f64; 2]| [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
        let mid_uv = uv.map(|uv| {
            let sum = uv.iter().fold([0.0, 0.0], |s, v| [s[0] + v[0], s[1] + v[1]]);
            [sum[0] / n as f64, sum[1] / n as f64]
        });
        let edge_point = |i: usize| first_edge + own[i] as u32;
        for i in 0..n {
            let before = (i + n - 1) % n;
            let after = (i + 1) % n;
            let (corner, mut piece) = (face[i], Vec::new());
            let mut coordinates = Vec::new();
            piece.extend([corner, edge_point(i)]);
            if let Some(uv) = uv {
                coordinates.extend([uv[i], half(uv[i], uv[after])]);
            }
            if quads {
                piece.push(first_face + f as u32);
                coordinates.extend(mid_uv);
            }
            piece.push(edge_point(before));
            if let Some(uv) = uv {
                coordinates.push(half(uv[before], uv[i]));
            }
            faces.push(piece);
            from.push(mesh.from[f]);
            if let Some(all) = &mut uvs {
                all.push(coordinates);
            }
        }
        if !quads {
            // The middle triangle.
            faces.push((0..3).map(edge_point).collect());
            from.push(mesh.from[f]);
            if let (Some(all), Some(uv)) = (&mut uvs, uv) {
                all.push((0..3).map(|i| half(uv[i], uv[(i + 1) % 3])).collect());
            }
        }
    }
    Ok(Mesh { points, faces, uvs, creases, corners, from })
}

/// Where the limit surface has each point of a refined mesh.
fn limit(mesh: &Mesh, edges: &Edges, scheme: Scheme) -> Vec<DVec3> {
    let at = |p: u32| mesh.points[p as usize];
    let moved = |(v, &p): (usize, &DVec3)| {
        let v = v as u32;
        let around = &edges.of_point[v as usize];
        let n = around.len();
        if n == 0 {
            return p;
        }
        let sharp = around.iter().map(|&e| (other(&edges.list[e], v), edges.list[e].sharp));
        match rule(mesh.corners[v as usize], sharp) {
            Rule::Corner => p,
            Rule::Crease(a, b) => (at(a) + 4.0 * p + at(b)) / 6.0,
            Rule::Smooth => {
                let ends: DVec3 = around.iter().map(|&e| at(other(&edges.list[e], v))).sum();
                if scheme == Scheme::Loop {
                    let weight = 3.0 / (8.0 * beta(n));
                    return (weight * p + ends) / (weight + n as f64);
                }
                let across: DVec3 = edges.faces_of_point[v as usize]
                    .iter()
                    .filter_map(|&f| {
                        let face = &mesh.faces[f];
                        let i = face.iter().position(|&q| q == v)?;
                        Some(at(face[(i + 2) % face.len()]))
                    })
                    .sum();
                let n = n as f64;
                (n * n * p + 4.0 * ends + across) / (n * (n + 5.0))
            }
        }
    };
    mesh.points.iter().enumerate().map(moved).collect()
}

/// The normal of each face corner: that of the faces round its point that it reaches
/// without crossing a sharp edge.
fn normals(mesh: &Mesh, edges: &Edges, points: &[DVec3]) -> Vec<Vec<DVec3>> {
    let face_normal: Vec<DVec3> = mesh
        .faces
        .iter()
        .map(|face| {
            let first = points[face[0] as usize];
            (1..face.len() - 1)
                .map(|i| (points[face[i] as usize] - first).cross(points[face[i + 1] as usize] - first))
                .sum()
        })
        .collect();
    let mut out: Vec<Vec<DVec3>> = mesh.faces.iter().map(|f| vec![DVec3::ZERO; f.len()]).collect();
    for (v, faces) in edges.faces_of_point.iter().enumerate() {
        let mut left: Vec<usize> = faces.clone();
        while let Some(start) = left.pop() {
            let mut group = vec![start];
            let mut next = 0;
            while let Some(&f) = group.get(next) {
                next += 1;
                for &e in &edges.of_face[f] {
                    let edge = &edges.list[e];
                    if edge.sharp >= 1.0 || (edge.ends.0 as usize != v && edge.ends.1 as usize != v) {
                        continue;
                    }
                    for &g in &edge.faces {
                        if let Some(i) = left.iter().position(|&x| x == g) {
                            group.push(left.swap_remove(i));
                        }
                    }
                }
            }
            let normal = group.iter().map(|&f| face_normal[f]).sum::<DVec3>().normalize_or_zero();
            for &f in &group {
                if let Some(i) = mesh.faces[f].iter().position(|&p| p as usize == v) {
                    out[f][i] = if normal == DVec3::ZERO { face_normal[f].normalize_or_zero() } else { normal };
                }
            }
        }
    }
    out
}

/// The surface `control` stands for, refined until it is fine enough to show, or why it
/// cannot be refined.
pub(crate) fn surface(control: &Control, scheme: Scheme, boundary: Boundary) -> Result<Surface, &'static str> {
    if control.faces.len() > MOST {
        return Err("it has too many faces to refine");
    }
    if scheme == Scheme::Loop && control.faces.iter().any(|f| f.len() != 3) {
        return Err("Loop's rules are for triangles, and it has other faces");
    }
    if control.faces.iter().any(|f| f.len() < 3) {
        return Err("it has a face with fewer than three points");
    }
    let mut corners = vec![0.0; control.points.len()];
    for (&p, &sharp) in &control.corners {
        if let Some(corner) = corners.get_mut(p as usize) {
            *corner = sharp;
        }
    }
    let from = (0..control.faces.len()).map(|f| (f, !control.holes.get(f).copied().unwrap_or(false))).collect();
    let mut mesh = Mesh {
        points: control.points.clone(),
        faces: control.faces.clone(),
        uvs: control.uvs.clone(),
        creases: control.creases.clone(),
        corners,
        from,
    };
    let edges = Edges::of(&mesh)?;
    for (v, faces) in edges.faces_of_point.iter().enumerate() {
        let open = edges.of_point[v].iter().any(|&e| edges.list[e].faces.len() == 1);
        if !open {
            continue;
        }
        match boundary {
            Boundary::EdgeAndCorner if faces.len() == 1 => mesh.corners[v] = SHARP,
            Boundary::None => faces.iter().for_each(|&f| mesh.from[f].1 = false),
            _ => {}
        }
    }
    // Far enough that every sharpness that wears off has.
    let wearing = mesh.creases.values().chain(&mesh.corners).filter(|s| **s < SHARP).fold(0.0f64, |a, &b| a.max(b));
    let needed = (wearing.ceil() as u32).clamp(1, 9);
    let pieces: usize = mesh.faces.iter().map(|f| if scheme == Scheme::Loop { 4 } else { f.len() }).sum();
    let mut level = 0;
    while level < needed || (level < LEVELS && pieces << (2 * level) <= BUDGET) {
        if level > 0 && pieces << (2 * level) > 4 * BUDGET {
            break;
        }
        mesh = refine(&mesh, scheme)?;
        level += 1;
    }
    let edges = Edges::of(&mesh)?;
    let points = limit(&mesh, &edges, scheme);
    let corner_normals = normals(&mesh, &edges, &points);
    let mut out = Surface {
        points,
        triangles: Vec::new(),
        face_of: Vec::new(),
        normals: Vec::new(),
        uvs: mesh.uvs.as_ref().map(|_| Vec::new()),
    };
    for (f, face) in mesh.faces.iter().enumerate() {
        let (control_face, drawn) = mesh.from[f];
        if !drawn {
            continue;
        }
        for i in 1..face.len() - 1 {
            let corners = [0, i, i + 1];
            out.triangles.push(corners.map(|c| face[c]));
            out.face_of.push(control_face);
            out.normals.extend(corners.map(|c| corner_normals[f][c]));
            if let (Some(all), Some(uvs)) = (&mut out.uvs, &mesh.uvs) {
                all.extend(corners.map(|c| uvs[f][c]));
            }
        }
    }
    Ok(out)
}

/// The most faces a cage of the engine's has.
const CAGE_FACES: usize = 2_000;

/// The control mesh as a cage the engine's freeform faces follow: one closed body of
/// four-sided faces, three to eight at each point, with nothing sharp. Faces of other
/// shapes are refined once, which leaves the surface the same. None where there is no
/// such cage.
pub(crate) fn cage(control: &Control, scheme: Scheme) -> Option<(Vec<DVec3>, Vec<[u32; 4]>)> {
    if scheme != Scheme::CatmullClark
        || control.faces.is_empty()
        || control.creases.values().chain(control.corners.values()).any(|s| *s > 0.0)
        || control.holes.iter().any(|h| *h)
    {
        return None;
    }
    let mut mesh = Mesh {
        points: control.points.clone(),
        faces: control.faces.clone(),
        uvs: None,
        creases: BTreeMap::new(),
        corners: vec![0.0; control.points.len()],
        from: (0..control.faces.len()).map(|f| (f, true)).collect(),
    };
    if mesh.faces.len() > CAGE_FACES || mesh.faces.iter().any(|f| f.len() < 3) {
        return None;
    }
    let mut edges = Edges::of(&mesh).ok()?;
    if edges.list.iter().any(|e| e.faces.len() != 2) {
        return None;
    }
    if mesh.faces.iter().any(|f| f.len() != 4) {
        mesh = refine(&mesh, scheme).ok()?;
        edges = Edges::of(&mesh).ok()?;
    }
    // Only points the faces use, numbered as met.
    let mut number: HashMap<u32, u32> = HashMap::new();
    let mut points = Vec::new();
    let faces: Vec<[u32; 4]> = mesh
        .faces
        .iter()
        .map(|face| {
            [0, 1, 2, 3].map(|i| {
                *number.entry(face[i]).or_insert_with(|| {
                    points.push(mesh.points[face[i] as usize]);
                    points.len() as u32 - 1
                })
            })
        })
        .collect();
    let valences = edges.faces_of_point.iter().filter(|f| !f.is_empty()).all(|f| (3..=8).contains(&f.len()));
    // One body: every face is reached from the first.
    let mut seen = vec![false; faces.len()];
    let mut open = vec![0];
    seen[0] = true;
    while let Some(f) = open.pop() {
        for &e in &edges.of_face[f] {
            for &g in &edges.list[e].faces {
                if !std::mem::replace(&mut seen[g], true) {
                    open.push(g);
                }
            }
        }
    }
    (valences && faces.len() <= CAGE_FACES && seen.iter().all(|s| *s)).then_some((points, faces))
}

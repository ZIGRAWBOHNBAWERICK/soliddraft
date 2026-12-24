//! The collision shapes of a part: a box, a cylinder or a sphere where one fills it,
//! else one convex shape where that is close, else several that follow its hollows. The
//! assembly may say which in place of the automatic pick.

use glam::{DMat3, DMat4, DQuat, DVec2, DVec3};
use parry3d::math::Vector;
use parry3d::transformation::try_convex_hull;
use parry3d::transformation::vhacd::{VHACD, VHACDParameters};
use serde::Serialize;
use soliddraft_assembly::CollisionShape;

use super::ExportMesh;

/// How much of a box its part fills before the box stands for it.
const BOX_FILL: f64 = 0.97;
/// How much of a cylinder, sphere or convex hull: a tessellated round part falls short of
/// its exact shape by less than this leaves.
const ROUND_FILL: f64 = 0.95;

/// One collision shape, millimetres, in its part's frame.
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "shape", rename_all = "snake_case")]
#[allow(missing_docs, reason = "each shape says what its pose, sizes and radius are")]
pub enum Shape {
    /// A box of full side lengths `size` about the frame `pose`.
    Box { pose: Frame, size: [f64; 3] },
    /// A cylinder along the Z of `pose`, centred on it.
    Cylinder { pose: Frame, radius: f64, length: f64 },
    /// A sphere.
    Sphere { pose: Frame, radius: f64 },
    /// A convex mesh, an index into the articulation's hulls.
    Convex { mesh: usize },
}

/// A rigid frame: where a shape sits.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct Frame {
    /// Its origin.
    pub at: [f64; 3],
    /// Its turn, as a quaternion x, y, z, w.
    pub turn: [f64; 4],
}

impl Frame {
    fn new(at: DVec3, turn: DQuat) -> Frame {
        Frame { at: at.to_array(), turn: turn.to_array() }
    }

    /// As a matrix.
    pub fn matrix(&self) -> DMat4 {
        DMat4::from_rotation_translation(DQuat::from_array(self.turn), DVec3::from_array(self.at))
    }
}

/// A part's collision shapes and how they were picked.
#[derive(Clone, Debug, Serialize)]
pub struct Collision {
    /// The shape the assembly asks for, when it asks.
    pub chosen: Option<CollisionShape>,
    /// The shape in the file. It differs from `chosen` when that one could not be made.
    pub used: CollisionShape,
    /// The shapes, in the part's frame.
    pub shapes: Vec<Shape>,
    /// How far, millimetres, the part reaches outside all of them at most.
    pub outside_mm: f64,
}

/// What a choice is called.
pub fn words(shape: CollisionShape) -> &'static str {
    match shape {
        CollisionShape::Box => "box",
        CollisionShape::Cylinder => "cylinder",
        CollisionShape::Sphere => "sphere",
        CollisionShape::Hull => "convex shape",
        CollisionShape::Hulls => "convex set",
        CollisionShape::None => "none",
    }
}

/// The names the command line and the assistant give the choices.
pub const NAMES: [(&str, Option<CollisionShape>); 7] = [
    ("auto", None),
    ("box", Some(CollisionShape::Box)),
    ("cylinder", Some(CollisionShape::Cylinder)),
    ("sphere", Some(CollisionShape::Sphere)),
    ("hull", Some(CollisionShape::Hull)),
    ("hulls", Some(CollisionShape::Hulls)),
    ("none", Some(CollisionShape::None)),
];

/// The choice `name` names, `None` for the automatic one.
pub fn choice(name: &str) -> Result<Option<CollisionShape>, String> {
    NAMES.iter().find(|(n, _)| *n == name).map(|(_, c)| *c).ok_or_else(|| {
        let names = NAMES.map(|(n, _)| n).join(", ");
        format!("a collision shape is one of {names}, not `{name}`")
    })
}

/// The volume a closed mesh encloses.
pub fn volume(positions: &[DVec3], triangles: &[[u32; 3]]) -> f64 {
    let about = centre(positions);
    let six: f64 = triangles
        .iter()
        .map(|t| {
            let [a, b, c] = t.map(|i| positions[i as usize] - about);
            a.dot(b.cross(c))
        })
        .sum();
    (six / 6.0).abs()
}

/// The middle of the points' bounding box.
fn centre(points: &[DVec3]) -> DVec3 {
    let (lo, hi) = bounds(points, DMat3::IDENTITY);
    (lo + hi) * 0.5
}

/// The extents of `points` in the frame whose axes are the columns of `axes`.
fn bounds(points: &[DVec3], axes: DMat3) -> (DVec3, DVec3) {
    let back = axes.transpose();
    let first = points.first().map_or(DVec3::ZERO, |p| back * *p);
    points.iter().fold((first, first), |(lo, hi), p| {
        let q = back * *p;
        (lo.min(q), hi.max(q))
    })
}

/// The frames a part is measured in: its own, its principal axes, and those of its
/// largest flat faces.
fn frames(mesh: &ExportMesh) -> Vec<DMat3> {
    let mut out = vec![DMat3::IDENTITY];
    let mut normals: Vec<(DVec3, f64)> = Vec::new();
    let mut spread = [[0.0; 3]; 3];
    let middle = centre(&mesh.positions);
    for t in &mesh.triangles {
        let [a, b, c] = t.map(|i| mesh.positions[i as usize] - middle);
        let n = (b - a).cross(c - a);
        let area = n.length() * 0.5;
        if area <= 0.0 {
            continue;
        }
        let n = n / (area * 2.0);
        let sum = a + b + c;
        for i in 0..3 {
            for j in 0..3 {
                spread[i][j] += area / 12.0 * (a[i] * a[j] + b[i] * b[j] + c[i] * c[j] + sum[i] * sum[j]);
            }
        }
        match normals.iter().position(|(m, _)| m.dot(n).abs() > 0.9999) {
            Some(i) => normals[i].1 += area,
            None if normals.len() < 512 => normals.push((n, area)),
            None => {}
        }
    }
    let (_, axes) = super::check::principal(spread);
    out.push(DMat3::from_cols(axes[0], axes[1], axes[0].cross(axes[1])));
    normals.sort_by(|a, b| b.1.total_cmp(&a.1));
    for (n, _) in normals.iter().take(4) {
        // The next largest face square to this one fixes the other two axes.
        let across = normals.iter().map(|(m, _)| *m).find(|m| m.dot(*n).abs() < 1e-3);
        let x = across.map_or_else(|| n.any_orthonormal_vector(), |m| (m - *n * m.dot(*n)).normalize());
        out.push(DMat3::from_cols(x, n.cross(x), *n));
    }
    out
}

/// The smallest circle round `points`, by the incremental method.
fn circle(points: &[DVec2]) -> (DVec2, f64) {
    let holds = |c: (DVec2, f64), p: DVec2| c.0.distance(p) <= c.1 * (1.0 + 1e-9) + 1e-9;
    let two = |a: DVec2, b: DVec2| ((a + b) * 0.5, a.distance(b) * 0.5);
    let three = |a: DVec2, b: DVec2, c: DVec2| {
        let (b1, c1) = (b - a, c - a);
        let d = 2.0 * b1.perp_dot(c1);
        if d.abs() < 1e-12 {
            let pairs = [two(a, b), two(a, c), two(b, c)];
            return pairs.into_iter().max_by(|x, y| x.1.total_cmp(&y.1)).unwrap_or(two(a, b));
        }
        let at = DVec2::new(
            c1.y * b1.length_squared() - b1.y * c1.length_squared(),
            b1.x * c1.length_squared() - c1.x * b1.length_squared(),
        ) / d;
        (a + at, at.length())
    };
    // A fixed shuffle: the method is fast on points in no particular order.
    let mut p = points.to_vec();
    let mut seed = 0x9e37_79b9_u64;
    for i in (1..p.len()).rev() {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        p.swap(i, (seed >> 33) as usize % (i + 1));
    }
    let mut best = (p.first().copied().unwrap_or_default(), 0.0);
    for i in 1..p.len() {
        if holds(best, p[i]) {
            continue;
        }
        best = (p[i], 0.0);
        for j in 0..i {
            if holds(best, p[j]) {
                continue;
            }
            best = two(p[i], p[j]);
            for k in 0..j {
                if !holds(best, p[k]) {
                    best = three(p[i], p[j], p[k]);
                }
            }
        }
    }
    best
}

/// The smallest box found round the part, and its volume.
fn boxed(mesh: &ExportMesh, frames: &[DMat3]) -> (Shape, f64) {
    let (axes, lo, hi) = frames
        .iter()
        .map(|&axes| {
            let (lo, hi) = bounds(&mesh.positions, axes);
            (axes, lo, hi)
        })
        .min_by(|a, b| (a.2 - a.1).element_product().total_cmp(&(b.2 - b.1).element_product()))
        .expect("the part's own frame is one");
    let size = hi - lo;
    let pose = Frame::new(axes * ((lo + hi) * 0.5), DQuat::from_mat3(&axes));
    (Shape::Box { pose, size: size.to_array() }, size.element_product())
}

/// The smallest cylinder found round the part, along an axis of one of `frames`.
fn cylinder(mesh: &ExportMesh, frames: &[DMat3]) -> (Shape, f64) {
    let mut tried: Vec<DVec3> = Vec::new();
    let mut best: Option<(Shape, f64)> = None;
    for axis in frames.iter().flat_map(|f| [f.z_axis, f.x_axis, f.y_axis]) {
        if tried.iter().any(|t| t.dot(axis).abs() > 0.99999) {
            continue;
        }
        tried.push(axis);
        let u = axis.any_orthonormal_vector();
        let v = axis.cross(u);
        let flat: Vec<DVec2> = mesh.positions.iter().map(|p| DVec2::new(p.dot(u), p.dot(v))).collect();
        let (middle, radius) = circle(&flat);
        let (lo, hi) =
            mesh.positions.iter().map(|p| p.dot(axis)).fold((f64::MAX, f64::MIN), |(lo, hi), t| (lo.min(t), hi.max(t)));
        let length = hi - lo;
        let volume = std::f64::consts::PI * radius * radius * length;
        if best.as_ref().is_none_or(|b| volume < b.1) {
            let at = u * middle.x + v * middle.y + axis * ((lo + hi) * 0.5);
            let pose = Frame::new(at, DQuat::from_rotation_arc(DVec3::Z, axis));
            best = Some((Shape::Cylinder { pose, radius, length }, volume));
        }
    }
    best.expect("a part has an axis")
}

/// The sphere about the part's middle.
fn sphere(mesh: &ExportMesh) -> (Shape, f64) {
    let at = centre(&mesh.positions);
    let radius = mesh.positions.iter().map(|p| p.distance(at)).fold(0.0, f64::max);
    let volume = 4.0 / 3.0 * std::f64::consts::PI * radius.powi(3);
    (Shape::Sphere { pose: Frame::new(at, DQuat::IDENTITY), radius }, volume)
}

/// The mesh's points about `middle`, as the convex methods read them.
fn single(mesh: &ExportMesh, middle: DVec3) -> Vec<Vector> {
    mesh.positions.iter().map(|p| Vector::from_array((*p - middle).as_vec3().to_array())).collect()
}

/// A convex mesh from hull output, moved back to the part's frame.
fn convex(name: String, middle: DVec3, points: &[Vector], triangles: Vec<[u32; 3]>) -> ExportMesh {
    let positions =
        points.iter().map(|p| middle + DVec3::new(f64::from(p.x), f64::from(p.y), f64::from(p.z))).collect();
    ExportMesh { name, positions, triangles, uvs: Vec::new(), faces: Vec::new() }
}

/// The convex hull of `points` as a mesh with every corner behind every face. One pass can
/// leave a face through the inside, which a simulator that reads the triangles takes as the
/// surface, so the result is hulled again until none does.
fn hulled(points: &[Vector]) -> Option<(Vec<Vector>, Vec<[u32; 3]>)> {
    let (mut points, mut triangles) = try_convex_hull(points).ok()?;
    for _ in 0..3 {
        let inside = |t: &[u32; 3]| {
            let [a, b, c] = t.map(|i| points[i as usize]);
            let normal = (b - a).cross(c - a).normalize_or_zero();
            points.iter().all(|p| normal.dot(*p - a) <= 1e-3)
        };
        if triangles.iter().all(inside) {
            break;
        }
        (points, triangles) = try_convex_hull(&points).ok()?;
    }
    Some((points, triangles))
}

fn hull(mesh: &ExportMesh) -> Option<ExportMesh> {
    let middle = centre(&mesh.positions);
    let (points, triangles) = hulled(&single(mesh, middle))?;
    Some(convex(format!("{}_hull", mesh.name), middle, &points, triangles))
}

/// Convex pieces that together follow the part's hollows.
fn hulls(mesh: &ExportMesh) -> Vec<ExportMesh> {
    let middle = centre(&mesh.positions);
    let points = single(mesh, middle);
    let params = VHACDParameters { resolution: 64, concavity: 0.005, max_convex_hulls: 64, ..Default::default() };
    VHACD::decompose(&params, &points, &mesh.triangles, true)
        .compute_exact_convex_hulls(&points, &mesh.triangles)
        .into_iter()
        .filter_map(|(points, _)| hulled(&points))
        .filter(|(points, triangles)| points.len() >= 4 && !triangles.is_empty())
        .enumerate()
        .map(|(i, (points, triangles))| convex(format!("{}_part{i}", mesh.name), middle, &points, triangles))
        .collect()
}

/// The reach, millimetres, under which a part counts as inside its collision shapes.
const INSIDE: f64 = 1e-2;

/// Points on the mesh's surface: its corners, and points across its triangles, which no
/// one piece of a convex set need hold whole.
fn surface(mesh: &ExportMesh) -> Vec<DVec3> {
    let corners = |t: &[u32; 3]| t.map(|i| mesh.positions[i as usize]);
    let area: f64 = mesh
        .triangles
        .iter()
        .map(|t| {
            let [a, b, c] = corners(t);
            (b - a).cross(c - a).length() * 0.5
        })
        .sum();
    // About this many points across the part, no closer than half a millimetre.
    let step = (area / 20_000.0).sqrt().max(0.5);
    let mut points = mesh.positions.clone();
    let mut left: Vec<[DVec3; 3]> = mesh.triangles.iter().map(corners).collect();
    while let Some(t) = left.pop() {
        let (long, k) =
            (0..3).map(|k| (t[k].distance(t[(k + 1) % 3]), k)).max_by(|a, b| a.0.total_cmp(&b.0)).expect("three edges");
        if long <= step {
            points.push((t[0] + t[1] + t[2]) / 3.0);
            continue;
        }
        let (a, b, c) = (t[k], t[(k + 1) % 3], t[(k + 2) % 3]);
        let middle = (a + b) * 0.5;
        points.push(middle);
        left.extend([[a, middle, c], [middle, b, c]]);
    }
    points
}

/// The distance from `p` to the triangle `t` with the unit normal `normal`.
fn to_triangle(p: DVec3, t: &[DVec3; 3], normal: DVec3) -> f64 {
    if (0..3).all(|i| (t[(i + 1) % 3] - t[i]).cross(p - t[i]).dot(normal) >= 0.0) {
        return (p - t[0]).dot(normal).abs();
    }
    (0..3)
        .map(|i| {
            let (a, along) = (t[i], t[(i + 1) % 3] - t[i]);
            let s = ((p - a).dot(along) / along.length_squared()).clamp(0.0, 1.0);
            p.distance(a + along * s)
        })
        .fold(f64::MAX, f64::min)
}

/// One convex piece, as a point's distance to it is taken.
struct Piece {
    /// The box round it.
    around: (DVec3, DVec3),
    /// Its faces, each with its unit normal outward.
    faces: Vec<([DVec3; 3], DVec3)>,
}

impl Piece {
    fn new(mesh: &ExportMesh) -> Piece {
        let faces = mesh.triangles.iter().filter_map(|t| {
            let [a, b, c] = t.map(|i| mesh.positions[i as usize]);
            Some(([a, b, c], (b - a).cross(c - a).try_normalize()?))
        });
        Piece { around: bounds(&mesh.positions, DMat3::IDENTITY), faces: faces.collect() }
    }

    /// The distance from `p`, zero inside. Any value from `beyond` up says only that it is
    /// at least that.
    fn distance(&self, p: DVec3, beyond: f64) -> f64 {
        let over = |(t, normal): &([DVec3; 3], DVec3)| (p - t[0]).dot(*normal);
        // No nearer than the farthest a face has it outside.
        let least = self.faces.iter().map(over).fold(0.0, f64::max);
        if least <= 0.0 || least >= beyond {
            return least;
        }
        // Nearest to a convex mesh is on a face the point is outside of.
        let near = self.faces.iter().filter(|f| over(f) > 0.0).map(|(t, normal)| to_triangle(p, t, *normal));
        near.fold(f64::MAX, f64::min)
    }
}

/// How far the mesh reaches outside every one of the convex pieces in `shapes`.
fn reach(mesh: &ExportMesh, shapes: &[Shape], meshes: &[ExportMesh]) -> f64 {
    let pieces: Vec<Piece> = shapes
        .iter()
        .filter_map(|s| match s {
            Shape::Convex { mesh } => Some(Piece::new(&meshes[*mesh])),
            _ => None,
        })
        .collect();
    if pieces.is_empty() {
        return 0.0;
    }
    let mut most = INSIDE;
    let mut last = 0;
    for p in surface(mesh) {
        let mut nearest = f64::MAX;
        // The piece that held the last point likely holds this one.
        for k in std::iter::once(last).chain(0..pieces.len()) {
            let (lo, hi) = pieces[k].around;
            if p.distance(p.clamp(lo, hi)) >= nearest {
                continue;
            }
            let distance = pieces[k].distance(p, nearest);
            if distance < nearest {
                (nearest, last) = (distance, k);
                // This point cannot raise the most any more.
                if nearest <= most {
                    break;
                }
            }
        }
        most = most.max(nearest);
    }
    if most > INSIDE { most } else { 0.0 }
}

/// The collision shapes of a part with the display mesh `mesh`, `chosen` or else the
/// best fit. Convex meshes are added to `meshes`.
pub fn fit(mesh: &ExportMesh, chosen: Option<CollisionShape>, meshes: &mut Vec<ExportMesh>) -> Collision {
    let mut collision = pick(mesh, chosen, meshes);
    // A box, cylinder, sphere or single hull is made round the whole part; pieces are not.
    if collision.used == CollisionShape::Hulls {
        collision.outside_mm = reach(mesh, &collision.shapes, meshes);
    }
    collision
}

fn pick(mesh: &ExportMesh, chosen: Option<CollisionShape>, meshes: &mut Vec<ExportMesh>) -> Collision {
    let made = |used, shapes| Collision { chosen, used, shapes, outside_mm: 0.0 };
    if chosen == Some(CollisionShape::None) || mesh.triangles.is_empty() {
        return made(CollisionShape::None, Vec::new());
    }
    let mut keep = |mesh: ExportMesh| {
        meshes.push(mesh);
        Shape::Convex { mesh: meshes.len() - 1 }
    };
    let frames = frames(mesh);
    let filled = volume(&mesh.positions, &mesh.triangles);
    let one = hull(mesh);
    match chosen {
        Some(CollisionShape::Box) => return made(CollisionShape::Box, vec![boxed(mesh, &frames).0]),
        Some(CollisionShape::Cylinder) => return made(CollisionShape::Cylinder, vec![cylinder(mesh, &frames).0]),
        Some(CollisionShape::Sphere) => return made(CollisionShape::Sphere, vec![sphere(mesh).0]),
        Some(CollisionShape::Hull) => {
            return match one {
                Some(h) => made(CollisionShape::Hull, vec![keep(h)]),
                None => made(CollisionShape::Box, vec![boxed(mesh, &frames).0]),
            };
        }
        Some(CollisionShape::Hulls) | Some(CollisionShape::None) | None => {}
    }
    if chosen.is_none() {
        let fits = [
            (CollisionShape::Box, BOX_FILL, boxed(mesh, &frames)),
            (CollisionShape::Cylinder, ROUND_FILL, cylinder(mesh, &frames)),
            (CollisionShape::Sphere, ROUND_FILL, sphere(mesh)),
        ];
        let best = fits
            .into_iter()
            .map(|(kind, needed, (shape, around))| (kind, needed, shape, filled / around.max(1e-12)))
            .filter(|(_, needed, _, fill)| fill >= needed)
            .max_by(|a, b| a.3.total_cmp(&b.3));
        if let Some((kind, _, shape, _)) = best {
            return made(kind, vec![shape]);
        }
        if let Some(h) = &one
            && filled >= ROUND_FILL * volume(&h.positions, &h.triangles)
        {
            let shape = keep(h.clone());
            return made(CollisionShape::Hull, vec![shape]);
        }
    }
    let pieces = hulls(mesh);
    if !pieces.is_empty() {
        return made(CollisionShape::Hulls, pieces.into_iter().map(keep).collect());
    }
    match one {
        Some(h) => made(CollisionShape::Hull, vec![keep(h)]),
        None => made(CollisionShape::Box, vec![boxed(mesh, &frames).0]),
    }
}

#[cfg(test)]
mod tests {
    use glam::{DMat4, DVec3};
    use parry3d::math::Vector;
    use parry3d::transformation::try_convex_hull;

    use super::{ExportMesh, Shape, convex, reach};

    /// A block from the origin to `size`.
    fn block(size: DVec3) -> ExportMesh {
        let corners: Vec<Vector> = (0..8)
            .map(|i| {
                let at = DVec3::new(f64::from(i & 1), f64::from(i >> 1 & 1), f64::from(i >> 2)) * size;
                Vector::from_array(at.as_vec3().to_array())
            })
            .collect();
        let (points, triangles) = try_convex_hull(&corners).unwrap();
        convex("block".into(), DMat4::IDENTITY.w_axis.truncate(), &points, triangles)
    }

    #[test]
    fn a_part_beyond_its_pieces_is_measured_to_them() {
        let part = block(DVec3::new(100.0, 10.0, 10.0));
        // Two pieces that stop 1.5 mm short of the part's top.
        let low = block(DVec3::new(100.0, 10.0, 8.5));
        let shapes = [Shape::Convex { mesh: 0 }, Shape::Convex { mesh: 1 }];
        let found = reach(&part, &shapes, &[low.clone(), low]);
        assert!((found - 1.5).abs() < 1e-6, "{found}");
        // Pieces that hold it leave nothing outside.
        let whole = block(DVec3::new(100.0, 10.0, 10.0));
        assert_eq!(reach(&part, &shapes, &[whole.clone(), whole]), 0.0);
    }
}

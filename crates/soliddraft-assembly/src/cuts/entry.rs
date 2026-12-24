//! Where a line meets a part: the face a screw starts on, and the face a click names.
//!
//! Faces are found on the part's display mesh. It holds each flat face's own plane, so
//! which face the line meets, and whether that face is square to it, can be told without
//! building the part. A hole's position does not come from the mesh: it is the line
//! itself, carried into the part's frame.

use glam::DVec3;
use soliddraft_kernel_api::Vec3;
use soliddraft_model::FaceRef;
use soliddraft_tessellation::{DisplayMesh, MeshFace};

use super::CutStart;
use crate::placement::Placement;

/// The sine of the largest angle a face may be off square to a line and count as square.
/// Display normals are single precision, good to about a tenth of this.
const SQUARE: f64 = 1e-6;

/// How far apart along a line two faces lie and still count as the same place.
const LEVEL: f64 = 1e-4;

/// How far before the start point a line starts, so the start part's own face is met.
const BACK: f64 = 1e-3;

/// The radius of a socket head cap screw's head over its thread diameter: ISO 4762 makes
/// the head at least one and a half times the thread across. A screw bears on whatever
/// lies under its head, so a face starts its hole when material lies within this of the
/// line, whatever hole the line itself runs down.
pub(super) const HEAD_RADIUS: f64 = 0.75;

/// The line a cut runs along, in the frame of one part.
pub(super) struct Line {
    pub origin: DVec3,
    pub along: DVec3,
    pub across: DVec3,
}

impl Line {
    /// The line of `start`, whose part is placed at `from`, in the frame of a part at `to`.
    pub fn new(start: &CutStart, from: Placement, to: Placement) -> Line {
        let into = to.inverse().compose(&from);
        Line {
            origin: round(into.apply(DVec3::from_array(start.point))),
            along: snap(-into.rotate(DVec3::from_array(start.normal))),
            across: snap(into.rotate(DVec3::from_array(start.x_dir))),
        }
    }
}

/// Rounds away the last bits a turned frame leaves, to a picometre.
pub(super) fn round(p: DVec3) -> DVec3 {
    DVec3::from_array(p.to_array().map(|v| (v * 1e9).round() / 1e9 + 0.0))
}

/// A unit direction with components a rotation left a hair off an axis put back on it.
fn snap(d: DVec3) -> DVec3 {
    let near = |v: f64| {
        let whole = v.round();
        if (v - whole).abs() < 1e-12 { whole + 0.0 } else { v }
    };
    DVec3::from_array(d.to_array().map(near)).normalize()
}

pub(super) fn vector(v: DVec3) -> Vec3 {
    Vec3::new(v.x, v.y, v.z)
}

/// A face's triangles, each with its normal there.
fn triangles<'a>(mesh: &'a DisplayMesh, face: &MeshFace) -> impl Iterator<Item = ([DVec3; 3], DVec3)> + 'a {
    let corner = |i: u32| DVec3::from(mesh.positions[i as usize].map(f64::from));
    mesh.indices.as_chunks::<3>().0.iter().skip(face.first as usize).take(face.count as usize).map(move |t| {
        let normal = DVec3::from(mesh.normals[t[0] as usize].map(f64::from)).normalize_or_zero();
        ([corner(t[0]), corner(t[1]), corner(t[2])], normal)
    })
}

/// Whether the face is flat, square to `along` and turned against it.
fn square(mesh: &DisplayMesh, face: &MeshFace, along: DVec3) -> bool {
    triangles(mesh, face).all(|(_, n)| n.dot(along) < 0.0 && n.cross(along).length() <= SQUARE)
}

/// The distance from `p` to a triangle in whose plane it lies.
fn away(p: DVec3, [a, b, c]: [DVec3; 3]) -> f64 {
    let normal = (b - a).cross(c - a);
    let edges = [(a, b), (b, c), (c, a)];
    if edges.iter().all(|(u, v)| (*v - *u).cross(p - *u).dot(normal) >= 0.0) {
        return 0.0;
    }
    let to_edge = |(u, v): &(DVec3, DVec3)| {
        let along = *v - *u;
        let t = ((p - *u).dot(along) / along.length_squared().max(f64::MIN_POSITIVE)).clamp(0.0, 1.0);
        p.distance(*u + along * t)
    };
    edges.iter().map(to_edge).fold(f64::INFINITY, f64::min)
}

/// The face of `mesh` that `face` names, when it is still flat and turned to `out`.
pub(super) fn named<'a>(mesh: &'a DisplayMesh, face: &FaceRef, out: DVec3) -> Option<&'a MeshFace> {
    mesh.faces.iter().find(|f| {
        serde_json::from_str::<FaceRef>(&f.name)
            .is_ok_and(|n| (n.feature, &n.generator, n.ordinal) == (face.feature, &face.generator, face.ordinal))
            && square(mesh, f, -out)
    })
}

/// The face turned to `out` whose plane holds `point`: of several, the one with material
/// nearest it.
pub(super) fn holding(mesh: &DisplayMesh, point: DVec3, out: DVec3) -> Option<&MeshFace> {
    let off = |f: &MeshFace| {
        let ([corner, ..], _) = triangles(mesh, f).next()?;
        if !square(mesh, f, -out) || (point - corner).dot(out).abs() > LEVEL {
            return None;
        }
        let at = point - out * (point - corner).dot(out);
        Some(triangles(mesh, f).map(|(corners, _)| away(at, corners)).fold(f64::INFINITY, f64::min))
    };
    mesh.faces.iter().filter_map(|f| Some((off(f)?, f))).min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, f)| f)
}

/// `point` carried along `out` onto the plane of the flat `face`. A plane the point
/// already lies on, as nearly as single precision can say, leaves it as it was; one that
/// has moved is read as the shortest decimals its single-precision corner stands for,
/// which are the model's own when the model was given in decimals.
pub(super) fn onto(mesh: &DisplayMesh, face: &MeshFace, point: DVec3, out: DVec3) -> DVec3 {
    let Some(&first) = mesh.indices.get(face.first as usize * 3) else { return point };
    let corner = mesh.positions[first as usize];
    let exact = DVec3::from_array(corner.map(|v| v.to_string().parse().unwrap_or_else(|_| f64::from(v))));
    let off = (exact - point).dot(out);
    let spacing = f64::from(f32::EPSILON) * exact.abs().max_element().max(1.0);
    if off.abs() <= spacing { point } else { round(point + out * off) }
}

/// The nearest front face of `mesh` the ray meets, and how far along it.
pub(super) fn enter(mesh: &DisplayMesh, origin: DVec3, dir: DVec3) -> Option<(f64, usize)> {
    let mut best: Option<(f64, usize)> = None;
    for (face, f) in mesh.faces.iter().enumerate() {
        for ([a, b, c], normal) in triangles(mesh, f) {
            if normal.dot(dir) >= -1e-6 {
                continue;
            }
            let (e1, e2) = (b - a, c - a);
            let p = dir.cross(e2);
            let det = e1.dot(p);
            if det.abs() < 1e-12 {
                continue;
            }
            let s = origin - a;
            let u = s.dot(p) / det;
            let q = s.cross(e1);
            let v = dir.dot(q) / det;
            let t = e2.dot(q) / det;
            if u < -1e-7 || v < -1e-7 || u + v > 1.0 + 1e-7 || t < 0.0 {
                continue;
            }
            if best.is_none_or(|(nearest, _)| t < nearest) {
                best = Some((t, face));
            }
        }
    }
    best
}

/// The face a screw along `line` first bears on, with a head of radius `head`: how far
/// along the line it lies, and its index in the mesh.
pub(super) fn screw_entry(mesh: &DisplayMesh, line: &Line, head: f64) -> Result<(f64, usize), String> {
    let origin = line.origin - line.along * BACK;
    // How far along, how far off the line its material is, and the face.
    let mut best: Option<(f64, f64, usize)> = None;
    for (index, face) in mesh.faces.iter().enumerate() {
        if !square(mesh, face, line.along) {
            continue;
        }
        let Some(([corner, ..], _)) = triangles(mesh, face).next() else { continue };
        let t = (corner - origin).dot(line.along);
        if t < 0.0 {
            continue;
        }
        let at = origin + line.along * t;
        let off = triangles(mesh, face).map(|(corners, _)| away(at, corners)).fold(f64::INFINITY, f64::min);
        let better = best.is_none_or(|(bt, bo, _)| t < bt - LEVEL || (t < bt + LEVEL && off < bo));
        if off < head && better {
            best = Some((t, off, index));
        }
    }
    // A slope or a curve the line itself meets first is where the screw would start.
    if let Some((t, face)) = enter(mesh, origin, line.along)
        && !square(mesh, &mesh.faces[face], line.along)
        && best.is_none_or(|(bt, ..)| t < bt - LEVEL)
    {
        return Err("its face there is not flat and square to the holes".into());
    }
    best.map(|(t, _, face)| (t - BACK, face)).ok_or_else(|| "the line of the holes does not pass through it".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_distance_to_a_triangle_is_nothing_inside_it() {
        let t = [DVec3::ZERO, DVec3::X * 4.0, DVec3::Y * 4.0];
        assert_eq!(away(DVec3::new(1.0, 1.0, 0.0), t), 0.0);
        assert_eq!(away(DVec3::new(1.0, -2.0, 0.0), t), 2.0);
    }
}

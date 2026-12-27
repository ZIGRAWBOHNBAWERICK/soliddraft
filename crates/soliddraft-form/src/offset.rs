//! Where a point goes when the faces that meet there move out.
//!
//! The point goes the shortest way that takes it at least one unit along the normal of
//! every face. On an edge, a box or prism corner, a flat spot or a symmetric point that
//! way takes it exactly one unit along each, to where the moved planes meet. The way is
//! `p / |p|²` for the point `p` of the normals' convex hull nearest the origin (P. Wolfe,
//! "Finding the nearest point in a polytope", 1976).
//!
//! Where the moved planes meet far to one side instead, because a face lies almost between
//! its neighbours, that face moves further than the others. Following the planes there
//! would throw the point a hundred times the distance for a change in the last decimal of
//! a face that rounding left a little off flat.

/// What rounding leaves in sums of unit vectors.
const NOISE: f64 = 1e-9;

type Vector = [f64; 3];

fn dot(a: Vector, b: Vector) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub(crate) fn norm(v: Vector) -> f64 {
    dot(v, v).sqrt()
}

fn cross(a: Vector, b: Vector) -> Vector {
    std::array::from_fn(|i| {
        let (j, k) = ((i + 1) % 3, (i + 2) % 3);
        a[j] * b[k] - a[k] * b[j]
    })
}

fn minus(a: Vector, b: Vector) -> Vector {
    std::array::from_fn(|i| a[i] - b[i])
}

/// The way for unit normals and one unit of distance. None when the faces face each other,
/// so that no way goes out from all of them.
pub(crate) fn way(normals: &[Vector]) -> Option<Vector> {
    // The hull's nearest point is a corner, or lies on an edge or a triangle of it.
    let count = normals.len();
    for a in 0..count {
        for b in a..count {
            for c in b..count {
                let near = if a == b && b == c {
                    Some(normals[a])
                } else if a == b || b == c {
                    on_edge(normals[a], normals[c])
                } else {
                    on_triangle(normals[a], normals[b], normals[c])
                };
                let Some(near) = near else { continue };
                let square = dot(near, near);
                if normals.iter().all(|&normal| dot(normal, near) >= square - NOISE) {
                    return (square > NOISE * NOISE).then(|| near.map(|v| v / square));
                }
            }
        }
    }
    None
}

/// The point of the segment nearest the origin, when it is between its ends.
fn on_edge(a: Vector, b: Vector) -> Option<Vector> {
    let e = minus(b, a);
    let length = dot(e, e);
    if length <= NOISE * NOISE {
        return None;
    }
    let t = -dot(a, e) / length;
    (0.0..=1.0).contains(&t).then(|| std::array::from_fn(|i| a[i] + t * e[i]))
}

/// The point of the triangle nearest the origin, when it is inside it.
fn on_triangle(a: Vector, b: Vector, c: Vector) -> Option<Vector> {
    let (e, f) = (minus(b, a), minus(c, a));
    let up = cross(e, f);
    let area = dot(up, up);
    // Three points of a sphere are only near one line when they are near one another, and
    // then a corner does for all of them.
    if area <= NOISE * NOISE {
        return None;
    }
    let near = up.map(|v| v * dot(a, up) / area);
    let from = minus(near, a);
    let (s, t) = (dot(cross(from, f), up) / area, dot(cross(e, from), up) / area);
    (s >= -NOISE && t >= -NOISE && s + t <= 1.0 + NOISE).then_some(near)
}

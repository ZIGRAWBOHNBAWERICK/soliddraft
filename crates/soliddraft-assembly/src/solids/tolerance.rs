//! How far a face may lie from a mesh when the user does not say.
//!
//! A mesh stands for a round surface by flat facets, and the middle of a facet of width `w`
//! that turns by `t` to the next one lies `w/2 · tan(t/4)` off the circle through their edges.
//! A face can fit such a mesh only within that height, so it is read from the mesh: the
//! largest one among the facets that stand for something round.

use std::collections::HashMap;

use glam::DVec3;

use super::triangle;
use crate::mesh::DisplayMesh;

/// What a finely meshed part is fitted within, in millimetres.
const FINE: f64 = 0.05;
/// The largest turn between neighbouring facets of one round face, in degrees: what the kernel
/// takes too. A coarser polygon is meant as one.
const LARGEST_TURN: f64 = 31.0;
/// Facets that turn by less than this, in radians, are one flat face.
const FLAT: f64 = 1e-3;
/// Room for the rounding of the mesh's own numbers.
const ROOM: f64 = 1.05;

type Corner = [u32; 3];

/// A triangle beside an edge and the corners it uses there, low end first.
type Beside = (u32, [u32; 2]);

/// The distance to fit a mesh's faces within, in millimetres: at least 0.05, and as much more as
/// the mesh's own facets stand off the round faces they are meant for. A facet counts when it
/// turns gently into others on two sides or more, as those of a round face do and the two
/// sides of a shallow edge do not. A mesh that shades some of its edges smooth says itself which
/// are round, and only those count.
pub fn fitting_distance(mesh: &DisplayMesh) -> f64 {
    let count = mesh.triangle_count() as u32;
    let key = |i: u32| mesh.positions[i as usize].map(f32::to_bits);
    let corners = |t: u32| [0, 1, 2].map(|k| mesh.indices[t as usize * 3 + k]);
    let normal = |t: u32| {
        let [a, b, c] = triangle(mesh, t);
        (b - a).cross(c - a).normalize_or_zero()
    };
    let mut edges: HashMap<(Corner, Corner), Vec<Beside>> = HashMap::new();
    for t in 0..count {
        let c = corners(t);
        for k in 0..3 {
            let (a, b) = (c[k], c[(k + 1) % 3]);
            let (low, high) = if key(a) <= key(b) { (a, b) } else { (b, a) };
            edges.entry((key(low), key(high))).or_default().push((t, [low, high]));
        }
    }
    struct Turn {
        sides: [u32; 2],
        height: f64,
        smooth: bool,
    }
    let mut turns: Vec<Turn> = Vec::new();
    let mut flat: Vec<u32> = (0..count).collect();
    for ((low, high), beside) in &edges {
        let [(a, at_a), (b, at_b)] = beside.as_slice() else { continue };
        let (na, nb) = (normal(*a), normal(*b));
        let turn = na.cross(nb).length().atan2(na.dot(nb));
        if turn < FLAT {
            join(&mut flat, *a, *b);
            continue;
        }
        if turn > LARGEST_TURN.to_radians() {
            continue;
        }
        let point = |c: &Corner| DVec3::from_array(c.map(|v| f64::from(f32::from_bits(v))));
        let length = point(low).distance(point(high));
        let width = |t: u32| {
            let [p, q, r] = triangle(mesh, t);
            (q - p).cross(r - p).length() / length
        };
        let shaded =
            |i: u32| DVec3::from_array(mesh.normals.get(i as usize).copied().unwrap_or_default().map(f64::from));
        let smooth = (0..2).all(|k| shaded(at_a[k]).dot(shaded(at_b[k])) > 0.9999);
        let height = width(*a).min(width(*b)) / 2.0 * (turn / 4.0).tan();
        turns.push(Turn { sides: [*a, *b], height, smooth });
    }
    let shaded = turns.iter().any(|t| t.smooth);
    turns.retain(|t| t.smooth || !shaded);
    for turn in &mut turns {
        turn.sides = turn.sides.map(|t| find(&mut flat, t));
    }
    let mut beside: HashMap<u32, Vec<u32>> = HashMap::new();
    for turn in &turns {
        let [a, b] = turn.sides;
        for (one, other) in [(a, b), (b, a)] {
            let others = beside.entry(one).or_default();
            if others.len() < 2 && !others.contains(&other) {
                others.push(other);
            }
        }
    }
    let round = turns.iter().filter(|t| t.sides.iter().all(|s| beside[s].len() > 1));
    round.map(|t| t.height * ROOM).filter(|h| h.is_finite()).fold(FINE, f64::max)
}

fn find(root: &mut [u32], mut at: u32) -> u32 {
    while root[at as usize] != at {
        root[at as usize] = root[root[at as usize] as usize];
        at = root[at as usize];
    }
    at
}

fn join(root: &mut [u32], a: u32, b: u32) {
    let (a, b) = (find(root, a), find(root, b));
    root[a.max(b) as usize] = a.min(b);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A closed prism over the polygon `rim`, 40 mm tall, each triangle with its own normal.
    fn prism(rim: &[[f64; 2]]) -> DisplayMesh {
        let mut mesh = DisplayMesh::default();
        let n = rim.len();
        let mut add = |corners: [[f64; 3]; 3]| {
            let [a, b, c] = corners.map(DVec3::from_array);
            let normal = (b - a).cross(c - a).normalize().as_vec3().to_array();
            for p in corners {
                mesh.indices.push(mesh.positions.len() as u32);
                mesh.positions.push(p.map(|v| v as f32));
                mesh.normals.push(normal);
            }
        };
        for i in 0..n {
            let ([ax, ay], [bx, by]) = (rim[i], rim[(i + 1) % n]);
            add([[ax, ay, 0.0], [bx, by, 0.0], [bx, by, 40.0]]);
            add([[ax, ay, 0.0], [bx, by, 40.0], [ax, ay, 40.0]]);
            if i > 0 && i + 1 < n {
                add([[rim[0][0], rim[0][1], 40.0], [ax, ay, 40.0], [bx, by, 40.0]]);
                add([[rim[0][0], rim[0][1], 0.0], [bx, by, 0.0], [ax, ay, 0.0]]);
            }
        }
        mesh
    }

    fn polygon(sides: u32, radius: f64) -> Vec<[f64; 2]> {
        let turn = std::f64::consts::TAU / f64::from(sides);
        (0..sides).map(|i| [radius * (turn * f64::from(i)).cos(), radius * (turn * f64::from(i)).sin()]).collect()
    }

    #[test]
    fn a_coarse_round_part_is_fitted_within_the_height_of_its_facets() {
        for (sides, radius) in [(24, 20.0), (16, 60.0), (48, 300.0)] {
            let height = radius * (1.0 - (std::f64::consts::PI / f64::from(sides)).cos());
            let found = fitting_distance(&prism(&polygon(sides, radius)));
            assert!(found > height && found < 1.1 * height, "{sides} sides, radius {radius}: {found} for {height}");
        }
        assert_eq!(fitting_distance(&prism(&polygon(64, 5.0))), FINE, "a fine mesh keeps the usual distance");
    }

    #[test]
    fn facets_that_are_meant_do_not_loosen_the_fit() {
        // A hexagon, and a wide plate whose top folds by five degrees along one line.
        assert_eq!(fitting_distance(&prism(&polygon(6, 20.0))), FINE);
        let ridge = 100.0 * 2.5f64.to_radians().tan();
        let roof = [[-100.0, -20.0], [100.0, -20.0], [100.0, 0.0], [0.0, ridge], [-100.0, 0.0]];
        assert_eq!(fitting_distance(&prism(&roof)), FINE);
    }
}

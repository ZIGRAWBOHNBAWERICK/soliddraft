//! The triangle of a mesh nearest a point.

use glam::DVec3;

use super::triangle;
use crate::mesh::DisplayMesh;
use crate::placement::Aabb;

/// How many triangles a leaf holds.
const LEAF: usize = 8;

/// A tree of boxes over a mesh's triangles.
pub(super) struct Nearest {
    triangles: Vec<[DVec3; 3]>,
    /// Triangle numbers, in leaf order.
    order: Vec<u32>,
    root: Node,
}

struct Node {
    bounds: Aabb,
    range: std::ops::Range<usize>,
    children: Option<Box<[Node; 2]>>,
}

impl Nearest {
    pub fn new(mesh: &DisplayMesh) -> Nearest {
        let triangles: Vec<[DVec3; 3]> = (0..mesh.triangle_count() as u32).map(|t| triangle(mesh, t)).collect();
        let mut order: Vec<u32> = (0..triangles.len() as u32).collect();
        let whole = 0..order.len();
        let root = Node::over(&triangles, &mut order, whole);
        Nearest { triangles, order, root }
    }

    /// The nearest triangle's number. `None` for an empty mesh.
    pub fn triangle(&self, p: DVec3) -> Option<u32> {
        let mut best: Option<(f64, u32)> = None;
        let mut stack = vec![&self.root];
        while let Some(node) = stack.pop() {
            if best.is_some_and(|(d, _)| outside(&node.bounds, p) >= d) {
                continue;
            }
            match &node.children {
                Some(children) => {
                    let [a, b] = children.as_ref();
                    // The nearer one is looked in first.
                    let (near, far) = if outside(&a.bounds, p) <= outside(&b.bounds, p) { (a, b) } else { (b, a) };
                    stack.extend([far, near]);
                }
                None => {
                    for &t in &self.order[node.range.clone()] {
                        let d = distance_squared(&self.triangles[t as usize], p);
                        if best.is_none_or(|(least, _)| d < least) {
                            best = Some((d, t));
                        }
                    }
                }
            }
        }
        best.map(|(_, t)| t)
    }
}

impl Node {
    fn over(triangles: &[[DVec3; 3]], order: &mut [u32], range: std::ops::Range<usize>) -> Node {
        let part = &mut order[range.clone()];
        let bounds = Aabb::of_points(part.iter().flat_map(|t| triangles[*t as usize]));
        if part.len() <= LEAF {
            return Node { bounds, range, children: None };
        }
        let size = bounds.size();
        let axis = if size.x >= size.y && size.x >= size.z { 0 } else { usize::from(size.z > size.y) + 1 };
        let centre = |t: u32| triangles[t as usize].iter().map(|p| p[axis]).sum::<f64>();
        let middle = part.len() / 2;
        part.select_nth_unstable_by(middle, |a, b| centre(*a).total_cmp(&centre(*b)));
        let middle = range.start + middle;
        let left = Node::over(triangles, order, range.start..middle);
        let right = Node::over(triangles, order, middle..range.end);
        Node { bounds, range, children: Some(Box::new([left, right])) }
    }
}

/// How far `p` is outside a box, squared.
fn outside(b: &Aabb, p: DVec3) -> f64 {
    p.distance_squared(p.clamp(b.min, b.max))
}

/// The squared distance from `p` to a triangle.
fn distance_squared([a, b, c]: &[DVec3; 3], p: DVec3) -> f64 {
    let normal = (*b - *a).cross(*c - *a);
    let inside = |from: DVec3, to: DVec3| (to - from).cross(p - from).dot(normal) >= 0.0;
    if normal != DVec3::ZERO && inside(*a, *b) && inside(*b, *c) && inside(*c, *a) {
        return (p - *a).dot(normal).powi(2) / normal.length_squared();
    }
    let edge = |from: DVec3, to: DVec3| {
        let along = to - from;
        let t =
            if along == DVec3::ZERO { 0.0 } else { ((p - from).dot(along) / along.length_squared()).clamp(0.0, 1.0) };
        p.distance_squared(from + along * t)
    };
    edge(*a, *b).min(edge(*b, *c)).min(edge(*c, *a))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_nearest_triangle_is_the_one_a_full_search_finds() {
        // A bumpy sheet, so no two triangles lie in one plane.
        let mut mesh = DisplayMesh::default();
        let n = 12u32;
        for i in 0..=n {
            for j in 0..=n {
                let (x, y) = (i as f32, j as f32);
                mesh.positions.push([x, y, (x * 1.3).sin() + (y * 0.7).cos()]);
            }
        }
        for i in 0..n {
            for j in 0..n {
                let at = |i: u32, j: u32| i * (n + 1) + j;
                mesh.indices.extend([at(i, j), at(i + 1, j), at(i + 1, j + 1)]);
                mesh.indices.extend([at(i, j), at(i + 1, j + 1), at(i, j + 1)]);
            }
        }
        let near = Nearest::new(&mesh);
        for k in 0..200 {
            let k = f64::from(k);
            let p = DVec3::new((k * 0.73) % 14.0 - 1.0, (k * 1.91) % 14.0 - 1.0, (k * 0.37) % 5.0 - 2.0);
            let least = (0..mesh.triangle_count() as u32)
                .map(|t| distance_squared(&triangle(&mesh, t), p))
                .fold(f64::MAX, f64::min);
            let found = near.triangle(p).unwrap();
            assert_eq!(distance_squared(&triangle(&mesh, found), p), least, "{p}");
        }
    }
}

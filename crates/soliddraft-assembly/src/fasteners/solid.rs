//! The one check of a screw as it will stand: its head, washers, shank and nut, as rods round
//! one axis, against the drawn triangles of every part near them and against the screws put in
//! with it. Everything here is in the line's own frame: x and y across it, z along it.

use glam::{DVec2, DVec3};

/// How far into something a rod must reach to run into it. It is over what faces drawn flush are
/// off, so a head on its seat is clear.
const INTO: f64 = 0.02;
/// The sides a rod is drawn with where it is something another screw could run into.
const SIDES: u32 = 48;

pub(crate) type Triangle = [DVec3; 3];

/// One round piece of a screw about the axis, as wide as it is anywhere over its length.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Rod {
    pub from: f64,
    pub to: f64,
    pub radius: f64,
}

impl Rod {
    /// Its outside as triangles, seen from outside.
    pub(crate) fn drawn(&self) -> Vec<Triangle> {
        let at = |i: u32, z: f64| {
            let turn = f64::from(i % SIDES) * std::f64::consts::TAU / f64::from(SIDES);
            DVec3::new(turn.cos() * self.radius, turn.sin() * self.radius, z)
        };
        let (low, high) = (DVec3::Z * self.from, DVec3::Z * self.to);
        let side = |i| {
            let [a, b] = [i, i + 1].map(|i| at(i, self.from));
            let [c, d] = [i, i + 1].map(|i| at(i, self.to));
            [[a, b, d], [a, d, c], [low, b, a], [high, c, d]]
        };
        (0..SIDES).flat_map(side).collect()
    }
}

/// What is near a line of holes: the triangles of one part, or of another screw put in too.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Solid {
    pub label: String,
    triangles: Vec<Triangle>,
    /// How far its triangles may cut inside the round faces they stand for.
    flattened: f64,
}

impl Solid {
    /// Those of `triangles` within `reach` of the axis, each with how far it cuts inside the
    /// face it stands for. None when there are none.
    pub(crate) fn near(label: String, triangles: impl Iterator<Item = (Triangle, f64)>, reach: f64) -> Option<Solid> {
        let (mut near, mut flattened) = (Vec::new(), 0f64);
        for (triangle, off) in triangles {
            if nearest(&triangle.map(DVec3::truncate)) < reach {
                near.push(triangle);
                flattened = flattened.max(off);
            }
        }
        (!near.is_empty()).then_some(Solid { label, triangles: near, flattened })
    }

    /// The same with every point where `to` has it.
    pub(crate) fn placed(&self, to: impl Fn(DVec3) -> DVec3) -> Solid {
        let triangles = self.triangles.iter().map(|t| t.map(&to)).collect();
        Solid { label: self.label.clone(), triangles, flattened: self.flattened }
    }

    /// Whether the rod runs into it, or stands inside it.
    pub(crate) fn meets(&self, rod: &Rod) -> bool {
        let (from, to, radius) = (rod.from + INTO, rod.to - INTO, rod.radius - INTO - self.flattened);
        if from >= to || radius <= 0.0 {
            return false;
        }
        self.triangles.iter().any(|t| {
            let between = between(t, from, to);
            !between.is_empty() && nearest(&between) < radius
        }) || self.holds((from + to) / 2.0)
    }

    /// Whether the point `z` along the axis is inside it: the first triangle ahead looks away.
    fn holds(&self, z: f64) -> bool {
        let mut first: Option<(f64, bool)> = None;
        for [a, b, c] in &self.triangles {
            let normal = (b - a).cross(c - a);
            if normal.z.abs() < 1e-14 || nearest(&[a, b, c].map(|p| p.truncate())) > 1e-9 {
                continue;
            }
            let at = normal.dot(*a) / normal.z;
            if at > z && first.is_none_or(|(there, _)| at < there) {
                first = Some((at, normal.z > 0.0));
            }
        }
        first.is_some_and(|(_, out)| out)
    }
}

/// What of a triangle lies between two heights, seen along the axis.
fn between(triangle: &Triangle, low: f64, high: f64) -> Vec<DVec2> {
    let mut points = triangle.to_vec();
    for (level, sign) in [(low, 1.0), (high, -1.0)] {
        let inside = |p: &DVec3| (p.z - level) * sign >= 0.0;
        let mut kept = Vec::with_capacity(points.len() + 1);
        for (i, a) in points.iter().enumerate() {
            let b = &points[(i + 1) % points.len()];
            if inside(a) {
                kept.push(*a);
            }
            if inside(a) != inside(b) {
                kept.push(a.lerp(*b, (level - a.z) / (b.z - a.z)));
            }
        }
        points = kept;
    }
    points.into_iter().map(DVec3::truncate).collect()
}

/// How near the axis a flat convex outline comes: zero when the axis goes through it.
fn nearest(outline: &[DVec2]) -> f64 {
    let sides = || outline.iter().enumerate().map(|(i, a)| (*a, outline[(i + 1) % outline.len()]));
    let turns = sides().map(|(a, b)| a.perp_dot(b));
    let (low, high) = turns.fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), t| (low.min(t), high.max(t)));
    // Seen on edge the outline has no inside: every turn is zero only when the axis is on its line.
    if (low >= 0.0 && high > 0.0) || (high <= 0.0 && low < 0.0) {
        return 0.0;
    }
    let to = |(a, b): (DVec2, DVec2)| {
        let along = b - a;
        let length = along.length_squared();
        let t = if length > 0.0 { (-a.dot(along) / length).clamp(0.0, 1.0) } else { 0.0 };
        (a + along * t).length()
    };
    sides().map(to).fold(f64::INFINITY, f64::min)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::mesh::DisplayMesh;

    /// A block, as far as a check of anything near it needs it.
    pub(crate) fn block(label: &str, low: [f64; 3], high: [f64; 3]) -> Solid {
        let mesh = DisplayMesh::cuboid(DVec3::from_array(low), DVec3::from_array(high));
        let corner = |i: u32| DVec3::from_array(mesh.positions[i as usize].map(f64::from));
        let triangles = mesh.indices.as_chunks::<3>().0.iter().map(|t| (t.map(corner), 0.0));
        Solid::near(label.into(), triangles, 1e3).unwrap()
    }

    fn rod(from: f64, to: f64, radius: f64) -> Rod {
        Rod { from, to, radius }
    }

    #[test]
    fn a_rod_meets_what_it_enters_and_not_what_it_touches() {
        let wall = block("wall", [5.0, -20.0, 0.0], [9.0, 20.0, 30.0]);
        assert!(!wall.meets(&rod(0.0, 10.0, 5.0)), "it stands against it");
        assert!(wall.meets(&rod(0.0, 10.0, 5.1)), "its side goes in though no corner is near");
        assert!(!wall.meets(&rod(-10.0, 0.0, 6.0)), "it ends where the wall starts");
        assert!(wall.meets(&rod(-10.0, 0.1, 6.0)));
        let floor = block("floor", [-20.0, -20.0, -5.0], [20.0, 20.0, 0.0]);
        assert!(!floor.meets(&rod(0.0, 8.0, 5.0)), "it stands on it");
        assert!(floor.meets(&rod(-4.0, -1.0, 3.0)), "it is wholly inside");
        assert!(
            block("pin", [-0.5, -0.5, 2.0], [0.5, 0.5, 4.0]).meets(&rod(0.0, 8.0, 5.0)),
            "it holds the whole of it"
        );
    }

    #[test]
    fn a_drawn_rod_is_as_solid_as_a_part() {
        let other = |at: f64| {
            let drawn = rod(0.0, 10.0, 5.0).drawn().into_iter().map(|t| (t.map(|p| p + DVec3::X * at), 0.0));
            Solid::near("screw".into(), drawn, 100.0).unwrap()
        };
        assert!(other(9.8).meets(&rod(4.0, 6.0, 5.0)));
        assert!(!other(10.0).meets(&rod(4.0, 6.0, 5.0)));
        assert!(other(0.0).meets(&rod(4.0, 6.0, 1.0)));
        assert!(!other(0.0).meets(&rod(10.0, 12.0, 1.0)));
    }
}

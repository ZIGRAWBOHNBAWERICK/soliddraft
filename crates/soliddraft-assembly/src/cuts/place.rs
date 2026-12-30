//! Where on its face a cut starts, in the terms a hole is placed by: from the face's own origin,
//! as a part's Hole is, or from two of the face's edges; and the centres a click snaps to.

use glam::DVec3;
use soliddraft_kernel_api::{Form, MeasuredEntity, Vec3};
use soliddraft_model::plane_on_face;

use super::CutStart;
use crate::document::AssemblyDocument;
use crate::placement::Aabb;

/// A round edge of a face.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RoundEdge {
    /// Its centre.
    pub centre: DVec3,
    /// Its radius.
    pub radius: f64,
    /// Whether it goes all the way round.
    pub whole: bool,
}

/// The face a cut starts on, in the frame of its part.
#[derive(Clone, Debug, PartialEq)]
pub struct StartFace {
    /// Where a position on it is counted from: the part's origin, square onto the face. A
    /// Hole's positions on the face are counted from there too.
    pub origin: DVec3,
    /// The direction of its first coordinate.
    pub x: DVec3,
    /// The direction of its second.
    pub y: DVec3,
    /// The middle of its outline.
    pub middle: DVec3,
    /// Its round edges.
    pub rounds: Vec<RoundEdge>,
    /// Its straight edges, end to end.
    pub sides: Vec<[DVec3; 2]>,
}

impl StartFace {
    /// `p` as its two coordinates on the face.
    pub fn position(&self, p: DVec3) -> [f64; 2] {
        [self.x, self.y].map(|axis| tidy((p - self.origin).dot(axis)))
    }

    /// The direction square to side `i` that goes over the face.
    fn inwards(&self, i: usize) -> DVec3 {
        let [a, b] = self.sides[i];
        let out = self.x.cross(self.y).cross(b - a).normalize_or_zero();
        if (self.middle - a).dot(out) < 0.0 { -out } else { out }
    }

    /// How far `p` is from the line of side `i`, less than zero beyond it.
    pub fn from_side(&self, i: usize, p: DVec3) -> f64 {
        tidy((p - self.sides[i][0]).dot(self.inwards(i)))
    }

    /// The point of the line of side `i` nearest to `p`.
    pub fn foot(&self, i: usize, p: DVec3) -> DVec3 {
        p - self.inwards(i) * self.from_side(i, p)
    }

    fn parallel(&self, i: usize, k: usize) -> bool {
        self.inwards(i).cross(self.inwards(k)).length() < 1e-3
    }

    /// The sides that can be measured from together with side `i`: those not parallel to it.
    pub fn crossing(&self, i: usize) -> Vec<usize> {
        (0..self.sides.len()).filter(|k| !self.parallel(i, *k)).collect()
    }

    /// The side nearest to `p`, and the nearest that is not parallel to it.
    pub fn nearest_sides(&self, p: DVec3) -> Option<[usize; 2]> {
        let away = |i: &usize| {
            let [a, b] = self.sides[*i];
            let along = b - a;
            p.distance(a + along * ((p - a).dot(along) / along.length_squared()).clamp(0.0, 1.0))
        };
        let nearest = |of: Vec<usize>| of.into_iter().min_by(|i, k| away(i).total_cmp(&away(k)));
        let first = nearest((0..self.sides.len()).collect())?;
        Some([first, nearest(self.crossing(first))?])
    }

    /// `p` moved to lie `distance` from side `i`, and as far from side `other` as it is.
    pub fn at_distance(&self, p: DVec3, i: usize, other: usize, distance: f64) -> DVec3 {
        let [a, b] = self.sides[other];
        let along = (b - a).normalize_or_zero();
        let reach = along.dot(self.inwards(i));
        if reach.abs() < 1e-9 {
            return p;
        }
        p + along * ((distance - self.from_side(i, p)) / reach)
    }
}

fn tidy(v: f64) -> f64 {
    (v * 1e9).round() / 1e9 + 0.0
}

fn of(v: Vec3) -> DVec3 {
    DVec3::new(v.x, v.y, v.z)
}

impl AssemblyDocument {
    /// The face `start` is on, as its part has it before any cut of the assembly.
    pub fn start_face(&mut self, start: &CutStart) -> Result<StartFace, String> {
        self.finish_loading();
        let face = start.face.as_ref().ok_or("the cut's face has no saved name")?;
        let row = self.cut_row(&start.path).unwrap_or_else(|| Err("it is suppressed".into()))?;
        let source = self.options.display.clone();
        let source = source.as_deref().and_then(|d| d.kernel_source()).ok_or("this view cannot make cuts")?;
        let part = self.exact(self.base_of(row), source)?;
        let part = part.lock().map_err(|_| "the part is busy".to_owned())?;
        let kernel = part.kernel();
        let (body, id) = part
            .live_bodies()
            .into_iter()
            .find_map(|(_, body)| Some((body, part.resolve_face(face, body).ok()?)))
            .ok_or("that face cannot be found on the part")?;
        let topology = kernel.shared_topology(body).map_err(|e| e.to_string())?;
        let info = topology.face(id).ok_or("that face cannot be found on the part")?;
        let [point, normal] = [start.point, start.normal].map(|v| Vec3::new(v[0], v[1], v[2]));
        let plane = plane_on_face(normal, point);
        let (x, y) = (of(plane.x_dir), of(plane.y_dir()));
        let across = |p: DVec3| DVec3::new((p - of(plane.origin)).dot(x), (p - of(plane.origin)).dot(y), 0.0);
        let mut outline = Aabb::EMPTY;
        let mut sides = Vec::new();
        let mut rounds: Vec<(RoundEdge, f64)> = Vec::new();
        for edge in &info.edges {
            let shape = kernel.measured_shape(body, MeasuredEntity::Edge(*edge), false).map_err(|e| e.to_string())?;
            shape.samples.iter().flatten().for_each(|p| outline.add_point(across(of(*p))));
            match shape.form {
                Form::Line { .. } => {
                    if let (Some(first), Some(last)) = (shape.samples.first(), shape.samples.last()) {
                        sides.push([of(first[0]), of(last[1])]);
                    }
                }
                Form::Circle { centre, radius, .. } => {
                    let centre = of(centre).to_array().map(tidy).into();
                    let length = topology.edge(*edge).map_or(0.0, |e| e.length);
                    let same = |r: &&mut (RoundEdge, f64)| {
                        r.0.centre.distance(centre) < 1e-6 && (r.0.radius - radius).abs() < 1e-6
                    };
                    match rounds.iter_mut().find(same) {
                        Some((_, round)) => *round += length,
                        None => rounds.push((RoundEdge { centre, radius, whole: false }, length)),
                    }
                }
                _ => {}
            }
        }
        let rounds: Vec<RoundEdge> = rounds
            .into_iter()
            .map(|(edge, round)| RoundEdge { whole: round > edge.radius * std::f64::consts::TAU * 0.999, ..edge })
            .collect();
        // A whole circle reaches as far as its radius each way, wherever it was sampled.
        for round in rounds.iter().filter(|r| r.whole) {
            let (centre, reach) = (across(round.centre), DVec3::new(round.radius, round.radius, 0.0));
            outline.add_point(centre - reach);
            outline.add_point(centre + reach);
        }
        let origin = of(plane.origin);
        let middle = if outline.is_empty() {
            DVec3::from_array(start.point)
        } else {
            let c = outline.center();
            origin + x * tidy(c.x) + y * tidy(c.y)
        };
        Ok(StartFace { origin, x, y, middle, rounds, sides })
    }
}

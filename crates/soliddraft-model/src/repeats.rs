//! The places a part's own features repeat at: the holes of a hole feature, the copies of
//! a pattern feature and the points and circles of a sketch. An assembly pattern follows
//! one of these to put its copies of another part there.

use soliddraft_kernel_api::Vec3;
use soliddraft_sketch::{EntityKind, ORIGIN};

use crate::feature::{FeatureId, FeatureKind, PatternSpec};
use crate::{Document, FeatureStatus, plane_on_face};

/// How one place lies from the first, in the part's frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Move {
    /// Along this vector.
    Shift(Vec3),
    /// About an axis, right-handed.
    Turn {
        /// A point on the axis.
        origin: Vec3,
        /// Its direction.
        axis: Vec3,
        /// How far round.
        degrees: f64,
    },
}

/// Each place, as [`Repeats::places`] holds them, and the normal they are read by.
type Places = (Vec<(Move, Vec3)>, Option<Vec3>);

/// One feature's places.
#[derive(Clone, Debug, PartialEq)]
pub struct Repeats {
    /// The feature.
    pub feature: FeatureId,
    /// Its name in the tree.
    pub name: String,
    /// Each place: how it lies from the first, and where it is. A position is exact in
    /// the plane of the holes or the sketch and may be off it along the plane's normal.
    pub places: Vec<(Move, Vec3)>,
    /// The normal of the plane the positions are read in; `None` for a pattern of a
    /// feature with no holes.
    pub normal: Option<Vec3>,
}

impl Document {
    /// Every feature of the part that repeats at two places or more, in tree order.
    /// Position sketches that a hole feature uses are listed once, as the hole.
    pub fn repeats(&self) -> Vec<Repeats> {
        let hole_sketches: Vec<FeatureId> = self
            .features()
            .iter()
            .filter_map(|f| match &f.kind {
                FeatureKind::Hole(h) => h.sketch,
                _ => None,
            })
            .collect();
        self.features()
            .iter()
            .filter(|f| matches!(self.status(f.id), Some(FeatureStatus::Ok)) && !hole_sketches.contains(&f.id))
            .filter_map(|f| {
                let (places, normal) = self.places(f.id)?;
                (places.len() > 1).then(|| Repeats { feature: f.id, name: f.name.clone(), places, normal })
            })
            .collect()
    }

    /// The places of feature `id`, when it has any.
    fn places(&self, id: FeatureId) -> Option<Places> {
        let feature = self.feature(id)?;
        match &feature.kind {
            FeatureKind::Hole(h) => {
                let normal = h.face.fingerprint.normal?;
                let plane = plane_on_face(normal, Vec3::ZERO);
                let at: Vec<Vec3> =
                    self.hole_points(h).ok()?.iter().map(|p| plane.x_dir * p.u + plane.y_dir() * p.v).collect();
                Some((shifts(at), Some(normal)))
            }
            FeatureKind::Sketch(s) => {
                let plane = self.built_sketch(id)?.plane;
                let at: Vec<Vec3> = s
                    .sketch
                    .entities
                    .iter()
                    .filter(|e| e.id != ORIGIN && !e.construction)
                    .filter_map(|e| match e.kind {
                        EntityKind::Point { p } => Some(p),
                        EntityKind::Circle { center, .. } => Some(center),
                        _ => None,
                    })
                    .map(|p| plane.origin + plane.x_dir * p.u + plane.y_dir() * p.v)
                    .collect();
                Some((shifts(at), Some(plane.normal)))
            }
            FeatureKind::Pattern(p) => {
                // Copies are placed from the source's own place: its first hole, if it has one.
                let source = p.source.and_then(|s| self.places(s));
                let start = source.as_ref().and_then(|s| s.0.first()).map(|s| s.1);
                let normal = source.and_then(|s| s.1);
                let at = start.unwrap_or(Vec3::ZERO);
                let places = match p.layout {
                    PatternSpec::Linear { direction, spacing, count, second } => {
                        let first = direction.normalized()?;
                        let (across, gap, rows) = match second {
                            Some(row) => (row.direction.normalized()?, row.spacing, row.count),
                            None => (Vec3::ZERO, 0.0, 1),
                        };
                        (0..rows)
                            .flat_map(|j| (0..count).map(move |i| [i, j]))
                            .filter(|cell| *cell == [0, 0] || !p.skips(*cell))
                            .map(|[i, j]| {
                                let by = first * (spacing * f64::from(i)) + across * (gap * f64::from(j));
                                (Move::Shift(by), at + by)
                            })
                            .collect()
                    }
                    PatternSpec::Circular { axis_origin, axis_direction, count, angle } => {
                        let axis = axis_direction.normalized()?;
                        (0..count)
                            .filter(|i| *i == 0 || !p.skips([*i, 0]))
                            .map(|i| {
                                let degrees = angle * f64::from(i);
                                let turn = Move::Turn { origin: axis_origin, axis, degrees };
                                (turn, turned(at, axis_origin, axis, degrees))
                            })
                            .collect()
                    }
                };
                Some((places, normal))
            }
            _ => None,
        }
    }
}

fn shifts(at: Vec<Vec3>) -> Vec<(Move, Vec3)> {
    let Some(&first) = at.first() else { return Vec::new() };
    at.into_iter().map(|p| (Move::Shift(p - first), p)).collect()
}

/// `p` turned about the axis.
fn turned(p: Vec3, origin: Vec3, axis: Vec3, degrees: f64) -> Vec3 {
    let (sin, cos) = degrees.to_radians().sin_cos();
    let v = p - origin;
    origin + v * cos + axis.cross(v) * sin + axis * (axis.dot(v) * (1.0 - cos))
}

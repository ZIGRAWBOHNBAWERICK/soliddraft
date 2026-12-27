//! Whether each relation and dimension of a sketch holds, measured on the geometry itself.
//!
//! This is the one place that decides it. The solver only moves the geometry: what it says of
//! its own equations is never asked, because an equation can be met by geometry that came to
//! nothing. A line whose ends meet is as level as it is upright.

use crate::joints::Joints;
use crate::profile::JOIN_TOLERANCE;
use crate::{
    Align, Constraint, ConstraintId, ConstraintKind, DistanceKind, Entity, EntityId, EntityKind, P2, PointRef, Sketch,
};
use std::collections::HashMap;

impl Sketch {
    /// The relations and dimensions that do not hold where the geometry is now, in order of
    /// their ids. One holds when nothing it names is out by more than the distance within which
    /// the ends of a profile join, or by more than the coordinates themselves can say that far
    /// from the origin, and nothing it names has come to nothing: a line of no length, or an
    /// arc, circle or ellipse of no radius. A dimension that only measures always holds. One
    /// whose geometry is missing has nothing to measure, and is not listed.
    pub fn broken_relations(&self) -> Vec<ConstraintId> {
        self.measured().iter().filter(|s| s.broken()).map(|s| s.id).collect()
    }

    /// Every relation and driving dimension measured, in order of their ids.
    pub(crate) fn measured(&self) -> Vec<Standing> {
        let places = self.entities.iter().enumerate().map(|(i, e)| (e.id, i)).collect();
        let joints = Joints::new(&self.constraints, |_| None);
        let measure = Measure { sketch: self, places, joints };
        let driving = self.constraints.iter().filter(|c| !c.is_reference());
        let mut stands: Vec<_> = driving.map(|c| measure.stands(c)).collect();
        stands.sort_unstable_by_key(|s| s.id);
        stands
    }
}

/// How many of the smallest steps between coordinates a solve can leave them out by: a few for
/// each of the sums and products that an equation is made of.
const GRAINS: f64 = 32.0;

/// The most that being far from the origin can excuse, mm. Further out than coordinates can say
/// this, whether a relation holds cannot be known, and it is not said to.
const EXCUSED: f64 = 1e-4;

/// How one relation stands.
pub(crate) struct Standing {
    pub(crate) id: ConstraintId,
    /// How far out it is, in millimetres.
    pub(crate) out: f64,
    /// How far out it may be and still hold.
    slack: f64,
    /// Something it names has come to nothing.
    nothing: bool,
}

impl Standing {
    pub(crate) fn broken(&self) -> bool {
        self.nothing || self.misplaced()
    }

    /// Out of place. A drag can pass through a moment with something of no size, as when a
    /// circle's centre crosses the line the circle touches, and go on, so that is told apart.
    pub(crate) fn misplaced(&self) -> bool {
        self.out > self.slack || self.out.is_nan()
    }
}

/// Lengths of the sketch, with what each needs found once for all of them.
struct Measure<'a> {
    sketch: &'a Sketch,
    /// Where each entity is in the sketch.
    places: HashMap<EntityId, usize>,
    joints: Joints,
}

/// True for geometry that has no direction or no radius left.
fn came_to_nothing(kind: &EntityKind) -> bool {
    let none = |a: P2, b: P2| a.dist(b) <= JOIN_TOLERANCE;
    match *kind {
        EntityKind::Line { a, b } => none(a, b),
        EntityKind::Arc { center, start, .. } => none(center, start),
        EntityKind::Circle { radius, .. } => radius <= JOIN_TOLERANCE,
        EntityKind::Ellipse { center, major, minor } | EntityKind::EllipticArc { center, major, minor, .. } => {
            none(center, major) || none(center, minor)
        }
        EntityKind::Spline { ref points, .. } => points.iter().all(|p| none(*p, points[0])),
        EntityKind::Point { .. } | EntityKind::Text { .. } => false,
    }
}

/// How far the end of the shorter of two vectors is from the line it should lie along when the
/// second is `degrees` counter-clockwise of the first, either way round.
fn out_of_line(a: P2, b: P2, degrees: f64) -> f64 {
    let turned = b.angle() - a.angle() - degrees.to_radians();
    turned.sin().abs() * a.len().min(b.len())
}

/// How far `p` is from the infinite line, positive on its left.
fn beside((a, b): (P2, P2), p: P2) -> f64 {
    (b - a).cross(p - a) / a.dist(b)
}

fn line(e: &Entity) -> Option<(P2, P2)> {
    match e.kind {
        EntityKind::Line { a, b } => Some((a, b)),
        _ => None,
    }
}

fn circle(e: &Entity) -> Option<(P2, f64)> {
    Some((e.point(0)?, e.radius()?))
}

impl Measure<'_> {
    fn stands(&self, c: &Constraint) -> Standing {
        let Some(out) = self.error(&c.kind) else {
            return Standing { id: c.id, out: 0.0, slack: 0.0, nothing: false };
        };
        let named: Vec<_> = c.entities().iter().filter_map(|id| self.entity(*id)).collect();
        let nothing = named.iter().any(|e| came_to_nothing(&e.kind));
        let mut slack = JOIN_TOLERANCE;
        if out > slack {
            let sizes = named.iter().flat_map(|e| e.points()).flat_map(|p| [p.u.abs(), p.v.abs()]);
            let furthest = sizes.chain(named.iter().filter_map(|e| e.radius())).fold(0.0, f64::max);
            let grain = furthest * f64::EPSILON * GRAINS;
            slack += (grain * (1.0 + self.lever(&c.kind))).min(EXCUSED);
        }
        Standing { id: c.id, out, slack, nothing }
    }

    /// How many times further from a line's start than its end is the furthest thing measured
    /// beside it. That is by how much the measuring enlarges what the ends are out by.
    fn lever(&self, kind: &ConstraintKind) -> f64 {
        let ends = |id: EntityId| self.entity(id).map(|e| e.points()).unwrap_or_default();
        let (line, measured) = match *kind {
            ConstraintKind::PointOn { point, entity: line } | ConstraintKind::PointLineDistance { point, line, .. } => {
                (self.line(line), self.point(point).into_iter().collect())
            }
            ConstraintKind::Symmetric { a, b, axis } => {
                (self.line(axis), [a, b].into_iter().filter_map(|r| self.point(r)).collect())
            }
            ConstraintKind::Tangent { a, b } => (self.line(a).or(self.line(b)), [ends(a), ends(b)].concat()),
            ConstraintKind::Offset { a, b, .. } => (self.line(a), ends(b)),
            _ => return 0.0,
        };
        let Some((a, b)) = line else { return 0.0 };
        measured.into_iter().map(|p| p.dist(a) / a.dist(b)).fold(0.0, f64::max)
    }

    fn entity(&self, id: EntityId) -> Option<&Entity> {
        self.places.get(&id).map(|&at| &self.sketch.entities[at])
    }

    fn point(&self, r: PointRef) -> Option<P2> {
        self.entity(r.entity)?.point(r.index)
    }

    fn line(&self, id: EntityId) -> Option<(P2, P2)> {
        line(self.entity(id)?)
    }

    fn apart(&self, a: PointRef, b: PointRef) -> Option<f64> {
        Some(self.point(a)?.dist(self.point(b)?))
    }

    /// How far out the relation is, in millimetres, or nothing when it asks nothing of what is
    /// there: its geometry is missing or of another kind.
    fn error(&self, kind: &ConstraintKind) -> Option<f64> {
        Some(match *kind {
            ConstraintKind::Reference { .. } => return None,
            ConstraintKind::Coincident { a, b } => self.apart(a, b)?,
            ConstraintKind::PointOn { point, entity } => {
                let (p, e) = (self.point(point)?, self.entity(entity)?);
                match e.kind {
                    EntityKind::Line { a, b } => beside((a, b), p).abs(),
                    EntityKind::Arc { .. } | EntityKind::Circle { .. } => {
                        let (center, radius) = circle(e)?;
                        (center.dist(p) - radius).abs()
                    }
                    EntityKind::Ellipse { .. } | EntityKind::EllipticArc { .. } => {
                        let ellipse = crate::ellipse::Ellipse::of(&e.kind)?;
                        ellipse.at(ellipse.parameter(p)).dist(p)
                    }
                    EntityKind::Spline { mode, ref points } => crate::spline::nearest(mode, points, p).point.dist(p),
                    EntityKind::Point { p: q } => p.dist(q),
                    EntityKind::Text { .. } => return None,
                }
            }
            ConstraintKind::Horizontal { target } | ConstraintKind::Vertical { target } => {
                let (a, b) = match target {
                    Align::Line(id) => self.line(id)?,
                    Align::Points(a, b) => (self.point(a)?, self.point(b)?),
                };
                if matches!(kind, ConstraintKind::Horizontal { .. }) { (a.v - b.v).abs() } else { (a.u - b.u).abs() }
            }
            ConstraintKind::Parallel { a, b } => self.angle(a, b, 0.0)?,
            ConstraintKind::Perpendicular { a, b } => self.angle(a, b, 90.0)?,
            ConstraintKind::Angle { a, b, value, .. } => self.angle(a, b, value)?,
            ConstraintKind::Tangent { a, b } => self.tangency(a, b)?,
            ConstraintKind::Equal { a, b } => {
                let (a, b) = (self.entity(a)?, self.entity(b)?);
                if let (Some(a), Some(b)) = (a.length(), b.length()) {
                    (a - b).abs()
                } else if let (Some(a), Some(b)) = (a.radius(), b.radius()) {
                    (a - b).abs()
                } else {
                    let axes = |e: &Entity| {
                        let ellipse = crate::ellipse::Ellipse::of(&e.kind)?;
                        Some((ellipse.axis().len(), ellipse.center.dist(ellipse.minor)))
                    };
                    let (a, b) = (axes(a)?, axes(b)?);
                    (a.0 - b.0).abs().max((a.1 - b.1).abs())
                }
            }
            ConstraintKind::Midpoint { point, line } => {
                let (a, b) = self.line(line)?;
                self.point(point)?.dist(a.mid(b))
            }
            ConstraintKind::Concentric { a, b } => {
                let center = |id| {
                    let e = self.entity(id)?;
                    (e.is_curve() || crate::ellipse::Ellipse::of(&e.kind).is_some()).then(|| e.point(0))?
                };
                center(a)?.dist(center(b)?)
            }
            ConstraintKind::Symmetric { a, b, axis } => {
                let (start, end) = self.line(axis)?;
                let (a, b) = (self.point(a)?, self.point(b)?);
                let along = (end - start).normalized();
                (a + along.perp().scale(-2.0 * beside((start, end), a))).dist(b)
            }
            ConstraintKind::FixEntity { entity, ref at } => {
                let held = Entity { id: entity, kind: at.clone(), construction: false };
                let e = self.entity(entity)?;
                let moved = held.points().iter().zip(e.points()).map(|(p, q)| p.dist(q)).fold(0.0, f64::max);
                match (&held.kind, &e.kind) {
                    (EntityKind::Circle { radius: a, .. }, EntityKind::Circle { radius: b, .. }) => {
                        moved.max((a - b).abs())
                    }
                    _ => moved,
                }
            }
            ConstraintKind::Fix { point, at } => self.point(point)?.dist(at),
            ConstraintKind::Offset { .. } => self.offset(kind)?,
            ConstraintKind::OffsetCap { cap, a, b, .. } => {
                let (cap, a, b) = (self.entity(cap)?, self.point(a)?, self.point(b)?);
                let first = usize::from(cap.is_curve());
                let ends = cap.point(first)?.dist(a).max(cap.point(first + 1)?.dist(b));
                if cap.is_curve() { ends.max(cap.point(0)?.dist(a.mid(b))) } else { ends }
            }
            ConstraintKind::PatternTransform { a, b, translation, center, angle_degrees, .. } => {
                let (source, copy) = (self.entity(a)?, self.entity(b)?);
                if source.point_count() != copy.point_count() {
                    return None;
                }
                let (sin, cos) = angle_degrees.to_radians().sin_cos();
                let placed = |p: P2| {
                    let d = p - center;
                    center + P2::new(cos * d.u - sin * d.v, sin * d.u + cos * d.v) + translation
                };
                let apart = source.points().into_iter().zip(copy.points()).map(|(p, q)| placed(p).dist(q));
                let radius = (source.radius().unwrap_or(0.0) - copy.radius().unwrap_or(0.0)).abs();
                apart.fold(radius, f64::max)
            }
            ConstraintKind::Distance { a, b, kind, value, .. } => {
                let (a, b) = (self.point(a)?, self.point(b)?);
                let now = match kind {
                    DistanceKind::Aligned => a.dist(b),
                    DistanceKind::Horizontal => (a.u - b.u).abs(),
                    DistanceKind::Vertical => (a.v - b.v).abs(),
                };
                (now - value.abs()).abs()
            }
            ConstraintKind::PointLineDistance { point, line, value, .. } => {
                (beside(self.line(line)?, self.point(point)?).abs() - value.abs()).abs()
            }
            ConstraintKind::Radius { entity, value, diameter, .. } => {
                let radius = if diameter { value / 2.0 } else { value };
                (self.entity(entity)?.radius()? - radius.abs()).abs()
            }
        })
    }

    fn angle(&self, a: EntityId, b: EntityId, degrees: f64) -> Option<f64> {
        let ((a0, a1), (b0, b1)) = (self.line(a)?, self.line(b)?);
        Some(out_of_line(a1 - a0, b1 - b0, degrees))
    }

    /// At a shared end the curves run the same way there. Elsewhere the line, or the other
    /// circle, touches the circle.
    fn tangency(&self, a: EntityId, b: EntityId) -> Option<f64> {
        let (first, second) = (self.entity(a)?, self.entity(b)?);
        if let Some((pa, pb)) = self.joints.shared(first, second) {
            return Some(out_of_line(heading(first, pa.index)?, heading(second, pb.index)?, 0.0));
        }
        if let (Some(line), Some((center, radius))) = (line(first).or(line(second)), circle(first).or(circle(second))) {
            return Some((beside(line, center).abs() - radius).abs());
        }
        let ((ca, ra), (cb, rb)) = (circle(first)?, circle(second)?);
        let apart = ca.dist(cb);
        Some((apart - ra - rb).abs().min((apart - (ra - rb).abs()).abs()))
    }

    fn offset(&self, kind: &ConstraintKind) -> Option<f64> {
        let ConstraintKind::Offset { a, b, distance, reverse, opposite, ends, .. } = *kind else { return None };
        let (source, target) = (self.entity(a)?, self.entity(b)?);
        let distance = if reverse == opposite { distance } else { -distance };
        if let (EntityKind::Spline { mode, points }, EntityKind::Spline { points: now, .. }) =
            (&source.kind, &target.kind)
        {
            let fitted = crate::fit::offset_with(*mode, points, distance, crate::fit::FIT_TOLERANCE, Some(now.len()));
            // A spline that bends too tightly for the distance has no offset to be at.
            let Ok(fitted) = fitted else { return Some(f64::INFINITY) };
            if fitted.len() != now.len() {
                return Some(f64::INFINITY);
            }
            return Some(fitted.iter().zip(now).map(|(p, q)| p.dist(*q)).fold(0.0, f64::max));
        }
        let ends = ends.into_iter().flatten().filter_map(|(from, to)| Some((self.point(from)?, self.point(to)?)));
        if let (Some(source), Some((start, end))) = (line(source), line(target)) {
            let along = (source.1 - source.0).normalized();
            let square = ends.map(|(p, q)| along.dot(q - p).abs());
            let level = [start, end].map(|p| (beside(source, p) - distance).abs());
            return Some(square.chain(level).fold(0.0, f64::max));
        }
        let ((ca, ra), (cb, rb)) = (circle(source)?, circle(target)?);
        let radial = ends.map(|(p, q)| beside((ca, p), q).abs());
        Some(radial.fold(ca.dist(cb).max((ra - rb - distance).abs()), f64::max))
    }
}

/// Which way the entity runs at its end `index`, as long as the line or the radius there.
fn heading(e: &Entity, index: usize) -> Option<P2> {
    match e.kind {
        EntityKind::Line { a, b } => Some(b - a),
        EntityKind::Arc { center, .. } => Some((e.point(index)? - center).perp()),
        EntityKind::Spline { mode, ref points } => {
            let spans = crate::spline::spans(mode, points)?;
            let controls = if index == 0 { &spans.first()?.controls } else { &spans.last()?.controls };
            let last = controls.len() - 1;
            Some(if index == 0 { controls[1] - controls[0] } else { controls[last] - controls[last - 1] })
        }
        _ => None,
    }
}

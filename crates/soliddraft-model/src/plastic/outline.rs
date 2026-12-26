//! A face's outline moved in by a distance, for a lip that follows it.

use soliddraft_kernel_api::drawing::Curve3;
use soliddraft_kernel_api::{Loop, Plane, Point2, Segment, Vec3};

/// Nearer than this, two ends of an outline are one point, in millimetres.
const JOINED: f64 = 1e-6;

/// Rounds a length to a millionth of a micron. Sizes that add up on paper, such as 27.3 and
/// 0.6, then meet at one number, so faces meant to lie in one plane do.
pub(super) fn tidy(v: f64) -> f64 {
    (v * 1e12).round() / 1e12
}

pub(super) fn tidy_point(p: Point2) -> Point2 {
    Point2::new(tidy(p.u), tidy(p.v))
}

fn minus(a: Point2, b: Point2) -> Point2 {
    Point2::new(a.u - b.u, a.v - b.v)
}

fn along(a: Point2, d: Point2, t: f64) -> Point2 {
    Point2::new(a.u + d.u * t, a.v + d.v * t)
}

fn dot(a: Point2, b: Point2) -> f64 {
    a.u * b.u + a.v * b.v
}

fn cross(a: Point2, b: Point2) -> f64 {
    a.u * b.v - a.v * b.u
}

fn length(a: Point2) -> f64 {
    a.u.hypot(a.v)
}

fn gap(a: Point2, b: Point2) -> f64 {
    length(minus(a, b))
}

/// The left of a direction.
fn left(d: Point2) -> Point2 {
    Point2::new(-d.v, d.u)
}

/// One side of an outline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Side {
    Line {
        from: Point2,
        to: Point2,
    },
    /// `turn` is 1 counter-clockwise and -1 clockwise.
    Arc {
        centre: Point2,
        from: Point2,
        to: Point2,
        turn: f64,
    },
}

impl Side {
    fn ends(&self) -> (Point2, Point2) {
        match *self {
            Side::Line { from, to } | Side::Arc { from, to, .. } => (from, to),
        }
    }

    fn reversed(self) -> Side {
        match self {
            Side::Line { from, to } => Side::Line { from: to, to: from },
            Side::Arc { centre, from, to, turn } => Side::Arc { centre, from: to, to: from, turn: -turn },
        }
    }

    /// The unit direction of travel at a point of it.
    fn heading(&self, at: Point2) -> Point2 {
        let d = match *self {
            Side::Line { from, to } => minus(to, from),
            Side::Arc { centre, turn, .. } => {
                let out = left(minus(at, centre));
                Point2::new(out.u * turn, out.v * turn)
            }
        };
        let l = length(d);
        Point2::new(d.u / l, d.v / l)
    }

    /// Moved to its left by `by`, ends and all. None for an arc that shrinks to nothing.
    fn moved(self, by: f64) -> Option<Side> {
        match self {
            Side::Line { from, to } => {
                let n = left(self.heading(from));
                Some(Side::Line { from: along(from, n, by), to: along(to, n, by) })
            }
            Side::Arc { centre, from, to, turn } => {
                let r = gap(from, centre);
                let scale = (r - turn * by) / r;
                let at = |p: Point2| along(centre, minus(p, centre), scale);
                (scale * r > JOINED).then(|| Side::Arc { centre, from: at(from), to: at(to), turn })
            }
        }
    }

    fn with_ends(self, from: Point2, to: Point2) -> Side {
        match self {
            Side::Line { .. } => Side::Line { from, to },
            Side::Arc { centre, turn, .. } => Side::Arc { centre, from, to, turn },
        }
    }

    /// Twice the area between the side and the origin.
    fn area(&self) -> f64 {
        match *self {
            Side::Line { from, to } => cross(from, to),
            Side::Arc { centre, from, to, turn } => {
                let r = gap(from, centre);
                cross(from, to) + turn * r * r * (self.sweep() - self.sweep().sin())
            }
        }
    }

    /// The angle an arc turns through.
    fn sweep(&self) -> f64 {
        match *self {
            Side::Line { .. } => 0.0,
            Side::Arc { centre, from, to, turn } => {
                let (a, b) = (minus(from, centre), minus(to, centre));
                (turn * cross(a, b).atan2(dot(a, b))).rem_euclid(std::f64::consts::TAU)
            }
        }
    }
}

/// Where two sides' curves cross, nearest `near`.
fn crossing(a: &Side, b: &Side, near: Point2) -> Option<Point2> {
    let nearest = |points: Vec<Point2>| points.into_iter().min_by(|p, q| gap(*p, near).total_cmp(&gap(*q, near)));
    match (*a, *b) {
        (Side::Line { from: p, to: q }, Side::Line { from: r, to: s }) => {
            let (d, e) = (minus(q, p), minus(s, r));
            let turn = cross(d, e);
            (turn.abs() > 1e-9 * length(d) * length(e)).then(|| along(p, d, cross(minus(r, p), e) / turn))
        }
        (Side::Line { from: p, to: q }, Side::Arc { centre, from, .. })
        | (Side::Arc { centre, from, .. }, Side::Line { from: p, to: q }) => {
            let (d, r) = (minus(q, p), gap(from, centre));
            let foot = along(p, d, dot(minus(centre, p), d) / dot(d, d));
            let half = (r * r - gap(foot, centre).powi(2)).max(0.0).sqrt() / length(d);
            (gap(foot, centre) <= r + JOINED).then(|| nearest(vec![along(foot, d, half), along(foot, d, -half)]))?
        }
        (Side::Arc { centre: p, from: a, .. }, Side::Arc { centre: q, from: b, .. }) => {
            let (r, s, d) = (gap(a, p), gap(b, q), gap(p, q));
            if d <= JOINED || d > r + s + JOINED || d < (r - s).abs() - JOINED {
                return None;
            }
            let x = (d * d + r * r - s * s) / (2.0 * d);
            let h = (r * r - x * x).max(0.0).sqrt() / d;
            let foot = along(p, minus(q, p), x / d);
            let n = left(minus(q, p));
            nearest(vec![along(foot, n, h), along(foot, n, -h)])
        }
    }
}

/// The outline of a planar face in the coordinates of `plane`, counter-clockwise.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Outline {
    Circle { centre: Point2, radius: f64 },
    Sides(Vec<Side>),
}

impl Outline {
    /// The outer one of a face's loops. None when it holds a curve other than a line or a
    /// circular arc.
    pub(super) fn of(loops: &[Vec<Curve3>], plane: &Plane) -> Option<Outline> {
        // The largest loop is the outer one, so a loop that cannot be read might be it.
        let mut read: Vec<Outline> = loops.iter().map(|curves| Self::read(curves, plane)).collect::<Option<_>>()?;
        read.sort_by(|a, b| a.area().total_cmp(&b.area()));
        read.pop()
    }

    fn read(curves: &[Curve3], plane: &Plane) -> Option<Outline> {
        let flat = |p: Vec3| {
            let d = p - plane.origin;
            Point2::new(d.dot(plane.x_dir), d.dot(plane.y_dir()))
        };
        let mut sides = Vec::new();
        for curve in curves {
            match *curve {
                Curve3::Circle { center, radius, .. } if curves.len() == 1 => {
                    return Some(Outline::Circle { centre: flat(center), radius });
                }
                Curve3::Arc { center, radius, start_deg, end_deg, .. }
                    if curves.len() == 1 && end_deg - start_deg >= 360.0 - 1e-9 =>
                {
                    return Some(Outline::Circle { centre: flat(center), radius });
                }
                Curve3::Line { a, b } => sides.push(Side::Line { from: flat(a), to: flat(b) }),
                Curve3::Arc { center, normal, x_axis, radius, start_deg, end_deg } => {
                    let at = |deg: f64| {
                        let (s, c) = deg.to_radians().sin_cos();
                        flat(center + x_axis * (radius * c) + normal.cross(x_axis) * (radius * s))
                    };
                    let turn = normal.dot(plane.normal).signum();
                    sides.push(Side::Arc { centre: flat(center), from: at(start_deg), to: at(end_deg), turn });
                }
                _ => return None,
            }
        }
        // Each curve may be given either way round; the loop runs one way.
        let mut chain = vec![sides.first().copied()?];
        let mut rest = sides.split_off(1);
        while !rest.is_empty() {
            let end = chain.last()?.ends().1;
            let (i, side) = rest.iter().enumerate().find_map(|(i, side)| {
                let (from, to) = side.ends();
                if gap(from, end) <= JOINED {
                    Some((i, *side))
                } else {
                    (gap(to, end) <= JOINED).then(|| (i, side.reversed()))
                }
            })?;
            chain.push(side);
            rest.remove(i);
        }
        if gap(chain.last()?.ends().1, chain[0].ends().0) > JOINED {
            return None;
        }
        if chain.iter().map(Side::area).sum::<f64>() < 0.0 {
            chain = chain.into_iter().rev().map(Side::reversed).collect();
        }
        Some(Outline::Sides(chain))
    }

    fn area(&self) -> f64 {
        match self {
            Outline::Circle { radius, .. } => std::f64::consts::TAU * radius * radius,
            Outline::Sides(sides) => sides.iter().map(Side::area).sum::<f64>().abs(),
        }
    }

    /// The outline moved in by `by`, or out when negative, with sharp corners. None when
    /// nothing sound is left.
    pub(super) fn inset(&self, by: f64) -> Option<Outline> {
        let sides = match self {
            Outline::Circle { centre, radius } => {
                return (radius - by > JOINED).then(|| Outline::Circle { centre: *centre, radius: radius - by });
            }
            Outline::Sides(sides) => sides,
        };
        // Each side moved, with the side it came from. An arc that shrinks away leaves its
        // neighbours to meet in a corner.
        let moved: Vec<(Side, Side)> = sides.iter().filter_map(|s| Some((*s, s.moved(by)?))).collect();
        let n = moved.len();
        if n < 2 {
            return None;
        }
        let mut corners = Vec::with_capacity(n);
        for i in 0..n {
            let ((old, a), (next, b)) = (moved[i], moved[(i + 1) % n]);
            let (end, start) = (old.ends().1, next.ends().0);
            let smooth = gap(end, start) <= JOINED && cross(old.heading(end), next.heading(start)).abs() <= 1e-9;
            corners.push(if smooth { a.ends().1 } else { crossing(&a, &b, a.ends().1)? });
        }
        let out: Vec<Side> = (0..n).map(|i| moved[i].1.with_ends(corners[(i + n - 1) % n], corners[i])).collect();
        let sound = out.iter().zip(&moved).all(|(new, (old, _))| match (new, old) {
            // A side that turned round has been crossed by its neighbours.
            (Side::Line { from, to }, Side::Line { from: a, to: b }) => dot(minus(*to, *from), minus(*b, *a)) > 0.0,
            _ => gap(new.ends().0, new.ends().1) > 0.0 && new.sweep() <= old.sweep() + 1e-6,
        });
        sound.then_some(Outline::Sides(out))
    }

    /// The outline as a profile loop: counter-clockwise, or clockwise for a hole.
    pub(super) fn to_loop(&self, hole: bool) -> Loop {
        let sides = match self {
            Outline::Circle { centre, radius } => {
                return Loop(vec![Segment::Circle { center: tidy_point(*centre), radius: tidy(*radius) }]);
            }
            Outline::Sides(sides) if hole => sides.iter().rev().map(|s| s.reversed()).collect(),
            Outline::Sides(sides) => sides.clone(),
        };
        let segment = |side: &Side| match *side {
            Side::Line { from, to } => Segment::Line { from: tidy_point(from), to: tidy_point(to) },
            Side::Arc { centre, from, to, turn } => Segment::Arc {
                center: tidy_point(centre),
                from: tidy_point(from),
                to: tidy_point(to),
                clockwise: turn < 0.0,
            },
        };
        Loop(sides.iter().map(segment).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arc(centre: [f64; 2], r: f64, start: f64) -> Curve3 {
        Curve3::Arc {
            center: Vec3::new(centre[0], centre[1], 0.0),
            normal: Vec3::Z,
            x_axis: Vec3::X,
            radius: r,
            start_deg: start,
            end_deg: start + 90.0,
        }
    }

    fn line(a: [f64; 2], b: [f64; 2]) -> Curve3 {
        Curve3::Line { a: Vec3::new(a[0], a[1], 0.0), b: Vec3::new(b[0], b[1], 0.0) }
    }

    /// 100 x 60 with corners of radius 6, its sides given in mixed directions.
    fn plate() -> Outline {
        let curves = vec![
            line([-44.0, -30.0], [44.0, -30.0]),
            line([50.0, 24.0], [50.0, -24.0]),
            arc([44.0, -24.0], 6.0, 270.0),
            arc([44.0, 24.0], 6.0, 0.0),
            line([44.0, 30.0], [-44.0, 30.0]),
            line([-50.0, -24.0], [-50.0, 24.0]),
            arc([-44.0, 24.0], 6.0, 90.0),
            arc([-44.0, -24.0], 6.0, 180.0),
        ];
        Outline::of(&[curves], &Plane::XY).unwrap()
    }

    fn rounded(l: f64, w: f64, r: f64) -> f64 {
        2.0 * (l * w - (4.0 - std::f64::consts::PI) * r * r)
    }

    #[test]
    fn a_rounded_outline_moves_in_and_its_corners_turn_sharp() {
        let plate = plate();
        assert!((plate.area() - rounded(100.0, 60.0, 6.0)).abs() < 1e-9);
        let inside = plate.inset(2.1).unwrap();
        assert!((inside.area() - rounded(95.8, 55.8, 3.9)).abs() < 1e-9);
        // Past the corner radius the straight sides meet.
        let sharp = plate.inset(7.0).unwrap();
        assert!((sharp.area() - 2.0 * 86.0 * 46.0).abs() < 1e-9, "{sharp:?}");
        assert_eq!(sharp.to_loop(false).0.len(), 4);
        assert_eq!(plate.inset(31.0), None);
    }

    #[test]
    fn a_circle_and_an_l_shape_move_in() {
        let round = vec![Curve3::Circle { center: Vec3::ZERO, normal: Vec3::Z, radius: 40.0 }];
        assert_eq!(
            Outline::of(&[round], &Plane::XY).unwrap().inset(2.1),
            Some(Outline::Circle { centre: Point2::new(0.0, 0.0), radius: 37.9 })
        );
        let corners = [[0.0, 0.0], [20.0, 0.0], [20.0, 10.0], [10.0, 10.0], [10.0, 20.0], [0.0, 20.0]];
        let l: Vec<_> = (0..6).map(|i| line(corners[i], corners[(i + 1) % 6])).collect();
        let inside = Outline::of(&[l], &Plane::XY).unwrap().inset(1.0).unwrap();
        // 18 x 8 along the bottom and 8 x 10 above it.
        assert!((inside.area() - 2.0 * (18.0 * 8.0 + 8.0 * 10.0)).abs() < 1e-9, "{inside:?}");
    }
}

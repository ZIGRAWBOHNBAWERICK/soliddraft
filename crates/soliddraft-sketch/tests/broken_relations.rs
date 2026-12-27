//! A relation that does not hold is always named, and a sketch drawn near a solution finds it.

use soliddraft_sketch::{
    Align, ConstraintKind, DistanceKind, EntityId, EntityKind, P2, PointRef, Sketch, SolveStatus, solve::solve,
};

fn line(s: &mut Sketch, a: P2, b: P2) -> EntityId {
    s.add(EntityKind::Line { a, b }, false)
}

fn ends(s: &Sketch, id: EntityId) -> (P2, P2) {
    (s.point(PointRef::new(id, 0)).unwrap(), s.point(PointRef::new(id, 1)).unwrap())
}

fn beside((a, b): (P2, P2), p: P2) -> f64 {
    (b - a).cross(p - a) / a.dist(b)
}

/// Level and a few millimetres from the origin, far out along its own length: the smallest turn
/// of the line changes the distance more than any move of it. It used to come to nothing, which
/// is as level as a line can be, and the dimension was out by 3.25 mm in a sketch called fine.
#[test]
fn a_long_reach_does_not_shrink_a_level_line_to_nothing() {
    let mut s = Sketch::new();
    let l = line(&mut s, P2::new(128.6017, 2.7763), P2::new(139.0908, 3.3123));
    s.constrain(ConstraintKind::Horizontal { target: Align::Line(l) });
    let value = 3.7905;
    s.constrain(ConstraintKind::PointLineDistance { point: PointRef::ORIGIN, line: l, value, label: P2::ZERO });
    for _ in 0..2 {
        solve(&mut s, None, true);
        assert_eq!(s.status, SolveStatus::UnderDefined);
        let (a, b) = ends(&s, l);
        assert!((a.v - b.v).abs() < 1e-9 && (a.v.abs() - value).abs() < 1e-9, "{a:?} {b:?}");
        assert!((a.dist(b) - 10.5).abs() < 0.5, "{}", a.dist(b));
    }
}

/// One short line and one distance from the origin, far along the line and well off to its side.
/// Any value can be met by moving the line; turning it can only take it as far as its own end.
#[test]
fn a_short_line_moves_to_a_new_distance() {
    for value in [5.0, 30.0, 64.0, 150.0, 400.0] {
        let mut s = Sketch::new();
        let l = line(&mut s, P2::new(29.2, 39.4), P2::new(34.3, 36.1));
        s.constrain(ConstraintKind::PointLineDistance { point: PointRef::ORIGIN, line: l, value, label: P2::ZERO });
        solve(&mut s, None, true);
        assert_eq!(s.status, SolveStatus::UnderDefined, "{value}");
        assert!((beside(ends(&s, l), P2::ZERO).abs() - value).abs() < 1e-9, "{value}");
    }
}

/// The nearest place for the free end is on top of the held one. The line turns instead, and the
/// numbers come out whole.
#[test]
fn a_level_line_made_upright_keeps_its_length() {
    let mut s = Sketch::new();
    let l = line(&mut s, P2::new(-20.0, -10.0), P2::new(20.0, -10.0));
    let at = P2::new(20.0, -10.0);
    s.constrain(ConstraintKind::Fix { point: PointRef::new(l, 1), at });
    s.constrain(ConstraintKind::Vertical { target: Align::Line(l) });
    solve(&mut s, None, true);
    assert_eq!(s.status, SolveStatus::UnderDefined);
    let (a, b) = ends(&s, l);
    assert!(b == at && a.u == 20.0 && a.dist(b) >= 20.0, "{a:?} {b:?}");
}

/// Only a line of no length is both level and upright. That is no line, so both are named.
#[test]
fn relations_that_leave_no_line_are_named() {
    let mut s = Sketch::new();
    let l = line(&mut s, P2::new(10.0, 5.0), P2::new(30.0, 8.0));
    let level = s.constrain(ConstraintKind::Horizontal { target: Align::Line(l) });
    let upright = s.constrain(ConstraintKind::Vertical { target: Align::Line(l) });
    solve(&mut s, None, true);
    assert_eq!(s.status, SolveStatus::OverDefined { conflicting: vec![level, upright] });
}

/// Chains of lines at random slopes, with angles, right angles, equal lengths and distances
/// read off them, then drawn a little wrong: every end moved by up to a tenth of the shortest
/// line. Each must find a solution, with nothing broken, nothing gone and nothing thrown far.
#[test]
fn random_chains_drawn_near_a_solution_find_one() {
    let mut state = 7_u64;
    // Knuth's linear congruential generator, so that a failure can be run again.
    let mut random = move |low: f64, high: f64| {
        state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        low + (high - low) * (state >> 11) as f64 / (1_u64 << 53) as f64
    };
    for case in 0..400 {
        let mut s = Sketch::new();
        let mut at = P2::new(random(-150.0, 150.0), random(-150.0, 150.0));
        let mut slope = random(0.0, 360.0);
        let mut shortest = f64::INFINITY;
        let lines: Vec<EntityId> = (0..2 + case % 4)
            .map(|_| {
                slope += if random(0.0, 1.0) < 0.4 { 90.0 } else { random(20.0, 160.0) };
                let length = random(5.0, 100.0);
                shortest = length.min(shortest);
                let from = at;
                at = at + P2::from_angle(slope.to_radians()).scale(length);
                line(&mut s, from, at)
            })
            .collect();
        for pair in lines.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            s.constrain(ConstraintKind::Coincident { a: PointRef::new(a, 1), b: PointRef::new(b, 0) });
            let ((a0, a1), (b0, b1)) = (ends(&s, a), ends(&s, b));
            let value = ((b1 - b0).angle() - (a1 - a0).angle()).to_degrees().rem_euclid(180.0);
            if (value - 90.0).abs() < 1e-9 {
                s.constrain(ConstraintKind::Perpendicular { a, b });
            } else {
                s.constrain(ConstraintKind::Angle { a, b, value, label: P2::ZERO });
            }
        }
        for &l in &lines {
            let value = beside(ends(&s, l), P2::ZERO).abs();
            if value > shortest && random(0.0, 1.0) < 0.7 {
                let point = PointRef::ORIGIN;
                s.constrain(ConstraintKind::PointLineDistance { point, line: l, value, label: P2::ZERO });
            }
        }
        let (a, b) = (PointRef::new(lines[0], 0), PointRef::new(lines[1], 1));
        let value = s.point(a).unwrap().dist(s.point(b).unwrap());
        s.constrain(ConstraintKind::Distance { a, b, kind: DistanceKind::Aligned, value, label: P2::ZERO });

        let off = shortest / 10.0;
        for e in s.entities.iter_mut().skip(1) {
            for i in 0..2 {
                let p = e.point(i).unwrap() + P2::from_angle(random(0.0, 6.3)).scale(random(0.0, off));
                e.set_point(i, p);
            }
        }
        let drawn = s.clone();
        solve(&mut s, None, true);
        assert!(matches!(s.status, SolveStatus::UnderDefined | SolveStatus::FullyDefined), "{case}: {:?}", s.status);
        for c in &s.constraints {
            let out = match c.kind {
                ConstraintKind::Coincident { a, b } => s.point(a).unwrap().dist(s.point(b).unwrap()),
                ConstraintKind::Perpendicular { a, b } | ConstraintKind::Angle { a, b, .. } => {
                    let ((a0, a1), (b0, b1)) = (ends(&s, a), ends(&s, b));
                    let turned = (b1 - b0).angle() - (a1 - a0).angle() - c.value().unwrap_or(90.0).to_radians();
                    turned.sin().abs() * shortest
                }
                ConstraintKind::PointLineDistance { line, value, .. } => {
                    (beside(ends(&s, line), P2::ZERO).abs() - value).abs()
                }
                ConstraintKind::Distance { a, b, value, .. } => {
                    (s.point(a).unwrap().dist(s.point(b).unwrap()) - value).abs()
                }
                _ => unreachable!(),
            };
            assert!(out < 1e-6, "{case}: {:?} is out by {out}", c.kind);
        }
        for &l in &lines {
            let ((a, b), (was_a, was_b)) = (ends(&s, l), ends(&drawn, l));
            assert!(a.dist(b) > shortest / 2.0, "{case}: line {l} is {} long", a.dist(b));
            assert!(a.dist(was_a).max(b.dist(was_b)) < 20.0 * off, "{case}: line {l} went far");
        }
    }
}

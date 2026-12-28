//! A relation that does not hold is always named, and a sketch drawn near a solution finds it.

use soliddraft_sketch::{
    Align, ConstraintKind, DistanceKind, EntityId, EntityKind, ModelLink, ModelLinkKind, P2, PointRef, Sketch,
    SolveStatus,
    solve::{Drag, solve},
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

/// No line is both level and upright. The line stays level, as it was told first, and what it
/// cannot also be is named. Two points can be both: they meet.
#[test]
fn a_contradiction_is_named_and_the_rest_stays_whole() {
    let mut s = Sketch::new();
    let l = line(&mut s, P2::new(10.0, 5.0), P2::new(30.0, 8.0));
    s.constrain(ConstraintKind::Horizontal { target: Align::Line(l) });
    let upright = s.constrain(ConstraintKind::Vertical { target: Align::Line(l) });
    solve(&mut s, None, true);
    assert_eq!(s.status, SolveStatus::OverDefined { conflicting: vec![upright] });
    let (a, b) = ends(&s, l);
    assert!(a.v == b.v && (a.dist(b) - 409f64.sqrt()).abs() < 1e-9, "{a:?} {b:?}");

    s.remove_constraint(upright);
    let m = line(&mut s, P2::new(33.0, 2.0), P2::new(40.0, 20.0));
    let target = Align::Points(PointRef::new(l, 1), PointRef::new(m, 0));
    s.constrain(ConstraintKind::Horizontal { target });
    s.constrain(ConstraintKind::Vertical { target });
    solve(&mut s, None, true);
    assert_eq!(s.status, SolveStatus::UnderDefined);
    assert!(ends(&s, l).1.dist(ends(&s, m).0) < 1e-9);
}

/// However far a line has to turn, it turns there at the length it is drawn. The straight way
/// for its ends is through each other, or out along the direction asked for.
#[test]
fn lines_turn_at_their_own_length() {
    let direction = |degrees: f64| P2::from_angle(degrees.to_radians());
    let check = |s: &mut Sketch, lines: &[EntityId], turned: f64, what: &str| {
        let long: Vec<f64> = lines.iter().map(|l| ends(s, *l)).map(|(a, b)| a.dist(b)).collect();
        solve(s, None, true);
        assert_eq!(s.status, SolveStatus::UnderDefined, "{what}");
        for (l, long) in lines.iter().zip(long) {
            let (a, b) = ends(s, *l);
            assert!((a.dist(b) - long).abs() < 1e-6, "{what}: {long} became {}", a.dist(b));
        }
        let [a, b] = [lines[0], lines[lines.len() - 1]].map(|l| ends(s, l)).map(|(a, b)| (b - a).angle());
        assert!((b - a - turned.to_radians()).sin().abs() < 1e-9, "{what}");
    };
    for held in [true, false] {
        for drawn in [0.0, 0.5, 2.0, 30.0, 45.0, 60.0, 80.0, 90.0] {
            for turned in [0.0, 90.0] {
                let mut s = Sketch::new();
                let a = line(&mut s, P2::ZERO, P2::new(20.0, 0.0));
                let from = P2::new(30.0, 5.0);
                let b = line(&mut s, from, from + direction(drawn).scale(20.0));
                for point in [(a, 0), (a, 1), (b, 0)].map(|(l, i)| PointRef::new(l, i)).into_iter().filter(|_| held) {
                    s.constrain(ConstraintKind::Fix { point, at: s.point(point).unwrap() });
                }
                let square = ConstraintKind::Perpendicular { a, b };
                s.constrain(if turned == 0.0 { ConstraintKind::Parallel { a, b } } else { square });
                check(&mut s, &[a, b], turned, &format!("{drawn} to {turned}, held {held}"));
            }
        }
    }
    // The same line named by its ends.
    for lean in [0.0, 0.2] {
        let mut s = Sketch::new();
        let l = line(&mut s, P2::new(10.0, 0.0), P2::new(10.0 + lean, 10.0));
        let target = Align::Points(PointRef::new(l, 0), PointRef::new(l, 1));
        s.constrain(ConstraintKind::Horizontal { target });
        check(&mut s, &[l], 0.0, "ends made level");
        assert!((ends(&s, l).0.v - ends(&s, l).1.v).abs() < 1e-9);
    }
    // An angle edited to and fro.
    let mut s = Sketch::new();
    let a = line(&mut s, P2::ZERO, P2::new(40.0, 0.0));
    let b = line(&mut s, P2::ZERO, direction(60.0).scale(40.0));
    s.constrain(ConstraintKind::FixEntity { entity: a, at: s.entity(a).unwrap().kind.clone() });
    s.constrain(ConstraintKind::Coincident { a: PointRef::new(a, 0), b: PointRef::new(b, 0) });
    let angle = s.constrain(ConstraintKind::Angle { a, b, value: 60.0, label: P2::ZERO });
    for value in [120.0, 30.0, 150.0, 90.0, 5.0, 175.0] {
        s.constraint_mut(angle).unwrap().set_value(value);
        check(&mut s, &[a, b], value, &format!("angle {value}"));
    }
    // Directions that only follow from where points have to be.
    for mirrored in [true, false] {
        let mut s = Sketch::new();
        let a = line(&mut s, P2::ZERO, P2::new(20.0, 0.0));
        s.constrain(ConstraintKind::FixEntity { entity: a, at: s.entity(a).unwrap().kind.clone() });
        let to = if mirrored { P2::new(25.0, 5.0) } else { P2::new(5.0, 25.0) };
        let b = line(&mut s, P2::new(5.0, 5.0), to);
        let [p, q] = [0, 1].map(|i| PointRef::new(b, i));
        if mirrored {
            s.constrain(ConstraintKind::Symmetric { a: p, b: q, axis: a });
        } else {
            s.constrain(ConstraintKind::PointOn { point: p, entity: a });
            s.constrain(ConstraintKind::PointOn { point: q, entity: a });
        }
        check(&mut s, &[a, b], if mirrored { 90.0 } else { 0.0 }, "implied");
    }
}

/// An edge projected from the part is given. A relation it does not meet is named and moves
/// nothing, and what is joined to it stays joined where it is.
#[test]
fn a_projected_edge_and_what_is_joined_to_it_stay() {
    for length in [false, true] {
        let mut s = Sketch::new();
        let edge = line(&mut s, P2::ZERO, P2::new(20.0, 0.0));
        let other = line(&mut s, P2::new(20.0, 0.0), P2::new(35.0, 12.0));
        s.links.push(ModelLink {
            entities: vec![edge],
            kind: ModelLinkKind::Edge,
            reference: serde_json::Value::Null,
            label: String::new(),
            attachment: false,
            context: None,
            missing: None,
        });
        let [start, end] = [0, 1].map(|i| PointRef::new(edge, i));
        s.constrain(ConstraintKind::Coincident { a: PointRef::new(other, 0), b: end });
        let broken = s.constrain(if length {
            ConstraintKind::Distance { a: start, b: end, kind: DistanceKind::Aligned, value: 50.0, label: P2::ZERO }
        } else {
            ConstraintKind::Vertical { target: Align::Line(edge) }
        });
        let drawn = s.clone();
        solve(&mut s, None, true);
        assert_eq!(s.status, SolveStatus::OverDefined { conflicting: vec![broken] });
        assert_eq!(s.entities, drawn.entities);
    }
}

/// Two lengths that cannot both be: the point rests between them, and a pull at it changes
/// neither. A pull that would send a line's end out of all measure is not followed either.
#[test]
fn a_drag_never_makes_a_relation_worse() {
    let mut s = Sketch::new();
    let point = s.add(EntityKind::Point { p: P2::new(60.0, 0.0) }, false);
    let (a, b, kind, label) = (PointRef::ORIGIN, PointRef::new(point, 0), DistanceKind::Aligned, P2::ZERO);
    for value in [50.0, 70.0] {
        s.constrain(ConstraintKind::Distance { a, b, kind, value, label });
    }
    solve(&mut s, None, true);
    solve(&mut s, Some(Drag { point: b, to: P2::new(500.0, 0.0) }), false);
    assert!((s.point(b).unwrap().u - 60.0).abs() < 1e-6, "{:?}", s.point(b));

    // The second line turns with the pull. The first keeps its angle to it and has an end that
    // stays a given height off, so it grows without end as it comes level.
    let mut s = Sketch::new();
    let first = line(&mut s, P2::new(-94.68, 99.72), P2::new(-186.04, 105.78));
    let second = line(&mut s, P2::new(-186.04, 105.78), P2::new(-212.54, 83.14));
    let ends = [(first, 0), (first, 1), (second, 0), (second, 1)].map(|(l, i)| PointRef::new(l, i));
    s.constrain(ConstraintKind::Coincident { a: ends[1], b: ends[2] });
    s.constrain(ConstraintKind::Angle { a: first, b: second, value: 44.28, label });
    s.constrain(ConstraintKind::Distance { a: ends[2], b: ends[3], kind, value: 34.85, label });
    let height = 16.58;
    let upward = DistanceKind::Vertical;
    s.constrain(ConstraintKind::Distance { a: ends[3], b: ends[0], kind: upward, value: height, label });
    s.constrain(ConstraintKind::Fix { point: ends[2], at: P2::new(-186.04, 105.78) });
    solve(&mut s, None, true);
    let from = s.point(ends[3]).unwrap();
    for i in 1..=40 {
        solve(&mut s, Some(Drag { point: ends[3], to: from + P2::new(-0.3, 0.6).scale(f64::from(i)) }), false);
        let out = (s.point(ends[0]).unwrap().v - s.point(ends[3]).unwrap().v).abs() - height;
        assert!(out.abs() < 1e-6 || matches!(s.status, SolveStatus::OverDefined { .. }), "{i}: {out}");
    }
}

/// Joined points and arc ends a last digit apart, as a solve can leave them, stay as they are: a
/// part made again from a sketch that has not changed is the same part.
#[test]
fn a_solved_sketch_keeps_its_digits() {
    let mut s = Sketch::new();
    let l = line(&mut s, P2::new(-30.0, 2.0), P2::new(-2.0, -5e-15));
    let end = P2::new(2.0 + 9e-16, 0.0);
    let arc = s.add(EntityKind::Arc { center: P2::ZERO, start: P2::new(-2.0, 3e-15), end }, false);
    s.constrain(ConstraintKind::Coincident { a: PointRef::new(l, 1), b: PointRef::new(arc, 1) });
    let drawn = s.clone();
    solve(&mut s, None, true);
    assert_eq!(s.status, SolveStatus::UnderDefined);
    assert_eq!(s.entities, drawn.entities);
}

/// A slot far from the origin, where a coordinate has few digits left for a small sketch.
#[test]
fn a_slot_solves_far_from_the_origin() {
    for far in [0.0, 1e6, 1e7] {
        let at = |u: f64, v: f64| P2::new(far + u, far + v);
        let mut s = Sketch::new();
        let top = line(&mut s, at(0.0, 6.0), at(40.0, 6.1));
        let bottom = line(&mut s, at(40.0, -6.0), at(0.0, -6.0));
        let cap = |center, start, end| EntityKind::Arc { center, start, end };
        let right = s.add(cap(at(40.0, 0.0), at(40.0, -6.0), at(40.0, 6.1)), false);
        let left = s.add(cap(at(0.0, 0.0), at(0.0, 6.0), at(0.0, -6.0)), false);
        for (a, i, b, j) in [(top, 1, right, 2), (right, 1, bottom, 0), (bottom, 1, left, 2), (left, 1, top, 0)] {
            s.constrain(ConstraintKind::Coincident { a: PointRef::new(a, i), b: PointRef::new(b, j) });
        }
        for (a, b) in [(top, right), (bottom, right), (top, left), (bottom, left)] {
            s.constrain(ConstraintKind::Tangent { a, b });
        }
        s.constrain(ConstraintKind::Equal { a: left, b: right });
        solve(&mut s, None, true);
        assert_eq!(s.status, SolveStatus::UnderDefined, "{far}");
    }
}

/// Chains of lines at random slopes, with angles, right angles, equal lengths and distances
/// read off them, then drawn a little wrong: every end moved by up to a tenth of the shortest
/// line. Each must find a solution, with nothing broken, nothing gone and nothing thrown far. The
/// same goes for them a kilometre from the origin and at a thousandth of the size.
#[test]
fn random_chains_drawn_near_a_solution_find_one() {
    let mut state = 7_u64;
    // Knuth's linear congruential generator, so that a failure can be run again.
    let mut random = move |low: f64, high: f64| {
        state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        low + (high - low) * (state >> 11) as f64 / (1_u64 << 53) as f64
    };
    for case in 0..900 {
        let (far, size) = [(0.0, 1.0), (1e6, 1.0), (0.0, 1e-3)][case % 3];
        let mut s = Sketch::new();
        let base = P2::new(far, far);
        let point = PointRef::new(s.add(EntityKind::Point { p: base }, false), 0);
        s.constrain(ConstraintKind::Fix { point, at: base });
        let mut at = base + P2::new(random(-150.0, 150.0), random(-150.0, 150.0)).scale(size);
        let mut slope = random(0.0, 360.0);
        let mut shortest = f64::INFINITY;
        let lines: Vec<EntityId> = (0..2 + case % 4)
            .map(|_| {
                slope += if random(0.0, 1.0) < 0.4 { 90.0 } else { random(20.0, 160.0) };
                let length = random(5.0, 100.0) * size;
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
            let value = beside(ends(&s, l), base).abs();
            if value > shortest && random(0.0, 1.0) < 0.7 {
                s.constrain(ConstraintKind::PointLineDistance { point, line: l, value, label: P2::ZERO });
            }
        }
        let (a, b) = (PointRef::new(lines[0], 0), PointRef::new(lines[1], 1));
        let value = s.point(a).unwrap().dist(s.point(b).unwrap());
        s.constrain(ConstraintKind::Distance { a, b, kind: DistanceKind::Aligned, value, label: P2::ZERO });

        let off = shortest / 10.0;
        for e in s.entities.iter_mut().filter(|e| lines.contains(&e.id)) {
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
                    (beside(ends(&s, line), base).abs() - value).abs()
                }
                ConstraintKind::Fix { point, at } => s.point(point).unwrap().dist(at),
                ConstraintKind::Distance { a, b, value, .. } => {
                    (s.point(a).unwrap().dist(s.point(b).unwrap()) - value).abs()
                }
                _ => unreachable!(),
            };
            assert!(out < 1e-6, "{case}: {:?} is out by {out}", c.kind);
        }
        for &l in &lines {
            let ((a, b), (was_a, was_b)) = (ends(&s, l), ends(&drawn, l));
            assert!(a.dist(b) > shortest / 4.0, "{case}: line {l} is {} long", a.dist(b));
            assert!(a.dist(was_a).max(b.dist(was_b)) < 20.0 * off, "{case}: line {l} went far");
        }
    }
}

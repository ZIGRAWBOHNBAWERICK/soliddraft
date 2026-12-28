//! Whole sketch journeys: every drawing tool, every changing tool with its options, every relation and dimension
//! solved from a wrong start, driving and reference dimensions, and the closed regions with their holes.

use soliddraft_sketch::{
    Align, ConstraintId, ConstraintKind, DistanceKind, Entity, EntityId, EntityKind, P2, PointRef, ProfileError, Shape,
    Sketch, SketchError, SolveStatus, SplineMode,
    inference::SnapFilter,
    relations::Relation,
    solve, spline,
    tools::{
        ChamferSize, End, MirrorAxis, OffsetCap, OffsetOptions, Operation, PatternDirection, PatternSpec, PolygonMode,
        TrimOptions,
    },
};
use std::f64::consts::PI;

const TOL: f64 = 1e-6;

fn p(u: f64, v: f64) -> P2 {
    P2::new(u, v)
}

fn seg(a: P2, b: P2) -> EntityKind {
    EntityKind::Line { a, b }
}

fn arc(center: P2, start: P2, end: P2) -> EntityKind {
    EntityKind::Arc { center, start, end }
}

fn round(center: P2, radius: f64) -> EntityKind {
    EntityKind::Circle { center, radius }
}

fn line(s: &mut Sketch, a: P2, b: P2) -> EntityId {
    s.add(seg(a, b), false)
}

fn end(entity: EntityId, index: usize) -> PointRef {
    PointRef::new(entity, index)
}

fn at(s: &Sketch, entity: EntityId, index: usize) -> P2 {
    s.point(end(entity, index)).unwrap()
}

fn kind(s: &Sketch, id: EntityId) -> &EntityKind {
    &s.entity(id).unwrap().kind
}

#[track_caller]
fn near(got: P2, want: P2, what: &str) {
    assert!(got.dist(want) < TOL, "{what}: {got:?}, expected {want:?}");
}

#[track_caller]
fn close(got: f64, want: f64, what: &str) {
    assert!((got - want).abs() < TOL, "{what}: {got}, expected {want}");
}

/// Same type, same points in the same order, same radius.
#[track_caller]
fn same(got: &EntityKind, want: &EntityKind, what: &str) {
    let whole = |kind: &EntityKind| Entity { id: 1, kind: kind.clone(), construction: false };
    let (g, w) = (whole(got), whole(want));
    assert_eq!(g.kind_name(), w.kind_name(), "{what}");
    assert_eq!(g.point_count(), w.point_count(), "{what}");
    for (a, b) in g.points().into_iter().zip(w.points()) {
        assert!(a.dist(b) < TOL, "{what}: {got:?}, expected {want:?}");
    }
    close(g.radius().unwrap_or(0.0), w.radius().unwrap_or(0.0), what);
}

/// The ids hold exactly these curves, in this order.
#[track_caller]
fn holds(s: &Sketch, ids: &[EntityId], want: &[EntityKind], what: &str) {
    assert_eq!(ids.len(), want.len(), "{what}: how many curves");
    for (id, want) in ids.iter().zip(want) {
        same(kind(s, *id), want, what);
    }
}

#[track_caller]
fn run(s: &mut Sketch, operation: Operation) -> Vec<EntityId> {
    s.apply_operation(&operation).unwrap_or_else(|e| panic!("{operation:?}: {e}"))
}

/// The tool refuses and leaves the sketch as it was.
#[track_caller]
fn refused(s: &mut Sketch, operation: Operation) {
    let before = s.clone();
    assert!(s.apply_operation(&operation).is_err(), "accepted {operation:?}");
    assert_eq!(*s, before, "changed by a refused {operation:?}");
}

#[track_caller]
fn solved(s: &mut Sketch, what: &str) {
    solve::solve(s, None, true);
    assert!(matches!(s.status, SolveStatus::UnderDefined | SolveStatus::FullyDefined), "{what}: {:?}", s.status);
}

#[track_caller]
fn defined(s: &mut Sketch, what: &str) {
    solve::solve(s, None, true);
    assert_eq!(s.status, SolveStatus::FullyDefined, "{what}");
}

/// Holds a whole entity where it is.
fn hold(s: &mut Sketch, entity: EntityId) {
    let at = kind(s, entity).clone();
    s.constrain(ConstraintKind::FixEntity { entity, at });
}

/// Holds one point where it is.
fn pin(s: &mut Sketch, point: PointRef) {
    let at = s.point(point).unwrap();
    s.constrain(ConstraintKind::Fix { point, at });
}

fn distance(s: &mut Sketch, a: PointRef, b: PointRef, kind: DistanceKind, value: f64) -> ConstraintId {
    s.constrain(ConstraintKind::Distance { a, b, kind, value, label: P2::ZERO })
}

fn radius(s: &mut Sketch, entity: EntityId, value: f64, diameter: bool) -> ConstraintId {
    s.constrain(ConstraintKind::Radius { entity, value, diameter, label: P2::ZERO })
}

/// The areas of the closed regions, in listed order.
#[track_caller]
fn areas(s: &Sketch, want: &[f64], what: &str) {
    let got: Vec<f64> = s.regions().unwrap().iter().map(|r| r.area()).collect();
    assert_eq!(got.len(), want.len(), "{what}: {got:?}, expected {want:?}");
    for (got, want) in got.into_iter().zip(want) {
        close(got, *want, what);
    }
}

#[test]
fn ready_shapes_stand_about_their_centre_and_follow_each_size() {
    let c = p(12.0, -7.0);
    let about = |u: f64, v: f64| c + p(u, v);
    let corner = 4.0 - PI; // what a corner radius of 1 takes off all four corners together
    type Build = fn(&mut Sketch, P2) -> Result<Shape, SketchError>;
    // Name, builder, first area, new value for each size, area then, and where some points are then.
    #[allow(clippy::type_complexity)]
    let cases: [(&str, Build, f64, Vec<f64>, f64, Vec<(usize, usize, P2)>); 4] = [
        (
            "rectangle",
            |s, c| s.rectangle(c, 10.0, 6.0),
            60.0,
            vec![14.0, 4.0],
            56.0,
            vec![
                (0, 0, about(-7.0, -2.0)),
                (1, 0, about(7.0, -2.0)),
                (2, 0, about(7.0, 2.0)),
                (3, 0, about(-7.0, 2.0)),
            ],
        ),
        (
            "rounded rectangle",
            |s, c| s.rounded_rectangle(c, 10.0, 6.0, 1.0),
            60.0 - corner,
            vec![14.0, 8.0, 2.0],
            112.0 - 4.0 * corner,
            // Bottom, right, top and left lines, then the bottom right and top left arc centres.
            vec![
                (0, 0, about(-5.0, -4.0)),
                (0, 1, about(5.0, -4.0)),
                (1, 1, about(7.0, 2.0)),
                (2, 1, about(-5.0, 4.0)),
                (3, 1, about(-7.0, -2.0)),
                (4, 0, about(5.0, -2.0)),
                (6, 0, about(-5.0, 2.0)),
            ],
        ),
        (
            // The overall length is 16, so the end centres are 12 apart.
            "slot",
            |s, c| s.slot(c, 16.0, 4.0),
            48.0 + 4.0 * PI,
            vec![9.0, 6.0],
            54.0 + 9.0 * PI,
            vec![
                (0, 0, about(-4.5, -3.0)),
                (0, 1, about(4.5, -3.0)),
                (1, 0, about(4.5, 3.0)),
                (2, 0, about(4.5, 0.0)),
                (3, 0, about(-4.5, 0.0)),
            ],
        ),
        ("circle", |s, c| s.circle_at(c, 10.0), 25.0 * PI, vec![7.0], 12.25 * PI, vec![(0, 0, c)]),
    ];
    for (name, build, first, sizes, then, points) in cases {
        let mut s = Sketch::new();
        let shape = build(&mut s, c).unwrap();
        defined(&mut s, name);
        areas(&s, &[first], name);
        assert_eq!(shape.dimensions.len(), sizes.len(), "{name}: how many sizes");
        for (id, value) in shape.dimensions.iter().zip(sizes) {
            s.constraint_mut(*id).unwrap().set_value(value);
        }
        defined(&mut s, name);
        areas(&s, &[then], name);
        for (entity, index, want) in points {
            near(at(&s, shape.entities[entity], index), want, name);
        }
    }

    // An L drawn clockwise: 10 by 3 along the bottom and 4 by 3 above it.
    let mut s = Sketch::new();
    let corners = [p(3.0, 2.0), p(3.0, 8.0), p(7.0, 8.0), p(7.0, 5.0), p(13.0, 5.0), p(13.0, 2.0)];
    let shape = s.polyline_loop(&corners).unwrap();
    solved(&mut s, "loop");
    assert_eq!(shape.entities.len(), 6);
    for (i, id) in shape.entities.iter().enumerate() {
        same(kind(&s, *id), &seg(corners[i], corners[(i + 1) % 6]), "loop side");
    }
    areas(&s, &[42.0], "loop");
    assert!(s.regions().unwrap()[0].outer.signed_area() > 0.0, "an outer loop runs counter-clockwise");

    let mut s = Sketch::new();
    for bad in [0.0, -3.0, f64::NAN, f64::INFINITY] {
        assert!(s.rectangle(c, bad, 6.0).is_err() && s.rectangle(c, 10.0, bad).is_err(), "rectangle {bad}");
        assert!(s.rounded_rectangle(c, 10.0, 6.0, bad).is_err(), "corner {bad}");
        assert!(s.slot(c, bad, 4.0).is_err() && s.slot(c, 16.0, bad).is_err(), "slot {bad}");
        assert!(s.circle_at(c, bad).is_err(), "circle {bad}");
    }
    // Half the shorter side leaves no straight edge there.
    assert_eq!(s.rounded_rectangle(c, 10.0, 6.0, 3.0), Err(SketchError::RadiusTooLarge { radius: 3.0, limit: 3.0 }));
    assert_eq!(s.slot(c, 4.0, 4.0), Err(SketchError::SlotTooShort { length: 4.0, width: 4.0 }));
    assert_eq!(s.polyline_loop(&corners[..2]), Err(SketchError::TooFewPoints(2)));
    assert_eq!(s, Sketch::new(), "a refused shape leaves nothing behind");
}

#[test]
fn circles_arcs_and_snapped_lines_go_where_they_were_picked() {
    let c = p(1.0, 2.0);
    let centred = |clockwise| Operation::CentrepointArc {
        center: c,
        start: p(4.0, 2.0),
        end: p(1.0, 9.0),
        clockwise,
        construction: false,
    };
    // Points of a circle of radius 5 about (10, -4).
    let through = |u, v| Operation::ThreePointArc {
        start: p(15.0, -4.0),
        end: p(10.0, 1.0),
        through: p(u, v),
        construction: false,
    };
    let cases = [
        (
            "circle through three points",
            Operation::PerimeterCircle { a: p(7.0, 1.0), b: p(2.0, 6.0), c: p(-3.0, 1.0), construction: false },
            round(p(2.0, 1.0), 5.0),
        ),
        // The end pick only gives a direction; the radius is 3. Arcs are stored counter-clockwise.
        ("counter-clockwise", centred(false), arc(c, p(4.0, 2.0), p(1.0, 5.0))),
        ("clockwise", centred(true), arc(c, p(1.0, 5.0), p(4.0, 2.0))),
        ("short way", through(13.0, 0.0), arc(p(10.0, -4.0), p(15.0, -4.0), p(10.0, 1.0))),
        ("long way", through(5.0, -4.0), arc(p(10.0, -4.0), p(10.0, 1.0), p(15.0, -4.0))),
    ];
    for (name, operation, want) in cases {
        let mut s = Sketch::new();
        let ids = run(&mut s, operation);
        holds(&s, &ids, &[want], name);
        assert!(!s.entity(ids[0]).unwrap().construction, "{name}");
    }

    // A tangent arc leaves along the curve it continues. Its centre is square to that direction.
    let straight = seg(P2::ZERO, p(4.0, 0.0));
    let bend = arc(P2::ZERO, p(5.0, 0.0), p(0.0, 5.0));
    let cases = [
        ("left of a line's end", &straight, 1, p(6.0, 2.0), arc(p(4.0, 2.0), p(4.0, 0.0), p(6.0, 2.0))),
        ("right of a line's end", &straight, 1, p(6.0, -2.0), arc(p(4.0, -2.0), p(6.0, -2.0), p(4.0, 0.0))),
        ("from a line's start", &straight, 0, p(-3.0, 3.0), arc(p(0.0, 3.0), p(-3.0, 3.0), p(0.0, 0.0))),
        ("from an arc's end", &bend, 2, p(-2.0, 7.0), arc(p(0.0, 7.0), p(-2.0, 7.0), p(0.0, 5.0))),
        ("from an arc's start", &bend, 1, p(7.0, -2.0), arc(p(7.0, 0.0), p(5.0, 0.0), p(7.0, -2.0))),
    ];
    for (name, source, index, to, want) in cases {
        let mut s = Sketch::new();
        let from = s.add(source.clone(), false);
        let ids = run(&mut s, Operation::TangentArc { from: end(from, index), end: to, construction: false });
        holds(&s, &ids, std::slice::from_ref(&want), name);
        let mut names: Vec<_> = s.constraints_of(ids[0]).map(|c| c.name()).collect();
        names.sort_unstable();
        assert_eq!(names, ["Coincident", "Tangent"], "{name}");
        solved(&mut s, name);
        same(kind(&s, ids[0]), &want, name);
    }

    // Construction curves guide and never close a region.
    for construction in [false, true] {
        let mut s = Sketch::new();
        let circle = Operation::PerimeterCircle { a: p(7.0, 1.0), b: p(2.0, 6.0), c: p(-3.0, 1.0), construction };
        let ids = run(&mut s, circle);
        let ids = [ids, run(&mut s, Operation::Add { kind: round(p(30.0, 0.0), 2.0), construction })].concat();
        assert!(ids.iter().all(|id| s.entity(*id).unwrap().construction == construction));
        if construction {
            assert_eq!(s.regions(), Err(ProfileError::NoLoop));
        } else {
            areas(&s, &[25.0 * PI, 4.0 * PI], "circles");
        }
    }

    let mut s = Sketch::new();
    let from = s.add(straight.clone(), false);
    refused(&mut s, Operation::TangentArc { from: end(from, 1), end: p(9.0, 0.0), construction: false });
    let (a, b, c) = (P2::ZERO, p(2.0, 1.0), p(4.0, 2.0));
    refused(&mut s, Operation::PerimeterCircle { a, b, c, construction: false });
    refused(&mut s, Operation::ThreePointArc { start: a, end: a, through: b, construction: false });
    refused(&mut s, Operation::CentrepointArc { center: a, start: b, end: a, clockwise: false, construction: false });
    refused(&mut s, Operation::Add { kind: round(a, 0.0), construction: false });
}

#[test]
fn polygons_ellipses_and_splines_have_the_size_and_course_they_were_given() {
    let c = p(3.0, 4.0);
    let pick = p(8.0, 4.0); // 5 from the centre
    let mut s = Sketch::new();
    let ids = run(&mut s, Operation::Polygon { center: c, vertex: pick, sides: 4 });
    let q = [pick, p(3.0, 9.0), p(-2.0, 4.0), p(3.0, -1.0)];
    holds(&s, &ids, &[seg(q[0], q[1]), seg(q[1], q[2]), seg(q[2], q[3]), seg(q[3], q[0])], "plain polygon");

    // Corners on the circle: n/2 r^2 sin(2 pi/n). Sides touching it: n r^2 tan(pi/n).
    let area = |mode, sides: u32, r: f64| {
        let n = f64::from(sides);
        match mode {
            PolygonMode::Inscribed => n / 2.0 * r * r * (2.0 * PI / n).sin(),
            PolygonMode::Circumscribed => n * r * r * (PI / n).tan(),
        }
    };
    // The sides in order. The turn is where the first corner points, or the middle of the first side
    // when the sides touch the circle; the corners are then half a step back and r / cos(half) out.
    let outline = |center: P2, turn: f64, sides: u32, r: f64, mode: PolygonMode| -> Vec<EntityKind> {
        let step = 360.0 / f64::from(sides);
        let (first, reach) = match mode {
            PolygonMode::Inscribed => (turn, r),
            PolygonMode::Circumscribed => (turn - step / 2.0, r / (step / 2.0).to_radians().cos()),
        };
        let corner = |i: u32| center + P2::from_angle((first + step * f64::from(i)).to_radians()).scale(reach);
        (0..sides).map(|i| seg(corner(i), corner(i + 1))).collect()
    };
    for mode in [PolygonMode::Inscribed, PolygonMode::Circumscribed] {
        let other = if mode == PolygonMode::Inscribed { PolygonMode::Circumscribed } else { PolygonMode::Inscribed };
        for (sides, turn) in [(3, 0.0), (5, 25.0), (6, -140.0)] {
            let what = format!("{mode:?} {sides} turned {turn}");
            let mut s = Sketch::new();
            let point = c + P2::from_angle(f64::to_radians(turn)).scale(5.0);
            let mut ids = run(&mut s, Operation::RegularPolygon { center: c, point, sides, mode });
            let circle = *ids.last().unwrap();
            holds(&s, &ids[..ids.len() - 1], &outline(c, turn, sides, 5.0, mode), &what);
            areas(&s, &[area(mode, sides, 5.0)], &what);
            same(kind(&s, circle), &round(c, 5.0), &what);
            assert!(s.entity(circle).unwrap().construction, "{what}");
            // One change at a time, then several. The centre and the turn stay through all of them.
            let edits = [
                (8, 5.0, mode),
                (3, 5.0, mode),
                (3, 2.0, mode),
                (3, 2.0, other),
                (7, 2.0, other),
                (7, 6.5, other),
                (4, 3.0, mode),
            ];
            for (sides, radius, mode) in edits {
                let what = format!("{what} then {mode:?} {sides} at {radius}");
                let before = ids;
                ids = run(&mut s, Operation::EditPolygon { circle, sides, radius, mode });
                let n = sides as usize;
                assert_eq!(ids.len(), n + 1, "{what}");
                assert_eq!(ids[n], circle, "{what}: the same circle");
                let stay = n.min(before.len() - 1);
                assert_eq!(ids[..stay], before[..stay], "{what}: the sides that stay");
                assert_eq!(s.drawn().filter(|e| e.is_line()).count(), n, "{what}: sides left");
                let polygon = s.polygon_of(ids[n - 1]).unwrap();
                assert_eq!((polygon.mode, polygon.circle, &polygon.edges[..]), (mode, circle, &ids[..n]), "{what}");
                holds(&s, &ids[..n], &outline(c, turn, sides, radius, mode), &what);
                solved(&mut s, &what);
                holds(&s, &ids[..n], &outline(c, turn, sides, radius, mode), &what);
                areas(&s, &[area(mode, sides, radius)], &what);
                same(kind(&s, circle), &round(c, radius), &what);
            }
            // Moved by (4, -3) to (7, 1), then a quarter turn left about (1, 1): the centre goes to
            // (1, 7), and an edit keeps the new place and turn.
            run(&mut s, Operation::Move { entities: ids.clone(), displacement: p(4.0, -3.0) });
            let (entities, center) = (ids.clone(), p(1.0, 1.0));
            run(&mut s, Operation::Rotate { entities, center, angle_degrees: 90.0, copy: false });
            let moved = p(1.0, 7.0);
            holds(&s, &ids[..4], &outline(moved, turn + 90.0, 4, 3.0, mode), &what);
            let ids = run(&mut s, Operation::EditPolygon { circle, sides: 5, radius: 4.0, mode: other });
            holds(&s, &ids[..5], &outline(moved, turn + 90.0, 5, 4.0, other), &what);
            same(kind(&s, circle), &round(moved, 4.0), &what);

            for (sides, radius) in [(5, 0.0), (5, -3.0), (5, f64::INFINITY), (2, 3.0), (1001, 3.0)] {
                refused(&mut s, Operation::EditPolygon { circle, sides, radius, mode });
            }
            refused(&mut s, Operation::EditPolygon { circle: ids[0], sides: 5, radius: 3.0, mode });
            // Without one of its sides it is a polygon no more.
            s.remove_entity(ids[1]);
            refused(&mut s, Operation::EditPolygon { circle, sides: 5, radius: 3.0, mode });
        }
        for (sides, point) in [(2, pick), (1001, pick), (6, c)] {
            refused(&mut Sketch::new(), Operation::RegularPolygon { center: c, point, sides, mode });
        }
    }

    // An ellipse with half axes 5 and 3, then its upper half closed by a line.
    let (center, major, minor) = (p(3.0, 2.0), p(8.0, 2.0), p(3.0, 5.0));
    let mut s = Sketch::new();
    run(&mut s, Operation::Add { kind: EntityKind::Ellipse { center, major, minor }, construction: false });
    areas(&s, &[15.0 * PI], "ellipse");
    let mut s = Sketch::new();
    let half = EntityKind::EllipticArc { center, major, minor, start: major, end: p(-2.0, 2.0) };
    let ids = run(&mut s, Operation::Add { kind: half, construction: false });
    near(s.entity(ids[0]).unwrap().midpoint(), minor, "the upper half");
    line(&mut s, p(-2.0, 2.0), major);
    areas(&s, &[7.5 * PI], "half an ellipse");

    // A fitted spline passes through its points. With no bend at its ends the bend in the middle is
    // 6 (P0 - 2 P1 + P2) / 4 = (0, -12), so halfway along the first piece it is 12/16 above the chord.
    let fit = [p(0.0, 0.0), p(4.0, 4.0), p(8.0, 0.0)];
    let pieces = spline::spans(SplineMode::Fit, &fit).unwrap();
    near(pieces[0].at(0.5), p(2.0, 2.75), "fitted spline");
    near(spline::midpoint(SplineMode::Fit, &fit), fit[1], "fitted spline");
    for q in fit {
        close(spline::nearest(SplineMode::Fit, &fit, q).point.dist(q), 0.0, "fit point");
    }
    // A control spline is only drawn towards its inner points.
    let k = [p(1.0, 1.0), p(4.0, 7.0), p(7.0, 1.0), p(9.0, 5.0), p(12.0, 0.0)];
    let middles = [
        (3, (k[0] + k[1].scale(2.0) + k[2]).scale(0.25)),
        (4, (k[0] + k[1].scale(3.0) + k[2].scale(3.0) + k[3]).scale(0.125)),
        (5, (k[1] + k[2].scale(2.0) + k[3]).scale(0.25)),
    ];
    for (count, want) in middles {
        near(spline::midpoint(SplineMode::Control, &k[..count]), want, &format!("{count} control points"));
    }
    // A parabola encloses two thirds of its control triangle, 6 * 6 / 2, with the chord.
    let mut s = Sketch::new();
    let curve = EntityKind::Spline { mode: SplineMode::Control, points: k[..3].to_vec() };
    run(&mut s, Operation::Add { kind: curve, construction: false });
    line(&mut s, k[2], k[0]);
    areas(&s, &[12.0], "under a parabola");

    // Fit spline: points stay, a curve becomes construction, and the spline keeps to both.
    let mut s = Sketch::new();
    let picked = [p(0.0, 1.0), p(3.0, 5.0), p(7.0, 4.0), p(12.0, 8.0)];
    let ids: Vec<_> = picked.iter().map(|q| s.add(EntityKind::Point { p: *q }, false)).collect();
    let bend = s.add(arc(p(30.0, 0.0), p(36.0, 0.0), p(30.0, 6.0)), false);
    refused(&mut s, Operation::FitSpline { entities: ids.clone(), tolerance: Some(0.0) });
    refused(&mut s, Operation::FitSpline { entities: vec![ids[0], bend], tolerance: None });
    let on_points = run(&mut s, Operation::FitSpline { entities: ids, tolerance: None })[0];
    let on_arc = run(&mut s, Operation::FitSpline { entities: vec![bend], tolerance: Some(0.01) })[0];
    for q in picked {
        assert!(s.entity(on_points).unwrap().nearest(q).1 < 0.0011, "the spline misses {q:?}");
    }
    for i in 0..=9 {
        let q = p(30.0, 0.0) + P2::from_angle(PI / 18.0 * f64::from(i)).scale(6.0);
        assert!(s.entity(on_arc).unwrap().nearest(q).1 < 0.011, "the spline misses the arc at {q:?}");
    }
    assert!(s.entity(bend).unwrap().construction && !s.entity(on_arc).unwrap().construction);

    // A snapped line lands on what each filter names and keeps that relation.
    use SnapFilter as F;
    let slope = seg(P2::ZERO, p(8.0, 6.0)); // 0.8 along, 0.6 up
    let flat = seg(p(2.0, 4.0), p(10.0, 4.0));
    let ring = round(P2::ZERO, 5.0);
    // What is there, first pick and filter, second pick and filter, where both land, the relations kept.
    let cases = [
        (&flat, (p(10.2, 4.1), F::All), (p(20.0, 9.0), F::None), p(10.0, 4.0), p(20.0, 9.0), vec!["Coincident"]),
        (&flat, (p(10.2, 4.1), F::None), (p(20.0, 9.0), F::None), p(10.2, 4.1), p(20.0, 9.0), vec![]),
        (&flat, (p(6.1, 4.2), F::Midpoint), (p(9.0, 9.0), F::None), p(6.0, 4.0), p(9.0, 9.0), vec!["Midpoint"]),
        (&flat, (p(5.0, 4.3), F::On), (p(9.0, 9.0), F::None), p(5.0, 4.0), p(9.0, 9.0), vec!["On entity"]),
        (
            &flat,
            (p(10.2, 4.1), F::Point),
            (p(20.0, 4.2), F::Axes),
            p(10.0, 4.0),
            p(20.0, 4.0),
            vec!["Coincident", "Horizontal"],
        ),
        (
            &flat,
            (p(10.2, 4.1), F::Point),
            (p(10.3, 15.0), F::Axes),
            p(10.0, 4.0),
            p(10.0, 15.0),
            vec!["Coincident", "Vertical"],
        ),
        // 5.02 along the slope, then 5.02 square to it.
        (
            &slope,
            (p(0.0, 10.0), F::None),
            (p(4.1, 12.9), F::Parallel),
            p(0.0, 10.0),
            p(4.016, 13.012),
            vec!["Parallel"],
        ),
        (
            &slope,
            (p(20.0, 6.0), F::None),
            (p(17.1, 10.1), F::Perpendicular),
            p(20.0, 6.0),
            p(16.988, 10.016),
            vec!["Perpendicular"],
        ),
        (
            &ring,
            (p(5.3, 0.0), F::On),
            (p(5.2, 6.0), F::Tangent),
            p(5.0, 0.0),
            p(5.0, 6.0),
            vec!["On entity", "Tangent"],
        ),
    ];
    for (there, (start, start_filter), (to, end_filter), a, b, relations) in cases {
        let what = format!("{start_filter:?} then {end_filter:?}");
        let mut s = Sketch::new();
        let there = s.add(there.clone(), false);
        hold(&mut s, there);
        let ids = run(
            &mut s,
            Operation::SnappedLine { start, end: to, reach: 0.5, start_filter, end_filter, construction: false },
        );
        holds(&s, &ids, &[seg(a, b)], &what);
        let mut names: Vec<_> = s.constraints_of(ids[0]).map(|c| c.name()).collect();
        names.sort_unstable();
        assert_eq!(names, relations, "{what}");
        solved(&mut s, &what);
        holds(&s, &ids, &[seg(a, b)], &what);
    }
}

#[test]
fn trim_extend_and_split_change_the_picked_side_only() {
    let plain = TrimOptions::default();
    let keep = TrimOptions { keep_as_construction: true, ..plain };
    let protect = TrimOptions { ignore_construction: true, ..plain };
    // A line of 20 crossed at 4 and 13.
    let fence = || {
        let mut s = Sketch::new();
        let target = line(&mut s, P2::ZERO, p(20.0, 0.0));
        let first = line(&mut s, p(4.0, -2.0), p(4.0, 7.0));
        let second = line(&mut s, p(13.0, -2.0), p(13.0, 7.0));
        (s, target, first, second)
    };
    let part = |from: f64, to: f64| seg(p(from, 0.0), p(to, 0.0));
    let trims = [
        (2.0, vec![part(4.0, 20.0)], part(0.0, 4.0)),
        (8.0, vec![part(0.0, 4.0), part(13.0, 20.0)], part(4.0, 13.0)),
        (17.0, vec![part(0.0, 13.0)], part(13.0, 20.0)),
    ];
    for (u, kept, removed) in trims {
        for options in [plain, keep, protect] {
            let what = format!("trim at {u}, {options:?}");
            let (mut s, target, ..) = fence();
            let ids = run(&mut s, Operation::Trim { entity: target, at: p(u, 0.4), options });
            let mut want = kept.clone();
            if options.keep_as_construction {
                want.push(removed.clone());
            }
            holds(&s, &ids, &want, &what);
            for (i, id) in ids.iter().enumerate() {
                assert_eq!(s.entity(*id).unwrap().construction, i >= kept.len(), "{what}: piece {i}");
            }
            assert_eq!(s.drawn().count(), want.len() + 2, "{what}: nothing else is left or lost");
        }
    }
    for outside in [false, true] {
        let (mut s, entity, a, b) = fence();
        let ids = run(&mut s, Operation::TrimBounded { entity, a: b, b: a, outside, options: plain });
        let want = if outside { vec![part(4.0, 13.0)] } else { vec![part(0.0, 4.0), part(13.0, 20.0)] };
        holds(&s, &ids, &want, &format!("between bounds, outside {outside}"));
    }
    let (mut s, target, first, _) = fence();
    refused(&mut s, Operation::Trim { entity: target, at: p(4.0, 0.0), options: plain });
    refused(&mut s, Operation::TrimBounded { entity: target, a: first, b: first, outside: false, options: plain });
    s.entity_mut(target).unwrap().construction = true;
    refused(&mut s, Operation::Trim { entity: target, at: p(8.0, 0.0), options: protect });

    // Curves: a circle loses the picked half, an arc the picked end, a curve nothing crosses goes whole.
    let c = p(3.0, 2.0);
    let (left, right, top) = (p(-2.0, 2.0), p(8.0, 2.0), p(3.0, 7.0));
    let level = seg(p(-9.0, 2.0), p(9.0, 2.0));
    let upright = seg(p(3.0, 5.0), p(3.0, 9.0));
    let cases = [
        ("top of a circle", round(c, 5.0), &level, p(4.0, 9.0), vec![arc(c, left, right)]),
        ("bottom of a circle", round(c, 5.0), &level, p(4.0, -4.0), vec![arc(c, right, left)]),
        ("start of an arc", arc(c, right, left), &upright, p(7.0, 5.0), vec![arc(c, top, left)]),
        ("end of an arc", arc(c, right, left), &upright, p(-1.0, 5.0), vec![arc(c, right, top)]),
        ("nothing crosses", seg(p(0.0, 20.0), p(5.0, 20.0)), &upright, p(1.0, 20.0), vec![]),
    ];
    for (name, target, cutter, pick, want) in cases {
        let mut s = Sketch::new();
        let entity = s.add(target, false);
        s.add(cutter.clone(), false);
        let ids = run(&mut s, Operation::Trim { entity, at: pick, options: plain });
        holds(&s, &ids, &want, name);
        assert_eq!(s.drawn().count(), want.len() + 1, "{name}");
    }

    // A stroke down through two lines cuts both between the fence posts, and each cut can be taken back.
    let (mut s, low, ..) = fence();
    let high = line(&mut s, p(0.0, 5.0), p(20.0, 5.0));
    let before = s.clone();
    let cuts = s.trim_stroke(p(8.0, 9.0), p(8.0, -1.0), plain).unwrap();
    assert_eq!(cuts.len(), 2);
    near(cuts[0].at, p(8.0, 5.0), "first cut");
    near(cuts[1].at, p(8.0, 0.0), "second cut");
    same(kind(&s, low), &part(0.0, 4.0), "lower line");
    same(kind(&s, high), &seg(p(0.0, 5.0), p(4.0, 5.0)), "upper line");
    for cut in cuts.into_iter().rev() {
        cut.restore(&mut s);
    }
    assert_eq!(s, before, "both cuts taken back");

    // A corner keeps the picked sides, cut back or lengthened.
    let flat = seg(P2::ZERO, p(10.0, 0.0));
    let post = seg(p(6.0, -3.0), p(6.0, 5.0));
    let x = p(6.0, 0.0);
    let corners = [
        (&flat, &post, p(2.0, 0.0), p(6.0, 4.0), [seg(P2::ZERO, x), seg(x, p(6.0, 5.0))], 2),
        (&flat, &post, p(9.0, 0.0), p(6.0, -2.0), [seg(x, p(10.0, 0.0)), seg(p(6.0, -3.0), x)], 2),
    ];
    let (short, high) = (seg(P2::ZERO, p(4.0, 0.0)), seg(p(6.0, 2.0), p(6.0, 5.0)));
    let apart = [(&short, &high, p(2.0, 0.0), p(6.0, 4.0), [seg(P2::ZERO, x), seg(x, p(6.0, 5.0))], 0)];
    for (first, second, keep_a, keep_b, want, removed) in corners.into_iter().chain(apart) {
        for options in [plain, keep] {
            let mut s = Sketch::new();
            let (a, b) = (s.add(first.clone(), false), s.add(second.clone(), false));
            let ids = run(&mut s, Operation::TrimCorner { a, b, keep_a, keep_b, options });
            holds(&s, &ids[..2], &want, "corner");
            let extra = if options.keep_as_construction { removed } else { 0 };
            assert_eq!(ids.len(), 2 + extra, "corner with {options:?}");
            assert!(ids[2..].iter().all(|id| s.entity(*id).unwrap().construction));
            solved(&mut s, "corner");
            holds(&s, &ids[..2], &want, "solved corner");
        }
    }

    // Extending goes from the named end to the boundary, and to the nearest one when none is named.
    let mut s = Sketch::new();
    let target = line(&mut s, p(3.0, 1.0), p(8.0, 1.0));
    let [far, close_by, behind, low] =
        [(15.0, 4.0), (12.0, 4.0), (-2.0, 4.0), (10.0, 0.5)].map(|(u, top)| line(&mut s, p(u, -4.0), p(u, top)));
    assert_eq!(s.extend_boundary(target, End::End), Some(close_by));
    assert_eq!(s.extend_boundary(target, End::Start), Some(behind));
    refused(&mut s, Operation::Extend { entity: target, end: End::End, boundary: behind });
    refused(&mut s, Operation::Extend { entity: target, end: End::End, boundary: low });
    refused(&mut s, Operation::Extend { entity: target, end: End::End, boundary: target });
    run(&mut s, Operation::Extend { entity: target, end: End::Start, boundary: behind });
    same(kind(&s, target), &seg(p(-2.0, 1.0), p(8.0, 1.0)), "extended start");
    run(&mut s, Operation::Extend { entity: target, end: End::End, boundary: far });
    same(kind(&s, target), &seg(p(-2.0, 1.0), p(15.0, 1.0)), "extended end");
    for (pointer, want, moved) in [
        (p(5.0, 9.0), seg(p(-2.0, 1.0), p(15.0, 1.0)), false),
        (p(18.0, 4.0), seg(p(-2.0, 1.0), p(18.0, 1.0)), true),
        (p(-6.0, -3.0), seg(p(-6.0, 1.0), p(18.0, 1.0)), true),
    ] {
        assert_eq!(s.extend_drag(target, pointer, plain), Ok(moved), "{pointer:?}");
        same(kind(&s, target), &want, "dragged end");
    }
    let quarter = arc(P2::ZERO, p(5.0, 0.0), p(0.0, 5.0));
    let mut s = Sketch::new();
    let bend = s.add(quarter, false);
    let west = line(&mut s, p(-8.0, 0.0), p(-3.0, 0.0));
    let south = line(&mut s, p(0.0, -8.0), p(0.0, -3.0));
    run(&mut s, Operation::Extend { entity: bend, end: End::End, boundary: west });
    same(kind(&s, bend), &arc(P2::ZERO, p(5.0, 0.0), p(-5.0, 0.0)), "extended arc end");
    run(&mut s, Operation::Extend { entity: bend, end: End::Start, boundary: south });
    same(kind(&s, bend), &arc(P2::ZERO, p(0.0, -5.0), p(-5.0, 0.0)), "extended arc start");

    // Boundaries that are met in two places stop the end at the nearer one it can reach. Everything is
    // laid out along a level, a slanted and a falling direction: t along it and n to its left.
    for (origin, along) in [(p(0.0, 1.0), p(1.0, 0.0)), (p(3.0, -2.0), p(0.8, 0.6)), (p(-2.0, 5.0), p(0.0, -1.0))] {
        let on = |t: f64, n: f64| origin + along.scale(t) + along.perp().scale(n);
        // A circle of radius 5 whose centre is 3 to the left meets the line 4 before and 4 after it: at
        // 6 and 14. Its halves hold one meeting each, the half on the right of the line holds both.
        let middle = on(10.0, 3.0);
        let ring = round(middle, 5.0);
        let far_half = arc(middle, on(10.0, -2.0), on(10.0, 8.0));
        let near_half = arc(middle, on(10.0, 8.0), on(10.0, -2.0));
        let right_half = arc(middle, on(5.0, 3.0), on(15.0, 3.0));
        let touching = round(on(10.0, 5.0), 5.0);
        let missing = round(on(10.0, 7.0), 5.0);
        // Boundary, the line's start and end, the end that moves, where it stops.
        let cases = [
            (&ring, 0.0, 3.0, End::End, Some(6.0)),
            (&ring, 3.0, 0.0, End::Start, Some(6.0)),
            (&ring, 20.0, 17.0, End::End, Some(14.0)),
            (&ring, 17.0, 20.0, End::Start, Some(14.0)),
            (&ring, 9.0, 11.0, End::End, Some(14.0)),
            (&ring, 9.0, 11.0, End::Start, Some(6.0)),
            (&ring, 11.0, 9.0, End::End, Some(6.0)),
            (&ring, 11.0, 9.0, End::Start, Some(14.0)),
            (&ring, 3.0, 8.0, End::End, Some(14.0)),
            (&ring, 3.0, 8.0, End::Start, None),
            (&ring, 0.0, 3.0, End::Start, None),
            (&ring, 4.0, 16.0, End::End, None),
            (&ring, 4.0, 16.0, End::Start, None),
            (&right_half, 0.0, 3.0, End::End, Some(6.0)),
            (&right_half, 20.0, 17.0, End::End, Some(14.0)),
            (&far_half, 0.0, 3.0, End::End, Some(14.0)),
            (&far_half, 9.0, 11.0, End::Start, None),
            (&near_half, 20.0, 17.0, End::End, Some(6.0)),
            (&near_half, 9.0, 11.0, End::End, None),
            (&touching, 0.0, 3.0, End::End, Some(10.0)),
            (&touching, 0.0, 3.0, End::Start, None),
            (&missing, 0.0, 3.0, End::End, None),
        ];
        for (limit, from, to, which, stop) in cases {
            let what = format!("line {from} to {to} along {along:?}, {which:?} to {limit:?}");
            let mut s = Sketch::new();
            let target = line(&mut s, on(from, 0.0), on(to, 0.0));
            let boundary = s.add(limit.clone(), false);
            let extend = Operation::Extend { entity: target, end: which, boundary };
            let Some(stop) = stop else {
                assert_eq!(s.extend_boundary(target, which), None, "{what}");
                refused(&mut s, extend);
                continue;
            };
            // With no boundary named, a post half a millimetre past the meeting loses, one before it wins.
            let start = if which == End::End { to } else { from };
            let half = f64::signum(stop - start) / 2.0;
            line(&mut s, on(stop + half, -0.4), on(stop + half, 0.4));
            assert_eq!(s.extend_boundary(target, which), Some(boundary), "{what}");
            let post = line(&mut s, on(stop - half, -0.4), on(stop - half, 0.4));
            assert_eq!(s.extend_boundary(target, which), Some(post), "{what}");
            assert_eq!(run(&mut s, extend), [target], "{what}");
            let (a, b) = if which == End::End { (from, stop) } else { (stop, to) };
            same(kind(&s, target), &seg(on(a, 0.0), on(b, 0.0)), &what);
            same(kind(&s, boundary), limit, &what);
        }

        // An arc of radius 5 about the origin, and one of radius 5 about (6, 0): they meet at (3, 4) and
        // (3, -4), and so does the upright line at 3. Ends run on counter-clockwise, starts clockwise.
        let (up, down) = (on(3.0, 4.0), on(3.0, -4.0));
        let other = on(6.0, 0.0);
        let disc = round(other, 5.0);
        let upright = seg(on(3.0, -9.0), on(3.0, 9.0));
        let low_line = seg(on(3.0, -9.0), on(3.0, 0.0));
        let low_half = arc(other, on(1.0, 0.0), on(11.0, 0.0));
        let high_half = arc(other, on(11.0, 0.0), on(1.0, 0.0));
        let beside = round(on(10.0, 0.0), 5.0);
        let away = round(on(20.0, 0.0), 5.0);
        // From 90 to 180 degrees, from 0 to 37, and from 90 round to 323, which has passed (3, -4).
        let west = (on(0.0, 5.0), on(-5.0, 0.0));
        let east = (on(5.0, 0.0), on(4.0, 3.0));
        let long = (on(0.0, 5.0), on(4.0, -3.0));
        // Arc, boundary, where its start stops and where its end stops.
        let cases = [
            (west, &disc, Some(up), Some(down)),
            (west, &upright, Some(up), Some(down)),
            (west, &low_line, Some(down), Some(down)),
            (west, &low_half, Some(down), Some(down)),
            (west, &high_half, Some(up), Some(up)),
            (west, &beside, Some(on(5.0, 0.0)), Some(on(5.0, 0.0))),
            (west, &away, None, None),
            (east, &disc, Some(down), Some(up)),
            (east, &upright, Some(down), Some(up)),
            (east, &low_half, Some(down), Some(down)),
            (east, &high_half, Some(up), Some(up)),
            (long, &disc, Some(up), Some(up)),
            (long, &low_half, None, None),
        ];
        for ((start, stop), limit, first, last) in cases {
            for (which, want) in [(End::Start, first), (End::End, last)] {
                let what = format!("arc {start:?} to {stop:?}, {which:?} to {limit:?}");
                let mut s = Sketch::new();
                let entity = s.add(arc(origin, start, stop), false);
                let boundary = s.add(limit.clone(), false);
                assert_eq!(s.extend_boundary(entity, which), want.map(|_| boundary), "{what}");
                let extend = Operation::Extend { entity, end: which, boundary };
                let Some(want) = want else {
                    refused(&mut s, extend);
                    continue;
                };
                run(&mut s, extend);
                let (a, b) = if which == End::Start { (want, stop) } else { (start, want) };
                same(kind(&s, entity), &arc(origin, a, b), &what);
                same(kind(&s, boundary), limit, &what);
            }
        }

        // Pulled by the pointer, the end nearer to it moves and stays on the circle.
        let (right, top) = (on(5.0, 0.0), on(0.0, 5.0));
        for (pointer, a, b) in
            [(on(-7.0, 0.0), right, on(-5.0, 0.0)), (on(0.0, -2.0), on(0.0, -5.0), top), (on(2.0, 2.0), right, top)]
        {
            let mut s = Sketch::new();
            let entity = s.add(arc(origin, right, top), false);
            let moves = a.dist(right) > 1.0 || b.dist(top) > 1.0;
            assert_eq!(s.extend_drag(entity, pointer, plain), Ok(moves), "{pointer:?}");
            same(kind(&s, entity), &arc(origin, a, b), "dragged arc end");
        }
    }
    // Ellipses and splines cannot stop an end, and a closed curve has no end to extend.
    let mut s = Sketch::new();
    let straight = line(&mut s, p(0.0, 1.0), p(3.0, 1.0));
    let bend = s.add(arc(p(10.0, 9.0), p(10.0, 14.0), p(5.0, 9.0)), false);
    let egg = EntityKind::Ellipse { center: p(10.0, 1.0), major: p(17.0, 1.0), minor: p(10.0, 6.0) };
    let wave = EntityKind::Spline { mode: SplineMode::Fit, points: vec![p(9.0, -5.0), p(8.0, 1.0), p(9.0, 20.0)] };
    let limits = [s.add(egg, false), s.add(wave, false)];
    for which in [End::Start, End::End] {
        for entity in [straight, bend] {
            assert_eq!(s.extend_boundary(entity, which), None, "{which:?}");
            for boundary in limits {
                refused(&mut s, Operation::Extend { entity, end: which, boundary });
            }
        }
        for entity in limits {
            refused(&mut s, Operation::Extend { entity, end: which, boundary: straight });
        }
    }

    // A split loses nothing. The pick is put on the curve first.
    let c = p(1.0, 1.0);
    let (east, north) = (p(6.0, 1.0), p(1.0, 6.0));
    let whole = seg(p(2.0, 1.0), p(12.0, 1.0));
    let cut = p(5.0, 1.0);
    let cases = [
        (whole.clone(), p(5.0, 3.0), None, [seg(p(2.0, 1.0), cut), seg(cut, p(12.0, 1.0))]),
        (arc(c, east, p(-4.0, 1.0)), p(1.0, 9.0), None, [arc(c, east, north), arc(c, north, p(-4.0, 1.0))]),
        (round(c, 5.0), p(9.0, 1.0), Some(p(1.0, 9.0)), [arc(c, east, north), arc(c, north, east)]),
    ];
    for (target, pick, second, want) in cases {
        let mut s = Sketch::new();
        let entity = s.add(target, true);
        let ids = run(&mut s, Operation::Split { entity, at: pick, second });
        holds(&s, &ids, &want, "split");
        assert!(ids.iter().all(|id| s.entity(*id).unwrap().construction), "both pieces stay construction");
        solved(&mut s, "split");
        holds(&s, &ids, &want, "solved split");
    }
    let mut s = Sketch::new();
    let (entity, circle) = (s.add(whole, false), s.add(round(c, 5.0), false));
    refused(&mut s, Operation::Split { entity, at: p(2.0, 1.0), second: None });
    refused(&mut s, Operation::Split { entity, at: p(5.0, 1.0), second: Some(p(7.0, 1.0)) });
    refused(&mut s, Operation::Split { entity: circle, at: east, second: None });
    refused(&mut s, Operation::Split { entity: circle, at: east, second: Some(east) });
}

#[test]
fn fillets_and_chamfers_sit_in_the_picked_quarter_with_their_own_sizes() {
    let x = p(10.0, 1.0);
    // Two lines crossing at x: 10 to the left, 12 to the right, 8 down and 9 up.
    let cross = || {
        let mut s = Sketch::new();
        let a = line(&mut s, p(0.0, 1.0), p(22.0, 1.0));
        let b = line(&mut s, p(10.0, -7.0), p(10.0, 10.0));
        (s, a, b)
    };
    let thirty = 4.0 * (PI / 6.0).tan(); // 4 along the first line at 30 degrees to it
    let sizes = [
        (ChamferSize::Distances { first: 2.0, second: 5.0 }, 2.0, 5.0),
        (ChamferSize::DistanceAngle { distance: 4.0, angle_degrees: 30.0 }, 4.0, thirty),
    ];
    for (su, sv) in [(1.0, 1.0), (1.0, -1.0), (-1.0, 1.0), (-1.0, -1.0)] {
        let what = format!("quarter {su} {sv}");
        let (keep_a, keep_b) = (x + p(8.0 * su, 0.0), x + p(0.0, 7.0 * sv));
        // The kept parts when each line is cut back by these setbacks.
        let kept = |along: f64, up: f64| {
            let (pa, pb) = (x + p(along * su, 0.0), x + p(0.0, up * sv));
            let a = if su > 0.0 { seg(pa, p(22.0, 1.0)) } else { seg(p(0.0, 1.0), pa) };
            let b = if sv > 0.0 { seg(pb, p(10.0, 10.0)) } else { seg(p(10.0, -7.0), pb) };
            (pa, pb, a, b)
        };
        let (mut s, a, b) = cross();
        let ids = run(&mut s, Operation::Fillet { a, b, keep_a, keep_b, radius: 3.0 });
        let (pa, pb, ka, kb) = kept(3.0, 3.0);
        // The arc bulges towards the corner, so it runs from the first line in two quarters only.
        let (from, to) = if su * sv > 0.0 { (pb, pa) } else { (pa, pb) };
        let want = [ka, kb, arc(x + p(3.0 * su, 3.0 * sv), from, to)];
        holds(&s, &ids, &want, &what);
        solved(&mut s, &what);
        holds(&s, &ids, &want, &what);
        let shown: Vec<_> = s.constraints.iter().filter_map(|c| c.value().map(|v| (c.name(), v))).collect();
        assert_eq!(shown, [("Radius", 3.0)], "{what}");

        for (size, along, up) in sizes {
            let (mut s, a, b) = cross();
            let ids = run(&mut s, Operation::Chamfer { a, b, keep_a, keep_b, size });
            let (pa, pb, ka, kb) = kept(along, up);
            let want = [ka, kb, seg(pa, pb)];
            holds(&s, &ids, &want, &what);
            solved(&mut s, &what);
            holds(&s, &ids, &want, &what);
        }
    }

    // In a 60 degree corner a 40 degree chamfer leaves 80 for the third angle, so the sine rule gives
    // the second setback as 4 sin 40 / sin 80.
    let mut s = Sketch::new();
    let slope = P2::from_angle(PI / 3.0);
    let a = line(&mut s, P2::ZERO, p(20.0, 0.0));
    let b = line(&mut s, P2::ZERO, slope.scale(20.0));
    let size = ChamferSize::DistanceAngle { distance: 4.0, angle_degrees: 40.0 };
    let ids = run(&mut s, Operation::Chamfer { a, b, keep_a: p(15.0, 0.0), keep_b: slope.scale(15.0), size });
    let second = 4.0 * 40f64.to_radians().sin() / 80f64.to_radians().sin();
    same(kind(&s, ids[2]), &seg(p(4.0, 0.0), slope.scale(second)), "slanted chamfer");

    let (mut s, a, b) = cross();
    let (keep_a, keep_b) = (p(20.0, 1.0), p(10.0, 9.0));
    for radius in [0.0, -1.0, 9.5, f64::NAN] {
        let before = s.clone();
        assert!(s.apply_operation(&Operation::Fillet { a, b, keep_a, keep_b, radius }).is_err(), "radius {radius}");
        assert_eq!(s, before);
    }
    for size in [
        ChamferSize::Distances { first: 0.0, second: 2.0 },
        ChamferSize::Distances { first: 2.0, second: 0.0 },
        ChamferSize::Distances { first: 12.5, second: 2.0 },
        ChamferSize::Distances { first: 2.0, second: 9.5 },
        ChamferSize::DistanceAngle { distance: 2.0, angle_degrees: 0.0 },
        ChamferSize::DistanceAngle { distance: 2.0, angle_degrees: 90.0 },
    ] {
        refused(&mut s, Operation::Chamfer { a, b, keep_a, keep_b, size });
    }
    let c = line(&mut s, p(0.0, 5.0), p(22.0, 5.0));
    let size = ChamferSize::Distances { first: 2.0, second: 2.0 };
    refused(&mut s, Operation::Chamfer { a, b: c, keep_a, keep_b: p(20.0, 5.0), size });
}

#[test]
fn offsets_go_to_the_asked_side_with_their_caps_and_can_be_resized() {
    // 10 to the right, then 6 up. Left of the walk is inside the corner.
    let (o, corner, top) = (P2::ZERO, p(10.0, 0.0), p(10.0, 6.0));
    // The copy at a signed distance d to the left, mitred at the corner.
    let copy = |d: f64| {
        let turn = p(10.0 - d, d);
        [seg(p(0.0, d), turn), seg(turn, p(10.0 - d, 6.0))]
    };
    let plain = OffsetOptions::default();
    for reversed in [false, true] {
        for d in [2.0, -2.0] {
            for chain in [false, true] {
                let what = format!("offset {d}, second stored backwards {reversed}, chain {chain}");
                let mut s = Sketch::new();
                let a = line(&mut s, o, corner);
                let b = if reversed { line(&mut s, top, corner) } else { line(&mut s, corner, top) };
                let entities = if chain { vec![a] } else { vec![a, b] };
                let ids =
                    run(&mut s, Operation::Offset { entities, distance: d, options: OffsetOptions { chain, ..plain } });
                holds(&s, &ids, &copy(d), &what);
                solved(&mut s, &what);
                holds(&s, &ids, &copy(d), &what);
                let group = s
                    .constraints
                    .iter()
                    .find_map(|c| if let ConstraintKind::Offset { group, .. } = c.kind { Some(group) } else { None })
                    .unwrap();
                for next in [3.0, -1.0] {
                    assert_eq!(run(&mut s, Operation::EditOffset { group, distance: next }), ids, "{what}");
                    holds(&s, &ids, &copy(next), &what);
                    assert_eq!(s.offset_group_distance(group), Some(next), "{what}");
                }
                refused(&mut s, Operation::EditOffset { group, distance: 0.0 });
            }
        }
    }

    // A band of width 4 about 16 mm of centre line, with each way to end it.
    let sides = |cap| OffsetOptions { both_sides: true, cap, make_base_construction: true, ..plain };
    let two = [copy(2.0), copy(-2.0)].concat();
    let lines = [seg(p(0.0, 2.0), p(0.0, -2.0)), seg(p(8.0, 6.0), p(12.0, 6.0))];
    // The round caps bulge away from the band: to the left at its start and upwards at its end.
    let rounds = [arc(o, p(0.0, 2.0), p(0.0, -2.0)), arc(top, p(12.0, 6.0), p(8.0, 6.0))];
    let cases = [
        (sides(OffsetCap::None), two.clone(), None),
        (sides(OffsetCap::Lines), [two.clone(), lines.to_vec()].concat(), Some(64.0)),
        (sides(OffsetCap::Round), [two, rounds.to_vec()].concat(), Some(64.0 + 4.0 * PI)),
        // One side with straight ends closes against the originals: 10 by 2 and 2 by 4.
        (
            OffsetOptions { cap: OffsetCap::Lines, ..plain },
            [copy(2.0).to_vec(), vec![seg(p(0.0, 2.0), o), seg(p(8.0, 6.0), top)]].concat(),
            Some(28.0),
        ),
    ];
    for (options, want, area) in cases {
        let what = format!("{options:?}");
        let mut s = Sketch::new();
        let entities = vec![line(&mut s, o, corner), line(&mut s, corner, top)];
        let ids = run(&mut s, Operation::Offset { entities: entities.clone(), distance: 2.0, options });
        holds(&s, &ids, &want, &what);
        for id in entities {
            assert_eq!(s.entity(id).unwrap().construction, options.make_base_construction, "{what}");
        }
        match area {
            Some(area) => areas(&s, &[area], &what),
            None => assert!(s.regions().is_err(), "{what}: nothing closes"),
        }
    }

    // A circle and a counter-clockwise rectangle go inwards for a positive distance.
    for (d, rest, r) in [(1.0, 60.0 - 32.0, 4.0), (-1.0, 96.0 - 60.0, 6.0)] {
        let mut s = Sketch::new();
        let circle = s.add(round(p(40.0, 3.0), 5.0), false);
        let ids = run(&mut s, Operation::Offset { entities: vec![circle], distance: d, options: plain });
        holds(&s, &ids, &[round(p(40.0, 3.0), r)], "offset circle");
        let mut s = Sketch::new();
        let shape = s.polyline_loop(&[p(3.0, 2.0), p(13.0, 2.0), p(13.0, 8.0), p(3.0, 8.0)]).unwrap();
        let entities = shape.entities;
        run(&mut s, Operation::Offset { entities, distance: d, options: plain });
        areas(&s, &[rest], "between a rectangle and its offset");
    }

    let mut s = Sketch::new();
    let (a, b) = (line(&mut s, o, corner), line(&mut s, corner, top));
    let circle = s.add(round(p(40.0, 3.0), 5.0), false);
    let offset = |entities: Vec<EntityId>, distance: f64, options| Operation::Offset { entities, distance, options };
    refused(&mut s, offset(vec![a, b], 0.0, plain));
    refused(&mut s, offset(vec![b, a], 2.0, plain)); // not in walking order
    refused(&mut s, offset(vec![a, b], 7.0, plain)); // longer than the second line
    refused(&mut s, offset(vec![circle], 5.0, plain));
    let open = OffsetOptions { cap: OffsetCap::Lines, make_base_construction: true, ..plain };
    refused(&mut s, offset(vec![a, b], 2.0, open)); // the caps would lose their other side
}

#[test]
fn mirrored_moved_turned_and_scaled_copies_land_where_the_rule_says() {
    // Across v = u + 1 a point (u, v) goes to (v - 1, u + 1). A mirrored arc swaps its ends.
    let (start, to) = (p(0.0, 1.0), p(4.0, 5.0));
    let pairs = [
        (EntityKind::Point { p: p(3.0, 1.0) }, EntityKind::Point { p: p(0.0, 4.0) }),
        (seg(p(3.0, 1.0), p(6.0, 2.0)), seg(p(0.0, 4.0), p(1.0, 7.0))),
        (round(p(8.0, 1.0), 2.0), round(p(0.0, 9.0), 2.0)),
        (arc(p(5.0, 0.0), p(7.0, 0.0), p(5.0, 2.0)), arc(p(-1.0, 6.0), p(1.0, 6.0), p(-1.0, 8.0))),
    ];
    let sources: Vec<_> = pairs.iter().map(|(from, _)| from.clone()).collect();
    let images: Vec<_> = pairs.iter().map(|(_, image)| image.clone()).collect();
    for way in ["free copy", "axis line", "axis points"] {
        let mut s = Sketch::new();
        let axis = line(&mut s, start, to);
        hold(&mut s, axis);
        let entities: Vec<_> = sources.iter().enumerate().map(|(i, k)| s.add(k.clone(), i == 1)).collect();
        let operation = match way {
            "free copy" => Operation::Mirror { entities: entities.clone(), axis_start: start, axis_end: to },
            "axis line" => {
                Operation::MirrorLinked { entities: entities.clone(), axis: MirrorAxis::Entity { entity: axis } }
            }
            _ => Operation::MirrorLinked { entities: entities.clone(), axis: MirrorAxis::Points { start, end: to } },
        };
        let ids = run(&mut s, operation);
        holds(&s, &ids, &images, way);
        holds(&s, &entities, &sources, way);
        for (i, id) in ids.iter().enumerate() {
            assert_eq!(s.entity(*id).unwrap().construction, i == 1, "{way}: copy {i}");
        }
        // Move the circle to (10, 2) with radius 3: only a linked copy follows, to (1, 11).
        s.constrain(ConstraintKind::Fix { point: end(entities[2], 0), at: p(10.0, 2.0) });
        radius(&mut s, entities[2], 3.0, false);
        solved(&mut s, way);
        same(kind(&s, entities[2]), &round(p(10.0, 2.0), 3.0), way);
        let follows = if way == "free copy" { images[2].clone() } else { round(p(1.0, 11.0), 3.0) };
        same(kind(&s, ids[2]), &follows, way);
        refused(&mut s, Operation::MirrorLinked { entities: vec![axis], axis: MirrorAxis::Entity { entity: axis } });
        refused(&mut s, Operation::Mirror { entities, axis_start: start, axis_end: start });
    }

    // A line and a circle about the base (1, 1).
    let base = p(1.0, 1.0);
    let sources = [seg(p(3.0, 1.0), p(6.0, 2.0)), round(p(1.0, 5.0), 2.0)];
    let turn = move |angle_degrees: f64, copy: bool| {
        move |entities| Operation::Rotate { entities, center: base, angle_degrees, copy }
    };
    let away = p(4.0, -3.0);
    #[allow(clippy::type_complexity)]
    let cases: [(&str, bool, Box<dyn Fn(Vec<EntityId>) -> Operation>, [EntityKind; 2]); 5] = [
        (
            "move",
            false,
            Box::new(move |entities| Operation::Move { entities, displacement: away }),
            [seg(p(7.0, -2.0), p(10.0, -1.0)), round(p(5.0, 2.0), 2.0)],
        ),
        (
            "copy",
            true,
            Box::new(move |entities| Operation::Copy { entities, base, displacement: away }),
            [seg(p(7.0, -2.0), p(10.0, -1.0)), round(p(5.0, 2.0), 2.0)],
        ),
        ("turn left", false, Box::new(turn(90.0, false)), [seg(p(1.0, 3.0), p(0.0, 6.0)), round(p(-3.0, 1.0), 2.0)]),
        ("turn right", true, Box::new(turn(-90.0, true)), [seg(p(1.0, -1.0), p(2.0, -4.0)), round(p(5.0, 1.0), 2.0)]),
        (
            "scale",
            false,
            Box::new(move |entities| Operation::Scale { entities, base, factor: 2.0 }),
            [seg(p(5.0, 1.0), p(11.0, 3.0)), round(p(1.0, 9.0), 4.0)],
        ),
    ];
    for (name, copies, operation, want) in cases {
        let mut s = Sketch::new();
        let entities: Vec<_> = sources.iter().map(|k| s.add(k.clone(), false)).collect();
        let ids = run(&mut s, operation(entities.clone()));
        holds(&s, &ids, &want, name);
        assert_eq!(s.drawn().count(), if copies { 4 } else { 2 }, "{name}");
        if copies {
            holds(&s, &entities, &sources, name);
        } else {
            assert_eq!(ids, entities, "{name}");
        }
    }
    let mut s = Sketch::new();
    let id = s.add(sources[0].clone(), false);
    refused(&mut s, Operation::Move { entities: vec![id], displacement: P2::ZERO });
    refused(&mut s, Operation::Move { entities: vec![], displacement: away });
    refused(&mut s, Operation::Copy { entities: vec![id, id], base, displacement: away });
    refused(&mut s, Operation::Rotate { entities: vec![id], center: base, angle_degrees: 360.0, copy: false });
    refused(&mut s, Operation::Scale { entities: vec![id], base, factor: 0.0 });
}

#[test]
fn patterns_fill_every_place_but_the_skipped_ones() {
    let (step, across) = (p(5.0, 1.0), p(-1.0, 4.0));
    let grid = |count, rows| PatternSpec::Linear {
        step,
        count,
        second: (rows > 1).then_some(PatternDirection { step: across, count: rows }),
    };
    let sources = [round(p(2.0, 3.0), 0.5), seg(p(2.0, 3.0), p(3.0, 3.5))];
    let moved = |by: P2| [round(p(2.0, 3.0) + by, 0.5), seg(p(2.0, 3.0) + by, p(3.0, 3.5) + by)];
    let mut s = Sketch::new();
    let entities: Vec<_> = sources.iter().map(|k| s.add(k.clone(), false)).collect();
    // Three columns by two rows, listed row by row, without the middle of the upper row.
    let ids = run(&mut s, Operation::Pattern { entities: entities.clone(), spec: grid(3, 2), skipped: vec![[1, 1]] });
    let places = [p(5.0, 1.0), p(10.0, 2.0), p(-1.0, 4.0), p(9.0, 6.0)];
    holds(&s, &ids, &places.map(moved).concat(), "grid");
    solved(&mut s, "grid");
    holds(&s, &ids, &places.map(moved).concat(), "solved grid");
    let group = s.patterns[0].id;
    // The skipped place comes back, then the pattern shrinks to one row of two.
    let ids = run(&mut s, Operation::EditPattern { group, spec: grid(3, 2), skipped: vec![[2, 0]] });
    let places = [p(5.0, 1.0), p(-1.0, 4.0), p(4.0, 5.0), p(9.0, 6.0)];
    holds(&s, &ids, &places.map(moved).concat(), "edited grid");
    assert_eq!(s.drawn().count(), 2 * 5, "the seed and four copies");
    let ids = run(&mut s, Operation::EditPattern { group, spec: grid(2, 1), skipped: vec![] });
    holds(&s, &ids, &moved(step), "one row");
    assert_eq!(s.drawn().count(), 2 * 2, "the seed and one copy");

    let mut s = Sketch::new();
    let entities: Vec<_> = sources.iter().map(|k| s.add(k.clone(), false)).collect();
    let ids = run(&mut s, Operation::LinearPattern { entities: entities.clone(), step, count: 3 });
    holds(&s, &ids, &[p(5.0, 1.0), p(10.0, 2.0)].map(moved).concat(), "plain row");
    refused(&mut s, Operation::LinearPattern { entities: entities.clone(), step, count: 1 });
    refused(&mut s, Operation::Pattern { entities: entities.clone(), spec: grid(1, 1), skipped: vec![] });
    for skipped in [vec![[0, 0]], vec![[3, 0]], vec![[0, 1]], vec![[1, 0], [1, 0]]] {
        refused(&mut s, Operation::Pattern { entities: entities.clone(), spec: grid(3, 1), skipped });
    }

    // A spoke from 6 to 9 about (2, 1), pointing right. Each copy points along its own angle.
    let center = p(2.0, 1.0);
    let spoke = |degrees: f64| {
        let along = P2::from_angle(degrees.to_radians());
        seg(center + along.scale(6.0), center + along.scale(9.0))
    };
    // Angle, count, whether the angle is the whole span, skipped places, the angles of the copies.
    let cases = [
        (40.0, 3, false, vec![], vec![40.0, 80.0]),
        (-40.0, 3, false, vec![], vec![-40.0, -80.0]),
        (90.0, 4, true, vec![], vec![30.0, 60.0, 90.0]),
        (-90.0, 4, true, vec![], vec![-30.0, -60.0, -90.0]),
        (360.0, 4, true, vec![], vec![90.0, 180.0, 270.0]), // the last place is not the seed again
        (360.0, 5, true, vec![[4, 0], [1, 0]], vec![144.0, 216.0]),
        (90.0, 4, true, vec![[2, 0]], vec![30.0, 90.0]),
    ];
    for (angle_degrees, count, total_angle, skipped, angles) in cases {
        let what = format!("{count} at {angle_degrees}, whole span {total_angle}, without {skipped:?}");
        let mut s = Sketch::new();
        let seed = s.add(spoke(0.0), false);
        let spec = PatternSpec::Circular { center, angle_degrees, count, total_angle };
        let want: Vec<_> = angles.into_iter().map(spoke).collect();
        let ids = run(&mut s, Operation::Pattern { entities: vec![seed], spec, skipped: skipped.clone() });
        holds(&s, &ids, &want, &what);
        solved(&mut s, &what);
        holds(&s, &ids, &want, &what);
        if !total_angle {
            let ids = run(&mut s, Operation::CircularPattern { entities: vec![seed], center, angle_degrees, count });
            holds(&s, &ids, &want, "plain circular copies");
        }
    }
    let mut s = Sketch::new();
    let seed = s.add(spoke(0.0), false);
    for (angle_degrees, count, total_angle) in
        [(400.0, 4, true), (0.0, 4, true), (120.0, 4, false), (360.0, 2, false), (90.0, 1, false)]
    {
        let spec = PatternSpec::Circular { center, angle_degrees, count, total_angle };
        refused(&mut s, Operation::Pattern { entities: vec![seed], spec, skipped: vec![] });
        if !total_angle {
            refused(&mut s, Operation::CircularPattern { entities: vec![seed], center, angle_degrees, count });
        }
    }
}

#[test]
fn every_dimension_pulls_a_wrong_start_to_its_value_on_the_same_side() {
    let from = p(2.0, 3.0);
    for (su, sv) in [(1.0, 1.0), (1.0, -1.0), (-1.0, 1.0), (-1.0, -1.0)] {
        for swapped in [false, true] {
            let what = format!("towards {su} {sv}, swapped {swapped}");
            let place = || {
                let mut s = Sketch::new();
                let a = s.add(EntityKind::Point { p: from }, false);
                let b = s.add(EntityKind::Point { p: from + p(7.0 * su, 5.0 * sv) }, false);
                pin(&mut s, end(a, 0));
                let pair = if swapped { (end(b, 0), end(a, 0)) } else { (end(a, 0), end(b, 0)) };
                (s, b, pair)
            };
            let (mut s, b, (first, second)) = place();
            distance(&mut s, first, second, DistanceKind::Horizontal, 4.0);
            solved(&mut s, &what);
            assert_eq!(s.status, SolveStatus::UnderDefined, "{what}: the height is still free");
            close(at(&s, b, 0).u, 2.0 + 4.0 * su, &what);
            distance(&mut s, first, second, DistanceKind::Vertical, 6.0);
            defined(&mut s, &what);
            near(at(&s, b, 0), from + p(4.0 * su, 6.0 * sv), &what);
            // Straight 5 with 3 across leaves 4 up or down.
            let (mut s, b, (first, second)) = place();
            distance(&mut s, first, second, DistanceKind::Aligned, 5.0);
            distance(&mut s, first, second, DistanceKind::Horizontal, 3.0);
            defined(&mut s, &what);
            near(at(&s, b, 0), from + p(3.0 * su, 4.0 * sv), &what);
        }
    }

    // 5 from a slanted line, on the side the point is on: 0.8 along and 0.6 up it.
    let along = p(0.8, 0.6);
    for (start, side) in [(p(1.0, 6.0), 1.0), (p(6.0, 0.0), -1.0)] {
        let mut s = Sketch::new();
        let rail = line(&mut s, p(1.0, 1.0), p(9.0, 7.0));
        hold(&mut s, rail);
        let point = s.add(EntityKind::Point { p: start }, false);
        s.constrain(ConstraintKind::PointLineDistance {
            point: end(point, 0),
            line: rail,
            value: 5.0,
            label: P2::ZERO,
        });
        solved(&mut s, "distance to a line");
        close(along.cross(at(&s, point, 0) - p(1.0, 1.0)), 5.0 * side, "distance to a line");
    }

    // The angle runs counter-clockwise from the first line to the second.
    for base in [0.0, 20.0] {
        for (value, start) in [(30.0, 50.0), (90.0, 70.0), (120.0, 100.0), (45.0, 44.0)] {
            let what = format!("{value} degrees from {base}, starting at {start}");
            let ray = |degrees: f64| P2::from_angle((base + degrees).to_radians()).scale(8.0);
            let mut s = Sketch::new();
            let a = line(&mut s, p(1.0, 1.0), p(1.0, 1.0) + ray(0.0));
            let b = line(&mut s, p(1.0, 1.0), p(1.0, 1.0) + ray(start));
            hold(&mut s, a);
            pin(&mut s, end(b, 0));
            let id = s.constrain(ConstraintKind::Angle { a, b, value, label: P2::ZERO });
            solved(&mut s, &what);
            let direction = at(&s, b, 1) - at(&s, b, 0);
            assert!(direction.len() > 1.0, "{what}: the line shrank to {}", direction.len());
            close(direction.normalized().cross(ray(value).normalized()), 0.0, &what);
            close(s.constraint(id).unwrap().measured_value(&s).unwrap(), value, &what);
        }
    }

    for diameter in [false, true] {
        for shape in [round(p(4.0, -2.0), 5.0), arc(p(4.0, -2.0), p(9.0, -2.0), p(4.0, 3.0))] {
            let mut s = Sketch::new();
            let id = s.add(shape, false);
            pin(&mut s, end(id, 0));
            let size = radius(&mut s, id, 6.0, diameter);
            solved(&mut s, "radius");
            let want = if diameter { 3.0 } else { 6.0 };
            close(s.entity(id).unwrap().radius().unwrap(), want, "radius");
            near(at(&s, id, 0), p(4.0, -2.0), "the centre stays");
            for index in 1..s.entity(id).unwrap().point_count() {
                close(at(&s, id, index).dist(p(4.0, -2.0)), want, "both ends of the arc");
            }
            assert_eq!(s.constraint(size).unwrap().name(), if diameter { "Diameter" } else { "Radius" });
        }
    }
}

#[test]
fn every_relation_pulls_a_wrong_start_into_place() {
    let along = p(0.8, 0.6);
    // A held line from (0, 0) to (8, 6), a loose line, a held circle and a loose circle.
    struct Parts {
        s: Sketch,
        rail: EntityId,
        loose: EntityId,
        ring: EntityId,
        wheel: EntityId,
    }
    let parts = || {
        let mut s = Sketch::new();
        let rail = line(&mut s, P2::ZERO, p(8.0, 6.0));
        let loose = line(&mut s, p(1.0, 9.0), p(7.0, 12.0));
        let ring = s.add(round(p(20.0, 3.0), 4.0), false);
        let wheel = s.add(round(p(27.0, 4.0), 2.0), false);
        hold(&mut s, rail);
        hold(&mut s, ring);
        Parts { s, rail, loose, ring, wheel }
    };
    type Say = fn(&Parts) -> Vec<ConstraintKind>;
    type Check = fn(&Parts) -> f64;
    let way = |t: &Parts| at(&t.s, t.loose, 1) - at(&t.s, t.loose, 0);
    // Each check gives what is left to nothing when the relation holds.
    let cases: [(&str, Say, Check); 11] = [
        (
            "Horizontal",
            |t| vec![ConstraintKind::Horizontal { target: Align::Line(t.loose) }],
            |t| at(&t.s, t.loose, 1).v - at(&t.s, t.loose, 0).v,
        ),
        (
            "Vertical",
            |t| vec![ConstraintKind::Vertical { target: Align::Line(t.loose) }],
            |t| at(&t.s, t.loose, 1).u - at(&t.s, t.loose, 0).u,
        ),
        (
            "Horizontal",
            |t| vec![ConstraintKind::Horizontal { target: Align::Points(end(t.loose, 1), end(t.ring, 0)) }],
            |t| at(&t.s, t.loose, 1).v - 3.0,
        ),
        (
            "Vertical",
            |t| vec![ConstraintKind::Vertical { target: Align::Points(end(t.rail, 1), end(t.loose, 0)) }],
            |t| at(&t.s, t.loose, 0).u - 8.0,
        ),
        (
            "Parallel",
            |t| vec![ConstraintKind::Parallel { a: t.rail, b: t.loose }],
            |t| p(0.8, 0.6).cross(at(&t.s, t.loose, 1) - at(&t.s, t.loose, 0)),
        ),
        (
            "Perpendicular",
            |t| vec![ConstraintKind::Perpendicular { a: t.rail, b: t.loose }],
            |t| p(0.8, 0.6).dot(at(&t.s, t.loose, 1) - at(&t.s, t.loose, 0)),
        ),
        (
            "Equal",
            |t| vec![ConstraintKind::Equal { a: t.rail, b: t.loose }],
            |t| t.s.entity(t.loose).unwrap().length().unwrap() - 10.0,
        ),
        (
            "Equal",
            |t| vec![ConstraintKind::Equal { a: t.wheel, b: t.ring }],
            |t| t.s.entity(t.wheel).unwrap().radius().unwrap() - 4.0,
        ),
        (
            "On entity",
            |t| vec![ConstraintKind::PointOn { point: end(t.loose, 0), entity: t.ring }],
            |t| at(&t.s, t.loose, 0).dist(p(20.0, 3.0)) - 4.0,
        ),
        (
            "On entity",
            |t| vec![ConstraintKind::PointOn { point: end(t.wheel, 0), entity: t.rail }],
            |t| p(0.8, 0.6).cross(at(&t.s, t.wheel, 0)),
        ),
        (
            "Tangent",
            |t| vec![ConstraintKind::Tangent { a: t.loose, b: t.ring }],
            |t| {
                let (a, b) = (at(&t.s, t.loose, 0), at(&t.s, t.loose, 1));
                (b - a).normalized().cross(p(20.0, 3.0) - a).abs() - 4.0
            },
        ),
    ];
    for (name, say, check) in cases {
        let mut t = parts();
        assert!(check(&t).abs() > 0.1, "{name} must start wrong");
        for kind in say(&t) {
            let id = t.s.constrain(kind);
            assert_eq!(t.s.constraint(id).unwrap().name(), name);
        }
        solved(&mut t.s, name);
        close(check(&t), 0.0, name);
        assert!(way(&t).len() > 1.0, "{name}: the line shrank");
        same(kind(&t.s, t.rail), &seg(P2::ZERO, p(8.0, 6.0)), "the held line stays");
        same(kind(&t.s, t.ring), &round(p(20.0, 3.0), 4.0), "the held circle stays");
    }

    // Relations that put a point in one place. The rail's middle is (4, 3); across it (1, 9) goes to
    // 2 (1 0.8 + 9 0.6) along - (1, 9) = (8.92, -1.56).
    let mirrored = along.scale(12.4) - p(1.0, 9.0);
    let mut t = parts();
    let (loose, rail, wheel) = (t.loose, t.rail, t.wheel);
    pin(&mut t.s, end(loose, 0));
    t.s.constrain(ConstraintKind::Symmetric { a: end(loose, 0), b: end(loose, 1), axis: rail });
    t.s.constrain(ConstraintKind::Midpoint { point: end(wheel, 0), line: rail });
    radius(&mut t.s, wheel, 2.0, false);
    defined(&mut t.s, "symmetric and midpoint");
    near(at(&t.s, loose, 1), mirrored, "symmetric");
    near(at(&t.s, wheel, 0), p(4.0, 3.0), "midpoint");

    let mut t = parts();
    t.s.constrain(ConstraintKind::Concentric { a: t.wheel, b: t.ring });
    t.s.constrain(ConstraintKind::Coincident { a: end(t.loose, 0), b: end(t.rail, 1) });
    solved(&mut t.s, "concentric and coincident");
    near(at(&t.s, t.wheel, 0), p(20.0, 3.0), "concentric");
    near(at(&t.s, t.loose, 0), p(8.0, 6.0), "coincident");

    // A level line touches the circle of radius 4 about (20, 3) from the side it starts on, and a wheel
    // of radius 2 touches it from outside or inside, whichever is nearer.
    for (start, want) in [(-2.0, -1.0), (8.0, 7.0)] {
        let mut t = parts();
        let level = line(&mut t.s, p(15.0, start), p(24.0, start));
        t.s.constrain(ConstraintKind::Horizontal { target: Align::Line(level) });
        t.s.constrain(ConstraintKind::Tangent { a: t.ring, b: level });
        solved(&mut t.s, "level tangent");
        close(at(&t.s, level, 0).v, want, "level tangent");
    }
    for (start, want) in [(27.0, 26.0), (21.5, 22.0), (12.5, 14.0)] {
        let mut t = parts();
        t.s.entity_mut(t.wheel).unwrap().set_point(0, p(start, 3.0));
        radius(&mut t.s, t.wheel, 2.0, false);
        t.s.constrain(ConstraintKind::Horizontal { target: Align::Points(end(t.wheel, 0), end(t.ring, 0)) });
        t.s.constrain(ConstraintKind::Tangent { a: t.wheel, b: t.ring });
        solved(&mut t.s, "touching circles");
        near(at(&t.s, t.wheel, 0), p(want, 3.0), "touching circles");
    }

    // The relations that stand for several at once.
    let mut t = parts();
    run(&mut t.s, Operation::Relate { relation: Relation::Collinear { a: t.rail, b: t.loose } });
    run(&mut t.s, Operation::Relate { relation: Relation::Coradial { a: t.ring, b: t.wheel } });
    solved(&mut t.s, "collinear and coradial");
    for index in 0..2 {
        close(along.cross(at(&t.s, t.loose, index)), 0.0, "collinear");
    }
    same(kind(&t.s, t.wheel), &round(p(20.0, 3.0), 4.0), "coradial");

    let mut t = parts();
    let post = line(&mut t.s, p(4.0, -5.0), p(4.0, 20.0));
    hold(&mut t.s, post);
    let point = end(t.wheel, 0);
    run(&mut t.s, Operation::Relate { relation: Relation::Intersection { point, a: t.rail, b: post } });
    let twin = line(&mut t.s, p(9.0, -1.0), p(14.0, 2.0));
    run(&mut t.s, Operation::Relate { relation: Relation::FixEntity { entity: t.loose } });
    run(&mut t.s, Operation::Relate { relation: Relation::SymmetricEntities { a: t.loose, b: twin, axis: t.rail } });
    solved(&mut t.s, "intersection and symmetric lines");
    near(at(&t.s, t.wheel, 0), p(4.0, 3.0), "intersection");
    // (7, 12) is 5.6 + 7.2 = 12.8 along the rail.
    let want = seg(mirrored, along.scale(25.6) - p(7.0, 12.0));
    same(kind(&t.s, twin), &want, "symmetric lines");
    same(kind(&t.s, t.loose), &seg(p(1.0, 9.0), p(7.0, 12.0)), "a fixed line stays");
    let relation = Relation::Collinear { a: t.rail, b: t.ring };
    refused(&mut t.s, Operation::Relate { relation });
    let relation = Relation::SymmetricPoints { a: point, b: point, axis: t.rail };
    refused(&mut t.s, Operation::Relate { relation });
}

#[test]
fn reference_dimensions_read_the_shape_and_driving_ones_set_it() {
    let mut s = Sketch::new();
    let plate = s.rectangle(p(12.0, -7.0), 10.0, 6.0).unwrap();
    let hole = s.circle_at(p(12.0, -7.0), 3.0).unwrap();
    let [width, height] = [plate.dimensions[0], plate.dimensions[1]];
    // The construction diagonal runs from the lower left corner to the upper right one.
    let (bottom, top, left, diagonal) =
        (plate.entities[0], plate.entities[2], plate.entities[3], *plate.entities.last().unwrap());
    let (low, high, upper_left) = (end(bottom, 0), end(top, 0), end(left, 0));
    let label = p(1.0, 2.0);
    let across = |kind| ConstraintKind::Distance { a: low, b: high, kind, value: 1.0, label };
    let round = |diameter| ConstraintKind::Radius { entity: hole.entities[0], value: 1.0, diameter, label };
    // What each reads on a plate of w by h with a hole of diameter d.
    type Reading = fn(f64, f64, f64) -> f64;
    let readings: [(ConstraintKind, Reading); 7] = [
        (across(DistanceKind::Horizontal), |w, _, _| w),
        (across(DistanceKind::Vertical), |_, h, _| h),
        (across(DistanceKind::Aligned), |w, h, _| w.hypot(h)),
        (ConstraintKind::PointLineDistance { point: upper_left, line: diagonal, value: 1.0, label }, |w, h, _| {
            w * h / w.hypot(h)
        }),
        (ConstraintKind::Angle { a: bottom, b: diagonal, value: 1.0, label }, |w, h, _| (h / w).atan().to_degrees()),
        (round(false), |_, _, d| d / 2.0),
        (round(true), |_, _, d| d),
    ];
    let ids = readings.clone().map(|(kind, _)| s.constrain(kind.as_reference().unwrap()));
    for (w, h, d) in [(10.0, 6.0, 3.0), (8.0, 6.0, 5.0), (8.0, 4.0, 5.0)] {
        for (id, value) in [(width, w), (height, h), (hole.dimensions[0], d)] {
            s.constraint_mut(id).unwrap().set_value(value);
        }
        // A reference has no value to set, so trying it changes nothing.
        s.constraint_mut(ids[0]).unwrap().set_value(99.0);
        defined(&mut s, "plate with references");
        for (id, (_, reading)) in ids.iter().zip(&readings) {
            let c = s.constraint(*id).unwrap();
            assert!(c.is_reference() && c.is_dimension() && c.value().is_none(), "{}", c.name());
            close(c.display_value(&s).unwrap(), reading(w, h, d), c.name());
        }
    }
    assert!(ConstraintKind::Parallel { a: bottom, b: top }.as_reference().is_none(), "a relation has no number");

    // Give the width up: it follows the diagonal, 10 with 6 up leaves 8 across.
    let mut s = Sketch::new();
    let plate = s.rectangle(p(12.0, -7.0), 11.0, 6.0).unwrap();
    let [width, height] = [plate.dimensions[0], plate.dimensions[1]];
    let (low, high) = (end(plate.entities[0], 0), end(plate.entities[2], 0));
    let slanted = ConstraintKind::Distance { a: low, b: high, kind: DistanceKind::Aligned, value: 10.0, label };
    defined(&mut s, "plate");
    assert!(s.already_sets(&slanted), "width and height set the diagonal");
    let shown_at = s.constraint(width).unwrap().label();
    s.set_dimension_reference(width, true).unwrap();
    solved(&mut s, "free width");
    assert!(!s.already_sets(&slanted), "the diagonal is free now");
    assert_eq!(s.status, SolveStatus::UnderDefined);
    let slanted = s.constrain(slanted);
    defined(&mut s, "driving diagonal");
    let read = |s: &Sketch, id| s.constraint(id).unwrap().display_value(s).unwrap();
    close(read(&s, width), 8.0, "width that follows");
    near(s.point(high).unwrap(), p(16.0, -4.0), "upper right corner");
    // Swap which one drives: the width takes the size it has now.
    s.set_dimension_reference(slanted, true).unwrap();
    s.set_dimension_reference(width, false).unwrap();
    close(s.constraint(width).unwrap().value().unwrap(), 8.0, "width that drives again");
    assert_eq!(s.constraint(width).unwrap().label(), shown_at, "the label stays where it was");
    s.constraint_mut(height).unwrap().set_value(15.0);
    defined(&mut s, "new height");
    close(read(&s, slanted), 17.0, "diagonal of 8 by 15");
    // A second driving width that disagrees is reported, and taking it away heals the sketch.
    let second = distance(&mut s, low, high, DistanceKind::Horizontal, 9.0);
    solve::solve(&mut s, None, true);
    assert!(
        matches!(&s.status, SolveStatus::OverDefined { conflicting } if !conflicting.is_empty()),
        "8 and 9 across: {:?}",
        s.status
    );
    s.remove_constraint(second);
    defined(&mut s, "healed");
    close(read(&s, width), 8.0, "healed width");
    let relation = s.constraints.iter().find(|c| !c.is_dimension()).unwrap().id;
    assert!(s.set_dimension_reference(relation, true).is_err(), "a relation cannot measure");
    assert!(s.set_dimension_reference(9999, true).is_err(), "a missing dimension cannot measure");
}

#[test]
fn closed_regions_list_their_holes_and_islands() {
    let mut s = Sketch::new();
    assert_eq!(s.regions(), Err(ProfileError::NoLoop));
    let square = |s: &mut Sketch, low: P2, w: f64, h: f64, clockwise: bool| {
        let mut corners = [low, low + p(w, 0.0), low + p(w, h), low + p(0.0, h)];
        if clockwise {
            corners.reverse();
        }
        s.polyline_loop(&corners).unwrap().entities
    };
    // Drawn inside out: the island first, then its pocket, a round hole, the plate and a disc beside it.
    let island = s.add(round(p(10.0, 7.0), 1.0), false);
    let pocket = square(&mut s, p(8.0, 5.0), 4.0, 4.0, false);
    let drill = s.add(round(p(18.0, 8.0), 2.0), false);
    let plate = square(&mut s, p(5.0, 3.0), 20.0, 12.0, true);
    let disc = s.add(round(p(40.0, 3.0), 3.0), false);
    // Neither a guide circle nor an open line makes a region or a hole.
    s.add(round(p(22.0, 5.0), 1.0), true);
    line(&mut s, p(14.0, 5.0), p(15.0, 13.0));
    let plate_area = 240.0 - 16.0 - 4.0 * PI;
    // Listed by the first entity of each outer loop.
    areas(&s, &[PI, plate_area, 9.0 * PI], "plate");
    let regions = s.regions().unwrap();
    assert_eq!(regions[0].outer.entities, [island]);
    assert_eq!(regions[2].outer.entities, [disc]);
    assert!(regions[0].holes.is_empty() && regions[2].holes.is_empty());
    let mut outer = regions[1].outer.entities.clone();
    outer.sort_unstable();
    assert_eq!(outer, plate);
    let holes: Vec<_> = regions[1].holes.iter().map(|h| h.entities[0]).collect();
    assert_eq!(holes, [pocket[0], drill], "both holes once, in drawn order");
    assert_eq!(regions[1].entity(0, 0), Some(plate[0]));
    assert_eq!(regions[1].entity(1, 0), Some(pocket[0]));
    assert_eq!(regions[1].entity(2, 0), Some(drill));
    assert_eq!(regions[1].entity(3, 0), None);
    close(regions[1].outer.signed_area(), 240.0, "the outer loop runs counter-clockwise");
    close(regions[1].holes[0].signed_area(), -16.0, "a hole runs clockwise");

    // A hole that becomes construction is filled again, and comes back.
    s.entity_mut(drill).unwrap().construction = true;
    areas(&s, &[PI, 224.0, 9.0 * PI], "without the drilled hole");
    s.entity_mut(drill).unwrap().construction = false;
    areas(&s, &[PI, plate_area, 9.0 * PI], "with it again");
    // Without its pocket the island is a hole of the plate.
    for id in pocket {
        s.remove_entity(id);
    }
    areas(&s, &[240.0 - PI - 4.0 * PI, 9.0 * PI], "without the pocket");
    // Without the plate everything left stands alone.
    s.remove_entity(plate[2]);
    areas(&s, &[PI, 4.0 * PI, 9.0 * PI], "with an open plate");

    let mut s = Sketch::new();
    line(&mut s, P2::ZERO, p(5.0, 0.0));
    line(&mut s, p(5.0, 0.0), p(5.0, 4.0));
    assert!(matches!(s.regions(), Err(ProfileError::OpenEnd(_))), "{:?}", s.regions());
}

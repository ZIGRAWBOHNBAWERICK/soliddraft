use crate::tools::{End, Operation, TrimOptions};
use crate::{ConstraintKind, EntityKind, P2, PointRef, Sketch, profile, solve};
use soliddraft_kernel_api::Plane;

fn p(u: f64, v: f64) -> P2 {
    P2::new(u, v)
}
fn line(s: &mut Sketch, a: P2, b: P2, construction: bool) -> u32 {
    s.add(EntityKind::Line { a, b }, construction)
}
fn area(s: &Sketch) -> f64 {
    profile::regions(s).unwrap().iter().map(|r| r.area()).sum()
}
fn close(actual: f64, expected: f64) {
    assert!((actual - expected).abs() < 1e-5, "{actual} != {expected}");
}
fn semicircle(s: &mut Sketch) -> [u32; 2] {
    let arc = s.add(EntityKind::Arc { center: P2::ZERO, start: p(5.0, 0.0), end: p(-5.0, 0.0) }, false);
    let base = line(s, p(-5.0, 0.0), p(5.0, 0.0), false);
    [arc, base]
}

#[test]
fn polygon_closes_and_survives_solving_and_serialization() {
    let mut s = Sketch::new();
    s.apply_operation(&Operation::Polygon { center: p(2.0, 3.0), vertex: p(7.0, 3.0), sides: 4 }).unwrap();
    solve::solve(&mut s, None, true);
    close(area(&s), 50.0);
    let mut back: Sketch = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
    back.normalise();
    close(area(&back), 50.0);
    assert!(profile::profiles(&back, Plane::XY).is_ok());
}

#[test]
fn whole_trim_can_keep_the_original_entity_and_relations_as_construction() {
    let mut s = Sketch::new();
    let target = line(&mut s, p(-10.0, 0.0), p(10.0, 0.0), false);
    let fixed = s.constrain(ConstraintKind::Fix { point: PointRef::new(target, 0), at: p(-10.0, 0.0) });
    let op: Operation = serde_json::from_value(serde_json::json!({
        "tool":"trim", "entity":target, "at":{"u":0.0,"v":0.0},
        "options":{"keep_as_construction":true,"ignore_construction":false}
    }))
    .unwrap();
    assert_eq!(s.apply_operation(&op).unwrap(), [target]);
    assert!(s.entity(target).unwrap().construction);
    assert!(s.constraint(fixed).is_some());
}

#[test]
fn construction_trim_options_keep_legacy_json_and_reject_unknown_fields() {
    let legacy = serde_json::json!({"tool":"trim", "entity":1, "at":{"u":0.0,"v":0.0}});
    let op: Operation = serde_json::from_value(legacy.clone()).unwrap();
    assert_eq!(serde_json::to_value(op).unwrap(), legacy);
    let mut input = legacy.clone();
    input["options"] = serde_json::json!({});
    let op: Operation = serde_json::from_value(input.clone()).unwrap();
    assert_eq!(serde_json::to_value(op).unwrap(), legacy);
    input["options"] = serde_json::json!({"keep_as_construction":true,"unexpected":false});
    assert!(serde_json::from_value::<Operation>(input).is_err());
}

#[test]
fn partial_keep_and_ignore_protect_guides_without_losing_their_boundary_role() {
    for keep_as_construction in [false, true] {
        for ignore_construction in [false, true] {
            let options = TrimOptions { keep_as_construction, ignore_construction };
            let mut s = Sketch::new();
            let target = line(&mut s, p(-10.0, 0.0), p(10.0, 0.0), false);
            let a = line(&mut s, p(-3.0, -5.0), p(-3.0, 5.0), true);
            let b = line(&mut s, p(3.0, -5.0), p(3.0, 5.0), true);
            let fixed = s.constrain(ConstraintKind::Fix { point: PointRef::new(target, 0), at: p(-10.0, 0.0) });
            let original = s.clone();
            s.apply_operation(&Operation::Trim { entity: target, at: P2::ZERO, options }).unwrap();
            assert_eq!(s.drawn().filter(|e| !e.construction).count(), 2);
            assert_eq!(s.drawn().filter(|e| e.construction).count(), if keep_as_construction { 3 } else { 2 });
            assert_eq!(s.entity(a), original.entity(a));
            assert_eq!(s.entity(b), original.entity(b));
            assert!(s.constraint(fixed).is_none(), "partial trim retains the existing stale-relation policy");
            let before = s.clone();
            let result = s.apply_operation(&Operation::Trim { entity: a, at: p(-3.0, 3.0), options });
            if keep_as_construction || ignore_construction {
                assert!(result.is_err());
                assert_eq!(s, before);
            } else {
                assert!(result.is_ok(), "ordinary trim can still edit existing guides");
            }
        }
    }
}

#[test]
fn bounded_keep_retains_only_removed_pieces_as_guides() {
    for outside in [false, true] {
        let mut s = Sketch::new();
        let target = line(&mut s, p(-10.0, 0.0), p(10.0, 0.0), false);
        let a = line(&mut s, p(-3.0, -5.0), p(-3.0, 5.0), true);
        let b = line(&mut s, p(3.0, -5.0), p(3.0, 5.0), true);
        let options = TrimOptions { keep_as_construction: true, ignore_construction: true };
        let preview = s.trim_bounded_preview(target, a, b, outside, options).unwrap();
        let ids = s.apply_operation(&Operation::TrimBounded { entity: target, a, b, outside, options }).unwrap();
        assert_eq!(ids.len(), 3);
        assert_eq!(ids[0], target);
        for kind in preview.removed {
            assert!(ids.iter().any(|id| s.entity(*id).is_some_and(|e| e.kind == kind && e.construction)));
        }
    }
}

#[test]
fn corner_keep_and_ignore_are_atomic_and_allow_an_unchanged_guide() {
    let mut s = Sketch::new();
    let a = line(&mut s, p(-20.0, 10.0), p(0.0, 10.0), false);
    let b = line(&mut s, p(10.0, 0.0), p(10.0, 20.0), true);
    let mut options = TrimOptions { keep_as_construction: true, ignore_construction: true };
    let before = s.clone();
    assert!(
        s.apply_operation(&Operation::TrimCorner { a, b, keep_a: p(-10.0, 10.0), keep_b: p(10.0, 15.0), options })
            .is_err()
    );
    assert_eq!(s, before);
    options.ignore_construction = false;
    let ids = s
        .apply_operation(&Operation::TrimCorner { a, b, keep_a: p(-10.0, 10.0), keep_b: p(10.0, 15.0), options })
        .unwrap();
    assert_eq!(ids.len(), 3);
    assert!(s.entity(ids[2]).unwrap().construction);
    assert_eq!(s.entity(ids[2]).unwrap().kind, EntityKind::Line { a: p(10.0, 0.0), b: p(10.0, 10.0) });
    let mut s = Sketch::new();
    let a = line(&mut s, p(-20.0, 10.0), p(0.0, 10.0), false);
    let b = line(&mut s, p(10.0, 10.0), p(10.0, 20.0), true);
    options.ignore_construction = true;
    s.apply_operation(&Operation::TrimCorner { a, b, keep_a: p(-10.0, 10.0), keep_b: p(10.0, 15.0), options }).unwrap();
    assert_eq!(s.entity(b).unwrap().kind, EntityKind::Line { a: p(10.0, 10.0), b: p(10.0, 20.0) });
    let before = s.clone();
    assert!(s.extend_drag(b, p(10.0, 30.0), options).is_err());
    assert_eq!(s, before);
}

#[test]
fn power_keep_checkpoints_restore_flags_constraints_and_new_guide_ids() {
    for partial in [false, true] {
        let mut s = Sketch::new();
        let target = line(&mut s, p(-10.0, 0.0), p(10.0, 0.0), false);
        s.constrain(ConstraintKind::Fix { point: PointRef::new(target, 0), at: p(-10.0, 0.0) });
        if partial {
            for x in [-3.0, 3.0] {
                line(&mut s, p(x, -5.0), p(x, 5.0), true);
            }
        }
        let before = s.clone();
        let options = TrimOptions { keep_as_construction: true, ignore_construction: true };
        let mut cuts = s.trim_stroke(p(0.0, -4.0), p(0.0, 4.0), options).unwrap();
        assert_eq!(cuts.len(), 1);
        assert_eq!(s.constraints_of(target).count(), if partial { 0 } else { 1 });
        cuts.pop().unwrap().restore(&mut s);
        assert_eq!(s, before, "whole conversions must not duplicate retained constraints");
    }
}

#[test]
fn keeping_circle_intervals_is_sampling_independent() {
    for ignore_construction in [false, true] {
        let options = TrimOptions { keep_as_construction: true, ignore_construction };
        let mut original = Sketch::new();
        original.add(EntityKind::Circle { center: P2::ZERO, radius: 10.0 }, false);
        line(&mut original, p(-15.0, 0.0), p(15.0, 0.0), true);
        let mut whole = original.clone();
        let mut cuts = whole.trim_stroke(p(0.0, 20.0), p(0.0, -20.0), options).unwrap();
        let mut split = original.clone();
        for (from, to) in [(20.0, 5.0), (5.0, -5.0), (-5.0, -20.0)] {
            split.trim_stroke(p(0.0, from), p(0.0, to), options).unwrap();
        }
        assert_eq!(whole, split);
        assert!(whole.drawn().all(|e| e.construction));
        while let Some(cut) = cuts.pop() {
            cut.restore(&mut whole);
        }
        assert_eq!(whole, original);
    }
}

#[test]
fn bounded_trim_uses_only_the_two_selected_crossings() {
    let mut s = Sketch::new();
    let target = line(&mut s, p(-10.0, 0.0), p(10.0, 0.0), false);
    let a = line(&mut s, p(-3.0, -5.0), p(-3.0, 5.0), true);
    let b = line(&mut s, p(3.0, -5.0), p(3.0, 5.0), true);
    line(&mut s, p(0.0, -5.0), p(0.0, 5.0), true);
    let op: Operation = serde_json::from_value(serde_json::json!({
        "tool":"trim_bounded", "entity":target, "a":a, "b":b, "outside":false,
    }))
    .unwrap();
    let ids = s.apply_operation(&op).unwrap();
    assert_eq!(ids.len(), 2);
    assert_eq!(ids[0], target);
    assert_eq!(s.entity(ids[0]).unwrap().kind, EntityKind::Line { a: p(-10.0, 0.0), b: p(-3.0, 0.0) });
    assert_eq!(s.entity(ids[1]).unwrap().kind, EntityKind::Line { a: p(3.0, 0.0), b: p(10.0, 0.0) });
}

#[test]
fn bounded_outside_trim_is_direction_independent_and_preserves_guides() {
    for reverse in [false, true] {
        for swap in [false, true] {
            let mut s = Sketch::new();
            let (start, end) = if reverse { (p(10.0, 0.0), p(-10.0, 0.0)) } else { (p(-10.0, 0.0), p(10.0, 0.0)) };
            let target = line(&mut s, start, end, true);
            let a = line(&mut s, p(-3.0, -5.0), p(-3.0, 5.0), true);
            let b = line(&mut s, p(3.0, 5.0), p(3.0, -5.0), false);
            let target_fix = s.constrain(ConstraintKind::Fix { point: PointRef::new(target, 0), at: start });
            let guide_fix = s.constrain(ConstraintKind::Fix { point: PointRef::new(a, 0), at: p(-3.0, -5.0) });
            let (a, b) = if swap { (b, a) } else { (a, b) };
            let before = s.clone();
            let preview = s.trim_bounded_preview(target, a, b, true, Default::default()).unwrap();
            assert_eq!(preview.removed.len(), 2);
            assert_eq!(s, before);
            assert_eq!(
                s.apply_operation(&Operation::TrimBounded {
                    options: Default::default(),
                    entity: target,
                    a,
                    b,
                    outside: true
                })
                .unwrap(),
                [target]
            );
            assert_eq!(
                s.entity(target).unwrap().kind,
                EntityKind::Line {
                    a: p(if reverse { 3.0 } else { -3.0 }, 0.0),
                    b: p(if reverse { -3.0 } else { 3.0 }, 0.0),
                }
            );
            assert!(s.entity(target).unwrap().construction);
            assert!(s.constraint(target_fix).is_none());
            assert!(s.constraint(guide_fix).is_some());
            assert_eq!(s.entity(a), before.entity(a));
            assert_eq!(s.entity(b), before.entity(b));
        }
    }
}

#[test]
fn bounded_trim_splits_wrapping_major_arcs_without_moving_the_old_ends() {
    use std::f64::consts::PI;
    for outside in [false, true] {
        let mut s = Sketch::new();
        let start = P2::from_angle(4.0 * PI / 3.0).scale(10.0);
        let end = P2::from_angle(2.0 * PI / 3.0).scale(10.0);
        let target = s.add(EntityKind::Arc { center: P2::ZERO, start, end }, false);
        let a = line(&mut s, p(5.0, -11.0), p(5.0, -1.0), true);
        let b = line(&mut s, p(5.0, 1.0), p(5.0, 11.0), true);
        let ids = s
            .apply_operation(&Operation::TrimBounded { options: Default::default(), entity: target, a, b, outside })
            .unwrap();
        assert_eq!(ids.len(), if outside { 1 } else { 2 });
        for &id in &ids {
            let e = s.entity(id).unwrap();
            close(e.arc_angles().unwrap().1, if outside { 2.0 * PI / 3.0 } else { PI / 3.0 });
            let EntityKind::Arc { center, start, end } = e.kind else { panic!() };
            assert_eq!(center, P2::ZERO);
            close(center.dist(start), 10.0);
            close(center.dist(end), 10.0);
        }
        if !outside {
            let EntityKind::Arc { start: retained_start, .. } = s.entity(ids[0]).unwrap().kind else { panic!() };
            let EntityKind::Arc { end: retained_end, .. } = s.entity(ids[1]).unwrap().kind else { panic!() };
            assert_eq!(retained_start, start);
            assert_eq!(retained_end, end);
        }
    }
}

#[test]
fn bounded_trim_accepts_single_crossings_with_circle_and_arc_bounds() {
    for arc_bound in [false, true] {
        let mut s = Sketch::new();
        let target = s.add(EntityKind::Arc { center: P2::ZERO, start: p(10.0, 0.0), end: p(0.0, 10.0) }, false);
        let a = s.add(
            if arc_bound {
                EntityKind::Arc { center: p(10.0, 0.0), start: p(20.0, 0.0), end: p(0.0, 0.0) }
            } else {
                EntityKind::Circle { center: p(10.0, 0.0), radius: 10.0 }
            },
            true,
        );
        let b = s.add(EntityKind::Circle { center: p(0.0, 10.0), radius: 10.0 }, true);
        s.apply_operation(&Operation::TrimBounded { options: Default::default(), entity: target, a, b, outside: true })
            .unwrap();
        close(s.entity(target).unwrap().arc_angles().unwrap().1, std::f64::consts::PI / 6.0);
        assert!(s.entity(a).unwrap().construction && s.entity(b).unwrap().construction);
    }
}

#[test]
fn bounded_trim_refuses_ambiguous_and_invalid_inputs_atomically() {
    let mut s = Sketch::new();
    let target = line(&mut s, p(-10.0, 0.0), p(10.0, 0.0), false);
    let a = line(&mut s, p(-3.0, -5.0), p(-3.0, 5.0), true);
    let b = line(&mut s, p(3.0, -5.0), p(3.0, 5.0), true);
    let same_hit = line(&mut s, p(-3.0, -7.0), p(-3.0, 7.0), true);
    let absent = line(&mut s, p(-10.0, 6.0), p(10.0, 6.0), true);
    let tangent = s.add(EntityKind::Circle { center: p(0.0, 5.0), radius: 5.0 }, true);
    let twice = s.add(EntityKind::Circle { center: P2::ZERO, radius: 5.0 }, true);
    let point = s.add(EntityKind::Point { p: P2::ZERO }, false);
    let before = s.clone();
    for outside in [false, true] {
        for (entity, a, b) in [
            (target, a, a),
            (target, target, b),
            (target, a, target),
            (target, a, 999),
            (target, a, 0),
            (target, a, point),
            (target, a, absent),
            (target, a, tangent),
            (target, a, twice),
            (target, a, same_hit),
            (point, a, b),
            (twice, a, b),
        ] {
            assert!(
                s.apply_operation(&Operation::TrimBounded { options: Default::default(), entity, a, b, outside })
                    .is_err()
            );
            assert_eq!(s, before);
        }
    }
}

#[test]
fn bounded_trim_handles_end_crossings_and_refuses_an_outside_no_op() {
    let mut s = Sketch::new();
    let target = line(&mut s, p(-3.0, 0.0), p(3.0, 0.0), false);
    let a = line(&mut s, p(-3.0, -5.0), p(-3.0, 5.0), true);
    let b = line(&mut s, p(3.0, -5.0), p(3.0, 5.0), true);
    let before = s.clone();
    assert!(
        s.apply_operation(&Operation::TrimBounded { options: Default::default(), entity: target, a, b, outside: true })
            .is_err()
    );
    assert_eq!(s, before);
    assert!(
        s.apply_operation(&Operation::TrimBounded {
            options: Default::default(),
            entity: target,
            a,
            b,
            outside: false
        })
        .unwrap()
        .is_empty()
    );
    assert!(s.entity(target).is_none());
    assert!(s.entity(a).is_some() && s.entity(b).is_some());
}

#[test]
fn trim_splits_only_the_picked_interval_and_drops_stale_relations() {
    let mut s = Sketch::new();
    let target = line(&mut s, p(-10.0, 0.0), p(10.0, 0.0), false);
    line(&mut s, p(-3.0, -2.0), p(-3.0, 2.0), true);
    line(&mut s, p(4.0, -2.0), p(4.0, 2.0), true);
    s.constrain(ConstraintKind::Fix { point: PointRef::new(target, 1), at: p(10.0, 0.0) });
    let pieces =
        s.apply_operation(&Operation::Trim { options: Default::default(), entity: target, at: P2::ZERO }).unwrap();
    assert_eq!(s.entity(pieces[0]).unwrap().kind, EntityKind::Line { a: p(-10.0, 0.0), b: p(-3.0, 0.0) });
    assert_eq!(s.entity(pieces[1]).unwrap().kind, EntityKind::Line { a: p(4.0, 0.0), b: p(10.0, 0.0) });
    assert_eq!(s.constraints_of(target).count(), 0);
}

#[test]
fn trim_circle_between_two_crossings_leaves_an_arc() {
    let mut s = Sketch::new();
    let target = s.add(EntityKind::Circle { center: P2::ZERO, radius: 20.0 }, false);
    line(&mut s, p(-30.0, 0.0), p(30.0, 0.0), true);
    s.apply_operation(&Operation::Trim { options: Default::default(), entity: target, at: p(0.0, 20.0) }).unwrap();
    let EntityKind::Arc { center, start, end } = s.entity(target).unwrap().kind else {
        panic!("expected remaining arc")
    };
    assert_eq!(center, P2::ZERO);
    close(start.u, -20.0);
    close(start.v, 0.0);
    close(end.u, 20.0);
    close(end.v, 0.0);
}

#[test]
fn circle_trim_wraps_without_inventing_a_cut_at_the_angle_seam() {
    let mut s = Sketch::new();
    let target = s.add(EntityKind::Circle { center: P2::ZERO, radius: 20.0 }, false);
    line(&mut s, p(0.0, -30.0), p(0.0, 30.0), true);
    s.apply_operation(&Operation::Trim { options: Default::default(), entity: target, at: p(20.0, 0.0) }).unwrap();
    let EntityKind::Arc { center, start, end } = s.entity(target).unwrap().kind else { panic!() };
    assert_eq!(center, P2::ZERO);
    assert!(start.dist(p(0.0, 20.0)) < 1e-6 && end.dist(p(0.0, -20.0)) < 1e-6);
    let before = s.clone();
    assert!(s.apply_operation(&Operation::Trim { options: Default::default(), entity: target, at: start }).is_err());
    assert_eq!(s, before, "an ambiguous endpoint refuses without changing anything");
}

#[test]
fn circle_trim_with_circle_boundaries_keeps_the_major_arc() {
    let mut s = Sketch::new();
    let target = s.add(EntityKind::Circle { center: P2::ZERO, radius: 10.0 }, false);
    s.add(EntityKind::Circle { center: p(10.0, 0.0), radius: 10.0 }, true);
    s.apply_operation(&Operation::Trim { options: Default::default(), entity: target, at: p(10.0, 0.0) }).unwrap();
    let arc = s.entity(target).unwrap();
    let EntityKind::Arc { center, start, end } = arc.kind else { panic!() };
    close(center.dist(start), 10.0);
    close(center.dist(end), 10.0);
    assert!(start.v > 0.0 && end.v < 0.0 && arc.arc_angles().unwrap().1 > std::f64::consts::PI);
}

#[test]
fn unbounded_circle_trim_removes_the_whole_circle() {
    let mut s = Sketch::new();
    let target = s.add(EntityKind::Circle { center: P2::ZERO, radius: 10.0 }, false);
    assert!(
        s.apply_operation(&Operation::Trim { options: Default::default(), entity: target, at: p(0.0, 10.0) })
            .unwrap()
            .is_empty()
    );
    assert!(s.entity(target).is_none());
}

#[test]
fn power_trim_checks_the_segment_and_keeps_per_cut_checkpoints() {
    let mut s = Sketch::new();
    for y in [-10.0, 10.0] {
        line(&mut s, p(-30.0, y), p(30.0, y), false);
    }
    for x in [-15.0, 15.0] {
        line(&mut s, p(x, -25.0), p(x, 25.0), true);
    }
    let before = s.clone();
    let cuts = s.trim_stroke(p(0.0, -20.0), p(0.0, 20.0), Default::default()).unwrap();
    assert_eq!(cuts.len(), 2);
    assert_eq!(s.drawn().count(), 6);
    assert_eq!(cuts[0].at, p(0.0, -10.0));
    assert_eq!(cuts[1].at, p(0.0, 10.0));
    let edited = s.clone();
    assert!(s.trim_stroke(p(f64::NAN, 0.0), P2::ZERO, Default::default()).is_err());
    assert_eq!(s, edited);
    let mut cuts = cuts;
    cuts.pop().unwrap().restore(&mut s);
    assert_eq!(s.drawn().count(), 5);
    cuts.pop().unwrap().restore(&mut s);
    assert_eq!(s, before);
}

#[test]
fn corner_trim_extends_and_trims_to_a_persistent_joint() {
    let mut s = Sketch::new();
    let a = line(&mut s, p(-20.0, 10.0), p(0.0, 10.0), false);
    let b = line(&mut s, p(10.0, 0.0), p(10.0, 20.0), true);
    let op: Operation = serde_json::from_value(serde_json::json!({
        "tool": "trim_corner", "a": a, "b": b,
        "keep_a": {"u": -10.0, "v": 10.0}, "keep_b": {"u": 10.0, "v": 15.0}
    }))
    .expect("corner trim must be a shared serialized operation");
    let before = s.clone();
    let preview = s.corner_preview(a, b, p(-10.0, 10.0), p(10.0, 15.0), Default::default()).unwrap();
    assert_eq!(preview.removed, vec![EntityKind::Line { a: p(10.0, 0.0), b: p(10.0, 10.0) }]);
    assert_eq!(s, before, "preview does not edit geometry or relations");
    assert_eq!(s.apply_operation(&op).unwrap(), vec![a, b]);
    assert_eq!(s.entity(a).unwrap().kind, EntityKind::Line { a: p(-20.0, 10.0), b: p(10.0, 10.0) });
    assert_eq!(s.entity(b).unwrap().kind, EntityKind::Line { a: p(10.0, 10.0), b: p(10.0, 20.0) });
    assert!(s.entity(b).unwrap().construction);
    assert!(
        s.constraints
            .iter()
            .any(|c| c.kind == ConstraintKind::Coincident { a: PointRef::new(a, 1), b: PointRef::new(b, 0) })
    );
    solve::solve(&mut s, None, true);
    assert!(!matches!(s.status, crate::SolveStatus::OverDefined { .. } | crate::SolveStatus::Failed(_)));
    let reopened: Sketch = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
    assert_eq!(reopened.entities, s.entities);
}

#[test]
fn corner_trim_preserves_existing_arc_endpoints_and_their_relations() {
    let mut s = Sketch::new();
    let a = s.add(EntityKind::Arc { center: P2::ZERO, start: p(10.0, 0.0), end: p(0.0, 10.0) }, false);
    let b = s.add(EntityKind::Arc { center: p(10.0, 10.0), start: p(0.0, 10.0), end: p(10.0, 0.0) }, false);
    let radius = s.constrain(ConstraintKind::Radius { entity: a, value: 10.0, diameter: false, label: p(8.0, 8.0) });
    let before = s.entities.clone();
    let op = Operation::TrimCorner { options: Default::default(), a, b, keep_a: p(2.0, 9.0), keep_b: p(1.0, 8.0) };
    s.apply_operation(&op).unwrap();
    assert_eq!(s.entities, before, "an existing shared endpoint must not acquire trig residuals");
    assert!(s.constraint(radius).is_some());
    let joined = s.clone();
    assert!(s.apply_operation(&op).is_err(), "an already joined corner is not another edit");
    assert_eq!(s, joined);
}

#[test]
fn corner_trim_handles_major_arcs_and_line_arc_extension() {
    let mut s = Sketch::new();
    let a = s.add(EntityKind::Arc { center: P2::ZERO, start: p(10.0, 0.0), end: p(0.0, -10.0) }, false);
    let b = line(&mut s, p(-15.0, 0.0), p(-5.0, 0.0), false);
    s.apply_operation(&Operation::TrimCorner {
        options: Default::default(),
        a,
        b,
        keep_a: p(0.0, 10.0),
        keep_b: p(-12.0, 0.0),
    })
    .unwrap();
    assert_eq!(
        s.entity(a).unwrap().kind,
        EntityKind::Arc { center: P2::ZERO, start: p(10.0, 0.0), end: p(-10.0, 0.0) }
    );
    assert_eq!(s.entity(b).unwrap().kind, EntityKind::Line { a: p(-15.0, 0.0), b: p(-10.0, 0.0) });
    let mut s = Sketch::new();
    let a = s.add(EntityKind::Arc { center: P2::ZERO, start: p(10.0, 0.0), end: p(0.0, 10.0) }, false);
    let b = line(&mut s, p(0.0, 15.0), p(0.0, 30.0), false);
    s.apply_operation(&Operation::TrimCorner {
        options: Default::default(),
        a,
        b,
        keep_a: p(5.0, 8.0),
        keep_b: p(0.0, 20.0),
    })
    .unwrap();
    assert_eq!(s.entity(b).unwrap().kind, EntityKind::Line { a: p(0.0, 10.0), b: p(0.0, 30.0) });
}

#[test]
fn corner_trim_extends_either_arc_end_along_its_supporting_circle() {
    for (kind, x, keep) in [
        (EntityKind::Arc { center: P2::ZERO, start: p(10.0, 0.0), end: p(0.0, 10.0) }, -10.0, p(8.0, 5.0)),
        (EntityKind::Arc { center: P2::ZERO, start: p(0.0, 10.0), end: p(-10.0, 0.0) }, 10.0, p(-5.0, 8.0)),
    ] {
        let mut s = Sketch::new();
        let a = s.add(kind, false);
        let b = line(&mut s, p(x, -5.0), p(x, 5.0), false);
        let preview = s.corner_preview(a, b, keep, p(x, 3.0), Default::default()).unwrap();
        assert_eq!(preview.removed.len(), 1, "only the line is trimmed; the arc extends");
        s.apply_operation(&Operation::TrimCorner {
            options: Default::default(),
            a,
            b,
            keep_a: keep,
            keep_b: p(x, 3.0),
        })
        .unwrap();
        assert_eq!(
            s.entity(a).unwrap().kind,
            EntityKind::Arc { center: P2::ZERO, start: p(10.0, 0.0), end: p(-10.0, 0.0) }
        );
    }
}

#[test]
fn corner_arc_extension_ties_need_a_clear_keep_side() {
    let mut before = Sketch::new();
    let a = before.add(EntityKind::Arc { center: P2::ZERO, start: p(10.0, 0.0), end: p(-10.0, 0.0) }, false);
    let b = line(&mut before, p(-5.0, -10.0), p(5.0, -10.0), false);
    let mut s = before.clone();
    assert!(
        s.apply_operation(&Operation::TrimCorner {
            options: Default::default(),
            a,
            b,
            keep_a: p(0.0, 10.0),
            keep_b: p(-3.0, -10.0)
        })
        .is_err()
    );
    assert_eq!(s, before);
    for (keep_a, start, end) in
        [(p(10.0, 0.0), p(10.0, 0.0), p(0.0, -10.0)), (p(-10.0, 0.0), p(0.0, -10.0), p(-10.0, 0.0))]
    {
        let mut s = before.clone();
        s.apply_operation(&Operation::TrimCorner { options: Default::default(), a, b, keep_a, keep_b: p(-3.0, -10.0) })
            .unwrap();
        assert_eq!(s.entity(a).unwrap().kind, EntityKind::Arc { center: P2::ZERO, start, end });
    }
}

#[test]
fn corner_trim_retains_the_clicked_side_with_reversed_entity_directions() {
    let mut s = Sketch::new();
    let a = line(&mut s, p(20.0, 0.0), p(-20.0, 0.0), false);
    let b = line(&mut s, p(0.0, 20.0), p(0.0, -20.0), false);
    s.apply_operation(&Operation::TrimCorner {
        options: Default::default(),
        a,
        b,
        keep_a: p(-10.0, 0.0),
        keep_b: p(0.0, -10.0),
    })
    .unwrap();
    assert_eq!(s.entity(a).unwrap().kind, EntityKind::Line { a: P2::ZERO, b: p(-20.0, 0.0) });
    assert_eq!(s.entity(b).unwrap().kind, EntityKind::Line { a: P2::ZERO, b: p(0.0, -20.0) });
}

#[test]
fn corner_trim_refuses_ambiguous_and_invalid_pairs_without_changes() {
    let mut s = Sketch::new();
    let a = line(&mut s, P2::ZERO, p(10.0, 0.0), false);
    let parallel = line(&mut s, p(0.0, 5.0), p(10.0, 5.0), false);
    let collinear = line(&mut s, p(5.0, 0.0), p(15.0, 0.0), false);
    let circle = s.add(EntityKind::Circle { center: P2::ZERO, radius: 10.0 }, false);
    let point = s.add(EntityKind::Point { p: p(5.0, 5.0) }, false);
    for b in [a, parallel, collinear, circle, point, 999] {
        let before = s.clone();
        assert!(
            s.apply_operation(&Operation::TrimCorner {
                options: Default::default(),
                a,
                b,
                keep_a: p(2.0, 0.0),
                keep_b: p(5.0, 5.0)
            })
            .is_err()
        );
        assert_eq!(s, before);
    }
    let mut s = Sketch::new();
    let a = s.add(EntityKind::Arc { center: P2::ZERO, start: p(10.0, 0.0), end: p(0.0, -10.0) }, false);
    let b = line(&mut s, p(0.0, -20.0), p(0.0, 20.0), false);
    for (keep_a, keep_b) in [(p(-10.0, 0.0), P2::ZERO), (p(f64::NAN, 0.0), p(0.0, 20.0))] {
        let before = s.clone();
        assert!(
            s.apply_operation(&Operation::TrimCorner { options: Default::default(), a, b, keep_a, keep_b }).is_err()
        );
        assert_eq!(s, before);
    }
}

#[test]
fn corner_trim_drops_only_changed_targets_old_relations() {
    let mut s = Sketch::new();
    let a = line(&mut s, p(-20.0, 10.0), p(0.0, 10.0), false);
    let b = line(&mut s, p(10.0, 0.0), p(10.0, 20.0), false);
    let other = line(&mut s, p(20.0, -10.0), p(30.0, -10.0), false);
    let stale = s.constrain(ConstraintKind::Horizontal { target: crate::Align::Line(a) });
    let retained = s.constrain(ConstraintKind::Horizontal { target: crate::Align::Line(other) });
    s.apply_operation(&Operation::TrimCorner {
        options: Default::default(),
        a,
        b,
        keep_a: p(-10.0, 10.0),
        keep_b: p(10.0, 15.0),
    })
    .unwrap();
    assert!(s.constraint(stale).is_none());
    assert!(s.constraint(retained).is_some());
}

#[test]
fn power_trim_rechecks_later_crossings_after_removing_a_boundary() {
    let mut before = Sketch::new();
    before.add(EntityKind::Circle { center: p(0.0, 10.0), radius: 10.0 }, false);
    line(&mut before, p(-10.0, 0.0), p(10.0, 0.0), false);
    let mut whole = before.clone();
    whole.trim_stroke(p(0.0, 30.0), p(0.0, -5.0), Default::default()).unwrap();
    let mut split = before;
    split.trim_stroke(p(0.0, 30.0), p(0.0, 5.0), Default::default()).unwrap();
    split.trim_stroke(p(0.0, 5.0), p(0.0, -5.0), Default::default()).unwrap();
    assert_eq!(whole.drawn().count(), split.drawn().count(), "earlier cuts can make a later crossing trimmable");
    assert_eq!(whole.drawn().count(), 0);
    assert_eq!(whole, split);
}

#[test]
fn a_trim_stroke_excludes_its_start_to_avoid_recutting_restored_geometry() {
    let mut s = Sketch::new();
    line(&mut s, p(-10.0, 0.0), p(10.0, 0.0), false);
    let before = s.clone();
    assert!(s.trim_stroke(P2::ZERO, p(0.0, 5.0), Default::default()).unwrap().is_empty());
    assert_eq!(s, before);
}

#[test]
fn trim_checkpoint_restores_constraint_order_without_copying_unrelated_geometry() {
    let mut s = Sketch::new();
    let target = line(&mut s, p(-10.0, 0.0), p(10.0, 0.0), false);
    let other = line(&mut s, p(-10.0, 10.0), p(10.0, 10.0), false);
    for i in 0..1000 {
        s.add(EntityKind::Point { p: p(f64::from(i), 50.0) }, true);
    }
    s.constrain(ConstraintKind::Fix { point: PointRef::new(target, 0), at: p(-10.0, 0.0) });
    s.constrain(ConstraintKind::Horizontal { target: crate::Align::Line(other) });
    s.constrain(ConstraintKind::Equal { a: target, b: other });
    s.constrain(ConstraintKind::Fix { point: PointRef::new(other, 0), at: p(-10.0, 10.0) });
    s.constrain(ConstraintKind::Fix { point: PointRef::new(target, 1), at: p(10.0, 0.0) });
    let before = s.clone();
    let mut cuts = s.trim_stroke(p(0.0, -5.0), p(0.0, 5.0), Default::default()).unwrap();
    assert_eq!(cuts.len(), 1);
    let cut = cuts.pop().unwrap();
    assert!(format!("{cut:?}").len() < 2048, "a checkpoint must not retain unrelated geometry");
    assert_eq!(s.constraints.len(), 2);
    cut.restore(&mut s);
    assert_eq!(s, before, "entity order, relation order and allocation counters all restore");
}

#[test]
fn power_trim_follows_a_split_arc_into_its_new_entity_id() {
    let mut s = Sketch::new();
    s.add(EntityKind::Arc { center: P2::ZERO, start: p(10.0, 0.0), end: p(0.0, -10.0) }, false);
    for y in [-5.0, 5.0] {
        line(&mut s, p(-20.0, y), p(20.0, y), true);
    }
    s.trim_stroke(p(-5.0, 15.0), p(-5.0, -15.0), Default::default()).unwrap();
    let lower = p(-5.0, -75.0_f64.sqrt());
    assert!(s.drawn().filter(|e| matches!(e.kind, EntityKind::Arc { .. })).all(|e| e.nearest(lower).1 > 1e-6));
    assert_eq!(s.drawn().filter(|e| matches!(e.kind, EntityKind::Arc { .. })).count(), 2);
}

#[test]
fn power_trim_ignores_tangent_touches_and_ambiguous_endpoints() {
    let mut s = Sketch::new();
    s.add(EntityKind::Circle { center: P2::ZERO, radius: 10.0 }, false);
    let before = s.clone();
    assert!(s.trim_stroke(p(-20.0, 10.0), p(20.0, 10.0), Default::default()).unwrap().is_empty());
    assert_eq!(s, before);
    let mut s = Sketch::new();
    line(&mut s, P2::ZERO, p(10.0, 0.0), false);
    let before = s.clone();
    assert!(s.trim_stroke(p(0.0, -5.0), p(0.0, 5.0), Default::default()).unwrap().is_empty());
    assert_eq!(s, before);
}

#[test]
fn trim_arc_uses_true_circle_intersections() {
    let mut s = Sketch::new();
    let ids = semicircle(&mut s);
    line(&mut s, p(0.0, -1.0), p(0.0, 8.0), true);
    s.apply_operation(&Operation::Trim { options: Default::default(), entity: ids[0], at: p(4.0, 3.0) }).unwrap();
    let EntityKind::Arc { center, start, end } = s.entity(ids[0]).unwrap().kind else { panic!() };
    assert_eq!(center, P2::ZERO);
    close(start.u, 0.0);
    close(start.v, 5.0);
    assert_eq!(end, p(-5.0, 0.0));
}

#[test]
fn free_extension_projects_to_the_line_or_arc_without_changing_radius() {
    let mut s = Sketch::new();
    let target = line(&mut s, P2::ZERO, p(10.0, 0.0), false);
    assert!(s.extend_drag(target, p(-5.0, 3.0), Default::default()).unwrap());
    assert_eq!(s.entity(target).unwrap().kind, EntityKind::Line { a: p(-5.0, 0.0), b: p(10.0, 0.0) });
    let before = s.clone();
    assert!(!s.extend_drag(target, p(5.0, 10.0), Default::default()).unwrap());
    assert_eq!(s, before);
    assert!(s.extend_drag(target, p(f64::NAN, 0.0), Default::default()).is_err());
    assert_eq!(s, before);
    let arc = s.add(EntityKind::Arc { center: P2::ZERO, start: p(20.0, 0.0), end: p(0.0, 20.0) }, false);
    assert!(s.extend_drag(arc, p(-30.0, 0.0), Default::default()).unwrap());
    let EntityKind::Arc { center, start, end } = s.entity(arc).unwrap().kind else { panic!() };
    assert_eq!((center, start, end), (P2::ZERO, p(20.0, 0.0), p(-20.0, 0.0)));
    let before = s.clone();
    assert!(s.extend_drag(arc, P2::ZERO, Default::default()).is_err());
    assert_eq!(s, before);
}

#[test]
fn extend_chooses_requested_end_and_respects_bounded_boundary() {
    let mut s = Sketch::new();
    let target = line(&mut s, p(0.0, 0.0), p(2.0, 0.0), false);
    let boundary = line(&mut s, p(5.0, -1.0), p(5.0, 1.0), true);
    let before = s.clone();
    assert!(s.apply_operation(&Operation::Extend { entity: target, end: End::Start, boundary }).is_err());
    assert_eq!(s, before);
    s.apply_operation(&Operation::Extend { entity: target, end: End::End, boundary }).unwrap();
    assert_eq!(s.entity(target).unwrap().kind, EntityKind::Line { a: P2::ZERO, b: p(5.0, 0.0) });
    let outside = line(&mut s, p(8.0, 2.0), p(8.0, 4.0), true);
    let before = s.clone();
    assert!(s.apply_operation(&Operation::Extend { entity: target, end: End::End, boundary: outside }).is_err());
    assert_eq!(s, before);
}

#[test]
fn extend_arc_past_angle_wrap_without_changing_radius() {
    let mut s = Sketch::new();
    let arc = s.add(EntityKind::Arc { center: P2::ZERO, start: p(0.0, -5.0), end: p(5.0, 0.0) }, false);
    let boundary = line(&mut s, p(-1.0, 5.0), p(1.0, 5.0), true);
    s.apply_operation(&Operation::Extend { entity: arc, end: End::End, boundary }).unwrap();
    let EntityKind::Arc { center, start, end } = s.entity(arc).unwrap().kind else { panic!() };
    assert_eq!((center, start, end), (P2::ZERO, p(0.0, -5.0), p(0.0, 5.0)));
}

#[test]
fn mirror_reverses_arc_handedness_and_preserves_construction() {
    let mut s = Sketch::new();
    let ids = semicircle(&mut s);
    let guide = line(&mut s, p(0.0, 1.0), p(1.0, 2.0), true);
    let copies = s
        .apply_operation(&Operation::Mirror {
            entities: vec![ids[0], ids[1], guide],
            axis_start: p(10.0, 0.0),
            axis_end: p(10.0, 1.0),
        })
        .unwrap();
    assert_eq!(
        s.entity(copies[0]).unwrap().kind,
        EntityKind::Arc { center: p(20.0, 0.0), start: p(25.0, 0.0), end: p(15.0, 0.0) }
    );
    assert!(s.entity(copies[2]).unwrap().construction);
    close(area(&s), 25.0 * std::f64::consts::PI);
}

#[test]
fn offset_rounded_chain_joins_lines_and_arcs_without_faceting() {
    let mut s = Sketch::new();
    let shape = s.rounded_rectangle(P2::ZERO, 20.0, 12.0, 2.0).unwrap();
    let ids = shape.entities;
    let order = vec![ids[0], ids[4], ids[1], ids[5], ids[2], ids[6], ids[3], ids[7]];
    let out =
        s.apply_operation(&Operation::Offset { entities: order, distance: -1.0, options: Default::default() }).unwrap();
    for &id in &out {
        let e = s.entity(id).unwrap();
        if e.is_curve() {
            close(e.radius().unwrap(), 3.0);
        }
    }
    let outer = 22.0 * 14.0 - (4.0 - std::f64::consts::PI) * 9.0;
    let inner = 20.0 * 12.0 - (4.0 - std::f64::consts::PI) * 4.0;
    close(area(&s), outer - inner);
}

#[test]
fn offset_miters_a_square_and_rejects_consumed_edges_atomically() {
    let mut s = Sketch::new();
    let shape = s.rectangle(P2::ZERO, 10.0, 10.0).unwrap();
    let ids = shape.entities[..4].to_vec();
    s.apply_operation(&Operation::Offset { entities: ids.clone(), distance: -2.0, options: Default::default() })
        .unwrap();
    close(area(&s), 196.0 - 100.0);
    let before = s.clone();
    assert!(
        s.apply_operation(&Operation::Offset { entities: ids, distance: 6.0, options: Default::default() }).is_err()
    );
    assert_eq!(s, before);
}

#[test]
fn patterns_copy_lines_and_arcs_with_seed_in_count() {
    let mut s = Sketch::new();
    let ids = semicircle(&mut s);
    s.apply_operation(&Operation::LinearPattern { entities: ids.to_vec(), step: p(15.0, 0.0), count: 3 }).unwrap();
    close(area(&s), 37.5 * std::f64::consts::PI);
    let mut s = Sketch::new();
    let shape = s.slot(p(10.0, 0.0), 6.0, 2.0).unwrap();
    s.apply_operation(&Operation::CircularPattern {
        entities: shape.entities[..4].to_vec(),
        center: P2::ZERO,
        angle_degrees: 90.0,
        count: 4,
    })
    .unwrap();
    close(area(&s), 4.0 * (8.0 + std::f64::consts::PI));
}

#[test]
fn invalid_tools_do_not_consume_ids_or_touch_constraints() {
    let mut s = Sketch::new();
    let shape = s.rectangle(P2::ZERO, 10.0, 8.0).unwrap();
    let ids = shape.entities[..4].to_vec();
    for op in [
        Operation::Polygon { center: P2::ZERO, vertex: P2::ZERO, sides: 6 },
        Operation::Mirror { entities: ids.clone(), axis_start: P2::ZERO, axis_end: P2::ZERO },
        Operation::LinearPattern { entities: ids.clone(), step: p(f64::NAN, 0.0), count: 2 },
        Operation::LinearPattern { entities: ids.clone(), step: p(10.0, 0.0), count: 0 },
        Operation::CircularPattern { entities: ids.clone(), center: P2::ZERO, angle_degrees: 1.0, count: u32::MAX },
        Operation::CircularPattern { entities: ids, center: P2::ZERO, angle_degrees: 180.0, count: 3 },
        Operation::Offset { entities: vec![999], distance: 1.0, options: Default::default() },
        Operation::Trim { options: Default::default(), entity: shape.entities[0], at: p(-5.0, -4.0) },
    ] {
        let before = s.clone();
        assert!(s.apply_operation(&op).is_err(), "{op:?}");
        assert_eq!(s, before);
    }
}

#[test]
fn trim_preview_names_the_removed_interval_and_the_kept_pieces() {
    let mut s = Sketch::new();
    let target = line(&mut s, p(-10.0, 0.0), p(10.0, 0.0), false);
    line(&mut s, p(-3.0, -2.0), p(-3.0, 2.0), true);
    line(&mut s, p(4.0, -2.0), p(4.0, 2.0), true);
    let before = s.clone();
    let preview = s.trim_preview(target, P2::ZERO, Default::default()).unwrap();
    assert_eq!(preview.removed, [EntityKind::Line { a: p(-3.0, 0.0), b: p(4.0, 0.0) }]);
    assert_eq!(
        preview.kept,
        [EntityKind::Line { a: p(-10.0, 0.0), b: p(-3.0, 0.0) }, EntityKind::Line { a: p(4.0, 0.0), b: p(10.0, 0.0) }]
    );
    assert_eq!(s, before, "a preview changes nothing");
    // The whole target goes when its only crossings are its own ends.
    let whole = line(&mut s, p(0.0, 5.0), p(0.0, 9.0), false);
    let preview = s.trim_preview(whole, p(0.0, 7.0), Default::default()).unwrap();
    assert!(preview.kept.is_empty());
    assert_eq!(preview.removed, [EntityKind::Line { a: p(0.0, 5.0), b: p(0.0, 9.0) }]);
    assert!(s.trim_preview(target, p(-3.0, 0.0), Default::default()).is_err(), "a pick on a crossing has no interval");
}

#[test]
fn extend_boundary_is_the_nearest_crossing_beyond_the_end() {
    let mut s = Sketch::new();
    let target = line(&mut s, p(0.0, 0.0), p(2.0, 0.0), false);
    let far = line(&mut s, p(9.0, -1.0), p(9.0, 1.0), false);
    let near = line(&mut s, p(5.0, -1.0), p(5.0, 1.0), false);
    let behind = line(&mut s, p(-4.0, -1.0), p(-4.0, 1.0), false);
    let aside = line(&mut s, p(7.0, 2.0), p(7.0, 4.0), false);
    let _ = (far, aside);
    assert_eq!(s.extend_boundary(target, End::End), Some(near));
    assert_eq!(s.extend_boundary(target, End::Start), Some(behind));
    let lone = line(&mut s, p(20.0, 20.0), p(21.0, 20.0), false);
    assert_eq!(s.extend_boundary(lone, End::End), None);
    s.apply_operation(&Operation::Extend { entity: target, end: End::End, boundary: near }).unwrap();
    assert_eq!(s.entity(target).unwrap().kind, EntityKind::Line { a: P2::ZERO, b: p(5.0, 0.0) });
}

#[test]
fn polygon_corners_match_the_polygon_tool() {
    let corners = super::tools::polygon_corners(p(0.0, 0.0), p(20.0, 0.0), 6).unwrap();
    assert_eq!(corners.len(), 6);
    assert_eq!(corners[0], p(20.0, 0.0));
    close(corners[1].u, 10.0);
    close(corners[1].v, 20.0 * 0.75f64.sqrt());
    assert_eq!(corners[3], p(-20.0, 0.0), "the half turn is exact");
    assert!(super::tools::polygon_corners(P2::ZERO, P2::ZERO, 6).is_err());
    assert!(super::tools::polygon_corners(P2::ZERO, p(1.0, 0.0), 2).is_err());
}

fn out_last(s: &Sketch, id: u32) -> usize {
    s.entity(id).unwrap().point_count() - 1
}

/// The largest gap between `distance` and how far points of spline `b` lie from spline `a`.
fn offset_gap(s: &Sketch, a: u32, b: u32, distance: f64) -> f64 {
    let spans = |id: u32| match s.entity(id).unwrap().kind {
        EntityKind::Spline { mode, ref points } => crate::spline::spans(mode, points).unwrap(),
        ref other => panic!("{other:?} is not a spline"),
    };
    let (source, offset) = (spans(a), spans(b));
    offset
        .iter()
        .flat_map(|span| (0..=32).map(move |i| span.at(i as f64 / 32.0)))
        .map(|p| (crate::spline::nearest_spans(&source, p).point.dist(p) - distance).abs())
        .fold(0.0, f64::max)
}

#[test]
fn a_spline_offsets_within_the_fit_tolerance_and_follows_its_source() {
    let mut s = Sketch::new();
    let points = vec![p(0.0, 0.0), p(10.0, 8.0), p(20.0, -4.0), p(30.0, 6.0)];
    let wave = s.add(EntityKind::Spline { mode: crate::spline::SplineMode::Fit, points }, false);
    let out =
        s.apply_operation(&Operation::Offset { entities: vec![wave], distance: 2.0, options: Default::default() });
    let out = out.unwrap();
    assert_eq!(out.len(), 1);
    assert!(offset_gap(&s, wave, out[0], 2.0) <= crate::fit::FIT_TOLERANCE);
    // Moving the source moves the offset with it at the next solve.
    solve::solve(&mut s, None, true);
    let EntityKind::Spline { ref mut points, .. } = s.entity_mut(wave).unwrap().kind else { panic!() };
    points[1] = p(10.0, 12.0);
    solve::solve(&mut s, None, true);
    assert!(offset_gap(&s, wave, out[0], 2.0) <= crate::fit::FIT_TOLERANCE, "the offset follows its source");
    // Both sides with round caps make a closed slot round the spline.
    let mut s = Sketch::new();
    let arch = s.add(
        EntityKind::Spline {
            mode: crate::spline::SplineMode::Control,
            points: vec![p(0.0, 0.0), p(10.0, 10.0), p(20.0, 0.0)],
        },
        false,
    );
    let options = crate::tools::OffsetOptions {
        both_sides: true,
        cap: crate::tools::OffsetCap::Round,
        make_base_construction: true,
        ..Default::default()
    };
    let out = s.apply_operation(&Operation::Offset { entities: vec![arch], distance: 1.0, options }).unwrap();
    assert_eq!(out.len(), 4, "two offsets and two caps");
    for &side in &out[..2] {
        assert!(offset_gap(&s, arch, side, 1.0) <= crate::fit::FIT_TOLERANCE);
    }
    solve::solve(&mut s, None, true);
    assert_eq!(profile::regions(&s).unwrap().len(), 1, "the slot closes");
    // A spline cannot be offset together with other curves, or past its tightest bend.
    let mut s = Sketch::new();
    let hairpin = s.add(
        EntityKind::Spline {
            mode: crate::spline::SplineMode::Fit,
            points: vec![p(0.0, 0.0), p(1.0, 1.0), p(0.0, 2.0)],
        },
        false,
    );
    let other = line(&mut s, p(0.0, 2.0), p(-5.0, 2.0), false);
    let before = s.clone();
    for (entities, distance) in [(vec![hairpin, other], 0.1), (vec![hairpin], 5.0)] {
        assert!(s.apply_operation(&Operation::Offset { entities, distance, options: Default::default() }).is_err());
        assert_eq!(s, before);
    }
}

#[test]
fn points_and_chains_fit_one_spline_within_the_tolerance() {
    // Points on a wave: the spline runs from the first to the last, near every one.
    let mut s = Sketch::new();
    let picked: Vec<_> = (0..=12)
        .map(|i| {
            let u = i as f64 * 2.0;
            s.add(EntityKind::Point { p: p(u, (u / 4.0).sin() * 5.0) }, false)
        })
        .collect();
    let out = s.apply_operation(&Operation::FitSpline { entities: picked.clone(), tolerance: Some(0.01) }).unwrap();
    let EntityKind::Spline { mode, ref points } = s.entity(out[0]).unwrap().kind else { panic!() };
    let spans = crate::spline::spans(mode, points).unwrap();
    for id in &picked {
        let EntityKind::Point { p: at } = s.entity(*id).unwrap().kind else { panic!() };
        assert!(crate::spline::nearest_spans(&spans, at).point.dist(at) <= 0.01);
    }
    assert_eq!(points[0], p(0.0, 0.0));
    // A line running into a tangent arc: one spline in their place, the curves kept as guides.
    let mut s = Sketch::new();
    let straight = line(&mut s, p(-10.0, 0.0), p(0.0, 0.0), false);
    let bend = s.add(EntityKind::Arc { center: p(0.0, 5.0), start: p(0.0, 0.0), end: p(5.0, 5.0) }, false);
    let out = s.apply_operation(&Operation::FitSpline { entities: vec![straight, bend], tolerance: None }).unwrap();
    assert!(s.entity(straight).unwrap().construction && s.entity(bend).unwrap().construction);
    for (index, end) in [(0, PointRef::new(straight, 0)), (out_last(&s, out[0]), PointRef::new(bend, 2))] {
        let start = PointRef::new(out[0], index);
        assert!(
            s.constraints.iter().any(|c| c.kind == ConstraintKind::Coincident { a: start, b: end }),
            "the spline keeps to the chain's ends"
        );
    }
    let EntityKind::Spline { mode, ref points } = s.entity(out[0]).unwrap().kind else { panic!() };
    let spans = crate::spline::spans(mode, points).unwrap();
    for i in 0..=20 {
        let on_line = p(-10.0 + i as f64 * 0.5, 0.0);
        assert!(crate::spline::nearest_spans(&spans, on_line).point.dist(on_line) <= crate::fit::FIT_TOLERANCE);
        let angle = -std::f64::consts::FRAC_PI_2 + std::f64::consts::FRAC_PI_2 * i as f64 / 20.0;
        let on_arc = p(0.0, 5.0) + P2::from_angle(angle).scale(5.0);
        assert!(crate::spline::nearest_spans(&spans, on_arc).point.dist(on_arc) <= crate::fit::FIT_TOLERANCE);
    }
    // Points and curves together, and curves that do not meet, are refused.
    let mut s = Sketch::new();
    let a = line(&mut s, p(0.0, 0.0), p(1.0, 0.0), false);
    let b = line(&mut s, p(5.0, 5.0), p(6.0, 5.0), false);
    let dot = s.add(EntityKind::Point { p: p(3.0, 3.0) }, false);
    let before = s.clone();
    for entities in [vec![a, dot], vec![a, b]] {
        assert!(s.apply_operation(&Operation::FitSpline { entities, tolerance: None }).is_err());
        assert_eq!(s, before);
    }
}

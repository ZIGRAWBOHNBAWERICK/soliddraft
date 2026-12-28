//! The constraint solver behind the sketch: a thin bridge from the sketch model
//! to ezpz. Everything the rest of the app knows about solving is [`solve`] and
//! the [`SolveStatus`] it leaves on the sketch, so another solver can take
//! ezpz's place behind this one function. The solver only moves the geometry; whether the
//! relations hold is measured on the result.

use crate::holds::Standing;
use crate::joints::Joints;
use crate::profile::JOIN_TOLERANCE;
use crate::{
    Align, ConstraintId, ConstraintKind, DistanceKind, Entity, EntityId, EntityKind, ORIGIN, P2, PointRef, Sketch,
    SolveStatus,
};
use ezpz::datatypes::inputs::{DatumCircle, DatumCircularArc, DatumDistance, DatumLineSegment, DatumPoint};
use ezpz::datatypes::{Angle, AngleKind};
use ezpz::{CircleSide, Config, Constraint, ConstraintRequest, LineSide};
use std::collections::{HashMap, HashSet};
use std::ops::{Add, Sub};

use direction::{Directions, Shape};

mod direction;
mod ellipse;
mod patterns;
mod spline;

/// A point the user is dragging: solved as a low-priority wish, so real
/// constraints win and the rest of the sketch follows.
#[derive(Clone, Copy, Debug)]
pub struct Drag {
    /// The point under the cursor.
    pub point: PointRef,
    /// Where the cursor is.
    pub to: P2,
}

#[derive(Default)]
struct Vars {
    ids: ezpz::IdGenerator,
    points: HashMap<PointRef, DatumPoint>,
    radii: HashMap<EntityId, DatumDistance>,
    guesses: Vec<(ezpz::Id, f64)>,
    joints: Joints,
    /// The one point each joint is to the solver, and how many points were found in it.
    joined: HashMap<usize, (DatumPoint, f64)>,
    /// A value of nought, once something asked for it.
    nought: Option<ezpz::Id>,
}

impl Vars {
    /// The solver's point for `r`, which is drawn at `at`. Points that are joined are one: it
    /// starts in the middle of them, or where the held one of them is.
    fn point(&mut self, r: PointRef, at: P2) -> DatumPoint {
        if let Some(p) = self.points.get(&r) {
            return *p;
        }
        let joint = self.joints.of(r);
        let held = joint.and_then(|joint| self.joints.held(joint));
        let joined = joint.and_then(|joint| self.joined.get_mut(&joint));
        let p = if let Some((p, count)) = joined {
            *count += 1.0;
            if held.is_none() {
                for (id, new) in [(p.id_x(), at.u), (p.id_y(), at.v)] {
                    let mean = &mut self.guesses[id as usize].1;
                    *mean += (new - *mean) / *count;
                }
            }
            *p
        } else {
            let p = DatumPoint::new(&mut self.ids);
            let at = held.unwrap_or(at);
            self.guesses.extend([(p.id_x(), at.u), (p.id_y(), at.v)]);
            if let Some(joint) = joint {
                self.joined.insert(joint, (p, 1.0));
            }
            p
        };
        self.points.insert(r, p);
        p
    }

    fn nought(&mut self, requests: &mut Vec<Constraint>) -> ezpz::Id {
        *self.nought.get_or_insert_with(|| {
            let id = self.ids.next_id();
            self.guesses.push((id, 0.0));
            requests.push(Constraint::Fixed(id, 0.0));
            id
        })
    }

    fn radius(&mut self, e: EntityId, r: f64) -> DatumDistance {
        if let Some(d) = self.radii.get(&e) {
            return *d;
        }
        let d = DatumDistance::new(self.ids.next_id());
        self.guesses.push((d.id, r));
        self.radii.insert(e, d);
        d
    }
}

/// Everything ezpz needs for one entity, built from the current geometry.
#[derive(Clone, Copy)]
enum Datum {
    Point(DatumPoint),
    Line(DatumLineSegment),
    Arc(DatumCircularArc, DatumCircle),
    Circle(DatumCircle),
    Ellipse(ellipse::EllipseDatum),
    Spline { start: DatumLineSegment, end: DatumLineSegment, last: usize },
}

impl Datum {
    fn line(self) -> Option<DatumLineSegment> {
        match self {
            Datum::Line(l) => Some(l),
            _ => None,
        }
    }

    fn circle(self) -> Option<DatumCircle> {
        match self {
            Datum::Arc(_, c) | Datum::Circle(c) => Some(c),
            _ => None,
        }
    }

    fn center(self) -> Option<DatumPoint> {
        match self {
            Datum::Ellipse(e) => Some(e.center),
            _ => self.circle().map(|c| c.center),
        }
    }
}

/// Signed value of a dimension as ezpz measures it, so the user's positive
/// number keeps the sketch on the side it is on now.
fn signed(value: f64, current: f64) -> f64 {
    if current < 0.0 { -value.abs() } else { value.abs() }
}

fn line_equation(a: P2, b: P2) -> (f64, f64, f64) {
    let (ax, ay, bx, by) = (a.u, a.v, b.u, b.v);
    (ay - by, bx - ax, ax * by - bx * ay)
}

/// Solves the sketch in place. `analyse` also computes which entities are
/// still free, which is the expensive part; skip it while dragging.
///
/// The status says what the geometry is afterwards, not what the solver made of its equations:
/// see [`Sketch::broken_relations`].
pub fn solve(sketch: &mut Sketch, drag: Option<Drag>, analyse: bool) {
    let before = drag.is_some().then(|| sketch.clone());
    let mut moved = move_geometry(sketch, drag, analyse);
    let mut stands = sketch.measured();
    if let Some(before) = before
        && (moved.is_err() || disturbed(&stands, &before.measured()))
    {
        // A wish is granted unless a relation is further out than it would be without it.
        let mut without = before;
        let stayed = move_geometry(&mut without, None, analyse);
        let stood = without.measured();
        if moved.is_err() || worse(&stands, &stood) {
            (*sketch, moved, stands) = (without, stayed, stood);
        }
    }
    let broken: Vec<ConstraintId> = stands.iter().filter(|s| s.broken()).map(|s| s.id).collect();
    sketch.status = match moved {
        Err(why) => SolveStatus::Failed(why),
        Ok(()) if !broken.is_empty() => SolveStatus::OverDefined { conflicting: broken },
        Ok(()) if sketch.is_empty() => SolveStatus::Empty,
        Ok(()) if sketch.free.is_empty() => SolveStatus::FullyDefined,
        Ok(()) => SolveStatus::UnderDefined,
    };
}

/// Whether a relation is out of place that was not out by as much before. One that has nothing
/// to do with what is dragged stays as it was, however far out it is.
fn disturbed(now: &[Standing], before: &[Standing]) -> bool {
    let same = |s: &Standing| before.iter().any(|b| b.id == s.id && (b.out - s.out).abs() <= JOIN_TOLERANCE);
    now.iter().any(|s| s.misplaced() && !same(s))
}

/// Whether a relation is out of place, and further than in `other`.
fn worse(now: &[Standing], other: &[Standing]) -> bool {
    let no_further = |s: &Standing| other.iter().any(|o| o.id == s.id && s.out <= o.out + JOIN_TOLERANCE);
    now.iter().any(|s| s.misplaced() && !no_further(s))
}

/// Moves the geometry until the relations hold.
fn move_geometry(sketch: &mut Sketch, drag: Option<Drag>, analyse: bool) -> Result<(), String> {
    sketch.reconcile_patterns();
    let conditional = sketch.constraints.iter().any(|c| matches!(c.kind, ConstraintKind::Offset { join: Some(_), .. }));
    if conditional {
        // Let driving constraints change source angles before choosing the internal anchors.
        solve_inner(sketch, drag, false, &[])?;
    }
    let anchors = offset_join_anchors(sketch);
    // A spline's offset is refitted to its solved source, then solved again so what meets
    // the offset follows it. The analysis waits for that second solve.
    let refits = sketch.constraints.iter().any(|c| match c.kind {
        ConstraintKind::Offset { a, .. } => {
            sketch.entity(a).is_some_and(|e| matches!(e.kind, EntityKind::Spline { .. }))
        }
        _ => false,
    });
    solve_inner(sketch, drag, analyse && !refits, &anchors)?;
    if refits {
        sketch.refit_spline_offsets();
        solve_inner(sketch, drag, analyse, &anchors)?;
    }
    Ok(())
}

fn offset_join_anchors(sketch: &Sketch) -> Vec<ConstraintId> {
    sketch
        .constraints
        .iter()
        .filter_map(|c| {
            let ConstraintKind::Offset { a, join: Some(join), .. } = c.kind else { return None };
            let EntityKind::Line { a: start, b: end } = sketch.entity(a)?.kind else { return None };
            let EntityKind::Line { a: next_start, b: next_end } = sketch.entity(join.neighbor)?.kind else {
                return None;
            };
            ((end - start).normalized().cross((next_end - next_start).normalized()).abs() <= 1e-8).then_some(c.id)
        })
        .collect()
}

/// Entities and the relations between them that share nothing with the rest, by their places
/// in the sketch.
#[derive(Default)]
struct Group {
    entities: Vec<usize>,
    constraints: Vec<usize>,
}

/// The sketch in its connected groups. The origin never moves, so nothing is tied to anything
/// else through it.
fn groups(sketch: &Sketch) -> Vec<Group> {
    fn root(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    let places: HashMap<EntityId, usize> = sketch.entities.iter().enumerate().map(|(i, e)| (e.id, i)).collect();
    let tied = |c: &crate::Constraint| -> Vec<usize> {
        c.entities().into_iter().filter(|id| *id != ORIGIN).filter_map(|id| places.get(&id).copied()).collect()
    };
    let mut parent: Vec<usize> = (0..sketch.entities.len()).collect();
    for c in &sketch.constraints {
        let tied = tied(c);
        for pair in tied.windows(2) {
            let (a, b) = (root(&mut parent, pair[0]), root(&mut parent, pair[1]));
            parent[a.max(b)] = a.min(b);
        }
    }
    let mut groups = Vec::new();
    let mut of_root = HashMap::new();
    let mut group_of = |root: Option<usize>, groups: &mut Vec<Group>| {
        *of_root.entry(root).or_insert_with(|| {
            groups.push(Group::default());
            groups.len() - 1
        })
    };
    for (i, e) in sketch.entities.iter().enumerate() {
        if e.id != ORIGIN {
            let at = group_of(Some(root(&mut parent, i)), &mut groups);
            groups[at].entities.push(i);
        }
    }
    for (i, c) in sketch.constraints.iter().enumerate() {
        // A relation of the origin alone, or of nothing that is there, stands by itself.
        let first = tied(c).first().map(|first| root(&mut parent, *first));
        let at = group_of(first, &mut groups);
        groups[at].constraints.push(i);
    }
    if groups.is_empty() {
        groups.push(Group::default());
    }
    groups
}

/// What solving one group came to.
struct Solved {
    /// Where each point is now, and whether that is where the solver started it.
    points: Vec<(PointRef, P2, bool)>,
    /// How far out the solver leaves its equations.
    tolerance: f64,
    radii: Vec<(EntityId, f64)>,
    /// The entities that are still free, when that was asked.
    free: Vec<EntityId>,
}

/// Solves each connected group by itself and writes all of them back, or none when one fails.
/// A solve and the search for what is free so cost as much as the groups they are made of, not
/// as much as the whole sketch at once.
fn solve_inner(sketch: &mut Sketch, drag: Option<Drag>, analyse: bool, anchors: &[ConstraintId]) -> Result<(), String> {
    if sketch.is_empty() && sketch.constraints.is_empty() {
        sketch.free.clear();
        return Ok(());
    }
    // The origin never moves, and a curve projected from the part stays where the part put it.
    let held: HashSet<EntityId> =
        sketch.links.iter().flat_map(|l| l.entities.iter().copied()).chain([ORIGIN]).collect();
    let groups = groups(sketch);
    let solved = groups.iter().map(|group| solve_group(sketch, group, &held, drag, analyse, anchors));
    let solved = solved.collect::<Result<_, _>>()?;
    write_back(sketch, solved, &held, analyse);
    Ok(())
}

/// How much more a given place weighs than a relation. Nothing the solver says about what is
/// given is ever written back, so what is joined to it must not be asked to follow it anywhere.
const HELD: f64 = 1e4;

/// One group as the solver is asked about it.
struct Stated {
    vars: Vars,
    requests: Vec<ConstraintRequest>,
    attachments: Vec<spline::Attachment>,
}

/// Says every relation of the group to the solver, from where the geometry is now.
fn state(
    sketch: &Sketch,
    group: &Group,
    held: &HashSet<EntityId>,
    drag: Option<Drag>,
    anchors: &[ConstraintId],
) -> Result<Stated, String> {
    let given = |r: PointRef| if held.contains(&r.entity) { sketch.point(r) } else { None };
    let joints = Joints::new(group.constraints.iter().map(|&i| &sketch.constraints[i]), given);
    let mut vars = Vars { joints, ..Vars::default() };
    let mut datums: HashMap<EntityId, Datum> = HashMap::new();
    let mut splines = HashMap::new();
    let mut attachments = Vec::new();
    let mut requests: Vec<ConstraintRequest> = Vec::new();

    let origin = sketch.entities.iter().position(|e| e.id == ORIGIN);
    for e in origin.iter().chain(&group.entities).map(|&i| &sketch.entities[i]) {
        let d = match e.kind {
            EntityKind::Spline { .. } => {
                let Some((datum, internal)) = spline::datum(&mut vars, e) else {
                    return Err("A spline needs at least two finite points".into());
                };
                for request in internal {
                    requests.push(ConstraintRequest::highest_priority(request));
                }
                let [start, end] = datum.tangents();
                splines.insert(e.id, datum);
                Datum::Spline { start, end, last: e.point_count() - 1 }
            }
            EntityKind::Ellipse { .. } | EntityKind::EllipticArc { .. } => {
                let (datum, internal) = ellipse::datum(&mut vars, e);
                for req in internal {
                    requests.push(ConstraintRequest::highest_priority(req));
                }
                Datum::Ellipse(datum)
            }
            EntityKind::Text { ref text } => {
                text.outlines()?;
                Datum::Point(vars.point(PointRef::new(e.id, 0), text.position))
            }
            EntityKind::Point { p } => Datum::Point(vars.point(PointRef::new(e.id, 0), p)),
            EntityKind::Line { a, b } => Datum::Line(DatumLineSegment::new(
                vars.point(PointRef::new(e.id, 0), a),
                vars.point(PointRef::new(e.id, 1), b),
            )),
            EntityKind::Arc { center, start, end } => {
                let c = vars.point(PointRef::new(e.id, 0), center);
                let s = vars.point(PointRef::new(e.id, 1), start);
                let t = vars.point(PointRef::new(e.id, 2), end);
                let r = vars.radius(e.id, center.dist(start));
                // The arc's ends stay on its circle and the radius variable follows them.
                requests.push(ConstraintRequest::highest_priority(Constraint::Arc(DatumCircularArc {
                    center: c,
                    start: s,
                    end: t,
                })));
                requests.push(ConstraintRequest::highest_priority(Constraint::DistanceVar(c, s, r)));
                Datum::Arc(DatumCircularArc { center: c, start: s, end: t }, DatumCircle { center: c, radius: r })
            }
            EntityKind::Circle { center, radius } => {
                let c = vars.point(PointRef::new(e.id, 0), center);
                let r = vars.radius(e.id, radius);
                Datum::Circle(DatumCircle { center: c, radius: r })
            }
        };
        datums.insert(e.id, d);
    }
    // What is held is said once for each place, however many points are joined there.
    let mut said = HashSet::new();
    for e in origin.iter().chain(&group.entities).map(|&i| &sketch.entities[i]).filter(|e| held.contains(&e.id)) {
        let points =
            (0..e.point_count()).filter_map(|i| Some((vars.points.get(&PointRef::new(e.id, i))?, e.point(i)?)));
        let mut values: Vec<(ezpz::Id, f64)> =
            points.flat_map(|(p, at)| [(p.id_x(), at.u), (p.id_y(), at.v)]).collect();
        if let (Some(circle), Some(radius)) = (datums.get(&e.id).and_then(|d| d.circle()), e.radius()) {
            values.push((circle.radius.id, radius));
        }
        for (var, value) in values.into_iter().filter(|(var, _)| said.insert(*var)) {
            requests.push(ConstraintRequest::highest_priority(Constraint::Fixed(var, value)).with_weight(HELD));
        }
    }

    let pt = |vars: &Vars, r: PointRef| vars.points.get(&r).copied();
    let mut pattern_axes = patterns::Axes::new();
    for c in group.constraints.iter().map(|&i| &sketch.constraints[i]) {
        let mut reqs: Vec<Constraint> = Vec::new();
        match c.kind {
            // Joined points are one point to the solver already.
            ConstraintKind::Reference { .. } | ConstraintKind::Coincident { .. } => {}
            ConstraintKind::PointOn { point, entity } => {
                if sketch.entity(entity).is_some_and(|e| matches!(e.kind, EntityKind::Text { .. })) {
                    return Err("Point-on-text outlines is not supported; constrain the baseline point instead".into());
                }
                if let (Some(p), Some(d)) = (pt(&vars, point), datums.get(&entity)) {
                    match d {
                        Datum::Line(l) => reqs.push(Constraint::PointLineDistance(p, *l, 0.0)),
                        Datum::Arc(_, circle) | Datum::Circle(circle) => {
                            reqs.push(Constraint::DistanceVar(circle.center, p, circle.radius))
                        }
                        Datum::Ellipse(datum) => {
                            if let Some(at) = sketch.point(point) {
                                reqs.extend(datum.point_on(&mut vars, p, at));
                            }
                        }
                        Datum::Spline { .. } => {
                            if let Some(at) = drag
                                .filter(|drag| drag.point == point)
                                .map(|drag| drag.to)
                                .or_else(|| sketch.point(point))
                            {
                                let mut attachment = splines[&entity].point_on(&mut vars, p, at, &mut reqs);
                                attachment.offset_requests(requests.len());
                                attachments.push(attachment);
                            }
                        }
                        Datum::Point(q) => reqs.push(Constraint::PointsCoincident(p, *q)),
                    }
                }
            }
            ConstraintKind::Horizontal { target } | ConstraintKind::Vertical { target } => {
                let seg = match target {
                    Align::Line(l) => datums.get(&l).and_then(|d| d.line()),
                    Align::Points(a, b) => match (pt(&vars, a), pt(&vars, b)) {
                        (Some(p), Some(q)) => Some(DatumLineSegment::new(p, q)),
                        _ => None,
                    },
                };
                if let Some(seg) = seg {
                    reqs.push(if matches!(c.kind, ConstraintKind::Horizontal { .. }) {
                        Constraint::Horizontal(seg)
                    } else {
                        Constraint::Vertical(seg)
                    });
                }
            }
            ConstraintKind::Parallel { a, b } | ConstraintKind::Perpendicular { a, b } => {
                if let (Some(l0), Some(l1)) =
                    (datums.get(&a).and_then(|d| d.line()), datums.get(&b).and_then(|d| d.line()))
                {
                    let kind = if matches!(c.kind, ConstraintKind::Parallel { .. }) {
                        AngleKind::Parallel
                    } else {
                        AngleKind::Perpendicular
                    };
                    reqs.push(Constraint::LinesAtAngle(l0, l1, kind));
                }
            }
            ConstraintKind::Tangent { a, b } => {
                let spline_target = |id| sketch.entity(id).is_some_and(|e| matches!(e.kind, EntityKind::Spline { .. }));
                if (spline_target(a) || spline_target(b)) && !crate::relations::tangent_supported(sketch, a, b) {
                    return Err("Spline tangency requires joined endpoints on lines, arcs or splines".into());
                }
                if let Some(r) = tangent(sketch, &vars.joints, &datums, a, b) {
                    reqs.push(r);
                }
            }
            ConstraintKind::Equal { a, b } => match (datums.get(&a), datums.get(&b)) {
                (Some(Datum::Ellipse(a)), Some(Datum::Ellipse(b))) => {
                    reqs.push(Constraint::LinesEqualLength(a.first, b.first));
                    reqs.push(Constraint::LinesEqualLength(a.second, b.second));
                }
                (Some(Datum::Line(l0)), Some(Datum::Line(l1))) => reqs.push(Constraint::LinesEqualLength(*l0, *l1)),
                (Some(x), Some(y)) => {
                    if let (Some(c0), Some(c1)) = (x.circle(), y.circle()) {
                        reqs.push(Constraint::ScalarEqual(c0.radius.id, c1.radius.id));
                    }
                }
                _ => {}
            },
            ConstraintKind::Midpoint { point, line } => {
                if let (Some(p), Some(l)) = (pt(&vars, point), datums.get(&line).and_then(|d| d.line())) {
                    reqs.push(Constraint::Midpoint(l, p));
                }
            }
            ConstraintKind::Concentric { a, b } => {
                if let (Some(p), Some(q)) =
                    (datums.get(&a).and_then(|d| d.center()), datums.get(&b).and_then(|d| d.center()))
                {
                    reqs.push(Constraint::PointsCoincident(p, q));
                }
            }
            ConstraintKind::Symmetric { a, b, axis } => {
                if let (Some(p), Some(q), Some(line)) =
                    (pt(&vars, a), pt(&vars, b), datums.get(&axis).and_then(|d| d.line()))
                {
                    reqs.push(Constraint::Symmetric(line, p, q));
                }
            }
            ConstraintKind::PatternTransform { a, b, .. } => {
                if let (Some(source), Some(target)) = (sketch.entity(a), sketch.entity(b)) {
                    reqs.extend(patterns::requirements(&mut vars, &mut pattern_axes, source, target, &c.kind));
                }
            }
            ConstraintKind::FixEntity { entity, ref at } => {
                let snapshot = Entity { id: entity, kind: at.clone(), construction: false };
                for index in 0..snapshot.point_count() {
                    if let (Some(p), Some(at)) = (pt(&vars, PointRef::new(entity, index)), snapshot.point(index)) {
                        reqs.push(Constraint::Fixed(p.id_x(), at.u));
                        reqs.push(Constraint::Fixed(p.id_y(), at.v));
                    }
                }
                if let EntityKind::Circle { radius, .. } = at
                    && let Some(circle) = datums.get(&entity).and_then(|d| d.circle())
                {
                    reqs.push(Constraint::Fixed(circle.radius.id, *radius));
                }
            }
            ConstraintKind::Offset { a, b, distance, reverse, opposite, ends, join, .. } => {
                let distance = distance * if reverse { -1.0 } else { 1.0 } * if opposite { -1.0 } else { 1.0 };
                // A spline's offset is refitted after the solve (see [`Sketch::refit_spline_offsets`]):
                // the solver holds it where it is.
                if let (Some(source), Some(target)) = (sketch.entity(a), sketch.entity(b))
                    && matches!(source.kind, EntityKind::Spline { .. })
                {
                    for index in 0..target.point_count() {
                        if let (Some(p), Some(at)) = (pt(&vars, PointRef::new(b, index)), target.point(index)) {
                            reqs.push(Constraint::Fixed(p.id_x(), at.u));
                            reqs.push(Constraint::Fixed(p.id_y(), at.v));
                        }
                    }
                } else if let (Some(first), Some(second)) = (datums.get(&a).copied(), datums.get(&b).copied()) {
                    if let (Some(source), Some(_)) = (first.line(), second.line()) {
                        for index in 0..2 {
                            if let Some(point) = pt(&vars, PointRef::new(b, index)) {
                                reqs.push(Constraint::PointLineDistance(point, source, distance));
                            }
                        }
                        let internal = join.filter(|_| anchors.contains(&c.id)).map(|j| (j.source, j.target));
                        for (from, to) in ends.into_iter().flatten().chain(internal) {
                            if let (Some(p), Some(q)) = (pt(&vars, from), pt(&vars, to)) {
                                reqs.push(Constraint::LinesAtAngle(
                                    source,
                                    DatumLineSegment::new(p, q),
                                    AngleKind::Perpendicular,
                                ));
                            }
                        }
                    } else if let (Some(source), Some(target)) = (first.circle(), second.circle()) {
                        let nought = vars.nought(&mut reqs);
                        reqs.push(Constraint::PointsCoincident(source.center, target.center));
                        let mut scalars = Vec::new();
                        for circle in [source, target] {
                            let point = DatumPoint::new_xy(circle.radius.id, nought);
                            // Radius differences must not produce negative radii hidden by writeback's abs().
                            reqs.push(Constraint::DistanceVar(
                                DatumPoint::new_xy(nought, nought),
                                point,
                                circle.radius,
                            ));
                            scalars.push(point);
                        }
                        reqs.push(Constraint::HorizontalDistance(scalars[1], scalars[0], -distance));
                        for (from, to) in ends.into_iter().flatten() {
                            if let (Some(p), Some(q)) = (pt(&vars, from), pt(&vars, to)) {
                                reqs.push(Constraint::PointLineDistance(
                                    q,
                                    DatumLineSegment::new(source.center, p),
                                    0.0,
                                ));
                            }
                        }
                    }
                }
            }
            ConstraintKind::OffsetCap { cap, a, b, .. } => {
                if let (Some(p), Some(q), Some(entity)) = (pt(&vars, a), pt(&vars, b), sketch.entity(cap)) {
                    let arc = entity.is_curve();
                    let start = pt(&vars, PointRef::new(cap, usize::from(arc)));
                    let end = pt(&vars, PointRef::new(cap, 1 + usize::from(arc)));
                    if let (Some(start), Some(end)) = (start, end) {
                        reqs.push(Constraint::PointsCoincident(start, p));
                        reqs.push(Constraint::PointsCoincident(end, q));
                    }
                    if arc && let Some(center) = pt(&vars, PointRef::new(cap, 0)) {
                        reqs.push(Constraint::Midpoint(DatumLineSegment::new(p, q), center));
                    }
                }
            }
            ConstraintKind::Fix { point, at } => {
                if let Some(p) = pt(&vars, point) {
                    reqs.push(Constraint::Fixed(p.id_x(), at.u));
                    reqs.push(Constraint::Fixed(p.id_y(), at.v));
                }
            }
            ConstraintKind::Distance { a, b, kind, value, .. } => {
                if let (Some(p), Some(q), Some(pa), Some(pb)) =
                    (pt(&vars, a), pt(&vars, b), sketch.point(a), sketch.point(b))
                {
                    reqs.push(match kind {
                        DistanceKind::Aligned => Constraint::Distance(p, q, value.abs()),
                        DistanceKind::Horizontal => Constraint::HorizontalDistance(p, q, signed(value, pa.u - pb.u)),
                        DistanceKind::Vertical => Constraint::VerticalDistance(p, q, signed(value, pa.v - pb.v)),
                    });
                }
            }
            ConstraintKind::PointLineDistance { point, line, value, .. } => {
                if let (Some(p), Some(l), Some(pp), Some(le)) = (
                    pt(&vars, point),
                    datums.get(&line).and_then(|d| d.line()),
                    sketch.point(point),
                    sketch.entity(line),
                ) && let EntityKind::Line { a, b } = le.kind
                {
                    let (ea, eb, ec) = line_equation(a, b);
                    let side = ea * pp.u + eb * pp.v + ec;
                    reqs.push(Constraint::PointLineDistance(p, l, signed(value, side)));
                }
            }
            ConstraintKind::Angle { a, b, value, .. } => {
                if let (Some(l0), Some(l1)) =
                    (datums.get(&a).and_then(|d| d.line()), datums.get(&b).and_then(|d| d.line()))
                {
                    reqs.push(Constraint::LinesAtAngle(l0, l1, AngleKind::Other(Angle::from_degrees(value))));
                }
            }
            ConstraintKind::Radius { entity, value, diameter, .. } => {
                if let Some(circle) = datums.get(&entity).and_then(|d| d.circle()) {
                    let r = if diameter { value / 2.0 } else { value };
                    reqs.push(Constraint::Fixed(circle.radius.id, r.abs()));
                }
            }
        }
        for r in reqs {
            requests.push(ConstraintRequest::highest_priority(r));
        }
    }
    Ok(Stated { vars, requests, attachments })
}

fn solve_group(
    sketch: &Sketch,
    group: &Group,
    held: &HashSet<EntityId>,
    drag: Option<Drag>,
    analyse: bool,
    anchors: &[ConstraintId],
) -> Result<Solved, String> {
    let mut stated = state(sketch, group, held, drag, anchors)?;
    let shapes = Shape::all(sketch, group, &stated.vars);
    let mut directions = Directions::of(&stated.vars, &stated.requests, &shapes);
    if let Some(laid) = directions.laid_out(sketch, group, held, &stated, shapes) {
        stated = state(&laid, group, held, drag, anchors)?;
        let shapes = Shape::all(&laid, group, &stated.vars);
        directions = Directions::of(&stated.vars, &stated.requests, &shapes);
    }
    let Stated { mut vars, mut requests, mut attachments } = stated;
    let given = |vars: &Vars, r: PointRef| {
        held.contains(&r.entity) || vars.joints.of(r).and_then(|j| vars.joints.held(j)).is_some()
    };
    let plain_values = vars.guesses.len();
    let plain = directions.give(&mut vars, &mut requests);
    let geometric_request_count = requests.len();
    if let Some(d) = drag
        && let Some(p) = vars.points.get(&d.point)
        && !given(&vars, d.point)
    {
        // [`solve`] undoes a wish that breaks a relation. A point on a spline would first be
        // tried on every span of it, so there the relations are met before the wish is looked at.
        let priority = u32::from(!attachments.is_empty());
        requests.push(ConstraintRequest::new(Constraint::Fixed(p.id_x(), d.to.u), priority));
        requests.push(ConstraintRequest::new(Constraint::Fixed(p.id_y(), d.to.v), priority));
    }

    // ezpz's default stops once every residual is below 1e-8, which leaves coordinates a
    // few nanometres off. A tighter tolerance costs one or two more iterations and lands
    // dimensioned corners within 1e-9. Some metres from the origin the coordinates themselves
    // are no finer than that, and it would go on until its steps ran out.
    let furthest = vars.guesses.iter().map(|(_, value)| value.abs()).fold(0.0, f64::max);
    let tolerance = 1e-11_f64.max(furthest * f64::EPSILON * 16.0);
    let config = Config::default()
        .with_max_iterations(60)
        .with_convergence_tolerance(tolerance)
        .with_step_tolerance(1e-12_f64.max(furthest * f64::EPSILON));
    let guesses = vars.guesses.clone();
    let outcome = if attachments.is_empty() {
        ezpz::solve(&requests, guesses, config).map_err(|e| e.error.to_string())?
    } else {
        spline::finite_solve(&mut requests, guesses, &mut attachments, geometric_request_count, config)?
    };

    let values = outcome.final_values();
    if values.iter().any(|v| !v.is_finite()) {
        return Err("the solver returned non-finite values".into());
    }
    let mut free = Vec::new();
    if analyse {
        // What can still move is asked of the relations as they were, where the solve ended. The
        // arms move only as their lines do, so they would add to the cost and not to the answer.
        plain.restore(&mut requests);
        let there = numbered(&values[..plain_values]);
        let result =
            ezpz::solve_analysis(&requests, there, config.with_max_iterations(0)).map_err(|e| e.error.to_string())?;
        let under = result.analysis.into_underconstrained();
        for (r, p) in &vars.points {
            if under.contains(&p.id_x()) || under.contains(&p.id_y()) {
                free.push(r.entity);
            }
        }
        for (e, d) in &vars.radii {
            if under.contains(&d.id) {
                free.push(*e);
            }
        }
    }
    // What is joined to something held is where that is, to the last digit.
    let place = |(r, p): (&PointRef, &DatumPoint)| {
        let [start, end] = [direction::at(&vars, *p), P2::new(values[p.id_x() as usize], values[p.id_y() as usize])];
        let held = vars.joints.of(*r).and_then(|joint| vars.joints.held(joint));
        (*r, held.unwrap_or(end), held.is_some() || start == end)
    };
    let points = vars.points.iter().map(place).collect();
    let radii = vars.radii.iter().map(|(e, d)| (*e, values[d.id as usize].abs())).collect();
    Ok(Solved { points, tolerance, radii, free })
}

/// Values with the ids they have, which count up from nought.
fn numbered(values: &[f64]) -> Vec<(ezpz::Id, f64)> {
    values.iter().enumerate().map(|(i, value)| (i as ezpz::Id, *value)).collect()
}

fn write_back(sketch: &mut Sketch, solved: Vec<Solved>, held: &HashSet<EntityId>, analyse: bool) {
    let places: HashMap<EntityId, usize> = sketch.entities.iter().enumerate().map(|(i, e)| (e.id, i)).collect();
    let place = |id: &EntityId| if held.contains(id) { None } else { places.get(id).copied() };
    let mut moved = HashSet::new();
    for part in &solved {
        for (r, at, stayed) in &part.points {
            let Some(place) = place(&r.entity) else { continue };
            let e = &mut sketch.entities[place];
            // Points joined to within what the solver asks for keep the digits they have. A sketch
            // that needs no solving is then the same afterwards, and so is the part made from it.
            if *stayed && e.point(r.index).is_some_and(|drawn| drawn.dist(*at) <= part.tolerance) {
                continue;
            }
            e.set_point(r.index, *at);
            moved.insert(place);
        }
        for (id, at) in &part.radii {
            if let Some(place) = place(id)
                && let EntityKind::Circle { radius, .. } = &mut sketch.entities[place].kind
            {
                *radius = *at;
            }
        }
    }
    // Keep arc ends exactly on their circle whatever the residual was. Ends already the
    // same distance from the centre stay as they are: rescaling a unit direction would
    // move an exact end such as (-6, -8) to -6.000000000000001.
    for (_, e) in sketch.entities.iter_mut().enumerate().filter(|(place, _)| moved.contains(place)) {
        if let EntityKind::Arc { center, start, end } = &mut e.kind {
            let (to_start, to_end) = (center.dist(*start), center.dist(*end));
            let r = (to_start + to_end) / 2.0;
            if r > 1e-9 && to_start != to_end {
                *start = center.add(start.sub(*center).normalized().scale(r));
                *end = center.add(end.sub(*center).normalized().scale(r));
            }
        }
    }

    for (_, e) in sketch.entities.iter_mut().enumerate().filter(|(place, _)| moved.contains(place)) {
        if let Some(geometry) = crate::ellipse::Ellipse::of(&e.kind) {
            let perpendicular = geometry.axis().perp().normalized();
            let length =
                geometry.center.dist(geometry.minor).copysign((geometry.minor - geometry.center).dot(perpendicular));
            let minor = geometry.center + perpendicular.scale(length);
            e.set_point(2, minor);
            let geometry = crate::ellipse::Ellipse::of(&e.kind).unwrap();
            if let EntityKind::EllipticArc { start, end, .. } = e.kind {
                e.set_point(3, geometry.at(geometry.parameter(start)));
                e.set_point(4, geometry.at(geometry.parameter(end)));
            }
        }
    }

    if analyse {
        let mut free: Vec<EntityId> = solved.into_iter().flat_map(|part| part.free).collect();
        free.sort_unstable();
        free.dedup();
        sketch.free = free;
    }
}

/// Tangency between a line and a curve, or two curves. At a shared end the
/// relation is the exact one: the line is perpendicular to the radius there, and
/// two arcs have parallel radii. ezpz's distance form has a zero derivative along
/// the circle at the touching point, so a shared end could slide without the
/// solver noticing. Elsewhere it is ezpz's distance form.
fn tangent(
    sketch: &Sketch,
    joints: &Joints,
    datums: &HashMap<EntityId, Datum>,
    a: EntityId,
    b: EntityId,
) -> Option<Constraint> {
    let (da, db) = (*datums.get(&a)?, *datums.get(&b)?);
    let shared = joints.shared(sketch.entity(a)?, sketch.entity(b)?);
    if matches!(da, Datum::Spline { .. }) || matches!(db, Datum::Spline { .. }) {
        let (pa, pb) = shared?;
        let direction = |datum: Datum, point: PointRef| match datum {
            Datum::Spline { start, .. } if point.index == 0 => Some((start, false)),
            Datum::Spline { end, last, .. } if point.index == last => Some((end, false)),
            Datum::Line(line) => Some((line, false)),
            other => other
                .circle()
                .and_then(|circle| curve_point(datums, point).map(|p| (DatumLineSegment::new(circle.center, p), true))),
        };
        let (first, circular_a) = direction(da, pa)?;
        let (second, circular_b) = direction(db, pb)?;
        return Some(Constraint::LinesAtAngle(
            first,
            second,
            if circular_a != circular_b { AngleKind::Perpendicular } else { AngleKind::Parallel },
        ));
    }
    match (da, db) {
        (Datum::Line(l), other) | (other, Datum::Line(l)) if other.circle().is_some() => {
            let circle = other.circle()?;
            if let Some((pa, pb)) = shared {
                let on_curve = if matches!(da, Datum::Line(_)) { pb } else { pa };
                let p = curve_point(datums, on_curve)?;
                return Some(Constraint::LinesAtAngle(
                    l,
                    DatumLineSegment::new(circle.center, p),
                    AngleKind::Perpendicular,
                ));
            }
            Some(Constraint::LineTangentToCircle(l, circle, LineSide::Undefined))
        }
        (x, y) => {
            let (cx, cy) = (x.circle()?, y.circle()?);
            if let Some((pa, _)) = shared {
                let p = curve_point(datums, pa)?;
                return Some(Constraint::LinesAtAngle(
                    DatumLineSegment::new(cx.center, p),
                    DatumLineSegment::new(cy.center, p),
                    AngleKind::Parallel,
                ));
            }
            Some(Constraint::CircleTangentToCircle(cx, cy, CircleSide::Undefined))
        }
    }
}

fn curve_point(datums: &HashMap<EntityId, Datum>, r: PointRef) -> Option<DatumPoint> {
    match datums.get(&r.entity)? {
        Datum::Arc(arc, _) => match r.index {
            1 => Some(arc.start),
            2 => Some(arc.end),
            _ => Some(arc.center),
        },
        Datum::Line(l) => Some(if r.index == 0 { l.p0 } else { l.p1 }),
        Datum::Point(p) => Some(*p),
        Datum::Circle(c) => Some(c.center),
        Datum::Spline { start, .. } if r.index == 0 => Some(start.p0),
        Datum::Spline { end, last, .. } if r.index == *last => Some(end.p1),
        Datum::Spline { .. } | Datum::Ellipse(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rectangle(s: &mut Sketch, w: f64, h: f64) -> [EntityId; 4] {
        let c = [P2::new(0.0, 0.0), P2::new(w, 0.0), P2::new(w, h), P2::new(0.0, h)];
        let ids: Vec<EntityId> =
            (0..4).map(|i| s.add(EntityKind::Line { a: c[i], b: c[(i + 1) % 4] }, false)).collect();
        for i in 0..4 {
            s.constrain(ConstraintKind::Coincident {
                a: PointRef::new(ids[i], 1),
                b: PointRef::new(ids[(i + 1) % 4], 0),
            });
        }
        s.constrain(ConstraintKind::Horizontal { target: Align::Line(ids[0]) });
        s.constrain(ConstraintKind::Horizontal { target: Align::Line(ids[2]) });
        s.constrain(ConstraintKind::Vertical { target: Align::Line(ids[1]) });
        s.constrain(ConstraintKind::Vertical { target: Align::Line(ids[3]) });
        [ids[0], ids[1], ids[2], ids[3]]
    }

    #[test]
    fn a_dimensioned_rectangle_on_the_origin_is_fully_defined() {
        let mut s = Sketch::new();
        let ids = rectangle(&mut s, 50.0, 30.0);
        solve(&mut s, None, true);
        assert_eq!(s.status, SolveStatus::UnderDefined);
        s.constrain(ConstraintKind::Coincident { a: PointRef::new(ids[0], 0), b: PointRef::ORIGIN });
        s.constrain(ConstraintKind::Distance {
            a: PointRef::new(ids[0], 0),
            b: PointRef::new(ids[0], 1),
            kind: DistanceKind::Horizontal,
            value: 120.0,
            label: P2::ZERO,
        });
        s.constrain(ConstraintKind::Distance {
            a: PointRef::new(ids[1], 0),
            b: PointRef::new(ids[1], 1),
            kind: DistanceKind::Vertical,
            value: 90.0,
            label: P2::ZERO,
        });
        solve(&mut s, None, true);
        assert_eq!(s.status, SolveStatus::FullyDefined, "{:?}", s.free);
        let far = s.point(PointRef::new(ids[2], 0)).unwrap();
        assert!((far.u - 120.0).abs() < 1e-6 && (far.v - 90.0).abs() < 1e-6, "{far:?}");
    }

    #[test]
    fn conflicting_dimensions_are_reported() {
        let mut s = Sketch::new();
        let ids = rectangle(&mut s, 50.0, 30.0);
        s.constrain(ConstraintKind::Coincident { a: PointRef::new(ids[0], 0), b: PointRef::ORIGIN });
        let d1 = s.constrain(ConstraintKind::Distance {
            a: PointRef::new(ids[0], 0),
            b: PointRef::new(ids[0], 1),
            kind: DistanceKind::Aligned,
            value: 50.0,
            label: P2::ZERO,
        });
        let d2 = s.constrain(ConstraintKind::Distance {
            a: PointRef::new(ids[2], 0),
            b: PointRef::new(ids[2], 1),
            kind: DistanceKind::Aligned,
            value: 70.0,
            label: P2::ZERO,
        });
        solve(&mut s, None, true);
        match &s.status {
            SolveStatus::OverDefined { conflicting } => {
                assert!(conflicting.contains(&d1) || conflicting.contains(&d2), "{conflicting:?}")
            }
            other => panic!("expected over defined, got {other:?}"),
        }
    }

    #[test]
    fn a_slot_keeps_its_tangent_ends_while_dragged() {
        let mut s = Sketch::new();
        let (c0, c1, r) = (P2::new(0.0, 0.0), P2::new(40.0, 0.0), 6.0);
        let top = s.add(EntityKind::Line { a: P2::new(0.0, r), b: P2::new(40.0, r) }, false);
        let bottom = s.add(EntityKind::Line { a: P2::new(40.0, -r), b: P2::new(0.0, -r) }, false);
        // Arcs are counter-clockwise: the right cap runs from -v to +v through +u.
        let right = s.add(EntityKind::Arc { center: c1, start: P2::new(40.0, -r), end: P2::new(40.0, r) }, false);
        let left = s.add(EntityKind::Arc { center: c0, start: P2::new(0.0, r), end: P2::new(0.0, -r) }, false);
        for (a, b) in [
            (PointRef::new(top, 1), PointRef::new(right, 2)),
            (PointRef::new(right, 1), PointRef::new(bottom, 0)),
            (PointRef::new(bottom, 1), PointRef::new(left, 2)),
            (PointRef::new(left, 1), PointRef::new(top, 0)),
        ] {
            s.constrain(ConstraintKind::Coincident { a, b });
        }
        s.constrain(ConstraintKind::Tangent { a: top, b: right });
        s.constrain(ConstraintKind::Tangent { a: bottom, b: right });
        s.constrain(ConstraintKind::Tangent { a: top, b: left });
        s.constrain(ConstraintKind::Tangent { a: bottom, b: left });
        s.constrain(ConstraintKind::Equal { a: left, b: right });
        solve(&mut s, None, true);
        assert!(matches!(s.status, SolveStatus::UnderDefined), "{:?}", s.status);
        solve(&mut s, Some(Drag { point: PointRef::new(right, 0), to: P2::new(60.0, 5.0) }), false);
        let c = s.point(PointRef::new(right, 0)).unwrap();
        assert!((c.u - 60.0).abs() < 1e-3 && (c.v - 5.0).abs() < 1e-3, "{c:?}");
        // Nothing fixes the radius, but the two caps stay equal and the ends stay joined.
        let (er, el) = (s.entity(right).unwrap(), s.entity(left).unwrap());
        assert!((er.radius().unwrap() - el.radius().unwrap()).abs() < 1e-6);
        assert!((er.radius().unwrap() - r).abs() < 0.5, "{}", er.radius().unwrap());
        let gap = s.point(PointRef::new(top, 1)).unwrap().dist(s.point(PointRef::new(right, 2)).unwrap());
        assert!(gap < 1e-6, "gap {gap}");
    }
}

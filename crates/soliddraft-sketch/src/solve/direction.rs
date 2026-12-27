//! Lines with a direction of their own.
//!
//! A segment given by its two ends has no direction once they meet, and every equation on its
//! direction (level, parallel, at an angle, a distance beside it, a mirror across it) weakens as
//! it shortens and says nothing at all at no length. To the solver that is a way out: it can
//! meet them all by letting the line come to nothing. So a line whose direction matters is
//! solved the way constraint solvers since Bouma, Fudos, Hoffmann, Cai and Paige ("Geometric
//! constraint solver", Computer-Aided Design 27(6), 1995) hold one: as an unbounded line with a
//! direction of length one, on which its ends lie. ezpz has only points, so the direction is an
//! arm: a point that stays a fixed length from the line's start. The line's other end lies
//! along the arm, and all that is said of the line's direction is said of the arm, which no
//! step of the solver can shorten.

use super::*;

/// The shortest arm, mm. A line drawn shorter than this still turns as easily as one this long.
/// An arm reaches as far as anything that is measured beside its line, and as far as it is to be
/// from it. Turning the line then
/// moves such a point no further than it moves the arm's end, so to the solver a turn costs what
/// a shift costs. On a shorter arm it would swing a short line about to meet a distance far from
/// it, where moving the line is the way.
const SHORTEST_ARM: f64 = 1.0;

/// The sketch with each line that is to be level or upright, and is nearer to being the other,
/// turned about its middle at the length it has. Nothing when there is none.
///
/// The solver moves the ends as little as it can. That is right for a small turn, but the
/// shortest way to make a level line upright is to bring its ends together.
pub(super) fn turned(sketch: &Sketch) -> Option<Sketch> {
    let mut turned: Option<Sketch> = None;
    for c in &sketch.constraints {
        let (id, level) = match c.kind {
            ConstraintKind::Horizontal { target: Align::Line(id) } => (id, true),
            ConstraintKind::Vertical { target: Align::Line(id) } => (id, false),
            _ => continue,
        };
        let line = turned.as_ref().unwrap_or(sketch).entity(id);
        let Some(&Entity { kind: EntityKind::Line { a, b }, .. }) = line else { continue };
        let run = b - a;
        let (along, across) = if level { (run.u, run.v) } else { (run.v, run.u) };
        if along.abs() >= across.abs() {
            continue;
        }
        let half = (run.len() / 2.0).copysign(along);
        let half = if level { P2::new(half, 0.0) } else { P2::new(0.0, half) };
        let middle = a.mid(b);
        if let Some(e) = turned.get_or_insert_with(|| sketch.clone()).entity_mut(id) {
            e.kind = EntityKind::Line { a: middle - half, b: middle + half };
        }
    }
    turned
}

/// Says of an arm what the requests say of a line's direction, and adds what ties each line to
/// its arm.
pub(super) fn give(vars: &mut Vars, requests: &mut Vec<ConstraintRequest>) -> Plain {
    let mut plain = Plain { count: requests.len(), said: Vec::new() };
    let mut arms = Arms::default();
    arms.held.extend(requests.iter().filter_map(|r| match *r.constraint() {
        Constraint::Fixed(id, value) => Some((id, value)),
        _ => None,
    }));
    for request in requests.iter() {
        match *request.constraint() {
            Constraint::PointLineDistance(p, line, distance) => arms.reach(vars, line, p, distance),
            Constraint::LineTangentToCircle(line, circle, _) => {
                let radius = arms.held.get(&circle.radius.id).copied().unwrap_or_default();
                arms.reach(vars, line, circle.center, radius);
            }
            Constraint::Symmetric(axis, p, q) => {
                arms.reach(vars, axis, p, 0.0);
                arms.reach(vars, axis, q, 0.0);
            }
            _ => {}
        }
    }
    for (place, request) in requests.iter_mut().enumerate() {
        let said = match *request.constraint() {
            Constraint::LinesAtAngle(a, b, angle) => {
                Constraint::LinesAtAngle(arms.of(vars, a), arms.of(vars, b), angle)
            }
            Constraint::PointLineDistance(p, line, distance) => {
                Constraint::PointLineDistance(p, arms.of(vars, line), distance)
            }
            Constraint::LineTangentToCircle(line, circle, side) => {
                Constraint::LineTangentToCircle(arms.of(vars, line), circle, side)
            }
            Constraint::Symmetric(axis, p, q) => Constraint::Symmetric(arms.of(vars, axis), p, q),
            _ => continue,
        };
        plain.said.push((place, *request.constraint()));
        *request = ConstraintRequest::highest_priority(said);
    }
    // A level or upright line without an arm is already exact in its ends alone, and has no
    // other direction to lose. One with an arm says it of the arm, or its ends could meet to
    // leave the arm at a slope.
    for (place, request) in requests.iter_mut().enumerate() {
        let said = match *request.constraint() {
            Constraint::Horizontal(line) => arms.given(line).map(Constraint::Horizontal),
            Constraint::Vertical(line) => arms.given(line).map(Constraint::Vertical),
            _ => None,
        };
        if let Some(said) = said {
            plain.said.push((place, *request.constraint()));
            *request = ConstraintRequest::highest_priority(said);
        }
    }
    requests.extend(arms.ties.into_iter().map(ConstraintRequest::highest_priority));
    plain
}

/// The requests as they were before the arms.
pub(super) struct Plain {
    count: usize,
    /// What was said of a line that is now said of its arm, by its place.
    said: Vec<(usize, Constraint)>,
}

impl Plain {
    pub(super) fn restore(self, requests: &mut Vec<ConstraintRequest>) {
        requests.truncate(self.count);
        for (place, said) in self.said {
            requests[place] = ConstraintRequest::highest_priority(said);
        }
    }
}

#[derive(Default)]
struct Arms {
    /// The arm of each line that has one, by its start and end.
    of_line: HashMap<(EndIds, EndIds), DatumLineSegment>,
    /// How far from each line's start the points measured beside it are, or are to be.
    reaches: HashMap<(EndIds, EndIds), f64>,
    /// Coordinates and radii that are given, and what they are.
    held: HashMap<ezpz::Id, f64>,
    ties: Vec<Constraint>,
}

type EndIds = (ezpz::Id, ezpz::Id);

fn ends(line: DatumLineSegment) -> (EndIds, EndIds) {
    ((line.p0.id_x(), line.p0.id_y()), (line.p1.id_x(), line.p1.id_y()))
}

/// Where a point starts. Ids count up from nought, so each is also the place of its first value.
fn at(vars: &Vars, p: DatumPoint) -> P2 {
    P2::new(vars.guesses[p.id_x() as usize].1, vars.guesses[p.id_y() as usize].1)
}

impl Arms {
    /// Notes that `p` is measured beside `line` and is to be `distance` from it.
    fn reach(&mut self, vars: &Vars, line: DatumLineSegment, p: DatumPoint, distance: f64) {
        let reach = self.reaches.entry(ends(line)).or_default();
        *reach = reach.max(at(vars, line.p0).dist(at(vars, p))).max(distance.abs());
    }

    /// The arm of `line`, made when it has none. A line held at both ends keeps its direction.
    fn of(&mut self, vars: &mut Vars, line: DatumLineSegment) -> DatumLineSegment {
        let (start, end) = ends(line);
        if [start.0, start.1, end.0, end.1].iter().all(|id| self.held.contains_key(id)) {
            return line;
        }
        if let Some(arm) = self.of_line.get(&(start, end)) {
            return *arm;
        }
        let (from, to) = (at(vars, line.p0), at(vars, line.p1));
        let reach = self.reaches.get(&(start, end)).copied().unwrap_or_default();
        let length = from.dist(to).max(reach).max(SHORTEST_ARM);
        let tip_at = from + (to - from).normalized().scale(length);
        let tip = DatumPoint::new(&mut vars.ids);
        vars.guesses.extend([(tip.id_x(), tip_at.u), (tip.id_y(), tip_at.v)]);
        let arm = DatumLineSegment::new(line.p0, tip);
        self.ties.push(Constraint::Distance(line.p0, tip, length));
        self.ties.push(Constraint::PointLineDistance(line.p1, arm, 0.0));
        self.of_line.insert((start, end), arm);
        arm
    }

    /// The arm of `line`, or of the same line named from its other end, when it has one.
    fn given(&self, line: DatumLineSegment) -> Option<DatumLineSegment> {
        let (start, end) = ends(line);
        self.of_line.get(&(start, end)).or_else(|| self.of_line.get(&(end, start))).copied()
    }
}

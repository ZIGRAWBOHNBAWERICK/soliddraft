//! Lines with a direction of their own.
//!
//! A segment given by its two ends has no direction once they meet, and every equation on its
//! direction (level, parallel, at an angle, a distance beside it, a mirror across it) weakens as
//! it shortens and says nothing at all at no length. To the solver that is a way out: it can
//! meet them all by letting the line come to nothing. And a large turn is work it does badly,
//! because the straight way for the ends of a level line to an upright one leads through each
//! other. So directions are dealt with before positions, in three steps:
//!
//! 1. The relations between directions are put together. Lines with known angles between them
//!    turn as one, the way constraint solvers since Bouma, Fudos, Hoffmann, Cai and Paige
//!    ("Geometric constraint solver", Computer-Aided Design 27(6), 1995) take a line's direction
//!    apart from its place. A set of them that includes level, upright or a held line has no
//!    turn left at all. A relation that contradicts those before it cannot be met by any lines,
//!    so it is left out of the solve, and is found broken when the result is measured.
//! 2. What does not lie the way its relations ask is turned there at its own length, and the
//!    joints are closed again by moving things with as little change to their lengths and slopes
//!    as possible: the two steps of Sorkine and Alexa ("As-rigid-as-possible surface modeling",
//!    Symposium on Geometry Processing, 2007), taken once. The second is a linear system.
//! 3. The solver starts from there. Each set that can still turn has one direction for it to
//!    find, held by an arm: a point that stays a fixed length from the start of a line, so that
//!    no step can shorten it. What is said of the direction of a line is said of the arm.

use super::*;
use crate::profile::JOIN_TOLERANCE;

/// The shortest arm, mm: ten times the length below which ezpz finds no direction in a segment.
///
/// An arm is as long as its line, and reaches as far as anything measured beside the line is, or
/// is to be. Turning the line then moves such a point no further than it moves the arm's end, so
/// to the solver a turn costs what a shift costs. On a shorter arm it would swing a short line
/// about to meet a distance far from it, where moving the line is the way.
const SHORTEST_ARM: f64 = 1e-3;

/// The shortest line to mirror across, mm: twice the length below which ezpz finds no way to turn
/// one, for want of digits in the fourth power of it.
const SHORTEST_AXIS: f64 = 0.2;

/// The place in [`Directions::nodes`] of the sketch's own level direction.
const LEVEL: usize = 0;

/// The directions that relations speak of, and the angles known between them. Directions have
/// no sense along the line: one is the same as the one opposite.
#[derive(Clone)]
pub(super) struct Directions {
    nodes: Vec<Node>,
    places: HashMap<(ezpz::Id, ezpz::Id), usize>,
    /// Coordinates and radii that are given, and what they are.
    given: HashMap<ezpz::Id, f64>,
    /// The requests that say how directions lie to each other.
    said: Vec<usize>,
    /// Which of the lines are shapes.
    drawn: HashSet<(ezpz::Id, ezpz::Id)>,
}

#[derive(Clone)]
struct Node {
    line: DatumLineSegment,
    /// Both ends are given.
    held: bool,
    /// Another node of the same set, itself for the one the set is known by, and the turn
    /// from there to this one, in degrees.
    parent: usize,
    turn: f64,
    size: usize,
    /// How far from the line's start the points measured beside it are, or are to be.
    reach: f64,
}

/// The direction `degrees` counter-clockwise of level, exact for level and upright.
fn unit(degrees: f64) -> P2 {
    match degrees {
        0.0 => P2::new(1.0, 0.0),
        90.0 => P2::new(0.0, 1.0),
        _ => P2::from_angle(degrees.to_radians()),
    }
}

fn degrees(angle: AngleKind) -> f64 {
    match angle {
        AngleKind::Parallel => 0.0,
        AngleKind::Perpendicular => 90.0,
        AngleKind::Other(angle) => angle.to_degrees(),
        _ => unreachable!("the bridge asks for no other angle"),
    }
}

/// The request that `line` is `turn` degrees counter-clockwise of `from`.
fn at_angle(from: DatumLineSegment, line: DatumLineSegment, turn: f64) -> Constraint {
    let angle = match turn.rem_euclid(180.0) {
        0.0 => AngleKind::Parallel,
        90.0 => AngleKind::Perpendicular,
        turn => AngleKind::Other(Angle::from_degrees(turn)),
    };
    Constraint::LinesAtAngle(from, line, angle)
}

/// Where a point starts. Ids count up from nought, so each is also the place of its first value.
pub(super) fn at(vars: &Vars, p: DatumPoint) -> P2 {
    P2::new(vars.guesses[p.id_x() as usize].1, vars.guesses[p.id_y() as usize].1)
}

/// A stretch of drawn geometry with a length and a slope of its own: a line, a radius, half an
/// axis, the step between two points of a spline.
pub(super) struct Shape {
    from: DatumPoint,
    to: DatumPoint,
    /// How it is drawn.
    along: P2,
}

impl Shape {
    pub(super) fn all(sketch: &Sketch, group: &Group, vars: &Vars) -> Vec<Self> {
        let mut shapes = Vec::new();
        for e in group.entities.iter().map(|&i| &sketch.entities[i]) {
            let spline = match e.kind {
                EntityKind::Spline { .. } => true,
                EntityKind::Point { .. } | EntityKind::Text { .. } | EntityKind::Circle { .. } => continue,
                _ => false,
            };
            for i in 1..e.point_count() {
                let [from, to] = [if spline { i - 1 } else { 0 }, i];
                let datum = |i| vars.points.get(&PointRef::new(e.id, i)).copied();
                if let (Some(p), Some(q), Some(a), Some(b)) = (datum(from), datum(to), e.point(from), e.point(to)) {
                    shapes.push(Shape { from: p, to: q, along: b - a });
                }
            }
        }
        shapes
    }
}

impl Directions {
    /// The directions in `requests`. Two points that are not the ends of anything may be told to
    /// lie level and upright of each other, and then to meet. That is no direction, and is left
    /// as it is said.
    pub(super) fn of(vars: &Vars, requests: &[ConstraintRequest], shapes: &[Shape]) -> Self {
        let given = requests.iter().filter_map(|r| match *r.constraint() {
            Constraint::Fixed(id, value) => Some((id, value)),
            _ => None,
        });
        let nowhere = DatumPoint::new_xy(0, 0);
        let level = Node {
            line: DatumLineSegment::new(nowhere, nowhere),
            held: true,
            parent: LEVEL,
            turn: 0.0,
            size: 1,
            reach: 0.0,
        };
        let drawn = shapes.iter().map(|s| key(DatumLineSegment::new(s.from, s.to))).collect();
        let mut all =
            Directions { nodes: vec![level], places: HashMap::new(), given: given.collect(), said: Vec::new(), drawn };
        for (place, request) in requests.iter().enumerate() {
            match *request.constraint() {
                Constraint::Horizontal(line) if all.drawn.contains(&key(line)) => {
                    let node = all.node(line);
                    all.relate(LEVEL, node, 0.0);
                    all.said.push(place);
                }
                Constraint::Vertical(line) if all.drawn.contains(&key(line)) => {
                    let node = all.node(line);
                    all.relate(LEVEL, node, 90.0);
                    all.said.push(place);
                }
                Constraint::LinesAtAngle(a, b, angle) => {
                    let (a, b) = (all.node(a), all.node(b));
                    all.relate(a, b, degrees(angle));
                    all.said.push(place);
                }
                Constraint::PointLineDistance(p, line, distance) => all.reach(vars, line, p, distance),
                Constraint::LineTangentToCircle(line, circle, _) => {
                    let radius = all.given.get(&circle.radius.id).copied().unwrap_or_default();
                    all.reach(vars, line, circle.center, radius);
                }
                Constraint::Symmetric(axis, p, q) => {
                    all.reach(vars, axis, p, SHORTEST_AXIS);
                    all.reach(vars, axis, q, SHORTEST_AXIS);
                }
                _ => {}
            }
        }
        all
    }

    fn node(&mut self, line: DatumLineSegment) -> usize {
        let next = self.nodes.len();
        let node = *self.places.entry(key(line)).or_insert(next);
        if node == next {
            let at = |p: DatumPoint| Some(P2::new(*self.given.get(&p.id_x())?, *self.given.get(&p.id_y())?));
            let held = at(line.p0).zip(at(line.p1));
            self.nodes.push(Node { line, held: held.is_some(), parent: node, turn: 0.0, size: 1, reach: 0.0 });
            if let Some((from, to)) = held {
                self.relate(LEVEL, node, (to - from).angle().to_degrees());
            }
        }
        node
    }

    /// The node its set is known by, and the turn from there.
    fn root(&self, mut node: usize) -> (usize, f64) {
        let mut turn = 0.0;
        while self.nodes[node].parent != node {
            turn += self.nodes[node].turn;
            node = self.nodes[node].parent;
        }
        (node, turn.rem_euclid(180.0))
    }

    /// Notes that `b` is `turn` degrees from `a`, unless the angle between them is known.
    fn relate(&mut self, a: usize, b: usize, turn: f64) {
        let ((a, from_a), (b, from_b)) = (self.root(a), self.root(b));
        if a == b {
            return;
        }
        let turn = from_a + turn - from_b;
        let (over, under, turn) = if b == LEVEL || (a != LEVEL && self.nodes[a].size < self.nodes[b].size) {
            (b, a, -turn)
        } else {
            (a, b, turn)
        };
        self.nodes[over].size += self.nodes[under].size;
        self.nodes[under].parent = over;
        self.nodes[under].turn = turn.rem_euclid(180.0);
    }

    /// Notes that `p` is measured beside `line` and is to be `distance` from it.
    fn reach(&mut self, vars: &Vars, line: DatumLineSegment, p: DatumPoint, distance: f64) {
        let node = self.node(line);
        // From the line as it was first named, which is the way its arm lies.
        let far = at(vars, self.nodes[node].line.p0).dist(at(vars, p)).max(distance.abs());
        self.nodes[node].reach = self.nodes[node].reach.max(far);
    }

    /// These directions with those that follow from where points have to be: two points equally
    /// far to one side of a line lie along it, its own ends among them, and two that mirror each
    /// other lie across it. The solver is told where the points have to be, so this is only for
    /// what has to turn first.
    fn implied(&self, requests: &[ConstraintRequest]) -> Self {
        let mut all = self.clone();
        let mut found = Vec::new();
        let mut beside = HashMap::new();
        for request in requests {
            match *request.constraint() {
                Constraint::PointLineDistance(p, line, distance) => {
                    if distance == 0.0 {
                        found.extend([(Some(line), line.p0, p, 0.0), (Some(line), line.p1, p, 0.0)]);
                    }
                    // Named from the same end, so that the side is the same.
                    let row = (line.p0.id_x(), line.p1.id_x(), (distance + 0.0).to_bits());
                    if let Some(before) = beside.insert(row, p) {
                        found.push((Some(line), before, p, 0.0));
                    }
                }
                Constraint::Symmetric(axis, p, q) => found.push((Some(axis), p, q, 90.0)),
                Constraint::HorizontalDistance(p, q, 0.0) => found.push((None, p, q, 90.0)),
                Constraint::VerticalDistance(p, q, 0.0) => found.push((None, p, q, 0.0)),
                _ => {}
            }
        }
        for (line, from, to, turn) in found {
            // Only a shape has a direction. Points that meet lie along any line.
            let between = DatumLineSegment::new(from, to);
            if all.drawn.contains(&key(between)) {
                let line = line.map_or(LEVEL, |line| all.node(line));
                let node = all.node(between);
                all.relate(line, node, turn);
            }
        }
        all
    }

    /// The sketch with what does not lie the way its relations ask turned there, at its own
    /// length, and its joints closed. Nothing when all of it does.
    ///
    /// Of lines that turn as one the longest stays as it is drawn. What lies as asked to within
    /// what counts as holding is left to the solver, so a solved sketch stays where it is.
    pub(super) fn laid_out(
        &self,
        sketch: &Sketch,
        group: &Group,
        held: &HashSet<EntityId>,
        Stated { vars, requests, .. }: &Stated,
        mut shapes: Vec<Shape>,
    ) -> Option<Sketch> {
        let all = self.implied(requests);
        let known = |s: &Shape| {
            let place = all.places.get(&key(DatumLineSegment::new(s.from, s.to)));
            place.map(|&node| all.root(node))
        };
        let mut stays = HashMap::from([(LEVEL, (0.0, 0.0))]);
        for shape in &shapes {
            let (along, Some((root, turn))) = (shape.along, known(shape)) else { continue };
            let longest = stays.entry(root).or_insert((0.0, 0.0));
            // Longer by more than rounding, so that of equal lines the first related one stays.
            if root != LEVEL && along.len() > longest.0 * (1.0 + 1e-9) {
                *longest = (along.len(), along.angle().to_degrees() - turn);
            }
        }
        let mut out = false;
        for shape in &mut shapes {
            let Some((root, turn)) = known(shape) else { continue };
            let along = &mut shape.along;
            let way = unit((stays[&root].1 + turn).rem_euclid(180.0));
            if way.cross(*along).abs() > JOIN_TOLERANCE {
                *along = way.scale(along.len().copysign(way.dot(*along)));
                out = true;
            }
        }
        if !out {
            return None;
        }
        let mut places = Places::new(vars);
        for request in requests {
            match *request.constraint() {
                Constraint::Fixed(id, value) => places.tie(None, id, value),
                Constraint::ScalarEqual(a, b) => places.tie(Some(a), b, 0.0),
                Constraint::HorizontalDistance(p, q, by) => places.tie(Some(q.id_x()), p.id_x(), by),
                Constraint::VerticalDistance(p, q, by) => places.tie(Some(q.id_y()), p.id_y(), by),
                Constraint::PointsCoincident(p, q) => {
                    places.tie(Some(q.id_x()), p.id_x(), 0.0);
                    places.tie(Some(q.id_y()), p.id_y(), 0.0);
                }
                _ => {}
            }
        }
        for (i, node) in all.nodes.iter().enumerate().skip(1) {
            match all.root(i) {
                (LEVEL, 0.0) => places.tie(Some(node.line.p0.id_y()), node.line.p1.id_y(), 0.0),
                (LEVEL, 90.0) => places.tie(Some(node.line.p0.id_x()), node.line.p1.id_x(), 0.0),
                _ => {}
            }
        }
        for Shape { from, to, along } in shapes {
            places.wish(from.id_x(), to.id_x(), along.u);
            places.wish(from.id_y(), to.id_y(), along.v);
        }
        let values = places.found()?;
        let mut laid = sketch.clone();
        for &place in &group.entities {
            let e = &mut laid.entities[place];
            if held.contains(&e.id) {
                continue;
            }
            for i in 0..e.point_count() {
                if let Some(p) = vars.points.get(&PointRef::new(e.id, i)) {
                    e.set_point(i, P2::new(values[p.id_x() as usize], values[p.id_y() as usize]));
                }
            }
        }
        Some(laid)
    }

    /// Says what the requests say of directions with one direction for each set, and what they
    /// measure beside a line beside its arm.
    pub(super) fn give(self, vars: &mut Vars, requests: &mut Vec<ConstraintRequest>) -> Plain {
        let mut plain = Plain { count: requests.len(), said: Vec::new() };
        let mut put = |requests: &mut Vec<ConstraintRequest>, place: usize, new: Constraint| {
            plain.said.push((place, *requests[place].constraint()));
            requests[place] = ConstraintRequest::highest_priority(new);
        };
        let mut arms = Arms { of: &self, arms: HashMap::new(), leads: HashMap::new(), level: None, ties: Vec::new() };
        for place in 0..requests.len() {
            let new = match *requests[place].constraint() {
                Constraint::PointLineDistance(p, line, distance) => arms.distance(vars, p, line, distance),
                Constraint::LineTangentToCircle(line, circle, side) => {
                    // The side is read off the line as it starts, and an arm starts along it.
                    Constraint::LineTangentToCircle(arms.along(vars, line, 0.0), circle, side)
                }
                Constraint::Symmetric(axis, p, q) => Constraint::Symmetric(arms.along(vars, axis, SHORTEST_AXIS), p, q),
                _ => continue,
            };
            put(requests, place, new);
        }
        for node in 1..self.nodes.len() {
            arms.direct(vars, node);
        }
        // The new requests take the places of those they stand for, as far as those go.
        let mut ties = arms.ties.into_iter();
        for &place in &self.said {
            let nothing = Constraint::ScalarEqual(0, 0);
            put(requests, place, ties.next().unwrap_or(nothing));
        }
        requests.extend(ties.map(ConstraintRequest::highest_priority));
        plain
    }
}

/// Coordinates that are to be laid out. What fixes one against another, or says what it is,
/// takes it out of the search: it is that other one and a step. So a joint is closed and a level
/// line level to the last digit, however the rest gives.
struct Places {
    /// For each value the one it is reckoned from, itself when it is searched for and nothing
    /// when it is given, and the step from there.
    from: Vec<(Option<ezpz::Id>, f64)>,
    guesses: Vec<f64>,
    /// How many values are reckoned from each, itself included.
    count: Vec<f64>,
    wishes: Vec<Constraint>,
}

impl Places {
    fn new(vars: &Vars) -> Self {
        Places {
            from: vars.guesses.iter().map(|(id, _)| (Some(*id), 0.0)).collect(),
            guesses: vars.guesses.iter().map(|(_, value)| *value).collect(),
            count: vec![1.0; vars.guesses.len()],
            wishes: Vec::new(),
        }
    }

    fn root(&self, mut id: ezpz::Id) -> (Option<ezpz::Id>, f64) {
        let mut step = 0.0;
        loop {
            let (from, by) = self.from[id as usize];
            if from == Some(id) {
                return (from, step);
            }
            step += by;
            let Some(next) = from else { return (None, step) };
            id = next;
        }
    }

    /// Notes that `b` is `by` more than `a`, or than nought, unless what is known says already.
    fn tie(&mut self, a: Option<ezpz::Id>, b: ezpz::Id, by: f64) {
        let ((a, from_a), (b, from_b)) = (a.map_or((None, 0.0), |a| self.root(a)), self.root(b));
        let by = from_a + by - from_b;
        let (over, under, by) = match (a, b) {
            (a, b) if a == b => return,
            (Some(a), None) => (None, a, -by),
            (Some(a), Some(b)) if self.count[a as usize] < self.count[b as usize] => (Some(b), a, -by),
            (over, Some(under)) => (over, under, by),
            (None, None) => return,
        };
        self.from[under as usize] = (over, by);
        if let Some(over) = over {
            // Where all of them are drawn on average, reckoned as this one.
            let (over, under) = (over as usize, under as usize);
            let share = self.count[under] / (self.count[over] + self.count[under]);
            self.guesses[over] += (self.guesses[under] - by - self.guesses[over]) * share;
            self.count[over] += self.count[under];
        }
    }

    /// Wishes for `b` to be `by` more than `a`.
    fn wish(&mut self, a: ezpz::Id, b: ezpz::Id, by: f64) {
        let ((a, from_a), (b, from_b)) = (self.root(a), self.root(b));
        let by = from_a + by - from_b;
        let whole = |id| DatumPoint::new_xy(id, id);
        self.wishes.push(match (a, b) {
            (Some(a), Some(b)) if a != b => Constraint::HorizontalDistance(whole(b), whole(a), by),
            (None, Some(b)) => Constraint::Fixed(b, by),
            (Some(a), None) => Constraint::Fixed(a, -by),
            _ => return,
        });
    }

    /// Every value where the wishes are missed by least.
    fn found(self) -> Option<Vec<f64>> {
        let asked: Vec<_> = self.wishes.iter().copied().map(ConstraintRequest::highest_priority).collect();
        // The equations are linear. A firm start keeps what nothing holds where it is drawn, and
        // four steps, each ten times looser, leave no trace of it in the rest.
        let config = Config::default().with_initial_lambda(1e-3).with_max_iterations(4).with_convergence_tolerance(0.0);
        let found = ezpz::solve(&asked, numbered(&self.guesses), config).ok()?;
        let values = found.final_values();
        let place = |id| {
            let (from, step) = self.root(id);
            from.map_or(0.0, |from| values[from as usize]) + step
        };
        let all: Vec<f64> = (0..self.from.len() as ezpz::Id).map(place).collect();
        all.iter().all(|value| value.is_finite()).then_some(all)
    }
}

/// The requests as they were before the arms.
pub(super) struct Plain {
    count: usize,
    /// What each changed request said, by its place.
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

struct Arms<'a> {
    of: &'a Directions,
    /// The arm of each line that has one, by its node.
    arms: HashMap<usize, DatumLineSegment>,
    /// The arm that the rest of a set is turned from, and its node's turn, by the set's root.
    leads: HashMap<usize, (DatumLineSegment, f64)>,
    /// A level segment for held slopes to be turned from.
    level: Option<DatumLineSegment>,
    /// What the new points and lines have to meet.
    ties: Vec<Constraint>,
}

impl Arms<'_> {
    /// `line` as what lies beside it is measured from: the line itself when it is held and has
    /// the `least` length that takes, or its arm, laid the way the line runs.
    fn along(&mut self, vars: &mut Vars, line: DatumLineSegment, least: f64) -> DatumLineSegment {
        let of = self.of;
        let place = of.places[&key(line)];
        let node = &of.nodes[place];
        if node.held && at(vars, line.p0).dist(at(vars, line.p1)) >= least {
            return line;
        }
        let arm = self.arm(vars, place);
        // The same line named from its other end runs the other way.
        if line.p0.id_x() == node.line.p0.id_x() { arm } else { DatumLineSegment::new(arm.p1, arm.p0) }
    }

    /// The request that `p` lies `distance` to the left of `line`.
    fn distance(&mut self, vars: &mut Vars, p: DatumPoint, line: DatumLineSegment, distance: f64) -> Constraint {
        let place = self.of.places[&key(line)];
        let run = at(vars, line.p1) - at(vars, line.p0);
        match self.of.root(place) {
            _ if self.of.nodes[place].held => {}
            (LEVEL, 0.0) => return Constraint::VerticalDistance(p, line.p0, distance * 1f64.copysign(run.u)),
            (LEVEL, 90.0) => return Constraint::HorizontalDistance(p, line.p0, -distance * 1f64.copysign(run.v)),
            _ => {}
        }
        let along = self.along(vars, line, 0.0);
        self.beside(vars, p, along, distance)
    }

    /// As a circle of that radius touching the line, which ezpz works out from differences. Its
    /// own distance to a line multiplies coordinates together, and loses the digits of a small
    /// sketch far from the origin.
    fn beside(&mut self, vars: &mut Vars, p: DatumPoint, line: DatumLineSegment, distance: f64) -> Constraint {
        let radius = if distance == 0.0 { vars.nought(&mut self.ties) } else { self.fixed(vars, distance.abs()) };
        let side = if distance < 0.0 { LineSide::Right } else { LineSide::Left };
        Constraint::LineTangentToCircle(line, DatumCircle { center: p, radius: DatumDistance::new(radius) }, side)
    }

    fn fixed(&mut self, vars: &mut Vars, value: f64) -> ezpz::Id {
        let id = vars.ids.next_id();
        vars.guesses.push((id, value));
        self.ties.push(Constraint::Fixed(id, value));
        id
    }

    /// The arm of a line, made when it has none.
    fn arm(&mut self, vars: &mut Vars, place: usize) -> DatumLineSegment {
        if let Some(arm) = self.arms.get(&place) {
            return *arm;
        }
        let of = self.of;
        let node = &of.nodes[place];
        let (from, run) = (node.line.p0, at(vars, node.line.p1) - at(vars, node.line.p0));
        let length = run.len().max(node.reach).max(SHORTEST_ARM);
        let (root, turn) = self.of.root(place);
        let mut way = run.normalized();
        if root == LEVEL {
            let given = unit(turn);
            way = given.scale(1f64.copysign(given.dot(way)));
        }
        let tip = DatumPoint::new(&mut vars.ids);
        let tip_at = at(vars, from) + way.scale(length);
        vars.guesses.extend([(tip.id_x(), tip_at.u), (tip.id_y(), tip_at.v)]);
        let arm = DatumLineSegment::new(from, tip);
        if root == LEVEL {
            self.ties.push(Constraint::HorizontalDistance(tip, from, way.u * length));
            self.ties.push(Constraint::VerticalDistance(tip, from, way.v * length));
        } else {
            self.ties.push(Constraint::Distance(from, tip, length));
            if let Some(&(lead, from)) = self.leads.get(&root) {
                self.ties.push(at_angle(lead, arm, turn - from));
            } else {
                self.leads.insert(root, (arm, turn));
            }
        }
        if !node.held {
            let on_line = self.beside(vars, node.line.p1, arm, 0.0);
            self.ties.push(on_line);
        }
        self.arms.insert(place, arm);
        arm
    }

    /// Asks for the direction of a line that has no arm to give it.
    fn direct(&mut self, vars: &mut Vars, place: usize) {
        let of = self.of;
        let node = &of.nodes[place];
        if node.held || self.arms.contains_key(&place) {
            return;
        }
        let (root, turn) = self.of.root(place);
        let tie = match (root, turn) {
            (LEVEL, 0.0) => Constraint::Horizontal(node.line),
            (LEVEL, 90.0) => Constraint::Vertical(node.line),
            (LEVEL, _) => {
                let level = self.level.unwrap_or_else(|| {
                    let nought = vars.nought(&mut self.ties);
                    let length = at(vars, node.line.p0).dist(at(vars, node.line.p1)).max(SHORTEST_ARM);
                    let along = self.fixed(vars, length);
                    let [from, to] = [nought, along].map(|x| DatumPoint::new_xy(x, nought));
                    DatumLineSegment::new(from, to)
                });
                self.level = Some(level);
                at_angle(level, node.line, turn)
            }
            // A line related to nothing but itself.
            _ if self.of.nodes[root].size == 1 => return,
            _ => match self.leads.get(&root) {
                Some(&(lead, from)) => at_angle(lead, node.line, turn - from),
                None => {
                    self.arm(vars, place);
                    return;
                }
            },
        };
        self.ties.push(tie);
    }
}

/// A line's place in [`Directions::places`], the same from either end.
fn key(line: DatumLineSegment) -> (ezpz::Id, ezpz::Id) {
    let (a, b) = (line.p0.id_x(), line.p1.id_x());
    (a.min(b), a.max(b))
}

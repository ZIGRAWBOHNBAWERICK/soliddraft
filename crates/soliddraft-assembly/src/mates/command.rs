//! Mate commands. Every one runs the same way: copy the truth, change the copy, prove and
//! solve it, and only then publish truth, pose and undo as one step. A refusal changes
//! nothing, and Update solves its candidate through the same [`AssemblyDocument::solve_truth`].

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::{Signed, Zero};
use serde::Serialize;
use soliddraft_document::{ContentHash, DocRef, DocumentId};
use soliddraft_kernel_api::{Certainty, EnclosedSupport, ExactRadius, ExactRational, ExactSupport};
use soliddraft_model::ValueTable;

use crate::document::{AssemblyDocument, EditError, Edited, key_of};
use crate::mates::bodies::{End, Gathered, Held, HeldBy, Problem, Rule, Scope, Ties, same};
use crate::mates::controller::driven_mate;
use crate::mates::fit::{self, Form};
use crate::mates::given::{Enclosed, Fraction};
use crate::mates::mechanism;
use crate::mates::motion::{self, DistanceEntity, Groups, Heading, Mated, Relation, Went};
use crate::mates::pull::{Freedom, Pull};
use crate::mates::reference::{Shape, ShapeKind};
use crate::mates::solver::{
    self, Along, Body, Constraint, FreeMotion, LocalAxis, LocalPlane, LocalPoint, LocalSlot, Mirrored, Slide,
    SolverState, SolverStatus,
};
use crate::mates::{
    Alignment, EndpointSelector, Entity, FaceEndpoint, Mate, MateEntry, MateId, MateRefusal, PartEndpoint, PlaneProof,
    RefusalCode, SlotConstraint, StoredSupport, StoredTurn, SupportProof, WidthConstraint,
};
use crate::occurrence::Flags;
use crate::path::{ComponentId, OccurrencePath};
use crate::placement::Placement;
use crate::schema::Assembly;
use crate::store::Freshness;

/// One change to a mate.
#[derive(Clone, Debug, PartialEq)]
pub enum MateEdit {
    /// A new signed angle in degrees.
    Degrees(f64),
    /// New inclusive signed angular limits in degrees.
    AngleLimits([f64; 2]),
    /// A new literal distance, of a Distance or a Width by dimension. A negative one of a Distance
    /// or a Profile Center goes to the other side of its plane.
    Distance(String),
    /// What is typed over the distance: a length, or an expression over the assembly's values. It
    /// takes the place of the value that drove the distance.
    Expression(String),
    /// A new relation between the normals.
    Alignment(Alignment),
    /// Whether an Origin mate aligns the axes too.
    AlignAxes(bool),
    /// A Width's new percentage.
    Percent(f64),
    /// Whether a Width measures from its second groove face, a Slot or a Path from its other end,
    /// or a distance from a plane goes to the plane's other side.
    Flipped(bool),
    /// How a Hinge's planes relate.
    PlaneAlignment(Alignment),
    /// Whether a Concentric, a Profile Center between circles or a Slot holds the turn where
    /// it is.
    LockRotation(bool),
    /// A Limit Distance's new least distance.
    Min(String),
    /// A Limit Distance's new greatest distance.
    Max(String),
    /// A Linear Coupler or Gear's new ratio; the current pose becomes its zero.
    Ratio([f64; 2]),
    /// Rack or Screw travel in positive millimetres per revolution.
    Pitch(f64),
    /// Reverses a Linear Coupler or mechanical relation; the current pose becomes its zero.
    Reverse(bool),
}

/// Where a new Slot mate puts the pin along the slot, or a Path its point along the path.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum SlotInput {
    /// Anywhere between the round ends' centres.
    #[default]
    Free,
    /// Halfway between them.
    Center,
    /// A literal distance from the first end's centre, or the second's when `flipped`.
    Distance {
        /// The distance, as a length such as 3 mm.
        distance: String,
        /// Measured from the second end.
        flipped: bool,
    },
    /// That distance as a percentage of the run between the centres.
    Percent {
        /// From 0 to 100.
        percent: f64,
        /// Measured from the second end.
        flipped: bool,
    },
}

/// A new Path mate's options: where the point sits along the path, and the directions of
/// its part the path steers.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PathOptions {
    /// Where along the path, from the outline's first corner the way it runs.
    pub position: SlotInput,
    /// Pitch and yaw: a plane or axis of the point's part kept along the path's tangent.
    pub follow: Option<(EndpointSelector, Alignment)>,
    /// Roll: a plane or axis of the point's part kept along the path's plane normal.
    pub up: Option<(EndpointSelector, Alignment)>,
}

/// The stored form of a position along a slot or a path.
fn slot_constraint(position: &SlotInput) -> Result<SlotConstraint, MateRefusal> {
    Ok(match position {
        SlotInput::Free => SlotConstraint::Free,
        SlotInput::Center => SlotConstraint::Center,
        SlotInput::Distance { distance, flipped } => {
            SlotConstraint::Distance { distance: literal(distance)?, flipped: *flipped }
        }
        SlotInput::Percent { percent, flipped } => {
            SlotConstraint::Percent { percent: check_percent(*percent)?, flipped: *flipped }
        }
    })
}

/// Where a new Width mate puts the tab.
#[derive(Clone, Debug, PartialEq)]
pub enum WidthInput {
    /// Anywhere between the groove's faces.
    Free,
    /// Centred in the groove.
    Centered,
    /// A literal gap from the first groove face, or the second when `flipped`, to the
    /// tab face nearest it.
    Dimension {
        /// The gap, as a length such as 3 mm.
        distance: String,
        /// Measured from the second groove face.
        flipped: bool,
    },
    /// That gap as a percentage of the play.
    Percent {
        /// From 0 to 100.
        percent: f64,
        /// Measured from the second groove face.
        flipped: bool,
    },
}

/// What a drag asks of the part it moves.
#[derive(Clone, Copy)]
pub(crate) enum Wanted<'a> {
    /// To be where the truth it is solved on has it. It was at `previous`.
    Place { previous: Placement },
    /// To come where it is pulled. `freedom` is told what the mates leave of that.
    Pull { pull: &'a Pull, freedom: &'a Cell<Freedom> },
}

/// What a solve found.
pub(crate) struct Solved {
    /// The parts it moved, in the root's frame.
    pub placements: BTreeMap<Body, Placement>,
    /// The way they were going there.
    pub heading: Heading,
    pub status: SolverStatus,
}

#[derive(Clone)]
pub(super) struct ProvenProblem {
    pub(super) bodies: BTreeMap<Body, Placement>,
    pub(super) constraints: Vec<Constraint>,
    /// The parts `constraints` still name inside a rigid sub-assembly.
    ties: Ties,
    frames: BTreeSet<Body>,
    movers: usize,
    /// The names of those `constraints` that hold a fixed part, which are not mates.
    holds: BTreeSet<String>,
    /// The mates among them that cannot be read, by the part that is why.
    unread: BTreeMap<String, BTreeSet<String>>,
    /// The mates among them read without where their planes lie.
    untold: BTreeSet<String>,
}

impl ProvenProblem {
    /// `constraints` between the movers of `problem`: each relation is carried from a part
    /// into the frame of the rigid sub-assembly holding it where that is exact.
    fn new(problem: Moved, constraints: Vec<Constraint>) -> ProvenProblem {
        let Moved { bodies, mut ties, frames, movers } = problem;
        let constraints: Vec<Constraint> = constraints.into_iter().map(|c| c.carried(&ties).unwrap_or(c)).collect();
        let read: BTreeSet<Body> = constraints.iter().flat_map(|c| c.tied().into_iter().cloned()).collect();
        ties.0.retain(|part, _| read.contains(part));
        let (holds, unread, untold) = Default::default();
        ProvenProblem { bodies, constraints, ties, frames, movers, holds, unread, untold }
    }

    /// What `problem` puts on its movers: its mates, each end as `read` gives it, and what
    /// holds its fixed parts. A mate with an end `read` has nothing for is left out. Every
    /// solve and status takes its constraints from here.
    fn of(
        problem: Problem,
        mut read: impl FnMut(&str, &End) -> Result<Option<Read>, MateRefusal>,
    ) -> Result<ProvenProblem, MateRefusal> {
        let moved =
            Moved { bodies: problem.bodies, ties: problem.ties, frames: problem.frames, movers: problem.movers };
        let holds = (problem.holds.iter()).map(|hold| hold.name().to_owned()).collect();
        let mut constraints = Vec::new();
        for mate in problem.mates.into_iter().chain(problem.holds) {
            match mate {
                Gathered::Origin { mate, body, axes, at, frame } => {
                    constraints.push(origin(mate, body, axes, at, frame));
                }
                Gathered::Lock { mate, a, b, relative } => constraints.push(Constraint::Lock { mate, a, b, relative }),
                Gathered::Held { mate, a, b, relative } => {
                    let relation = Box::new(Relation::Together { a, b, relative });
                    constraints.push(Constraint::Motion { mate, relation });
                }
                Gathered::Between { mate, ends, rule } => {
                    let mut planes = Vec::new();
                    for end in &ends {
                        planes.extend(read(&mate, end)?);
                    }
                    if planes.len() == ends.len() {
                        constraints.extend(constraint(mate, planes, &rule)?);
                    }
                }
            }
        }
        Ok(ProvenProblem { holds, ..ProvenProblem::new(moved, constraints) })
    }

    /// Adds the frames of those of `moved` that carry movers. A flexible sub-assembly is moved by its
    /// frame, which no mate need read.
    pub(super) fn take_frames(&mut self, moved: &BTreeSet<Body>, scope: &Scope) -> Result<(), MateRefusal> {
        for path in moved {
            if !self.bodies.contains_key(path) && mechanism::under(&self.bodies, path).next().is_some() {
                let missing = || MateRefusal::invalid(format!("no occurrence at {path}"));
                self.bodies.insert(path.clone(), scope.world(path).ok_or_else(missing)?);
                self.frames.insert(path.clone());
            }
        }
        Ok(())
    }

    /// Whether `path`, with what goes along with it, hangs together with anything else by the mates.
    pub(super) fn ties_outside(&self, path: &Body) -> bool {
        let mated = self.mated(false);
        let own = motion::parts(&self.bodies, &mated, true).into_iter().find(|(bodies, _)| bodies.contains_key(path));
        own.is_some_and(|(bodies, mates)| {
            let held = mates.iter().any(|i| matches!(self.constraints[*i], Constraint::Origin { .. }));
            held || bodies.keys().any(|body| !body.starts_with(path))
        })
    }

    /// The part of it that moving `held`, or the values of the mates called `driven`, bears on.
    pub(super) fn around(mut self, held: &BTreeSet<Body>, driven: &BTreeSet<String>) -> ProvenProblem {
        let (bodies, which) = mechanism::reached(&self.bodies, &self.mated(false), held, driven);
        let read = std::mem::take(&mut self.constraints).into_iter().enumerate();
        self.constraints = read.filter(|(i, _)| which.contains(i)).map(|(_, c)| c).collect();
        self.bodies.retain(|b, _| bodies.contains(b));
        self.frames.retain(|b| bodies.contains(b));
        self.ties.0.retain(|_, (mover, _)| bodies.contains(mover));
        let kept: BTreeSet<&str> = self.constraints.iter().map(Constraint::mate).collect();
        self.holds.retain(|name| kept.contains(name.as_str()));
        self.unread.retain(|_, mates| {
            mates.retain(|name| kept.contains(name.as_str()));
            !mates.is_empty()
        });
        self.movers = self.bodies.len() - self.frames.len();
        self
    }

    /// Its constraints by the mate they are of.
    pub(super) fn by_mate(self) -> BTreeMap<String, Vec<Constraint>> {
        let mut out: BTreeMap<String, Vec<Constraint>> = BTreeMap::new();
        for c in self.constraints {
            out.entry(c.mate().to_owned()).or_default().push(c);
        }
        out
    }

    /// `poses` with the parts tied to its movers.
    fn spread(&self, poses: &BTreeMap<Body, Placement>) -> BTreeMap<Body, Placement> {
        let mut out = poses.clone();
        self.ties.spread(&mut out);
        out
    }

    /// Counts the coupled joints' turns at `poses`, where the mates hold.
    pub(super) fn count_turns(&mut self, poses: &BTreeMap<Body, Placement>) {
        let poses = self.spread(poses);
        motion::count_turns(&mut self.constraints, &poses);
    }

    fn mated(&self, explain: bool) -> Mated<'_> {
        self.holding(&self.constraints, explain)
    }

    fn holding<'a>(&'a self, constraints: &'a [Constraint], explain: bool) -> Mated<'a> {
        Mated { constraints, ties: &self.ties, frames: &self.frames, untold: &self.untold, explain }
    }

    /// What `solve` finds with the frames of flexible sub-assemblies held where `at` has them,
    /// as far as the mates allow: each stays whole, else keeps its turn, else moves. `solve`
    /// takes what holds them; `enough` says whether an answer will do while frames are held.
    /// Those that `go` are being moved and are never held; those that `stay` are never let go.
    fn settled(
        &self,
        at: &BTreeMap<Body, Placement>,
        [go, stay]: [&BTreeSet<Body>; 2],
        solve: impl Fn(&[Constraint]) -> Result<Went, MateRefusal>,
        enough: impl Fn(&BTreeMap<Body, Placement>) -> bool,
    ) -> Result<Went, MateRefusal> {
        let mut frames = self.framed(at, go);
        let hold = frames.constraints();
        if hold.is_empty() {
            return solve(&[]);
        }
        let held = solve(&hold).ok();
        if let Some(placed) = held.as_ref().filter(|p| enough(&p.poses)) {
            return Ok(placed.clone());
        }
        for f in self.frames.iter().filter(|f| !stay.contains(*f)) {
            frames.holds.insert(f, Hold::Free);
        }
        let mut best = solve(&frames.constraints())?;
        if !enough(&best.poses) {
            return Ok(held.unwrap_or(best));
        }
        // Those the mates leave alone anyway stay held while the others are tried in turn, a
        // frame before the frames inside it.
        let alone: Vec<bool> = (self.frames.iter())
            .map(|f| stay.contains(f) || !go.contains(f) && same(&frames.local(f, &best.poses), &frames.local(f, at)))
            .collect();
        for (f, alone) in self.frames.iter().zip(&alone) {
            frames.holds.insert(f, if *alone { Hold::Whole } else { Hold::Free });
        }
        let turns = motion::needs_motion(&self.bodies, &self.mated(false));
        for (f, alone) in self.frames.iter().zip(alone) {
            if alone || go.contains(f) {
                continue;
            }
            // With no other frame loose, holding this one whole is what was tried first.
            let last = frames.holds.iter().all(|(o, hold)| *o == f || go.contains(*o) || *hold == Hold::Whole);
            for hold in [Hold::Whole, Hold::Turn] {
                let tried = if hold == Hold::Whole { last } else { !turns };
                if tried {
                    continue;
                }
                frames.holds.insert(f, hold);
                if let Ok(placed) = solve(&frames.constraints())
                    && enough(&placed.poses)
                {
                    best = placed;
                    break;
                }
                frames.holds.insert(f, Hold::Free);
            }
        }
        // A drag's wish is not among the mates, and going back would lose it.
        if !go.is_empty() {
            return Ok(best);
        }
        let poses = self.drawn_back(at, best.poses, &frames.constraints());
        Ok(Went { heading: best.heading.placed(&poses), poses })
    }

    /// The frames of flexible sub-assemblies held where `at` has them, but for those that `go`.
    fn framed<'a>(&'a self, at: &'a BTreeMap<Body, Placement>, go: &BTreeSet<Body>) -> Frames<'a> {
        let hold = |f: &Body| if go.contains(f) { Hold::Free } else { Hold::Whole };
        Frames { at, holds: self.frames.iter().map(|f| (f, hold(f))).collect() }
    }

    /// `placed` with the frames that had to move no further from where `at` has them than the
    /// mates ask. A solve shares a change out between all it can move, so a frame that has to
    /// rise also slides a little for a crank that turns; solved again from its old place, with
    /// everything in it settled, it only rises. What is left of the slide then, less than
    /// [`STRAY`], is taken back the same way.
    fn drawn_back(
        &self,
        at: &BTreeMap<Body, Placement>,
        placed: BTreeMap<Body, Placement>,
        hold: &[Constraint],
    ) -> BTreeMap<Body, Placement> {
        let moved: Vec<&Body> = self.frames.iter().filter(|f| !same(&placed[*f], &at[*f])).collect();
        if moved.is_empty() || !motion::needs_motion(&placed, &self.mated(false)) {
            return placed;
        }
        let far = |poses: &BTreeMap<Body, Placement>| -> f64 {
            moved.iter().map(|f| poses[*f].translation.distance(at[*f].translation)).sum()
        };
        let mut best = placed;
        for whole in [true, false] {
            let back = |f: &Body| {
                let (old, mut p) = (at[f], best[f]);
                if whole {
                    return old;
                }
                for k in 0..3 {
                    if (p.translation[k] - old.translation[k]).abs() < STRAY {
                        p.translation[k] = old.translation[k];
                    }
                }
                p
            };
            // What is in a frame goes back with it.
            let from = best.iter().map(|(b, p)| match moved.iter().rev().find(|f| b.starts_with(f)) {
                Some(f) => (b.clone(), back(f).compose(&best[*f].inverse().compose(p))),
                None => (b.clone(), *p),
            });
            let from: BTreeMap<Body, Placement> = from.collect();
            let mut mates = self.beside(hold).0;
            motion::count_turns(&mut mates, &self.spread(&best));
            let Ok(next) = motion::solve(&from, &self.holding(&mates, false)) else { continue };
            // Nothing may turn far on the way back: a closed loop could come out the other way
            // round.
            let near = best.iter().all(|(b, p)| p.rotation.dot(next[b].rotation).abs() > 0.99);
            if near && far(&next) <= far(&best) + STRAY {
                best = next;
            }
        }
        best
    }

    /// `held` with the flexible sub-assembly `frame` around `path` moved as one, everything in it where
    /// it was, so that `path` is at `wish`, when the mates let it go there.
    fn along(
        &self,
        held: &BTreeMap<Body, Placement>,
        path: &Body,
        frame: &Body,
        wish: Placement,
    ) -> Option<BTreeMap<Body, Placement>> {
        let by = wish.compose(&held.get(path)?.inverse());
        let carried = |(b, p): (&Body, &Placement)| {
            let at = match b {
                b if b == path => wish,
                b if b.starts_with(frame) => by.compose(p),
                _ => *p,
            };
            (b.clone(), at)
        };
        let placed = held.iter().map(carried).collect();
        motion::holds(&placed, &self.mated(false)).then_some(placed)
    }

    /// The mates with `hold` beside them. Only a refusal of the mates alone names them.
    fn beside(&self, hold: &[Constraint]) -> (Vec<Constraint>, bool) {
        (self.constraints.iter().chain(hold).cloned().collect(), hold.is_empty())
    }

    /// The movers under `constraints` with `path` as near its pose in `self.bodies`, a wish,
    /// as they let it come. `held` is where everything was, `heading` the way it came there and
    /// `previous` where `path` was.
    fn dragged(
        &self,
        constraints: &[Constraint],
        held: &BTreeMap<Body, Placement>,
        path: &Body,
        previous: Placement,
        heading: &Heading,
    ) -> Result<Went, MateRefusal> {
        // A wish is tried many times a second and often cannot be met: naming the mates that
        // stop it is not worth a search.
        let solve = |bodies: &BTreeMap<Body, Placement>, constraints: &[Constraint]| {
            motion::solve(bodies, &self.holding(constraints, false))
        };
        let mated = self.holding(constraints, false);
        let looped = self.bodies.get(path).and_then(|at| motion::dragged(held, &mated, path, *at, heading));
        let mut placements = self.bodies.clone();
        if let Some(went) = looped {
            placements.extend(went.poses);
            return Ok(Went { poses: placements, ..went });
        }
        if let Some(at) = self.bodies.get(path) {
            // A wish bears on what its part is mated to, and is solved with that alone.
            let (near, mates) = motion::around(&self.bodies, &mated, path);
            // Prove feasibility under the authored mates before trying the temporary wish.
            placements.extend(solve(&near, &mates)?);
            let mut wished = mates.clone();
            wished.push(Constraint::Origin { mate: "drag target".into(), body: path.clone(), axes: true, at: *at });
            if let Ok(preferred) = solve(&near, &wished) {
                placements.extend(preferred);
            } else if motion::needs_motion(&near, &self.holding(&mates, false)) {
                let rotation = Constraint::Motion {
                    mate: "drag turn".into(),
                    relation: Box::new(Relation::Rotation { body: path.clone(), rotation: at.rotation }),
                };
                let translation =
                    Constraint::Origin { mate: "drag slide".into(), body: path.clone(), axes: false, at: *at };
                let rotation_changed = 1.0 - previous.rotation.dot(at.rotation).abs() > 1e-15;
                let wishes = if rotation_changed { [rotation, translation] } else { [translation, rotation] };
                for wish in wishes {
                    let mut wished = mates.clone();
                    wished.push(wish);
                    if let Ok(preferred) = solve(&near, &wished) {
                        placements.extend(preferred);
                        break;
                    }
                }
            } else if solver::cube_of(previous.rotation).is_some() && previous.rotation == at.rotation {
                // Keep the requested end of an exact coupler against its nearest feasible stop.
                let (mut low, mut high) = (0.0, 1.0);
                for _ in 0..56 {
                    let fraction = (low + high) * 0.5;
                    if fraction == low || fraction == high {
                        break;
                    }
                    let target = Placement {
                        rotation: at.rotation,
                        translation: previous.translation.lerp(at.translation, fraction),
                    };
                    let mut wished = mates.clone();
                    wished.push(Constraint::Origin {
                        mate: "drag stop".into(),
                        body: path.clone(),
                        axes: true,
                        at: target,
                    });
                    if let Ok(preferred) = solve(&near, &wished) {
                        let preferred = solve(&preferred, &mates)?;
                        low = fraction;
                        if preferred[path].translation.distance_squared(at.translation)
                            < placements[path].translation.distance_squared(at.translation)
                        {
                            placements.extend(preferred);
                        }
                    } else {
                        high = fraction;
                    }
                }
            }
        }
        Ok(placements.into())
    }

    /// `went`, where a step took `path`, with everything else where that takes it: what is in each of
    /// `moved`, and in any other flexible sub-assembly whose frame had to come along. All that hangs
    /// together goes as one where its mates to what is outside let it, bringing that along; else those
    /// of the frames in it do that can, and each part stays as near as its mates let it. What is in a
    /// frame that could not go along stays in that. `held` is where everything was, and `heading` the
    /// way it came there.
    fn taken_along(
        &self,
        went: Went,
        held: &BTreeMap<Body, Placement>,
        moved: &BTreeSet<Body>,
        path: &Body,
        heading: &Heading,
    ) -> Went {
        let inside = mechanism::carried(&self.bodies, moved);
        let outside: Vec<&Body> = self.frames.iter().filter(|f| !inside.contains_key(*f)).collect();
        let came = |frame: &&Body| !same(&held[*frame], &went.poses[*frame]);
        if inside.keys().all(|body| *body == path) && !outside.iter().any(came) {
            return went;
        }
        // What is where it is by now, from the outside in: what was moved, then each frame in it that
        // does not go along. What hangs on one of them from two sides is two problems.
        let mut known: BTreeSet<&Body> = outside.iter().copied().chain([path]).collect();
        let mut carriers: BTreeSet<&Body> = moved.iter().chain(outside.iter().copied().filter(came)).collect();
        let still: BTreeSet<&Body> = outside.iter().copied().filter(|f| !came(f)).collect();
        let mut went = went;
        loop {
            // The nearest around each that is known to have moved.
            let nearest = |body: &Body| {
                let around = (1..body.steps().len()).rev().map(|n| Body::from(body.steps()[..n].to_vec()));
                let found = around.filter_map(|b| carriers.get(&b).or_else(|| still.get(&b)).copied());
                found.take(1).find(|by| !still.contains(by))
            };
            let loose = self.bodies.keys().filter(|b| !known.contains(b));
            let loose = loose.filter(|b| inside.contains_key(b) || !self.frames.contains(*b));
            let mut takes: BTreeMap<&Body, &Body> = loose.filter_map(|b| Some((b, nearest(b)?))).collect();
            // Others that were moved go where they were asked to, as far as they can.
            takes.extend(moved.iter().filter(|b| !known.contains(b) && self.bodies.contains_key(*b)).map(|b| (b, b)));
            went = self.seated(went, held, &takes, &known, heading);
            known.extend(moved);
            let behind = |frame: &&&Body| {
                let by = takes[**frame];
                let was = held[by].inverse().compose(&held[**frame]);
                **frame != by && !same(&was, &went.poses[by].inverse().compose(&went.poses[**frame]))
            };
            let behind: Vec<&Body> =
                takes.keys().filter(|b| self.frames.contains(**b)).filter(behind).copied().collect();
            if behind.is_empty() {
                return went;
            }
            known.extend(&behind);
            carriers.extend(behind);
        }
    }

    /// `went` with each body of `takes` where the one it is with takes it from `held`, as far as the
    /// mates let it. Those `known` are where they are to be.
    fn seated(
        &self,
        went: Went,
        held: &BTreeMap<Body, Placement>,
        takes: &BTreeMap<&Body, &Body>,
        known: &BTreeSet<&Body>,
        heading: &Heading,
    ) -> Went {
        let placed = |body: &Body, by: &Body| {
            // As it was asked for, when that is where it went: not another rounding of it.
            let (now, asked) = (went.poses[by], self.bodies[by]);
            if body == by {
                return now;
            }
            if now == asked && asked != held[by] {
                return self.bodies[body];
            }
            if now == held[by] { held[body] } else { now.compose(&held[by].inverse()).compose(&held[body]) }
        };
        let mut poses = went.poses.clone();
        poses.extend(takes.iter().map(|(body, by)| ((*body).clone(), placed(body, by))));
        let carried = |body: &Body, at: Placement| Constraint::Origin {
            mate: "carried".into(),
            body: body.clone(),
            axes: true,
            at,
        };
        let mut constraints = self.constraints.clone();
        constraints.extend(known.iter().filter_map(|body| Some(carried(body, *poses.get(*body)?))));
        let mut newer = Heading::default();
        for (to, which) in motion::parts(&poses, &self.holding(&constraints, false), true) {
            let mine: Vec<&Body> = to.keys().filter(|b| takes.contains_key(b)).collect();
            let mates: Vec<Constraint> = which.iter().map(|i| constraints[*i].clone()).collect();
            if mine.is_empty() || motion::holds(&to, &self.holding(&mates, false)) {
                continue;
            }
            // What is known goes there step by step too.
            let own = |c: &Constraint| !matches!(c, Constraint::Origin { mate, .. } if mate == "carried");
            let mates: Vec<Constraint> = mates.into_iter().filter(own).collect();
            let from: BTreeMap<Body, Placement> = to.keys().map(|b| (b.clone(), held[b])).collect();
            let firm: Vec<&Body> = to.keys().filter(|b| known.contains(b)).collect();
            let all: Vec<&Body> = mine.iter().chain(&firm).copied().collect();
            let along = |t: f64| -> Vec<(Body, Placement)> {
                let part = |body: &&Body| {
                    let by = takes.get(*body).copied().unwrap_or(*body);
                    let (a, b) = (held[by], poses[by]);
                    let on = Placement::new(a.rotation.slerp(b.rotation, t), a.translation.lerp(b.translation, t));
                    let at = if t >= 1.0 { poses[*body] } else { on.compose(&a.inverse()).compose(&held[*body]) };
                    ((*body).clone(), at)
                };
                all.iter().map(part).collect()
            };
            let mated = self.holding(&mates, false);
            let with =
                |pins: &[&Body], stepped| motion::taken_along([&from, &to], &mated, pins, along, heading, stepped);
            let found = with(&all, false).or_else(|| {
                let mut pins = firm.clone();
                let mut found = with(&pins, false).or_else(|| with(&pins, true));
                // A frame before those in it.
                for frame in mine.iter().copied().filter(|b| self.frames.contains(*b)) {
                    pins.push(frame);
                    match with(&pins, false) {
                        Some(more) => found = Some(more),
                        None => drop(pins.pop()),
                    }
                }
                found
            });
            match found {
                Some(found) => {
                    newer = newer.and(found.heading);
                    poses.extend(found.poses);
                }
                // As it was left, where the mates hold.
                None => poses.extend(to.keys().map(|b| (b.clone(), went.poses[b]))),
            }
        }
        Went { heading: went.heading.and(newer), poses }
    }

    /// The status at `placed`.
    fn status(&mut self, placed: &BTreeMap<Body, Placement>, groups: &mut Groups) -> Result<SolverStatus, MateRefusal> {
        self.count_turns(placed);
        let (dof, free, proofs) = motion::status(placed, &self.mated(true), groups)?;
        let mated = self.bodies.keys().filter(|b| !self.frames.contains(*b)).count();
        let mut status = status_of(dof + 6 * self.movers.saturating_sub(mated), free);
        status.bounded = proofs;
        let unread = |mate: &String| self.unread.values().any(|mates| mates.contains(mate));
        status.bounded.retain(|proof| !self.holds.contains(&proof.mate) && !unread(&proof.mate));
        status.diagnostics.extend(self.unread.iter().map(|(part, mates)| {
            let mates: Vec<&str> = mates.iter().map(String::as_str).collect();
            format!(
                "{part} cannot be read, so {} keeps its parts as they are to each other; put the file back to move them \
                 apart",
                mates.join(", ")
            )
        }));
        Ok(status)
    }

    /// The status where its parts are, with the mates that do not hold there when that is why it
    /// cannot be told.
    pub(super) fn standing(&mut self, groups: &mut Groups) -> SolverStatus {
        let bodies = self.bodies.clone();
        self.status(&bodies, groups).unwrap_or_else(|refusal| {
            let broken = self.broken().into_iter().filter(|name| !self.holds.contains(name)).collect();
            SolverStatus { broken, ..SolverStatus::error(refusal.to_string()) }
        })
    }

    /// The mates, and what holds fixed parts, that do not hold where its parts are, by name.
    pub(super) fn broken(&mut self) -> BTreeSet<String> {
        let bodies = self.bodies.clone();
        self.count_turns(&bodies);
        motion::broken(&bodies, &self.mated(false))
    }

    /// `refusal` listing only mates: its message also says which fixed part it met.
    fn unheld(&self, mut refusal: MateRefusal) -> MateRefusal {
        refusal.mates.retain(|name| !self.holds.contains(name));
        refusal
    }
}

/// How little a coordinate of a sub-assembly's frame moves, in millimetres, for the move to be
/// a solve's rounding and not something a mate asked for.
const STRAY: f64 = 1e-3;

/// How firmly a solve holds the frame of a flexible sub-assembly.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Hold {
    /// Where it is.
    Whole,
    /// At its turn.
    Turn,
    /// Not at all.
    Free,
}

/// Where each frame of a problem is held, and how firmly. No mate in the root need hold a
/// flexible sub-assembly, and a solve that only asks for the smallest change would spread it
/// over the sub-assembly's frame too. So every solve holds the frames, and lets one go only
/// when the mates cannot hold otherwise.
struct Frames<'a> {
    at: &'a BTreeMap<Body, Placement>,
    holds: BTreeMap<&'a Body, Hold>,
}

impl Frames<'_> {
    /// The nearest frame around `frame` that may move too. It carries `frame` along.
    fn around(&self, frame: &Body) -> Option<&Body> {
        self.holds.keys().rev().copied().find(|f| *f != frame && frame.starts_with(f))
    }

    /// Whether `frame` and all around it are held whole.
    fn still(&self, frame: &Body) -> bool {
        self.holds.iter().all(|(f, hold)| !frame.starts_with(f) || *hold == Hold::Whole)
    }

    /// Where `frame` sits, by `poses`, in the one around it.
    fn local(&self, frame: &Body, poses: &BTreeMap<Body, Placement>) -> Placement {
        match self.around(frame) {
            Some(a) => poses[a].inverse().compose(&poses[frame]),
            None => poses[frame],
        }
    }

    /// What holds them, for a solve to keep beside the mates.
    fn constraints(&self) -> Vec<Constraint> {
        let held = self.holds.iter().filter(|(_, hold)| **hold != Hold::Free);
        held.map(|(&frame, hold)| {
            let (mate, body, whole) = (String::from("sub-assembly frame"), frame.clone(), *hold == Hold::Whole);
            match self.around(frame).filter(|a| !self.still(a)) {
                None if whole => Constraint::Origin { mate, body, axes: true, at: self.at[frame] },
                None => {
                    let rotation = self.at[frame].rotation;
                    Constraint::Motion { mate, relation: Box::new(Relation::Rotation { body, rotation }) }
                }
                Some(a) => {
                    let (a, relative) = (a.clone(), self.local(frame, self.at));
                    if whole {
                        Constraint::Lock { mate, a, b: body, relative }
                    } else {
                        Constraint::Turn { mate, a, b: body, relative: relative.rotation }
                    }
                }
            }
        })
        .collect()
    }
}

/// What a problem moves, without its mates.
struct Moved {
    bodies: BTreeMap<Body, Placement>,
    ties: Ties,
    frames: BTreeSet<Body>,
    movers: usize,
}

/// An Origin mate as the solver reads it: on the root's origin, or on the frame of the
/// flexible sub-assembly that holds it, which moves.
fn origin(mate: String, body: Body, axes: bool, at: Placement, frame: Option<Body>) -> Constraint {
    match frame {
        None => Constraint::Origin { mate, body, axes, at },
        Some(a) if axes => Constraint::Lock { mate, a, b: body, relative: Placement::IDENTITY },
        Some(a) => {
            Constraint::Points { mate, a, point_a: LocalPoint::default(), b: body, point_b: LocalPoint::default() }
        }
    }
}

/// One side of a measurement.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ProofIdentity {
    /// The occurrence.
    pub path: OccurrencePath,
    /// The part.
    pub document: DocumentId,
    /// The accepted revision the proof is on.
    pub revision: ContentHash,
    /// That revision's geometry hash.
    pub geometry: ContentHash,
    /// The face's label at that revision.
    pub label: String,
    /// True when the source has moved on, so this proof is of the accepted revision only.
    pub retained: bool,
}

/// The signed distance between two parallel placed planes, from `a` along its outward
/// normal, on the placements in the assembly's root frame.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PlaneMeasurement {
    /// What is measured.
    pub quantity: &'static str,
    /// The unit.
    pub unit: &'static str,
    /// The frame.
    pub frame: &'static str,
    /// The first face.
    pub a: ProofIdentity,
    /// The second face.
    pub b: ProofIdentity,
    /// The placements it was measured on.
    pub placements: [Placement; 2],
    /// Exact or bounded.
    pub certainty: Certainty,
    /// The nearest double.
    pub value: f64,
    /// Lower bound, rounded outward.
    pub lo: f64,
    /// Upper bound, rounded outward.
    pub hi: f64,
    /// The exact value as a fraction.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub rational: String,
}

pub(crate) fn value_refusal(what: &str, message: String) -> MateRefusal {
    let code = match message.as_str() {
        "value cycle" | "value graph is too deep" => RefusalCode::ValueCycle,
        "incompatible units in sum" | "the input needs a length" => RefusalCode::UnitMismatch,
        _ => RefusalCode::InvalidValue,
    };
    MateRefusal::new(code, format!("{what}: {message}"))
}

fn mate_named<'a>(truth: &'a mut Assembly, name: &str) -> Result<&'a mut Mate, MateRefusal> {
    truth
        .mates
        .iter_mut()
        .find_map(|m| match m {
            MateEntry::Known(m) if m.name() == name => Some(m),
            _ => None,
        })
        .ok_or_else(|| MateRefusal::invalid(format!("no mate named {name}")))
}

fn check_new_name(truth: &Assembly, name: &str) -> Result<(), MateRefusal> {
    if name.trim().is_empty() {
        return Err(MateRefusal::invalid("a mate needs a name"));
    }
    if truth.known_mates().any(|m| m.name() == name) {
        return Err(MateRefusal::invalid(format!("the name {name} is already taken")));
    }
    Ok(())
}

/// `refusal` naming `mate`.
fn named(refusal: MateRefusal, mate: &str) -> MateRefusal {
    MateRefusal { mates: vec![mate.to_owned()], ..refusal }
}

/// A length with no reference to any value.
pub(super) fn literal(text: &str) -> Result<soliddraft_model::Expression, MateRefusal> {
    let none = ValueTable::default();
    let expression = none.parse(text).map_err(|e| value_refusal("the distance", e))?;
    none.length(&expression).map_err(|e| value_refusal("the distance", e))?;
    Ok(expression)
}

/// The length of a literal, in millimetres.
fn millimetres(literal: &soliddraft_model::Expression) -> f64 {
    ValueTable::default().length(literal).expect("a literal is a length")
}

/// A literal distance from a plane as it is kept, never negative, and whether it was given as
/// negative: the same distance on the other side.
fn to_side(text: &str) -> Result<(soliddraft_model::Expression, bool), MateRefusal> {
    let given = literal(text)?;
    let length = millimetres(&given);
    if length >= 0.0 {
        return Ok((given, false));
    }
    let bare = text.trim().trim_start_matches('-').trim();
    let bare = bare.strip_prefix('(').and_then(|inner| inner.strip_suffix(')')).unwrap_or(bare);
    let kept = literal(bare).ok().filter(|kept| millimetres(kept) == -length);
    Ok((kept.map_or_else(|| literal(&format!("{} mm", -length)), Ok)?, true))
}

/// The limits of a distance from a plane as they are kept, and whether they were given on the
/// other side.
fn limits_to_side(
    min: &str,
    max: &str,
) -> Result<(soliddraft_model::Expression, soliddraft_model::Expression, bool), MateRefusal> {
    let (low, high) = (literal(min)?, literal(max)?);
    check_limits(&low, &high)?;
    if millimetres(&low) < 0.0 && millimetres(&high) <= 0.0 {
        return Ok((to_side(max)?.0, to_side(min)?.0, true));
    }
    Ok((low, high, false))
}

impl AssemblyDocument {
    /// Runs `edit` on a copy of the truth, proves and solves the copy, and publishes it
    /// as one undo step. With `strict` a candidate that leaves any freedom is refused.
    pub(crate) fn transact<T>(
        &mut self,
        label: &str,
        strict: bool,
        edit: impl FnOnce(&mut AssemblyDocument, &mut Assembly) -> Result<T, MateRefusal>,
    ) -> Result<T, MateRefusal> {
        self.cancel_drag();
        self.finish_loading();
        let mut candidate = self.assembly.clone();
        let out = edit(self, &mut candidate)?;
        for mate in &mut candidate.mates {
            if let MateEntry::Known(mate) = mate {
                mate.store_what_it_reads();
            }
        }
        self.check_apart(&candidate)?;
        let accepted = self.assembly.clone();
        self.restart_reach();
        let solved = self.solve_change(&accepted, &candidate).map_err(|r| self.both_fixed(&candidate).unwrap_or(r))?;
        if strict && solved.status.remaining_dof > 0 {
            let free: Vec<String> = solved.status.free.iter().map(solver::describe).collect();
            return Err(MateRefusal {
                remaining_dof: Some(solved.status.remaining_dof),
                free: solved.status.free,
                ..MateRefusal::new(
                    RefusalCode::UnderConstrained,
                    format!(
                        "{} would remain: {}",
                        match solved.status.remaining_dof {
                            1 => "1 freedom".to_owned(),
                            n => format!("{n} freedoms"),
                        },
                        free.join(", ")
                    ),
                )
            });
        }
        let kept = crate::mates::bodies::locals(&Scope::new(&candidate, &self.table, &self.store), &solved.placements);
        crate::mates::bodies::keep(&mut candidate, kept);
        candidate.heading = solved.heading;
        let (mut candidate, reach) = self.within_reach(candidate);
        self.refresh_mechanical(&mut candidate, None)?;
        let mut status = solved.status;
        if !status.bounded.is_empty() {
            let problem = self.gather(&Scope::new(&candidate, &self.table, &self.store))?;
            status = self.verify_problem(problem)?;
        }
        if self.previewing {
            self.show_preview(label, candidate, status);
        } else if candidate != self.assembly && !self.publish(label, candidate)? {
            self.solver_status = Some(status);
        }
        self.add_reach(reach);
        Ok(out)
    }

    /// The refusal of a mate `truth` adds or changes between parts that are all fixed: neither
    /// can move, whatever else is chosen.
    fn both_fixed(&self, truth: &Assembly) -> Option<MateRefusal> {
        let scope = Scope::new(truth, &self.table, &self.store);
        let mut new = truth.known_mates().filter(|m| !self.assembly.known_mates().any(|old| old == *m));
        new.find_map(|mate| {
            let movers: BTreeSet<OccurrencePath> = mate.ends().iter().map(|e| scope.mover(e.path)).collect();
            if movers.len() < 2 || !movers.iter().all(|m| scope.fixed(m)) {
                return None;
            }
            let names: Vec<String> = movers.iter().map(|m| scope.name_of(m)).collect();
            let message = match &names[..] {
                [a, b] => format!("{a} and {b} are both fixed, so neither can move; float one of them first"),
                all => format!("{} are all fixed, so none can move; float one of them first", all.join(", ")),
            };
            Some(named(MateRefusal::new(RefusalCode::BothFixed, message), mate.name()))
        })
    }

    /// Refuses a mate `truth` adds between parts of one rigid sub-assembly: nothing in it
    /// can move, so the mate would hold or not whatever the solve did.
    fn check_apart(&self, truth: &Assembly) -> Result<(), MateRefusal> {
        let scope = Scope::new(truth, &self.table, &self.store);
        for mate in truth.known_mates().filter(|m| !self.assembly.known_mates().any(|old| old.id() == m.id())) {
            let ends = mate.ends();
            let movers: BTreeSet<OccurrencePath> = ends.iter().map(|e| scope.mover(e.path)).collect();
            if let (Some(mover), true) = (movers.first(), movers.len() == 1 && ends.len() > 1)
                && ends.iter().any(|e| e.path != mover)
            {
                let name = self.table.find(mover).map_or_else(|| mover.to_string(), |row| self.listed_label(row));
                return Err(named(
                    MateRefusal::invalid(format!(
                        "both parts are in {name}, which is rigid and moves as one body; make it flexible to mate \
                         its parts here"
                    )),
                    mate.name(),
                ));
            }
        }
        Ok(())
    }

    /// Makes the sub-assembly at `path` flexible, so its own mates join this assembly's
    /// solve and its parts move here, or rigid, one body in the pose its own file has. Each
    /// instance has its own setting and pose, kept in this assembly. A rigid one gives up
    /// the pose it had while flexible. One undo step; refused when the mates cannot hold on
    /// the result.
    pub fn set_flexible(&mut self, path: &OccurrencePath, flexible: bool) -> Result<(), MateRefusal> {
        let row = self.table.find(path).filter(|_| !path.is_root());
        let row = row.ok_or_else(|| MateRefusal::invalid(format!("the assembly has no occurrence {path}")))?;
        if !self.table.flags(row).has(Flags::ASSEMBLY) {
            return Err(MateRefusal::invalid(format!("{} is a part, not a subassembly", self.listed_label(row))));
        }
        if path.steps().iter().any(|s| s.member.is_some()) {
            return Err(MateRefusal::invalid("a pattern's copies are rigid; make the seed flexible instead"));
        }
        if self.is_flexible(path) == flexible {
            return Ok(());
        }
        let label = if flexible { "Make subassembly flexible" } else { "Make subassembly rigid" };
        self.transact(label, false, |doc, truth| {
            match Self::owner(path) {
                Ok(id) => {
                    let missing = || MateRefusal::invalid(format!("the assembly has no component {id}"));
                    truth.component_mut(id).ok_or_else(missing)?.rigid = !flexible;
                }
                Err(p) => {
                    truth.override_mut(&p).flexible = None;
                    // Only what differs from the file that places it is kept here.
                    if Scope::new(truth, &doc.table, &doc.store).flexible(&p) != flexible {
                        truth.override_mut(&p).flexible = Some(flexible);
                    }
                }
            }
            if !flexible {
                for o in truth.overrides.iter_mut().filter(|o| o.path.starts_with(path)) {
                    o.mechanical_angles.clear();
                    if o.path != *path {
                        o.placement = None;
                    }
                }
            }
            truth.prune_overrides();
            Ok(())
        })
    }

    /// Makes `candidate`, solved on the shapes shown, the truth as one undo step: what
    /// [`AssemblyDocument::take_poses`] takes. True when the cuts then changed a shape the
    /// mates read and they were solved again.
    pub(crate) fn publish(&mut self, label: &str, candidate: Assembly) -> Result<bool, MateRefusal> {
        self.cancel_drag();
        self.out_of_place = None;
        let mut edited = Edited::of(self.image(&[], &[]));
        self.take_poses(candidate, &mut edited);
        self.record(label, edited)
    }

    /// Proves every face `truth`'s mates name at the revisions it pins, and solves it.
    /// `truth` has the structure the document shows; its sub-assemblies bring their own
    /// mates.
    pub(crate) fn solve_truth(&mut self, truth: &Assembly) -> Result<Solved, MateRefusal> {
        let problem = self.gather(&Scope::new(truth, &self.table, &self.store))?;
        self.solve_problem(problem)
    }

    /// Stores on each root mate endpoint that reads an axis or a point the one proved on the
    /// shapes shown. Update proves the new support to solve on it, and the status reads what
    /// is stored, so the stored one must be the new one too.
    pub(crate) fn refresh_supports(&mut self) -> Result<(), MateRefusal> {
        let mut ends = Vec::new();
        {
            let scope = Scope::new(&self.assembly, &self.table, &self.store);
            for (i, entry) in self.assembly.mates.iter().enumerate() {
                let MateEntry::Known(m) = entry else { continue };
                // A mate that lost its face or edge, or is on a suppressed part, has
                // nothing here to prove.
                if self.assembly.unresolved_mates.contains(&m.id()) || scope.left_out(&OccurrencePath::root(), m) {
                    continue;
                }
                for (j, e) in m.faces().into_iter().enumerate() {
                    if e.support.is_some() {
                        ends.push((i, j, self.end_of(&scope, e.path.clone(), e, m.name())?));
                    }
                }
            }
        }
        for (i, j, end) in ends {
            let source = self.rebased(&end);
            let support = match self.stored_end(&source, &end.entity, end.support.as_ref()) {
                // The solve kept a mate that cannot be read as it was, and so is what it stores.
                Err(refusal) if refusal.code == RefusalCode::ProofUnavailable => continue,
                support => support?,
            };
            if let MateEntry::Known(m) = &mut self.assembly.mates[i] {
                m.faces_mut()[j].support = support;
                m.store_what_it_reads();
            }
        }
        Ok(())
    }

    /// Proves the faces `problem` reads and solves it.
    pub(super) fn prove_problem(&mut self, mut problem: Problem) -> Result<ProvenProblem, MateRefusal> {
        let unread = self.hold_unread(&mut problem)?;
        let mut dangling: Vec<(String, String)> = Vec::new();
        let proven = ProvenProblem::of(problem, |mate, end| match self.read_end(mate, end) {
            Ok(read) => Ok(Some(read)),
            Err(r) if r.code == RefusalCode::DanglingReference => {
                let at =
                    format!("{}: occurrence {}, {}: {}", end.source.path, end.body, end.entity.describe(), r.message);
                dangling.push((mate.to_owned(), at));
                Ok(None)
            }
            Err(r) => Err(MateRefusal { mates: vec![mate.to_owned()], ..r }),
        })?;
        if !dangling.is_empty() {
            let mut mates: Vec<String> = dangling.iter().map(|(m, _)| m.clone()).collect();
            mates.dedup();
            let list: Vec<&str> = dangling.iter().map(|(_, at)| at.as_str()).collect();
            let message = format!("{}; mates {}", list.join("; "), mates.join(", "));
            return Err(MateRefusal { mates, ..MateRefusal::new(RefusalCode::DanglingReference, message) });
        }
        Ok(ProvenProblem { unread, ..proven })
    }

    /// Puts in place of each mate of `problem` whose part cannot be read what keeps its parts to
    /// each other as they were when it last held, so that the others are solved. One that is new,
    /// asks something else now or reads another revision of a part may not hold there, and
    /// refuses. Gives those kept, by the part that is why.
    fn hold_unread(&mut self, problem: &mut Problem) -> Result<BTreeMap<String, BTreeSet<String>>, MateRefusal> {
        let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for mate in std::mem::take(&mut problem.mates) {
            let Some((part, refusal)) = self.unread_end(&mate) else {
                problem.mates.push(mate);
                continue;
            };
            let mut now = problem.bodies.clone();
            problem.ties.spread(&mut now);
            // Where the parts of another document start is what it has for them, which must be
            // where the mate held here.
            let kept = self.accepted_mates().and_then(|(held, other)| held.keeping(&mate, &now, other));
            let Some((kept, starts)) = kept else { return Err(named(refusal, mate.name())) };
            for (body, at) in starts {
                let (mover, at) = match problem.ties.0.get(&body) {
                    Some((mover, relative)) => (mover.clone(), at.compose(&relative.inverse())),
                    None => (body, at),
                };
                problem.bodies.insert(mover, at);
            }
            out.entry(part).or_default().insert(mate.name().to_owned());
            problem.mates.extend(kept);
        }
        Ok(out)
    }

    /// The part of `mate` that cannot be read, by name, and why.
    fn unread_end(&mut self, mate: &Gathered) -> Option<(String, MateRefusal)> {
        let Gathered::Between { mate: name, ends, .. } = mate else { return None };
        ends.iter().find_map(|end| {
            let shape = end.support.as_ref().and_then(StoredSupport::shape);
            if self.is_proved(&end.source, &end.entity, shape) {
                return None;
            }
            let refusal = self.read_end(name, end).err()?;
            (refusal.code == RefusalCode::ProofUnavailable).then(|| (self.source_name(&end.source), refusal))
        })
    }

    /// The mates of the assembly that was accepted before what is being solved, and whether that
    /// is another document than this one.
    fn accepted_mates(&mut self) -> Option<(Arc<Held>, bool)> {
        match &self.held_by {
            HeldBy::Unknown => None,
            HeldBy::Other(held) => Some((held.clone(), true)),
            HeldBy::This(Some((revision, held))) if revision == self.assembly.revision() => Some((held.clone(), false)),
            HeldBy::This(_) => {
                let held = Arc::new(self.held_now());
                self.held_by = HeldBy::This(Some((self.revision(), held.clone())));
                Some((held, false))
            }
        }
    }

    /// Whether every mate solved here holds where the parts are now. Refuses when that cannot be
    /// told.
    pub(crate) fn mates_hold(&mut self) -> Result<bool, MateRefusal> {
        let problem = self.gather(&Scope::new(&self.assembly, &self.table, &self.store))?;
        if problem.mates.is_empty() {
            return Ok(true);
        }
        let mut p = self.prove_problem(problem)?;
        let bodies = p.bodies.clone();
        p.count_turns(&bodies);
        Ok(motion::holds(&bodies, &p.mated(false)))
    }

    pub(crate) fn verify_problem(&mut self, problem: Problem) -> Result<SolverStatus, MateRefusal> {
        let p = self.prove_problem(problem)?;
        self.verify(p)
    }

    /// The status of `p` where its parts are.
    pub(super) fn verify(&mut self, mut p: ProvenProblem) -> Result<SolverStatus, MateRefusal> {
        let bodies = p.bodies.clone();
        p.status(&bodies, self.last_groups()).map_err(|r| p.unheld(r))
    }

    /// Where `truth` has the movers of `p`, when it has them all.
    fn placed_by(&self, truth: &Assembly, p: &ProvenProblem) -> Option<BTreeMap<Body, Placement>> {
        let scope = Scope::new(truth, &self.table, &self.store);
        p.bodies.keys().map(|b| Some((b.clone(), scope.world(b)?))).collect()
    }

    /// Solves `after`, which differs from the accepted `before` in its mates' values: a closed
    /// loop or coupled joints they drive follow them from where they are, so a loop cannot come
    /// out the other way round and a joint loses no turn.
    pub(crate) fn solve_change(&mut self, before: &Assembly, after: &Assembly) -> Result<Solved, MateRefusal> {
        let (mut p, went) = self.follow_change(before, after).map_err(|r| match r.reached {
            Some(reached) => MateRefusal { message: format!("{} {reached}% of the way", r.message), ..r },
            None => r,
        })?;
        let status = p.status(&went.poses, &mut self.groups).map_err(|r| p.unheld(r))?;
        Ok(Solved { placements: went.poses, heading: went.heading, status })
    }

    /// [`AssemblyDocument::solve_change`] for one step of a motion: where the movers go,
    /// without their freedoms. A mechanism passes places where those cannot be counted, such
    /// as a dead centre, and its mates hold there all the same.
    pub(crate) fn solve_step(&mut self, before: &Assembly, after: &Assembly) -> Result<Went, MateRefusal> {
        Ok(self.follow_change(before, after)?.1)
    }

    /// Proves that every mate of `truth` holds where it places the parts.
    pub(crate) fn certify_truth(&mut self, truth: &Assembly) -> Result<(), MateRefusal> {
        let mut p = self.asked(truth)?;
        let bodies = p.bodies.clone();
        p.count_turns(&bodies);
        motion::proved(&bodies, &p.mated(false)).map_err(|r| p.unheld(r))
    }

    fn follow_change(&mut self, before: &Assembly, after: &Assembly) -> Result<(ProvenProblem, Went), MateRefusal> {
        let mut p = self.asked(after)?;
        // Turns are counted where the mates held, not where a move wishes a part. A motion that
        // was solved already holds where it is, with its own count.
        if !motion::holds(&p.bodies, &p.mated(false))
            && let Some(held) = self.placed_by(before, &p)
        {
            p.count_turns(&held);
        }
        let changed = before.values != after.values || before.mates != after.mates;
        let from = if changed && !before.mates.is_empty() {
            self.asked(before).ok().filter(|b| b.bodies == p.bodies && b.ties == p.ties).map(|mut b| {
                let bodies = b.bodies.clone();
                b.count_turns(&bodies);
                b
            })
        } else {
            None
        };
        let solve = |hold: &[Constraint]| {
            let (constraints, explain) = p.beside(hold);
            let from = from.as_ref().map(|from| from.beside(hold).0);
            motion::followed(&p.bodies, from.as_deref(), &p.holding(&constraints, explain), &after.heading)
        };
        let went = p.settled(&p.bodies, [&BTreeSet::new(); 2], solve, |_| true).map_err(|r| p.unheld(r))?;
        Ok((p, went))
    }

    pub(crate) fn solve_problem(&mut self, problem: Problem) -> Result<Solved, MateRefusal> {
        let mut p = self.prove_problem(problem)?;
        let bodies = p.bodies.clone();
        p.count_turns(&bodies);
        let heading = self.assembly.heading.clone();
        let solve = |hold: &[Constraint]| {
            let (constraints, explain) = p.beside(hold);
            motion::followed(&p.bodies, None, &p.holding(&constraints, explain), &heading)
        };
        let went = p.settled(&p.bodies, [&BTreeSet::new(); 2], solve, |_| true).map_err(|r| p.unheld(r))?;
        let status = p.status(&went.poses, &mut self.groups).map_err(|r| p.unheld(r))?;
        Ok(Solved { placements: went.poses, heading: went.heading, status })
    }

    /// Where `truth` puts the movers, which has `moved`, `path` among them, where they are wished and
    /// everything else as `before` has it.
    pub(crate) fn solve_drag_truth(
        &mut self,
        before: &Assembly,
        truth: &Assembly,
        path: &Body,
        moved: &BTreeSet<Body>,
        wanted: Wanted,
    ) -> Result<Went, MateRefusal> {
        let mut p = self.asked(truth)?;
        p.take_frames(moved, &Scope::new(truth, &self.table, &self.store))?;
        // Where the movers were: a closed loop follows the wish from there.
        let held = self.placed_by(before, &p).unwrap_or_else(|| p.bodies.clone());
        p.count_turns(&held);
        let wish = match wanted {
            Wanted::Place { .. } => p.bodies.get(path).copied(),
            Wanted::Pull { pull, .. } => held.get(path).map(|at| pull.placed(at)),
        };
        // A part of a flexible sub-assembly moves in it while it can; only when nothing there
        // gives does the sub-assembly come along.
        let gives = |placed: &BTreeMap<Body, Placement>| {
            let still = |a: &Placement, b: &Placement| {
                a.translation.distance(b.translation) <= 1e-9 && 1.0 - a.rotation.dot(b.rotation).abs() <= 1e-15
            };
            wish.as_ref().is_none_or(|at| still(&held[path], at) || !still(&held[path], &placed[path]))
        };
        let solve = |hold: &[Constraint]| {
            let (constraints, _) = p.beside(hold);
            match wanted {
                Wanted::Place { previous } => p.dragged(&constraints, &held, path, previous, &before.heading),
                Wanted::Pull { pull, freedom } => {
                    let mated = p.holding(&constraints, false);
                    let (went, left) = motion::pulled(&held, &mated, path, pull, &before.heading)?;
                    freedom.set(freedom.get().max(left));
                    Ok(went)
                }
            }
        };
        // What is moved goes where its own mates let it, and what is in it comes after.
        let go: BTreeSet<Body> = mechanism::carried(&p.bodies, moved).into_keys().cloned().collect();
        // Where everything that goes along can go as it is wished, it does.
        let asked = matches!(wanted, Wanted::Place { .. }) && go.len() > moved.len();
        let asked = (asked && motion::holds(&p.bodies, &p.mated(false))).then(|| Went::from(p.bodies.clone()));
        let within = || {
            let whole = p.framed(&held, &go).constraints();
            let went = if whole.is_empty() { None } else { solve(&whole).ok() };
            went.filter(|went| gives(&went.poses))
        };
        // Then as little as can be gives way: the sub-assemblies beside it, the one it is in as a
        // whole, those beside that, and so on outwards.
        let wider = || {
            let around: Vec<&Body> = p.frames.iter().rev().filter(|f| *f != path && path.starts_with(f)).collect();
            let beside = p.frames.iter().filter(|f| !go.contains(*f)).count() > around.len();
            (0..around.len()).find_map(|n| {
                let stay: BTreeSet<Body> = around[n..].iter().copied().cloned().collect();
                let others = || p.settled(&held, [&go, &stay], solve, gives).ok().filter(|went| gives(&went.poses));
                let whole = || {
                    let went = p.along(&held, path, around[n], wish?).filter(gives).map(Went::from)?;
                    if let Wanted::Pull { freedom, .. } = wanted {
                        freedom.set(Freedom::Asked);
                    }
                    Some(went)
                };
                if n > 0 || beside { others().or_else(whole) } else { whole() }
            })
        };
        let went = match asked.or_else(within).or_else(wider) {
            Some(went) => went,
            None => p.settled(&held, [&go, &BTreeSet::new()], solve, gives).map_err(|r| p.unheld(r))?,
        };
        let went = p.taken_along(went, &held, moved, path, &before.heading);
        p.count_turns(&went.poses);
        let mut poses = motion::solve(&went.poses, &p.mated(true)).map_err(|r| p.unheld(r))?;
        // They are proved there. A pose whose freedoms cannot be counted is refused too, unless that
        // was for how far the mates may miss: two that ask the same then look like two that do not.
        p.count_turns(&poses);
        let mut counted = motion::countable(&poses, &p.mated(true), self.last_groups());
        if counted.as_ref().is_err_and(|r| r.code == RefusalCode::UncertainRank)
            && let Some(finer) = motion::refined(&poses, &p.mated(false))
        {
            poses = finer;
            p.count_turns(&poses);
            counted = motion::countable(&poses, &p.mated(true), self.last_groups());
        }
        counted.map_err(|r| p.unheld(r))?;
        let heading = before.heading.clone().and(went.heading).at(&poses);
        Ok(Went { heading, poses })
    }

    /// The accepted assembly's status when it is known without working it out.
    pub fn known_solver(&self) -> Option<&SolverStatus> {
        self.solver_status.as_ref()
    }

    /// The accepted assembly's status. Exact groups need stored definitions only;
    /// bounded groups re-prove residuals at their accepted pose.
    pub fn solver(&mut self) -> SolverStatus {
        if let Some(s) = &self.solver_status {
            return s.clone();
        }
        if let Some(why) = &self.out_of_place {
            return SolverStatus::error(why.clone());
        }
        let status = match self.read_status() {
            Ok(Some(status)) => status,
            Ok(None) => self
                .gather(&Scope::new(&self.assembly, &self.table, &self.store))
                .and_then(|p| self.prove_problem(p))
                .map(|mut p| p.standing(&mut self.groups))
                .unwrap_or_else(|r| SolverStatus::error(r.to_string())),
            Err(error) => SolverStatus::error(error),
        };
        self.solver_status = Some(status.clone());
        status
    }

    /// The status by what the mates store, when that tells it. A mate stores no place for a plane, so
    /// one between planes is tested once they have been read, and until then only counted.
    fn read_status(&mut self) -> Result<Option<SolverStatus>, String> {
        let problem = self.gather(&Scope::new(&self.assembly, &self.table, &self.store)).map_err(|r| r.to_string())?;
        let mut unstored = false;
        let mut untold = BTreeSet::new();
        let mut p = ProvenProblem::of(problem, |mate, end| {
            let shape = end.support.as_ref().and_then(StoredSupport::shape);
            if matches!(end.support, None | Some(StoredSupport::Profile { .. })) {
                if self.is_proved(&end.source, &end.entity, shape)
                    && let Ok(read) = self.read_end(mate, end)
                {
                    return Ok(Some(read));
                }
                untold.insert(mate.to_owned());
            }
            let read = stored_read(end);
            unstored |= read.is_none();
            Ok(read)
        })
        .map_err(|r| r.to_string())?;
        if unstored {
            return Err("a mate's face has no stored normal, axis or point".into());
        }
        p.untold = untold;
        if motion::needs_motion(&p.bodies, &p.mated(false)) {
            return Ok(None);
        }
        Ok(Some(p.standing(&mut Groups::default())))
    }

    /// What `end` reads at `source`: its profile or slot when it stored one, else its
    /// plane, axis or point.
    fn read_end(&mut self, mate: &str, end: &End) -> Result<Read, MateRefusal> {
        let shape = end.support.as_ref().and_then(StoredSupport::shape);
        // A proof is of a revision, whatever file holds it, so only a new one looks for that.
        let known = self.is_proved(&end.source, &end.entity, shape);
        let source = &if known { end.source.clone() } else { self.rebased(end) };
        match shape {
            Some(kind) => {
                Ok(read_shape(end.body.clone(), self.prove_shape(source, &end.entity, kind, end.support.as_ref())?))
            }
            None => read_of(mate, end.body.clone(), &self.prove_support(source, &end.entity, end.support.as_ref())?),
        }
    }

    /// Whether a solve first has parts to rebuild, to read the faces its mates are on. That takes
    /// far longer than a frame, once for each revision of a part.
    pub fn solve_reads_parts(&self) -> bool {
        let unread = |end: &End| {
            let shape = end.support.as_ref().and_then(StoredSupport::shape);
            !self.is_proved(&end.source, &end.entity, shape)
        };
        self.gather(&Scope::new(&self.assembly, &self.table, &self.store)).is_ok_and(|problem| {
            let mut all = problem.mates.iter().chain(&problem.holds);
            all.any(|mate| matches!(mate, Gathered::Between { ends, .. } if ends.iter().any(unread)))
        })
    }

    /// What a mate stores for `entity` at `source`, proving it as `stored` was proved.
    fn stored_end(
        &mut self,
        source: &DocRef,
        entity: &Entity,
        stored: Option<&StoredSupport>,
    ) -> Result<Option<StoredSupport>, MateRefusal> {
        match stored.and_then(StoredSupport::shape) {
            Some(kind) => Ok(Some(self.prove_shape(source, entity, kind, stored)?.stored())),
            None => Ok(self.prove_support(source, entity, stored)?.stored()),
        }
    }

    /// How many parts were rebuilt so far to prove planes.
    pub fn parts_rebuilt_for_proofs(&self) -> usize {
        self.proofs.built
    }

    /// The reference of the part at `path`, as the assembly holding it has it and as the
    /// root's folder finds it.
    fn part_at(&self, truth: &Assembly, path: &OccurrencePath) -> Result<(DocRef, DocRef), MateRefusal> {
        if let ([_], Some(id)) = (path.steps(), super::holder(path)) {
            let scope = Scope::new(truth, &self.table, &self.store);
            let source = scope.shown(path, Self::part_source(truth, id)?);
            return Ok((source.clone(), source));
        }
        let scope = Scope::new(truth, &self.table, &self.store);
        let held = scope.part_source(path)?;
        let found = self.rebased_source(&held, &scope.chain(path));
        Ok((held, found))
    }

    fn part_endpoint(&self, truth: &Assembly, path: &OccurrencePath) -> Result<PartEndpoint, MateRefusal> {
        let (source, _) = self.part_at(truth, path)?;
        let document = source.id.ok_or_else(|| MateRefusal::invalid("the source has no document id"))?;
        Ok(PartEndpoint { path: path.clone(), document, configuration: source.configuration })
    }

    pub(super) fn endpoint(
        &mut self,
        truth: &Assembly,
        selector: &EndpointSelector,
    ) -> Result<FaceEndpoint, MateRefusal> {
        self.endpoint_as(truth, selector, None, "")
    }

    /// An endpoint that reads a profile or a slot when `shape` says so, else its plane, axis
    /// or point. A profile or slot it cannot read is refused naming `mate`.
    fn endpoint_as(
        &mut self,
        truth: &Assembly,
        selector: &EndpointSelector,
        shape: Option<ShapeKind>,
        mate: &str,
    ) -> Result<FaceEndpoint, MateRefusal> {
        let (held, source) = self.part_at(truth, &selector.path)?;
        let entity = self.select(&source, &selector.face)?;
        let document = source.id.ok_or_else(|| MateRefusal::invalid("the source has no document id"))?;
        let support = match shape {
            Some(kind) => Some(self.prove_shape(&source, &entity, kind, None).map_err(|r| named(r, mate))?.stored()),
            None => self.stored_support(&source, &entity)?,
        };
        Ok(FaceEndpoint { path: selector.path.clone(), document, configuration: held.configuration, entity, support })
    }

    fn identity(
        &self,
        path: &OccurrencePath,
        source: &DocRef,
        proof: &PlaneProof,
    ) -> Result<ProofIdentity, MateRefusal> {
        let retained = key_of(source)
            .and_then(|k| self.store.find(&k))
            .is_some_and(|d| !matches!(self.store.get(d).freshness, Freshness::Current | Freshness::Unchecked));
        Ok(ProofIdentity {
            path: path.clone(),
            document: proof.document,
            revision: proof.revision.clone(),
            geometry: proof.geometry.clone(),
            label: proof.label.clone(),
            retained,
        })
    }

    fn measure(&mut self, a: &FaceEndpoint, b: &FaceEndpoint) -> Result<PlaneMeasurement, MateRefusal> {
        let (ea, eb, placements) = {
            let scope = Scope::new(&self.assembly, &self.table, &self.store);
            let world = |e: &FaceEndpoint| {
                scope.world(&e.path).ok_or_else(|| MateRefusal::invalid(format!("no occurrence at {}", e.path)))
            };
            let placements = [world(a)?, world(b)?];
            (self.end_of(&scope, a.path.clone(), a, "")?, self.end_of(&scope, b.path.clone(), b, "")?, placements)
        };
        let (ra, rb) = (self.rebased(&ea), self.rebased(&eb));
        let (pa, pb) = (self.prove(&ra, &a.entity)?, self.prove(&rb, &b.entity)?);
        let (certainty, value, lo, hi, rational) = match signed_gap(&pa, &pb, &placements) {
            Ok(gap) => {
                let value = solver::nearest(&gap);
                let (mut lo, mut hi) = (value, value);
                if solver::exact(lo).is_some_and(|r| r > gap) {
                    lo = lo.next_down();
                }
                if solver::exact(hi).is_some_and(|r| r < gap) {
                    hi = hi.next_up();
                }
                (Certainty::Exact, value, lo, hi, solver::text(&gap))
            }
            Err(r) if r.code == RefusalCode::UnsupportedPlacement => {
                let p = |v: &PlaneProof| LocalPlane {
                    normal: v.plane.normal(),
                    offset: solver::rational(&v.plane.offset).expect("proved rational").into(),
                };
                let (value, lo, hi) = motion::measure_gap(&p(&pa), &p(&pb), &placements)?;
                (Certainty::Bounded, value, lo, hi, String::new())
            }
            Err(r) => return Err(r),
        };
        Ok(PlaneMeasurement {
            quantity: "signed_support_plane_distance",
            unit: "mm",
            frame: "root",
            a: self.identity(&a.path, &ra, &pa)?,
            b: self.identity(&b.path, &rb, &pb)?,
            placements,
            certainty,
            value,
            lo,
            hi,
            rational,
        })
    }

    /// The plane of the planar face `selector` names, in the root's frame: a point on it
    /// and its outward normal.
    pub(crate) fn face_plane(
        &mut self,
        selector: &EndpointSelector,
    ) -> Result<(glam::DVec3, glam::DVec3), MateRefusal> {
        let truth = self.assembly.clone();
        let endpoint = self.endpoint(&truth, selector)?;
        let (end, world) = {
            let scope = Scope::new(&self.assembly, &self.table, &self.store);
            let world = scope.world(&endpoint.path);
            let world = world.ok_or_else(|| MateRefusal::invalid(format!("no occurrence at {}", endpoint.path)))?;
            (self.end_of(&scope, endpoint.path.clone(), &endpoint, "")?, world)
        };
        let source = self.rebased(&end);
        let proof = self.prove(&source, &endpoint.entity)?;
        let normal = glam::DVec3::from_array(proof.plane.normal().map(f64::from));
        let offset = solver::rational(&proof.plane.offset).map(|v| solver::nearest(&v));
        let offset = offset.ok_or_else(|| MateRefusal::invalid("the face's plane could not be read"))?;
        Ok((world.apply(normal * offset), world.rotate(normal)))
    }

    /// Measures the signed distance between two faces' planes. Changes no truth.
    pub fn measure_planes(
        &mut self,
        a: &EndpointSelector,
        b: &EndpointSelector,
    ) -> Result<PlaneMeasurement, MateRefusal> {
        self.finish_loading();
        let truth = self.assembly.clone();
        let (a, b) = (self.endpoint(&truth, a)?, self.endpoint(&truth, b)?);
        self.measure(&a, &b)
    }

    /// What each mate between faces measures on the accepted placements, by proof: the
    /// signed gap for those between parallel planes, and nothing but the proofs for a
    /// Perpendicular. A mate whose proof cannot be had says why; the accepted pose stands.
    pub fn mate_measurements(&mut self) -> Vec<(MateId, Result<Option<PlaneMeasurement>, MateRefusal>)> {
        let mates: Vec<Mate> = self.assembly.known_mates().cloned().collect();
        mates
            .iter()
            .filter(|m| !m.faces().is_empty())
            .map(|m| {
                let planes = m.faces().iter().all(|e| e.support.is_none() && e.entity.stored_normal().is_some());
                let measured = match m.measured() {
                    Some([a, b]) if planes => self.measure(a, b).map(Some),
                    _ => self.prove_ends(m).map(|()| None),
                };
                (m.id(), measured)
            })
            .collect()
    }

    /// Proves every face a mate names, on the accepted placements' revisions.
    fn prove_ends(&mut self, mate: &Mate) -> Result<(), MateRefusal> {
        let ends = {
            let scope = Scope::new(&self.assembly, &self.table, &self.store);
            let mut ends = Vec::new();
            for e in mate.faces() {
                ends.push(self.end_of(&scope, e.path.clone(), e, mate.name())?);
            }
            ends
        };
        for end in &ends {
            let source = self.rebased(end);
            self.stored_end(&source, &end.entity, end.support.as_ref())?;
        }
        Ok(())
    }

    /// Adds a signed angle about an explicitly named plane normal or axis direction.
    pub fn mate_angle(
        &mut self,
        name: &str,
        a: &EndpointSelector,
        b: &EndpointSelector,
        reference: &EndpointSelector,
        degrees: f64,
        strict: bool,
    ) -> Result<MateId, MateRefusal> {
        check_degrees(degrees)?;
        self.transact("Angle mate", strict, |doc, truth| {
            check_new_name(truth, name)?;
            if a.path == b.path {
                return Err(MateRefusal::invalid("an Angle relates two different parts"));
            }
            let (a, b, reference) = (doc.endpoint(truth, a)?, doc.endpoint(truth, b)?, doc.endpoint(truth, reference)?);
            let id = MateId(truth.take_id());
            truth.mates.push(MateEntry::Known(Mate::Angle { id, name: name.into(), a, b, reference, degrees }));
            Ok(id)
        })
    }

    /// Adds inclusive signed angle limits, with the same reference direction as Angle.
    pub fn mate_limit_angle(
        &mut self,
        name: &str,
        a: &EndpointSelector,
        b: &EndpointSelector,
        reference: &EndpointSelector,
        limits: [f64; 2],
        strict: bool,
    ) -> Result<MateId, MateRefusal> {
        check_angle_limits(limits)?;
        self.transact("Limit angle mate", strict, |doc, truth| {
            check_new_name(truth, name)?;
            if a.path == b.path {
                return Err(MateRefusal::invalid("a Limit Angle relates two different parts"));
            }
            let (a, b, reference) = (doc.endpoint(truth, a)?, doc.endpoint(truth, b)?, doc.endpoint(truth, reference)?);
            let id = MateId(truth.take_id());
            truth.mates.push(MateEntry::Known(Mate::LimitAngle {
                id,
                name: name.into(),
                a,
                b,
                reference,
                min_degrees: limits[0],
                max_degrees: limits[1],
            }));
            Ok(id)
        })
    }

    /// Adds an Origin mate on a component. One undo step.
    pub fn mate_origin(
        &mut self,
        name: &str,
        component: ComponentId,
        align_axes: bool,
        strict: bool,
    ) -> Result<MateId, MateRefusal> {
        self.transact("Origin mate", strict, |_, truth| {
            check_new_name(truth, name)?;
            if truth.component(component).is_none() {
                return Err(MateRefusal::invalid(format!("the assembly has no component {component}")));
            }
            let id = MateId(truth.take_id());
            truth.mates.push(MateEntry::Known(Mate::Origin { id, name: name.into(), component, align_axes }));
            Ok(id)
        })
    }

    /// Adds a distance mate between two faces. One undo step. Partial mates are accepted
    /// unless `strict` asks for a fully constrained result.
    pub fn mate_distance(
        &mut self,
        name: &str,
        a: &EndpointSelector,
        b: &EndpointSelector,
        distance: &str,
        alignment: Alignment,
        strict: bool,
    ) -> Result<MateId, MateRefusal> {
        self.mate_faces(name, [a, b], alignment, Some(distance), strict)
    }

    /// Puts two faces on one plane. One undo step. Partial mates are accepted unless
    /// `strict` asks for a fully constrained result.
    pub fn mate_coincident(
        &mut self,
        name: &str,
        a: &EndpointSelector,
        b: &EndpointSelector,
        alignment: Alignment,
        strict: bool,
    ) -> Result<MateId, MateRefusal> {
        self.mate_faces(name, [a, b], alignment, None, strict)
    }

    /// Keeps two faces' planes parallel, their normals as `alignment` says. One undo step.
    pub fn mate_parallel(
        &mut self,
        name: &str,
        a: &EndpointSelector,
        b: &EndpointSelector,
        alignment: Alignment,
        strict: bool,
    ) -> Result<MateId, MateRefusal> {
        self.mate_between("Parallel mate", name, [a, b], strict, |id, name, [a, b]| {
            Ok(Mate::Parallel { id, name, a, b, alignment })
        })
    }

    /// Keeps two faces' planes at right angles. One undo step.
    pub fn mate_perpendicular(
        &mut self,
        name: &str,
        a: &EndpointSelector,
        b: &EndpointSelector,
        strict: bool,
    ) -> Result<MateId, MateRefusal> {
        self.mate_between("Perpendicular mate", name, [a, b], strict, |id, name, [a, b]| {
            Ok(Mate::Perpendicular { id, name, a, b })
        })
    }

    /// Puts a tab between the two faces of a groove. `alignment` relates `tab[0]`'s normal to
    /// `groove[0]`'s. One undo step.
    pub fn mate_width(
        &mut self,
        name: &str,
        groove: [&EndpointSelector; 2],
        tab: [&EndpointSelector; 2],
        alignment: Alignment,
        width: &WidthInput,
        strict: bool,
    ) -> Result<MateId, MateRefusal> {
        self.transact("Width mate", strict, |doc, truth| {
            check_new_name(truth, name)?;
            if groove[0].path != groove[1].path || tab[0].path != tab[1].path {
                return Err(MateRefusal::invalid("a groove's two faces are on one component, and a tab's on one"));
            }
            if groove[0].path == tab[0].path {
                return Err(MateRefusal::invalid("a mate ties two different components"));
            }
            let constraint = match width {
                WidthInput::Free => WidthConstraint::Free,
                WidthInput::Centered => WidthConstraint::Centered,
                WidthInput::Dimension { distance, flipped } => {
                    WidthConstraint::Dimension { distance: literal(distance)?, flipped: *flipped }
                }
                WidthInput::Percent { percent, flipped } => {
                    WidthConstraint::Percent { percent: check_percent(*percent)?, flipped: *flipped }
                }
            };
            let groove = [doc.endpoint(truth, groove[0])?, doc.endpoint(truth, groove[1])?];
            let tab = [doc.endpoint(truth, tab[0])?, doc.endpoint(truth, tab[1])?];
            if groove[0].entity == groove[1].entity || tab[0].entity == tab[1].entity {
                return Err(MateRefusal::invalid("a groove and a tab each have two different faces"));
            }
            let id = MateId(truth.take_id());
            truth.mates.push(MateEntry::Known(Mate::Width {
                id,
                name: name.into(),
                groove,
                tab,
                alignment,
                constraint,
            }));
            Ok(id)
        })
    }

    /// Locks `b` where it is relative to `a`, exactly for cube placements or with a
    /// certified residual bound for general placements. One undo step.
    pub fn mate_lock(
        &mut self,
        name: &str,
        a: impl Into<OccurrencePath>,
        b: impl Into<OccurrencePath>,
        strict: bool,
    ) -> Result<MateId, MateRefusal> {
        let (a, b) = (a.into(), b.into());
        self.transact("Lock mate", strict, |doc, truth| {
            check_new_name(truth, name)?;
            if a == b {
                return Err(MateRefusal::invalid("a mate ties two different components"));
            }
            let end = |path: &OccurrencePath| -> Result<(PartEndpoint, Placement), MateRefusal> {
                let end = doc.part_endpoint(truth, path)?;
                let at = Scope::new(truth, &doc.table, &doc.store).world(path);
                Ok((end, at.ok_or_else(|| MateRefusal::invalid(format!("no occurrence at {path}")))?))
            };
            let ((ea, pa), (eb, pb)) = (end(&a)?, end(&b)?);
            let relative = relative_lock(name, &pa, &pb)?;
            let id = MateId(truth.take_id());
            truth.mates.push(MateEntry::Known(Mate::Lock { id, name: name.into(), a: ea, b: eb, relative }));
            Ok(id)
        })
    }

    /// Puts `b`'s axis on `a`'s line, a point on an axis, or two points on one. `alignment`
    /// relates two axes' directions and is not stored where a point is involved. With
    /// `lock_rotation` the turn about the axis is held where the solve leaves it, which
    /// must be a quarter-turn rotation from `a`. One undo step.
    pub fn mate_concentric(
        &mut self,
        name: &str,
        a: &EndpointSelector,
        b: &EndpointSelector,
        alignment: Alignment,
        lock_rotation: bool,
        strict: bool,
    ) -> Result<MateId, MateRefusal> {
        self.transact("Concentric mate", strict, |doc, truth| {
            check_new_name(truth, name)?;
            if a.path == b.path {
                return Err(MateRefusal::invalid("a mate ties two different components"));
            }
            let (a, b) = (doc.endpoint(truth, a)?, doc.endpoint(truth, b)?);
            let axis = |e: &FaceEndpoint| match &e.support {
                Some(StoredSupport::Axis { .. }) => true,
                Some(StoredSupport::Enclosed { support }) => {
                    matches!(support.as_ref(), soliddraft_kernel_api::EnclosedSupport::Axis { .. })
                }
                _ => false,
            };
            let axes = axis(&a) && axis(&b);
            if lock_rotation && !axes {
                return Err(MateRefusal::invalid(
                    "Lock rotation takes two round faces or straight edges, not a ball or a corner",
                ));
            }
            let id = MateId(truth.take_id());
            let alignment = axes.then_some(alignment);
            let paths = [a.path.clone(), b.path.clone()];
            truth.mates.push(MateEntry::Known(Mate::Concentric {
                id,
                name: name.into(),
                a,
                b,
                alignment,
                lock_rotation: None,
            }));
            if lock_rotation {
                let turn = doc.solved_turn(truth, &paths, name)?;
                if let Mate::Concentric { lock_rotation, .. } = mate_named(truth, name)? {
                    *lock_rotation = Some(turn);
                }
            }
            Ok(id)
        })
    }

    /// Lays a cylinder or sphere against a plane, one radius from it, or against another one.
    /// The flat one may be either end. One undo step.
    pub fn mate_tangent(
        &mut self,
        name: &str,
        a: &EndpointSelector,
        b: &EndpointSelector,
        alignment: Alignment,
        strict: bool,
    ) -> Result<MateId, MateRefusal> {
        self.mate_between("Tangent mate", name, [a, b], strict, |id, name, [a, b]| {
            // The plane is stored first.
            let flat = |e: &FaceEndpoint| match &e.support {
                None => true,
                Some(StoredSupport::Enclosed { support }) => matches!(**support, EnclosedSupport::Plane { .. }),
                Some(_) => false,
            };
            let (a, b) = if flat(&b) { (b, a) } else { (a, b) };
            Ok(Mate::Tangent { id, name, a, b, alignment })
        })
    }

    /// Puts two axes on one line and two planes on one plane, under one name. The first
    /// axis and plane are on one component and the second on another. One undo step.
    pub fn mate_hinge(
        &mut self,
        name: &str,
        axes: [&EndpointSelector; 2],
        planes: [&EndpointSelector; 2],
        alignment: Alignment,
        plane_alignment: Alignment,
        strict: bool,
    ) -> Result<MateId, MateRefusal> {
        self.mate_hinge_limited(name, axes, planes, [alignment, plane_alignment], None, strict)
    }

    /// Creates a Hinge with optional inclusive signed angular stops, in one undo step.
    pub fn mate_hinge_limited(
        &mut self,
        name: &str,
        axes: [&EndpointSelector; 2],
        planes: [&EndpointSelector; 2],
        alignments: [Alignment; 2],
        limits: Option<[f64; 2]>,
        strict: bool,
    ) -> Result<MateId, MateRefusal> {
        if let Some(limits) = limits {
            check_angle_limits(limits)?;
        }
        let [alignment, plane_alignment] = alignments;
        self.transact("Hinge mate", strict, |doc, truth| {
            check_new_name(truth, name)?;
            if axes[0].path != planes[0].path || axes[1].path != planes[1].path {
                return Err(MateRefusal::invalid(
                    "a hinge's first axis and plane are on one component, and its second ones on another",
                ));
            }
            if axes[0].path == axes[1].path {
                return Err(MateRefusal::invalid("a mate ties two different components"));
            }
            let axes = [doc.endpoint(truth, axes[0])?, doc.endpoint(truth, axes[1])?];
            let planes = [doc.endpoint(truth, planes[0])?, doc.endpoint(truth, planes[1])?];
            let id = MateId(truth.take_id());
            truth.mates.push(MateEntry::Known(Mate::Hinge {
                id,
                name: name.into(),
                axes,
                planes,
                alignment,
                plane_alignment,
                angle_limits: limits,
            }));
            Ok(id)
        })
    }

    /// Mirrors `b` of `a` about `plane`: two planes, two axes or two points, on two
    /// components, about a plane of any component. `alignment` relates two planes' normals or
    /// two axes' directions and is not stored for points. One undo step.
    pub fn mate_symmetric(
        &mut self,
        name: &str,
        [a, b, plane]: [&EndpointSelector; 3],
        alignment: Alignment,
        strict: bool,
    ) -> Result<MateId, MateRefusal> {
        self.transact("Symmetric mate", strict, |doc, truth| {
            check_new_name(truth, name)?;
            if a.path == b.path {
                return Err(MateRefusal::invalid("a Symmetric mirrors one component's entity onto another's"));
            }
            let (a, b, plane) = (doc.endpoint(truth, a)?, doc.endpoint(truth, b)?, doc.endpoint(truth, plane)?);
            let points = matches!(a.support, Some(StoredSupport::Point { .. }))
                || matches!(&a.support, Some(StoredSupport::Enclosed { support }) if matches!(support.as_ref(), soliddraft_kernel_api::EnclosedSupport::Point { .. }));
            let id = MateId(truth.take_id());
            let alignment = (!points).then_some(alignment);
            truth.mates.push(MateEntry::Known(Mate::Symmetric { id, name: name.into(), a, b, plane, alignment }));
            Ok(id)
        })
    }

    /// Couples how far `b` slides along its plane's normal or axis's direction to how far
    /// `a` slides along its own: `a` sliding `ratio[0]` slides `b` `ratio[1]`, the other way
    /// with `reverse`. Each is measured from its reference component's origin, or the
    /// assembly's, and the parts' places now are its zero. One undo step.
    #[allow(clippy::too_many_arguments, reason = "each is one setting of the mate")]
    pub fn mate_linear_coupler(
        &mut self,
        name: &str,
        a: &EndpointSelector,
        b: &EndpointSelector,
        references: [Option<OccurrencePath>; 2],
        ratio: [f64; 2],
        reverse: bool,
        strict: bool,
    ) -> Result<MateId, MateRefusal> {
        self.transact("Linear Coupler mate", strict, |doc, truth| {
            check_new_name(truth, name)?;
            if a.path == b.path {
                return Err(MateRefusal::invalid("a mate ties two different components"));
            }
            for (side, reference) in [a, b].into_iter().zip(&references) {
                if reference.as_ref() == Some(&side.path) {
                    return Err(MateRefusal::invalid("a part slides relative to another part, not to itself"));
                }
            }
            let ratio = check_ratio(ratio)?;
            let (ea, eb) = (doc.endpoint(truth, a)?, doc.endpoint(truth, b)?);
            let part = |r: &Option<OccurrencePath>| r.as_ref().map(|r| doc.part_endpoint(truth, r)).transpose();
            let (reference_a, reference_b) = (part(&references[0])?, part(&references[1])?);
            let offset = doc.coupler_offset(truth, name, [&ea, &eb], [&reference_a, &reference_b], ratio, reverse)?;
            let id = MateId(truth.take_id());
            truth.mates.push(MateEntry::Known(Mate::LinearCoupler {
                id,
                name: name.into(),
                a: ea,
                b: eb,
                reference_a,
                reference_b,
                ratio,
                reverse,
                offset,
            }));
            Ok(id)
        })
    }

    /// Couples two Hinge or unlocked Concentric joints. Default motion is opposite.
    pub fn mate_gear(
        &mut self,
        name: &str,
        joints: [&str; 2],
        ratio: [f64; 2],
        reverse: bool,
        strict: bool,
    ) -> Result<MateId, MateRefusal> {
        self.mate_mechanical(name, &joints, None, super::Mechanism::Gear, ratio, reverse, strict)
    }

    /// Couples a pinion joint to a rack's signed slide, in millimetres per revolution.
    #[allow(clippy::too_many_arguments, reason = "each is one setting of the mate")]
    pub fn mate_rack_and_pinion(
        &mut self,
        name: &str,
        joint: &str,
        rack: &EndpointSelector,
        reference: Option<OccurrencePath>,
        travel_per_turn: f64,
        reverse: bool,
        strict: bool,
    ) -> Result<MateId, MateRefusal> {
        self.mate_mechanical(
            name,
            &[joint],
            Some((rack, reference)),
            super::Mechanism::RackAndPinion,
            [travel_per_turn, 1.0],
            reverse,
            strict,
        )
    }

    /// Couples axial travel and rotation of an unlocked Concentric joint.
    pub fn mate_screw(
        &mut self,
        name: &str,
        joint: &str,
        pitch: f64,
        reverse: bool,
        strict: bool,
    ) -> Result<MateId, MateRefusal> {
        self.mate_mechanical(name, &[joint], None, super::Mechanism::Screw, [pitch, 1.0], reverse, strict)
    }

    /// Couples two shafts through a universal (Hooke's) joint, by their axes. Turning either
    /// shaft turns the other; with the shafts at an angle, the output turns unevenly. The
    /// pose when the mate is made sets the cross's place.
    pub fn mate_universal_joint(
        &mut self,
        name: &str,
        input: &EndpointSelector,
        output: &EndpointSelector,
        strict: bool,
    ) -> Result<MateId, MateRefusal> {
        self.transact("Universal Joint mate", strict, |doc, truth| {
            check_new_name(truth, name)?;
            if input.path == output.path {
                return Err(MateRefusal::invalid("a universal joint couples two different shafts"));
            }
            let ends = vec![doc.endpoint(truth, input)?, doc.endpoint(truth, output)?];
            let id = MateId(truth.take_id());
            truth.mates.push(MateEntry::Known(Mate::Mechanical {
                id,
                name: name.into(),
                mechanism: super::Mechanism::UniversalJoint,
                joints: Vec::new(),
                ends,
                reference: None,
                factor: [1.0, 1.0],
                reverse: false,
                offset: 0.0,
                angles: [0.0; 2],
            }));
            doc.refresh_mechanical(truth, Some(name))?;
            Ok(id)
        })
    }

    #[allow(clippy::too_many_arguments, reason = "shared implementation for the three authored mechanical relations")]
    fn mate_mechanical(
        &mut self,
        name: &str,
        sources: &[&str],
        rack: Option<(&EndpointSelector, Option<OccurrencePath>)>,
        mechanism: super::Mechanism,
        factor: [f64; 2],
        reverse: bool,
        strict: bool,
    ) -> Result<MateId, MateRefusal> {
        self.transact("Mechanical mate", strict, |doc, truth| {
            check_new_name(truth, name)?;
            check_ratio(factor)?;
            let mut joints = Vec::new();
            let mut ends = Vec::new();
            for source in sources {
                let (id, axes) = super::mechanical::joint_named(truth, source)?;
                if joints.contains(&id) {
                    return Err(MateRefusal::invalid("a gear needs two different joints"));
                }
                if mechanism == super::Mechanism::Screw
                    && !matches!(truth.known_mates().find(|m| m.id() == id), Some(Mate::Concentric { .. }))
                {
                    return Err(MateRefusal::invalid("Screw needs an unlocked Concentric joint with axial travel"));
                }
                if mechanism == super::Mechanism::Gear && !ends.is_empty() {
                    let previous: &[FaceEndpoint] = &ends;
                    if (previous[0].path == axes[0].path && previous[1].path == axes[1].path)
                        || (previous[0].path == axes[1].path && previous[1].path == axes[0].path)
                    {
                        return Err(MateRefusal::invalid("Gear needs two independent joint rotations"));
                    }
                }
                joints.push(id);
                ends.extend(axes);
            }
            let reference = if let Some((rack, reference)) = rack {
                if reference.as_ref() == Some(&rack.path) {
                    return Err(MateRefusal::invalid("a rack slides relative to another part"));
                }
                ends.push(doc.endpoint(truth, rack)?);
                reference.map(|r| doc.part_endpoint(truth, &r)).transpose()?
            } else {
                None
            };
            let id = MateId(truth.take_id());
            truth.mates.push(MateEntry::Known(Mate::Mechanical {
                id,
                name: name.into(),
                mechanism,
                joints,
                ends,
                reference,
                factor,
                reverse,
                offset: 0.0,
                angles: [0.0; 2],
            }));
            doc.refresh_mechanical(truth, Some(name))?;
            Ok(id)
        })
    }

    pub(crate) fn refresh_mechanical(
        &mut self,
        truth: &mut Assembly,
        initialize: Option<&str>,
    ) -> Result<(), MateRefusal> {
        let p = if self.stepping {
            if !self.counts_turns() {
                return Ok(());
            }
            self.asked(truth)?
        } else {
            let mut problem = self.gather(&Scope::new(truth, &self.table, &self.store))?;
            problem.mates.retain(|m| matches!(m, Gathered::Between { rule: Rule::Mechanical { .. }, .. }));
            if problem.mates.is_empty() {
                return Ok(());
            }
            self.prove_problem(problem)?
        };
        // The joints read parts, those inside rigid sub-assemblies too.
        let mut placed = p.bodies.clone();
        p.ties.spread(&mut placed);
        for c in &p.constraints {
            if let Constraint::Motion { mate, relation } = c
                && let Relation::Native { reads, rule } = relation.as_ref()
                && let Rule::Mechanical { id, scope, angles: previous, .. } = rule.as_ref()
            {
                if let Some(why) = motion::square_shafts(reads, rule, &placed) {
                    return Err(MateRefusal {
                        mates: vec![mate.clone()],
                        ..MateRefusal::new(RefusalCode::Invalid, why)
                    });
                }
                let (value, mut measured) = motion::mechanical_value(reads, rule, &placed);
                if !value.is_finite() || !measured.iter().all(|v| v.is_finite()) {
                    return Err(MateRefusal::new(RefusalCode::Uncertified, "the joint angle cannot be measured"));
                }
                let initializing = scope.is_root() && initialize == Some(mate.as_str());
                if !initializing {
                    measured = motion::turns_at(reads, rule, &placed);
                }
                if !initializing && measured.iter().zip(previous).all(|(a, b)| (a - b).abs() <= 1e-12) {
                    continue;
                }
                if scope.is_root() {
                    if let Some(Mate::Mechanical { offset, angles, .. }) = driven_mate(truth, *id) {
                        if initializing {
                            *offset = value;
                        }
                        *angles = measured;
                    }
                } else {
                    truth.override_mut(scope).mechanical_angles.insert(*id, measured);
                }
            }
        }
        Ok(())
    }

    /// Holds the signed distance from `a`'s plane to `b`, as a Distance measures it, anywhere
    /// from `min` to `max`. One undo step.
    #[allow(clippy::too_many_arguments, reason = "each is one setting of the mate")]
    pub fn mate_limit_distance(
        &mut self,
        name: &str,
        a: &EndpointSelector,
        b: &EndpointSelector,
        [min, max]: [&str; 2],
        alignment: Alignment,
        strict: bool,
    ) -> Result<MateId, MateRefusal> {
        let (min, max, flipped) = limits_to_side(min, max)?;
        self.mate_between("Limit Distance mate", name, [a, b], strict, |id, name, [a, b]| {
            let (a, b, picked) = fit::stored_as_picked(a, b, false);
            Ok(Mate::LimitDistance { id, name, a, b, alignment, min, max, flipped, picked })
        })
    }

    /// Centres two profiles, rectangles, regular polygons or circles, on each other, their
    /// planes `distance` apart. Polygons line their edges up; with `lock_rotation` two circles
    /// hold their turn where the solve leaves it. One undo step.
    #[allow(clippy::too_many_arguments, reason = "each is one setting of the mate")]
    pub fn mate_profile_center(
        &mut self,
        name: &str,
        a: &EndpointSelector,
        b: &EndpointSelector,
        alignment: Alignment,
        distance: &str,
        lock_rotation: bool,
        strict: bool,
    ) -> Result<MateId, MateRefusal> {
        let (distance, flipped) = to_side(distance)?;
        self.transact("Profile Center mate", strict, |doc, truth| {
            check_new_name(truth, name)?;
            if a.path == b.path {
                return Err(MateRefusal::invalid("a mate ties two different components"));
            }
            let profile = Some(ShapeKind::Profile);
            let (a, b) = (doc.endpoint_as(truth, a, profile, name)?, doc.endpoint_as(truth, b, profile, name)?);
            let circles =
                [&a, &b].iter().all(|e| matches!(e.support, Some(StoredSupport::Profile { sides: None, .. })));
            if lock_rotation && !circles {
                return Err(MateRefusal::invalid(
                    "Lock rotation holds two circles' turn; polygons are held by their edges",
                ));
            }
            let id = MateId(truth.take_id());
            let paths = [a.path.clone(), b.path.clone()];
            truth.mates.push(MateEntry::Known(Mate::ProfileCenter {
                id,
                name: name.into(),
                a,
                b,
                alignment,
                distance,
                flipped,
                lock_rotation: None,
            }));
            if lock_rotation {
                let turn = doc.solved_turn(truth, &paths, name)?;
                if let Some(lock) = locked_turn(mate_named(truth, name)?) {
                    *lock = Some(turn);
                }
            }
            Ok(id)
        })
    }

    /// Puts the pin's axis in a straight slot: square to its run, on its mid-plane, and along
    /// it as `position` says. `alignment` relates the pin's direction to the slot's round
    /// ends' axes; with `lock_rotation` the pin's turn is held where the solve leaves it. One
    /// undo step.
    #[allow(clippy::too_many_arguments, reason = "each is one setting of the mate")]
    pub fn mate_slot(
        &mut self,
        name: &str,
        slot: &EndpointSelector,
        pin: &EndpointSelector,
        alignment: Alignment,
        position: &SlotInput,
        lock_rotation: bool,
        strict: bool,
    ) -> Result<MateId, MateRefusal> {
        let constraint = slot_constraint(position)?;
        self.transact("Slot mate", strict, |doc, truth| {
            check_new_name(truth, name)?;
            if slot.path == pin.path {
                return Err(MateRefusal::invalid("a mate ties two different components"));
            }
            let (slot, pin) = (doc.endpoint_as(truth, slot, Some(ShapeKind::Slot), name)?, doc.endpoint(truth, pin)?);
            let id = MateId(truth.take_id());
            let paths = [slot.path.clone(), pin.path.clone()];
            truth.mates.push(MateEntry::Known(Mate::Slot {
                id,
                name: name.into(),
                slot,
                pin,
                alignment,
                constraint,
                lock_rotation: None,
            }));
            if lock_rotation {
                let turn = doc.solved_turn(truth, &paths, name)?;
                if let Some(lock) = locked_turn(mate_named(truth, name)?) {
                    *lock = Some(turn);
                }
            }
            Ok(id)
        })
    }

    /// Keeps a point of one part (a vertex or a sphere's centre) on the outline of a planar
    /// face of another, in one undo step. The point slides along the outline's lines and
    /// arcs; the part turns freely about it.
    pub fn mate_path(
        &mut self,
        name: &str,
        path: &EndpointSelector,
        point: &EndpointSelector,
        strict: bool,
    ) -> Result<MateId, MateRefusal> {
        self.mate_path_with(name, path, point, &PathOptions::default(), strict)
    }

    /// A Path mate with its options, in one undo step: the point held at a position along
    /// the path, and directions of its part kept along the path's tangent (pitch and yaw)
    /// and its plane's normal (roll). Each direction is a plane or an axis of the point's
    /// part.
    pub fn mate_path_with(
        &mut self,
        name: &str,
        path: &EndpointSelector,
        point: &EndpointSelector,
        options: &PathOptions,
        strict: bool,
    ) -> Result<MateId, MateRefusal> {
        let constraint = slot_constraint(&options.position)?;
        self.transact("Path mate", strict, |doc, truth| {
            check_new_name(truth, name)?;
            if path.path == point.path {
                return Err(MateRefusal::invalid("a mate ties two different components"));
            }
            let point_part = point.path.clone();
            let path = doc.endpoint_as(truth, path, Some(ShapeKind::Outline), name)?;
            let point = doc.endpoint(truth, point)?;
            if !matches!(point.support, Some(StoredSupport::Point { .. })) {
                return Err(MateRefusal {
                    mates: vec![name.to_owned()],
                    ..MateRefusal::new(
                        RefusalCode::UnsupportedReference,
                        format!("{name}: a Path moves a point along it: a vertex or a sphere's centre"),
                    )
                });
            }
            let mut steer = |given: &Option<(EndpointSelector, Alignment)>, what: &str| {
                let Some((selector, alignment)) = given else { return Ok(None) };
                if selector.path != point_part {
                    return Err(MateRefusal {
                        mates: vec![name.to_owned()],
                        ..MateRefusal::invalid(format!("{name}: {what} is a plane or an axis of the point's part"))
                    });
                }
                let direction = doc.endpoint(truth, selector)?;
                let ok = match &direction.support {
                    None => direction.entity.stored_normal().is_some(),
                    Some(StoredSupport::Axis { .. } | StoredSupport::Enclosed { .. }) => true,
                    Some(_) => false,
                };
                if !ok {
                    return Err(MateRefusal {
                        mates: vec![name.to_owned()],
                        ..MateRefusal::new(
                            RefusalCode::UnsupportedReference,
                            format!("{name}: {what} is a plane or an axis of the point's part"),
                        )
                    });
                }
                Ok(Some(super::Steer { direction, alignment: *alignment }))
            };
            let follow = steer(&options.follow, "the direction that follows the path")?;
            let up = steer(&options.up, "the up direction")?;
            let id = MateId(truth.take_id());
            truth.mates.push(MateEntry::Known(Mate::Path {
                id,
                name: name.into(),
                path,
                point,
                constraint,
                follow,
                up,
            }));
            Ok(id)
        })
    }

    /// Keeps a follower of one part (a cylinder parallel to the cam's axis, a sphere or a
    /// vertex) touching a cam of another, in one undo step. The cam is the outline of its
    /// flat end face swept along the face's normal. The follower keeps to the side of the
    /// profile it is on now.
    pub fn mate_cam(
        &mut self,
        name: &str,
        cam: &EndpointSelector,
        follower: &EndpointSelector,
        strict: bool,
    ) -> Result<MateId, MateRefusal> {
        self.transact("Cam mate", strict, |doc, truth| {
            check_new_name(truth, name)?;
            if cam.path == follower.path {
                return Err(MateRefusal::invalid("a mate ties two different components"));
            }
            let scope = Scope::new(truth, &doc.table, &doc.store);
            let at = |p: &OccurrencePath| {
                scope.world(p).ok_or_else(|| MateRefusal::invalid(format!("no occurrence at {p}")))
            };
            let (cam_at, follower_at) = (at(&cam.path)?, at(&follower.path)?);
            let cam = doc.endpoint_as(truth, cam, Some(ShapeKind::Outline), name)?;
            let follower = doc.endpoint(truth, follower)?;
            let round = matches!(
                follower.support,
                Some(StoredSupport::Axis { radius: Some(_), outward: Some(_), .. }) | Some(StoredSupport::Point { .. })
            );
            if !round {
                return Err(MateRefusal {
                    mates: vec![name.to_owned()],
                    ..MateRefusal::new(
                        RefusalCode::UnsupportedReference,
                        format!("{name}: a Cam's follower is a cylinder, a sphere or a vertex"),
                    )
                });
            }
            let outside =
                super::motion::outline_side(cam.support.as_ref(), follower.support.as_ref(), &cam_at, &follower_at)
                    .ok_or_else(|| MateRefusal::invalid(format!("{name}: the cam's outline could not be read")))?;
            let id = MateId(truth.take_id());
            truth.mates.push(MateEntry::Known(Mate::Cam { id, name: name.into(), cam, follower, outside }));
            Ok(id)
        })
    }

    /// A Linear Coupler's offset at the placements `truth` holds: `ratio[0]` times how far
    /// `b`'s plane or axis lies along its direction, less (plus, with `reverse`) `ratio[1]`
    /// times how far `a`'s does, each from its reference component's origin or the
    /// assembly's, exactly.
    fn coupler_offset(
        &mut self,
        truth: &Assembly,
        mate: &str,
        [a, b]: [&FaceEndpoint; 2],
        references: [&Option<PartEndpoint>; 2],
        ratio: [f64; 2],
        reverse: bool,
    ) -> Result<String, MateRefusal> {
        let exact =
            |v: f64| solver::exact(v).ok_or_else(|| MateRefusal::invalid(format!("{mate}: a value is not finite")));
        let mut value = BigRational::zero();
        let ca = if reverse { exact(ratio[1])? } else { -exact(ratio[1])? };
        for ((end, reference), c) in [(b, references[1]), (a, references[0])].into_iter().zip([exact(ratio[0])?, ca]) {
            let (_, source) = self.part_at(truth, &end.path)?;
            let read =
                read_of(mate, end.path.clone(), &self.prove_support(&source, &end.entity, end.support.as_ref())?)?;
            let scope = Scope::new(truth, &self.table, &self.store);
            let world = |p: &OccurrencePath| {
                scope.world(p).ok_or_else(|| named(MateRefusal::invalid(format!("{mate}: no occurrence at {p}")), mate))
            };
            let at = world(&end.path)?;
            let origin = match reference {
                Some(r) => world(&r.path)?.translation,
                None => glam::DVec3::ZERO,
            };
            if matches!(read.local, Local::Native(_)) {
                let projected = motion::projection(&read, at, origin).ok_or_else(|| {
                    named(
                        MateRefusal::new(
                            RefusalCode::UnsupportedReference,
                            "a Linear Coupler reads a plane or an axis",
                        ),
                        mate,
                    )
                })?;
                value += c * exact(projected)?;
                continue;
            }
            let (direction, along) = slide_of(mate, read.local)?;
            if let Some(n) = solver::turned(at.rotation, direction) {
                let k = n.iter().position(|x| *x != 0).expect("signed axis");
                value += c
                    * (BigRational::from_integer(BigInt::from(n[k])) * (exact(at.translation[k])? - exact(origin[k])?)
                        + &along);
            } else {
                let n = motion::rational_direction(at.rotation, direction);
                let dot = (0..3)
                    .map(|k| Ok(n[k].clone() * (exact(at.translation[k])? - exact(origin[k])?)))
                    .collect::<Result<Vec<BigRational>, MateRefusal>>()?
                    .into_iter()
                    .sum::<BigRational>();
                value += c * (dot + &along);
            }
        }
        Ok(solver::text(&value))
    }

    /// The quarter-turn rotation of the part at `paths[1]` in the frame of the part at
    /// `paths[0]`, once `truth` is solved.
    fn solved_turn(
        &mut self,
        truth: &Assembly,
        paths: &[OccurrencePath; 2],
        _mate: &str,
    ) -> Result<StoredTurn, MateRefusal> {
        let accepted = self.assembly.clone();
        let solved = self.solve_change(&accepted, truth)?;
        let scope = Scope::new(truth, &self.table, &self.store);
        let at = |p: &OccurrencePath| {
            let mover = scope.mover(p);
            let placed = solved.placements.get(&mover).zip(scope.relative(&mover, p));
            placed
                .map(|(at, relative)| at.compose(&relative))
                .or_else(|| scope.world(p))
                .ok_or_else(|| MateRefusal::invalid(format!("no occurrence at {p}")))
        };
        let (a, b) = (at(&paths[0])?, at(&paths[1])?);
        // The product rounds even when both turns are exact, so it is read as the quarter
        // turn it lies within 1e-12 of; the lock then holds that turn exactly.
        let turn = crate::placement::canonical((a.rotation.inverse() * b.rotation).normalize());
        Ok(solver::cube_of(turn).map_or(StoredTurn::Bounded(turn.to_array()), StoredTurn::Cube))
    }

    /// Adds a mate between two faces: a distance when one is given, else a Coincident.
    fn mate_faces(
        &mut self,
        name: &str,
        [a, b]: [&EndpointSelector; 2],
        alignment: Alignment,
        distance: Option<&str>,
        strict: bool,
    ) -> Result<MateId, MateRefusal> {
        let label = if distance.is_some() { "Distance mate" } else { "Coincident mate" };
        let distance = distance.map(to_side).transpose()?;
        self.mate_between(label, name, [a, b], strict, |id, name, [a, b]| {
            let (a, b, picked) = fit::stored_as_picked(a, b, distance.is_none());
            Ok(match distance {
                Some((distance, flipped)) => Mate::Distance { id, name, a, b, alignment, distance, flipped, picked },
                None => Mate::Coincident { id, name, a, b, alignment, picked },
            })
        })
    }

    /// Adds a Concentric (`true`) or a Coincident mate for each pair of faces to this
    /// document, a candidate whose parts are already where the mates hold them and which the
    /// caller solves.
    pub(crate) fn add_mates_in_place(&mut self, pairs: &[(bool, [EndpointSelector; 2])]) -> Result<(), MateRefusal> {
        let mut truth = self.assembly.clone();
        let mut next = [1, 1];
        for (concentric, [a, b]) in pairs {
            let (a, b) = (self.endpoint(&truth, a)?, self.endpoint(&truth, b)?);
            let prefix = if *concentric { "Concentric" } else { "Coincident" };
            let number = &mut next[usize::from(*concentric)];
            let name = loop {
                let name = format!("{prefix}{number}");
                *number += 1;
                if !truth.known_mates().any(|m| m.name() == name) {
                    break name;
                }
            };
            let id = MateId(truth.take_id());
            let make = |alignment, a: FaceEndpoint, b: FaceEndpoint| {
                let name = name.clone();
                if *concentric {
                    return Mate::Concentric { id, name, a, b, alignment: Some(alignment), lock_rotation: None };
                }
                let (a, b, picked) = fit::stored_as_picked(a, b, true);
                Mate::Coincident { id, name, a, b, alignment, picked }
            };
            let mut mate = make(Alignment::Aligned, a.clone(), b.clone());
            let ways = fit::directions(&mate, |path| Scope::new(&truth, &self.table, &self.store).world(path));
            if let [p, q] = ways[..]
                && p.dot(q) < 0.0
            {
                mate = make(Alignment::Opposed, a, b);
            }
            mate.store_what_it_reads();
            truth.mates.push(MateEntry::Known(mate));
        }
        self.assembly = truth.into();
        Ok(())
    }

    /// Adds the mate `make` builds between two faces of different components.
    fn mate_between(
        &mut self,
        label: &str,
        name: &str,
        [a, b]: [&EndpointSelector; 2],
        strict: bool,
        make: impl FnOnce(MateId, String, [FaceEndpoint; 2]) -> Result<Mate, MateRefusal>,
    ) -> Result<MateId, MateRefusal> {
        self.transact(label, strict, |doc, truth| {
            check_new_name(truth, name)?;
            if a.path == b.path {
                return Err(MateRefusal::invalid("a mate ties two different components"));
            }
            let (a, b) = (doc.endpoint(truth, a)?, doc.endpoint(truth, b)?);
            let id = MateId(truth.take_id());
            truth.mates.push(MateEntry::Known(make(id, name.into(), [a, b])?));
            Ok(id)
        })
    }

    /// Changes mates together, as one candidate and one undo step.
    pub fn edit_mates(&mut self, edits: &[(String, MateEdit)]) -> Result<(), MateRefusal> {
        self.transact("Edit mate", false, |doc, truth| doc.edit_in(truth, edits))
    }

    /// Applies mate edits to `truth`, a candidate the caller solves.
    pub(crate) fn edit_in(&mut self, truth: &mut Assembly, edits: &[(String, MateEdit)]) -> Result<(), MateRefusal> {
        let doc = self;
        {
            let mut locks = Vec::new();
            for (name, edit) in edits {
                let typed = match edit {
                    MateEdit::Expression(text) => {
                        let typed = truth.values.parse(text).map_err(|e| value_refusal(name, e))?;
                        truth.values.length(&typed).map_err(|e| value_refusal(name, e))?;
                        Some(typed).filter(|typed| !typed.references().is_empty())
                    }
                    _ => None,
                };
                let mate = mate_named(truth, name)?;
                let kind = mate.kind();
                match (mate, edit) {
                    (Mate::Angle { degrees, .. }, MateEdit::Degrees(v)) => {
                        check_degrees(*v)?;
                        *degrees = *v;
                    }
                    (Mate::LimitAngle { min_degrees, max_degrees, .. }, MateEdit::AngleLimits(v)) => {
                        check_angle_limits(*v)?;
                        *min_degrees = v[0];
                        *max_degrees = v[1];
                    }
                    (Mate::Hinge { angle_limits, .. }, MateEdit::AngleLimits(v)) => {
                        check_angle_limits(*v)?;
                        *angle_limits = Some(*v);
                    }
                    (m, MateEdit::Distance(text) | MateEdit::Expression(text)) if m.expression().is_some() => {
                        let from_plane = matches!(m, Mate::Distance { .. } | Mate::ProfileCenter { .. });
                        let distance = m.expression_mut().expect("checked");
                        if matches!(edit, MateEdit::Distance(_)) && !distance.references().is_empty() {
                            let driver = distance.text().to_owned();
                            return Err(MateRefusal {
                                mates: vec![name.clone()],
                                ..MateRefusal::new(
                                    RefusalCode::DrivenInput,
                                    format!("{name} is driven by {driver}; edit {driver} instead"),
                                )
                            });
                        }
                        let (to, other_side) = match typed {
                            Some(driver) => (driver, false),
                            None if from_plane => to_side(text)?,
                            None => (literal(text)?, false),
                        };
                        *distance = to;
                        if let Some(flipped) = m.flipped_mut() {
                            *flipped ^= other_side;
                        }
                    }
                    (m, MateEdit::Flipped(on)) if m.sided() => *m.flipped_mut().expect("it has a side") = *on,
                    (
                        Mate::Distance { alignment, .. }
                        | Mate::Coincident { alignment, .. }
                        | Mate::Parallel { alignment, .. }
                        | Mate::Width { alignment, .. }
                        | Mate::Tangent { alignment, .. }
                        | Mate::Hinge { alignment, .. }
                        | Mate::LimitDistance { alignment, .. }
                        | Mate::ProfileCenter { alignment, .. }
                        | Mate::Slot { alignment, .. }
                        | Mate::Symmetric { alignment: Some(alignment), .. }
                        | Mate::Concentric { alignment: Some(alignment), .. },
                        MateEdit::Alignment(a),
                    ) => *alignment = *a,
                    (Mate::Hinge { plane_alignment, .. }, MateEdit::PlaneAlignment(a)) => *plane_alignment = *a,
                    (
                        Mate::Concentric { lock_rotation, .. }
                        | Mate::ProfileCenter { lock_rotation, .. }
                        | Mate::Slot { lock_rotation, .. },
                        MateEdit::LockRotation(false),
                    ) => *lock_rotation = None,
                    (Mate::Concentric { a, b, alignment: Some(_), .. }, MateEdit::LockRotation(true)) => {
                        locks.push((name.clone(), [a.path.clone(), b.path.clone()]));
                    }
                    (Mate::ProfileCenter { a, b, .. }, MateEdit::LockRotation(true)) => {
                        let circles = [&*a, &*b]
                            .iter()
                            .all(|e| matches!(e.support, Some(StoredSupport::Profile { sides: None, .. })));
                        if !circles {
                            return Err(MateRefusal::invalid(format!(
                                "{name}: Lock rotation holds two circles' turn; polygons are held by their edges"
                            )));
                        }
                        locks.push((name.clone(), [a.path.clone(), b.path.clone()]));
                    }
                    (Mate::Slot { slot, pin, .. }, MateEdit::LockRotation(true)) => {
                        locks.push((name.clone(), [slot.path.clone(), pin.path.clone()]));
                    }
                    (Mate::LimitDistance { min, .. }, MateEdit::Min(text)) => *min = literal(text)?,
                    (Mate::LimitDistance { max, .. }, MateEdit::Max(text)) => *max = literal(text)?,
                    (Mate::Mechanical { mechanism: super::Mechanism::Gear, factor, .. }, MateEdit::Ratio(r)) => {
                        *factor = check_ratio(*r)?
                    }
                    (Mate::Mechanical { mechanism: super::Mechanism::UniversalJoint, .. }, MateEdit::Reverse(_)) => {
                        return Err(MateRefusal::invalid(format!(
                            "{name}: a universal joint has no direction to reverse"
                        )));
                    }
                    (Mate::Mechanical { reverse, .. }, MateEdit::Reverse(on)) => *reverse = *on,
                    (
                        Mate::Mechanical {
                            mechanism: super::Mechanism::Screw | super::Mechanism::RackAndPinion,
                            factor,
                            ..
                        },
                        MateEdit::Pitch(pitch),
                    ) => {
                        check_ratio([*pitch, 1.0])?;
                        factor[0] = *pitch;
                    }
                    (Mate::LinearCoupler { ratio, .. }, MateEdit::Ratio(r)) => *ratio = check_ratio(*r)?,
                    (Mate::LinearCoupler { reverse, .. }, MateEdit::Reverse(on)) => *reverse = *on,
                    (
                        Mate::Slot { constraint: SlotConstraint::Percent { percent, .. }, .. }
                        | Mate::Path { constraint: SlotConstraint::Percent { percent, .. }, .. },
                        MateEdit::Percent(p),
                    ) => *percent = check_percent(*p)?,
                    (
                        Mate::Slot {
                            constraint:
                                SlotConstraint::Distance { flipped, .. } | SlotConstraint::Percent { flipped, .. },
                            ..
                        }
                        | Mate::Path {
                            constraint:
                                SlotConstraint::Distance { flipped, .. } | SlotConstraint::Percent { flipped, .. },
                            ..
                        },
                        MateEdit::Flipped(on),
                    ) => *flipped = *on,
                    (Mate::Origin { align_axes, .. }, MateEdit::AlignAxes(on)) => *align_axes = *on,
                    (
                        Mate::Width { constraint: WidthConstraint::Percent { percent, .. }, .. },
                        MateEdit::Percent(p),
                    ) => *percent = check_percent(*p)?,
                    (
                        Mate::Width {
                            constraint:
                                WidthConstraint::Dimension { flipped, .. } | WidthConstraint::Percent { flipped, .. },
                            ..
                        },
                        MateEdit::Flipped(on),
                    ) => *flipped = *on,
                    (_, MateEdit::Distance(_) | MateEdit::Expression(_)) => {
                        return Err(MateRefusal::invalid(format!("{name} is a {kind} mate; it has no distance")));
                    }
                    (_, _) => return Err(MateRefusal::invalid(format!("{name} has no such setting"))),
                }
            }
            for (name, mate) in edits {
                if let (Mate::LimitDistance { min, max, flipped, .. }, MateEdit::Min(_) | MateEdit::Max(_)) =
                    (mate_named(truth, name)?, mate)
                {
                    let (low, high, other_side) = limits_to_side(min.text(), max.text())?;
                    (*min, *max, *flipped) = (low, high, *flipped ^ other_side);
                }
            }
            // A coupler whose ratio or direction changed takes the parts' places as its zero.
            let mut zeroed: Vec<&String> = edits
                .iter()
                .filter(|(_, e)| matches!(e, MateEdit::Ratio(_) | MateEdit::Reverse(_)))
                .map(|(n, _)| n)
                .collect();
            zeroed.dedup();
            for name in zeroed {
                let Mate::LinearCoupler { a, b, reference_a, reference_b, ratio, reverse, .. } =
                    mate_named(truth, name)?.clone()
                else {
                    continue;
                };
                let references = [&reference_a, &reference_b];
                let snapshot = truth.clone();
                let value = doc.coupler_offset(&snapshot, name, [&a, &b], references, ratio, reverse)?;
                if let Mate::LinearCoupler { offset, .. } = mate_named(truth, name)? {
                    *offset = value;
                }
            }
            // A turn is locked where the other edits leave it.
            for (name, paths) in locks {
                if let Some(lock) = locked_turn(mate_named(truth, &name)?) {
                    *lock = None;
                }
                let turn = doc.solved_turn(truth, &paths, &name)?;
                if let Some(lock) = locked_turn(mate_named(truth, &name)?) {
                    *lock = Some(turn);
                }
            }
            for (name, edit) in edits {
                if matches!(edit, MateEdit::Ratio(_) | MateEdit::Reverse(_) | MateEdit::Pitch(_))
                    && matches!(mate_named(truth, name)?, Mate::Mechanical { .. })
                {
                    doc.refresh_mechanical(truth, Some(name))?;
                }
            }
            Ok(())
        }
    }

    /// Removes a mate. One undo step; the components stay where they are.
    pub fn delete_mate(&mut self, name: &str) -> Result<(), MateRefusal> {
        self.transact("Delete mate", false, |_, truth| {
            let id = mate_named(truth, name)?.id();
            truth.mates.retain(|m| m.known().is_none_or(|m| m.id() != id));
            truth.unresolved_mates.retain(|m| *m != id);
            super::controller::forget(truth, id);
            Ok(())
        })
    }

    /// Adds or changes an assembly value, solving everything it drives in the same step.
    pub fn set_value(&mut self, name: &str, expression: &str) -> Result<(), MateRefusal> {
        self.transact("Set value", false, |_, truth| {
            let id = truth.next_id;
            let mut taken = false;
            truth
                .values
                .set(name, expression, || {
                    taken = true;
                    id
                })
                .map_err(|e| value_refusal(name, e))?;
            if taken {
                truth.next_id += 1;
            }
            Ok(())
        })
    }

    /// Renames a value. What reads it holds its id, so only its label changes.
    pub fn rename_value(&mut self, name: &str, to: &str) -> Result<(), MateRefusal> {
        self.transact("Rename value", false, |_, truth| {
            let Assembly { values, mates, .. } = truth;
            let expressions = mates.iter_mut().filter_map(|m| match m {
                MateEntry::Known(m) => m.expression_mut(),
                MateEntry::Future(_) => None,
            });
            values.rename(name, to, expressions).map_err(|e| value_refusal(name, e))
        })
    }

    /// Binds a mate's distance to an expression over assembly values. A distance has one
    /// driver: `replace` swaps it, and without it a second driver is refused.
    pub fn drive_mate(&mut self, mate: &str, expression: &str, replace: bool) -> Result<(), MateRefusal> {
        self.transact("Drive mate", false, |_, truth| {
            let driver = truth.values.parse(expression).map_err(|e| value_refusal(mate, e))?;
            let Some(distance) = mate_named(truth, mate)?.expression_mut() else {
                return Err(MateRefusal::invalid(format!("{mate} has no distance to drive")));
            };
            if driver.references().is_empty() {
                return Err(MateRefusal::new(
                    RefusalCode::InvalidValue,
                    format!("{mate}: a driver names a value; a literal distance is an edit"),
                ));
            }
            if !distance.references().is_empty() && !replace {
                return Err(MateRefusal {
                    mates: vec![mate.to_owned()],
                    ..MateRefusal::new(
                        RefusalCode::AlreadyDriven,
                        format!("{mate} is driven by {}; a distance has one driver", distance.text()),
                    )
                });
            }
            *distance = driver;
            Ok(())
        })
    }

    /// Moves mated components: each move proposes a pose, and the mates decide what of
    /// it stands. Refused when they leave nothing of it.
    pub(crate) fn move_mated(&mut self, moves: &[(OccurrencePath, Placement)]) -> Result<(), EditError> {
        let before = self.assembly.clone();
        self.transact("Move", false, |_, truth| {
            for (path, placement) in moves {
                match Self::owner(path) {
                    Ok(c) => {
                        if let Some(component) = truth.component_mut(c) {
                            component.placement = *placement;
                        }
                    }
                    Err(p) => truth.override_mut(&p).placement = Some(*placement),
                }
            }
            Ok(())
        })
        .map_err(|r| EditError::Invalid(r.to_string()))?;
        if *self.assembly == before {
            return Err(EditError::Invalid("the mates hold this component where it is".into()));
        }
        Ok(())
    }
}

fn status_of(remaining: usize, free: Vec<FreeMotion>) -> SolverStatus {
    let state = if remaining == 0 { SolverState::Solved } else { SolverState::Underconstrained };
    SolverStatus {
        state,
        remaining_dof: remaining,
        free,
        broken: Vec::new(),
        diagnostics: Vec::new(),
        bounded: Vec::new(),
    }
}

/// A percentage a Width or a Slot can hold.
fn check_degrees(v: f64) -> Result<(), MateRefusal> {
    if v.is_finite() && (-180.0..=180.0).contains(&v) {
        Ok(())
    } else {
        Err(MateRefusal::new(RefusalCode::InvalidValue, "signed degrees must be finite and between -180 and 180"))
    }
}
fn check_angle_limits(v: [f64; 2]) -> Result<(), MateRefusal> {
    check_degrees(v[0])?;
    check_degrees(v[1])?;
    if v[0] <= v[1] {
        Ok(())
    } else {
        Err(MateRefusal::new(RefusalCode::InvalidValue, "least angle exceeds greatest angle"))
    }
}

pub(super) fn check_percent(percent: f64) -> Result<f64, MateRefusal> {
    if (0.0..=100.0).contains(&percent) {
        Ok(percent)
    } else {
        Err(MateRefusal::new(RefusalCode::InvalidValue, format!("a percentage is from 0 to 100, not {percent}")))
    }
}

/// A Linear Coupler's ratio: two positive finite numbers.
fn check_ratio(ratio: [f64; 2]) -> Result<[f64; 2], MateRefusal> {
    if ratio.iter().all(|r| r.is_finite() && *r > 0.0) {
        Ok(ratio)
    } else {
        Err(MateRefusal::new(
            RefusalCode::InvalidValue,
            format!("a coupler's ratio is two positive numbers, not {} : {}", ratio[0], ratio[1]),
        ))
    }
}

/// A Limit Distance's least distance must not pass its greatest.
fn check_limits(min: &soliddraft_model::Expression, max: &soliddraft_model::Expression) -> Result<(), MateRefusal> {
    let none = ValueTable::default();
    let (lo, hi) = (none.length(min), none.length(max));
    match (lo, hi) {
        (Ok(lo), Ok(hi)) if lo > hi => Err(MateRefusal::new(
            RefusalCode::InvalidValue,
            format!("a limit's least distance, {}, is more than its greatest, {}", min.text(), max.text()),
        )),
        _ => Ok(()),
    }
}

/// The turn a mate with Lock rotation holds, to change.
fn locked_turn(mate: &mut Mate) -> Option<&mut Option<StoredTurn>> {
    match mate {
        Mate::Concentric { lock_rotation, .. }
        | Mate::ProfileCenter { lock_rotation, .. }
        | Mate::Slot { lock_rotation, .. } => Some(lock_rotation),
        _ => None,
    }
}

/// `b`'s placement in `a`'s frame, when both are exact quarter-turn rotations. The turn
/// between them is the product of their integer matrices, and the offset is computed
/// through `a`'s, so the lock holds what the two placements say exactly.
fn relative_lock(mate: &str, a: &Placement, b: &Placement) -> Result<Placement, MateRefusal> {
    let (Some(ra), Some(rb)) = (solver::cube_of(a.rotation), solver::cube_of(b.rotation)) else {
        return Ok(a.inverse().compose(b));
    };
    // R_a^T R_b, in integers.
    let m = |i: usize, j: usize| (0..3).map(|k| ra[k][i] * rb[k][j]).sum::<i8>();
    let col = |c: usize| glam::DVec3::new(m(0, c) as f64, m(1, c) as f64, m(2, c) as f64);
    let rotation = glam::DQuat::from_mat3(&glam::DMat3::from_cols(col(0), col(1), col(2)));
    let exact =
        |v: f64| solver::exact(v).ok_or_else(|| MateRefusal::invalid(format!("{mate}: a placement is not finite")));
    // r = R_a^T (t_b - t_a), each row of R_a^T picking one signed difference.
    let mut r = [0.0; 3];
    for (j, out) in r.iter_mut().enumerate() {
        let i = (0..3).find(|i| ra[*i][j] != 0).expect("a signed permutation");
        let d = exact(b.translation[i])? - exact(a.translation[i])?;
        *out = solver::nearest(&(BigRational::from_integer(BigInt::from(ra[i][j])) * d));
    }
    Ok(Placement { rotation, translation: glam::DVec3::from_array(r) })
}

/// What one end of a mate reads, in its part's frame.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Local {
    Native(Box<Enclosed>),
    Plane(LocalPlane),
    Axis(LocalAxis),
    Point(LocalPoint),
    Profile(LocalProfile),
    Slot(LocalSlot),
    ArcSlot(Box<LocalArcSlot>),
    Outline(LocalOutline),
}

/// An arc slot in its part's frame: it runs anticlockwise about `depth` from the first end
/// to the second along a circle of `radius` about `centre`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LocalArcSlot {
    pub depth: [i8; 3],
    pub centre: LocalPoint,
    pub radius: Fraction,
    pub ends: [LocalPoint; 2],
}

/// A planar face's outline in its part's frame, as a Path or a Cam reads it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LocalOutline {
    pub plane: LocalPlane,
    /// Each piece's start, for an arc its centre, radius squared and turn, and for a spline
    /// its definition.
    pub pieces: Vec<(LocalPoint, Option<LocalArc>, Option<crate::mates::StoredSpline>)>,
}

/// An arc of an outline: its centre, its radius squared and whether it turns anticlockwise.
pub(crate) type LocalArc = (LocalPoint, Fraction, bool);

/// A profile in its part's frame.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LocalProfile {
    pub plane: LocalPlane,
    pub centre: LocalPoint,
    /// A polygon's number of sides; `None` for a circle.
    pub sides: Option<u32>,
    /// A polygon's edge directions, when a proof read them; the status has none.
    pub edges: Option<Vec<glam::DVec3>>,
}

/// What a proven profile or slot reads.
fn read_shape(body: Body, shape: Shape) -> Read {
    let point = |p: [BigRational; 3]| p.map(Fraction::from);
    let local = match shape {
        Shape::Profile(p) => Local::Profile(LocalProfile {
            plane: LocalPlane { normal: p.normal, offset: p.offset.into() },
            centre: point(p.centre),
            sides: p.sides,
            edges: Some(p.edges.into_iter().map(glam::DVec3::from_array).collect()),
        }),
        Shape::Slot(s) => Local::Slot(LocalSlot { depth: s.depth, ends: s.ends.map(point) }),
        Shape::ArcSlot(s) => {
            let s = *s;
            Local::ArcSlot(Box::new(LocalArcSlot {
                depth: s.depth,
                centre: point(s.centre),
                radius: s.radius.into(),
                ends: s.ends.map(point),
            }))
        }
        Shape::Outline(o) => Local::Outline(LocalOutline {
            plane: LocalPlane { normal: o.normal, offset: o.offset.into() },
            pieces: o
                .pieces
                .into_iter()
                .map(|p| (point(p.from), p.arc.map(|(c, squared, ccw)| (point(c), squared.into(), ccw)), p.spline))
                .collect(),
        }),
    };
    Read { body, local, radius: None, slope: None }
}

/// The way an end slides and how far it lies that way from its part's origin: a plane's
/// normal and offset, or an axis's direction and its point's place along it.
fn slide_of(mate: &str, local: Local) -> Result<([i8; 3], Fraction), MateRefusal> {
    match local {
        Local::Plane(p) => Ok((p.normal, p.offset)),
        Local::Axis(x) => Ok((x.direction, plane_across(&x).offset)),
        _ => Err(MateRefusal {
            mates: vec![mate.to_owned()],
            ..MateRefusal::new(
                RefusalCode::UnsupportedReference,
                format!(
                    "{mate}: a Linear Coupler reads a plane or an axis, whose normal or direction is the way its part slides"
                ),
            )
        }),
    }
}

/// A radius a curved face or circle has.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Radius {
    /// The radius when it is rational; otherwise its square, for a message.
    pub value: Result<Fraction, Fraction>,
    /// For a face, whether its outward side looks away from the axis or centre.
    pub outward: Option<bool>,
}

/// One end of a mate as a solve reads it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Read {
    pub body: Body,
    pub local: Local,
    pub radius: Option<Radius>,
    /// A cone's radius gained per unit along its axis, and whether its outward side looks away
    /// from the axis.
    pub slope: Option<(Fraction, bool)>,
}

/// The plane `axis` crosses at its point, facing along it.
pub(super) fn plane_across(axis: &LocalAxis) -> LocalPlane {
    let along = axis.direction.iter().zip(&axis.through).map(|(d, p)| BigRational::from_integer((*d).into()) * p);
    LocalPlane { normal: axis.direction, offset: along.sum::<BigRational>().into() }
}

/// The exact square root of a rational, when it has one.
fn rational_root(squared: &BigRational) -> Option<BigRational> {
    if squared < &BigRational::zero() {
        return None;
    }
    let (n, d) = (squared.numer().sqrt(), squared.denom().sqrt());
    (&n * &n == *squared.numer() && &d * &d == *squared.denom()).then(|| BigRational::new(n, d))
}

fn radius_of(r: &Option<ExactRadius>) -> Option<Radius> {
    let r = r.as_ref()?;
    let squared = solver::rational(&r.squared)?;
    let value = rational_root(&squared).map(Fraction::from).ok_or_else(|| squared.into());
    Some(Radius { value, outward: r.outward })
}

/// What a proof says an end reads.
fn read_of(mate: &str, body: Body, proof: &SupportProof) -> Result<Read, MateRefusal> {
    let not_exact = || {
        MateRefusal::new(RefusalCode::UnsupportedReference, format!("{mate}: {} has no exact coordinates", proof.label))
    };
    let point = |p: &[ExactRational; 3]| -> Result<LocalPoint, MateRefusal> {
        let c = |i: usize| solver::rational(&p[i]).map(Fraction::from).ok_or_else(not_exact);
        Ok([c(0)?, c(1)?, c(2)?])
    };
    Ok(match &proof.support {
        ExactSupport::Enclosed(support) => {
            Read { body, local: Local::Native(Box::new(support.as_ref().into())), radius: None, slope: None }
        }
        ExactSupport::Plane(plane) => {
            let offset = solver::rational(&plane.offset).ok_or_else(|| {
                MateRefusal::new(RefusalCode::UnsupportedPlane, format!("{mate}: the plane has no exact offset"))
            })?;
            let plane = LocalPlane { normal: plane.normal(), offset: offset.into() };
            Read { body, local: Local::Plane(plane), radius: None, slope: None }
        }
        ExactSupport::Axis(a) => Read {
            body,
            local: Local::Axis(LocalAxis { direction: a.direction(), through: point(&a.through)? }),
            radius: radius_of(&a.radius),
            slope: a.slope.as_ref().and_then(|s| Some((solver::rational(&s.gain)?.into(), s.outward))),
        },
        ExactSupport::Point(p) => {
            Read { body, local: Local::Point(point(&p.at)?), radius: radius_of(&p.radius), slope: None }
        }
    })
}

/// What an end reads from what its mate stored, for the status: the stored axis or point,
/// or the stored normal of a plane with offset zero.
fn stored_read(end: &End) -> Option<Read> {
    read_stored_support(&end.body, &end.entity, end.support.as_ref())
}

pub(super) fn read_stored_support(body: &Body, entity: &Entity, support: Option<&StoredSupport>) -> Option<Read> {
    let exact = |v: f64| Fraction::from(solver::exact(v).unwrap_or_default());
    let radius = |r: &Option<f64>, outward: &Option<bool>| r.map(|r| Radius { value: Ok(exact(r)), outward: *outward });
    let (local, radius) = match support {
        Some(StoredSupport::Enclosed { support }) => (Local::Native(Box::new(support.as_ref().into())), None),
        Some(StoredSupport::Axis { direction, through, radius: r, outward, .. }) => {
            (Local::Axis(LocalAxis { direction: *direction, through: through.map(exact) }), radius(r, outward))
        }
        Some(StoredSupport::Point { at, radius: r, outward }) => (Local::Point(at.map(exact)), radius(r, outward)),
        Some(StoredSupport::Profile { normal, centre, sides }) => {
            let plane = LocalPlane { normal: *normal, offset: Fraction::default() };
            (Local::Profile(LocalProfile { plane, centre: centre.map(exact), sides: *sides, edges: None }), None)
        }
        Some(StoredSupport::Slot { depth, ends, .. }) => {
            (Local::Slot(LocalSlot { depth: *depth, ends: ends.map(|e| e.map(exact)) }), None)
        }
        Some(StoredSupport::ArcSlot { depth, centre, radius, ends, .. }) => (
            Local::ArcSlot(Box::new(LocalArcSlot {
                depth: *depth,
                centre: centre.map(exact),
                radius: exact(*radius),
                ends: ends.map(|e| e.map(exact)),
            })),
            None,
        ),
        Some(StoredSupport::Outline { normal, offset, pieces }) => {
            let pieces = pieces
                .iter()
                .map(|p| {
                    let arc = p.centre.zip(p.radius).map(|(c, r)| {
                        (c.map(exact), (&exact(r) * BigRational::clone(&exact(r))).into(), p.anticlockwise)
                    });
                    (p.from.map(exact), arc, p.spline.clone())
                })
                .collect();
            let plane = LocalPlane { normal: *normal, offset: exact(*offset) };
            (Local::Outline(LocalOutline { plane, pieces }), None)
        }
        None => {
            let normal = entity.stored_normal()?;
            (Local::Plane(LocalPlane { normal, offset: Fraction::default() }), None)
        }
    };
    let slope = match support {
        Some(StoredSupport::Axis { slope: Some(s), outward: Some(o), .. }) => Some((exact(*s), *o)),
        _ => None,
    };
    Some(Read { body: body.clone(), local, radius, slope })
}

/// The signed degrees a hinge has turned at the supplied poses, measured from the
/// same transverse frames and unwrapped about the same interval as its CAD stops.
pub fn hinge_angle_at(axes: &[FaceEndpoint; 2], poses: [Placement; 2], limits: [f64; 2]) -> Option<f64> {
    let [a, b] = axes;
    check_angle_limits(limits).ok()?;
    if a.path == b.path {
        return None;
    }
    let read = |axis: &FaceEndpoint| {
        let support = axis.support.as_ref()?;
        match support {
            StoredSupport::Axis { .. } => {}
            StoredSupport::Enclosed { support } if matches!(support.as_ref(), EnclosedSupport::Axis { .. }) => {}
            _ => return None,
        }
        read_stored_support(&axis.path, &axis.entity, Some(support))
    };
    let reads = [read(a)?, read(b)?];
    let poses = BTreeMap::from([(a.path.clone(), poses[0]), (b.path.clone(), poses[1])]);
    let near = ((limits[0] + limits[1]) * 0.5).to_radians();
    let angle = motion::hinge_angle(&reads, &poses, near).to_degrees();
    angle.is_finite().then_some(angle)
}

/// The solver's constraints for a mate between faces, edges or vertices, from what its
/// ends read. A Hinge gives two.
fn constraint(mate: String, reads: Vec<Read>, rule: &Rule) -> Result<Vec<Constraint>, MateRefusal> {
    let named = |code: RefusalCode, message: &str| MateRefusal {
        mates: vec![mate.clone()],
        ..MateRefusal::new(code, format!("{mate}: {message}"))
    };
    let unsupported = |message: &str| named(RefusalCode::UnsupportedReference, message);
    let unfit = || fit::refusal(&mate, rule);
    let forms: Vec<Form> = reads.iter().map(Form::of).collect();
    if !fit::takes(rule, &forms) {
        return Err(unfit());
    }
    let plain;
    let (rule, reads) = match rule {
        Rule::Picked(inner) => {
            let (rule, reads) = fit::as_picked(&mate, inner, reads)?;
            plain = rule;
            (&plain, reads)
        }
        _ => (rule, reads),
    };
    let unfit = || fit::refusal(&mate, rule);
    let exact = |d: f64| -> Result<Fraction, MateRefusal> {
        let exact = solver::exact(d).map(Fraction::from);
        exact.ok_or_else(|| MateRefusal::invalid(format!("{mate}: the distance is not finite")))
    };
    let nonparallel_width = matches!(rule, Rule::Width { .. })
        && reads.as_chunks::<2>().0.iter().any(|pair| match (&pair[0].local, &pair[1].local) {
            (Local::Plane(p), Local::Plane(q)) => p.normal.iter().zip(q.normal).any(|(x, y)| x.abs() != y.abs()),
            _ => false,
        });
    if matches!(
        rule,
        Rule::Mechanical { .. } | Rule::Hinge { limits: Some(_), .. } | Rule::Path { .. } | Rule::Cam { .. }
    ) || nonparallel_width
        || (matches!(rule, Rule::Tangent { .. }) && reads.iter().any(|r| r.slope.is_some()))
        || reads.iter().any(|r| matches!(r.local, Local::Native(_) | Local::ArcSlot(_)))
    {
        return motion::native_constraint(mate, reads, rule);
    }
    let mut reads = reads.into_iter();
    let first = reads.next().expect("two ends");
    let second = reads.next().expect("two ends");
    let (a, b) = (first.body, second.body);
    let out = match rule {
        Rule::Picked(_) | Rule::Mechanical { .. } | Rule::Path { .. } | Rule::Cam { .. } => {
            unreachable!("picked rules are made plain, and mechanical, path and cam ones use bounded residuals")
        }
        Rule::Angle { min, max, limit } => {
            check_angle_limits([*min, *max])?;
            let third = reads.next().expect("reference direction");
            let dir = |l: Local| match l {
                Local::Plane(p) => Ok(p.normal),
                Local::Axis(x) => Ok(x.direction),
                _ => Err(unfit()),
            };
            let directions = [dir(first.local)?, dir(second.local)?, dir(third.local)?];
            vec![Constraint::Motion {
                mate,
                relation: Box::new(Relation::Angle {
                    a,
                    b,
                    reference: third.body,
                    directions,
                    min: *min,
                    max: *max,
                    limit: *limit,
                }),
            }]
        }
        Rule::Parallel { sign, distance, coincident } => {
            let at = |d: f64| if *coincident { "in the plane".to_owned() } else { format!("{d} mm from the plane") };
            match (first.local, second.local, distance) {
                (Local::Plane(plane_a), Local::Plane(plane_b), _) => {
                    let along = distance.map(Along::Distance);
                    vec![Constraint::Parallel { mate, a, b, plane_a, plane_b, sign: *sign, along }]
                }
                (Local::Axis(axis_a), Local::Axis(axis_b), None) => {
                    vec![Constraint::Axes { mate, a, b, axis_a, axis_b, sign: *sign, coaxial: false }]
                }
                (Local::Plane(plane), Local::Axis(axis), Some(d)) => {
                    let (gap, says) = (exact(*d)?, at(*d));
                    let (point, direction) = (axis.through, Some(axis.direction));
                    vec![Constraint::FromPlane { mate, a, plane, b, point, direction, gap, upto: None, says }]
                }
                (Local::Axis(axis), Local::Plane(plane), Some(d)) => {
                    let (gap, says) = (exact(*d)?, at(*d));
                    let (point, direction) = (axis.through, Some(axis.direction));
                    vec![Constraint::FromPlane { mate, a: b, plane, b: a, point, direction, gap, upto: None, says }]
                }
                (Local::Plane(plane), Local::Point(point), Some(d)) => {
                    let (gap, says) = (exact(*d)?, at(*d));
                    vec![Constraint::FromPlane { mate, a, plane, b, point, direction: None, gap, upto: None, says }]
                }
                (Local::Point(point), Local::Plane(plane), Some(d)) => {
                    let (gap, says) = (exact(*d)?, at(*d));
                    vec![Constraint::FromPlane {
                        mate,
                        a: b,
                        plane,
                        b: a,
                        point,
                        direction: None,
                        gap,
                        upto: None,
                        says,
                    }]
                }
                (Local::Axis(axis_a), Local::Axis(axis_b), Some(_)) if *coincident => {
                    vec![Constraint::Axes { mate, a, b, axis_a, axis_b, sign: *sign, coaxial: true }]
                }
                (Local::Axis(axis), Local::Point(point), Some(_)) if *coincident => {
                    vec![Constraint::OnAxis { mate, a, axis, b, point }]
                }
                (Local::Point(point), Local::Axis(axis), Some(_)) if *coincident => {
                    vec![Constraint::OnAxis { mate, a: b, axis, b: a, point }]
                }
                (Local::Point(point_a), Local::Point(point_b), Some(_)) if *coincident => {
                    vec![Constraint::Points { mate, a, point_a, b, point_b }]
                }
                (x, y, Some(d)) => {
                    if *d < 0.0 {
                        return Err(named(
                            RefusalCode::InvalidValue,
                            "a distance between two points or two centre lines cannot be less than zero",
                        ));
                    }
                    let end = |l| match l {
                        Local::Point(p) => Ok(DistanceEntity::Point(p)),
                        Local::Axis(x) => Ok(DistanceEntity::Axis(x)),
                        _ => Err(unfit()),
                    };
                    let ends = [end(x)?, end(y)?];
                    let distance = exact(*d)?;
                    vec![Constraint::Motion {
                        mate,
                        relation: Box::new(Relation::Separation {
                            a,
                            b,
                            ends: Box::new(ends),
                            distance,
                            parallel: Some(*sign),
                        }),
                    }]
                }
                (_, _, None) => return Err(unfit()),
            }
        }
        Rule::Perpendicular => match (first.local, second.local) {
            (Local::Plane(plane_a), Local::Plane(plane_b)) => {
                vec![Constraint::Perpendicular { mate, a, b, plane_a, plane_b }]
            }
            (Local::Axis(axis_a), Local::Axis(axis_b)) => {
                vec![Constraint::Axes { mate, a, b, axis_a, axis_b, sign: 0, coaxial: false }]
            }
            _ => return Err(unfit()),
        },
        Rule::Width { sign, mode } => {
            let plane = |l: Local| match l {
                Local::Plane(p) => Ok(p),
                _ => Err(unfit()),
            };
            let (plane_a, groove) = (plane(first.local)?, plane(second.local)?);
            let (t, u) = (reads.next().expect("four planes"), reads.next().expect("four planes"));
            let (tab_body, tab, other_body, other_tab) = (t.body, plane(t.local)?, u.body, plane(u.local)?);
            if b != a || other_body != tab_body || tab_body == a {
                let message = format!("{mate}: a groove's faces are on one part and a tab's on another");
                return Err(MateRefusal { mates: vec![mate], ..MateRefusal::invalid(message) });
            }
            let along = Some(Along::Width { groove, tab: other_tab, mode: mode.clone() });
            vec![Constraint::Parallel { mate, a, b: tab_body, plane_a, plane_b: tab, sign: *sign, along }]
        }
        Rule::Concentric { sign, lock } => {
            let m = mate.clone();
            let mut out = match (first.local, second.local) {
                (Local::Axis(axis_a), Local::Axis(axis_b)) => {
                    let sign =
                        sign.ok_or_else(|| MateRefusal::invalid(format!("{mate}: two axes need an alignment")))?;
                    let (a, b) = (a.clone(), b.clone());
                    vec![Constraint::Axes { mate: m, a, b, axis_a, axis_b, sign, coaxial: true }]
                }
                (Local::Axis(axis), Local::Point(point)) => {
                    vec![Constraint::OnAxis { mate: m, a: a.clone(), axis, b: b.clone(), point }]
                }
                (Local::Point(point), Local::Axis(axis)) => {
                    vec![Constraint::OnAxis { mate: m, a: b.clone(), axis, b: a.clone(), point }]
                }
                (Local::Point(point_a), Local::Point(point_b)) => {
                    vec![Constraint::Points { mate: m, a: a.clone(), point_a, b: b.clone(), point_b }]
                }
                _ => return Err(unfit()),
            };
            if let Some(turn) = lock {
                if !matches!(out[0], Constraint::Axes { .. }) {
                    return Err(MateRefusal::invalid(format!(
                        "{mate}: Lock rotation takes two round faces or straight edges, not a ball or a corner"
                    )));
                }
                out.push(Constraint::Turn { mate, a, b, relative: turn.rotation()? });
            }
            out
        }
        Rule::Tangent { sign } => {
            let Local::Plane(plane) = first.local else {
                let radius = |r: Option<Radius>| -> Result<(Fraction, bool), MateRefusal> {
                    let Some(Radius { value: Ok(r), outward: Some(outward) }) = r else {
                        return Err(unsupported(
                            "the size of these round faces is not known well enough to touch them",
                        ));
                    };
                    Ok((r, outward))
                };
                let (ra, oa) = radius(first.radius)?;
                let (rb, ob) = radius(second.radius)?;
                let external = (oa == ob) == (*sign < 0);
                if !external && ra == rb {
                    return Err(unsupported(
                        "both faces are the same size, so one fits the other all round; use Concentric",
                    ));
                }
                let distance = Fraction::from(if external { &*ra + &*rb } else { (&*ra - &*rb).abs() });
                let end = |l| match l {
                    Local::Axis(x) => Ok(DistanceEntity::Axis(x)),
                    Local::Point(p) => Ok(DistanceEntity::Point(p)),
                    _ => Err(unfit()),
                };
                let ends = [end(first.local)?, end(second.local)?];
                return Ok(vec![Constraint::Motion {
                    mate,
                    relation: Box::new(Relation::Separation { a, b, ends: Box::new(ends), distance, parallel: None }),
                }]);
            };
            let Some(Radius { value, outward: Some(outward) }) = second.radius else {
                return Err(unfit());
            };
            let r =
                value.map_err(|_| unsupported("the size of this round face is not known well enough to touch it"))?;
            // The axis or centre sits one radius in front of the plane, or behind it: in
            // front when a shaft's outward side meets the plane's opposed, or a bore's
            // aligned.
            let gap = if outward == (*sign < 0) { r } else { Fraction::from(-&*r) };
            let says = "tangent".to_owned();
            match second.local {
                Local::Axis(axis) => {
                    let (point, direction) = (axis.through, Some(axis.direction));
                    vec![Constraint::FromPlane { mate, a, plane, b, point, direction, gap, upto: None, says }]
                }
                Local::Point(point) => {
                    vec![Constraint::FromPlane { mate, a, plane, b, point, direction: None, gap, upto: None, says }]
                }
                Local::Native(_)
                | Local::Plane(_)
                | Local::Profile(_)
                | Local::Slot(_)
                | Local::ArcSlot(_)
                | Local::Outline(_) => return Err(unfit()),
            }
        }
        Rule::Hinge { sign, plane_sign, .. } => {
            let (Local::Axis(axis_a), Local::Axis(axis_b)) = (first.local, second.local) else {
                return Err(unfit());
            };
            let (p, q) = (reads.next().expect("four ends"), reads.next().expect("four ends"));
            let (Local::Plane(plane_a), Local::Plane(plane_b)) = (p.local, q.local) else {
                return Err(unfit());
            };
            vec![
                Constraint::Axes { mate: mate.clone(), a, b, axis_a, axis_b, sign: *sign, coaxial: true },
                Constraint::Parallel {
                    mate,
                    a: p.body,
                    b: q.body,
                    plane_a,
                    plane_b,
                    sign: *plane_sign,
                    along: Some(Along::Distance(0.0)),
                },
            ]
        }
        Rule::Symmetric { sign } => {
            let third = reads.next().expect("three ends");
            let Local::Plane(plane) = third.local else {
                return Err(unfit());
            };
            if let (Some(ra), Some(rb)) = (&first.radius, &second.radius)
                && ra.value != rb.value
            {
                return Err(unsupported("the two have different radii; a Symmetric mirrors equal ones"));
            }
            let directed =
                || sign.ok_or_else(|| MateRefusal::invalid(format!("{mate}: two planes or axes need an alignment")));
            let (ends, sign) = match (first.local, second.local) {
                (Local::Plane(p), Local::Plane(q)) => (Mirrored::Planes(p, q), directed()?),
                (Local::Axis(p), Local::Axis(q)) => (Mirrored::Axes(p, q), directed()?),
                (Local::Point(p), Local::Point(q)) => (Mirrored::Points(p, q), 1),
                _ => return Err(unfit()),
            };
            vec![Constraint::Symmetric { mate, a, b, s: third.body, plane, ends, sign }]
        }
        Rule::Coupler { ratio, reverse, offset, references, frame } => {
            let slide = |body: Body, local: Local, from: &Option<Body>| -> Result<Slide, MateRefusal> {
                let (direction, offset) = slide_of(&mate, local)?;
                Ok(Slide { body, direction, offset, from: from.clone(), frame: frame.clone() })
            };
            let (sa, sb) = (slide(a, first.local, &references[0])?, slide(b, second.local, &references[1])?);
            vec![Constraint::Coupler {
                mate,
                a: sa,
                b: sb,
                ratio: ratio.clone(),
                reverse: *reverse,
                offset: offset.clone(),
            }]
        }
        Rule::Limit { sign, min, max } => {
            let (gap, upto) = (exact(*min)?, Some(exact(*max)?));
            let says = format!("from {min} mm to {max} mm");
            match (first.local, second.local) {
                (Local::Plane(plane_a), Local::Plane(plane_b)) => {
                    let along = Some(Along::Range(*min, *max));
                    vec![Constraint::Parallel { mate, a, b, plane_a, plane_b, sign: *sign, along }]
                }
                (Local::Plane(plane), Local::Axis(axis)) => {
                    let (point, direction) = (axis.through, Some(axis.direction));
                    vec![Constraint::FromPlane { mate, a, plane, b, point, direction, gap, upto, says }]
                }
                (Local::Axis(axis), Local::Plane(plane)) => {
                    let (point, direction) = (axis.through, Some(axis.direction));
                    vec![Constraint::FromPlane { mate, a: b, plane, b: a, point, direction, gap, upto, says }]
                }
                (Local::Plane(plane), Local::Point(point)) => {
                    vec![Constraint::FromPlane { mate, a, plane, b, point, direction: None, gap, upto, says }]
                }
                (Local::Point(point), Local::Plane(plane)) => {
                    vec![Constraint::FromPlane { mate, a: b, plane, b: a, point, direction: None, gap, upto, says }]
                }
                _ => return Err(unfit()),
            }
        }
        Rule::Profile { sign, distance, lock } => {
            let (Local::Profile(pa), Local::Profile(pb)) = (first.local, second.local) else {
                return Err(unfit());
            };
            let kind = |sides: Option<u32>| match sides {
                None => "a circle".to_owned(),
                Some(4) => "a rectangle".to_owned(),
                Some(n) => format!("a {n}-sided polygon"),
            };
            if pa.sides != pb.sides {
                return Err(unsupported(&format!(
                    "Profile Center centres two profiles of one kind, not {} and {}",
                    kind(pa.sides),
                    kind(pb.sides)
                )));
            }
            let axis = LocalAxis { direction: pa.plane.normal, through: pa.centre };
            let normal = pa.plane.normal;
            let mut out = vec![
                Constraint::Parallel {
                    mate: mate.clone(),
                    a: a.clone(),
                    b: b.clone(),
                    plane_a: pa.plane,
                    plane_b: pb.plane,
                    sign: *sign,
                    along: Some(Along::Distance(*distance)),
                },
                Constraint::OnAxis { mate: mate.clone(), a: a.clone(), axis, b: b.clone(), point: pb.centre },
            ];
            match (pa.sides, lock) {
                (Some(_), Some(_)) => {
                    return Err(MateRefusal::invalid(format!(
                        "{mate}: Lock rotation holds two circles' turn; polygons are held by their edges"
                    )));
                }
                (Some(_), None) => {
                    let edges = pa.edges.zip(pb.edges);
                    out.push(Constraint::Spin { mate, a, b, normal, edges });
                }
                (None, Some(turn)) => {
                    out.push(Constraint::Turn { mate, a, b, relative: turn.rotation()? });
                }
                (None, None) => {}
            }
            out
        }
        Rule::Slot { sign, mode, lock } => {
            let Local::Slot(slot) = first.local else {
                return Err(unfit());
            };
            let Local::Axis(axis) = second.local else {
                return Err(unfit());
            };
            let mut out = vec![Constraint::Slot {
                mate: mate.clone(),
                a: a.clone(),
                slot,
                b: b.clone(),
                axis,
                sign: *sign,
                mode: mode.clone(),
            }];
            if let Some(turn) = lock {
                out.push(Constraint::Turn { mate, a, b, relative: turn.rotation()? });
            }
            out
        }
    };
    Ok(out)
}

fn signed_gap(a: &PlaneProof, b: &PlaneProof, placements: &[Placement; 2]) -> Result<BigRational, MateRefusal> {
    let off = |_| MateRefusal::new(RefusalCode::UnsupportedPlacement, "a face is placed off the world axes");
    // Only a placement that takes the normal exactly onto an axis is proved: one that
    // lands within a tolerance of it is tilted, and far out the tilt is a real gap.
    let normal = |p: &PlaneProof, at: &Placement| {
        solver::turned(at.rotation, p.plane.normal()).map(|n| n.map(f64::from)).ok_or(())
    };
    let (na, nb) = (normal(a, &placements[0]).map_err(off)?, normal(b, &placements[1]).map_err(off)?);
    let axis = na.iter().position(|c| *c != 0.0).expect("a unit axis");
    if nb[axis] == 0.0 {
        return Err(MateRefusal::new(RefusalCode::NotParallel, "the two faces' planes are not parallel"));
    }
    let whole = |v: f64| BigRational::from_integer(BigInt::from(v as i64));
    let side = whole(na[axis]);
    let relation = whole(if na[axis] == nb[axis] { 1.0 } else { -1.0 });
    let exact = |v: f64| solver::exact(v).ok_or_else(|| MateRefusal::invalid("a placement is not finite"));
    let (ta, tb) = (exact(placements[0].translation[axis])?, exact(placements[1].translation[axis])?);
    let offset = |p: &PlaneProof| {
        solver::rational(&p.plane.offset)
            .ok_or_else(|| MateRefusal::new(RefusalCode::UnsupportedPlane, "the plane has no exact offset"))
    };
    Ok(side * (tb - ta) + relation * offset(b)? - offset(a)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::path::Step;

    fn q(n: i64, d: i64) -> BigRational {
        BigRational::new(BigInt::from(n), BigInt::from(d))
    }
    fn f(n: i64) -> Fraction {
        q(n, 1).into()
    }

    fn body(id: u32) -> Body {
        OccurrencePath::root().child(Step::component(ComponentId(id)))
    }

    fn plane(normal: [i8; 3], offset: i64) -> Read {
        Read { body: body(2), local: Local::Plane(LocalPlane { normal, offset: f(offset) }), radius: None, slope: None }
    }

    fn shaft(squared: BigRational, outward: Option<bool>) -> Read {
        let value = rational_root(&squared).map(Fraction::from).ok_or_else(|| squared.into());
        Read {
            body: body(4),
            local: Local::Axis(LocalAxis { direction: [0, 0, 1], through: LocalPoint::default() }),
            radius: Some(Radius { value, outward }),
            slope: None,
        }
    }

    fn gap(c: &[Constraint]) -> Fraction {
        let [Constraint::FromPlane { gap, .. }] = c else { panic!("one constraint from the plane: {c:?}") };
        gap.clone()
    }

    #[test]
    fn rational_roots_are_exact_or_absent() {
        assert_eq!(rational_root(&q(16, 9)), Some(q(4, 3)));
        assert_eq!(rational_root(&q(0, 1)), Some(q(0, 1)));
        assert_eq!(rational_root(&q(2, 1)), None);
        assert_eq!(rational_root(&q(-4, 1)), None);
    }

    /// A shaft lies in front of a plane it meets opposed, a bore's wall behind it, and the
    /// other way round when aligned.
    #[test]
    fn a_tangent_puts_the_axis_one_radius_from_the_plane_on_the_right_side() {
        let tangent = |outward: bool, sign: i8| {
            let reads = vec![plane([0, 0, 1], 10), shaft(q(16, 1), Some(outward))];
            gap(&constraint("T".into(), reads, &Rule::Tangent { sign }).unwrap())
        };
        assert_eq!(tangent(true, -1), f(4));
        assert_eq!(tangent(true, 1), f(-4));
        assert_eq!(tangent(false, -1), f(-4));
        assert_eq!(tangent(false, 1), f(4));
    }

    #[test]
    fn a_tangent_refuses_an_irrational_radius_and_an_edge_by_name() {
        let reads = vec![plane([0, 0, 1], 10), shaft(q(2, 1), Some(true))];
        let refused = constraint("T".into(), reads, &Rule::Tangent { sign: -1 }).unwrap_err();
        assert_eq!((refused.code, refused.mates.clone()), (RefusalCode::UnsupportedReference, vec!["T".to_owned()]));
        assert!(refused.message.contains("size of this round face"), "{}", refused.message);
        let reads = vec![plane([0, 0, 1], 10), shaft(q(16, 1), None)];
        let refused = constraint("T".into(), reads, &Rule::Tangent { sign: -1 }).unwrap_err();
        assert_eq!(refused.code, RefusalCode::UnsupportedReference);
    }

    #[test]
    fn a_distance_across_two_axes_is_bounded_and_a_coincident_one_is_coaxial() {
        let axes = || vec![shaft(q(16, 1), Some(true)), Read { body: body(2), ..shaft(q(16, 1), Some(false)) }];
        let distance = Rule::Parallel { sign: 1, distance: Some(5.0), coincident: false };
        let made = constraint("D".into(), axes(), &distance).unwrap();
        assert!(matches!(made[..], [Constraint::Motion { .. }]));
        let coincident = Rule::Parallel { sign: 1, distance: Some(0.0), coincident: true };
        let made = constraint("C".into(), axes(), &coincident).unwrap();
        assert!(matches!(made[..], [Constraint::Axes { coaxial: true, sign: 1, .. }]));
    }

    #[test]
    fn a_plane_and_an_axis_read_from_either_end_measure_from_the_plane() {
        let rule = Rule::Parallel { sign: 1, distance: Some(3.0), coincident: false };
        for reads in [
            vec![plane([0, 0, 1], 10), shaft(q(16, 1), Some(true))],
            vec![shaft(q(16, 1), Some(true)), plane([0, 0, 1], 10)],
        ] {
            let made = constraint("D".into(), reads, &rule).unwrap();
            let [Constraint::FromPlane { a, b, gap, direction, .. }] = &made[..] else { panic!("{made:?}") };
            assert_eq!((a, b, gap, direction), (&body(2), &body(4), &f(3), &Some([0, 0, 1])));
        }
    }

    #[test]
    fn concentric_takes_no_planes_and_validates_saved_turns() {
        let rule = Rule::Concentric { sign: Some(1), lock: None };
        let refused = constraint("C".into(), vec![plane([0, 0, 1], 0), shaft(q(1, 1), Some(true))], &rule).unwrap_err();
        assert_eq!(refused.code, RefusalCode::UnsupportedReference);
        let axes = || vec![Read { body: body(2), ..shaft(q(16, 1), Some(false)) }, shaft(q(16, 1), Some(true))];
        let skew = Rule::Concentric { sign: Some(1), lock: Some(StoredTurn::Cube([[1, 1, 0], [0, 1, 0], [0, 0, 1]])) };
        assert_eq!(constraint("C".into(), axes(), &skew).unwrap_err().code, RefusalCode::Invalid);
        let quarter =
            Rule::Concentric { sign: Some(1), lock: Some(StoredTurn::Cube([[0, -1, 0], [1, 0, 0], [0, 0, 1]])) };
        let made = constraint("C".into(), axes(), &quarter).unwrap();
        assert!(matches!(made[..], [Constraint::Axes { .. }, Constraint::Turn { .. }]));
    }
}

//! What moves when something of an assembly is moved, read once for all the steps it takes.
//!
//! A drag and a motion ask for one step after another of the same mates. What a step changes is
//! where parts are, how far coupled joints have turned and the values that are driven. The faces the
//! mates are on, their numbers and which parts they tie stay the same, and most of them have no way
//! to reach what is moved. So the mates are read and proved once, those that can bear on what moves
//! are kept, and each step is solved with those alone: the parts of a mechanism are the connected
//! parts of the graph its mates make, taken apart at every part that is held whole, as Kramer has it
//! (*Solving Geometric Constraint Systems*, 1992), and nothing outside one bears on what happens in
//! it. When the drag is let go the whole assembly is proved as it is after any other edit.

use std::collections::{BTreeMap, BTreeSet};

use soliddraft_document::ContentHash;

use super::bodies::{Gathered, Rule, Scope};
use super::command::ProvenProblem;
use super::motion::{self, Groups, Relation};
use super::solver::{Body, Constraint, SolverStatus};
use super::{MateId, MateRefusal};
use crate::document::AssemblyDocument;
use crate::placement::Placement;
use crate::schema::Assembly;

/// What is moved.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Moves {
    /// These movers, by hand.
    Parts(BTreeSet<Body>),
    /// What these mates of the root hold, by their values.
    Values(BTreeSet<MateId>),
}

/// The mates that bear on what is moved, and their movers.
pub(crate) struct Mechanism {
    moves: Moves,
    /// The assembly they were read from.
    revision: ContentHash,
    problem: ProvenProblem,
    /// The mates among them that say something else where the parts are elsewhere or a value is
    /// driven, by name. They are read again for each step.
    fresh: BTreeSet<String>,
    /// Whether any of them couples joints, whose turns are counted.
    coupled: bool,
    /// What the last status found of them.
    pub(super) groups: Groups,
}

impl AssemblyDocument {
    /// Runs `step`, one step of moving `moves`, solved with what bears on that alone. The truths it
    /// solves differ from the accepted one in where the parts are, their turns and the values
    /// `moves` drives.
    pub(crate) fn moving<T>(
        &mut self,
        moves: Moves,
        step: impl FnOnce(&mut Self) -> Result<T, MateRefusal>,
    ) -> Result<T, MateRefusal> {
        self.take_hold(moves)?;
        let outer = std::mem::replace(&mut self.stepping, true);
        let out = step(self);
        self.stepping = outer;
        out
    }

    /// Reads what bears on `moves`, unless that is what the last step read.
    fn take_hold(&mut self, moves: Moves) -> Result<(), MateRefusal> {
        let revision = self.assembly.revision();
        if self.mechanism.as_ref().is_some_and(|m| m.moves == moves && m.revision == *revision) {
            return Ok(());
        }
        let revision = revision.clone();
        let problem = self.gather(&Scope::new(&self.assembly, &self.table, &self.store))?;
        let driven: BTreeSet<String> = match &moves {
            Moves::Parts(_) => BTreeSet::new(),
            Moves::Values(ids) => {
                let driven = self.assembly.known_mates().filter(|m| ids.contains(&m.id()));
                driven.map(|m| m.name().to_owned()).collect()
            }
        };
        let resting = problem.mates.iter().filter(|m| rests_on_places(m)).map(|m| m.name().to_owned());
        let mut fresh: BTreeSet<String> = resting.chain(driven.iter().cloned()).collect();
        let whole = self.prove_problem(problem)?;
        let held: BTreeSet<Body> = match &moves {
            Moves::Parts(parts) => parts.clone(),
            Moves::Values(_) => whole.movers_of(&driven),
        };
        let problem = whole.around(&held);
        fresh.retain(|name| problem.constraints.iter().any(|c| c.mate() == name));
        let coupled = problem.constraints.iter().any(couples);
        self.mechanism = Some(Mechanism { moves, revision, problem, fresh, coupled, groups: Groups::default() });
        Ok(())
    }

    /// Whether a mate reads `body`, of what the step under way moves.
    pub(super) fn moves_by_mates(&self, body: &Body) -> bool {
        self.mechanism.as_ref().is_some_and(|m| m.problem.bodies.contains_key(body))
    }

    /// Whether joints are coupled among what the step under way moves.
    pub(super) fn counts_turns(&self) -> bool {
        self.mechanism.as_ref().is_some_and(|m| m.coupled)
    }

    /// What the mates of `truth` ask: of what the step under way moves, or else of every part.
    pub(super) fn asked(&mut self, truth: &Assembly) -> Result<ProvenProblem, MateRefusal> {
        let scope = Scope::new(truth, &self.table, &self.store);
        let Some(mechanism) = self.mechanism.as_ref().filter(|_| self.stepping) else {
            let problem = self.gather(&scope)?;
            return self.prove_problem(problem);
        };
        let mut problem = mechanism.problem.clone();
        for (body, at) in &mut problem.bodies {
            let missing = || MateRefusal::invalid(format!("no occurrence at {body}"));
            *at = scope.world(body).ok_or_else(missing)?;
        }
        turned(&mut problem.constraints, &scope);
        if mechanism.fresh.is_empty() {
            return Ok(problem);
        }
        let fresh = mechanism.fresh.clone();
        let read = self.gather_named(&scope, &fresh)?;
        let mut read = self.prove_problem(read)?.by_mate();
        let old = std::mem::take(&mut problem.constraints).into_iter();
        problem.constraints = old
            .flat_map(|c| if fresh.contains(c.mate()) { read.remove(c.mate()).unwrap_or_default() } else { vec![c] })
            .collect();
        Ok(problem)
    }

    /// The status of what `truth` holds, or of what the step under way moves.
    pub(super) fn verified(&mut self, truth: &Assembly) -> Result<SolverStatus, MateRefusal> {
        let p = self.asked(truth)?;
        self.verify(p)
    }

    /// What the last status found, of the step's own parts while one is under way.
    pub(super) fn last_groups(&mut self) -> &mut Groups {
        match self.mechanism.as_mut().filter(|_| self.stepping) {
            Some(mechanism) => &mut mechanism.groups,
            None => &mut self.groups,
        }
    }
}

/// Whether what `mate` asks depends on where the parts are, beside the turns of a coupled joint: a
/// coupler measures from the frame of the assembly that holds its part, and that may move.
fn rests_on_places(mate: &Gathered) -> bool {
    let Gathered::Between { ends, rule: Rule::Coupler { references, .. }, .. } = mate else { return false };
    references.iter().any(Option::is_none) && ends[0].body.steps().len() > 1
}

fn couples(c: &Constraint) -> bool {
    let Constraint::Motion { relation, .. } = c else { return false };
    matches!(relation.as_ref(), Relation::Native { rule, .. } if matches!(rule.as_ref(), Rule::Mechanical { .. }))
}

/// Puts the turns coupled joints have made in `scope` on their constraints.
fn turned(constraints: &mut [Constraint], scope: &Scope) {
    let mut own: Option<BTreeMap<MateId, [f64; 2]>> = None;
    for c in constraints {
        let Constraint::Motion { relation, .. } = c else { continue };
        let Relation::Native { rule, .. } = relation.as_mut() else { continue };
        let Rule::Mechanical { id, scope: holder, angles, .. } = rule.as_mut() else { continue };
        let said = if holder.is_root() {
            let own = own
                .get_or_insert_with(|| scope.truth.known_mates().filter_map(|m| Some((m.id(), m.turns()?))).collect());
            own.get(id).copied()
        } else {
            scope.turns_kept(holder, *id)
        };
        // One that a sub-assembly's own file has is the same at every step.
        *angles = said.unwrap_or(*angles);
    }
}

/// The parts and mates that `held` can bear on, by index: those joined to them by mates that do not
/// pass through a part held whole, with the frames of flexible sub-assemblies around them and all
/// that is in those.
pub(super) fn reached(
    bodies: &BTreeMap<Body, Placement>,
    mated: &motion::Mated,
    held: &BTreeSet<Body>,
) -> (BTreeSet<Body>, BTreeSet<usize>) {
    let mut parts: Vec<_> = motion::parts(bodies, mated, true).into_iter().map(Some).collect();
    let whole = |c: &Constraint| match c {
        Constraint::Origin { body, axes: true, .. } => Some(body.clone()),
        _ => None,
    };
    let whole: BTreeSet<Body> = mated.constraints.iter().filter_map(whole).collect();
    let (mut out, mut which) = (BTreeSet::new(), BTreeSet::new());
    let mut waiting: Vec<Body> = held.iter().filter(|b| bodies.contains_key(*b)).cloned().collect();
    let mut seen: BTreeSet<Body> = BTreeSet::new();
    while let Some(body) = waiting.pop() {
        if !seen.insert(body.clone()) {
            continue;
        }
        waiting.extend(mated.frames.iter().filter(|f| body.starts_with(f)).cloned());
        if mated.frames.contains(&body) {
            waiting.extend(bodies.keys().filter(|b| b.starts_with(&body)).cloned());
        }
        for part in parts.iter_mut().filter(|p| p.as_ref().is_some_and(|(b, _)| b.contains_key(&body))) {
            let (bodies, mates) = part.take().expect("not taken yet");
            // What is held whole ends the part, and is not gone on from.
            waiting.extend(bodies.keys().filter(|b| !whole.contains(*b)).cloned());
            out.extend(bodies.into_keys());
            which.extend(mates);
        }
        out.insert(body);
    }
    (out, which)
}

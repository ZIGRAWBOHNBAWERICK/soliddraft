//! Taking hold of a part at a point and pulling it.
//!
//! A pointer says where one point of a part should go, or how the part should turn, and nothing
//! about the rest. [`AssemblyDocument::preview_drag`] asks for a whole placement: a crank asked
//! to move and keep its turn cannot do either. A [`Pull`] asks for no more than the pointer
//! says, and what the mates leave free answers it (`motion/pull.rs`).
use std::cell::Cell;
use std::collections::BTreeSet;

use glam::{DMat3, DQuat, DVec3};
use serde::{Deserialize, Serialize};

use crate::interference::motion::Wish;
use crate::mates::bodies::Scope;
use crate::mates::command::Wanted;
use crate::mates::mechanism::Moves;
use crate::mates::{MateRefusal, RefusalCode};
use crate::schema::Assembly;
use crate::{AssemblyDocument, OccurrencePath, Placement};

/// What a drag asks of the part it holds.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pull {
    /// The point taken hold of, in the part's own frame, in millimetres.
    pub grip: [f64; 3],
    /// What should come of it.
    pub to: Aim,
}

/// Where a [`Pull`] goes.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Aim {
    /// The point taken hold of comes here, in the assembly's frame. The part keeps its turn as
    /// far as it can come there without turning.
    Point([f64; 3]),
    /// The point taken hold of comes on the line through `from` along `along`, as a pointer has it,
    /// both in the assembly's frame. It moves across the line in the plane that faces `facing`,
    /// where the viewer looks, and is asked for nothing along it.
    Line {
        /// A point of the line.
        from: [f64; 3],
        /// The way it runs.
        along: [f64; 3],
        /// The way the viewer looks.
        facing: [f64; 3],
    },
    /// The part turns, about axes of the assembly's frame. The point taken hold of stays where it is
    /// as far as the part can turn about it. How far round is said too, so more than half a turn
    /// goes the way it was asked, and takes what is geared to it along.
    Turn {
        /// The rotation it is counted from, x, y, z, w.
        from: [f64; 4],
        /// How far it had come when it was taken hold of, as `by` is given.
        since: [[f64; 3]; 2],
        /// Two turns from there, the second made first: each an axis times radians.
        by: [[f64; 3]; 2],
    },
}

/// What the mates leave of a pull.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Freedom {
    /// The part cannot move at all.
    None,
    /// It can move, but nothing of what is asked.
    Other,
    /// It can move as it is asked, some of the way at least.
    Asked,
}

/// How the pulls of a drag, or of the last one, have gone.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pulls {
    /// As far as the last one was followed.
    pub asked: Option<Pull>,
    /// What the mates leave of them, once one was solved.
    pub freedom: Option<Freedom>,
    /// Why the last one was refused, when it was.
    pub refused: Option<MateRefusal>,
    /// Why the drag was not kept when it was let go, however it was moved: the parts are back where
    /// they were.
    pub unkept: Option<MateRefusal>,
}

/// Where a pull has come.
pub(crate) struct Pulled {
    pub candidate: Assembly,
    pub freedom: Freedom,
    pub asked: Option<Pull>,
}

/// The most a turn goes at once: less than half a turn, which has two ways round.
const STEP: f64 = std::f64::consts::FRAC_PI_4;
/// A part that falls this far behind a turn is held, and is not asked for more.
const BEHIND: f64 = std::f64::consts::FRAC_PI_2;
/// The most a part is turned by one pull.
const TURNS: f64 = 100.0;

impl Pull {
    /// Brings `grip` to `point`.
    pub fn point(grip: DVec3, point: DVec3) -> Pull {
        Pull { grip: grip.to_array(), to: Aim::Point(point.to_array()) }
    }

    /// Brings `grip` under a pointer: on the line through `from` along `along`, seen by a viewer
    /// who looks along `facing`.
    pub fn line(grip: DVec3, [from, along, facing]: [DVec3; 3]) -> Pull {
        let [from, along, facing] = [from, along, facing].map(|v| v.to_array());
        Pull { grip: grip.to_array(), to: Aim::Line { from, along, facing } }
    }

    /// Turns the part about `grip` from the rotation `from`: by `by[1]`, then by `by[0]`, each an
    /// axis times radians. It has come `since` already.
    pub fn turn(grip: DVec3, from: DQuat, since: [DVec3; 2], by: [DVec3; 2]) -> Pull {
        let [since, by] = [since, by].map(|turns| turns.map(|v| v.to_array()));
        Pull { grip: grip.to_array(), to: Aim::Turn { from: from.to_array(), since, by } }
    }

    /// The rotation a turn ends at.
    pub(crate) fn rotation(&self) -> Option<DQuat> {
        let Aim::Turn { from, by, .. } = self.to else { return None };
        let [last, first] = by.map(|v| DQuat::from_scaled_axis(DVec3::from_array(v)));
        Some(last * first * DQuat::from_array(from))
    }

    /// The pulls that lead here from `last`, as far as this drag was followed: a wide turn in steps
    /// that each have one way round.
    fn steps(&self, last: Option<&Pull>) -> Vec<Pull> {
        let Aim::Turn { from, since, by } = self.to else { return vec![*self] };
        let begin = match last.map(|last| last.to) {
            Some(Aim::Turn { from: before, by, .. }) if before == from => by,
            _ => since,
        };
        let far = |a: &[f64; 3], b: &[f64; 3]| DVec3::from_array(*a).distance(DVec3::from_array(*b));
        let count = (begin.iter().zip(&by).map(|(a, b)| far(a, b)).sum::<f64>() / STEP).ceil().max(1.0) as usize;
        let part = |n: usize| {
            let share = n as f64 / count as f64;
            let by = [0, 1].map(|i| DVec3::from_array(begin[i]).lerp(DVec3::from_array(by[i]), share).to_array());
            Pull { to: Aim::Turn { from, since, by }, ..*self }
        };
        (1..count).map(part).chain([*self]).collect()
    }

    /// How far a part that has the rotation `at` is behind this turn, in radians.
    fn behind(&self, at: DQuat) -> f64 {
        self.rotation().map_or(0.0, |to| {
            let turn = to * at.inverse();
            2.0 * turn.xyz().length().atan2(turn.w.abs())
        })
    }

    pub(crate) fn grip(&self) -> DVec3 {
        DVec3::from_array(self.grip)
    }

    fn check(&self) -> Result<(), MateRefusal> {
        let fine = match self.to {
            Aim::Point(p) => DVec3::from_array(p).is_finite(),
            Aim::Line { from, along, facing } => {
                let [from, along, facing] = [from, along, facing].map(DVec3::from_array);
                from.is_finite() && along.normalize_or_zero().dot(facing.normalize_or_zero()).abs() > 1e-3
            }
            Aim::Turn { from, since, by } => {
                let q = DQuat::from_array(from);
                let turns = [since[0], since[1], by[0], by[1]].map(|v| DVec3::from_array(v).length());
                let fine = turns.iter().all(|turn| turn.is_finite());
                if fine && turns.iter().any(|turn| *turn > TURNS * std::f64::consts::TAU) {
                    let message = format!("A part turns by {TURNS} turns at most at once");
                    return Err(MateRefusal::new(RefusalCode::InvalidValue, message));
                }
                fine && q.is_finite() && (q.length_squared() - 1.0).abs() <= 1e-8
            }
        };
        if fine && self.grip().is_finite() {
            return Ok(());
        }
        Err(MateRefusal::new(
            RefusalCode::InvalidValue,
            "a pull needs finite coordinates, a line that crosses the view and a unit quaternion",
        ))
    }

    /// The same asked of what holds the part still at `relative` in its own frame.
    fn through(&self, relative: &Placement) -> Pull {
        let grip = relative.apply(self.grip()).to_array();
        let to = match self.to {
            Aim::Turn { from, since, by } => {
                let from = (DQuat::from_array(from) * relative.rotation.inverse()).to_array();
                Aim::Turn { from, since, by }
            }
            to => to,
        };
        Pull { grip, to }
    }

    /// How far the point held is from where it is asked, and what of a move of it counts: all of
    /// it towards a point, and what crosses the line towards a line. Nothing for a turn.
    pub(crate) fn offset(&self, at: &Placement) -> Option<(DVec3, DMat3)> {
        let grip = at.apply(self.grip());
        match self.to {
            Aim::Point(to) => Some((DVec3::from_array(to) - grip, DMat3::IDENTITY)),
            Aim::Line { from, along, facing } => {
                let [from, along, facing] = [from, along, facing].map(DVec3::from_array);
                let slant = along / along.dot(facing);
                let across = DMat3::IDENTITY - DMat3::from_cols(slant * facing.x, slant * facing.y, slant * facing.z);
                Some((across * (from - grip), across))
            }
            Aim::Turn { .. } => None,
        }
    }

    /// Where a part at `at` goes when nothing holds it.
    pub(crate) fn placed(&self, at: &Placement) -> Placement {
        let Some(rotation) = self.rotation() else {
            let by = self.offset(at).map_or(DVec3::ZERO, |(by, _)| by);
            return Placement { translation: at.translation + by, ..*at };
        };
        let turned = Placement::new(rotation, DVec3::ZERO);
        Placement { translation: at.apply(self.grip()) - turned.apply(self.grip()), ..turned }
    }
}

impl AssemblyDocument {
    /// Pulls the part a drag holds and shows where the mates let it come, without an undo step.
    /// A refused update leaves the parts as they were shown.
    pub fn pull_drag(&mut self, pull: Pull) -> Result<(), MateRefusal> {
        pull.check()?;
        let drag = self.drag.as_ref().ok_or_else(|| MateRefusal::invalid("no component drag is active"))?;
        if self.motion.as_ref().is_none_or(|m| !m.answers()) {
            let before = drag.candidate.clone();
            let last = self.pulls.asked;
            let done = self.pull_along(before, &pull, last.as_ref(), |_, _, there| Ok((there, false)));
            self.pulls.refused = done.as_ref().err().cloned();
            let done = done?;
            self.pull_went(Some(done.freedom), done.asked);
            self.show_drag_candidate(done.candidate);
        }
        if self.motion.is_some() { self.queue_motion(Wish::Pull(pull)) } else { Ok(()) }
    }

    /// How the pulls of the active drag, or of the last one, have gone.
    pub fn pulls(&self) -> &Pulls {
        &self.pulls
    }

    /// Takes in what a solved pull found.
    pub(crate) fn pull_went(&mut self, freedom: Option<Freedom>, asked: Option<Pull>) {
        self.pulls.freedom = self.pulls.freedom.max(freedom);
        self.pulls.asked = asked.or(self.pulls.asked);
    }

    /// Follows `pull` from `before`, where the drag was followed to `last`. `check` has each step's
    /// two ends and says where it ends, and whether something stopped it there. Shows nothing.
    pub(crate) fn pull_along(
        &mut self,
        before: Assembly,
        pull: &Pull,
        last: Option<&Pull>,
        mut check: impl FnMut(&mut Self, Assembly, Assembly) -> Result<(Assembly, bool), MateRefusal>,
    ) -> Result<Pulled, MateRefusal> {
        let held = self.drag.as_ref().ok_or_else(|| MateRefusal::invalid("no component drag is active"))?.held.clone();
        let mut went = Pulled { candidate: before, freedom: Freedom::None, asked: last.copied() };
        for (n, step) in pull.steps(last).into_iter().enumerate() {
            let solved = self.pull_solved(&went.candidate, &step).and_then(|(there, freedom)| {
                let (there, stopped) = check(self, went.candidate.clone(), there)?;
                Ok((there, freedom, stopped))
            });
            let (candidate, freedom, stopped) = match solved {
                Ok(solved) => solved,
                // As far as it came before that.
                Err(_) if n > 0 => break,
                Err(refusal) => return Err(refusal),
            };
            let at = Scope::new(&candidate, &self.table, &self.store).world(&held);
            (went.candidate, went.freedom) = (candidate, went.freedom.max(freedom));
            if at.is_none_or(|at| step.behind(at.rotation) > BEHIND) {
                break;
            }
            went.asked = Some(step);
            if stopped {
                break;
            }
        }
        Ok(went)
    }

    /// Where the drag goes from `before` for `pull`, and what the mates leave of it. Shows nothing.
    fn pull_solved(&mut self, before: &Assembly, pull: &Pull) -> Result<(Assembly, Freedom), MateRefusal> {
        let drag = self.drag.as_ref().ok_or_else(|| MateRefusal::invalid("no component drag is active"))?;
        self.check_drag(drag)?;
        let (held, path) = (drag.held.clone(), drag.path.clone());
        self.moving(Moves::Parts(BTreeSet::from([path.clone()])), |doc| doc.pull_part(before, pull, &held, &path))
    }

    /// [`Self::pull_solved`] of the part `held`, which moves with `path`.
    fn pull_part(
        &mut self,
        before: &Assembly,
        pull: &Pull,
        held: &OccurrencePath,
        path: &OccurrencePath,
    ) -> Result<(Assembly, Freedom), MateRefusal> {
        let (at, pull) = {
            let scope = Scope::new(before, &self.table, &self.store);
            let world = |path: &OccurrencePath| {
                scope.world(path).ok_or_else(|| MateRefusal::invalid(format!("no occurrence at {path}")))
            };
            let at = world(path)?;
            (at, if held == path { *pull } else { pull.through(&at.inverse().compose(&world(held)?)) })
        };
        if !self.moves_by_mates(path) {
            let start = self.drag_frames(before)?[0];
            let wish = start.inverse().compose(&pull.placed(&at));
            return Ok((self.drag_solved(before, wish, &[])?, Freedom::Asked));
        }
        let freedom = Cell::new(Freedom::None);
        let (moved, wanted) = (BTreeSet::from([path.clone()]), Wanted::Pull { pull: &pull, freedom: &freedom });
        let solved = self.solve_drag_truth(before, before, path, &moved, wanted)?;
        Ok((self.drag_accepted(before.clone(), solved)?, freedom.get()))
    }
}

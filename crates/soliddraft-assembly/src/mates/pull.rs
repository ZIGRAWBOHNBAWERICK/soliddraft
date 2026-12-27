//! Taking hold of a part at a point and pulling it.
//!
//! A pointer says where one point of a part should go, or how the part should turn, and nothing
//! about the rest. [`AssemblyDocument::preview_drag`] asks for a whole placement: a crank asked
//! to move and keep its turn cannot do either. A [`Pull`] asks for no more than the pointer
//! says, and what the mates leave free answers it (`motion/pull.rs`).
use std::cell::Cell;

use glam::{DMat3, DQuat, DVec3};
use serde::{Deserialize, Serialize};

use crate::interference::motion::Wish;
use crate::mates::bodies::Scope;
use crate::mates::command::Wanted;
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
    /// The part turns to this rotation in the assembly's frame, x, y, z, w. The point taken
    /// hold of stays where it is as far as the part can turn about it.
    Turn([f64; 4]),
}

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

    /// Turns the part to `rotation` about `grip`.
    pub fn turn(grip: DVec3, rotation: DQuat) -> Pull {
        Pull { grip: grip.to_array(), to: Aim::Turn(rotation.to_array()) }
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
            Aim::Turn(q) => {
                let q = DQuat::from_array(q);
                q.is_finite() && (q.length_squared() - 1.0).abs() <= 1e-8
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
            Aim::Turn(q) => Aim::Turn((DQuat::from_array(q) * relative.rotation.inverse()).to_array()),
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
            Aim::Turn(_) => None,
        }
    }

    /// Where a part at `at` goes when nothing holds it.
    pub(crate) fn placed(&self, at: &Placement) -> Placement {
        let Aim::Turn(q) = self.to else {
            let by = self.offset(at).map_or(DVec3::ZERO, |(by, _)| by);
            return Placement { translation: at.translation + by, ..*at };
        };
        let turned = Placement::new(DQuat::from_array(q), DVec3::ZERO);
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
            let (candidate, free) = self.pull_solved(&before, &pull)?;
            self.drag_moves(free);
            self.show_drag_candidate(candidate);
        }
        if self.motion.is_some() { self.queue_motion(Wish::Pull(pull)) } else { Ok(()) }
    }

    /// Whether the mates let what the drag holds, or the last one held, move at all, once a pull
    /// was solved.
    pub fn drag_is_free(&self) -> Option<bool> {
        self.drag_free
    }

    pub(crate) fn drag_moves(&mut self, free: bool) {
        self.drag_free = Some(free || self.drag_free == Some(true));
    }

    /// Where the drag goes from `before` for `pull`, and whether the part has any way to go.
    /// Shows nothing.
    pub(crate) fn pull_solved(&mut self, before: &Assembly, pull: &Pull) -> Result<(Assembly, bool), MateRefusal> {
        let drag = self.drag.as_ref().ok_or_else(|| MateRefusal::invalid("no component drag is active"))?;
        if drag.base != self.assembly {
            return Err(MateRefusal::invalid("the assembly changed during the drag; cancel and start again"));
        }
        let (held, path) = (drag.held.clone(), drag.path.clone());
        let (at, pull, mated) = {
            let scope = Scope::new(before, &self.table, &self.store);
            let world = |path: &OccurrencePath| {
                scope.world(path).ok_or_else(|| MateRefusal::invalid(format!("no occurrence at {path}")))
            };
            let at = world(&path)?;
            let pull = if held == path { *pull } else { pull.through(&at.inverse().compose(&world(&held)?)) };
            (at, pull, self.gather(&scope)?.bodies.contains_key(&path))
        };
        if !mated {
            let start = self.drag_frames(before)?[0];
            let wish = start.inverse().compose(&pull.placed(&at));
            return Ok((self.drag_solved(before, wish, &[])?, true));
        }
        let free = Cell::new(false);
        let solved = self.solve_drag_truth(before, before, &path, Wanted::Pull { pull: &pull, free: &free })?;
        Ok((self.drag_accepted(before.clone(), solved)?, free.get()))
    }
}

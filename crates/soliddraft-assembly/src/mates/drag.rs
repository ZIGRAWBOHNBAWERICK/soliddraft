//! Previews, of a drag and of a mate, leave authored truth and history untouched until they
//! are accepted.
use crate::interference::motion::Wish;
use crate::mates::bodies::{self, Scope};
use crate::mates::command::{Solved, Wanted};
use crate::mates::{MateRefusal, RefusalCode, SolverStatus};
use crate::schema::Assembly;
use crate::{AssemblyDocument, ComponentId, EditError, OccurrencePath, Placement};

#[derive(Clone)]
pub(crate) struct Drag {
    /// What was taken hold of.
    pub(crate) held: OccurrencePath,
    /// What moves: `held`, or the rigid sub-assembly it is in.
    pub(crate) path: OccurrencePath,
    pub(crate) base: Assembly,
    pub(crate) candidate: Assembly,
    pub(crate) shown: Vec<(OccurrencePath, Placement)>,
}

/// A mate shown before it is accepted: solved, with the parts drawn where it puts them, and
/// the assembly itself as it was.
#[derive(Clone)]
pub(crate) struct Preview {
    label: String,
    base: Assembly,
    candidate: Assembly,
    status: SolverStatus,
    /// Where the rows it moved were.
    pub(crate) shown: Vec<(OccurrencePath, Placement)>,
}

impl Preview {
    /// The assembly as it is shown.
    pub(crate) fn candidate(&self) -> &Assembly {
        &self.candidate
    }
}

impl AssemblyDocument {
    /// Runs `make`, a command that adds a mate, and shows what it would do without doing it.
    /// It is proved and solved as it is when it is accepted, so what it refuses here it refuses
    /// there. [`Self::accept_preview`] keeps it and [`Self::cancel_drag`], which every other
    /// edit starts with, puts everything back.
    pub fn preview<T>(&mut self, make: impl FnOnce(&mut Self) -> Result<T, MateRefusal>) -> Result<T, MateRefusal> {
        self.cancel_drag();
        self.previewing = true;
        let made = self.in_window(make);
        self.previewing = false;
        made
    }

    /// Whether a mate is shown that is not accepted.
    pub fn previewed(&self) -> bool {
        self.preview.is_some()
    }

    /// Shows `candidate`, which a command under [`Self::preview`] solved.
    pub(crate) fn show_preview(&mut self, label: &str, candidate: Assembly, status: SolverStatus) {
        let mut shown = Vec::new();
        self.show_candidate(&self.assembly.clone(), &candidate, &mut shown);
        self.preview = Some(Preview { label: label.to_owned(), base: self.assembly.clone(), candidate, status, shown });
    }

    /// Shows `candidate` in place of what `shown` shows, of the same mate.
    pub(crate) fn show_instead(&mut self, shown: Preview, candidate: Assembly) {
        self.preview = None;
        self.restore_drag_rows(&shown.shown);
        self.show_preview(&shown.label, candidate, shown.status);
    }

    /// Accepts the mate that is shown, as one undo step: just what the preview shows.
    pub fn accept_preview(&mut self) -> Result<(), MateRefusal> {
        let shown = self.preview.take().ok_or_else(|| MateRefusal::invalid("no mate is shown to accept"))?;
        self.restore_drag_rows(&shown.shown);
        if shown.base != self.assembly {
            return Err(MateRefusal::invalid("the assembly changed since the mate was shown"));
        }
        let reach = std::mem::take(&mut self.reach);
        if !self.publish(&shown.label, shown.candidate)? {
            self.solver_status = Some(shown.status);
        }
        self.add_reach(reach);
        Ok(())
    }

    /// Whether a component preview is active.
    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// Starts one component drag. Targets passed to `preview_drag` use its parent's frame as
    /// it was at the start. A part inside a rigid sub-assembly takes the sub-assembly along.
    /// What is fixed cannot be dragged.
    pub fn begin_drag(&mut self, path: OccurrencePath) -> Result<(), EditError> {
        self.check_free(&path)?;
        self.start_preview(path)
    }

    /// Refuses moving `path` by hand when it, or the rigid sub-assembly it moves with, is
    /// fixed.
    pub(crate) fn check_free(&self, path: &OccurrencePath) -> Result<(), EditError> {
        let scope = Scope::new(&self.assembly, &self.table, &self.store);
        let mover = scope.mover(path);
        if scope.fixed(&mover) {
            let name = scope.name_of(&mover);
            return Err(EditError::Invalid(format!("{name} is fixed. Float it to move it.")));
        }
        Ok(())
    }

    /// The state a drag keeps.
    fn start_preview(&mut self, path: OccurrencePath) -> Result<(), EditError> {
        self.settle_drag();
        self.collapse();
        self.finish_loading();
        if self.preview.is_some() {
            self.cancel_drag();
        }
        if self.drag.is_some() {
            return Err(EditError::Invalid("a component drag is already active".into()));
        }
        if path.steps().is_empty() {
            return Err(EditError::Root);
        }
        if self.table.find(&path).is_none_or(|r| self.table.flags(r).has(crate::occurrence::Flags::REMOVED)) {
            return Err(EditError::NoOccurrence(path));
        }
        self.motion_report = None;
        self.pulls = Default::default();
        self.drag = Some(Drag {
            path: self.mover(&path),
            held: path,
            base: self.assembly.clone(),
            candidate: self.assembly.clone(),
            shown: Vec::new(),
        });
        Ok(())
    }

    /// Where the drag's mover goes, in its parent's frame, for `target`, a placement of the
    /// occurrence taken hold of in its own parent's, both frames as they were at the start.
    fn mover_target(&self, target: Placement) -> Result<Placement, MateRefusal> {
        match &self.drag {
            Some(d) if d.held != d.path => Scope::new(&d.base, &self.table, &self.store)
                .carrying(&d.held, &d.path, &target)
                .ok_or_else(|| MateRefusal::invalid(format!("no occurrence at {}", d.held))),
            _ => Ok(target),
        }
    }

    /// The frame drag targets are in, the mover's parent's at the start, and that parent's
    /// frame in `candidate`: the drag may have moved it.
    pub(crate) fn drag_frames(&self, candidate: &Assembly) -> Result<[Placement; 2], MateRefusal> {
        let d = self.drag.as_ref().ok_or_else(|| MateRefusal::invalid("no component drag is active"))?;
        let frame = |truth: &Assembly| {
            let at = Scope::new(truth, &self.table, &self.store).frame(&d.path);
            at.ok_or_else(|| MateRefusal::invalid(format!("no occurrence at {}", d.path)))
        };
        Ok([frame(&d.base)?, frame(candidate)?])
    }

    /// Where `candidate` has the drag's mover, as a drag target says it.
    pub(crate) fn drag_position(&self, candidate: &Assembly) -> Result<Placement, MateRefusal> {
        let [start, now] = self.drag_frames(candidate)?;
        let d = self.drag.as_ref().expect("checked");
        let local = Scope::new(candidate, &self.table, &self.store).local(&d.path);
        let local = local.ok_or_else(|| MateRefusal::invalid(format!("no occurrence at {}", d.path)))?;
        Ok(if start == now { local } else { start.inverse().compose(&now.compose(&local)) })
    }

    /// Solves a placement wish under mates and shows the accepted preview without an undo step.
    /// A refused update retains the previous preview.
    pub fn preview_drag(&mut self, target: Placement) -> Result<(), MateRefusal> {
        let target = self.mover_target(target)?;
        if self.motion.is_some() {
            return self.queue_motion(Wish::Place(target));
        }
        let drag = self.drag.as_ref().ok_or_else(|| MateRefusal::invalid("no component drag is active"))?;
        let before = drag.candidate.clone();
        let candidate = self.drag_solved(&before, target, &[])?;
        self.show_drag_candidate(candidate);
        Ok(())
    }

    /// Where the drag goes from `before` for `target`, in the mover's parent's frame as it was
    /// at the start. The root components `carried` move by the dragged root component's
    /// translation as well, as wishes the mates still correct: what Physical Dynamics pushes.
    /// Shows nothing.
    pub(crate) fn drag_solved(
        &mut self,
        before: &Assembly,
        target: Placement,
        carried: &[ComponentId],
    ) -> Result<Assembly, MateRefusal> {
        if !target.translation.is_finite()
            || !target.rotation.is_finite()
            || (target.rotation.length_squared() - 1.0).abs() > 1e-8
        {
            return Err(MateRefusal::new(
                RefusalCode::InvalidValue,
                "a drag target needs finite coordinates and a unit quaternion",
            ));
        }
        let drag = self.drag.as_ref().ok_or_else(|| MateRefusal::invalid("no component drag is active"))?;
        if drag.base != self.assembly {
            return Err(MateRefusal::invalid("the assembly changed during the drag; cancel and start again"));
        }
        let path = drag.path.clone();
        let mut candidate = before.clone();
        let previous = Scope::new(&candidate, &self.table, &self.store).world(&path);
        let previous = previous.ok_or_else(|| MateRefusal::invalid(format!("no occurrence at {path}")))?;
        let [start, now] = self.drag_frames(before)?;
        let wish = start.compose(&target);
        let target = if start == now { target } else { now.inverse().compose(&wish) };
        let shift = wish.translation - previous.translation;
        for id in carried {
            if let Some(c) = candidate.component_mut(*id).filter(|c| !c.fixed) {
                c.placement = Placement::new(c.placement.rotation, c.placement.translation + shift);
            }
        }
        match Self::owner(&path) {
            Ok(id) => {
                candidate
                    .component_mut(id)
                    .ok_or_else(|| MateRefusal::invalid("the dragged component was removed"))?
                    .placement = target
            }
            Err(p) => candidate.override_mut(&p).placement = Some(target),
        }
        let solved = self.solve_drag_truth(before, &candidate, &path, Wanted::Place { previous })?;
        self.drag_accepted(candidate, solved)
    }

    /// `candidate` with the parts where `solved` has them, once its mates are proved there.
    pub(crate) fn drag_accepted(&mut self, mut candidate: Assembly, solved: Solved) -> Result<Assembly, MateRefusal> {
        let kept = bodies::locals(&Scope::new(&candidate, &self.table, &self.store), &solved.placements);
        bodies::keep(&mut candidate, kept);
        candidate.heading = solved.heading;
        self.refresh_mechanical(&mut candidate, None)?;
        self.verify_problem(self.gather(&Scope::new(&candidate, &self.table, &self.store))?)?;
        Ok(candidate)
    }

    pub(crate) fn show_drag_candidate(&mut self, candidate: Assembly) {
        let mut drag = self.drag.take().expect("active drag");
        self.show_candidate(&drag.base, &candidate, &mut drag.shown);
        drag.candidate = candidate;
        self.drag = Some(drag);
    }

    /// Draws the parts where `candidate` has them, adding to `shown` where `base` has those
    /// that move for the first time.
    fn show_candidate(&mut self, base: &Assembly, candidate: &Assembly, shown: &mut Vec<(OccurrencePath, Placement)>) {
        let scope = Scope::new(candidate, &self.table, &self.store);
        let placed: Vec<_> = (1..self.table.len() as u32)
            .filter_map(|i| {
                let row = crate::occurrence::OccurrenceIndex(i);
                let path = self.table.path(row);
                let local = scope.local(&path)?;
                (local != self.table.local(row)).then_some((row, path, local))
            })
            .collect();
        for (row, path, local) in placed {
            if !shown.iter().any(|(p, _)| *p == path) {
                let original = Scope::new(base, &self.table, &self.store).local(&path).unwrap_or(self.table.local(row));
                shown.push((path, original));
            }
            let moved = self.table.set_local(row, local, &self.store);
            self.bvh_moved.extend(moved.iter().copied());
            self.changes.moved.extend(moved);
        }
    }

    /// Restores the accepted pose and discards the preview, preserving undo and redo. A drag that
    /// was let go is no preview any more: it is kept.
    pub fn cancel_drag(&mut self) {
        self.settle_drag();
        // Every edit starts here, and edits act on the assembled positions.
        self.collapse();
        self.motion = None;
        self.motion_report = None;
        if self.preview.is_some() {
            self.forget_reach();
        }
        let shown = self.preview.take().map(|p| p.shown).into_iter().chain(self.drag.take().map(|d| d.shown));
        for rows in shown.collect::<Vec<_>>() {
            self.restore_drag_rows(&rows);
        }
    }

    pub(crate) fn restore_drag_rows(&mut self, rows: &[(OccurrencePath, Placement)]) {
        for (path, pose) in rows {
            if let Some(row) = self.table.find(path) {
                let pose = Scope::new(&self.assembly, &self.table, &self.store).local(path).unwrap_or(*pose);
                let moved = self.table.set_local(row, pose, &self.store);
                self.bvh_moved.extend(moved.iter().copied());
                self.changes.moved.extend(moved);
            }
        }
    }

    /// Commits the last accepted preview as one undo step. A stationary release is a no-op.
    pub fn commit_drag(&mut self) -> Result<(), MateRefusal> {
        if self.release_motion() {
            return Ok(());
        }
        let drag = self.drag.take().ok_or_else(|| MateRefusal::invalid("no component drag is active"))?;
        self.restore_drag_rows(&drag.shown);
        if drag.base != self.assembly {
            return Err(MateRefusal::invalid("the assembly changed during the drag"));
        }
        let status = self.verify_problem(self.gather(&Scope::new(&drag.candidate, &self.table, &self.store))?)?;
        if drag.candidate != self.assembly {
            let report = self.motion_report.take();
            // It stays where it was put by hand.
            self.forget_reach();
            if !self.publish("Drag component", drag.candidate)? {
                self.solver_status = Some(status);
            }
            self.motion_report = report;
        }
        Ok(())
    }
}

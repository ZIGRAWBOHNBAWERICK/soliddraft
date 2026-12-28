//! Previews, of a drag and of a mate, leave authored truth and history untouched until they
//! are accepted.
use crate::interference::motion::Wish;
use crate::mates::bodies::{self, Scope};
use crate::mates::command::Wanted;
use crate::mates::mechanism::Moves;
use crate::mates::motion::Went;
use crate::mates::{MateRefusal, RefusalCode, SolverState, SolverStatus};
use crate::occurrence::OccurrenceIndex;
use crate::schema::Assembly;
use crate::timeline::Frame;
use crate::{AssemblyDocument, ComponentId, EditError, OccurrencePath, Placement};
use soliddraft_document::ContentHash;
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};

/// Where the rows a preview moved were.
pub(crate) type Shown = BTreeMap<OccurrencePath, Placement>;

#[derive(Clone)]
pub(crate) struct Drag {
    /// What was taken hold of.
    pub(crate) held: OccurrencePath,
    /// What moves: `held`, or the rigid sub-assembly it is in.
    pub(crate) path: OccurrencePath,
    /// The assembly it was taken hold of in: the accepted one as long as nothing edits that.
    revision: ContentHash,
    pub(crate) candidate: Assembly,
    pub(crate) shown: Shown,
    /// Where the last step of a drag solved away from the window came, and the assembly there.
    pub(crate) reached: Option<(Frame, Assembly)>,
}

/// A mate shown before it is accepted: solved, with the parts drawn where it puts them, and
/// the assembly itself as it was.
#[derive(Clone)]
pub(crate) struct Preview {
    label: String,
    base: Assembly,
    candidate: Assembly,
    status: SolverStatus,
    pub(crate) shown: Shown,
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
        let mut shown = Shown::new();
        self.show_candidate(&candidate, &mut shown);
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
        self.mechanism = None;
        self.drag = Some(Drag {
            path: self.mover(&path),
            held: path,
            revision: self.assembly.revision().clone(),
            candidate: self.assembly.clone(),
            shown: Shown::new(),
            reached: None,
        });
        Ok(())
    }

    /// Where the drag's mover goes, in its parent's frame, for `target`, a placement of the
    /// occurrence taken hold of in its own parent's, both frames as they were at the start.
    fn mover_target(&self, target: Placement) -> Result<Placement, MateRefusal> {
        match &self.drag {
            Some(d) if d.held != d.path => Scope::new(&self.assembly, &self.table, &self.store)
                .carrying(&d.held, &d.path, &target)
                .ok_or_else(|| MateRefusal::invalid(format!("no occurrence at {}", d.held))),
            _ => Ok(target),
        }
    }

    /// Refuses going on with `drag` once the assembly is another than it was taken hold of in.
    pub(crate) fn check_drag(&self, drag: &Drag) -> Result<(), MateRefusal> {
        if drag.revision == *self.assembly.revision() {
            return Ok(());
        }
        Err(MateRefusal::invalid("the assembly changed during the drag; cancel and start again"))
    }

    /// The frame drag targets are in, the mover's parent's at the start, and that parent's
    /// frame in `candidate`: the drag may have moved it.
    pub(crate) fn drag_frames(&self, candidate: &Assembly) -> Result<[Placement; 2], MateRefusal> {
        let d = self.drag.as_ref().ok_or_else(|| MateRefusal::invalid("no component drag is active"))?;
        let frame = |truth: &Assembly| {
            let at = Scope::new(truth, &self.table, &self.store).frame(&d.path);
            at.ok_or_else(|| MateRefusal::invalid(format!("no occurrence at {}", d.path)))
        };
        Ok([frame(&self.assembly)?, frame(candidate)?])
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
        self.check_drag(drag)?;
        let path = drag.path.clone();
        let mut candidate = before.clone();
        let previous = Scope::new(&candidate, &self.table, &self.store).world(&path);
        let previous = previous.ok_or_else(|| MateRefusal::invalid(format!("no occurrence at {path}")))?;
        let [start, now] = self.drag_frames(before)?;
        let wish = start.compose(&target);
        let target = if start == now { target } else { now.inverse().compose(&wish) };
        let shift = wish.translation - previous.translation;
        let mut moves = BTreeSet::from([path.clone()]);
        for id in carried {
            moves.insert((*id).into());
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
        self.moving(Moves::Parts(moves.clone()), |doc| {
            let solved = doc.solve_drag_truth(before, &candidate, &path, &moves, Wanted::Place { previous })?;
            doc.drag_accepted(candidate, solved)
        })
    }

    /// `candidate` with the parts where `solved` has them, once its mates are proved there.
    pub(crate) fn drag_accepted(&mut self, mut candidate: Assembly, solved: Went) -> Result<Assembly, MateRefusal> {
        let kept = bodies::locals(&Scope::new(&candidate, &self.table, &self.store), &solved.poses);
        bodies::keep(&mut candidate, kept);
        candidate.heading = solved.heading;
        self.refresh_mechanical(&mut candidate, None)?;
        // As the assembly keeps them, which can round a part inside a sub-assembly.
        let kept = self.asked(&candidate)?;
        if kept.bodies != solved.poses {
            self.verify(kept)?;
        }
        Ok(candidate)
    }

    pub(crate) fn show_drag_candidate(&mut self, candidate: Assembly) {
        let mut drag = self.drag.take().expect("active drag");
        self.show_candidate(&candidate, &mut drag.shown);
        drag.candidate = candidate;
        self.drag = Some(drag);
    }

    /// Draws the parts where `candidate` has them, adding to `shown` where the accepted assembly has
    /// those that move for the first time.
    fn show_candidate(&mut self, candidate: &Assembly, shown: &mut Shown) {
        let scope = Scope::new(candidate, &self.table, &self.store);
        let placed: Vec<_> = (1..self.table.len() as u32)
            .filter_map(|i| {
                let row = OccurrenceIndex(i);
                let path = self.table.path(row);
                let local = scope.local(&path)?;
                (local != self.table.local(row)).then_some((row, path, local))
            })
            .collect();
        let was = Scope::new(&self.assembly, &self.table, &self.store);
        let mut moves = Vec::with_capacity(placed.len());
        for (row, path, local) in placed {
            moves.push((row, local));
            if let Entry::Vacant(first) = shown.entry(path) {
                let original = was.local(first.key()).unwrap_or(self.table.local(row));
                first.insert(original);
            }
        }
        self.put_rows(&moves);
    }

    /// Draws rows where `moves` has them.
    fn put_rows(&mut self, moves: &[(OccurrenceIndex, Placement)]) {
        let moved = self.table.set_locals(moves, &self.store);
        self.bvh_moved.extend(moved.iter().copied());
        self.changes.moved.extend(moved);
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

    pub(crate) fn restore_drag_rows(&mut self, rows: &Shown) {
        let scope = Scope::new(&self.assembly, &self.table, &self.store);
        let back = |(path, pose): (&OccurrencePath, &Placement)| {
            Some((self.table.find(path)?, scope.local(path).unwrap_or(*pose)))
        };
        let back: Vec<_> = rows.iter().filter_map(back).collect();
        self.put_rows(&back);
    }

    /// Commits the last accepted preview as one undo step. A stationary release is a no-op. With a step
    /// still being solved beside the window it is kept once that is there, and
    /// [`super::Pulls::unkept`] says so if it then is not.
    pub fn commit_drag(&mut self) -> Result<(), MateRefusal> {
        if self.release_motion() {
            return Ok(());
        }
        let kept = self.keep_drag();
        self.pulls.unkept = kept.as_ref().err().cloned();
        kept
    }

    fn keep_drag(&mut self) -> Result<(), MateRefusal> {
        let drag = self.drag.take().ok_or_else(|| MateRefusal::invalid("no component drag is active"))?;
        self.restore_drag_rows(&drag.shown);
        self.check_drag(&drag)?;
        if drag.candidate == self.assembly {
            return Ok(());
        }
        let status = self.left_standing(&drag.candidate)?;
        let report = self.motion_report.take();
        // It stays where it was put by hand.
        self.forget_reach();
        if !self.publish("Drag component", drag.candidate)? {
            self.solver_status = Some(status);
        }
        self.motion_report = report;
        Ok(())
    }

    /// The status of `candidate`, where a drag was let go. Its steps solved what they moved, and here
    /// every mate is tested. One that held before the drag and does not now refuses it. One that did
    /// not hold before is no reason to hold on to the part: it is kept, and the status names it.
    fn left_standing(&mut self, candidate: &Assembly) -> Result<SolverStatus, MateRefusal> {
        let mut now = self.asked(candidate)?;
        let status = now.standing(&mut self.groups);
        if status.state != SolverState::Error {
            return Ok(status);
        }
        let before = self.assembly.clone();
        let before = self.asked(&before)?.broken();
        let lost: Vec<String> = now.broken().difference(&before).cloned().collect();
        if lost.is_empty() {
            return Ok(status);
        }
        let holds = if lost.len() == 1 { "does" } else { "do" };
        let message = format!("{} {holds} not hold where the part was let go", lost.join(", "));
        Err(MateRefusal { mates: lost, ..MateRefusal::new(RefusalCode::Uncertified, message) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{KernelSource, OpenOptions};
    use glam::DVec3;
    use soliddraft_document::{CacheOnlyStore, DocRef, identify_file};
    use soliddraft_kernel_api::Kernel;
    use soliddraft_kernel_catallax::CatallaxKernel;
    use soliddraft_model::Document;
    use std::sync::Arc;

    /// However a drag came to leave a mate that held before it, letting go refuses that by the mate's
    /// name and changes nothing. A lock square to the axes is solved exactly, and one that is not in
    /// the bounded tier.
    #[test]
    fn letting_go_refuses_what_breaks_a_mate_that_held() {
        let kernel: Arc<dyn Kernel> = Arc::new(CatallaxKernel::new());
        let dir = std::env::temp_dir().join(format!("soliddraft-let-go-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (part, file) = (dir.join("part.dwprt"), dir.join("top.dwasm"));
        Document::new("Part", kernel.clone()).save(&part).unwrap();
        for turned in [0.0, 0.3] {
            let mut doc = AssemblyDocument::new_with(
                "Top",
                OpenOptions {
                    display: Some(Arc::new(KernelSource::new(kernel.clone()))),
                    revisions: Some(Arc::new(CacheOnlyStore::new())),
                    ..OpenOptions::default()
                },
            );
            doc.save(Some(&file)).unwrap();
            let id = identify_file(&part).unwrap();
            let mut reference = DocRef::new(id.id, id.kind, "", id.revision);
            reference.set_path(&file, &part);
            let turn = Placement::new(glam::DQuat::from_rotation_z(turned), DVec3::X * 100.0);
            let mut insert = |at| doc.insert(reference.clone(), at).unwrap();
            let [ground, held, loose] =
                [Placement::IDENTITY, turn, Placement::translation(DVec3::Y * 100.0)].map(&mut insert);
            doc.finish_loading();
            doc.mate_origin("Ground", ground, true, false).unwrap();
            doc.mate_lock("Link", ground, held, false).unwrap();
            let (accepted, depth) = (doc.assembly().clone(), doc.undo_depth());

            doc.begin_drag(loose.into()).unwrap();
            doc.preview_drag(Placement::translation(DVec3::Y * 150.0)).unwrap();
            let left = &mut doc.drag.as_mut().unwrap().candidate;
            left.component_mut(held).unwrap().placement.translation.z += 1e-6;
            let refusal = doc.commit_drag().unwrap_err();
            assert_eq!((refusal.code, &refusal.mates[..]), (RefusalCode::Uncertified, &["Link".to_owned()][..]));
            assert_eq!((doc.assembly(), doc.undo_depth(), doc.dragging()), (&accepted, depth, false));

            // The same of one solved beside the window, which is kept or not after it was let go.
            doc.begin_drag(loose.into()).unwrap();
            assert_eq!(doc.pulls().unkept, None);
            doc.drag_beside();
            doc.preview_drag(Placement::translation(DVec3::Y * 150.0)).unwrap();
            while doc.drag_pending() {
                doc.poll_drag();
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            let left = &mut doc.drag.as_mut().unwrap().candidate;
            left.component_mut(held).unwrap().placement.translation.z += 1e-6;
            doc.commit_drag().unwrap();
            while doc.drag_released() {
                doc.poll_drag();
            }
            let unkept = doc.pulls().unkept.as_ref().map(|refusal| refusal.mates.clone());
            assert_eq!(unkept, Some(vec!["Link".to_owned()]));
            assert_eq!((doc.assembly(), doc.undo_depth(), doc.dragging()), (&accepted, depth, false));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

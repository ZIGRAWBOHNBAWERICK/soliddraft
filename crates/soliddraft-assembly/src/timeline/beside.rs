//! The timeline's motion solved beside the window, and what a solved motion rests on.
//!
//! Each frame starts from the one before it, so they are found in order and handed over as they
//! are found: the window plays what there is while the rest is worked out. It runs where the
//! motion checks run ([`crate::interference::motion`]), on a thread or on a host's worker, on a
//! copy of the document. Stopped, it keeps the frames it has and goes on from them next time.

use web_time::{Duration, Instant};

use super::{FRAMES_PER_SECOND, Frame, ends, frame_before, interrupted};
use crate::AssemblyDocument;
use crate::interference::motion::{Answer, Job, MotionAnswer, Task};
use crate::mates::MateRefusal;
use crate::schema::{Assembly, Component, Override};

/// How often what was found is handed over.
const HANDED_OVER: Duration = Duration::from_millis(100);

/// How far the timeline's motion is solved ([`AssemblyDocument::motion_solved`]).
#[derive(Clone, Debug, PartialEq)]
pub struct MotionSolved {
    /// The last frame there is, in seconds from the start.
    pub until: Option<f64>,
    /// Whether that is all of it.
    pub whole: bool,
    /// Whether the rest is being solved beside the window.
    pub working: bool,
    /// Why it goes no further, and when it stops, when the mates do not let it.
    pub stops: Option<String>,
}

/// What a motion rests on: every fact that decides where the mates take the parts.
#[derive(Clone, Debug)]
pub struct MotionBasis(Assembly);

/// A motion being solved.
pub(crate) struct Solving {
    job: Job,
    basis: MotionBasis,
}

/// Whether the mates take the parts of `a` and `b` the same way along the same keys: the two
/// differ in nothing a solve reads. Every field is named, so a new one does not compile until
/// somebody decides which kind it is.
pub(crate) fn moves_alike(a: &Assembly, b: &Assembly) -> bool {
    let Assembly {
        units,
        sources,
        components,
        patterns,
        overrides,
        mates,
        values,
        unresolved_mates,
        cuts,
        // What it is called, how it looks, what it exports as, and states not shown.
        format: _,
        name: _,
        appearances: _,
        snapshots: _,
        configurations: _,
        explode: _,
        display_states: _,
        viewport_states: _,
        item_numbers: _,
        numbers_used: _,
        opposite_of: _,
        collision: _,
        simulation: _,
        // What it states, not what moves.
        pmi: _,
        next_id: _,
        next_configured_id: _,
        settings: _,
        import: _,
        // The keys are compared beside this; a timeline's motion starts with no heading.
        timeline: _,
        heading: _,
    } = a;
    let same_component = |(a, b): (&Component, &Component)| {
        let Component { id, name: _, source, placement, hidden: _, suppressed, rigid, fixed, number: _ } = a;
        (*id, *source, *placement) == (b.id, b.source, b.placement)
            && (*suppressed, *rigid, *fixed) == (b.suppressed, b.rigid, b.fixed)
    };
    // One that only hides or shows its part moves nothing.
    let looks = |o: &Override| Override { hidden: None, ..o.clone() }.is_empty();
    let same_override = |(a, b): (&Override, &Override)| {
        let Override { path, hidden: _, suppressed, placement, flexible, mechanical_angles } = a;
        *path == b.path
            && (*suppressed, *placement, *flexible) == (b.suppressed, b.placement, b.flexible)
            && *mechanical_angles == b.mechanical_angles
    };
    let ours: Vec<&Override> = overrides.iter().filter(|o| !looks(o)).collect();
    let theirs: Vec<&Override> = b.overrides.iter().filter(|o| !looks(o)).collect();
    *units == b.units
        && *sources == b.sources
        && components.len() == b.components.len()
        && components.iter().zip(&b.components).all(same_component)
        && *patterns == b.patterns
        && ours.len() == theirs.len()
        && ours.into_iter().zip(theirs).all(same_override)
        && *mates == b.mates
        && *values == b.values
        && *unresolved_mates == b.unresolved_mates
        && *cuts == b.cuts
}

impl AssemblyDocument {
    /// What the timeline's motion rests on now, to ask later whether it is still that motion.
    pub fn motion_basis(&self) -> MotionBasis {
        MotionBasis(self.assembly().clone())
    }

    /// Whether the timeline moves the parts as it did at `basis`. The camera, the explode steps,
    /// colours, names and what is hidden make no difference.
    pub fn moves_as(&self, basis: &MotionBasis) -> bool {
        let truth = self.assembly();
        basis.0.timeline.motion_keys() == truth.timeline.motion_keys() && moves_alike(&basis.0, truth)
    }

    /// Goes on solving the timeline's motion beside the window, from the frames there are.
    /// [`Self::poll_motion`] takes what it finds. Nothing starts when it is solved, when it
    /// stops where it is, or while it is being solved already.
    pub fn begin_motion(&mut self) -> Result<(), String> {
        let now = self.motion_solved();
        if now.whole || now.stops.is_some() || self.solving.as_ref().is_some_and(|s| self.moves_as(&s.basis)) {
            return Ok(());
        }
        self.solving = None;
        self.finish_loading();
        let keys = self.timeline().motion_keys().to_vec();
        let played = self.take_played(&keys, false);
        let task = Task::Play { first: played.frames.len(), from: played.frames.last().cloned().map(Box::new) };
        self.played = Some(played);
        let job = self.start_check(task, &mut None)?;
        self.solving = Some(Solving { job, basis: self.motion_basis() });
        Ok(())
    }

    /// Takes the frames found since it was last asked. An edit that moves the parts otherwise
    /// ends the solving; so does what the answer says went wrong.
    pub fn poll_motion(&mut self) -> Result<(), String> {
        let Some(solving) = self.solving.take() else { return Ok(()) };
        if !self.moves_as(&solving.basis) {
            return Ok(());
        }
        let keys = self.timeline().motion_keys().to_vec();
        let mut played = self.take_played(&keys, false);
        let mut done = None;
        while done.is_none()
            && let Some(answer) = solving.job.take(&mut self.certified)
        {
            match answer {
                Ok(MotionAnswer(Answer::Frames { first, frames })) => {
                    if let Some(had) = played.frames.len().checked_sub(first) {
                        played.frames.extend(frames.into_iter().skip(had));
                    }
                }
                Ok(MotionAnswer(Answer::Played { stopped })) => {
                    played.stopped = stopped.map(|refusal| *refusal);
                    done = Some(Ok(()));
                }
                Ok(_) => done = Some(Err("the motion check gave another answer".into())),
                Err(why) => done = Some(Err(why)),
            }
        }
        self.played = Some(played);
        done.unwrap_or_else(|| {
            self.solving = Some(solving);
            Ok(())
        })
    }

    /// Stops solving the timeline's motion. What was found of it stays.
    pub fn cancel_motion(&mut self) {
        self.solving = None;
    }

    /// How far the timeline's motion is solved.
    pub fn motion_solved(&self) -> MotionSolved {
        let keys = self.timeline().motion_keys();
        let played = self.played.as_ref().filter(|p| p.is(self.assembly(), keys, false));
        let frames = played.map_or(0, |p| p.frames.len());
        MotionSolved {
            until: frames.checked_sub(1).map(|last| last as f64 / FRAMES_PER_SECOND),
            // With no keys there is only where the parts are.
            whole: keys.is_empty() || frames > frame_before(ends(keys)),
            working: self.solving.is_some(),
            stops: played.and_then(|p| p.stopped.as_ref()).map(|refusal| refusal.message.clone()),
        }
    }

    /// Solves the timeline's motion from frame `first` on, `before` being the one before that,
    /// and tells the frames as it goes. Why the mates let it go no further, when they do not.
    pub(crate) fn play_beside(
        &mut self,
        first: usize,
        mut before: Option<Frame>,
        tell: &dyn Fn(MotionAnswer),
    ) -> Result<Option<Box<MateRefusal>>, String> {
        let keys = self.timeline().motion_keys().to_vec();
        let played = self.unplayed(&keys, false);
        let mut found: Vec<Frame> = Vec::new();
        let mut handed = first;
        let mut since = Instant::now();
        let mut stopped = None;
        for k in first..=frame_before(ends(&keys)) {
            match self.frame(&played, found.last().or(before.as_ref()), k) {
                Ok(frame) => found.push(frame),
                Err(refusal) if interrupted() => return Err(refusal.message),
                Err(refusal) => {
                    stopped = Some(Box::new(refusal));
                    break;
                }
            }
            if since.elapsed() >= HANDED_OVER {
                before = found.last().cloned();
                let frames = std::mem::take(&mut found);
                let next = handed + frames.len();
                tell(MotionAnswer(Answer::Frames { first: handed, frames }));
                handed = next;
                since = Instant::now();
            }
        }
        tell(MotionAnswer(Answer::Frames { first: handed, frames: found }));
        Ok(stopped)
    }
}

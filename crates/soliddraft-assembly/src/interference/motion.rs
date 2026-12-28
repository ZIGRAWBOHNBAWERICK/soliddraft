//! Motion checks: guarded drags and the clashes of a motion, away from the interface thread.
//!
//! Both are one search ([`super::sweep`]) over a course the mates solve. Each runs on a copy of
//! the document: on a thread of its own, or where a [`MotionHost`] runs it, which is how the
//! browser does it on its worker. Only places the search has passed reach the live document. The
//! checks of parts that stand still run the same way ([`super::beside`]).
use super::beside::{AssemblyCheck, AssemblyChecked};
use super::depth::Level;
use super::sweep::{Course, Found, Gap, Map, Part, Sample, Stretch, Through, Watch, into, search};
use super::*;
use crate::mates::{Foot, Freedom, Known, MateRefusal, Pull, ReachAsk, Reached};
use crate::path::ComponentId;
use crate::schema::Assembly;
use crate::timeline::Frame;
use soliddraft_kernel_api::Interrupt;
use std::borrow::Cow;
use std::rc::Rc;
use std::sync::mpsc;

/// Where a drag may go, and what was found on the way.
struct Checked {
    candidate: Assembly,
    report: Option<MotionReport>,
    freedom: Option<Freedom>,
    asked: Option<Pull>,
}

/// How the reports say a motion was checked.
const TIER: &str = "certified_mesh";

/// A nearest face named by the certified mesh, for viewport feedback.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MotionFace {
    /// Part occurrence.
    pub path: OccurrencePath,
    /// Face label at the pinned revision.
    pub face: String,
    /// Persistent face reference matching the display mesh, or empty when unavailable.
    pub reference: String,
}

/// Feedback for the last collision or dynamic clearance update.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MotionReport {
    /// This check uses certified meshes, not exact two-body contact.
    pub tier: Cow<'static, str>,
    /// Minimum requested separation, in millimetres.
    pub clearance_mm: f64,
    /// Whether motion stopped before reaching the wish.
    pub stopped: bool,
    /// Bounds on the nearest moving pair at the accepted pose.
    pub distance: Option<DistanceBounds>,
    /// Nearest faces at the stop.
    pub faces: Vec<MotionFace>,
    /// A refusal leaves the previous preview in place.
    pub error: Option<String>,
    /// The parts Physical Dynamics pushed out of the way, by occurrence path.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pushed: Vec<OccurrencePath>,
}

impl MotionReport {
    fn new(clearance_mm: f64) -> MotionReport {
        MotionReport {
            tier: Cow::Borrowed(TIER),
            clearance_mm,
            stopped: false,
            distance: None,
            faces: Vec::new(),
            error: None,
            pushed: Vec::new(),
        }
    }

    fn refused(clearance_mm: f64, error: String) -> MotionReport {
        MotionReport { stopped: true, error: Some(error), ..MotionReport::new(clearance_mm) }
    }
}

/// A motion to check on a copy of a document.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MotionTask(pub(crate) Task);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Task {
    /// Take what is dragged as far towards `target` as the mates let it, and as nothing meets when
    /// there is a guard. `last` is how far a pull was followed to `at`. `unread` asks for what was
    /// read of the parts too.
    Drag {
        held: OccurrencePath,
        at: Box<Frame>,
        target: Box<Wish>,
        last: Option<Box<Pull>>,
        guard: Option<Guard>,
        unread: bool,
    },
    /// Every clash of the timeline's motion.
    Clashes,
    /// The timeline's motion from frame `first` on. `from` is the one before it.
    Play { first: usize, from: Option<Box<Frame>> },
    /// The parts where they stand.
    Static(AssemblyCheck),
    /// What the mates buried where they put the parts, and where it is clear.
    Reach(Box<ReachAsk>),
}

/// What a drag is asked for.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Wish {
    /// A placement of what moves.
    Place(Placement),
    /// A pull at what is held.
    Pull(Pull),
}

/// What a drag keeps clear of.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Guard {
    clearance: f64,
    /// Physical Dynamics: what is met is pushed.
    push: bool,
}

impl MotionTask {
    /// Tasks of one slot take each other's place: a document has one of each at a time.
    pub fn slot(&self) -> &'static str {
        match self.0 {
            Task::Drag { .. } => "guarded_drag",
            Task::Clashes => "motion_clashes",
            Task::Play { .. } => "motion_play",
            Task::Static(_) => "static_check",
            Task::Reach(_) => "mate_reach",
        }
    }
}

/// What a motion check found, or has found so far.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MotionAnswer(pub(crate) Answer);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Answer {
    Drag {
        at: Box<Frame>,
        report: Option<MotionReport>,
        /// What the mates leave of a pull, and as far as it was followed.
        freedom: Option<Freedom>,
        asked: Option<Box<Pull>>,
        /// Why it goes nowhere, when it was refused.
        refused: Option<Box<MateRefusal>>,
        /// What was read of the parts, when the document has not.
        known: Option<Box<Known>>,
    },
    Clashes(MotionClashes),
    /// How far the search for clashes has followed the motion, in seconds. More is to come.
    Reached(f64),
    /// Frames of the timeline's motion from `first` on. More is to come.
    Frames {
        first: usize,
        frames: Vec<Frame>,
    },
    /// Every frame there is has been told, and why there are no more when the mates stop them.
    Played {
        stopped: Option<Box<MateRefusal>>,
    },
    /// How far a static check is. More is to come.
    Checking(CheckProgress),
    Checked(Box<AssemblyChecked>),
    Reach(Box<Reached>),
}

/// Runs motion checks where the document has no thread to run them on.
pub trait MotionHost: Send + Sync {
    /// Starts `task` on the document `rig` holds ([`MotionRig`]) and answers on the channel, with
    /// what it tells on the way before that.
    /// Stopping `wanted` says that nobody waits for the answer any more.
    fn start(&self, rig: Arc<Vec<u8>>, task: MotionTask, wanted: &Interrupt) -> MotionReply;
}

/// Where the answer of a motion check arrives.
pub type MotionReply = mpsc::Receiver<Result<MotionAnswer, String>>;

/// A check under way. Dropping it stops the check.
pub(crate) struct Job {
    reply: mpsc::Receiver<(Result<MotionAnswer, String>, Option<Certified>)>,
    hosted: Option<MotionReply>,
    wanted: Interrupt,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.wanted.stop();
    }
}

impl Job {
    /// What it tells next, once it is there: the answer, or how far it has come before that.
    /// `meshes` takes the certified meshes made for it.
    pub(crate) fn take(&self, meshes: &mut Certified) -> Option<Result<MotionAnswer, String>> {
        if let Some(hosted) = &self.hosted {
            return match hosted.try_recv() {
                Ok(answer) => Some(answer),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(mpsc::TryRecvError::Disconnected) => Some(Err(ENDED.into())),
            };
        }
        match self.reply.try_recv() {
            Ok((answer, made)) => {
                if let Some(made) = made {
                    *meshes = made;
                }
                Some(answer)
            }
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(ENDED.into())),
        }
    }
}

/// A copy of the document on a thread of its own that solves the steps of one drag, so that each
/// goes on from the one before. It ends with the drag.
struct Beside(mpsc::Sender<Step>);

/// A step for it, who waits for it, and where its answer goes.
type Step = (MotionTask, Interrupt, mpsc::Sender<(Result<MotionAnswer, String>, Option<Certified>)>);

impl Beside {
    fn start(mut copy: AssemblyDocument) -> Result<Beside, String> {
        let (send, steps) = mpsc::channel::<Step>();
        let work = move || {
            for (task, wanted, reply) in steps {
                let answer = wanted.run(|| copy.check_motion(&task, &|_| {}));
                let _ = reply.send((answer, Some(copy.certified.clone())));
            }
        };
        std::thread::Builder::new().name("drag".into()).spawn(work).map_err(|e| e.to_string())?;
        Ok(Beside(send))
    }

    fn solve(&self, task: Task) -> Result<Job, String> {
        // The answer is the same wherever it is worked out, so it has the usual work limits.
        let wanted = Interrupt::within_limits();
        let (send, reply) = mpsc::channel();
        self.0.send((MotionTask(task), wanted.clone(), send)).map_err(|_| ENDED)?;
        Ok(Job { reply, hosted: None, wanted })
    }
}

/// Said of a check that is gone without an answer.
const ENDED: &str = "the check ended without a result";

/// A search for the clashes of the timeline's motion.
pub(crate) struct ClashCheck {
    job: Job,
    /// The motion it was asked for.
    basis: crate::timeline::beside::MotionBasis,
    /// How far it has come, in seconds.
    reached: f64,
}

pub(crate) struct Motion {
    /// None for a drag that is only solved away from the interface thread.
    guard: Option<Guard>,
    /// Whether what is shown is left to the answers of such a drag. A host first reads the
    /// assembly it was sent, so until its first answer the drag is solved on the interface thread
    /// as well, unless that has to read the parts too.
    warm: bool,
    /// Whether the document has parts to read for its mates. The first answer brings what they say.
    unread: bool,
    pending: Option<Wish>,
    /// What `job` solves.
    asking: Option<Wish>,
    job: Option<Job>,
    /// The document as a host takes it, made once for the drag.
    rig: Option<Arc<Vec<u8>>>,
    /// What solves it where there is no host.
    beside: Option<Beside>,
    pub(crate) release: bool,
}

impl Motion {
    fn new(guard: Option<Guard>, warm: bool, unread: bool) -> Motion {
        Motion { guard, warm, unread, pending: None, asking: None, job: None, rig: None, beside: None, release: false }
    }

    /// Whether what is shown comes from its answers.
    pub(crate) fn answers(&self) -> bool {
        self.guard.is_some() || self.warm
    }

    /// What is said when it could not be worked out: nothing without a guard, since the parts
    /// stay where they were shown and the next wish follows at once.
    fn refused(&self, error: String) -> Option<MotionReport> {
        self.guard.map(|guard| MotionReport::refused(guard.clearance, error))
    }
}

impl AssemblyDocument {
    /// Has `host` run this document's motion checks. Without one each has a thread of its own.
    pub fn set_motion_host(&mut self, host: Arc<dyn MotionHost>) {
        self.motion_host = Some(host);
    }

    /// Whether [`Self::set_motion_host`] was called.
    pub fn has_motion_host(&self) -> bool {
        self.motion_host.is_some()
    }

    /// Starts collision detection, or dynamic clearance when a minimum distance is given.
    /// Includes hidden parts and refuses unchecked geometry. Suppressed parts are omitted.
    pub fn begin_guarded_drag(&mut self, path: OccurrencePath, clearance: Option<f64>) -> Result<(), crate::EditError> {
        self.begin_checked_drag(path, clearance, false)
    }

    /// Starts Physical Dynamics: a guarded drag in which the dragged component pushes the
    /// parts it meets instead of stopping. A pushed part moves by the dragged component's
    /// translation, as its own mates allow; one its mates hold stops the drag as a collision
    /// does. Kinematic only: no forces, masses, friction or bounce. The dragged component is
    /// one of the root's own; what it pushes is a root component.
    pub fn begin_dynamic_drag(&mut self, path: OccurrencePath, clearance: Option<f64>) -> Result<(), crate::EditError> {
        if path.steps().len() != 1 || path.steps()[0].member.is_some() {
            return Err(crate::EditError::Invalid("Physical Dynamics drags one of the root's own components".into()));
        }
        self.begin_checked_drag(path, clearance, true)
    }

    fn begin_checked_drag(
        &mut self,
        path: OccurrencePath,
        clearance: Option<f64>,
        push: bool,
    ) -> Result<(), crate::EditError> {
        let clearance = clearance.unwrap_or(0.0);
        if !clearance.is_finite() || clearance < 0.0 {
            return Err(crate::EditError::Invalid("a dynamic clearance is a finite length of zero or more".into()));
        }
        self.begin_drag(path)?;
        self.motion_report = None;
        self.motion = Some(Motion::new(Some(Guard { clearance, push }), true, self.solve_reads_parts()));
        Ok(())
    }

    /// Has the rest of the active drag solved away from the interface thread, for an assembly
    /// that takes longer than a frame. The parts then follow the newest wish as answers come.
    pub fn drag_beside(&mut self) {
        let nowhere = cfg!(target_arch = "wasm32") && self.motion_host.is_none();
        if self.drag.is_some() && self.motion.is_none() && !nowhere {
            let unread = self.solve_reads_parts();
            self.motion = Some(Motion::new(None, unread || self.motion_host.is_none(), unread));
        }
    }

    /// Lets go of a drag whose answers are still to come, which is committed with the last of
    /// them. False when there are none to wait for.
    pub(crate) fn release_motion(&mut self) -> bool {
        // What is shown was solved here.
        if self.motion.as_ref().is_some_and(|m| !m.answers()) {
            self.motion = None;
        }
        let Some(motion) = self.motion.as_mut() else { return false };
        motion.release = true;
        self.poll_drag();
        true
    }

    /// Whether the drag was let go and its last step is still being solved.
    pub fn drag_released(&self) -> bool {
        self.motion.as_ref().is_some_and(|m| m.release)
    }

    /// Keeps a drag that was let go, solving here what is left of it. Whatever comes next, an edit,
    /// an undo or a save, finds the parts where they were let go. A host's answer cannot be waited
    /// for, so its last step is solved again.
    pub fn settle_drag(&mut self) {
        let Some(mut motion) = self.motion.take_if(|m| m.release) else { return };
        if let Some(answer) = motion.job.take().and_then(|job| job.take(&mut self.certified)) {
            motion.asking = None;
            self.heed(&mut motion, answer);
        }
        if let Some(target) = motion.pending.take().or(motion.asking.take()) {
            motion.warm = true;
            let answer = self.drag_task(&motion, target).and_then(|task| {
                let mut copy = self.drag_snapshot();
                let answer = Interrupt::within_limits().run(|| copy.check_motion(&MotionTask(task), &|_| {}));
                self.certified = std::mem::take(&mut copy.certified);
                answer
            });
            self.heed(&mut motion, answer);
        }
        self.keep_released(&motion);
    }

    fn keep_released(&mut self, motion: &Motion) {
        if let Err(e) = self.commit_drag() {
            self.motion_report = motion.refused(e.to_string());
        }
    }

    /// True until all requested collision checks and a requested release have completed.
    pub fn drag_pending(&self) -> bool {
        self.motion.as_ref().is_some_and(|m| m.job.is_some() || m.pending.is_some())
    }

    /// Last completed mesh-certified drag result. Preview feedback is never saved.
    pub fn drag_report(&self) -> Option<&MotionReport> {
        self.motion_report.as_ref()
    }

    pub(crate) fn queue_motion(&mut self, target: Wish) -> Result<(), MateRefusal> {
        if let Wish::Place(target) = target
            && (!target.translation.is_finite()
                || !target.rotation.is_finite()
                || (target.rotation.length_squared() - 1.0).abs() > 1e-8)
        {
            return Err(MateRefusal::invalid("a drag target needs finite coordinates and a unit quaternion"));
        }
        let m = self.motion.as_mut().expect("a drag with answers to come");
        if m.release {
            return Err(MateRefusal::invalid("the drag is being released"));
        }
        m.pending = Some(target);
        self.poll_drag();
        Ok(())
    }

    /// Takes completed work without waiting, then starts the most recent queued wish.
    pub fn poll_drag(&mut self) {
        let Some(mut motion) = self.motion.take() else { return };
        if let Some(answer) = motion.job.as_ref().and_then(|job| job.take(&mut self.certified)) {
            motion.job = None;
            if answer.is_err() && motion.release {
                // The last step of a drag is not lost with the host that had it.
                self.motion = Some(motion);
                return self.settle_drag();
            }
            motion.asking = None;
            self.heed(&mut motion, answer);
        }
        if motion.job.is_none() {
            if let Some(target) = motion.pending.take() {
                let task = self.drag_task(&motion, target);
                match task.and_then(|task| self.start_step(task, &mut motion)) {
                    Ok(job) => (motion.job, motion.asking) = (Some(job), Some(target)),
                    Err(error) => self.motion_report = motion.refused(error),
                }
            } else if motion.release {
                self.keep_released(&motion);
                return;
            }
        }
        self.motion = Some(motion);
    }

    /// Takes in what a step of the drag came to.
    fn heed(&mut self, motion: &mut Motion, answer: Result<MotionAnswer, String>) {
        match answer {
            Ok(MotionAnswer(Answer::Drag { at, report, freedom, asked, refused, known })) => {
                if let Some(known) = known {
                    self.proofs.learn(*known);
                    motion.unread = false;
                }
                // The first one of a drag solved here meanwhile is behind what is shown.
                let live = self.drag.as_ref().filter(|live| motion.answers() && self.check_drag(live).is_ok());
                if refused.is_some() {
                    self.motion_report = refused.as_ref().and_then(|refusal| motion.refused(refusal.message.clone()));
                } else if let Some(Ok(candidate)) = live.map(|_| at.onto(&self.assembly)) {
                    self.show_drag_candidate(candidate);
                    self.motion_report = report;
                    self.pull_went(freedom, asked.map(|pull| *pull));
                }
                if motion.answers() {
                    self.pulls.refused = refused.map(|refusal| *refusal);
                }
                motion.warm = true;
            }
            Ok(_) => {}
            Err(error) => {
                // A host that cannot answer leaves the next step to the interface thread.
                motion.warm = self.motion_host.is_none();
                self.motion_report = motion.refused(error);
            }
        }
    }

    fn drag_task(&self, motion: &Motion, target: Wish) -> Result<Task, String> {
        let drag = self.drag.as_ref().ok_or("no drag is active")?;
        Ok(Task::Drag {
            held: drag.held.clone(),
            at: Box::new(Frame::of(&self.assembly, &drag.candidate, Vec::new())),
            target: Box::new(target),
            last: self.pulls.asked.map(Box::new),
            guard: motion.guard,
            unread: motion.unread,
        })
    }

    /// Starts `task`, a step of the drag `motion` solves away from the interface thread.
    fn start_step(&self, task: Task, motion: &mut Motion) -> Result<Job, String> {
        if self.motion_host.is_some() || cfg!(target_arch = "wasm32") {
            return self.start_check(task, &mut motion.rig);
        }
        let beside = match motion.beside.take() {
            Some(beside) => beside,
            None => Beside::start(self.drag_snapshot())?,
        };
        let job = beside.solve(task);
        // One that is gone is not asked again.
        motion.beside = job.is_ok().then_some(beside);
        job
    }

    /// Starts `task` on a copy of this document. `rig` keeps the copy a host takes.
    pub(crate) fn start_check(&self, task: Task, rig: &mut Option<Arc<Vec<u8>>>) -> Result<Job, String> {
        // The answer is the same wherever it is worked out, so it has the usual work limits.
        let wanted = Interrupt::within_limits();
        let (send, reply) = mpsc::channel();
        let task = MotionTask(task);
        if let Some(host) = &self.motion_host {
            if rig.is_none() {
                *rig = Some(Arc::new(self.motion_rig()?));
            }
            let hosted = host.start(rig.clone().expect("just made"), task, &wanted);
            return Ok(Job { reply, hosted: Some(hosted), wanted });
        }
        if cfg!(target_arch = "wasm32") {
            return Err("Checking parts needs a browser that allows workers.".into());
        }
        let mut copy = self.drag_snapshot();
        copy.cancel_drag();
        let stop = wanted.clone();
        let work = move || {
            let tell = |answer| {
                let _ = send.send((Ok(answer), None));
            };
            let answer = stop.run(|| copy.check_motion(&task, &tell));
            let _ = send.send((answer, Some(std::mem::take(&mut copy.certified))));
        };
        std::thread::Builder::new().name("motion-check".into()).spawn(work).map_err(|e| e.to_string())?;
        Ok(Job { reply, hosted: None, wanted })
    }

    /// Starts looking for every clash of the timeline's motion, in place of a search under way.
    /// [`Self::poll_clashes`] has the answer.
    pub fn begin_clashes(&mut self) -> Result<(), String> {
        self.clash_check = None;
        self.collapse();
        self.finish_loading();
        let job = self.start_check(Task::Clashes, &mut None)?;
        self.clash_check = Some(ClashCheck { job, basis: self.motion_basis(), reached: 0.0 });
        Ok(())
    }

    /// Whether [`Self::begin_clashes`] has an answer to come.
    pub fn clashes_pending(&self) -> bool {
        self.clash_check.is_some()
    }

    /// How far [`Self::begin_clashes`] has followed the motion, in seconds from its start.
    pub fn clashes_reached(&self) -> Option<f64> {
        self.clash_check.as_ref().map(|check| check.reached)
    }

    /// The answer of [`Self::begin_clashes`] once it is there, for the motion as it was then.
    /// An edit that moves the parts otherwise ends it.
    pub fn poll_clashes(&mut self) -> Option<Result<MotionClashes, String>> {
        let mut check = self.clash_check.take()?;
        if !self.moves_as(&check.basis) {
            return Some(Err("the assembly changed before its motion was followed to the end".into()));
        }
        while let Some(answer) = check.job.take(&mut self.certified) {
            match answer {
                Ok(MotionAnswer(Answer::Reached(time))) => check.reached = time,
                Ok(MotionAnswer(Answer::Clashes(found))) => return Some(Ok(found)),
                Ok(_) => return Some(Err("the motion check gave another answer".into())),
                Err(why) => return Some(Err(why)),
            }
        }
        self.clash_check = Some(check);
        None
    }

    /// Stops what [`Self::begin_clashes`] started.
    pub fn cancel_clashes(&mut self) {
        self.clash_check = None;
    }

    /// Does `task` here and now, under the thread's [`Interrupt`], and tells how it goes.
    pub(crate) fn check_motion(
        &mut self,
        task: &MotionTask,
        tell: &dyn Fn(MotionAnswer),
    ) -> Result<MotionAnswer, String> {
        if !matches!(task.0, Task::Drag { .. }) {
            self.cancel_drag();
        }
        match &task.0 {
            Task::Static(check) => {
                let found = self.check_told(check, &|progress| tell(MotionAnswer(Answer::Checking(progress))));
                Ok(MotionAnswer(Answer::Checked(Box::new(found))))
            }
            Task::Clashes => {
                let found = self.clashes_told(&|time| tell(MotionAnswer(Answer::Reached(time))));
                found.map(|found| MotionAnswer(Answer::Clashes(found))).map_err(|e| e.message)
            }
            Task::Play { first, from } => {
                let stopped = self.play_beside(*first, from.as_deref().cloned(), tell)?;
                Ok(MotionAnswer(Answer::Played { stopped }))
            }
            Task::Reach(ask) => {
                let reached = self.reached(ask).map_err(|e| e.to_string())?;
                Ok(MotionAnswer(Answer::Reach(Box::new(reached))))
            }
            Task::Drag { held, at, target, last, guard, unread } => {
                // The drag goes on here from one step to the next.
                if self.drag.as_ref().is_none_or(|d| d.held != *held || !d.shown.is_empty()) {
                    self.cancel_drag();
                    self.begin_drag(held.clone()).map_err(|e| e.to_string())?;
                }
                let reached = self.drag.as_mut().and_then(|d| d.reached.take()).filter(|(frame, _)| *frame == **at);
                let start = match reached {
                    Some((_, state)) => state,
                    None => at.onto(&self.assembly).map_err(|e| e.to_string())?,
                };
                let done = self.drag_checked(start, target, last.as_deref(), *guard);
                let known = unread.then(|| Box::new(self.proofs.known()));
                let answer = match done {
                    Ok(Checked { candidate, report, freedom, asked }) => {
                        let at = Box::new(Frame::of(&self.assembly, &candidate, Vec::new()));
                        if let Some(drag) = &mut self.drag {
                            drag.reached = Some(((*at).clone(), candidate));
                        }
                        let asked = asked.map(Box::new);
                        Answer::Drag { at, report, freedom, asked, refused: None, known }
                    }
                    Err(why) if crate::timeline::interrupted() => return Err(why.message),
                    // The mates' answer all the same, and not a check that failed.
                    Err(why) => {
                        let (at, refused) = (at.clone(), Some(Box::new(why)));
                        Answer::Drag { at, report: None, freedom: None, asked: None, refused, known }
                    }
                };
                Ok(MotionAnswer(answer))
            }
        }
    }

    /// Where the active drag goes from `start` for `target`, with what `guard` found on the way.
    /// A pull was followed to `last`.
    fn drag_checked(
        &mut self,
        start: Assembly,
        target: &Wish,
        last: Option<&Pull>,
        guard: Option<Guard>,
    ) -> Result<Checked, MateRefusal> {
        let mut report = None;
        let mut check = |doc: &mut AssemblyDocument, start: Assembly, wish: Placement| {
            let Guard { clearance, push } = guard.expect("a guarded drag");
            let (there, found) = follow(doc, start, wish, clearance, push).map_err(MateRefusal::invalid)?;
            let stopped = found.stopped;
            report = Some(found);
            Ok::<_, MateRefusal>((there, stopped))
        };
        let (candidate, freedom, asked) = match target {
            Wish::Place(place) if guard.is_none() => (self.drag_solved(&start, *place, &[])?, None, None),
            Wish::Place(place) => (check(self, start, *place)?.0, None, None),
            Wish::Pull(pull) => {
                let went = self.pull_along(start, pull, last, |doc, start, there| {
                    if guard.is_none() {
                        return Ok((there, false));
                    }
                    let wish = doc.drag_position(&there)?;
                    check(doc, start, wish)
                })?;
                (went.candidate, Some(went.freedom), went.asked)
            }
        };
        Ok(Checked { candidate, report, freedom, asked })
    }

    /// The bodies of the assembly's parts that have a certified mesh, hidden ones too, part by
    /// part, and why the other parts have none.
    pub(super) fn moving_parts(&mut self) -> Result<(Vec<Part>, Vec<SkippedPart>), String> {
        let request = CheckRequest { include_hidden: true, ..CheckRequest::default() };
        let (entries, mut skipped) = self.scope_parts(&request).map_err(|e| e.to_string())?;
        let mut parts = Vec::new();
        for Entry { row, path, label } in entries {
            if crate::timeline::interrupted() {
                return Err(CANCELLED.into());
            }
            let found = self.part_mesh(row, &path, &label, request.chord).and_then(|(_, mesh)| {
                let mesh = mesh.filter(|mesh| mesh.inside() == Inside::Known);
                mesh.ok_or_else(|| (CheckCode::UnsupportedBody, format!("{label} has no solid shape to check")))
            });
            match found {
                Ok(mesh) => {
                    let mover = self.mover(&path);
                    parts.extend((0..mesh.bodies.len()).map(|body| Part {
                        path: path.clone(),
                        label: label.clone(),
                        mover: mover.clone(),
                        mesh: mesh.clone(),
                        body,
                    }));
                }
                Err((code, message)) => skipped.push(SkippedPart { path, label, code, message, assembly: false }),
            }
        }
        Ok((parts, skipped))
    }

    /// The angles the couplings of `truth` count, in radians, and where on their outlines its
    /// Path and Cam mates have their points, those inside flexible sub-assemblies too.
    pub(crate) fn joints(&self, truth: &Assembly) -> Result<(Vec<f64>, Vec<Foot>), MateRefusal> {
        use crate::mates::bodies::{Gathered, Rule};
        let scope = Scope::new(truth, &self.table, &self.store);
        let problem = self.gather(&scope)?;
        let (mut turns, mut feet) = (Vec::new(), Vec::new());
        for mate in &problem.mates {
            match mate {
                Gathered::Between { rule: Rule::Mechanical { angles, .. }, .. } => turns.extend(angles),
                Gathered::Between { rule: Rule::Path { .. } | Rule::Cam { .. }, ends, .. } => {
                    let places = [0, 1].map(|i| scope.world(&ends[i].body));
                    if let [Some(outline), Some(point)] = places {
                        let on = [ends[0].support.as_ref(), ends[1].support.as_ref()];
                        feet.extend(Foot::of(on, &outline.inverse().compose(&point)));
                    }
                }
                _ => {}
            }
        }
        Ok((turns, feet))
    }
}

pub(super) const CANCELLED: &str = "the motion was cancelled";

/// Every pair of bodies that can move against each other: never two of one part.
pub(super) fn pairs(parts: &[Part]) -> Vec<[usize; 2]> {
    let all = (0..parts.len()).flat_map(|i| (i + 1..parts.len()).map(move |j| [i, j]));
    all.filter(|[i, j]| parts[*i].mover != parts[*j].mover).collect()
}

/// A drag from where it is to where it is wished.
struct Dragged<'d> {
    doc: &'d mut AssemblyDocument,
    rows: Vec<OccurrencePath>,
    start: Placement,
    wish: Placement,
    /// What it pushes, once met: it moves with every later step.
    carried: Vec<ComponentId>,
}

impl Dragged<'_> {
    fn sample(&self, time: f64, state: Assembly) -> Result<Rc<Sample<Assembly>>, String> {
        let scope = Scope::new(&state, &self.doc.table, &self.doc.store);
        let place = |path: &OccurrencePath| scope.world(path).ok_or_else(|| format!("no occurrence at {path}"));
        let poses = self.rows.iter().map(place).collect::<Result<_, _>>()?;
        let (turns, feet) = self.doc.joints(&state).map_err(|e| e.to_string())?;
        Ok(Rc::new(Sample { time, poses, turns, feet, state }))
    }
}

impl Course for Dragged<'_> {
    type State = Assembly;
    const MOMENT: f64 = f64::INFINITY;

    fn at(&mut self, from: &Sample<Assembly>, time: f64) -> Result<Rc<Sample<Assembly>>, String> {
        if crate::timeline::interrupted() {
            return Err(CANCELLED.into());
        }
        let (a, b) = (self.start, self.wish);
        let target = match time {
            1.0 => b,
            t => Placement::new(a.rotation.slerp(b.rotation, t), a.translation.lerp(b.translation, t)),
        };
        let state = self.doc.drag_solved(&from.state, target, &self.carried).map_err(|e| e.to_string())?;
        self.sample(time, state)
    }
}

/// How near each pair may come from `here` on. A pair that is apart is kept apart, by the
/// clearance. One that touches, as mated parts do, or is nearer than the clearance may move, but
/// not into each other. One that is into each other already may come out and not go in farther than
/// it was when the drag began, at `begun`, however many moves the drag makes.
fn gaps(parts: &[Part], begun: &Sample<Assembly>, here: &Sample<Assembly>, clearance: f64) -> Vec<Watch> {
    let mut out = Vec::new();
    for pair in pairs(parts) {
        let [a, b] = pair.map(|i| parts[i].solid());
        let near = Through::standing(pair, here).meeting(a, b, Gap::Within(clearance), false).is_some();
        if !near {
            out.push(Watch { pair, gap: Gap::Within(clearance) });
        } else if into(parts, pair, here, Level::Clash).is_none() {
            out.push(Watch { pair, gap: Gap::Into });
        } else {
            let from = if into(parts, pair, begun, Level::Clash).is_some() { begun } else { here };
            out.extend([0, 1].map(|eye| {
                let [i, j] = if eye == 0 { pair } else { [pair[1], pair[0]] };
                Watch { pair, gap: Gap::More { eye, from: Map::seen(&from.poses[i], &from.poses[j]) } }
            }));
        }
    }
    out
}

/// Takes the drag from `start` as far towards `wish` as nothing meets.
fn follow(
    doc: &mut AssemblyDocument,
    start: Assembly,
    wish: Placement,
    clearance: f64,
    push: bool,
) -> Result<(Assembly, MotionReport), String> {
    let (parts, skipped) = doc.moving_parts()?;
    if !skipped.is_empty() {
        return Err(skipped.iter().map(|p| p.message.as_str()).collect::<Vec<_>>().join("; "));
    }
    let dragged = crate::mates::holder(&doc.drag.as_ref().ok_or("no drag is active")?.path);
    let from = doc.drag_position(&start).map_err(|e| e.to_string())?;
    let rows = parts.iter().map(|p| p.path.clone()).collect();
    let mut course = Dragged { doc, rows, start: from, wish, carried: Vec::new() };
    let first = course.sample(0.0, start)?;
    let begun = course.sample(0.0, (*course.doc.assembly).clone())?;
    let watched = gaps(&parts, &begun, &first, clearance);
    let mut report = MotionReport::new(clearance);
    let mut here = first.clone();
    // The stretch it stopped at, when it did: its pairs are the ones that count.
    let mut last: Option<Stretch<Assembly>> = None;
    loop {
        let rest = Stretch::of(&mut course, &here, 1.0)?;
        match search(&mut course, &parts, &watched, rest)? {
            Found::Clear(end) => {
                here = end;
                break;
            }
            Found::Met { stretch, watch, .. } => {
                here = stretch.from.clone();
                // Physical Dynamics pushes the root component it met and did not move, unless
                // that is fixed: the drag stops against it.
                let held = |i: &&usize| stretch.from.poses[**i] == stretch.to.poses[**i];
                let met = watch.pair.iter().find(held).and_then(|i| crate::mates::holder(&parts[*i].path));
                let pushes = |id: &ComponentId| {
                    let fixed = course.doc.assembly.component(*id).is_some_and(|c| c.fixed);
                    push && Some(*id) != dragged && !fixed && !course.carried.contains(id) && course.carried.len() < 16
                };
                let Some(id) = met.filter(pushes) else {
                    // Pressed farther in, it goes nowhere: what the check cannot tell apart would
                    // add up from one drag to the next.
                    let went = Through::of(watch.pair, &Stretch::between(&first, &here));
                    if matches!(watch.gap, Gap::More { .. }) && went.travel(parts[watch.pair[1]].solid()) <= CLASH_MM {
                        here = first.clone();
                    }
                    report.stopped = true;
                    last = Some(stretch);
                    break;
                };
                course.carried.push(id);
            }
        }
    }
    let placed = |a: &Assembly, id: ComponentId| a.component(id).map(|c| c.placement);
    let moved = course.carried.iter().filter(|id| placed(&first.state, **id) != placed(&here.state, **id));
    report.pushed = moved.map(|id| OccurrencePath::root().child(crate::path::Step::component(*id))).collect();
    let moving = |pair: &[usize; 2]| {
        let still = |a: &Rc<Sample<Assembly>>, b: &Rc<Sample<Assembly>>| {
            Through::of(*pair, &Stretch::between(a, b)).is_still(parts[pair[1]].solid())
        };
        !still(&first, &here) || last.as_ref().is_some_and(|s| !still(&s.from, &s.to))
    };
    (report.distance, report.faces) = nearest_pair(&parts, &here, pairs(&parts).into_iter().filter(|p| moving(p)));
    let end = Rc::try_unwrap(here).map_or_else(|kept| kept.state.clone(), |sample| sample.state);
    Ok((end, report))
}

/// Bounds on how far apart the nearest of `pairs` are at `sample`, and its nearest faces.
fn nearest_pair(
    parts: &[Part],
    sample: &Sample<Assembly>,
    pairs: impl Iterator<Item = [usize; 2]>,
) -> (Option<DistanceBounds>, Vec<MotionFace>) {
    let mut solids: BTreeMap<usize, Solid> = BTreeMap::new();
    let mut least: Option<DistanceBounds> = None;
    let mut faces = Vec::new();
    for pair in pairs {
        for i in pair {
            solids.entry(i).or_insert_with(|| parts[i].solid().placed(&sample.poses[i]));
        }
        let (a, b) = (&solids[&pair[0]], &solids[&pair[1]]);
        // One that is farther apart by its boxes than another pair is altogether is not nearest.
        let apart = a.bounds.distance(&b.bounds) - a.slack() - b.slack();
        if least.is_some_and(|d| d.hi.is_some_and(|hi| apart > hi)) {
            continue;
        }
        // How far apart they are first, so that only what is as near is compared.
        let cutoff = geometry::near(a, b, 0.0).upper.unwrap_or(0.0);
        let (found, near) = compare(a, b, || shared(a, b), Some(cutoff));
        if least.is_none_or(|d| found.distance.lo < d.lo) {
            let hi = least.and_then(|d| d.hi);
            least = Some(found.distance);
            faces = near.first().map_or(Vec::new(), |(a, b)| vec![parts[pair[0]].face(*a), parts[pair[1]].face(*b)]);
            if let (Some(d), Some(hi)) = (least.as_mut(), hi) {
                d.hi = Some(d.hi.map_or(hi, |x| x.min(hi)));
            }
        } else if let Some(d) = least.as_mut() {
            d.hi = match (d.hi, found.distance.hi) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
        }
    }
    (least, faces)
}

/// A document a motion check runs on away from the one it copies, kept from one check to the
/// next: its parts are read and meshed once.
pub struct MotionRig {
    bytes: Vec<u8>,
    doc: AssemblyDocument,
}

impl MotionRig {
    /// Runs `task` on the document `bytes` hold, or on the one `kept` when it is the same or none
    /// are given, and tells how it goes.
    pub fn run(
        kept: &mut Option<MotionRig>,
        kernel: &Arc<dyn soliddraft_kernel_api::Kernel>,
        bytes: Option<&[u8]>,
        task: &MotionTask,
        tell: &dyn Fn(MotionAnswer),
    ) -> Result<MotionAnswer, String> {
        if let Some(bytes) = bytes
            && kept.as_ref().is_none_or(|rig| rig.bytes != bytes)
        {
            let mut doc = AssemblyDocument::from_motion_rig(bytes, kernel)?;
            // Meshes and proofs are by revision, so they hold for the next document too.
            if let Some(old) = kept.take() {
                (doc.certified, doc.proofs) = (old.doc.certified, old.doc.proofs);
            }
            *kept = Some(MotionRig { bytes: bytes.to_vec(), doc });
        }
        kept.as_mut().ok_or("The motion check has no assembly. Try again.")?.doc.check_motion(task, tell)
    }
}

impl AssemblyDocument {
    /// This assembly as it is, unsaved edits too, with every file it is made of: what a
    /// [`MotionRig`] opens. A list of files, each after its length; the assembly is the first.
    fn motion_rig(&self) -> Result<Vec<u8>, String> {
        let root = self.assembly.to_bytes(self.id, None, &self.copies()).map_err(|e| e.to_string())?;
        let mut files = vec![root];
        let mut seen: std::collections::HashSet<(DocumentId, ContentHash)> = Default::default();
        for r in self.refs.values() {
            if let Some(id) = r.id
                && seen.insert((id, r.pinned.clone()))
                // A file that cannot be read is said by the check that needs it.
                && let Ok(bytes) = self.revision_bytes(r)
            {
                files.push(bytes);
            }
        }
        files[1..].sort();
        let mut out = Vec::with_capacity(files.iter().map(|f| f.len() + 8).sum());
        for file in files {
            out.extend((file.len() as u64).to_le_bytes());
            out.extend(file);
        }
        Ok(out)
    }

    fn from_motion_rig(
        mut bytes: &[u8],
        kernel: &Arc<dyn soliddraft_kernel_api::Kernel>,
    ) -> Result<AssemblyDocument, String> {
        const CUT_SHORT: &str = "the assembly arrived incomplete";
        let mut files = Vec::new();
        while !bytes.is_empty() {
            let (length, rest) = bytes.split_first_chunk::<8>().ok_or(CUT_SHORT)?;
            let length = usize::try_from(u64::from_le_bytes(*length)).map_err(|_| CUT_SHORT)?;
            let (file, rest) = rest.split_at_checked(length).ok_or(CUT_SHORT)?;
            files.push(file);
            bytes = rest;
        }
        let (root, parts) = files.split_first().ok_or(CUT_SHORT)?;
        let store = soliddraft_document::CacheOnlyStore::new();
        for file in parts {
            let known = soliddraft_document::identify(std::io::Cursor::new(file)).map_err(|e| e.to_string())?;
            soliddraft_document::RevisionStore::record(&store, known.id, &known.revision, file);
        }
        let options = crate::OpenOptions {
            revisions: Some(Arc::new(store)),
            display: Some(Arc::new(crate::KernelSource::new(kernel.clone()))),
            same_thread: true,
            ..Default::default()
        };
        let package = crate::AssemblyPackage::from_bytes(root.to_vec()).map_err(|e| e.to_string())?;
        let mut doc = AssemblyDocument::open_package(package, None, options).map_err(|e| e.to_string())?;
        doc.finish_loading();
        Ok(doc)
    }
}

//! Static checks beside the window: the same checks as [`AssemblyDocument::check_interference`] and
//! [`AssemblyDocument::check_hole_alignment`], on a copy of the document where the motion checks
//! run ([`super::motion`]). They tell how far they are, and stop when nobody waits any more.

use super::motion::{Answer, Job, MotionAnswer, Task};
use super::{CheckProgress, CheckRefusal, CheckReport, CheckRequest, HoleAlignmentReport, HoleAlignmentRequest};
use crate::AssemblyDocument;
use serde::{Deserialize, Serialize};
use soliddraft_document::ContentHash;

/// A static check of the assembly as it stands.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssemblyCheck {
    /// Interference, or a clearance.
    Interference(CheckRequest),
    /// Whether holes line up.
    Holes(HoleAlignmentRequest),
}

/// What an [`AssemblyCheck`] came to.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssemblyChecked {
    /// Interference, or a clearance.
    Interference(Result<CheckReport, CheckRefusal>),
    /// Whether holes line up.
    Holes(Result<HoleAlignmentReport, CheckRefusal>),
}

/// A static check under way.
pub(crate) struct StaticCheck {
    job: Job,
    /// The assembly it was asked for.
    revision: ContentHash,
    progress: Option<CheckProgress>,
}

impl AssemblyDocument {
    /// Does `check` here and now.
    pub fn check(&mut self, check: &AssemblyCheck) -> AssemblyChecked {
        self.check_told(check, &|_| {})
    }

    /// The same, saying how far it is.
    pub(crate) fn check_told(&mut self, check: &AssemblyCheck, tell: &dyn Fn(CheckProgress)) -> AssemblyChecked {
        match check {
            AssemblyCheck::Interference(request) => {
                AssemblyChecked::Interference(self.check_interference_told(request, tell))
            }
            AssemblyCheck::Holes(request) => AssemblyChecked::Holes(self.check_hole_alignment_told(request, tell)),
        }
    }

    /// Starts `check` beside this document, in place of one under way. [`Self::poll_check`] has the
    /// answer.
    pub fn begin_check(&mut self, check: AssemblyCheck) -> Result<(), String> {
        self.static_check = None;
        // It reads the assembled positions, never the exploded view.
        self.collapse();
        self.finish_loading();
        let job = self.start_check(Task::Static(check), &mut None)?;
        self.static_check = Some(StaticCheck { job, revision: self.revision(), progress: None });
        Ok(())
    }

    /// Whether [`Self::begin_check`] has an answer to come.
    pub fn check_pending(&self) -> bool {
        self.static_check.is_some()
    }

    /// How far what [`Self::begin_check`] started is.
    pub fn check_progress(&self) -> Option<CheckProgress> {
        self.static_check.as_ref()?.progress
    }

    /// The answer of [`Self::begin_check`] once it is there, and the revision of the assembly it is
    /// of, which an edit since may have left behind.
    pub fn poll_check(&mut self) -> Option<Result<(AssemblyChecked, ContentHash), String>> {
        let mut check = self.static_check.take()?;
        while let Some(answer) = check.job.take(&mut self.certified) {
            match answer {
                Ok(MotionAnswer(Answer::Checking(progress))) => check.progress = Some(progress),
                Ok(MotionAnswer(Answer::Checked(found))) => return Some(Ok((*found, check.revision))),
                Ok(_) => return Some(Err("the check gave another answer".into())),
                Err(why) => return Some(Err(why)),
            }
        }
        self.static_check = Some(check);
        None
    }

    /// Stops what [`Self::begin_check`] started.
    pub fn cancel_check(&mut self) {
        self.static_check = None;
    }
}

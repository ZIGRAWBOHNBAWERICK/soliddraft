//! An assembly drawing being worked out off the interface thread, with its Cancel.

use crate::windows::Place;
use std::sync::mpsc::{self, Receiver, TryRecvError};

use soliddraft_document::{ContentHash, DocumentId};
use soliddraft_kernel_api::Interrupt;

use crate::state::{AppState, NoteKind};

/// What the interface does with a finished job, and what it has to say of it.
type Finish = Box<dyn FnOnce(&mut AppState) -> Result<Option<String>, String> + Send>;

/// A drawing being worked out off the interface thread. Dropping it cancels the work.
pub struct DrawingJob {
    interrupt: Interrupt,
    /// What the job was started from: a finished drawing goes in only if it still stands.
    origin: Origin,
    began: std::time::Instant,
    answer: Receiver<Finish>,
}

/// The assembly and revision the parts were read from, and the drawing open beside it with
/// its count of edits, which the job's drawing replaces or rebuilds.
#[derive(PartialEq)]
struct Origin {
    assembly: (DocumentId, ContentHash),
    drawing: Option<(DocumentId, u64)>,
}

impl Drop for DrawingJob {
    fn drop(&mut self) {
        self.interrupt.stop();
    }
}

fn origin(state: &AppState) -> Option<Origin> {
    let a = state.assembly.session.as_ref()?;
    let drawing = state.drawing.session.as_ref().map(|s| (s.doc.id, s.doc.edits));
    Some(Origin { assembly: (a.doc.id(), a.doc.revision()), drawing })
}

/// Runs `work` on its own thread under an interrupt, replacing any job still running.
pub(super) fn start(state: &mut AppState, work: impl FnOnce() -> Finish + Send + 'static) -> Result<(), String> {
    state.assembly.drawing_job = None;
    let origin = origin(state).ok_or("no assembly is open")?;
    let began = std::time::Instant::now();
    let interrupt = Interrupt::new();
    let stop = interrupt.clone();
    let (sender, answer) = mpsc::channel();
    std::thread::Builder::new()
        .name("assembly-drawing".into())
        .spawn(move || {
            let _ = sender.send(stop.run(work));
        })
        .map_err(|e| format!("Could not start the drawing: {e}"))?;
    state.assembly.drawing_job = Some(DrawingJob { interrupt, origin, began, answer });
    Ok(())
}

/// Shows the job in progress and takes its answer. Cancel is painted before the answer is
/// read, so a click wins even when the work has just finished.
pub fn window(ctx: &egui::Context, state: &mut AppState) {
    let Some(job) = state.assembly.drawing_job.take() else { return };
    let mut open = true;
    let mut cancel = false;
    crate::look::dim_page(ctx);
    egui::Window::new("Assembly drawing").collapsible(false).in_middle(ctx).open(&mut open).show(ctx, |ui| {
        ui.label("Working out the views…");
        cancel = ui.button("Cancel").clicked();
    });
    ctx.request_repaint_after(std::time::Duration::from_millis(50));
    if cancel || !open {
        state.note("Drawing cancelled", NoteKind::Info);
        return;
    }
    match job.answer.try_recv() {
        Err(TryRecvError::Empty) => state.assembly.drawing_job = Some(job),
        Err(TryRecvError::Disconnected) => state.note("The drawing stopped unexpectedly.", NoteKind::Error),
        Ok(_) if origin(state).as_ref() != Some(&job.origin) => {
            state.note("The assembly or the drawing changed meanwhile; try again", NoteKind::Error);
        }
        Ok(finish) => match finish(state) {
            Ok(Some(said)) => {
                if let Some(session) = state.drawing.session.as_mut() {
                    session.redraw_took = Some(job.began.elapsed());
                }
                state.note(said, NoteKind::Ok)
            }
            Ok(None) => {}
            Err(e) => state.note(e, NoteKind::Error),
        },
    }
}

#[cfg(test)]
mod tests {
    use egui::accesskit::Role;
    use egui_kittest::{Harness, kittest::Queryable};

    use super::*;
    use crate::assembly::{self, AssemblyAction};

    #[test]
    fn cancel_drops_a_job_that_is_still_working() {
        let mut state = AppState::new(crate::startup::new_document());
        let mut dock = egui_dock::DockState::new(vec![crate::app::Tab::Assembly]);
        assembly::apply(&mut state, &mut dock, AssemblyAction::New);
        // Work that lasts until the test lets go, so it cannot finish before the click.
        let (release, held) = mpsc::channel::<()>();
        start(&mut state, move || {
            let _ = held.recv();
            Box::new(|_: &mut AppState| Ok(Some("finished".to_owned())))
        })
        .unwrap();
        let mut harness = Harness::new_ui_state(|ui, state: &mut AppState| window(ui.ctx(), state), state);
        harness.step();
        harness.get_by_role_and_label(Role::Button, "Cancel").click();
        harness.step();
        assert!(harness.state().assembly.drawing_job.is_none());
        assert_eq!(harness.state().note.as_ref().map(|n| n.text.as_str()), Some("Drawing cancelled"));
        drop(release);
    }
}

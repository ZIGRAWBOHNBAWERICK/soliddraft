//! An assembly drawing being worked out off the interface thread, with its Cancel.

use std::sync::mpsc::{self, Receiver, TryRecvError};

use soliddraft_document::{ContentHash, DocumentId};
use soliddraft_kernel_api::Interrupt;

use crate::state::{AppState, NoteKind};

/// What the interface does with a finished job.
type Finish = Box<dyn FnOnce(&mut AppState) -> Result<String, String> + Send>;

/// A drawing being worked out off the interface thread. Dropping it cancels the work.
pub struct DrawingJob {
    interrupt: Interrupt,
    /// The assembly and revision the parts were read from.
    origin: (DocumentId, ContentHash),
    answer: Receiver<Finish>,
}

impl Drop for DrawingJob {
    fn drop(&mut self) {
        self.interrupt.stop();
    }
}

fn origin(state: &AppState) -> Option<(DocumentId, ContentHash)> {
    state.assembly.session.as_ref().map(|a| (a.doc.id(), a.doc.revision()))
}

/// Runs `work` on its own thread under an interrupt, replacing any job still running.
pub(super) fn start(state: &mut AppState, work: impl FnOnce() -> Finish + Send + 'static) -> Result<(), String> {
    state.assembly.drawing_job = None;
    let origin = origin(state).ok_or("no assembly is open")?;
    let interrupt = Interrupt::new();
    let stop = interrupt.clone();
    let (sender, answer) = mpsc::channel();
    std::thread::Builder::new()
        .name("assembly-drawing".into())
        .spawn(move || {
            let _ = sender.send(stop.run(work));
        })
        .map_err(|e| format!("Could not start the drawing: {e}"))?;
    state.assembly.drawing_job = Some(DrawingJob { interrupt, origin, answer });
    Ok(())
}

/// Shows the job in progress and takes its answer. Cancel is painted before the answer is
/// read, so a click wins even when the work has just finished.
pub(crate) fn window(ctx: &egui::Context, state: &mut AppState) {
    let Some(job) = state.assembly.drawing_job.take() else { return };
    let mut open = true;
    let mut cancel = false;
    egui::Window::new("Assembly drawing").collapsible(false).open(&mut open).show(ctx, |ui| {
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
            state.note("The assembly changed while it was being drawn; draw it again", NoteKind::Error);
        }
        Ok(finish) => match finish(state) {
            Ok(said) => state.note(said, NoteKind::Ok),
            Err(e) => state.note(e, NoteKind::Error),
        },
    }
}

//! The export for Blender as a job beside the window, with how far it is and a Cancel.
//!
//! The motion is solved on a copy of the assembly ([`AssemblyDocument::playing_copy`]), so the
//! assembly can be worked on meanwhile: on the desktop on a thread of its own, in the browser a
//! slice each frame. The user's command and the assistant's card start a job; a call of a
//! script or an MCP client does the same work before it answers, as other exports do.

use crate::windows::Place;
use std::path::{Path, PathBuf};

use soliddraft_assembly::AssemblyDocument;
use soliddraft_assistant::ToolOutput;
use soliddraft_scene::animation::{Export, Glb, Lens};

use crate::behind::{self, Again, Over, Shown};
use crate::geometry_message::for_user;
use crate::state::{AppState, NoteKind};
use crate::to_solid::AskedBy;

/// The export under way, and what the assistant's waiting call gets once it has ended.
#[derive(Default)]
pub struct Blender {
    job: Option<Job>,
    pub(crate) answer: Option<ToolOutput>,
}

impl Blender {
    /// Whether an export is under way.
    pub(crate) fn runs(&self) -> bool {
        self.job.is_some()
    }
}

struct Job {
    asked: AskedBy,
    path: PathBuf,
    over: Over,
    /// How much of the timeline is solved, from 0 to 1.
    done: f64,
    work: Work,
}

/// The thread that solves, and what it says.
#[cfg(not(target_arch = "wasm32"))]
struct Work {
    progress: std::sync::mpsc::Receiver<f64>,
    answer: std::sync::mpsc::Receiver<Result<Glb, String>>,
    interrupt: soliddraft_kernel_api::Interrupt,
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for Work {
    fn drop(&mut self) {
        self.interrupt.stop();
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Work {
    fn start(ctx: &egui::Context, mut doc: AssemblyDocument, mut export: Export) -> Result<Work, String> {
        let interrupt = soliddraft_kernel_api::Interrupt::new();
        let stop = interrupt.clone();
        let (says, progress) = std::sync::mpsc::channel();
        let (send, answer) = std::sync::mpsc::channel();
        let repaint = ctx.clone();
        std::thread::Builder::new()
            .name("blender-export".into())
            .spawn(move || {
                let made = stop.run(|| {
                    while !stop.stopped() && export.step(&mut doc)? {
                        let _ = says.send(export.done());
                        repaint.request_repaint();
                    }
                    export.finish()
                });
                let _ = send.send(made);
                repaint.request_repaint();
            })
            .map_err(|e| format!("Could not start the export: {e}"))?;
        Ok(Work { progress, answer, interrupt })
    }

    /// The file, once it is made. `done` is how far it is.
    fn advance(&mut self, done: &mut f64) -> Option<Result<Glb, String>> {
        use std::sync::mpsc::TryRecvError;
        while let Ok(at) = self.progress.try_recv() {
            *done = at;
        }
        match self.answer.try_recv() {
            Err(TryRecvError::Empty) => None,
            Ok(made) => Some(made),
            Err(TryRecvError::Disconnected) => Some(Err("the export stopped unexpectedly".into())),
        }
    }
}

/// The page has one thread. Each frame it solves for about as long as the frame takes for the
/// rest, so the window keeps half its pace and the export has half the time, within these.
#[cfg(target_arch = "wasm32")]
const SLICE: (std::time::Duration, std::time::Duration) =
    (std::time::Duration::from_millis(30), std::time::Duration::from_millis(200));

#[cfg(target_arch = "wasm32")]
struct Work {
    job: Option<Box<(AssemblyDocument, Export)>>,
    /// When the last slice ended.
    left: Option<web_time::Instant>,
}

#[cfg(target_arch = "wasm32")]
impl Work {
    fn start(_: &egui::Context, doc: AssemblyDocument, export: Export) -> Result<Work, String> {
        Ok(Work { job: Some(Box::new((doc, export))), left: None })
    }

    fn advance(&mut self, done: &mut f64) -> Option<Result<Glb, String>> {
        let (mut doc, mut export) = *self.job.take()?;
        let began = web_time::Instant::now();
        let elsewhere = self.left.map_or(SLICE.0, |left| began - left);
        let slice = elsewhere.clamp(SLICE.0, SLICE.1);
        while began.elapsed() < slice {
            match export.step(&mut doc) {
                Ok(true) => {}
                Ok(false) => return Some(export.finish()),
                Err(why) => return Some(Err(why)),
            }
        }
        *done = export.done();
        self.job = Some(Box::new((doc, export)));
        self.left = Some(web_time::Instant::now());
        None
    }
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Refuses a path that is not a `.glb` file's.
fn check(path: &Path) -> Result<(), String> {
    if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("glb")) {
        Ok(())
    } else {
        Err("the path must end in .glb".into())
    }
}

/// The field of view and projection the window plays the timeline's camera with.
fn lens(state: &AppState) -> Lens {
    state.assembly.session.as_ref().map_or_else(Lens::default, |s| {
        let camera = &s.viewport.camera;
        Lens { fov_y: f64::from(camera.fov_y), orthographic: camera.orthographic }
    })
}

/// Writes the file that was made and says what it holds.
fn deliver(path: &Path, mut made: Glb, over: &Over) -> Result<(Glb, String), String> {
    for note in &mut made.notes {
        *note = for_user(note);
    }
    over.allows([path])?;
    crate::platform::write_file(path, &made.bytes)?;
    let said = said(&made, path);
    Ok((made, said))
}

/// Writes the open assembly and its timeline to `path` as a `.glb` file before returning, and
/// answers what it holds with what to say about it. In the browser the file downloads.
pub(crate) fn export(state: &mut AppState, path: &Path) -> Result<(Glb, String), String> {
    check(path)?;
    let lens = lens(state);
    let over = Over::named();
    behind::recorded(state, (Shown::Assembly, path, Again::Glb), &over, |state| {
        let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
        let made = soliddraft_scene::animation::glb(&mut s.doc, lens).map_err(|e| for_user(&e))?;
        Ok((deliver(path, made, &over)?, vec![path.to_owned()]))
    })
}

/// The answer of a tool call that wrote `made` to `path`.
pub(crate) fn answer(state: &mut AppState, path: &Path, made: &Glb, said: &str) -> serde_json::Value {
    serde_json::json!({
        "done": said,
        "file": path,
        "parts": made.parts,
        "seconds": made.length,
        "camera": made.camera,
        "problems": made.notes,
        "assembly": crate::assembly::tools::summary(state),
    })
}

/// Starts writing the open assembly as it is now to `path`, behind a window with Cancel.
/// `asked` hears how it ended, and `over` is what it may write over.
pub(crate) fn begin(state: &mut AppState, path: PathBuf, asked: AskedBy, over: Over) -> Result<(), String> {
    check(&path)?;
    if state.assembly.blender.job.is_some() {
        return Err("wait for the file being exported for Blender, or cancel it".into());
    }
    let ctx = state.script.ctx.clone();
    let lens = lens(state);
    let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
    let mut copy = s.doc.playing_copy();
    let export = Export::new(&mut copy, lens).map_err(|e| for_user(&e))?;
    let work = Work::start(&ctx, copy, export)?;
    behind::writing(state, Shown::Assembly, &path, Again::Glb, &over);
    state.assembly.blender = Blender { job: Some(Job { asked, path, over, done: 0.0, work }), answer: None };
    ctx.request_repaint();
    Ok(())
}

/// Draws how far the export is, with its Cancel, and takes it once it is made.
pub(crate) fn window(ctx: &egui::Context, state: &mut AppState) {
    let Some(job) = &state.assembly.blender.job else { return };
    let mut open = true;
    let mut cancel = false;
    crate::look::dim_page(ctx);
    egui::Window::new("Export for Blender").collapsible(false).in_middle(ctx).open(&mut open).show(ctx, |ui| {
        ui.label(file_name(&job.path));
        crate::look::progress(ui, egui::ProgressBar::new(job.done as f32).desired_width(240.0).show_percentage());
        let button = ui.button("Cancel");
        #[cfg(target_arch = "wasm32")]
        crate::web::show_control("Cancel export", button.rect);
        cancel = button.clicked();
    });
    ctx.request_repaint();
    // Cancel is read before the answer, so a click wins even when the work has just finished.
    if cancel || !open {
        return stop(state);
    }
    poll(state);
}

/// Ends the work for the user, who has seen enough of it.
fn stop(state: &mut AppState) {
    if let Some(job) = state.assembly.blender.job.take() {
        let said = format!("Cancelled: {} was not written", file_name(&job.path));
        ended(state, &job, Err((said, NoteKind::Info)));
    }
}

/// Stops an export whose answer the assistant no longer waits for.
pub(crate) fn stop_for_assistant(state: &mut AppState) {
    if state.assembly.blender.job.as_ref().is_some_and(|job| job.asked.waits) {
        stop(state);
    }
    state.assembly.blender.answer = None;
}

/// Takes the file once it is made and writes it. The window asks each frame, and so does a
/// waiting call of the assistant.
pub(crate) fn poll(state: &mut AppState) {
    let Some(mut job) = state.assembly.blender.job.take() else { return };
    let Some(made) = job.work.advance(&mut job.done) else {
        state.assembly.blender.job = Some(job);
        return;
    };
    let delivered = made.map_err(|why| for_user(&why)).and_then(|made| deliver(&job.path, made, &job.over));
    ended(state, &job, delivered.map_err(|why| (why, NoteKind::Error)));
}

/// Says how an export ended: to the user, on the card that asked for it, and to the assistant,
/// in the answer it waits for or with the next message.
fn ended(state: &mut AppState, job: &Job, done: Result<(Glb, String), (String, NoteKind)>) {
    let (said, kind) = match &done {
        Ok((made, said)) => (said.clone(), if made.notes.is_empty() { NoteKind::Ok } else { NoteKind::Info }),
        Err((why, kind)) => (why.clone(), *kind),
    };
    behind::wrote(state, &job.path, done.as_ref().map(|_| vec![job.path.clone()]).map_err(|(why, _)| why.clone()));
    state.note(said.clone(), kind);
    if let Some(card) = &job.asked.card {
        let mut stands = if done.is_ok() { "applied" } else { "not applied, and still waits for the user" };
        if done.is_ok() && state.chat.book.applied_by_app(&mut state.doc, card).is_err() {
            stands = "done, though its card could not be marked";
        }
        if !job.asked.waits {
            state.chat.ended_cards.push(format!("{card} is {stands}. {said}"));
        }
    }
    if job.asked.waits {
        state.assembly.blender.answer = Some(match &done {
            Ok((made, said)) => ToolOutput::json(&answer(state, &job.path, made, said)),
            Err((why, _)) => ToolOutput::error(why.clone()),
        });
    }
}

/// The frames a second a new Blender scene counts in.
const BLENDER_FRAMES: f64 = 24.0;

/// What was written, and what Blender does not take from the file. What has to be done there
/// comes first: the status bar shows the start of a long note.
fn said(made: &Glb, path: &Path) -> String {
    let name = file_name(path);
    let parts = made.parts.len();
    let wrote = format!("Wrote {name} with {parts} part{}.", if parts == 1 { "" } else { "s" });
    let camera = "select the camera that came with the file and choose View > Cameras > Set Active Object as Camera";
    let end = (made.length * BLENDER_FRAMES).ceil();
    let seconds = trimmed(made.length);
    let length = format!("set the end frame to {end} ({seconds} s at {BLENDER_FRAMES} frames a second)");
    let mut said = match (made.camera.is_some(), made.length > 0.0) {
        (true, true) => format!(
            "Set the camera and length in Blender. {wrote} Blender plays the motion at once, but takes neither \
             from the file: {camera}, and {length}."
        ),
        (false, true) => format!(
            "Set the length in Blender. {wrote} Blender plays the motion at once, but does not take the length \
             from the file: {length}."
        ),
        (true, false) => {
            format!("Set the camera in Blender. {wrote} Blender does not look through it by itself: {camera}.")
        }
        (false, false) => wrote,
    };
    for note in &made.notes {
        said += &format!(" {note}.");
    }
    said
}

/// Four places at most, and none that say nothing: 7, not 7.0000.
fn trimmed(seconds: f64) -> String {
    let text = format!("{seconds:.4}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use std::sync::mpsc::channel;

    use egui::accesskit::Role;
    use egui_kittest::{Harness, kittest::Queryable};
    use serde_json::json;

    use super::*;

    fn timeline(state: &mut AppState, yaw: f64) {
        let key = |time, yaw| json!({ "time": time, "target": [0, 0, 0], "distance": 900, "yaw": yaw, "pitch": 30 });
        let set = json!({ "action": "set", "camera": [key(0, 0.0), key(2, yaw)] });
        crate::mates::tools::run(state, "assembly_timeline", &set).unwrap().unwrap();
    }

    /// The window says how far the export is and stops it on Cancel, leaving no file. One that
    /// runs to its end writes what a tool call writes, of the assembly as it was when it began.
    #[test]
    fn the_export_runs_beside_the_window_and_can_be_cancelled() {
        let dir = std::env::temp_dir().join(format!("soliddraft-blender-job-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let scene =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ci/fixtures/scene-import/sand3d-washer/washer.glb");
        let mut state = AppState::new(crate::startup::new_document());
        let input = json!({ "path": scene, "out": dir.join("washer.dwasm") });
        crate::scene_import::run(&mut state, &input).unwrap();
        timeline(&mut state, 90.0);

        // The work under way is one that never ends by itself.
        let (stopped, kept) = (dir.join("stopped.glb"), dir.join("kept.glb"));
        begin(&mut state, stopped.clone(), AskedBy::default(), Over::named()).unwrap();
        assert!(begin(&mut state, kept.clone(), AskedBy::default(), Over::named()).is_err(), "one export at a time");
        let (says, progress) = channel();
        let (_send, answer) = channel();
        let work = &mut state.assembly.blender.job.as_mut().unwrap().work;
        (work.progress, work.answer) = (progress, answer);
        let interrupt = work.interrupt.clone();
        says.send(0.25).unwrap();
        let mut app = Harness::builder()
            .with_size(egui::vec2(900.0, 600.0))
            .build_ui_state(|ui, state| window(ui.ctx(), state), state);
        app.run_steps(3);
        assert_eq!(app.state().assembly.blender.job.as_ref().unwrap().done, 0.25);
        assert!(!interrupt.stopped() && app.query_by_label("stopped.glb").is_some());
        app.get_by_role_and_label(Role::Button, "Cancel").click();
        app.run_steps(2);
        assert!(interrupt.stopped() && app.state().assembly.blender.job.is_none());
        assert!(!stopped.exists());
        let note = app.state().note.as_ref().map(|n| n.text.clone());
        assert_eq!(note.as_deref(), Some("Cancelled: stopped.glb was not written"));

        let state = app.state_mut();
        let direct = dir.join("direct.glb");
        export(state, &direct).unwrap();
        begin(state, kept.clone(), AskedBy::default(), Over::named()).unwrap();
        timeline(state, -90.0);
        while state.assembly.blender.job.is_some() {
            poll(state);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(std::fs::read(&kept).unwrap(), std::fs::read(&direct).unwrap());
        assert!(state.note.as_ref().unwrap().text.starts_with("Set the camera and length in Blender."));
        std::fs::remove_dir_all(dir).unwrap();
    }
}

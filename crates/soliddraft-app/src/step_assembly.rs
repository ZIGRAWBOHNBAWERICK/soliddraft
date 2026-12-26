//! A STEP file that holds an assembly, opened as a SolidDraft assembly with a part file
//! for each distinct part (`soliddraft_assembly::StepImport`), and an open assembly
//! exported as STEP.
//!
//! The desktop reads and builds on the STEP open worker (`import/opening.rs`), asks where to
//! save, and writes there on a thread of its own ([`Saving`]), as it does an export. The
//! browser has no folders: its kernel worker builds one part at a time, and the documents
//! open as files handed to the page.

use std::path::{Path, PathBuf};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::Arc;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::atomic::{AtomicU8, Ordering};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};

use soliddraft_assembly::{KernelSource, StepImport, StepWritten};
#[cfg(not(target_arch = "wasm32"))]
use soliddraft_assembly::{StepDocuments, StepPlan};
#[cfg(not(target_arch = "wasm32"))]
use soliddraft_kernel_api::Interrupt;

use crate::behind::{self, Again, Over, Shown};
use crate::state::{AppState, NoteKind};

/// The command line and MCP parameters of `import_step_assembly`.
pub(crate) fn params() -> Vec<(&'static str, serde_json::Value)> {
    use soliddraft_assistant::tools::schema::{boolean, optional, string};
    vec![
        ("path", string("The STEP file to open, .step or .stp")),
        (
            "out",
            string(
                "The assembly to write, ending in .dwasm. Its part files and sub-assemblies go in a new folder \
                 named after it with .parts, beside it",
            ),
        ),
        ("replace", optional(boolean("true replaces an assembly already at out; without it the call is refused"))),
    ]
}

/// The extensions of STEP files.
pub(crate) fn is_step(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("step") || e.eq_ignore_ascii_case("stp"))
}

/// What the progress window says about an assembly being built.
pub(crate) fn progress(done: usize, total: usize, next: &str) -> String {
    format!("Part {} of {total}: {next}", (done + 1).min(total))
}

/// The line to show once the assembly is open, and whether something was left out. What
/// was is also kept in the Import report, under `source`, as refused files are.
fn note_of(state: &mut AppState, documents: &soliddraft_assembly::StepDocuments, source: &Path) -> (String, NoteKind) {
    if documents.problems.is_empty() {
        return (documents.summary(), NoteKind::Ok);
    }
    let file = source.file_name().map_or_else(|| source.display().to_string(), |n| n.to_string_lossy().into_owned());
    let reasons = documents.problems.join(". ");
    crate::import::report::keep_refusal(state, file, soliddraft_kernel_api::ImportFormat::Step, reasons);
    (documents.summary(), NoteKind::Info)
}

/// A STEP file being written on a thread of its own, behind a window with Cancel.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct Saving {
    title: &'static str,
    name: String,
    /// The file an export writes.
    exports: Option<PathBuf>,
    said: String,
    progress: Receiver<String>,
    answer: Receiver<Saved>,
    /// Stops the kernel, as Cancel does for an open.
    interrupt: Interrupt,
    gate: Gate,
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for Saving {
    fn drop(&mut self) {
        self.gate.claim(Gate::CANCELLED);
        self.interrupt.stop();
    }
}

#[cfg(not(target_arch = "wasm32"))]
enum Saved {
    Imported {
        source: PathBuf,
        result: Result<(PathBuf, Box<StepDocuments>), String>,
    },
    Exported(Result<StepWritten, String>),
    /// A scene file's assembly and its import record.
    Scene(Result<(PathBuf, serde_json::Value), String>),
}

/// Cancel and the thread's last write race for this; the first to claim it wins.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Default)]
struct Gate(Arc<AtomicU8>);

#[cfg(not(target_arch = "wasm32"))]
impl Gate {
    const COMMITTED: u8 = 1;
    const CANCELLED: u8 = 2;

    fn claim(&self, side: u8) -> bool {
        self.0.compare_exchange(0, side, Ordering::AcqRel, Ordering::Acquire).map_or_else(|held| held == side, |_| true)
    }

    fn cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire) == Self::CANCELLED
    }
}

/// What the thread tells the window.
#[cfg(not(target_arch = "wasm32"))]
struct Job {
    gate: Gate,
    says: Sender<String>,
}

#[cfg(not(target_arch = "wasm32"))]
impl Job {
    /// Shows `said`. False once cancelled.
    fn say(&self, said: String) -> bool {
        !self.gate.cancelled() && self.says.send(said).is_ok()
    }

    /// Whether the file may be put in place; after this, Cancel is too late.
    fn commit(&self) -> bool {
        self.gate.claim(Gate::COMMITTED)
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Saving {
    fn start(
        ctx: &egui::Context,
        state: &mut AppState,
        title: &'static str,
        name: String,
        work: impl FnOnce(&Job) -> Saved + Send + 'static,
    ) {
        let interrupt = Interrupt::new();
        let stop = interrupt.clone();
        let gate = Gate::default();
        let (says, progress) = channel();
        let (sender, answer) = channel();
        let job = Job { gate: gate.clone(), says };
        let repaint = ctx.clone();
        let spawned = std::thread::Builder::new().name("step-save".into()).spawn(move || {
            let _ = sender.send(stop.run(|| work(&job)));
            repaint.request_repaint();
        });
        match spawned {
            Ok(_) => {
                let said = "Working…".to_owned();
                state.step_saving =
                    Some(Saving { title, name, exports: None, said, progress, answer, interrupt, gate });
                ctx.request_repaint();
            }
            Err(error) => state.note(format!("Could not start: {error}"), NoteKind::Error),
        }
    }
}

/// Draws the window of the STEP file being written, and takes what the thread made.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn saving_window(ctx: &egui::Context, state: &mut AppState) {
    let Some(mut saving) = state.step_saving.take() else { return };
    while let Ok(said) = saving.progress.try_recv() {
        saving.said = said;
    }
    let mut open = true;
    let mut cancel = false;
    egui::Window::new(saving.title).collapsible(false).open(&mut open).show(ctx, |ui| {
        ui.label(&saving.name);
        ui.label(&saving.said);
        cancel = ui.button("Cancel").clicked();
    });
    ctx.request_repaint();
    let ended = |state: &mut AppState, done: Result<(), String>| {
        if let Some(path) = &saving.exports {
            behind::wrote(state, path, done.map(|()| vec![path.clone()]));
        }
    };
    if (cancel || !open) && saving.gate.claim(Gate::CANCELLED) {
        let said = format!("Cancelled: {} was not written", saving.name);
        ended(state, Err(said.clone()));
        state.note(said, NoteKind::Info);
        return;
    }
    let answer = saving.answer.try_recv();
    match &answer {
        Ok(Saved::Exported(result)) => {
            ended(state, result.as_ref().map(drop).map_err(|e| crate::geometry_message::for_user(e)));
        }
        Err(TryRecvError::Disconnected) => ended(state, Err("The work stopped unexpectedly".into())),
        _ => {}
    }
    match answer {
        Err(TryRecvError::Empty) => state.step_saving = Some(saving),
        Err(TryRecvError::Disconnected) => state.note("The work stopped unexpectedly.", NoteKind::Error),
        Ok(Saved::Imported { source, result: Ok((path, documents)) }) => {
            state.assembly.opened_note = Some(note_of(state, &documents, &source));
            state.push(crate::state::AppAction::Assembly(crate::assembly::AssemblyAction::Open(path)));
        }
        Ok(Saved::Imported { result: Err(e), .. }) => state.note(e, NoteKind::Error),
        Ok(Saved::Exported(result)) => export_note(state, result),
        Ok(Saved::Scene(Ok((path, record)))) => {
            state.assembly.opened_note = Some(crate::scene_import::note(&record));
            state.push(crate::state::AppAction::Assembly(crate::assembly::AssemblyAction::Open(path)));
        }
        Ok(Saved::Scene(Err(e))) => state.note(e, NoteKind::Error),
    }
}

/// File > Import scene: reads `source`, makes its solids and writes the assembly `out` on a
/// thread of its own, then opens it.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn import_scene(ctx: &egui::Context, state: &mut AppState, source: PathBuf, out: PathBuf) {
    if busy(state) {
        return;
    }
    let kernel = state.doc.kernel().clone();
    let name = source.file_name().unwrap_or_default().to_string_lossy().into_owned();
    Saving::start(ctx, state, "Importing scene", name, move |job| {
        let choices = crate::scene_import::Choices::default();
        let say = |said| job.say(said);
        let record = crate::scene_import::import(&source, &out, choices, &kernel, &say, &|| job.commit());
        Saved::Scene(record.map(|record| (out, record)))
    });
}

/// Whether a STEP file is still being written; says so when it is.
#[cfg(not(target_arch = "wasm32"))]
fn busy(state: &mut AppState) -> bool {
    let busy = state.step_saving.is_some();
    if busy {
        state.note("Wait for the file being written, or cancel it", NoteKind::Info);
    }
    busy
}

/// Asks where to save the assembly read from `source`, writes it there with its parts
/// and opens it.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn save_and_open(ctx: &egui::Context, state: &mut AppState, import: StepImport, source: &Path) {
    use soliddraft_document::kind::{ASSEMBLY_EXTENSION, saved_path};
    if busy(state) {
        return;
    }
    let stem = source.file_stem().map_or_else(|| "Assembly".into(), |s| s.to_string_lossy().into_owned());
    let name = format!("{stem}.{ASSEMBLY_EXTENSION}");
    let Some(out) =
        crate::platform::save_path("Save the imported assembly", "SolidDraft assembly", ASSEMBLY_EXTENSION, &name)
    else {
        return state.note("Nothing was imported", NoteKind::Info);
    };
    // The dialog asked about the file it names, not one with an extension added after.
    let replace = saved_path(&out, soliddraft_document::DocKind::Assembly) == out;
    write_import(ctx, state, import, source.to_path_buf(), out, replace);
}

#[cfg(not(target_arch = "wasm32"))]
fn write_import(
    ctx: &egui::Context,
    state: &mut AppState,
    import: StepImport,
    source: PathBuf,
    out: PathBuf,
    replace: bool,
) {
    let name = out.file_name().unwrap_or_default().to_string_lossy().into_owned();
    Saving::start(ctx, state, "Saving STEP", name, move |job| {
        let written = import.write_with(&source, &out, replace, &|file| match file {
            Some((done, total)) => job.say(format!("File {} of {total}", done + 1)),
            None => job.commit(),
        });
        let result = written.map(|(path, documents)| (path, Box::new(documents)));
        Saved::Imported { source, result }
    });
}

/// MCP's `import_step_assembly`: writes the assembly at `out`, opens it and reports.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn run(state: &mut AppState, input: &serde_json::Value) -> Result<serde_json::Value, String> {
    let path = input["path"].as_str().filter(|p| !p.is_empty()).ok_or("path names the STEP file")?;
    let out = input["out"].as_str().filter(|p| !p.is_empty()).ok_or("out names the assembly to write")?;
    let replace = input["replace"].as_bool().unwrap_or(false);
    // Before the file is built, which takes a while.
    StepImport::target(Path::new(path), Path::new(out), replace)?;
    let source = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    let import = StepImport::read(state.doc.kernel().clone(), &source)?
        .ok_or("This file holds one part; import it with preview_import and import_step")?;
    let (out, documents) = import.write(Path::new(path), Path::new(out), replace)?;
    let opened = crate::assembly::tools::open(state, out)?;
    state.assembly.active = true;
    state.drawing.active = false;
    Ok(serde_json::json!({
        "done": documents.summary(),
        "parts": documents.parts,
        "occurrences": documents.occurrences,
        "problems": documents.problems,
        "assembly": opened["assembly"],
    }))
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn run(_: &mut AppState, _: &serde_json::Value) -> Result<serde_json::Value, String> {
    Err("Open the STEP file in the window".into())
}

/// A STEP assembly the browser is building: its parts are built one after another on the
/// kernel worker, so the page keeps drawing.
#[cfg(target_arch = "wasm32")]
pub(crate) struct Building {
    import: StepImport,
    name: String,
    /// The worker's answer for the part being built.
    answer: Option<std::sync::mpsc::Receiver<Result<serde_json::Value, String>>>,
    /// False once cancelled, so the worker's job is dropped.
    live: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

#[cfg(target_arch = "wasm32")]
impl Building {
    pub(crate) fn new(import: StepImport, name: String) -> Building {
        let live = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        Building { import, name, answer: None, live }
    }

    /// Takes the answer for the part being built and sends the next one. True while
    /// parts are left.
    fn advance(&mut self, ctx: &egui::Context, kernel: &std::sync::Arc<dyn soliddraft_kernel_api::Kernel>) -> bool {
        use std::sync::atomic::Ordering;
        use std::sync::mpsc::{TryRecvError, channel};
        if let Some(answer) = &self.answer {
            let built = match answer.try_recv() {
                Err(TryRecvError::Empty) => return true,
                Ok(answer) => answer.and_then(built),
                Err(TryRecvError::Disconnected) => Err(crate::kernel_worker::STOPPED.into()),
            };
            self.answer = None;
            self.import.accept(built);
        }
        let Some(definition) = self.import.next_definition() else { return false };
        let soliddraft_kernel_api::StepContent::Part { step, colour } = &definition.content else { return false };
        let job = crate::kernel_worker::Job::StepPart {
            name: definition.name.clone(),
            part_number: definition.part_number.clone(),
            colour: *colour,
        };
        let (send, answer) = channel();
        let live = self.live.clone();
        let wanted = move || live.load(Ordering::Acquire);
        let sent = crate::kernel_worker::submit(step.clone(), &job, kernel.clone(), ctx, wanted, move |result| {
            let _ = send.send(result);
        });
        match sent {
            Ok(_) => self.answer = Some(answer),
            // Without a worker the page builds the part itself.
            Err(_) => {
                self.import.step();
            }
        }
        true
    }
}

/// The part file in the worker's answer.
#[cfg(target_arch = "wasm32")]
fn built(mut answer: serde_json::Value) -> Result<soliddraft_assembly::BuiltPart, String> {
    let [whole, drawn] = ["whole", "drawn"].map(|key| answer[key].as_bool().unwrap_or(false));
    let bytes = serde_json::from_value(answer["bytes"].take()).map_err(|e| e.to_string())?;
    Ok(soliddraft_assembly::BuiltPart { bytes, whole, drawn })
}

/// Draws the browser's progress window and opens the assembly once every part is built.
#[cfg(target_arch = "wasm32")]
pub(crate) fn frame(ctx: &egui::Context, state: &mut AppState) {
    let Some(mut building) = state.step_building.take() else { return };
    let (done, total) = building.import.progress();
    let next = building.import.next_part().unwrap_or_default().to_owned();
    let mut open = true;
    let mut cancel = false;
    egui::Window::new("Opening STEP").collapsible(false).open(&mut open).show(ctx, |ui| {
        ui.label(&building.name);
        ui.label(progress(done, total, &next));
        let button = ui.button("Cancel");
        crate::web::show_control("Cancel STEP open", button.rect);
        cancel = button.clicked();
    });
    ctx.request_repaint();
    if cancel || !open {
        building.live.store(false, std::sync::atomic::Ordering::Release);
        crate::kernel_worker::abandon_unwanted();
        return;
    }
    if building.advance(ctx, state.doc.kernel()) {
        state.step_building = Some(building);
        return;
    }
    let stem =
        Path::new(&building.name).file_stem().map_or_else(|| "Assembly".into(), |s| s.to_string_lossy().into_owned());
    let name = building.name.clone();
    let opened = building.import.finish("", &stem).and_then(|documents| {
        let root = documents.root_bytes().map_err(|e| e.to_string())?;
        let file = format!("{stem}.{}", soliddraft_document::kind::ASSEMBLY_EXTENSION);
        let note = note_of(state, &documents, Path::new(&name));
        Ok((file, root, documents.files, note))
    });
    match opened {
        Ok((file, root, files, note)) => {
            state.assembly.opened_note = Some(note);
            // The root names the sub-assemblies, so it opens without asking which.
            crate::assembly::hold_all(state, &files);
            crate::assembly::open_bytes(state, &file, root);
        }
        Err(e) => state.note(e, NoteKind::Error),
    }
}

/// Writes the open assembly to `path` as STEP. In the browser the file downloads.
pub(crate) fn export(state: &mut AppState, path: &Path) -> Result<StepWritten, String> {
    let over = Over::named();
    behind::recorded(state, (Shown::Assembly, path, Again::Step), &over, |state| {
        let kernel = state.doc.kernel().clone();
        let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
        let written = soliddraft_assembly::write_step(&mut s.doc, &KernelSource::new(kernel))?;
        Ok((deliver(written, path, &over)?, vec![path.to_owned()]))
    })
}

fn deliver(mut written: StepWritten, path: &Path, over: &Over) -> Result<StepWritten, String> {
    over.allows([path])?;
    for (_, reason) in &mut written.notes {
        *reason = crate::geometry_message::for_user(reason);
    }
    crate::platform::write_export(path, vec![(path.to_path_buf(), written.bytes.clone())])?;
    Ok(written)
}

/// Asks where File > Export STEP writes.
pub(crate) fn export_path(state: &AppState) -> Option<PathBuf> {
    let name = format!("{}.step", state.assembly.session.as_ref()?.doc.assembly().name);
    crate::platform::save_path("Export STEP AP242", "STEP AP242", "step", &name)
}

/// File > Export STEP on the desktop: the parts are rebuilt and the file written on a
/// thread of its own.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn export_in_window(ctx: &egui::Context, state: &mut AppState) {
    if busy(state) {
        return;
    }
    if let Some(path) = export_path(state) {
        start_export(ctx, state, path, Over::named());
    }
}

/// Writes the open assembly to `path` as File > Export STEP does, once the user has named it.
pub(crate) fn export_to(state: &mut AppState, path: PathBuf, over: Over) -> Result<(), String> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        if state.step_saving.is_some() {
            return Err("Wait for the STEP file being written, or cancel it".into());
        }
        let ctx = state.script.ctx.clone();
        start_export(&ctx, state, path, over);
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = over;
        let result = export(state, &path);
        export_note(state, result);
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn start_export(ctx: &egui::Context, state: &mut AppState, path: PathBuf, over: Over) {
    let kernel = state.doc.kernel().clone();
    let Some(s) = state.assembly.session.as_mut() else { return };
    let plan = StepPlan::read(&mut s.doc);
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    behind::writing(state, Shown::Assembly, &path, Again::Step, &over);
    let exports = path.clone();
    Saving::start(ctx, state, "Exporting STEP", name, move |job| {
        let written = plan.write(&KernelSource::new(kernel), &|done, total, next| {
            job.say(if next.is_empty() { "Writing the file".into() } else { progress(done, total, next) })
        });
        let written = written.and_then(|written| {
            if !job.commit() {
                return Err("The export was cancelled".into());
            }
            deliver(written, &path, &over)
        });
        Saved::Exported(written)
    });
    match state.step_saving.as_mut() {
        Some(saving) => saving.exports = Some(exports),
        None => behind::wrote(state, &exports, Err("The export could not start".into())),
    }
}

/// Says on the status line what an export came to.
pub(crate) fn export_note(state: &mut AppState, result: Result<StepWritten, String>) {
    match result {
        Ok(written) => {
            let kind = if written.notes.is_empty() { NoteKind::Ok } else { NoteKind::Info };
            state.note(exported(&written), kind);
        }
        Err(e) => state.note(format!("Export: {e}"), NoteKind::Error),
    }
}

/// What an export wrote, in a line for the status bar.
pub(crate) fn exported(written: &StepWritten) -> String {
    let plural = |n: usize| if n == 1 { "" } else { "s" };
    let mut line =
        format!("Exported STEP: {} part{}, {} placed", written.parts, plural(written.parts), written.occurrences);
    for (name, reason) in &written.notes {
        line.push_str(&format!(" · {name}: {reason}"));
    }
    line
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use egui::accesskit::Role;
    use egui_kittest::{Harness, kittest::Queryable};
    use soliddraft_kernel_api::{StepComponent, StepContent, StepDefinition, StepStructure};
    use std::time::{Duration, Instant};

    #[test]
    fn the_export_and_the_import_are_written_off_the_window_thread_and_can_be_cancelled() {
        let dir = std::env::temp_dir().join(format!("soliddraft-step-saving-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let kernel = crate::startup::kernel();
        let mut pin = crate::document::Document::new("Pin", kernel.clone());
        pin.apply(crate::document::Command::AddExtrude { params: Default::default(), via_assistant: false }).unwrap();
        let step = pin.model().export(soliddraft_exchange::Format::Step).unwrap().bytes;
        let placed = |x: f64| StepComponent {
            name: format!("Pin {x}"),
            definition: 0,
            translation_mm: [x, 0.0, 0.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
        };
        let definitions = vec![
            StepDefinition {
                name: "Pin".into(),
                part_number: "P".into(),
                content: StepContent::Part { step, colour: None },
            },
            StepDefinition {
                name: "Top".into(),
                part_number: "T".into(),
                content: StepContent::Assembly(vec![placed(0.0), placed(50.0)]),
            },
        ];
        let source =
            kernel.write_step_structure(&StepStructure { root: 1, definitions, problems: Vec::new() }).unwrap();
        let state = AppState::new(crate::document::Document::new("Part1", kernel.clone()));
        let mut app = Harness::builder()
            .with_size(egui::vec2(1000.0, 700.0))
            .build_ui_state(|ui, state| saving_window(ui.ctx(), state), state);
        let ctx = app.ctx.clone();
        let finish = |app: &mut Harness<'_, AppState>| {
            let started = Instant::now();
            while app.state().step_saving.is_some() {
                assert!(started.elapsed() < Duration::from_secs(120), "the file was not written");
                app.run_steps(1);
                std::thread::sleep(Duration::from_millis(1));
            }
        };

        // Cancel ends work that is still running, and it may not put its file in place.
        let (ended, end) = channel();
        Saving::start(&ctx, app.state_mut(), "Exporting STEP", "held".into(), move |job| {
            while job.say("Part 1 of 1".into()) {
                std::thread::sleep(Duration::from_millis(1));
            }
            ended.send(job.commit()).unwrap();
            Saved::Exported(PathBuf::new(), Err("held".into()))
        });
        app.run_steps(2);
        app.get_by_role_and_label(Role::Button, "Cancel").click();
        app.run_steps(2);
        assert!(app.state().step_saving.is_none(), "Cancel did not return control");
        assert_eq!(end.recv_timeout(Duration::from_secs(10)), Ok(false));

        // The imported assembly is written and asked to open.
        let out = dir.join("rig.dwasm");
        let import = StepImport::read(kernel.clone(), &source).unwrap().unwrap();
        write_import(&ctx, app.state_mut(), import, dir.join("rig.step"), out.clone(), false);
        finish(&mut app);
        assert!(dir.join("rig.parts/Pin.dwprt").is_file());
        crate::assembly::tools::open(app.state_mut(), out).unwrap();

        let exported = dir.join("out.step");
        start_export(&ctx, app.state_mut(), exported.clone(), Over::named());
        finish(&mut app);
        let back = kernel.read_step_structure(&std::fs::read(&exported).unwrap()).unwrap();
        assert_eq!(back.definitions.len(), 2);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

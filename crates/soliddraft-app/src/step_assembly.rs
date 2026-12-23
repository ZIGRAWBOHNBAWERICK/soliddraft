//! A STEP file that holds an assembly, opened as a SolidDraft assembly with a part file
//! for each distinct part (`soliddraft_assembly::StepImport`), and an open assembly
//! exported as STEP.
//!
//! The desktop reads and builds on the STEP open worker (`import/opening.rs`), then asks
//! where to save. The browser has no folders: its kernel worker builds one part at a time,
//! and the documents open as files handed to the page.

use std::path::Path;

use soliddraft_assembly::{KernelSource, StepImport, StepWritten};

use crate::state::{AppState, NoteKind};

/// The command line and MCP parameters of `import_step_assembly`.
pub(crate) fn params() -> Vec<(&'static str, serde_json::Value)> {
    use soliddraft_assistant::tools::schema::string;
    vec![
        ("path", string("The STEP file to open, .step or .stp")),
        (
            "out",
            string(
                "The assembly to write, ending in .dwasm. Its part files and sub-assemblies go in a new folder \
                 named after it with .parts, beside it",
            ),
        ),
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

/// Asks where to save the assembly read from `source`, writes it there with its parts
/// and opens it.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn save_and_open(state: &mut AppState, import: StepImport, source: &Path) {
    use soliddraft_document::kind::ASSEMBLY_EXTENSION;
    let stem = source.file_stem().map_or_else(|| "Assembly".into(), |s| s.to_string_lossy().into_owned());
    let name = format!("{stem}.{ASSEMBLY_EXTENSION}");
    let Some(out) =
        crate::platform::save_path("Save the imported assembly", "SolidDraft assembly", ASSEMBLY_EXTENSION, &name)
    else {
        return state.note("Nothing was imported", NoteKind::Info);
    };
    match import.write(&out) {
        Ok((path, documents)) => {
            state.assembly.opened_note = Some(note_of(state, &documents, source));
            state.push(crate::state::AppAction::Assembly(crate::assembly::AssemblyAction::Open(path)));
        }
        Err(e) => state.note(e, NoteKind::Error),
    }
}

/// MCP's `import_step_assembly`: writes the assembly at `out`, opens it and reports.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn run(state: &mut AppState, input: &serde_json::Value) -> Result<serde_json::Value, String> {
    let path = input["path"].as_str().filter(|p| !p.is_empty()).ok_or("path names the STEP file")?;
    let out = input["out"].as_str().filter(|p| !p.is_empty()).ok_or("out names the assembly to write")?;
    if soliddraft_document::DocKind::of_path(Path::new(out)) != Some(soliddraft_document::DocKind::Assembly) {
        return Err("the assembly to write must end in .dwasm".into());
    }
    let source = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    let import = StepImport::read(state.doc.kernel().clone(), &source)?
        .ok_or("This file holds one part; import it with preview_import and import_step")?;
    let (out, documents) = import.write(Path::new(out))?;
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
                Err(TryRecvError::Disconnected) => Err("The kernel worker stopped".into()),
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
    let whole = answer["whole"].as_bool().unwrap_or(false);
    let bytes = serde_json::from_value(answer["bytes"].take()).map_err(|e| e.to_string())?;
    Ok(soliddraft_assembly::BuiltPart { bytes, whole })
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
    let opened = building.import.finish("").and_then(|documents| {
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
    let kernel = state.doc.kernel().clone();
    let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
    let mut written = soliddraft_assembly::write_step(&mut s.doc, &KernelSource::new(kernel))?;
    for (_, reason) in &mut written.notes {
        *reason = crate::geometry_message::for_user(reason);
    }
    crate::platform::write_export(path, vec![(path.to_path_buf(), written.bytes.clone())])?;
    Ok(written)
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

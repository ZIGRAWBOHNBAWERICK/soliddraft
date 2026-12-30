//! Convert to solid: the meshes of an imported scene made into parts with real faces.
//!
//! `soliddraft_assembly::solids` makes the parts and puts them where the meshes were (see
//! `docs/assemblies.md`). This module holds the panel, the job behind a window with Cancel and
//! the report of what came out. The desktop makes the parts on a thread of its own and the
//! browser on its kernel worker, one shape at a time; nothing in the assembly changes until all
//! are made. A tool call does the same work before it answers.

use crate::windows::Place;
use std::collections::HashSet;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use soliddraft_assembly::{
    OccurrencePath, SolidPart, SolidPlan, SolidReport, SolidsWanted, fitting_distance, millimetres, solids_from_mesh,
};
use soliddraft_assistant::ToolOutput;
use soliddraft_document::{ContentHash, DocumentId};

use crate::assembly::AssemblySession;
use crate::geometry_message::for_user;
use crate::state::{AppState, NoteKind};
use crate::theme;

type Made = Result<Vec<SolidPart>, String>;

/// The panel's fields, the job under way and what the last one gave.
#[derive(Default)]
pub struct ToSolid {
    paths: Vec<OccurrencePath>,
    /// What was chosen in the assembly when `paths` were taken. The panel follows a new choice.
    seen: Vec<OccurrencePath>,
    same_shape: bool,
    /// The distance to fit within, when the user gives one.
    within: Option<f64>,
    found: Option<(ContentHash, Result<Found, String>)>,
    job: Option<Job>,
    result: Option<Outcome>,
    /// What the assistant's waiting call gets, once its work has ended.
    pub(crate) answer: Option<ToolOutput>,
}

impl ToSolid {
    /// Whether a conversion is under way.
    pub(crate) fn runs(&self) -> bool {
        self.job.is_some()
    }
}

/// Who of the assistant asked for a conversion, when it did.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct AskedBy {
    /// The proposal card it runs, which is applied only when the parts are in place.
    pub card: Option<String>,
    /// Whether a call of the assistant waits for the answer.
    pub waits: bool,
}

/// What the chosen things hold.
struct Found {
    /// How many places show a chosen mesh, and any of the same shape.
    alone: usize,
    same: usize,
    /// The distance a single shape is fitted within when the user gives none.
    within: Option<f64>,
    notes: Vec<String>,
}

/// What a conversion gave.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Outcome {
    pub parts: Vec<SolidReport>,
    pub occurrences: Vec<OccurrencePath>,
    /// The meshes that stayed as they are, by name, with the reason.
    pub failed: Vec<(String, String)>,
    pub unresolved: Vec<String>,
    pub notes: Vec<String>,
    pub files: Vec<std::path::PathBuf>,
}

fn counted(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

impl ToSolid {
    /// Something was clicked: the panel takes it whether or not it was selected already.
    pub(crate) fn chosen_again(&mut self) {
        self.seen.clear();
    }
}

impl Outcome {
    /// The answer of a tool call.
    pub(crate) fn answer(&self) -> serde_json::Value {
        let kept: Vec<_> =
            self.failed.iter().map(|(name, why)| serde_json::json!({ "part": name, "why": why })).collect();
        serde_json::json!({
            "converted": self.parts, "paths": self.occurrences, "stayed_meshes": kept,
            "unresolved_mates": self.unresolved, "notes": self.notes, "files": self.files,
        })
    }

    /// One line for the status bar.
    fn said(&self) -> String {
        let mut said = match self.parts.as_slice() {
            [one] => format!("Converted {} to a solid", one.name),
            parts => format!("Converted {} parts to solids", parts.len()),
        };
        if self.occurrences.len() > self.parts.len() {
            said.push_str(&format!(" in {}", counted(self.occurrences.len(), "place", "places")));
        }
        if !self.failed.is_empty() {
            said.push_str(&format!(". {} stayed as they were", counted(self.failed.len(), "mesh", "meshes")));
        }
        if !self.unresolved.is_empty() {
            said.push_str(&format!(". These mates need fixing: {}", self.unresolved.join(", ")));
        }
        said
    }
}

/// The occurrences the command acts on: those chosen, or for one, the part under the last
/// click when it lies in the selected sub-assembly.
fn chosen(session: &AssemblySession) -> Vec<OccurrencePath> {
    if session.chosen.len() > 1 {
        return session.chosen.clone();
    }
    crate::assembly::edit_target(session).into_iter().collect()
}

/// Sets the panel up for `path`, or for what is chosen.
pub(crate) fn opened(state: &mut AppState, path: Option<OccurrencePath>) {
    let Some(session) = state.assembly.session.as_ref() else { return };
    let seen = chosen(session);
    let paths = path.map_or_else(|| seen.clone(), |path| vec![path]);
    let solids = &mut state.assembly.solids;
    *solids = ToSolid { paths, seen, job: solids.job.take(), answer: solids.answer.take(), ..ToSolid::default() };
}

fn find(session: &mut AssemblySession, chosen: &[OccurrencePath]) -> Result<Found, String> {
    let mut plan = |same_shape| {
        let wanted = SolidsWanted { chosen: chosen.to_vec(), same_shape };
        session.doc.plan_solids(&wanted).map_err(|e| for_user(&e.to_string()))
    };
    let placed = |plan: &SolidPlan| plan.shapes.iter().map(|s| s.placed).sum();
    let (alone, same) = (plan(false)?, plan(true)?);
    let within = match alone.shapes.as_slice() {
        [one] => Some(fitting_distance(&one.mesh)),
        _ => None,
    };
    Ok(Found { alone: placed(&alone), same: placed(&same), within, notes: alone.notes })
}

/// The panel in the property area.
pub(crate) fn panel(ui: &mut egui::Ui, state: &mut AppState) {
    crate::form_keys::form(ui, |ui, accept| {
        theme::section_label(ui, "Convert to solid");
        let running = state.assembly.solids.job.is_some();
        let solids = &mut state.assembly.solids;
        let Some(session) = state.assembly.session.as_mut() else { return };
        // The panel follows the selection while it is open.
        let now = chosen(session);
        if !now.is_empty() && now != solids.seen {
            solids.paths.clone_from(&now);
            solids.seen = now;
            solids.found = None;
        }
        let revision = session.doc.revision();
        if solids.found.as_ref().is_none_or(|(of, _)| *of != revision) {
            solids.found = Some((revision, find(session, &solids.paths)));
        }
        for path in &solids.paths {
            let name =
                session.doc.table().find(path).map_or_else(|| path.to_string(), |row| session.doc.listed_label(row));
            ui.label(name);
        }
        ui.add_space(4.0);
        let mut start = false;
        match &solids.found {
            Some((_, Ok(found))) => {
                for note in &found.notes {
                    ui.add(egui::Label::new(note).wrap());
                }
                if found.same > found.alone {
                    let words = format!("Every part of the same shape ({})", found.same);
                    crate::look::tick(ui, &mut solids.same_shape, words);
                }
                let mut given = solids.within.is_some();
                if crate::look::tick(ui, &mut given, "Set how far faces may lie from the mesh").changed() {
                    solids.within = given.then_some(found.within.unwrap_or(0.05));
                }
                match (&mut solids.within, found.within) {
                    (Some(within), _) => {
                        let field = crate::number_field::NumberField::new(within);
                        let response = ui.add(field.speed(0.01).range(0.001..=100.0).max_decimals(4).suffix(" mm"));
                        response.widget_info(|| {
                            egui::WidgetInfo::labeled(egui::WidgetType::DragValue, true, "Distance from the mesh")
                        });
                    }
                    (None, Some(mm)) => {
                        ui.label(format!("Faces are fitted within {} of the mesh.", millimetres(mm)));
                    }
                    (None, None) => {
                        ui.label("The distance is chosen for each mesh.");
                    }
                }
                ui.label(
                    egui::RichText::new("Each part takes the mesh's place in a new part file. The mesh file stays.")
                        .size(theme::text::SMALL)
                        .color(theme::muted()),
                );
                let button = ui.add_enabled(!running, egui::Button::new("Convert"));
                #[cfg(target_arch = "wasm32")]
                crate::web::show_control("Convert to solid", button.rect);
                start = button.clicked() || (accept && !running);
            }
            Some((_, Err(why))) => {
                ui.add(egui::Label::new(why).wrap());
            }
            None => {}
        }
        let close = ui.button("Cancel").clicked();
        if start {
            let wanted = SolidsWanted { chosen: solids.paths.clone(), same_shape: solids.same_shape };
            let within = solids.within;
            match begin(state, &wanted, within, AskedBy::default()) {
                Ok(()) => crate::part_ops::close(state),
                Err(e) => state.note(e, NoteKind::Error),
            }
        } else if close {
            crate::part_ops::close(state);
        }
    });
}

/// Parts being made of meshes, one shape after another.
struct Job {
    asked: AskedBy,
    assembly: DocumentId,
    plan: SolidPlan,
    within: Option<f64>,
    next: usize,
    answer: Option<Receiver<Made>>,
    made: Vec<(usize, Vec<SolidPart>)>,
    failed: Vec<(String, String)>,
    #[cfg(not(target_arch = "wasm32"))]
    interrupt: soliddraft_kernel_api::Interrupt,
    /// False once cancelled, so the worker's job is dropped.
    #[cfg(target_arch = "wasm32")]
    live: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Drop for Job {
    fn drop(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        self.interrupt.stop();
        #[cfg(target_arch = "wasm32")]
        {
            self.live.store(false, std::sync::atomic::Ordering::Release);
            if self.answer.is_some() {
                crate::kernel_worker::abandon_unwanted();
            }
        }
    }
}

fn plan(state: &mut AppState, wanted: &SolidsWanted, within: Option<f64>) -> Result<(DocumentId, SolidPlan), String> {
    if within.is_some_and(|mm| !(mm.is_finite() && mm > 0.0)) {
        return Err("the distance to fit within must be more than zero".into());
    }
    crate::assembly::refresh(state);
    let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
    let plan = s.doc.plan_solids(wanted).map_err(|e| for_user(&e.to_string()))?;
    Ok((s.doc.id(), plan))
}

/// Starts converting what `wanted` names. The window shows how far it is, and changes the
/// assembly once every part is made. `asked` hears how it ended.
pub(crate) fn begin(
    state: &mut AppState,
    wanted: &SolidsWanted,
    within: Option<f64>,
    asked: AskedBy,
) -> Result<(), String> {
    if state.assembly.solids.job.is_some() {
        return Err("wait for the parts being converted, or cancel them".into());
    }
    let (assembly, plan) = plan(state, wanted, within)?;
    state.assembly.solids.result = None;
    state.assembly.solids.answer = None;
    state.assembly.solids.job = Some(Job {
        asked,
        assembly,
        plan,
        within,
        next: 0,
        answer: None,
        made: Vec::new(),
        failed: Vec::new(),
        #[cfg(not(target_arch = "wasm32"))]
        interrupt: Default::default(),
        #[cfg(target_arch = "wasm32")]
        live: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),
    });
    Ok(())
}

impl Job {
    /// Takes an answer that has come and asks for the next shape. True while shapes are left.
    fn advance(&mut self, ctx: &egui::Context, kernel: &std::sync::Arc<dyn soliddraft_kernel_api::Kernel>) -> bool {
        if let Some(answer) = &self.answer {
            let made = match answer.try_recv() {
                Err(TryRecvError::Empty) => return true,
                Ok(made) => made,
                Err(TryRecvError::Disconnected) => Err("The conversion stopped unexpectedly.".into()),
            };
            self.answer = None;
            self.take(made);
        }
        if self.next >= self.plan.shapes.len() {
            return false;
        }
        let (send, answer) = channel();
        self.answer = Some(answer);
        self.ask(ctx, kernel.clone(), send);
        true
    }

    fn take(&mut self, made: Made) {
        match made {
            Ok(parts) => self.made.push((self.next, parts)),
            Err(why) => {
                let looks = &self.plan.shapes[self.next].looks;
                self.failed.extend(looks.iter().map(|look| (look.name.clone(), for_user(&why))));
            }
        }
        self.next += 1;
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn ask(
        &mut self,
        ctx: &egui::Context,
        kernel: std::sync::Arc<dyn soliddraft_kernel_api::Kernel>,
        send: std::sync::mpsc::Sender<Made>,
    ) {
        let shape = &self.plan.shapes[self.next];
        let (mesh, job) = (shape.mesh.clone(), shape.job(self.within));
        let (stop, repaint) = (self.interrupt.clone(), ctx.clone());
        // Without a thread the answer never comes, and the shape is said to have failed.
        let _ = std::thread::Builder::new().name("to-solid".into()).spawn(move || {
            let _ = send.send(stop.run(|| solids_from_mesh(&kernel, &mesh, &job)));
            repaint.request_repaint();
        });
    }

    #[cfg(target_arch = "wasm32")]
    fn ask(
        &mut self,
        ctx: &egui::Context,
        kernel: std::sync::Arc<dyn soliddraft_kernel_api::Kernel>,
        send: std::sync::mpsc::Sender<Made>,
    ) {
        let shape = &self.plan.shapes[self.next];
        let job = shape.job(self.within);
        let sent = crate::kernel_worker::Job::MeshSolid { parts: job.clone() };
        let live = self.live.clone();
        let wanted = move || live.load(std::sync::atomic::Ordering::Acquire);
        let answered = send.clone();
        let asked = crate::kernel_worker::submit(
            shape.mesh.encode(soliddraft_assembly::reference_mesh::MADE_BY),
            &sent,
            kernel.clone(),
            ctx,
            wanted,
            move |answer| {
                let made = answer.and_then(|parts| serde_json::from_value(parts).map_err(|e| e.to_string()));
                let _ = answered.send(made);
            },
        );
        // Without a worker the page makes the parts itself.
        if asked.is_err() {
            let _ = send.send(solids_from_mesh(&kernel, &shape.mesh, &job));
        }
    }
}

/// Puts what was made in the assembly, as one undo step. A `page` has no folder to write in.
fn finish(
    state: &mut AppState,
    plan: &SolidPlan,
    made: Vec<(usize, Vec<SolidPart>)>,
    failed: Vec<(String, String)>,
    page: bool,
) -> Result<Outcome, String> {
    if made.is_empty() {
        let why: Vec<String> = failed.iter().map(|(name, why)| format!("{name}: {why}")).collect();
        return Err(format!("Nothing was converted. {}", why.join(" ")));
    }
    crate::assembly::refresh(state);
    let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
    let done = s.doc.place_solids(plan, made, !page).map_err(|e| for_user(&e.to_string()))?;
    s.doc.finish_loading();
    let notes = plan.notes.clone();
    if page {
        // There is no folder yet: the assembly's next save writes them with it.
        let named = |path: &std::path::Path| path.file_name().map(|n| n.to_string_lossy().into_owned());
        let files: Vec<(String, Vec<u8>)> =
            done.files.iter().filter_map(|(path, bytes)| Some((named(path)?, bytes.clone()))).collect();
        crate::assembly::members::hold_new(state, &files);
    }
    crate::assembly::refresh(state);
    Ok(Outcome {
        parts: done.parts,
        occurrences: done.occurrences,
        failed,
        unresolved: done.unresolved,
        notes,
        files: done.files.into_iter().map(|(path, _)| path).collect(),
    })
}

/// Converts what `wanted` names before returning, for a tool call.
pub(crate) fn run(state: &mut AppState, wanted: &SolidsWanted, within: Option<f64>) -> Result<Outcome, String> {
    let (_, plan) = plan(state, wanted, within)?;
    let kernel = state.doc.kernel().clone();
    let (mut made, mut failed) = (Vec::new(), Vec::new());
    for (index, shape) in plan.shapes.iter().enumerate() {
        match solids_from_mesh(&kernel, &shape.mesh, &shape.job(within)) {
            Ok(parts) => made.push((index, parts)),
            Err(why) => failed.extend(shape.looks.iter().map(|look| (look.name.clone(), for_user(&why)))),
        }
    }
    let page = crate::assembly::members::no_folder(state);
    finish(state, &plan, made, failed, page)
}

/// Draws the progress of a conversion and, once it is done, what it gave.
pub(crate) fn window(ctx: &egui::Context, state: &mut AppState) {
    progress(ctx, state);
    report(ctx, state);
}

fn progress(ctx: &egui::Context, state: &mut AppState) {
    if let Some(job) = &state.assembly.solids.job {
        let total = job.plan.shapes.len();
        let look = job.plan.shapes.get(job.next).and_then(|s| s.looks.first());
        let words = crate::step_assembly::progress(job.next, total, look.map_or("", |look| look.name.as_str()));
        let mut open = true;
        let mut cancel = false;
        egui::Window::new("Converting to solid").collapsible(false).in_middle(ctx).open(&mut open).show(ctx, |ui| {
            ui.label(words);
            let button = ui.button("Cancel");
            #[cfg(target_arch = "wasm32")]
            crate::web::show_control("Cancel conversion", button.rect);
            cancel = button.clicked();
        });
        ctx.request_repaint();
        if cancel || !open {
            return stop(state);
        }
    }
    poll(state);
}

/// Ends the work for the user, who has seen enough of it.
fn stop(state: &mut AppState) {
    if let Some(job) = state.assembly.solids.job.take() {
        ended(state, &job.asked, Err(("Cancelled: the meshes are as they were".into(), NoteKind::Info)));
    }
}

/// Stops a conversion whose answer the assistant no longer waits for.
pub(crate) fn stop_for_assistant(state: &mut AppState) {
    if state.assembly.solids.job.as_ref().is_some_and(|job| job.asked.waits) {
        stop(state);
    }
    state.assembly.solids.answer = None;
}

/// Takes the parts that are made, asks for the next, and puts them all in place after the last.
/// The window asks each frame, and so does a waiting call of the assistant.
pub(crate) fn poll(state: &mut AppState) {
    let Some(mut job) = state.assembly.solids.job.take() else { return };
    if state.assembly.session.as_ref().is_none_or(|s| s.doc.id() != job.assembly) {
        let why = "The conversion stopped: its assembly is no longer open";
        return ended(state, &job.asked, Err((why.into(), NoteKind::Refused)));
    }
    let ctx = state.script.ctx.clone();
    if job.advance(&ctx, state.doc.kernel()) {
        state.assembly.solids.job = Some(job);
        return;
    }
    let (made, failed) = (std::mem::take(&mut job.made), std::mem::take(&mut job.failed));
    let page = crate::assembly::members::no_folder(state);
    let done = finish(state, &job.plan, made, failed, page);
    ended(state, &job.asked, done.map_err(|why| (why, NoteKind::Error)));
}

/// Says how a conversion ended: to the user, on the card that asked for it, and to the assistant,
/// in the answer it waits for or with the next message.
fn ended(state: &mut AppState, asked: &AskedBy, done: Result<Outcome, (String, NoteKind)>) {
    let (said, kind) = match &done {
        Ok(outcome) => {
            let whole = outcome.failed.is_empty() && outcome.unresolved.is_empty();
            (outcome.said(), if whole { NoteKind::Ok } else { NoteKind::Info })
        }
        Err((why, kind)) => (why.clone(), *kind),
    };
    state.note(said.clone(), kind);
    if let Some(card) = &asked.card {
        let mut stands = if done.is_ok() { "applied" } else { "not applied, and still waits for the user" };
        if done.is_ok() && state.chat.book.applied_by_app(&mut state.doc, card).is_err() {
            stands = "done, though its card could not be marked";
        }
        if !asked.waits {
            state.chat.ended_cards.push(format!("{card} is {stands}. {said}"));
        }
    }
    if asked.waits {
        state.assembly.solids.answer = Some(match &done {
            Ok(outcome) => {
                let mut answer = outcome.answer();
                answer["assembly"] = crate::assembly::tools::summary(state).unwrap_or_default();
                ToolOutput::json(&answer)
            }
            Err((why, _)) => ToolOutput::error(why.clone()),
        });
    }
    if let Ok(outcome) = done {
        state.assembly.solids.result = Some(outcome);
    }
}

/// What a conversion gave, part by part, until it is closed.
fn report(ctx: &egui::Context, state: &mut AppState) {
    let Some(outcome) = &state.assembly.solids.result else { return };
    let mut open = true;
    let mut close = false;
    egui::Window::new("Converted to solid").collapsible(false).in_middle(ctx).open(&mut open).show(ctx, |ui| {
        ui.set_max_width(460.0);
        egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
            // Parts of one shape differ in name only, so what came out is said once.
            let mut said: HashSet<Vec<String>> = HashSet::new();
            for part in &outcome.parts {
                ui.strong(&part.name);
                let lines = part.lines();
                if !said.insert(lines.clone()) {
                    ui.label("The same as the part above with this shape.");
                    continue;
                }
                for line in &lines {
                    ui.add(egui::Label::new(line).wrap());
                }
                ui.add_space(6.0);
            }
            if !outcome.failed.is_empty() {
                ui.strong("Stayed as meshes");
                for (name, why) in &outcome.failed {
                    ui.add(egui::Label::new(format!("{name}: {why}")).wrap());
                }
            }
            if !outcome.unresolved.is_empty() {
                ui.add(egui::Label::new(format!("These mates need fixing: {}.", outcome.unresolved.join(", "))).wrap());
            }
            for note in &outcome.notes {
                ui.add(egui::Label::new(note).wrap());
            }
        });
        let button = ui.button("Close");
        #[cfg(target_arch = "wasm32")]
        crate::web::show_control("Close conversion report", button.rect);
        close = button.clicked();
    });
    if close || !open {
        state.assembly.solids.result = None;
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use egui::accesskit::Role;
    use egui_kittest::{Harness, kittest::Queryable};

    /// On a page the new files are held, not written, and undo and redo change the held files with
    /// the step: a sub-assembly left at the other revision would show as changed and be packed.
    #[test]
    fn undo_puts_back_the_files_a_page_holds() {
        let dir = std::env::temp_dir().join(format!("soliddraft-to-solid-page-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let scene = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../ci/fixtures/scene-import/sand3d-washer/washer.usda");
        let mut state = AppState::new(crate::startup::new_document());
        let input = serde_json::json!({ "path": scene, "out": dir.join("washer.dwasm") });
        crate::scene_import::run(&mut state, &input).unwrap();
        let read = || -> Vec<(String, Vec<u8>)> {
            let files = std::fs::read_dir(dir.join("washer.parts")).unwrap().map(|f| f.unwrap().path());
            let mut files: Vec<_> = files
                .map(|f| (f.file_name().unwrap().to_string_lossy().into_owned(), std::fs::read(&f).unwrap()))
                .collect();
            files.sort();
            files
        };
        let uploaded = read();
        crate::assembly::hold_all(&mut state, &uploaded);
        let held = |state: &AppState| -> std::collections::BTreeMap<_, _> {
            state.assembly.held.iter().map(|d| (d.path.clone().unwrap(), d.revision.clone())).collect()
        };
        let before = held(&state);
        let session = state.assembly.session.as_ref().unwrap();
        let chosen = session.components().iter().map(|row| session.doc.table().path(*row)).collect();
        let (_, plan) = plan(&mut state, &SolidsWanted { chosen, same_shape: false }, None).unwrap();
        let kernel = state.doc.kernel().clone();
        let ring = plan.shapes.iter().position(|s| s.looks[0].name == "ring").unwrap();
        let made = solids_from_mesh(&kernel, &plan.shapes[ring].mesh, &plan.shapes[ring].job(None)).unwrap();
        finish(&mut state, &plan, vec![(ring, made)], Vec::new(), true).unwrap();
        let after = held(&state);
        assert_eq!(after.len(), before.len() + 1);
        assert!(after.contains_key(std::path::Path::new("ring.dwprt")));
        let changed = |name: &str| before[std::path::Path::new(name)] != after[std::path::Path::new(name)];
        assert!(changed("door.dwasm") && changed("Geometry.dwasm") && !changed("drum.dwasm"));

        assert_eq!(crate::assembly::step(&mut state, true).as_deref(), Some("Convert to solid"));
        assert_eq!(held(&state), before);
        assert_eq!(crate::assembly::step(&mut state, false).as_deref(), Some("Convert to solid"));
        assert_eq!(held(&state), after);
        assert_eq!(read(), uploaded, "a page writes no file");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// An open washer scene, with groups or flat, for a test of its own folder.
    fn washer(name: &str, file: &str) -> (std::path::PathBuf, AppState) {
        let dir = std::env::temp_dir().join(format!("soliddraft-to-solid-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let folder =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ci/fixtures/scene-import/sand3d-washer");
        let mut state = AppState::new(crate::startup::new_document());
        let input = serde_json::json!({ "path": folder.join(file), "out": dir.join("washer.dwasm") });
        crate::scene_import::run(&mut state, &input).unwrap();
        (dir, state)
    }

    /// The panel takes what is chosen each time that changes, also when the first choice stays in
    /// it, and leaves a mesh inside a chosen sub-assembly alone without looking for it again.
    #[test]
    fn the_panel_follows_every_change_of_the_choice() {
        let (dir, mut state) = washer("panel", "washer.usda");
        let session = state.assembly.session.as_mut().unwrap();
        let table = session.doc.table();
        let inside = (1..table.len() as u32).map(soliddraft_assembly::OccurrenceIndex);
        let mesh = inside.map(|row| table.path(row)).find(|path| path.steps().len() > 1).unwrap();
        let group = OccurrencePath::root().child(mesh.steps()[0]);
        let tops: Vec<OccurrencePath> = session.components().iter().map(|row| session.doc.table().path(*row)).collect();
        session.chosen = vec![group];
        opened(&mut state, Some(mesh.clone()));
        let mut ready = false;
        let draw = move |ui: &mut egui::Ui, state: &mut AppState| {
            if std::mem::replace(&mut ready, true) {
                panel(ui, state);
            } else {
                // The fonts are there from the next frame.
                theme::install(ui.ctx(), theme::Mode::Light);
            }
        };
        let mut app = Harness::builder().with_size(egui::vec2(400.0, 600.0)).build_ui_state(draw, state);
        app.run_steps(2);
        // A second look would put the real count back.
        let found = app.state_mut().assembly.solids.found.as_mut().unwrap().1.as_mut().unwrap();
        found.alone = 99;
        app.run_steps(3);
        let solids = &app.state().assembly.solids;
        assert_eq!(solids.paths, [mesh]);
        assert_eq!(solids.found.as_ref().unwrap().1.as_ref().unwrap().alone, 99);

        for chosen in [&tops[..1], &tops[..]] {
            app.state_mut().assembly.session.as_mut().unwrap().chosen = chosen.to_vec();
            app.run_steps(2);
            assert_eq!(app.state().assembly.solids.paths.len(), chosen.len());
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The assistant's card stays open while its parts are made. A cancel leaves it to apply
    /// again, the end marks it applied, and the assistant hears either. A call that waits gets
    /// the end as its answer.
    #[test]
    fn a_card_is_applied_when_the_parts_are_in_place() {
        use crate::command_tools::ProposalStatus;
        use crate::part_ops::tools::{apply_proposal, propose, start_for_assistant};
        let (dir, mut state) = washer("card", "washer.usda");
        let session = state.assembly.session.as_ref().unwrap();
        let table = session.doc.table();
        let mut rows = (1..table.len() as u32).map(soliddraft_assembly::OccurrenceIndex);
        let ring = table.path(rows.find(|row| session.doc.tree_label(*row) == "ring").unwrap());
        let input = serde_json::json!({ "action": "to_solid", "paths": [ring.to_string()] });
        let caller = soliddraft_assistant::Caller::Assistant { prompt: "p".into(), model: "m".into() };
        let card = propose(&mut state, "assembly_parts", &input, &caller).unwrap().unwrap();
        let card = card["proposal_id"].as_str().unwrap().to_owned();
        let status = |state: &AppState| state.proposal_status(&card).unwrap();

        assert_eq!(apply_proposal(&mut state, &card), Ok(None));
        assert_eq!(status(&state), ProposalStatus::Pending, "the work has only started");
        stop(&mut state);
        assert_eq!(status(&state), ProposalStatus::Pending);
        let told = std::mem::take(&mut state.chat.ended_cards);
        assert!(told[0].contains("not applied") && told[0].contains("Cancelled"), "{told:?}");

        state.chat.book.auto_apply = true;
        start_for_assistant(&mut state, "assembly_parts", &input, &caller).unwrap().unwrap();
        stop(&mut state);
        let answer = state.assembly.solids.answer.take().unwrap();
        assert!(answer.is_error && answer.content.contains("Cancelled"), "{answer:?}");
        state.chat.book.auto_apply = false;

        assert_eq!(apply_proposal(&mut state, &card), Ok(None));
        while state.assembly.solids.job.is_some() {
            poll(&mut state);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(matches!(status(&state), ProposalStatus::Applied { .. }));
        assert!(
            state.chat.ended_cards[0].contains("is applied. Converted ring to a solid"),
            "{:?}",
            state.chat.ended_cards
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Cancel while a part is being made stops the work and leaves the assembly as it was, and
    /// so does opening another assembly.
    #[test]
    fn cancel_stops_the_work_and_changes_nothing() {
        let dir = std::env::temp_dir().join(format!("soliddraft-to-solid-cancel-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let scene = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../ci/fixtures/scene-import/sand3d-washer/washer.glb");
        let mut state = AppState::new(crate::startup::new_document());
        let input = serde_json::json!({ "path": scene, "out": dir.join("washer.dwasm") });
        crate::scene_import::run(&mut state, &input).unwrap();
        let session = state.assembly.session.as_ref().unwrap();
        let chosen: Vec<OccurrencePath> =
            session.components().iter().map(|row| session.doc.table().path(*row)).collect();
        let revision = session.doc.revision();
        // The work under way is one that never ends by itself.
        let hold = |state: &mut AppState| {
            begin(state, &SolidsWanted { chosen: chosen.clone(), same_shape: false }, None, AskedBy::default())
                .unwrap();
            let (send, answer) = channel();
            let job = state.assembly.solids.job.as_mut().unwrap();
            assert_eq!(job.plan.shapes.len(), 7);
            job.answer = Some(answer);
            (send, job.interrupt.clone())
        };
        let (_send, interrupt) = hold(&mut state);
        assert!(
            begin(&mut state, &SolidsWanted::default(), None, AskedBy::default()).is_err(),
            "one conversion at a time"
        );
        let mut app = Harness::builder()
            .with_size(egui::vec2(900.0, 600.0))
            .build_ui_state(|ui, state| window(ui.ctx(), state), state);
        app.run_steps(3);
        assert!(!interrupt.stopped() && app.query_by_label("Part 1 of 7: cabinet").is_some());
        app.get_by_role_and_label(Role::Button, "Cancel").click();
        app.run_steps(2);
        assert!(interrupt.stopped() && app.state().assembly.solids.job.is_none());
        let now = app.state().assembly.session.as_ref().unwrap();
        assert_eq!((now.doc.revision(), now.doc.undo_depth()), (revision, 0));

        let (_send, interrupt) = hold(app.state_mut());
        let converted = app.state().assembly.session.as_ref().unwrap().instance;
        let input = serde_json::json!({ "path": scene, "out": dir.join("other.dwasm") });
        crate::scene_import::run(app.state_mut(), &input).unwrap();
        app.run_steps(2);
        assert!(!interrupt.stopped() && app.state().assembly.solids.job.is_none(), "it goes on in its own tab");
        crate::tabs::close(app.state_mut(), converted);
        assert!(interrupt.stopped());
        std::fs::remove_dir_all(dir).unwrap();
    }
}

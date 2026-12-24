//! Cuts and hole series in the window and for agents. The operations are
//! `soliddraft-assembly`'s (see `docs/assemblies.md`); this module holds the commands,
//! the panel and the tools, which all make a cut through [`make`].

pub(crate) mod panel;
pub(crate) mod registry;
pub(crate) mod tools;

use soliddraft_assembly::{CutPartState, CutScope, NewCut, OccurrencePath, PartsWrite, SharedParts};

use crate::state::{AppState, NoteKind};

pub use panel::Draft;

/// Which of the two the panel makes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CutTool {
    /// A hole series.
    Holes,
    /// A plain cut.
    Cut,
}

/// What the panel, the ribbon and the tree ask for.
#[derive(Clone, Debug, PartialEq)]
pub enum CutAction {
    /// Opens the panel for a new one, or closes it when it shows that already.
    Open(CutTool),
    /// Opens the panel on a cut already made.
    Edit(u32),
    Close,
    /// A click in the view while the panel is open: the part under it, and the ray.
    Pick(OccurrencePath, [f64; 3], [f64; 3]),
    /// Makes or changes the cut as the panel says.
    Apply,
    Delete(u32),
    /// Leaves a cut out of the active configuration, or puts it back.
    Suppress(u32, bool),
    /// Writes a hole series into its parts, or writes it again where they are now.
    Write(u32),
}

pub fn apply(state: &mut AppState, action: CutAction) {
    match action {
        CutAction::Open(tool) => panel::open(state, tool),
        CutAction::Edit(id) => panel::edit(state, id),
        CutAction::Close => close(state),
        CutAction::Pick(path, origin, dir) => panel::pick(state, &path, origin.into(), dir.into()),
        CutAction::Apply => panel::apply(state),
        CutAction::Delete(id) => {
            let done = change(state, |doc| doc.delete_cut(id));
            close(state);
            said(state, done, "Deleted the cut");
        }
        CutAction::Suppress(id, suppressed) => {
            let done = change(state, |doc| doc.set_cut_suppressed(id, suppressed));
            let words = if suppressed { "Suppressed the cut here" } else { "Unsuppressed the cut here" };
            said(state, done, words);
        }
        CutAction::Write(id) => match write(state, id, SharedParts::default()) {
            Ok(done) => state.note(written_words(&done), NoteKind::Ok),
            Err(e) => state.note(e, NoteKind::Error),
        },
    }
}

fn said(state: &mut AppState, done: Result<(), String>, words: &str) {
    match done {
        Ok(()) => state.note(words, NoteKind::Ok),
        Err(e) => state.note(e, NoteKind::Error),
    }
}

fn close(state: &mut AppState) {
    state.assembly.cuts = Draft::default();
    state.options_details = false;
}

fn change(
    state: &mut AppState,
    change: impl FnOnce(&mut soliddraft_assembly::AssemblyDocument) -> Result<(), soliddraft_assembly::EditError>,
) -> Result<(), String> {
    crate::assembly::refresh(state);
    let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
    change(&mut s.doc).map_err(crate::part_ops::refusal_words)?;
    s.doc.finish_loading();
    Ok(())
}

/// A part's outcome with its problem as people read it.
pub(crate) fn spoken(state: &CutPartState) -> CutPartState {
    let mut state = state.clone();
    state.problem = state.problem.map(|why| crate::geometry_message::for_user(&why));
    state
}

/// What a written series says.
pub(crate) fn written_words(done: &PartsWrite) -> String {
    let n = done.files.len();
    let said = format!("Wrote the holes into {n} part file{}", if n == 1 { "" } else { "s" });
    crate::assembly::with_notes(said, &done.notes)
}

/// Writes series `id` into its parts, unless one of them is open in the part tab, whose
/// own save would take the holes out again.
pub(crate) fn write(state: &mut AppState, id: u32, shared: SharedParts) -> Result<PartsWrite, String> {
    // A page has no part files to write.
    if cfg!(target_arch = "wasm32") {
        return Err("writing holes into part files in the browser: Coming soon".into());
    }
    crate::assembly::refresh(state);
    let open = state.doc.model().id();
    let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
    let plan = s.doc.plan_holes_write(id).map_err(crate::part_ops::refusal_words)?;
    for part in &plan.parts {
        if soliddraft_document::identify_file(&part.file).is_ok_and(|i| i.id == open) {
            let name = part.file.file_name().unwrap_or_default().to_string_lossy();
            return Err(format!("{name} is open in the part tab; close it there first"));
        }
    }
    let done = s.doc.write_holes(id, shared).map_err(crate::part_ops::refusal_words)?;
    s.doc.finish_loading();
    Ok(done)
}

/// A cut to make or change, and where its result goes.
pub(crate) struct Request {
    /// The cut to change; a new one when unset.
    pub id: Option<u32>,
    pub cut: NewCut,
    /// Which configurations a new cut is in.
    pub scope: CutScope,
    /// Writes a hole series into the part files.
    pub into_parts: bool,
    pub shared: SharedParts,
}

/// How a cut came out.
pub(crate) struct Made {
    pub id: u32,
    pub written: Option<PartsWrite>,
    /// Why holes asked into the parts stayed in the assembly.
    pub kept: Option<String>,
    /// The parts that got nothing, by name, and why.
    pub problems: Vec<(String, String)>,
}

pub(crate) fn make(state: &mut AppState, request: Request) -> Result<Made, String> {
    crate::assembly::refresh(state);
    let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
    s.doc.finish_loading();
    let id = match request.id {
        Some(id) => s.doc.edit_cut(id, request.cut).map(|()| id),
        None => s.doc.add_cut(request.cut, request.scope),
    }
    .map_err(crate::part_ops::refusal_words)?;
    s.doc.finish_loading();
    let (mut written, mut kept) = (None, None);
    if request.into_parts {
        match write(state, id, request.shared) {
            Ok(done) => written = Some(done),
            Err(why) => kept = Some(why),
        }
    }
    let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
    let states = s.doc.cut_states().iter().filter(|c| c.cut == id);
    let problems = states.filter_map(|c| Some((c.label.clone(), spoken(c).problem?))).collect();
    Ok(Made { id, written, kept, problems })
}

impl Made {
    /// What the window says of it, and how.
    pub(crate) fn words(&self) -> (String, NoteKind) {
        let mut said = self.written.as_ref().map_or_else(|| "Made the cut".to_owned(), written_words);
        let mut kind = NoteKind::Ok;
        if let Some(why) = &self.kept {
            said = format!("{said}. The holes stay in this assembly: {why}");
            kind = NoteKind::Info;
        }
        for (part, why) in &self.problems {
            said = format!("{said}. {part}: {why}");
            kind = NoteKind::Info;
        }
        (said, kind)
    }
}

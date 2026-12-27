//! Cuts and hole series in the window and for agents. The operations are
//! `soliddraft-assembly`'s (see `docs/assemblies.md`); this module holds the commands,
//! the panel and the tools, which all make a cut through [`make`].

pub(crate) mod panel;
pub(crate) mod registry;
pub(crate) mod tools;

use soliddraft_assembly::{
    AssemblyDocument, CutInto, CutPartState, CutScope, NewCut, OccurrencePath, PartsWrite, SharedParts,
};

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
            let words = if suppressed { "Suppressed the cut here" } else { "Unsuppressed the cut here" };
            let mut files = PartsWrite::default();
            let done = change(state, |doc| {
                files = doc.set_cut_suppressed(id, suppressed)?;
                Ok(())
            });
            said(state, done, &with_files(words, &files));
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

fn part_files(n: usize) -> String {
    format!("{n} part file{}", if n == 1 { "" } else { "s" })
}

/// What a written series says.
pub(crate) fn written_words(done: &PartsWrite) -> String {
    let said = if done.files.is_empty() {
        "The part files hold the holes already".to_owned()
    } else {
        format!("Wrote the holes into {}", part_files(done.files.len()))
    };
    crate::assembly::with_notes(said, &done.notes)
}

/// `words` and the part files an edit of the holes in them saved.
fn with_files(words: &str, done: &PartsWrite) -> String {
    let said = match done.files.len() {
        0 => words.to_owned(),
        n => format!("{words} and saved {}", part_files(n)),
    };
    crate::assembly::with_notes(said, &done.notes)
}

/// Why holes cannot go into part files in this window, when they cannot.
fn no_files() -> Option<String> {
    // A page has no part files to write.
    cfg!(target_arch = "wasm32")
        .then(|| "The browser has no part files to change, so keep the holes in this assembly.".into())
}

/// Writes series `id` into its parts.
pub(crate) fn write(state: &mut AppState, id: u32, shared: SharedParts) -> Result<PartsWrite, String> {
    if let Some(why) = no_files() {
        return Err(why);
    }
    crate::assembly::refresh(state);
    let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
    let done = s.doc.write_holes(id, shared).map_err(crate::part_ops::refusal_words)?;
    s.doc.finish_loading();
    Ok(done)
}

/// Whether cut `id` takes anything from any part. A cut with no part to show for it, as one
/// suppressed here, is not judged.
fn cuts_something(states: &[CutPartState], id: u32) -> bool {
    let mut own = states.iter().filter(|c| c.cut == id).peekable();
    own.peek().is_none() || own.any(|c| c.role.is_some())
}

/// Why cut `id` would take nothing: each reason once, with the parts it holds for.
fn nothing_cut(states: &[CutPartState], id: u32) -> String {
    let mut reasons: Vec<(String, Vec<&str>)> = Vec::new();
    for state in states.iter().filter(|c| c.cut == id) {
        let why = spoken(state).problem.unwrap_or_else(|| "it does not reach the part".into());
        match reasons.iter_mut().find(|(said, _)| *said == why) {
            Some((_, parts)) => parts.push(&state.label),
            None => reasons.push((why, vec![&state.label])),
        }
    }
    let said = reasons.iter().map(|(why, parts)| format!("{}: {why}", parts.join(", "))).collect::<Vec<_>>();
    format!("Nothing was cut. {}", said.join(" "))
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
    /// Hidden parts it reaches that were not asked for.
    pub hidden: Vec<OccurrencePath>,
}

/// How a cut came out.
pub(crate) struct Made {
    pub id: u32,
    /// The holes went into the part files.
    pub into_parts: bool,
    /// The part files saved with it.
    pub files: PartsWrite,
    /// Why holes asked into the parts stayed in the assembly.
    pub kept: Option<String>,
    /// The parts that got nothing, by name, and why.
    pub problems: Vec<(String, String)>,
}

/// Makes or changes a cut, with the part files when its holes go into them: one undo step. A
/// new series that cannot be written stays in the assembly, and says why.
pub(crate) fn make(state: &mut AppState, request: Request) -> Result<Made, String> {
    crate::assembly::refresh(state);
    let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
    s.doc.finish_loading();
    let Request { id, cut, scope, into_parts, shared, .. } = request;
    let written = id.and_then(|id| s.doc.assembly().cut(id)).is_some_and(|c| c.written.is_some());
    // A new cut has to cut something, and so has a changed one that did.
    let had = id.is_none_or(|id| cuts_something(s.doc.cut_states(), id));
    let mut kept = no_files().filter(|_| into_parts);
    let edit = |doc: &mut AssemblyDocument| {
        let mut done = None;
        if into_parts && kept.is_none() {
            match doc.put_cut(id, cut.clone(), scope, CutInto::Parts(shared)) {
                Ok(made) => done = Some(made),
                Err(why) => kept = Some(crate::part_ops::refusal_words(why)),
            }
        }
        match (done, &kept) {
            (Some(done), _) => Ok(done),
            // Its holes are in the part files as they were; taking them out is not what was asked.
            (None, Some(why)) if written => Err(why.clone()),
            (None, _) => doc.put_cut(id, cut, scope, CutInto::Assembly).map_err(crate::part_ops::refusal_words),
        }
    };
    let (id, files) = s.doc.try_step(edit, |doc, (id, _)| {
        doc.finish_loading();
        let states = doc.cut_states();
        match had && !cuts_something(states, *id) {
            true => Err(nothing_cut(states, *id)),
            false => Ok(()),
        }
    })?;
    s.doc.finish_loading();
    let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
    let states = s.doc.cut_states().iter().filter(|c| c.cut == id);
    let problems = states.filter_map(|c| Some((c.label.clone(), spoken(c).problem?))).collect();
    Ok(Made { id, into_parts: into_parts && kept.is_none(), files, kept, problems })
}

impl Made {
    /// What the window says of it, and how.
    pub(crate) fn words(&self) -> (String, NoteKind) {
        let mut said =
            if self.into_parts { written_words(&self.files) } else { with_files("Made the cut", &self.files) };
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

//! What on screen is older than the document it shows, and how it is brought up to date.
//!
//! A view, a list of results and a written file are each made from a document as it was at one
//! moment. When that document moves on, or one it is made from does, they are behind: a part,
//! then the assembly that places it, then the drawing of that assembly and the checks run on
//! it. [`notice`] is the one rule that says so for all of them, [`banner`] draws what it says,
//! and [`bring`] is what its button does. It brings along whatever lies between, so one click is
//! enough wherever the change was made. A refusal is said in the banner, where the button is.

pub mod banner;

use crate::app::{BodyAction, EditorAction};
use crate::assembly::AssemblySession;
use crate::document::FeatureStatus;
use crate::drawing::{DrawingAction, LinkState};
use crate::geometry_message::for_user;
use crate::state::{AppAction, AppState, NoteKind};
use banner::{Notice, Tone};
use soliddraft_assembly::{BomView, Flags, Freshness, LoadState, OccurrenceIndex, OccurrencePath};
use soliddraft_document::{ContentHash, DocumentId};
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::time::Duration;
use web_time::Instant;

/// Something on screen that is made from a document.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shown {
    Part,
    /// The assembly's view, exploded or not, and wherever its motion has the parts.
    Assembly,
    Drawing,
    /// The interference or clearance check's results.
    Interference,
    Holes,
    /// The clashes found in the motion.
    Motion,
    Mass,
    Bill,
    PartCheck,
    PrintCheck,
}

impl Shown {
    /// Whether it shows the open assembly, and so its parts as the assembly has them.
    fn is_of_assembly(self, state: &AppState) -> bool {
        match self {
            Shown::Part | Shown::PartCheck | Shown::PrintCheck => false,
            Shown::Drawing => draws_open_assembly(state),
            _ => true,
        }
    }
}

/// How long the last update or load may have taken for the next to be done unasked.
const QUICK: Duration = Duration::from_secs(1);
/// How long the banner says what was updated.
const SAID_FOR: Duration = Duration::from_secs(12);
/// How long a document asked for may take to begin to open.
const OPENS_WITHIN: Duration = Duration::from_secs(3);

pub(crate) fn is_quick(took: Option<Duration>) -> bool {
    took.is_some_and(|took| took < QUICK)
}

/// What the banners remember between frames.
#[derive(Default)]
pub struct State {
    /// Why the last press of a banner's button changed nothing. It stands until one of the
    /// documents changes.
    refused: Option<(Shown, Basis, String)>,
    updated: Option<Updated>,
    /// The files written from an older state, and those being written, each with what it has the
    /// old shape of if it has.
    written: Vec<Written>,
    writing: Vec<(PathBuf, Option<Written>)>,
    /// The drawing waits for its assembly to open.
    waiting: Option<Instant>,
    /// The part edited since the assembly last looked at it.
    edited: Option<DocumentId>,
    /// The drawing and the assembly's revision it was last seen beside.
    beside: Option<(DocumentId, ContentHash)>,
    /// The drawn assembly changed since.
    redraw: bool,
    /// The update under way was not asked for, so it leaves the user's files alone.
    by_itself: bool,
}

/// The documents as they are now.
#[derive(Clone, Debug, PartialEq)]
struct Basis {
    part: (u64, bool),
    assembly: Option<(ContentHash, bool)>,
    drawing: Option<u64>,
}

impl Basis {
    fn of(state: &AppState) -> Basis {
        Basis {
            part: (state.doc.revision(), state.doc.dirty),
            assembly: state.assembly.session.as_ref().map(|s| (s.doc.revision(), s.doc.is_dirty())),
            drawing: state.drawing.session.as_ref().map(|s| s.doc.edits),
        }
    }
}

/// An update that was made, said for a while with its undo.
struct Updated {
    shown: Shown,
    head: String,
    detail: String,
    /// When it was first on screen: one made while another view was shown is still said.
    since: Cell<Option<Instant>>,
}

/// A file written while what it was written from was behind.
struct Written {
    shown: Shown,
    path: PathBuf,
    /// What it has the old shape of.
    of: String,
    again: Again,
}

/// How a file is written again.
#[derive(Clone, Debug)]
pub(crate) enum Again {
    Step,
    Glb,
    Robot,
    Bill(BomView),
    Sheet(soliddraft_drawing::export::Format),
    Picture(crate::renders::Shot),
}

/// The names as a sentence has them.
fn listed(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [a, b] => format!("{a} and {b}"),
        [a, rest @ ..] => format!("{a} and {} others", rest.len()),
    }
}

/// The parts the open assembly shows as they were.
#[derive(Default)]
struct Moved {
    /// Those it places itself, by name.
    own: Vec<String>,
    /// One inside a sub-assembly, with that sub-assembly: its own Update takes it in, and then
    /// this assembly's takes in the sub-assembly.
    inside: Option<(String, OccurrencePath)>,
}

impl Moved {
    /// What changed of those the assembly places itself. `shows` is what has it as it was, up to
    /// the verb: "The assembly shows".
    fn own(&self, shown: Shown, shows: &str) -> Option<Notice> {
        let (have, them) = match self.own.len() {
            0 => return None,
            1 => ("has", "it as it was"),
            _ => ("have", "them as they were"),
        };
        Some(behind(shown, format!("{} {have} changed", listed(&self.own)), format!("{shows} {them}.")))
    }

    /// What changed inside a sub-assembly: that is opened first, for its own update.
    fn inside(&self, s: &AssemblySession, shown: Shown, shows: &str) -> Option<Notice> {
        let (name, holder) = self.inside.as_ref()?;
        let within = s.doc.table().find(holder).map(|r| s.doc.store().get(s.doc.table().definition(r)));
        let within = within.map_or("a sub-assembly", |d| d.label.as_str());
        let detail = format!("{shows} it as it was. It is in {within}: open that, update it and save it.");
        let mut notice = behind(shown, format!("{name} has changed"), detail);
        notice.buttons = vec![("Open", AppAction::OpenSubassembly(shown, holder.clone()))];
        Some(notice)
    }
}

fn moved(s: &AssemblySession) -> Moved {
    let (table, store) = (s.doc.table(), s.doc.store());
    let old = |d: &soliddraft_assembly::Definition| {
        d.state == LoadState::Stale || matches!(d.freshness, Freshness::NewerAvailable { .. })
    };
    let mut moved = Moved::default();
    if !store.iter().any(|(_, d)| old(d)) {
        return moved;
    }
    for r in (1..table.len() as u32).map(OccurrenceIndex) {
        let flags = table.flags(r);
        let def = store.get(table.definition(r));
        if flags.has(Flags::REMOVED) || flags.has(Flags::SUPPRESSED) || !old(def) {
            continue;
        }
        match table.parent(r) {
            Some(holder) if holder != OccurrenceIndex::ROOT => {
                moved.inside.get_or_insert_with(|| (def.label.clone(), table.path(holder)));
            }
            _ if !moved.own.contains(&def.label) => moved.own.push(def.label.clone()),
            _ => {}
        }
    }
    moved
}

fn moved_in(state: &AppState) -> Moved {
    state.assembly.session.as_ref().map(moved).unwrap_or_default()
}

/// Whether the open drawing shows the open assembly.
fn draws_open_assembly(state: &AppState) -> bool {
    let drawn = state.drawing.session.as_ref().map(|d| &d.doc.drawing.model);
    let open = state.assembly.session.as_ref().map(|s| s.doc.id());
    drawn.is_some_and(|m| m.kind == soliddraft_document::DocKind::Assembly && m.id.is_some() && m.id == open)
}

/// What changed below the assembly the drawing shows: such a drawing is up to date with the
/// assembly and is behind all the same.
pub(crate) fn below(state: &AppState) -> Option<String> {
    let s = state.assembly.session.as_ref().filter(|_| draws_open_assembly(state))?;
    let moved = moved(s);
    moved.own(Shown::Drawing, "").or_else(|| moved.inside(s, Shown::Drawing, "")).map(|n| n.head)
}

const UPDATE: &str = "Update";

fn behind(shown: Shown, head: String, detail: String) -> Notice {
    Notice {
        head,
        detail,
        tone: Tone::Behind,
        settling: false,
        buttons: vec![(UPDATE, AppAction::BringUpToDate(shown))],
        close: None,
    }
}

/// What the banner over `shown` says now: that it is behind and what brings it up to date, or
/// for a while what an update did. `None` when it shows its document as it is.
pub fn notice(state: &AppState, shown: Shown) -> Option<Notice> {
    let why = state.behind.refused.as_ref().filter(|(of, at, _)| *of == shown && *at == Basis::of(state));
    let mut notice = match shown {
        Shown::Part => part(state),
        Shown::Assembly => assembly(state),
        Shown::Drawing => drawing(state),
        _ => results(state, shown),
    };
    if let Some((_, _, why)) = why {
        match &mut notice {
            Some(notice) => notice.detail = format!("Not updated: {why}"),
            None => {
                let mut said = behind(shown, "Not updated".into(), why.clone());
                said.buttons.clear();
                return Some(said);
            }
        }
    }
    // The assembly's own rule has the files already, before what lies inside it.
    let files = || written(state, shown).filter(|_| matches!(shown, Shown::Drawing | Shown::Part));
    notice.or_else(files).or_else(|| updated(state, shown))
}

fn part(state: &AppState) -> Option<Notice> {
    let said = state.doc.view_notice()?;
    let (head, detail) = said.split_once(". ").unwrap_or((said.trim_end_matches('.'), ""));
    let mut notice = behind(Shown::Part, head.to_owned(), detail.to_owned() + &so_do_files(state, Shown::Part));
    notice.settling = state.doc.proof_pending();
    // The first that failed is what the others wait for.
    let to_put_right = state.doc.features.iter().find_map(|f| match f.status {
        FeatureStatus::NeedsRepair(_) => Some(("Repair", AppAction::Body(BodyAction::StartRepair(f.id)))),
        FeatureStatus::Error(_) => Some(("Edit feature", AppAction::Editor(EditorAction::EditFeature(f.id)))),
        _ => None,
    });
    let failed = state.doc.proof_state().failed && state.doc.can_undo();
    let undo = failed.then_some(("Undo", AppAction::Undo));
    notice.buttons = if state.feature_edit_open() || notice.settling {
        Vec::new()
    } else {
        to_put_right.or(undo).into_iter().collect()
    };
    Some(notice)
}

fn assembly(state: &AppState) -> Option<Notice> {
    const SHOWS: &str = "The assembly shows";
    let s = state.assembly.session.as_ref()?;
    let moved = moved(s);
    let mut notice = moved.own(Shown::Assembly, SHOWS);
    if let Some(notice) = &mut notice {
        notice.detail.push_str(&so_do_files(state, Shown::Assembly));
    }
    // What was done comes first, as it can be undone for a while.
    notice
        .or_else(|| updated(state, Shown::Assembly))
        .or_else(|| written(state, Shown::Assembly))
        .or_else(|| moved.inside(s, Shown::Assembly, SHOWS))
}

fn drawing(state: &AppState) -> Option<Notice> {
    let s = state.drawing.session.as_ref()?;
    let part = &s.doc.drawing.meta.title;
    if s.link_state() == LinkState::Missing {
        let detail = format!("There is no file at {}. The drawing shows it as it was.", s.doc.drawing.model.path);
        let mut notice = behind(Shown::Drawing, format!("{part} cannot be found"), detail);
        notice.tone = Tone::Wrong;
        notice.buttons = vec![("Repair…", AppAction::Drawing(DrawingAction::ShowRepair { replace: false }))];
        return Some(notice);
    }
    if let Some(guidance) = s.doc.rebuild_guidance() {
        let mut notice = behind(Shown::Drawing, "A view is excluded from updates".into(), guidance.into());
        notice.buttons.clear();
        return Some(notice);
    }
    let shows = format!("The drawing and {part} show");
    let drawn = state.assembly.session.as_ref().filter(|_| draws_open_assembly(state));
    let moved = drawn.map(moved).unwrap_or_default();
    let old = s.doc.is_stale() || matches!(s.link_state(), LinkState::Newer { .. });
    let mut notice = if let Some(own) = moved.own(Shown::Drawing, &shows) {
        own
    } else if old {
        behind(Shown::Drawing, format!("{part} has changed"), "The drawing shows it as it was.".into())
    } else if let Some(did) = drawing_updated(state) {
        return Some(did);
    } else if !s.is_up_to_date() {
        behind(Shown::Drawing, "The drawing is out of date".into(), "Some of its views could not be updated.".into())
    } else {
        return drawn.and_then(|s| moved.inside(s, Shown::Drawing, &shows));
    };
    notice.settling = state.doc.proof_pending() && crate::drawing::part_is_model(state);
    notice.detail.push_str(&so_do_files(state, Shown::Drawing));
    Some(notice)
}

/// What the last update did to the sheet: for a while, and until it is closed while it left
/// something to look at.
fn drawing_updated(state: &AppState) -> Option<Notice> {
    let s = state.drawing.session.as_ref()?;
    let r = s.doc.last_update.as_ref().filter(|r| !r.dismissed)?;
    let refusals: Vec<_> = s.doc.view_refusal_messages().collect();
    let left = !r.changed.is_empty() || !r.dangling.is_empty();
    if !left && refusals.is_empty() && r.at.elapsed() >= SAID_FOR {
        return None;
    }
    let count = |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    let mut did = vec![format!("{} updated", count(r.views, "view", "views"))];
    if !r.changed.is_empty() {
        did.push(format!("{} changed", count(r.changed.len(), "value", "values")));
    }
    if !r.dangling.is_empty() {
        did.push(count(r.dangling.len(), "dimension lost its reference", "dimensions lost their references"));
    }
    let what = if r.change.is_empty() { String::new() } else { format!(": {}", r.change) };
    let mut buttons = Vec::new();
    if left {
        buttons.push(("Review", AppAction::Drawing(DrawingAction::Review)));
    }
    if undoes_update(state, Shown::Drawing) {
        buttons.push(undo_button(Shown::Drawing));
    }
    Some(Notice {
        head: format!("{} changed{what}", s.doc.drawing.meta.title),
        detail: std::iter::once(did.join(" · ")).chain(refusals.iter().cloned()).collect::<Vec<_>>().join("\n"),
        tone: if r.dangling.is_empty() && refusals.is_empty() { Tone::Updated } else { Tone::Wrong },
        settling: false,
        buttons,
        close: Some(AppAction::Drawing(DrawingAction::DismissBanner)),
    })
}

fn undo_button(shown: Shown) -> (&'static str, AppAction) {
    ("Undo update", AppAction::UndoUpdate(shown))
}

/// Results are behind when what they were worked out from has changed, or shows its own parts
/// as they were.
fn results(state: &AppState, shown: Shown) -> Option<Notice> {
    if matches!(shown, Shown::PartCheck | Shown::PrintCheck) {
        let old = match shown {
            Shown::PartCheck => state.part_check.as_ref()?.is_old(&state.doc),
            _ => state.print_check.as_ref()?.is_old(&state.doc),
        };
        let head = format!("{} has changed", state.doc.name);
        return old.then(|| behind(shown, head, "This report is of the part as it was.".into()));
    }
    let s = state.assembly.session.as_ref()?;
    let at = |made: Option<&ContentHash>| made.map(|made| *made != s.doc.revision());
    let old = match shown {
        Shown::Interference => at(state.assembly.interference.report.as_ref().map(|(_, at)| at)),
        Shown::Holes => at(state.assembly.interference.hole_report.as_ref().map(|(_, at)| at)),
        Shown::Motion => crate::timeline::clashes_are_old(state),
        Shown::Mass => at(state.assembly.report.measured_at()),
        // The bill is read again whenever the assembly changes.
        _ => Some(false),
    }?;
    let moved = moved(s);
    let these = if shown == Shown::Bill { "This list is of" } else { "These results are of" };
    let changed = || {
        let what = if shown == Shown::Motion { "motion" } else { "assembly" };
        old.then(|| behind(shown, format!("The {what} has changed"), format!("{these} it as it was.")))
    };
    moved.own(shown, these).or_else(changed).or_else(|| moved.inside(s, shown, these))
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The files written from `shown` that have an older shape, as a sentence has them.
fn old_files(state: &AppState, shown: Shown) -> Vec<String> {
    state.behind.written.iter().filter(|w| w.shown == shown).map(|w| file_name(&w.path)).collect()
}

fn so_do_files(state: &AppState, shown: Shown) -> String {
    let files = old_files(state, shown);
    match files.len() {
        0 => String::new(),
        1 => format!(" So does {}.", files[0]),
        _ => format!(" So do {}.", listed(&files)),
    }
}

/// Files that still have the old shape once their document has the new one.
fn written(state: &AppState, shown: Shown) -> Option<Notice> {
    let of = &state.behind.written.iter().find(|w| w.shown == shown)?.of;
    let files = old_files(state, shown);
    let (have, again) = if files.len() == 1 { ("has", "the file") } else { ("have", "the files") };
    let head = format!("{} {have} {of} as it was", listed(&files));
    let mut notice = behind(shown, head, format!("Update writes {again} again."));
    notice.close = Some(AppAction::CloseNotice(shown));
    Some(notice)
}

fn updated(state: &AppState, shown: Shown) -> Option<Notice> {
    let u = state.behind.updated.as_ref().filter(|u| u.shown == shown)?;
    if u.since.get().is_some_and(|since| since.elapsed() >= SAID_FOR) || !undoes_update(state, shown) {
        return None;
    }
    let files = old_files(state, shown);
    let still = match files.len() {
        0 => String::new(),
        1 => format!("{} still has the old shape.", files[0]),
        _ => format!("{} still have the old shape.", listed(&files)),
    };
    Some(Notice {
        head: u.head.clone(),
        detail: [u.detail.as_str(), &still].join(" ").trim().to_owned(),
        tone: Tone::Updated,
        settling: false,
        buttons: vec![undo_button(shown)],
        close: Some(AppAction::CloseNotice(shown)),
    })
}

/// Draws the banner over the view of `shown` in `view`.
pub(crate) fn show(ui: &mut egui::Ui, state: &mut AppState, shown: Shown, view: egui::Rect) {
    seen(state, shown);
    // Clear of the view cube in a corner of a 3D view, and of the line that heads a sheet.
    // A part's view runs under the bar above it.
    let (down, aside) = match shown {
        Shown::Drawing => (38.0, 20.0),
        Shown::Part => (state.viewport.top_inset + 12.0, 116.0),
        _ => (12.0, 116.0),
    };
    if let Some(action) = banner::over(ui, view, down, aside, notice(state, shown).as_ref()) {
        state.push(action);
    }
}

/// Notes that the banner over `shown` is on screen, from when what it says lasts a while.
fn seen(state: &AppState, shown: Shown) {
    if let Some(u) = state.behind.updated.as_ref().filter(|u| u.shown == shown && u.since.get().is_none()) {
        u.since.set(Some(Instant::now()));
    }
}

/// Whether the last step of the document is the update, so undoing it undoes nothing else.
fn undoes_update(state: &AppState, shown: Shown) -> bool {
    match shown {
        Shown::Assembly => state.assembly.session.as_ref().is_some_and(|s| s.doc.undo_label() == Some("Update")),
        Shown::Drawing => state
            .drawing
            .session
            .as_ref()
            .is_some_and(|s| matches!(s.doc.undo_label(), Some("Update from model" | "Update from assembly"))),
        _ => false,
    }
}

/// Undoes the last update. The view then shows what it did before, and says that it is behind.
pub fn undo_update(state: &mut AppState, shown: Shown) {
    if !undoes_update(state, shown) {
        return state.note("The last change was not an update", NoteKind::Info);
    }
    state.behind.updated = None;
    let said = "Update undone";
    match shown {
        Shown::Assembly => {
            let exploded = state.assembly.session.as_ref().is_some_and(|s| s.doc.is_exploded());
            crate::assembly::step(state, true);
            if let Some(s) = state.assembly.session.as_mut().filter(|_| exploded) {
                let _ = s.doc.set_exploded(true);
            }
            state.note(said, NoteKind::Info);
        }
        _ => {
            if let Some(s) = state.drawing.session.as_mut() {
                s.doc.undo();
                s.release_picks();
                s.say(said);
            }
        }
    }
}

pub fn close(state: &mut AppState, shown: Shown) {
    // What an update did is said before the files it left, and is closed before them.
    let done = updated(state, shown).is_some();
    let behind = &mut state.behind;
    behind.updated.take_if(|u| u.shown == shown);
    if !done {
        behind.written.retain(|w| w.shown != shown);
    }
}

/// Brings `shown` up to date, with everything it is made from: what the banner's button does,
/// and Update and Rebuild on the ribbon.
pub fn bring(state: &mut AppState, shown: Shown) {
    state.behind.by_itself = false;
    start(state, shown);
}

/// [`bring`] without anyone asking for it: files written from the old state are left as they
/// are, and the banner names them.
pub(crate) fn bring_by_itself(state: &mut AppState, shown: Shown) {
    state.behind.by_itself = true;
    start(state, shown);
}

fn start(state: &mut AppState, shown: Shown) {
    state.behind.refused = None;
    match through(state, shown) {
        Ok(true) => brought(state, shown, Ok(())),
        Ok(false) => {}
        Err(why) => brought(state, shown, Err(why)),
    }
}

/// [`bring`]'s steps. `false` when the last goes on beside the window and calls [`brought`].
fn through(state: &mut AppState, shown: Shown) -> Result<bool, String> {
    if shown.is_of_assembly(state) && !moved_in(state).own.is_empty() {
        update_assembly(state, None)?;
    }
    let ctx = state.script.ctx.clone();
    match shown {
        Shown::Part | Shown::Assembly | Shown::Bill => {}
        Shown::Drawing => return crate::drawing::rebuild(state),
        Shown::Interference | Shown::Holes => crate::interference::panel::check(state)?,
        Shown::Motion => {
            crate::timeline::apply(state, crate::timeline::TimelineAction::FindClashes);
            if let Some(why) = state.assembly.timeline.error.clone() {
                return Err(why);
            }
        }
        Shown::Mass => crate::assembly_report::measure(state)?,
        Shown::PartCheck => {
            state.export_ready()?;
            state.part_check = None;
            crate::part_check::start(state, &ctx);
        }
        Shown::PrintCheck => {
            state.export_ready()?;
            if let Some((format, path)) = state.print_check.take().map(crate::print_check::Dialog::file) {
                crate::print_check::start(state, format, path, &ctx);
            }
        }
    }
    Ok(true)
}

/// How bringing `shown` up to date came out. A refusal is said where the button is. A file
/// written from the old state is written again when the user asked for the update.
pub(crate) fn brought(state: &mut AppState, shown: Shown, done: Result<(), String>) {
    let by_itself = std::mem::take(&mut state.behind.by_itself);
    if let Err(why) = done {
        let why = for_user(&why);
        state.behind.refused = Some((shown, Basis::of(state), why.clone()));
        if let Some(s) = state.drawing.session.as_mut().filter(|_| shown == Shown::Drawing) {
            s.say(why.clone());
        }
        return state.note(why, NoteKind::Error);
    }
    state.behind.refused = None;
    if by_itself {
        return;
    }
    let (again, rest) = std::mem::take(&mut state.behind.written).into_iter().partition(|w| w.shown == shown);
    state.behind.written = rest;
    for file in again {
        write_again(state, file);
    }
}

/// Opens the sub-assembly at `path` for its own update.
pub fn open_subassembly(state: &mut AppState, shown: Shown, path: &OccurrencePath) {
    // It opens in place of the assembly.
    let open = state.assembly.session.as_ref().filter(|s| s.doc.is_dirty()).map(|s| s.doc.assembly().name.clone());
    let file = match open {
        Some(name) => Err(format!("Save {name} first: the sub-assembly opens in its place")),
        None => crate::assembly::file_of(state, path),
    };
    match file {
        Ok(file) => state.push(AppAction::Open(Some(file))),
        Err(why) => brought(state, shown, Err(why)),
    }
}

/// Runs the assembly's Update for the documents in `only`, or for every part it places.
pub(crate) fn update_assembly(state: &mut AppState, only: Option<&[DocumentId]>) -> Result<(), String> {
    match crate::assembly::update_sources(state, only) {
        Ok(report) => {
            let changed = |s: &&soliddraft_assembly::SourceReport| s.status == soliddraft_assembly::RefChange::Updated;
            let names: Vec<String> = report.sources.iter().filter(changed).map(|s| s.label.clone()).collect();
            let head = match listed(&names) {
                names if names.is_empty() => "Everything is up to date".to_owned(),
                names => format!("Updated to the changed {names}"),
            };
            state.note(crate::assembly::with_notes(head.clone(), &report.notes), NoteKind::Ok);
            state.behind.updated = (!names.is_empty()).then(|| Updated {
                shown: Shown::Assembly,
                head,
                detail: report.notes.join(" "),
                since: Cell::new(None),
            });
            Ok(())
        }
        Err(report) => {
            // The mates' own words, without the code that names their refusal to a program.
            let why = match &report.mate_refusal {
                Some(r) => r.message.clone(),
                None => report.refusal.unwrap_or_default(),
            };
            if let Some(r) = report.mate_refusal.filter(|r| !r.mates.is_empty() || !r.free.is_empty()) {
                state.assembly.mate.conflict = Some(r);
            }
            Err(why)
        }
    }
}

/// Why the assembly cannot take in the open parts among `only`, or among all it places: one of
/// them has a feature that failed, so it would be shown without it.
pub(crate) fn failed_below(state: &AppState, only: Option<&[DocumentId]>) -> Option<String> {
    let s = state.assembly.session.as_ref()?;
    let own = state.failed_feature().map(|why| (state.doc.model().id(), why));
    let taken = |id: DocumentId| {
        let newer = |d: &soliddraft_assembly::Definition| matches!(d.freshness, Freshness::NewerAvailable { .. });
        only.is_none_or(|only| only.contains(&id))
            && s.doc.assembly().sources.iter().any(|source| source.document.id == Some(id))
            && s.doc.store().iter().any(|(_, d)| d.key.document == id && newer(d))
    };
    let mut failed = own.into_iter().chain(state.parked_failed.iter().cloned());
    failed.find(|(id, _)| taken(*id)).map(|(_, feature)| format!("{feature} failed. Put it right first."))
}

/// Says over the drawing that it was brought to its assembly.
pub(crate) fn drew(state: &mut AppState, detail: String) {
    let Some(s) = state.drawing.session.as_ref() else { return };
    let head = format!("Updated to the changed {}", s.doc.drawing.meta.title);
    state.behind.updated = Some(Updated { shown: Shown::Drawing, head, detail, since: Cell::new(None) });
}

// ----- files -----

/// Called as a file is begun from `shown`: if that is behind, the file will be too.
pub(crate) fn writing(state: &mut AppState, shown: Shown, path: &Path, again: Again) {
    let own = if shown.is_of_assembly(state) { moved_in(state).own } else { Vec::new() };
    let of = match state.drawing.session.as_ref().filter(|_| shown == Shown::Drawing) {
        _ if !own.is_empty() => Some(listed(&own)),
        Some(s) if !s.is_up_to_date() => Some(s.doc.drawing.meta.title.clone()),
        _ if shown == Shown::Part && state.doc.view_notice().is_some() => Some(state.doc.name.clone()),
        _ => None,
    };
    let old = of.map(|of| Written { shown, path: path.to_owned(), of, again });
    state.behind.writing.retain(|(at, _)| at != path);
    state.behind.writing.push((path.to_owned(), old));
}

/// Called once that file is there.
pub(crate) fn wrote(state: &mut AppState, path: &Path) {
    let behind = &mut state.behind;
    if let Some(i) = behind.writing.iter().position(|(at, _)| at == path) {
        behind.written.retain(|w| w.path != path);
        behind.written.extend(behind.writing.swap_remove(i).1);
    }
}

/// Writes the file again, now or beside the window. One that has to wait stays in the banner.
fn write_again(state: &mut AppState, w: Written) {
    let path = w.path.clone();
    let begun = match &w.again {
        Again::Step => crate::step_assembly::export_to(state, path),
        Again::Glb => crate::assembly_files::blender::begin(state, path, Default::default()),
        Again::Robot => {
            crate::assembly_files::robot::export_to(state, &path);
            Ok(())
        }
        Again::Bill(view) => {
            crate::assembly_report::export_to(state, &path, *view);
            Ok(())
        }
        Again::Sheet(format) => {
            state.push(AppAction::Drawing(DrawingAction::Export { format: *format, path: Some(path) }));
            Ok(())
        }
        Again::Picture(shot) => crate::renders::begin(state, shot, path),
    };
    if let Err(why) = begun {
        state.behind.written.push(w);
        state.note(why, NoteKind::Error);
    }
}

// ----- by itself -----

/// The open part was edited while the assembly is open.
pub(crate) fn part_edited(state: &mut AppState, part: DocumentId) {
    state.behind.edited = Some(part);
}

/// The drawing waits for its assembly, which was asked to open.
pub(crate) fn wait_for_assembly(state: &mut AppState) {
    state.behind.waiting = Some(Instant::now());
}

/// Runs once a frame: goes on with a drawing whose assembly has opened, and brings what is on
/// screen up to date by itself where the user has that on and the last time was quick. It
/// follows changes made while the document is open. One that was behind when it opened waits for
/// the button, as does one whose update was undone.
pub(crate) fn frame(state: &mut AppState, dock: &mut egui_dock::DockState<crate::app::Tab>) {
    if let Some(since) = state.behind.waiting {
        let loading = state.assembly.session.as_ref().is_some_and(|s| s.doc.is_loading());
        if draws_open_assembly(state) && !loading {
            state.behind.waiting = None;
            crate::drawing::show_drawing_tab(dock);
            state.drawing.active = true;
            state.assembly.active = false;
            crate::drawing::reference::refresh(state);
            bring(state, Shown::Drawing);
        } else if !loading && state.assembly.opening.is_none() && since.elapsed() > OPENS_WITHIN {
            state.behind.waiting = None;
            brought(state, Shown::Drawing, Err("The drawing's assembly could not be opened.".into()));
        }
    }
    follow_part(state);
    follow_assembly(state);
}

/// Nothing is being dragged, played, loaded or worked out in the assembly.
fn assembly_rests(state: &AppState) -> bool {
    !state.assembly.timeline.is_playing()
        && state.assembly.session.as_ref().is_some_and(|s| {
            !s.doc.is_loading()
                && !s.doc.dragging()
                && !s.doc.drag_pending()
                && !s.doc.clashes_pending()
                && s.animation.is_none()
        })
}

/// The assembly follows a part once it is saved: an edit that is not saved may never be.
fn follow_part(state: &mut AppState) {
    let Some(part) = state.behind.edited else { return };
    let watched = state.assembly.is_active() || (state.drawing.is_active() && draws_open_assembly(state));
    if part != state.doc.model().id() {
        state.behind.edited = None;
        return;
    }
    let proof = state.doc.proof_state();
    if !watched
        || state.doc.dirty
        || proof.failed
        || state.failed_feature().is_some()
        || !proof.current_proved_model()
        || !assembly_rests(state)
    {
        return;
    }
    state.behind.edited = None;
    let newer = state.assembly.session.as_ref().is_some_and(|s| {
        is_quick(s.update_took)
            && s.doc
                .store()
                .iter()
                .any(|(_, d)| d.key.document == part && matches!(d.freshness, Freshness::NewerAvailable { .. }))
    });
    if newer && state.assembly.updates_itself() {
        let done = update_assembly(state, Some(&[part]));
        state.behind.by_itself = true;
        brought(state, Shown::Assembly, done);
    }
}

/// An assembly's drawing follows it as a part's does, by the drawing's own setting.
fn follow_assembly(state: &mut AppState) {
    if !draws_open_assembly(state) {
        state.behind.beside = None;
        state.behind.redraw = false;
        return;
    }
    let (Some(d), Some(a)) = (&state.drawing.session, &state.assembly.session) else { return };
    let now = (d.instance, a.doc.revision());
    let seen = state.behind.beside.replace(now.clone());
    state.behind.redraw |= seen.is_some_and(|(drawing, revision)| drawing == now.0 && revision != now.1);
    #[cfg(not(target_arch = "wasm32"))]
    let busy = state.assembly.drawing_job.is_some();
    #[cfg(target_arch = "wasm32")]
    let busy = false;
    let allowed = d.doc.drawing.settings.automatic_update && is_quick(d.redraw_took);
    let old = d.doc.drawing.model.pinned != now.1;
    if !state.behind.redraw || !state.drawing.is_active() || busy || !assembly_rests(state) {
        return;
    }
    state.behind.redraw = false;
    if allowed && old && moved_in(state).own.is_empty() {
        bring_by_itself(state, Shown::Drawing);
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::document::{Command, Document, ExtrudeParams};
    use serde_json::json;

    /// A file written while the assembly is behind is named until it is written again, and the
    /// update does that.
    #[test]
    fn a_file_with_the_old_shape_is_named_and_written_again() {
        let dir = std::env::temp_dir().join(format!("soliddraft-behind-written-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut state = AppState::new(Document::new("Block", crate::startup::kernel()));
        let call = |state: &mut AppState, name: &str, input: serde_json::Value| {
            let caller = soliddraft_assistant::Caller::Mcp { client: "test".into() };
            let tools = &mut crate::app_tools::AppTools { state };
            let out = soliddraft_assistant::tools::call_checked(tools, name, input, &caller);
            assert!(!out.is_error, "{name}: {}", out.content);
        };
        let params = ExtrudeParams::default();
        let id =
            state.doc.apply(Command::AddExtrude { params: params.clone(), via_assistant: false }).unwrap().unwrap();
        call(&mut state, "save", json!({ "path": dir.join("block.dwprt") }));
        call(&mut state, "make_assembly", json!({}));

        let (csv, robot) = (dir.join("parts.csv"), dir.join("rig.urdf"));
        crate::assembly_report::export_to(&mut state, &csv, BomView::default());
        assert_eq!(notice(&state, Shown::Assembly), None, "the assembly was up to date");

        let params = ExtrudeParams { depth: params.depth + 5.0, ..params };
        state.doc.apply(Command::EditExtrude { id, params }).unwrap();
        crate::assembly::refresh(&mut state);
        crate::assembly_files::robot::export_to(&mut state, &robot);
        let old = std::fs::metadata(&robot).unwrap().modified().unwrap();
        let said = |state: &AppState| notice(state, Shown::Assembly).map(|n| n.text()).unwrap_or_default();
        assert_eq!(said(&state), "block has changed. The assembly shows it as it was. So does rig.urdf.");

        // Updated by itself, the file is still the old one.
        bring_by_itself(&mut state, Shown::Assembly);
        assert_eq!(said(&state), "Updated to the changed block. rig.urdf still has the old shape.");
        close(&mut state, Shown::Assembly);
        assert_eq!(said(&state), "rig.urdf has block as it was. Update writes the file again.");
        bring(&mut state, Shown::Assembly);
        assert!(std::fs::metadata(&robot).unwrap().modified().unwrap() > old);
        assert!(!said(&state).contains("rig.urdf"), "{}", said(&state));
        std::fs::remove_dir_all(dir).unwrap();
    }
}

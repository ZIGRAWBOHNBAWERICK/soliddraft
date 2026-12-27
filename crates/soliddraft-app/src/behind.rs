//! What on screen is older than the document it shows, and how it is brought up to date.
//!
//! A view, a list of results and a written file are each made from a document as it was at one
//! moment. When that document moves on, or one it is made from does, they are behind: a part,
//! then the assembly that places it, then the drawing of that assembly and the checks run on
//! it. [`notice`] is the one rule that says so for all of them, [`banner`] draws what it says,
//! and [`bring`] is what its button does. It brings along whatever lies between, so one click is
//! enough wherever the change was made. A refusal is said in the banner, where the button is.
//!
//! [`old`] answers what a view shows as it was, for the banner, for the files written from it
//! ([`files`]) and for the updates nobody asks for. What is remembered between frames is kept with
//! its document, and is said and acted on only while that document is the one shown. Changes made
//! outside the app are found by [`disk`].

pub mod banner;
mod disk;
mod files;

use crate::app::{BodyAction, EditorAction};
use crate::assembly::AssemblySession;
use crate::assembly_files::drawing::drawing_is_of_assembly;
use crate::document::FeatureStatus;
use crate::drawing::{DrawingAction, LinkState};
use crate::geometry_message::for_user;
use crate::state::{AppAction, AppState, NoteKind};
use banner::{Notice, Tone};
use disk::Below;
pub use files::write_over;
pub(crate) use files::{Again, Over, recorded, writing, wrote};
use soliddraft_assembly::{Flags, Freshness, LoadState, OccurrenceIndex, OccurrencePath};
use soliddraft_document::{ContentHash, DocumentId};
use std::cell::Cell;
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
    /// How precise the part or the assembly was measured to be.
    Precision,
    PrintCheck,
}

impl Shown {
    /// Whether it shows the open assembly, and so its parts as the assembly has them.
    fn is_of_assembly(self, state: &AppState) -> bool {
        match self {
            Shown::Part | Shown::PrintCheck => false,
            Shown::Precision => state.precision.of_assembly(),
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

/// Who an update is made for. One nobody asked for leaves the user's files alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Asked {
    ByUser,
    ByNobody,
}

/// The document something shows: its id, and the copy of it that is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Subject {
    id: DocumentId,
    instance: DocumentId,
}

fn subject(state: &AppState, shown: Shown) -> Option<Subject> {
    Some(match shown {
        Shown::Drawing => {
            let s = state.drawing.session.as_ref()?;
            Subject { id: s.doc.id, instance: s.instance }
        }
        _ if shown.is_of_assembly(state) => {
            let s = state.assembly.session.as_ref()?;
            Subject { id: s.doc.id(), instance: s.instance }
        }
        _ => Subject { id: state.doc.model().id(), instance: state.doc.instance() },
    })
}

/// What the banners remember between frames.
#[derive(Default)]
pub struct State {
    refused: Option<Refused>,
    /// The last update of each view.
    updated: Vec<Updated>,
    files: files::Files,
    disk: disk::Disk,
    /// The drawing waits for its assembly to open.
    waiting: Option<(Instant, Asked)>,
    /// The open copy of a part edited since the assembly last looked at it.
    edited: Option<DocumentId>,
    /// The drawing and the assembly's revision it was last seen beside.
    beside: Option<(DocumentId, ContentHash)>,
    /// The drawn assembly changed since.
    redraw: bool,
}

/// Why the last press of a banner's button changed nothing. It stands until something it was
/// judged on changes.
struct Refused {
    shown: Shown,
    of: Option<Subject>,
    at: Basis,
    why: String,
}

/// What an update is judged on, as it is now.
#[derive(Clone, Debug, PartialEq)]
struct Basis {
    /// Every open part with its revision, whether its file has that, and what failed in it.
    parts: Vec<(DocumentId, ContentHash, bool, Option<String>)>,
    /// How far the part in front is built, for what is made from it.
    built: Option<(u64, bool)>,
    assembly: Option<(ContentHash, bool)>,
    drawing: Option<u64>,
    /// The changes found on the disk.
    files: u64,
}

impl Basis {
    fn of(state: &AppState, shown: Shown) -> Basis {
        let parts = state
            .open_parts()
            .into_iter()
            .map(|part| (part.instance, part.document.revision, part.unsaved, part.failed));
        Basis {
            parts: parts.collect(),
            built: (!shown.is_of_assembly(state)).then(|| (state.doc.mesh_version, state.doc.proof_pending())),
            assembly: state.assembly.session.as_ref().map(|s| (s.doc.revision(), s.doc.is_dirty())),
            drawing: state.drawing.session.as_ref().map(|s| s.doc.edits),
            files: state.behind.disk.changes,
        }
    }
}

/// An update that was made, said for a while with its undo.
struct Updated {
    shown: Shown,
    of: DocumentId,
    head: String,
    detail: String,
    /// When it was first on screen: one made while another view was shown is still said.
    since: Cell<Option<Instant>>,
}

fn remember_update(state: &mut AppState, shown: Shown, head: String, detail: String) {
    let Some(of) = subject(state, shown) else { return };
    forget_update(state, shown);
    state.behind.updated.push(Updated { shown, of: of.instance, head, detail, since: Cell::new(None) });
}

fn forget_update(state: &mut AppState, shown: Shown) {
    state.behind.updated.retain(|u| u.shown != shown);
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
    /// Those it places itself.
    own: Vec<(String, DocumentId)>,
    /// One inside a sub-assembly, with that sub-assembly: its own Update takes it in, and then
    /// this assembly's takes in the sub-assembly.
    inside: Option<(String, OccurrencePath)>,
}

impl Moved {
    fn own_names(&self) -> String {
        listed(&self.own.iter().map(|(name, _)| name.clone()).collect::<Vec<_>>())
    }

    /// Every one of them, as a sentence has them.
    fn names(self) -> Option<String> {
        if self.own.is_empty() { self.inside.map(|(name, _)| name) } else { Some(self.own_names()) }
    }

    /// What changed of those the assembly places itself. `shows` is what has it as it was, up to
    /// the verb: "The assembly shows".
    fn own(&self, shown: Shown, shows: &str) -> Option<Notice> {
        let (have, them) = match self.own.len() {
            0 => return None,
            1 => ("has", "it as it was"),
            _ => ("have", "them as they were"),
        };
        Some(behind(shown, format!("{} {have} changed", self.own_names()), format!("{shows} {them}.")))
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
            _ => {
                let part = (def.label.clone(), def.key.document);
                if !moved.own.contains(&part) {
                    moved.own.push(part);
                }
            }
        }
    }
    moved
}

/// That a sub-assembly may not have its parts where they belong, and why.
fn in_doubt(s: &AssemblySession, shown: Shown) -> Option<Notice> {
    let (name, why) = s.doc.doubts().into_iter().next()?;
    Some(behind(shown, format!("{name} may be out of date"), format!("{}.", crate::geometry_message::for_user(&why))))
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

/// What `shown` has as it was, by name. `None` when it shows everything as it is.
fn old(state: &AppState, shown: Shown) -> Option<String> {
    match shown {
        Shown::Drawing => {
            let s = state.drawing.session.as_ref()?;
            let old = !s.is_up_to_date() || matches!(s.link_state(), LinkState::Newer { .. });
            below_drawing(state).or_else(|| old.then(|| s.doc.drawing.meta.title.clone()))
        }
        _ if shown.is_of_assembly(state) => moved_in(state).names(),
        _ => {
            let old = state.doc.view_notice().is_some() || newer_part(state).is_some();
            old.then(|| state.doc.shown_name())
        }
    }
}

/// What changed below the assembly the drawing shows, open or not.
fn below_drawing(state: &AppState) -> Option<String> {
    if draws_open_assembly(state) {
        return moved_in(state).names();
    }
    match disk::below_closed(state).filter(|_| drawing_is_of_assembly(state)) {
        Some(Below::Changed(name)) => Some(name),
        _ => None,
    }
}

/// What the drawing's status says of the parts below its assembly: such a drawing is up to date
/// with the assembly and can be behind all the same.
pub(crate) fn below(state: &AppState) -> Option<String> {
    if let Some(name) = below_drawing(state) {
        return Some(format!("{name} changed"));
    }
    let unknown = drawing_is_of_assembly(state)
        && !draws_open_assembly(state)
        && disk::below_closed(state) == Some(Below::Unknown);
    unknown.then(|| "Open the assembly to see whether its parts changed".to_owned())
}

/// Where the part in front is newer than its tab shows it: in another tab of the same file, or in
/// the file, which was changed outside the app.
enum Newer {
    Tab(DocumentId),
    File,
}

fn newer_part(state: &AppState) -> Option<Newer> {
    let here = state.open_part();
    if state.behind.file_is_newer(&here) {
        return Some(Newer::File);
    }
    let newest = state.open_parts().into_iter().find(|part| part.is_copy_of(&here))?;
    let newer = newest.instance != here.instance && newest.document.revision != here.document.revision;
    newer.then_some(Newer::Tab(newest.instance))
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
    let refused = state.behind.refused.as_ref().filter(|r| r.shown == shown && r.of == subject(state, shown));
    let refused = refused.filter(|r| r.at == Basis::of(state, shown));
    let mut notice = match shown {
        Shown::Part => part(state),
        Shown::Assembly => assembly(state),
        Shown::Drawing => drawing(state),
        _ => results(state, shown),
    };
    if let Some(Refused { why, .. }) = refused {
        let mut said = notice.unwrap_or_else(|| behind(shown, "Not updated".into(), why.clone()));
        if said.head != "Not updated" {
            said.detail = format!("Not updated: {why}");
        }
        said.close = Some(AppAction::CloseNotice(shown));
        return Some(said);
    }
    // The assembly's own rule has the files already, before what lies inside it.
    if matches!(shown, Shown::Drawing | Shown::Part) {
        notice = notice.or_else(|| files::notice(state, shown));
    }
    notice.or_else(|| updated(state, shown))
}

fn part(state: &AppState) -> Option<Notice> {
    let Some(said) = state.doc.view_notice() else { return elsewhere(state) };
    let (head, detail) = said.split_once(". ").unwrap_or((said.trim_end_matches('.'), ""));
    let mut notice = behind(Shown::Part, head.to_owned(), detail.to_owned() + &files::so_do(state, Shown::Part, false));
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

/// The part in front is as its file or another tab no longer has it.
fn elsewhere(state: &AppState) -> Option<Notice> {
    let name = state.doc.shown_name();
    let (head, button) = match newer_part(state)? {
        Newer::Tab(copy) => {
            (format!("{name} was changed in another tab"), ("Show it", AppAction::BringPartForward(copy)))
        }
        Newer::File => {
            let again = AppAction::Open(state.doc.path.clone());
            (format!("The file of {name} was changed outside SolidDraft"), ("Open it again", again))
        }
    };
    let mut notice = behind(Shown::Part, head, "This tab shows it as it was.".into());
    notice.buttons = vec![button];
    Some(notice)
}

/// The saved assembly shows edits that its part's file does not have: opened again without them
/// it would be behind.
fn unsaved(state: &AppState) -> Option<Notice> {
    let s = state.assembly.session.as_ref().filter(|s| !s.doc.is_dirty())?;
    let pins = |part: &crate::state::OpenPart| {
        let sources = &s.doc.assembly().sources;
        sources.iter().any(|r| r.document.id == Some(part.document.id) && r.document.pinned == part.document.revision)
    };
    let part = state.open_parts().into_iter().find(|part| part.unsaved && pins(part))?;
    let head = format!("{} is not saved", part.name);
    let mut notice = behind(Shown::Assembly, head, "The assembly shows changes that its file does not have.".into());
    notice.buttons = vec![("Save part", AppAction::SavePart(part.instance))];
    Some(notice)
}

fn assembly(state: &AppState) -> Option<Notice> {
    const SHOWS: &str = "The assembly shows";
    let s = state.assembly.session.as_ref()?;
    let moved = moved(s);
    let mut notice = moved.own(Shown::Assembly, SHOWS);
    if let Some(notice) = &mut notice {
        notice.detail.push_str(&files::so_do(state, Shown::Assembly, true));
    }
    let inside = || {
        let mut notice = moved.inside(s, Shown::Assembly, SHOWS)?;
        notice.detail.push_str(&files::so_do(state, Shown::Assembly, false));
        Some(notice)
    };
    // What was done comes first, as it can be undone for a while. What lies inside a
    // sub-assembly comes before the files: they cannot be written right until that is updated.
    notice
        .or_else(|| updated(state, Shown::Assembly))
        .or_else(|| unsaved(state))
        .or_else(inside)
        .or_else(|| in_doubt(s, Shown::Assembly))
        .or_else(|| files::notice(state, Shown::Assembly))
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
    } else if let Some(name) = below_drawing(state).filter(|_| drawn.is_none()) {
        behind(Shown::Drawing, format!("{name} has changed"), "The drawing shows it as it was.".into())
    } else if let Some(did) = drawing_updated(state) {
        return Some(did);
    } else if !s.is_up_to_date() {
        behind(
            Shown::Drawing,
            "The drawing is out of date".into(),
            "Some of its views do not show the part as it is now.".into(),
        )
    } else {
        return drawn.and_then(|s| moved.inside(s, Shown::Drawing, &shows).or_else(|| in_doubt(s, Shown::Drawing)));
    };
    notice.settling = state.doc.proof_pending() && crate::drawing::part_is_model(state);
    notice.detail.push_str(&files::so_do(state, Shown::Drawing, true));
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
    let what = if r.change.is_empty() { String::new() } else { format!(" ({})", r.change) };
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

/// A report stays with the part it was made of when another comes to the front.
fn of_another_part(state: &AppState, shown: Shown, of: DocumentId, name: &str) -> Notice {
    let open = state.parked.iter().any(|part| part.instance == of);
    let detail =
        if open { format!("The part in front is {}.", state.doc.shown_name()) } else { format!("{name} is closed.") };
    let mut notice = behind(shown, format!("This report is of {name}"), detail);
    notice.buttons = open.then_some(("Show part", AppAction::BringPartForward(of))).into_iter().collect();
    notice
}

/// Results are behind when what they were worked out from has changed, or shows its own parts
/// as they were.
fn results(state: &AppState, shown: Shown) -> Option<Notice> {
    if !shown.is_of_assembly(state) {
        let (of, name, old) = match shown {
            Shown::Precision => state.precision.of_part(&state.doc)?,
            _ => state.print_check.as_ref()?.of(&state.doc),
        };
        if of != state.doc.instance() {
            return Some(of_another_part(state, shown, of, name));
        }
        let head = format!("{name} has changed");
        return old.then(|| behind(shown, head, "This report is of the part as it was.".into()));
    }
    let s = state.assembly.session.as_ref()?;
    let at = |made: Option<&ContentHash>| made.map(|made| *made != s.doc.revision());
    let old = match shown {
        Shown::Interference => at(state.assembly.interference.report.as_ref().map(|(_, at)| at)),
        Shown::Holes => at(state.assembly.interference.hole_report.as_ref().map(|(_, at)| at)),
        Shown::Motion => crate::timeline::clashes_are_old(state),
        Shown::Mass => at(state.assembly.report.measured_at()),
        Shown::Precision => at(state.precision.measured_at()),
        // The bill is read again whenever the assembly changes.
        _ => Some(false),
    }?;
    let moved = moved(s);
    let these = if shown == Shown::Bill { "This list is of" } else { "These results are of" };
    let changed = || {
        let what = if shown == Shown::Motion { "motion" } else { "assembly" };
        old.then(|| behind(shown, format!("The {what} has changed"), format!("{these} it as it was.")))
    };
    let found = moved.own(shown, these).or_else(changed).or_else(|| moved.inside(s, shown, these));
    found.or_else(|| in_doubt(s, shown))
}

fn updated(state: &AppState, shown: Shown) -> Option<Notice> {
    let u = last_update(state, shown)?;
    if u.since.get().is_some_and(|since| since.elapsed() >= SAID_FOR) || !undoes_update(state, shown) {
        return None;
    }
    let (left, buttons) = files::after_update(state, shown);
    Some(Notice {
        head: u.head.clone(),
        detail: [u.detail.as_str(), &left].join(" ").trim().to_owned(),
        tone: Tone::Updated,
        settling: false,
        buttons,
        close: Some(AppAction::CloseNotice(shown)),
    })
}

fn last_update(state: &AppState, shown: Shown) -> Option<&Updated> {
    let of = subject(state, shown)?;
    state.behind.updated.iter().find(|u| u.shown == shown && u.of == of.instance)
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
    if let Some(u) = last_update(state, shown).filter(|u| u.since.get().is_none()) {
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
    forget_update(state, shown);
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
                s.say(said);
            }
        }
    }
}

pub fn close(state: &mut AppState, shown: Shown) {
    // One thing is said at a time and closed at a time: why nothing was done, then what an
    // update did, then the files it left.
    if state.behind.refused.take_if(|r| r.shown == shown).is_some() {
        return;
    }
    let done = updated(state, shown).is_some();
    forget_update(state, shown);
    if !done {
        files::forget(state, shown);
    }
}

/// Brings `shown` up to date, with everything it is made from: what the banner's button does,
/// and Update and Rebuild on the ribbon.
pub fn bring(state: &mut AppState, shown: Shown) {
    start(state, shown, Asked::ByUser);
}

/// [`bring`] without anyone asking for it: files written from the old state are left as they
/// are, and the banner names them.
pub(crate) fn bring_by_itself(state: &mut AppState, shown: Shown) {
    start(state, shown, Asked::ByNobody);
}

fn start(state: &mut AppState, shown: Shown, asked: Asked) {
    state.behind.refused = None;
    match through(state, shown, asked) {
        Ok(true) => brought(state, shown, Ok(()), asked),
        Ok(false) => {}
        Err(why) => brought(state, shown, Err(why), asked),
    }
}

/// [`bring`]'s steps. `false` when the last goes on beside the window and calls [`brought`].
fn through(state: &mut AppState, shown: Shown, asked: Asked) -> Result<bool, String> {
    let doubtful = state.assembly.session.as_ref().is_some_and(|s| !s.doc.doubts().is_empty());
    if shown.is_of_assembly(state) && (doubtful || !moved_in(state).own.is_empty()) {
        update_assembly(state, None)?;
    }
    let checked = match shown {
        Shown::Precision => state.precision.of_part(&state.doc).map(|(of, ..)| of),
        Shown::PrintCheck => state.print_check.as_ref().map(|check| check.of(&state.doc).0),
        _ => None,
    };
    if checked.is_some_and(|of| of != state.doc.instance()) {
        return Err("The report is of another part.".into());
    }
    let ctx = state.script.ctx.clone();
    match shown {
        Shown::Part | Shown::Assembly | Shown::Bill => {}
        Shown::Drawing => return crate::drawing::rebuild(state, asked),
        Shown::Interference | Shown::Holes => crate::interference::panel::check(state)?,
        Shown::Motion => {
            crate::timeline::apply(state, crate::timeline::TimelineAction::FindClashes);
            if let Some(why) = state.assembly.timeline.error.clone() {
                return Err(why);
            }
        }
        Shown::Mass => crate::assembly_report::measure(state)?,
        Shown::Precision => crate::precision::measure_again(state, &ctx)?,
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
pub(crate) fn brought(state: &mut AppState, shown: Shown, done: Result<(), String>, asked: Asked) {
    if let Err(why) = done {
        let why = for_user(&why);
        disk::note_missing(state);
        let (of, at) = (subject(state, shown), Basis::of(state, shown));
        state.behind.refused = Some(Refused { shown, of, at, why: why.clone() });
        if let Some(s) = state.drawing.session.as_mut().filter(|_| shown == Shown::Drawing) {
            s.say(why.clone());
        }
        return state.note(why, NoteKind::Error);
    }
    state.behind.refused = None;
    // What is still behind after its update would be written wrong again.
    if asked == Asked::ByUser && old(state, shown).is_none() {
        files::write_again(state, shown);
    }
}

/// Opens the sub-assembly at `path` for its own update.
pub fn open_subassembly(state: &mut AppState, shown: Shown, path: &OccurrencePath) {
    // It opens in place of the assembly.
    let open = state.assembly.session.as_ref().filter(|s| s.doc.is_dirty()).map(|s| s.doc.name().to_owned());
    let file = match open {
        Some(name) => Err(format!("Save {name} first: the sub-assembly opens in its place")),
        None => crate::assembly::file_of(state, path),
    };
    match file {
        Ok(file) => state.push(AppAction::Open(Some(file))),
        Err(why) => brought(state, shown, Err(why), Asked::ByUser),
    }
}

/// Runs the assembly's Update for the documents in `only`, or for every part it places.
pub(crate) fn update_assembly(state: &mut AppState, only: Option<&[DocumentId]>) -> Result<(), String> {
    match crate::assembly::update_sources(state, only) {
        Ok(report) => {
            let changed = |s: &&soliddraft_assembly::SourceReport| s.status == soliddraft_assembly::RefChange::Updated;
            let names: Vec<String> = report.sources.iter().filter(changed).map(|s| s.label.clone()).collect();
            // The status line says what the banner does of what this update cannot take in.
            let left = moved_in(state);
            let inside = state.assembly.session.as_ref().and_then(|s| left.inside(s, Shown::Assembly, "It shows"));
            let (head, kind) = match (listed(&names), inside) {
                (names, _) if !names.is_empty() => (format!("Updated to the changed {names}"), NoteKind::Ok),
                (_, Some(inside)) => (inside.text().trim_end_matches('.').to_owned(), NoteKind::Info),
                _ => ("Everything is up to date".to_owned(), NoteKind::Ok),
            };
            state.note(crate::assembly::with_notes(head.clone(), &report.notes), kind);
            if names.is_empty() {
                forget_update(state, Shown::Assembly);
            } else {
                remember_update(state, Shown::Assembly, head, report.notes.join(" "));
            }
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
    let taken = |id: DocumentId| {
        let newer = |d: &soliddraft_assembly::Definition| matches!(d.freshness, Freshness::NewerAvailable { .. });
        only.is_none_or(|only| only.contains(&id))
            && s.doc.assembly().sources.iter().any(|source| source.document.id == Some(id))
            && s.doc.store().iter().any(|(_, d)| d.key.document == id && newer(d))
    };
    let mut parts = state.open_parts().into_iter().filter_map(|part| Some((part.document.id, part.failed?)));
    parts.find(|(id, _)| taken(*id)).map(|(_, feature)| format!("{feature} failed. Put it right first."))
}

/// Says over the drawing that it was brought to its assembly.
pub(crate) fn drew(state: &mut AppState, detail: String) {
    let Some(s) = state.drawing.session.as_ref() else { return };
    let head = format!("Updated to the changed {}", s.doc.drawing.meta.title);
    remember_update(state, Shown::Drawing, head, detail);
}

// ----- by itself -----

/// This open copy of a part was edited while the assembly is open.
pub(crate) fn part_edited(state: &mut AppState, copy: DocumentId) {
    state.behind.edited = Some(copy);
}

/// The drawing waits for its assembly, which was asked to open.
pub(crate) fn wait_for_assembly(state: &mut AppState, asked: Asked) {
    state.behind.waiting = Some((Instant::now(), asked));
}

/// Runs once a frame: goes on with a drawing whose assembly has opened, and brings what is on
/// screen up to date by itself where the user has that on and the last time was quick. It
/// follows changes made while the document is open. One that was behind when it opened waits for
/// the button, as does one whose update was undone.
pub(crate) fn frame(state: &mut AppState, dock: &mut egui_dock::DockState<crate::app::Tab>, ctx: &egui::Context) {
    disk::frame(state, ctx);
    if let Some((since, asked)) = state.behind.waiting {
        let loading = state.assembly.session.as_ref().is_some_and(|s| s.doc.is_loading());
        if draws_open_assembly(state) && !loading {
            state.behind.waiting = None;
            crate::drawing::show_drawing_tab(dock);
            state.drawing.active = true;
            state.assembly.active = false;
            crate::drawing::reference::refresh(state);
            start(state, Shown::Drawing, asked);
        } else if !loading && state.assembly.opening.is_none() && since.elapsed() > OPENS_WITHIN {
            state.behind.waiting = None;
            brought(state, Shown::Drawing, Err("The drawing's assembly could not be opened.".into()), asked);
        }
    }
    follow_part(state);
    follow_assembly(state);
}

/// Nothing is being dragged, tried, played, loaded or worked out in the assembly.
fn assembly_rests(state: &AppState) -> bool {
    !state.assembly.timeline.is_playing()
        && state.assembly.session.as_ref().is_some_and(|s| {
            !s.doc.is_loading()
                && !s.doc.dragging()
                && !s.doc.drag_pending()
                && !s.doc.clashes_pending()
                && !s.doc.previewed()
                && s.animation.is_none()
        })
}

/// The assembly follows a part once it is saved: an edit that is not saved may never be.
fn follow_part(state: &mut AppState) {
    let Some(copy) = state.behind.edited else { return };
    let watched = state.assembly.is_active() || (state.drawing.is_active() && draws_open_assembly(state));
    if copy != state.doc.instance() || !state.part_tab_stands() {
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
    let part = state.doc.model().id();
    let quick = state.assembly.session.as_ref().is_some_and(|s| is_quick(s.update_took));
    // One inside a sub-assembly waits for that to be updated.
    let newer = moved_in(state).own.iter().any(|(_, id)| *id == part);
    if quick && newer && state.assembly.updates_itself() {
        let done = update_assembly(state, Some(&[part]));
        brought(state, Shown::Assembly, done, Asked::ByNobody);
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
    use soliddraft_assembly::BomView;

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
        crate::assembly_report::export_to(&mut state, &csv, BomView::default(), &Over::named());
        assert_eq!(notice(&state, Shown::Assembly), None, "the assembly was up to date");

        let params = ExtrudeParams { depth: params.depth + 5.0, ..params };
        state.doc.apply(Command::EditExtrude { id, params }).unwrap();
        crate::assembly::refresh(&mut state);
        crate::assembly_files::robot::export_to(&mut state, &robot, &Over::named());
        let old = std::fs::metadata(&robot).unwrap().modified().unwrap();
        let said = |state: &AppState| notice(state, Shown::Assembly).map(|n| n.text()).unwrap_or_default();
        assert_eq!(
            said(&state),
            "block has changed. The assembly shows it as it was. So does rig.urdf, which Update writes again."
        );

        // Updated by itself, the file is still the old one.
        bring_by_itself(&mut state, Shown::Assembly);
        assert_eq!(said(&state), "Updated to the changed block. rig.urdf still has the old shape.");
        close(&mut state, Shown::Assembly);
        assert_eq!(said(&state), "rig.urdf has block as it was. Update writes the file again.");
        // What Update cannot write is still named, with why.
        let kept = dir.join("kept");
        std::fs::rename(&robot, &kept).unwrap();
        std::fs::create_dir(&robot).unwrap();
        bring(&mut state, Shown::Assembly);
        assert!(said(&state).starts_with("rig.urdf has block as it was. Not written: "), "{}", said(&state));
        std::fs::remove_dir(&robot).unwrap();
        std::fs::rename(&kept, &robot).unwrap();
        bring(&mut state, Shown::Assembly);
        assert!(std::fs::metadata(&robot).unwrap().modified().unwrap() > old);
        assert!(!said(&state).contains("rig.urdf"), "{}", said(&state));
        std::fs::remove_dir_all(dir).unwrap();
    }
}

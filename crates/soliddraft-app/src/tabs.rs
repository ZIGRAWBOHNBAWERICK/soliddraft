//! Every open document, each in a tab of its own: parts, assemblies and drawings alike.
//!
//! Of each kind one document is in hand: the part in [`AppState::doc`], the assembly in
//! [`AppState::assembly`] and the drawing in [`AppState::drawing`]. The others wait here with all
//! that is theirs, such as their view, their undo steps and their open panel. Going to a tab takes
//! its document in hand and puts the one of that kind that was in hand back in its tab. One of the
//! three in hand is in front: the one the window shows and the commands act on.
//!
//! A tab is known by the instance of its open copy, so a file that is opened again after it was
//! closed is another tab.

use crate::app::Tab;
use crate::assembly::{AssemblySession, AssemblyState};
use crate::document::Document;
use crate::drawing::{DrawingSession, DrawingState};
use crate::file;
use crate::state::{AppState, DisplayUnit, NoteKind, OpenPart};
use crate::viewport::ViewportState;
use serde_json::{Value, json};
use soliddraft_document::{ContentHash, DocKind, DocumentId};
use std::path::Path;

/// A part that is open and not in hand.
pub struct WaitingPart {
    pub doc: Document,
    pub viewport: ViewportState,
    /// The units this part's readouts use.
    pub unit: DisplayUnit,
    /// The part as the documents that show it see it: it does not change while it waits.
    open: OpenPart,
}

/// An open document that is not in hand.
#[allow(clippy::large_enum_variant, reason = "a window has a few of them, and each is boxed")]
pub enum Waiting {
    Part(Box<WaitingPart>),
    Assembly(Box<AssemblyState>),
    Drawing(Box<DrawingState>),
}

impl Waiting {
    fn id(&self) -> Option<DocumentId> {
        match self {
            Waiting::Part(part) => Some(part.doc.instance()),
            Waiting::Assembly(assembly) => assembly.session.as_ref().map(|s| s.instance),
            Waiting::Drawing(drawing) => drawing.session.as_ref().map(|s| s.instance),
        }
    }

    fn kind(&self) -> DocKind {
        match self {
            Waiting::Part(_) => DocKind::Part,
            Waiting::Assembly(_) => DocKind::Assembly,
            Waiting::Drawing(_) => DocKind::Drawing,
        }
    }
}

/// The open documents that are not in hand, and the order of every tab.
#[derive(Default)]
pub struct Tabs {
    /// Every open document as the tabs stand, those in hand too.
    order: Vec<DocumentId>,
    /// The one put back last is last.
    waiting: Vec<Waiting>,
    next_number: usize,
    /// The part the window opened with, while nothing was asked of it: a blank page rather
    /// than a document.
    blank: Option<DocumentId>,
}

impl Tabs {
    /// The tabs of a window that starts with `doc`.
    pub(crate) fn starting_with(doc: &Document) -> Tabs {
        Tabs { blank: untouched(doc).then(|| doc.instance()), ..Tabs::default() }
    }

    /// The parts that wait in their tabs.
    pub fn parts(&self) -> impl Iterator<Item = &WaitingPart> {
        self.waiting.iter().filter_map(|waiting| match waiting {
            Waiting::Part(part) => Some(&**part),
            _ => None,
        })
    }

    /// [`Self::parts`], to change them.
    pub fn parts_mut(&mut self) -> impl Iterator<Item = &mut WaitingPart> {
        self.waiting.iter_mut().filter_map(|waiting| match waiting {
            Waiting::Part(part) => Some(&mut **part),
            _ => None,
        })
    }

    /// Those parts as the documents that show them see them.
    pub(crate) fn open_parts(&self) -> impl Iterator<Item = &OpenPart> {
        self.parts().map(|part| &part.open)
    }
}

/// A tab as the strip draws it.
#[derive(Clone, Debug, PartialEq)]
pub struct Listed {
    pub id: DocumentId,
    pub kind: DocKind,
    /// The name of its file, or the one its file would have.
    pub title: String,
    /// Closing it would lose something.
    pub unsaved: bool,
    /// It has a dot: it is unsaved, or a drawing that needs attention.
    pub marked: bool,
    pub in_front: bool,
}

/// What the window shows.
pub fn front(state: &AppState) -> Tab {
    if state.drawing.is_active() {
        Tab::Drawing
    } else if state.assembly.is_active() {
        Tab::Assembly
    } else {
        Tab::Viewport
    }
}

/// Shows the part, the assembly or the drawing in hand.
pub(crate) fn set_front(state: &mut AppState, tab: Tab) {
    state.drawing.active = tab == Tab::Drawing;
    state.assembly.active = tab == Tab::Assembly;
}

fn tab_of(kind: DocKind) -> Tab {
    match kind {
        DocKind::Assembly => Tab::Assembly,
        DocKind::Drawing => Tab::Drawing,
        _ => Tab::Viewport,
    }
}

/// The document of this kind that is in hand.
fn in_hand(state: &AppState, tab: Tab) -> Option<DocumentId> {
    match tab {
        Tab::Viewport => Some(state.doc.instance()),
        Tab::Assembly => state.assembly.session.as_ref().map(|s| s.instance),
        Tab::Drawing => state.drawing.session.as_ref().map(|s| s.instance),
    }
}

/// The document in front.
pub(crate) fn in_front(state: &AppState) -> Option<DocumentId> {
    in_hand(state, front(state))
}

/// Every open document in the order of the tabs. One that took another's place in hand, as a tool
/// puts a new part in the place of the open one, has its place among the tabs too. The blank part
/// is last while it has no tab, and so is what comes of it.
fn ordered(state: &AppState) -> Vec<DocumentId> {
    let hands = [Tab::Viewport, Tab::Assembly, Tab::Drawing].into_iter().filter_map(|tab| in_hand(state, tab));
    let open: Vec<DocumentId> = hands.chain(state.tabs.waiting.iter().filter_map(Waiting::id)).collect();
    let mut new = open.iter().copied().filter(|id| !state.tabs.order.contains(id));
    let known = state.tabs.order.iter().copied();
    let mut order: Vec<DocumentId> =
        known.filter_map(|id| if open.contains(&id) { Some(id) } else { new.next() }).collect();
    order.extend(new);
    if blank_is_hidden(state) {
        let blank = state.doc.instance();
        order.retain(|id| *id != blank);
        order.push(blank);
    }
    order
}

/// Every assembly that is open, the one in hand first.
pub(crate) fn assemblies(state: &AppState) -> impl Iterator<Item = &AssemblySession> {
    assembly_states(state).filter_map(|assembly| assembly.session.as_ref())
}

/// [`assemblies`] with what the window keeps of each.
pub(crate) fn assembly_states(state: &AppState) -> impl Iterator<Item = &AssemblyState> {
    std::iter::once(&state.assembly).chain(state.tabs.waiting.iter().filter_map(|waiting| match waiting {
        Waiting::Assembly(assembly) => Some(&**assembly),
        _ => None,
    }))
}

/// Every drawing that is open, the one in hand first.
pub(crate) fn drawings(state: &AppState) -> impl Iterator<Item = &DrawingSession> {
    let waiting = state.tabs.waiting.iter().filter_map(|waiting| match waiting {
        Waiting::Drawing(drawing) => Some(&**drawing),
        _ => None,
    });
    std::iter::once(&state.drawing).chain(waiting).filter_map(|drawing| drawing.session.as_ref())
}

fn part(state: &AppState, id: DocumentId) -> Option<&Document> {
    std::iter::once(&state.doc).chain(state.tabs.parts().map(|part| &part.doc)).find(|doc| doc.instance() == id)
}

fn listed(state: &AppState, id: DocumentId) -> Option<Listed> {
    let in_front = in_front(state) == Some(id);
    let (kind, title, unsaved, attention) = if let Some(doc) = part(state, id) {
        let form = id == state.doc.instance() && state.form_holds_work();
        (DocKind::Part, part_title(doc), doc.dirty || form, false)
    } else if let Some(s) = assemblies(state).find(|s| s.instance == id) {
        (DocKind::Assembly, format!("{}.dwasm", s.doc.name()), s.doc.is_unsaved(), false)
    } else {
        let s = drawings(state).find(|s| s.instance == id)?;
        (DocKind::Drawing, format!("{}.dwdrw", s.title()), s.doc.dirty, s.has_issues())
    };
    Some(Listed { id, kind, title, unsaved, marked: unsaved || attention, in_front })
}

/// The tabs in order. The blank part the window started with has none while something else is shown.
pub fn list(state: &AppState) -> Vec<Listed> {
    let hidden = blank_is_hidden(state).then(|| state.doc.instance());
    ordered(state).into_iter().filter(|id| Some(*id) != hidden).filter_map(|id| listed(state, id)).collect()
}

/// The title of the tab `id` when closing it would lose something.
pub(crate) fn unsaved(state: &AppState, id: DocumentId) -> Option<String> {
    listed(state, id).filter(|tab| tab.unsaved).map(|tab| tab.title)
}

pub(crate) fn kind(state: &AppState, id: DocumentId) -> Option<DocKind> {
    listed(state, id).map(|tab| tab.kind)
}

/// Takes the open document `id` in hand, whatever the window shows. The one of its kind that was in
/// hand waits in its tab, as the user left it.
pub(crate) fn take_in_hand(state: &mut AppState, id: DocumentId) {
    state.tabs.order = ordered(state);
    let Some(at) = state.tabs.waiting.iter().position(|waiting| waiting.id() == Some(id)) else { return };
    match state.tabs.waiting.remove(at) {
        Waiting::Part(part) => {
            let WaitingPart { doc, viewport, unit, .. } = *part;
            put_back_part(state, doc, viewport);
            state.viewport.appearance = state.appearance.clone();
            state.display_unit = unit;
        }
        Waiting::Assembly(assembly) => put_back_assembly(state, *assembly),
        Waiting::Drawing(drawing) => put_back_drawing(state, *drawing),
    }
    tell(state);
}

/// Puts the part in hand back in its tab, `doc` and `viewport` in its place. An open editor or
/// sketch ends first and puts back the rollback it set for its view. The part's unsaved edits are in
/// no file, so the revision store has them for the documents that show it.
fn put_back_part(state: &mut AppState, doc: Document, viewport: ViewportState) {
    state.end_document_views();
    state.chat.preview = None;
    state.remember_unsaved();
    let open = state.open_part();
    let doc = std::mem::replace(&mut state.doc, doc);
    let viewport = std::mem::replace(&mut state.viewport, viewport);
    let unit = std::mem::take(&mut state.display_unit);
    state.tabs.waiting.push(Waiting::Part(Box::new(WaitingPart { doc, viewport, unit, open })));
}

/// Puts the assembly in hand, if there is one, back in its tab and takes `next` in its place. What
/// the view shows of a mate that is not accepted goes, and a drag let go is finished.
fn put_back_assembly(state: &mut AppState, next: AssemblyState) {
    if let Some(s) = state.assembly.session.as_mut() {
        if s.doc.previewed() {
            s.doc.cancel_drag();
        }
        s.doc.settle_drag();
    }
    let mut last = std::mem::replace(&mut state.assembly, next);
    state.assembly.take_window(&mut last);
    if let Some(s) = state.assembly.session.as_mut() {
        s.show_again();
    }
    if last.session.is_some() {
        state.tabs.waiting.push(Waiting::Assembly(Box::new(last)));
    }
}

fn put_back_drawing(state: &mut AppState, next: DrawingState) {
    let mut last = std::mem::replace(&mut state.drawing, next);
    state.drawing.take_window(&mut last);
    if last.session.is_some() {
        state.tabs.waiting.push(Waiting::Drawing(Box::new(last)));
    }
}

/// The browser keeps no recovery copy of the last changes of a waiting document, so leaving the
/// page asks.
fn tell(state: &AppState) {
    #[cfg(target_arch = "wasm32")]
    {
        let ids = state.tabs.waiting.iter().filter_map(Waiting::id);
        crate::web::keep_for_waiting_documents(ids.filter_map(|id| listed(state, id)).any(|tab| tab.unsaved));
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _ = state;
}

/// Shows the document in the tab `id`.
pub fn show(state: &mut AppState, id: DocumentId) {
    let Some(kind) = kind(state, id) else { return };
    state.start = None;
    take_in_hand(state, id);
    set_front(state, tab_of(kind));
    take_along(state);
}

/// Takes in hand what belongs to the document in front, when that is open: what a drawing shows, so
/// it follows it, and the assembly the part in front is edited in.
fn take_along(state: &mut AppState) {
    match front(state) {
        Tab::Drawing => take_model(state),
        Tab::Viewport => {
            let here = state.doc.instance();
            let edits = |assembly: &&AssemblyState| assembly.in_context.as_ref().is_some_and(|ic| ic.part == here);
            let edited = assembly_states(state).find(edits).and_then(|assembly| assembly.session.as_ref());
            if let Some(id) = edited.map(|s| s.instance) {
                take_in_hand(state, id);
            }
        }
        Tab::Assembly => {}
    }
}

/// Takes in hand the open part or assembly the drawing in hand shows.
pub(crate) fn take_model(state: &mut AppState) {
    let Some(model) = state.drawing.session.as_ref().map(|s| &s.doc.drawing.model) else { return };
    let Some(id) = model.id else { return };
    let wanted = match model.kind {
        // The one in hand is asked about first.
        DocKind::Assembly => assemblies(state).find(|s| s.doc.id() == id).map(|s| s.instance),
        // A form or a sketch open on the part in hand would close.
        _ if state.editor.is_some() || state.in_sketch() || state.doc.model().id() == id => None,
        _ => state.open_parts().iter().find(|part| part.document.id == id).map(|part| part.instance),
    };
    if let Some(id) = wanted {
        take_in_hand(state, id);
    }
}

/// Takes in hand the open part `id`: one open copy by its instance, or the waiting copy of that
/// document that changed last. A caller that asks for a document the tab in front may already hold
/// looks there first.
pub fn bring_forward(state: &mut AppState, id: DocumentId) {
    let named = |part: &&OpenPart| part.instance == id || part.document.id == id;
    let found = state.tabs.open_parts().filter(named).max_by_key(|part| part.changed).map(|part| part.instance);
    if let Some(instance) = found {
        take_in_hand(state, instance);
    }
}

/// The tab that has this assembly already, with changes of its own or as this file has it. A drawing
/// asks for its assembly while the user may be opening or restoring that too.
pub(crate) fn has_assembly(state: &AppState, doc: &soliddraft_assembly::AssemblyDocument) -> Option<DocumentId> {
    let same = |s: &&AssemblySession| s.doc.id() == doc.id() && same_files(s.doc.path(), doc.path());
    let open = assemblies(state).find(same)?;
    (open.doc.is_unsaved() || open.doc.revision() == doc.revision()).then_some(open.instance)
}

/// Shows `doc` without closing anything. It takes the place of the blank part the window starts
/// with, or of an unchanged copy of its own file, which it reads again; else it takes a tab of its
/// own, so no work is lost and no document inherits another's view.
pub fn arrive(state: &mut AppState, doc: Document) {
    // An open sketch or editor ends first, however the part arrives.
    state.end_document_views();
    let same = |open: &Document| {
        !open.dirty && open.model().id() == doc.model().id() && same_files(open.path.as_deref(), doc.path.as_deref())
    };
    let waits = state.tabs.parts().find(|part| same(&part.doc)).map(|part| part.doc.instance());
    if let Some(id) = waits.filter(|_| !same(&state.doc)) {
        take_in_hand(state, id);
    }
    let replaces_blank = retire_blank(state) || untouched(&state.doc);
    let reloads = same(&state.doc);
    if reloads {
        state.doc = doc;
    } else if replaces_blank {
        state.viewport = fresh_view(state);
        state.doc = doc;
    } else {
        park(state, doc);
    }
    state.tabs.order = ordered(state);
}

/// Puts the part in hand back in its tab and takes `doc` in hand, in a tab of its own.
pub fn park(state: &mut AppState, doc: Document) {
    state.tabs.order = ordered(state);
    let viewport = fresh_view(state);
    put_back_part(state, doc, viewport);
    state.tabs.order = ordered(state);
    tell(state);
}

/// Shows an assembly that was opened or made, in a tab of its own. One read again from the file of
/// an unchanged tab takes that tab.
pub(crate) fn arrive_assembly(state: &mut AppState, session: AssemblySession) {
    state.tabs.order = ordered(state);
    let same = |s: &&AssemblySession| {
        !s.doc.is_dirty() && s.doc.id() == session.doc.id() && same_files(s.doc.path(), session.doc.path())
    };
    let again = assemblies(state).find(same).map(|s| s.instance);
    if let Some(id) = again {
        take_in_hand(state, id);
        let mut old = std::mem::take(&mut state.assembly);
        state.assembly.take_window(&mut old);
    }
    let timeline = state.assembly.timeline.for_another();
    let mut next = AssemblyState::default();
    (next.session, next.timeline) = (Some(session), timeline);
    put_back_assembly(state, next);
    set_front(state, Tab::Assembly);
    state.tabs.order = ordered(state);
    tell(state);
}

/// Shows a drawing that was opened or made, as [`arrive_assembly`] does an assembly.
pub(crate) fn arrive_drawing(state: &mut AppState, session: DrawingSession) {
    state.tabs.order = ordered(state);
    let same = |s: &&DrawingSession| {
        !s.doc.dirty && s.doc.id == session.doc.id && same_files(s.doc.path.as_deref(), session.doc.path.as_deref())
    };
    let again = drawings(state).find(same).map(|s| s.instance);
    if let Some(id) = again {
        take_in_hand(state, id);
        let mut old = std::mem::take(&mut state.drawing);
        state.drawing.take_window(&mut old);
    }
    put_back_drawing(state, DrawingState { session: Some(session), ..DrawingState::default() });
    set_front(state, Tab::Drawing);
    take_along(state);
    state.tabs.order = ordered(state);
    tell(state);
}

/// Whether two documents are in one file, however its path is written. Those in no file are not.
fn same_files(a: Option<&Path>, b: Option<&Path>) -> bool {
    let real = |path: &Path| std::fs::canonicalize(path).ok();
    a.zip(b).is_some_and(|(a, b)| a == b || real(a).is_some_and(|a| Some(a) == real(b)))
}

/// An open document as its file has it.
struct Filed<'a> {
    id: DocumentId,
    document: DocumentId,
    path: Option<&'a Path>,
    revision: Option<ContentHash>,
    /// It has changes that are not in the file.
    changed: bool,
}

fn filed(state: &AppState) -> impl Iterator<Item = Filed<'_>> {
    let parts = std::iter::once(&state.doc).chain(state.tabs.parts().map(|part| &part.doc)).map(|doc| Filed {
        id: doc.instance(),
        document: doc.model().id(),
        path: doc.path.as_deref(),
        revision: Some(doc.digest()),
        changed: doc.dirty,
    });
    let assemblies = assemblies(state).map(|s| Filed {
        id: s.instance,
        document: s.doc.id(),
        path: s.doc.path(),
        revision: Some(s.doc.revision()),
        changed: s.doc.is_dirty(),
    });
    let drawings = drawings(state).map(|s| Filed {
        id: s.instance,
        document: s.doc.id,
        path: s.doc.path.as_deref(),
        revision: s.doc.saved_revision.clone(),
        changed: s.doc.dirty,
    });
    parts.chain(assemblies).chain(drawings)
}

/// Goes to the tab that holds the file at `path`, and says so. False when the file is to be read: no
/// tab holds it, or the file was changed since an unchanged tab read it, which then takes it in.
pub(crate) fn show_file(state: &mut AppState, path: &Path) -> bool {
    let Some(tab) = filed(state).find(|tab| same_files(tab.path, Some(path))) else { return false };
    let (id, changed, revision) = (tab.id, tab.changed, tab.revision);
    if !changed && soliddraft_document::identify_file(path).ok().map(|file| file.revision) != revision {
        show(state, id);
        return false;
    }
    say_open(state, id, changed);
    true
}

/// Refuses reading the file at `path` for a tool when a tab holds it with changes that are not saved.
/// That tab comes to the front.
pub(crate) fn give_way(state: &mut AppState, path: &Path) -> Result<(), String> {
    let Some(id) = filed(state).find(|tab| tab.changed && same_files(tab.path, Some(path))).map(|tab| tab.id) else {
        return Ok(());
    };
    show(state, id);
    let title = listed(state, id).map(|tab| tab.title).unwrap_or_default();
    Err(format!("{title} is open with changes that are not saved, so its file was not read. It is in front now."))
}

/// [`show_file`] for a file handed over as bytes, which has no path to know it by.
pub(crate) fn show_document(state: &mut AppState, document: DocumentId, revision: &ContentHash) -> bool {
    let same = |tab: &Filed<'_>| tab.document == document && (tab.changed || tab.revision.as_ref() == Some(revision));
    let Some((id, changed)) = filed(state).find(same).map(|tab| (tab.id, tab.changed)) else { return false };
    say_open(state, id, changed);
    true
}

fn say_open(state: &mut AppState, id: DocumentId, changed: bool) {
    show(state, id);
    let title = listed(state, id).map(|tab| tab.title).unwrap_or_default();
    let more = if changed { ", with changes that are not saved" } else { "" };
    state.note(format!("{title} is open already{more}"), NoteKind::Info);
}

/// A new part for New part: the blank one the window starts with while nothing was done with it,
/// else a blank one in a tab of its own.
pub fn new_part(state: &mut AppState) {
    state.end_document_views();
    if state.tabs.blank == Some(state.doc.instance()) && untouched(&state.doc) {
        state.tabs.blank = None;
        state.viewport = fresh_view(state);
        state.doc = crate::startup::new_document();
        set_front(state, Tab::Viewport);
        state.note("New part", NoteKind::Info);
    } else {
        open_new_part(state);
    }
}

/// Shows a blank part in a new tab.
pub fn open_new_part(state: &mut AppState) {
    // A blank part with no tab is the new part.
    let blank = blank_is_hidden(state);
    state.tabs.blank = None;
    state.start = None;
    state.chat.preview = None;
    state.import_dialog = None;
    state.scan = Default::default();
    let name = if blank {
        state.doc.name.clone()
    } else {
        state.tabs.next_number = state.tabs.next_number.max(state.tabs.parts().count() + 1) + 1;
        let name = format!("Part{}", state.tabs.next_number);
        park(state, Document::new(&name, crate::startup::kernel()));
        name
    };
    set_front(state, Tab::Viewport);
    state.note(format!("Opened new tab {name}"), NoteKind::Info);
}

/// Closes the tab `id`, dropping what it holds. The tab beside it comes to the front when it was
/// there. Returns true when no document is left open.
pub fn close(state: &mut AppState, id: DocumentId) -> bool {
    let tabs = list(state);
    let Some(at) = tabs.iter().position(|tab| tab.id == id) else { return tabs.is_empty() };
    let was_front = tabs[at].in_front;
    let beside = tabs.get(at + 1).or_else(|| at.checked_sub(1).and_then(|before| tabs.get(before))).map(|tab| tab.id);
    let tab = tab_of(tabs[at].kind);
    if in_hand(state, tab) == Some(id) {
        // The one of its kind that was in hand last takes its place.
        let last = state.tabs.waiting.iter().rposition(|waiting| tab_of(waiting.kind()) == tab);
        let next = last.map(|at| state.tabs.waiting.remove(at));
        drop_from_hand(state, tab, next);
    } else {
        state.tabs.waiting.retain(|waiting| waiting.id() != Some(id));
    }
    state.tabs.order = ordered(state);
    match beside {
        Some(beside) if was_front => show(state, beside),
        Some(_) => {}
        None => set_front(state, Tab::Viewport),
    }
    crate::assembly::members::keep_unsaved_of_open(state);
    tell(state);
    beside.is_none()
}

/// Lets go of the document of this kind that is in hand, for `next` or nothing in its place. A
/// blank part stands in for the last part.
fn drop_from_hand(state: &mut AppState, tab: Tab, next: Option<Waiting>) {
    match tab {
        Tab::Viewport => {
            state.end_document_views();
            match next {
                Some(Waiting::Part(part)) => {
                    (state.doc, state.viewport, state.display_unit) = (part.doc, part.viewport, part.unit);
                    state.viewport.appearance = state.appearance.clone();
                }
                _ => {
                    state.doc = crate::startup::new_document();
                    state.tabs.blank = Some(state.doc.instance());
                    // It does not take over the view of the one that was closed.
                    state.viewport = fresh_view(state);
                }
            }
        }
        Tab::Assembly => {
            let next = match next {
                Some(Waiting::Assembly(assembly)) => *assembly,
                _ => AssemblyState::default(),
            };
            let mut old = std::mem::replace(&mut state.assembly, next);
            state.assembly.take_window(&mut old);
            state.assembly.active = false;
            if let Some(s) = state.assembly.session.as_mut() {
                s.show_again();
            }
        }
        Tab::Drawing => {
            let next = match next {
                Some(Waiting::Drawing(drawing)) => *drawing,
                _ => DrawingState::default(),
            };
            let mut old = std::mem::replace(&mut state.drawing, next);
            state.drawing.take_window(&mut old);
            state.drawing.active = false;
        }
    }
}

/// The open documents for `model_summary`, in the order of their tabs.
pub(crate) fn summary(state: &AppState) -> Value {
    let paths: Vec<_> = filed(state).map(|tab| (tab.id, tab.path)).collect();
    let row = |tab: Listed| {
        let file = paths.iter().find(|(id, _)| *id == tab.id).and_then(|(_, path)| *path);
        json!({ "name": tab.title, "kind": tab.kind, "file": file, "unsaved": tab.unsaved, "in_front": tab.in_front })
    };
    list(state).into_iter().map(row).collect()
}

/// Shows the open document the `show_document` tool names, by its tab or its file. Its title.
pub(crate) fn show_named(state: &mut AppState, input: &Value) -> Result<String, String> {
    let name = input["name"].as_str().unwrap_or_default();
    let by_file = filed(state).find(|tab| same_files(tab.path, Some(Path::new(name)))).map(|tab| tab.id);
    let tabs = list(state);
    let stem = |title: &str| title.rsplit_once('.').is_some_and(|(stem, _)| stem == name);
    let named: Vec<&Listed> =
        tabs.iter().filter(|tab| by_file.map_or(tab.title == name || stem(&tab.title), |id| tab.id == id)).collect();
    match named[..] {
        [tab] => {
            show(state, tab.id);
            Ok(tab.title.clone())
        }
        [] => Err(format!("No open document is called {name}. Open are {}.", titles(&tabs))),
        _ => Err(format!("{} open documents are called {name}. Give the path of its file.", named.len())),
    }
}

fn titles(tabs: &[Listed]) -> String {
    tabs.iter().map(|tab| tab.title.as_str()).collect::<Vec<_>>().join(", ")
}

/// Refuses a tool for assemblies or for drawings when several are open and none is in front: it
/// would change whichever was shown last.
pub(crate) fn meant(state: &AppState, tool: &str) -> Result<(), String> {
    use crate::commands::Workspace;
    // This one leaves the assembly.
    if tool == "assembly_show_part" {
        return Ok(());
    }
    let (kind, tab, what) = match crate::commands::get(tool).map(|command| command.workspace) {
        Some(Workspace::Assembly) => (DocKind::Assembly, Tab::Assembly, "assemblies"),
        Some(Workspace::Drawing) => (DocKind::Drawing, Tab::Drawing, "drawings"),
        _ => return Ok(()),
    };
    if front(state) == tab {
        return Ok(());
    }
    let open: Vec<Listed> = list(state).into_iter().filter(|tab| tab.kind == kind).collect();
    if open.len() < 2 {
        return Ok(());
    }
    Err(format!("Several {what} are open: {}. Show the one you mean with show_document first.", titles(&open)))
}

/// The first answer `take` finds in an open assembly, for a caller whose work goes on in one that
/// may no longer be in hand.
pub(crate) fn answer<T>(state: &mut AppState, take: impl Fn(&mut AssemblyState) -> Option<T>) -> Option<T> {
    let waiting = state.tabs.waiting.iter_mut().filter_map(|waiting| match waiting {
        Waiting::Assembly(assembly) => Some(&mut **assembly),
        _ => None,
    });
    std::iter::once(&mut state.assembly).chain(waiting).find_map(take)
}

/// Runs `work` with each assembly that waits in hand for that long: for what goes on in an
/// assembly nobody is looking at, such as a check of its parts.
pub(crate) fn each_waiting_assembly(state: &mut AppState, mut work: impl FnMut(&mut AppState)) {
    for at in 0..state.tabs.waiting.len() {
        let Some(Waiting::Assembly(waiting)) = state.tabs.waiting.get_mut(at) else { continue };
        if !waiting.is_working() {
            continue;
        }
        std::mem::swap(&mut state.assembly, waiting);
        state.assembly.take_window(waiting);
        let front = std::mem::take(&mut state.assembly.active);
        work(state);
        let Some(Waiting::Assembly(waiting)) = state.tabs.waiting.get_mut(at) else { return };
        std::mem::swap(&mut state.assembly, waiting);
        state.assembly.take_window(waiting);
        state.assembly.active = front;
    }
}

/// Lets the window's blank part go now that a file takes its place, whatever way it was opened: a
/// waiting one is closed, and true says the part in hand is that blank one, which the opened part
/// then replaces.
fn retire_blank(state: &mut AppState) -> bool {
    let Some(blank) = state.tabs.blank.take() else { return false };
    let is_blank = |doc: &Document| doc.instance() == blank && untouched(doc);
    state.tabs.waiting.retain(|waiting| !matches!(waiting, Waiting::Part(part) if is_blank(&part.doc)));
    is_blank(&state.doc)
}

/// True while the window's blank part has no tab: it is the only part, nothing was done with it,
/// and an assembly or a drawing is in front.
fn blank_is_hidden(state: &AppState) -> bool {
    state.tabs.parts().next().is_none()
        && state.tabs.blank == Some(state.doc.instance())
        && untouched(&state.doc)
        && front(state) != Tab::Viewport
}

/// The view a document that was not shown before starts with: the window's choices of how
/// things are drawn, and a camera of its own.
fn fresh_view(state: &AppState) -> ViewportState {
    let mut view = ViewportState::default();
    view.appearance = state.appearance.clone();
    view.preset = state.viewport.preset;
    view.references = state.viewport.references;
    view.grid_style = state.viewport.grid_style;
    view.scene = state.viewport.scene;
    view.display = state.viewport.display;
    view.camera.fit_framed(None);
    view
}

/// True for a part nothing was ever done with.
fn untouched(doc: &Document) -> bool {
    doc.path.is_none() && !doc.dirty && doc.features.is_empty()
}

/// The name of the part's file, which leaves out the size a standard part's name has. A
/// part with no file yet is called by its whole name.
fn part_title(doc: &Document) -> String {
    match &doc.path {
        Some(path) => {
            let extension = path.extension().and_then(|e| e.to_str()).unwrap_or(file::EXTENSION);
            format!("{}.{extension}", doc.file_name())
        }
        None => format!("{}.{}", doc.name, file::EXTENSION),
    }
}

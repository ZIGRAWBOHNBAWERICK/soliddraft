//! What Measure holds while it is open: the picks, the things they name and the answer. The
//! part, the assembly and the drawing share it, so they answer alike.

use super::answer::{self, Answer};
use super::job::{self, Home, Job, Look, Picture, Side};
use super::thing::{self, Lasting, Stand, Thing};
use super::{components, sheet};
use crate::document::Selection;
use crate::state::{AppState, DisplayUnit};
use egui::Pos2;
use serde::{Deserialize, Serialize};
use soliddraft_assembly::{DisplayMesh, KernelSource, OccurrencePath};
use soliddraft_drawing::{Attach, Curve2, ViewId};
use soliddraft_kernel_api::{EdgeId, FaceId, MeasuredEntity, PairReading, Vec3, VertexId, read_pair};
use std::sync::Arc;

/// Where on a component's part a pick landed, by what is drawn there.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Spot {
    /// A face, by its place in the display mesh.
    Face(u32),
    /// An edge, by its place in the display mesh.
    Edge(u32),
    /// A corner: the first or the `last` end of the edge at that place, in the part's own frame.
    Corner { edge: u32, last: bool, at: Vec3 },
}

impl Spot {
    /// What it is, before anything says which of its body's it is.
    pub(super) fn stand_in(self) -> MeasuredEntity {
        match self {
            Self::Face(_) => MeasuredEntity::Face(FaceId::from_raw(0)),
            Self::Edge(_) => MeasuredEntity::Edge(EdgeId::from_raw(0)),
            Self::Corner { .. } => MeasuredEntity::Vertex(VertexId::from_raw(0)),
        }
    }
}

/// One thing picked to measure.
#[derive(Clone, Debug, PartialEq)]
pub enum Pick {
    /// A face, edge or corner of the open part, or a straight edge's midpoint.
    Part { selection: Selection, midpoint: bool, near: Option<Vec3> },
    /// A face, edge or corner of a component. `near` is where it was clicked, in the part's
    /// own frame, and `name` the face's lasting name, or empty.
    Component { path: OccurrencePath, spot: Spot, name: String, near: Vec3 },
    /// A line of a drawing view, or one of its ends, by its place in the view and as it is there.
    Sheet { view: ViewId, curve: usize, end: Option<Attach>, line: Box<Curve2> },
}

impl Pick {
    pub fn part(selection: Selection) -> Self {
        Self::Part { selection, midpoint: false, near: None }
    }
}

/// A thing already worked out, for the picture it was worked out on.
#[derive(Clone)]
struct Held {
    pick: Pick,
    version: [u64; 3],
    thing: Arc<Thing>,
    /// It was looked for on its own part. Until then it is as it is drawn.
    settled: bool,
    /// What finds it again in the open part, once that is finished.
    name: Option<Lasting>,
}

/// What an answer was read from.
#[derive(Clone, PartialEq)]
struct Read {
    picks: Vec<Pick>,
    versions: Vec<[u64; 3]>,
    stands: Vec<Stand>,
    unit: DisplayUnit,
    quick: bool,
}

#[derive(Default)]
pub struct State {
    pub open: bool,
    /// Up to two picks, in order. A third replaces the second.
    pub picks: Vec<Pick>,
    held: Vec<Held>,
    read: Option<Read>,
    /// The component's picture each pick was read from. A picture kept here keeps its address,
    /// which is what its version is.
    pictures: Vec<Option<Arc<DisplayMesh>>>,
    /// What finds the edge or corner under the pointer in an assembly.
    pub(super) aimers: super::aim::Aimers,
    pub(super) answer: Option<Result<Answer, String>>,
    /// What is still being worked out beside the window. Its answer takes the shown one's place.
    working: Option<Job>,
    /// Where the card takes clicks while it lets others through.
    pub(super) targets: Vec<egui::Rect>,
    /// Whether X, Y and Z show, once the user chose. Until then points show them and other
    /// pairs do not.
    pub(super) along: Option<bool>,
    /// Where the last pick was clicked, which is where the answer shows.
    pub(super) at: Option<Pos2>,
    /// The part's selection last frame, so one made elsewhere restarts the picks.
    seen: Option<Selection>,
    /// The open part's shape last frame. When that changes, a new selection is the part's doing.
    shape: Option<[u64; 3]>,
    /// The hovered edge's midpoint the pointer is on this frame.
    pub target: Option<(EdgeId, [f64; 3])>,
    pub(super) midpoints: Vec<super::hover::Midpoint>,
    /// Another tool that takes clicks was open last frame. One opened since takes over.
    other_tool: bool,
    pub(super) name: String,
    pub(super) check: String,
    pub(super) error: Option<String>,
    /// Track the angle rather than the distance.
    pub(super) track_angle: bool,
}

impl State {
    /// Adds a pick, clicked at `at`.
    pub fn pick(&mut self, pick: Pick, at: Option<Pos2>) {
        if self.picks.len() == 2 {
            self.picks[1] = pick;
        } else {
            self.picks.push(pick);
        }
        self.at = at;
        self.error = None;
    }

    pub fn clear(&mut self) {
        self.picks.clear();
        self.held.clear();
        self.pictures.clear();
        (self.read, self.answer, self.at, self.error) = (None, None, None, None);
        self.working = None;
    }

    /// Whether a closer answer is on its way.
    pub fn is_working(&self) -> bool {
        self.working.is_some()
    }

    /// Ends the work on a closer answer. The one shown stays.
    pub fn stop(&mut self) {
        self.working = None;
    }

    /// Lets go of what was picked, when the part or the document under it changed.
    pub(crate) fn release_picks(&mut self) {
        self.clear();
        self.target = None;
        self.seen = None;
    }

    /// Opens or closes Measure. A new session starts empty, X, Y and Z back to their start.
    pub fn toggle(&mut self) {
        let open = !self.open;
        *self = Self { open, ..Self::default() };
        if !open {
            job::end();
        }
    }

    /// What Measure says now.
    pub fn answer(&self) -> Option<&Answer> {
        self.answer.as_ref()?.as_ref().ok()
    }

    /// Whether the answer shows X, Y and Z.
    pub fn shows_along(&self) -> bool {
        self.along.unwrap_or_else(|| self.answer().is_some_and(|a| a.points))
    }

    /// The things the picks name, as last worked out.
    pub(super) fn things(&self) -> impl Iterator<Item = (&Arc<Thing>, Stand)> {
        let stands = self.read.iter().flat_map(|r| r.stands.iter().copied());
        self.picks
            .iter()
            .filter_map(|pick| self.held.iter().find(|h| h.pick == *pick).map(|h| &h.thing))
            .zip(stands.chain(std::iter::repeat(Stand::default())))
    }

    /// One line for the bar: the answer, why there is none, or what to do.
    pub fn bar(&self) -> String {
        match &self.answer {
            Some(Ok(answer)) if self.is_working() => format!("{}  ·  {WORKING}", answer.bar(self.shows_along())),
            Some(Ok(answer)) => answer.bar(self.shows_along()),
            Some(Err(why)) => why.clone(),
            None => "Click a face, edge or corner. Click a second for the distance and angle".into(),
        }
    }
}

/// What is said while a closer answer is on its way.
pub(super) const WORKING: &str = "Working it out…";

/// Whether clicks in the view are Measure's.
pub(crate) fn takes_clicks(state: &AppState) -> bool {
    state.measure.open && !state.in_sketch() && state.editor.is_none()
}

fn other_tool(state: &AppState) -> bool {
    if state.assembly.is_active() {
        let a = &state.assembly;
        a.mate.open || a.part_ops.open.is_some() || a.cuts.open.is_some() || a.screws.open
    } else if state.drawing.is_active() {
        state.drawing.session.as_ref().is_some_and(|s| s.tool != crate::drawing::DrawingTool::Select)
    } else {
        false
    }
}

/// Follows a part selection made elsewhere, as in the tree or by a right-click. A change of the
/// part numbers its faces anew and moves the selection with them, which chooses nothing.
fn follow_selection(state: &mut AppState) {
    let selection = state.doc.selection;
    let shape = Some(part_version(state));
    if std::mem::replace(&mut state.measure.shape, shape) != shape && !state.measure.picks.is_empty() {
        state.measure.seen = selection;
    }
    let m = &mut state.measure;
    if selection == m.seen {
        return;
    }
    m.seen = selection;
    match selection {
        Some(s @ (Selection::Edge(_) | Selection::Face(_) | Selection::Vertex(_))) => {
            if !m.picks.iter().any(|p| matches!(p, Pick::Part { selection, .. } if *selection == s)) {
                m.clear();
                m.picks = vec![Pick::part(s)];
            }
        }
        None => m.clear(),
        // A feature or sketch chosen beside the picks leaves the answer standing.
        Some(_) => {}
    }
}

/// Keeps each pick on what it was made on when its picture is another than it was: by the name
/// the part has for it, by the very triangles that were drawn, as the line of the same edge.
/// Whether every pick could be kept. A place in a list says nothing across a change.
fn follow_changes(state: &mut AppState) -> bool {
    let Some(read) = &state.measure.read else { return true };
    let mut picks = state.measure.picks.clone();
    let mut held = state.measure.held.clone();
    for (i, pick) in picks.iter_mut().enumerate() {
        let known = read.picks.get(i) == Some(&*pick);
        if !known || read.versions[i] == version(state, pick) {
            continue;
        }
        let of_pick = held.iter_mut().find(|held| held.pick == *pick);
        let kept = match pick {
            Pick::Part { selection, .. } => match of_pick.as_ref().and_then(|held| held.name.as_ref()) {
                // Until the part is finished nobody knows what its faces are called.
                Some(_) if !thing::settled(&state.doc) => true,
                Some(name) => name.find(&state.doc).map(|found| *selection = found).is_some(),
                // One revision in one state has one set of faces, however finely they are drawn.
                None => {
                    let ([was, _, open], [now, _, still]) = (read.versions[i], part_version(state));
                    (was, open) == (now, still)
                }
            },
            Pick::Component { path, spot, name, .. } => {
                components::again(state, state.measure.pictures.get(i).and_then(Option::as_ref), path, spot, name)
            }
            Pick::Sheet { view, curve, end, line } => sheet::again(state, *view, curve, *end, line),
        };
        if !kept {
            return false;
        }
        if let Some(held) = of_pick {
            held.pick = pick.clone();
        }
    }
    // The part's selection was moved by what its faces are labelled. The pick knows better.
    let was = state
        .measure
        .picks
        .iter()
        .position(|pick| matches!(pick, Pick::Part { selection, .. } if state.measure.seen == Some(*selection)));
    if let Some(Pick::Part { selection, .. }) = was.map(|at| &picks[at])
        && picks != state.measure.picks
    {
        state.doc.selection = Some(*selection);
    }
    (state.measure.picks, state.measure.held) = (picks, held);
    true
}

/// Works out the answer to the picks. Runs once a frame in every workspace; it reads
/// nothing again until a pick, the shape or a placement changes. What is drawn answers at
/// once. What needs a part built or the kernel asked is worked out beside the window.
pub(crate) fn update(state: &mut AppState, ctx: &egui::Context, dragging: bool) {
    if !state.measure.open {
        return;
    }
    let other = other_tool(state);
    if other && !state.measure.other_tool {
        state.measure.toggle();
        return;
    }
    state.measure.other_tool = other;
    let (assembly, drawing) = (state.assembly.is_active(), state.drawing.is_active());
    let here = |pick: &Pick| match pick {
        Pick::Part { .. } => !assembly && !drawing,
        Pick::Component { path, .. } => {
            assembly && state.assembly.session.as_ref().is_some_and(|s| s.doc.table().find(path).is_some())
        }
        Pick::Sheet { view, .. } => {
            drawing && state.drawing.session.as_ref().is_some_and(|s| s.sheet().view(*view).is_some())
        }
    };
    if !state.measure.picks.iter().all(here) {
        state.measure.clear();
    } else if !follow_changes(state) {
        state.measure.clear();
        // What the part selected in its place is another thing, which nobody clicked.
        state.measure.seen = state.doc.selection;
    }
    if !assembly && !drawing {
        follow_selection(state);
    }
    let picks = state.measure.picks.clone();
    if picks.is_empty() {
        (state.measure.answer, state.measure.read) = (None, None);
        return;
    }
    let versions: Vec<_> = picks.iter().map(|pick| version(state, pick)).collect();
    let stands: Vec<_> = picks.iter().map(|pick| components::stand(state, pick)).collect();
    let mut read = Read {
        picks: picks.clone(),
        versions: versions.clone(),
        stands: stands.clone(),
        unit: state.display_unit,
        quick: false,
    };
    if state.measure.read.as_ref() == Some(&read) {
        if let Some(job) = &state.measure.working {
            let look = job.look();
            take(state, look);
        }
        return;
    }
    // While a part is dragged the answer follows on what is known. The rest is worked out when
    // it is let go.
    read.quick = dragging;
    if state.measure.read.as_ref() == Some(&read) {
        return;
    }
    state.measure.working = None;
    let looked: Vec<Result<Held, String>> = picks
        .iter()
        .zip(&versions)
        .map(|(pick, version)| {
            let held = state.measure.held.iter().find(|h| h.pick == *pick && h.version == *version);
            if let Some(held) = held {
                return Ok(held.clone());
            }
            let mut name = state.measure.held.iter().find(|h| h.pick == *pick).and_then(|h| h.name.clone());
            let (thing, settled) = match pick {
                Pick::Part { selection, midpoint, near } => {
                    let settled = thing::settled(&state.doc);
                    if settled {
                        name = Lasting::of(&state.doc, *selection);
                    }
                    let thing = thing::of_part(&state.doc, *selection, *midpoint, *near);
                    // A part that is still building draws its old faces, or none yet.
                    (thing.map_err(|why| if settled { why } else { WORKING.into() })?, true)
                }
                Pick::Component { path, spot, near, .. } => (components::thing(state, path, *spot, *near)?, false),
                Pick::Sheet { view, curve, end, .. } => (sheet::thing(state, *view, *curve, *end)?, true),
            };
            Ok(Held { pick: pick.clone(), version: *version, thing: Arc::new(thing), settled, name })
        })
        .collect();
    // One that cannot be read now keeps its name for when it can.
    let unread = |held: &Held| picks.contains(&held.pick) && !looked.iter().flatten().any(|l| l.pick == held.pick);
    let waiting: Vec<_> = state.measure.held.drain(..).filter(unread).collect();
    state.measure.held = looked.iter().flatten().cloned().chain(waiting).collect();
    state.measure.read = Some(read);
    state.measure.pictures = pictures(state, &picks);
    let mut things = Vec::new();
    for held in looked {
        match held {
            Ok(held) => things.push(held.thing),
            Err(why) => {
                state.measure.answer = Some(Err(why));
                return;
            }
        }
    }
    if drawing {
        things = match sheet::together(state, things) {
            Ok(things) => things,
            Err(why) => {
                state.measure.answer = Some(Err(why));
                return;
            }
        };
    }
    let reading = match (&things[..], &stands[..]) {
        ([a, b], [s, t]) => read_pair(&a.placed(*s).shape, &b.placed(*t).shape, None),
        _ => None,
    };
    say(state, &things, &stands, reading.as_ref());
    if !dragging {
        ask(state, ctx, &things, &stands, reading.as_ref());
    }
}

/// The component's picture each pick is on.
fn pictures(state: &AppState, picks: &[Pick]) -> Vec<Option<Arc<DisplayMesh>>> {
    let picture = |pick: &Pick| match pick {
        Pick::Component { path, .. } => components::picture(state, path),
        Pick::Part { .. } | Pick::Sheet { .. } => None,
    };
    picks.iter().map(picture).collect()
}

/// Shows the answer to the things as they are known.
fn say(state: &mut AppState, things: &[Arc<Thing>], stands: &[Stand], reading: Option<&PairReading>) {
    let unit = state.display_unit;
    let mut answer = match (things, reading) {
        ([one], _) => Ok(answer::single(one, stands[0], unit)),
        ([a, b], Some(reading)) => Ok(answer::pair(a, b, reading, unit)),
        _ => Err("There is nothing to measure".to_owned()),
    };
    if let (Ok(answer), true) = (&mut answer, state.drawing.is_active()) {
        sheet::finish(answer, &state.measure.picks);
    }
    state.measure.answer = Some(answer);
}

/// Starts on what the window does not know yet: the components' own faces and edges, and a
/// distance their shapes leave open, which their kernel may settle.
fn ask(
    state: &mut AppState,
    ctx: &egui::Context,
    things: &[Arc<Thing>],
    stands: &[Stand],
    reading: Option<&PairReading>,
) {
    let picks = &state.measure.picks;
    // A thing that is not on its own body here may still be on a worker's.
    let held = |thing: &Thing, pick: &Pick| thing.source.is_some() || matches!(pick, Pick::Component { .. });
    let unknown = state.measure.held.iter().any(|held| !held.settled);
    let open = reading.is_some_and(PairReading::is_open);
    if !unknown && !(open && things.iter().zip(picks).all(|(thing, pick)| held(thing, pick))) {
        return;
    }
    let sides: Vec<Side> = things
        .iter()
        .zip(picks)
        .zip(stands)
        .map(|((thing, pick), stand)| {
            let home = match (&thing.source, pick) {
                (Some(_), _) => Home::Held,
                (None, Pick::Component { path, .. }) => components::home(state, path),
                _ => Home::Drawn,
            };
            let picture = match pick {
                Pick::Component { path, spot, name, .. } => Picture {
                    spot: *spot,
                    samples: components::picture(state, path)
                        .map_or(Vec::new(), |mesh| components::drawn(&mesh, *spot)),
                    name: name.clone(),
                },
                _ => Picture { spot: Spot::Face(0), samples: Vec::new(), name: String::new() },
            };
            Side { home, picture, thing: thing.clone(), stand: *stand }
        })
        .collect();
    if sides.iter().all(|side| matches!(side.home, Home::Drawn)) {
        return;
    }
    let file = || state.doc.model().snapshot().encode().ok().map(|(_, part)| part);
    let job = job::start(sides, file, state.doc.kernel().clone(), ctx);
    let look = job.as_ref().map(Job::first_look);
    state.measure.working = job;
    if let Some(look) = look {
        take(state, look);
    }
}

/// Takes what was worked out in place of what is shown.
fn take(state: &mut AppState, look: Look) {
    let found = match look {
        Look::Working => return,
        Look::Ended => {
            state.measure.working = None;
            return;
        }
        Look::Found(found) => found,
    };
    state.measure.working = None;
    if let Some(session) = state.assembly.session.as_mut() {
        for (definition, part, kernel) in &found.built {
            session.doc.keep_exact(*definition, part.clone(), &KernelSource::new(kernel.clone()));
        }
    }
    for (held, thing) in state.measure.held.iter_mut().zip(&found.things) {
        (held.thing, held.settled) = (thing.clone(), true);
    }
    let stands = state.measure.read.as_ref().map(|read| read.stands.clone()).unwrap_or_default();
    say(state, &found.things, &stands, found.reading.as_ref());
}

/// What the picture a pick was made on is known by: another shape has another version.
fn version(state: &AppState, pick: &Pick) -> [u64; 3] {
    match pick {
        Pick::Part { .. } => part_version(state),
        Pick::Component { path, .. } => [components::mesh_version(state, path), 0, 0],
        Pick::Sheet { .. } => {
            [state.drawing.session.as_ref().map_or(0, |s| s.doc.edits), state.doc.mesh_version, state.doc.revision()]
        }
    }
}

fn part_version(state: &AppState) -> [u64; 3] {
    [state.doc.revision(), state.doc.mesh_version, u64::from(!thing::settled(&state.doc))]
}

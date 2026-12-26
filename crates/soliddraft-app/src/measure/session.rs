//! What Measure holds while it is open: the picks, the things they name and the answer. The
//! part, the assembly and the drawing share it, so they answer alike.

use super::answer::{self, Answer};
use super::thing::{self, Stand, Thing};
use super::{components, sheet};
use crate::document::Selection;
use crate::state::AppState;
use egui::Pos2;
use soliddraft_assembly::OccurrencePath;
use soliddraft_drawing::{Attach, ViewId};
use soliddraft_kernel_api::{EdgeId, Vec3};
use std::sync::Arc;

/// Where on a component's part a pick landed, by what is drawn there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Spot {
    /// A face, by its place in the display mesh.
    Face(u32),
    /// An edge, by its place in the display mesh.
    Edge(u32),
    /// A corner, in the part's own frame.
    Corner(Vec3),
}

/// One thing picked to measure.
#[derive(Clone, Debug, PartialEq)]
pub enum Pick {
    /// A face, edge or corner of the open part, or a straight edge's midpoint.
    Part { selection: Selection, midpoint: bool, near: Option<Vec3> },
    /// A face, edge or corner of a component. `near` is where it was clicked, in the part's
    /// own frame.
    Component { path: OccurrencePath, spot: Spot, near: Vec3 },
    /// A line of a drawing view, or one of its ends.
    Sheet { view: ViewId, curve: usize, end: Option<Attach> },
}

impl Pick {
    pub fn part(selection: Selection) -> Self {
        Self::Part { selection, midpoint: false, near: None }
    }
}

/// A thing already worked out, for the picture it was worked out on.
struct Held {
    pick: Pick,
    version: [u64; 3],
    thing: Arc<Thing>,
}

/// What an answer was read from.
#[derive(Clone, PartialEq)]
struct Read {
    picks: Vec<Pick>,
    versions: Vec<[u64; 3]>,
    stands: Vec<Stand>,
    quick: bool,
}

#[derive(Default)]
pub struct State {
    pub open: bool,
    /// Up to two picks, in order. A third replaces the second.
    pub picks: Vec<Pick>,
    held: Vec<Held>,
    read: Option<Read>,
    pub(super) answer: Option<Result<Answer, String>>,
    /// Whether X, Y and Z show, once the user chose. Until then points show them and other
    /// pairs do not.
    pub(super) along: Option<bool>,
    /// Where the last pick was clicked, which is where the answer shows.
    pub(super) at: Option<Pos2>,
    /// The part's selection last frame, so one made elsewhere restarts the picks.
    seen: Option<Selection>,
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
        (self.read, self.answer, self.at, self.error) = (None, None, None, None);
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
            Some(Ok(answer)) => answer.bar(self.shows_along()),
            Some(Err(why)) => why.clone(),
            None => "Click a face, edge or corner. Click a second for the distance and angle".into(),
        }
    }
}

/// Whether clicks in the view are Measure's.
pub(crate) fn takes_clicks(state: &AppState) -> bool {
    state.measure.open && !state.in_sketch() && state.editor.is_none()
}

fn other_tool(state: &AppState) -> bool {
    if state.assembly.is_active() {
        let a = &state.assembly;
        a.mate.open || a.part_ops.open.is_some() || a.cuts.open.is_some()
    } else if state.drawing.is_active() {
        state.drawing.session.as_ref().is_some_and(|s| s.tool != crate::drawing::DrawingTool::Select)
    } else {
        false
    }
}

/// Follows a part selection made elsewhere, as in the tree or by a right-click.
fn follow_selection(state: &mut AppState) {
    let selection = state.doc.selection;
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

/// Works out the answer to the picks. Runs once a frame in every workspace; it reads
/// nothing again until a pick, the shape or a placement changes.
pub(crate) fn update(state: &mut AppState, dragging: bool) {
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
    if !assembly && !drawing {
        follow_selection(state);
    }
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
    }
    let picks = state.measure.picks.clone();
    if picks.is_empty() {
        (state.measure.answer, state.measure.read) = (None, None);
        return;
    }
    let versions: Vec<_> = picks.iter().map(|pick| version(state, pick)).collect();
    let stands: Vec<_> = picks.iter().map(|pick| components::stand(state, pick)).collect();
    let mut read = Read { picks: picks.clone(), versions: versions.clone(), stands: stands.clone(), quick: false };
    if state.measure.read.as_ref() == Some(&read) {
        return;
    }
    // While a part is dragged the answer follows on what is drawn. The kernel answers when
    // it is let go.
    read.quick = dragging;
    if state.measure.read.as_ref() == Some(&read) {
        return;
    }
    let mut things: Vec<Arc<Thing>> = Vec::new();
    let mut failed = None;
    for (pick, version) in picks.iter().zip(&versions) {
        let known = state.measure.held.iter().find(|h| h.pick == *pick && h.version == *version);
        let thing = match known {
            Some(held) => Ok(held.thing.clone()),
            None => match pick {
                Pick::Part { selection, midpoint, near } => thing::of_part(&state.doc, *selection, *midpoint, *near),
                Pick::Component { path, spot, near } => components::thing(state, path, *spot, *near),
                Pick::Sheet { view, curve, end } => sheet::thing(state, *view, *curve, *end, false),
            }
            .map(Arc::new),
        };
        match thing {
            Ok(thing) => things.push(thing),
            Err(why) => failed = Some(why),
        }
    }
    state.measure.held = picks
        .iter()
        .zip(&versions)
        .zip(&things)
        .map(|((pick, version), thing)| Held { pick: pick.clone(), version: *version, thing: thing.clone() })
        .collect();
    state.measure.read = Some(read);
    let answer = match (failed, &things[..]) {
        (Some(why), _) => Err(why),
        (None, [one]) => Ok(answer::single(one, stands[0])),
        (None, [a, b]) if drawing => sheet::pair(state, a, b),
        (None, [a, b]) => {
            answer::pair((a, stands[0]), (b, stands[1]), !dragging, false).ok_or("There is nothing to measure".into())
        }
        _ => Err("There is nothing to measure".into()),
    };
    state.measure.answer = Some(answer);
}

/// What the picture a pick was made on is known by: another shape has another version.
fn version(state: &AppState, pick: &Pick) -> [u64; 3] {
    match pick {
        Pick::Part { .. } => [state.doc.revision(), state.doc.mesh_version, u64::from(state.doc.proof_pending())],
        Pick::Component { path, .. } => [components::mesh_version(state, path), 0, 0],
        Pick::Sheet { .. } => {
            [state.drawing.session.as_ref().map_or(0, |s| s.doc.edits), state.doc.mesh_version, state.doc.revision()]
        }
    }
}

//! The Mate panel. What is picked chooses the type, the part moves to show what it will do, and
//! OK keeps it and is ready for the next. The rest is reached from here too: faces held parallel, at right angles, on one plane, at a
//! distance or within limits, on one axis, tangent, hinged, mirrored, coupled, centred as
//! profiles, as a tab in a groove or a pin in a slot, two components locked together, the
//! assembly's values, what the solver says, and the conflicts a refusal named. Everything
//! goes through the same commands as the MCP tools; what is shown before OK is that command's
//! own answer.

use crate::assembly::{AssemblyState, ControllerAnimation, controller_drivers};
use crate::mates::edit::Editing;
use crate::mates::pick::MatePick;
use crate::mates::tools::rows;
use crate::mates::words;
use crate::state::{AppState, NoteKind};
use crate::theme;
use soliddraft_assembly::{
    Alignment, Assembly, AssemblyDocument, ComponentId, EndpointSelector, Mate, MateEdit, MateId, MateRefusal,
    OccurrencePath, PairMate, Reference, RefusalCode, SlotInput, WidthInput, flips, mates_for, nearest_alignment,
    sided,
};
use soliddraft_model::params::Unit;
use soliddraft_model::{DatumPlane, typed_number};
use std::collections::BTreeMap;

/// Which mate the panel adds between its picked faces.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Family {
    Gear,
    RackAndPinion,
    Screw,
    /// The input shaft's axis, then the output shaft's: a Hooke's joint between them.
    UniversalJoint,
    Angle,
    LimitAngle,
    Coincident,
    Distance,
    Parallel,
    Perpendicular,
    /// The first two picks are the groove's faces, the last two the tab's.
    Width,
    /// Locks the components of the two picked faces together.
    Lock,
    /// Two cylinders, cones or spheres on one axis or centre.
    Concentric,
    /// A plane, then a cylinder or sphere laid against it.
    Tangent,
    /// The first two picks are the axes, the last two the planes.
    Hinge,
    /// An entity, its mirror image, then the symmetry plane.
    Symmetric,
    /// Two planes or axes whose slides are coupled by a ratio.
    LinearCoupler,
    /// A distance held between a least and a greatest value.
    LimitDistance,
    /// Two profiles, rectangles, regular polygons or circles, centred on each other.
    ProfileCenter,
    /// A wall or round end of a slot, then the pin's cylinder.
    Slot,
    /// A flat face whose outline is the path, then a ball whose centre runs along it.
    Path,
    /// The cam's flat end face, then the follower: a roller or a ball.
    Cam,
}

impl Family {
    /// Every type, the everyday ones first.
    pub const ALL: [Family; 22] = [
        Family::Coincident,
        Family::Concentric,
        Family::Tangent,
        Family::Distance,
        Family::Parallel,
        Family::Perpendicular,
        Family::LimitDistance,
        Family::Lock,
        Family::Angle,
        Family::LimitAngle,
        Family::Width,
        Family::Symmetric,
        Family::Hinge,
        Family::ProfileCenter,
        Family::Slot,
        Family::Path,
        Family::Cam,
        Family::LinearCoupler,
        Family::UniversalJoint,
        Family::Gear,
        Family::RackAndPinion,
        Family::Screw,
    ];
    /// How many of [`Self::ALL`] hold two picks and nothing more. The rest take other picks or
    /// joints, and are listed under "More types".
    const EVERYDAY: usize = 8;

    fn of(mate: PairMate) -> Family {
        match mate {
            PairMate::Coincident => Family::Coincident,
            PairMate::Concentric => Family::Concentric,
            PairMate::Tangent => Family::Tangent,
            PairMate::Distance => Family::Distance,
            PairMate::Parallel => Family::Parallel,
            PairMate::Perpendicular => Family::Perpendicular,
            PairMate::LimitDistance => Family::LimitDistance,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Family::Gear => "Gear",
            Family::RackAndPinion => "Rack and Pinion",
            Family::Screw => "Screw",
            Family::UniversalJoint => "Universal Joint",
            Family::Angle => "Angle",
            Family::LimitAngle => "Limit Angle",
            Family::Coincident => "Coincident",
            Family::Distance => "Distance",
            Family::Parallel => "Parallel",
            Family::Perpendicular => "Perpendicular",
            Family::Width => "Width",
            Family::Lock => "Lock",
            Family::Concentric => "Concentric",
            Family::Tangent => "Tangent",
            Family::Hinge => "Hinge",
            Family::Symmetric => "Symmetric",
            Family::LinearCoupler => "Linear Coupler",
            Family::LimitDistance => "Limit Distance",
            Family::ProfileCenter => "Profile Center",
            Family::Slot => "Slot",
            Family::Path => "Path",
            Family::Cam => "Cam",
        }
    }

    /// How many faces it needs.
    fn picks(self) -> usize {
        match self {
            Family::Gear | Family::Screw => 0,
            Family::RackAndPinion => 1,
            Family::Width | Family::Hinge => 4,
            Family::Angle | Family::LimitAngle | Family::Symmetric => 3,
            _ => 2,
        }
    }

    fn has_alignment(self) -> bool {
        !matches!(
            self,
            Family::Gear
                | Family::RackAndPinion
                | Family::Screw
                | Family::UniversalJoint
                | Family::Angle
                | Family::LimitAngle
                | Family::Perpendicular
                | Family::Lock
                | Family::LinearCoupler
                | Family::Path
                | Family::Cam
        )
    }
}

/// Where the panel's Width puts the tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WidthMode {
    Free,
    Centered,
    Dimension,
    Percent,
}

/// Where the panel's Slot puts the pin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotMode {
    Free,
    Center,
    Distance,
    Percent,
}

/// The Mate panel's fields.
pub struct Draft {
    pub open: bool,
    /// The mate the form changes, in place of making one.
    pub(super) editing: Option<Editing>,
    /// A mate was just accepted and nothing is picked for the next: Mate goes on with that one.
    accepted: bool,
    pub a: Option<MatePick>,
    pub b: Option<MatePick>,
    /// A Width's tab faces.
    pub c: Option<MatePick>,
    pub d: Option<MatePick>,
    pub family: Family,
    /// The user chose the type; otherwise the picks do.
    pub by_hand: bool,
    /// The user typed the distance; otherwise it is what the picks are apart.
    typed: bool,
    /// What the view shows of this mate before OK, or why it cannot.
    tried: Option<Tried>,
    pub joint_a: String,
    pub joint_b: String,
    pub travel: String,
    pub alignment: Alignment,
    /// A Hinge's planes' alignment.
    pub plane_alignment: Alignment,
    pub hinge_limits: bool,
    /// A Concentric holds the turn about its axis.
    pub lock_rotation: bool,
    pub name: String,
    pub distance: String,
    pub width_mode: WidthMode,
    pub slot_mode: SlotMode,
    pub percent: String,
    /// The distance goes to the other side of the face, or starts from the other face or end.
    pub flipped: bool,
    /// A Limit Distance's least and greatest distances.
    pub min: String,
    pub max: String,
    /// A Linear Coupler's ratio: the first part slides this much ...
    pub ratio_a: String,
    /// ... while the second slides this much.
    pub ratio_b: String,
    /// A Linear Coupler's second part slides the other way.
    pub reverse: bool,
    pub value_name: String,
    pub value_expression: String,
    /// The last refusal, shown until something works.
    pub error: Option<String>,
    /// The last refusal that named mates or freedoms, for the Conflicts list.
    pub conflict: Option<MateRefusal>,
    /// The Mate Controller's driven mates as typed, by name, comma separated.
    pub controller_mates: String,
    /// The name of the position to save.
    pub position: String,
    controller_values: BTreeMap<MateId, ControllerValueDraft>,
}

/// A mate worked out as OK would: from what, under which name, and why not when it is refused.
struct Tried {
    asks: String,
    name: String,
    refused: Option<MateRefusal>,
}

#[derive(Default)]
struct ControllerValueDraft {
    source: Option<f64>,
    text: String,
}

impl Default for Draft {
    fn default() -> Draft {
        Draft {
            open: false,
            editing: None,
            accepted: false,
            a: None,
            b: None,
            c: None,
            d: None,
            family: Family::Coincident,
            by_hand: false,
            typed: false,
            tried: None,
            joint_a: String::new(),
            joint_b: String::new(),
            travel: "10".into(),
            alignment: Alignment::Opposed,
            plane_alignment: Alignment::Opposed,
            hinge_limits: false,
            lock_rotation: false,
            name: String::new(),
            distance: "0 mm".into(),
            width_mode: WidthMode::Centered,
            slot_mode: SlotMode::Free,
            percent: "50".into(),
            flipped: false,
            min: "0 mm".into(),
            max: "10 mm".into(),
            ratio_a: "1".into(),
            ratio_b: "1".into(),
            reverse: false,
            value_name: String::new(),
            value_expression: String::new(),
            error: None,
            conflict: None,
            controller_mates: String::new(),
            position: String::new(),
            controller_values: BTreeMap::new(),
        }
    }
}

impl Draft {
    pub(crate) fn clear_controller_values(&mut self) {
        self.controller_values.clear();
    }

    fn sync_controller_values<'a>(&mut self, doc: &'a AssemblyDocument) -> Vec<(MateId, &'a str, Option<f64>)> {
        let drivers: Vec<_> = controller_drivers(doc).collect();
        self.controller_values.retain(|id, _| drivers.iter().any(|(current, _, _)| current == id));
        for &(id, _, value) in &drivers {
            let draft = self.controller_values.entry(id).or_default();
            if draft.source != value {
                draft.source = value;
                draft.text = value.map(|v| v.to_string()).unwrap_or_default();
            }
        }
        drivers
    }

    fn slots(&mut self) -> [&mut Option<MatePick>; 4] {
        [&mut self.a, &mut self.b, &mut self.c, &mut self.d]
    }

    /// What is picked, in the order the type reads it.
    pub(crate) fn picks(&self) -> impl Iterator<Item = &MatePick> {
        [&self.a, &self.b, &self.c, &self.d].into_iter().flatten()
    }

    /// Lets go of every pick, and of the type that was chosen for them. What was typed stays.
    pub(crate) fn release_picks(&mut self) {
        self.slots().into_iter().for_each(|s| *s = None);
        self.by_hand = false;
        self.family = Family::Coincident;
        (self.error, self.conflict) = (None, None);
    }

    /// Starts on another mate: no picks, and none of the last one's settings. What the panel
    /// holds for the whole assembly stays.
    fn start_afresh(&mut self) {
        let old = std::mem::take(self);
        self.open = old.open;
        self.keep_panel(old);
    }

    /// Takes over what the panel holds for the whole assembly, and what the view shows of a mate.
    fn keep_panel(&mut self, old: Draft) {
        self.tried = old.tried;
        self.value_name = old.value_name;
        self.value_expression = old.value_expression;
        self.controller_mates = old.controller_mates;
        self.position = old.position;
        self.controller_values = old.controller_values;
    }

    /// How many picks the type reads.
    fn wanted(&self) -> usize {
        // A path can also be told which way its part faces along it.
        if self.family == Family::Path { 4 } else { self.family.picks() }
    }

    /// Takes `pick`. What is held already is let go of again; another face of a part that has
    /// one takes its place, since a mate is between two parts; and with every place taken the
    /// last one changes.
    fn hold(&mut self, pick: MatePick) {
        self.accepted = false;
        let wanted = self.wanted();
        let mut held: Vec<MatePick> = self.slots().into_iter().filter_map(Option::take).collect();
        let same = |p: &MatePick| p.path == pick.path && p.face == pick.face;
        if let Some(i) = held.iter().position(same) {
            held.remove(i);
        } else if let Some(i) = held.iter().position(|p| wanted == 2 && p.path == pick.path) {
            held[i] = pick;
        } else {
            held.truncate(wanted.saturating_sub(1));
            held.extend((wanted > 0).then_some(pick));
        }
        for (slot, pick) in self.slots().into_iter().zip(held) {
            *slot = Some(pick);
        }
        self.follow_picks();
    }

    /// The everyday types the picks can take, the likely one first.
    fn offered(&self) -> Vec<Family> {
        match (&self.a, &self.b) {
            (Some(MatePick { reference: Some(a), .. }), Some(MatePick { reference: Some(b), .. })) => {
                mates_for(a.kind, b.kind).into_iter().map(Family::of).chain([Family::Lock]).collect()
            }
            _ => Family::ALL[..Family::EVERYDAY].to_vec(),
        }
    }

    /// Sets the type from the two picks unless the user chose one they can take, and turns the
    /// part the way that is nearest to how it stands.
    fn follow_picks(&mut self) {
        let (Some(a), Some(b)) = (&self.a, &self.b) else { return };
        let (Some(a), Some(b)) = (a.reference, b.reference) else { return };
        let everyday = |f: &Family| Family::ALL[..Family::EVERYDAY].contains(f);
        let offered = self.offered();
        if !self.by_hand || (everyday(&self.family) && !offered.contains(&self.family)) {
            self.family = offered[0];
            self.by_hand = false;
        }
        let pair = mates_for(a.kind, b.kind).into_iter().find(|m| Family::of(*m) == self.family);
        let nearest = |a: &Reference, b: &Reference| nearest_alignment(pair.unwrap_or(PairMate::Coincident), a, b);
        let (c, d) = (self.c.as_ref().and_then(|p| p.reference), self.d.as_ref().and_then(|p| p.reference));
        self.alignment = match (self.family, c) {
            // A tab's first face turns to the groove's first.
            (Family::Width, Some(tab)) => nearest(&a, &tab),
            // The second is held to the first's mirror image, not to the first.
            (Family::Symmetric, Some(plane)) => nearest(&a.mirrored(&plane), &b),
            _ => nearest(&a, &b),
        };
        if let (Family::Hinge, Some(c), Some(d)) = (self.family, c, d) {
            self.plane_alignment = nearest(&c, &d);
        }
        // A distance starts as it is, so choosing it moves nothing. One that was typed stays, on the
        // side the part is on.
        if let Some(now) = a.apart(&b)
            && matches!(self.family, Family::Distance | Family::LimitDistance)
        {
            self.flipped = now < 0.0;
            if self.family == Family::Distance && !self.typed {
                self.distance = format!("{} mm", crate::document::fmt_mm(now.abs()));
            }
        }
    }

    /// Whether the distance has another answer on the other side of a face.
    pub(super) fn sided(&self) -> bool {
        if let Some(editing) = &self.editing {
            return editing.sided;
        }
        let mate = match self.family {
            Family::ProfileCenter => return self.missing().is_none(),
            Family::Distance => PairMate::Distance,
            Family::LimitDistance => PairMate::LimitDistance,
            _ => return false,
        };
        let kind = |pick: &Option<MatePick>| Some(pick.as_ref()?.reference?.kind);
        kind(&self.a).zip(kind(&self.b)).is_some_and(|(a, b)| sided(mate, a, b))
    }

    /// What is typed as the distance, on the side it goes to.
    fn to_side(&self, text: &str) -> String {
        let text = length(text);
        if self.flipped && self.sided() { format!("-({text})") } else { text }
    }

    /// Whether the mate has another answer, the part turned the other way round.
    pub(super) fn flips(&self) -> bool {
        if let Some(editing) = &self.editing {
            return editing.flips;
        }
        if !self.family.has_alignment() || self.missing().is_some() {
            return false;
        }
        let (Some(a), Some(b)) = (&self.a, &self.b) else { return false };
        let (Some(a), Some(b)) = (a.reference, b.reference) else { return false };
        match mates_for(a.kind, b.kind).into_iter().find(|m| Family::of(*m) == self.family) {
            Some(mate) => flips(mate, a.kind, b.kind),
            None if self.family == Family::Symmetric => a.direction.is_some() && b.direction.is_some(),
            None => true,
        }
    }

    /// What is still to be given before the mate can be worked out.
    fn missing(&self) -> Option<&'static str> {
        if self.editing.is_some() {
            return None;
        }
        let joint = |name: &str| name.trim().is_empty();
        match self.family {
            Family::Gear if joint(&self.joint_a) || joint(&self.joint_b) => {
                return Some("Name the two joints the gears turn on");
            }
            Family::RackAndPinion | Family::Screw if joint(&self.joint_a) => return Some("Name the joint it turns on"),
            _ => {}
        }
        (self.picks().count() < self.family.picks()).then_some(match self.family {
            Family::RackAndPinion => "Pick a face or edge along which the rack slides",
            Family::Width => "Pick the groove's two faces, then the tab's",
            Family::Hinge => "Pick the two axes' faces, then the two planes",
            Family::Symmetric => "Pick the face, its mirror image, then the symmetry plane",
            Family::Slot => "Pick a wall or round end of the slot, then the pin",
            Family::UniversalJoint => "Pick the input shaft, then the output shaft",
            Family::Path => "Pick the flat face whose outline is the path, then a ball",
            Family::Cam => "Pick the cam's flat end face, then the roller or ball",
            Family::Angle | Family::LimitAngle => "Pick two directions, then the one the angle turns about",
            _ => "Pick a face, edge or corner on each of two parts",
        })
    }

    /// Everything the mate is worked out from but its name.
    fn asks(&self) -> String {
        let picks: Vec<_> = self.picks().map(|p| (&p.path, &p.face)).collect();
        format!(
            "{picks:?} {:?}",
            (
                (self.family, self.alignment, self.plane_alignment, self.hinge_limits, self.lock_rotation),
                (&self.distance, self.width_mode, self.slot_mode, &self.percent, self.flipped, &self.min, &self.max),
                (&self.ratio_a, &self.ratio_b, self.reverse, &self.joint_a, &self.joint_b, &self.travel),
                self.editing.as_ref().map(|editing| editing.id),
            )
        )
    }
}

/// What the panel asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum MateAction {
    Toggle,
    /// Closes the form and puts back what it shows.
    Close,
    /// Opens the form on this mate, to change its value.
    Edit(MateId),
    /// A face was clicked, by its lasting name.
    Pick(OccurrencePath, String),
    /// Something was clicked: takes the first of these a mate can use.
    Take(Vec<MatePick>),
    /// Takes one of the three planes through a part's origin.
    TakePlane(OccurrencePath, DatumPlane),
    /// Lets go of the pick in this place.
    LetGo(usize),
    /// Makes the mate one of this type.
    Choose(Family),
    Clear,
    /// Adds the drafted mate between the picked faces.
    Add,
    AddOrigin(ComponentId),
    SetValue,
    Drive(String, String),
    /// Removes a mate the Conflicts list names.
    Delete(String),
    /// Turns a mate's alignment the other way.
    Flip(String, Alignment),
    /// Measures a mate's distance to the other side of its face, or back.
    FlipSide(String, bool),
    /// Hides the Conflicts list.
    Dismiss,
    /// Sets the Mate Controller's driven mates from the typed names.
    ControllerSet,
    /// Saves the driven mates' values under the typed position name.
    ControllerSave,
    /// Puts the driven mates at the typed values.
    ControllerValues,
    /// Applies a saved position.
    ControllerApply(String),
    /// Animates from the driven mates' values now to a saved position.
    ControllerAnimate(String),
    /// Removes a saved position.
    ControllerDelete(String),
}

fn next_name(state: &AssemblyState, prefix: &str) -> String {
    let taken = |n: &str| state.session.as_ref().is_some_and(|s| s.doc.assembly().known_mates().any(|m| m.name() == n));
    (1..).map(|i| format!("{prefix}{i}")).find(|n| !taken(n)).expect("an unused name")
}

/// Shows what a command did. A refusal that names mates or freedoms also fills the
/// Conflicts list; a success clears it.
pub(crate) fn report(state: &mut AppState, done: Result<(), MateRefusal>, said: &str) {
    match done {
        Ok(()) => {
            state.assembly.mate.error = None;
            state.assembly.mate.conflict = None;
            state.note(said.to_owned(), NoteKind::Ok);
        }
        Err(r) => {
            let why = words::unchanged(&r);
            refuse(state, r, why);
        }
    }
}

/// Says `why` a command was refused, and lists the mates it names.
fn refuse(state: &mut AppState, r: MateRefusal, why: String) {
    state.assembly.mate.error = Some(why.clone());
    state.note(why, NoteKind::Error);
    state.assembly.mate.conflict = (!r.mates.is_empty() || !r.free.is_empty()).then_some(r);
}

fn pick(state: &mut AppState, path: OccurrencePath, name: &str) {
    take(state, MatePick::face(path, name).into_iter().collect());
}

/// Reads what is held where it is now: it may have moved since it was picked. Whatever goes by
/// where the picks are starts here.
fn read_again(d: &mut Draft, doc: &mut AssemblyDocument) {
    for held in d.slots().into_iter().flatten() {
        held.reference = doc.pick_reference(&held.selector()).ok().or(held.reference);
    }
}

/// Holds the first of `offered` that a mate can use. Nothing is offered for a click on what no
/// mate could find again.
fn take(state: &mut AppState, offered: Vec<MatePick>) {
    // Whatever comes of the pick, the number box has the keyboard after it.
    state.form_bar.wake();
    if state.assembly.mate.editing.is_some() {
        return;
    }
    let Some(s) = state.assembly.session.as_mut() else { return };
    if offered.is_empty() {
        state.assembly.mate.error =
            Some("A mate could not find this face again after a change to its part, so pick another face.".into());
        return;
    }
    read_again(&mut state.assembly.mate, &mut s.doc);
    let mut refused = None;
    let found = offered.into_iter().find_map(|mut pick| match s.doc.pick_reference(&pick.selector()) {
        Ok(reference) => {
            pick.reference = Some(reference);
            Some(pick)
        }
        Err(r) => {
            refused = Some(r);
            None
        }
    });
    let d = &mut state.assembly.mate;
    match found {
        Some(pick) => {
            (d.error, d.conflict) = (None, None);
            d.hold(pick);
        }
        None => d.error = Some(words::unusable(refused.as_ref())),
    }
}

/// Shows what the mate would do as soon as it can be worked out, and again when anything it
/// rests on changes. Closing the panel, or anything else done to the assembly, puts back what
/// the view shows of it.
pub(crate) fn follow(state: &mut AppState) {
    let edited = state.assembly.mate.editing.as_ref().map(|editing| editing.id);
    if edited.is_some_and(|id| state.assembly.session.as_ref().is_none_or(|s| mate(s.doc.assembly(), id).is_none())) {
        // The mate it was open on is gone: deleted, or undone.
        state.assembly.mate.open = false;
        state.assembly.mate.start_afresh();
    }
    let open = state.assembly.mate.open && state.assembly.is_active();
    let Some(s) = state.assembly.session.as_mut() else { return };
    s.doc.set_reach_beside(true);
    if s.doc.poll_reach() && open && s.doc.previewed() {
        // A part that ends up where it cannot be taken hold of is said before OK.
        let stuck = !s.doc.reach().stuck.is_empty();
        state.assembly.mate.error = words::reached(&s.doc).filter(|_| stuck);
    }
    if !open {
        if s.doc.previewed() {
            s.doc.cancel_drag();
        }
        state.assembly.mate.tried = None;
    } else if !s.doc.is_loading()
        && !s.doc.dragging()
        && !s.doc.is_exploded()
        && (s.doc.previewed() || !s.doc.reach_pending())
    {
        // An exploded view stays as it is looked at, and the parts the last mate moved come to rest
        // first. OK works the mate out all the same.
        work_out(state, false);
    }
}

/// Works the mate out and shows it, unless that is done. With `named` the name counts too.
fn work_out(state: &mut AppState, named: bool) {
    let name = match state.assembly.mate.name.trim() {
        "" => next_name(&state.assembly, state.assembly.mate.family.label()),
        n => n.to_owned(),
    };
    let Some(s) = state.assembly.session.as_mut() else { return };
    let d = &mut state.assembly.mate;
    // What it changes of the mate it is open on.
    let editing = d.editing.as_ref().and_then(|editing| mate(s.doc.assembly(), editing.id));
    let changes = editing.map(|mate| d.changes(mate));
    let ready = match &changes {
        Some(changes) => changes.as_ref().map_or(true, |changes| !changes.is_empty()),
        None => d.missing().is_none(),
    };
    let asks = ready.then(|| format!("{} {}", s.doc.revision(), d.asks()));
    let done = match (&asks, &d.tried) {
        (Some(asks), Some(t)) => {
            t.asks == *asks && (!named || t.name == name) && s.doc.previewed() == t.refused.is_none()
        }
        (None, None) => true,
        _ => false,
    };
    if done {
        return;
    }
    if s.doc.previewed() {
        s.doc.cancel_drag();
    }
    if d.tried.take().is_some() {
        (d.error, d.conflict) = (None, None);
    }
    let Some(asks) = asks else { return };
    let changing = changes.is_some();
    let refused = match changes {
        Some(changes) => changes.and_then(|changes| s.doc.preview(|doc| doc.edit_mates(&changes))),
        None => s.doc.preview(|doc| make(doc, d, &name)),
    }
    .err();
    if let Some(r) = &refused {
        d.error = Some(if changing { words::unchanged(r) } else { words::refused(r, &name, d.flips()) });
        d.conflict = (!r.mates.is_empty() || !r.free.is_empty()).then(|| r.clone());
    } else {
        (d.error, d.conflict) = (None, None);
    }
    d.tried = Some(Tried { asks, name, refused });
}

pub(super) fn percent(d: &Draft) -> Result<f64, String> {
    typed_number(d.percent.trim().trim_end_matches('%'), Unit::Number).map_err(|_| "the percentage is a number".into())
}

/// A length as the assembly's values read it. A sum of bare numbers is in millimetres, as in
/// every other box; a named value and a length with its own unit stay as they were typed.
pub(super) fn length(text: &str) -> String {
    let none = soliddraft_model::ValueTable::default();
    let known = none.parse(text).and_then(|expression| none.length(&expression)).is_ok();
    match typed_number(text, Unit::Length) {
        Ok(value) if !known => format!("{value} mm"),
        _ => text.trim().to_owned(),
    }
}

fn width_input(d: &Draft) -> Result<WidthInput, String> {
    Ok(match d.width_mode {
        WidthMode::Free => WidthInput::Free,
        WidthMode::Centered => WidthInput::Centered,
        WidthMode::Dimension => WidthInput::Dimension { distance: length(&d.distance), flipped: d.flipped },
        WidthMode::Percent => WidthInput::Percent { percent: percent(d)?, flipped: d.flipped },
    })
}

fn slot_input(d: &Draft) -> Result<SlotInput, String> {
    Ok(match d.slot_mode {
        SlotMode::Free => SlotInput::Free,
        SlotMode::Center => SlotInput::Center,
        SlotMode::Distance => SlotInput::Distance { distance: length(&d.distance), flipped: d.flipped },
        SlotMode::Percent => SlotInput::Percent { percent: percent(d)?, flipped: d.flipped },
    })
}

pub(super) fn ratio(d: &Draft) -> Result<[f64; 2], String> {
    let number = |t: &str| typed_number(t, Unit::Number).map_err(|_| "each side of the ratio is a number".to_owned());
    Ok([number(&d.ratio_a)?, number(&d.ratio_b)?])
}

pub(super) fn invalid(message: impl Into<String>) -> MateRefusal {
    MateRefusal::new(RefusalCode::InvalidValue, message)
}

pub(super) fn degrees(text: &str, what: &str) -> Result<f64, MateRefusal> {
    typed_number(text, Unit::Angle).map_err(|_| invalid(format!("{what} is a number of degrees")))
}

/// The least and the greatest angle.
pub(super) fn between(d: &Draft, what: &str) -> Result<[f64; 2], MateRefusal> {
    Ok([degrees(&d.min, what)?, degrees(&d.max, what)?])
}

/// How far a rack or a screw goes in one turn.
pub(super) fn travel(d: &Draft) -> Result<f64, MateRefusal> {
    let number = typed_number(&d.travel, Unit::Length);
    number.map_err(|_| invalid("the travel is a number of millimetres for one turn"))
}

/// The mate `id` of `truth`.
fn mate(truth: &Assembly, id: MateId) -> Option<&Mate> {
    truth.known_mates().find(|mate| mate.id() == id)
}

/// Adds the drafted mate as `name`: the command that is shown before OK and kept by it.
fn make(doc: &mut AssemblyDocument, d: &Draft, name: &str) -> Result<(), MateRefusal> {
    let picks: Vec<&MatePick> = d.picks().collect();
    let ends: Vec<EndpointSelector> = picks.iter().map(|p| p.selector()).collect();
    let (joint_a, joint_b) = (d.joint_a.trim(), d.joint_b.trim());
    let done = match (d.family, &ends[..]) {
        (Family::Gear, _) => doc.mate_gear(name, [joint_a, joint_b], ratio(d).map_err(invalid)?, d.reverse, false),
        (Family::Screw, _) => doc.mate_screw(name, joint_a, travel(d)?, d.reverse, false),
        (Family::RackAndPinion, [rack, ..]) => {
            doc.mate_rack_and_pinion(name, joint_a, rack, None, travel(d)?, d.reverse, false)
        }
        (Family::Angle, [a, b, about, ..]) => {
            doc.mate_angle(name, a, b, about, degrees(&d.distance, "the angle")?, false)
        }
        (Family::LimitAngle, [a, b, about, ..]) => {
            doc.mate_limit_angle(name, a, b, about, between(d, "each limit of the angle")?, false)
        }
        (Family::Hinge, [a, b, p, q]) => {
            let stops = d.hinge_limits.then(|| between(d, "each stop of the hinge")).transpose()?;
            doc.mate_hinge_limited(name, [a, b], [p, q], [d.alignment, d.plane_alignment], stops, false)
        }
        (Family::Width, [a, b, t, u]) => {
            doc.mate_width(name, [a, b], [t, u], d.alignment, &width_input(d).map_err(invalid)?, false)
        }
        (Family::Symmetric, [a, b, plane, ..]) => doc.mate_symmetric(name, [a, b, plane], d.alignment, false),
        (Family::Path, [path, point, steer @ ..]) => {
            let steer = |i: usize| steer.get(i).map(|e| (e.clone(), Alignment::Aligned));
            let position = slot_input(d).map_err(invalid)?;
            let options = soliddraft_assembly::PathOptions { position, follow: steer(0), up: steer(1) };
            doc.mate_path_with(name, path, point, &options, false)
        }
        (Family::Coincident, [a, b, ..]) => doc.mate_coincident(name, a, b, d.alignment, false),
        (Family::Distance, [a, b, ..]) => doc.mate_distance(name, a, b, &d.to_side(&d.distance), d.alignment, false),
        (Family::Parallel, [a, b, ..]) => doc.mate_parallel(name, a, b, d.alignment, false),
        (Family::Perpendicular, [a, b, ..]) => doc.mate_perpendicular(name, a, b, false),
        (Family::Lock, [a, b, ..]) => doc.mate_lock(name, a.path.clone(), b.path.clone(), false),
        (Family::UniversalJoint, [a, b, ..]) => doc.mate_universal_joint(name, a, b, false),
        (Family::Cam, [cam, follower, ..]) => doc.mate_cam(name, cam, follower, false),
        (Family::Concentric, [a, b, ..]) => doc.mate_concentric(name, a, b, d.alignment, d.lock_rotation, false),
        (Family::Tangent, [a, b, ..]) => doc.mate_tangent(name, a, b, d.alignment, false),
        (Family::LinearCoupler, [a, b, ..]) => {
            doc.mate_linear_coupler(name, a, b, [None, None], ratio(d).map_err(invalid)?, d.reverse, false)
        }
        (Family::LimitDistance, [a, b, ..]) => {
            let mut limits = [d.to_side(&d.min), d.to_side(&d.max)];
            if d.flipped {
                limits.reverse();
            }
            doc.mate_limit_distance(name, a, b, [&limits[0], &limits[1]], d.alignment, false)
        }
        (Family::ProfileCenter, [a, b, ..]) => {
            doc.mate_profile_center(name, a, b, d.alignment, &d.to_side(&d.distance), d.lock_rotation, false)
        }
        (Family::Slot, [slot, pin, ..]) => {
            doc.mate_slot(name, slot, pin, d.alignment, &slot_input(d).map_err(invalid)?, d.lock_rotation, false)
        }
        _ => return Err(invalid(d.missing().unwrap_or("Pick what the mate holds"))),
    };
    done.map(|_| ())
}

/// Keeps the mate that is shown and starts afresh for the next one.
fn add(state: &mut AppState) {
    if let Some(wanted) = state.assembly.mate.missing() {
        state.assembly.mate.error = Some(wanted.into());
        return;
    }
    work_out(state, true);
    let edited = state.assembly.mate.editing.as_ref().map(|editing| editing.name.clone());
    let Some(tried) = &state.assembly.mate.tried else {
        // Nothing of the mate was changed.
        state.assembly.mate.open &= edited.is_none();
        return finish(state);
    };
    let (name, refused) = (tried.name.clone(), tried.refused.clone());
    let Some(s) = state.assembly.session.as_mut() else { return };
    match refused.map_or_else(|| s.doc.accept_preview(), Err) {
        Ok(()) => {
            state.assembly.mate.open &= edited.is_none();
            let said = edited.map_or_else(|| format!("{name} added"), |mate| format!("{mate} changed"));
            report(state, Ok(()), &said);
            finish(state);
            state.assembly.mate.tried = None;
            state.assembly.mate.accepted = state.assembly.mate.open;
        }
        Err(r) => {
            let why = match edited {
                Some(_) => words::unchanged(&r),
                None => words::refused(&r, &name, state.assembly.mate.flips()),
            };
            refuse(state, r, why);
        }
    }
}

/// Ends with a mate, made or not, and lets go of the face last clicked, which the next Mate
/// would start with.
fn finish(state: &mut AppState) {
    state.assembly.mate.start_afresh();
    if let Some(s) = state.assembly.session.as_mut() {
        s.release_face();
    }
}

pub fn apply(state: &mut AppState, action: MateAction) {
    match action {
        MateAction::Toggle if state.assembly.mate.open && state.assembly.mate.accepted => {
            // The form is open for the next mate, which is what Mate was pressed for.
            state.assembly.mate.accepted = false;
        }
        MateAction::Close => {
            state.assembly.mate.open = false;
            finish(state);
            follow(state);
        }
        MateAction::Toggle => {
            state.assembly.mate.open = !state.assembly.mate.open;
            if state.assembly.mate.open {
                state.assembly.close_panels();
                state.assembly.mate.open = true;
                state.assembly.mate.start_afresh();
                // A face clicked before Mate is its first pick.
                if let Some((path, face)) = crate::assembly::clicked_face(state) {
                    pick(state, path, &face);
                }
                // A whole part shown selected would hide which of its faces is picked.
                if let Some(s) = state.assembly.session.as_mut() {
                    s.select(None);
                }
            } else {
                finish(state);
            }
            follow(state);
        }
        MateAction::Edit(id) => {
            let Some(s) = state.assembly.session.as_mut() else { return };
            let Some(filled) = mate(s.doc.assembly(), id).and_then(Draft::of) else { return };
            s.doc.cancel_drag();
            s.select(None);
            state.assembly.close_panels();
            let draft = &mut state.assembly.mate;
            draft.tried = None;
            let held = std::mem::take(draft);
            *draft = Draft { open: true, ..filled };
            draft.keep_panel(held);
            state.form_bar.wake();
        }
        MateAction::Pick(path, name) => pick(state, path, &name),
        MateAction::Take(offered) => take(state, offered),
        MateAction::TakePlane(path, plane) => take(state, vec![MatePick::plane(path, plane)]),
        MateAction::LetGo(i) => {
            let Some(s) = state.assembly.session.as_mut() else { return };
            read_again(&mut state.assembly.mate, &mut s.doc);
            if let Some(pick) = state.assembly.mate.slots()[i].clone() {
                state.assembly.mate.hold(pick);
            }
        }
        MateAction::Choose(family) => {
            let Some(s) = state.assembly.session.as_mut() else { return };
            read_again(&mut state.assembly.mate, &mut s.doc);
            choose_family(&mut state.assembly.mate, family);
        }
        MateAction::Clear => state.assembly.mate.start_afresh(),
        MateAction::Add => add(state),
        MateAction::AddOrigin(component) => {
            let name = next_name(&state.assembly, "Origin");
            let Some(s) = state.assembly.session.as_mut() else { return };
            let done = s.doc.mate_origin(&name, component, true, false).map(|_| ());
            report(state, done, "Origin mate added");
        }
        MateAction::SetValue => {
            let (name, expression) =
                (state.assembly.mate.value_name.clone(), state.assembly.mate.value_expression.clone());
            let Some(s) = state.assembly.session.as_mut() else { return };
            let done = s.doc.set_value(name.trim(), &expression);
            report(state, done, "Value set");
        }
        MateAction::Drive(mate, expression) => {
            let Some(s) = state.assembly.session.as_mut() else { return };
            let done = s.doc.drive_mate(&mate, &expression, true);
            report(state, done, "Mate driven");
        }
        MateAction::Delete(mate) => {
            let Some(s) = state.assembly.session.as_mut() else { return };
            let done = s.doc.delete_mate(&mate);
            report(state, done, "Mate deleted");
        }
        MateAction::Flip(mate, to) => {
            let Some(s) = state.assembly.session.as_mut() else { return };
            let done = s.doc.edit_mates(&[(mate, MateEdit::Alignment(to))]);
            report(state, done, "Mate flipped");
        }
        MateAction::FlipSide(mate, on) => {
            let Some(s) = state.assembly.session.as_mut() else { return };
            let done = s.doc.edit_mates(&[(mate, MateEdit::Flipped(on))]);
            report(state, done, "Mate flipped");
        }
        MateAction::Dismiss => state.assembly.mate.conflict = None,
        MateAction::ControllerSet => {
            let names: Vec<String> = state
                .assembly
                .mate
                .controller_mates
                .split(',')
                .map(|n| n.trim().to_owned())
                .filter(|n| !n.is_empty())
                .collect();
            let Some(s) = state.assembly.session.as_mut() else { return };
            let done = s.doc.set_controller_mates(&names);
            report(state, done, "Mate Controller set");
        }
        MateAction::ControllerValues => {
            let Some(s) = state.assembly.session.as_mut() else { return };
            let draft = &mut state.assembly.mate;
            let drivers = draft.sync_controller_values(&s.doc);
            let values: Result<Vec<f64>, _> = drivers
                .iter()
                .map(|(id, _, _)| typed_number(&draft.controller_values[id].text, Unit::Number))
                .collect();
            let Ok(values) = values else {
                draft.error = Some("Each value is a number: millimetres, degrees or percent".into());
                return;
            };
            let done = s.doc.apply_controller_values(&values);
            if done.is_ok() {
                s.animation = None;
                draft.clear_controller_values();
            }
            report(state, done, "Values applied");
        }
        MateAction::ControllerSave => {
            let name = state.assembly.mate.position.trim().to_owned();
            let Some(s) = state.assembly.session.as_mut() else { return };
            let done = s.doc.save_controller_position(&name);
            report(state, done, "Position saved");
        }
        MateAction::ControllerApply(name) => {
            let Some(s) = state.assembly.session.as_mut() else { return };
            let done = s.doc.apply_controller_position(&name);
            if done.is_ok() {
                s.animation = None;
                state.assembly.mate.clear_controller_values();
            }
            report(state, done, "Position applied");
        }
        MateAction::ControllerAnimate(name) => {
            let Some(s) = state.assembly.session.as_mut() else { return };
            let position = s.doc.mate_controller().and_then(|c| c.positions.iter().find(|p| p.name == name));
            let drivers: Vec<_> = controller_drivers(&s.doc).collect();
            let Some(to) = position.map(|p| &p.values).filter(|to| to.len() == drivers.len()) else {
                state.assembly.mate.error = Some(format!("No position named {name} to animate to"));
                return;
            };
            let values = drivers.iter().zip(to).map(|(&(id, _, from), &to)| Some((id, (from?, to)))).collect();
            let Some(drivers) = values else {
                state.assembly.mate.error = Some("A driven mate has no value to animate from".into());
                return;
            };
            s.doc.cancel_drag();
            let started = web_time::Instant::now();
            s.animation = Some(ControllerAnimation { drivers, seconds: 2.0, started, shown: 0.0 });
        }
        MateAction::ControllerDelete(name) => {
            let Some(s) = state.assembly.session.as_mut() else { return };
            let done = s.doc.delete_controller_position(&name);
            report(state, done, "Position deleted");
        }
    }
}

/// The refusal's code in words.
fn headline(r: &MateRefusal) -> &'static str {
    use soliddraft_assembly::RefusalCode as C;
    match r.code {
        C::OverConstrained => "These mates cannot all hold",
        C::UnderConstrained => "Freedom remains",
        C::DanglingReference => "A mated face is gone",
        C::UnsupportedPlacement => "A part is turned off the quarter turns",
        C::UnsupportedPlane | C::NotParallel => "This mate does not support this face",
        C::UnsupportedReference => "This mate does not support this axis, point, profile or slot",
        C::BothFixed => "These parts are all fixed",
        _ => "Refused",
    }
}

/// A text field the browser checks can find by `name`.
fn named_field(ui: &mut egui::Ui, value: &mut String, hint: &str, name: &str) {
    let field = ui.add(crate::look::outlined(egui::TextEdit::singleline(value).hint_text(hint)));
    field.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, name));
    #[cfg(target_arch = "wasm32")]
    crate::web::show_control(name, field.rect);
    #[cfg(not(target_arch = "wasm32"))]
    let _ = field;
}

/// A button the browser checks can find by `name`.
fn named_button(ui: &mut egui::Ui, text: &str, name: &str, clicked: impl FnOnce()) {
    let button = ui.button(text);
    #[cfg(target_arch = "wasm32")]
    crate::web::show_control(name, button.rect);
    #[cfg(not(target_arch = "wasm32"))]
    let _ = name;
    if button.clicked() {
        clicked();
    }
}

fn labelled(ui: &mut egui::Ui, value: &mut String, hint: &str, name: &'static str) {
    ui.add(crate::look::outlined(egui::TextEdit::singleline(value).hint_text(hint)))
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, name));
}

/// A number a type of mate takes, in the draft.
struct Main<'a> {
    caption: &'static str,
    /// What automation calls it.
    name: &'static str,
    unit: &'static str,
    text: &'a mut String,
}

impl Draft {
    /// The numbers the type takes, the one the number box types first.
    fn numbers(&mut self) -> Vec<Main<'_>> {
        let distance = "Mate value";
        let main = |caption, name, unit, text| Main { caption, name, unit, text };
        match self.family {
            Family::Distance | Family::ProfileCenter => vec![main("Distance", distance, "mm", &mut self.distance)],
            Family::Angle => vec![main("Angle", distance, "°", &mut self.distance)],
            Family::LimitDistance => vec![
                main("Greatest", "Mate greatest distance", "mm", &mut self.max),
                main("Least", "Mate least distance", "mm", &mut self.min),
            ],
            Family::LimitAngle => vec![
                main("Greatest", "Mate greatest degrees", "°", &mut self.max),
                main("Least", "Mate least degrees", "°", &mut self.min),
            ],
            Family::Hinge if self.hinge_limits => vec![
                main("Greatest", "Mate greatest degrees", "°", &mut self.max),
                main("Least", "Mate least degrees", "°", &mut self.min),
            ],
            Family::Width => match self.width_mode {
                WidthMode::Dimension => vec![main("Gap", "Mate distance", "mm", &mut self.distance)],
                WidthMode::Percent => vec![main("Percent", "Mate percent", "%", &mut self.percent)],
                WidthMode::Free | WidthMode::Centered => Vec::new(),
            },
            Family::Slot | Family::Path => match self.slot_mode {
                SlotMode::Distance => vec![main("Distance", "Mate distance", "mm", &mut self.distance)],
                SlotMode::Percent => vec![main("Percent", "Mate percent", "%", &mut self.percent)],
                SlotMode::Free | SlotMode::Center => Vec::new(),
            },
            Family::Gear | Family::LinearCoupler => vec![
                main("Ratio", "Mate ratio first", "", &mut self.ratio_a),
                main("to", "Mate ratio second", "", &mut self.ratio_b),
            ],
            Family::RackAndPinion | Family::Screw => {
                vec![main("Per turn", "Travel per turn", "mm", &mut self.travel)]
            }
            // No arm takes what is left: a new type says here which numbers it takes.
            Family::Hinge
            | Family::UniversalJoint
            | Family::Coincident
            | Family::Parallel
            | Family::Perpendicular
            | Family::Lock
            | Family::Concentric
            | Family::Tangent
            | Family::Symmetric
            | Family::Cam => Vec::new(),
        }
    }
}

/// The box of one of them. A length may bring its own unit, "1.2 cm"; a bare number, and a sum
/// of them, takes the one the box shows. Answers whether Enter was pressed in it.
fn number(ui: &mut egui::Ui, main: Main<'_>, values: &soliddraft_model::ValueTable) -> bool {
    let (name, unit, text) = (main.name, main.unit, main.text);
    let same = crate::number_field::same(text);
    let bare = |text: &str| !text.trim().is_empty() && typed_number(text, Unit::Number).is_ok();
    let held = text.strip_suffix(" mm").filter(|held| unit == "mm" && bare(held));
    let mut shown = held.unwrap_or(text).to_owned();
    let kind = match unit {
        "mm" => Unit::Length,
        "°" => Unit::Angle,
        _ => Unit::Number,
    };
    // A length may be one of the assembly's values too.
    let named = |text: &str| values.parse(text).and_then(|expression| values.length(&expression)).is_ok();
    let read = |text: &str| typed_number(text, kind).err().filter(|_| kind != Unit::Length || !named(text));
    // What brings its own unit is not labelled with another.
    let label = if unit == "mm" && !bare(&shown) && read(&shown).is_none() { "" } else { unit };
    let response = crate::number_field::typed(ui, None, same, label, &mut shown, false, read);
    if response.changed() {
        *text = if unit == "mm" && bare(&shown) { format!("{shown} mm") } else { shown };
    }
    #[cfg(target_arch = "wasm32")]
    crate::web::show_control(name, response.rect);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, name));
    response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
}

fn choose_family(draft: &mut Draft, family: Family) {
    draft.family = family;
    draft.by_hand = true;
    (draft.typed, draft.distance) = (false, "0 mm".into());
    // Only what the type reads stays held: a mate of two picks is between two parts, and a
    // groove's two faces are on one.
    let wanted = draft.wanted();
    let mut held: Vec<MatePick> = draft.slots().into_iter().filter_map(Option::take).collect();
    let first = held.first().map(|p| p.path.clone());
    let mut at = 0;
    held.retain(|p| {
        at += 1;
        let same = first.as_ref() == Some(&p.path);
        at == 1 || !((wanted == 2 && same) || (family == Family::Width && at == 2 && !same))
    });
    held.truncate(wanted);
    for (slot, pick) in draft.slots().into_iter().zip(held) {
        *slot = Some(pick);
    }
    draft.follow_picks();
    if family == Family::Angle {
        draft.distance = "30".into();
    }
    if matches!(family, Family::LimitAngle | Family::Hinge) {
        draft.min = "-30".into();
        draft.max = "30".into();
    }
    if family == Family::LimitDistance {
        draft.min = "0 mm".into();
        draft.max = "10 mm".into();
    }
}

/// The list of types: those the picks can take, the likely one first, and the rest behind
/// "More types".
fn type_list(ui: &mut egui::Ui, draft: &Draft, actions: &mut Vec<MateAction>) {
    let chosen = draft.by_hand || draft.missing().is_none();
    let text = if chosen { draft.family.label() } else { "Set by the picks" };
    let mut entry = |ui: &mut egui::Ui, family: Family| {
        let entry = ui.selectable_label(chosen && draft.family == family, family.label());
        #[cfg(target_arch = "wasm32")]
        crate::web::show_control(format!("Mate type: {}", family.label()), entry.rect);
        if entry.clicked() {
            actions.push(MateAction::Choose(family));
            ui.close();
        }
    };
    let list =
        egui::ComboBox::from_id_salt("mate_family").selected_text(text).width(132.0).height(320.0).show_ui(ui, |ui| {
            for family in draft.offered() {
                entry(ui, family);
            }
            ui.separator();
            let more = ui.menu_button("More types", |ui| {
                for family in &Family::ALL[Family::EVERYDAY..] {
                    entry(ui, *family);
                }
            });
            #[cfg(target_arch = "wasm32")]
            crate::web::show_control("More mate types", more.response.rect);
            #[cfg(not(target_arch = "wasm32"))]
            let _ = more;
        });
    #[cfg(target_arch = "wasm32")]
    crate::web::show_control("Mate type", list.response.rect);
    #[cfg(not(target_arch = "wasm32"))]
    let _ = list;
}

/// What is picked, each with a cross to let go of it. Returns whether the sheet, which has room
/// for more than two, was asked for.
fn pick_list(ui: &mut egui::Ui, state: &AppState, actions: &mut Vec<MateAction>) -> bool {
    let draft = &state.assembly.mate;
    let Some(s) = &state.assembly.session else { return false };
    if let Some(mate) = draft.editing.as_ref().and_then(|editing| mate(s.doc.assembly(), editing.id)) {
        let rows = mate.ends().into_iter().filter_map(|end| s.doc.table().find(end.path));
        let mut parts: Vec<String> = rows.map(|row| s.doc.listed_label(row)).collect();
        parts.dedup();
        let parts = parts.join(", ");
        ui.add(egui::Label::new(egui::RichText::new(&parts).color(theme::muted())).truncate()).on_hover_text(parts);
        return false;
    }
    let (held, wanted) = (draft.picks().count(), draft.family.picks());
    if held == 0 {
        let hint = draft.missing().unwrap_or("Name the joints under More");
        ui.add(egui::Label::new(egui::RichText::new(hint).color(theme::muted())).truncate()).on_hover_text(hint);
        return false;
    }
    if wanted > 2 || held > 2 {
        let count = ui.button(format!("{held} of {} picked", wanted.max(held)));
        return count.on_hover_text(draft.missing().unwrap_or("Every pick is made")).clicked();
    }
    ui.spacing_mut().item_spacing.x = 4.0;
    let each = ui.available_width() * 0.5 - 30.0;
    let part = |pick: &MatePick| s.doc.table().find(&pick.path).map_or_else(String::new, |row| s.doc.listed_label(row));
    let wide = |words: &str| {
        let font = egui::TextStyle::Body.resolve(ui.style());
        ui.painter().layout_no_wrap(words.to_owned(), font, theme::ink()).size().x
    };
    // Which part each pick is on matters most: what was picked on it goes first where the room
    // is short, and stays on hover.
    let whole = |pick: &MatePick| format!("{} {}", part(pick), pick.words());
    let whole_fits = draft.picks().all(|pick| wide(&whole(pick)) <= each);
    for (i, pick) in draft.picks().enumerate() {
        let full = format!("{}: {}", part(pick), pick.label);
        let words = if whole_fits { whole(pick) } else { part(pick) };
        ui.allocate_ui_with_layout(egui::vec2(each, 24.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.add(egui::Label::new(words).truncate()).on_hover_text(full)
        });
        let drop = ui.small_button("×").on_hover_text("Let go of this pick");
        drop.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("Let go of pick {}", i + 1))
        });
        if drop.clicked() {
            actions.push(MateAction::LetGo(i));
        }
    }
    if held == 1 {
        ui.add(egui::Label::new(egui::RichText::new("and one on another part").color(theme::muted())).truncate());
    }
    false
}

/// Mate uses the feature form's fixed actions and overflow sheet in Edit Suite.
pub fn show_suite(ui: &mut egui::Ui, state: &mut AppState) {
    use crate::form_bar::{Field, Form};
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    enum Key {
        Type,
        Picks,
        Side,
        Alignment,
        Value,
        Second,
        Details,
    }
    let captions: Vec<&'static str> = state.assembly.mate.numbers().iter().map(|number| number.caption).collect();
    let draft = &state.assembly.mate;
    // What is picked stays in sight: it takes what room the others leave, down to its bare words.
    let (flips, sided) = (draft.flips(), draft.sided());
    let editing = draft.editing.is_some();
    let valued = !captions.is_empty();
    // The number box says what the type is about, so the list goes without its caption.
    let (caption, kind) = if valued { ("", 148.0) } else { ("Type", 182.0) };
    // A mate that is there keeps its type.
    let kind = if editing { 0.0 } else { kind + 8.0 };
    // With a side of its own to flip, turning the part over goes by another name.
    // It is wanted less than what is picked, so while a mate is made it is one of the details.
    let over = if sided { 90.0 } else { 62.0 };
    let aside = sided && !editing;
    let turns = if flips && !aside { over + 8.0 } else { 0.0 } + if sided { 70.0 } else { 0.0 };
    let others = kind + turns + if valued { 216.0 } else { 0.0 };
    let picks = (ui.available_width() - 456.0 - others).clamp(170.0, 380.0);
    let mut fields = Vec::new();
    if let Some(caption) = captions.first() {
        fields.push(Field::number_box(Key::Value, *caption, "Mate"));
    }
    if !editing {
        fields.push(Field::new(Key::Type, caption, "Mate", kind - 8.0));
    }
    fields.push(Field::new(Key::Picks, "", "Mate", picks));
    if sided {
        fields.push(Field::new(Key::Side, "", "Mate", 62.0));
    }
    if flips {
        let turn = Field::new(Key::Alignment, "", "Mate", over);
        fields.push(if aside { turn.sheet() } else { turn });
    }
    if let Some(caption) = captions.get(1) {
        fields.push(Field::new(Key::Second, *caption, "Mate", 170.0));
    }
    if !editing || draft.has_settings() {
        fields.push(Field::new(Key::Details, "", "Mate", 0.0).sheet());
    }
    let error = draft.error.clone();
    let asked = (draft.family, captions.first().copied(), draft.editing.as_ref().map(|editing| editing.id));
    let title = draft.editing.as_ref().map_or_else(|| "Mate".to_owned(), |editing| editing.name.clone());
    let mut bar = std::mem::take(&mut state.form_bar);
    let focus = valued && bar.asks(("mate", asked));
    let mut actions = Vec::new();
    let mut entered = false;
    let response = crate::form_bar::show(
        ui,
        &mut bar,
        Form {
            key: egui::Id::new("assembly_mate_form"),
            title: &title,
            icon: if editing { crate::icons::Icon::Relation } else { crate::icons::Icon::Tree },
            fields: &fields,
            can_confirm: true,
            error: error.as_deref(),
            focus,
        },
        |ui, key| {
            match key {
                Key::Details => details(ui, state),
                Key::Type => type_list(ui, &state.assembly.mate, &mut actions),
                Key::Picks => return pick_list(ui, state, &mut actions),
                Key::Side => {
                    let flip = ui.button("Flip").on_hover_text("Put the part on the other side");
                    #[cfg(target_arch = "wasm32")]
                    crate::web::show_control("Mate side", flip.rect);
                    if flip.clicked() {
                        state.assembly.mate.flipped ^= true;
                    }
                }
                Key::Alignment => {
                    let flip = ui.button(if sided { "Turn over" } else { "Flip" });
                    let flip = flip.on_hover_text("Turn the part the other way round");
                    #[cfg(target_arch = "wasm32")]
                    crate::web::show_control("Mate flip", flip.rect);
                    if flip.clicked() {
                        let draft = &mut state.assembly.mate;
                        draft.alignment = match draft.alignment {
                            Alignment::Aligned => Alignment::Opposed,
                            Alignment::Opposed => Alignment::Aligned,
                        };
                    }
                }
                Key::Value | Key::Second => {
                    let Some(session) = &state.assembly.session else { return false };
                    let values = &session.doc.assembly().values;
                    let draft = &mut state.assembly.mate;
                    let before = draft.distance.clone();
                    if let Some(main) = draft.numbers().into_iter().nth(usize::from(key == Key::Second)) {
                        // Enter in the field is Enter in the form.
                        entered |= number(ui, main, values);
                    }
                    draft.typed |= draft.distance != before;
                }
            }
            false
        },
    );
    let shortcuts = !egui::Popup::is_any_open(ui.ctx())
        && !ui.ctx().egui_wants_keyboard_input()
        && !state.command_line.session_open;
    let pressed = |key| shortcuts && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, key));
    let confirm = pressed(egui::Key::Enter) || entered || response.confirm;
    let mut cancel = response.cancel;
    if pressed(egui::Key::Escape) {
        // Escape closes what is in front: the sheet, then the tool.
        cancel |= !bar.expanded;
        bar.expanded = false;
    }
    state.form_bar = bar;
    if cancel {
        state.form_bar.reset();
        actions = vec![MateAction::Close];
        state.options_details = false;
    } else if confirm {
        actions.push(MateAction::Add);
    }
    for action in actions {
        state.push(crate::state::AppAction::Assembly(crate::assembly::AssemblyAction::Mate(action)));
    }
}

impl Draft {
    /// Whether [`settings`] has any for the type.
    fn has_settings(&self) -> bool {
        self.other_end().is_some()
            || matches!(
                self.family,
                Family::Hinge
                    | Family::Concentric
                    | Family::ProfileCenter
                    | Family::Slot
                    | Family::Gear
                    | Family::RackAndPinion
                    | Family::Screw
                    | Family::LinearCoupler
            )
    }

    /// What measuring from the other face or end is called, for a type and a mode that can.
    fn other_end(&self) -> Option<&'static str> {
        let along = matches!(self.slot_mode, SlotMode::Distance | SlotMode::Percent);
        match self.family {
            Family::Width if matches!(self.width_mode, WidthMode::Dimension | WidthMode::Percent) => {
                Some("From the second groove face")
            }
            Family::Slot if along => Some("From the second end"),
            Family::Path if along => Some("The other way round"),
            _ => None,
        }
    }
}

/// The settings of a type that are not numbers, for a new mate and for one that is there.
fn settings(ui: &mut egui::Ui, d: &mut Draft) {
    if d.family == Family::Hinge {
        if !d.editing.as_ref().is_some_and(|editing| editing.stopped) {
            crate::look::tick(ui, &mut d.hinge_limits, "Angular stops");
        }
        ui.horizontal(|ui| {
            ui.label("Planes");
            ui.selectable_value(&mut d.plane_alignment, Alignment::Opposed, "Planes opposed");
            ui.selectable_value(&mut d.plane_alignment, Alignment::Aligned, "Planes aligned");
        });
    }
    if matches!(d.family, Family::Concentric | Family::ProfileCenter | Family::Slot) {
        crate::look::tick(ui, &mut d.lock_rotation, "Lock rotation");
    }
    if let Some(from) = d.other_end() {
        crate::look::tick(ui, &mut d.flipped, from);
    }
    if matches!(d.family, Family::RackAndPinion | Family::Screw) {
        crate::look::tick(ui, &mut d.reverse, "Reverse motion");
    }
    if matches!(d.family, Family::LinearCoupler | Family::Gear) {
        crate::look::tick(ui, &mut d.reverse, "Reverse");
    }
}

fn details(ui: &mut egui::Ui, state: &mut AppState) {
    if !state.assembly.mate.open {
        return;
    }
    if state.assembly.mate.editing.is_some() {
        ui.add_space(8.0);
        return settings(ui, &mut state.assembly.mate);
    }
    let mut actions = Vec::new();
    // The part chosen in the tree, or else the one picked last.
    let last = state.assembly.mate.picks().last().map(|p| p.path.clone());
    let part = state.assembly.session.as_ref().and_then(|s| {
        let path = s.selected.clone().or(last)?;
        Some((s.doc.listed_label(s.doc.table().find(&path)?), path))
    });
    let selected = part.as_ref().and_then(|(_, path)| match path.steps() {
        [step] if step.member.is_none() => Some(step.component),
        _ => None,
    });
    let Some(s) = state.assembly.session.as_mut() else { return };
    let (mates, values, solver) = rows(s);
    let warnings: Vec<String> = s
        .components()
        .into_iter()
        .filter_map(|row| crate::assembly::warning(s.doc.store().get(s.doc.table().definition(row))))
        .collect();
    let d = &mut state.assembly.mate;
    ui.add_space(8.0);

    let doc = &s.doc;
    let face = |p: &Option<MatePick>| {
        let Some(p) = p else { return "Pick a face".to_owned() };
        let part = doc.table().find(&p.path).map_or_else(String::new, |row| doc.listed_label(row));
        format!("{part}: {}", p.label)
    };
    let slots: &[&str] = match d.family {
        Family::Gear | Family::Screw => &[],
        Family::RackAndPinion => &["Rack direction"],
        Family::Width => &["Groove face", "Groove face", "Tab face", "Tab face"],
        Family::Lock => &["First component", "Second component"],
        Family::Tangent => &["Plane or curved face", "Curved face"],
        Family::Hinge => &["First axis", "Second axis", "First plane", "Second plane"],
        Family::Angle | Family::LimitAngle => &["First direction", "Second direction", "Positive rotation direction"],
        Family::Symmetric => &["Face", "Mirror image", "Symmetry plane"],
        Family::Slot => &["Slot", "Pin"],
        Family::UniversalJoint => &["Input shaft", "Output shaft"],
        Family::Path => &["Path face", "Ball", "Follows the path (optional)", "Up (optional)"],
        Family::Cam => &["Cam end face", "Follower"],
        _ => &["First", "Second"],
    };
    for (label, slot) in slots.iter().zip([&d.a, &d.b, &d.c, &d.d]) {
        ui.label(format!("{label}  {}", face(slot)));
    }

    labelled(ui, &mut d.name, "Name", "Mate name");
    if d.family == Family::Width {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut d.width_mode, WidthMode::Free, "Free");
            ui.selectable_value(&mut d.width_mode, WidthMode::Centered, "Centred");
            ui.selectable_value(&mut d.width_mode, WidthMode::Dimension, "Gap");
            ui.selectable_value(&mut d.width_mode, WidthMode::Percent, "Percent");
        });
    }
    if matches!(d.family, Family::Slot | Family::Path) {
        let along = if d.family == Family::Path { "path" } else { "slot" };
        ui.horizontal(|ui| {
            ui.selectable_value(&mut d.slot_mode, SlotMode::Free, "Free");
            ui.selectable_value(&mut d.slot_mode, SlotMode::Center, format!("Centre of {along}"));
            ui.selectable_value(&mut d.slot_mode, SlotMode::Distance, format!("Distance along {along}"));
            ui.selectable_value(&mut d.slot_mode, SlotMode::Percent, format!("Percent along {along}"));
        });
    }

    if matches!(d.family, Family::Gear | Family::RackAndPinion | Family::Screw) {
        labelled(ui, &mut d.joint_a, "Existing joint name", "First joint name");
        if d.family == Family::Gear {
            labelled(ui, &mut d.joint_b, "Second existing joint name", "Second joint name");
        }
    }
    settings(ui, d);
    ui.horizontal(|ui| {
        if ui.button("Clear faces").clicked() {
            actions.push(MateAction::Clear);
        }
        if let Some(c) = selected
            && ui.button("Origin mate").clicked()
        {
            actions.push(MateAction::AddOrigin(c));
        }
    });
    if let Some((label, path)) = part {
        ui.label(format!("Pick a plane of {label}"));
        ui.horizontal(|ui| {
            for plane in [DatumPlane::Front, DatumPlane::Top, DatumPlane::Right] {
                named_button(ui, plane.label(), plane.label(), || {
                    actions.push(MateAction::TakePlane(path.clone(), plane));
                });
            }
        });
    }
    ui.add_space(6.0);
    theme::section_label(ui, "Mate Controller");
    let drivers = d.sync_controller_values(&s.doc);
    if drivers.is_empty() {
        ui.small("Drives Distance and Angle mates and positions along a slot or path.");
    } else {
        let names: Vec<_> = drivers.iter().map(|(_, name, _)| *name).collect();
        ui.label(format!("Drives {}", names.join(", ")));
    }
    crate::form_keys::form(ui, |ui, accept| {
        named_field(ui, &mut d.controller_mates, "Mates, such as D1, A1", "Controller mates");
        named_button(ui, "Set driven mates", "Set driven mates", || actions.push(MateAction::ControllerSet));
        if accept {
            actions.push(MateAction::ControllerSet);
        }
    });
    if !drivers.is_empty() {
        crate::form_keys::form(ui, |ui, accept| {
            for (i, (id, mate, _)) in drivers.into_iter().enumerate() {
                ui.push_id(id, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(mate);
                        named_field(
                            ui,
                            &mut d.controller_values.get_mut(&id).expect("synced draft").text,
                            "mm, degrees or percent",
                            &format!("Controller value {}", i + 1),
                        );
                    });
                });
            }
            named_button(ui, "Apply values", "Apply values", || actions.push(MateAction::ControllerValues));
            if accept {
                actions.push(MateAction::ControllerValues);
            }
        });
        crate::form_keys::form(ui, |ui, accept| {
            ui.horizontal(|ui| {
                named_field(ui, &mut d.position, "Position name", "Position name");
                named_button(ui, "Save position", "Save position", || actions.push(MateAction::ControllerSave));
            });
            if accept {
                actions.push(MateAction::ControllerSave);
            }
        });
        let positions: Vec<(String, Vec<f64>)> = s
            .doc
            .mate_controller()
            .map(|c| c.positions.iter().map(|p| (p.name.clone(), p.values.clone())).collect())
            .unwrap_or_default();
        for (name, values) in positions {
            ui.horizontal(|ui| {
                let shown: Vec<String> = values.iter().map(|v| crate::document::fmt_mm(*v)).collect();
                ui.label(format!("{name}: {}", shown.join(", ")));
                named_button(ui, "Apply", &format!("Apply {name}"), || {
                    actions.push(MateAction::ControllerApply(name.clone()))
                });
                named_button(ui, "Animate to", &format!("Animate to {name}"), || {
                    actions.push(MateAction::ControllerAnimate(name.clone()))
                });
                named_button(ui, "Delete", &format!("Delete position {name}"), || {
                    actions.push(MateAction::ControllerDelete(name.clone()))
                });
            });
        }
    }
    if let Some(c) = &d.conflict {
        conflicts(ui, c, &mates, &mut actions);
    }
    ui.add_space(6.0);
    theme::section_label(ui, "Values");
    for v in values.as_array().into_iter().flatten() {
        ui.label(format!(
            "{} = {} ({} {})",
            v["name"].as_str().unwrap_or(""),
            v["expression"].as_str().unwrap_or(""),
            v["value"],
            v["unit"].as_str().unwrap_or("")
        ));
    }
    labelled(ui, &mut d.value_name, "Name", "Value name");
    labelled(ui, &mut d.value_expression, "Expression, such as 1.2 cm", "Value expression");
    if ui.button("Set value").clicked() {
        actions.push(MateAction::SetValue);
    }
    ui.add_space(6.0);
    theme::section_label(ui, "Mates");
    let named: Vec<String> = d.conflict.as_ref().map(|c| c.mates.clone()).unwrap_or_default();
    for m in mates.as_array().into_iter().flatten() {
        let name = m["name"].as_str().unwrap_or("?").to_owned();
        if m["proof"]["certainty"].as_str() == Some("bounded") {
            ui.small(format!("{name}: bounded to {} mm and {} rad", m["proof"]["bound_mm"], m["proof"]["bound_angle"]));
        }
        let alignment = m["alignment"].as_str().unwrap_or("?");
        let gap = |m: &serde_json::Value| m["measurement"]["value"].as_f64().map(f64::abs);
        let shown = |v: Option<f64>, unit: &str| {
            v.map_or("not measured".to_owned(), |v| format!("{} mm{unit}", crate::document::fmt_mm(v)))
        };
        let line = match m["kind"].as_str() {
            Some("distance") => {
                let mm = gap(m).or(m["distance"]["value"].as_f64());
                ui.horizontal(|ui| {
                    show_row(ui, &named, &name, format!("{name}: {}", shown(mm, "")));
                    let wanted = d.value_name.trim();
                    if !wanted.is_empty() && m["distance"]["expression"].as_str() != Some(wanted) {
                        let drive = ui.button(format!("Drive {name}"));
                        if drive.clicked() {
                            actions.push(MateAction::Drive(name.clone(), wanted.to_owned()));
                        }
                    }
                });
                continue;
            }
            Some("coincident") => format!("{name}: coincident, {alignment}, {}", shown(gap(m), " apart")),
            Some("parallel") => format!("{name}: parallel, {alignment}, {}", shown(gap(m), " apart")),
            Some("perpendicular") => format!("{name}: perpendicular"),
            Some("gear") => format!("{name}: gear ratio {} : {}", m["factor"][0], m["factor"][1]),
            Some("rack_and_pinion" | "screw") => format!("{name}: {} mm per turn", m["factor"][0]),
            Some("universal_joint") => format!("{name}: universal joint"),
            Some("angle") => format!("{name}: {} degrees", m["degrees"]),
            Some("limit_angle") => format!("{name}: {} to {} degrees", m["min_degrees"], m["max_degrees"]),
            Some("width") => {
                let how = match m["width"]["mode"].as_str() {
                    Some("dimension") => shown(m["width"]["distance"]["value"].as_f64(), " gap"),
                    Some("percent") => {
                        format!("{}% of the play", m["width"]["percent"].as_f64().unwrap_or(f64::NAN))
                    }
                    Some("free") => "free".to_owned(),
                    _ => "centred".to_owned(),
                };
                format!("{name}: width, {alignment}, {how}")
            }
            Some("lock") => format!("{name}: locked"),
            Some("concentric") => {
                let locked = if m["lock_rotation"].as_bool() == Some(true) { ", rotation locked" } else { "" };
                match m["alignment"].as_str() {
                    Some(a) => format!("{name}: concentric, {a}{locked}"),
                    None => format!("{name}: concentric{locked}"),
                }
            }
            Some("tangent") => format!("{name}: tangent, {alignment}"),
            Some("hinge") => {
                format!("{name}: hinge, axes {alignment}, planes {}", m["plane_alignment"].as_str().unwrap_or("?"))
            }
            Some("symmetric") => match m["alignment"].as_str() {
                Some(a) => format!("{name}: symmetric, {a}"),
                None => format!("{name}: symmetric"),
            },
            Some("linear_coupler") => {
                let ratio = &m["ratio"];
                let reverse = if m["reverse"].as_bool() == Some(true) { ", reversed" } else { "" };
                format!("{name}: coupled {} : {}{reverse}", ratio[0], ratio[1])
            }
            Some("limit_distance") => format!(
                "{name}: from {} to {}, {}",
                shown(m["min"]["value"].as_f64(), ""),
                shown(m["max"]["value"].as_f64(), ""),
                shown(gap(m), " now")
            ),
            Some("profile_center") => {
                let locked = if m["lock_rotation"].as_bool() == Some(true) { ", rotation locked" } else { "" };
                format!(
                    "{name}: profile centre, {alignment}, {}{locked}",
                    shown(m["distance"]["value"].as_f64(), " apart")
                )
            }
            Some("slot") => {
                let how = match m["position"]["mode"].as_str() {
                    Some("center") => "centred".to_owned(),
                    Some("distance") => shown(m["position"]["distance"]["value"].as_f64(), " along"),
                    Some("percent") => format!("{}% along", m["position"]["percent"].as_f64().unwrap_or(f64::NAN)),
                    _ => "free".to_owned(),
                };
                let locked = if m["lock_rotation"].as_bool() == Some(true) { ", rotation locked" } else { "" };
                format!("{name}: in the slot, {how}{locked}")
            }
            Some("path") => {
                let how = match m["position"]["mode"].as_str() {
                    Some("center") => "halfway round".to_owned(),
                    Some("distance") => shown(m["position"]["distance"]["value"].as_f64(), " along"),
                    Some("percent") => format!("{}% along", m["position"]["percent"].as_f64().unwrap_or(f64::NAN)),
                    _ => "free".to_owned(),
                };
                let steered = if m["follow"].is_null() { "" } else { ", steered" };
                format!("{name}: on the path, {how}{steered}")
            }
            Some("cam") => {
                let side = if m["outside"].as_bool() == Some(true) { "outside" } else { "inside" };
                format!("{name}: cam follower, {side}")
            }
            Some("origin") => format!("{name}: on the origin"),
            _ => {
                crate::look::error(ui, format!("{name}: this version cannot solve it"));
                continue;
            }
        };
        show_row(ui, &named, &name, line);
    }
    if s.animation.is_some() {
        ui.ctx().request_repaint();
        match s.animate() {
            Ok(true) => {}
            Ok(false) => d.error = None,
            Err(e) => d.error = Some(words::unchanged(&e)),
        }
    }
    ui.label(match solver["state"].as_str() {
        Some("solved") => "Fully constrained".to_owned(),
        Some("error") => "The mates cannot be solved".to_owned(),
        _ => match solver["remaining_dof"].as_u64() {
            Some(1) => "1 freedom remains".to_owned(),
            _ => format!("{} freedoms remain", solver["remaining_dof"]),
        },
    });
    for w in warnings {
        crate::look::error(ui, w);
    }
    for a in actions {
        apply(state, a);
    }
}

/// A mate's row, in the error colour when the Conflicts list names it.
fn show_row(ui: &mut egui::Ui, named: &[String], name: &str, line: String) {
    if named.iter().any(|n| n == name) {
        crate::look::error(ui, line);
    } else {
        ui.label(line);
    }
}

/// The Conflicts list: what the last refusal named, each mate with what can be done to it,
/// and the motions left free.
fn conflicts(ui: &mut egui::Ui, c: &MateRefusal, mates: &serde_json::Value, actions: &mut Vec<MateAction>) {
    ui.add_space(6.0);
    theme::section_label(ui, "Conflicts");
    crate::look::error(ui, headline(c));
    for name in &c.mates {
        let row = mates.as_array().into_iter().flatten().find(|m| m["name"].as_str() == Some(name.as_str()));
        // The mate the refused command would have added is not in the list.
        let kind = row.and_then(|m| m["kind"].as_str()).unwrap_or("not added");
        ui.horizontal(|ui| {
            ui.label(format!("{name} ({kind})"));
            // A sub-assembly's mate is named with its path and is edited in its own file.
            let own = row.is_some();
            if own && ui.button(format!("Delete {name}")).clicked() {
                actions.push(MateAction::Delete(name.clone()));
            }
            let flips = row.is_some_and(|m| m["flips"] != false);
            let flip = match row.filter(|_| flips).and_then(|m| m["alignment"].as_str()) {
                Some("aligned") => Some(Alignment::Opposed),
                Some("opposed") => Some(Alignment::Aligned),
                _ => None,
            };
            if let Some(to) = flip
                && ui.button(format!("Flip {name}")).clicked()
            {
                actions.push(MateAction::Flip(name.clone(), to));
            }
        });
    }
    if let Some(dof) = c.remaining_dof {
        ui.label(if dof == 1 { "1 freedom would remain".to_owned() } else { format!("{dof} freedoms would remain") });
    }
    for m in &c.free {
        ui.label(m.describe());
    }
    if ui.button("Dismiss").clicked() {
        actions.push(MateAction::Dismiss);
    }
}

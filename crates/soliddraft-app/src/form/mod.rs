//! The freeform editor: a cage of flat faces whose points, edges and faces the user pulls, and
//! the smooth body that follows.
//!
//! It opens as a feature form does, so OK, Cancel, Enter and the rollback to the feature being
//! edited are the form's own. What is special to it lives here: what is picked, the pull under
//! way and the shape's own undo. The tools that change the cage are
//! [`soliddraft_form`]'s; each starts from the cage as it was when the pull began, so a pull is
//! one edit however far the pointer went, and Escape puts that cage back.

mod canvas;
mod panel;
mod pick;
pub(crate) mod registry;
mod surface;

pub(crate) use canvas::{number_box, run};
pub(crate) use panel::show as panel;

use std::collections::BTreeSet;
use std::sync::Arc;

use egui::Pos2;
use glam::DVec3;
use soliddraft_form::{Axis, Cage, Edit, Num, Pull, Refusal, Selection};
use soliddraft_kernel_api::Kernel;

use crate::document::{AxisKind, DisplayMesh};
use crate::handle::{Arm, Stand};

/// A thing of the cage, by its lasting id. An edge has the smaller point first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Item {
    Point(u32),
    Edge([u32; 2]),
    Face(u32),
}

/// What is picked.
pub type Picks = BTreeSet<Item>;

/// What the view shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum View {
    /// The flat faces of the cage.
    Box,
    /// The smooth body in its cage.
    #[default]
    Both,
    /// The smooth body alone.
    Smooth,
}

impl View {
    pub const ALL: [View; 3] = [View::Box, View::Both, View::Smooth];

    pub fn label(self) -> &'static str {
        match self {
            View::Box => "Box",
            View::Both => "Both",
            View::Smooth => "Smooth",
        }
    }
}

/// What the next pull or click does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FormTool {
    #[default]
    Pull,
    /// The next pull of a face adds faces, as Alt does.
    PullOut,
    /// A click on an edge adds a loop there.
    AddLoop,
}

/// The shape a new form starts from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Start {
    /// The body's size, and the cage's faces along each axis.
    Box {
        size: [f64; 3],
        faces: [u32; 3],
    },
    Ring {
        outside: f64,
        width: f64,
        height: f64,
        around: u32,
    },
}

impl Start {
    pub const BOX: Start = Start::Box { size: [60.0; 3], faces: [2; 3] };
    pub const RING: Start = Start::Ring { outside: 80.0, width: 20.0, height: 20.0, around: 8 };

    fn cage(&self, kernel: &dyn Kernel) -> Result<Cage, String> {
        let (cage, wanted) = match *self {
            Start::Box { size, faces } => {
                let size = numbers(size)?;
                (Cage::box_cage(size, faces), size)
            }
            Start::Ring { outside, width, height, around } => {
                let [outside, width, height] = numbers([outside, width, height])?;
                let through = number(outside.to_f64() - width.to_f64())?;
                (Cage::ring(through, width, height, around, [2, 2]), [outside, outside, height])
            }
        };
        let cage = cage.map_err(said)?;
        let body = surface::smooth(&cage, kernel, false)?.body;
        cage.apply(&Edit::Resize { body, to: wanted.map(Some) }).map_err(said)
    }
}

/// How a pull changes what is picked.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    /// By a part of the handle.
    Arm(Arm),
    /// Straight out of the shape, in this direction.
    Out(DVec3),
}

impl Way {
    fn rest(self) -> f64 {
        match self {
            Way::Arm(arm) => arm.rest(),
            Way::Out(_) => 0.0,
        }
    }
}

/// A pull: where it started, what it does and how far it has gone. It stays after the pointer
/// lets go, so a typed number can take the place of the one the pull gave.
#[derive(Clone, Debug, PartialEq)]
struct Step {
    before: Cage,
    way: Way,
    stand: Stand,
    /// It adds faces.
    grows: bool,
    value: f64,
    typed: f64,
    /// The field takes the keyboard when it next shows.
    focus: bool,
    /// The shape's undo has it.
    kept: bool,
}

/// What the pointer is doing with its button down.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Drag {
    /// Pulling, as the step says.
    Pull { press: Pos2 },
    /// Drawing a box over what to pick.
    Box { from: Pos2, adds: bool },
}

/// The open freeform editor.
#[derive(Clone, Debug, PartialEq)]
pub struct FormEditor {
    cage: Cage,
    /// The shape's sizes, until the first change to a new form.
    start: Option<Start>,
    undo: Vec<Cage>,
    redo: Vec<Cage>,
    picks: Picks,
    view: View,
    tool: FormTool,
    /// The handle stands along the picked face instead of the part's axes.
    on_face: bool,
    step: Option<Step>,
    drag: Option<Drag>,
    /// The number field beside the handle has the keyboard.
    typing: bool,
    /// Why the last change was not made.
    refusal: Option<String>,
    /// The overall size as it is being typed.
    size: [f64; 3],
    shown: Option<surface::Shown>,
}

fn said(refusal: Refusal) -> String {
    refusal.to_string()
}

fn number(value: f64) -> Result<Num, String> {
    Num::round(value).ok_or_else(|| "That number is too large.".to_owned())
}

fn numbers(values: [f64; 3]) -> Result<[Num; 3], String> {
    let [x, y, z] = values.map(number);
    Ok([x?, y?, z?])
}

impl FormEditor {
    /// A new form, as a box.
    pub fn new(kernel: &dyn Kernel) -> Result<Self, String> {
        let mut form = Self::of(Start::BOX.cage(kernel)?);
        form.start = Some(Start::BOX);
        Ok(form)
    }

    /// The editor on a cage.
    pub fn of(cage: Cage) -> Self {
        Self {
            cage,
            start: None,
            undo: Vec::new(),
            redo: Vec::new(),
            picks: Picks::new(),
            view: View::default(),
            tool: FormTool::default(),
            on_face: false,
            step: None,
            drag: None,
            typing: false,
            refusal: None,
            size: [0.0; 3],
            shown: None,
        }
    }

    /// The feature the shape makes.
    pub(crate) fn feature(&self) -> soliddraft_model::FormFeature {
        soliddraft_model::FormFeature { cage: self.cage.clone() }
    }

    pub fn cage(&self) -> &Cage {
        &self.cage
    }

    pub fn picks(&self) -> &Picks {
        &self.picks
    }

    pub fn view(&self) -> View {
        self.view
    }

    /// Why the last change was not made.
    pub fn refusal(&self) -> Option<&str> {
        self.refusal.as_deref()
    }

    /// The body's lowest and highest point on each axis, as the view last had it.
    pub fn body(&self) -> Option<[[f64; 2]; 3]> {
        self.shown.as_ref().map(|shown| shown.body)
    }

    /// The faces that pass through each other in the shape as it rests, or the one that folds.
    pub fn crossing(&self) -> &[u32] {
        self.shown.as_ref().filter(|shown| shown.cage == self.cage).map_or(&[], |shown| shown.crossing.as_slice())
    }

    /// Makes the picture follow the cage.
    pub(crate) fn refresh(&mut self, kernel: &dyn Kernel) {
        let passing = matches!(self.drag, Some(Drag::Pull { .. }));
        if self.shown.as_ref().is_some_and(|shown| shown.cage == self.cage && (passing || !shown.passing)) {
            return;
        }
        match surface::smooth(&self.cage, kernel, passing) {
            Ok(shown) => {
                let digits = if passing { 10.0 } else { 1000.0 };
                self.size = shown.body.map(|[low, high]| ((high - low) * digits).round() / digits);
                self.shown = Some(shown);
            }
            Err(why) => self.refusal = Some(why),
        }
    }

    /// The mesh the view draws.
    pub(crate) fn mesh(&self) -> Option<Arc<DisplayMesh>> {
        let shown = self.shown.as_ref()?;
        Some(if self.view == View::Box { shown.flat.clone() } else { shown.smooth.clone() })
    }

    fn selection(&self) -> Selection {
        let mut selection = Selection::default();
        for item in &self.picks {
            match *item {
                Item::Point(id) => selection.points.push(id),
                Item::Edge(ends) => selection.edges.push(ends),
                Item::Face(id) => selection.faces.push(id),
            }
        }
        selection
    }

    fn place(&self, point: u32) -> DVec3 {
        DVec3::from(self.cage.points()[point as usize].map(Num::to_f64))
    }

    /// The direction a face points, as long as twice its area.
    fn facing(&self, face: usize) -> DVec3 {
        let [a, b, c, d] = self.cage.faces()[face].map(|p| self.place(p));
        (c - a).cross(d - b)
    }

    /// The positions of the points of an item.
    fn points_of(&self, item: Item) -> Vec<u32> {
        let at = |id| self.cage.point_index(id).map(|p| p as u32);
        match item {
            Item::Point(id) => at(id).into_iter().collect(),
            Item::Edge(ends) => ends.into_iter().filter_map(at).collect(),
            Item::Face(id) => self.cage.face_index(id).map(|f| self.cage.faces()[f].to_vec()).unwrap_or_default(),
        }
    }

    fn picked_points(&self) -> BTreeSet<u32> {
        self.picks.iter().flat_map(|item| self.points_of(*item)).collect()
    }

    /// Where the handle stands: the middle of what is picked, as the tools take it.
    fn stand(&self) -> Option<Stand> {
        let points: Vec<DVec3> = self.picked_points().into_iter().map(|p| self.place(p)).collect();
        let first = *points.first()?;
        let (low, high) = points.iter().fold((first, first), |(low, high), p| (low.min(*p), high.max(*p)));
        let axes = self.face_axes().unwrap_or_else(|| AxisKind::ALL.map(|axis| axis.direction().as_dvec3()));
        Some(Stand { middle: (low + high) / 2.0, axes })
    }

    /// Along the first side of the one picked face, across it and out of it.
    fn face_axes(&self) -> Option<[DVec3; 3]> {
        let [Item::Face(id)] = self.picks.iter().copied().collect::<Vec<_>>()[..] else { return None };
        let face = self.on_face.then(|| self.cage.face_index(id)).flatten()?;
        let out = self.facing(face).try_normalize()?;
        let [a, b, _, _] = self.cage.faces()[face].map(|p| self.place(p));
        let along = (b - a).reject_from_normalized(out).try_normalize()?;
        Some([along, out.cross(along), out])
    }

    /// What the handle offers: a lone point can only move, and along a face's own axes a scale
    /// is even.
    fn arms(&self) -> Vec<Arm> {
        if self.picked_points().len() < 2 {
            return Arm::RIGID[..3].to_vec();
        }
        let mut arms = Arm::RIGID.to_vec();
        if self.face_axes().is_none() {
            arms.extend(Arm::STRETCH);
        }
        arms.push(Arm::Even);
        arms
    }

    /// The direction out of the shape where something is picked.
    fn out(&self) -> Option<DVec3> {
        let faces: Vec<usize> = self
            .picks
            .iter()
            .filter_map(|item| if let Item::Face(id) = item { self.cage.face_index(*id) } else { None })
            .collect();
        let points = self.picked_points();
        let around = |f: &usize| self.cage.faces()[*f].iter().any(|p| points.contains(p));
        let faces = if faces.is_empty() { (0..self.cage.faces().len()).filter(around).collect() } else { faces };
        faces.into_iter().map(|f| self.facing(f)).sum::<DVec3>().try_normalize()
    }

    fn picked_faces(&self) -> Vec<u32> {
        self.picks.iter().filter_map(|item| if let Item::Face(id) = item { Some(*id) } else { None }).collect()
    }

    /// Starts a pull, or chooses a part of the handle to type a number for.
    fn begin(&mut self, way: Way, grows: bool) {
        let Some(stand) = self.stand() else { return };
        self.refusal = None;
        let grows = (grows || self.tool == FormTool::PullOut) && !self.picked_faces().is_empty();
        let value = way.rest();
        let before = self.cage.clone();
        self.step = Some(Step { before, way, stand, grows, value, typed: value, focus: false, kept: false });
    }

    /// The cage of a step pulled to `value`.
    fn pulled(&self, step: &Step, value: f64) -> Result<Cage, String> {
        if value == step.way.rest() {
            return Ok(step.before.clone());
        }
        if step.grows && matches!(step.way, Way::Out(_)) {
            let edit = Edit::PullOut { faces: self.picked_faces(), by: Pull::Along(number(value)?) };
            return step.before.apply(&edit).map_err(said);
        }
        let mut before = step.before.clone();
        let mut select = self.selection();
        if step.grows {
            // Faces grow where they are, and then the pull moves them as it moves any others.
            select = Selection { faces: self.picked_faces(), ..Selection::default() };
            let faces = select.faces.clone();
            before = before.apply(&Edit::PullOut { faces, by: Pull::By([Num::ZERO; 3]) }).map_err(said)?;
        }
        let about = None;
        let along = |direction: DVec3| numbers((direction * value).to_array());
        let edit = match step.way {
            Way::Out(direction) => Edit::Move { select, by: along(direction)? },
            Way::Arm(Arm::Move(axis)) => Edit::Move { select, by: along(step.stand.axis(axis))? },
            Way::Arm(Arm::Turn(axis)) => {
                // Only the direction counts, so its digits are kept by its length.
                let axis = numbers((step.stand.axis(axis) * 1e6).to_array())?;
                Edit::Turn { select, axis, degrees: number(value)?, about }
            }
            Way::Arm(Arm::Scale(axis)) => {
                let mut factors = [Num::ONE; 3];
                factors[axis as usize] = number(value / 100.0)?;
                Edit::Scale { select, factors, about }
            }
            Way::Arm(Arm::Even) => Edit::Scale { select, factors: [number(value / 100.0)?; 3], about },
        };
        before.apply(&edit).map_err(said)
    }

    /// Takes the step to `value`. What cannot be done leaves the shape as it was before this
    /// call and says why.
    fn pull_to(&mut self, value: f64) {
        let Some(step) = self.step.as_ref() else { return };
        match self.pulled(step, value) {
            Ok(cage) => {
                self.cage = cage;
                self.refusal = None;
            }
            Err(why) => self.refusal = Some(why),
        }
        if let Some(step) = self.step.as_mut() {
            (step.value, step.typed) = (value, value);
        }
    }

    /// Puts what the step made into the shape's undo, or takes it out when it made nothing.
    fn keep(&mut self) {
        let Some(step) = self.step.as_mut() else { return };
        let changed = self.cage != step.before;
        if changed && !step.kept {
            self.undo.push(step.before.clone());
            self.redo.clear();
            self.start = None;
        } else if !changed && step.kept {
            self.undo.pop();
        }
        step.kept = changed;
        if changed && self.tool == FormTool::PullOut {
            self.tool = FormTool::Pull;
        }
    }

    /// Makes one whole edit.
    fn edit(&mut self, edit: &Edit) -> bool {
        self.step = None;
        self.refusal = None;
        match self.cage.apply(edit) {
            Ok(cage) if cage == self.cage => true,
            Ok(cage) => {
                self.undo.push(std::mem::replace(&mut self.cage, cage));
                self.redo.clear();
                self.start = None;
                true
            }
            Err(why) => {
                self.refusal = Some(said(why));
                false
            }
        }
    }

    /// Starts a new form over from another shape.
    fn restart(&mut self, start: Start, kernel: &dyn Kernel) {
        match start.cage(kernel) {
            Ok(cage) => {
                let view = self.view;
                *self = Self::of(cage);
                self.view = view;
            }
            Err(why) => self.refusal = Some(why),
        }
        self.start = Some(start);
    }

    fn mirrored(&self, axis: Axis) -> bool {
        self.cage.mirrors().iter().any(|mirror| mirror.axis() == axis)
    }

    /// The images of what is picked across the mirrors the cage keeps.
    fn images(&self) -> Picks {
        let mut all = self.picks.clone();
        for mirror in self.cage.mirrors() {
            let image = |id: u32| {
                let at = self.cage.point_index(id)?;
                Some(self.cage.point_ids()[mirror.image()[at] as usize])
            };
            let faces = self.cage.faces();
            let reflected: Vec<Item> = all
                .iter()
                .filter_map(|item| match *item {
                    Item::Point(id) => image(id).map(Item::Point),
                    Item::Edge([a, b]) => Some(edge(image(a)?, image(b)?)),
                    Item::Face(id) => {
                        let corners: BTreeSet<u32> =
                            faces[self.cage.face_index(id)?].iter().map(|p| mirror.image()[*p as usize]).collect();
                        let same = |face: &[u32; 4]| face.iter().all(|p| corners.contains(p));
                        faces.iter().position(same).map(|f| Item::Face(self.cage.face_ids()[f]))
                    }
                })
                .collect();
            all.extend(reflected);
        }
        all.retain(|item| !self.picks.contains(item));
        all
    }

    /// Picks `items`: instead of what was picked, or each in or out of it.
    pub fn pick(&mut self, items: impl IntoIterator<Item = Item>, adds: bool) {
        self.step = None;
        self.refusal = None;
        if !adds {
            self.picks.clear();
        }
        for item in items {
            if !(adds && self.picks.remove(&item)) {
                self.picks.insert(item);
            }
        }
    }

    /// Drops picks the cage no longer has.
    fn settle(&mut self) {
        self.step = None;
        self.drag = None;
        self.refusal = None;
        let cage = &self.cage;
        self.picks.retain(|item| match *item {
            Item::Point(id) => cage.point_index(id).is_some(),
            Item::Edge(ends) => !cage.edge_loop(ends).is_empty(),
            Item::Face(id) => cage.face_index(id).is_some(),
        });
    }

    /// Takes back the last change to the shape. False when there is none.
    pub(crate) fn undo(&mut self) -> bool {
        if self.drag.is_some() {
            self.cancel_drag();
            return true;
        }
        let Some(before) = self.undo.pop() else { return false };
        self.redo.push(std::mem::replace(&mut self.cage, before));
        self.settle();
        true
    }

    pub(crate) fn redo(&mut self) -> bool {
        let Some(after) = self.redo.pop() else { return false };
        self.undo.push(std::mem::replace(&mut self.cage, after));
        self.settle();
        true
    }

    fn cancel_drag(&mut self) {
        if let Some(Drag::Pull { .. }) = self.drag.take()
            && let Some(step) = self.step.take()
        {
            self.cage = step.before;
            self.refusal = None;
        }
    }

    /// Escape: ends the drag as if it had not begun, then puts the tool down, then lets go of
    /// what is picked. It never closes the shape. False when there was nothing left to do.
    pub(crate) fn escape(&mut self) -> bool {
        if self.drag.is_some() {
            self.cancel_drag();
        } else if std::mem::take(&mut self.typing) {
            self.step = None;
        } else if self.tool != FormTool::Pull {
            self.tool = FormTool::Pull;
        } else if !self.picks.is_empty() {
            self.pick([], false);
        } else {
            return false;
        }
        true
    }

    pub(crate) fn can_undo(&self) -> bool {
        !self.undo.is_empty() || self.drag.is_some()
    }

    pub(crate) fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
}

/// An edge as its two points, the smaller first.
fn edge(a: u32, b: u32) -> Item {
    Item::Edge([a.min(b), a.max(b)])
}

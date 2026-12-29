//! The Hole series and Assembly cut panel, in the assembly's property area.

use glam::DVec3;
use soliddraft_assembly::{
    AssemblyCut, AssemblyDocument, CutKind, CutProfile, CutScope, CutStart, LastHole, NewCut, OccurrencePath,
    SharedParts, StartFace, WritePlan, hole_sizes,
};
use soliddraft_model::hole_wizard::HoleFit;
use soliddraft_model::thread::INTERNAL_CLASSES;

use super::{CutAction, CutTool, Request, make};
use crate::assembly::AssemblySession;
use crate::number_field::NumberField;
use crate::state::{AppState, NoteKind};
use crate::theme;

/// The panel's fields.
pub struct Draft {
    pub open: Option<CutTool>,
    /// The cut being changed.
    editing: Option<u32>,
    /// That cut as the fields were filled from it.
    was: Option<AssemblyCut>,
    start: Option<CutStart>,
    /// How far the start moved from where it was picked, along the face.
    nudge: [f64; 2],
    /// The face `start` is on, or why it could not be read, and the start it was read for.
    face: Option<(CutStart, Result<StartFace, String>)>,
    /// The two edges of it that distances are given from.
    sides: Option<[usize; 2]>,
    /// What the last click snapped to.
    snapped: Option<&'static str>,
    /// The parts offered, and what the list says of one that is not shown on the line.
    offered: Vec<(OccurrencePath, &'static str)>,
    /// Whether each part offered so far is cut. One left out stays left out.
    ticks: Vec<(OccurrencePath, bool)>,
    /// The parts of the cut being changed that its line did not reach when it was opened:
    /// they are suppressed, or have moved, and stay in it.
    apart: Vec<OccurrencePath>,
    /// What `offered` was worked out for.
    asked: Option<(CutStart, CutKind)>,
    size: String,
    fit: HoleFit,
    last: LastHole,
    class: String,
    /// The tapped hole stops at this depth.
    stop: Option<f64>,
    round: bool,
    diameter: f64,
    width: f64,
    height: f64,
    /// The cut stops at this depth.
    depth: Option<f64>,
    into_parts: bool,
    everywhere: bool,
    shared: SharedParts,
    /// Why the cut as last asked was not made.
    refused: Option<(NewCut, String)>,
    /// The part files the holes would go in, for the cut as last asked.
    plan: Option<(NewCut, Result<WritePlan, String>)>,
}

impl Default for Draft {
    fn default() -> Draft {
        Draft {
            open: None,
            editing: None,
            was: None,
            start: None,
            nudge: [0.0; 2],
            face: None,
            sides: None,
            snapped: None,
            offered: Vec::new(),
            ticks: Vec::new(),
            apart: Vec::new(),
            asked: None,
            size: "M6".into(),
            fit: HoleFit::Normal,
            last: LastHole::Tapped,
            class: soliddraft_assembly::cuts::DEFAULT_CLASS.into(),
            stop: None,
            round: true,
            diameter: 10.0,
            width: 20.0,
            height: 10.0,
            depth: None,
            // Part files change only when the user asks.
            into_parts: false,
            everywhere: false,
            shared: SharedParts::NewConfiguration,
            refused: None,
            plan: None,
        }
    }
}

impl Draft {
    /// Lets go of the face picked as the start. A new cut then has none; one being changed
    /// starts where it does in the assembly. If the cut itself is no longer what the fields
    /// were filled from, they are filled again, and the panel closes when the cut is gone.
    pub(crate) fn release_picks(&mut self, doc: &mut AssemblyDocument) {
        let cut = self.editing.and_then(|id| doc.assembly().cut(id).cloned());
        if cut != self.was {
            *self = cut.map(|cut| Draft::of(cut, doc)).unwrap_or_default();
            return;
        }
        let start = cut.map(|cut| cut.start);
        if self.start != start {
            self.start = start;
            self.nudge = [0.0; 2];
            (self.sides, self.snapped) = (None, None);
        }
        // A part put in later may be given the place of one that went, not its tick. A cut being
        // changed keeps the parts it has, there or not.
        if self.editing.is_none() {
            self.ticks.retain(|(path, _)| doc.table().find(path).is_some());
        }
        self.offered.clear();
        self.asked = None;
        self.plan = None;
    }

    /// The fields for changing `cut`.
    fn of(cut: AssemblyCut, doc: &mut AssemblyDocument) -> Draft {
        let mut draft = Draft {
            open: Some(if cut.is_holes() { CutTool::Holes } else { CutTool::Cut }),
            editing: Some(cut.id),
            start: Some(cut.start.clone()),
            ticks: cut.parts.iter().map(|p| (p.clone(), true)).collect(),
            into_parts: cut.written.is_some(),
            was: Some(cut.clone()),
            ..Draft::default()
        };
        match cut.kind.clone() {
            CutKind::HoleSeries { size, fit, last, class, depth } => {
                (draft.size, draft.fit, draft.last, draft.stop) = (size, fit, last, depth);
                if let Some(class) = class {
                    draft.class = class;
                }
            }
            CutKind::Cut { profile, depth } => {
                draft.depth = depth;
                match profile {
                    CutProfile::Circle { diameter } => draft.diameter = diameter,
                    CutProfile::Rectangle { width, height } => {
                        (draft.round, draft.width, draft.height) = (false, width, height);
                    }
                }
            }
        }
        // What the cut leaves out now stays out until it is ticked.
        let reached: Vec<OccurrencePath> =
            doc.parts_reached(&cut.start, &cut.kind).into_iter().map(|r| r.path).collect();
        draft.ticks.extend(reached.iter().filter(|p| !cut.parts.contains(p)).map(|p| (p.clone(), false)));
        draft.apart = cut.parts.into_iter().filter(|p| !reached.contains(p)).collect();
        draft.follow(doc);
        draft
    }

    /// The start as the fields move it.
    fn start(&self) -> Option<CutStart> {
        let mut start = self.start.clone()?;
        if self.nudge == [0.0; 2] {
            return Some(start);
        }
        let [normal, across] = [start.normal, start.x_dir].map(DVec3::from_array);
        let moved = DVec3::from_array(start.point) + across * self.nudge[0] + normal.cross(across) * self.nudge[1];
        start.point = moved.to_array().map(|v| (v * 1e9).round() / 1e9 + 0.0);
        Some(start)
    }

    /// Reads the face the start is on when that is another one, and picks the edges to measure from.
    fn read_face(&mut self, doc: &mut AssemblyDocument) {
        let Some(start) = &self.start else { return };
        if self.face.as_ref().is_some_and(|(of, _)| of == start) {
            return;
        }
        let read = doc.start_face(start);
        let at = DVec3::from_array(start.point);
        self.sides = read.as_ref().ok().and_then(|face| face.nearest_sides(at));
        self.face = Some((start.clone(), read));
    }

    /// Puts the start at `to`, a point of its face.
    fn put_at(&mut self, to: DVec3) {
        let Some(start) = &self.start else { return };
        let [from, normal, across] = [start.point, start.normal, start.x_dir].map(DVec3::from_array);
        let moved = to - from;
        self.nudge = [moved.dot(across), moved.dot(normal.cross(across))];
        self.snapped = None;
    }

    fn kind(&self) -> CutKind {
        match self.open {
            Some(CutTool::Cut) => CutKind::Cut {
                profile: if self.round {
                    CutProfile::Circle { diameter: self.diameter }
                } else {
                    CutProfile::Rectangle { width: self.width, height: self.height }
                },
                depth: self.depth,
            },
            _ => CutKind::HoleSeries {
                size: self.size.clone(),
                fit: self.fit,
                last: self.last,
                class: (self.class != soliddraft_assembly::cuts::DEFAULT_CLASS).then(|| self.class.clone()),
                depth: self.stop.filter(|_| self.last == LastHole::Tapped),
            },
        }
    }

    /// Works out which parts to offer when the start or the sizes changed, keeping the ticks.
    /// A part offered for the first time is ticked unless it is hidden.
    fn follow(&mut self, doc: &mut AssemblyDocument) {
        let Some(start) = self.start() else { return };
        let asked = (start, self.kind());
        if self.asked.as_ref() == Some(&asked) {
            return;
        }
        let reached = doc.parts_reached(&asked.0, &asked.1);
        for part in &reached {
            if !self.ticks.iter().any(|(path, _)| *path == part.path) {
                self.ticks.push((part.path.clone(), !part.hidden));
            }
        }
        let apart: Vec<_> = self.apart.iter().filter(|path| !reached.iter().any(|r| r.path == **path)).collect();
        let apart: Vec<_> = apart.into_iter().map(|path| (path.clone(), whereabouts(doc, path))).collect();
        let reached = reached.into_iter().map(|r| (r.path, if r.hidden { " (hidden)" } else { "" }));
        self.offered = reached.chain(apart).collect();
        self.asked = Some(asked);
    }

    fn ticked(&self, path: &OccurrencePath) -> bool {
        self.ticks.iter().any(|(p, on)| p == path && *on)
    }

    fn cut(&self) -> Option<NewCut> {
        let parts = self.offered.iter().filter(|(path, _)| self.ticked(path)).map(|(path, _)| path.clone()).collect();
        Some(NewCut { name: None, start: self.start()?, kind: self.kind(), parts })
    }

    fn holes_into_parts(&self) -> bool {
        self.open == Some(CutTool::Holes) && self.into_parts
    }
}

/// Why a part of a cut is not on its line.
fn whereabouts(doc: &AssemblyDocument, path: &OccurrencePath) -> &'static str {
    match doc.placed_occurrence(path) {
        Some(o) if !o.is_suppressed() => " (not on the line)",
        _ => " (suppressed)",
    }
}

/// Closes every other assembly panel.
fn alone(state: &mut AppState) {
    state.assembly.mate.open = false;
    state.assembly.interference.open = false;
    state.assembly.configure.open = false;
    state.assembly.form.open = false;
    state.assembly.report.open = None;
    state.assembly.part_ops = Default::default();
    // Where the property area is a sheet, as in the browser, the panel opens it.
    state.options_details = true;
}

pub(super) fn open(state: &mut AppState, tool: CutTool) {
    if state.assembly.cuts.open == Some(tool) && state.assembly.cuts.editing.is_none() {
        return super::close(state);
    }
    if state.assembly.session.is_none() {
        return;
    }
    state.assembly.cuts = Draft { open: Some(tool), ..Draft::default() };
    alone(state);
}

pub(super) fn edit(state: &mut AppState, id: u32) {
    let Some(s) = state.assembly.session.as_mut() else { return };
    let Some(cut) = s.doc.assembly().cut(id).cloned() else { return };
    state.assembly.cuts = Draft::of(cut, &mut s.doc);
    alone(state);
}

pub(super) fn pick(state: &mut AppState, path: &OccurrencePath, origin: DVec3, dir: DVec3) {
    let Some(s) = state.assembly.session.as_mut() else { return };
    match s.doc.cut_start_under(path, origin, dir) {
        Ok(mut start) => {
            let face = s.doc.start_face(&start);
            let snap = face.as_ref().ok().and_then(|face| snap(s, &start, face));
            if let Some((centre, _)) = snap {
                start.point = centre.to_array();
            }
            let draft = &mut state.assembly.cuts;
            draft.sides = face.as_ref().ok().and_then(|face| face.nearest_sides(start.point.into()));
            draft.snapped = snap.map(|(_, words)| words);
            draft.face = Some((start.clone(), face));
            draft.start = Some(start);
            draft.nudge = [0.0; 2];
            draft.asked = None;
        }
        Err(why) => state.note(crate::geometry_message::for_user(&why), NoteKind::Info),
    }
}

/// How near a click comes to a centre, and to a round edge, to be on it, in points.
const NEAR_CENTRE: f32 = 12.0;
const NEAR_EDGE: f32 = 8.0;

/// The centre a click at `start` is meant for, as the view shows it: that of the round edge it is
/// on, or one it is next to. In the part's frame.
fn snap(s: &AssemblySession, start: &CutStart, face: &StartFace) -> Option<(DVec3, &'static str)> {
    let rect = s.viewport.rect;
    if !rect.is_positive() {
        return None;
    }
    let world = s.doc.table().world(s.doc.table().find(&start.path)?);
    let project = |p: DVec3| s.viewport.camera.project(world.apply(p).as_vec3(), rect);
    let at = DVec3::from_array(start.point);
    let clicked = project(at)?;
    let away = |p: DVec3| project(p).map_or(f32::INFINITY, |p| p.distance(clicked));
    let round = |centre| (centre, "On the centre of the round edge");
    let centres = face.rounds.iter().map(|r| round(r.centre)).chain([(face.middle, "On the middle of the face")]);
    let near = centres.map(|(p, words)| (away(p), (p, words))).filter(|(d, _)| *d <= NEAR_CENTRE);
    let edges = face.rounds.iter().filter(|r| r.whole).filter_map(|r| {
        let on = r.centre + (at - r.centre).try_normalize()? * r.radius;
        Some((away(on), round(r.centre))).filter(|(d, _)| *d <= NEAR_EDGE)
    });
    near.chain(edges).min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, found)| found)
}

/// What a straight edge of the face is called: where it is on the face when it runs along one of
/// the face's directions.
fn edge_name(face: &StartFace, side: usize) -> String {
    let [a, b] = face.sides[side].map(|p| face.position(p));
    let same = |i: usize| (a[i] - b[i]).abs() < 1e-6;
    match (same(0), same(1)) {
        (true, _) => format!("Edge at X {}", (a[0] * 1e3).round() / 1e3 + 0.0),
        (_, true) => format!("Edge at Y {}", (a[1] * 1e3).round() / 1e3 + 0.0),
        _ => format!("Slanted edge {}", side + 1),
    }
}

fn placing(ui: &mut egui::Ui, value: &mut f64, name: &str) -> bool {
    let response = ui.add(NumberField::new(value).speed(0.1).max_decimals(4).suffix(" mm"));
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::DragValue, true, name));
    response.changed()
}

/// Where the cut starts on its face: its position there, as a Hole's, and how far it is from two
/// edges. Each says where the start is now and moves it when typed.
fn place_fields(ui: &mut egui::Ui, draft: &mut Draft, doc: &mut AssemblyDocument) {
    draft.read_face(doc);
    let Some(at) = draft.start().map(|start| DVec3::from_array(start.point)) else { return };
    let face = match &draft.face {
        Some((_, Ok(face))) => face.clone(),
        Some((_, Err(why))) => {
            crate::look::warning(ui, crate::geometry_message::for_user(why));
            return;
        }
        None => return,
    };
    let mut to = None;
    let mut position = face.position(at);
    ui.label("Position on the face");
    ui.horizontal(|ui| {
        let mut changed = false;
        for (value, name) in position.iter_mut().zip(["X", "Y"]) {
            ui.label(name);
            changed |= placing(ui, value, &format!("Position {name}"));
        }
        if changed {
            to = Some(face.origin + face.x * position[0] + face.y * position[1]);
        }
    });
    if let Some(sides) = &mut draft.sides {
        ui.label("Distance from two edges");
        for i in 0..2 {
            let other = sides[1 - i];
            ui.horizontal(|ui| {
                let picked = sides[i];
                egui::ComboBox::from_id_salt(("cut_edge", i)).selected_text(edge_name(&face, picked)).show_ui(
                    ui,
                    |ui| {
                        for side in face.crossing(other) {
                            ui.selectable_value(&mut sides[i], side, edge_name(&face, side));
                        }
                    },
                );
                let mut distance = face.from_side(sides[i], at);
                if placing(ui, &mut distance, ["Distance from the first edge", "Distance from the second edge"][i]) {
                    to = Some(face.at_distance(at, sides[i], other, distance));
                }
            });
        }
    }
    if let Some(to) = to {
        draft.put_at(to);
    }
    if let Some(words) = draft.snapped {
        note(ui, words);
    }
}

/// Marks where the cut starts, with the distances to the two edges it is measured from.
pub(crate) fn paint(painter: &egui::Painter, draft: &Draft, s: &AssemblySession, rect: egui::Rect) {
    let (Some(_), Some(start), Some((_, Ok(face)))) = (draft.open, draft.start(), &draft.face) else { return };
    let Some(row) = s.doc.table().find(&start.path) else { return };
    let world = s.doc.table().world(row);
    let painter = painter.with_clip_rect(rect);
    let project = |p: DVec3| s.viewport.camera.project(world.apply(p).as_vec3(), rect);
    let at = DVec3::from_array(start.point);
    let Some(centre) = project(at) else { return };
    let stroke = egui::Stroke::new(1.5, theme::accent());
    for side in draft.sides.into_iter().flatten() {
        let Some(foot) = project(face.foot(side, at)) else { continue };
        painter.line_segment([centre, foot], stroke);
        if let Some(ends) = face.sides[side].iter().map(|p| project(*p)).collect::<Option<Vec<_>>>() {
            painter.line_segment([ends[0], ends[1]], egui::Stroke::new(3.0, theme::accent_alpha(140)));
        }
        let distance = (face.from_side(side, at) * 1e3).round() / 1e3 + 0.0;
        let words = painter.layout_no_wrap(distance.to_string(), theme::font(theme::text::SMALL), theme::accent());
        let place = centre + (foot - centre) * 0.5;
        let label = egui::Align2::CENTER_CENTER.anchor_size(place, words.size());
        painter.rect_filled(label.expand(3.0), 3.0, theme::panel());
        painter.galley(label.min, words, theme::accent());
    }
    painter.circle_stroke(centre, 5.0, stroke);
    for arm in [egui::vec2(9.0, 0.0), egui::vec2(0.0, 9.0)] {
        painter.line_segment([centre - arm, centre + arm], stroke);
    }
}

pub(super) fn apply(state: &mut AppState) {
    let draft = &state.assembly.cuts;
    let Some(cut) = draft.cut() else { return state.note("Click a flat face where it starts", NoteKind::Info) };
    let request = Request {
        id: draft.editing,
        cut,
        scope: if draft.everywhere { CutScope::AllConfigurations } else { CutScope::ThisConfiguration },
        into_parts: draft.holes_into_parts(),
        shared: draft.shared,
        hidden: Vec::new(),
    };
    let asked = request.cut.clone();
    match make(state, request) {
        Ok(made) => {
            let (words, kind) = made.words();
            super::close(state);
            state.note(words, kind);
        }
        // Said where it was asked too: the fields stay for another try.
        Err(e) => {
            state.assembly.cuts.refused = Some((asked, e.clone()));
            state.note(e, NoteKind::Error);
        }
    }
}

fn millimetres(ui: &mut egui::Ui, label: &str, value: &mut f64, lowest: f64) {
    ui.horizontal(|ui| {
        ui.label(label);
        ui.add(NumberField::new(value).speed(0.1).range(lowest..=100_000.0).suffix(" mm"));
    });
}

/// A depth that may be left open.
fn depth(ui: &mut egui::Ui, open: &str, value: &mut Option<f64>) {
    let mut through = value.is_none();
    if crate::look::tick(ui, &mut through, open).changed() {
        *value = (!through).then_some(10.0);
    }
    if let Some(value) = value {
        millimetres(ui, "Depth", value, 0.001);
    }
}

fn fit_words(fit: HoleFit) -> &'static str {
    match fit {
        HoleFit::Close => "Close (fine)",
        HoleFit::Normal => "Normal (medium)",
        HoleFit::Loose => "Loose (coarse)",
    }
}

fn hole_fields(ui: &mut egui::Ui, draft: &mut Draft) {
    egui::ComboBox::from_label("Screw").selected_text(draft.size.clone()).show_ui(ui, |ui| {
        for size in hole_sizes() {
            ui.selectable_value(&mut draft.size, size.to_owned(), size);
        }
    });
    egui::ComboBox::from_label("Clearance").selected_text(fit_words(draft.fit)).show_ui(ui, |ui| {
        for fit in HoleFit::ALL {
            ui.selectable_value(&mut draft.fit, fit, fit_words(fit));
        }
    });
    ui.label("Last part");
    ui.horizontal(|ui| {
        crate::look::choice(ui, &mut draft.last, LastHole::Tapped, "Tapped");
        crate::look::choice(ui, &mut draft.last, LastHole::Clearance, "Clearance");
    });
    if draft.last == LastHole::Tapped {
        egui::ComboBox::from_label("Thread class").selected_text(draft.class.clone()).show_ui(ui, |ui| {
            for class in INTERNAL_CLASSES {
                ui.selectable_value(&mut draft.class, (*class).to_owned(), *class);
            }
        });
        depth(ui, "Tap through the last part", &mut draft.stop);
    }
}

fn cut_fields(ui: &mut egui::Ui, draft: &mut Draft) {
    ui.horizontal(|ui| {
        crate::look::choice(ui, &mut draft.round, true, "Round");
        crate::look::choice(ui, &mut draft.round, false, "Rectangle");
    });
    if draft.round {
        millimetres(ui, "Diameter", &mut draft.diameter, 0.001);
    } else {
        millimetres(ui, "Width", &mut draft.width, 0.001);
        millimetres(ui, "Height", &mut draft.height, 0.001);
    }
    depth(ui, "Through all", &mut draft.depth);
}

fn note(ui: &mut egui::Ui, words: &str) {
    ui.label(egui::RichText::new(words).size(theme::text::SMALL).color(theme::muted()));
}

/// Where a hole series goes, and what that changes on disk.
fn destination(ui: &mut egui::Ui, draft: &mut Draft, doc: &mut AssemblyDocument) {
    ui.label("Holes go in");
    if cfg!(target_arch = "wasm32") {
        ui.label("This assembly");
        note(ui, "The browser has no part files to change, so use the desktop app to cut the holes in each part file.");
        return;
    }
    crate::look::choice(ui, &mut draft.into_parts, false, "This assembly only");
    crate::look::choice(ui, &mut draft.into_parts, true, "Each part file");
    if !draft.into_parts {
        return;
    }
    let Some(cut) = draft.cut().filter(|c| !c.parts.is_empty()) else { return };
    if draft.plan.as_ref().is_none_or(|(asked, _)| *asked != cut) {
        let plan = doc.plan_holes(&cut).map_err(crate::part_ops::refusal_words);
        draft.plan = Some((cut, plan));
    }
    let name = |p: &std::path::Path| p.file_name().unwrap_or_default().to_string_lossy().into_owned();
    match draft.plan.as_ref().map(|(_, plan)| plan) {
        Some(Ok(plan)) => {
            let mut used = false;
            for part in plan.parts.iter().filter(|p| !p.used_by.is_empty()) {
                let others: Vec<_> = part.used_by.iter().map(|p| name(p)).collect();
                crate::look::warning(ui, format!("{} is also used by {}", name(&part.file), others.join(", ")));
                used = true;
            }
            if used {
                crate::look::choice(
                    ui,
                    &mut draft.shared,
                    SharedParts::NewConfiguration,
                    "New configuration of the part",
                );
                crate::look::choice(ui, &mut draft.shared, SharedParts::WriteAnyway, "Write anyway");
                crate::look::choice(ui, &mut draft.shared, SharedParts::SaveCopy, "Save a copy of the part");
            }
            note(ui, "Part files are saved at once. Undo puts them back.");
        }
        Some(Err(why)) => {
            crate::look::warning(ui, why);
        }
        None => {}
    }
}

pub(crate) fn show(ui: &mut egui::Ui, state: &mut AppState) {
    crate::form_keys::form(ui, |ui, accept| {
        let mut actions = Vec::new();
        let draft = &mut state.assembly.cuts;
        let (Some(tool), Some(s)) = (draft.open, state.assembly.session.as_mut()) else { return };
        let doc = &mut s.doc;
        theme::section_label(
            ui,
            match (tool, draft.editing.and_then(|id| doc.assembly().cut(id))) {
                (_, Some(cut)) => &cut.name,
                (CutTool::Holes, None) => "Hole series",
                (CutTool::Cut, None) => "Assembly cut",
            },
        );
        let names = doc.listed_labels();
        let label = |doc: &AssemblyDocument, path: &OccurrencePath| {
            doc.table().find(path).map_or_else(|| path.to_string(), |row| names[row.0 as usize].clone())
        };
        match draft.start.as_ref().map(|start| start.path.clone()) {
            None => {
                ui.label("Click a flat face in the view where it starts");
                note(ui, "A click on a round edge, or by the middle of the face, takes its centre.");
            }
            Some(path) => {
                ui.label(format!("Starts on {}", label(doc, &path)));
                place_fields(ui, draft, doc);
                note(ui, "Click the face again, or another one, to start there instead.");
            }
        }
        ui.add_space(4.0);
        match tool {
            CutTool::Holes => hole_fields(ui, draft),
            CutTool::Cut => cut_fields(ui, draft),
        }
        if draft.start.is_some() {
            draft.follow(doc);
            ui.add_space(4.0);
            ui.label(if draft.offered.is_empty() { "It reaches no part" } else { "Parts" });
            for (path, note) in &draft.offered {
                if let Some((_, on)) = draft.ticks.iter_mut().find(|(p, _)| p == path) {
                    crate::look::tick(ui, on, format!("{}{note}", label(doc, path)));
                }
            }
        }
        if let Some(id) = draft.editing {
            for result in doc.cut_results().iter().filter(|r| r.cut == id).map(super::spoken) {
                if let Some(why) = &result.problem {
                    crate::look::warning(ui, format!("{}: {why}", result.label));
                }
            }
        }
        ui.add_space(4.0);
        if tool == CutTool::Holes {
            destination(ui, draft, doc);
        } else {
            note(ui, "The cut is made in this assembly. The part files are not changed.");
        }
        if draft.editing.is_none() && !doc.assembly().configurations.is_empty() {
            ui.add_space(4.0);
            crate::look::choice(ui, &mut draft.everywhere, false, "This configuration only");
            crate::look::choice(ui, &mut draft.everywhere, true, "Every configuration");
        }
        ui.add_space(6.0);
        let ready = draft.cut().is_some_and(|c| !c.parts.is_empty());
        let now = draft.cut();
        if let Some((_, why)) = draft.refused.as_ref().filter(|(asked, _)| Some(asked) == now.as_ref()) {
            crate::look::warning(ui, why.as_str());
        }
        let words = match (tool, draft.editing) {
            (_, Some(_)) => "Apply",
            (CutTool::Holes, None) => "Create hole series",
            (CutTool::Cut, None) => "Create cut",
        };
        if ui.add_enabled(ready, egui::Button::new(words)).clicked() || (accept && ready) {
            actions.push(CutAction::Apply);
        }
        if let Some(id) = draft.editing
            && ui.button("Delete").clicked()
        {
            actions.push(CutAction::Delete(id));
        }
        if ui.button("Cancel").clicked() {
            actions.push(CutAction::Close);
        }
        for action in actions {
            super::apply(state, action);
        }
    });
}

#[cfg(test)]
pub(crate) mod tests {
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;
    use serde_json::{Value, json};
    use soliddraft_assistant::Caller;
    use soliddraft_assistant::tools::call_checked;

    use super::*;
    use crate::app_tools::AppTools;

    pub(crate) fn tool(state: &mut AppState, name: &str, input: Value) -> Value {
        let caller = Caller::Mcp { client: "test".into() };
        let out = call_checked(&mut AppTools { state }, name, input, &caller);
        assert!(!out.is_error, "{name}: {}", out.content);
        serde_json::from_str(&out.content).unwrap()
    }

    /// Three plates of one file stacked down from z = 10, saved, with the file closed.
    pub(crate) fn stack(name: &str) -> (AppState, [OccurrencePath; 3], std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("soliddraft-cut-panel-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let part = dir.join("plate.dwprt");
        let mut state = AppState::new(crate::startup::new_document());
        let square = json!({ "shape": "rectangle", "center": [0, 0, 0], "width": 40, "height": 40 });
        tool(&mut state, "sketch", json!({ "plane": "top", "shapes": [square] }));
        tool(&mut state, "extrude", json!({ "sketch": "Sketch1", "depth": 10, "flip": false }));
        tool(&mut state, "save", json!({ "path": part }));
        let made = tool(&mut state, "make_assembly", json!({}));
        let mut paths = vec![made["assembly"]["components"][0]["path"].as_str().unwrap().to_owned()];
        for z in [-10, -20] {
            let placement = json!({ "translation": [0, 0, z], "rotation": [0, 0, 0, 1] });
            let placed = tool(&mut state, "insert_component", json!({ "paths": [part], "placement": placement }));
            paths.push(placed["inserted"].as_str().unwrap().to_owned());
        }
        tool(&mut state, "assembly_save", json!({ "path": dir.join("stack.dwasm") }));
        tool(&mut state, "assembly_show_part", json!({}));
        tool(&mut state, "new_part", json!({}));
        tool(&mut state, "show_assembly", json!({}));
        let paths: Vec<OccurrencePath> = paths.iter().map(|p| p.parse().unwrap()).collect();
        (state, paths.try_into().unwrap(), part)
    }

    fn doc(state: &mut AppState) -> &mut AssemblyDocument {
        &mut state.assembly.session.as_mut().unwrap().doc
    }

    fn panel(state: AppState) -> Harness<'static, AppState> {
        let mut ready = false;
        let draw = move |ui: &mut egui::Ui, state: &mut AppState| {
            if ready {
                show(ui, state);
            } else {
                // The fonts are there from the next frame.
                theme::install(ui.ctx(), theme::Mode::Light);
                ready = true;
            }
        };
        let mut h = Harness::builder().with_size([360.0, 900.0]).build_ui_state(draw, state);
        h.run_steps(4);
        h
    }

    fn click(h: &mut Harness<'static, AppState>, label: &str) {
        h.get_by_label(label).click();
        h.run_steps(3);
    }

    /// Types `text` over the number field called `label`.
    fn enter(h: &mut Harness<'static, AppState>, label: &str, text: &str) {
        h.get_by_label(label).focus();
        h.run_steps(3);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.event(egui::Event::Text(text.into()));
        h.run_steps(2);
        h.key_press(egui::Key::Tab);
        h.run_steps(3);
    }

    /// The start of the cut the panel would make, on the face it is on.
    fn at(h: &Harness<'static, AppState>) -> [f64; 3] {
        h.state().assembly.cuts.start().expect("a start").point
    }

    /// The plates are 40 by 40, so the hole typed 5 and 12 from their middle is 15 from the edge at
    /// X 20 and 8 from the one at Y 20. It is there in the assembly, and the fields say so again.
    #[test]
    fn a_hole_series_goes_where_it_is_typed_and_says_where_it_is() {
        let (mut state, [upper, ..], _) = stack("placed");
        open(&mut state, CutTool::Holes);
        pick(&mut state, &upper, DVec3::new(6.8338, 4.754, 50.0), DVec3::NEG_Z);
        let mut h = panel(state);
        assert_eq!(at(&h), [6.8338, 4.754, 10.0]);
        enter(&mut h, "Position X", "5");
        enter(&mut h, "Position Y", "15");
        assert_eq!(at(&h), [5.0, 15.0, 10.0]);
        click(&mut h, "Create hole series");
        let made = doc(h.state_mut()).assembly().cuts[0].clone();
        assert_eq!(made.start.point, [5.0, 15.0, 10.0]);
        // The clearance hole of an M6 screw is 6.6 wide: its wall is there on the part shown.
        let row = doc(h.state_mut()).table().find(&upper).unwrap();
        let shown = doc(h.state_mut()).table().definition(row);
        let mesh = doc(h.state_mut()).store().get(shown).mesh.clone().unwrap();
        let wall = mesh.positions.iter().map(|p| DVec3::new(p[0].into(), p[1].into(), 0.0));
        let near = wall.map(|p| p.distance(DVec3::new(5.0, 15.0, 0.0))).filter(|d| *d < 4.0).fold(f64::MAX, f64::min);
        assert!((near - 3.3).abs() < 1e-3, "{near}");

        edit(h.state_mut(), made.id);
        h.run_steps(3);
        let face = h.state().assembly.cuts.face.clone().unwrap().1.unwrap();
        assert_eq!(face.position(at(&h).into()), [5.0, 15.0]);
        let sides = h.state().assembly.cuts.sides.unwrap();
        assert_eq!(sides.map(|side| edge_name(&face, side)), ["Edge at Y 20", "Edge at X 20"]);
        assert_eq!(sides.map(|side| face.from_side(side, at(&h).into())), [5.0, 15.0]);
        // A distance typed moves it square to that edge, and leaves the other distance.
        enter(&mut h, "Distance from the first edge", "8");
        assert_eq!(at(&h), [5.0, 12.0, 10.0]);
        enter(&mut h, "Distance from the second edge", "30");
        assert_eq!(at(&h), [-10.0, 12.0, 10.0]);
        click(&mut h, "Apply");
        assert_eq!(doc(h.state_mut()).assembly().cuts[0].start.point, [-10.0, 12.0, 10.0]);
    }

    /// A round plate of 30 across about (7, -3), seen from above: a click on its rim or by its
    /// middle starts there, and one elsewhere starts where it is.
    #[test]
    fn a_click_by_a_centre_or_on_a_round_edge_takes_the_centre() {
        let dir = std::env::temp_dir().join(format!("soliddraft-cut-panel-{}-round", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut state = AppState::new(crate::startup::new_document());
        let circle = json!({ "shape": "circle", "center": [7, -3, 0], "diameter": 30 });
        tool(&mut state, "sketch", json!({ "plane": "top", "shapes": [circle] }));
        tool(&mut state, "extrude", json!({ "sketch": "Sketch1", "depth": 10, "flip": false }));
        tool(&mut state, "save", json!({ "path": dir.join("round.dwprt") }));
        let made = tool(&mut state, "make_assembly", json!({}));
        let round: OccurrencePath = made["assembly"]["components"][0]["path"].as_str().unwrap().parse().unwrap();
        let view = &mut state.assembly.session.as_mut().unwrap().viewport;
        view.rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        view.camera.fit(Some((glam::Vec3::new(-8.0, -18.0, 0.0), glam::Vec3::new(22.0, 12.0, 10.0))));
        open(&mut state, CutTool::Cut);
        let mut start = |x: f64, y: f64| {
            pick(&mut state, &round, DVec3::new(x, y, 50.0), DVec3::NEG_Z);
            let cuts = &state.assembly.cuts;
            (cuts.start.clone().unwrap().point, cuts.snapped)
        };
        let centre = Some("On the centre of the round edge");
        assert_eq!(start(7.3, -2.8), ([7.0, -3.0, 10.0], centre));
        assert_eq!(start(21.9, -3.0), ([7.0, -3.0, 10.0], centre));
        assert_eq!(start(14.0, 2.0), ([14.0, 2.0, 10.0], None));
    }

    #[test]
    fn a_cut_that_would_take_nothing_is_not_added_and_says_why() {
        let (mut state, [upper, _, lower], _) = stack("nothing");
        open(&mut state, CutTool::Cut);
        pick(&mut state, &upper, DVec3::new(10.0, 5.0, 50.0), DVec3::NEG_Z);
        // Five millimetres down from the top plate, asked of the lowest one.
        let start = state.assembly.cuts.start.clone().unwrap();
        let kind = CutKind::Cut { profile: CutProfile::Circle { diameter: 4.0 }, depth: Some(5.0) };
        let cut = NewCut { name: None, start, kind, parts: vec![lower] };
        let request = Request {
            id: None,
            cut,
            scope: CutScope::ThisConfiguration,
            into_parts: false,
            shared: SharedParts::default(),
            hidden: Vec::new(),
        };
        let Err(why) = make(&mut state, request) else { panic!("an empty cut was added") };
        assert!(why.starts_with("Nothing was cut. plate<3>: "), "{why}");
        assert!(doc(&mut state).assembly().cuts.is_empty() && !doc(&mut state).redo(), "nothing to redo either");
    }

    #[test]
    fn a_new_series_leaves_the_part_files_alone_unless_asked_and_undoes_in_one_step() {
        let (mut state, [upper, ..], part) = stack("undo");
        let plain = std::fs::read(&part).unwrap();
        open(&mut state, CutTool::Holes);
        pick(&mut state, &upper, DVec3::new(10.0, 5.0, 50.0), DVec3::NEG_Z);
        let mut h = panel(state);
        click(&mut h, "Create hole series");
        let cuts = |h: &mut Harness<'static, AppState>| -> Vec<bool> {
            doc(h.state_mut()).assembly().cuts.iter().map(|c| c.written.is_some()).collect()
        };
        assert_eq!(cuts(&mut h), [false]);
        assert!(std::fs::read(&part).unwrap() == plain, "the part file is as it was");
        assert!(doc(h.state_mut()).undo());

        open(h.state_mut(), CutTool::Holes);
        pick(h.state_mut(), &upper, DVec3::new(10.0, 5.0, 50.0), DVec3::NEG_Z);
        h.run_steps(3);
        click(&mut h, "Each part file");
        click(&mut h, "Create hole series");
        assert_eq!(cuts(&mut h), [true]);
        assert!(std::fs::read(&part).unwrap() != plain);
        assert!(doc(h.state_mut()).undo());
        assert!(cuts(&mut h).is_empty() && std::fs::read(&part).unwrap() == plain, "one Undo takes both back");
    }

    #[test]
    fn a_part_left_out_stays_out_and_one_not_on_the_line_stays_in() {
        let (mut state, [upper, middle, lower], _) = stack("ticks");
        let name = |state: &mut AppState, path: &OccurrencePath| {
            let row = doc(state).table().find(path).unwrap();
            doc(state).tree_label(row)
        };
        let names = [&upper, &middle, &lower].map(|path| name(&mut state, path));
        doc(&mut state).set_hidden(std::slice::from_ref(&middle), true).unwrap();
        open(&mut state, CutTool::Holes);
        pick(&mut state, &upper, DVec3::new(10.0, 5.0, 50.0), DVec3::NEG_Z);
        let mut h = panel(state);
        // The hidden plate is offered and not ticked; the others are.
        assert!(h.query_by_label(&format!("{} (hidden)", names[1])).is_some());
        click(&mut h, "Create hole series");
        let parts = |h: &mut Harness<'static, AppState>| doc(h.state_mut()).assembly().cuts[0].parts.clone();
        assert_eq!(parts(&mut h), [upper.clone(), lower.clone()]);
        let id = doc(h.state_mut()).assembly().cuts[0].id;

        // Shown again, it is still left out when something else about the series changes.
        doc(h.state_mut()).set_hidden(std::slice::from_ref(&middle), false).unwrap();
        edit(h.state_mut(), id);
        h.state_mut().assembly.cuts.size = "M5".into();
        h.run_steps(3);
        click(&mut h, "Apply");
        assert_eq!(parts(&mut h), [upper.clone(), lower.clone()]);

        // A suppressed part keeps its place in the series.
        doc(h.state_mut()).set_suppressed(std::slice::from_ref(&lower), true).unwrap();
        edit(h.state_mut(), id);
        h.state_mut().assembly.cuts.size = "M6".into();
        h.run_steps(3);
        assert!(h.query_by_label(&format!("{} (suppressed)", names[2])).is_some());
        click(&mut h, &names[1]);
        click(&mut h, "Apply");
        assert_eq!(parts(&mut h), [upper, middle, lower]);
    }

    /// Undo leaves a cut being changed with a start of the assembly's, never the one clicked
    /// before it. What was typed stays unless undo changed the cut itself.
    #[test]
    fn undo_puts_a_cut_being_changed_back_on_the_cut() {
        let (mut state, [upper, middle, _], _) = stack("changed");
        let state = &mut state;
        let undo = |state: &mut AppState| {
            crate::assembly::step(state, true).unwrap();
            crate::picks::follow(state);
        };
        // The panel shows the parts in reach before its button can be pressed.
        let press = |state: &mut AppState| {
            let s = state.assembly.session.as_mut().unwrap();
            state.assembly.cuts.follow(&mut s.doc);
            apply(state);
        };
        open(state, CutTool::Holes);
        pick(state, &upper, DVec3::new(10.0, 5.0, 50.0), DVec3::NEG_Z);
        press(state);
        let made = doc(state).assembly().cuts[0].clone();
        doc(state).set_hidden(std::slice::from_ref(&middle), true).unwrap();

        // Undo of another step: the start clicked goes, the size typed stays.
        edit(state, made.id);
        state.assembly.cuts.size = "M5".into();
        crate::picks::follow(state);
        pick(state, &upper, DVec3::new(-10.0, -5.0, 50.0), DVec3::NEG_Z);
        crate::picks::follow(state);
        assert_ne!(state.assembly.cuts.start.as_ref(), Some(&made.start), "the new start is picked");
        undo(state);
        assert_eq!(state.assembly.cuts.start.as_ref(), Some(&made.start));
        assert_eq!(state.assembly.cuts.size, "M5");
        press(state);
        let changed = doc(state).assembly().cuts[0].clone();
        assert_eq!((&changed.start, &changed.parts), (&made.start, &made.parts));
        assert_ne!(changed.kind, made.kind);

        // Undo of a change to the cut itself: the fields say what the cut is again.
        edit(state, made.id);
        state.assembly.cuts.size = "M8".into();
        undo(state);
        assert_eq!(state.assembly.cuts.size, "M6");
        // Undo of the cut: there is nothing left to change.
        undo(state);
        assert_eq!(state.assembly.cuts.open, None);
    }
}

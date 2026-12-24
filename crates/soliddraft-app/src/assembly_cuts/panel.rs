//! The Hole series and Assembly cut panel, in the assembly's property area.

use glam::DVec3;
use soliddraft_assembly::{
    AssemblyDocument, CutKind, CutProfile, CutScope, CutStart, LastHole, NewCut, OccurrencePath, SharedParts,
    WritePlan, hole_sizes,
};
use soliddraft_model::hole_wizard::HoleFit;
use soliddraft_model::thread::INTERNAL_CLASSES;

use super::{CutAction, CutTool, Request, make};
use crate::state::{AppState, NoteKind};
use crate::theme;

/// The panel's fields.
pub struct Draft {
    pub open: Option<CutTool>,
    /// The cut being changed.
    editing: Option<u32>,
    start: Option<CutStart>,
    /// How far the start moved from where it was picked, along the face.
    nudge: [f64; 2],
    /// The parts the cut reaches, and whether each is ticked.
    reached: Vec<(OccurrencePath, bool)>,
    /// What `reached` was worked out for.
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
    /// The part files the holes would go in, for the cut as last asked.
    plan: Option<(NewCut, Result<WritePlan, String>)>,
}

impl Default for Draft {
    fn default() -> Draft {
        Draft {
            open: None,
            editing: None,
            start: None,
            nudge: [0.0; 2],
            reached: Vec::new(),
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
            // A hole series drills real holes unless the user keeps them in the assembly.
            // A page has no part files to write.
            into_parts: !cfg!(target_arch = "wasm32"),
            everywhere: false,
            shared: SharedParts::NewConfiguration,
            plan: None,
        }
    }
}

impl Draft {
    /// The start as the fields move it.
    fn start(&self) -> Option<CutStart> {
        let mut start = self.start.clone()?;
        let [normal, across] = [start.normal, start.x_dir].map(DVec3::from_array);
        let moved = DVec3::from_array(start.point) + across * self.nudge[0] + normal.cross(across) * self.nudge[1];
        start.point = moved.to_array();
        Some(start)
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

    /// Works out which parts the cut reaches when the start or the sizes changed, keeping
    /// the ticks.
    fn follow(&mut self, doc: &mut AssemblyDocument) {
        let Some(start) = self.start() else { return };
        let asked = (start, self.kind());
        if self.asked.as_ref() == Some(&asked) {
            return;
        }
        let unticked: Vec<OccurrencePath> = self.reached.iter().filter(|(_, on)| !on).map(|(p, _)| p.clone()).collect();
        let reached = doc.parts_reached(&asked.0, &asked.1).into_iter();
        self.reached = reached.map(|p| (p.clone(), !unticked.contains(&p))).collect();
        self.asked = Some(asked);
    }

    fn cut(&self) -> Option<NewCut> {
        let parts: Vec<_> = self.reached.iter().filter(|(_, on)| *on).map(|(p, _)| p.clone()).collect();
        Some(NewCut { name: None, start: self.start()?, kind: self.kind(), parts })
    }

    fn holes_into_parts(&self) -> bool {
        self.open == Some(CutTool::Holes) && self.into_parts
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
    let mut draft = Draft {
        open: Some(if cut.is_holes() { CutTool::Holes } else { CutTool::Cut }),
        editing: Some(id),
        start: Some(cut.start.clone()),
        reached: cut.parts.iter().map(|p| (p.clone(), true)).collect(),
        into_parts: cut.written.is_some(),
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
    draft.asked = Some((cut.start, cut.kind));
    state.assembly.cuts = draft;
    alone(state);
}

pub(super) fn pick(state: &mut AppState, path: &OccurrencePath, origin: DVec3, dir: DVec3) {
    let Some(s) = state.assembly.session.as_mut() else { return };
    match s.doc.cut_start_under(path, origin, dir) {
        Ok(start) => {
            let draft = &mut state.assembly.cuts;
            draft.start = Some(start);
            draft.nudge = [0.0; 2];
            draft.reached.clear();
            draft.asked = None;
        }
        Err(why) => state.note(crate::geometry_message::for_user(&why), NoteKind::Info),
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
    };
    match make(state, request) {
        Ok(made) => {
            let (words, kind) = made.words();
            super::close(state);
            state.note(words, kind);
        }
        Err(e) => state.note(e, NoteKind::Error),
    }
}

fn millimetres(ui: &mut egui::Ui, label: &str, value: &mut f64, lowest: f64) {
    ui.horizontal(|ui| {
        ui.label(label);
        ui.add(egui::DragValue::new(value).speed(0.1).range(lowest..=100_000.0).suffix(" mm"));
    });
}

/// A depth that may be left open.
fn depth(ui: &mut egui::Ui, open: &str, value: &mut Option<f64>) {
    let mut through = value.is_none();
    if ui.checkbox(&mut through, open).changed() {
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
        ui.radio_value(&mut draft.last, LastHole::Tapped, "Tapped");
        ui.radio_value(&mut draft.last, LastHole::Clearance, "Clearance");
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
        ui.radio_value(&mut draft.round, true, "Round");
        ui.radio_value(&mut draft.round, false, "Rectangle");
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
    ui.label(egui::RichText::new(words).size(11.0).color(theme::muted()));
}

/// Where a hole series goes, and what that changes on disk.
fn destination(ui: &mut egui::Ui, draft: &mut Draft, doc: &mut AssemblyDocument) {
    ui.label("Holes go in");
    if cfg!(target_arch = "wasm32") {
        ui.label("This assembly");
        note(ui, "Writing them into the part files in the browser: Coming soon");
        return;
    }
    ui.radio_value(&mut draft.into_parts, true, "Each part file");
    ui.radio_value(&mut draft.into_parts, false, "This assembly only");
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
                ui.colored_label(theme::warn(), format!("{} is also used by {}", name(&part.file), others.join(", ")));
                used = true;
            }
            if used {
                ui.radio_value(&mut draft.shared, SharedParts::NewConfiguration, "New configuration of the part");
                ui.radio_value(&mut draft.shared, SharedParts::WriteAnyway, "Write anyway");
                ui.radio_value(&mut draft.shared, SharedParts::SaveCopy, "Save a copy of the part");
            }
            note(ui, "Part files are saved at once. Undo does not change them back.");
        }
        Some(Err(why)) => {
            ui.colored_label(theme::warn(), why);
        }
        None => {}
    }
}

pub(crate) fn show(ui: &mut egui::Ui, state: &mut AppState) {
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
    let label = |doc: &AssemblyDocument, path: &OccurrencePath| {
        doc.table().find(path).map_or_else(|| path.to_string(), |row| doc.label(row))
    };
    match &draft.start {
        None => {
            ui.label("Click a flat face in the view where it starts");
        }
        Some(start) => {
            ui.label(format!("Starts on {}", label(doc, &start.path)));
            ui.horizontal(|ui| {
                ui.label("Move");
                for value in &mut draft.nudge {
                    ui.add(egui::DragValue::new(value).speed(0.1).suffix(" mm"));
                }
            });
            note(ui, "Click another face to start there instead.");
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
        ui.label(if draft.reached.is_empty() { "It reaches no part" } else { "Parts" });
        for (path, on) in &mut draft.reached {
            ui.checkbox(on, label(doc, path));
        }
    }
    if let Some(id) = draft.editing {
        for result in doc.cut_results().iter().filter(|r| r.cut == id).map(super::spoken) {
            if let Some(why) = &result.problem {
                ui.colored_label(theme::warn(), format!("{}: {why}", result.label));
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
        ui.radio_value(&mut draft.everywhere, false, "This configuration only");
        ui.radio_value(&mut draft.everywhere, true, "Every configuration");
    }
    ui.add_space(6.0);
    let ready = draft.cut().is_some_and(|c| !c.parts.is_empty());
    let words = match (tool, draft.editing) {
        (_, Some(_)) => "Apply",
        (CutTool::Holes, None) => "Create hole series",
        (CutTool::Cut, None) => "Create cut",
    };
    if ui.add_enabled(ready, egui::Button::new(words)).clicked() {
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
}

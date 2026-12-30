//! The Replace, Mirror and Pattern panel in the property area.

use super::{Operation, PartOpsAction, chosen_components, face_plane, picked, put_pattern, refusal_words};
use crate::assembly::AssemblySession;
use crate::state::{AppState, NoteKind};
use crate::theme;
use soliddraft_assembly::{
    ComponentId, Flags, FollowSource, Hand, MirrorAxis, MirrorChoice, MirrorPlane, OccurrencePath, PatternRule,
};
use soliddraft_document::DocKind;
use std::collections::BTreeMap;

const AXES: [&str; 3] = ["X", "Y", "Z"];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum PlaneChoice {
    #[default]
    Right,
    Front,
    Top,
    Face,
}

impl PlaneChoice {
    const ALL: [(PlaneChoice, &str); 4] = [
        (PlaneChoice::Right, "Right plane"),
        (PlaneChoice::Front, "Front plane"),
        (PlaneChoice::Top, "Top plane"),
        (PlaneChoice::Face, "Flat face"),
    ];
}

/// What one mirrored component or part is picked to be. Without a pick it is what gives the
/// mirror image.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Choice {
    pub opposite: bool,
    pub flip: Option<MirrorAxis>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Kind {
    #[default]
    Linear,
    Circular,
    Follow,
}

/// One direction of a linear pattern as the fields hold it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Line {
    pub axis: usize,
    pub spacing: f64,
    pub count: u32,
}

impl Line {
    fn direction(&self) -> [f64; 3] {
        let mut d = [0.0; 3];
        d[self.axis] = 1.0;
        d
    }

    /// The fields a stored direction fills. `None` for one along no axis.
    fn of(direction: [f64; 3], spacing: f64, count: u32) -> Option<Line> {
        let axis = (0..3).find(|i| direction[*i] != 0.0 && (0..3).all(|k| k == *i || direction[k] == 0.0))?;
        Some(Line { axis, spacing: spacing * direction[axis].signum(), count })
    }
}

/// What a mirror is asked for: each component's choice, and those of single parts inside
/// opposite-hand sub-assemblies.
pub(crate) type Request = (Vec<(ComponentId, MirrorChoice)>, BTreeMap<OccurrencePath, MirrorChoice>);

/// The panel's fields.
pub struct Draft {
    pub open: Option<Operation>,
    pub(crate) every_copy: bool,
    pub(crate) plane: PlaneChoice,
    /// The picked face's plane and its name.
    pub(crate) face: Option<(MirrorPlane, String)>,
    pub(crate) choices: BTreeMap<OccurrencePath, Choice>,
    pub(crate) preview: super::preview::Preview,
    pub(crate) kind: Kind,
    pub(crate) first: Line,
    pub(crate) second: Option<Line>,
    pub(crate) axis: usize,
    pub(crate) centre: [f64; 3],
    pub(crate) angle: f64,
    pub(crate) around: u32,
    pub(crate) follow: Option<ComponentId>,
    pub(crate) feature: String,
    sources: Option<(ComponentId, Result<Vec<FollowSource>, String>)>,
    /// Members to leave out, as typed.
    pub(crate) skip: String,
    /// The pattern's stored rule, kept when the fields cannot say it.
    kept: Option<PatternRule>,
    /// The components an edited pattern repeats.
    seeds: Vec<ComponentId>,
    /// The pattern being changed, as the fields were filled from it.
    was: Option<soliddraft_assembly::Pattern>,
}

impl Default for Draft {
    fn default() -> Draft {
        Draft {
            open: None,
            every_copy: false,
            plane: PlaneChoice::Right,
            face: None,
            choices: BTreeMap::new(),
            preview: Default::default(),
            kind: Kind::Linear,
            first: Line { axis: 0, spacing: 50.0, count: 3 },
            second: None,
            axis: 2,
            centre: [0.0; 3],
            angle: 90.0,
            around: 4,
            follow: None,
            feature: String::new(),
            sources: None,
            skip: String::new(),
            kept: None,
            seeds: Vec::new(),
            was: None,
        }
    }
}

impl Draft {
    /// Lets go of the face picked as the mirror plane. If the pattern being changed is no
    /// longer what the fields were filled from, they are filled again, and the panel closes
    /// when the pattern is gone.
    pub(crate) fn release_picks(&mut self, session: &AssemblySession) {
        self.face = None;
        let Some(operation @ Operation::EditPattern(id)) = self.open else { return };
        let pattern = session.doc.assembly().pattern(id);
        if pattern != self.was.as_ref() {
            *self = pattern.map(|_| Draft::opened(session, operation)).unwrap_or_default();
        }
    }

    pub(crate) fn opened(session: &AssemblySession, operation: Operation) -> Draft {
        let mut draft = Draft { open: Some(operation), ..Draft::default() };
        let Operation::EditPattern(id) = operation else { return draft };
        let Some(pattern) = session.doc.assembly().pattern(id) else { return draft };
        draft.was = Some(pattern.clone());
        draft.seeds = pattern.seeds.clone();
        draft.skip = pattern.skipped.iter().map(u32::to_string).collect::<Vec<_>>().join(", ");
        match &pattern.rule {
            PatternRule::Linear { direction, spacing, count, second } => {
                let first = Line::of(*direction, *spacing, *count);
                let across = second.as_ref().map(|s| Line::of(s.direction, s.spacing, s.count));
                match (first, across) {
                    (Some(first), None) => draft.first = first,
                    (Some(first), Some(Some(second))) => (draft.first, draft.second) = (first, Some(second)),
                    _ => draft.kept = Some(pattern.rule.clone()),
                }
            }
            PatternRule::Circular { origin, axis, angle, count } => {
                draft.kind = Kind::Circular;
                (draft.centre, draft.angle, draft.around) = (*origin, *angle, *count);
                match Line::of(*axis, 1.0, 1) {
                    Some(line) => (draft.axis, draft.angle) = (line.axis, *angle * line.spacing),
                    None => draft.kept = Some(pattern.rule.clone()),
                }
            }
            PatternRule::Driven { component, feature, .. } => {
                draft.kind = Kind::Follow;
                draft.follow = Some(*component);
                draft.feature = feature.to_string();
                draft.kept = Some(pattern.rule.clone());
            }
        }
        draft
    }

    /// The mirror plane the fields name.
    pub(crate) fn mirror_plane(&self) -> Option<MirrorPlane> {
        match self.plane {
            PlaneChoice::Right => MirrorPlane::datum("right"),
            PlaneChoice::Front => MirrorPlane::datum("front"),
            PlaneChoice::Top => MirrorPlane::datum("top"),
            PlaneChoice::Face => self.face.as_ref().map(|(plane, _)| *plane),
        }
    }

    fn mirror_choice(&self, path: &OccurrencePath) -> MirrorChoice {
        match self.choices.get(path) {
            None => MirrorChoice::Automatic,
            Some(Choice { opposite: true, .. }) => MirrorChoice::Opposite { file: None },
            Some(Choice { flip, .. }) => MirrorChoice::Same { flip: *flip },
        }
    }

    /// What the mirror would be asked for, for the components chosen now.
    pub(crate) fn mirror_request(&self, session: &AssemblySession) -> Result<Request, String> {
        let chosen = chosen_components(session)?;
        if chosen.is_empty() {
            return Err("choose the components to mirror in the tree".into());
        }
        let items = chosen.iter().map(|c| (*c, self.mirror_choice(&(*c).into()))).collect();
        let inner =
            self.choices.keys().filter(|p| p.steps().len() > 1).map(|p| (p.clone(), self.mirror_choice(p))).collect();
        Ok((items, inner))
    }

    fn skipped(&self) -> Result<Vec<u32>, String> {
        self.skip
            .split([',', ' '])
            .filter(|s| !s.is_empty())
            .map(|s| s.parse().map_err(|_| format!("{s} is not a member number")))
            .collect()
    }

    /// Keeps the places left out when a count that numbers the members changes from `was`.
    fn renumber_skipped(&mut self, was: Option<PatternRule>) {
        let (Some(was), Some(now), Ok(skipped)) = (was, self.rule(), self.skipped()) else { return };
        if was == now || skipped.is_empty() {
            return;
        }
        let number = was.renumbering(&now);
        let kept: Vec<String> = skipped.iter().filter_map(|i| number(*i)).map(|i| i.to_string()).collect();
        self.skip = kept.join(", ");
    }

    fn rule(&self) -> Option<PatternRule> {
        if let Some(rule) = &self.kept {
            return Some(rule.clone());
        }
        match self.kind {
            Kind::Linear => Some(PatternRule::Linear {
                direction: self.first.direction(),
                spacing: self.first.spacing,
                count: self.first.count,
                second: self.second.map(|s| soliddraft_assembly::Direction {
                    direction: s.direction(),
                    spacing: s.spacing,
                    count: s.count,
                }),
            }),
            Kind::Circular => {
                let mut axis = [0.0; 3];
                axis[self.axis] = 1.0;
                Some(PatternRule::Circular { origin: self.centre, axis, angle: self.angle, count: self.around })
            }
            Kind::Follow => None,
        }
    }
}

/// Makes the mirror the fields say.
pub(super) fn mirror(state: &mut AppState) {
    let draft = &state.assembly.part_ops;
    let Some(plane) = draft.mirror_plane() else {
        return state.note("Click a flat face to mirror across", NoteKind::Refused);
    };
    let Some(session) = state.assembly.session.as_ref() else { return };
    let result = draft.mirror_request(session).and_then(|(items, inner)| super::mirror(state, &plane, &items, &inner));
    match result {
        Ok(done) => {
            super::close(state);
            let n = done.components.len();
            let files = match done.files.len() {
                0 => String::new(),
                1 => ", 1 new file".to_owned(),
                f => format!(", {f} new files"),
            };
            let said = format!("Mirrored {n} component{}{files}", if n == 1 { "" } else { "s" });
            let kind = if done.exact { NoteKind::Ok } else { NoteKind::Warn };
            state.note(crate::assembly::with_notes(said, &done.notes), kind);
        }
        Err(e) => state.note(e, NoteKind::Error),
    }
}

/// Makes or changes the pattern the fields say.
pub(super) fn pattern(state: &mut AppState) {
    let draft = &state.assembly.part_ops;
    let (id, seeds) = match draft.open {
        Some(Operation::EditPattern(id)) => (Some(id), Ok(draft.seeds.clone())),
        _ => (None, state.assembly.session.as_ref().map_or(Ok(Vec::new()), chosen_components)),
    };
    let (follow, feature, rule, skipped) = (draft.follow, draft.feature.clone(), draft.rule(), draft.skipped());
    let result = seeds.and_then(|seeds| {
        let skipped = skipped?;
        let rule = match rule {
            Some(rule) => rule,
            None => {
                let follow = follow.ok_or("choose the part to follow")?;
                if feature.is_empty() {
                    return Err("choose what to follow".into());
                }
                let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
                s.doc.follow_rule(follow, &feature, &seeds, None).map_err(refusal_words)?
            }
        };
        put_pattern(state, id, seeds, rule, skipped)
    });
    match result {
        Ok(_) => {
            super::close(state);
            state.note(if id.is_some() { "Changed the pattern" } else { "Patterned" }, NoteKind::Ok);
        }
        Err(e) => state.note(e, NoteKind::Error),
    }
}

/// Takes the clicked face as the mirror plane.
pub(super) fn pick_face(state: &mut AppState, path: OccurrencePath, name: &str) {
    if state.assembly.part_ops.open != Some(Operation::Mirror) {
        return;
    }
    let label = state
        .assembly
        .session
        .as_ref()
        .and_then(|s| s.doc.table().find(&path).map(|row| s.doc.listed_label(row)))
        .unwrap_or_else(|| path.to_string());
    match picked(name).and_then(|face| {
        let words = match &face {
            soliddraft_assembly::FaceSelector::Picked(face) => face.label.clone(),
            _ => String::new(),
        };
        face_plane(state, path, face).map(|plane| (plane, format!("{label} · {words}")))
    }) {
        Ok(face) => {
            state.assembly.part_ops.plane = PlaneChoice::Face;
            state.assembly.part_ops.face = Some(face);
        }
        Err(e) => state.note(e, NoteKind::Refused),
    }
}

/// The panel. Nothing shows while it is closed.
pub fn show(ui: &mut egui::Ui, state: &mut AppState) {
    crate::form_keys::form(ui, |ui, accept| {
        let Some(operation) = state.assembly.part_ops.open else { return };
        if operation == Operation::ToSolid {
            ui.add_space(8.0);
            return crate::to_solid::panel(ui, state);
        }
        let mut actions = Vec::new();
        ui.add_space(8.0);
        let held: Vec<String> = state
            .assembly
            .held
            .iter()
            .filter(|d| matches!(d.kind, DocKind::Part | DocKind::Assembly))
            .filter_map(|d| d.path.as_ref()?.file_name().map(|n| n.to_string_lossy().into_owned()))
            .collect();
        let draft = &mut state.assembly.part_ops;
        let Some(session) = state.assembly.session.as_mut() else { return };
        let chosen = match operation {
            Operation::EditPattern(_) => Ok(draft.seeds.clone()),
            _ => chosen_components(session),
        };
        theme::section_label(
            ui,
            match operation {
                Operation::Replace => "Replace part",
                Operation::Mirror => "Mirror components",
                Operation::Pattern => "Pattern components",
                Operation::EditPattern(_) => "Edit pattern",
                Operation::ToSolid => unreachable!("it has a panel of its own"),
            },
        );
        let chosen = match chosen {
            Ok(chosen) if !chosen.is_empty() => chosen,
            other => {
                let why = other.err().unwrap_or_else(|| "Choose components in the tree".to_owned());
                ui.label(why);
                if ui.button("Cancel").clicked() {
                    actions.push(PartOpsAction::Close);
                }
                for action in actions {
                    super::apply(state, action);
                }
                return;
            }
        };
        let name_of = |session: &AssemblySession, c: ComponentId| {
            session.doc.table().find(&c.into()).map_or_else(|| c.to_string(), |row| session.doc.listed_label(row))
        };
        for c in &chosen {
            ui.label(name_of(session, *c));
        }
        ui.add_space(4.0);
        match operation {
            Operation::Replace => {
                let source = session.doc.assembly().component(chosen[0]).map(|c| c.source);
                let copies = session.doc.assembly().components.iter().filter(|c| Some(c.source) == source).count();
                crate::look::choice(ui, &mut draft.every_copy, false, "This component");
                crate::look::choice(ui, &mut draft.every_copy, true, format!("Every copy of its file ({copies})"));
                if cfg!(target_arch = "wasm32") {
                    ui.label("Replace with an uploaded file:");
                    for name in &held {
                        if ui.button(name).clicked() {
                            actions.push(PartOpsAction::ReplaceHeld(name.clone()));
                        }
                    }
                } else if ui.button("Choose file…").clicked() {
                    actions.push(PartOpsAction::Replace(None));
                }
            }
            Operation::ToSolid => {}
            Operation::Mirror => mirror_fields(ui, draft, session, &chosen, accept, &mut actions),
            Operation::Pattern | Operation::EditPattern(_) => {
                pattern_fields(ui, draft, session, &chosen);
                let words = if operation == Operation::Pattern { "Create pattern" } else { "Apply pattern" };
                if ui.button(words).clicked() || accept {
                    actions.push(PartOpsAction::Pattern);
                }
                if let Operation::EditPattern(id) = operation
                    && ui.button("Delete pattern").clicked()
                {
                    actions.push(PartOpsAction::DeletePattern(id));
                }
            }
        }
        if ui.button("Cancel").clicked() {
            actions.push(PartOpsAction::Close);
        }
        for action in actions {
            super::apply(state, action);
        }
    });
}

fn mirror_fields(
    ui: &mut egui::Ui,
    draft: &mut Draft,
    session: &mut AssemblySession,
    chosen: &[ComponentId],
    accept: bool,
    actions: &mut Vec<PartOpsAction>,
) {
    ui.label("Mirror across");
    ui.horizontal_wrapped(|ui| {
        for (choice, words) in PlaneChoice::ALL {
            ui.selectable_value(&mut draft.plane, choice, words);
        }
    });
    if draft.plane == PlaneChoice::Face {
        match &draft.face {
            Some((_, name)) => ui.label(name),
            None => ui.label("Click a flat face in the view"),
        };
    }
    ui.add_space(6.0);
    if !session.doc.is_loading() {
        super::preview::plan(draft, session);
    }
    for c in chosen {
        let path: OccurrencePath = (*c).into();
        let Some(row) = session.doc.table().find(&path) else { continue };
        if !choice_row(ui, draft, session, row) || !session.doc.table().flags(row).has(Flags::ASSEMBLY) {
            continue;
        }
        // Each part inside an opposite-hand sub-assembly has its own choice.
        let mut stack: Vec<_> = session.doc.table().children(row).collect();
        stack.reverse();
        while let Some(inner) = stack.pop() {
            let table = session.doc.table();
            if table.flags(inner).has(Flags::REMOVED) {
                continue;
            }
            let opposite = choice_row(ui, draft, session, inner);
            if table.flags(inner).has(Flags::ASSEMBLY) && opposite {
                let mut below: Vec<_> = table.children(inner).collect();
                below.reverse();
                stack.extend(below);
            }
        }
    }
    if let Some(refused) = &draft.preview.refused {
        small(ui, refused, theme::warn());
    }
    small(ui, "The view shows where the copies go before you create them.", theme::muted());
    if ui.button("Create mirror").clicked() || accept {
        actions.push(PartOpsAction::Mirror);
    }
}

fn small(ui: &mut egui::Ui, words: &str, colour: egui::Color32) {
    ui.label(egui::RichText::new(words).size(theme::text::SMALL).color(colour));
}

/// What the panel says under a part's choice, and whether it is a warning: the copy may not be
/// the mirror image.
fn hand_words(shown: &super::preview::Shown, mesh: bool, inside: bool) -> Option<(String, bool)> {
    let said = |words: &str, warns| Some((words.to_owned(), warns));
    if shown.opposite {
        return match shown.hand? {
            Hand::Handed => said("It has a left and a right hand. Its mirror image is a new part.", false),
            Hand::Either(_) if !inside => {
                said("It is symmetric. The same part, turned, is its mirror image too.", false)
            }
            _ => None,
        };
    }
    match (shown.mirrors, shown.hand?) {
        (Some(true), _) => said("It is symmetric, so the same part turned is its mirror image.", false),
        (Some(false), Hand::Either(_)) => {
            said("Turned this way it is not the mirror image. Set Flipped axis to Automatic.", true)
        }
        (Some(false), _) if mesh => said(
            "It has a left and a right hand, so the same mesh turned is not its mirror image. Convert it to solid \
             to make its opposite hand.",
            true,
        ),
        (Some(false), _) => said(
            "It has a left and a right hand, so the same part turned is not its mirror image. Choose Opposite hand.",
            true,
        ),
        (None, _) if mesh => said("Turned, it may differ from its mirror image.", true),
        (None, _) => said("Turned, it may differ from its mirror image. Opposite hand does not.", true),
    }
}

/// The choice for the part or sub-assembly at `row`. Whether it is an opposite hand.
fn choice_row(
    ui: &mut egui::Ui,
    draft: &mut Draft,
    session: &AssemblySession,
    row: soliddraft_assembly::OccurrenceIndex,
) -> bool {
    let path = session.doc.table().path(row);
    let name = session.doc.listed_label(row);
    let shown = draft.preview.shown(&path, draft.choices.get(&path));
    let reference = session.doc.reference(session.doc.table().definition(row));
    let mesh = reference.is_some_and(|r| r.kind == DocKind::Mesh);
    let flip = draft.choices.get(&path).and_then(|choice| choice.flip);
    let mut choice = Choice { opposite: shown.opposite, flip };
    let was = choice;
    ui.push_id(&path, |ui| {
        ui.indent("choice", |ui| {
            ui.strong(&name);
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut choice.opposite, false, "Same part");
                ui.selectable_value(&mut choice.opposite, true, "Opposite hand");
            });
            if !choice.opposite {
                let words = |flip: Option<MirrorAxis>| match flip {
                    None => "Automatic",
                    Some(axis) => AXES[axis as usize],
                };
                egui::ComboBox::new("flip", "Flipped axis").selected_text(words(choice.flip)).show_ui(ui, |ui| {
                    for flip in [None].into_iter().chain(MirrorAxis::ALL.map(Some)) {
                        ui.selectable_value(&mut choice.flip, flip, words(flip));
                    }
                });
            }
            if let Some((words, warns)) = hand_words(&shown, mesh, path.steps().len() > 1) {
                small(ui, &words, if warns { theme::warn() } else { theme::muted() });
            }
        });
    });
    if choice != was {
        draft.choices.insert(path, choice);
    }
    choice.opposite
}

fn number(ui: &mut egui::Ui, label: &str, value: &mut f64, unit: &str) {
    ui.label(label);
    let response = ui.add(crate::number_field::NumberField::new(value).speed(1.0).max_decimals(4).suffix(unit));
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::DragValue, true, label));
    ui.end_row();
}

fn count(ui: &mut egui::Ui, label: &str, value: &mut u32) {
    ui.label(label);
    let response = ui.add(crate::number_field::NumberField::new(value).speed(0.1).range(1..=10_000));
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::DragValue, true, label));
    ui.end_row();
}

fn axis(ui: &mut egui::Ui, label: &str, value: &mut usize) {
    ui.label(label);
    ui.horizontal(|ui| {
        for (i, name) in AXES.into_iter().enumerate() {
            ui.selectable_value(value, i, name).widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::SelectableLabel, true, format!("{label} {name}"))
            });
        }
    });
    ui.end_row();
}

fn pattern_fields(ui: &mut egui::Ui, draft: &mut Draft, session: &mut AssemblySession, chosen: &[ComponentId]) {
    let kind = draft.kind;
    let was = draft.rule();
    ui.horizontal_wrapped(|ui| {
        ui.selectable_value(&mut draft.kind, Kind::Linear, "In a line");
        ui.selectable_value(&mut draft.kind, Kind::Circular, "Round an axis");
        ui.selectable_value(&mut draft.kind, Kind::Follow, "Following a part");
    });
    if draft.kind != kind {
        draft.kept = None;
    }
    if draft.kept.is_some() && draft.kind != Kind::Follow {
        ui.label("This pattern's direction was set elsewhere; choose another kind to change it.");
    }
    egui::Grid::new("component_pattern").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| match draft.kind {
        Kind::Linear => {
            axis(ui, "Direction", &mut draft.first.axis);
            number(ui, "Spacing", &mut draft.first.spacing, " mm");
            count(ui, "Count", &mut draft.first.count);
            let mut two = draft.second.is_some();
            ui.label("");
            crate::look::tick(ui, &mut two, "Second direction");
            ui.end_row();
            let across = (draft.first.axis + 1) % 3;
            draft.second = two.then(|| draft.second.unwrap_or(Line { axis: across, spacing: 50.0, count: 2 }));
            if let Some(second) = &mut draft.second {
                axis(ui, "Second direction", &mut second.axis);
                number(ui, "Second spacing", &mut second.spacing, " mm");
                count(ui, "Second count", &mut second.count);
            }
        }
        Kind::Circular => {
            axis(ui, "Axis", &mut draft.axis);
            for (i, name) in AXES.into_iter().enumerate() {
                number(ui, &format!("Axis through {name}"), &mut draft.centre[i], " mm");
            }
            number(ui, "Angle between", &mut draft.angle, "°");
            count(ui, "Count", &mut draft.around);
        }
        Kind::Follow => follow_fields(ui, draft, session, chosen),
    });
    draft.renumber_skipped(was);
    ui.label("Leave out members (numbers, 0 is the original)");
    let response = ui.text_edit_singleline(&mut draft.skip);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, "Leave out members"));
}

fn follow_fields(ui: &mut egui::Ui, draft: &mut Draft, session: &mut AssemblySession, chosen: &[ComponentId]) {
    let parts: Vec<(ComponentId, String)> = session
        .components()
        .into_iter()
        .filter(|r| !session.doc.table().flags(*r).has(Flags::ASSEMBLY))
        .map(|r| (session.doc.table().step(r).component, session.doc.listed_label(r)))
        .filter(|(c, _)| !chosen.contains(c))
        .collect();
    let name = |c: Option<ComponentId>| {
        c.and_then(|c| parts.iter().find(|(id, _)| *id == c)).map_or("Choose a part", |(_, n)| n.as_str()).to_owned()
    };
    let was = draft.follow;
    ui.label("Part");
    egui::ComboBox::from_id_salt("follow_part").selected_text(name(draft.follow)).show_ui(ui, |ui| {
        for (id, words) in &parts {
            ui.selectable_value(&mut draft.follow, Some(*id), words);
        }
    });
    ui.end_row();
    if draft.follow != was {
        (draft.feature, draft.kept) = (String::new(), None);
    }
    let Some(part) = draft.follow else { return };
    if draft.sources.as_ref().is_none_or(|(c, _)| *c != part) {
        draft.sources = Some((part, session.doc.follow_sources(part).map_err(refusal_words)));
    }
    let Some((_, sources)) = &draft.sources else { return };
    match sources {
        Ok(sources) if !sources.is_empty() => {
            // An edited pattern holds the feature's id until it is named here.
            if let Some(f) = sources.iter().find(|f| f.feature.to_string() == draft.feature) {
                draft.feature = f.name.clone();
            }
            let before = draft.feature.clone();
            ui.label("Follow");
            let shown = if draft.feature.is_empty() { "Choose holes or points" } else { &draft.feature };
            egui::ComboBox::from_id_salt("follow_feature").selected_text(shown).show_ui(ui, |ui| {
                for f in sources {
                    let words = format!("{} ({} places)", f.name, f.places);
                    ui.selectable_value(&mut draft.feature, f.name.clone(), words);
                }
            });
            ui.end_row();
            if !before.is_empty() && draft.feature != before {
                draft.kept = None;
            }
        }
        Ok(_) => {
            ui.label("That part has no holes, pattern or sketch points");
            ui.end_row();
        }
        Err(e) => {
            ui.label(e);
            ui.end_row();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assembly_cuts::panel::tests::tool;
    use egui_kittest::{Harness, kittest::Queryable};
    use serde_json::json;

    /// A saved plate of 30 x 20 x 5 with a post in one corner, or in its middle, at x = 190 in an
    /// assembly, chosen, with the Mirror panel open.
    fn posted(name: &str, post: [f64; 2]) -> AppState {
        let dir = std::env::temp_dir().join(format!("soliddraft-mirror-panel-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut state = AppState::new(crate::startup::new_document());
        for (i, (centre, [w, h], depth)) in
            [([0.0; 2], [30.0, 20.0], 5), (post, [6.0, 6.0], 25)].into_iter().enumerate()
        {
            let shape = json!({ "shape": "rectangle", "center": [centre[0], centre[1], 0], "width": w, "height": h });
            tool(&mut state, "sketch", json!({ "plane": "top", "shapes": [shape] }));
            let sketch = format!("Sketch{}", i + 1);
            tool(&mut state, "extrude", json!({ "sketch": sketch, "depth": depth, "flip": false }));
        }
        let part = dir.join(format!("{name}.dwprt"));
        tool(&mut state, "save", json!({ "path": part }));
        tool(&mut state, "make_assembly", json!({}));
        let placement = json!({ "translation": [190, 0, 0], "rotation": [0, 0, 0, 1] });
        let placed = tool(&mut state, "insert_component", json!({ "paths": [part], "placement": placement }));
        tool(&mut state, "assembly_save", json!({ "path": dir.join("rig.dwasm") }));
        let session = state.assembly.session.as_mut().unwrap();
        session.select(Some(placed["inserted"].as_str().unwrap().parse().unwrap()));
        super::super::apply(&mut state, PartOpsAction::Open(Operation::Mirror));
        state
    }

    fn said(state: &AppState) -> String {
        state.note.as_ref().map(|note| note.text.clone()).unwrap_or_default()
    }

    fn panel(state: AppState) -> Harness<'static, AppState> {
        let mut ready = false;
        let draw = move |ui: &mut egui::Ui, state: &mut AppState| {
            if ready {
                show(ui, state);
            } else {
                theme::install(ui.ctx(), theme::Mode::Light);
                ready = true;
            }
        };
        let mut h = Harness::builder().with_size([360.0, 900.0]).build_ui_state(draw, state);
        h.run_steps(4);
        h
    }

    /// Where the newest component's post is: the x range of its corners above the plate.
    fn post(state: &AppState) -> [f64; 2] {
        let doc = &state.assembly.session.as_ref().unwrap().doc;
        let row = doc.table().find(&doc.assembly().components.last().unwrap().id.into()).unwrap();
        let (mesh, at) = (doc.store().get(doc.table().definition(row)).mesh.clone().unwrap(), doc.table().world(row));
        let corners = mesh.positions.iter().map(|p| at.apply(glam::Vec3::from_array(*p).as_dvec3()));
        let xs = corners.filter(|p| p.z > 6.0).map(|p| p.x.round());
        xs.fold([f64::MAX, f64::MIN], |[low, high], x| [low.min(x), high.max(x)])
    }

    /// The post at x 199 to 205 of a part with a hand is mirrored to -205 to -199 as it is. Kept
    /// the same part, the panel says before it is made that it is not the mirror image.
    #[test]
    fn a_part_with_a_hand_is_mirrored_as_its_opposite_hand_and_a_symmetric_one_as_itself() {
        let mut h = panel(posted("handed", [12.0, 7.0]));
        assert_eq!(post(h.state()), [199.0, 205.0]);
        assert!(h.query_by_label("It has a left and a right hand. Its mirror image is a new part.").is_some());
        h.get_by_label("Create mirror").click();
        h.run_steps(3);
        assert_eq!(post(h.state()), [-205.0, -199.0]);
        assert_eq!(said(h.state()), "Mirrored 1 component, 1 new file");
        crate::assembly::step(h.state_mut(), true).unwrap();

        let session = h.state_mut().assembly.session.as_mut().unwrap();
        session.doc.finish_loading();
        let original = session.doc.assembly().components.last().unwrap().id;
        session.select(Some(original.into()));
        super::super::apply(h.state_mut(), PartOpsAction::Open(Operation::Mirror));
        h.run_steps(3);
        h.get_by_label("Same part").click();
        h.run_steps(3);
        let warning = "It has a left and a right hand, so the same part turned is not its mirror image. Choose \
                       Opposite hand.";
        assert!(h.query_by_label(warning).is_some());
        h.get_by_label("Create mirror").click();
        h.run_steps(3);
        assert_eq!(post(h.state()), [-181.0, -175.0], "the far side");
        let words = said(h.state());
        assert!(words.contains("the same part turned is not its mirror image; its opposite hand is"), "{words}");

        let mut h = panel(posted("symmetric", [12.0, 0.0]));
        assert!(h.query_by_label("It is symmetric, so the same part turned is its mirror image.").is_some());
        h.get_by_label("Create mirror").click();
        h.run_steps(3);
        assert_eq!(post(h.state()), [-205.0, -199.0]);
        assert_eq!(said(h.state()), "Mirrored 1 component");
    }

    /// A tool call that does not say what the copy is gets the mirror image.
    #[test]
    fn a_tool_mirrors_a_part_with_a_hand_as_its_opposite_hand() {
        let mut state = posted("called", [12.0, 7.0]);
        let last = state.assembly.session.as_ref().unwrap().doc.assembly().components.last().unwrap().id.to_string();
        let done = tool(&mut state, "assembly_mirror", json!({ "paths": [last], "plane": "right" }));
        assert_eq!(post(&state), [-205.0, -199.0]);
        assert_eq!((done["mirror_image"].as_bool(), done["files"].as_array().unwrap().len()), (Some(true), 1));
    }
}

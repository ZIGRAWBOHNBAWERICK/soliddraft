//! What each right-click offers: a target's commands in groups, taken from the shared
//! registry. A right-click opens them as one menu (see [`menu`]); Shift and a
//! right-click open the ring. Commands that do not work yet, or that mean nothing for the
//! thing clicked, are left out of both. With two or more sketch entities selected, the
//! menu starts with the relations the whole selection can take.

use crate::commands::{self, CommandSpec, Context};
use crate::document::{Document, FeatureKind, Selection};
use crate::icons::Icon;
use crate::menu::{self, Mark, Row};
use crate::ring_menu;
use crate::sketch::ConstraintKind;
use crate::state::AppState;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Face,
    Edge,
    /// An origin plane or a plane feature.
    Plane,
    Feature,
    Body,
    Empty,
    SketchLine,
    EmptySketch,
    /// Two or more sketch entities: the menu is for the whole selection.
    SketchSelection,
}

impl Target {
    pub fn of(doc: &Document, selection: Option<Selection>) -> Self {
        match selection {
            Some(Selection::Face(_)) => Self::Face,
            Some(Selection::Edge(_)) => Self::Edge,
            Some(selection) if doc.plane_item(selection).is_some() => Self::Plane,
            Some(Selection::Feature(_)) => Self::Feature,
            Some(Selection::Body | Selection::Vertex(_)) => Self::Body,
            _ => Self::Empty,
        }
    }
}

/// A row of a menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entry {
    Command(&'static str),
    /// A second menu beside its row.
    More(&'static str, &'static [&'static [&'static str]]),
}

/// Rows about one target, set off by a thin line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Group {
    pub target: Target,
    pub entries: &'static [Entry],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuickCommand {
    pub target: Target,
    pub command: &'static str,
    pub label: &'static str,
}

#[derive(Clone, Copy, Debug)]
pub struct MenuSpec {
    /// The most likely action, on the tinted row at the top: the first one that applies.
    pub lead: &'static [(Target, &'static str)],
    pub groups: &'static [Group],
    pub quick: [QuickCommand; 8],
}

const fn q(target: Target, command: &'static str, label: &'static str) -> QuickCommand {
    QuickCommand { target, command, label }
}

const fn group(target: Target, entries: &'static [Entry]) -> Group {
    Group { target, entries }
}

use Entry::{Command as C, More};

/// What a face or an edge offers for the feature that made it.
const ITS_FEATURE: Group = group(
    Target::Feature,
    &[
        C("edit_feature"),
        C("edit_sketch"),
        C("delink"),
        C("suppress"),
        More(
            "More feature actions",
            &[&["repair_feature", "replace_import", "rollback_here", "rename"], &["delete_feature"]],
        ),
    ],
);
const ITS_BODY: Group = group(
    Target::Body,
    &[
        C("hide_body"),
        More(
            "More body actions",
            &[
                &["rename_body", "isolate", "show_dimensions"],
                &["mass_properties", "body_material", "body_appearance"],
                &["export_step", "export_flat_dxf"],
            ],
        ),
    ],
);
const DELETE_FEATURE: Group = group(Target::Feature, &[C("delete_feature")]);
const SCENES: Entry = More("Scene", &[&["scene_white", "scene_studio", "scene_faded", "scene_spot", "scene_graphite"]]);
/// The sketch itself, below what a right-click on its geometry offers.
const ITS_SKETCH: Group =
    group(Target::EmptySketch, &[C("normal_to"), C("zoom_fit"), C("sketch_dimensions"), C("exit_sketch")]);

/// One command model for every click target, shared by the menu and the ring.
pub static MENUS: [(Target, MenuSpec); 9] = [
    (
        Target::Face,
        MenuSpec {
            lead: &[(Target::Face, "sketch"), (Target::Feature, "edit_feature")],
            groups: &[
                group(
                    Target::Face,
                    &[
                        C("convert_entities"),
                        C("normal_to"),
                        C("reference_plane"),
                        C("measure"),
                        C("select_loop"),
                        C("appearance"),
                    ],
                ),
                ITS_FEATURE,
                ITS_BODY,
            ],
            quick: [
                q(Target::Face, "sketch", ""),
                q(Target::Face, "measure", ""),
                q(Target::Feature, "edit_feature", ""),
                q(Target::Body, "hide_body", ""),
                q(Target::Face, "normal_to", ""),
                q(Target::Body, "isolate", ""),
                q(Target::Feature, "edit_sketch", ""),
                q(Target::Face, "select_other", ""),
            ],
        },
    ),
    (
        Target::Edge,
        MenuSpec {
            lead: &[(Target::Edge, "fillet")],
            groups: &[
                group(
                    Target::Edge,
                    &[
                        C("chamfer"),
                        C("edge_flange"),
                        C("measure"),
                        C("convert_entities"),
                        C("select_tangent_chain"),
                        C("select_loop"),
                    ],
                ),
                ITS_FEATURE,
                ITS_BODY,
            ],
            quick: [
                q(Target::Edge, "fillet", ""),
                q(Target::Edge, "measure", ""),
                q(Target::Edge, "chamfer", ""),
                q(Target::Body, "hide_body", ""),
                q(Target::Edge, "select_tangent_chain", "Tangent chain"),
                q(Target::Body, "isolate", ""),
                q(Target::Feature, "edit_feature", ""),
                q(Target::Edge, "select_other", ""),
            ],
        },
    ),
    (
        Target::Plane,
        MenuSpec {
            lead: &[(Target::Plane, "sketch")],
            groups: &[
                group(Target::Plane, &[C("normal_to"), C("reference_plane"), C("show_or_hide")]),
                group(
                    Target::Plane,
                    &[C("repair_feature"), C("edit_feature"), C("rename"), C("suppress"), C("rollback_here")],
                ),
                group(Target::Plane, &[C("delete_feature")]),
            ],
            quick: [
                q(Target::Plane, "sketch", ""),
                q(Target::Plane, "reference_plane", "Offset plane"),
                q(Target::Plane, "normal_to", ""),
                q(Target::Plane, "show_or_hide", ""),
                q(Target::Plane, "delete_feature", ""),
                q(Target::Plane, "rename", ""),
                q(Target::Plane, "edit_feature", ""),
                q(Target::Plane, "zoom_fit", "Zoom to fit"),
            ],
        },
    ),
    (
        Target::Feature,
        MenuSpec {
            lead: &[(Target::Feature, "repair_feature"), (Target::Feature, "edit_feature")],
            groups: &[
                group(
                    Target::Feature,
                    &[C("edit_feature"), C("edit_sketch"), C("replace_import"), C("normal_to"), C("show_or_hide")],
                ),
                group(Target::Feature, &[C("rename"), C("suppress"), C("rollback_here")]),
                ITS_BODY,
                DELETE_FEATURE,
            ],
            quick: [
                q(Target::Feature, "edit_feature", ""),
                q(Target::Feature, "suppress", ""),
                q(Target::Feature, "edit_sketch", ""),
                q(Target::Feature, "delete_feature", "Delete"),
                q(Target::Feature, "rollback_here", "Roll back"),
                q(Target::Body, "hide_body", ""),
                q(Target::Feature, "rename", ""),
                q(Target::Feature, "repair_feature", "Repair"),
            ],
        },
    ),
    (
        Target::Body,
        MenuSpec {
            lead: &[],
            groups: &[
                group(Target::Body, &[C("hide_body"), C("isolate"), C("show_dimensions"), C("rename_body")]),
                group(Target::Body, &[C("mass_properties"), C("body_material"), C("body_appearance")]),
                group(Target::Body, &[C("export_step"), C("export_flat_dxf")]),
            ],
            quick: [
                q(Target::Body, "hide_body", ""),
                q(Target::Body, "isolate", ""),
                q(Target::Body, "show_dimensions", "Dimensions"),
                q(Target::Body, "mass_properties", "Mass properties"),
                q(Target::Body, "export_step", "Export STEP"),
                q(Target::Body, "body_material", ""),
                q(Target::Body, "body_appearance", ""),
                q(Target::Body, "zoom_fit", "Zoom to fit"),
            ],
        },
    ),
    (
        Target::Empty,
        MenuSpec {
            lead: &[(Target::Empty, "sketch")],
            groups: &[
                group(
                    Target::Empty,
                    &[
                        C("zoom_fit"),
                        More("View", &[&["view_isometric"], &["view_front", "view_top", "view_right"]]),
                        More("Display style", &[&["display_shaded_edges", "display_shaded", "display_wireframe"]]),
                        SCENES,
                    ],
                ),
                group(
                    Target::Empty,
                    &[C("origin_planes"), C("origin_axes"), C("show_dimensions"), C("show_all_bodies")],
                ),
            ],
            quick: [
                q(Target::Empty, "zoom_fit", "Zoom to fit"),
                q(Target::Empty, "sketch", ""),
                q(Target::Empty, "view_isometric", "Isometric"),
                q(Target::Empty, "ai", "AI session"),
                q(Target::Empty, "display_wireframe", "Wireframe"),
                q(Target::Empty, "measure", ""),
                q(Target::Empty, "view_front", "Front view"),
                q(Target::Empty, "origin_axes", ""),
            ],
        },
    ),
    (
        Target::SketchLine,
        MenuSpec {
            lead: &[(Target::SketchLine, "smart_dimension")],
            groups: &[
                group(
                    Target::SketchLine,
                    &[C("sketch_horizontal"), C("sketch_vertical"), C("sketch_fix"), C("construction")],
                ),
                ITS_SKETCH,
                group(Target::SketchLine, &[C("delete")]),
            ],
            quick: [
                q(Target::SketchLine, "smart_dimension", "Smart Dimension"),
                q(Target::SketchLine, "sketch_vertical", ""),
                q(Target::SketchLine, "sketch_trim", ""),
                q(Target::EmptySketch, "exit_sketch", ""),
                q(Target::SketchLine, "construction", ""),
                q(Target::SketchLine, "sketch_horizontal", ""),
                q(Target::SketchLine, "sketch_offset", ""),
                q(Target::SketchLine, "sketch_fix", ""),
            ],
        },
    ),
    (
        Target::SketchSelection,
        MenuSpec {
            lead: &[(Target::SketchSelection, "smart_dimension")],
            groups: &[
                group(Target::SketchSelection, &[C("construction")]),
                ITS_SKETCH,
                group(Target::SketchSelection, &[C("delete")]),
            ],
            quick: [
                q(Target::SketchSelection, "smart_dimension", "Smart Dimension"),
                q(Target::SketchSelection, "construction", ""),
                q(Target::SketchSelection, "sketch_trim", ""),
                q(Target::EmptySketch, "exit_sketch", ""),
                q(Target::SketchSelection, "delete", ""),
                q(Target::EmptySketch, "normal_to", ""),
                q(Target::EmptySketch, "zoom_fit", "Zoom to fit"),
                q(Target::EmptySketch, "sketch_dimensions", ""),
            ],
        },
    ),
    (
        Target::EmptySketch,
        MenuSpec {
            lead: &[(Target::EmptySketch, "exit_sketch")],
            groups: &[
                group(
                    Target::EmptySketch,
                    &[
                        C("sketch_line"),
                        C("sketch_rectangle"),
                        C("sketch_circle"),
                        C("sketch_arc"),
                        C("smart_dimension"),
                        C("sketch_trim"),
                    ],
                ),
                group(Target::EmptySketch, &[C("normal_to"), C("zoom_fit"), C("sketch_dimensions"), SCENES]),
            ],
            quick: [
                q(Target::EmptySketch, "sketch_line", ""),
                q(Target::EmptySketch, "smart_dimension", "Smart Dimension"),
                q(Target::EmptySketch, "sketch_rectangle", ""),
                q(Target::EmptySketch, "exit_sketch", ""),
                q(Target::EmptySketch, "sketch_circle", ""),
                q(Target::EmptySketch, "sketch_trim", ""),
                q(Target::EmptySketch, "sketch_arc", ""),
                q(Target::EmptySketch, "sketch_select", ""),
            ],
        },
    ),
];

pub fn spec(target: Target) -> &'static MenuSpec {
    &MENUS.iter().find(|(key, _)| *key == target).expect("every target has a menu").1
}

/// What a menu row or ring button does when it is chosen.
#[derive(Clone, Debug)]
pub(crate) enum Act {
    Command(&'static CommandSpec),
    /// Adds a sketch relation set as one undo step.
    Relation(Vec<ConstraintKind>),
}

/// One command as the menu and the ring offer it now.
pub(crate) struct Item {
    act: Act,
    pub mark: Mark,
    pub label: String,
    pub enabled: bool,
    selected: bool,
    pub danger: bool,
    selection: Option<Selection>,
    shortcut: String,
    pub tip: String,
}

#[derive(Clone, Debug)]
pub(crate) struct Choice {
    act: Act,
    selection: Option<Selection>,
}

impl Item {
    pub fn choice(&self) -> Choice {
        Choice { act: self.act.clone(), selection: self.selection }
    }

    fn row(&self) -> Row {
        Row::marked(self.mark.clone(), &self.label)
            .shortcut(&self.shortcut)
            .selected(self.selected)
            .danger(self.danger)
            .enabled(self.enabled, &self.tip)
    }
}

enum Line {
    Item(Box<Item>),
    More(Mark, &'static str, Vec<Vec<Item>>),
}

struct Menu {
    title: String,
    lead: Option<Item>,
    groups: Vec<Vec<Line>>,
}

fn selection_for(doc: &Document, target: Target, clicked: Option<Selection>) -> Option<Selection> {
    match target {
        Target::Feature => clicked.and_then(|s| doc.selection_feature(s)).map(Selection::Feature),
        Target::Body => doc.display_body().map(|_| Selection::Body),
        _ => clicked,
    }
}

fn sketch_caption(state: &AppState) -> String {
    use crate::sketcher::relations;
    use crate::state::SketchSel;
    let Some(sketch) = state.sketch.as_ref() else { return "Sketch".into() };
    match sketch.selection.first() {
        Some(SketchSel::Entity(id)) => relations::entity_name(&sketch.sketch, *id),
        Some(SketchSel::Point(point)) => relations::point_name(&sketch.sketch, *point),
        Some(SketchSel::Constraint(id)) => {
            sketch.sketch.constraint(*id).map(|c| c.name().to_owned()).unwrap_or_default()
        }
        None => state.doc.feature(sketch.feature).map(|f| f.name.clone()).unwrap_or_else(|| "Sketch".into()),
    }
}

/// A sketch selection as its menu names it: "2 lines", or "3 entities".
fn selection_caption(state: &AppState) -> String {
    use crate::state::SketchSel;
    let Some(sketch) = state.sketch.as_ref() else { return String::new() };
    let picks: Vec<_> = sketch.selection.iter().filter(|pick| !matches!(pick, SketchSel::Constraint(_))).collect();
    let lines = picks
        .iter()
        .all(|pick| matches!(pick, SketchSel::Entity(id) if sketch.sketch.entity(*id).is_some_and(|e| e.is_line())));
    format!("{} {}", picks.len(), if lines { "lines" } else { "entities" })
}

/// The relations the whole sketch selection can take, from the same offer list as the
/// ribbon's Relations button. A relation the selection has already is shown disabled.
fn relations(state: &AppState) -> Vec<Line> {
    let Some(session) = state.sketch.as_ref() else { return Vec::new() };
    let sketch = &session.sketch;
    crate::sketcher::applicable_relation_sets(sketch, &session.selection)
        .into_iter()
        .map(|(name, kinds)| {
            let applied = kinds.iter().all(|kind| sketch.constraints.iter().any(|c| c.kind == *kind));
            Line::Item(Box::new(Item {
                mark: Mark::Relation(kinds[0].clone()),
                act: Act::Relation(kinds),
                label: name.to_owned(),
                enabled: !applied,
                selected: false,
                danger: false,
                selection: None,
                shortcut: String::new(),
                tip: if applied { format!("{name} is already applied") } else { format!("Add {name}") },
            }))
        })
        .collect()
}

fn caption(state: &AppState, target: Target, selection: Option<Selection>) -> String {
    match target {
        Target::SketchSelection => selection_caption(state),
        Target::Empty => state.doc.name.clone(),
        Target::Body => state.doc.body_name(state.doc.active_body),
        Target::SketchLine | Target::EmptySketch => sketch_caption(state),
        _ => selection.and_then(|s| state.doc.describe(s)).map(|info| info.title).unwrap_or_default(),
    }
}

/// Whether `id` means anything for what is selected now. A command that does but cannot run
/// at the moment stays in the menu, greyed.
fn applies(state: &AppState, id: &str) -> bool {
    let doc = &state.doc;
    let feature = state.selected_feature();
    let is = |test: fn(&FeatureKind) -> bool| feature.and_then(|id| doc.feature(id)).is_some_and(|f| test(&f.kind));
    let sketch = || is(|kind| matches!(kind, FeatureKind::Sketch(_)));
    let plane = doc.selection.is_some_and(|selection| doc.plane_item(selection).is_some());
    // A suppressed, rolled-back or broken plane or sketch has no geometry.
    let built = || feature.and_then(|id| doc.feature(id)).is_none_or(|f| f.plane.is_some());
    match id {
        // Only a flat face has a plane.
        "sketch" | "reference_plane" | "normal_to" => match doc.selection {
            Some(Selection::Face(face)) => {
                doc.named_face(face).is_none_or(|f| f.surface == soliddraft_kernel_api::SurfaceKind::Plane)
            }
            Some(Selection::Feature(_)) if plane => built(),
            Some(Selection::Feature(_)) if id == "normal_to" => sketch() && built(),
            _ => true,
        },
        // A sketch's own row edits it already.
        "edit_sketch" => state.selected_sketch().is_some() && !sketch(),
        "delink" => crate::in_context::links::selected_sketch(state).is_some(),
        "show_or_hide" => (plane || sketch()) && built(),
        "edit_feature" | "rename" | "suppress" | "rollback_here" | "delete_feature" => feature.is_some(),
        "show_all_bodies" => crate::tree_visibility::any_body_hidden(doc),
        // Sheet metal commands mean something on a sheet metal part only.
        "edge_flange" | "export_flat_dxf" => crate::sheet_metal::tools::is_sheet_metal(doc),
        "sketch_horizontal" | "sketch_vertical" | "sketch_fix" => {
            let name = match id {
                "sketch_horizontal" => "Horizontal",
                "sketch_vertical" => "Vertical",
                _ => "Fix",
            };
            state.sketch.as_ref().is_some_and(|s| {
                crate::sketcher::applicable_relation_sets(&s.sketch, &s.selection).iter().any(|(set, _)| *set == name)
            })
        }
        _ => true,
    }
}

/// The menu's words where they say more than the ribbon's.
fn label(state: &AppState, command: &CommandSpec) -> String {
    let plane = state.doc.selection.is_some_and(|selection| state.doc.plane_item(selection).is_some());
    match command.id {
        "sketch" => "Start sketch".into(),
        "exit_sketch" => "Close sketch".into(),
        "zoom_fit" => "Zoom to fit".into(),
        "reference_plane" => "Offset plane…".into(),
        "export_step" => "Export STEP…".into(),
        "export_flat_dxf" => "Export flat DXF…".into(),
        "mass_properties" => "Mass properties".into(),
        "smart_dimension" => "Smart Dimension".into(),
        "edit_feature" if plane => "Edit plane".into(),
        "delete_feature" if plane => "Delete plane".into(),
        "display_shaded_edges" => "Shaded with edges".into(),
        _ => command.label_in(state),
    }
}

/// The line icon a command wears in a menu.
fn icon(state: &AppState, command: &CommandSpec) -> Mark {
    let shown = |shown: bool| if shown { Icon::EyeOff } else { Icon::Eye };
    Mark::Icon(match command.id {
        id if id.starts_with("scene_") || id.starts_with("display_") || id.starts_with("view_") => return Mark::None,
        "sketch" | "sketch_select" => Icon::Sketch,
        "edit_feature" | "edit_sketch" => Icon::Pencil,
        "convert_entities" => Icon::Import,
        "smart_dimension" | "show_dimensions" | "sketch_dimensions" => Icon::SmartDim,
        "normal_to" => Icon::OnPlane,
        "measure" => Icon::Measure,
        "rename" | "rename_body" => Icon::Text,
        "hide_body" => shown(crate::tree_visibility::active_body_shown(&state.doc)),
        "show_or_hide" => shown(crate::tree_visibility::stays_shown(state) == Some(true)),
        "isolate" | "zoom_fit" => Icon::Fit,
        "select_other" | "select_tangent_chain" | "select_loop" => Icon::Views,
        "sketch_horizontal" | "sketch_vertical" | "sketch_fix" => {
            let name = &command.id["sketch_".len()..];
            let sets =
                state.sketch.as_ref().map(|s| crate::sketcher::applicable_relation_sets(&s.sketch, &s.selection));
            let kinds = sets.into_iter().flatten().find(|(set, _)| set.eq_ignore_ascii_case(name));
            return kinds.map_or(Mark::Icon(Icon::Relation), |(_, kinds)| Mark::Relation(kinds[0].clone()));
        }
        "construction" => Icon::Construction,
        "sketch_trim" => Icon::Trim,
        "sketch_offset" => Icon::Offset,
        "sketch_line" => Icon::Line,
        "sketch_rectangle" => Icon::Rectangle,
        "sketch_circle" => Icon::Circle,
        "sketch_arc" => Icon::Arc,
        "exit_sketch" => Icon::Check,
        "delete" | "delete_feature" => Icon::Trash,
        "origin_axes" => Icon::Origin,
        "origin_planes" => Icon::Plane,
        "reference_plane" => Icon::OffsetPlane,
        "fillet" => Icon::Fillet,
        "chamfer" => Icon::Chamfer,
        "export_step" | "export_flat_dxf" => Icon::Save,
        "mass_properties" => Icon::Mass,
        "appearance" | "body_appearance" => Icon::Display,
        _ => command.icon,
    })
}

fn command(id: &str) -> &'static CommandSpec {
    commands::get(id).expect("context commands are registered")
}

/// The command `id` for `target`, or none when it does not work yet or means nothing here.
fn item(
    state: &mut AppState,
    id: &'static str,
    target: Target,
    clicked: Option<Selection>,
    short: &str,
) -> Option<Item> {
    state.doc.selection = selection_for(&state.doc, target, clicked);
    let command = command(id);
    let context = Context::of(state);
    if !command.is_working() || !command.available(context) || !(command.shown)(state) || !applies(state, id) {
        return None;
    }
    Some(Item {
        act: Act::Command(command),
        mark: icon(state, command),
        label: if short.is_empty() { label(state, command) } else { short.to_owned() },
        enabled: command.is_enabled(state),
        selected: (command.active)(state),
        danger: matches!(id, "delete" | "delete_feature"),
        selection: state.doc.selection,
        // Delete on the keyboard removes the selected feature too.
        shortcut: state.shortcuts.shortcut_text(if id == "delete_feature" { "delete" } else { id }).unwrap_or_default(),
        tip: command.tip(state),
    })
}

fn ring(state: &mut AppState, target: Target, clicked: Option<Selection>) -> ring_menu::Ring {
    let title = caption(state, target, clicked);
    let quick = spec(target).quick.iter().enumerate();
    let quick =
        quick.filter_map(|(slot, q)| Some((slot, item(state, q.command, q.target, clicked, q.label)?))).collect();
    ring_menu::Ring { title, quick }
}

fn snapshot(state: &mut AppState, target: Target, clicked: Option<Selection>) -> Menu {
    let title = caption(state, target, clicked);
    let spec = spec(target);
    let lead = spec.lead.iter().find_map(|(target, id)| Some(((*target, *id), item(state, id, *target, clicked, "")?)));
    let (led, lead) = lead.unzip();
    // A sketch or a plane in the tree has no body to speak of.
    let bodiless = target == Target::Feature
        && clicked
            .and_then(|s| state.doc.selection_feature(s))
            .and_then(|id| state.doc.feature(id))
            .is_some_and(|f| f.is_sketch());
    let mut groups = Vec::new();
    if target == Target::SketchSelection {
        groups.push(relations(state));
    }
    for group in spec.groups.iter().filter(|group| !(bodiless && group.target == Target::Body)) {
        let mut lines = Vec::new();
        for entry in group.entries {
            match *entry {
                Entry::Command(id) if led == Some((group.target, id)) => {}
                Entry::Command(id) => {
                    lines.extend(item(state, id, group.target, clicked, "").map(|item| Line::Item(Box::new(item))))
                }
                Entry::More(name, inner) => {
                    let inner: Vec<Vec<Item>> = inner
                        .iter()
                        .map(|ids| ids.iter().filter_map(|id| item(state, id, group.target, clicked, "")).collect())
                        .filter(|items: &Vec<Item>| !items.is_empty())
                        .collect();
                    if inner.is_empty() {
                        continue;
                    }
                    let mark = match name {
                        "View" => Mark::Icon(Icon::Views),
                        "Display style" => Mark::Icon(Icon::Wireframe),
                        "Scene" => Mark::Icon(Icon::Display),
                        _ => Mark::None,
                    };
                    lines.push(Line::More(mark, name, inner));
                }
            }
        }
        groups.push(lines);
    }
    groups.retain(|lines| !lines.is_empty());
    Menu { title, lead, groups }
}

fn show_menu(ui: &mut egui::Ui, model: &Menu, mut focus: bool) -> Option<Choice> {
    menu::list(ui, &model.title, |ui| {
        let mut choice = None;
        let mut show = |ui: &mut egui::Ui, item: &Item, row: Row| {
            if focus && item.enabled {
                menu::take_keyboard(ui.ctx(), ui.next_auto_id());
                focus = false;
            }
            if row.show(ui) {
                choice = Some(item.choice());
            }
        };
        if let Some(lead) = &model.lead {
            show(ui, lead, lead.row().lead());
        }
        for (index, lines) in model.groups.iter().enumerate() {
            if index > 0 || model.lead.is_some() {
                menu::line(ui);
            }
            for line in lines {
                match line {
                    Line::Item(item) => show(ui, item, item.row()),
                    Line::More(mark, name, groups) => {
                        Row::marked(mark.clone(), *name).more(ui, |ui| {
                            for (index, items) in groups.iter().enumerate() {
                                if index > 0 {
                                    menu::line(ui);
                                }
                                for item in items {
                                    show(ui, item, item.row());
                                }
                            }
                        });
                    }
                }
            }
        }
        choice
    })
}

#[derive(Clone, Copy)]
struct OpenMenu {
    target: Target,
    selection: Option<Selection>,
    at: egui::Pos2,
    document: soliddraft_document::DocumentId,
    sketch: Option<crate::document::FeatureId>,
    /// Shift was held: the ring of quick commands rather than the menu.
    ring: bool,
    /// It has not taken the keyboard yet. Its first frame only measures it, and would lose
    /// the focus again.
    fresh: bool,
}

pub fn show(state: &mut AppState, response: &egui::Response, target: Target, selection: Option<Selection>) {
    let at = response.secondary_clicked().then(|| response.interact_pointer_pos()).flatten();
    let ring = response.ctx.input(|input| input.modifiers.shift);
    show_at(state, response, target, selection, at, ring);
}

/// Closes the menu `response` opened, if it is open.
pub fn close(response: &egui::Response) {
    response.ctx.data_mut(|data| data.remove::<OpenMenu>(response.id.with("context_target")));
    egui::Popup::close_id(&response.ctx, response.id.with("context_menu"));
}

/// Opens the menu at `at`, where a secondary click resolved, or keeps an open one showing.
/// `ring` is whether Shift was held at that click.
pub fn show_at(
    state: &mut AppState,
    response: &egui::Response,
    target: Target,
    selection: Option<Selection>,
    at: Option<egui::Pos2>,
    ring: bool,
) {
    let key = response.id.with("context_target");
    let popup_id = response.id.with("context_menu");
    let opening = at.is_some();
    let document = state.doc.model().id();
    let sketch = state.sketch.as_ref().map(|s| s.feature);
    let menu = at
        .map(|at| OpenMenu { target, selection, at, document, sketch, ring, fresh: true })
        .or_else(|| response.ctx.data(|data| data.get_temp::<OpenMenu>(key)));
    let Some(open) = menu else { return };
    if open.document != document || open.sketch != sketch {
        egui::Popup::close_id(&response.ctx, popup_id);
        return;
    }
    if opening {
        egui::Popup::open_id(&response.ctx, popup_id);
        if !state.in_sketch() {
            state.doc.selection = selection;
        }
        response.ctx.data_mut(|data| data.insert_temp(key, open));
    }
    if !egui::Popup::is_id_open(&response.ctx, popup_id) {
        return;
    }
    let focus = open.fresh && !opening;
    if focus {
        response.ctx.data_mut(|data| data.insert_temp(key, OpenMenu { fresh: false, ..open }));
    }
    let popup = |at: egui::Pos2| {
        egui::Popup::new(popup_id, response.ctx.clone(), at, response.layer_id)
            .kind(egui::PopupKind::Menu)
            .open_memory(None)
            .gap(0.0)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClick)
    };
    let original = state.doc.selection;
    let chosen = if open.ring {
        let model = self::ring(state, open.target, open.selection);
        let layout = ring_menu::Layout::measure(&response.ctx, &model, open.at);
        popup(layout.bounds.min)
            .frame(egui::Frame::NONE)
            .width(layout.bounds.width())
            .align_alternatives(&[])
            .show(|ui| ring_menu::show(ui, &model, &layout, focus))
    } else {
        let model = snapshot(state, open.target, open.selection);
        popup(open.at)
            .layout(egui::Layout::top_down_justified(egui::Align::Min))
            .style(menu::style)
            .frame(menu::frame())
            .show(|ui| show_menu(ui, &model, focus))
    }
    .and_then(|shown| shown.inner);
    state.doc.selection = original;
    if let Some(choice) = chosen {
        egui::Popup::close_id(&response.ctx, popup_id);
        if !state.in_sketch() {
            state.doc.selection = choice.selection;
        }
        match choice.act {
            Act::Command(command) => state.run_command(command),
            Act::Relation(kinds) => state.push(crate::state::AppAction::SketchRelationSet(kinds)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_targets_have_registered_commands_and_sketches_have_no_solid_tools() {
        let mut seen = Vec::new();
        for (target, menu) in MENUS {
            assert!(!seen.contains(&target));
            seen.push(target);
            let mut quick = Vec::new();
            for q in menu.quick {
                assert!(!quick.contains(&q.command), "repeated ring command {}", q.command);
                quick.push(q.command);
            }
            let mut ids: Vec<&str> = menu.lead.iter().map(|(_, id)| *id).collect();
            for entry in menu.groups.iter().flat_map(|group| group.entries) {
                match entry {
                    Entry::Command(id) => ids.push(id),
                    Entry::More(_, groups) => ids.extend(groups.iter().copied().flatten()),
                }
            }
            for id in quick.into_iter().chain(ids) {
                let command = commands::get(id).unwrap_or_else(|| panic!("unknown context command {id}"));
                if matches!(target, Target::SketchLine | Target::EmptySketch | Target::SketchSelection) {
                    assert!(command.available(Context { sketch: true, ..Context::default() }), "{id}");
                    assert!(!matches!(id, "extrude" | "cut" | "revolve" | "sweep" | "edit_feature" | "delete_feature"));
                }
            }
        }
        for target in [Target::Face, Target::Plane, Target::Empty] {
            assert_eq!(spec(target).lead[0], (target, "sketch"), "a new sketch comes first");
        }
    }
}

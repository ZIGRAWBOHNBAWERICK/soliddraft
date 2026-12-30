//! The command registry: one row per command a person or an agent can run.
//!
//! The ribbon, the keyboard shortcuts, the menus, the shortcuts window, the command palette,
//! the command search, the assistant's recipe verbs, the MCP server and the CLI all read
//! this table, so a command has one id, one label, one description and one set of shortcuts
//! everywhere.
//!
//! A row describes and dispatches a command; it does not replace the typed commands
//! underneath. In the app a row yields a typed [`AppAction`]; for an agent, a verb's
//! input parses into a typed recipe [`Line`](crate::command_tools::Line) that runs as
//! `soliddraft_model` commands, and the other tools run the same typed commands through
//! [`AppTools`](crate::app_tools::AppTools), which the MCP servers and `soliddraft run`
//! serve. A command that needs the window says why in its row ([`Agents::App`]).
//!
//! A tab's panels come in the order [`panels`] gives, and each panel lists its commands
//! in table order.

#[path = "assembly/registry.rs"]
mod assembly_registry;

use crate::app_tools as app;
use crate::assembly::AssemblyAction;
use crate::command_tools as tools;
use crate::document::{Command, Selection};
use crate::drawing::{DrawingAction, DrawingSel, DrawingSession, DrawingTab, DrawingTool, LinkState, PlaceKind};
use crate::icons::Icon;
use crate::panels::Side;
use crate::state::{AppAction, AppState, DragStep, EditorParams, ProfileFeature, RibbonTab, Tool};
use crate::viewport::camera::StandardView;
use crate::viewport::look::Preset;
use crate::viewport::render::DisplayMode;
use egui::{Key, Modifiers};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use soliddraft_assistant::ToolSpec;
use soliddraft_assistant::tools::schema::object;
use soliddraft_drawing::export::Format;
use soliddraft_drawing::{
    Command as DrawingCommand, HiddenLines, SetKind, TangentEdges, View as SheetView, ViewDisplay,
};
use soliddraft_exchange::Format as ExportFormat;
use std::sync::LazyLock;

/// A ribbon tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    /// A tab of the part's ribbon. The part's Assembly tab is [`Tab::Assembly`].
    Part(RibbonTab),
    /// A tab of the drawing's ribbon.
    Drawing(DrawingTab),
    /// The assembly's commands, on the assembly's one tab and on the part's Assembly tab.
    Assembly,
    AssemblyInspect,
    AssemblyView,
}

impl Tab {
    pub fn id(self) -> &'static str {
        match self {
            Self::Part(tab) => tab.id(),
            Self::Drawing(tab) => tab.id(),
            Self::Assembly => "assembly",
            Self::AssemblyInspect => "inspect",
            Self::AssemblyView => "view",
        }
    }

    /// Every tab with commands, the part's, then the drawing's. The assembly's is among
    /// the part's.
    pub fn all() -> Vec<Tab> {
        RibbonTab::ALL
            .into_iter()
            .map(Tab::from)
            .filter(|t| !panels(*t).is_empty())
            .chain(DrawingTab::ALL.into_iter().map(Tab::Drawing))
            .chain([Self::AssemblyInspect, Self::AssemblyView])
            .collect()
    }

    pub fn label(self) -> &'static str {
        match self {
            Tab::Part(t) => t.label(),
            Tab::Drawing(t) => t.label(),
            Tab::Assembly => "Assembly",
            Tab::AssemblyInspect => "Inspect",
            Tab::AssemblyView => "View",
        }
    }
}

impl From<crate::assembly::Workspace> for Tab {
    fn from(workspace: crate::assembly::Workspace) -> Self {
        match workspace {
            crate::assembly::Workspace::Assembly => Self::Assembly,
            crate::assembly::Workspace::Inspect => Self::AssemblyInspect,
            crate::assembly::Workspace::View => Self::AssemblyView,
        }
    }
}

impl From<RibbonTab> for Tab {
    fn from(t: RibbonTab) -> Self {
        match t {
            RibbonTab::Assembly => Tab::Assembly,
            t => Tab::Part(t),
        }
    }
}

impl From<DrawingTab> for Tab {
    fn from(t: DrawingTab) -> Self {
        Tab::Drawing(t)
    }
}

/// A tab's panels, left to right.
pub fn panels(tab: Tab) -> &'static [&'static str] {
    use DrawingTab as D;
    match tab {
        Tab::Part(RibbonTab::Solid) => {
            &["Sketch", "Create", "Remove", "Modify", "Pattern", "Reference", "Sheet metal", "Plastic"]
        }
        Tab::Part(RibbonTab::Sketch) => {
            &["Sketch", "Draw", "Modify", "Transform", "Constrain", "Display", "View", "Create"]
        }
        Tab::Part(RibbonTab::Inspect) => &["Measure", "Annotate", "Check", "Surface quality"],
        Tab::Part(RibbonTab::View) => &["Orientation", "Display", "Projection", "Panels"],
        Tab::Part(RibbonTab::Assembly) => &[],
        Tab::Drawing(D::Views) => &["Edit", "Standard", "Derived", "Arrange", "Display", "Model", "Assistant"],
        Tab::Drawing(D::Annotate) => &["Edit", "Dimension", "Notes", "Centre", "Symbols", "Tables", "Assistant"],
        Tab::Drawing(D::Sheet) => &["Edit", "Sheet", "Format", "Export"],
        Tab::Drawing(D::View) => &["Zoom", "Sheet", "Documents", "Panels"],
        Tab::Drawing(D::Assistant) => &["Chat", "Drawing"],
        Tab::Assembly => &["Edit", "Component", "File", "View"],
        Tab::AssemblyInspect => &["Measure", "Check"],
        Tab::AssemblyView => &["Orientation", "Display", "Projection", "Scene", "Panels"],
    }
}

/// Which workspace a command works in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Workspace {
    Part,
    /// A 3D view command for a part or an assembly.
    Model,
    Drawing,
    Assembly,
    /// Every workspace.
    Both,
}

impl Workspace {
    /// Whether a command of this workspace works in a context.
    pub fn applies(self, c: Context) -> bool {
        match self {
            Workspace::Part => !c.drawing && !c.assembly,
            Workspace::Model => !c.drawing,
            Workspace::Drawing => c.drawing,
            Workspace::Assembly => c.assembly,
            Workspace::Both => true,
        }
    }
}

/// How often a designer needs a tool on its tab. A strip with too little room folds the
/// lowest rank into its menus first, so this alone decides which tiles stay. The order follows
/// SolidWorks, Fusion and Onshape; docs/DESIGN.md says how to choose a rank for a new tool.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rank {
    /// One job in many, or the tool has another place that is always on screen.
    Rare,
    /// Some jobs.
    Sometimes,
    /// Most jobs, once or twice.
    Often,
    /// Nearly every job. A tab's core tools fit together at a window 1280 wide.
    Core,
}

/// Where a command sits on the ribbon. A command can sit in several places.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub tab: Tab,
    /// The panel's label, such as "Create".
    pub panel: &'static str,
    pub rank: Rank,
}

/// Where a shortcut works. Two commands may share a key only where their scopes never
/// apply together, or where one scope is narrower and wins.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Scope {
    /// Both workspaces.
    App,
    /// The part workspace, in a sketch or not.
    Part,
    /// The part workspace outside a sketch.
    Model,
    /// The part workspace outside a sketch, with an edge of the body selected. Wins over
    /// [`Scope::Model`].
    Edge,
    /// Inside a sketch. Wins over [`Scope::Part`].
    Sketch,
    /// The drawing workspace.
    Drawing,
    /// The drawing workspace while a section or auxiliary view is being placed. Wins over
    /// [`Scope::Drawing`].
    Placing,
    /// The assembly workspace.
    Assembly,
}

impl Scope {
    pub const ALL: [Scope; 8] = [
        Scope::App,
        Scope::Part,
        Scope::Model,
        Scope::Edge,
        Scope::Sketch,
        Scope::Drawing,
        Scope::Placing,
        Scope::Assembly,
    ];

    /// Whether the scope applies in a context.
    pub fn applies(self, c: Context) -> bool {
        match self {
            Scope::App => true,
            Scope::Part => c.part(),
            Scope::Model => c.part() && !c.sketch,
            Scope::Edge => c.part() && !c.sketch && c.edge,
            Scope::Sketch => c.part() && c.sketch,
            Scope::Drawing => c.drawing,
            Scope::Placing => c.drawing && c.placing,
            Scope::Assembly => c.assembly,
        }
    }

    /// Whether this scope's shortcuts win over `other`'s where both apply.
    pub fn narrower_than(self, other: Scope) -> bool {
        matches!(
            (self, other),
            (Scope::Edge, Scope::Model | Scope::Part) | (Scope::Sketch, Scope::Part) | (Scope::Placing, Scope::Drawing)
        )
    }

    /// Whether two scopes can apply in the same context without one winning over the other.
    pub fn conflicts_with(self, other: Scope) -> bool {
        !self.narrower_than(other)
            && !other.narrower_than(self)
            && Context::all().into_iter().any(|c| self.applies(c) && other.applies(c))
    }

    /// Whether some wider scope gives way to this one.
    pub fn is_narrow(self) -> bool {
        Scope::ALL.iter().any(|other| self.narrower_than(*other))
    }

    /// Where the scope applies, for the shortcuts window.
    pub fn label(self) -> &'static str {
        match self {
            Scope::App => "Everywhere",
            Scope::Part => "In the part",
            Scope::Model => "Outside a sketch",
            Scope::Edge => "With an edge selected",
            Scope::Sketch => "In a sketch",
            Scope::Drawing => "In a drawing",
            Scope::Placing => "Placing a section or auxiliary view",
            Scope::Assembly => "In an assembly",
        }
    }
}

/// What decides which shortcuts apply.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Context {
    /// The drawing workspace is active.
    pub drawing: bool,
    /// A sketch is open.
    pub sketch: bool,
    /// An edge of the body is selected.
    pub edge: bool,
    /// A section or auxiliary view is being placed in the drawing.
    pub placing: bool,
    /// The assembly workspace is active.
    pub assembly: bool,
}

impl Context {
    /// Every context, for checks over all of them.
    pub fn all() -> Vec<Context> {
        let mut all = Vec::new();
        for drawing in [false, true] {
            for sketch in [false, true] {
                for edge in [false, true] {
                    for placing in [false, true] {
                        all.push(Context { drawing, sketch, edge, placing, assembly: false });
                    }
                }
            }
        }
        // One workspace is active at a time.
        all.push(Context { assembly: true, ..Context::default() });
        all
    }

    /// The part workspace is active.
    pub fn part(self) -> bool {
        !self.drawing && !self.assembly
    }

    pub fn of(state: &AppState) -> Self {
        Context {
            drawing: state.drawing.is_active(),
            sketch: state.in_sketch(),
            edge: has_body(state) && matches!(state.doc.selection, Some(Selection::Edge(_))),
            placing: session(state)
                .is_some_and(|d| matches!(d.tool, DrawingTool::Section { .. } | DrawingTool::Auxiliary)),
            assembly: state.assembly.is_active(),
        }
    }
}

/// Whether a chord fires even while a text field has focus. Chords with Ctrl do, except
/// Ctrl+A: a field selects its own text with it.
fn chord_fires_while_typing(modifiers: Modifiers, key: Key) -> bool {
    (modifiers.command || modifiers.ctrl) && !(key == Key::A && !modifiers.shift && !modifiers.alt)
}

/// A key with modifiers, in a scope.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shortcut {
    pub scope: Scope,
    pub modifiers: Modifiers,
    pub key: Key,
    /// It fires even while a text field has focus. Chords with Ctrl do; a plain key only
    /// when its row says so, as F9 does.
    pub while_typing: bool,
}

impl Shortcut {
    pub fn fires_while_typing(&self) -> bool {
        self.while_typing
    }

    /// The same key and modifiers.
    pub fn same_chord(&self, other: &Shortcut) -> bool {
        self.key == other.key
            && (self.modifiers.command || self.modifiers.ctrl) == (other.modifiers.command || other.modifiers.ctrl)
            && self.modifiers.shift == other.modifiers.shift
            && self.modifiers.alt == other.modifiers.alt
    }

    /// How many modifiers it holds. egui matches a plain chord even with Shift held, so
    /// the chords with more modifiers are tried first.
    pub fn modifier_count(&self) -> usize {
        let m = self.modifiers;
        [m.command || m.ctrl, m.shift, m.alt].into_iter().filter(|b| *b).count()
    }

    /// As the interface writes it: "Ctrl+Shift+S", "F2", "Del".
    pub fn text(&self) -> String {
        let mut parts = Vec::new();
        if self.modifiers.command || self.modifiers.ctrl {
            parts.push("Ctrl".to_owned());
        }
        if self.modifiers.shift {
            parts.push("Shift".to_owned());
        }
        if self.modifiers.alt {
            parts.push("Alt".to_owned());
        }
        parts.push(
            match self.key {
                Key::Delete => "Del",
                Key::Escape => "Esc",
                Key::Backspace => "Backspace",
                Key::Enter => "Enter",
                k => k.symbol_or_name(),
            }
            .to_owned(),
        );
        parts.join("+")
    }
}

/// Which agents can reach a command, and how. MCP clients and `soliddraft run` reach
/// every command with a tool.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Agents {
    /// No agent tool, because nothing runs the command yet: it has no action.
    None,
    /// No agent tool, because the command works on the window: the camera, the panels,
    /// a dialog or an interactive tool. The text says why, as a doc line does.
    App(&'static str),
    /// A tool the assistant and MCP clients both get.
    Tool,
    /// A recipe verb: a line of `propose` for both, and a tool of its own that runs at
    /// once for MCP clients.
    Verb,
    /// A tool MCP clients get and the assistant does not.
    Mcp,
}

impl Agents {
    /// Whether agents get a tool for the command.
    pub fn has_tool(self) -> bool {
        matches!(self, Agents::Tool | Agents::Verb | Agents::Mcp)
    }
}

/// What a command does to the undo stacks of the part and the drawing, wherever it runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Undo {
    /// Leaves them as they are: it reads, writes a file or changes only the session.
    None,
    /// One step on the undo stack of the document it changes.
    Step,
    /// One step for each thing it adds.
    Steps,
    /// Moves along the undo stack: undo and redo.
    Moves,
    /// Puts a new or opened document in place, or closes one; the new one's undo stack
    /// starts empty.
    Replaces,
    /// Does what the journal command it carries does: one of the others.
    Carried,
}

impl Undo {
    /// As the CLI lists it.
    pub fn label(self) -> &'static str {
        match self {
            Undo::None => "none",
            Undo::Step => "step",
            Undo::Steps => "steps",
            Undo::Moves => "moves",
            Undo::Replaces => "replaces",
            Undo::Carried => "carried",
        }
    }

    /// What an agent tool's description says about it, if anything.
    fn sentence(self) -> Option<&'static str> {
        match self {
            Undo::None | Undo::Moves | Undo::Carried => None,
            Undo::Step => Some("One undo step."),
            Undo::Steps => Some("One undo step for each thing it adds."),
            Undo::Replaces => Some("The document it puts in place starts with an empty undo stack."),
        }
    }
}

/// One command.
pub struct CommandSpec {
    /// Unique, lower snake case. Also the MCP tool's name and the recipe line's `op`.
    pub id: &'static str,
    /// The command's name, as search, the command line and the menus show it.
    pub label: &'static str,
    /// Its shorter name on a ribbon tile, where the tile's panel says the rest: "PDF" in the
    /// drawing's Export panel.
    pub tile: Option<&'static str>,
    /// The label now, for a button whose label follows the state, such as "Auto update
    /// on". The ribbon shows it; search and the CLI use `label`.
    pub label_now: fn(&AppState) -> Option<String>,
    /// Every label the ribbon can show, when `label_now` changes it. The tile is as wide as
    /// the widest one, so the strip stays still when the label changes.
    pub labels: &'static [&'static str],
    pub workspace: Workspace,
    /// Hidden from command searches while a sketch is open.
    pub outside_sketch: bool,
    /// A planned command shown in a context menu, without a ribbon placement.
    pub in_menu: bool,
    /// One line on what it does: the tooltip, the search result and the CLI listing.
    pub doc: &'static str,
    /// More for agents, after `doc`: how the parameters work, what to call first.
    pub details: &'static str,
    pub icon: Icon,
    pub ribbon: Vec<Place>,
    /// The first one is the one hints show.
    pub keys: Vec<Shortcut>,
    /// The agent tool's parameters as `(name, JSON schema)`; each schema's description
    /// documents its parameter. Empty for commands without parameters.
    pub params: fn() -> Vec<(&'static str, Value)>,
    pub agents: Agents,
    /// What it does to the undo stacks, in the app and as a tool alike.
    pub undo: Undo,
    /// What the app does. `None` for a command of a later phase, or one only agents run.
    pub action: Option<fn(&AppState) -> AppAction>,
    /// Whether the action can run now.
    pub enabled: fn(&AppState) -> bool,
    /// Whether its button is there at all, for a button that appears only when
    /// it applies, such as Repair reference.
    pub shown: fn(&AppState) -> bool,
    /// Whether its ribbon button shows as on: the open tool, the shown panel.
    pub active: fn(&AppState) -> bool,
    /// Said in place of `doc` now, such as what undo would undo or why the command is
    /// disabled. A shortcut pressed while the command is disabled shows it as a note.
    pub hint: fn(&AppState) -> Option<String>,
}

// Why commands run only in the app, for their rows.
const CAMERA: &str = "It moves the viewport camera, which only the window has";
const LOOK: &str = "It changes how the viewport draws the part, which only the window has";
const PANELS: &str = "It shows, hides or resets the window's panels";
const WINDOW: &str = "It opens a window of the app";
const EDITOR: &str = "It answers the open PropertyManager, sketch or drag, which only the window has; agents and scripts run each \
     command whole";
const SKETCHER: &str = "It picks a tool of the interactive sketcher; agents and scripts draw a whole sketch with sketch or \
     sketch_geometry";
const CHAT: &str =
    "It asks the app's own assistant; an MCP client reads the part with model_summary and feature and answers itself";
const CANVAS: &str = "It picks a tool of the drawing canvas, which places views and annotations where the sheet and \
                      its projected edges are clicked; there is no form without the window yet";
const CANVAS_STEP: &str = "It steers the drawing canvas tool in use, which only the window has";
const SHEET_VIEW: &str = "It changes how the drawing canvas shows the sheet, which only the window has";
const PICKED_SKETCH: &str = "It opens the interactive sketcher on the face or edge picked in the viewport, which only the \
     window has; agents and scripts draw a whole sketch with sketch or sketch_geometry";
const PANEL: &str = "It selects what the property panel edits; the panel's fields have no form without the window yet";
impl CommandSpec {
    pub(crate) fn new(id: &'static str, label: &'static str, icon: Icon, doc: &'static str) -> Self {
        CommandSpec {
            id,
            label,
            label_now: |_| None,
            labels: &[],
            tile: None,
            workspace: Workspace::Part,
            outside_sketch: false,
            in_menu: false,
            doc,
            details: "",
            icon,
            ribbon: Vec::new(),
            keys: Vec::new(),
            params: Vec::new,
            agents: Agents::None,
            undo: Undo::None,
            action: None,
            enabled: |_| true,
            shown: |_| true,
            active: |_| false,
            hint: |_| None,
        }
    }

    pub(crate) fn on(mut self, tab: impl Into<Tab>, panel: &'static str, rank: Rank) -> Self {
        self.ribbon.push(Place { tab: tab.into(), panel, rank });
        self
    }

    pub(crate) fn key(mut self, scope: Scope, modifiers: Modifiers, key: Key) -> Self {
        let while_typing = chord_fires_while_typing(modifiers, key);
        self.keys.push(Shortcut { scope, modifiers, key, while_typing });
        self
    }

    /// A plain key that fires even while a text field has focus.
    fn key_anytime(mut self, scope: Scope, modifiers: Modifiers, key: Key) -> Self {
        self.keys.push(Shortcut { scope, modifiers, key, while_typing: true });
        self
    }

    pub(crate) fn outside_sketch(mut self) -> Self {
        self.outside_sketch = true;
        self.shown = |s| !s.in_sketch();
        self
    }

    fn model(mut self) -> Self {
        self.workspace = Workspace::Model;
        self
    }

    pub(crate) fn both(mut self) -> Self {
        self.workspace = Workspace::Both;
        self
    }

    /// An assembly command: enabled while an assembly is open and active.
    pub(crate) fn assembly(mut self) -> Self {
        self.workspace = Workspace::Assembly;
        self.enabled = |s| s.assembly.is_active();
        self.hint = |s| (!s.assembly.is_active()).then(|| "Needs an assembly: File, New assembly".into());
        self
    }

    /// A drawing command: enabled while a drawing is open, unless `when` says more.
    pub(crate) fn drawing(mut self) -> Self {
        self.workspace = Workspace::Drawing;
        self.enabled = |s| session(s).is_some();
        self
    }

    pub(crate) fn label_now(mut self, label: fn(&AppState) -> Option<String>) -> Self {
        self.label_now = label;
        self
    }

    pub(crate) fn tile(mut self, tile: &'static str) -> Self {
        self.tile = Some(tile);
        self
    }

    pub(crate) fn labels(mut self, labels: &'static [&'static str]) -> Self {
        self.labels = labels;
        self
    }

    pub(crate) fn run(mut self, action: fn(&AppState) -> AppAction) -> Self {
        self.action = Some(action);
        self
    }

    pub(crate) fn when(mut self, enabled: fn(&AppState) -> bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub(crate) fn shown(mut self, shown: fn(&AppState) -> bool) -> Self {
        self.shown = shown;
        self
    }

    fn in_menu(mut self) -> Self {
        self.in_menu = true;
        self
    }

    pub(crate) fn lit(mut self, active: fn(&AppState) -> bool) -> Self {
        self.active = active;
        self
    }

    pub(crate) fn hint(mut self, hint: fn(&AppState) -> Option<String>) -> Self {
        self.hint = hint;
        self
    }

    pub(crate) fn agents(
        mut self,
        agents: Agents,
        details: &'static str,
        params: fn() -> Vec<(&'static str, Value)>,
    ) -> Self {
        self.agents = agents;
        self.details = details;
        self.params = params;
        self
    }

    /// A command that runs only in the app, and why.
    pub(crate) fn app_only(mut self, why: &'static str) -> Self {
        self.agents = Agents::App(why);
        self
    }

    pub(crate) fn undo(mut self, undo: Undo) -> Self {
        self.undo = undo;
        self
    }

    /// Whether the app offers it: everything it offers has an action, so nothing on screen
    /// waits for work to come.
    pub fn in_app(&self) -> bool {
        self.action.is_some()
    }

    /// Whether the app offers it in the current workspace and sketch mode.
    pub fn available(&self, context: Context) -> bool {
        self.in_app() && self.workspace.applies(context) && !(self.outside_sketch && context.sketch)
    }

    /// The label as the ribbon shows it now.
    pub fn label_in(&self, state: &AppState) -> String {
        let label = (self.label_now)(state).unwrap_or_else(|| self.label.to_owned());
        debug_assert!(
            self.ribbon.is_empty() || label == self.label || self.labels.contains(&label.as_str()),
            "{}: {label} is not one of its labels",
            self.id
        );
        label
    }

    /// The name a ribbon card carries for assistive technology, in full. The painted
    /// caption is shorter where the command has a tile.
    pub fn tile_in(&self, state: &AppState) -> String {
        self.label_in(state)
    }

    /// The short caption painted on the command's ribbon tile now.
    pub fn tile_caption(&self, state: &AppState) -> String {
        match self.tile {
            Some(tile) if (self.label_now)(state).is_none() => tile.to_owned(),
            _ => self.label_in(state),
        }
    }

    /// Whether the keyboard shortcut can be changed in Preferences.
    pub fn can_rebind(&self) -> bool {
        self.id != "shortcut_menu" && self.in_app()
    }

    /// The scope an assigned shortcut uses for this command.
    pub fn default_scope(&self) -> Scope {
        if let Some(first) = self.keys.first() {
            return first.scope;
        }
        match self.workspace {
            Workspace::Both => Scope::App,
            Workspace::Drawing => Scope::Drawing,
            Workspace::Assembly => Scope::Assembly,
            Workspace::Part | Workspace::Model => {
                if !self.ribbon.is_empty() && self.ribbon.iter().all(|p| p.tab == Tab::Part(RibbonTab::Sketch)) {
                    Scope::Sketch
                } else {
                    Scope::Model
                }
            }
        }
    }

    /// The command's name on the Shortcuts page, with its scope when another command in
    /// the app shares its label.
    pub fn shortcut_row_label(&self) -> String {
        let shared = all().iter().any(|c| c.in_app() && c.id != self.id && c.label == self.label);
        if shared
            && (!matches!(self.workspace, Workspace::Part | Workspace::Model | Workspace::Both)
                || self.default_scope() == Scope::Sketch)
        {
            format!("{} ({})", self.label, self.default_scope().label())
        } else {
            self.label.to_owned()
        }
    }

    pub fn is_enabled(&self, state: &AppState) -> bool {
        self.action.is_some() && !(self.outside_sketch && state.in_sketch()) && (self.enabled)(state)
    }

    /// The action to run now, or `None` when the command is disabled.
    pub fn action_now(&self, state: &AppState) -> Option<AppAction> {
        self.is_enabled(state).then(|| (self.action.expect("an enabled command has an action"))(state))
    }

    /// What its hint says now, or why it is disabled.
    pub fn hint_now(&self, state: &AppState) -> Option<String> {
        if self.outside_sketch && state.in_sketch() {
            return Some("Close the sketch first".to_owned());
        }
        (self.hint)(state)
    }

    /// The first shortcut, as hints show it.
    pub fn shortcut_text(&self) -> Option<String> {
        self.keys.first().map(Shortcut::text)
    }

    /// The tooltip: the hint or the doc, with the shortcut that works here when the
    /// command is enabled.
    pub fn tip(&self, state: &AppState) -> String {
        let text = self.hint_now(state).unwrap_or_else(|| self.doc.to_owned());
        let context = Context::of(state);
        let works = |k: &Shortcut| k.scope.applies(context) && !state.shortcuts.is_taken(*k, context);
        match state.shortcuts.printed_keys_of(self.id).into_iter().find(works) {
            Some(k) if self.is_enabled(state) => format!("{text} ({})", k.text()),
            _ => text,
        }
    }

    /// The first place on the ribbon as a path, such as "Solid › Create".
    pub fn path(&self) -> Option<String> {
        self.ribbon.first().map(|p| format!("{} › {}", p.tab.label(), p.panel))
    }

    pub fn path_in(&self, _state: &AppState) -> Option<String> {
        self.ribbon.first().map(|p| format!("{} › {}", p.tab.label(), palette_group(p.panel, p.tab)))
    }

    /// The agent tool's description: the doc, then the details.
    pub fn description(&self) -> String {
        if self.details.is_empty() { format!("{}.", self.doc) } else { format!("{}. {}", self.doc, self.details) }
    }

    /// The command as an agent tool.
    pub fn tool_spec(&self) -> ToolSpec {
        let mut description = self.description();
        if self.agents == Agents::Verb {
            description.push_str(" Runs at once, as one undo step.");
        } else if let Some(undo) = self.undo.sentence() {
            description.push(' ');
            description.push_str(undo);
        }
        ToolSpec { name: self.id.into(), description, input_schema: object(&(self.params)()) }
    }
}

/// Group names in the Edit Suite palette and its command hints.
pub fn palette_group(label: &str, tab: Tab) -> &str {
    match label {
        "Modify" if tab == Tab::Part(RibbonTab::Sketch) => "Edit",
        "Modify" => "Edit features",
        "Transform" => "Move and copy",
        "Constrain" => "Relations",
        "Display" if tab == Tab::Part(RibbonTab::Sketch) => "Show",
        label => label,
    }
}

/// Every command, in ribbon order.
pub fn all() -> &'static [CommandSpec] {
    static REGISTRY: LazyLock<Vec<CommandSpec>> = LazyLock::new(registry);
    &REGISTRY
}

/// The import feature that is selected.
fn selected_import(state: &AppState) -> Option<crate::document::FeatureId> {
    let crate::document::Selection::Feature(id) = state.doc.selection? else { return None };
    let feature = state.doc.feature(id)?;
    matches!(feature.kind, crate::document::FeatureKind::ImportStep(_)).then_some(id)
}

/// Why a file import is off in the browser build, which opens files by upload only.
fn import_on_desktop(_: &AppState) -> Option<String> {
    cfg!(target_arch = "wasm32").then(|| "Importing files works in the desktop app for now".to_owned())
}

/// The command with this id.
pub fn get(id: &str) -> Option<&'static CommandSpec> {
    all().iter().find(|c| c.id == id)
}

/// The commands with an agent tool.
pub fn for_agents() -> impl Iterator<Item = &'static CommandSpec> {
    all().iter().filter(|c| c.agents.has_tool())
}

/// The recipe verbs.
pub fn verbs() -> impl Iterator<Item = &'static CommandSpec> {
    all().iter().filter(|c| c.agents == Agents::Verb)
}

/// A tab's ribbon: its panels in order, each with its commands and their ranks.
pub fn ribbon(tab: impl Into<Tab>) -> Vec<(&'static str, Vec<(&'static CommandSpec, Rank)>)> {
    let tab = tab.into();
    panels(tab)
        .iter()
        .map(|panel| {
            let items = all()
                .iter()
                .flat_map(|c| c.ribbon.iter().filter(|p| p.tab == tab && p.panel == *panel).map(move |p| (c, p.rank)))
                .collect();
            (*panel, items)
        })
        .collect()
}

/// The shortcuts that apply in a context, in the order to try them: more modifiers
/// first, then narrower scopes first.
pub fn bindings(context: Context) -> Vec<(&'static CommandSpec, Shortcut)> {
    let mut out: Vec<(&'static CommandSpec, Shortcut)> = all()
        .iter()
        .flat_map(|c| c.keys.iter().map(move |k| (c, *k)))
        .filter(|(_, k)| k.scope.applies(context))
        .collect();
    out.sort_by_key(|(_, k)| (std::cmp::Reverse(k.modifier_count()), !k.scope.is_narrow()));
    out
}

/// The commands a person ran lately and the ones they pinned, by id. The palette shows
/// them before anything is typed; the settings file keeps them.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct History {
    /// Pinned commands, in the order they were pinned.
    pub pinned: Vec<String>,
    /// Recently run commands, the latest first.
    pub recent: Vec<String>,
}

impl History {
    /// How many recent commands are kept.
    pub const RECENT: usize = 12;

    /// Notes that a command ran.
    pub fn record(&mut self, id: &str) {
        self.recent.retain(|r| r != id);
        self.recent.insert(0, id.to_owned());
        self.recent.truncate(Self::RECENT);
    }

    pub fn is_pinned(&self, id: &str) -> bool {
        self.pinned.iter().any(|p| p == id)
    }

    pub fn pin(&mut self, id: &str) {
        if !self.is_pinned(id) {
            self.pinned.push(id.to_owned());
        }
    }

    pub fn unpin(&mut self, id: &str) {
        self.pinned.retain(|p| p != id);
    }

    /// The place in the recent list, the latest at 0.
    pub fn recency(&self, id: &str) -> Option<usize> {
        self.recent.iter().position(|r| r == id)
    }

    /// Drops ids no command has, such as one a newer build added.
    pub fn retain_known(&mut self) {
        self.pinned.retain(|id| get(id).is_some());
        self.recent.retain(|id| get(id).is_some());
    }
}

/// A key and its modifiers, independent of scope.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct KeyChord {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub key: Key,
}

impl KeyChord {
    pub const fn new(modifiers: Modifiers, key: Key) -> Self {
        Self { ctrl: modifiers.command || modifiers.ctrl, shift: modifiers.shift, alt: modifiers.alt, key }
    }

    pub const fn plain(key: Key) -> Self {
        Self { ctrl: false, shift: false, alt: false, key }
    }

    pub const fn ctrl(key: Key) -> Self {
        Self { ctrl: true, shift: false, alt: false, key }
    }

    pub fn from_event(key: Key, _physical_key: Option<Key>, modifiers: Modifiers) -> Self {
        Self::new(modifiers, key)
    }

    pub fn modifiers(self) -> Modifiers {
        let mut m = Modifiers::NONE;
        if self.ctrl {
            m.command = true;
        }
        if self.shift {
            m.shift = true;
        }
        if self.alt {
            m.alt = true;
        }
        m
    }

    pub fn while_typing_for(self, command_id: &str) -> bool {
        chord_fires_while_typing(self.modifiers(), self.key)
            || command_id == "toggle_tree"
            || command_id == crate::command_line::AI_COMMAND
    }

    pub fn to_shortcut(self, scope: Scope, command_id: &str) -> Shortcut {
        Shortcut { scope, modifiers: self.modifiers(), key: self.key, while_typing: self.while_typing_for(command_id) }
    }

    /// As the interface writes it: "Ctrl+Shift+S", "F2", "Del".
    pub fn text(self) -> String {
        Shortcut { scope: Scope::App, modifiers: self.modifiers(), key: self.key, while_typing: false }.text()
    }

    /// Parses a chord written as [`KeyChord::text`] writes it.
    pub fn parse(text: &str) -> Option<Self> {
        let mut rest = text.trim();
        if rest.is_empty() {
            return None;
        }
        let mut ctrl = false;
        let mut shift = false;
        let mut alt = false;
        loop {
            let lower = rest.to_ascii_lowercase();
            if let Some(after) = lower.strip_prefix("ctrl+").or_else(|| lower.strip_prefix("cmd+")) {
                ctrl = true;
                rest = &rest[rest.len() - after.len()..];
            } else if let Some(after) = lower.strip_prefix("shift+") {
                shift = true;
                rest = &rest[rest.len() - after.len()..];
            } else if let Some(after) = lower.strip_prefix("alt+").or_else(|| lower.strip_prefix("option+")) {
                alt = true;
                rest = &rest[rest.len() - after.len()..];
            } else {
                break;
            }
        }
        let key = parse_key(rest.trim())?;
        Some(Self { ctrl, shift, alt, key })
    }
}

fn parse_key(token: &str) -> Option<Key> {
    match token {
        "Del" | "del" | "Delete" | "delete" => Some(Key::Delete),
        "Esc" | "esc" | "Escape" | "escape" => Some(Key::Escape),
        "Backspace" | "backspace" => Some(Key::Backspace),
        "Enter" | "enter" | "Return" | "return" => Some(Key::Enter),
        k => Key::ALL.iter().copied().find(|c| c.symbol_or_name() == k).or_else(|| Key::from_name(k)).or_else(|| {
            Key::ALL
                .iter()
                .copied()
                .find(|c| c.symbol_or_name().eq_ignore_ascii_case(k) || c.name().eq_ignore_ascii_case(k))
        }),
    }
}

impl From<Shortcut> for KeyChord {
    fn from(s: Shortcut) -> Self {
        Self::new(s.modifiers, s.key)
    }
}

impl Serialize for KeyChord {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.text().serialize(s)
    }
}

impl<'de> Deserialize<'de> for KeyChord {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = String::deserialize(d)?;
        Self::parse(&text).ok_or_else(|| serde::de::Error::custom(format!("unknown shortcut {text}")))
    }
}

/// A preset for the command shortcuts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShortcutPreset {
    #[default]
    Soliddraft,
    Solidworks,
    Fusion,
}

impl ShortcutPreset {
    pub const ALL: [ShortcutPreset; 3] =
        [ShortcutPreset::Soliddraft, ShortcutPreset::Solidworks, ShortcutPreset::Fusion];

    pub fn id(self) -> &'static str {
        match self {
            ShortcutPreset::Soliddraft => "soliddraft",
            ShortcutPreset::Solidworks => "solidworks",
            ShortcutPreset::Fusion => "fusion",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ShortcutPreset::Soliddraft => "SolidDraft",
            ShortcutPreset::Solidworks => "SolidWorks",
            ShortcutPreset::Fusion => "Fusion",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        match id.trim().to_ascii_lowercase().as_str() {
            "soliddraft" | "legacy_soliddraft" => Some(ShortcutPreset::Soliddraft),
            "solidworks" => Some(ShortcutPreset::Solidworks),
            "fusion" | "fusion 360" | "fusion_360" => Some(ShortcutPreset::Fusion),
            _ => None,
        }
    }

    /// The preset's default shortcuts for command `id`.
    pub fn keys_of(self, id: &str) -> Vec<Shortcut> {
        let Some(c) = get(id) else { return Vec::new() };
        let key = |scope, modifiers: Modifiers, key| Shortcut {
            scope,
            modifiers,
            key,
            while_typing: chord_fires_while_typing(modifiers, key),
        };
        match (self, id) {
            (ShortcutPreset::Solidworks, "zoom_fit") => vec![
                key(Scope::Part, Modifiers::NONE, Key::F),
                key(Scope::Drawing, Modifiers::NONE, Key::Z),
                key(Scope::Drawing, Modifiers::NONE, Key::F),
                key(Scope::Assembly, Modifiers::NONE, Key::Z),
            ],
            (ShortcutPreset::Solidworks, "normal_to") => vec![key(Scope::Part, Modifiers::COMMAND, Key::Num8)],
            (ShortcutPreset::Solidworks, "view_front") => vec![key(Scope::Model, Modifiers::COMMAND, Key::Num1)],
            (ShortcutPreset::Solidworks, "view_back") => vec![key(Scope::Model, Modifiers::COMMAND, Key::Num2)],
            (ShortcutPreset::Solidworks, "view_left") => vec![key(Scope::Model, Modifiers::COMMAND, Key::Num3)],
            (ShortcutPreset::Solidworks, "view_right") => vec![key(Scope::Model, Modifiers::COMMAND, Key::Num4)],
            (ShortcutPreset::Solidworks, "view_top") => vec![key(Scope::Model, Modifiers::COMMAND, Key::Num5)],
            (ShortcutPreset::Solidworks, "view_bottom") => vec![key(Scope::Model, Modifiers::COMMAND, Key::Num6)],
            (ShortcutPreset::Solidworks, "view_isometric") => vec![key(Scope::Model, Modifiers::COMMAND, Key::Num7)],
            (ShortcutPreset::Fusion, "zoom_fit") => vec![
                key(Scope::Part, Modifiers::NONE, Key::F6),
                key(Scope::Drawing, Modifiers::NONE, Key::Z),
                key(Scope::Drawing, Modifiers::NONE, Key::F),
                key(Scope::Assembly, Modifiers::NONE, Key::Z),
            ],
            _ => c.keys.clone(),
        }
    }
}

/// A shortcut assignment that collides with one or more existing commands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShortcutConflict {
    /// The command being assigned a shortcut.
    pub command: &'static str,
    /// The requested chord.
    pub chord: KeyChord,
    /// The commands that already use `chord` in a conflicting scope.
    pub with: Vec<&'static str>,
    /// Restore all preset aliases rather than assigning a single replacement key.
    restore_defaults: bool,
}

impl ShortcutConflict {
    /// Whether every command in the conflict allows its shortcut to change.
    pub fn can_swap(&self) -> bool {
        std::iter::once(self.command)
            .chain(self.with.iter().copied())
            .all(|id| get(id).is_some_and(CommandSpec::can_rebind))
    }

    /// A sentence naming the conflicting command and scope, and offering to swap.
    pub fn message(&self) -> String {
        if !self.can_swap() {
            return "S is reserved for the shortcut menu.".to_owned();
        }
        let owners: Vec<String> = self
            .with
            .iter()
            .filter_map(|id| get(id))
            .map(|c| format!("{} ({})", c.label, c.default_scope().label()))
            .collect();
        let target = get(self.command).map_or(self.command, |c| c.label);
        if self.restore_defaults {
            return format!("Restoring {target} shortcuts conflicts with {}. Swap shortcuts?", owners.join(" and "));
        }
        format!("{} is already used by {}. Swap shortcuts with {}?", self.chord.text(), owners.join(" and "), target)
    }
}

/// The user's shortcut preset and per-command overrides, stored under `"shortcuts"`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Shortcuts {
    pub preset: ShortcutPreset,
    /// Changed commands: `Some(chord)` assigns a key, `None` clears the command's key.
    pub overrides: std::collections::BTreeMap<String, Option<KeyChord>>,
}

impl Shortcuts {
    pub fn for_preset(preset: ShortcutPreset) -> Self {
        Self { preset, overrides: std::collections::BTreeMap::new() }
    }

    /// Reads the `shortcuts` value of the settings. Unknown commands or unreadable chords
    /// are skipped without losing the rest.
    pub fn from_json(value: &Value) -> Self {
        let Some(obj) = value.as_object() else { return Self::default() };
        let preset = obj.get("preset").and_then(Value::as_str).and_then(ShortcutPreset::from_id).unwrap_or_default();
        let mut s = Self::for_preset(preset);
        if let Some(overrides) = obj.get("overrides").and_then(Value::as_object) {
            for (id, entry) in overrides {
                let Some(c) = get(id).filter(|c| c.can_rebind()) else { continue };
                match entry {
                    Value::Null => s.set_raw(c.id, None),
                    Value::String(text) if text.trim().is_empty() => s.set_raw(c.id, None),
                    Value::String(text) => {
                        if let Some(chord) = KeyChord::parse(text) {
                            s.set_raw(c.id, Some(chord));
                        }
                    }
                    _ => {}
                }
            }
        }
        // Read the whole assignment before checking it: a swap can use two keys that
        // the defaults still own until both overrides have been read.
        // A key the user saved stays theirs. A default that is newer, or works in more places
        // than it did, gives way to it.
        let saved: Vec<_> = s.overrides.iter().filter_map(|(id, chord)| Some((id.clone(), (*chord)?))).collect();
        for (id, chord) in saved {
            for default in s.conflicts_for(&id, chord) {
                if !s.overrides.contains_key(default.id) {
                    s.set_raw(default.id, None);
                }
            }
        }
        // Two saved commands on one key, or a key that is reserved.
        let conflicting: Vec<_> = s
            .overrides
            .iter()
            .filter_map(|(id, chord)| chord.filter(|chord| !s.conflicts_for(id, *chord).is_empty()).map(|_| id.clone()))
            .collect();
        for id in conflicting {
            s.set_raw(&id, None);
        }
        s
    }

    /// The shortcuts currently bound to command `id`.
    pub fn keys_of(&self, id: &str) -> Vec<Shortcut> {
        let Some(c) = get(id) else { return Vec::new() };
        if !c.can_rebind() {
            return self.preset.keys_of(id);
        }
        match self.overrides.get(id) {
            Some(None) => Vec::new(),
            Some(Some(chord)) => vec![chord.to_shortcut(c.default_scope(), c.id)],
            None => self.preset.keys_of(id),
        }
    }

    /// The keys menus, tooltips and the shortcuts window print for `id`. In the browser those
    /// it keeps for itself are left out, since pressing one there usually does nothing here.
    /// They stay bound: a window that does pass one on, as an installed app's may, is answered.
    pub fn printed_keys_of(&self, id: &str) -> Vec<Shortcut> {
        let printed = |k: &Shortcut| !(cfg!(target_arch = "wasm32") && browser_keeps(k));
        self.keys_of(id).into_iter().filter(printed).collect()
    }

    /// The first shortcut for `id`, as menus and buttons show it.
    pub fn shortcut_text(&self, id: &str) -> Option<String> {
        self.printed_keys_of(id).first().map(Shortcut::text)
    }

    /// The primary chord for `id`, if one is bound.
    pub fn primary_chord(&self, id: &str) -> Option<KeyChord> {
        self.keys_of(id).first().copied().map(KeyChord::from)
    }

    /// Whether `id`'s current shortcut differs from `self.preset`'s default.
    pub fn is_modified(&self, id: &str) -> bool {
        self.keys_of(id) != self.preset.keys_of(id)
    }

    /// Other commands whose current shortcuts conflict with assigning `chord` to `id`.
    pub fn conflicts_for(&self, id: &str, chord: KeyChord) -> Vec<&'static CommandSpec> {
        let Some(target) = get(id).filter(|c| c.in_app()) else { return Vec::new() };
        self.conflicts_for_key(target.id, chord.to_shortcut(target.default_scope(), target.id))
    }

    fn conflicts_for_key(&self, id: &str, candidate: Shortcut) -> Vec<&'static CommandSpec> {
        all()
            .iter()
            .filter(|c| c.in_app() && c.id != id)
            .filter(|c| {
                self.keys_of(c.id).iter().any(|k| k.same_chord(&candidate) && candidate.scope.conflicts_with(k.scope))
            })
            .collect()
    }

    /// Whether another command's narrower shortcut takes `key` in `context`.
    fn is_taken(&self, key: Shortcut, context: Context) -> bool {
        let wins = |scope: Scope| scope.narrower_than(key.scope) && scope.applies(context);
        Scope::ALL.into_iter().any(wins)
            && all()
                .iter()
                .filter(|c| c.in_app() && (wins(c.default_scope()) || c.keys.iter().any(|k| wins(k.scope))))
                .any(|c| self.keys_of(c.id).iter().any(|k| k.same_chord(&key) && wins(k.scope)))
    }

    /// Assigns `chord` to `id`, or returns the conflicting commands without changing
    /// anything.
    pub fn assign(&mut self, id: &str, chord: KeyChord) -> Result<(), ShortcutConflict> {
        let Some(target) = get(id).filter(|c| c.can_rebind()) else { return Ok(()) };
        let conflicts = self.conflicts_for(target.id, chord);
        if !conflicts.is_empty() {
            return Err(ShortcutConflict {
                command: target.id,
                chord,
                with: conflicts.into_iter().map(|c| c.id).collect(),
                restore_defaults: false,
            });
        }
        self.set_raw(target.id, Some(chord));
        Ok(())
    }

    /// Resolves `conflict` by giving `conflict.command` the new chord and giving the
    /// conflicting command(s) `conflict.command`'s previous chord (or clearing them when
    /// `conflict.command` had none).
    pub fn swap(&mut self, conflict: &ShortcutConflict) {
        if !conflict.can_swap() {
            return;
        }
        let previous = self.primary_chord(conflict.command);
        for &other in &conflict.with {
            self.set_raw(other, None);
        }
        if conflict.restore_defaults {
            self.overrides.remove(conflict.command);
        } else {
            self.set_raw(conflict.command, Some(conflict.chord));
        }
        for &other in &conflict.with {
            let replacement = previous.filter(|chord| self.conflicts_for(other, *chord).is_empty());
            self.set_raw(other, replacement);
        }
    }

    /// Clears `id`'s shortcut.
    pub fn clear(&mut self, id: &str) {
        self.set_raw(id, None);
    }

    /// Conflicts with every preset alias, checked in that alias's actual workspace.
    pub fn reset_conflict(&self, id: &str) -> Option<ShortcutConflict> {
        let target = get(id).filter(|c| c.can_rebind())?;
        let defaults = self.preset.keys_of(target.id);
        let mut with = Vec::new();
        for key in &defaults {
            for command in self.conflicts_for_key(target.id, *key) {
                if !with.contains(&command.id) {
                    with.push(command.id);
                }
            }
        }
        (!with.is_empty()).then(|| ShortcutConflict {
            command: target.id,
            chord: defaults[0].into(),
            with,
            restore_defaults: true,
        })
    }

    /// Puts `id` back to `self.preset`'s default, clearing any other override that had
    /// taken that key.
    pub fn reset(&mut self, id: &str) {
        let Some(target) = get(id).filter(|c| c.can_rebind()) else { return };
        let defaults = self.preset.keys_of(target.id);
        for d in &defaults {
            let clashing: Vec<&'static str> = self.conflicts_for_key(target.id, *d).into_iter().map(|c| c.id).collect();
            for other in clashing {
                self.set_raw(other, None);
            }
        }
        self.overrides.remove(target.id);
    }

    /// Resets every command to `preset`'s defaults.
    pub fn reset_all(&mut self, preset: ShortcutPreset) {
        self.preset = preset;
        self.overrides.clear();
    }

    /// The shortcuts that apply in `context`, in the order to try them: more modifiers
    /// first, then narrower scopes first.
    pub fn bindings(&self, context: Context) -> Vec<(&'static CommandSpec, Shortcut)> {
        let mut out: Vec<(&'static CommandSpec, Shortcut)> = all()
            .iter()
            .flat_map(|c| self.keys_of(c.id).into_iter().map(move |k| (c, k)))
            .filter(|(_, k)| k.scope.applies(context))
            .collect();
        out.sort_by_key(|(_, k)| (std::cmp::Reverse(k.modifier_count()), !k.scope.is_narrow()));
        out
    }

    fn set_raw(&mut self, id: &str, value: Option<KeyChord>) {
        let Some(c) = get(id).filter(|c| c.can_rebind()) else { return };
        let next = match value {
            Some(chord) => vec![chord.to_shortcut(c.default_scope(), c.id)],
            None => Vec::new(),
        };
        if next == self.preset.keys_of(c.id) {
            self.overrides.remove(c.id);
        } else {
            self.overrides.insert(c.id.to_owned(), value);
        }
    }
}

/// Whether a browser keeps a shortcut for itself: a new window or tab, or closing one.
fn browser_keeps(key: &Shortcut) -> bool {
    (key.modifiers.command || key.modifiers.ctrl) && matches!(key.key, Key::N | Key::T | Key::W)
}

/// A search result.
#[derive(Clone, Copy, Debug)]
pub struct Match {
    pub command: &'static CommandSpec,
    pub pinned: bool,
    /// The place in the recent list, the latest at 0.
    pub recent: Option<usize>,
    /// Higher is better.
    pub score: u32,
}

impl std::fmt::Debug for CommandSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CommandSpec").field("id", &self.id).finish_non_exhaustive()
    }
}

/// Searches the app's commands. An empty query lists the pinned commands, then the
/// recent ones. Otherwise every word must match the label, the id, the ribbon path or
/// the start of a word in the doc; label matches rank first, then pinned and recent commands, then table order.
pub fn search(query: &str, history: &History) -> Vec<Match> {
    search_in(all().iter().filter(|c| c.in_app()), query, history)
}

/// [`search`] over the commands the app offers in a context, as the palette searches.
pub fn search_here(query: &str, history: &History, context: Context) -> Vec<Match> {
    search_in(all().iter().filter(move |c| c.available(context)), query, history)
}

/// [`search`] over any set of commands, such as all of them for the CLI.
pub fn search_in<'a>(
    commands: impl Iterator<Item = &'static CommandSpec> + 'a,
    query: &str,
    history: &History,
) -> Vec<Match> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    let mut found: Vec<Match> = commands
        .filter_map(|c| {
            let pinned = history.is_pinned(c.id);
            let recent = history.recency(c.id);
            let score = if words.is_empty() {
                if pinned || recent.is_some() { Some(0) } else { None }
            } else {
                words.iter().map(|w| word_score(c, w)).sum::<Option<u32>>()
            }?;
            Some(Match { command: c, pinned, recent, score })
        })
        .collect();
    let order = |m: &Match| all().iter().position(|c| c.id == m.command.id).unwrap_or(usize::MAX);
    found.sort_by_key(|m| {
        (std::cmp::Reverse(m.score), !m.pinned, m.recent.unwrap_or(usize::MAX), history_pin_order(history, m), order(m))
    });
    found
}

fn history_pin_order(history: &History, m: &Match) -> usize {
    history.pinned.iter().position(|p| p == m.command.id).unwrap_or(usize::MAX)
}

/// How well one lowercase word matches a command, or `None` when it does not.
fn word_score(c: &CommandSpec, word: &str) -> Option<u32> {
    let label = c.label.to_lowercase();
    if label == word {
        return Some(100);
    }
    // The name it has on the command line, whatever its label reads now.
    if c.id == word {
        return Some(90);
    }
    if label.starts_with(word) {
        return Some(80);
    }
    if label.split(|ch: char| !ch.is_alphanumeric()).any(|w| w.starts_with(word)) {
        return Some(60);
    }
    if label.contains(word) {
        return Some(40);
    }
    if c.id.contains(word) {
        return Some(30);
    }
    if c.path().is_some_and(|p| p.to_lowercase().contains(word)) {
        return Some(20);
    }
    c.doc.to_lowercase().split(|ch: char| !ch.is_alphanumeric()).any(|w| w.starts_with(word)).then_some(10)
}

fn session(s: &AppState) -> Option<&DrawingSession> {
    s.drawing.session.as_ref()
}

fn sheet_view(s: &AppState) -> Option<&SheetView> {
    session(s).and_then(DrawingSession::selected_view)
}

fn drawing_tool_is(s: &AppState, f: fn(&DrawingTool) -> bool) -> bool {
    session(s).is_some_and(|d| f(&d.tool))
}

/// What undo and redo would take back or repeat in the active document. An open form is
/// taken back before the part's own steps.
pub(crate) fn undo_labels(s: &AppState) -> (Option<String>, Option<String>) {
    if let Some(a) = s.assembly.session.as_ref().filter(|_| s.assembly.is_active()) {
        return (a.doc.undo_label().map(str::to_owned), a.doc.redo_label().map(str::to_owned));
    }
    if !s.drawing.is_active()
        && let Some(k) = s.sketch.as_ref()
        && let Some(drag) = k.trim_drag.as_ref()
    {
        let undo = if drag.extend.is_some() { k.sketch != drag.before } else { !drag.checkpoints.is_empty() };
        return (undo.then(|| "trim".to_owned()), None);
    }
    if !s.drawing.is_active()
        && let Some(EditorParams::Form(form)) = s.editor.as_ref().map(|e| &e.params)
    {
        let shape = |has: bool| has.then(|| "change to the shape".to_owned());
        return (shape(form.can_undo()), shape(form.can_redo()));
    }
    if !s.drawing.is_active()
        && let Some(form) = s.editor.as_ref()
    {
        return (Some(form.title()), s.doc.redo_label().map(str::to_owned));
    }
    match session(s).filter(|_| s.drawing.is_active()) {
        Some(d) => (d.doc.undo_label().map(str::to_owned), d.doc.redo_label().map(str::to_owned)),
        None => (s.doc.undo_label().map(str::to_owned), s.doc.redo_label().map(str::to_owned)),
    }
}

/// A drawing tool's row: picks the tool, and shows as on while it is the tool.
macro_rules! drawing_tool {
    ($id:expr, $label:expr, $icon:expr, $doc:expr, $tool:pat => $make:expr) => {
        CommandSpec::new($id, $label, $icon, $doc)
            .drawing()
            .run(|_| AppAction::Drawing(DrawingAction::SetTool($make)))
            .lit(|s| drawing_tool_is(s, |t| matches!(t, $tool)))
    };
}

/// Whether the drawing can take a flat pattern view: a sheet metal part's, or an
/// assembly's, which may hold one.
fn can_unfold(s: &AppState) -> bool {
    crate::assembly_files::drawing::drawing_is_of_assembly(s) || s.doc.model().base_flange().is_some()
}

pub(crate) fn has_body(s: &AppState) -> bool {
    s.doc.display_body().is_some()
}

/// Why no CAD feature may be added now: an active lattice or gyroid is the last feature.
/// The same typed policy refuses the add in the document; the kernel's is
/// `lattice.cad-after-lattice`.
pub(crate) fn after_field(s: &AppState) -> Option<String> {
    s.doc.model().cad_after_field().map(|e| e.to_string())
}

/// No terminal field stands in the way of adding a CAD feature.
pub(crate) fn field_open(s: &AppState) -> bool {
    after_field(s).is_none()
}

/// Why no feature can be built from a sketch now. With a sketch open the feature takes that
/// one, so it needs something drawn that no other feature uses yet.
pub(crate) fn no_profile(s: &AppState) -> Option<String> {
    after_field(s).or_else(|| {
        let open = s.sketch.as_ref()?;
        if open.feature == crate::hole_form::INLINE_POSITION_SKETCH_ID {
            return Some("Finish placing the holes first".into());
        }
        if open.sketch.is_empty() {
            return Some("Draw a profile first".into());
        }
        crate::app::sketch_in_use(&s.doc, open.feature)
    })
}

fn field_source_supported(s: &AppState) -> bool {
    s.doc.display_body().is_none_or(|body| s.doc.kernel().supports_field_source(body))
}

fn can_export(s: &AppState) -> bool {
    s.drag_preview.is_none()
        && !s.doc.proof_pending()
        && !s.doc.proof_message().is_some_and(|(_, failed)| failed)
        && s.doc.error_count() == 0
        && s.doc.repair_count() == 0
        && has_body(s)
}

pub(crate) fn editing(s: &AppState, f: fn(&EditorParams) -> bool) -> bool {
    s.editor.as_ref().is_some_and(|e| f(&e.params))
}

fn can_sketch_tool(s: &AppState) -> bool {
    s.in_sketch() || Context::of(s).part() && field_open(s)
}

fn tool_is(s: &AppState, t: Tool) -> bool {
    s.sketch.as_ref().is_some_and(|k| k.tool == t)
}

fn selected_feature_is(s: &AppState, f: fn(&crate::document::Feature) -> bool) -> bool {
    s.selected_feature().and_then(|id| s.doc.feature(id)).is_some_and(f)
}

/// The text of another command's first shortcut, for hints that name it.
fn key_of(id: &str) -> String {
    get(id).and_then(CommandSpec::shortcut_text).unwrap_or_default()
}

fn menu_relation(s: &AppState, name: &str) -> Option<Vec<crate::sketch::ConstraintKind>> {
    let sketch = s.sketch.as_ref()?;
    let (_, kinds) = crate::sketcher::applicable_relation_sets(&sketch.sketch, &sketch.selection)
        .into_iter()
        .find(|(label, _)| *label == name)?;
    kinds
        .iter()
        .any(|kind| !sketch.sketch.constraints.iter().any(|constraint| constraint.kind == *kind))
        .then_some(kinds)
}

fn registry() -> Vec<CommandSpec> {
    use Rank::{Core, Often, Rare, Sometimes};
    use RibbonTab::{Inspect, Sketch, Solid, View};
    use soliddraft_kernel_api::ShapeEdit;
    let none = Modifiers::NONE;
    let ctrl = Modifiers::COMMAND;
    let ctrl_shift = Modifiers::COMMAND | Modifiers::SHIFT;
    let cmd = CommandSpec::new;
    vec![
        cmd("document_command", "Document command", Icon::Tree, "Run a canonical part journal command").agents(
            Agents::Mcp,
            "Uses the application's model command loop. command_json holds the journal command.",
            tools::document_command_params,
        )
        .undo(Undo::Carried),
        cmd("drawing_command", "Drawing command", Icon::Tree, "Run a canonical drawing journal command").agents(
            Agents::Mcp,
            "Requires an open drawing. Accepts execute, undo and redo.",
            tools::document_command_params,
        )
        .undo(Undo::Carried),
        // Reading the part, for agents.
        cmd("model_summary", "Model summary", Icon::Tree, "The part as it is now").agents(
            Agents::Tool,
            "Every feature in tree order with its parameters and status, the body's bounding box, volume and \
             area, values and tracked checks, the selection by name with its details (what the user means by this, that or \
             here), pending proposals and what undo would undo. Tracked rows request an entity proof after each accepted rebuild.",
            Vec::new,
        ),
        cmd("feature", "Feature details", Icon::Props, "One feature in detail").agents(
            Agents::Tool,
            concat!(
                "Its parameters, the faces it made (surface type, area, centroid, and for planar faces the outward \
                 normal and the sketch frame) and the edges it made (length, midpoint, the two faces it joins, and \
                 whether it is a convex outside edge or a concave inside corner). ",
                names_help!()
            ),
            tools::feature_params,
        ),
        cmd("selection", "Selection details", Icon::Search, "What the user has selected in the viewport or the tree")
            // The assistant reads it in model_summary, which leaves room in its list of tools.
            .agents(Agents::Mcp, "By name, with its details. Use it when the user says this, that or here.", Vec::new),
        cmd("rollback", "Rollback", Icon::Rollback, "Move the rollback bar before a feature, or to the end").agents(
            Agents::Mcp,
            "Uses the same document rebuild as the tree rollback bar.",
            tools::rollback_params,
        ),
        // Edit.
        cmd("undo", "Undo", Icon::Glyph("undo"), "Undo the last change to the active document")
            .both()
            .on(DrawingTab::Views, "Edit", Rare)
            .on(DrawingTab::Annotate, "Edit", Rare)
            .on(DrawingTab::Sheet, "Edit", Rare)
            .on(Tab::Assembly, "Edit", Rare)
            .key(Scope::App, ctrl, Key::Z)
            .run(|_| AppAction::Undo)
            .when(|s| undo_labels(s).0.is_some())
            .hint(|s| Some(undo_labels(s).0.map(|l| format!("Undo {l}")).unwrap_or("Nothing to undo".into())))
            .agents(
                Agents::Mcp,
                "Whatever made it, as the Edit menu does: the drawing's step while the drawing is the active \
                 document, the assembly's while the assembly is, the part's otherwise.",
                Vec::new,
            )
.undo(Undo::Moves),
        cmd("redo", "Redo", Icon::Glyph("redo"), "Redo the last undone change")
            .both()
            .on(DrawingTab::Views, "Edit", Rare)
            .on(DrawingTab::Annotate, "Edit", Rare)
            .on(DrawingTab::Sheet, "Edit", Rare)
            .on(Tab::Assembly, "Edit", Rare)
            .key(Scope::App, ctrl, Key::Y)
            .key(Scope::App, ctrl_shift, Key::Z)
            .run(|_| AppAction::Redo)
            .when(|s| undo_labels(s).1.is_some())
            .hint(|s| Some(undo_labels(s).1.map(|l| format!("Redo {l}")).unwrap_or("Nothing to redo".into())))
            .agents(Agents::Mcp, "", Vec::new)
.undo(Undo::Moves),
        // Sketch.
        cmd("sketch", "Sketch", Icon::Cad("sketch"), "Sketch on a plane or a planar face")
            .on(Solid, "Sketch", Core)
            .on(Sketch, "Sketch", Core)
            .run(|s| if s.in_sketch() { AppAction::ExitSketch } else { AppAction::StartSketch })
            .when(|s| s.in_sketch() || field_open(s))
            .lit(AppState::in_sketch)
            .hint(|s| if s.in_sketch() { Some(format!("Exit the sketch ({})", key_of("confirm"))) } else { after_field(s) })
            .agents(
                Agents::Verb,
                "The sketch holds closed shapes (rectangles, circles, straight slots). Shapes may not overlap. \
                 Every shape becomes one profile for a later extrude or cut.",
                tools::sketch_params,
            )
.undo(Undo::Step),
        cmd("sketch_geometry", "Sketch geometry", Icon::Sketch, "Create a sketch using analytic entities and editing tools")
            .agents(
                Agents::Verb,
                "Build a sketch from analytic entities and polygon, trim, extend, offset, mirror or pattern operations. \
                 Coordinates are u/v on the sketch plane. Sketch arithmetic is tolerance-based; Catallax converts the profiles. \
                 Entity ids start at 1 in insertion order. Construction entities do not enter profiles. \
                 Copies are independent and instance counts include the seed. Extrude the resulting closed profiles with extrude.",
                tools::sketch_geometry_params,
            )
.undo(Undo::Step),
        cmd("exit_sketch", "Close sketch", Icon::Cad("exit_sketch"), "Close the sketch")
            .run(|_| AppAction::ExitSketch)
            .when(AppState::in_sketch)
            .app_only(EDITOR),
        cmd("sketch_line", "Line", Icon::Cad("line"), "Line: click points; right-click ends the chain")
            .on(Sketch, "Draw", Core)
            .key(Scope::Sketch, none, Key::L)
            .run(|_| AppAction::SketchTool(Tool::Line))
            .when(can_sketch_tool)
            .lit(|s| tool_is(s, Tool::Line))
            .app_only(SKETCHER),
        cmd("sketch_centreline", "Centreline", Icon::Cad("construction"), "Construction line: click points; right-click ends the chain")
            .on(Sketch, "Draw", Often)
            .run(|_| AppAction::SketchTool(Tool::Centreline))
            .when(can_sketch_tool)
            .lit(|s| tool_is(s, Tool::Centreline))
            .app_only(SKETCHER),
        cmd("sketch_circle", "Circle", Icon::Cad("circle"), "Circle: centre, then a point on it")
            .on(Sketch, "Draw", Core)
            .key(Scope::Sketch, none, Key::C)
            .run(|_| AppAction::SketchTool(Tool::Circle))
            .when(can_sketch_tool)
            .lit(|s| tool_is(s, Tool::Circle))
            .app_only(SKETCHER),
        cmd("sketch_perimeter_circle", "Perimeter circle", Icon::Cad("circle"), "Circle through three perimeter points")
            .on(Sketch, "Draw", Sometimes)
            .run(|_| AppAction::SketchTool(Tool::PerimeterCircle))
            .when(can_sketch_tool)
            .lit(|s| tool_is(s, Tool::PerimeterCircle))
            .app_only(SKETCHER),
        cmd("sketch_ellipse", "Ellipse", Icon::Circle, "Ellipse: centre, first semi-axis, second semi-axis")
            .on(Sketch, "Draw", Sometimes)
            .run(|_| AppAction::SketchTool(Tool::Ellipse))
            .when(can_sketch_tool)
            .lit(|s| tool_is(s, Tool::Ellipse))
            .app_only(SKETCHER),
        cmd("sketch_partial_ellipse", "Partial ellipse", Icon::Arc, "Partial ellipse: centre, axes, start, then counterclockwise end")
            .on(Sketch, "Draw", Rare)
            .run(|_| AppAction::SketchTool(Tool::PartialEllipse))
            .when(can_sketch_tool)
            .lit(|s| tool_is(s, Tool::PartialEllipse))
            .app_only(SKETCHER),
        cmd("sketch_fit_spline", "Fit-point spline", Icon::Arc, "Spline through picked points; double-click or Enter to finish")
            .on(Sketch,"Draw",Sometimes)
            .run(|_| AppAction::SketchTool(Tool::FitSpline))
            .when(can_sketch_tool)
            .lit(|s| tool_is(s,Tool::FitSpline))
            .app_only(SKETCHER),
        cmd("sketch_control_spline", "Control-point spline", Icon::Arc, "Spline from a control polygon; double-click or Enter to finish")
            .on(Sketch,"Draw",Rare)
            .run(|_| AppAction::SketchTool(Tool::ControlSpline))
            .when(can_sketch_tool)
            .lit(|s| tool_is(s,Tool::ControlSpline))
            .app_only(SKETCHER),
        cmd("sketch_text", "Sketch text", Icon::Text, "Place editable font outlines on the sketch baseline")
            .on(Sketch, "Draw", Sometimes)
            .run(|_| AppAction::SketchTool(Tool::Text))
            .when(can_sketch_tool)
            .lit(|s| tool_is(s, Tool::Text))
            .app_only(SKETCHER),
        cmd("sketch_rectangle", "Rectangle", Icon::Cad("rect"), "Corner rectangle")
            .on(Sketch, "Draw", Core)
            .key(Scope::Sketch, none, Key::R)
            .run(|_| AppAction::SketchTool(Tool::Rectangle))
            .when(can_sketch_tool)
            .lit(|s| tool_is(s, Tool::Rectangle))
            .app_only(SKETCHER),
        cmd("sketch_centre_rectangle", "Centre rectangle", Icon::Cad("rect"), "Centre and corner")
            .on(Sketch, "Draw", Sometimes)
            .run(|_| AppAction::SketchTool(Tool::CentreRectangle))
            .when(can_sketch_tool)
            .lit(|s| tool_is(s, Tool::CentreRectangle))
            .app_only(SKETCHER),
        cmd("sketch_three_point_corner_rectangle", "3-point corner rectangle", Icon::Cad("rect"), "First edge, then perpendicular height")
            .on(Sketch, "Draw", Rare)
            .run(|_| AppAction::SketchTool(Tool::ThreePointCornerRectangle))
            .when(can_sketch_tool)
            .lit(|s| tool_is(s, Tool::ThreePointCornerRectangle))
            .app_only(SKETCHER),
        cmd("sketch_three_point_centre_rectangle", "3-point centre rectangle", Icon::Cad("rect"), "Centre, side midpoint, then half-width")
            .on(Sketch, "Draw", Rare)
            .run(|_| AppAction::SketchTool(Tool::ThreePointCentreRectangle))
            .when(can_sketch_tool)
            .lit(|s| tool_is(s, Tool::ThreePointCentreRectangle))
            .app_only(SKETCHER),
        cmd("sketch_parallelogram", "Parallelogram", Icon::Cad("rect"), "Three consecutive corners")
            .on(Sketch, "Draw", Rare)
            .run(|_| AppAction::SketchTool(Tool::Parallelogram))
            .when(can_sketch_tool)
            .lit(|s| tool_is(s, Tool::Parallelogram))
            .app_only(SKETCHER),
        cmd("sketch_arc", "Arc", Icon::Cad("arc"), "Centrepoint arc: centre, start, end; choose direction in properties")
            .on(Sketch, "Draw", Core)
            .key(Scope::Sketch, none, Key::A)
            .run(|_| AppAction::SketchTool(Tool::Arc))
            .when(can_sketch_tool)
            .lit(|s| tool_is(s, Tool::Arc))
            .app_only(SKETCHER),
        cmd("sketch_three_point_arc", "Three-point arc", Icon::Cad("arc"), "Arc: start, end, then a point on the sweep")
            .on(Sketch, "Draw", Sometimes)
            .run(|_| AppAction::SketchTool(Tool::ThreePointArc))
            .when(can_sketch_tool)
            .lit(|s| tool_is(s, Tool::ThreePointArc))
            .app_only(SKETCHER),
        cmd("sketch_tangent_arc", "Tangent arc", Icon::Cad("arc"), "Continue a line or circular arc: endpoint, then new endpoint")
            .on(Sketch, "Draw", Sometimes)
            .run(|_| AppAction::SketchTool(Tool::TangentArc))
            .when(can_sketch_tool)
            .lit(|s| tool_is(s, Tool::TangentArc))
            .app_only(SKETCHER),
        cmd("sketch_slot", "Slot", Icon::Cad("slot_sketch"), "Straight slot: two centres, then the width")
            .on(Sketch, "Draw", Core)
            .run(|_| AppAction::SketchTool(Tool::Slot))
            .when(can_sketch_tool)
            .lit(|s| tool_is(s, Tool::Slot))
            .app_only(SKETCHER),
        cmd("sketch_centrepoint_slot", "Centrepoint slot", Icon::Cad("slot_sketch"), "Straight slot: midpoint, end centre, then width")
            .on(Sketch, "Draw", Sometimes)
            .run(|_| AppAction::SketchTool(Tool::CentrepointSlot))
            .when(can_sketch_tool)
            .lit(|s| tool_is(s, Tool::CentrepointSlot))
            .app_only(SKETCHER),
        cmd("sketch_three_point_arc_slot", "Three-point arc slot", Icon::Cad("slot_sketch"), "Arc slot: start, end, point along the arc, then width")
            .on(Sketch, "Draw", Rare)
            .run(|_| AppAction::SketchTool(Tool::ThreePointArcSlot))
            .when(can_sketch_tool)
            .lit(|s| tool_is(s, Tool::ThreePointArcSlot))
            .app_only(SKETCHER),
        cmd("sketch_centrepoint_arc_slot", "Centrepoint arc slot", Icon::Cad("slot_sketch"), "Arc slot: arc centre, start, counterclockwise end, then width")
            .on(Sketch, "Draw", Rare)
            .run(|_| AppAction::SketchTool(Tool::CentrepointArcSlot))
            .when(can_sketch_tool)
            .lit(|s| tool_is(s, Tool::CentrepointArcSlot))
            .app_only(SKETCHER),
        cmd("sketch_point", "Point", Icon::Cad("sk_point"), "Point")
            .on(Sketch, "Draw", Core)
            .key(Scope::Sketch, none, Key::P)
            .run(|_| AppAction::SketchTool(Tool::Point))
            .when(can_sketch_tool)
            .lit(|s| tool_is(s, Tool::Point))
            .app_only(SKETCHER),
        // The Modify tools: each previews what it will do and applies it on a click or
        // from the property panel. Escape or a right-click returns to Select.
        cmd("sketch_trim", "Trim", Icon::Trim, "Trim a picked piece, power-trim a drag, or choose Corner, Inside or Outside in the tool panel")
            .on(Sketch, "Modify", Core)
            .key(Scope::Sketch, none, Key::T)
            .run(|_| AppAction::SketchTool(Tool::Trim))
            .when(can_sketch_tool)
            .lit(|s| s.sketch.as_ref().is_some_and(|k| k.tool.trims()))
            .app_only(SKETCHER),
        // An edge of the part copied into the sketch. After Trim, what a sketch on a face needs
        // most, so it is the second to keep its tile when the group folds.
        cmd("sketch_convert", "Convert entities", Icon::Import, "Project model edges onto the sketch: click an edge, or a face for all its edges. They follow the part")
            .on(Sketch, "Modify", Core)
            .run(|_| AppAction::SketchTool(Tool::Convert))
            .when(can_sketch_tool)
            .lit(|s| tool_is(s, Tool::Convert))
            .app_only(SKETCHER),
        cmd("sketch_polygon", "Polygon", Icon::Polygon, "Regular polygon: click the centre, then a vertex")
            .on(Sketch, "Modify", Sometimes)
            .run(|_| AppAction::SketchTool(Tool::Polygon))
            .when(can_sketch_tool)
            .lit(|s| tool_is(s, Tool::Polygon))
            .app_only(SKETCHER),
        cmd("sketch_fillet", "Sketch fillet", Icon::Fillet, "Insert a tangent radius between two picked lines or arcs")
            .on(Sketch, "Modify", Often)
            .run(|_| AppAction::SketchTool(Tool::Fillet))
            .when(can_sketch_tool)
            .lit(|s| tool_is(s, Tool::Fillet))
            .app_only(SKETCHER),
        cmd("sketch_chamfer", "Sketch chamfer", Icon::Chamfer, "Replace a picked line corner with a setback or distance/angle chamfer")
            .on(Sketch, "Modify", Sometimes)
            .run(|_| AppAction::SketchTool(Tool::Chamfer))
            .when(can_sketch_tool)
            .lit(|s| tool_is(s, Tool::Chamfer))
            .app_only(SKETCHER),
        cmd("sketch_split", "Split entities", Icon::Trim, "Split a line or arc at one point, or a circle at two points")
            .on(Sketch, "Modify", Rare)
            .run(|_| AppAction::SketchTool(Tool::Split))
            .when(can_sketch_tool)
            .lit(|s| tool_is(s, Tool::Split))
            .app_only(SKETCHER),
        cmd("sketch_extend", "Extend", Icon::Extend, "Extend: click the end of a line or arc to lengthen it to the next curve")
            .on(Sketch, "Modify", Sometimes)
            .run(|_| AppAction::SketchTool(Tool::Extend))
            .when(can_sketch_tool)
            .lit(|s| tool_is(s, Tool::Extend))
            .app_only(SKETCHER),
        // Outlines projected onto the sketch, as SOLIDWORKS's Silhouette Edges. They follow the
        // part, as converted entities do.
        cmd("sketch_silhouette", "Silhouette edges", Icon::Sketch, "Project the outline of a curved face, seen along the sketch's normal. It follows the part")
            .on(Sketch, "Modify", Rare)
            .run(|_| AppAction::SketchTool(Tool::Silhouette))
            .when(can_sketch_tool)
            .lit(|s| tool_is(s, Tool::Silhouette))
            .app_only(SKETCHER),
        cmd("sketch_unlink", "Unlink from part", Icon::Sketch, "Keep the selected projected curves where they are, as ordinary sketch geometry")
            .on(Sketch, "Modify", Rare)
            .run(|_| AppAction::UnlinkSketchCurves)
            .when(crate::sketch_links::linked_selected)
            .app_only(SKETCHER),
        cmd("sketch_offset", "Offset", Icon::Offset, "Offset: copy the selected chain at a distance")
            .on(Sketch, "Modify", Core)
            .key(Scope::Sketch, none, Key::O)
            .run(|_| AppAction::SketchTool(Tool::Offset))
            .when(can_sketch_tool)
            .lit(|s| tool_is(s, Tool::Offset))
            .app_only(SKETCHER),
        cmd("sketch_fit_curve", "Fit spline", Icon::Arc, "Replace the selected points, or a chain of curves, by one smooth spline")
            .on(Sketch, "Modify", Rare)
            .run(|_| AppAction::SketchTool(Tool::FitCurve))
            .when(can_sketch_tool)
            .lit(|s| tool_is(s, Tool::FitCurve))
            .app_only(SKETCHER),
        cmd("sketch_mirror", "Mirror entities", Icon::Mirror, "Mirror: copy the selected entities across an axis")
            .on(Sketch, "Modify", Often)
            .run(|_| AppAction::SketchTool(Tool::Mirror))
            .when(can_sketch_tool)
            .lit(|s| tool_is(s, Tool::Mirror))
            .app_only(SKETCHER),
        cmd("sketch_linear_pattern", "Linear pattern", Icon::LinearPattern, "Copy the selected entities along a step")
            .on(Sketch, "Modify", Sometimes)
            .run(|_| AppAction::SketchTool(Tool::LinearPattern))
            .when(can_sketch_tool)
            .lit(|s| tool_is(s, Tool::LinearPattern))
            .app_only(SKETCHER),
        cmd(
            "sketch_circular_pattern",
            "Circular pattern",
            Icon::CircularPattern,
            "Copy the selected entities around a centre",
        )
        .on(Sketch, "Modify", Sometimes)
        .run(|_| AppAction::SketchTool(Tool::CircularPattern))
        .when(can_sketch_tool)
        .lit(|s| tool_is(s, Tool::CircularPattern))
            .app_only(SKETCHER),
        cmd("sketch_move", "Move entities", Icon::Views, "Translate selected geometry with compatible constraints")
            .on(Sketch, "Transform", Sometimes)
            .key(Scope::Sketch, none, Key::M)
            .run(|_| AppAction::SketchTool(Tool::Move))
            .when(can_sketch_tool)
            .lit(|s| tool_is(s, Tool::Move))
            .app_only(SKETCHER),
        cmd("sketch_copy", "Copy entities", Icon::LinearPattern, "Copy selected geometry from a base point and displacement")
            .on(Sketch, "Transform", Rare)
            .run(|_| AppAction::SketchTool(Tool::Copy))
            .when(can_sketch_tool)
            .lit(|s| tool_is(s, Tool::Copy))
            .app_only(SKETCHER),
        cmd("sketch_rotate", "Rotate entities", Icon::CircularPattern, "Rotate or copy selected geometry about a centre")
            .on(Sketch, "Transform", Rare)
            .run(|_| AppAction::SketchTool(Tool::Rotate))
            .when(can_sketch_tool)
            .lit(|s| tool_is(s, Tool::Rotate))
            .app_only(SKETCHER),
        cmd("sketch_scale", "Scale entities", Icon::Rectangle, "Uniformly scale selected geometry about a base point")
            .on(Sketch, "Transform", Rare)
            .run(|_| AppAction::SketchTool(Tool::Scale))
            .when(can_sketch_tool)
            .lit(|s| tool_is(s, Tool::Scale))
            .app_only(SKETCHER),
        cmd("sketch_select_all", "Select all", Icon::Sketch, "Select everything drawn in the open sketch")
            .key(Scope::Sketch, ctrl, Key::A)
            .run(|_| AppAction::SketchSelectAll)
            .when(AppState::in_sketch)
            .app_only("It selects in the open sketch, which agents and scripts edit as a whole with sketch_geometry"),
        cmd("sketch_select", "Select", Icon::Sketch, "Select and drag sketch geometry")
            .key(Scope::Sketch, none, Key::V)
            .run(|_| AppAction::SketchTool(Tool::Select))
            .when(can_sketch_tool)
            .lit(|s| tool_is(s, Tool::Select))
            .app_only(SKETCHER),
        cmd("smart_dimension", "Smart dim", Icon::Cad("smart_dim"), "Dimension a line, arc, circle, point or pair")
            .on(Sketch, "Constrain", Core)
            .key(Scope::Sketch, none, Key::D)
            .run(|_| AppAction::SketchTool(Tool::Dimension))
            .when(can_sketch_tool)
            .lit(|s| tool_is(s, Tool::Dimension))
            .app_only(SKETCHER),
        cmd("construction", "Construction", Icon::Cad("construction"), "Toggle construction geometry on the selection")
            .on(Sketch, "Constrain", Often)
            .key(Scope::Sketch, none, Key::X)
            .run(|_| AppAction::ToggleConstruction)
            .when(AppState::in_sketch)
            .app_only(SKETCHER),
        cmd("check_sketch_feature", "Check sketch for feature", Icon::Cad("check"), "Check closed profiles for a boss or cut extrude")
            .run(|_| AppAction::CheckSketchFeature)
            .when(AppState::in_sketch)
            .app_only(SKETCHER),
        cmd("sketch_diagnostics", "Sketch diagnostics", Icon::Cad("check"), "Inspect profile warnings without repairing geometry")
            .run(|_| AppAction::SketchDiagnostics(true))
            .when(AppState::in_sketch)
            .app_only(SKETCHER),
        cmd("link_values", "Link values", Icon::SmartDim, "Share a named value between selected driving dimensions")
            .run(|_|AppAction::SketchValues(crate::sketch_values::Action::Open))
            .when(|state|state.sketch.as_ref().is_some_and(|s|crate::sketch_values::selected(s).is_ok()))
            .hint(|state|state.sketch.as_ref().and_then(|s|crate::sketch_values::selected(s).err()))
            .app_only(SKETCHER),
        cmd("relations", "Relations", Icon::Cad("relations"), "Relations between sketch entities")
            .on(Sketch, "Constrain", Often)
            .run(|s| AppAction::SketchRelations(!s.sketch.as_ref().is_some_and(|s| s.relations_open)))
            .when(AppState::in_sketch)
            .lit(|s| s.sketch.as_ref().is_some_and(|s| s.relations_open))
            .app_only(SKETCHER),
        cmd("sketch_shading", "Contour shading", Icon::Display, "Show or hide closed-contour shading in this sketch")
            .on(Sketch, "Display", Rare)
            .run(|s| AppAction::SketchShading(!s.sketch.as_ref().is_some_and(|s| s.show_regions)))
            .when(AppState::in_sketch)
            .lit(|s| s.sketch.as_ref().is_some_and(|s| s.show_regions))
            .app_only(SKETCHER),
        cmd("sketch_dimensions", "Sketch dimensions", Icon::SmartDim, "Show or hide dimension annotations in this sketch")
            .on(Sketch, "Display", Rare)
            .run(|s| AppAction::SketchDimensions(!s.sketch.as_ref().is_some_and(|s| s.show_dimensions)))
            .when(AppState::in_sketch)
            .lit(|s| s.sketch.as_ref().is_some_and(|s| s.show_dimensions))
            .app_only(SKETCHER),
        cmd("sketch_grid_snap", "Snap to grid", Icon::Point, "Snap placements to the current minor grid spacing; geometry snaps take priority")
            .on(Sketch, "Display", Rare)
            .run(|s| AppAction::SketchGridSnap(!s.sketch.as_ref().is_some_and(|s| s.grid_snap)))
            .when(AppState::in_sketch)
            .lit(|s| s.sketch.as_ref().is_some_and(|s| s.grid_snap))
            .app_only(SKETCHER),
        // Features built from a sketch. Each is on the Sketch tab too: with a sketch open it closes
        // the sketch and starts on it.
        cmd("extrude", "Extrude", Icon::Cad("extrude"), "Add material: extrude a sketch and join it to the part")
            .on(Solid, "Create", Core)
            .on(Sketch, "Create", Core)
            .key(Scope::Part, none, Key::E)
            .run(|_| AppAction::Profile(crate::app::ProfileAction::Extrude))
            .when(|s| no_profile(s).is_none())
            .lit(|s| editing(s, |p| matches!(p, EditorParams::Extrude(_) | EditorParams::PickSketch(ProfileFeature::Extrude))))
            .hint(no_profile)
            .agents(Agents::Verb, "Every profile of the sketch extrudes along its normal.", tools::extrude_params)
.undo(Undo::Step),
        cmd("revolve", "Revolve", Icon::Cad("revolve"), "Add or remove material: revolve a sketch about an axis")
            .on(Solid, "Create", Core)
            .on(Sketch, "Create", Core)
            .run(|_| AppAction::Profile(crate::app::ProfileAction::Revolve))
            .when(|s| no_profile(s).is_none())
            .lit(|s| editing(s, |p| matches!(p, EditorParams::Revolve(_) | EditorParams::PickSketch(ProfileFeature::Revolve))))
            .hint(no_profile)
            .agents(Agents::Verb, "Revolve a closed meridian sketch about a model-space axis. With `cut` it takes the turned shape out of the part.", tools::revolve_params)
            .undo(Undo::Step),
        cmd("edit_revolve", "Edit revolve", Icon::Revolve, "Change a revolution angle")
            .agents(Agents::Verb, "Preserves the sketch and axis.", tools::edit_revolve_params)
            .undo(Undo::Step),
        cmd("sweep", "Sweep", Icon::Cad("sweep"), "Sweep a closed profile along lines, arcs, a spline or a helix")
            .on(Solid, "Create", Often)
            .on(Sketch, "Create", Rare)
            .run(|_| AppAction::Profile(crate::app::ProfileAction::Sweep))
            .when(|s| no_profile(s).is_none())
            .lit(|s| editing(s, |p| matches!(p, EditorParams::Sweep(_) | EditorParams::PickSketch(ProfileFeature::Sweep))))
            .hint(no_profile)
            .agents(Agents::Verb, "Sweep a closed sketch along lines and arcs, a fixed spline or a helix. Use one helix segment for a screw sweep. A guide or a twist turns the profile along one line, arc or spline. The profile keeps its placement. `end` is shorthand for one line.", tools::sweep_params)
            .undo(Undo::Step),
        cmd("edit_sweep", "Edit sweep", Icon::Sweep, "Change a sweep path")
            .agents(Agents::Verb, "Preserves the profile. Segments without an `id` keep the saved identity at their position.", tools::edit_sweep_params)
            .undo(Undo::Step),
        cmd("loft", "Loft", Icon::Cad("loft"), "Add material: loft through ordered sketch or face profiles")
            .on(Solid, "Create", Often)
            .on(Sketch, "Create", Rare)
            .run(|_| AppAction::Profile(crate::app::ProfileAction::Loft))
            .when(|s| no_profile(s).is_none())
            .lit(|s| editing(s, |p| matches!(p, EditorParams::Loft(_))))
            .hint(no_profile)
            .agents(Agents::Verb, "Loft through ordered closed sketches or planar faces. Optionally guide the sides with rails.", tools::loft_params)
            .undo(Undo::Step),
        cmd("edit_loft", "Edit loft", Icon::Loft, "Change loft profiles or side shape")
            .agents(Agents::Verb, "Change the ordered profiles and side shape of an existing loft.", tools::edit_loft_params)
            .undo(Undo::Step),
        cmd("form", "Form", Icon::Cad("loft"), "Add a freeform shape from a box, a ring or a cage")
            .agents(Agents::Verb, "A smooth body follows a cage of four-sided faces. Start from a box or a ring around the origin, or give a whole cage, then pull it with edit_form. part.feature answers the cage with the numbers of its points and faces. Each face of the body is named after its cage face.", crate::form_lines::form_params)
            .undo(Undo::Step),
        cmd("edit_form", "Edit form", Icon::Cad("loft"), "Pull a freeform shape's cage")
            .agents(Agents::Verb, "Move, turn or scale points, edges and faces, pull faces out, add a loop, keep a mirror or set the overall size, in order. Later cuts and rounds follow.", crate::form_lines::edit_form_params)
            .undo(Undo::Step),
        // Cut.
        cmd("cut", "Cut", Icon::Cad("cut"), "Remove material: cut a sketch into the part")
            .on(Solid, "Remove", Core)
            .on(Sketch, "Create", Core)
            .key(Scope::Model, none, Key::X)
            .run(|_| AppAction::Profile(crate::app::ProfileAction::Cut))
            .when(|s| no_profile(s).is_none() && has_body(s))
            .lit(|s| editing(s, |p| matches!(p, EditorParams::Cut(_) | EditorParams::PickSketch(ProfileFeature::Cut))))
            .hint(|s| no_profile(s).or_else(|| (!has_body(s)).then(|| "Cut needs a body".into())))
            .agents(
                Agents::Verb,
                "Every profile cuts against the sketch normal (into the face it sits on) unless flipped. Several \
                 circles in one sketch cut several holes at once.",
                tools::cut_params,
            )
            .undo(Undo::Step),
        cmd("hole", "Hole", Icon::Cad("hole"), "Drill holes into a planar face, with a counterbore or countersink")
            .on(Solid, "Remove", Core)
            .outside_sketch()
            .run(|_| AppAction::Hole(crate::app::HoleAction::Start))
            .when(|s| has_body(s) && field_open(s))
            .lit(|s| editing(s, |p| matches!(p, EditorParams::Hole(_))))
            .hint(|s| after_field(s).or_else(|| (!has_body(s)).then(|| "Hole needs a body".into())))
            .agents(
                Agents::Verb,
                "Each point is a hole centre on the face. Holes drill against the face's outward normal. Standard \
                 angles: 118 for drill tips; 82, 90 and 100 for countersinks.",
                tools::hole_params,
            )
            .undo(Undo::Step),
        cmd("slot", "Slot", Icon::Cad("slot"), "Cut a slot, a recess or a channel along a straight run")
            .on(Solid, "Remove", Sometimes)
            .outside_sketch()
            .run(|_| AppAction::Body(crate::app::BodyAction::StartSlot))
            .when(|s| has_body(s) && field_open(s))
            .lit(|s| editing(s, |p| matches!(p, EditorParams::Slot(_))))
            .hint(|s| after_field(s).or_else(|| (!has_body(s)).then(|| "Slot needs a body".into())))
            .agents(
                Agents::Verb,
                "Start and end are the centres of the run's ends on the plane. A mounting slot has round ends; \
                 recesses and channels have square ends, and a shaped floor needs square ends and a depth.",
                tools::slot_params,
            )
            .undo(Undo::Step),
        // Finish.
        cmd("fillet", "Fillet", Icon::Cad("fillet"), "Round edges with a circular fillet of one radius")
            .on(Solid, "Modify", Core)
            .key(Scope::Edge, none, Key::F)
            .outside_sketch()
            .run(|_| AppAction::Body(crate::app::BodyAction::StartFillet))
            .when(|s| has_body(s) && field_open(s))
            .lit(|s| editing(s, |p| matches!(p, EditorParams::Fillet(_))))
            .hint(|s| after_field(s).or_else(|| (!has_body(s)).then(|| "Fillet needs a body".into())))
            .agents(Agents::Verb, "", tools::fillet_params)
.undo(Undo::Step),
        cmd("chamfer", "Chamfer", Icon::Cad("chamfer"), "Bevel edges with a flat chamfer of one distance")
            .on(Solid, "Modify", Core)
            .key(Scope::Model, none, Key::C)
            .outside_sketch()
            .run(|_| AppAction::Body(crate::app::BodyAction::StartChamfer))
            .when(|s| has_body(s) && field_open(s))
            .lit(|s| editing(s, |p| matches!(p, EditorParams::Chamfer(_))))
            .hint(|s| after_field(s).or_else(|| (!has_body(s)).then(|| "Chamfer needs a body".into())))
            .agents(Agents::Verb, "", tools::chamfer_params)
.undo(Undo::Step),
        cmd("lattice", "Lattice", Icon::Cad("lattice"), "Make a terminal lattice")
            .on(Solid, "Modify", Rare)
            .outside_sketch()
            .run(|_| AppAction::Body(crate::app::BodyAction::StartLattice))
            .shown(|s| !s.in_sketch() && field_source_supported(s))
            .when(|s| has_body(s) && field_open(s) && field_source_supported(s))
            .lit(|s| editing(s, |p| matches!(p, EditorParams::Lattice(_))))
            .hint(|s| after_field(s).or_else(|| (!has_body(s)).then(|| "Lattice needs a body".into())))
            .agents(Agents::Verb, "Density is the constant beam radius. The preview is unproved; export certifies the mesh.", tools::lattice_params)
            .undo(Undo::Step),
        cmd("edit_lattice", "Edit lattice", Icon::Cad("lattice"), "Change lattice cell, density and output settings")
            .agents(Agents::Verb, "Only supplied settings change.", tools::edit_lattice_params)
            .undo(Undo::Step),
        cmd("gyroid", "Gyroid", Icon::Cad("lattice"), "Make a terminal network gyroid")
            .on(Solid, "Modify", Rare)
            .outside_sketch()
            .run(|_| AppAction::Body(crate::app::BodyAction::StartGyroid))
            .shown(|s| !s.in_sketch() && field_source_supported(s))
            .when(|s| has_body(s) && field_open(s) && field_source_supported(s))
            .lit(|s| editing(s, |p| matches!(p, EditorParams::Gyroid(_))))
            .hint(|s| after_field(s).or_else(|| (!has_body(s)).then(|| "Gyroid needs a body".into())))
            .agents(Agents::Verb, "The level is dimensionless, not a thickness, and may be zero or negative. The preview is unproved; export certifies the mesh.", tools::gyroid_params)
            .undo(Undo::Step),
        cmd("edit_gyroid", "Edit gyroid", Icon::Cad("lattice"), "Change gyroid period, level and output settings")
            .agents(Agents::Verb, "Only supplied settings change.", tools::edit_gyroid_params)
            .undo(Undo::Step),
        cmd("grade_field", "Grade field", Icon::Cad("lattice"), "Grade a lattice's density or a gyroid's level along a part axis")
            .agents(
                Agents::Mcp,
                "A lattice's beam radius in millimetres, which controls density, or a gyroid's dimensionless network \
                 level, not a thickness, is start at part coordinate from on the axis and end at to, linear between \
                 and held beyond them. The anchors stay put when the part's size changes. edit_lattice radius or \
                 edit_gyroid level makes it one value again. Grades the kernel cannot certify fail with its typed \
                 coverage code.",
                tools::grade_field_params,
            )
            .undo(Undo::Step),
        cmd("field_mass", "Field mass", Icon::Cad("mass"), "Calculate the active lattice or gyroid's volume, centre of gravity and inertia")
            .agents(
                Agents::Tool,
                "Unit-density moments of the field's own definition, as exact rational enclosures: volume within \
                 0.01 mm³, each centroid coordinate within 0.001 mm and each centroidal inertia component within \
                 0.1 mm⁵. Never computed from the preview or a mesh, and only when asked for.",
                Vec::new,
            ),
        cmd("new_body", "New body", Icon::Extrude, "Create the next feature in a separate solid body")
            .on(Solid, "Create", Sometimes).outside_sketch()
            .run(|_| AppAction::Body(crate::app::BodyAction::NewBody))
            .when(|s| !s.in_sketch() && s.editor.is_none() && field_open(s))
            .app_only("Choose the next feature's body in the modelling window"),
        cmd("combine", "Combine", Icon::Extrude, "Union, subtract or intersect two solid bodies")
            .on(Solid, "Modify", Sometimes).outside_sketch()
            .run(|_| AppAction::Body(crate::app::BodyAction::StartCombine))
            .when(|s| !s.in_sketch() && s.editor.is_none() && s.doc.model().live_bodies().len() >= 2 && field_open(s))
            .hint(|s| (s.doc.model().live_bodies().len() < 2).then(|| "Combine needs two solid bodies".into()))
            .agents(
                Agents::Verb,
                "`common` keeps only what both bodies share, `cut` takes one away from the other and `join` makes \
                 them one. The result is `body`, and the body named in `with` is used up. Make a second body with \
                 merge false. Give `feature` to change a saved combine.",
                tools::combine_params,
            )
            .undo(Undo::Step),
        cmd("offset", "Offset", Icon::Cad("srf_offset"), "Offset a solid or spline sheet by a signed distance")
            .on(Solid, "Modify", Rare).outside_sketch()
            .run(|_| AppAction::Body(crate::app::BodyAction::StartOffset))
            .when(|s| !s.in_sketch() && has_body(s) && field_open(s))
            .lit(|s| editing(s, |p| matches!(p, EditorParams::Offset(_))))
            .agents(Agents::Verb, "Positive grows a solid; negative shrinks it. A sheet moves along its surface normals.", tools::offset_params)
            .undo(Undo::Step),
        cmd("thicken", "Thicken", Icon::Shell, "Create a solid from selected faces")
            .on(Solid, "Modify", Rare).outside_sketch()
            .run(|_| AppAction::Body(crate::app::BodyAction::StartThicken))
            .when(|s| !s.in_sketch() && has_body(s) && field_open(s))
            .lit(|s| editing(s, |p| matches!(p, EditorParams::Thicken(_))))
            .agents(Agents::Verb, "Choose faces, thickness and front or back side.", tools::thicken_params)
            .undo(Undo::Step),
        cmd("edit_offset", "Edit offset", Icon::Cad("srf_offset"), "Change an offset distance").outside_sketch()
            .agents(Agents::Verb, "Everything after it rebuilds.", tools::edit_offset_params).undo(Undo::Step),
        cmd("edit_thicken", "Edit thicken", Icon::Shell, "Change thickness and side").outside_sketch()
            .agents(Agents::Verb, "Selected faces stay the same; everything after it rebuilds.", tools::edit_thicken_params).undo(Undo::Step),
        cmd("shell", "Shell", Icon::Cad("shell"), "Hollow the part, leaving walls of one thickness")
            .on(Solid, "Modify", Often)
            .outside_sketch()
            .run(|_| AppAction::Body(crate::app::BodyAction::StartShell))
            .when(|s| has_body(s) && field_open(s))
            .lit(|s| editing(s, |p| matches!(p, EditorParams::Shell(_))))
            .hint(|s| after_field(s).or_else(|| (!has_body(s)).then(|| "Shell needs a body".into())))
            .agents(Agents::Verb, "Selected faces are left open. An empty list makes a closed shell.", tools::shell_params)
            .undo(Undo::Step),
        cmd("draft", "Draft", Icon::Cad("draft"), "Taper faces by an angle about a neutral plane")
            .on(Solid, "Modify", Often)
            .outside_sketch()
            .run(|_| AppAction::Body(crate::app::BodyAction::StartDraft))
            .when(|s| has_body(s) && field_open(s))
            .lit(|s| editing(s, |p| matches!(p, EditorParams::Draft(_))))
            .hint(|s| after_field(s).or_else(|| (!has_body(s)).then(|| "Draft needs a body".into())))
            .agents(
                Agents::Verb,
                "The pull direction is the neutral plane's normal unless `pull` names an axis, edge or planar face; \
                 `reverse` flips it. Catallax drafts planar faces and cylinders parallel to the pull.",
                tools::draft_params,
            )
            .undo(Undo::Step),
        cmd("delete_face", "Delete Face", Icon::Plane, "Remove a face and extend its neighbours").outside_sketch()
            .run(|_| AppAction::Body(crate::app::BodyAction::DeleteFace))
            .when(|s| has_body(s) && field_open(s))
            .app_only("Pick the face to remove and preview the healed solid")
            .undo(Undo::Step),
        cmd("move_face", "Move Face", Icon::Plane, "Translate or turn an imported face").outside_sketch()
            .run(|_| AppAction::Body(crate::app::BodyAction::MoveFace))
            .when(|s| has_body(s) && field_open(s))
            .app_only("Pick the face to move and preview the healed solid")
            .undo(Undo::Step),
        cmd("offset_face", "Offset Face", Icon::Plane, "Move an imported face along its normal").outside_sketch()
            .run(|_| AppAction::Body(crate::app::BodyAction::OffsetFace))
            .when(|s| has_body(s) && field_open(s))
            .app_only("Pick the face to offset and preview the healed solid")
            .undo(Undo::Step),
        cmd("replace_face", "Replace Face", Icon::Plane, "Rebuild an imported face on another face's surface").outside_sketch()
            .run(|_| AppAction::Body(crate::app::BodyAction::ReplaceFace))
            .when(|s| has_body(s) && field_open(s))
            .app_only("Pick the target and replacement faces in the viewport")
            .undo(Undo::Step),
        cmd("split", "Split", Icon::Cut, "Split the body at a plane, or at the sheet a path sweeps, and keep one side")
            .on(Solid, "Modify", Sometimes).outside_sketch()
            .run(|_| AppAction::Body(crate::app::BodyAction::StartShape(ShapeEdit::Split {
                point: [0.0; 3], normal: [0.0, 0.0, 1.0], keep_above: true,
            })))
            .when(|s| !s.in_sketch() && has_body(s) && field_open(s))
            .lit(|s| editing(s, |p| matches!(p, EditorParams::Shape(ShapeEdit::Split { .. }))))
            .agents(Agents::Verb, "Keep one side of a plane, or of the sheet a path sweeps along a direction. Supply a feature name to edit the split.", tools::split_params)
            .undo(Undo::Step),
        cmd("imprint", "Imprint", Icon::Cad("srf_boundary"), "Divide faces where another body or a path meets them")
            .on(Solid, "Modify", Rare).outside_sketch()
            .run(|s| {
                let tool = s.doc.model().live_bodies().into_iter().map(|(key, _)| key)
                    .find(|key| *key != s.doc.active_body).unwrap_or(s.doc.active_body);
                AppAction::Body(crate::app::BodyAction::StartShape(ShapeEdit::Imprint { tool }))
            })
            .when(|s| !s.in_sketch() && has_body(s) && field_open(s))
            .lit(|s| editing(s, |p| matches!(p, EditorParams::Shape(ShapeEdit::Imprint { .. }))))
            .agents(Agents::Verb, "Imprint the active body with a second body, or with a path that lies on its faces or is projected along a direction. Both bodies remain available.", tools::imprint_params)
            .undo(Undo::Step),
        cmd("extend_surface", "Extend surface", Icon::Cad("srf_extend"), "Extend a spline sheet beyond a boundary")
            .on(Solid, "Modify", Rare).outside_sketch()
            .run(|_| AppAction::Body(crate::app::BodyAction::StartShape(ShapeEdit::ExtendSurface { along_v: false, target: 1.5 })))
            .when(|s| !s.in_sketch() && has_body(s) && field_open(s))
            .lit(|s| editing(s, |p| matches!(p, EditorParams::Shape(ShapeEdit::ExtendSurface { .. }))))
            .agents(Agents::Verb, "Extend a spline sheet to a new U or V parameter outside the current range.", tools::extend_surface_params)
            .undo(Undo::Step),
        cmd("wrap", "Wrap", Icon::Wrap, "Lay a sketch onto a face: raised off it, sunk into it or drawn on it")
            .on(Solid, "Modify", Rare)
            .on(Sketch, "Create", Rare)
            .run(|_| AppAction::Profile(crate::app::ProfileAction::Wrap))
            .when(|s| no_profile(s).is_none() && has_body(s))
            .hint(|s| no_profile(s).or_else(|| (!has_body(s)).then(|| "Wrap needs a body".into())))
            .lit(|s| editing(s, |p| matches!(p, EditorParams::Wrap(_) | EditorParams::PickSketch(ProfileFeature::Wrap))))
            .agents(
                Agents::Verb,
                "Lay a sketch's closed region onto a face of the active body by arc length: a flat face, or a whole \
                 round face, with the sketch on a plane parallel to its axis. Emboss raises it, deboss sinks it, by \
                 height; scribe draws it on the face. Supply a feature name to edit the wrap.",
                tools::wrap_params,
            )
            .undo(Undo::Step),
        cmd("fill", "Fill", Icon::Fill, "Fill a closed path with a sheet, or fill a face of the body again")
            .on(Solid, "Modify", Rare).outside_sketch()
            .run(|_| AppAction::Body(crate::app::BodyAction::StartShape(ShapeEdit::Fill {
                path: crate::feature_forms::fill_square(),
            })))
            .when(|s| !s.in_sketch() && field_open(s))
            .lit(|s| editing(s, |p| matches!(p, EditorParams::Shape(ShapeEdit::Fill { .. } | ShapeEdit::FillFace { .. }))))
            .agents(
                Agents::Verb,
                "Fill a closed path of three or more lines and quarter-turn arcs with a sheet, a body of its own, \
                 or leave out one face of the active body, bounded by four lines and arcs, and fill it again. \
                 Supply a feature name to edit the fill; it keeps its kind.",
                tools::fill_params,
            )
            .undo(Undo::Step),
        cmd("bend", "Bend", Icon::Draft, "Bend the body around an axis")
            .on(Solid, "Modify", Rare).outside_sketch()
            .run(|_| AppAction::Body(crate::app::BodyAction::StartShape(ShapeEdit::Bend {
                point: [-20.0, 0.0, 0.0], axis: [0.0, 0.0, 1.0], toward: [1.0, 0.0, 0.0], radius: 20.0,
            })))
            .when(|s| !s.in_sketch() && has_body(s) && field_open(s))
            .lit(|s| editing(s, |p| matches!(p, EditorParams::Shape(ShapeEdit::Bend { .. }))))
            .agents(Agents::Verb, "Bend about the given axis, toward the neutral plane at the specified radius.", tools::bend_params)
            .undo(Undo::Step),
        cmd("twist", "Twist", Icon::Sweep, "Twist the body along an axis")
            .on(Solid, "Modify", Rare).outside_sketch()
            .run(|_| AppAction::Body(crate::app::BodyAction::StartShape(ShapeEdit::Twist {
                point: [0.0; 3], axis: [0.0, 0.0, 1.0], angle: 30.0, length: 100.0,
            })))
            .when(|s| !s.in_sketch() && has_body(s) && field_open(s))
            .lit(|s| editing(s, |p| matches!(p, EditorParams::Shape(ShapeEdit::Twist { .. }))))
            .agents(Agents::Verb, "Twist around the axis by a signed angle over a reference length.", tools::twist_params)
            .undo(Undo::Step),
        // Pattern.
        cmd("linear_pattern", "Linear pattern", Icon::Cad("linear"), "Repeat a feature or body along a direction").outside_sketch()
            .tile("Linear")
            .on(Solid, "Pattern", Core)
            .run(|_| AppAction::Body(crate::app::BodyAction::StartPattern { circular: false }))
            .when(|s| has_body(s) && field_open(s))
            .lit(|s| editing(s, |p| matches!(p, EditorParams::Pattern(f) if matches!(f.layout, soliddraft_model::PatternSpec::Linear { .. }))))
            .hint(|s| after_field(s).or_else(|| (!has_body(s)).then(|| "Pattern needs a body".into())))
            .agents(Agents::Verb, "Repeat the named source feature, or omit source to copy the body.", tools::linear_pattern_params)
            .undo(Undo::Step),
        cmd("circular_pattern", "Circular pattern", Icon::Cad("circular"), "Repeat a feature or body around an axis").outside_sketch()
            .tile("Circular")
            .on(Solid, "Pattern", Core)
            .run(|_| AppAction::Body(crate::app::BodyAction::StartPattern { circular: true }))
            .when(|s| has_body(s) && field_open(s))
            .lit(|s| editing(s, |p| matches!(p, EditorParams::Pattern(f) if matches!(f.layout, soliddraft_model::PatternSpec::Circular { .. }))))
            .hint(|s| after_field(s).or_else(|| (!has_body(s)).then(|| "Pattern needs a body".into())))
            .agents(Agents::Verb, "Repeat the named source feature, or omit source to copy the body.", tools::circular_pattern_params)
            .undo(Undo::Step),
        cmd("mirror", "Mirror", Icon::Cad("mirror"), "Mirror features, or the whole body, in a plane")
            .on(Solid, "Pattern", Core)
            .outside_sketch()
            .run(|_| AppAction::Body(crate::app::BodyAction::StartMirror))
            .when(|s| has_body(s) && field_open(s))
            .lit(|s| editing(s, |p| matches!(p, EditorParams::Mirror(_))))
            .hint(|s| after_field(s).or_else(|| (!has_body(s)).then(|| "Mirror needs a body".into())))
            .agents(
                Agents::Verb,
                "Mirror the named features, or omit features to mirror the whole body.",
                tools::mirror_params,
            )
            .undo(Undo::Step),
        // Reference geometry.
        cmd("reference_plane", "Reference plane", Icon::Cad("plane"), "Add a reference plane")
            .tile("Plane")
            .on(Solid, "Reference", Core)
            .outside_sketch()
            .run(|_| AppAction::Body(crate::app::BodyAction::StartReferencePlane))
            .when(field_open)
            .lit(|s| editing(s, |p| matches!(p, EditorParams::ReferencePlane(_))))
            .agents(Agents::Verb, "Create a reusable plane offset from a reference plane or planar face.", tools::reference_plane_params)
            .undo(Undo::Step),
        cmd("edit_reference_plane", "Edit reference plane", Icon::Plane, "Change a reference plane's source and offset")
            .agents(Agents::Verb, "", tools::edit_reference_plane_params)
            .undo(Undo::Step),
        // Drawing.
        cmd(
            "make_drawing",
            "Make drawing",
            Icon::Cad("drawing"),
            "Make a 2D drawing of this part: template, scale and views",
        )
        .key(Scope::Part, ctrl_shift, Key::D)
        .run(|_| AppAction::Drawing(DrawingAction::MakeDrawing))
        .when(|s| has_body(s) && s.doc.model().live_bodies().len() == 1)
        .lit(|s| s.drawing.new.is_some())
        .hint(|s| if s.doc.model().live_bodies().len() > 1 { Some(soliddraft_model::one_body("drawn", "combine them first")) } else { (!has_body(s)).then(|| "Make drawing needs a body".into()) })
.agents(
            Agents::Mcp,
            "With the template's default views (Front, Top, Left and Isometric) fitted to the sheet and centre marks \
             on the orthographic views, in place of an open drawing. The drawing becomes the active document: undo \
             and redo work on it until drawing_show_part.",
            app::make_drawing_params,
        ).undo(Undo::Replaces),
        cmd("show_drawing", "Open drawings", Icon::Cad("open_drawings"), "Bring the open drawing forward")
            .run(|_| AppAction::Drawing(DrawingAction::ShowDrawing))
            .when(|s| s.drawing.session.is_some())
.agents(Agents::Mcp, "Undo and redo then work on the drawing.", Vec::new),
        // The assistant.
        cmd("ask", "Ask", Icon::Spark, "Ask the assistant")
            .both()
            .on(DrawingTab::Views, "Assistant", Rare)
            .on(DrawingTab::Annotate, "Assistant", Rare)
            .on(DrawingTab::Assistant, "Chat", Core)
            .key(Scope::Model, none, Key::Slash)
            .key(Scope::Drawing, none, Key::Slash)
            .run(|_| AppAction::FocusChat)
            .app_only(CHAT),
        cmd("check_model", "Check model", Icon::Check, "Ask the assistant to check the part")
            .run(|_| {
                AppAction::Ask("Check the part: does every feature rebuild, and is anything likely to be wrong?".into())
            })
            .app_only(CHAT),
        cmd("explain", "Explain", Icon::Chat, "Ask the assistant to explain the selection")
            .run(|_| AppAction::Ask("Explain what is selected and how it was made.".into()))
            .app_only(CHAT),
        cmd("summarise", "Summarise", Icon::Mass, "Ask the assistant to summarise the part")
            .run(|_| AppAction::Ask("Summarise the part in a few lines.".into()))
            .app_only(CHAT),
        cmd("find_issues", "Find issues", Icon::Warning, "Ask the assistant for features that fail or look wrong")
            .run(|_| AppAction::Ask("List features that fail or look wrong, and why.".into()))
            .app_only(CHAT),
        cmd(
            "provider_settings",
            "AI settings",
            Icon::Config,
            "Connect Claude, ChatGPT, Gemini or another AI, choose the one to use, or let your own agent in",
        )
        .run(|_| AppAction::ShowProviderSettings)
            .app_only("It opens Preferences, AI; `soliddraft key` manages the keys without a window"),
        cmd("auto_apply", "Auto-apply", Icon::Eye, "Let the assistant apply its own proposals for this session")
            .run(|_| AppAction::ToggleAutoApply)
            .lit(|s| s.chat.book.auto_apply)
            .app_only("It sets what the app's own assistant may do this session; MCP clients and scripts run commands directly"),
        // Inspect.
        cmd(
            "measure",
            "Measure",
            Icon::Cad("measure"),
            "Click a face, edge or corner for its size, or two for the distance and angle between them",
        )
            .on(Inspect, "Measure", Core)
            .run(|_| AppAction::MeasureEntity)
            .lit(|s| s.measure.open)
            .agents(
                Agents::Tool,
                concat!(
                    "Reads one scalar between two entities of the part, in the part frame, with its bounds and \
                 certainty, without changing the part. minimum_distance (the default) is the shortest distance \
                 between any two faces or edges; point_distance joins two straight edges' midpoints (a_point \
                 and b_point: midpoint); direction_angle is the acute angle between two things with a \
                 direction: a straight edge, a circle's or flat face's normal, a cylinder's or cone's axis. \
                 certainty is exact or bounded where it is proven, with lo and hi enclosing it, and approximate \
                 for an estimate, with its error in lo and hi. distance_mm repeats a minimum distance and \
                 gap_mm a face gap. ",
                    names_help!()
                ),
                tools::measure_params,
            ),
        cmd(
            "propose",
            "Propose",
            Icon::Spark,
            "Propose a change as recipe lines that run in order, with a one-line summary",
        )
        .agents(
            Agents::Tool,
            "The lines are tried on a copy of the part first: a line whose reference does not resolve, or a result \
             that breaks the rebuild, is rejected with the reason. An accepted proposal appears to the user as a \
             card with Preview, Apply and Discard; nothing changes until it is applied, and it applies as one undo \
             step.",
            tools::propose_params,
        ),
        cmd("apply", "Apply proposal", Icon::Check, "Apply a pending proposal through the command layer").agents(
            Agents::Tool,
            "As the user's Apply button does. The assistant may call this only when the user turned on auto-apply \
             for the session.",
            tools::apply_params,
        )
.undo(Undo::Step),
        cmd(
            "mass_properties",
            "Mass properties",
            Icon::Cad("mass"),
            "Volume, area, mass and centre of mass of what is selected, or of the part",
        )
        .tile("Mass props")
        .on(Inspect, "Measure", Core)
        .run(|_| AppAction::MeasureMassProperties)
.agents(
            Agents::Tool,
            "Calculate volume in mm³, surface area in mm² and centre of mass after the named feature, or of the part's \
             body without a name. `mass_error` says how far off the volume and mass may be, and an `estimate` \
             field marks an approximate part: tell the user the numbers are estimates. \
             Editing and model_summary report previously requested body properties. Tracked rows are standing requests for their own entity proofs.",
            tools::mass_params,
        ),
        cmd("material", "Material", Icon::Material, "Assign a part material and calculate mass from its density")
            .on(Inspect, "Measure", Often)
            .in_menu()
            .outside_sketch()
            .run(|_| AppAction::ShowMaterial)
            .when(|s| {
                s.doc.display_body().is_some()
                    && s.editor.is_none()
                    && !s.in_sketch()
            })
            .app_only("Part material"),
        cmd("body_material", "Body material", Icon::Material, "Assign a solid body its own material")
            .in_menu()
            .outside_sketch()
            .run(|_| AppAction::ShowBodyMaterial)
            .when(|s| s.doc.display_body().is_some() && s.editor.is_none() && !s.in_sketch())
            .app_only("Body material"),
        cmd("check", "Precision", Icon::Cad("check"), "Measure how precise the part is, and its volume and area")
            .model()
            .run(|_| AppAction::Precision)
            .on(Inspect, "Check", Core)
            .on(Tab::AssemblyInspect, "Check", Core)
            .lit(crate::precision::shown)
            .when(|s| s.assembly.is_active() || s.doc.display_body().is_some())
            .app_only("Precision window"),
        cmd("section", "Section view", Icon::Cad("section"), "Cut the view open on a plane")
            .tile("Section")
            .on(Inspect, "Check", Core)
            .run(|_| AppAction::ToggleSection)
            .when(|s| !s.doc.meshes.is_empty() && s.editor.is_none() && !s.in_sketch())
            .app_only("Section view"),
        cmd("draft_check", "Draft check", Icon::Cad("draft_check"), "Show which faces have enough draft")
            .on(Inspect, "Surface quality", Sometimes)
            .run(|_| AppAction::DraftCheck)
            .when(|s| s.doc.display_body().is_some() && !s.in_sketch())
            .lit(|s| s.draft_check.open)
            .agents(
                Agents::Mcp,
                "Needs a `parting_plane`, whose normal is the pull. Lists every face that leans from it by less than \
                 the angle, and the catches of snap hooks, which need a slide or a window in the mould. A face at the \
                 angle passes. Changes nothing. It does not check which way a face leans, nor look for places the \
                 mould cannot reach.",
                crate::plastic::registry::check_params,
            ),
        // View.
        cmd("view_isometric", "Isometric view", Icon::Glyph("iso"), "Isometric view")
            .model()
            .tile("Isometric")
            .on(Tab::AssemblyView, "Orientation", Core)
            .on(View, "Orientation", Core)
            .key(Scope::Model, none, Key::I)
            .run(|_| AppAction::SetView(StandardView::Isometric))
            .app_only(CAMERA),
        cmd("zoom_fit", "Zoom to fit", Icon::Glyph("fit"), "Zoom to fit")
            .both()
            .tile("Fit")
            .on(View, "Orientation", Core)
            .on(DrawingTab::View, "Zoom", Core)
            .on(Tab::AssemblyView, "Orientation", Core)
            .key(Scope::Part, none, Key::Z)
            .key(Scope::Drawing, none, Key::Z)
            .key(Scope::Drawing, none, Key::F)
            .key(Scope::Assembly, none, Key::Z)
            .run(|s| {
                if s.assembly.is_active() {
                    AppAction::Assembly(AssemblyAction::ZoomFit)
                } else if s.drawing.is_active() {
                    AppAction::Drawing(DrawingAction::ZoomFit)
                } else {
                    AppAction::ZoomFit
                }
            })
            .app_only(CAMERA),
        cmd("view_front", "Front view", Icon::Glyph("iso"), "Front view")
            .model()
            .tile("Front")
            .on(Tab::AssemblyView, "Orientation", Core)
            .on(View, "Orientation", Core)
            .key(Scope::Model, none, Key::F)
            .run(|_| AppAction::SetView(StandardView::Front))
            .app_only(CAMERA),
        cmd("view_top", "Top view", Icon::Glyph("iso"), "Top view")
            .model()
            .tile("Top")
            .on(Tab::AssemblyView, "Orientation", Core)
            .on(View, "Orientation", Core)
            .key(Scope::Model, none, Key::T)
            .run(|_| AppAction::SetView(StandardView::Top))
            .app_only(CAMERA),
        cmd("view_right", "Right view", Icon::Glyph("iso"), "Right view")
            .model()
            .tile("Right")
            .on(Tab::AssemblyView, "Orientation", Core)
            .on(View, "Orientation", Core)
            .key(Scope::Model, none, Key::R)
            .run(|_| AppAction::SetView(StandardView::Right))
            .app_only(CAMERA),
        cmd("normal_to", "Normal to", Icon::Cad("normal_to"), "Look straight at the sketch plane or the selected face or plane")
            .on(Sketch, "View", Sometimes)
            .on(View, "Orientation", Core)
            .key(Scope::Part, none, Key::N)
            .run(|_| AppAction::NormalTo)
            .app_only(CAMERA),
        cmd("view_back", "Back view", Icon::Glyph("iso"), "Back view").run(|_| AppAction::SetView(StandardView::Back))
            .model()
            .tile("Back")
            .app_only(CAMERA),
        cmd("view_left", "Left view", Icon::Glyph("iso"), "Left view").run(|_| AppAction::SetView(StandardView::Left))
            .model()
            .tile("Left")
            .app_only(CAMERA),
        cmd("view_bottom", "Bottom view", Icon::Glyph("iso"), "Bottom view").run(|_| AppAction::SetView(StandardView::Bottom))
            .model()
            .tile("Bottom")
            .app_only(CAMERA),
        cmd("display_shaded_edges", "Shaded, edges", Icon::Views, "Shaded with edges")
            .model()
            .on(Tab::AssemblyView, "Display", Core)
            .on(View, "Display", Core)
            .run(|_| AppAction::SetDisplay(DisplayMode::ShadedWithEdges))
            .lit(|s| s.active_viewport().display == DisplayMode::ShadedWithEdges)
            .app_only(LOOK),
        cmd("display_shaded", "Shaded", Icon::Display, "Shaded")
            .model()
            .on(Tab::AssemblyView, "Display", Often)
            .on(View, "Display", Often)
            .run(|_| AppAction::SetDisplay(DisplayMode::Shaded))
            .lit(|s| s.active_viewport().display == DisplayMode::Shaded)
            .app_only(LOOK),
        cmd("display_hidden_edges", "Hidden edges", Icon::Wireframe, "Shaded with edges, and the edges behind in a lighter line")
            .model()
            .in_menu()
            .run(|_| AppAction::SetDisplay(DisplayMode::HiddenEdges))
            .lit(|s| s.active_viewport().display == DisplayMode::HiddenEdges)
            .app_only(LOOK),
        cmd("display_wireframe", "Wireframe", Icon::Wireframe, "Wireframe")
            .model()
            .on(Tab::AssemblyView, "Display", Often)
            .on(View, "Display", Often)
            .run(|_| AppAction::SetDisplay(DisplayMode::Wireframe))
            .lit(|s| s.active_viewport().display == DisplayMode::Wireframe)
            .app_only(LOOK),
        cmd("scene_white", "Plain white", Icon::Display, "Set the viewport background to Plain white")
            .model()
            .on(Tab::AssemblyView, "Scene", Sometimes)
            .lit(|state| state.active_viewport().scene.unwrap_or_default() == crate::viewport::scenes::Scene::White)
            .run(|_| AppAction::SetScene(crate::viewport::scenes::Scene::White))
            .app_only(LOOK),
        cmd("scene_studio", "Studio fade", Icon::Display, "Set the viewport background to Studio fade")
            .model()
            .on(Tab::AssemblyView, "Scene", Sometimes)
            .lit(|state| state.active_viewport().scene.unwrap_or_default() == crate::viewport::scenes::Scene::Studio)
            .run(|_| AppAction::SetScene(crate::viewport::scenes::Scene::Studio))
            .app_only(LOOK),
        cmd("scene_faded", "3 point faded", Icon::Display, "Set the viewport background to 3 point faded")
            .model()
            .on(Tab::AssemblyView, "Scene", Sometimes)
            .lit(|state| state.active_viewport().scene.unwrap_or_default() == crate::viewport::scenes::Scene::Faded)
            .run(|_| AppAction::SetScene(crate::viewport::scenes::Scene::Faded))
            .app_only(LOOK),
        cmd("scene_spot", "Soft spotlight", Icon::Display, "Set the viewport background to Soft spotlight")
            .model()
            .on(Tab::AssemblyView, "Scene", Sometimes)
            .lit(|state| state.active_viewport().scene.unwrap_or_default() == crate::viewport::scenes::Scene::Spot)
            .run(|_| AppAction::SetScene(crate::viewport::scenes::Scene::Spot))
            .app_only(LOOK),
        cmd("scene_graphite", "Graphite", Icon::Display, "Set the viewport background to Graphite")
            .model()
            .on(Tab::AssemblyView, "Scene", Sometimes)
            .lit(|state| state.active_viewport().scene.unwrap_or_default() == crate::viewport::scenes::Scene::Graphite)
            .run(|_| AppAction::SetScene(crate::viewport::scenes::Scene::Graphite))
            .app_only(LOOK),
        cmd("scene", "Scene", Icon::Display, "Choose a background: scene white, scene studio, scene graphite")
            .run(|s| AppAction::SetScene(s.viewport.scene.unwrap_or_default()))
            .app_only(LOOK),
        cmd("look_fast", "Fast look", Icon::Display, "Colour, lighting and edges, without shadows or occlusion")
            .run(|_| AppAction::SetPreset(Preset::Fast))
            .lit(|s| s.viewport.preset == Preset::Fast)
            .app_only(LOOK),
        cmd("look_studio", "Studio look", Icon::Display, "Soft shadows from a fixed light and light occlusion")
            .run(|_| AppAction::SetPreset(Preset::Studio))
            .lit(|s| s.viewport.preset == Preset::Studio)
            .app_only(LOOK),
        cmd("look_realistic", "Realistic look", Icon::Display, "Stronger shadows and reflections, without edges")
            .run(|_| AppAction::SetPreset(Preset::Realistic))
            .lit(|s| s.viewport.preset == Preset::Realistic)
            .app_only(LOOK),
        cmd("theme_light", "Light theme", Icon::Display, "Light chrome and panels; saved in the settings")
            .run(|_| AppAction::SetTheme(crate::theme::Mode::Light))
            .lit(|_| crate::theme::mode() == crate::theme::Mode::Light)
            .app_only(LOOK),
        cmd("theme_dark", "Dark theme", Icon::Display, "Dark chrome and panels; saved in the settings")
            .run(|_| AppAction::SetTheme(crate::theme::Mode::Dark))
            .lit(|_| crate::theme::mode() == crate::theme::Mode::Dark)
            .app_only(LOOK),
        cmd("orthographic", "Orthographic", Icon::OnPlane, "Toggle perspective and orthographic projection")
            .model()
            .on(Tab::AssemblyView, "Projection", Often)
            .on(View, "Projection", Often)
            .run(|_| AppAction::ToggleProjection)
            .lit(|s| s.active_viewport().camera.orthographic)
            .app_only(CAMERA),
        cmd("toggle_tree", "Feature tree", Icon::Tree, "Show or hide the feature tree")
            .both()
            .on(View, "Panels", Sometimes)
            .on(DrawingTab::View, "Panels", Sometimes)
            .on(Tab::AssemblyView, "Panels", Sometimes)
            .key_anytime(Scope::App, none, Key::F9)
            .run(|_| AppAction::TogglePanel(Side::Tree))
            .lit(AppState::tree_shown)
            .label_now(|s| s.drawing.is_active().then(|| "Drawing tree".to_owned()))
            .labels(&["Drawing tree"])
            .app_only(PANELS),
        cmd(
            crate::command_line::AI_COMMAND,
            "AI session",
            Icon::Chat,
            "Open or close the assistant session above the command line",
        )
        .both()
        .on(View, "Panels", Sometimes)
        .on(DrawingTab::View, "Panels", Sometimes)
        .key_anytime(Scope::App, Modifiers::SHIFT, Key::F9)
        .run(|_| AppAction::ToggleSession)
        .lit(|s| s.command_line.session_open)
        // The public browser build has no assistant service.
        .shown(|_| !cfg!(target_arch = "wasm32"))
            .app_only(PANELS),
        cmd("reset_layout", "Reset layout", Icon::Config, "Restore the default panel layout")
            .both()
            .on(View, "Panels", Sometimes)
            .run(|_| AppAction::ResetLayout)
            .app_only(PANELS),
        cmd("settings", "Preferences", Icon::Config, "Open settings for navigation, the viewport and more")
            .both()
            .run(|_| AppAction::ShowPreferences)
            .app_only("It opens the Preferences window"),
        cmd("mouse_buttons", "Mouse buttons", Icon::Gear, "Choose which program's mouse buttons to use: Fusion, SolidWorks, Onshape and others")
            .both()
            .run(|_| AppAction::ShowMouseButtons)
            .app_only("It opens the Preferences window"),
        // Files.
        cmd("new_part", "New part", Icon::Glyph("new"), "Start a new, empty part")
            .both()
            .key(Scope::App, ctrl, Key::N)
            .run(|_| AppAction::NewPart)
.agents(Agents::Mcp, "In place of the open part. One with changes that are not saved keeps its tab.", Vec::new).undo(Undo::Replaces),
        cmd("open", "Open", Icon::Glyph("open"), "Open a part, drawing or assembly; a drawing opens its part too")
            .both()
            .key(Scope::App, ctrl, Key::O)
            .run(|_| AppAction::Open(None))
            .agents(
                Agents::Mcp,
                "A part file opens in place of the current part. A drawing file opens in place of an open drawing, \
                 with its part when the reference finds it, and becomes the active document. An assembly opens \
                 beside the part and becomes active.",
                app::open_params,
            )
.undo(Undo::Replaces),
        cmd("preview_import", "Preview import", Icon::Import, "Read a STEP, IGES or mesh file before importing it")
            .agents(Agents::Mcp, "Reads the source without changing the part.", crate::import::preview_params),
        cmd("import_step", "Import STEP", Icon::Import, "Import the bodies of a STEP file")
            .run(|_| AppAction::ImportStep(None))
            .when(|s| !s.doc.proof_pending())
            .agents(Agents::Mcp, "Review with preview_import first. A body whose faces do not meet exactly opens as it is and says how far apart they are. The unchanged source is saved with the part.", crate::import::params)
            .undo(Undo::Step),
        cmd("import_iges", "Import IGES", Icon::Import, "Import the bodies of an IGES file")
            .run(|_| AppAction::ImportIges(None))
            .outside_sketch()
            .when(|s| !s.doc.proof_pending() && !cfg!(target_arch = "wasm32"))
            .hint(import_on_desktop)
            .agents(Agents::Mcp, "Review with preview_import using format iges first. The unchanged source is saved with the part.", crate::import::params)
            .undo(Undo::Step),
        cmd("import_mesh", "Import mesh solid", Icon::Import, "Import a closed STL or OBJ mesh as a solid in millimetres")
            .run(|_| AppAction::ImportMesh(None))
            .outside_sketch()
            .when(|s| !s.doc.proof_pending() && !cfg!(target_arch = "wasm32"))
            .hint(import_on_desktop)
            .agents(Agents::Mcp, "Review with preview_import using format mesh first. One closed solid, up to 200,000 triangles, coordinates in millimetres.", crate::import::params)
            .undo(Undo::Step),
        cmd("import_scan", "Import scan reference", Icon::Import, "Import an STL or OBJ scan as reference data in millimetres")
            .run(|_| AppAction::ImportScan(None)).outside_sketch()
            .shown(|s| crate::scan::part_active(s) && !cfg!(target_arch = "wasm32")).when(crate::scan::can_import)
            .app_only("It opens the file picker and scan review in the window before acceptance")
            .undo(Undo::Step),
        cmd("fit_scan", "Fit scan to part", Icon::Import, "Fit a scan and review both sampled deviation maps")
            .run(|_| AppAction::FitScan).outside_sketch()
            .shown(|s| crate::scan::part_active(s) && !cfg!(target_arch = "wasm32"))
            .app_only("It opens the scan workspace to review both deviation maps before accepting the fitted part")
            .when(crate::scan::can_fit).undo(Undo::Step),
        cmd("import_report", "Import report", Icon::Import, "List every imported file: what it opened as, and why")
            .run(|_| AppAction::ShowImportReport)
            .both()
            .app_only("It opens a window listing each imported file, what it opened as and why"),
        cmd("scan_workspace", "Scan workspace", Icon::Import, "Show the scan reference and its deviation maps")
            .run(|_| AppAction::ShowScan).outside_sketch().shown(crate::scan::part_active)
            .app_only("It shows the scan reference and deviation maps in the viewport")
            .when(|s| crate::scan::part_active(s) && crate::scan::selected(&s.doc).is_some()),
        cmd("replace_import", "Replace imported file", Icon::Import, "Replace the file behind an imported feature after reviewing it")
            .run(|s| AppAction::ReplaceImport { feature: selected_import(s).unwrap_or_default(), path: None })
            .outside_sketch()
            .when(|s| !s.doc.proof_pending() && !cfg!(target_arch = "wasm32") && selected_import(s).is_some())
            .shown(|s| selected_import(s).is_some())
            .agents(Agents::Mcp, "Review with preview_import and feature first. Keeps the feature identity; changed source references require repair. Undo restores the old source and references.", crate::import::params)
            .undo(Undo::Step),
        cmd("make_exact", "Make exact", Icon::Import, "Work out an imported body exactly, where its file allows it")
            .run(|s| AppAction::MakeExact(selected_import(s).unwrap_or_default()))
            .outside_sketch()
            .when(|s| !s.doc.proof_pending() && selected_import(s).is_some_and(|id| crate::import::exact_command(&s.doc, id).is_ok()))
            .shown(|s| selected_import(s).is_some_and(|id| crate::import::exact_command(&s.doc, id).is_ok()))
            .agents(Agents::Mcp, "An imported body opens as its file has it, and can be weighed, drawn, edited and exported like that. This asks for more work to know it exactly. A body that cannot be exact is refused, says so and stays as it was.", crate::import::exact_params)
            .undo(Undo::Step),
        cmd(
            "import_step_assembly",
            "Import STEP assembly",
            Icon::Import,
            "Open a STEP file that holds an assembly, with a part file for each distinct part",
        )
        .run(|_| AppAction::ImportStep(None))
        .when(|_| !cfg!(target_arch = "wasm32"))
        .agents(
            Agents::Mcp,
            "Writes the assembly, its sub-assemblies and one part file for each distinct part, then opens the \
             assembly. Names, part numbers, colours and placements come from the file; the reply names any part \
             that could not be read and any mirrored copy. Components have no mates. A file of one part is \
             refused: use preview_import and import_step.",
            crate::step_assembly::params,
        )
        .undo(Undo::Replaces),
        cmd(
            "import_scene",
            "Import scene",
            Icon::Import,
            "Open an OpenUSD, glTF, URDF, OBJ or STL file as an assembly of its meshes and solids",
        )
        .run(|_| AppAction::ImportScene(None))
        .both()
        .when(|_| !cfg!(target_arch = "wasm32"))
        .agents(
            Agents::Mcp,
            "Writes the assembly, its sub-assemblies, its mesh reference bodies and a part for each USD \
             solid, then opens the assembly. The tree, names, units, up axis, transforms, colours and joints \
             come from the file; the result's import record says what each came from and what was left out. \
             Joints are read and not turned into mates. \
             Measure, mass and mates refuse a mesh until assembly_parts turns it into a part with to_solid.",
            crate::scene_import::params,
        )
        .undo(Undo::Replaces),
        cmd("save", "Save", Icon::Glyph("save"), "Save the part")
            .key(Scope::Part, ctrl, Key::S)
            .run(|_| AppAction::Save)
            .agents(Agents::Mcp, "Saves the part to the file.", tools::part_path_params),
        cmd("save_as", "Save as", Icon::Glyph("save"), "Save the part under a new name")
            .key(Scope::Part, ctrl_shift, Key::S)
            .run(|_| AppAction::SaveAs(None))
.agents(Agents::Mcp, "Saves the part to the file, as save does.", tools::part_path_params),
        cmd("export_step", "Export STEP", Icon::Save, "Export the part as STEP AP242, with its deviation report")
            .run(|_| AppAction::Export { format: ExportFormat::Step, path: None })
            .when(can_export)
.agents(Agents::Mcp, "The result carries the deviation report.", app::step_path_params),
        cmd("export_iges", "Export IGES", Icon::Save, "Export the part as IGES 5.3, with its deviation report")
            .run(|_| AppAction::Export { format: ExportFormat::Iges, path: None })
            .when(can_export)
            .agents(Agents::Mcp, "The result carries the deviation report. Unsupported definitions are refused.", app::iges_path_params),
        cmd("export_stl", "Export STL", Icon::Save, "Export the part's mesh as binary STL at the export tolerance")
            .run(|_| AppAction::Export { format: ExportFormat::Stl, path: None })
            .when(can_export)
.agents(Agents::Mcp, "The result carries the mesh report.", app::stl_path_params),
        cmd("export_3mf", "Export 3MF", Icon::Save, "Export the part's mesh as 3MF at the export tolerance")
            .run(|_| AppAction::Export { format: ExportFormat::ThreeMf, path: None })
            .when(can_export)
.agents(Agents::Mcp, "The result carries the mesh report.", app::three_mf_path_params),
        cmd("export_obj", "Export OBJ", Icon::Save, "Export the part's mesh as OBJ at the export tolerance")
            .run(|_| AppAction::Export { format: ExportFormat::Obj, path: None })
            .when(can_export)
.agents(Agents::Mcp, "The result carries the mesh report.", app::obj_path_params),
        cmd("export_stand_in", "Export mass stand-in", Icon::Save, "Export the field's mass stand-in as STEP, not its boundary")
            .run(|_| AppAction::Export { format: ExportFormat::StandIn, path: None })
            .when(|s| can_export(s) && s.doc.model().active_field().is_some())
            .hint(|s| s.doc.model().active_field().is_none().then(|| "A mass stand-in needs a lattice or gyroid".into()))
            .agents(
                Agents::Mcp,
                "A massless surface envelope of the field's source region and unit-density proxy solids whose \
                 proven moments lie inside the field's. The result carries the moment report.",
                app::step_path_params,
            ),
        cmd("give_feedback", "Give feedback", Icon::Chat, "Tell the SolidDraft team what works and what does not")
            .both()
            .run(|_| AppAction::GiveFeedback)
            .shown(|_| cfg!(target_arch = "wasm32"))
            .app_only("It opens the page's feedback form"),
        cmd("quit", "Quit", Icon::Close, "Quit SolidDraft")
            .both()
            .key(Scope::App, ctrl, Key::Q)
            .run(|_| AppAction::Quit)
            // A browser tab closes itself.
            .shown(|_| !cfg!(target_arch = "wasm32"))
            .app_only("It closes the window"),
        // Context commands share the registry and existing document actions.
        cmd("edit_sketch", "Edit sketch", Icon::Sketch, "Edit the sketch used by the selected feature")
            .run(|s| AppAction::EditSketch(s.selected_sketch().expect("enabled with a source sketch")))
            .when(|s| s.selected_sketch().is_some())
            .hint(|s| s.selected_sketch().is_none().then(|| "This feature has no source sketch".into()))
            .outside_sketch().app_only(EDITOR),
        cmd("hide_body", "Hide body", Icon::Eye, "Show or hide the solid body")
            .run(|s| AppAction::SetBodyVisible(!crate::tree_visibility::active_body_shown(&s.doc)))
            .when(|s| s.doc.display_body().is_some())
            .label_now(|s| Some(if crate::tree_visibility::active_body_shown(&s.doc) { "Hide body" } else { "Show body" }.into()))
            .outside_sketch().app_only(LOOK),
        cmd("show_or_hide", "Show or hide", Icon::Eye, "Show or hide the selected plane or sketch")
            .run(|s| {
                let item = crate::tree_visibility::selected_item(s).expect("enabled with a plane or a sketch");
                AppAction::SetShown(item, crate::tree_visibility::stays_shown(s) == Some(false))
            })
            .when(|s| crate::tree_visibility::selected_item(s).is_some())
            .label_now(|s| {
                let what = if s.doc.plane_item(s.doc.selection?).is_some() { "plane" } else { "sketch" };
                Some(format!("{} {what}", if crate::tree_visibility::stays_shown(s)? { "Hide" } else { "Show" }))
            })
            .hint(|s| crate::tree_visibility::selected_item(s).is_none().then(|| "Select a plane or a sketch first".into()))
            .outside_sketch().app_only(LOOK),
        cmd("rename_body", "Rename body", Icon::Text, "Set the selected body's name in the tree")
            .run(|_| AppAction::Body(crate::app::BodyAction::RenameBody))
            .when(|s| s.doc.selection == Some(Selection::Body) && s.doc.display_body().is_some())
            .outside_sketch().app_only(PANEL),
        cmd("show_all_bodies", "Show all bodies", Icon::Eye, "Show every solid body in the part")
            .run(|_| AppAction::ShowAllBodies)
            .when(|s| !s.doc.display_bodies().is_empty())
            .outside_sketch().app_only(LOOK),
        cmd("show_dimensions", "Show all dimensions", Icon::SmartDim, "Select the body to show the dimensions that build it")
            .run(|_| AppAction::Select(Some(Selection::Body)))
            .when(|s| s.doc.display_body().is_some())
            .outside_sketch().app_only(LOOK),
        cmd("origin_axes", "Origin axes", Icon::Origin, "Show or hide the origin axes")
            .run(|s| {
                let mut display = s.viewport.references;
                display.always_show_origin_axes = !display.always_show_origin_axes;
                AppAction::SetReferenceDisplay(display)
            }).lit(|s| s.viewport.references.always_show_origin_axes).app_only(LOOK),
        cmd("grid", "Grid", Icon::Rectangle, "Show or hide the grid, the scene's grid included")
            .run(|s| {
                let mut display = s.viewport.references;
                display.show_grid = !display.show_grid;
                AppAction::SetReferenceDisplay(display)
            }).lit(|s| s.viewport.references.show_grid).app_only(LOOK),
        cmd("floor", "Floor", Icon::Plane, "Show or hide the floor: the shadow the part casts on the ground")
            .run(|s| {
                let mut display = s.viewport.references;
                display.show_floor = !display.show_floor;
                AppAction::SetReferenceDisplay(display)
            }).lit(|s| s.viewport.references.show_floor).app_only(LOOK),
        cmd("origin_planes", "Origin planes", Icon::Plane, "Show or hide the origin planes")
            .run(|s| {
                let mut display = s.viewport.references;
                // It turns off what shows, or on what does not, so asking for them on a
                // part with a body keeps them.
                display.show_origin_planes = !crate::tree_visibility::origin_planes_shown(s);
                display.keep_origin_planes |= display.show_origin_planes && !s.doc.display_bodies().is_empty();
                AppAction::SetReferenceDisplay(display)
            }).lit(crate::tree_visibility::origin_planes_shown).app_only(LOOK),
        cmd("sketch_vertical", "Make vertical", Icon::Relation, "Select one line or two points")
            .run(|s| AppAction::SketchRelationSet(menu_relation(s, "Vertical").expect("enabled with an applicable relation")))
            .when(|s| menu_relation(s, "Vertical").is_some())
            .hint(|s| menu_relation(s, "Vertical").is_none().then(|| "Select one line or two points; an existing relation is already applied".into()))
            .app_only(SKETCHER),
        cmd("sketch_horizontal", "Make horizontal", Icon::Relation, "Select one line or two points")
            .run(|s| AppAction::SketchRelationSet(menu_relation(s, "Horizontal").expect("enabled with an applicable relation")))
            .when(|s| menu_relation(s, "Horizontal").is_some())
            .hint(|s| menu_relation(s, "Horizontal").is_none().then(|| "Select one line or two points; an existing relation is already applied".into()))
            .app_only(SKETCHER),
        cmd("sketch_fix", "Fix", Icon::Relation, "Select one point or entity other than the origin")
            .run(|s| AppAction::SketchRelationSet(menu_relation(s, "Fix").expect("enabled with an applicable relation")))
            .when(|s| menu_relation(s, "Fix").is_some())
            .hint(|s| menu_relation(s, "Fix").is_none().then(|| "Select one point or entity other than the origin; an existing relation is already applied".into()))
            .app_only(SKETCHER),
        cmd("convert_entities", "Use in a sketch", Icon::Sketch, "On a flat face, sketch on it with its edges projected. Otherwise choose a plane, then pick what to project")
            .in_menu()
            .outside_sketch()
            .run(|_| AppAction::UseInSketch)
            .when(|s| {
                matches!(s.doc.selection, Some(crate::document::Selection::Face(_) | crate::document::Selection::Edge(_)))
            })
            .app_only(PICKED_SKETCH),
        cmd("isolate", "Isolate", Icon::Fit, "Show only this body and hide the others")
            .label_now(|s| crate::tree_visibility::isolated(&s.doc).then(|| "Show all bodies".into()))
            .in_menu()
            .outside_sketch()
            .run(|s| {
                if crate::tree_visibility::isolated(&s.doc) {
                    AppAction::ShowAllBodies
                } else {
                    AppAction::IsolateBody
                }
            })
            .shown(|s| s.doc.display_bodies().len() > 1)
            .when(|s| s.doc.display_bodies().len() > 1)
            .app_only(LOOK),
        cmd("appearance", "Appearance", Icon::Display, "Set colour and transparency for the part, body or face")
            .in_menu()
            .outside_sketch()
            .run(|_| AppAction::ShowAppearance)
            .when(|s| s.doc.display_body().is_some() && s.editor.is_none() && !s.in_sketch())
            .app_only("It opens the appearance panel; agents change an appearance with document_command and SetAppearance"),
        cmd("body_appearance", "Body appearance", Icon::Display, "Set colour and transparency for the body")
            .in_menu()
            .outside_sketch()
            .run(|_| AppAction::ShowBodyAppearance)
            .when(|s| s.doc.display_body().is_some() && s.editor.is_none() && !s.in_sketch())
            .app_only("Body appearance"),
        // Features in the tree.
        cmd("edit_feature", "Edit feature", Icon::Props, "Edit the selected feature or sketch")
            .label_now(|s| selected_feature_is(s, |f| f.is_sketch()).then(|| "Edit sketch".into()))
            .run(|s| {
                let id = s.selected_feature().expect("enabled with a selected feature");
                if selected_feature_is(s, |f| f.is_sketch()) {
                    AppAction::EditSketch(id)
                } else {
                    AppAction::Editor(crate::app::EditorAction::EditFeature(id))
                }
            })
            .when(|s| s.selected_feature().is_some())
            .app_only("It opens the feature's PropertyManager; agents and scripts change a feature with edit_extrude, edit_revolve, edit_sweep, edit_cut, edit_fillet, edit_chamfer and edit_dimension"),
        cmd("repair_feature", "Repair references…", Icon::Repair, "Repair the selected feature's references")
            .run(|s| AppAction::Body(crate::app::BodyAction::StartRepair(s.selected_feature().expect("enabled with a selected feature"))))
            .outside_sketch()
            .when(|s| selected_feature_is(s, |f| matches!(f.status, crate::document::FeatureStatus::NeedsRepair(_))))
            .shown(|s| selected_feature_is(s, |f| matches!(f.status, crate::document::FeatureStatus::NeedsRepair(_))))
            .app_only(EDITOR),
        cmd("delink", "Delink", Icon::Sketch, "Keep the selected sketch as it is and stop following the other parts of the assembly")
            .run(|s| AppAction::Command(Command::Delink { sketch: crate::in_context::links::selected_sketch(s), component: None }))
            .outside_sketch()
            .when(|s| crate::in_context::links::selected_sketch(s).is_some())
            .shown(|s| crate::in_context::links::selected_sketch(s).is_some())
            .app_only("In-context references are made and cut while a part is edited inside the assembly's window")
            .undo(Undo::Step),
        cmd("rollback_here", "Roll back to here", Icon::Rollback, "Build the part through the selected feature")
            .run(|s| {
                let id = s.selected_feature().expect("enabled with a selected feature");
                let index = s.doc.features.iter().position(|f| f.id == id).expect("the selected feature exists");
                AppAction::Command(Command::Rollback(Some(index + 1)))
            })
            .outside_sketch()
            .when(|s| s.selected_feature().is_some())
            .app_only("It uses the feature selected in the window")
.undo(Undo::Step),
        cmd("rename", "Rename", Icon::Props, "Rename the selected feature")
            .key(Scope::Part, none, Key::F2)
            .run(|_| AppAction::RenameSelected)
            .agents(Agents::Mcp, "References to the feature's faces keep working.", tools::rename_params)
.undo(Undo::Step),
        cmd("rename_plane", "Rename plane", Icon::Plane, "Rename a reference plane").agents(
            Agents::Mcp,
            "Sketches keep their datum identity when its display name changes.",
            tools::rename_plane_params,
        )
.undo(Undo::Step),
        cmd("set_value", "Set value", Icon::Props, "Create or change a named value").agents(
            Agents::Verb, "Values drive bound dimensions; cycles and incompatible units are refused.", tools::set_value_params,
        ).undo(Undo::Step),
        cmd("drive", "Drive input", Icon::Props, "Drive a dimension or extrusion depth with an expression").agents(
            Agents::Verb, "Choose a sketch dimension or an extrusion depth.", tools::drive_params,
        ).undo(Undo::Step),
        cmd("rename_value", "Rename value", Icon::Props, "Rename a value and its references").agents(
            Agents::Verb, "Expressions keep their references when a value is renamed.", tools::rename_value_params,
        ).undo(Undo::Step),
        cmd("edit_dimension", "Edit dimension", Icon::Props, "Change a dimension of a sketch").agents(
            Agents::Mcp,
            "The sketch solves again and everything after it rebuilds.",
            tools::edit_dimension_params,
        )
.undo(Undo::Step),
        cmd(
            "suppress",
            "Suppress",
            Icon::Suppress,
            "Suppress a feature, so the part rebuilds without it, or restore it",
        )
        .run(|s| {
            let id = s.selected_feature().expect("enabled with a selected feature");
            let suppressed = selected_feature_is(s, |f| f.suppressed);
            AppAction::Command(Command::Suppress { id, suppressed: !suppressed })
        })
        .when(|s| s.selected_feature().is_some())
        .label_now(|s| Some(if selected_feature_is(s, |f| f.suppressed) { "Unsuppress" } else { "Suppress" }.into()))
        .hint(|s| s.selected_feature().is_none().then(|| "Select a feature first".into()))
        .agents(Agents::Verb, "", tools::suppress_params)
.undo(Undo::Step),
        cmd(
            "delete_feature",
            "Delete feature",
            Icon::Close,
            "Remove a feature from the tree, with the sketch it consumes",
        )
        .run(|s| AppAction::Command(Command::DeleteFeature(s.selected_feature().expect("enabled with a selection"))))
        .when(|s| s.selected_feature().is_some())
        .hint(|s| s.selected_feature().is_none().then(|| "Select a feature first".into()))
        .agents(Agents::Verb, "", tools::delete_feature_params)
.undo(Undo::Step),
        cmd(
            "delete",
            "Delete",
            Icon::Close,
            "Delete the selected feature, or the selected sketch entities in a sketch",
        )
        .key(Scope::Part, none, Key::Delete)
        .key(Scope::Part, none, Key::Backspace)
        .run(|_| AppAction::DeleteSelection)
            .app_only("It deletes what is selected in the viewport or the sketch; agents and scripts name the feature with delete_feature"),
        cmd("edit_extrude", "Edit extrude", Icon::Extrude, "Change an extrude's depth or direction").agents(
            Agents::Verb,
            "Everything after it rebuilds.",
            tools::edit_extrude_params,
        )
.undo(Undo::Step),
        cmd("edit_cut", "Edit cut", Icon::Cut, "Change a cut's end condition").agents(
            Agents::Verb,
            "Everything after it rebuilds.",
            tools::edit_cut_params,
        )
.undo(Undo::Step),
        cmd("edit_fillet", "Edit fillet", Icon::Fillet, "Change a fillet's radius").agents(
            Agents::Verb,
            "",
            tools::edit_fillet_params,
        )
.undo(Undo::Step),
        cmd("edit_chamfer", "Edit chamfer", Icon::Chamfer, "Change a chamfer's distance").agents(
            Agents::Verb,
            "",
            tools::edit_chamfer_params,
        )
        .undo(Undo::Step),
        cmd("edit_hole", "Edit hole", Icon::Hole, "Change a hole's diameter, depth and countersink").agents(
            Agents::Verb,
            "Everything after it rebuilds.",
            tools::edit_hole_params,
        )
        .undo(Undo::Step),
        cmd("edit_pattern", "Edit pattern", Icon::LinearPattern, "Change a pattern's copies and spacing or angle")
            .agents(Agents::Verb, "Everything after it rebuilds.", tools::edit_pattern_params)
            .undo(Undo::Step),
        cmd("edit_mirror", "Edit mirror", Icon::Mirror, "Change what a mirror copies or whether it keeps the original").agents(
            Agents::Verb,
            "",
            tools::edit_mirror_params,
        )
        .undo(Undo::Step),
        cmd("edit_shell", "Edit shell", Icon::Shell, "Change a shell's wall thickness")
            .agents(Agents::Verb, "The openings are retained; everything after it rebuilds.", tools::edit_shell_params)
            .undo(Undo::Step),
        cmd("edit_draft", "Edit draft", Icon::Draft, "Change a draft's angle or pull direction").agents(
            Agents::Verb,
            "Everything after it rebuilds.",
            tools::edit_draft_params,
        )
        .undo(Undo::Step),
        cmd("roll_to_end", "Roll to end", Icon::Rollback, "Move the rollback bar to the end of the tree")
            .run(|_| AppAction::Command(Command::Rollback(None)))
            .when(|s| s.doc.rollback.is_some())
.agents(Agents::Mcp, "The undoable form of rollback to the end.", Vec::new).undo(Undo::Step),
        // Keys that do what the moment needs.
        cmd(
            "cancel",
            "Cancel",
            Icon::Close,
            "Cancel a typed value, a drag, the open feature or the sketch tool, or clear the selection",
        )
        .key(Scope::Part, none, Key::Escape)
        .run(|s| {
            if s.sketch.as_ref().is_some_and(|s|s.link_values.is_some()) {
                AppAction::SketchValues(crate::sketch_values::Action::Cancel)
            } else if s.sketch.as_ref().is_some_and(|s| s.relations_open) {
                AppAction::SketchRelations(false)
            } else if s.dimension_edit.is_some() {
                // Escape takes the keyboard from a text field before the shortcuts run.
                AppAction::Dimension(crate::dimension_edit::DimensionAction::Cancel)
            } else if s.drawing.new.is_some() {
                AppAction::Drawing(DrawingAction::CancelNewDrawing)
            } else if editing(s, |p| matches!(p, EditorParams::Form(_))) {
                // Escape never closes a freeform shape: its Cancel button does.
                AppAction::Editor(crate::app::EditorAction::FormEscape)
            } else if s.editor.is_some() {
                AppAction::Editor(crate::app::EditorAction::Cancel)
            } else if s.sketch.as_ref().is_some_and(|k| k.tool_in_progress()) {
                // Escape drops the tool and what it started, then the selection. It never
                // leaves the sketch: Close sketch does, or Enter.
                AppAction::SketchTool(Tool::Select)
            } else if s.sketch.as_ref().is_some_and(|s| s.diagnostics.is_some()) {
                AppAction::SketchDiagnostics(false)
            } else if s.in_sketch() {
                AppAction::SketchEscape
            } else if s.drag_preview.is_some() {
                AppAction::DragDimension(DragStep::Cancel)
            } else {
                AppAction::Select(None)
            }
        })
            .app_only(EDITOR),
        cmd("confirm", "OK", Icon::Check, "Apply the open feature or new drawing, or leave the sketch")
            .key(Scope::Part, none, Key::Enter)
            .run(|s| {
                if s.drawing.new.is_some() {
                    AppAction::Drawing(DrawingAction::CreateDrawing)
                } else if s.editor.is_some() {
                    AppAction::Editor(crate::app::EditorAction::Commit)
                } else if s.sketch.as_ref().is_some_and(|s| s.tool.spline_mode().is_some() && !s.pending.is_empty()) {
                    AppAction::FinishSpline
                } else {
                    AppAction::ExitSketch
                }
            })
            .when(|s| s.drawing.new.is_some() || s.editor.is_some() || (s.in_sketch() && s.sketch.as_ref().is_some_and(|s|s.link_values.is_none())))
            .app_only(EDITOR),
        // Help.
        cmd("command_palette", "Command palette", Icon::Search, "Search the commands and run one")
            .both()
            .key(Scope::App, ctrl_shift, Key::P)
            .run(|_| AppAction::TogglePalette)
            .app_only(WINDOW),
        cmd("shortcut_menu", "Shortcut menu", Icon::Search, "Open the current workspace's shortcuts at the pointer")
            .both()
            .key(Scope::App, none, Key::S)
            .when(|s| s.start.is_none() && s.shortcut_menu_editor.is_none())
            .run(|_| AppAction::ToggleShortcutMenu)
            .app_only(WINDOW),
        cmd("shortcuts", "Keyboard shortcuts", Icon::Config, "List the keyboard shortcuts")
            .key(Scope::Model, none, Key::Questionmark)
            .run(|_| AppAction::ShowShortcuts)
            .app_only(WINDOW),
        cmd(
            "file_locations",
            "File locations",
            Icon::Open,
            "Where libraries, templates, sheet formats, styles and moved references are found",
        )
        .both()
        .run(|_| AppAction::ShowFileLocations(None))
            .app_only("It opens the File locations page; `soliddraft locations` lists and edits them without a window"),
        cmd("about", "About SolidDraft", Icon::Config, "The version and build information")
            .both()
            .run(|_| AppAction::ShowAbout)
            .app_only(WINDOW),
    ]
    .into_iter()
    .chain(assembly_registry::registry())
    .chain(drawing_registry())
    .chain(crate::measure::registry::commands())
    .chain(crate::grid::registry::commands())
    .chain(crate::mates::registry::commands())
    .chain(crate::interference::registry::commands())
    .chain(crate::pmi::registry::commands())
    .chain(crate::subassembly::registry::commands())
    .chain(crate::configurations::registry::commands())
    .chain(crate::assembly_files::registry::commands())
    .chain(crate::renders::registry::commands())
    .chain(crate::sheet_metal::registry::commands())
    .chain(crate::shaft_thread::commands())
    .chain(crate::plastic::registry::commands())
    .chain(crate::assembly_report::registry::commands())
    .chain(crate::script::registry::commands())
    .chain(crate::part_ops::registry::commands())
    .chain(crate::assembly_cuts::registry::commands())
    .chain(crate::timeline::registry::commands())
    // Last, so its tile does not fold away one that was there before.
    .chain(crate::generators::registry::commands())
    .chain(crate::screws::registry::commands())
    .chain(crate::form::registry::commands())
    .collect()
}

/// The drawing workspace's commands.
fn drawing_registry() -> Vec<CommandSpec> {
    use DrawingTab::{Annotate, Assistant, Sheet, View, Views};
    use Rank::{Core, Often, Rare, Sometimes};
    let none = Modifiers::NONE;
    let ctrl = Modifiers::COMMAND;
    let cmd = |id, label, icon, doc| CommandSpec::new(id, label, icon, doc).drawing();
    vec![
        // Views.
        cmd(
            "drawing_standard_views",
            "Standard views",
            Icon::Views,
            "Place a Front base view; fold the others off it with Projected",
        )
        .on(Views, "Standard", Core)
        .run(|_| AppAction::Drawing(DrawingAction::SetTool(DrawingTool::PlaceView(PlaceKind::Standard(
            soliddraft_kernel_api::drawing::StandardView::Front,
        )))))
            .app_only(CANVAS),
        drawing_tool!(
            "drawing_model_view", "Model view", Icon::Display, "Place a view of the model in a standard orientation",
            DrawingTool::PlaceView(PlaceKind::Standard(_)) =>
                DrawingTool::PlaceView(PlaceKind::Standard(soliddraft_kernel_api::drawing::StandardView::Isometric))
        )
        .on(Views, "Standard", Core)
            .app_only(CANVAS),
        cmd("drawing_projected", "Projected view", Icon::OnPlane, "Fold a view off the selected view in one of eight directions")
            .tile("Projected")
            .on(Views, "Derived", Core)
            .run(|s| {
                let parent = sheet_view(s).map(|v| v.id).expect("enabled with a selected view");
                AppAction::Drawing(DrawingAction::SetTool(DrawingTool::PlaceView(PlaceKind::Projected { parent })))
            })
            .when(|s| sheet_view(s).is_some())
            .lit(|s| drawing_tool_is(s, |t| matches!(t, DrawingTool::PlaceView(PlaceKind::Projected { .. }))))
            .hint(|s| sheet_view(s).is_none().then(|| "Select a view first, then fold a new view off it".into()))
            .agents(
                Agents::Mcp,
                "Folds a new view off a view on one of eight sides, at its scale: in line with it on a square side, a \
                 pictorial view at a free place on a diagonal one. A part drawing needs the drawing's part open; an \
                 assembly drawing draws every part from its kernel.",
                app::projected_params,
            )
            .undo(Undo::Step),
        drawing_tool!(
            "drawing_section", "Section", Icon::Section,
            "Draw a cutting line on a view, pick the direction, place the section",
            DrawingTool::Section { replace: None } => DrawingTool::Section { replace: None }
        )
        .on(Views, "Derived", Core)
.agents(
            Agents::Mcp,
            "A cutting line through a model point across the view, horizontal or vertical on the sheet. The section \
             is placed in line with the view on the side the sheet's projection angle puts it, with the drawing's \
             next letter. A part drawing needs the drawing's part open; an assembly drawing cuts every part with its kernel.",
            app::section_params,
        )
        .undo(Undo::Step),
        drawing_tool!(
            "drawing_detail", "Detail", Icon::Search, "Circle or profile a region of a view and place it magnified",
            DrawingTool::Detail => DrawingTool::Detail
        )
        .on(Views, "Derived", Core)
        .agents(
            Agents::Mcp,
            "Magnifies the region of a view inside a circle round a model point, with the drawing's next letter, \
             placed at a free place near the view. A part drawing needs the drawing's part open; an assembly drawing \
             draws every part from its kernel.",
            app::detail_params,
        )
        .undo(Undo::Step),
        drawing_tool!(
            "drawing_flat_pattern", "Flat pattern", Icon::BaseFlange, "Unfold a sheet metal part on the sheet",
            DrawingTool::PlaceView(PlaceKind::FlatPattern) => DrawingTool::PlaceView(PlaceKind::FlatPattern)
        )
        .on(Views, "Derived", Sometimes)
        .when(can_unfold)
        .hint(|s| (!can_unfold(s)).then(|| "Needs a sheet metal part: a base flange".into()))
        .agents(
            Agents::Mcp,
            "A view of a sheet metal part unfolded: its outline, holes and bend lines with a note on each bend, \
             placed at a free place on the shown sheet, with a bend table when asked. It follows the part. A part \
             drawing needs the drawing's part open.",
            app::flat_pattern_params,
        )
        .undo(Undo::Steps),
        drawing_tool!(
            "drawing_auxiliary", "Auxiliary view", Icon::Plane, "Pick an edge; the view unfolds square to it",
            DrawingTool::Auxiliary => DrawingTool::Auxiliary
        )
        .tile("Auxiliary")
        .on(Views, "Derived", Often)
            .app_only(CANVAS),
        drawing_tool!(
            "drawing_broken_out", "Broken-out section", Icon::Cut, "Cut away a circle of a view to a depth and hatch the cut",
            DrawingTool::BrokenOut => DrawingTool::BrokenOut
        )
        .tile("Broken-out")
        .on(Views, "Derived", Often)
            .app_only(CANVAS),
        drawing_tool!(
            "drawing_crop", "Crop view", Icon::Rectangle, "Keep only a rectangle of a view",
            DrawingTool::Crop => DrawingTool::Crop
        )
        .tile("Crop")
        .on(Views, "Derived", Sometimes)
        .run(|s| match sheet_view(s).filter(|v| v.crop.is_some()) {
            Some(v) => AppAction::Drawing(DrawingAction::Command(DrawingCommand::SetViewCrop { view: v.id, crop: None })),
            None => AppAction::Drawing(DrawingAction::SetTool(DrawingTool::Crop)),
        })
        .label_now(|s| sheet_view(s).is_some_and(|v| v.crop.is_some()).then(|| "Remove crop".to_owned()))
        .labels(&["Remove crop"])
        .hint(|s| {
            sheet_view(s).is_some_and(|v| v.crop.is_some()).then(|| "Show the whole of the selected view again".into())
        })
.agents(Agents::Mcp, "", app::crop_params).undo(Undo::Step),
        cmd("drawing_align", "Align", Icon::Relation, "Restore the selected view's alignment with its parent")
            .on(Views, "Arrange", Sometimes)
            .run(|s| {
                let view = sheet_view(s).map(|v| v.id).expect("enabled with a selected view");
                AppAction::Drawing(DrawingAction::Command(DrawingCommand::Align { view }))
            })
            .when(|s| sheet_view(s).is_some_and(|v| v.parent().is_some() && v.alignment.is_none()))
.agents(Agents::Mcp, "A view is named as model_summary lists it under drawing.", app::view_params).undo(Undo::Step),
        cmd("drawing_break_alignment", "Break alignment", Icon::Construction, "Free the selected view from its parent")
            .on(Views, "Arrange", Rare)
            .run(|s| {
                let view = sheet_view(s).map(|v| v.id).expect("enabled with a selected view");
                AppAction::Drawing(DrawingAction::Command(DrawingCommand::BreakAlignment { view }))
            })
            .when(|s| sheet_view(s).is_some_and(|v| v.alignment.is_some()))
.agents(Agents::Mcp, "A view is named as model_summary lists it under drawing.", app::view_params).undo(Undo::Step),
        cmd("drawing_scale", "View scale", Icon::Measure, "Scale and display style are in the property panel")
            .tile("Scale")
            .on(Views, "Arrange", Core)
            .run(|s| {
                let view = sheet_view(s).map(|v| v.id).expect("enabled with a selected view");
                AppAction::Drawing(DrawingAction::Select(Some(DrawingSel::View(view))))
            })
            .when(|s| sheet_view(s).is_some())
            .app_only(PANEL),
        cmd("drawing_hidden_lines", "Hidden lines", Icon::Eye, "Show or remove the selected view's hidden lines (dashed)")
            .on(Views, "Display", Often)
            .run(|s| {
                let v = sheet_view(s).expect("enabled with a selected view");
                let hidden =
                    if v.display.hidden == HiddenLines::Visible { HiddenLines::Removed } else { HiddenLines::Visible };
                let display = ViewDisplay { hidden, ..v.display };
                AppAction::Drawing(DrawingAction::Command(DrawingCommand::SetViewDisplay { view: v.id, display }))
            })
            .when(|s| sheet_view(s).is_some())
            .lit(|s| sheet_view(s).is_some_and(|v| v.display.hidden == HiddenLines::Visible))
            .hint(|s| sheet_view(s).is_none().then(|| "Select a view first".into()))
.agents(Agents::Mcp, "", app::hidden_lines_params).undo(Undo::Step),
        cmd(
            "drawing_tangent_edges",
            "Tangent edges",
            Icon::Line,
            "Cycle the selected view's tangent edges: removed, phantom, visible",
        )
        .on(Views, "Display", Sometimes)
        .run(|s| {
            let v = sheet_view(s).expect("enabled with a selected view");
            let tangent = match v.display.tangent {
                TangentEdges::Removed => TangentEdges::Phantom,
                TangentEdges::Phantom => TangentEdges::Visible,
                TangentEdges::Visible => TangentEdges::Removed,
            };
            let display = ViewDisplay { tangent, ..v.display };
            AppAction::Drawing(DrawingAction::Command(DrawingCommand::SetViewDisplay { view: v.id, display }))
        })
        .when(|s| sheet_view(s).is_some())
        .label_now(|s| {
            sheet_view(s).map(|v| {
                match v.display.tangent {
                    TangentEdges::Removed => "Tangent: removed",
                    TangentEdges::Phantom => "Tangent: phantom",
                    TangentEdges::Visible => "Tangent: visible",
                }
                .to_owned()
            })
        })
        .labels(&["Tangent: removed", "Tangent: phantom", "Tangent: visible"])
        .hint(|s| sheet_view(s).is_none().then(|| "Select a view first".into()))
.agents(Agents::Mcp, "", app::tangent_edges_params).undo(Undo::Step),
        cmd("drawing_rebuild", "Rebuild", Icon::Rollback, "Bring the views to the part's current revision")
            .on(Views, "Model", Core)
            .key(Scope::Drawing, ctrl, Key::B)
            .key(Scope::Drawing, none, Key::U)
            .run(|_| AppAction::Drawing(DrawingAction::Rebuild))
            .lit(|s| session(s).is_some_and(|d| d.doc.is_stale() || matches!(d.link_state(), LinkState::Newer { .. })))
            .hint(|s| {
                session(s).map(|d| {
                    if d.link_state() == LinkState::Missing {
                        "The part was not found; repair the reference first".into()
                    } else if d.doc.is_stale() || matches!(d.link_state(), LinkState::Newer { .. }) {
                        "Newer version available: bring the views to the current part".into()
                    } else {
                        "The views are at the part's current revision; rebuild anyway".into()
                    }
                })
            })
.agents(Agents::Mcp, "Opens the drawing's part first when it is not the open part.", Vec::new).undo(Undo::Step),
        cmd(
            "drawing_replace_model",
            "Replace model",
            Icon::Open,
            "Point the drawing at a different part; the views re-project at the next Rebuild",
        )
        .on(Views, "Model", Rare)
        .run(|_| AppAction::Drawing(DrawingAction::ShowRepair { replace: true }))
.agents(Agents::Mcp, "The drawing must be saved first, so the reference has a folder to be relative to.", tools::part_path_params),
        cmd("drawing_auto_update", "Auto update", Icon::Eye, "Rebuild after every change of the open part")
            .on(Views, "Model", Sometimes)
            .run(|_| AppAction::Drawing(DrawingAction::ToggleAutomaticUpdate))
            .label_now(|s| {
                session(s).map(|d| {
                    if d.doc.drawing.settings.automatic_update { "Auto update on" } else { "Auto update off" }.to_owned()
                })
            })
            .labels(&["Auto update on", "Auto update off"])
.agents(Agents::Mcp, "Turning it on rebuilds a drawing older than its part.", app::auto_update_params).undo(Undo::Step),
        cmd("drawing_show_part", "Show part", Icon::Home, "Bring the part tab forward")
            .on(Views, "Model", Often)
            .on(View, "Documents", Core)
            .run(|_| AppAction::Drawing(DrawingAction::ShowPart))
.agents(Agents::Mcp, "Undo and redo then work on the part.", Vec::new),
        cmd("drawing_repair_reference", "Repair reference", Icon::Repair, "Find the part where it is now, or pick it by hand")
            .on(Views, "Model", Often)
            .run(|_| AppAction::Drawing(DrawingAction::ShowRepair { replace: false }))
            .shown(|s| session(s).is_some_and(|d| d.link_state() == LinkState::Missing))
.agents(Agents::Mcp, "The drawing must be saved first, so the reference has a folder to be relative to.", tools::part_path_params),
        cmd("drawing_explain", "Explain", Icon::Chat, "Ask the assistant to explain the selected annotation")
            .on(Views, "Assistant", Rare)
            .on(Annotate, "Assistant", Rare)
            .on(Assistant, "Chat", Often)
            .run(|_| AppAction::Ask("Explain the selected drawing annotation and its references.".into()))
            .app_only(CHAT),
        // Annotate.
        drawing_tool!(
            "drawing_smart_dimension", "Smart dimension", Icon::SmartDim,
            "Dimension an edge, circle, arc, two edges or two ends",
            DrawingTool::SmartDimension => DrawingTool::SmartDimension
        )
        .on(Annotate, "Dimension", Core)
        .key(Scope::Drawing, none, Key::D)
            .app_only(CANVAS),
        cmd("drawing_model_items", "Model items", Icon::Tree, "Import the part's own dimensions into the most appropriate views")
            .on(Annotate, "Dimension", Core)
            .run(|_| AppAction::Drawing(DrawingAction::ModelItems))
.agents(Agents::Mcp, "Into the views of the current sheet.", Vec::new).undo(Undo::Steps),
        drawing_tool!(
            "drawing_ordinate", "Ordinate dimensions", Icon::Line, "Distances from an origin, written at leaders",
            DrawingTool::DimensionSet(SetKind::Ordinate) => DrawingTool::DimensionSet(SetKind::Ordinate)
        )
        .tile("Ordinate")
        .on(Annotate, "Dimension", Often)
        .key(Scope::Drawing, none, Key::O)
            .app_only(CANVAS),
        drawing_tool!(
            "drawing_baseline", "Baseline dimensions", Icon::Line, "Stacked dimensions from an origin",
            DrawingTool::DimensionSet(SetKind::Baseline) => DrawingTool::DimensionSet(SetKind::Baseline)
        )
        .tile("Baseline")
        .on(Annotate, "Dimension", Sometimes)
            .app_only(CANVAS),
        drawing_tool!(
            "drawing_chain", "Chain dimensions", Icon::Relation, "Dimensions end to end along a line",
            DrawingTool::DimensionSet(SetKind::Chain) => DrawingTool::DimensionSet(SetKind::Chain)
        )
        .tile("Chain")
        .on(Annotate, "Dimension", Sometimes)
            .app_only(CANVAS),
        drawing_tool!(
            "drawing_note", "Note", Icon::Chat, "Text with an optional leader",
            DrawingTool::Note => DrawingTool::Note
        )
        .on(Annotate, "Notes", Core)
        .key(Scope::Drawing, none, Key::N)
            .app_only(CANVAS),
        drawing_tool!(
            "drawing_hole_callout", "Hole callout", Icon::Hole, "Read a hole: count, diameter, THRU or depth",
            DrawingTool::HoleCallout => DrawingTool::HoleCallout
        )
        .on(Annotate, "Notes", Core)
        .key(Scope::Drawing, none, Key::H)
            .app_only(CANVAS),
        CommandSpec::new(
            "drawing_balloon",
            "Balloon",
            Icon::Circle,
            "Number every part of the assembly the drawing shows that has no balloon yet",
        )
        .drawing()
        .on(Annotate, "Notes", Often)
        .when(crate::assembly_files::drawing::drawing_is_of_assembly)
        .hint(|s| {
            (!crate::assembly_files::drawing::drawing_is_of_assembly(s))
                .then(|| "Needs a drawing of an assembly: Assembly tab, Make drawing".into())
        })
        .run(|_| AppAction::Drawing(DrawingAction::Rebuild))
        .app_only("It rebuilds the drawing of the open assembly; assembly_make_drawing and drawing_rebuild do it for agents"),
        drawing_tool!(
            "drawing_revision_symbol", "Revision symbol", Icon::Rollback, "The revision in a triangle, at a changed place",
            DrawingTool::RevisionSymbol => DrawingTool::RevisionSymbol
        )
        .on(Annotate, "Notes", Rare)
            .app_only(CANVAS),
        drawing_tool!(
            "drawing_chamfer_dimension", "Chamfer dimension", Icon::Chamfer, "Dimension a chamfer in profile",
            DrawingTool::Chamfer => DrawingTool::Chamfer
        )
        .tile("Chamfer")
        .on(Annotate, "Notes", Sometimes)
        .app_only(CANVAS),
        drawing_tool!(
            "drawing_centre_mark", "Centre mark", Icon::Point, "Mark the centre of a circle seen face-on",
            DrawingTool::CentreMark => DrawingTool::CentreMark
        )
        .on(Annotate, "Centre", Core)
            .app_only(CANVAS),
        drawing_tool!(
            "drawing_centreline", "Centreline", Icon::Axis, "Draw a centreline between two parallel edges",
            DrawingTool::Centreline => DrawingTool::Centreline
        )
        .on(Annotate, "Centre", Core)
        .app_only(CANVAS),
        cmd(
            "drawing_auto_centre_marks",
            "Auto centre marks",
            Icon::Check,
            "Add centre marks to every circle of the selected view, or of the sheet",
        )
        .on(Annotate, "Centre", Often)
        .run(|_| AppAction::Drawing(DrawingAction::AutoCentreMarks))
.agents(Agents::Mcp, "", app::centre_marks_params).undo(Undo::Steps),
        drawing_tool!(
            "drawing_surface_finish", "Surface finish", Icon::Material, "ISO 1302 symbol: roughness, process, method, lay",
            DrawingTool::SurfaceFinish => DrawingTool::SurfaceFinish
        )
        .on(Annotate, "Symbols", Core)
            .app_only(CANVAS),
        drawing_tool!(
            "drawing_gdt", "GD&T frame", Icon::Rectangle, "A feature control frame: characteristic, tolerance zone, datums",
            DrawingTool::Gdt => DrawingTool::Gdt
        )
        .on(Annotate, "Symbols", Core)
            .app_only(CANVAS),
        drawing_tool!(
            "drawing_datum", "Datum", Icon::Plane, "A datum feature symbol on an edge",
            DrawingTool::Datum => DrawingTool::Datum
        )
        .on(Annotate, "Symbols", Core)
            .app_only(CANVAS),
        drawing_tool!(
            "drawing_weld", "Weld", Icon::Construction, "An arrow-side fillet weld symbol",
            DrawingTool::Weld => DrawingTool::Weld
        )
        .on(Annotate, "Symbols", Sometimes)
        .app_only(CANVAS),
        cmd(
            "drawing_revision_table",
            "Revision table",
            Icon::Tree,
            "The sheet's revisions: add a row, mark changes with revision symbols",
        )
        .on(Annotate, "Tables", Sometimes)
        .run(|_| AppAction::Drawing(DrawingAction::ShowForm(DrawingSel::Revisions)))
        .lit(|s| session(s).is_some_and(|d| d.selection == Some(DrawingSel::Revisions)) && s.properties_shown())
            .app_only(PANEL),
        drawing_tool!(
            "drawing_hole_table", "Hole table", Icon::Hole, "Tabulate the holes of a view",
            DrawingTool::HoleTable => DrawingTool::HoleTable
        )
        .on(Annotate, "Tables", Sometimes)
        .app_only(CANVAS),
        drawing_tool!(
            "drawing_bend_table", "Bend table", Icon::BaseFlange, "List the bends of a flat pattern view",
            DrawingTool::BendTable => DrawingTool::BendTable
        )
        .on(Annotate, "Tables", Rare)
        .app_only(CANVAS),
        CommandSpec::new("drawing_bom", "BOM", Icon::Mass, "The bill of materials of the assembly the drawing shows")
            .drawing()
            .on(Annotate, "Tables", Often)
            .when(crate::assembly_files::drawing::drawing_is_of_assembly)
            .hint(|s| {
                (!crate::assembly_files::drawing::drawing_is_of_assembly(s))
                    .then(|| "Needs a drawing of an assembly: Assembly tab, Make drawing".into())
            })
            .run(|_| AppAction::Drawing(DrawingAction::Rebuild))
            .app_only("It rebuilds the drawing's BOM from the open assembly; drawing_rebuild does it for agents"),
        // Sheet.
        cmd("drawing_sheet_properties", "Sheet properties", Icon::Props, "Name, size, scale, projection angle and title block")
            .on(Sheet, "Sheet", Core)
            .run(|_| AppAction::Drawing(DrawingAction::SheetProperties))
            .app_only(PANEL),
        cmd(
            "drawing_add_sheet",
            "Add sheet",
            Icon::Open,
            "A sheet after the last one, from the same template; the tabs under the canvas switch, rename, reorder and delete",
        )
        .on(Sheet, "Sheet", Core)
        .run(|_| AppAction::Drawing(DrawingAction::AddSheet))
.agents(Agents::Mcp, "The new sheet becomes the current sheet.", Vec::new).undo(Undo::Step),
        cmd("drawing_zones", "Zones", Icon::Rectangle, "The zone grid comes from the template")
            .on(Sheet, "Sheet", Sometimes)
            .run(|_| AppAction::Drawing(DrawingAction::ShowForm(DrawingSel::Format)))
            .app_only(PANEL),
        cmd(
            "drawing_edit_format",
            "Edit sheet format",
            Icon::Rectangle,
            "The border and title block; fields are edited in the property panel",
        )
        .on(Sheet, "Format", Often)
        .run(|_| AppAction::Drawing(DrawingAction::ShowForm(DrawingSel::Format)))
            .app_only(PANEL),
        cmd("drawing_title_block", "Title block fields", Icon::Props, "Edit the title block values")
            .on(Sheet, "Format", Core)
            .run(|_| AppAction::Drawing(DrawingAction::ShowForm(DrawingSel::Format)))
            .app_only(PANEL),
        cmd("drawing_export_pdf", "Export drawing as PDF", Icon::Save, "Write this sheet as a PDF at the paper size")
            .tile("PDF")
            .on(Sheet, "Export", Core)
            .run(|_| AppAction::Drawing(DrawingAction::Export { format: Format::Pdf, path: None }))
.agents(Agents::Mcp, "Every sheet is a page.", app::pdf_path_params),
        cmd(
            "drawing_export_dxf",
            "Export drawing as DXF",
            Icon::Save,
            "Write this sheet as DXF R12 on VISIBLE, HIDDEN, CENTER, DIMENSION, TEXT and FORMAT layers",
        )
        .tile("DXF")
        .on(Sheet, "Export", Core)
        .run(|_| AppAction::Drawing(DrawingAction::Export { format: Format::Dxf, path: None }))
.agents(Agents::Mcp, "The current sheet.", app::dxf_path_params),
        cmd("drawing_export_svg", "Export drawing as SVG", Icon::Save, "Write this sheet as SVG")
            .tile("SVG")
            .on(Sheet, "Export", Sometimes)
            .run(|_| AppAction::Drawing(DrawingAction::Export { format: Format::Svg, path: None }))
.agents(Agents::Mcp, "The current sheet.", app::svg_path_params),
        cmd("drawing_save", "Save drawing", Icon::Save, "Save the drawing file")
            .on(Sheet, "Export", Rare)
            .key(Scope::Drawing, ctrl, Key::S)
            .run(|_| AppAction::Drawing(DrawingAction::Save(None)))
.agents(Agents::Mcp, "", app::drawing_path_params),
        // View.
        cmd("drawing_zoom_in", "Zoom in", Icon::Search, "Zoom in")
            .on(View, "Zoom", Core)
            .key(Scope::Drawing, none, Key::Plus)
            .key(Scope::Drawing, none, Key::Equals)
            .run(|_| AppAction::Drawing(DrawingAction::ZoomIn))
            .app_only(SHEET_VIEW),
        cmd("drawing_zoom_out", "Zoom out", Icon::Search, "Zoom out")
            .on(View, "Zoom", Core)
            .key(Scope::Drawing, none, Key::Minus)
            .run(|_| AppAction::Drawing(DrawingAction::ZoomOut))
            .app_only(SHEET_VIEW),
        cmd("drawing_grid", "Grid", Icon::Rectangle, "Show a 10 mm grid")
            .on(View, "Sheet", Often)
            .key(Scope::Drawing, none, Key::G)
            .run(|_| AppAction::Drawing(DrawingAction::ToggleGrid))
            .lit(|s| session(s).is_some_and(|d| d.show_grid))
            .app_only(SHEET_VIEW),
        cmd("drawing_snap", "Snap", Icon::Relation, "Snap placements to the alignment guides")
            .on(View, "Sheet", Often)
            .run(|_| AppAction::Drawing(DrawingAction::ToggleSnap))
            .lit(|s| session(s).is_some_and(|d| d.snap))
            .app_only(SHEET_VIEW),
        cmd("drawing_close", "Close drawing", Icon::Close, "Close the drawing tab")
            .on(View, "Documents", Sometimes)
            .run(|_| AppAction::Drawing(DrawingAction::CloseDrawing))
.agents(Agents::Mcp, "Unsaved changes to the drawing are dropped.", Vec::new).undo(Undo::Replaces),
        // Assistant.
        cmd("drawing_check_sheet", "Check sheet", Icon::Check, "Ask the assistant to check the sheet")
            .on(Assistant, "Drawing", Often)
            .run(|_| AppAction::Ask("Check this drawing sheet for missing dimensions, stale references and annotation problems.".into()))
            .app_only(CHAT),
        cmd("drawing_propose_dimensions", "Propose dimensions", Icon::SmartDim, "Ask the assistant to dimension the views")
            .on(Assistant, "Drawing", Often)
            .run(|_| AppAction::Ask("Propose dimensions for the views on this drawing sheet.".into()))
            .app_only(CHAT),
        cmd("drawing_find_issues", "Find issues", Icon::Warning, "Ask the assistant for problems on the sheet")
            .on(Assistant, "Drawing", Often)
            .run(|_| AppAction::Ask("Find problems on this drawing sheet and explain how to fix them.".into()))
            .app_only(CHAT),
        // Keys.
        drawing_tool!(
            "drawing_select", "Select", Icon::Sketch, "Select and drag views and annotations",
            DrawingTool::Select => DrawingTool::Select
        )
        .key(Scope::Drawing, none, Key::V)
            .app_only(CANVAS),
        cmd("drawing_cancel", "Cancel", Icon::Close, "Put the tool down, or clear the selection")
            .key(Scope::Drawing, none, Key::Escape)
            .run(|s| match session(s) {
                Some(d) if d.tool != DrawingTool::Select || !d.picks.is_empty() => {
                    AppAction::Drawing(DrawingAction::SetTool(DrawingTool::Select))
                }
                _ => AppAction::Drawing(DrawingAction::Select(None)),
            })
            .when(|s| {
                session(s).is_some_and(|d| d.tool != DrawingTool::Select || !d.picks.is_empty() || d.selection.is_some())
            })
            .app_only(CANVAS_STEP),
        cmd("drawing_delete", "Delete", Icon::Close, "Delete the selected view or annotation")
            .key(Scope::Drawing, none, Key::Delete)
            .key(Scope::Drawing, none, Key::Backspace)
            .run(|_| AppAction::Drawing(DrawingAction::DeleteSelection))
.agents(Agents::Mcp, "", app::drawing_delete_params).undo(Undo::Step),
        cmd("drawing_flip", "Flip direction", Icon::Rollback, "Flip the section or auxiliary view being placed")
            .key(Scope::Placing, none, Key::F)
            .run(|_| AppAction::Drawing(DrawingAction::FlipPending))
            .app_only(CANVAS_STEP),
        cmd("drawing_close_profile", "Close profile", Icon::Check, "Close the detail's profile and compute the view")
            .key(Scope::Drawing, none, Key::Enter)
            .run(|_| AppAction::Drawing(DrawingAction::CloseProfile))
            .when(|s| {
                session(s).is_some_and(|d| d.tool == DrawingTool::Detail && d.draft.profile && d.draft.points.len() >= 3)
            })
            .app_only(CANVAS_STEP),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    /// A tile or a menu entry with nothing behind it is not offered at all.
    #[test]
    fn everything_the_window_offers_has_an_action() {
        let state = AppState::new(crate::startup::demo_document());
        for command in all().iter().filter(|c| !c.ribbon.is_empty() || c.in_menu) {
            assert!(command.action.is_some(), "{}", command.id);
        }
        for id in ["sweep", "loft"] {
            let command = get(id).unwrap();
            assert!(!command.ribbon.is_empty(), "{id}");
            assert!((command.shown)(&state), "{id}");
        }
    }

    #[test]
    fn catallax_features_on_main_are_switched_on() {
        let state = AppState::new(crate::startup::demo_document());
        for id in ["fillet", "chamfer", "hole", "linear_pattern", "circular_pattern", "mirror", "draft"] {
            let command = get(id).unwrap();
            assert!(command.is_enabled(&state), "{id}: {}", command.tip(&state));
            assert!(command.agents == Agents::Verb, "{id} is an agent verb");
        }
    }

    #[test]
    fn ids_are_unique_and_valid_tool_names() {
        let mut seen = HashSet::new();
        for c in all() {
            assert!(seen.insert(c.id), "{} is registered twice", c.id);
            assert!(
                c.id.chars().all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_')
                    && c.id.starts_with(|ch: char| ch.is_ascii_lowercase())
                    && c.id.len() <= 64,
                "{} is not lower snake case, or too long for a tool name",
                c.id
            );
        }
    }

    #[test]
    fn every_command_has_a_label_and_a_doc() {
        for c in all() {
            assert!(!c.label.is_empty() && !c.doc.is_empty(), "{} needs a label and a doc", c.id);
            assert!(!c.doc.ends_with('.'), "{}: a doc is a line without a full stop", c.id);
            assert!(!c.agents.has_tool() || c.details.is_empty() || c.details.ends_with('.'), "{}", c.id);
            if let Agents::App(why) = c.agents {
                assert!(!why.is_empty() && !why.ends_with('.'), "{}: why it runs only in the app, as a doc line", c.id);
            }
        }
    }

    #[test]
    fn shortcuts_do_not_collide() {
        let bound: Vec<(&CommandSpec, Shortcut)> =
            all().iter().flat_map(|c| c.keys.iter().map(move |k| (c, *k))).collect();
        for context in Context::all() {
            for (i, (a, ka)) in bound.iter().enumerate() {
                for (b, kb) in &bound[i + 1..] {
                    if !ka.same_chord(kb) || !ka.scope.applies(context) || !kb.scope.applies(context) {
                        continue;
                    }
                    let resolved = ka.scope.narrower_than(kb.scope) || kb.scope.narrower_than(ka.scope);
                    assert!(resolved, "{} and {} both take {} in {context:?}", a.id, b.id, ka.text());
                }
            }
        }
    }

    #[test]
    fn only_ctrl_chords_and_the_panel_keys_fire_while_typing() {
        for c in all() {
            for k in &c.keys {
                let ctrl = k.modifiers.command || k.modifiers.ctrl;
                // A text field selects its own text with Ctrl+A.
                let fields = k.key == Key::A && !k.modifiers.shift && !k.modifiers.alt;
                let panel_key = c.id == "toggle_tree" || c.id == crate::command_line::AI_COMMAND;
                assert_eq!(k.fires_while_typing(), (ctrl && !fields) || panel_key, "{} {}", c.id, k.text());
            }
        }
    }

    #[test]
    fn chords_with_more_modifiers_are_tried_first() {
        let order = bindings(Context::default());
        let pos = |id: &str, m: Modifiers| order.iter().position(|(c, k)| c.id == id && k.modifiers == m).unwrap();
        assert!(pos("save_as", Modifiers::COMMAND | Modifiers::SHIFT) < pos("save", Modifiers::COMMAND));
        assert!(pos("redo", Modifiers::COMMAND | Modifiers::SHIFT) < pos("undo", Modifiers::COMMAND));
        assert!(pos(crate::command_line::AI_COMMAND, Modifiers::SHIFT) < pos("toggle_tree", Modifiers::NONE));
        let edge = bindings(Context { edge: true, ..Default::default() });
        let at = |id: &str| edge.iter().position(|(c, _)| c.id == id).unwrap();
        assert!(at("fillet") < at("view_front"), "with an edge selected, F is Fillet");
    }

    #[test]
    fn the_ribbon_keeps_its_layout() {
        let panels = |tab: RibbonTab| ribbon(tab).iter().map(|(p, _)| *p).collect::<Vec<_>>();
        assert_eq!(
            panels(RibbonTab::Solid),
            ["Sketch", "Create", "Remove", "Modify", "Pattern", "Reference", "Sheet metal", "Plastic"]
        );
        assert_eq!(
            panels(RibbonTab::Sketch),
            ["Sketch", "Draw", "Modify", "Transform", "Constrain", "Display", "View", "Create"]
        );
        assert_eq!(panels(RibbonTab::Assembly), ["Edit", "Component", "File", "View"]);
        assert_eq!(panels(RibbonTab::Inspect), ["Measure", "Annotate", "Check", "Surface quality"]);
        assert_eq!(panels(RibbonTab::View), ["Orientation", "Display", "Projection", "Panels"]);
        let ids = |tab: RibbonTab, panel: &str| {
            ribbon(tab).into_iter().find(|(p, _)| *p == panel).unwrap().1.iter().map(|(c, _)| c.id).collect::<Vec<_>>()
        };
        assert_eq!(ids(RibbonTab::Solid, "Sketch"), ["sketch"]);
        assert_eq!(
            ids(RibbonTab::Sketch, "Transform"),
            ["sketch_move", "sketch_copy", "sketch_rotate", "sketch_scale"]
        );
        assert_eq!(
            ids(RibbonTab::View, "Orientation"),
            ["view_isometric", "zoom_fit", "view_front", "view_top", "view_right", "normal_to"]
        );
        for c in all() {
            for p in &c.ribbon {
                assert!(super::panels(p.tab).contains(&p.panel), "{}: no panel {} on {}", c.id, p.panel, p.tab.label());
            }
        }
        for tab in Tab::all() {
            for (panel, items) in ribbon(tab) {
                assert!(!items.is_empty(), "{} › {panel} is empty", tab.label());
            }
        }
        let drawing = |tab: DrawingTab, panel: &str| {
            ribbon(tab).into_iter().find(|(p, _)| *p == panel).unwrap().1.iter().map(|(c, _)| c.id).collect::<Vec<_>>()
        };
        assert_eq!(drawing(DrawingTab::Views, "Edit"), ["undo", "redo"]);
        assert_eq!(drawing(DrawingTab::View, "Zoom"), ["zoom_fit", "drawing_zoom_in", "drawing_zoom_out"]);
        assert_eq!(drawing(DrawingTab::View, "Panels"), ["toggle_tree", crate::command_line::AI_COMMAND]);
        assert_eq!(drawing(DrawingTab::Assistant, "Chat"), ["ask", "drawing_explain"]);
    }

    #[test]
    fn search_here_offers_the_current_workspace() {
        let history = History::default();
        let part = Context::default();
        let drawing = Context { drawing: true, ..Default::default() };
        let ids = |c: Context, q: &str| search_here(q, &history, c).iter().map(|m| m.command.id).collect::<Vec<_>>();
        assert_eq!(ids(part, "section").first(), Some(&"section"));
        assert_eq!(ids(drawing, "section").first(), Some(&"drawing_section"));
        assert!(ids(drawing, "extrude").is_empty());
        assert!(ids(drawing, "undo").contains(&"undo"), "undo works in both workspaces");
        assert!(!ids(part, "zoom in").contains(&"drawing_zoom_in"));
    }

    #[test]
    fn features_built_from_a_sketch_are_offered_while_one_is_open() {
        let history = History::default();
        let sketch = Context { sketch: true, ..Default::default() };
        let on = |c: &CommandSpec, tab: RibbonTab| c.ribbon.iter().any(|p| p.tab == Tab::Part(tab));
        let both = |c: &&CommandSpec| on(c, RibbonTab::Solid) && on(c, RibbonTab::Sketch) && c.id != "sketch";
        let ids: Vec<&str> = all().iter().filter(both).map(|c| c.id).collect();
        assert_eq!(ids, ["extrude", "revolve", "sweep", "loft", "cut", "wrap", "base_flange"]);
        for id in ids {
            let command = get(id).unwrap();
            assert!(command.available(Context::default()) && command.available(sketch), "{id} works in both");
            let started = command.action.unwrap()(&AppState::new(crate::startup::new_document()));
            assert!(matches!(started, AppAction::Profile(_)), "{id} starts on a sketch");
            assert!(search_here(id, &history, sketch).iter().any(|m| m.command.id == id));
        }
        // Every other tool of the Solid tab works on the body, so it waits for the sketch to close.
        let body = |c: &&CommandSpec| {
            on(c, RibbonTab::Solid) && !on(c, RibbonTab::Sketch) && c.workspace == Workspace::Part && c.in_app()
        };
        let offered: Vec<&str> = all().iter().filter(body).filter(|c| c.available(sketch)).map(|c| c.id).collect();
        assert!(offered.is_empty(), "offered in a sketch, but they do not start on it: {offered:?}");
        assert!(["fillet", "hole", "shell", "split"].iter().all(|id| body(&get(id).unwrap())));
    }

    #[test]
    fn search_ranks_labels_then_pins_and_recents() {
        let mut history = History::default();
        let first = |q: &str, h: &History| search(q, h).first().map(|m| m.command.id);
        assert_eq!(first("extrude", &history), Some("extrude"));
        assert_eq!(first("fil", &history), Some("fillet"));
        assert_eq!(first("front", &history), Some("view_front"));
        assert!(search("zzzz", &history).is_empty());
        assert!(!search("fil", &history).iter().any(|m| m.command.id == "sweep"), "a doc matches at word starts only");
        assert!(search("", &history).is_empty(), "nothing pinned or recent yet");
        assert!(search("model summary", &history).is_empty(), "agent-only commands stay out of the app's search");
        // Two words must both match.
        assert_eq!(first("smart dim", &history), Some("smart_dimension"));
        // "Slot" is both a feature and a sketch tool; the recent one ranks first.
        let before = first("slot", &history).unwrap();
        let other = if before == "slot" { "sketch_slot" } else { "slot" };
        history.record(other);
        assert_eq!(first("slot", &history), Some(other));
        history.pin(before);
        assert_eq!(first("slot", &history), Some(before));
        let listed: Vec<&str> = search("", &history).iter().map(|m| m.command.id).collect();
        assert_eq!(listed, [before, other], "pins first, then recents");
    }

    #[test]
    fn history_keeps_the_latest_first_and_drops_unknown_ids() {
        let mut h = History::default();
        for i in 0..20 {
            h.record(if i % 2 == 0 { "undo" } else { "redo" });
        }
        assert_eq!(h.recent, ["redo", "undo"]);
        for c in all().iter().take(History::RECENT + 3) {
            h.record(c.id);
        }
        assert_eq!(h.recent.len(), History::RECENT);
        h.pin("gone_in_a_newer_build");
        h.pin("sketch");
        h.pin("sketch");
        h.retain_known();
        assert_eq!(h.pinned, ["sketch"]);
        h.unpin("sketch");
        assert!(h.pinned.is_empty());
    }

    #[test]
    fn shortcut_text_reads_as_the_menus_write_it() {
        let text = |id: &str| get(id).unwrap().shortcut_text().unwrap();
        assert_eq!(text("save_as"), "Ctrl+Shift+S");
        assert_eq!(text("delete"), "Del");
        assert_eq!(text("rename"), "F2");
        assert_eq!(text("ask"), "/");
        assert_eq!(text(crate::command_line::AI_COMMAND), "Shift+F9");
        assert_eq!(text("shortcuts"), "?");
    }

    #[test]
    fn key_chords_round_trip_through_text() {
        for key in Key::ALL.iter().copied() {
            for ctrl in [false, true] {
                for shift in [false, true] {
                    for alt in [false, true] {
                        let chord = KeyChord { ctrl, shift, alt, key };
                        let text = chord.text();
                        assert_eq!(KeyChord::parse(&text), Some(chord), "{text} for {chord:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn shortcut_presets_do_not_collide_and_assign_clear_reset_and_swap_work() {
        for preset in ShortcutPreset::ALL {
            let shortcuts = Shortcuts::for_preset(preset);
            for context in Context::all() {
                let bound = shortcuts.bindings(context);
                for (i, (a, ka)) in bound.iter().enumerate() {
                    for (b, kb) in &bound[i + 1..] {
                        if !ka.same_chord(kb) {
                            continue;
                        }
                        let resolved = ka.scope.narrower_than(kb.scope) || kb.scope.narrower_than(ka.scope);
                        assert!(
                            resolved,
                            "preset {:?}: {} and {} both take {} in {context:?}",
                            preset,
                            a.id,
                            b.id,
                            ka.text()
                        );
                    }
                }
            }
        }
        let sw = Shortcuts::for_preset(ShortcutPreset::Solidworks);
        assert_eq!(sw.shortcut_text("zoom_fit").as_deref(), Some("F"));
        assert_eq!(sw.shortcut_text("view_front").as_deref(), Some("Ctrl+1"));
        assert_eq!(sw.shortcut_text("view_isometric").as_deref(), Some("Ctrl+7"));
        assert_eq!(sw.shortcut_text("normal_to").as_deref(), Some("Ctrl+8"));
        let fusion = Shortcuts::for_preset(ShortcutPreset::Fusion);
        assert_eq!(fusion.shortcut_text("zoom_fit").as_deref(), Some("F6"));
        assert_eq!(fusion.shortcut_text("view_front").as_deref(), Some("F"));

        let mut s = Shortcuts::default();
        assert_eq!(s.assign("revolve", KeyChord::plain(Key::V)), Ok(()));
        assert_eq!(s.shortcut_text("revolve").as_deref(), Some("V"));
        assert!(s.is_modified("revolve"));

        let conflict = s.assign("extrude", KeyChord::plain(Key::C)).unwrap_err();
        assert_eq!(conflict.command, "extrude");
        // In a sketch C stays with Circle, whose scope is narrower.
        assert_eq!(conflict.with, ["chamfer"]);
        assert_eq!(s.shortcut_text("extrude").as_deref(), Some("E"), "refused until swapped");
        s.swap(&conflict);
        assert_eq!(s.shortcut_text("extrude").as_deref(), Some("C"));
        assert_eq!(s.shortcut_text("chamfer").as_deref(), Some("E"));

        s.clear("extrude");
        assert_eq!(s.shortcut_text("extrude"), None);
        s.reset("extrude");
        assert_eq!(s.shortcut_text("extrude").as_deref(), Some("E"));
        assert_eq!(s.shortcut_text("chamfer"), None, "the command that held E is cleared so E is not bound twice");
        s.reset("chamfer");
        assert_eq!(s.shortcut_text("chamfer").as_deref(), Some("C"));
        s.reset_all(ShortcutPreset::Solidworks);
        assert!(s.overrides.is_empty());
        assert_eq!(s.preset, ShortcutPreset::Solidworks);
    }

    #[test]
    fn swapped_and_reassigned_keys_survive_settings_reload() {
        let mut shortcuts = Shortcuts::default();
        let conflict = shortcuts.assign("extrude", KeyChord::plain(Key::F)).unwrap_err();
        shortcuts.swap(&conflict);
        shortcuts.clear("chamfer");
        shortcuts.assign("revolve", KeyChord::plain(Key::C)).unwrap();
        let saved = serde_json::to_value(&shortcuts).unwrap();
        assert_eq!(Shortcuts::from_json(&saved), shortcuts);
    }

    #[test]
    fn working_commands_have_unique_shortcut_row_labels() {
        let mut seen = HashSet::new();
        for c in all().iter().filter(|c| c.in_app()) {
            let label = c.shortcut_row_label();
            assert!(seen.insert(label.clone()), "duplicate shortcut row label {label} on {}", c.id);
        }
    }
}

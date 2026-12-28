//! The Thread feature: the mark of an ISO metric thread on a shaft. Its form, its command for
//! scripts and agents, and its registry row.
//!
//! The mark starts at a round edge of the shaft and the shaft keeps its plain cylinder. The
//! sizes, pitches and classes are those of [`soliddraft_model::thread`], which the threads
//! of holes use too.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use soliddraft_assistant::tools::schema::{number, optional, string};
use soliddraft_model::thread::{EXTERNAL_CLASSES, HoleThread, METRIC, MetricSize};
use soliddraft_model::{ShaftThread, thread};

use crate::app::BodyAction;
use crate::command_tools::{ThreadLine, edge_ref, feature_by_name};
use crate::commands::{Agents, CommandSpec, Rank, Undo, after_field, editing, field_open, has_body};
use crate::document::{Command, Document, EdgeRef, FeatureKind, fmt_mm};
use crate::feature_forms::{Key, mm, readout, thread_class, thread_pitch, thread_size};
use crate::form_bar::Field;
use crate::icons::Icon;
use crate::state::{AppAction, EditorParams, RibbonTab};

/// What the form asks for before its edge is picked.
pub const PICK_AN_EDGE: &str = "Click the round edge at the end of the shaft.";

/// What the Thread form holds, before and after its edge is picked.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ThreadForm {
    pub edge: Option<EdgeRef>,
    pub thread: HoleThread,
    /// How long the shaft's wall is from the edge, once that is known.
    wall: Option<f64>,
}

/// The size whose thread goes on a shaft of this diameter: the smallest that is not less.
fn size_for(diameter: f64) -> Option<&'static MetricSize> {
    METRIC.iter().find(|size| HoleThread::coarse_on_shaft(size).problem_on_shaft(diameter, f64::INFINITY).is_none())
}

impl ThreadForm {
    /// A new thread, from the edge picked first when there is one.
    pub fn new(doc: &Document, edge: Option<soliddraft_kernel_api::EdgeId>) -> Self {
        let size = thread::metric(8.0).unwrap_or(&METRIC[0]);
        let mut form = ThreadForm { edge: None, thread: HoleThread::coarse_on_shaft(size), wall: None };
        if let Some(edge) = edge {
            form.pick(doc, edge);
        }
        form
    }

    /// The form of a thread already in the part.
    pub fn of(doc: &Document, marked: &ShaftThread) -> Self {
        let shaft = doc.model().shaft_beside(&marked.edge);
        ThreadForm {
            edge: Some((*marked.edge).clone()),
            thread: marked.thread.clone(),
            wall: shaft.map(|(_, wall)| wall),
        }
    }

    /// Takes the edge clicked last, and the size that goes on its shaft. False when the edge
    /// cannot be referenced.
    pub fn pick(&mut self, doc: &Document, edge: soliddraft_kernel_api::EdgeId) -> bool {
        let Some(edge) = doc.edge_ref(edge) else { return false };
        let shaft = doc.model().shaft_beside(&edge);
        self.wall = shaft.map(|(_, wall)| wall);
        if let Some((diameter, _)) = shaft
            && self.thread.problem_on_shaft(diameter, f64::INFINITY).is_some()
            && let Some(size) = size_for(diameter)
        {
            self.thread = HoleThread { length: self.thread.length, ..HoleThread::coarse_on_shaft(size) };
        }
        self.edge = Some(edge);
        true
    }

    /// The thread the form makes, once its edge is picked.
    pub fn feature(&self) -> Option<ShaftThread> {
        Some(ShaftThread { edge: Box::new(self.edge.clone()?), thread: self.thread.clone() })
    }
}

/// The form's fields.
pub(crate) fn fields() -> Vec<Field<Key>> {
    let field = |key, label, group, width| Field::new(key, label, group, width);
    vec![
        field(Key::ThreadEdge, "", "Picks", 240.0),
        field(Key::ThreadSize, "Size", "Thread", 160.0),
        field(Key::ThreadPitch, "Pitch", "Thread", 160.0),
        field(Key::ThreadClass, "Class", "Thread", 160.0),
        field(Key::ThreadLength, "Length", "Thread", 240.0),
    ]
}

/// Draws one of the form's fields.
pub(crate) fn control(ui: &mut egui::Ui, form: &mut ThreadForm, key: Key) {
    match key {
        Key::ThreadEdge => readout(
            ui,
            match &form.edge {
                None => PICK_AN_EDGE.to_owned(),
                Some(edge) => format!("{} picked. Click another edge to start there instead.", edge.label),
            },
        ),
        Key::ThreadSize => thread_size(ui, &mut form.thread),
        Key::ThreadPitch => thread_pitch(ui, &mut form.thread),
        Key::ThreadClass => thread_class(ui, &mut form.thread, EXTERNAL_CLASSES),
        Key::ThreadLength => {
            let (wall, size) = (form.wall, form.thread.size);
            let length = &mut form.thread.length;
            ui.horizontal(|ui| {
                let mut whole = length.is_none();
                if crate::look::tick(ui, &mut whole, "Whole length").changed() {
                    // A shorter thread starts at twice the size, or the shaft's length when
                    // that is less.
                    *length = (!whole).then(|| (2.0 * size).min(wall.unwrap_or(f64::INFINITY)));
                }
                if let Some(length) = length {
                    mm(ui, "Thread length", length);
                }
            });
        }
        _ => {}
    }
}

/// Marks a thread on a shaft, or changes the mark a feature is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ShaftThreadLine {
    /// The thread to change; none adds one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feature: Option<String>,
    /// The round edge it starts at, by name. An edit without one keeps the edge.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edge: Option<String>,
    /// The thread.
    #[serde(flatten)]
    pub thread: ThreadLine,
}

impl ShaftThreadLine {
    /// The command it stands for.
    pub(crate) fn command(&self, doc: &Document) -> Result<Command, String> {
        let saved = match &self.feature {
            None => None,
            Some(name) => {
                let id = feature_by_name(doc, name)?;
                let Some(FeatureKind::Thread(saved)) = doc.feature(id).map(|f| f.kind.clone()) else {
                    return Err(format!("{name} is not a thread on a shaft"));
                };
                Some((id, saved.edge))
            }
        };
        let edge = match (&self.edge, saved.as_ref()) {
            (Some(name), _) => Box::new(edge_ref(doc, name)?),
            (None, Some((_, edge))) => edge.clone(),
            (None, None) => return Err("Give a thread the `edge` it starts at".into()),
        };
        let kind = FeatureKind::Thread(ShaftThread { edge, thread: self.thread.on_shaft()? });
        Ok(match saved {
            None => Command::AddFeature(kind),
            Some((id, _)) => Command::EditFeature { id, kind },
        })
    }

    /// Its title and what it does, for a card.
    pub(crate) fn describe(&self) -> (String, String) {
        let what = match self.thread.on_shaft() {
            Ok(thread) => text(&thread),
            Err(why) => why,
        };
        (self.feature.as_ref().map_or_else(|| "Thread".to_owned(), |name| format!("Edit {name}")), what)
    }
}

/// A shaft's thread for people: "M8x1.25-6g × 22 mm", "M8x1.25-6g, whole length".
pub fn text(thread: &HoleThread) -> String {
    match thread.length {
        Some(length) => format!("{} × {} mm", thread.designation(), fmt_mm(length)),
        None => format!("{}, whole length", thread.designation()),
    }
}

/// The `thread` verb's parameters.
fn params() -> Vec<(&'static str, Value)> {
    vec![
        ("feature", optional(string("The name of a thread to change; leave out to add one"))),
        (
            "edge",
            optional(string(
                "The round edge the thread starts at, by name, where the shaft meets its end or a chamfer. An edit may leave it out",
            )),
        ),
        ("size", number("ISO metric nominal diameter, mm: 8 for M8, from M1.6 to M64")),
        ("pitch", optional(number("Pitch, mm; leave out for the coarse pitch, such as 1 for M8x1 fine"))),
        ("class", optional(string("Tolerance class; leave out for 6g"))),
        ("length", optional(number("Thread length from the edge, mm; leave out to thread the whole shaft"))),
    ]
}

pub(crate) fn commands() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("thread", "Thread", Icon::Thread, "Mark a metric thread on a shaft")
            .on(RibbonTab::Solid, "Modify", Rank::Sometimes)
            .outside_sketch()
            .run(|_| AppAction::Body(BodyAction::StartThread))
            .when(|s| !s.in_sketch() && has_body(s) && field_open(s))
            .lit(|s| editing(s, |p| matches!(p, EditorParams::Thread(_))))
            .hint(|s| after_field(s).or_else(|| (!has_body(s)).then(|| "A thread needs a shaft".into())))
            .agents(
                Agents::Verb,
                "A mark, as a tapped hole has: the shaft keeps its plain cylinder, and drawings and STEP files state \
                 the thread. The shaft is as thick as the nominal diameter, or down to the pitch diameter. Give \
                 `feature` to change a saved thread.",
                params,
            )
            .undo(Undo::Step),
    ]
}

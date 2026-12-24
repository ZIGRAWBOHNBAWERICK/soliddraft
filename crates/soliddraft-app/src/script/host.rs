//! Answers a script's calls on a scratch copy of the part.

use std::collections::BTreeMap;

use serde_json::{Value, json};
use soliddraft_assistant::{Caller, ToolHost};
use soliddraft_kernel_api::{CurveKind, SurfaceKind};
use soliddraft_model::query::{EdgeQuery, FaceQuery, Side};
use soliddraft_script::{Failure, Host};

use super::functions::{self, Kind};
use crate::command_tools::{
    CommandTools, Line, ProposalBook, Run, Surface, broken, face_by_name, feature_by_name, name_of_edge, name_of_piece,
    status_text,
};
use crate::document::{Document, FeatureId};

/// A feature that stopped building during the run: where, and why.
struct Fault {
    line: Option<u32>,
    message: String,
}

pub(super) struct PartHost {
    doc: Document,
    run: Run,
    called: Vec<Called>,
    lines: Vec<Line>,
    /// Features that did not build before the run began. The script is not to blame.
    before: Vec<FeatureId>,
    faults: BTreeMap<FeatureId, Fault>,
    /// The sizes the script declared, for the report.
    sizes: Vec<Value>,
}

/// One command of a script as it was called: its name and its input as JSON text. The text
/// makes the same [`Line`] wherever it is read, to the last digit.
pub(super) type Called = (String, String);

/// The recipe line a call stands for.
pub(super) fn line_of((name, input): &Called) -> Result<Line, String> {
    let mut input: Value = serde_json::from_str(input).map_err(|e| e.to_string())?;
    input["op"] = json!(name);
    serde_json::from_value(input).map_err(|e| e.to_string())
}

/// What a script left: the part, the commands that got it there, and its sizes.
pub(super) struct Left {
    pub doc: Document,
    pub called: Vec<Called>,
    pub lines: Vec<Line>,
    pub sizes: Vec<Value>,
}

/// A refusal in words for people: no internal code in front, and plain geometry words.
pub(super) fn plainly(error: &str) -> String {
    let error = error.strip_prefix("error: ").unwrap_or(error);
    let rest = match error.split_once(": ") {
        Some((code, rest)) if code.contains(['.', '-']) && !code.contains([' ', '`']) => rest,
        _ => error,
    };
    let text = crate::geometry_message::for_user(rest);
    let mut letters = text.chars();
    let mut text = letters.next().map(|c| c.to_uppercase().chain(letters).collect::<String>()).unwrap_or_default();
    if !text.ends_with(['.', '!', '?']) {
        text.push('.');
    }
    text
}

impl PartHost {
    pub(super) fn new(doc: &Document, assistant: bool) -> Self {
        let mut doc = doc.scratch();
        // An edit can still be building beside the window. The script reads the edited part.
        if doc.model().is_dirty() {
            let _ = doc.rebuild();
        }
        doc.set_assistant_mark(assistant);
        let before = doc.features.iter().filter(|f| broken(f)).map(|f| f.id).collect();
        let (run, called, lines, sizes) = Default::default();
        Self { doc, run, called, lines, before, faults: BTreeMap::new(), sizes }
    }

    /// What the script left, or the first feature it left broken.
    pub(super) fn finish(mut self) -> Result<Left, Failure> {
        self.doc.set_assistant_mark(false);
        let left = self.doc.features.iter().filter(|f| broken(f)).find_map(|f| self.faults.remove(&f.id));
        match left {
            Some(fault) => Err(Failure { message: fault.message, line: fault.line }),
            None => Ok(Left { doc: self.doc, called: self.called, lines: self.lines, sizes: self.sizes }),
        }
    }

    fn why(&self, id: FeatureId) -> String {
        plainly(&status_text(&self.doc, id))
    }

    /// Runs one command. A command that fails, or whose own feature does not build, leaves
    /// the copy as it was, so a script can catch the error and try something else. One that
    /// breaks another feature stands for now: a later command may repair it.
    fn command(&mut self, called: Called, input: &Value, line: Option<u32>) -> Result<Value, String> {
        let edited = input["feature"].as_str().or(input["sketch"].as_str()).map(str::to_owned);
        let command = line_of(&called).map_err(|e| plainly(&e))?;
        let (depth, active) = (self.doc.undo_depth(), self.doc.active_body);
        let saved = self.run.clone();
        let edited = edited.and_then(|name| feature_by_name(&self.doc, &name).ok());
        let ran = command.run(&mut self.doc, &mut self.run).map_err(|e| plainly(&e)).and_then(|()| {
            let own = self.run.made[saved.made.len()..].iter().copied().chain(edited);
            match own.filter(|id| !self.before.contains(id)).find(|id| self.doc.feature(*id).is_some_and(broken)) {
                Some(id) => Err(self.why(id)),
                None => Ok(()),
            }
        });
        if let Err(error) = ran {
            self.run = saved;
            self.doc.abandon(depth)?;
            self.doc.active_body = active;
            return Err(error);
        }
        let faults: Vec<(FeatureId, String)> = self
            .doc
            .features
            .iter()
            .filter(|f| broken(f) && !self.before.contains(&f.id) && !self.faults.contains_key(&f.id))
            .map(|f| (f.id, format!("After this step {} no longer builds. {}", f.name, self.why(f.id))))
            .collect();
        self.faults.extend(faults.into_iter().map(|(id, message)| (id, Fault { line, message })));
        let doc = &self.doc;
        self.faults.retain(|id, _| doc.feature(*id).is_some_and(broken));
        self.lines.push(command);
        self.called.push(called);
        let name = |id: FeatureId| self.doc.feature(id).map(|f| f.name.clone());
        let made: Vec<String> = self.run.made[saved.made.len()..].iter().filter_map(|id| name(*id)).collect();
        Ok(json!({ "feature": made.last().cloned().or_else(|| edited.and_then(name)), "made": made }))
    }

    /// Declares a size: a named value of the part, within its limits.
    fn size(&mut self, input: Value, line: Option<u32>) -> Result<Value, String> {
        let name = input["name"].as_str().unwrap_or_default().trim().to_owned();
        if !self.lines.iter().all(|line| matches!(line, Line::SetValue { .. } | Line::StartOver)) {
            return Err(format!("Declare the size {name} at the top of the script, before the first command."));
        }
        if self.sizes.iter().any(|size| size["name"] == name) {
            return Err(format!("The size {name} is declared twice."));
        }
        let value = input["value"].as_f64().ok_or("A size needs a number.")?;
        let label = input["label"].as_str().map(str::trim).filter(|label| !label.is_empty()).unwrap_or(&name);
        match (input["min"].as_f64(), input["max"].as_f64()) {
            (Some(min), Some(max)) if min > max => {
                return Err(format!("The limits of {label} are the wrong way round: {min} is more than {max}."));
            }
            (Some(min), Some(max)) if value < min || value > max => {
                return Err(format!("{label} must be between {min} and {max}, not {value}."));
            }
            (Some(min), None) if value < min => return Err(format!("{label} must be at least {min}, not {value}.")),
            (None, Some(max)) if value > max => return Err(format!("{label} must be at most {max}, not {value}.")),
            _ => {}
        }
        let size = json!({
            "name": name, "value": input["value"], "min": input["min"], "max": input["max"], "label": input["label"], "line": line,
        });
        let set = json!({ "name": name, "expression": value.to_string() });
        self.command(("set_value".into(), set.to_string()), &set, line)?;
        self.sizes.push(size);
        Ok(json!(value))
    }

    fn faces(&self, query: &Value) -> Result<Vec<String>, String> {
        let found = self.doc.model().find_faces(&FaceQuery {
            feature: self.feature(query)?,
            side: side(&query["side"]),
            surface: match query["surface"].as_str() {
                Some("plane") => Some(SurfaceKind::Plane),
                Some("cylinder") => Some(SurfaceKind::Cylinder),
                Some("cone") => Some(SurfaceKind::Cone),
                Some("sphere") => Some(SurfaceKind::Sphere),
                Some("torus") => Some(SurfaceKind::Torus),
                Some(_) => Some(SurfaceKind::Spline),
                None => None,
            },
        });
        Ok(found.into_iter().filter_map(|id| name_of_piece(&self.doc, id)).collect())
    }

    fn edges(&self, query: &Value) -> Result<Vec<String>, String> {
        let face = match query["face"].as_str() {
            Some(name) => Some(face_by_name(&self.doc, name).ok_or_else(|| format!("There is no face `{name}`."))?),
            None => None,
        };
        let found = self.doc.model().find_edges(&EdgeQuery {
            feature: self.feature(query)?,
            face,
            side: side(&query["side"]),
            curve: match query["curve"].as_str() {
                Some("line") => Some(CurveKind::Line),
                Some("circle") => Some(CurveKind::Circle),
                Some("ellipse") => Some(CurveKind::Ellipse),
                Some(_) => Some(CurveKind::Spline),
                None => None,
            },
            along: match query["along"].as_str() {
                Some("x") => Some(Side::Right),
                Some("y") => Some(Side::Back),
                Some(_) => Some(Side::Top),
                None => None,
            },
        });
        Ok(found.into_iter().filter_map(|id| name_of_edge(&self.doc, id)).collect())
    }

    fn feature(&self, query: &Value) -> Result<Option<soliddraft_model::FeatureId>, String> {
        let Some(name) = query["feature"].as_str() else { return Ok(None) };
        let id = feature_by_name(&self.doc, name).map_err(|e| plainly(&e))?;
        Ok(Some(crate::document::model_id(id)))
    }
}

fn side(value: &Value) -> Option<Side> {
    Some(match value.as_str()? {
        "top" => Side::Top,
        "bottom" => Side::Bottom,
        "front" => Side::Front,
        "back" => Side::Back,
        "left" => Side::Left,
        _ => Side::Right,
    })
}

fn only(what: &str, mut names: Vec<String>) -> Result<Value, String> {
    match names.len() {
        1 => Ok(json!(names.remove(0))),
        0 => Err(format!("No {what} matches.")),
        n => Err(format!("{n} {what}s match, not one: {}.", names.join(", "))),
    }
}

impl Host for PartHost {
    fn call(&mut self, name: &str, text: &str, line: Option<u32>) -> Result<String, String> {
        let function = functions::all().iter().find(|f| f.name == name).ok_or("There is no such function.")?;
        let input: Value = serde_json::from_str(text).map_err(|e| format!("The input can't be read: {e}."))?;
        soliddraft_assistant::tools::validate(&function.input, &input).map_err(|e| {
            format!("part.{name} was given the wrong input: {}.", e.replace("$.", "").replace("$: ", ""))
        })?;
        let answer = match function.kind {
            Kind::Command => self.command((name.into(), text.into()), &input, line),
            Kind::Read => {
                let mut book = ProposalBook::default();
                let mut tools =
                    CommandTools { doc: &mut self.doc, book: &mut book, surface: Surface::Script, drawing: None };
                let answer = tools.call(name, input, &Caller::Mcp { client: "script".into() });
                if answer.is_error {
                    return Err(plainly(&answer.content));
                }
                serde_json::from_str(&answer.content).map_err(|e| e.to_string())
            }
            Kind::Script => match name {
                functions::SIZE => self.size(input, line),
                "faces" => self.faces(&input).map(|names| json!(names)),
                "edges" => self.edges(&input).map(|names| json!(names)),
                "face" => only("face", self.faces(&input)?),
                "edge" => only("edge", self.edges(&input)?),
                _ => Ok(super::report::measured(&self.doc)),
            },
        };
        answer.map(|answer| answer.to_string())
    }
}

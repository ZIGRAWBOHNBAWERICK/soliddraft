//! Answers a script's calls on a scratch copy of the part.

use std::collections::BTreeMap;

use serde_json::{Value, json};
use soliddraft_assistant::{Caller, ToolHost};
use soliddraft_kernel_api::{CurveKind, FaceId, SurfaceKind, as_meant};
use soliddraft_model::query::{EdgeQuery, FaceQuery, Side};
use soliddraft_model::{ScriptCall, StatedName};
use soliddraft_script::{Failure, Host, Place};

use super::functions::{self, Kind};
use crate::command_tools::{
    CommandTools, Line, ProposalBook, Run, Surface, broken, face_by_name, faces_by_name, feature_by_name, name_of_edge,
    name_of_piece, status_text,
};
use crate::document::{Document, FeatureId, model_id};

/// A feature that stopped building during the run: where, and why.
struct Fault {
    line: Option<u32>,
    message: String,
}

pub(super) struct PartHost {
    doc: Document,
    run: Run,
    called: Vec<Called>,
    calls: Vec<ScriptCall>,
    lines: Vec<Line>,
    /// The script builds the part from nothing, so it describes all of it.
    whole: bool,
    /// Features that did not build before the run began. The script is not to blame.
    before: Vec<FeatureId>,
    faults: BTreeMap<FeatureId, Fault>,
    /// The sizes the script declared, for the report.
    sizes: Vec<Value>,
    /// The ids the features it makes get, in order, when it builds the part from nothing.
    plan: Vec<soliddraft_model::FeatureId>,
}

/// One command of a script as it was called: its name, its input as JSON text and which call
/// of the program it is. The text makes the same [`Line`] wherever it is read, to the last
/// digit.
pub(super) type Called = (String, String, Option<u32>);

/// The recipe line a call stands for.
pub(super) fn line_of((name, input, _): &Called) -> Result<Line, String> {
    let mut input: Value = serde_json::from_str(input).map_err(|e| e.to_string())?;
    input["op"] = json!(name);
    serde_json::from_value(input).map_err(|e| e.to_string())
}

/// What a script left: the part, the commands that got it there, and its sizes.
pub(super) struct Left {
    pub doc: Document,
    pub whole: bool,
    pub called: Vec<Called>,
    pub calls: Vec<ScriptCall>,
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
    /// `fresh` empties the copy first, for a script that describes the whole part. What such
    /// a script makes gets the ids in `plan`, in order, and new ones after that.
    pub(super) fn new(doc: &Document, assistant: bool, fresh: bool, plan: Vec<soliddraft_model::FeatureId>) -> Self {
        let mut doc = doc.scratch();
        let bare = |contents: soliddraft_model::Contents| {
            contents.features.is_empty()
                && contents.values.is_empty()
                && contents.configurations.is_empty()
                && contents.material.is_empty()
        };
        let whole = fresh || (doc.features.is_empty() && bare(doc.model().contents()));
        if whole {
            doc.start_fresh(plan.clone());
        }
        // An edit can still be building beside the window. The script reads the edited part.
        if doc.model().is_dirty() {
            let _ = doc.rebuild();
        }
        doc.set_assistant_mark(assistant);
        let before = doc.features.iter().filter(|f| broken(f)).map(|f| f.id).collect();
        let (run, called, calls, lines, sizes) = Default::default();
        Self { doc, run, called, calls, lines, whole, before, faults: BTreeMap::new(), sizes, plan }
    }

    /// Empties the copy where the script says so. The sizes it has declared stay.
    fn start_over(&mut self, called: Called, input: &Value) -> Result<Value, String> {
        let text = |key: &str| input[key].as_str().unwrap_or_default();
        if let Some(problem) = StatedName::problem(text("name"), text("size")) {
            return Err(problem.to_owned());
        }
        self.doc.start_fresh(self.plan.clone());
        self.whole = true;
        self.run = Run::default();
        self.faults.clear();
        self.before.clear();
        self.lines.clear();
        self.calls.clear();
        for size in std::mem::take(&mut self.called) {
            if size.0 == "set_value" {
                let input = serde_json::from_str(&size.1).map_err(|e| e.to_string())?;
                self.command(size, &input, None)?;
            }
        }
        self.lines.push(Line::StartOver);
        self.calls.push(ScriptCall {
            op: called.0.clone(),
            input: if input.is_object() { input.clone() } else { json!({}) },
            call: called.2,
            made: Vec::new(),
            changed: None,
            named: Vec::new(),
        });
        self.called.push(called);
        Ok(json!({ "feature": null, "made": [] }))
    }

    /// Runs what a script ran, in another copy.
    pub(super) fn again(&mut self, called: Vec<Called>) -> Result<(), String> {
        for called in called {
            let input = serde_json::from_str(&called.1).map_err(|e| e.to_string())?;
            self.command(called, &input, None)?;
        }
        Ok(())
    }

    /// What the script left, or the first feature it left broken.
    pub(super) fn finish(mut self) -> Result<Left, Failure> {
        self.doc.set_assistant_mark(false);
        let left = self.doc.features.iter().filter(|f| broken(f)).find_map(|f| self.faults.remove(&f.id));
        match left {
            Some(fault) => Err(Failure { message: fault.message, line: fault.line }),
            None => Ok(Left {
                doc: self.doc,
                whole: self.whole,
                called: self.called,
                calls: self.calls,
                lines: self.lines,
                sizes: self.sizes,
            }),
        }
    }

    fn why(&self, id: FeatureId) -> String {
        plainly(&status_text(&self.doc, id))
    }

    /// Runs one command. A command that fails, or whose own feature does not build, leaves
    /// the copy as it was, so a script can catch the error and try something else. One that
    /// breaks another feature stands for now: a later command may repair it.
    fn command(&mut self, called: Called, input: &Value, line: Option<u32>) -> Result<Value, String> {
        if called.0 == "start_over" {
            return self.start_over(called, input);
        }
        let edited = input["feature"].as_str().or(input["sketch"].as_str()).map(str::to_owned);
        let command = line_of(&called).map_err(|e| plainly(&e))?;
        let (depth, active, ids) = (self.doc.undo_depth(), self.doc.active_body, self.doc.model().ids_given());
        let saved = self.run.clone();
        let had: Vec<(FeatureId, String)> = self.doc.features.iter().map(|f| (f.id, f.name.clone())).collect();
        let edited = match called.0.as_str() {
            // The part has one, so the command names none.
            "parting_plane" => self.doc.model().parting().map(|(id, _)| u64::from(id.0)),
            _ => edited.and_then(|name| feature_by_name(&self.doc, &name).ok()),
        };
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
            self.doc.rewind_ids(ids);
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
        let new = |id: &FeatureId| had.iter().all(|(had, _)| had != id);
        let named = self.doc.features.iter().filter(|f| !had.iter().any(|(id, name)| (*id, name) == (f.id, &f.name)));
        let gone = had.iter().filter(|(id, _)| self.doc.feature(*id).is_none());
        let named = named.map(|f| (model_id(f.id), f.name.clone()));
        let named = named.chain(gone.map(|(id, _)| (model_id(*id), String::new()))).collect();
        self.calls.push(ScriptCall {
            op: called.0.clone(),
            input: input.clone(),
            call: called.2,
            made: self.doc.features.iter().map(|f| f.id).filter(|id| new(id)).map(model_id).collect(),
            changed: edited.filter(|_| self.run.made.len() == saved.made.len()).map(model_id),
            named,
        });
        self.called.push(called);
        let name = |id: FeatureId| self.doc.feature(id).map(|f| f.name.clone());
        let made: Vec<String> = self.run.made[saved.made.len()..].iter().filter_map(|id| name(*id)).collect();
        Ok(json!({ "feature": made.last().cloned().or_else(|| edited.and_then(name)), "made": made }))
    }

    /// Declares a size: a named value of the part, within its limits.
    fn size(&mut self, input: Value, place: Place) -> Result<Value, String> {
        let line = place.line;
        let name = input["name"].as_str().unwrap_or_default().trim().to_owned();
        if !self.lines.iter().all(|line| matches!(line, Line::SetValue { .. } | Line::StartOver)) {
            return Err(format!("Declare the size {name} at the top of the script, before the first command."));
        }
        if self.sizes.iter().any(|size| size["name"] == name) {
            return Err(format!("The size {name} is declared twice."));
        }
        // A size a script works out is compared as it was meant: see `as_meant`.
        let written = input["value"].as_f64().ok_or("A size needs a number.")?;
        let value = as_meant(written);
        let label = input["label"].as_str().map(str::trim).filter(|label| !label.is_empty()).unwrap_or(&name);
        match (input["min"].as_f64().map(as_meant), input["max"].as_f64().map(as_meant)) {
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
        let choices: Vec<f64> = input["choices"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|choice| choice.as_f64().map(as_meant))
            .collect();
        if !choices.is_empty() && !choices.contains(&value) {
            let choices: Vec<String> = choices.iter().map(f64::to_string).collect();
            return Err(format!("{label} must be one of {}, not {value}.", choices.join(", ")));
        }
        let kept = if value == written { input["value"].clone() } else { json!(value) };
        let mut size = json!({
            "name": name, "value": kept, "min": input["min"], "max": input["max"], "label": input["label"], "line": line,
        });
        if !input["choices"].is_null() {
            size["choices"] = input["choices"].clone();
        }
        let set = json!({ "name": name, "expression": value.to_string() });
        self.command(("set_value".into(), set.to_string(), place.call), &set, line)?;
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

    fn feature(&self, query: &Value) -> Result<Option<soliddraft_model::FeatureId>, String> {
        feature_asked(&self.doc, query)
    }
}

fn feature_asked(doc: &Document, query: &Value) -> Result<Option<soliddraft_model::FeatureId>, String> {
    let Some(name) = query["feature"].as_str() else { return Ok(None) };
    let id = feature_by_name(doc, name).map_err(|e| plainly(&e))?;
    Ok(Some(model_id(id)))
}

/// The names of the edges a question finds.
pub(super) fn edges(doc: &Document, query: &Value) -> Result<Vec<String>, String> {
    let named = |name: &str| match faces_by_name(doc, name) {
        faces if faces.is_empty() => Err(format!("There is no face `{name}`.")),
        faces => Ok(faces),
    };
    let list = |key: &str| -> Result<Vec<Vec<FaceId>>, String> {
        query[key].as_array().into_iter().flatten().filter_map(Value::as_str).map(named).collect()
    };
    let face = match query["face"].as_str() {
        Some(name) => Some(face_by_name(doc, name).ok_or_else(|| format!("There is no face `{name}`."))?),
        None => None,
    };
    let (between, ends) = (list("between")?, list("ends_at")?);
    if !matches!(between.len(), 0 | 2) {
        return Err("Give the two faces the edge lies between.".into());
    }
    let mut found = doc.model().find_edges(&EdgeQuery {
        feature: feature_asked(doc, query)?,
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
    if !between.is_empty() || !ends.is_empty() {
        found.retain(|edge| {
            let Some((own, others)) = doc.model().edge_faces(*edge) else { return false };
            let separates = match (between.as_slice(), own.as_slice()) {
                ([], _) => true,
                ([a, b], [x, y]) => (a.contains(x) && b.contains(y)) || (a.contains(y) && b.contains(x)),
                _ => false,
            };
            separates && ends.iter().all(|end| end.iter().any(|face| others.contains(face)))
        });
    }
    Ok(found.into_iter().filter_map(|id| name_of_edge(doc, id)).collect())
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
    fn call(&mut self, name: &str, text: &str, place: Place) -> Result<String, String> {
        let function = functions::all().iter().find(|f| f.name == name).ok_or("There is no such function.")?;
        let input: Value = serde_json::from_str(text).map_err(|e| format!("The input can't be read: {e}."))?;
        soliddraft_assistant::tools::validate(&function.input, &input).map_err(|e| {
            format!("part.{name} was given the wrong input: {}.", e.replace("$.", "").replace("$: ", ""))
        })?;
        let answer = match function.kind {
            Kind::Command => self.command((name.into(), text.into(), place.call), &input, place.line),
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
                functions::SIZE => self.size(input, place),
                "faces" => self.faces(&input).map(|names| json!(names)),
                "edges" => edges(&self.doc, &input).map(|names| json!(names)),
                "face" => only("face", self.faces(&input)?),
                "edge" => only("edge", edges(&self.doc, &input)?),
                _ => Ok(super::report::measured(&self.doc)),
            },
        };
        answer.map(|answer| answer.to_string())
    }
}

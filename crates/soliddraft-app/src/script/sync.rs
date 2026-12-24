//! Keeps a part and the script that makes it in step.
//!
//! An edit in the app changes the part as it always does. [`write_back`] then finds what is
//! different from the part the script describes and changes the script's text to say the
//! same: a number where it is written, or a new line at the end for a new feature. When the
//! text can't say it, such as a hole a loop made, the edit is taken back and the user is told
//! which line to change. The changed script then runs on a copy. It has to make the edited
//! part, and what else it makes of the change, such as holes that follow a height, the part
//! takes over.
//!
//! Which number of a command to change is not guessed from its value. The command is run with
//! each of its numbers moved a little, which shows what each one does to the feature, and the
//! fewest numbers that explain the edit are solved for. So a radius given as a diameter, a
//! length measured from the middle and a command added later all work alike. The idea of
//! solving a program's constants for an edit of its output is from Chugh, Hempel, Spradlin and
//! Albers, "Programmatic and Direct Manipulation, Together at Last" (PLDI 2016).

use std::collections::{BTreeMap, HashMap};

use serde_json::{Value, json};
use soliddraft_document::DocumentId;
use soliddraft_model::values::Input;
use soliddraft_model::{self as model, Contents, PartScript, ScriptCall};
use soliddraft_script::Failure;
use soliddraft_script::edit::{self, Call, Edits, Kind, Node, Step, written};

use super::definition::{add_input, draw_input, near, number_changes, plain, same};
use super::write::{Asked, Writer, command_for, drive, line, material, statement, whole_for};
use super::{Found, How, Tried, attempt, job};
use crate::command_tools::Run;
use crate::document::{Document, FeatureKind, app_id};
use crate::state::{AppState, NoteKind};

const CONFIGURATIONS: &str =
    "This part is made by a script, which can't hold configurations yet. Remove the script to use them.";
const MOVED: &str = "The script sets the order of the features. Move their lines in the script.";
const STALE: &str = "The script's text has changed. Run it again.";
const TAKEN_BACK: &str = "The change was taken back, so the part and its script are as they were.";

/// How far the open part and its script are in step.
#[derive(Default)]
pub(crate) struct Sync {
    /// The open part, its revision and its edits when it was last looked at.
    seen: Option<(DocumentId, u64, u64)>,
    /// The last edit written into the script, until a run has checked it.
    waiting: Option<Following>,
}

/// An edit whose script still has to show that it makes the edited part.
#[derive(Clone, Debug)]
pub(crate) struct Following {
    /// The undo depth before the edit.
    depth: usize,
    source: String,
    edited: Vec<model::FeatureId>,
    gone: Vec<model::FeatureId>,
    values: Vec<String>,
}

/// An edit as the script now says it.
struct Back {
    script: PartScript,
    edited: Vec<model::FeatureId>,
    gone: Vec<model::FeatureId>,
    /// The named values the edit changed.
    values: Vec<String>,
}

/// What a part written as a script is told when the script makes something else.
pub(super) fn not_the_same(why: &str) -> String {
    format!("The part can't be saved as a script yet. {why}")
}

/// Whether two parts are the same to someone who uses them.
fn same_part(a: &Contents, b: &Contents) -> bool {
    let globals = |contents: &Contents| -> BTreeMap<String, String> {
        contents.values.globals().map(|(name, text)| (name.to_owned(), text.to_owned())).collect()
    };
    let drivers = |contents: &Contents| -> Vec<(Input, String)> {
        contents.values.drivers().map(|(input, text)| (input.clone(), text.to_owned())).collect()
    };
    let (one, other) = (drivers(a), drivers(b));
    a.features.len() == b.features.len()
        && a.features.iter().zip(&b.features).all(|(a, b)| a.id == b.id && same(a, b))
        && globals(a) == globals(b)
        && one.len() == other.len()
        && one.iter().all(|driver| other.contains(driver))
        && a.material == b.material
        && a.configurations == b.configurations
}

/// Keeps the script written for a part, once a run of it has made the same part.
pub(super) fn keep_written(doc: &mut Document, tried: &Tried) -> Result<(), String> {
    let (made, own) = (tried.scratch.model().contents(), doc.model().contents());
    // The run numbers the features itself. The part keeps its own numbers, which files that
    // use the part refer to.
    let ids: HashMap<_, _> = made.features.iter().map(|f| f.id).zip(own.features.iter().map(|f| f.id)).collect();
    let alike = made.features.len() == own.features.len()
        && made.features.iter().zip(&own.features).all(|(a, b)| a.name == b.name && a.suppressed == b.suppressed);
    if !alike {
        return Err(not_the_same("The script makes other features."));
    }
    let mut calls = tried.calls.clone();
    for call in &mut calls {
        for id in call.made.iter_mut().chain(&mut call.changed) {
            *id = *ids.get(id).ok_or_else(|| not_the_same("The script makes other features."))?;
        }
    }
    // With those numbers it has to make the very same part.
    let numbered = PartScript::new("", tried.source.clone(), calls);
    let before = doc.undo_depth();
    doc.keep_script(Some(numbered.clone()))?;
    let mut host = super::host::PartHost::new(doc, false, true);
    let ran = host.again(tried.called.clone()).and_then(|()| host.finish().map_err(|failure| failure.message));
    let checked = ran.and_then(|left| {
        if same_part(&left.doc.model().contents(), &own) {
            Ok(left)
        } else {
            Err("The script makes another part.".into())
        }
    });
    match checked {
        Ok(left) => {
            doc.adopt(left.doc.model(), Some(numbered), "Save as script")?;
            doc.group_undo(before, "Save as script".into());
            doc.note_step();
            Ok(())
        }
        Err(why) => {
            doc.take_back(before)?;
            Err(not_the_same(&why))
        }
    }
}

/// Writes what the app changed since the part and its script were in step into the script.
fn write_back(doc: &Document) -> Result<Option<Back>, String> {
    let Some((script, was)) = doc.model().script().and_then(|script| Some((script, script.described()?))) else {
        return Ok(None);
    };
    let now = doc.model().contents();
    if now.configurations != was.configurations {
        return Err(CONFIGURATIONS.into());
    }
    let calls = edit::outline(&script.source).map_err(|failure| failure.message)?;
    let times = edit::times(script.calls.iter().filter_map(|call| call.call));
    let mut text = Text { doc, script, calls, times, edits: Edits::default(), added: Vec::new() };
    let find = |id| was.features.iter().find(|f| f.id == id);
    let is_new = |f: &model::Feature| find(f.id).is_none();
    let gone: Vec<_> =
        was.features.iter().map(|f| f.id).filter(|id| now.features.iter().all(|f| f.id != *id)).collect();
    let left = was.features.iter().map(|f| f.id).filter(|id| !gone.contains(id));
    if !left.eq(now.features.iter().filter(|f| !is_new(f)).map(|f| f.id)) {
        return Err(MOVED.into());
    }
    // What formulas drive follows from the formulas, so it is no edit of its own.
    let base: Vec<_> = now.features.iter().map(|f| find(f.id).unwrap_or(f).clone()).collect();
    let base = if was.values == now.values { base } else { doc.model().driven(&base)? };
    let mut edited: Vec<_> = now.features.iter().filter(|f| is_new(f)).map(|f| f.id).collect();

    text.values(was, &now)?;
    for (old, feature) in base.iter().zip(&now.features).filter(|(old, new)| old != new) {
        if old.body != feature.body {
            return Err(text.by_hand(feature.id, &format!("The body {} is in", feature.name)));
        }
        if number_changes(&plain(&old.kind), &plain(&feature.kind)).is_none_or(|changes| !changes.is_empty()) {
            text.kind(old, feature)?;
        }
        if old.suppressed != feature.suppressed {
            text.suppressed(feature)?;
        }
        if old.name != feature.name {
            text.renamed(&old.name, feature)?;
        }
        edited.push(feature.id);
    }
    text.deleted(was, &gone)?;
    let mut at = 0;
    while at < now.features.len() {
        let count = now.features[at..].iter().take_while(|f| is_new(f)).count();
        if count > 0 {
            text.features(at, &now.features[at..at + count], now.features.get(at + count))?;
        }
        at += count.max(1);
    }
    text.drivers(was, &now)?;
    text.materials(was, &now)?;
    let same = |(name, text): &(&str, &str)| was.values.globals().any(|(other, old)| (other, old) == (*name, *text));
    let values = now.values.globals().filter(|value| !same(value)).map(|(name, _)| name.to_owned()).collect();
    Ok(Some(Back { script: text.done()?, edited, gone, values }))
}

/// The places where two values differ, each with the new value there, or none where the new
/// one has nothing.
fn differences(old: &Value, new: &Value, at: &mut Vec<Step>, out: &mut Vec<(Vec<Step>, Option<Value>)>) {
    match (old, new) {
        (Value::Object(a), Value::Object(b)) => {
            for key in a.keys().chain(b.keys().filter(|key| !a.contains_key(*key))) {
                at.push(Step::Field(key.clone()));
                match (a.get(key), b.get(key)) {
                    (Some(a), Some(b)) => differences(a, b, at, out),
                    (_, new) => out.push((at.clone(), new.cloned())),
                }
                at.pop();
            }
        }
        (Value::Array(a), Value::Array(b)) if a.len() == b.len() => {
            for (i, (a, b)) in a.iter().zip(b).enumerate() {
                at.push(Step::Item(i));
                differences(a, b, at, out);
                at.pop();
            }
        }
        (Value::Number(a), Value::Number(b))
            if near(a.as_f64().unwrap_or_default(), b.as_f64().unwrap_or_default()) => {}
        _ if old == new => {}
        _ => out.push((at.clone(), Some(new.clone()))),
    }
}

/// Every number in a value and where it is.
fn numbers(value: &Value, at: &mut Vec<Step>, out: &mut Vec<(Vec<Step>, f64)>) {
    match value {
        Value::Number(n) => out.push((at.clone(), n.as_f64().unwrap_or_default())),
        Value::Object(fields) => {
            for (key, value) in fields {
                at.push(Step::Field(key.clone()));
                numbers(value, at, out);
                at.pop();
            }
        }
        Value::Array(items) => {
            for (i, value) in items.iter().enumerate() {
                at.push(Step::Item(i));
                numbers(value, at, out);
                at.pop();
            }
        }
        _ => {}
    }
}

/// Puts a value at a place, or takes the field there away.
fn put(value: &mut Value, path: &[Step], new: Option<&Value>) {
    let Some((last, before)) = path.split_last() else { return };
    let place = before.iter().try_fold(value, |value, step| match step {
        Step::Field(name) => value.get_mut(name),
        Step::Item(index) => value.get_mut(*index),
    });
    match (place, last, new) {
        (Some(Value::Object(fields)), Step::Field(name), Some(new)) => {
            fields.insert(name.clone(), new.clone());
        }
        (Some(Value::Object(fields)), Step::Field(name), None) => {
            fields.remove(name);
        }
        (Some(Value::Array(items)), Step::Item(index), Some(new)) => {
            if let Some(item) = items.get_mut(*index) {
                *item = new.clone();
            }
        }
        _ => {}
    }
}

/// The value with the fewest decimals that is the same size as `value`.
fn shortest(value: f64) -> f64 {
    let rounded = |decimals: i32| (value * 10_f64.powi(decimals)).round() / 10_f64.powi(decimals);
    (0..=9).map(rounded).find(|short| near(*short, value)).unwrap_or(value)
}

/// The least-squares answer of `columns` times it is `wanted`, by elimination on the normal
/// equations. None when the columns say the same thing twice.
fn least_squares(columns: &[&Vec<f64>], wanted: &[f64]) -> Option<Vec<f64>> {
    let dot = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f64>();
    let n = columns.len();
    let mut rows: Vec<Vec<f64>> =
        columns.iter().map(|a| columns.iter().map(|b| dot(a, b)).chain([dot(a, wanted)]).collect()).collect();
    for i in 0..n {
        let pivot = (i..n).max_by(|a, b| rows[*a][i].abs().total_cmp(&rows[*b][i].abs()))?;
        rows.swap(i, pivot);
        let row = rows[i].clone();
        if row[i].abs() <= 1e-9 * dot(columns[i], columns[i]).max(1e-9) {
            return None;
        }
        for other in (0..n).filter(|other| *other != i) {
            let factor = rows[other][i] / row[i];
            rows[other].iter_mut().zip(&row).for_each(|(a, b)| *a -= factor * b);
        }
    }
    Some((0..n).map(|i| rows[i][n] / rows[i][i]).collect())
}

/// The fewest steps along `columns` that add up to `wanted`, by orthogonal matching pursuit:
/// the column that explains most of what is left goes in next, and all are solved again.
fn fewest_steps(columns: &[Vec<f64>], wanted: &[f64]) -> Option<Vec<(usize, f64)>> {
    let size = |v: &[f64]| v.iter().fold(0.0_f64, |most, x| most.max(x.abs()));
    // The next round measures again, so a step need only be right to a thousandth.
    let enough = size(wanted) * 1e-3;
    let (mut chosen, mut left): (Vec<usize>, Vec<f64>) = (Vec::new(), wanted.to_vec());
    let mut steps = Vec::new();
    while size(&left) > enough {
        let gain = |column: &Vec<f64>| {
            let (along, own) = column.iter().zip(&left).fold((0.0, 0.0), |(a, o), (c, l)| (a + c * l, o + c * c));
            if own > 0.0 { along * along / own } else { 0.0 }
        };
        let open = (0..columns.len()).filter(|i| !chosen.contains(i) && gain(&columns[*i]) > 0.0);
        chosen.push(open.max_by(|a, b| gain(&columns[*a]).total_cmp(&gain(&columns[*b])))?);
        let picked: Vec<&Vec<f64>> = chosen.iter().map(|i| &columns[*i]).collect();
        steps = least_squares(&picked, wanted)?;
        left = wanted.to_vec();
        for (column, step) in picked.iter().zip(&steps) {
            left.iter_mut().zip(column.iter()).for_each(|(left, c)| *left -= c * step);
        }
    }
    Some(chosen.into_iter().zip(steps).collect())
}

/// How often the numbers behind an edit are measured again before giving up.
const ROUNDS: usize = 8;

fn field(name: &str) -> Vec<Step> {
    vec![Step::Field(name.to_owned())]
}

/// The script's text while an edit goes into it.
struct Text<'d> {
    doc: &'d Document,
    script: &'d PartScript,
    calls: Vec<Call>,
    /// How often each call ran.
    times: HashMap<u32, usize>,
    edits: Edits,
    added: Vec<Added>,
}

/// New statements and the commands they run.
struct Added {
    /// The place in the text and in the script's commands they go before; none is the end.
    before: Option<(usize, usize)>,
    statements: Vec<String>,
    calls: Vec<ScriptCall>,
}

/// The commands that make a feature what it is, by their place in the script, each with what
/// it is given: the one that made it first, then those that changed it.
type Behind = Vec<(usize, Value)>;

/// A change to what a command is given.
type Change = (usize, Vec<Step>, Option<Value>);

impl Text<'_> {
    /// The place in the script's commands of the one that made a feature.
    fn maker(&self, id: model::FeatureId) -> Result<usize, String> {
        let made = self.script.calls.iter().rposition(|call| call.made.contains(&id));
        made.ok_or_else(|| "The script does not say where this feature comes from. Run the script again.".into())
    }

    fn line(&self, command: usize) -> u32 {
        let call = self.script.calls[command].call.and_then(|call| self.calls.get(call as usize));
        call.map_or(1, |call| call.line)
    }

    /// What is told when the user has to change the script.
    fn by_hand(&self, id: model::FeatureId, what: &str) -> String {
        match self.maker(id) {
            Ok(command) => worked_out(what, self.line(command)),
            Err(why) => why,
        }
    }

    /// The call of the text that ran a command, when it ran only that.
    fn call(&self, command: usize, name: &str) -> Result<&Call, String> {
        let index = self.script.calls[command].call.ok_or_else(|| {
            format!("{name} comes from a call inside another one, so it can't be changed here. Change the script.")
        })?;
        let call = self.calls.get(index as usize).ok_or(STALE)?;
        if self.times.get(&index).is_some_and(|times| *times > 1) {
            let line = call.line;
            return Err(format!(
                "{name} comes from a step the script repeats, so it can't be changed here. Change line {line} of the script."
            ));
        }
        Ok(call)
    }

    /// Puts a value into what a command is given.
    fn set(&mut self, command: usize, name: &str, path: &[Step], value: Option<&Value>) -> Result<(), String> {
        let call = self.call(command, name)?.clone();
        let part = match path.first() {
            Some(Step::Field(field)) => format!("{name}'s {}", field.replace('_', " ")),
            _ => name.to_owned(),
        };
        let node = call.arguments.first().ok_or_else(|| worked_out(&part, call.line))?;
        self.edits.set(&self.script.source, node, path, value).map_err(|line| worked_out(&part, line))
    }

    /// The last command of one kind that changed a feature.
    fn last(&self, id: model::FeatureId, is: impl Fn(&ScriptCall) -> bool) -> Option<usize> {
        self.script.calls.iter().rposition(|call| call.changed == Some(id) && is(call))
    }

    /// Adds a statement at the end of the script.
    fn add(&mut self, op: &str, input: Value, changed: Option<model::FeatureId>) {
        let statements = vec![statement(self.doc, op, &input)];
        let calls = vec![ScriptCall { op: op.into(), input, call: None, made: Vec::new(), changed }];
        self.added.push(Added { before: None, statements, calls });
    }

    /// Writes new features, the first of which is number `at` in the tree, before `next`.
    fn features(&mut self, at: usize, new: &[model::Feature], next: Option<&model::Feature>) -> Result<(), String> {
        let before = next.map(|next| self.place_before(at, next)).transpose()?;
        let mut writer = Writer::new(self.doc.first(at));
        for feature in new {
            writer.feature(self.doc, app_id(feature.id))?;
        }
        self.added.push(Added { before, statements: writer.statements, calls: writer.calls });
        Ok(())
    }

    /// Where a line goes that makes a feature just before `next`, number `at` in the tree:
    /// before the statement that makes it, when that makes nothing from further up.
    fn place_before(&self, at: usize, next: &model::Feature) -> Result<(usize, usize), String> {
        let maker = self.maker(next.id)?;
        let outer = |call: &ScriptCall| Some(&self.calls.get(call.call? as usize)?.outer);
        let commands = &self.script.calls;
        let statement = outer(&commands[maker]).ok_or(STALE)?;
        let first = commands.iter().position(|call| outer(call) == Some(statement)).unwrap_or(maker);
        let earlier = |id: &model::FeatureId| self.doc.index_of(app_id(*id)).is_some_and(|index| index < at);
        if commands[first..].iter().any(|call| outer(call) == Some(statement) && call.made.iter().any(earlier)) {
            return Err(format!(
                "One step of the script makes {} and what is above it, so nothing goes between them. Change line {} of the script.",
                next.name,
                self.line(maker)
            ));
        }
        Ok((statement.start, first))
    }

    /// Takes out the statement a command is in, when every command in it passes `goes`.
    fn remove(&mut self, command: usize, goes: impl Fn(&ScriptCall) -> bool) -> bool {
        let of = |call: &ScriptCall| call.call.and_then(|call| self.calls.get(call as usize));
        let Some(statement) = of(&self.script.calls[command]).and_then(|call| call.statement.clone()) else {
            return false;
        };
        let inside = |call: &&ScriptCall| of(call).is_some_and(|call| call.statement.as_ref() == Some(&statement));
        if !self.script.calls.iter().filter(inside).all(goes) {
            return false;
        }
        self.edits.remove(&self.script.source, statement)
    }

    fn renamed(&mut self, old: &str, feature: &model::Feature) -> Result<(), String> {
        let name = json!(feature.name);
        match self.last(feature.id, |call| call.op == "rename") {
            Some(command) => self.set(command, old, &field("name"), Some(&name))?,
            None => {
                self.add("rename", json!({ "feature": old, "name": name }), Some(feature.id));
                return Ok(());
            }
        }
        // Every other line knows it by the new name.
        let (own, faces) = (Value::from(old), format!("{old} · "));
        let mut texts = Vec::new();
        for call in &self.calls {
            call.arguments.iter().for_each(|node| collect(node, "", &mut texts));
        }
        for (key, node, text) in texts {
            let new = match text.strip_prefix(&faces) {
                Some(face) => format!("{} · {face}", feature.name),
                // Any field but those that give a name or say something else in words.
                None if own == *text && !matches!(key, "name" | "to" | "material" | "expression") => {
                    feature.name.clone()
                }
                None => continue,
            };
            self.edits.replace(node.range.clone(), written(&json!(new), 0));
        }
        Ok(())
    }

    fn suppressed(&mut self, feature: &model::Feature) -> Result<(), String> {
        let value = json!(feature.suppressed);
        match self.last(feature.id, |call| call.op == "suppress") {
            Some(command) => self.set(command, &feature.name, &field("suppressed"), Some(&value)),
            None => {
                self.add("suppress", json!({ "feature": feature.name, "suppressed": value }), Some(feature.id));
                Ok(())
            }
        }
    }

    fn deleted(&mut self, was: &Contents, gone: &[model::FeatureId]) -> Result<(), String> {
        let about = |call: &ScriptCall| {
            let mut ids = call.made.iter().chain(&call.changed).peekable();
            ids.peek().is_some() && ids.all(|id| gone.contains(id))
        };
        let commands: Vec<usize> = (0..self.script.calls.len()).filter(|i| about(&self.script.calls[*i])).collect();
        let edits = self.edits.clone();
        if commands.iter().all(|command| self.remove(*command, about)) {
            return Ok(());
        }
        // Something reads what one of them returns, so it goes at the end instead.
        self.edits = edits;
        for id in gone.iter().rev() {
            let Some(feature) = was.features.iter().find(|f| f.id == *id) else { continue };
            let read = |f: &model::Feature| gone.contains(&f.id) && f.kind.dependencies().contains(id);
            let own = matches!(feature.kind, model::FeatureKind::Sketch(_));
            if !own || !was.features.iter().any(read) {
                self.add("delete_feature", json!({ "feature": feature.name }), Some(*id));
            }
        }
        Ok(())
    }

    fn values(&mut self, was: &Contents, now: &Contents) -> Result<(), String> {
        let old: BTreeMap<&str, &str> = was.values.globals().collect();
        let new: Vec<(&str, &str)> = now.values.globals().collect();
        for (name, expression) in &new {
            if old.get(name) == Some(expression) {
                continue;
            }
            let size = self.calls.iter().find(|call| call.name == "size" && is_text(call.arguments.first(), name));
            if let Some(size) = size {
                let number = expression.trim().parse::<f64>().ok().filter(|number| number.is_finite());
                let (Some(number), Some(node)) = (number, size.arguments.get(1)) else {
                    return Err(format!(
                        "The script declares {name} as a plain number on line {}, so it can't be a formula.",
                        size.line
                    ));
                };
                let (line, node) = (size.line, node.clone());
                let put = self.edits.set(&self.script.source, &node, &[], Some(&json!(number)));
                put.map_err(|_| worked_out(name, line))?;
                continue;
            }
            let input = json!({ "name": name, "expression": expression });
            let is = |call: &ScriptCall| call.op == "set_value" && call.input["name"] == **name;
            match self.script.calls.iter().rposition(is) {
                Some(command) => self.set(command, name, &field("expression"), Some(&json!(expression)))?,
                None => self.add("set_value", input, None),
            }
        }
        for name in old.keys().filter(|name| new.iter().all(|(new, _)| new != *name)) {
            let is = |call: &ScriptCall| call.op == "set_value" && call.input["name"] == **name;
            let command = self.script.calls.iter().rposition(is);
            if !command.is_some_and(|command| self.remove(command, is)) {
                return Err(format!("The script declares {name}. Rename or remove it in the script."));
            }
        }
        Ok(())
    }

    fn drivers(&mut self, was: &Contents, now: &Contents) -> Result<(), String> {
        let old: Vec<(&Input, &str)> = was.values.drivers().collect();
        let new: Vec<(&Input, &str)> = now.values.drivers().collect();
        let known = |id| was.features.iter().any(|f| f.id == id) && now.features.iter().any(|f| f.id == id);
        let asked = |call: &ScriptCall, wanted: &Value| {
            call.op == "drive" && ["dimension", "parameter"].iter().all(|key| call.input[*key] == wanted[*key])
        };
        for (input, expression) in new.iter().filter(|driver| !old.contains(driver)) {
            let wanted =
                drive(self.doc, input, expression).ok_or("This formula can't be written in the script yet.")?;
            match self.last(input.feature(), |call| asked(call, &wanted)) {
                Some(command) => self.set(command, "The formula", &field("expression"), Some(&json!(expression)))?,
                None => self.add("drive", wanted, Some(input.feature())),
            }
        }
        for (input, _) in old.iter().filter(|(input, _)| new.iter().all(|(other, _)| other != input)) {
            if !known(input.feature()) {
                continue;
            }
            let wanted = drive(self.doc, input, "").unwrap_or_default();
            let command = self.last(input.feature(), |call| asked(call, &wanted));
            if !command.is_some_and(|command| self.remove(command, |call| asked(call, &wanted))) {
                let line = command.map_or(1, |command| self.line(command));
                return Err(worked_out("This formula", line));
            }
        }
        Ok(())
    }

    fn materials(&mut self, was: &Contents, now: &Contents) -> Result<(), String> {
        for assigned in now.material.iter().filter(|assigned| !was.material.contains(assigned)) {
            let input = material(self.doc, assigned);
            let is = |call: &ScriptCall| call.op == "set_material" && call.input.get("body") == input.get("body");
            let Some(command) = self.script.calls.iter().rposition(is) else {
                self.add("set_material", input, None);
                continue;
            };
            let mut changes = Vec::new();
            differences(&self.script.calls[command].input, &input, &mut Vec::new(), &mut changes);
            for (path, value) in changes {
                self.set(command, "The material", &path, value.as_ref())?;
            }
        }
        let bodies = |contents: &Contents| contents.material.iter().map(|m| m.body).collect::<Vec<_>>();
        for body in bodies(was).into_iter().filter(|body| !bodies(now).contains(body)) {
            let name = body.map_or(Value::Null, |body| json!(self.doc.plain_body_name(body)));
            let is = |call: &ScriptCall| call.op == "set_material" && call.input["body"] == name;
            let command = self.script.calls.iter().rposition(is);
            if !command.is_some_and(|command| self.remove(command, is)) {
                let line = command.map_or(1, |command| self.line(command));
                return Err(worked_out("The material", line));
            }
        }
        Ok(())
    }

    /// Writes a feature's new definition where the old one is written.
    fn kind(&mut self, old: &model::Feature, new: &model::Feature) -> Result<(), String> {
        let maker = self.maker(new.id)?;
        self.call(maker, &new.name)?;
        let index = self.doc.index_of(app_id(new.id)).ok_or("no such feature")?;
        let before = self.doc.first(index);
        let of = |(i, call): (usize, &ScriptCall)| (i, call.input.clone());
        let later = |(_, call): &(usize, &ScriptCall)| call.changed == Some(new.id) && call.op.starts_with("edit_");
        let commands = || self.script.calls.iter().enumerate();
        let behind: Behind = commands().filter(|(i, _)| *i == maker).chain(commands().filter(later)).map(of).collect();
        let changes = match self.said(&before, &behind, old, new) {
            Some(changes) => Some(changes),
            None => self.solved(&before, &behind, new),
        };
        if let Some(changes) = changes {
            for (command, path, value) in changes {
                self.set(command, &new.name, &path, value.as_ref())?;
            }
            return Ok(());
        }
        // The command that is there can't say it. One that can takes its place, where nothing
        // in it is worked out.
        let call = self.call(maker, &new.name)?.clone();
        if behind.len() > 1 || !call.arguments.first().is_some_and(written_out) {
            return Err(self.by_hand(new.id, &new.name));
        }
        let ways = [
            command_for(&before, &FeatureKind::from_model(&new.kind), true),
            whole_for(&before, &new.kind, new.body).ok(),
            add_input(&before, &new.kind, new.body).ok().map(|input| ("add", input)),
        ];
        let is_it = |(op, input): &Asked| {
            let made = made(&before, &[(*op, input)]);
            made.is_some_and(|made| number_changes(&made, &plain(&new.kind)).is_some_and(|left| left.is_empty()))
        };
        let (op, input) = ways.into_iter().flatten().find(is_it).ok_or_else(|| self.by_hand(new.id, &new.name))?;
        let text = statement(&before, op, &input);
        self.edits.replace(call.range.clone(), text.trim_end_matches(';').to_owned());
        Ok(())
    }

    /// What the commands behind a feature make, given these inputs.
    fn outcome(&self, before: &Document, behind: &Behind) -> Option<Value> {
        let commands: Vec<(&str, &Value)> =
            behind.iter().map(|(i, input)| (self.script.calls[*i].op.as_str(), input)).collect();
        made(before, &commands)
    }

    /// The changes between how the feature's own command would say it before and now, when they
    /// make the feature: a flag, a pick or a number of its own.
    fn said(
        &self,
        before: &Document,
        behind: &Behind,
        old: &model::Feature,
        new: &model::Feature,
    ) -> Option<Vec<Change>> {
        let (maker, _) = behind.first()?;
        let op = self.script.calls[*maker].op.as_str();
        let asked = |kind: &model::FeatureKind| -> Option<Asked> {
            match (op, kind) {
                ("add", _) => add_input(before, kind, new.body).ok().map(|input| ("add", input)),
                ("draw", model::FeatureKind::Sketch(sketch)) => {
                    draw_input(before, sketch).ok().map(|input| ("draw", input))
                }
                _ => command_for(before, &FeatureKind::from_model(kind), true),
            }
        };
        let ((a, was), (b, is)) = asked(&old.kind).zip(asked(&new.kind))?;
        if (a, b) != (op, op) {
            return None;
        }
        let mut found = Vec::new();
        differences(&was, &is, &mut Vec::new(), &mut found);
        // A field that a later command gives again counts there.
        let setter = |path: &[Step]| match path.first() {
            Some(Step::Field(key)) => {
                behind[1..].iter().rev().find(|(_, input)| input.get(key).is_some()).map_or(*maker, |(i, _)| *i)
            }
            _ => *maker,
        };
        let changes: Vec<Change> = found.into_iter().map(|(path, value)| (setter(&path), path, value)).collect();
        let mut changed = behind.clone();
        for (command, path, value) in &changes {
            let input = changed.iter_mut().find(|(i, _)| i == command).map(|(_, input)| input)?;
            put(input, path, value.as_ref());
        }
        let made = self.outcome(before, &changed)?;
        number_changes(&made, &plain(&new.kind)).filter(|left| left.is_empty()).map(|_| changes)
    }

    /// The numbers to change in the commands behind a feature so that they make it, found from
    /// what each number does to it. None when no numbers do.
    fn solved(&self, before: &Document, behind: &Behind, new: &model::Feature) -> Option<Vec<Change>> {
        let wanted = plain(&new.kind);
        let flat = |value: &Value| -> Vec<f64> {
            let mut out = Vec::new();
            numbers(value, &mut Vec::new(), &mut out);
            out.into_iter().map(|(_, number)| number).collect()
        };
        let mut behind = behind.clone();
        let mut places: Vec<(usize, Vec<Step>, f64)> = Vec::new();
        for (at, (_, input)) in behind.iter().enumerate() {
            let mut own = Vec::new();
            numbers(input, &mut Vec::new(), &mut own);
            places.extend(own.into_iter().map(|(path, number)| (at, path, number)));
        }
        let mut now: Vec<f64> = places.iter().map(|(.., number)| *number).collect();
        for _ in 0..ROUNDS {
            let made = self.outcome(before, &behind)?;
            if number_changes(&made, &wanted)?.is_empty() {
                let changed = places.iter().zip(&now).filter(|((.., was), is)| !near(*was, **is));
                let change = |((at, path, _), is): (&(usize, Vec<Step>, f64), &f64)| {
                    (behind[*at].0, path.clone(), Some(json!(shortest(*is))))
                };
                return Some(changed.map(change).collect());
            }
            let base = flat(&made);
            let left: Vec<f64> = flat(&wanted).iter().zip(&base).map(|(wanted, is)| wanted - is).collect();
            let columns: Vec<Vec<f64>> = places
                .iter()
                .zip(&now)
                .map(|((at, path, _), number)| {
                    // A count takes only whole steps.
                    [number.abs().max(1.0) * 1e-3, 1.0]
                        .into_iter()
                        .find_map(|step| {
                            let mut moved = behind.clone();
                            put(&mut moved[*at].1, path, Some(&json!(number + step)));
                            let moved = self.outcome(before, &moved)?;
                            number_changes(&made, &moved)?;
                            Some(flat(&moved).iter().zip(&base).map(|(is, was)| (is - was) / step).collect())
                        })
                        .unwrap_or_else(|| vec![0.0; base.len()])
                })
                .collect();
            for (place, step) in fewest_steps(&columns, &left)? {
                now[place] = shortest(now[place] + step);
                let (at, path, _) = &places[place];
                put(&mut behind[*at].1, path, Some(&json!(now[place])));
            }
        }
        None
    }

    /// The script with the changes made.
    fn done(mut self) -> Result<PartScript, String> {
        let source = &self.script.source;
        for added in &self.added {
            if let Some((at, _)) = added.before {
                self.edits.insert(source, at, &added.statements.join("\n"));
            }
        }
        let mut source = self.edits.apply(source);
        let mut calls = self.script.calls.clone();
        // The last place first, so the places before it stay true.
        self.added.sort_by_key(|added| std::cmp::Reverse(added.before.map(|(_, command)| command)));
        for added in &self.added {
            if let Some((_, command)) = added.before {
                calls.splice(command..command, added.calls.iter().cloned());
            }
        }
        for added in self.added.into_iter().filter(|added| added.before.is_none()) {
            source.truncate(source.trim_end().len());
            source += &format!("\n{}\n", added.statements.join("\n"));
            calls.extend(added.calls);
        }
        edit::outline(&source).map_err(|_| "This change can't be written in the script yet.".to_owned())?;
        Ok(PartScript::new(self.script.name.clone(), source, calls))
    }
}

/// What commands make of the part `before` them: the first makes a feature, and the others
/// change that one.
fn made(before: &Document, commands: &[(&str, &Value)]) -> Option<Value> {
    let mut copy = before.scratch();
    let mut run = Run::after(&copy);
    let mut own: Option<String> = None;
    for (op, input) in commands {
        let mut input = (*input).clone();
        if let Some(name) = &own {
            let key = if input["feature"].is_string() { "feature" } else { "sketch" };
            input[key] = json!(name);
        }
        line(op, &input).ok()?.run(&mut copy, &mut run).ok()?;
        own = run.made.first().and_then(|id| copy.feature(*id)).map(|f| f.name.clone());
    }
    let id = *run.made.first()?;
    copy.model().feature(crate::document::model_id(id)).map(|f| plain(&f.kind))
}

/// Whether an argument is written out, but for questions that find faces and edges, which are
/// written again.
fn written_out(node: &Node) -> bool {
    match &node.kind {
        Kind::Plain(_) => true,
        Kind::List(items) => items.iter().all(written_out),
        Kind::Fields { fields, open } => !open && fields.iter().all(|(_, node)| written_out(node)),
        Kind::Asked(name, given) => super::functions::finds(name) && given.iter().all(written_out),
        Kind::Named(_) | Kind::Worked => false,
    }
}

/// Every text in an argument, with the field it is in.
fn collect<'n>(node: &'n Node, key: &'n str, out: &mut Vec<(&'n str, &'n Node, &'n str)>) {
    match &node.kind {
        Kind::Plain(Value::String(text)) => out.push((key, node, text)),
        Kind::List(items) => items.iter().for_each(|item| collect(item, key, out)),
        Kind::Fields { fields, .. } => fields.iter().for_each(|(key, node)| collect(node, key, out)),
        _ => {}
    }
}

fn is_text(node: Option<&Node>, text: &str) -> bool {
    node.is_some_and(|node| node.kind == Kind::Plain(Value::from(text)))
}

fn worked_out(what: &str, line: u32) -> String {
    format!("{what} is worked out in the script, so it can't be changed here. Change line {line} of the script.")
}

/// Writes the edit into the script as part of the edit's own undo step. None when the script
/// already says it. A refused edit is taken back.
fn write(doc: &mut Document) -> Result<Option<Following>, String> {
    let depth = doc.step_depth().min(doc.undo_depth().saturating_sub(1));
    let back = match write_back(doc) {
        Ok(back) => back,
        Err(why) => {
            doc.take_back(depth)?;
            return Err(format!("{why} The part is unchanged."));
        }
    };
    let Some(Back { script, edited, gone, values }) = back else { return Ok(None) };
    if doc.model().script().is_some_and(|old| old.source == script.source) {
        doc.mark_in_step();
        return Ok(None);
    }
    let label = doc.undo_label().unwrap_or("Edit").to_owned();
    let source = script.source.clone();
    doc.keep_script(Some(script))?;
    doc.group_undo(depth.min(doc.undo_depth() - 1), label);
    Ok(Some(Following { depth, source, edited, gone, values }))
}

/// Takes what the changed script made: it has to be the part as it was edited, and brings
/// along what follows from the change.
fn take(doc: &mut Document, following: &Following, ran: Result<Tried, Failure>) -> Result<(), String> {
    // Undone or replaced in the meantime, so nobody asks any more.
    if doc.model().script().is_none_or(|script| script.source != following.source) {
        return Ok(());
    }
    let refuse = |doc: &mut Document, why: String| {
        doc.take_back(following.depth)?;
        Err(format!("{why} {TAKEN_BACK}"))
    };
    let tried = match ran {
        Ok(tried) => tried,
        Err(failure) => return refuse(doc, format!("The script does not run with this change. {failure}")),
    };
    let made = tried.scratch.model().contents();
    let Some(wanted) = doc.model().script().and_then(PartScript::described).cloned() else { return Ok(()) };
    let of = |contents: &Contents, id| contents.features.iter().find(|f| f.id == id).cloned();
    for id in &following.edited {
        let Some(wanted) = of(&wanted, *id) else { continue };
        if !of(&made, *id).is_some_and(|made| same(&made, &wanted)) {
            return refuse(doc, format!("The script makes {} another way than you changed it.", wanted.name));
        }
    }
    let kept: BTreeMap<&str, &str> = made.values.globals().collect();
    for (name, text) in wanted.values.globals().filter(|(name, _)| following.values.iter().any(|own| own == name)) {
        if !same_text(kept.get(name).copied(), text) {
            return refuse(doc, format!("The script gives {name} another value than you did."));
        }
    }
    if following.gone.iter().any(|id| of(&made, *id).is_some()) || made.material != wanted.material {
        return refuse(doc, "The script does not follow this change.".into());
    }
    // A newer edit is written into the script next, and the run that checks it brings along
    // what follows from both.
    if same_part(&made, &wanted) || !doc.model().in_step() {
        doc.script_checked(tried.calls);
        return Ok(());
    }
    let name = doc.model().script().map(|script| script.name.clone()).unwrap_or_default();
    let label = doc.undo_label().unwrap_or("Edit").to_owned();
    doc.adopt(tried.scratch.model(), Some(tried.script(&name)), &label)?;
    doc.group_undo(following.depth, label);
    Ok(())
}

/// A script nobody has checked against the part yet, such as after an undo or a redo: what
/// was written last, or the script as it is.
fn unchecked(doc: &Document, waiting: Option<Following>) -> Option<Following> {
    let script = doc.model().script().filter(|script| !script.checked())?;
    let depth = doc.undo_depth().saturating_sub(1);
    Some(waiting.filter(|following| following.source == script.source).unwrap_or_else(|| Following {
        depth,
        source: script.source.clone(),
        edited: Vec::new(),
        gone: Vec::new(),
        values: Vec::new(),
    }))
}

fn same_text(a: Option<&str>, b: &str) -> bool {
    let number = |text: &str| text.trim().parse::<f64>().ok();
    a.is_some_and(|a| a == b || number(a).zip(number(b)).is_some_and(|(a, b)| near(a, b)))
}

const RERUN: How = How { assistant: false, fresh: true };

/// Brings the part's script in step with the part before it returns, for a command line or an
/// MCP client. A change the script can't follow is taken back and says why.
pub fn follow_now(doc: &mut Document) -> Result<(), String> {
    let following = if doc.model().in_step() { unchecked(doc, None) } else { write(doc)? };
    let taken = match following {
        Some(following) => {
            let ran = attempt(doc, &following.source, RERUN, &|| false);
            take(doc, &following, ran)
        }
        None => Ok(()),
    };
    doc.note_step();
    taken
}

/// Keeps the open part and its script in step while the window runs, without holding it.
pub(super) fn follow(state: &mut AppState) {
    let doc = &state.doc;
    let now = (doc.instance(), doc.revision(), doc.edits);
    if state.script.sync.seen == Some(now) || state.script.job.is_some() {
        return;
    }
    let in_step = doc.model().in_step();
    if settled_now(state) {
        state.script.sync = Sync { seen: Some(now), waiting: None };
        state.doc.note_step();
        return;
    }
    // An open sketch or form is not an edit yet, and an edit that still builds is not done.
    if state.in_sketch() || state.editor.is_some() || doc.proof_pending() {
        return;
    }
    let following = if in_step { Ok(unchecked(doc, state.script.sync.waiting.take())) } else { write(&mut state.doc) };
    state.doc.note_step();
    match following {
        Ok(Some(following)) => {
            let source = following.source.clone();
            state.script.sync.waiting = Some(following.clone());
            if let Err(why) = job::start(state, &source, job::Whose::Follow(following), true) {
                state.note(why, NoteKind::Error);
            }
        }
        Ok(None) => {}
        Err(why) => refused(state, why),
    }
}

/// Whether the open part and its script are in step, and a run has shown it.
pub(super) fn settled_now(state: &AppState) -> bool {
    let model = state.doc.model();
    model.in_step() && model.script().is_none_or(PartScript::checked)
}

/// Takes the answer of a run that [`follow`] started.
pub(super) fn settled(state: &mut AppState, following: &Following, ran: Result<Tried, Failure>) {
    // What is open holds the part as it is. The script runs again once it is closed.
    if state.in_sketch() || state.editor.is_some() {
        return;
    }
    let before = Found::of(&state.doc);
    if let Err(why) = take(&mut state.doc, following, ran) {
        refused(state, why);
    }
    // A script file being chosen meanwhile was asked for on this part, not on another.
    if state.script.asked == Some(before) {
        state.script.asked = Some(Found::of(&state.doc));
    }
}

fn refused(state: &mut AppState, why: String) {
    #[cfg(target_arch = "wasm32")]
    crate::web::show_script(&json!({ "failed": why, "line": null }));
    state.script.last = Some(json!({ "failed": why, "line": null }));
    state.note = Some(crate::state::Note {
        text: why,
        kind: NoteKind::Error,
        at: web_time::Instant::now(),
        report: false,
        plain: true,
    });
}

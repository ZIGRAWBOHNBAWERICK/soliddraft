//! Finds the script text that says what an edit in the app did.
//!
//! The edit is the difference between the part the script describes and the part now. For a
//! feature that changed, the commands behind it run again on a copy, and what they are given
//! is changed until they make the feature. Which number of a command to change is not guessed
//! from its value. The command is run with each of its numbers moved a little, which shows
//! what each one does to the feature, and the fewest numbers that explain the edit are solved
//! for. So a radius given as a diameter, a length measured from the middle and a command added
//! later all work alike. The idea of solving a program's constants for an edit of its output
//! is from Chugh, Hempel, Spradlin and Albers, "Programmatic and Direct Manipulation, Together
//! at Last" (PLDI 2016). The copies build no body: a definition does not depend on one.
//!
//! What the commands are given then differs from what they were given in some places, and
//! only those places of the text change: a number, a field, an item of a list.
//!
//! Nothing here is trusted. [`super::sync`] runs the new text and compares all that it makes
//! with the edited part.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde_json::{Value, json};
use soliddraft_model::pairing::{aligned, alike, near};
use soliddraft_model::values::Input;
use soliddraft_model::{self as model, Contents, FeatureId, PartScript, ScriptCall};
use soliddraft_script::edit::{self, Call, Change, Edits, Item, Kind, Node, Outline, Step, What};

use super::definition::{add_input, draw_input, number_changes, plain, same};
use super::write::{Asked, PICKS, Writer, command_for, drive, line, material, shown_edges, statement, whole_for};
use crate::command_tools::Run;
use crate::document::{Document, FeatureKind, app_id};

const CONFIGURATIONS: &str =
    "This part is made by a script, which can't hold configurations yet. Remove the script to use them.";
const MOVED: &str = "The script sets the order of the features. Move their lines in the script.";
const STALE: &str = "The script does not say where this comes from. Change the script.";
pub(super) const UNSAID: &str = "This change can't be written in the script yet.";
/// What a search that somebody stopped answers.
pub(super) const STOPPED: &str = "stopped";

/// How the features the user deleted leave the script.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Way {
    /// The statements that make them go.
    Lines,
    /// They are made and then deleted, at the end: for one whose statement something reads, or
    /// after which the rest would be another part.
    AtEnd,
}

/// An edit as new script text, and what the edit is.
pub(super) struct Back {
    pub source: String,
    /// The ids of the features the text should make, in the order it makes them.
    pub plan: Vec<FeatureId>,
    /// The features the user added or changed.
    pub edited: BTreeSet<FeatureId>,
    /// The features the user deleted.
    pub gone: BTreeSet<FeatureId>,
    /// The named values the user changed.
    pub values: BTreeSet<String>,
    /// Whether something a command is given, or a size, changed. The script may work out
    /// other things from it. Without, nothing but the edit itself may change.
    pub flows: bool,
}

/// Writes the edit that made `was`, the part `script` describes, into `doc`. None when it
/// changed nothing a script says.
pub(super) fn write_back(
    doc: &Document,
    script: &PartScript,
    was: &Contents,
    way: Way,
    stopped: &dyn Fn() -> bool,
) -> Result<Option<Back>, String> {
    let now = doc.model().contents();
    if now.configurations != was.configurations {
        return Err(CONFIGURATIONS.into());
    }
    let outline = edit::outline(&script.source).map_err(|failure| failure.message)?;
    let edits = Edits::new(&script.source, &outline, super::functions::finds);
    let times = edit::times(script.calls.iter().filter_map(|call| call.call));
    let mut text = Text {
        doc,
        script,
        now: &now,
        outline: &outline,
        times,
        edits,
        end: Vec::new(),
        changes: BTreeMap::new(),
        removed: BTreeSet::new(),
        inserted: Vec::new(),
        flows: false,
        stopped,
    };
    let find = |id| was.features.iter().find(|f| f.id == id);
    let is_new = |f: &model::Feature| find(f.id).is_none();
    let gone: BTreeSet<_> =
        was.features.iter().map(|f| f.id).filter(|id| now.features.iter().all(|f| f.id != *id)).collect();
    let left = was.features.iter().map(|f| f.id).filter(|id| !gone.contains(id));
    if !left.eq(now.features.iter().filter(|f| !is_new(f)).map(|f| f.id)) {
        return Err(MOVED.into());
    }
    let mut edited: BTreeSet<_> = now.features.iter().filter(|f| is_new(f)).map(|f| f.id).collect();
    let drivers = |contents: &Contents, id: FeatureId| -> Vec<(Input, String)> {
        let own = contents.values.drivers().filter(|(input, _)| input.feature() == id);
        own.map(|(input, text)| (input.clone(), text.to_owned())).collect()
    };
    for (old, feature) in now.features.iter().filter_map(|f| Some((find(f.id)?, f))) {
        if old.body != feature.body {
            return Err(text.by_hand(feature.id, &format!("The body {} is in", feature.name)));
        }
        let alike = |old: &model::Feature| {
            number_changes(&plain(&old.kind), &plain(&feature.kind)).is_some_and(|changes| changes.is_empty())
        };
        // A size a formula lets go of is the command's own again, whatever it is now.
        let released = drivers(was, feature.id) != drivers(&now, feature.id);
        if !alike(old) || released {
            // What formulas drive follows from the formulas, so it is no edit of its own.
            if released || !alike(&text.settled(old)) {
                text.kind(feature)?;
                edited.insert(feature.id);
            }
        }
        if old.suppressed != feature.suppressed {
            text.suppressed(feature)?;
            edited.insert(feature.id);
        }
        if old.name != feature.name {
            text.renamed(&old.name, feature)?;
            edited.insert(feature.id);
        }
    }
    text.deleted(was, &gone, way)?;
    let mut at = 0;
    while at < now.features.len() {
        let count = now.features[at..].iter().take_while(|f| is_new(f)).count();
        if count > 0 {
            text.features(at, &now.features[at..at + count], now.features.get(at + count))?;
        }
        at += count.max(1);
    }
    text.formulas(was, &now)?;
    text.materials(was, &now)?;
    let same_value =
        |(name, text): &(&str, &str)| was.values.globals().any(|(other, old)| (other, old) == (*name, *text));
    let values = now.values.globals().filter(|value| !same_value(value)).map(|(name, _)| name.to_owned()).collect();
    let (flows, plan) = (text.flows, text.plan());
    let source = text.done()?;
    Ok((source != script.source).then_some(Back { source, plan, edited, gone, values, flows }))
}

/// The places where two values differ and what becomes of each. Places are those of the old
/// value.
fn differences(old: &Value, new: &Value) -> Vec<Change> {
    fn walk(old: &Value, new: &Value, at: &mut Vec<Step>, out: &mut Vec<Change>) {
        match (old, new) {
            _ if alike(old, new) => {}
            (Value::Object(a), Value::Object(b)) => {
                for key in a.keys().chain(b.keys().filter(|key| !a.contains_key(*key))) {
                    at.push(Step::Field(key.clone()));
                    match (a.get(key), b.get(key)) {
                        (Some(a), Some(b)) => walk(a, b, at, out),
                        (_, Some(b)) => out.push((at.clone(), What::Is(b.clone()))),
                        (_, None) => out.push((at.clone(), What::Gone)),
                    }
                    at.pop();
                }
            }
            (Value::Array(a), Value::Array(b)) => {
                let pairs = aligned(a, b);
                for (i, j) in &pairs {
                    at.push(Step::Item(*i));
                    walk(&a[*i], &b[*j], at, out);
                    at.pop();
                }
                let gone = (0..a.len()).filter(|i| pairs.iter().all(|(a, _)| a != i)).map(|i| (i, Item::Gone));
                let place = |j: usize| pairs.iter().find(|(_, b)| *b > j).map_or(a.len(), |(a, _)| *a);
                let come = (0..b.len()).filter(|j| pairs.iter().all(|(_, b)| b != j));
                let items: Vec<_> = gone.chain(come.map(|j| (place(j), Item::New(b[j].clone())))).collect();
                if !items.is_empty() {
                    out.push((at.clone(), What::List { count: a.len(), items, whole: new.clone() }));
                }
            }
            _ => out.push((at.clone(), What::Is(new.clone()))),
        }
    }
    let mut out = Vec::new();
    walk(old, new, &mut Vec::new(), &mut out);
    out
}

/// Every number in a value and where it is.
fn numbers(value: &Value) -> Vec<(Vec<Step>, f64)> {
    fn walk(value: &Value, at: &mut Vec<Step>, out: &mut Vec<(Vec<Step>, f64)>) {
        match value {
            Value::Number(n) => out.push((at.clone(), n.as_f64().unwrap_or_default())),
            Value::Object(fields) => {
                for (key, value) in fields {
                    at.push(Step::Field(key.clone()));
                    walk(value, at, out);
                    at.pop();
                }
            }
            Value::Array(items) => {
                for (i, value) in items.iter().enumerate() {
                    at.push(Step::Item(i));
                    walk(value, at, out);
                    at.pop();
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(value, &mut Vec::new(), &mut out);
    out
}

/// Makes a change to a value. None when it has no such place.
fn put(value: &mut Value, (path, what): &Change) -> Option<()> {
    fn find<'v>(value: &'v mut Value, steps: &[Step]) -> Option<&'v mut Value> {
        steps.iter().try_fold(value, |value, step| match step {
            Step::Field(name) => value.get_mut(name),
            Step::Item(index) => value.get_mut(*index),
        })
    }
    if let What::List { count, items, .. } = what {
        let list = find(value, path)?.as_array_mut().filter(|list| list.len() == *count)?;
        let old = std::mem::take(list);
        for (i, item) in old.into_iter().map(Some).chain([None]).enumerate() {
            list.extend(items.iter().filter(|(at, _)| *at == i).filter_map(|(_, item)| match item {
                Item::New(value) => Some(value.clone()),
                Item::Gone => None,
            }));
            list.extend(item.filter(|_| !items.contains(&(i, Item::Gone))));
        }
        return Some(());
    }
    let (last, before) = path.split_last()?;
    match (find(value, before)?, last, what) {
        (Value::Object(fields), Step::Field(name), What::Is(new)) => drop(fields.insert(name.clone(), new.clone())),
        // A field the script leaves to its default is gone already.
        (Value::Object(fields), Step::Field(name), _) => drop(fields.remove(name)),
        (Value::Array(items), Step::Item(index), What::Is(new)) => *items.get_mut(*index)? = new.clone(),
        _ => return None,
    }
    Some(())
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

/// The names the features go by at one place of a script.
type Names = HashMap<FeatureId, String>;

fn note(names: &mut Names, call: &ScriptCall) {
    for (id, name) in &call.named {
        if name.is_empty() {
            names.remove(id);
        } else {
            names.insert(*id, name.clone());
        }
    }
}

/// The script's text while an edit goes into it.
struct Text<'d> {
    doc: &'d Document,
    script: &'d PartScript,
    now: &'d Contents,
    outline: &'d Outline,
    /// How often each call ran.
    times: HashMap<u32, usize>,
    edits: Edits<'d>,
    /// New statements at the end.
    end: Vec<String>,
    /// The changes to each argument, by the call and the argument's place in it. All that
    /// changes in one is written at once.
    changes: BTreeMap<(usize, usize), Vec<(String, Change)>>,
    /// The commands whose statements go.
    removed: BTreeSet<usize>,
    /// New features and the command they go before.
    inserted: Vec<(Option<usize>, Vec<FeatureId>)>,
    flows: bool,
    stopped: &'d dyn Fn() -> bool,
}

/// Something a formula reads: a named value, or a number of a feature.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Read {
    Value(String),
    Feature(FeatureId),
}

/// A line that sets a named value or lets a formula drive a size.
struct Formula {
    asked: Asked,
    /// The value it sets.
    sets: Option<Read>,
    reads: BTreeSet<Read>,
    /// The command that says it now. None for a new one.
    command: Option<usize>,
    /// Whether it says something else than that command.
    changed: bool,
    /// The feature whose size it drives.
    feature: Option<FeatureId>,
}

/// Which size of its feature `input` is, as `drive` takes it: the number of a sketch's
/// dimension or the name of a parameter.
fn driven(contents: &Contents, input: &Input) -> Option<(Option<u64>, Option<String>)> {
    Some(match input {
        Input::Dimension { feature, constraint } => {
            let feature = contents.features.iter().find(|f| f.id == *feature)?;
            let model::FeatureKind::Sketch(sketch) = &feature.kind else { return None };
            let mut sizes = sketch.sketch.constraints.iter().filter(|c| c.is_dimension());
            (Some(sizes.position(|c| c.id == *constraint)? as u64 + 1), None)
        }
        Input::Depth { .. } => (None, Some("depth".into())),
        Input::Parameter { parameter, .. } => (None, Some(parameter.key())),
    })
}

/// Those of the new lines `ready`, in that order, that `reads` needs beyond what is known.
fn needed(reads: &BTreeSet<Read>, known: &BTreeSet<Read>, lines: &[Formula], ready: &[usize]) -> Vec<usize> {
    let mut wanted: BTreeSet<&Read> = reads.difference(known).collect();
    let mut out: Vec<usize> = Vec::new();
    for at in ready.iter().rev() {
        if lines[*at].sets.as_ref().is_some_and(|sets| wanted.contains(sets)) {
            wanted.extend(lines[*at].reads.difference(known));
            out.push(*at);
        }
    }
    out.reverse();
    out
}

/// The commands that make a feature what it is, by their place in the script, each with what
/// it is given: the one that made it first, then those that changed it.
type Behind = Vec<(usize, Value)>;

/// A feature and the commands behind it, on a copy of the part as they find it.
struct Made<'f> {
    before: Document,
    behind: Behind,
    /// Which of the features the first command makes it is.
    nth: usize,
    /// The feature as it should be.
    wanted: &'f model::Feature,
}

impl Text<'_> {
    /// The place in the script's commands of the one that made a feature.
    fn maker(&self, id: FeatureId) -> Result<usize, String> {
        self.script.calls.iter().rposition(|call| call.made.contains(&id)).ok_or_else(|| STALE.into())
    }

    fn line(&self, command: usize) -> u32 {
        let call = self.script.calls[command].call.and_then(|call| self.outline.calls.get(call as usize));
        call.map_or(1, |call| call.line)
    }

    /// What is told when the user has to change the script.
    fn by_hand(&self, id: FeatureId, what: &str) -> String {
        match self.maker(id) {
            Ok(command) => worked_out(what, self.line(command)),
            Err(why) => why,
        }
    }

    /// The call of the text that ran a command, when it ran only that.
    fn call(&self, command: usize, name: &str) -> Result<&Call, String> {
        let call = self.script.calls[command].call;
        let index = call.ok_or_else(|| format!("{name} comes from a call the app can't change. Change the script."))?;
        let call = self.outline.calls.get(index as usize).ok_or(STALE)?;
        if self.times.get(&index).is_some_and(|times| *times > 1) {
            let line = call.line;
            return Err(format!(
                "{name} comes from a step the script repeats, so it can't be changed here. Change line {line} of the script."
            ));
        }
        Ok(call)
    }

    /// Makes a change to what a command is given.
    fn change(&mut self, command: usize, name: &str, change: Change) -> Result<(), String> {
        self.call(command, name)?;
        let index = self.script.calls[command].call.ok_or(STALE)? as usize;
        let part = match change.0.first() {
            Some(Step::Field(field)) => format!("{name}'s {}", field.replace('_', " ")),
            _ => name.to_owned(),
        };
        self.flows = true;
        self.changes.entry((index, 0)).or_default().push((part, change));
        Ok(())
    }

    /// Writes the changes, each argument's all at once.
    fn write_changes(&mut self) -> Result<(), String> {
        for ((call, argument), changes) in std::mem::take(&mut self.changes) {
            let call = &self.outline.calls[call];
            let (names, changes): (Vec<String>, Vec<Change>) = changes.into_iter().unzip();
            let node = call.arguments.get(argument).ok_or_else(|| worked_out(&names[0], call.line))?;
            self.edits.change(node, &changes).map_err(|(at, line)| worked_out(&names[at], line))?;
        }
        Ok(())
    }

    fn set(&mut self, command: usize, name: &str, key: &str, value: Value) -> Result<(), String> {
        self.change(command, name, (field(key), What::Is(value)))
    }

    /// The last command of one kind that changed a feature.
    fn last(&self, id: FeatureId, is: impl Fn(&ScriptCall) -> bool) -> Option<usize> {
        self.script.calls.iter().rposition(|call| call.changed == Some(id) && is(call))
    }

    /// Adds a statement at the end of the script.
    fn add(&mut self, op: &str, input: &Value) {
        self.end.push(statement(self.doc, op, input));
    }

    /// The names the features go by before a command, and after the last for none.
    fn names(&self, before: Option<usize>) -> Names {
        let calls = &self.script.calls;
        let mut names = Names::new();
        calls[..before.unwrap_or(calls.len())].iter().for_each(|call| note(&mut names, call));
        names
    }

    /// Writes new features, the first of which is number `at` in the tree, before `next`.
    fn features(&mut self, at: usize, new: &[model::Feature], next: Option<&model::Feature>) -> Result<(), String> {
        let place = next.map(|next| self.place_before(at, next)).transpose()?;
        // A line between others knows a feature by the name it has there, not by one that a
        // later line gives it.
        let names = place.map_or_else(Names::new, |(_, command)| self.names(Some(command)));
        let mut writer = Writer::new(self.doc.first(at, &names));
        for feature in new {
            if (self.stopped)() {
                return Err(STOPPED.into());
            }
            writer.feature(self.doc, app_id(feature.id))?;
        }
        match place {
            Some((at, _)) => self.edits.insert(at, &writer.statements.join("\n")),
            None => self.end.append(&mut writer.statements),
        }
        self.inserted.push((place.map(|(_, command)| command), new.iter().map(|f| f.id).collect()));
        Ok(())
    }

    /// Where a line goes that makes a feature just before `next`, number `at` in the tree:
    /// before the statement that makes it, when that makes nothing from further up.
    fn place_before(&self, at: usize, next: &model::Feature) -> Result<(usize, usize), String> {
        let maker = self.maker(next.id)?;
        let outer = |call: &ScriptCall| Some(&self.outline.calls.get(call.call? as usize)?.outer);
        let commands = &self.script.calls;
        let statement = outer(&commands[maker]).ok_or(STALE)?;
        let first = commands.iter().position(|call| outer(call) == Some(statement)).unwrap_or(maker);
        let earlier = |id: &FeatureId| self.doc.index_of(app_id(*id)).is_some_and(|index| index < at);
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
        let calls = &self.outline.calls;
        let of = |call: &ScriptCall| call.call.and_then(|call| calls.get(call as usize));
        let Some(call) = of(&self.script.calls[command]) else { return false };
        let Some(statement) = call.statement.clone() else { return false };
        let inside = |call: &ScriptCall| of(call).is_some_and(|call| call.statement.as_ref() == Some(&statement));
        let all: Vec<usize> = (0..self.script.calls.len()).filter(|i| inside(&self.script.calls[*i])).collect();
        if !all.iter().all(|i| goes(&self.script.calls[*i])) {
            return false;
        }
        self.removed.extend(all);
        self.edits.remove(statement, call.bare)
    }

    fn renamed(&mut self, old: &str, feature: &model::Feature) -> Result<(), String> {
        let name = json!(feature.name);
        let Some(command) = self.last(feature.id, |call| call.op == "rename") else {
            self.add("rename", &json!({ "feature": old, "name": name }));
            return Ok(());
        };
        self.set(command, old, "name", name)?;
        // Every line that runs after it knows the feature by the new name.
        let (own, faces) = (Value::from(old), format!("{old} · "));
        let later: BTreeSet<u32> = self.script.calls[command + 1..].iter().filter_map(|call| call.call).collect();
        let own_call = self.script.calls[command].call.unwrap_or(u32::MAX);
        let mut texts = Vec::new();
        for (i, call) in self.outline.calls.iter().enumerate() {
            let asks = super::functions::finds(&call.name) && i as u32 > own_call;
            if later.contains(&(i as u32)) || asks {
                for (at, node) in call.arguments.iter().enumerate() {
                    let mut own = Vec::new();
                    collect(node, "", &mut Vec::new(), &mut own);
                    texts.extend(own.into_iter().map(|(key, path, text)| ((i, at), key, path, text)));
                }
            }
        }
        for (place, key, path, text) in texts {
            let new = match text.strip_prefix(&faces) {
                Some(face) => format!("{} · {face}", feature.name),
                // Any field but those that give a name or say something else in words.
                None if own == *text && !matches!(key, "" | "name" | "to" | "material" | "expression" | "body") => {
                    feature.name.clone()
                }
                None => continue,
            };
            let change = (path, What::Is(json!(new)));
            self.changes.entry(place).or_default().push((feature.name.clone(), change));
        }
        Ok(())
    }

    fn suppressed(&mut self, feature: &model::Feature) -> Result<(), String> {
        let value = json!(feature.suppressed);
        match self.last(feature.id, |call| call.op == "suppress") {
            Some(command) => self.set(command, &feature.name, "suppressed", value),
            None => {
                self.add("suppress", &json!({ "feature": feature.name, "suppressed": value }));
                Ok(())
            }
        }
    }

    fn deleted(&mut self, was: &Contents, gone: &BTreeSet<FeatureId>, way: Way) -> Result<(), String> {
        if gone.is_empty() {
            return Ok(());
        }
        if way == Way::Lines {
            let about = |call: &ScriptCall| {
                let mut ids = call.made.iter().chain(&call.changed).peekable();
                ids.peek().is_some() && ids.all(|id| gone.contains(id))
            };
            let all: Vec<usize> = (0..self.script.calls.len()).filter(|i| about(&self.script.calls[*i])).collect();
            if !all.iter().all(|command| self.remove(*command, about)) {
                return Err(UNSAID.into());
            }
            return self.keep_names();
        }
        for id in gone.iter().rev() {
            let Some(feature) = was.features.iter().find(|f| f.id == *id) else { continue };
            // A sketch goes with the feature that is made from it.
            let read = |f: &model::Feature| gone.contains(&f.id) && f.kind.dependencies().contains(id);
            let own = matches!(feature.kind, model::FeatureKind::Sketch(_));
            if !own || !was.features.iter().any(read) {
                self.add("delete_feature", &json!({ "feature": feature.name }));
            }
        }
        Ok(())
    }

    /// The app names a feature by the first free number, so one that is made after a feature
    /// that is gone would get another name than it has. Such a one is given its name again
    /// where it is made, before anything uses it.
    fn keep_names(&mut self) -> Result<(), String> {
        let word = |name: &str| name.trim_end_matches(|c: char| c.is_ascii_digit()).to_owned();
        let free = |name: &str, names: &Names| {
            let word = word(name);
            (1..).map(|n| format!("{word}{n}")).find(|name| names.values().all(|other| other != name)).expect("a name")
        };
        let calls = &self.script.calls;
        let kept: Vec<usize> = (0..calls.len()).filter(|i| !self.removed.contains(i)).collect();
        // The names as the script gives them today and as it will.
        let (mut today, mut then) = (Names::new(), Names::new());
        let mut touched: BTreeSet<FeatureId> = BTreeSet::new();
        for i in 0..calls.len() {
            let before = today.clone();
            note(&mut today, &calls[i]);
            if self.removed.contains(&i) {
                continue;
            }
            for (id, name) in &calls[i].named {
                if name.is_empty() {
                    then.remove(id);
                    continue;
                }
                let given = calls[i].made.contains(id) && free(name, &before) == *name;
                let name = if given { free(name, &then) } else { name.clone() };
                then.insert(*id, name);
                touched.insert(*id);
            }
            let unit = |i: usize| {
                let call = self.outline.calls.get(calls[i].call? as usize)?;
                let once = self.times.get(&calls[i].call?).is_none_or(|times| *times == 1);
                Some(call.statement.as_ref().filter(|_| once && !call.bare).unwrap_or(&call.outer).clone())
            };
            let own = unit(i);
            if kept.iter().find(|next| **next > i).is_some_and(|next| own.is_some() && unit(*next) == own) {
                continue;
            }
            for id in std::mem::take(&mut touched) {
                let (Some(name), Some(new)) = (today.get(&id), then.get(&id)) else { continue };
                if name == new || self.now.features.iter().all(|f| f.id != id) {
                    continue;
                }
                let text = statement(self.doc, "rename", &json!({ "feature": new, "name": name }));
                self.edits.insert_after(own.as_ref().ok_or(UNSAID)?.end, &text);
                then.insert(id, name.clone());
            }
        }
        Ok(())
    }

    /// Writes the part's named values and what they drive. A line that sets a value stands
    /// after all that it reads and before all that reads it, whichever of them is new: a new
    /// line goes before its first reader, and a line that comes to read what is set further
    /// down goes after that.
    fn formulas(&mut self, was: &Contents, now: &Contents) -> Result<(), String> {
        let sizes: Vec<&Call> = self.outline.calls.iter().filter(|call| call.name == "size").collect();
        let mut lines: Vec<Formula> = Vec::new();
        // What each value reads of the others and of the features' own numbers.
        let parameters = now.values.parameter_names(&now.features);
        let reads = |text: &str| -> BTreeSet<Read> {
            let same =
                |name: &str, other: &str| name == other || text.starts_with('=') && name.eq_ignore_ascii_case(other);
            let read = |name: String| {
                let value = now.values.globals().find(|(other, _)| same(&name, other));
                let value = value.map(|(value, _)| Read::Value(value.to_owned()));
                let parameter = || parameters.iter().find(|p| same(&name, &p.name));
                value.or_else(|| parameter().map(|p| Read::Feature(p.input.feature())))
            };
            soliddraft_model::expression_names(text).into_iter().filter_map(read).collect()
        };
        let old: Vec<(u32, &str, &str)> = was.values.numbered().collect();
        let new: Vec<(u32, &str, &str)> = now.values.numbered().collect();
        let mut known: BTreeSet<Read> = BTreeSet::new();
        for (id, name, text) in &new {
            // One that is only called something else is the same value.
            let own = old.iter().find(|(other, ..)| other == id).or_else(|| old.iter().find(|(_, own, _)| own == name));
            let line = |command| Formula {
                asked: ("set_value", json!({ "name": name, "expression": text })),
                sets: Some(Read::Value((*name).to_owned())),
                reads: reads(text),
                command,
                changed: false,
                feature: None,
            };
            let Some((_, own_name, own_text)) = own else {
                lines.push(line(None));
                continue;
            };
            if let Some(size) = sizes.iter().find(|size| is_text(size.arguments.first(), own_name)) {
                self.size(size, (own_name, name), (own_text, text))?;
                known.insert(Read::Value((*name).to_owned()));
                continue;
            }
            let is = |call: &ScriptCall| call.op == "set_value" && call.input["name"] == **own_name;
            let command = self.script.calls.iter().rposition(is).ok_or(STALE)?;
            lines.push(Formula { changed: (own_name, own_text) != (name, text), ..line(Some(command)) });
        }
        for (id, name, _) in &old {
            if new.iter().any(|(other, own, _)| other == id || own == name) {
                continue;
            }
            let is = |call: &ScriptCall| call.op == "set_value" && call.input["name"] == **name;
            let command = self.script.calls.iter().rposition(is);
            if !command.is_some_and(|command| self.remove(command, is)) {
                return Err(format!("The script declares {name}. Rename or remove it in the script."));
            }
        }

        let old: Vec<(&Input, &str)> = was.values.drivers().collect();
        let new: Vec<(&Input, &str)> = now.values.drivers().collect();
        let stays = |id| was.features.iter().any(|f| f.id == id) && now.features.iter().any(|f| f.id == id);
        let find = |input: &Input| {
            let wanted = driven(was, input)?;
            let is = |call: &ScriptCall| {
                let given = (call.input["dimension"].as_u64(), call.input["parameter"].as_str());
                call.op == "drive" && (given.0, given.1.map(str::to_owned)) == wanted
            };
            self.last(input.feature(), is)
        };
        let mut gone: Vec<usize> = Vec::new();
        for (input, text) in &new {
            let own = old.iter().find(|(other, _)| other == input);
            let wanted = drive(self.doc, input, text).ok_or("This formula can't be written in the script yet.")?;
            let command = if own.is_some() { Some(find(input).ok_or(STALE)?) } else { None };
            lines.push(Formula {
                asked: ("drive", wanted),
                sets: None,
                reads: reads(text),
                command,
                changed: own.is_some_and(|(_, own)| own != text) || driven(was, input) != driven(now, input),
                feature: Some(input.feature()),
            });
        }
        for (input, _) in old.iter().filter(|(input, _)| new.iter().all(|(other, _)| other != input)) {
            if stays(input.feature()) {
                gone.push(find(input).ok_or_else(|| worked_out("This formula", 1))?);
            }
        }
        for command in gone {
            if !self.remove(command, |call| call.op == "drive") {
                return Err(worked_out("This formula", self.line(command)));
            }
        }
        self.place(lines, known)
    }

    /// Changes the name or the number of a size the script declares.
    fn size(&mut self, size: &Call, names: (&str, &str), texts: (&str, &str)) -> Result<(), String> {
        let index = self.outline.calls.iter().position(|call| call == size).ok_or(STALE)?;
        if names.0 != names.1 {
            let change = (Vec::new(), What::Is(json!(names.1)));
            self.changes.entry((index, 0)).or_default().push((names.0.to_owned(), change));
        }
        if texts.0 != texts.1 {
            let number = texts.1.trim().parse::<f64>().ok().filter(|number| number.is_finite());
            let (Some(number), Some(_)) = (number, size.arguments.get(1)) else {
                return Err(format!(
                    "The script declares {} as a plain number on line {}, so it can't be a formula.",
                    names.0, size.line
                ));
            };
            self.flows = true;
            let change = (Vec::new(), What::Is(json!(number)));
            self.changes.entry((index, 1)).or_default().push((names.0.to_owned(), change));
        }
        Ok(())
    }

    /// Puts the lines that set and use values in an order in which each finds what it reads.
    fn place(&mut self, lines: Vec<Formula>, mut known: BTreeSet<Read>) -> Result<(), String> {
        let (mut waiting, mut there): (Vec<Formula>, Vec<Formula>) =
            lines.into_iter().partition(|line| line.command.is_none());
        let script = self.script;
        for (command, call) in script.calls.iter().enumerate() {
            known.extend(call.made.iter().map(|id| Read::Feature(*id)));
            let Some(at) = there.iter().position(|line| line.command == Some(command)) else {
                // A value that a later line sets again is there from here on.
                if call.op == "set_value" {
                    known.extend(call.input["name"].as_str().map(|name| Read::Value(name.to_owned())));
                }
                continue;
            };
            let line = there.swap_remove(at);
            // What it reads and nobody has set yet goes before it.
            let outer = call.call.and_then(|call| self.outline.calls.get(call as usize)).map(|call| call.outer.clone());
            let mut found = known.clone();
            let mut first: Vec<usize> = Vec::new();
            loop {
                let ready = |at: &usize| !first.contains(at) && waiting[*at].reads.is_subset(&found);
                let Some(next) = (0..waiting.len()).find(|at| waiting[*at].command.is_none() && ready(at)) else {
                    break;
                };
                found.extend(waiting[next].sets.clone());
                first.push(next);
            }
            // A line the edit left alone finds what it always did, unless that has moved.
            let moved = |read: &Read| line.changed || waiting.iter().any(|other| other.sets.as_ref() == Some(read));
            if line.reads.iter().all(|read| found.contains(read) || !moved(read)) {
                let needed = needed(&line.reads, &known, &waiting, &first);
                if !needed.is_empty() {
                    let texts: Vec<String> = needed.iter().map(|at| self.formula_text(&waiting[*at], None)).collect();
                    known.extend(needed.iter().filter_map(|at| waiting[*at].sets.clone()));
                    self.edits.insert(outer.ok_or(UNSAID)?.start, &texts.join("\n"));
                    let mut at = 0..;
                    waiting.retain(|_| !needed.contains(&at.next().unwrap_or_default()));
                }
                if line.changed {
                    self.rewritten(command, &line)?;
                }
                known.extend(line.sets);
                self.now_known(command, &mut waiting, &mut known)?;
            } else {
                if !self.remove(command, |call| call.op == line.asked.0) {
                    let name = line.asked.1["name"].as_str().unwrap_or("This formula").to_owned();
                    return Err(worked_out(&name, self.line(command)));
                }
                waiting.push(line);
            }
        }
        // What is left goes to the end, each after what it reads.
        while !waiting.is_empty() {
            let next = waiting.iter().position(|line| line.reads.is_subset(&known) || line.asked.0 == "drive");
            let value = waiting.iter().position(|line| line.reads.is_subset(&known) && line.sets.is_some());
            let line = waiting.remove(value.or(next).unwrap_or(0));
            self.end.push(self.formula_text(&line, None));
            known.extend(line.sets);
        }
        Ok(())
    }

    /// Puts the lines that were moved down after the command that gave them the last they read.
    fn now_known(
        &mut self,
        command: usize,
        waiting: &mut Vec<Formula>,
        known: &mut BTreeSet<Read>,
    ) -> Result<(), String> {
        let mut texts: Vec<String> = Vec::new();
        while let Some(at) = waiting.iter().position(|line| line.command.is_some() && line.reads.is_subset(known)) {
            let line = waiting.remove(at);
            texts.push(self.formula_text(&line, Some(command)));
            known.extend(line.sets);
        }
        if !texts.is_empty() {
            let call = self.script.calls[command].call.and_then(|call| self.outline.calls.get(call as usize));
            self.edits.insert_after(call.ok_or(UNSAID)?.outer.end, &texts.join("\n"));
        }
        Ok(())
    }

    /// A line's text, for a place after a command or at the end.
    fn formula_text(&self, line: &Formula, after: Option<usize>) -> String {
        let (op, mut input) = line.asked.clone();
        if let Some(command) = after
            && let Some(name) = line.feature.and_then(|id| self.names(Some(command + 1)).remove(&id))
        {
            let key = if input["sketch"].is_string() { "sketch" } else { "feature" };
            input[key] = json!(name);
        }
        statement(self.doc, op, &input)
    }

    /// Changes a line that stays where it is.
    fn rewritten(&mut self, command: usize, line: &Formula) -> Result<(), String> {
        let name = line.asked.1["name"].as_str().unwrap_or("The formula").to_owned();
        for key in ["name", "dimension", "expression"] {
            let (old, new) = (&self.script.calls[command].input[key], &line.asked.1[key]);
            if !new.is_null() && old != new {
                self.set(command, &name, key, new.clone())?;
            }
        }
        Ok(())
    }

    fn materials(&mut self, was: &Contents, now: &Contents) -> Result<(), String> {
        for assigned in now.material.iter().filter(|assigned| !was.material.contains(assigned)) {
            let input = material(self.doc, assigned);
            let is = |call: &ScriptCall| call.op == "set_material" && call.input.get("body") == input.get("body");
            let Some(command) = self.script.calls.iter().rposition(is) else {
                self.add("set_material", &input);
                continue;
            };
            for change in differences(&self.script.calls[command].input, &input) {
                self.change(command, "The material", change)?;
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
    fn kind(&mut self, new: &model::Feature) -> Result<(), String> {
        let maker = self.maker(new.id)?;
        let index = self.doc.index_of(app_id(new.id)).ok_or("no such feature")?;
        let nth = self.script.calls[maker].made.iter().position(|id| *id == new.id).unwrap_or(0);
        let of = |(i, call): (usize, &ScriptCall)| (i, call.input.clone());
        // Some commands both make a feature and, given one, change it.
        let maker_op = self.script.calls[maker].op.as_str();
        let later = |(_, call): &(usize, &ScriptCall)| {
            call.changed == Some(new.id) && (call.op.starts_with("edit_") || call.op == maker_op)
        };
        let commands = || self.script.calls.iter().enumerate();
        let behind: Behind = commands().filter(|(i, _)| *i == maker).chain(commands().filter(later)).map(of).collect();
        // The commands know the other features by the names they have there.
        let before = self.doc.first(index, &self.names(Some(maker)));
        let mut made = Made { before, behind, nth, wanted: new };
        made.before.build_no_bodies();
        if self.outcome(&made, &made.behind).is_none() {
            // A command that reads what it has just made needs the bodies.
            log::debug!("{} is followed with its bodies built", new.name);
            made.before = self.doc.first(index, &self.names(Some(maker)));
        }
        let found = self.said_or_solved(&made)?;
        if let Some(found) = found {
            for ((command, old), (_, new_input)) in made.behind.iter().zip(&found) {
                for (path, what) in differences(old, new_input) {
                    let picks = matches!(path.first(), Some(Step::Field(key)) if PICKS.contains(&key.as_str()));
                    let what = if picks { self.questions(&made.before, what) } else { what };
                    self.change(*command, &new.name, (path, what))?;
                }
            }
            return Ok(());
        }
        // The command that is there can't say it. A cage is said whole, so where the line that
        // makes the shape can't be written again, a line after the last that pulled it can.
        if let model::FeatureKind::Form(form) = &new.kind {
            let call = self.call(maker, &new.name)?;
            if made.behind.len() > 1 || !call.arguments.first().is_some_and(written_out) {
                return self.say_cage(&made, new, form);
            }
        }
        // One that can takes its place, where nothing in it is worked out.
        let call = self.call(maker, &new.name)?.clone();
        if made.behind.len() > 1 || !call.arguments.first().is_some_and(written_out) {
            return Err(self.by_hand(new.id, &new.name));
        }
        let before = &made.before;
        let ways = [
            command_for(before, &FeatureKind::from_model(&new.kind), new.body, true),
            whole_for(before, &new.kind, new.body).ok(),
            add_input(before, &new.kind, new.body).ok().map(|input| ("add", input)),
        ];
        let is_it =
            |(op, input): &Asked| made_by(before, &[(*op, input)], 0).is_some_and(|kind| self.is_wanted(&kind, new));
        let (op, input) = ways.into_iter().flatten().find(is_it).ok_or_else(|| self.by_hand(new.id, &new.name))?;
        let text = statement(before, op, &input);
        self.flows = true;
        if !self.edits.rewrite(call.range.clone(), text.trim_end_matches(';').to_owned()) {
            return Err(UNSAID.into());
        }
        Ok(())
    }

    /// Writes a freeform shape's cage after the last command behind it.
    fn say_cage(&mut self, made: &Made<'_>, new: &model::Feature, form: &model::FormFeature) -> Result<(), String> {
        let (last, _) = made.behind.last().ok_or(STALE)?;
        let end = self.call(*last, &new.name)?.outer.end;
        let feature = self.names(Some(last + 1)).remove(&new.id).unwrap_or_else(|| new.name.clone());
        let input = json!({ "feature": feature, "cage": form.cage });
        let mut behind: Vec<(&str, &Value)> =
            made.behind.iter().map(|(i, input)| (self.script.calls[*i].op.as_str(), input)).collect();
        behind.push(("edit_form", &input));
        if !made_by(&made.before, &behind, made.nth).is_some_and(|kind| self.is_wanted(&kind, new)) {
            return Err(self.by_hand(new.id, &new.name));
        }
        self.flows = true;
        self.edits.insert_after(end, &statement(&made.before, "edit_form", &input));
        Ok(())
    }

    /// Picked edges as the questions that find them.
    fn questions(&self, before: &Document, what: What) -> What {
        match what {
            What::Is(value) => What::Is(shown_edges(before, &value)),
            What::Gone => What::Gone,
            What::List { count, items, whole } => {
                let shown = |(at, item)| match item {
                    Item::New(value) => (at, Item::New(shown_edges(before, &value))),
                    Item::Gone => (at, Item::Gone),
                };
                What::List { count, items: items.into_iter().map(shown).collect(), whole: shown_edges(before, &whole) }
            }
        }
    }

    /// A feature with the sizes the part's formulas give it.
    fn settled(&self, feature: &model::Feature) -> model::Feature {
        if self.now.values.drivers().all(|(input, _)| input.feature() != feature.id) {
            return feature.clone();
        }
        let mut all = self.now.features.clone();
        let Some(at) = all.iter().position(|f| f.id == feature.id) else { return feature.clone() };
        all[at].kind.clone_from(&feature.kind);
        self.doc.model().driven(&all).ok().map_or_else(|| feature.clone(), |mut all| all.swap_remove(at))
    }

    /// A definition with the sizes the part's formulas give it, without what says nothing
    /// about the shape.
    fn plainly(&self, kind: model::FeatureKind, wanted: &model::Feature) -> Value {
        plain(&self.settled(&model::Feature { kind, ..wanted.clone() }).kind)
    }

    /// Whether a definition is the wanted one once the part's formulas set what they drive.
    fn is_wanted(&self, kind: &model::FeatureKind, wanted: &model::Feature) -> bool {
        number_changes(&self.plainly(kind.clone(), wanted), &plain(&wanted.kind)).is_some_and(|left| left.is_empty())
    }

    /// What the commands behind a feature make of it, given these inputs.
    fn outcome(&self, made: &Made<'_>, behind: &Behind) -> Option<model::FeatureKind> {
        let commands: Vec<(&str, &Value)> =
            behind.iter().map(|(i, input)| (self.script.calls[*i].op.as_str(), input)).collect();
        made_by(&made.before, &commands, made.nth)
    }

    /// What the commands behind a feature have to be given to make it: what the feature's own
    /// command would be given, or that with other numbers, or other numbers alone. None when
    /// they can't make it.
    fn said_or_solved(&self, made: &Made<'_>) -> Result<Option<Behind>, String> {
        let Some(own) = self.outcome(made, &made.behind) else { return Ok(None) };
        if self.is_wanted(&own, made.wanted) {
            return Ok(Some(made.behind.clone()));
        }
        let changes = self.said(made, &own).unwrap_or_default();
        let is_number = |(_, what): &&(usize, Change)| matches!(&what.1, What::Is(Value::Number(_)));
        let others: Vec<_> = changes.iter().filter(|change| !is_number(change)).cloned().collect();
        if let Some(all) = changed(&made.behind, &changes)
            && !changes.is_empty()
            && self.outcome(made, &all).is_some_and(|kind| self.is_wanted(&kind, made.wanted))
        {
            return Ok(Some(all));
        }
        for start in [&others[..], &[]] {
            if let Some(start) = changed(&made.behind, start)
                && let Some(found) = self.solved(made, start)?
            {
                return Ok(Some(found));
            }
        }
        Ok(None)
    }

    /// The changes between how the feature's own command would say it as the script makes it
    /// and as it should be, each with the command that gives the field.
    fn said(&self, made: &Made<'_>, own: &model::FeatureKind) -> Option<Vec<(usize, Change)>> {
        let (maker, _) = made.behind.first()?;
        let (op, before) = (self.script.calls[*maker].op.as_str(), &made.before);
        let asked = |kind: &model::FeatureKind| -> Option<Asked> {
            match (op, kind) {
                ("add", _) => add_input(before, kind, made.wanted.body).ok().map(|input| ("add", input)),
                ("draw", model::FeatureKind::Sketch(sketch)) => {
                    draw_input(before, sketch).ok().map(|input| ("draw", input))
                }
                _ => command_for(before, &FeatureKind::from_model(kind), made.wanted.body, true),
            }
        };
        let own = self.settled(&model::Feature { kind: own.clone(), ..made.wanted.clone() }).kind;
        let ((a, was), (b, is)) = asked(&own).zip(asked(&made.wanted.kind))?;
        if (a, b) != (op, op) {
            return None;
        }
        // A field that a later command gives again counts there.
        let setter = |path: &[Step]| match path.first() {
            Some(Step::Field(key)) => {
                let later =
                    made.behind.iter().enumerate().skip(1).rev().find(|(_, (_, input))| input.get(key).is_some());
                later.map_or(0, |(at, _)| at)
            }
            _ => 0,
        };
        Some(differences(&was, &is).into_iter().map(|change| (setter(&change.0), change)).collect())
    }

    /// The commands with the numbers changed that make them make the feature, found from what
    /// each number does to it. None when no numbers do.
    fn solved(&self, made: &Made<'_>, mut behind: Behind) -> Result<Option<Behind>, String> {
        let wanted = plain(&made.wanted.kind);
        let flat = |value: &Value| -> Vec<f64> { numbers(value).into_iter().map(|(_, number)| number).collect() };
        let outcome = |behind: &Behind| Some(self.plainly(self.outcome(made, behind)?, made.wanted));
        let mut places: Vec<(usize, Vec<Step>, f64)> = Vec::new();
        for (at, (_, input)) in behind.iter().enumerate() {
            places.extend(numbers(input).into_iter().map(|(path, number)| (at, path, number)));
        }
        for _ in 0..ROUNDS {
            let Some(is) = outcome(&behind) else { return Ok(None) };
            match number_changes(&is, &wanted) {
                None => return Ok(None),
                Some(left) if left.is_empty() => return Ok(Some(behind)),
                Some(_) => {}
            }
            let base = flat(&is);
            let left: Vec<f64> = flat(&wanted).iter().zip(&base).map(|(wanted, is)| wanted - is).collect();
            let mut columns: Vec<Vec<f64>> = Vec::with_capacity(places.len());
            for (at, path, number) in &places {
                if (self.stopped)() {
                    return Err(STOPPED.into());
                }
                // A count takes only whole steps.
                let steps = [number.abs().max(1.0) * 1e-3, 1.0];
                let column = steps.into_iter().find_map(|step| {
                    let mut moved = behind.clone();
                    put(&mut moved[*at].1, &(path.clone(), What::Is(json!(number + step))))?;
                    let moved = outcome(&moved)?;
                    number_changes(&is, &moved)?;
                    Some(flat(&moved).iter().zip(&base).map(|(is, was)| (is - was) / step).collect())
                });
                columns.push(column.unwrap_or_else(|| vec![0.0; base.len()]));
            }
            let Some(steps) = fewest_steps(&columns, &left) else { return Ok(None) };
            for (place, step) in steps {
                let (at, path, number) = &mut places[place];
                *number = shortest(*number + step);
                put(&mut behind[*at].1, &(path.clone(), What::Is(json!(number))));
            }
        }
        Ok(None)
    }

    /// The ids of the features the new text should make, in order.
    fn plan(&self) -> Vec<FeatureId> {
        let new = |at: Option<usize>| {
            self.inserted.iter().filter(move |(before, _)| *before == at).flat_map(|(_, ids)| ids.iter().copied())
        };
        let mut plan = Vec::new();
        for (i, call) in self.script.calls.iter().enumerate() {
            plan.extend(new(Some(i)));
            if !self.removed.contains(&i) {
                plan.extend(&call.made);
            }
        }
        plan.extend(new(None));
        plan
    }

    /// The text with the changes made.
    fn done(mut self) -> Result<String, String> {
        self.write_changes()?;
        let mut source = self.edits.apply().ok_or(UNSAID)?;
        if !self.end.is_empty() {
            source.truncate(source.trim_end().len());
            source += &format!("\n{}\n", self.end.join("\n"));
        }
        edit::outline(&source).map_err(|_| UNSAID.to_owned())?;
        Ok(source)
    }
}

/// The commands with changes made to what they are given: the deepest first, as places are
/// those from before.
fn changed(behind: &Behind, changes: &[(usize, Change)]) -> Option<Behind> {
    let mut behind = behind.clone();
    let mut changes: Vec<_> = changes.iter().collect();
    changes.sort_by_key(|(_, (path, what))| (matches!(what, What::List { .. }), std::cmp::Reverse(path.len())));
    for (at, change) in changes {
        put(&mut behind[*at].1, change)?;
    }
    Some(behind)
}

/// What commands make of the part `before` them: the first makes features, of which this is
/// number `nth`, and the others change that one.
fn made_by(before: &Document, commands: &[(&str, &Value)], nth: usize) -> Option<model::FeatureKind> {
    let mut copy = before.scratch();
    let mut run = Run::after(&copy);
    let had: BTreeSet<_> = copy.features.iter().map(|f| f.id).collect();
    let mut own: Option<(u64, String)> = None;
    for (op, input) in commands {
        let mut input = (*input).clone();
        if let Some((_, name)) = &own
            && let Some(key) = ["feature", "sketch"].into_iter().find(|key| input[*key].is_string())
        {
            input[key] = json!(name);
        }
        line(op, &input).ok()?.run(&mut copy, &mut run).ok()?;
        if own.is_none() {
            own = copy.features.iter().filter(|f| !had.contains(&f.id)).nth(nth).map(|f| (f.id, f.name.clone()));
        }
    }
    copy.model().feature(crate::document::model_id(own?.0)).map(|f| f.kind.clone())
}

/// Whether an argument is written out, but for questions that find faces and edges, which are
/// written again.
fn written_out(node: &Node) -> bool {
    match &node.kind {
        Kind::Plain(_) => true,
        Kind::List { items, open } => !open && items.iter().all(written_out),
        Kind::Fields { fields, open } => !open && fields.iter().all(|field| written_out(&field.value)),
        Kind::Asked(name, given) => super::functions::finds(name) && given.iter().all(written_out),
        Kind::Named(_) | Kind::Worked => false,
    }
}

/// Every text in an argument, with the field it is in and where it is.
fn collect<'n>(node: &'n Node, key: &'n str, at: &mut Vec<Step>, out: &mut Vec<(&'n str, Vec<Step>, &'n str)>) {
    let mut inside = |step: Step, node: &'n Node, key: &'n str| {
        at.push(step);
        collect(node, key, at, out);
        at.pop();
    };
    match &node.kind {
        Kind::Plain(Value::String(text)) => out.push((key, at.clone(), text)),
        Kind::List { items, .. } => {
            items.iter().enumerate().for_each(|(i, item)| inside(Step::Item(i), item, key));
        }
        Kind::Fields { fields, .. } => {
            fields.iter().for_each(|field| inside(Step::Field(field.name.clone()), &field.value, &field.name));
        }
        _ => {}
    }
}

fn is_text(node: Option<&Node>, text: &str) -> bool {
    node.is_some_and(|node| node.kind == Kind::Plain(Value::from(text)))
}

fn worked_out(what: &str, line: u32) -> String {
    format!("{what} is worked out in the script, so it can't be changed here. Change line {line} of the script.")
}

/// Whether two parts are the same to someone who uses them.
pub(super) fn same_part(a: &Contents, b: &Contents) -> bool {
    a.features.len() == b.features.len()
        && a.features.iter().zip(&b.features).all(|(a, b)| a.id == b.id && same(a, b))
        && globals(a) == globals(b)
        && same_drivers(a, b)
        && a.material == b.material
        && a.configurations == b.configurations
}

/// The part's named values, a plain number as the number it is.
fn globals(contents: &Contents) -> BTreeMap<&str, String> {
    let number = |text: &str| text.trim().parse::<f64>().map_or_else(|_| text.to_owned(), |n| shortest(n).to_string());
    contents.values.globals().map(|(name, text)| (name, number(text))).collect()
}

fn same_drivers(a: &Contents, b: &Contents) -> bool {
    let (one, other): (Vec<_>, Vec<_>) = (a.values.drivers().collect(), b.values.drivers().collect());
    one.len() == other.len() && one.iter().all(|driver| other.contains(driver))
}

/// Compares all that a run of the new text made with the edited part. Every difference has to
/// follow from something the edit changed in the text, and is told: the answer names what
/// changed as well. Anything else is a refusal.
pub(super) fn explained(made: &Contents, wanted: &Contents, back: &Back) -> Result<Option<String>, String> {
    let of = |contents: &Contents, id| contents.features.iter().find(|f| f.id == id).cloned();
    let mut followed: Vec<String> = Vec::new();
    for feature in &wanted.features {
        match of(made, feature.id) {
            Some(made) if same(&made, feature) => {}
            _ if back.edited.contains(&feature.id) => {
                return Err(format!("The script makes {} another way than you changed it.", feature.name));
            }
            _ => followed.push(feature.name.clone()),
        }
    }
    for feature in made.features.iter().filter(|f| of(wanted, f.id).is_none()) {
        if back.gone.contains(&feature.id) {
            return Err(format!("The script still makes {}.", feature.name));
        }
        followed.push(feature.name.clone());
    }
    let order = |a: &Contents, b: &Contents| -> Vec<FeatureId> {
        a.features.iter().map(|f| f.id).filter(|id| of(b, *id).is_some()).collect()
    };
    if order(made, wanted) != order(wanted, made) {
        return Err("The script makes the features in another order.".into());
    }
    let (new, own) = (globals(made), globals(wanted));
    for name in new.keys().chain(own.keys()).collect::<BTreeSet<_>>() {
        if new.get(name) != own.get(name) {
            if back.values.contains(*name) {
                return Err(format!("The script gives {name} another value than you did."));
            }
            followed.push((*name).to_owned());
        }
    }
    if !same_drivers(made, wanted) {
        return Err("The script sets other formulas.".into());
    }
    if made.material != wanted.material {
        return Err("The script sets another material.".into());
    }
    if made.configurations != wanted.configurations {
        return Err(CONFIGURATIONS.into());
    }
    if followed.is_empty() {
        return Ok(None);
    }
    let shown = followed.len().min(4);
    let more = followed.len() - shown;
    let mut list = followed[..shown].join(", ");
    if more > 0 {
        list += &format!(" and {more} more");
    }
    if !back.flows {
        return Err(format!("With this change the script would also change {list}."));
    }
    Ok(Some(format!("The script works out other things from this, so {list} changed too.")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_are_compared_item_by_item() {
        let items = |old: Value, new: Value| {
            let changes = differences(&old, &new);
            let mut made = old;
            let mut order: Vec<_> = changes.iter().collect();
            order.sort_by_key(|(path, what)| (matches!(what, What::List { .. }), std::cmp::Reverse(path.len())));
            order.into_iter().for_each(|change| put(&mut made, change).unwrap());
            assert!(alike(&made, &new), "{made} {new}");
            changes
                .iter()
                .map(|(_, what)| if let What::List { items, .. } = what { items.len() } else { 1 })
                .sum::<usize>()
        };
        assert_eq!(items(json!(["a", "b", "c", "d"]), json!(["a", "c", "d"])), 1);
        assert_eq!(items(json!(["a", "b"]), json!(["a", "x", "b"])), 1);
        // One point goes and another moves.
        assert_eq!(items(json!([[0, 0], [9, 0], [0, 9]]), json!([[9, 0], [0, 8]])), 2);
        // A point in other coordinates is a new one.
        assert_eq!(items(json!([[0, 0, 5]]), json!([[0, 0, 5], [3, 4]])), 1);
        assert_eq!(items(json!([]), json!([1, 2])), 2);
        assert_eq!(items(json!({ "a": [1, 2], "b": 1 }), json!({ "a": [1, 3], "c": 1 })), 3);
        assert_eq!(items(json!([1.0, 2.0]), json!([1.000_000_000_1, 2])), 0);
    }
}

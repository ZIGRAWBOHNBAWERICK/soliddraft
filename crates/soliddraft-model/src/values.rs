//! Named values and dimension bindings stored with the part's truth.
//!
//! Globals are named expressions. Every number typed into a feature is a parameter: it
//! has a default name, such as `BossExtrude1.Depth`, and a formula may read it or drive
//! it. One graph holds both, so a dimension can feed a global and a global a dimension.
//! A parameter's name is stored only once something uses it or the user renames it;
//! until then it follows its feature's name.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use soliddraft_kernel_api::{Amount, BodyAccuracy};
use soliddraft_sketch::ConstraintId;

use crate::params::{self, Parameter, Unit};
use crate::value_expr::{
    self, Expr, Expression, NamedValue, PhysicalProperty, Quantity, check_name, check_parameter_name, evaluate_tree,
    evaluate_tree_with, rename_tokens, unresolved,
};
use crate::{Document, Feature, FeatureId, FeatureKind};

const MAX_DEPENDENCY_DEPTH: usize = 32;
const NEEDS_BODY: &str = "mass and volume require the built part";

/// A driven feature input, identified independently of its display name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    /// A sketch constraint with a numeric dimension.
    Dimension {
        /// Stable sketch identity.
        feature: FeatureId,
        /// Stable dimension identity.
        constraint: ConstraintId,
    },
    /// An extrusion's depth in millimetres.
    Depth {
        /// Stable extrusion identity.
        feature: FeatureId,
    },
    /// Another number a feature stores, such as a fillet's radius or a pattern's count.
    Parameter {
        /// Stable feature identity.
        feature: FeatureId,
        /// Which number.
        parameter: Parameter,
    },
}

impl Input {
    /// The feature that owns this input.
    pub fn feature(&self) -> FeatureId {
        match *self {
            Self::Dimension { feature, .. } | Self::Depth { feature } | Self::Parameter { feature, .. } => feature,
        }
    }
}

/// Authored values and bindings. Empty state is omitted from old-format truth.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Values {
    entries: Vec<NamedValue>,
    bindings: Vec<Binding>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) tracked: Vec<crate::tracked::Row>,
    /// Parameter names that no longer follow their feature's name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    names: Vec<Pin>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) degrees: bool,
    /// Formulas compare numbers to 15 significant digits, and a final sum whose two sides
    /// agree there comes to zero, as in Excel. Parts saved before formulas followed Excel
    /// lack it and keep exact binary arithmetic, so the values they saved still hold.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) excel_numbers: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    comments: BTreeMap<String, String>,
    /// The stored numbers the expressions read, from the last check against features.
    #[serde(skip)]
    known: Known,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Binding {
    input: Input,
    expression: Expression,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Pin {
    input: Input,
    name: String,
}

/// Stored numbers by input. A cache: it never makes two states differ.
impl Default for Values {
    fn default() -> Self {
        Values {
            entries: Vec::new(),
            bindings: Vec::new(),
            tracked: Vec::new(),
            names: Vec::new(),
            degrees: false,
            excel_numbers: true,
            comments: BTreeMap::new(),
            known: Known::default(),
        }
    }
}

#[derive(Clone, Default)]
struct Known(Vec<(Input, Quantity, Unit)>);

impl PartialEq for Known {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl std::fmt::Debug for Known {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Known({})", self.0.len())
    }
}

/// One node of the value graph.
#[derive(Clone, PartialEq)]
enum Node {
    Value(u32),
    Input(Input),
}

/// One parameter as the values table lists it.
#[derive(Clone, Debug, PartialEq)]
pub struct ParameterName {
    /// Stable identity.
    pub input: Input,
    /// The name formulas use.
    pub name: String,
    /// What the user reads, such as `Head diameter` or `Distance`.
    pub words: String,
    /// What it measures.
    pub unit: Unit,
    /// The stored number, before any formula drives it.
    pub stored: f64,
}

/// Resolves the graph, once per node.
struct Resolver<'a> {
    values: &'a Values,
    features: Option<&'a [Feature]>,
    done: Vec<(Node, Quantity, usize)>,
    visiting: Vec<Node>,
    physical: Option<&'a PhysicalValues>,
}

pub(crate) struct PhysicalValues {
    mass: Result<Amount, String>,
    volume: Result<Amount, String>,
}

impl PhysicalValues {
    fn get(&self, property: PhysicalProperty) -> Result<Quantity, String> {
        let (amount, length, mass) = match property {
            PhysicalProperty::Mass => (&self.mass, 0, 1),
            PhysicalProperty::Volume => (&self.volume, 3, 0),
        };
        let amount = *amount.as_ref().map_err(Clone::clone)?;
        let estimate = amount.estimate().is_some();
        Ok(Quantity { length, mass, estimate, ..Quantity::number(amount.without_mark()) })
    }
}

impl Resolver<'_> {
    fn new<'a>(values: &'a Values, features: Option<&'a [Feature]>) -> Resolver<'a> {
        Resolver { values, features, done: Vec::new(), visiting: Vec::new(), physical: None }
    }

    fn stored(&self, input: &Input) -> Result<(Quantity, Unit), String> {
        let found = match self.features {
            Some(features) => params::read(features, input).map(|(value, unit)| {
                let (length, angle) = unit.dimensions();
                (Quantity { length, angle, ..Quantity::number(value) }, unit)
            }),
            None => self.values.known.0.iter().find(|(i, ..)| i == input).map(|(_, q, u)| (*q, *u)),
        };
        found.ok_or_else(|| match self.values.pinned(input) {
            Some(name) => format!("{name} belongs to a feature that is gone"),
            None => "a value belongs to a feature that is gone".into(),
        })
    }

    fn get(&mut self, node: &Node) -> Result<(Quantity, usize), String> {
        if let Some((_, q, depth)) = self.done.iter().find(|(n, ..)| n == node) {
            return Ok((*q, *depth));
        }
        if self.visiting.contains(node) {
            return Err("value cycle".into());
        }
        if self.visiting.len() >= MAX_DEPENDENCY_DEPTH {
            return Err("value graph is too deep".into());
        }
        let (expression, unit) = match node {
            Node::Value(id) => {
                let v = self.values.entries.iter().find(|v| v.id == *id).ok_or("missing value reference")?;
                (Some(&v.expression), None)
            }
            Node::Input(input) => {
                let (stored, unit) = self.stored(input)?;
                match self.values.bindings.iter().find(|b| b.input == *input) {
                    Some(b) => (Some(&b.expression), Some(unit)),
                    None => {
                        self.done.push((node.clone(), stored, 1));
                        return Ok((stored, 1));
                    }
                }
            }
        };
        let expression = expression.expect("set above");
        self.visiting.push(node.clone());
        let mut depth = 1;
        let (degrees, excel) = (self.values.degrees, self.values.excel_numbers);
        // Whatever the formula does with an estimate, what comes of it is one.
        let mut estimate = false;
        let quantity = evaluate_tree_with(&expression.tree, degrees, excel, &mut |atom| {
            // A name nothing had when the formula was read reads what has it now.
            let named;
            let atom = match atom {
                Expr::Name(token) => {
                    named = self.values.lookup(token, true)?;
                    &named
                }
                other => other,
            };
            let next = match atom {
                Expr::Ref(id) => Node::Value(*id),
                Expr::Param(input) => Node::Input(input.clone()),
                Expr::Physical(property) => {
                    let quantity = self.physical.ok_or(NEEDS_BODY)?.get(*property)?;
                    estimate |= quantity.estimate;
                    return Ok(quantity);
                }
                _ => return Err(unresolved(atom)),
            };
            let (quantity, dependency_depth) = self.get(&next)?;
            estimate |= quantity.estimate;
            depth = depth.max(dependency_depth + 1);
            Ok(quantity)
        });
        self.visiting.pop();
        let mut q = quantity.map_err(|error| {
            if unit.is_some() && error == NEEDS_BODY {
                "value cycle: a feature cannot depend on the mass or volume of its own part".into()
            } else {
                error
            }
        })?;
        if depth > MAX_DEPENDENCY_DEPTH {
            return Err("value graph is too deep".into());
        }
        if let Some(unit) = unit {
            let use_input_unit = expression.is_bare_literal() || expression.is_formula() && q.is_unitless();
            q = coerce(q, unit, use_input_unit)?;
        }
        q.estimate = estimate;
        self.done.push((node.clone(), q, depth));
        Ok((q, depth))
    }

    fn validate_globals(&mut self) -> Result<(), String> {
        for value in &self.values.entries {
            if let Err(error) = self.get(&Node::Value(value.id))
                && error != NEEDS_BODY
            {
                return Err(error);
            }
        }
        Ok(())
    }

    /// The stored numbers this resolution read, for later reads without features.
    fn known(&self) -> Known {
        let mut out = Vec::new();
        for (node, ..) in &self.done {
            if let Node::Input(input) = node
                && let Ok((q, unit)) = self.stored(input)
            {
                out.push((input.clone(), q, unit));
            }
        }
        Known(out)
    }
}

/// A driven input's quantity in its own unit. A bare number takes the input's unit; a
/// count or a plain number also takes a number in document units.
fn coerce(mut q: Quantity, unit: Unit, bare: bool) -> Result<Quantity, String> {
    let wanted = unit.dimensions();
    if bare || matches!(unit, Unit::Count | Unit::Number) && (q.length, q.angle) == (1, 0) {
        (q.length, q.angle) = wanted;
    }
    if (q.length, q.angle) != wanted || q.mass != 0 {
        return Err(match unit {
            Unit::Length => "the input needs a length".into(),
            Unit::Angle => "the input needs an angle".into(),
            Unit::Count => "the input needs a count".into(),
            Unit::Number => "the input needs a plain number".into(),
        });
    }
    q.logical = false;
    Ok(q)
}

impl Values {
    /// Whether there is no value data to persist.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
            && self.bindings.is_empty()
            && self.tracked.is_empty()
            && self.names.is_empty()
            && !self.degrees
            && self.comments.is_empty()
    }

    /// Each global's name and expression text, in creation order.
    pub fn globals(&self) -> impl Iterator<Item = (&str, &str)> {
        self.entries.iter().map(|value| (value.name.as_str(), value.expression.text()))
    }

    /// Each global's number, which it keeps when it is renamed, with its name and text.
    pub fn numbered(&self) -> impl Iterator<Item = (u32, &str, &str)> {
        self.entries.iter().map(|value| (value.id, value.name.as_str(), value.expression.text()))
    }

    /// Each driven input and its expression text.
    pub fn drivers(&self) -> impl Iterator<Item = (&Input, &str)> {
        self.bindings.iter().map(|binding| (&binding.input, binding.expression.text()))
    }

    /// Whether a script says the same of both: the named values, what they drive and how
    /// formulas are read. Comments, given names and tracked measurements are not in a script.
    pub(crate) fn says_the_same(&self, other: &Self) -> bool {
        self.entries == other.entries
            && self.bindings == other.bindings
            && (self.degrees, self.excel_numbers) == (other.degrees, other.excel_numbers)
    }

    /// No values, read by the same rules.
    pub(crate) fn without_values(&self) -> Self {
        Self { degrees: self.degrees, excel_numbers: self.excel_numbers, ..Self::default() }
    }

    /// Takes over the comments, names and tracked measurements of `old` that still have
    /// what they belong to.
    pub(crate) fn keep_notes(&mut self, old: &Values, features: &[Feature]) {
        let here = |input: &Input| params::read(features, input).is_some();
        for pin in &old.names {
            let free = self.names.iter().all(|p| p.input != pin.input && p.name != pin.name);
            if free && !self.is_global(&pin.name) && here(&pin.input) {
                self.names.push(pin.clone());
            }
        }
        for (name, comment) in &old.comments {
            if self.is_global(name) || self.names.iter().any(|p| p.name == *name) {
                self.comments.entry(name.clone()).or_insert_with(|| comment.clone());
            }
        }
        if self.tracked.is_empty() {
            self.tracked.clone_from(&old.tracked);
        }
    }

    /// These values with what made `edited` of `base`: values renamed, set, added and removed,
    /// and what they drive. `features` are the ones they are for.
    pub(crate) fn with_changes(&self, base: &Self, edited: &Self, features: &[Feature]) -> Result<Self, String> {
        if base == edited {
            return Ok(self.clone());
        }
        let mut next = self.clone();
        let own = |values: &Self, id: u32| values.entries.iter().find(|v| v.id == id).cloned();
        for new in &edited.entries {
            if let Some(old) = own(base, new.id).filter(|old| old.name != new.name && next.is_global(&old.name)) {
                next.rename(&old.name, &new.name, features, std::iter::empty())?;
            }
        }
        for pin in &edited.names {
            match base.pinned(&pin.input) {
                Some(name) if name == pin.name => {}
                Some(name) if next.pinned(&pin.input) == Some(name) => {
                    next.rename(name, &pin.name, features, std::iter::empty())?;
                }
                _ => {
                    next.names.retain(|p| p.input != pin.input);
                    next.names.push(pin.clone());
                }
            }
        }
        let let_go = |input: &Input| {
            let drives = |values: &Self| values.bindings.iter().any(|b| b.input == *input);
            drives(base) && !drives(edited)
        };
        next.bindings.retain(|b| !let_go(&b.input));

        // A value may read one that comes after it here, so each is tried until all are in.
        enum Said<'v> {
            Value(&'v str, &'v str),
            Drive(&'v Input, &'v str),
        }
        let mut left: Vec<Said<'_>> = Vec::new();
        for value in &edited.entries {
            let text = value.expression.text.as_str();
            if own(base, value.id).is_none_or(|old| old.expression.text != text)
                && next.expression(&value.name) != Some(text)
            {
                left.push(Said::Value(&value.name, text));
            }
        }
        for binding in &edited.bindings {
            let text = binding.expression.text.as_str();
            if base.driver(&binding.input) != Some(text) && next.driver(&binding.input) != Some(text) {
                left.push(Said::Drive(&binding.input, text));
            }
        }
        while !left.is_empty() {
            let (count, mut why) = (left.len(), String::new());
            left.retain(|said| {
                let mut with = next.clone();
                let done = match said {
                    Said::Value(name, text) => with.set(name, text, features),
                    Said::Drive(input, text) => with.drive((*input).clone(), text, features),
                };
                match done {
                    Ok(()) => next = with,
                    Err(error) => {
                        why = error;
                        return true;
                    }
                }
                false
            });
            if left.len() == count {
                return Err(why);
            }
        }
        let mut gone: Vec<&NamedValue> =
            base.entries.iter().filter(|old| own(edited, old.id).is_none() && next.is_global(&old.name)).collect();
        while let Some(at) = gone.iter().position(|old| next.remove(&old.name).is_ok()) {
            gone.remove(at);
        }
        if let Some(old) = gone.first() {
            return next.remove(&old.name).map(|()| next);
        }
        for name in base.comments.keys().filter(|name| !edited.comments.contains_key(*name)) {
            next.comments.remove(name);
        }
        for (name, comment) in &edited.comments {
            if base.comments.get(name) != Some(comment) {
                next.comments.insert(name.clone(), comment.clone());
            }
        }
        if base.tracked != edited.tracked {
            next.tracked.clone_from(&edited.tracked);
        }
        if base.degrees != edited.degrees {
            next.degrees = edited.degrees;
        }
        if base.excel_numbers != edited.excel_numbers {
            next.excel_numbers = edited.excel_numbers;
        }
        Ok(next)
    }

    /// Drops what belongs to a feature that is not in `features`.
    pub(crate) fn keep_only(&mut self, features: &[Feature]) {
        self.bindings.retain(|b| params::read(features, &b.input).is_some());
        self.names.retain(|p| params::read(features, &p.input).is_some());
        self.tracked.clear();
    }

    fn pinned(&self, input: &Input) -> Option<&str> {
        self.names.iter().find(|p| p.input == *input).map(|p| p.name.as_str())
    }

    fn is_global(&self, name: &str) -> bool {
        self.entries.iter().any(|v| v.name == name)
    }

    /// Whether `name` is a global, as opposed to a parameter or nothing.
    pub fn has_global(&self, name: &str) -> bool {
        self.is_global(name)
    }

    pub(crate) fn comment(&self, name: &str) -> &str {
        self.comments.get(name).map_or("", String::as_str)
    }

    pub(crate) fn set_comment(&mut self, name: &str, text: &str, features: &[Feature]) -> Result<(), String> {
        if text.is_empty() {
            self.comments.remove(name);
        } else {
            if text.len() > 1024 {
                return Err("a parameter comment holds up to 1024 bytes".into());
            }
            if !self.is_global(name) && self.parameter(name, features).is_none() {
                return Err(format!("unknown value {name}"));
            }
            self.comments.insert(name.into(), text.into());
        }
        Ok(())
    }

    /// Every parameter of `features`, in tree order, with the name formulas use.
    pub fn parameter_names(&self, features: &[Feature]) -> Vec<ParameterName> {
        let mut taken: Vec<String> = self
            .entries
            .iter()
            .map(|v| v.name.clone())
            .chain(self.tracked.iter().map(|r| r.name.clone()))
            .chain(self.names.iter().map(|p| p.name.clone()))
            .collect();
        let mut out = Vec::new();
        for feature in features {
            let part = params::name_part(feature);
            for p in params::parameters(feature) {
                let name = match self.pinned(&p.input) {
                    Some(name) => name.to_owned(),
                    None => {
                        let base = format!("{part}.{}", p.label);
                        let name = std::iter::once(base.clone())
                            .chain((2..).map(|n| format!("{base}_{n}")))
                            .find(|n| !taken.contains(n))
                            .expect("an unused name");
                        taken.push(name.clone());
                        name
                    }
                };
                out.push(ParameterName { input: p.input, name, words: p.words, unit: p.unit, stored: p.value });
            }
        }
        out
    }

    /// The parameter called `name`, pinning its name so later renames of its feature keep
    /// what refers to it.
    fn parameter(&mut self, name: &str, features: &[Feature]) -> Option<Input> {
        if let Some(pin) = self.names.iter().find(|p| p.name == name) {
            return Some(pin.input.clone());
        }
        let found = self.parameter_names(features).into_iter().find(|p| p.name == name)?;
        self.names.push(Pin { input: found.input.clone(), name: name.to_owned() });
        Some(found.input)
    }

    /// Pins every parameter `text` names.
    fn pin_references(&mut self, text: &str, features: &[Feature]) {
        for name in value_expr::names(text) {
            let insensitive = text.starts_with('=');
            if self.lookup(&name, insensitive).is_ok() {
                continue;
            }
            if self.parameter(&name, features).is_none() && insensitive {
                let mut matches =
                    self.parameter_names(features).into_iter().filter(|p| p.name.eq_ignore_ascii_case(&name));
                if let Some(parameter) = matches.next().filter(|_| matches.next().is_none()) {
                    self.parameter(&parameter.name, features);
                }
            }
        }
    }

    /// Pins the parameters a cell's own name and text name, before an overlay reads them.
    pub(crate) fn pin_cell(&mut self, name: &str, text: &str, features: &[Feature]) {
        if !self.is_global(name) {
            self.parameter(name, features);
        }
        self.pin_references(text, features);
    }

    pub(crate) fn set(&mut self, name: &str, text: &str, features: &[Feature]) -> Result<(), String> {
        check_name(name)?;
        if self.tracked.iter().any(|r| r.name == name) {
            return Err(format!("{name} is tracked and cannot be set"));
        }
        if self.names.iter().any(|p| p.name == name) {
            return Err(format!("the name {name} is already taken"));
        }
        if !self.is_global(name) {
            if physical_property(name).is_some() || matches!(name.to_ascii_uppercase().as_str(), "TRUE" | "FALSE") {
                return Err(format!("{name} is reserved for formulas"));
            }
            if self.entries.len() + self.tracked.len() >= 256 {
                return Err("at most 256 named values are supported".into());
            }
            let id = self
                .entries
                .iter()
                .map(|v| v.id)
                .max()
                .unwrap_or(0)
                .checked_add(1)
                .ok_or("value identifiers exhausted")?;
            self.entries.push(NamedValue { id, name: name.into(), expression: Expression::zero() });
        }
        self.pin_references(text, features);
        let expression = self.parse(text)?;
        self.entries.iter_mut().find(|v| v.name == name).expect("inserted above").expression = expression;
        Resolver::new(self, Some(features)).validate_globals()?;
        Ok(())
    }

    /// Lets go of the dimensions that sketch `feature` no longer has, as `features` stand:
    /// a deleted dimension takes its drive and its pinned name with it. A dimension turned
    /// into a reference keeps them, so that edit is still refused rather than dropping an
    /// expression. Refuses while another value still reads a deleted one. Returns the
    /// dimensions let go of, with their pinned names.
    pub(crate) fn forget_dimensions(
        &mut self,
        feature: FeatureId,
        features: &[Feature],
    ) -> Result<Vec<(Input, Option<String>)>, String> {
        let sketch = match features.iter().find(|f| f.id == feature).map(|f| &f.kind) {
            Some(FeatureKind::Sketch(sketch)) => &sketch.sketch,
            _ => return Ok(Vec::new()),
        };
        let gone = |input: &Input| matches!(input, Input::Dimension { feature: f, constraint } if *f == feature && sketch.constraint(*constraint).is_none());
        let mut lost: Vec<Input> = Vec::new();
        for input in self.bindings.iter().map(|b| &b.input).chain(self.names.iter().map(|p| &p.input)) {
            if gone(input) && !lost.contains(input) {
                lost.push(input.clone());
            }
        }
        for input in &lost {
            let name = self.pinned(input).map_or_else(|| "the dimension".to_owned(), str::to_owned);
            let reader =
                self.entries.iter().find(|v| v.expression.reads(input)).map(|v| v.name.clone()).or_else(|| {
                    self.bindings
                        .iter()
                        .find(|b| b.input != *input && b.expression.reads(input))
                        .map(|b| self.pinned(&b.input).map_or_else(|| "a feature's value".to_owned(), str::to_owned))
                });
            if let Some(reader) = reader {
                return Err(format!("{reader} reads {name}; change {reader} before removing the dimension"));
            }
        }
        let lost: Vec<_> = lost.into_iter().map(|input| (self.pinned(&input).map(str::to_owned), input)).collect();
        self.bindings.retain(|b| !lost.iter().any(|(_, input)| *input == b.input));
        self.names.retain(|p| !lost.iter().any(|(_, input)| *input == p.input));
        for (name, _) in &lost {
            if let Some(name) = name {
                self.comments.remove(name);
            }
        }
        Ok(lost.into_iter().map(|(name, input)| (input, name)).collect())
    }

    /// Removes a global that nothing reads.
    pub(crate) fn remove(&mut self, name: &str) -> Result<(), String> {
        let index =
            self.entries.iter().position(|v| v.name == name).ok_or_else(|| format!("no global named {name}"))?;
        let id = self.entries[index].id;
        let readers = self
            .entries
            .iter()
            .filter(|v| v.expression.references().contains(&id))
            .map(|v| v.name.clone())
            .chain(
                self.bindings
                    .iter()
                    .filter(|b| b.expression.references().contains(&id))
                    .map(|b| self.pinned(&b.input).map_or_else(|| "a feature's value".to_owned(), str::to_owned)),
            )
            .collect::<Vec<_>>();
        if let Some(reader) = readers.first() {
            return Err(format!("{name} is used by {reader}"));
        }
        self.entries.remove(index);
        self.comments.remove(name);
        Ok(())
    }

    pub(crate) fn expression(&self, name: &str) -> Option<&str> {
        if let Some(v) = self.entries.iter().find(|v| v.name == name) {
            return Some(v.expression.text.as_str());
        }
        let pin = self.names.iter().find(|p| p.name == name)?;
        self.bindings.iter().find(|b| b.input == pin.input).map(|b| b.expression.text.as_str())
    }

    /// This state with each override in place: a global's expression, or a parameter's
    /// driver. The overrides' parameters must be pinned already.
    pub(crate) fn overlay(
        &self,
        overrides: &std::collections::BTreeMap<String, String>,
        features: &[Feature],
    ) -> Result<Self, String> {
        let mut next = self.clone();
        for (name, text) in overrides {
            let expression = self.parse(text)?;
            if let Some(entry) = next.entries.iter_mut().find(|v| v.name == *name) {
                entry.expression = expression;
            } else if let Some(pin) = self.names.iter().find(|p| p.name == *name) {
                next.bind(pin.input.clone(), expression);
            } else {
                return Err(format!("unknown value {name}"));
            }
        }
        next.refresh(features)?;
        Ok(next)
    }

    /// Resolves every global against `features` and keeps the numbers it read.
    fn refresh(&mut self, features: &[Feature]) -> Result<(), String> {
        let mut resolver = Resolver::new(self, Some(features));
        resolver.validate_globals()?;
        let known = resolver.known();
        self.known = known;
        Ok(())
    }

    fn bind(&mut self, input: Input, expression: Expression) {
        if let Some(binding) = self.bindings.iter_mut().find(|b| b.input == input) {
            binding.expression = expression;
        } else {
            self.bindings.push(Binding { input, expression });
        }
    }

    pub(crate) fn drive(&mut self, input: Input, text: &str, features: &[Feature]) -> Result<(), String> {
        self.pin_references(text, features);
        let expression = self.parse(text)?;
        self.bind(input, expression);
        Ok(())
    }

    /// Sets a cell of the file's Default column. A global takes the text as its
    /// expression. A parameter takes a plain number as its stored value, as editing the
    /// feature does, and anything else as its driver; with no text it keeps the number it
    /// has now and is no longer driven.
    pub(crate) fn set_default_cell(
        &mut self,
        name: &str,
        text: Option<&str>,
        features: &mut [Feature],
    ) -> Result<(), String> {
        if self.is_global(name) {
            let text = text.ok_or_else(|| format!("{name} needs a value; delete it to remove it"))?;
            return self.set(name, text, features);
        }
        let input = self.parameter(name, features).ok_or_else(|| format!("unknown value {name}"))?;
        let value = match text {
            Some(text) => {
                self.pin_references(text, features);
                let expression = self.parse(text)?;
                if !expression.is_literal() {
                    self.bind(input, expression);
                    return Ok(());
                }
                self.literal(&input, &expression, features)?
            }
            None => {
                let mut resolver = Resolver::new(self, Some(features));
                resolver.get(&Node::Input(input.clone()))?.0.value
            }
        };
        self.bindings.retain(|b| b.input != input);
        let feature = features.iter_mut().find(|f| f.id == input.feature()).ok_or("the feature is gone")?;
        params::write(feature, &input, value)
    }

    /// What a literal comes to as `input`'s number.
    fn literal(&self, input: &Input, expression: &Expression, features: &[Feature]) -> Result<f64, String> {
        let (_, unit) = params::read(features, input).ok_or("the feature is gone")?;
        let q = evaluate_tree(&expression.tree, &mut |_| Err("missing value".into()))?;
        Ok(coerce(q, unit, expression.is_bare_literal())?.value)
    }

    pub(crate) fn rename<'a>(
        &mut self,
        name: &str,
        to: &str,
        features: &[Feature],
        overrides: impl Iterator<Item = &'a mut String>,
    ) -> Result<(), String> {
        let taken = |values: &Values, input: Option<&Input>| {
            values.is_global(to)
                || values.tracked.iter().any(|r| r.name == to)
                || values.parameter_names(features).iter().any(|p| p.name == to && Some(&p.input) != input)
        };
        if let Some(row) = self.tracked.iter().position(|r| r.name == name) {
            check_name(to)?;
            if to != name && taken(self, None) {
                return Err(format!("the name {to} is already taken"));
            }
            self.tracked[row].name = to.into();
            return Ok(());
        }
        let before = self.clone();
        let renamed = if let Some(index) = self.entries.iter().position(|v| v.name == name) {
            check_name(to)?;
            if name != to
                && (physical_property(to).is_some()
                    || to.eq_ignore_ascii_case("TRUE")
                    || to.eq_ignore_ascii_case("FALSE"))
            {
                return Err(format!("{to} is reserved for formulas"));
            }
            if to != name && taken(self, None) {
                return Err(format!("the name {to} is already taken"));
            }
            self.entries[index].name = to.into();
            Expr::Ref(self.entries[index].id)
        } else {
            check_parameter_name(to)?;
            let input = self.parameter(name, features).ok_or_else(|| format!("no value named {name}"))?;
            if to != name && taken(self, Some(&input)) {
                return Err(format!("the name {to} is already taken"));
            }
            self.names.iter_mut().find(|p| p.input == input).expect("pinned above").name = to.into();
            Expr::Param(input)
        };
        let replacement = |token: &str, formula| {
            if !token.eq_ignore_ascii_case(name) && !token.eq_ignore_ascii_case(to) {
                return None;
            }
            let reference = before.lookup(token, formula).ok()?;
            if reference == renamed {
                return Some(to);
            }
            // A new spelling can shadow a case-insensitive reference. Keep it bound
            // by spelling the other reference exactly as its value or parameter.
            if formula && token.eq_ignore_ascii_case(to) {
                return match reference {
                    Expr::Ref(id) => before.entries.iter().find(|v| v.id == id).map(|v| v.name.as_str()),
                    Expr::Param(input) => before.names.iter().find(|p| p.input == input).map(|p| p.name.as_str()),
                    _ => None,
                };
            }
            None
        };
        for text in self
            .entries
            .iter_mut()
            .map(|v| &mut v.expression.text)
            .chain(self.bindings.iter_mut().map(|b| &mut b.expression.text))
        {
            *text = rename_tokens(text, replacement);
        }
        for text in overrides {
            *text = rename_tokens(text, replacement);
        }
        if let Some(comment) = self.comments.remove(name) {
            self.comments.insert(to.into(), comment);
        }
        Ok(())
    }

    fn lookup(&self, token: &str, insensitive: bool) -> Result<Expr, String> {
        if self.tracked.iter().any(|r| r.name == token) {
            return Err(format!("{token} is tracked and cannot drive an expression"));
        }
        if let Some(v) = self.entries.iter().find(|v| v.name == token) {
            return Ok(Expr::Ref(v.id));
        }
        if let Some(pin) = self.names.iter().find(|p| p.name == token) {
            return Ok(Expr::Param(pin.input.clone()));
        }
        if insensitive {
            let mut matches =
                self.entries.iter().filter(|v| v.name.eq_ignore_ascii_case(token)).map(|v| Expr::Ref(v.id)).chain(
                    self.names
                        .iter()
                        .filter(|p| p.name.eq_ignore_ascii_case(token))
                        .map(|p| Expr::Param(p.input.clone())),
                );
            if let Some(reference) = matches.next().filter(|_| matches.next().is_none()) {
                return Ok(reference);
            }
            if let Some(property) = physical_property(token) {
                return Ok(Expr::Physical(property));
            }
        }
        Err(format!("unknown value {token}"))
    }

    fn parse(&self, text: &str) -> Result<Expression, String> {
        value_expr::parse(text, &|token| self.lookup(token, text.starts_with('=')))
            .map(Expression::with_converted_literal)
    }

    /// Whether a value or a driven input is a spreadsheet formula.
    pub(crate) fn holds_formulas(&self) -> bool {
        self.entries.iter().any(|v| v.expression.is_formula())
            || self.bindings.iter().any(|b| b.expression.is_formula())
    }

    /// The values as a file stores them. The number rule is written only beside formulas,
    /// so a part without one saves as it did before the rule existed.
    pub(crate) fn for_file(&self, configuration_formulas: bool) -> Values {
        let mut saved = self.clone();
        saved.excel_numbers &= configuration_formulas || self.holds_formulas();
        saved
    }

    /// Values read from a file. A file without formulas has no saved formula result to keep,
    /// so it takes Excel's rule; one with formulas keeps the rule it was saved under.
    pub(crate) fn keep_file_rule(&mut self, configuration_formulas: bool) {
        if !configuration_formulas && !self.holds_formulas() {
            self.excel_numbers = true;
        }
    }

    pub(crate) fn uses_formula_settings(&self) -> bool {
        self.degrees
            || !self.comments.is_empty()
            || self.entries.iter().any(|v| v.expression.is_formula())
            || self.bindings.iter().any(|b| b.expression.is_formula())
    }

    pub(crate) fn reads_physical_properties(&self) -> bool {
        self.entries.iter().any(|v| v.expression.reads_physical_properties())
    }

    fn check_dependencies(&self) -> Result<(), String> {
        fn visit(
            values: &Values,
            node: Node,
            visiting: &mut Vec<Node>,
            done: &mut Vec<(Node, bool, usize)>,
        ) -> Result<(bool, usize), String> {
            if let Some((_, physical, depth)) = done.iter().find(|(n, ..)| *n == node) {
                return Ok((*physical, *depth));
            }
            if visiting.contains(&node) {
                return Err("value cycle".into());
            }
            if visiting.len() >= MAX_DEPENDENCY_DEPTH {
                return Err("value graph is too deep".into());
            }
            let expression = match &node {
                Node::Value(id) => {
                    Some(&values.entries.iter().find(|v| v.id == *id).ok_or("missing value reference")?.expression)
                }
                Node::Input(input) => {
                    values.bindings.iter().find(|binding| binding.input == *input).map(|b| &b.expression)
                }
            };
            visiting.push(node.clone());
            let mut physical = false;
            let mut depth = 1;
            for dependency in expression.into_iter().flat_map(Expression::dependencies) {
                let next = match dependency {
                    Expr::Ref(id) => Node::Value(*id),
                    Expr::Param(input) => Node::Input(input.clone()),
                    Expr::Physical(_) => {
                        physical = true;
                        continue;
                    }
                    _ => unreachable!(),
                };
                let (reads_physical, nested_depth) = visit(values, next, visiting, done)?;
                physical |= reads_physical;
                depth = depth.max(nested_depth + 1);
            }
            visiting.pop();
            if physical && matches!(node, Node::Input(_)) {
                return Err("value cycle: a feature cannot depend on the mass or volume of its own part".into());
            }
            if depth > MAX_DEPENDENCY_DEPTH {
                return Err("value graph is too deep".into());
            }
            done.push((node, physical, depth));
            Ok((physical, depth))
        }

        let mut done = Vec::new();
        let roots = self
            .entries
            .iter()
            .map(|v| Node::Value(v.id))
            .chain(self.bindings.iter().map(|b| Node::Input(b.input.clone())));
        for root in roots {
            visit(self, root, &mut Vec::new(), &mut done)?;
        }
        Ok(())
    }

    /// Globals in creation order, with resolved document units.
    pub fn summary(&self) -> serde_json::Value {
        let mut resolver = Resolver::new(self, None);
        self.entries
            .iter()
            .map(|v| {
                let q = resolver.get(&Node::Value(v.id)).ok().map(|(quantity, _)| quantity);
                serde_json::json!({"name":v.name,"expression":v.expression.text,"value":q.map(|q| q.value),
                "unit": q.map_or("", value_expr::unit_name)})
            })
            .collect()
    }

    /// Each global's and each parameter's value and unit symbol, in `features`, by name.
    pub(crate) fn column(
        &self,
        features: &[Feature],
        physical: Option<&PhysicalValues>,
    ) -> Vec<(String, Result<Quantity, String>, String)> {
        let mut resolver = Resolver::new(self, Some(features));
        resolver.physical = physical;
        let mut out = Vec::new();
        for v in &self.entries {
            let q = resolver.get(&Node::Value(v.id)).map(|(quantity, _)| quantity);
            let unit = q.as_ref().map_or("", |q| value_expr::unit_name(*q));
            out.push((v.name.clone(), q, unit.to_owned()));
        }
        for p in self.parameter_names(features) {
            let q = resolver.get(&Node::Input(p.input.clone())).map(|(quantity, _)| quantity);
            out.push((p.name, q, p.unit.symbol().to_owned()));
        }
        out
    }

    /// The driver's text for `input`, if a formula drives it.
    pub fn driver(&self, input: &Input) -> Option<&str> {
        self.bindings.iter().find(|b| b.input == *input).map(|b| b.expression.text.as_str())
    }

    /// Expression text by the feature's input labels.
    pub fn expressions(&self, feature: &Feature) -> std::collections::BTreeMap<String, String> {
        self.bindings
            .iter()
            .filter(|b| b.input.feature() == feature.id)
            .filter_map(|b| {
                let key = match b.input {
                    Input::Depth { .. } => "depth".into(),
                    Input::Parameter { parameter, .. } => parameter.key(),
                    Input::Dimension { constraint, .. } => {
                        let FeatureKind::Sketch(sketch) = &feature.kind else {
                            return None;
                        };
                        (sketch
                            .sketch
                            .constraints
                            .iter()
                            .filter(|c| c.is_dimension())
                            .position(|c| c.id == constraint)?
                            + 1)
                        .to_string()
                    }
                };
                Some((key, b.expression.text.clone()))
            })
            .collect()
    }

    /// Checks persisted expressions and bindings, including their stable references, and
    /// returns `features` with every driven input set.
    pub(crate) fn validate(&mut self, features: &[Feature]) -> Result<Vec<Feature>, String> {
        let mut ids = Vec::new();
        let mut names = Vec::new();
        for v in &self.entries {
            check_name(&v.name)?;
            if ids.contains(&v.id) || names.contains(&v.name.as_str()) {
                return Err("duplicate value id or name".into());
            }
            ids.push(v.id);
            names.push(v.name.as_str());
        }
        for row in &self.tracked {
            check_name(&row.name)?;
            if names.contains(&row.name.as_str()) {
                return Err(format!("duplicate value name {}", row.name));
            }
            names.push(&row.name);
            row.source.validate()?;
            if let Some(check) = &row.check
                && crate::tracked::Check::parse(&check.text, row.source.unit())? != *check
            {
                return Err("check text and resolved limit disagree".into());
            }
        }
        if names.len() > 256 {
            return Err("too many named values".into());
        }
        let mut pinned = Vec::new();
        for pin in &self.names {
            check_parameter_name(&pin.name)?;
            if names.contains(&pin.name.as_str()) || pinned.contains(&&pin.input) {
                return Err(format!("duplicate value name {}", pin.name));
            }
            names.push(&pin.name);
            pinned.push(&pin.input);
        }
        if self
            .comments
            .iter()
            .any(|(name, text)| !names.contains(&name.as_str()) || text.is_empty() || text.len() > 1024)
        {
            return Err("invalid parameter comment".into());
        }
        let mut inputs = Vec::new();
        for b in &self.bindings {
            if inputs.contains(&b.input) {
                return Err("an input has two drivers".into());
            }
            inputs.push(b.input.clone());
        }
        // A formula that named what did not exist reads its text again: the name may be taken now.
        let reread = self
            .entries
            .iter()
            .map(|v| &v.expression)
            .chain(self.bindings.iter().map(|b| &b.expression))
            .map(|e| e.names_missing().then(|| self.parse(&e.text).map(|p| p.tree)).transpose())
            .collect::<Result<Vec<_>, _>>()?;
        let expressions = self
            .entries
            .iter_mut()
            .map(|v| &mut v.expression)
            .chain(self.bindings.iter_mut().map(|b| &mut b.expression));
        for (e, tree) in expressions.zip(reread) {
            if let Some(tree) = tree {
                e.tree = tree;
            }
        }
        for e in self.entries.iter().map(|v| &v.expression).chain(self.bindings.iter().map(|b| &b.expression)) {
            if self.parse(&e.text)?.tree != e.tree {
                return Err("expression text and references disagree".into());
            }
        }
        if self.uses_formula_settings() {
            self.check_dependencies()?;
        }
        let mut resolver = Resolver::new(self, Some(features));
        resolver.validate_globals()?;
        let mut next = features.to_vec();
        for b in &self.bindings {
            let (q, _) = resolver.get(&Node::Input(b.input.clone()))?;
            let f = next.iter_mut().find(|f| f.id == b.input.feature()).ok_or("driven feature is missing")?;
            params::write(f, &b.input, q.value)?;
        }
        for (before, after) in features.iter().zip(&next) {
            if before.kind != after.kind {
                Document::check_kind(&after.kind).map_err(|e| e.to_string())?;
            }
        }
        let known = resolver.known();
        self.known = known;
        Ok(next)
    }
}

fn physical_property(token: &str) -> Option<PhysicalProperty> {
    if token.eq_ignore_ascii_case("Mass") {
        Some(PhysicalProperty::Mass)
    } else if token.eq_ignore_ascii_case("Volume") {
        Some(PhysicalProperty::Volume)
    } else {
        None
    }
}

impl Document {
    pub(crate) fn parameter_physical_values(&self) -> PhysicalValues {
        let built = (|| {
            let bodies = self.live_bodies();
            let complete = self.built.iter().all(|b| {
                matches!(
                    b.status,
                    crate::FeatureStatus::Ok | crate::FeatureStatus::Suppressed | crate::FeatureStatus::RolledBack
                )
            });
            if self.built.len() != self.features.len() || !complete || bodies.is_empty() {
                return Err("no built solid to measure".to_owned());
            }
            bodies
                .into_iter()
                .map(|(key, body)| {
                    self.kernel
                        .mass_properties(body)
                        .map(|properties| (key, properties))
                        .map_err(|error| error.to_string())
                })
                .collect::<Result<Vec<_>, _>>()
        })();
        match built {
            Ok(mut properties) => {
                let configuration = self.active_configuration();
                // An approximate body's numbers are estimates, whatever its measurement says.
                for ((_, body), (_, props)) in self.live_bodies().into_iter().zip(&mut properties) {
                    let approximate = self.kernel.body_accuracy(body).is_ok_and(|a| a != BodyAccuracy::Exact);
                    props.volume = props.volume.doubted(approximate);
                }
                let mass = properties.iter().try_fold(Amount::default(), |mass, (body, props)| {
                    soliddraft_materials::mass::of_body(props, self.body_material(*body, configuration))
                        .map(|m| mass + m.kg)
                        .map_err(|error| error.to_string())
                });
                let volume = Ok(properties.iter().map(|(_, props)| props.volume).sum());
                PhysicalValues { mass, volume }
            }
            Err(error) => PhysicalValues { mass: Err(error.clone()), volume: Err(error) },
        }
    }

    /// The document's named values and bindings.
    pub fn values(&self) -> &Values {
        self.configurations.lookup(&self.values)
    }
}

/// Parses a single check limit using the value parser's units and decimal conversion.
pub(crate) fn parse_limit(text: &str, unit: &str) -> Result<f64, String> {
    let expression = Values::default().parse(text)?;
    if !expression.is_literal() {
        return Err("a check needs one literal limit".into());
    }
    let q = value_expr::evaluate(&expression, &std::collections::BTreeMap::new())?;
    let (dimension, name) = match unit {
        "mm" => ((1, 0), "a length"),
        "deg" => ((0, 1), "an angle"),
        _ => ((2, 0), "a area"),
    };
    if !expression.is_bare_literal() && (q.length, q.angle) != dimension {
        return Err(format!("the check needs {name} limit"));
    }
    Ok(q.value)
}

//! Changes a program's text and leaves everything else as its writer left it.
//!
//! [`outline`] lists the calls of a program with the text of each argument. A number the app
//! changed is put in the place of the one written there, so comments, spacing and every
//! other line stay. [`Edits`] collects such changes and [`Edits::apply`] makes them.

use std::collections::HashMap;

use oxc_allocator::Allocator;
use oxc_ast::AstKind;
use oxc_ast::ast::{Argument, CallExpression, Expression, ObjectPropertyKind, Program, PropertyKey, UnaryOperator};
use oxc_ast_visit::Visit;
use oxc_parser::Parser;
use oxc_semantic::{Semantic, SemanticBuilder};
use oxc_span::{GetSpan, SourceType, Span};
use serde_json::{Map, Value};

use crate::Failure;
use crate::strip::line_at;

/// A stretch of the program, in bytes.
pub type Range = std::ops::Range<usize>;

/// One call as written.
#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    /// The function's name, without `part.`.
    pub name: String,
    /// The line the name is on, from 1.
    pub line: u32,
    /// The function's name in the text.
    pub callee: Range,
    /// All of the call.
    pub range: Range,
    /// The statement it is in, when that statement keeps no result.
    pub statement: Option<Range>,
    /// The outermost statement of the program it is in.
    pub outer: Range,
    /// Its arguments.
    pub arguments: Vec<Node>,
}

/// One value as written.
#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    /// Its text.
    pub range: Range,
    /// The line it begins on, from 1.
    pub line: u32,
    /// What is written.
    pub kind: Kind,
}

/// What a value is written as.
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// A plain number, text, true, false or null.
    Plain(Value),
    /// A list.
    List(Vec<Node>),
    /// An object's fields. `open` when it also takes fields from somewhere else.
    Fields {
        /// Each field by name.
        fields: Vec<(String, Node)>,
        /// Whether it has more than these.
        open: bool,
    },
    /// The name of a constant that is a plain number or a size, which stands here.
    Named(Box<Node>),
    /// What another call answers: its function's name and arguments.
    Asked(String, Vec<Node>),
    /// Anything else the program works out.
    Worked,
}

impl Node {
    /// The value, when all of it is written out.
    pub fn plain(&self) -> Option<Value> {
        match &self.kind {
            Kind::Plain(value) => Some(value.clone()),
            Kind::List(items) => items.iter().map(Node::plain).collect::<Option<Vec<_>>>().map(Value::from),
            Kind::Fields { fields, open: false } => fields
                .iter()
                .map(|(name, node)| node.plain().map(|value| (name.clone(), value)))
                .collect::<Option<Map<_, _>>>()
                .map(Value::Object),
            _ => None,
        }
    }

    /// The field `name` of an object.
    pub fn field(&self, name: &str) -> Option<&Node> {
        let Kind::Fields { fields, .. } = &self.kind else { return None };
        fields.iter().rev().find(|(field, _)| field == name).map(|(_, node)| node)
    }
}

/// One step into a value: a field's name or a place in a list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// A field.
    Field(String),
    /// An item, from 0.
    Item(usize),
}

/// Lists every call of the program, an outer one before those inside it. The engine counts
/// calls the same way, so [`crate::Place::call`] is an index into this list.
pub fn outline(source: &str) -> Result<Vec<Call>, Failure> {
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, SourceType::ts()).parse();
    if parsed.diagnostics.errors().next().is_some() {
        return Err(Failure::new("The script can't be read.", None));
    }
    let program: Program<'_> = parsed.program;
    let built = SemanticBuilder::new().with_build_nodes(true).build(&program);
    let mut reader = Reader { source, semantic: &built.semantic, statements: Vec::new(), calls: Vec::new() };
    reader.visit_program(&program);
    let Reader { statements, mut calls, .. } = reader;
    let outer: Vec<Range> = program.body.iter().map(|statement| range(statement.span())).collect();
    for call in &mut calls {
        let around = |statement: &&Range| statement.start <= call.range.start && call.range.end <= statement.end;
        // The outermost one: a call in a function the statement runs goes with it.
        call.statement = statements.iter().find(around).cloned();
        call.outer = outer.iter().find(around).cloned().unwrap_or_else(|| call.range.clone());
    }
    Ok(calls)
}

struct Reader<'s, 'a> {
    source: &'s str,
    semantic: &'s Semantic<'a>,
    statements: Vec<Range>,
    calls: Vec<Call>,
}

fn range(span: Span) -> Range {
    span.start as usize..span.end as usize
}

impl<'a> Visit<'a> for Reader<'_, 'a> {
    fn enter_node(&mut self, kind: AstKind<'a>) {
        match kind {
            AstKind::ExpressionStatement(statement) => self.statements.push(range(statement.span)),
            AstKind::CallExpression(call) => {
                let Some((name, span)) = callee(call) else { return };
                let arguments = call.arguments.iter().map(|argument| self.argument(argument)).collect();
                self.calls.push(Call {
                    name: name.to_owned(),
                    line: line_at(self.source, span.start),
                    callee: range(span),
                    range: range(call.span),
                    statement: None,
                    outer: 0..0,
                    arguments,
                });
            }
            _ => {}
        }
    }
}

/// The name a call goes by, as [`crate::strip`] reads it.
fn callee<'c>(call: &'c CallExpression<'_>) -> Option<(&'c str, Span)> {
    match &call.callee {
        Expression::StaticMemberExpression(member) => Some((member.property.name.as_str(), member.property.span)),
        Expression::Identifier(name) => Some((name.name.as_str(), name.span)),
        _ => None,
    }
}

impl<'a> Reader<'_, 'a> {
    fn argument(&self, argument: &Argument<'a>) -> Node {
        match argument.as_expression() {
            Some(expression) => self.node(expression),
            None => self.at(argument.span(), Kind::Worked),
        }
    }

    fn at(&self, span: Span, kind: Kind) -> Node {
        Node { range: range(span), line: line_at(self.source, span.start), kind }
    }

    fn node(&self, expression: &Expression<'a>) -> Node {
        let kind = match expression.get_inner_expression() {
            Expression::NumericLiteral(number) => Kind::Plain(number.value.into()),
            Expression::UnaryExpression(sign) if sign.operator == UnaryOperator::UnaryNegation => {
                match &sign.argument {
                    Expression::NumericLiteral(number) => Kind::Plain((-number.value).into()),
                    _ => Kind::Worked,
                }
            }
            Expression::StringLiteral(text) => {
                text.value.as_str().map_or(Kind::Worked, |text| Kind::Plain(text.into()))
            }
            Expression::BooleanLiteral(word) => Kind::Plain(word.value.into()),
            Expression::NullLiteral(_) => Kind::Plain(Value::Null),
            Expression::ArrayExpression(list) => {
                let items = list.elements.iter().map(|item| match item.as_expression() {
                    Some(item) => self.node(item),
                    None => self.at(item.span(), Kind::Worked),
                });
                Kind::List(items.collect())
            }
            Expression::ObjectExpression(object) => {
                let (mut fields, mut open) = (Vec::new(), false);
                for property in &object.properties {
                    let ObjectPropertyKind::ObjectProperty(property) = property else {
                        open = true;
                        continue;
                    };
                    let name = match &property.key {
                        PropertyKey::StaticIdentifier(name) => name.name.to_string(),
                        PropertyKey::StringLiteral(name) if name.value.as_str().is_some() => {
                            name.value.as_str().unwrap_or_default().to_owned()
                        }
                        _ => {
                            open = true;
                            continue;
                        }
                    };
                    let mut value = self.node(&property.value);
                    // `{ depth }` has no text of its own for the value.
                    if property.shorthand && !matches!(value.kind, Kind::Named(_)) {
                        value.kind = Kind::Worked;
                    }
                    fields.push((name, value));
                }
                Kind::Fields { fields, open }
            }
            Expression::CallExpression(call) if callee(call).is_some() => {
                let name = callee(call).map(|(name, _)| name.to_owned()).unwrap_or_default();
                Kind::Asked(name, call.arguments.iter().map(|argument| self.argument(argument)).collect())
            }
            Expression::Identifier(name) => {
                self.constant(name.reference_id.get()).map_or(Kind::Worked, |number| Kind::Named(Box::new(number)))
            }
            _ => Kind::Worked,
        };
        self.at(expression.get_inner_expression().span(), kind)
    }

    /// The number a constant is, where it is written: `const a = 3` or `const a = size("a", 3)`.
    fn constant(&self, reference: Option<oxc_semantic::ReferenceId>) -> Option<Node> {
        let scoping = self.semantic.scoping();
        let symbol = scoping.get_reference(reference?).symbol_id()?;
        let AstKind::VariableDeclarator(declared) = self.semantic.nodes().kind(scoping.symbol_declaration(symbol))
        else {
            return None;
        };
        if scoping.symbol_is_mutated(symbol) {
            return None;
        }
        let number = match declared.init.as_ref()?.get_inner_expression() {
            Expression::CallExpression(call) if callee(call).is_some_and(|(name, _)| name == "size") => {
                self.node(call.arguments.get(1)?.as_expression()?)
            }
            Expression::Identifier(_) => return None,
            written => self.node(written),
        };
        matches!(&number.kind, Kind::Plain(value) if value.is_number()).then_some(number)
    }
}

/// Changes to make to one text.
#[derive(Clone, Debug, Default)]
pub struct Edits(Vec<(Range, String)>);

impl Edits {
    /// Whether there is nothing to change.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Puts `text` in the place of `range`. False when an earlier change already puts
    /// something else there.
    pub fn replace(&mut self, range: Range, text: String) -> bool {
        let clash = |(other, said): &&(Range, String)| {
            other.start < range.end && range.start < other.end && !(*other == range && *said == text)
        };
        if self.0.iter().any(|change| clash(&change)) {
            return false;
        }
        if !self.0.contains(&(range.clone(), text.clone())) {
            self.0.push((range, text));
        }
        true
    }

    /// Puts `text` on lines of its own before the statement that begins at `at`.
    pub fn insert(&mut self, source: &str, at: usize, text: &str) {
        let start = source[..at].rfind('\n').map_or(0, |end| end + 1);
        let start = if source[start..at].trim().is_empty() { start } else { at };
        self.0.push((start..start, format!("{text}\n")));
    }

    /// Takes a statement out, with its line when nothing else is on it.
    pub fn remove(&mut self, source: &str, statement: Range) -> bool {
        let start = source[..statement.start].rfind('\n').map_or(0, |at| at + 1);
        let end = source[statement.end..].find('\n').map_or(source.len(), |at| statement.end + at + 1);
        let alone = source[start..statement.start].trim().is_empty() && source[statement.end..end].trim().is_empty();
        self.replace(if alone { start..end } else { statement }, String::new())
    }

    /// The text with the changes made.
    pub fn apply(mut self, source: &str) -> String {
        self.0.sort_by_key(|(range, _)| (range.start, range.end));
        let (mut out, mut at) = (String::with_capacity(source.len()), 0);
        for (range, text) in self.0 {
            out.push_str(&source[at..range.start]);
            out.push_str(&text);
            at = range.end;
        }
        out.push_str(&source[at..]);
        out
    }

    /// Changes the value at `path` inside `node` to `value`, or takes the field away for
    /// none. On a refusal, the line of what the program works out.
    pub fn set(&mut self, source: &str, node: &Node, path: &[Step], value: Option<&Value>) -> Result<(), u32> {
        let Some((step, rest)) = path.split_first() else {
            let Some(value) = value else { return Err(node.line) };
            let place = match &node.kind {
                Kind::Named(number) if value.is_number() => number,
                _ if node.plain().is_some() => node,
                _ => return Err(node.line),
            };
            let indent = indent_at(source, place.range.start);
            return if self.replace(place.range.clone(), written(value, indent)) { Ok(()) } else { Err(node.line) };
        };
        match (step, &node.kind) {
            (Step::Item(index), Kind::List(items)) => {
                self.set(source, items.get(*index).ok_or(node.line)?, rest, value)
            }
            (Step::Field(name), Kind::Fields { fields, open }) => {
                if let Some(at) = fields.iter().rposition(|(field, _)| field == name) {
                    if value.is_some() || !rest.is_empty() {
                        return self.set(source, &fields[at].1, rest, value);
                    }
                    // With the comma after it, or the one before the last field.
                    let own = &fields[at].1.range;
                    let from = if at == 0 { node.range.start + 1 } else { fields[at - 1].1.range.end };
                    let to = if at == 0 { fields.get(1).map_or(own.end, |_| comma(source, own.end)) } else { own.end };
                    return if self.replace(from..to, String::new()) { Ok(()) } else { Err(node.line) };
                }
                let Some(value) = value.filter(|_| !*open && rest.is_empty()) else { return Err(node.line) };
                let after = fields.last().map_or(node.range.start + 1, |(_, last)| last.range.end);
                let first = fields.first().map_or(node.range.start + 1, |(_, first)| first.range.start);
                let own_lines = source[node.range.start..first].contains('\n');
                let indent = indent_at(source, first);
                let gap = if own_lines { format!("\n{}", " ".repeat(indent)) } else { " ".to_owned() };
                let comma = if fields.is_empty() { "" } else { "," };
                let text = format!("{comma}{gap}{}: {}", key(name), written(value, indent));
                // An empty range at one place may be used by several new fields.
                self.0.push((after..after, text));
                Ok(())
            }
            _ => Err(node.line),
        }
    }
}

/// The place after the comma that follows `from`.
fn comma(source: &str, from: usize) -> usize {
    source[from..].find(',').map_or(from, |at| from + at + 1)
}

/// How far the line at a place is indented.
fn indent_at(source: &str, at: usize) -> usize {
    let line = source[..at].rfind('\n').map_or(0, |end| end + 1);
    source[line..].chars().take_while(|c| *c == ' ').count()
}

/// The widest an object or a list goes on one line.
const WIDTH: usize = 100;

/// Fields that say what an object is, which come first.
const FIRST: [&str; 13] =
    ["feature", "sketch", "plane", "face", "edges", "id", "type", "shape", "kind", "name", "points", "between", "body"];

/// The key under which a value stands for a piece of program, written as it is.
pub const PROGRAM: &str = "$program";

fn key(name: &str) -> String {
    let mut letters = name.chars();
    let plain = letters.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && letters.all(|c| c.is_ascii_alphanumeric() || c == '_');
    if plain { name.to_owned() } else { Value::from(name).to_string() }
}

/// A number as a person would write it: without the noise of the last digits.
pub fn number(value: f64) -> String {
    let short = (value * 1e9).round() / 1e9;
    let value = if value.abs() < 1e6 && (short - value).abs() <= 1e-9 { short } else { value };
    // No minus zero.
    format!("{}", value + 0.0)
}

/// A value as program text, its further lines indented by `indent` and a step.
pub fn written(value: &Value, indent: usize) -> String {
    let line = on_one_line(value);
    if line.len() + indent <= WIDTH {
        return line;
    }
    let (inner, end) = (" ".repeat(indent + 2), " ".repeat(indent));
    match value {
        Value::Array(items) if !items.is_empty() => {
            let items: String = items.iter().map(|item| format!("{inner}{},\n", written(item, indent + 2))).collect();
            format!("[\n{items}{end}]")
        }
        Value::Object(fields) if !fields.is_empty() && !fields.contains_key(PROGRAM) => {
            let fields: String = ordered(fields)
                .into_iter()
                .map(|(name, value)| format!("{inner}{}: {},\n", key(name), written(value, indent + 2)))
                .collect();
            format!("{{\n{fields}{end}}}")
        }
        _ => line,
    }
}

fn ordered(fields: &Map<String, Value>) -> Vec<(&String, &Value)> {
    let mut fields: Vec<_> = fields.iter().collect();
    fields.sort_by_key(|(name, _)| (FIRST.iter().position(|first| first == name).unwrap_or(FIRST.len()), *name));
    fields
}

fn on_one_line(value: &Value) -> String {
    match value {
        Value::Number(n) => n.as_f64().map_or_else(|| n.to_string(), number),
        Value::Array(items) => format!("[{}]", items.iter().map(on_one_line).collect::<Vec<_>>().join(", ")),
        Value::Object(fields) => {
            if let Some(Value::String(program)) = fields.get(PROGRAM) {
                return program.clone();
            }
            let fields: Vec<String> = ordered(fields)
                .into_iter()
                .map(|(name, value)| format!("{}: {}", key(name), on_one_line(value)))
                .collect();
            if fields.is_empty() { "{}".into() } else { format!("{{ {} }}", fields.join(", ")) }
        }
        other => other.to_string(),
    }
}

/// How often each call ran, from the calls a run made.
pub fn times(calls: impl Iterator<Item = u32>) -> HashMap<u32, usize> {
    let mut times = HashMap::new();
    for call in calls {
        *times.entry(call).or_default() += 1;
    }
    times
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn set(source: &str, name: &str, path: &[Step], value: Value) -> Result<String, u32> {
        let calls = outline(source).unwrap();
        let call = calls.iter().find(|call| call.name == name).unwrap();
        let mut edits = Edits::default();
        edits.set(source, &call.arguments[0], path, Some(&value))?;
        Ok(edits.apply(source))
    }

    fn field(name: &str) -> Step {
        Step::Field(name.into())
    }

    #[test]
    fn a_number_changes_and_the_rest_stays_as_written() {
        let source = "const wide = size('wide', 40); // é across\npart.cut({\n  depth: 1.50, // deep\n  width: wide,\n  far: wide * 2,\n});\n";
        assert_eq!(set(source, "cut", &[field("depth")], json!(2)).unwrap(), source.replace("1.50", "2"));
        assert_eq!(set(source, "cut", &[field("width")], json!(41.5)).unwrap(), source.replace("40", "41.5"));
        assert_eq!(set(source, "cut", &[field("far")], json!(90)), Err(5));
        let added = set(source, "cut", &[field("flip")], json!(true)).unwrap();
        assert!(added.contains("  far: wide * 2,\n  flip: true,\n});"), "{added}");
        let items = "part.sketch({ shapes: [{ diameter: 20 }, { diameter: -3 }] });";
        let path = [field("shapes"), Step::Item(1), field("diameter")];
        assert_eq!(set(items, "sketch", &path, json!(4)).unwrap(), items.replace("-3", "4"));
    }

    #[test]
    fn a_field_and_a_statement_go_without_a_trace() {
        let source =
            "part.hole({ diameter: 5, depth: 3 }); // drilled\npart.fillet({ radius: 1 });\nconst a = part.hole({});\n";
        let calls = outline(source).unwrap();
        for (name, left) in [("depth", "{ diameter: 5 }"), ("diameter", "{ depth: 3 }")] {
            let mut edits = Edits::default();
            edits.set(source, &calls[0].arguments[0], &[field(name)], None).unwrap();
            assert!(edits.apply(source).contains(left));
        }
        let mut edits = Edits::default();
        assert!(edits.remove(source, calls[1].statement.clone().unwrap()));
        assert_eq!(edits.apply(source), source.replace("part.fillet({ radius: 1 });\n", ""));
        assert_eq!(calls[2].statement, None);
    }

    #[test]
    fn values_are_written_as_a_person_would() {
        let value = json!({ "radius": 21.999999999999996, "edges": { PROGRAM: "part.edges()" }, "feature": "A \"b\"", "x-y": [-0.0, null] });
        assert_eq!(
            written(&value, 0),
            "{ feature: \"A \\\"b\\\"\", edges: part.edges(), radius: 22, \"x-y\": [0, null] }"
        );
        assert_eq!((number(0.1 + 0.2), number(12.0)), ("0.3".into(), "12".into()));
    }
}

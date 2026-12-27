//! Changes a program's text and leaves everything else as its writer left it.
//!
//! [`outline`] lists the calls of a program with the text of each argument. A number the app
//! changed is put in the place of the one written there, so comments, spacing and every
//! other line stay. A field or a list item is added or taken out by itself, and what stands
//! beside it is not written again. [`Edits`] collects such changes and [`Edits::apply`] makes
//! them. No change takes a comment away.

use std::collections::{BTreeSet, HashMap};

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
    /// Whether that statement is all there is after an `if`, an `else` or a loop, so that
    /// something has to stay in its place.
    pub bare: bool,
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
    /// A list. `open` when it also takes items from somewhere else.
    List {
        /// The items written out.
        items: Vec<Node>,
        /// Whether it has more than these.
        open: bool,
    },
    /// An object's fields. `open` when it also takes fields from somewhere else.
    Fields {
        /// Each field.
        fields: Vec<Field>,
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

/// One field of an object as written.
#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    /// Its name.
    pub name: String,
    /// All of it, name and value.
    pub range: Range,
    /// Its value.
    pub value: Node,
}

/// What becomes of one place in a list.
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    /// The item there goes.
    Gone,
    /// A new item goes in before the one there, or at the end.
    New(Value),
}

/// What becomes of one place of a value.
#[derive(Clone, Debug, PartialEq)]
pub enum What {
    /// It is this now.
    Is(Value),
    /// The field is not given any more.
    Gone,
    /// Items of the list there go and come. The ones that stay are not touched, however they
    /// are written.
    List {
        /// How many items it had.
        count: usize,
        /// What goes and comes, each with its place in the list as it was.
        items: Vec<(usize, Item)>,
        /// The list as it is now, for the place of a question that answers it.
        whole: Value,
    },
}

/// A place in a value, by its path, and what becomes of it.
pub type Change = (Vec<Step>, What);

/// The calls of a program and its comments.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outline {
    /// Every call, an outer one before those inside it.
    pub calls: Vec<Call>,
    /// Every comment.
    pub comments: Vec<Range>,
}

impl Node {
    /// The value, when all of it is written out.
    pub fn plain(&self) -> Option<Value> {
        match &self.kind {
            Kind::Plain(value) => Some(value.clone()),
            Kind::List { items, open: false } => {
                items.iter().map(Node::plain).collect::<Option<Vec<_>>>().map(Value::from)
            }
            Kind::Fields { fields, open: false } => fields
                .iter()
                .map(|field| field.value.plain().map(|value| (field.name.clone(), value)))
                .collect::<Option<Map<_, _>>>()
                .map(Value::Object),
            _ => None,
        }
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
/// calls the same way, so [`crate::Place::call`] is an index into the list.
pub fn outline(source: &str) -> Result<Outline, Failure> {
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, SourceType::ts()).parse();
    if parsed.diagnostics.errors().next().is_some() {
        return Err(Failure::new("The script can't be read.", None));
    }
    let program: Program<'_> = parsed.program;
    let built = SemanticBuilder::new().with_build_nodes(true).build(&program);
    let mut reader =
        Reader { source, semantic: &built.semantic, statements: Vec::new(), bodies: Vec::new(), calls: Vec::new() };
    reader.visit_program(&program);
    let Reader { statements, bodies, mut calls, .. } = reader;
    let comments = program.comments.iter().map(|comment| range(comment.span)).collect();
    let outer: Vec<Range> = program.body.iter().map(|statement| range(statement.span())).collect();
    for call in &mut calls {
        let around = |statement: &&Range| statement.start <= call.range.start && call.range.end <= statement.end;
        // The outermost one: a call in a function the statement runs goes with it.
        call.statement = statements.iter().find(around).cloned();
        call.bare = call.statement.as_ref().is_some_and(|statement| bodies.contains(statement));
        call.outer = outer.iter().find(around).cloned().unwrap_or_else(|| call.range.clone());
    }
    Ok(Outline { calls, comments })
}

struct Reader<'s, 'a> {
    source: &'s str,
    semantic: &'s Semantic<'a>,
    statements: Vec<Range>,
    /// What an `if`, an `else` or a loop runs.
    bodies: Vec<Range>,
    calls: Vec<Call>,
}

fn range(span: Span) -> Range {
    span.start as usize..span.end as usize
}

impl<'a> Visit<'a> for Reader<'_, 'a> {
    fn enter_node(&mut self, kind: AstKind<'a>) {
        match kind {
            AstKind::ExpressionStatement(statement) => self.statements.push(range(statement.span)),
            AstKind::IfStatement(choice) => {
                self.bodies.push(range(choice.consequent.span()));
                self.bodies.extend(choice.alternate.iter().map(|other| range(other.span())));
            }
            AstKind::ForStatement(repeat) => self.bodies.push(range(repeat.body.span())),
            AstKind::ForInStatement(repeat) => self.bodies.push(range(repeat.body.span())),
            AstKind::ForOfStatement(repeat) => self.bodies.push(range(repeat.body.span())),
            AstKind::WhileStatement(repeat) => self.bodies.push(range(repeat.body.span())),
            AstKind::DoWhileStatement(repeat) => self.bodies.push(range(repeat.body.span())),
            AstKind::LabeledStatement(named) => self.bodies.push(range(named.body.span())),
            AstKind::CallExpression(call) => {
                let Some((name, span)) = callee(call) else { return };
                let arguments = call.arguments.iter().map(|argument| self.argument(argument)).collect();
                self.calls.push(Call {
                    name: name.to_owned(),
                    line: line_at(self.source, span.start),
                    callee: range(span),
                    range: range(call.span),
                    statement: None,
                    bare: false,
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
                let items: Vec<Node> =
                    list.elements.iter().filter_map(|item| item.as_expression()).map(|item| self.node(item)).collect();
                Kind::List { open: items.len() < list.elements.len(), items }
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
                        // `"a":`, and `["a"]:`, which the parser keeps as an expression.
                        PropertyKey::StaticStringLiteral(name) | PropertyKey::StringLiteral(name)
                            if name.value.as_str().is_some() =>
                        {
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
                    fields.push(Field { name, range: range(property.span), value });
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
#[derive(Clone, Debug)]
pub struct Edits<'s> {
    source: &'s str,
    comments: &'s [Range],
    /// Which functions only find something. What such a call answers can be written again.
    finds: fn(&str) -> bool,
    changes: Vec<(Range, String)>,
}

impl<'s> Edits<'s> {
    /// No changes yet to `source`, whose comments [`outline`] listed.
    pub fn new(source: &'s str, outline: &'s Outline, finds: fn(&str) -> bool) -> Self {
        Self { source, comments: &outline.comments, finds, changes: Vec::new() }
    }

    /// Puts `text` in the place of `range`. False when an earlier change already puts
    /// something else there.
    pub fn replace(&mut self, range: Range, text: String) -> bool {
        let clash = |(other, said): &&(Range, String)| {
            other.start < range.end && range.start < other.end && !(*other == range && *said == text)
        };
        if self.changes.iter().any(|change| clash(&change)) {
            return false;
        }
        if range.is_empty() || !self.changes.contains(&(range.clone(), text.clone())) {
            self.changes.push((range, text));
        }
        true
    }

    /// Puts `text` in the place of a whole call or value. The comments in it go on lines of
    /// their own above.
    pub fn rewrite(&mut self, range: Range, text: String) -> bool {
        let start = self.line_start(range.start);
        let indent = " ".repeat(indent_at(self.source, range.start));
        let inside = self.comments.iter().filter(|c| range.start <= c.start && c.end <= range.end);
        let kept: String = inside.map(|c| format!("{indent}{}\n", &self.source[c.clone()])).collect();
        self.replace(range, text) && (kept.is_empty() || self.replace(start..start, kept))
    }

    /// Puts `text` on lines of its own before the statement that begins at `at`.
    pub fn insert(&mut self, at: usize, text: &str) {
        let start = self.line_start(at);
        let own = self.source[start..at].trim().is_empty();
        let text = indented(text, indent_at(self.source, at));
        self.changes.push(if own {
            (start..start, format!("{}{text}\n", " ".repeat(at - start)))
        } else {
            (at..at, format!("{text}\n"))
        });
    }

    /// Puts `text` on lines of its own after the statement that ends at `at`, and after what
    /// is said beside it.
    pub fn insert_after(&mut self, at: usize, text: &str) {
        let indent = indent_at(self.source, at);
        let end = self.line_end(at);
        let at = if self.only_comments(at, end) { end } else { at };
        self.changes.push((at..at, format!("\n{}{}", " ".repeat(indent), indented(text, indent))));
    }

    /// Takes a statement out, with its line when nothing else is on it. A `bare` one leaves
    /// an empty block, so that what comes next does not take its place.
    pub fn remove(&mut self, statement: Range, bare: bool) -> bool {
        if bare {
            return self.replace(statement, "{}".to_owned());
        }
        let start = self.line_start(statement.start);
        let end = self.line_end(statement.end);
        let blank = |range: Range| self.source[range].trim().is_empty();
        let alone = blank(start..statement.start) && blank(statement.end..end);
        self.replace(if alone { start..(end + 1).min(self.source.len()) } else { statement }, String::new())
    }

    /// The text with the changes made. None when two of them meet.
    pub fn apply(mut self) -> Option<String> {
        self.changes.sort_by_key(|(range, _)| (range.start, range.end));
        let (mut out, mut at) = (String::with_capacity(self.source.len()), 0);
        for (range, text) in self.changes {
            out.push_str(self.source.get(at..range.start)?);
            out.push_str(&text);
            at = range.end;
        }
        out.push_str(&self.source[at..]);
        Some(out)
    }

    /// Makes changes to what one argument is, all at once: fields and items that go and come
    /// beside each other share their commas and lines. Places are those of the text as it is.
    /// On a refusal, which change it was and the line of what the program works out.
    pub fn change(&mut self, node: &Node, changes: &[Change]) -> Result<(), (usize, u32)> {
        self.change_at(node, 0, &changes.iter().enumerate().collect::<Vec<_>>())
    }

    /// The changes to `node`, which is `depth` steps into the argument.
    fn change_at(&mut self, node: &Node, depth: usize, changes: &[(usize, &Change)]) -> Result<(), (usize, u32)> {
        // One that says what all of it is leaves nothing to say of what is in it.
        let whole = changes.iter().find_map(|(at, (path, what))| match what {
            What::Is(value) if path.len() == depth => Some((*at, value)),
            What::List { whole, .. } if path.len() == depth && !matches!(node.kind, Kind::List { open: false, .. }) => {
                Some((*at, whole))
            }
            _ => None,
        });
        if let Some((at, value)) = whole {
            return self.put(node, value).map_err(|line| (at, line));
        }
        let Some((first, _)) = changes.first().copied() else { return Ok(()) };
        let refused = |at: usize| Err((at, node.line));
        let of = |step: &Step| -> Vec<(usize, &Change)> {
            changes.iter().filter(|(_, (path, _))| path.get(depth) == Some(step)).copied().collect()
        };
        let mut steps: Vec<&Step> = Vec::new();
        for (_, (path, _)) in changes {
            if let Some(step) = path.get(depth).filter(|step| !steps.contains(step)) {
                steps.push(step);
            }
        }
        match &node.kind {
            Kind::Fields { fields, .. } => {
                let entries: Vec<Range> = fields.iter().map(|field| field.range.clone()).collect();
                let indent = entries.first().map_or(0, |first| indent_at(self.source, first.start));
                let (mut gone, mut new) = (BTreeSet::new(), Vec::new());
                for step in steps {
                    let own = of(step);
                    let Step::Field(name) = step else { return refused(own[0].0) };
                    let last = own[own.len() - 1];
                    match (fields.iter().rposition(|field| field.name == *name), last.1) {
                        (Some(at), (path, What::Gone)) if path.len() == depth + 1 => drop(gone.insert(at)),
                        (Some(at), _) => self.change_at(&fields[at].value, depth + 1, &own)?,
                        (None, (path, What::Is(value))) if path.len() == depth + 1 => {
                            new.push((entries.len(), format!("{}: {}", key(name), written(value, indent))));
                        }
                        _ => return refused(last.0),
                    }
                }
                self.entries(node, &entries, &gone, &new).map_err(|line| (first, line))
            }
            Kind::List { items, open: false } => {
                for step in steps {
                    let own = of(step);
                    let Step::Item(index) = step else { return refused(own[0].0) };
                    let Some(item) = items.get(*index) else { return refused(own[0].0) };
                    self.change_at(item, depth + 1, &own)?;
                }
                let entries: Vec<Range> = items.iter().map(|item| item.range.clone()).collect();
                let indent = entries.first().map_or(0, |first| indent_at(self.source, first.start));
                for (at, (path, what)) in changes {
                    let What::List { count, items: changes, .. } = what else { continue };
                    if path.len() > depth {
                        continue;
                    }
                    if items.len() != *count {
                        return refused(*at);
                    }
                    let gone = changes.iter().filter(|(_, item)| *item == Item::Gone).map(|(at, _)| *at).collect();
                    let new = |(at, item): &(usize, Item)| match item {
                        Item::New(value) => Some((*at, written(value, indent))),
                        Item::Gone => None,
                    };
                    let new: Vec<(usize, String)> = changes.iter().filter_map(new).collect();
                    self.entries(node, &entries, &gone, &new).map_err(|line| (*at, line))?;
                }
                Ok(())
            }
            _ => refused(first),
        }
    }

    /// Writes a value in the place of one that is written out, or of a question's answer.
    fn put(&mut self, node: &Node, value: &Value) -> Result<(), u32> {
        let place = match &node.kind {
            Kind::Named(number) if value.is_number() => number,
            Kind::Asked(name, _) if (self.finds)(name) => node,
            _ if node.plain().is_some() => node,
            _ => return Err(node.line),
        };
        let text = written(value, indent_at(self.source, place.range.start));
        if self.rewrite(place.range.clone(), text) { Ok(()) } else { Err(node.line) }
    }

    /// Takes entries out of an object or a list and puts new ones in, each before the entry
    /// that has its place, or at the end.
    fn entries(
        &mut self,
        node: &Node,
        entries: &[Range],
        gone: &BTreeSet<usize>,
        new: &[(usize, String)],
    ) -> Result<(), u32> {
        if gone.is_empty() && new.is_empty() {
            return Ok(());
        }
        let close = node.range.end - 1;
        let next = |i: usize| entries.get(i + 1).map_or(close, |next| next.start);
        let commas: Vec<Option<usize>> = (0..entries.len()).map(|i| self.comma(entries[i].end, next(i))).collect();
        let own_line = |i: usize| {
            let start = self.line_start(entries[i].start);
            start > node.range.start && self.source[start..entries[i].start].trim().is_empty()
        };
        let last = (0..entries.len()).rev().find(|i| !gone.contains(i));
        let mut changes: Vec<(Range, String)> = Vec::new();
        for &i in gone {
            let own = entries.get(i).ok_or(node.line)?.clone();
            // With its comma, when nothing is said between them.
            let mut end = own.end;
            match commas[i] {
                Some(comma) if self.source[own.end..comma].trim().is_empty() => end = comma + 1,
                Some(comma) => changes.push((comma..comma + 1, String::new())),
                None => {}
            }
            let line_end = self.line_end(end);
            let alone = own_line(i) && line_end < close && self.source[end..line_end].trim().is_empty();
            let spaces = self.source[end..].len() - self.source[end..].trim_start_matches(' ').len();
            let before = self.source[..own.start].trim_end_matches(' ').len();
            changes.push(if alone {
                (self.line_start(own.start)..line_end + 1, String::new())
            } else if last.is_some_and(|last| last < i) && !own_line(i) {
                (before..end, String::new())
            } else {
                (own.start..end + spaces, String::new())
            });
        }
        // The one that is last now needs no comma, when the one that was last had none.
        let dropped = last.filter(|last| last + 1 < entries.len() && commas[entries.len() - 1].is_none());
        let dropped = dropped.and_then(|last| commas[last]);
        changes.extend(dropped.map(|comma| (comma..comma + 1, String::new())));

        let places: BTreeSet<usize> = new.iter().map(|(at, _)| *at).collect();
        for place in places {
            let texts: Vec<&str> = new.iter().filter(|(at, _)| *at == place).map(|(_, text)| text.as_str()).collect();
            // Before the next one that stays.
            if let Some(i) = (place..entries.len()).find(|i| !gone.contains(i)) {
                let at = entries[i].start;
                let gap =
                    if own_line(i) { format!("\n{}", " ".repeat(indent_at(self.source, at))) } else { " ".into() };
                changes.push((at..at, texts.iter().map(|text| format!("{text},{gap}")).collect()));
                continue;
            }
            let Some(last) = last else {
                let lines = !entries.is_empty() && own_line(0);
                let pad = if matches!(node.kind, Kind::Fields { .. }) && !lines { " " } else { "" };
                let text = if lines {
                    let gap = " ".repeat(indent_at(self.source, entries[0].start));
                    texts.iter().map(|text| format!("\n{gap}{text},")).collect()
                } else {
                    format!("{pad}{}{pad}", texts.join(", "))
                };
                changes.push((node.range.start + 1..node.range.start + 1, text));
                continue;
            };
            let end = entries[last].end;
            let comma = commas[last].filter(|comma| Some(*comma) != dropped);
            let line_end = self.line_end(comma.map_or(end, |comma| comma + 1));
            if own_line(last) && line_end < close {
                // After what is said beside the last one.
                if comma.is_none() {
                    changes.push((end..end, ",".into()));
                }
                let gap = " ".repeat(indent_at(self.source, entries[last].start));
                let mut text: String = texts.iter().map(|text| format!("\n{gap}{text},")).collect();
                if commas[entries.len() - 1].is_none() {
                    text.pop();
                }
                changes.push((line_end..line_end, text));
            } else {
                changes.push((end..end, texts.iter().map(|text| format!(", {text}")).collect()));
            }
        }
        if changes.into_iter().all(|(range, text)| self.replace(range, text)) { Ok(()) } else { Err(node.line) }
    }

    /// The comma between two places that is not in a comment.
    fn comma(&self, from: usize, to: usize) -> Option<usize> {
        let said = |at: usize| self.comments.iter().any(|comment| comment.contains(&at));
        (from..to).find(|at| self.source.as_bytes()[*at] == b',' && !said(*at))
    }

    fn line_start(&self, at: usize) -> usize {
        self.source[..at].rfind('\n').map_or(0, |end| end + 1)
    }

    /// Where the line of a place ends, and after a comment that goes over it.
    fn line_end(&self, at: usize) -> usize {
        let end = self.source[at..].find('\n').map_or(self.source.len(), |end| at + end);
        match self.comments.iter().find(|comment| comment.start < end && end < comment.end) {
            Some(comment) => self.line_end(comment.end),
            None => end,
        }
    }

    /// Whether nothing but comments stands between two places.
    fn only_comments(&self, from: usize, to: usize) -> bool {
        let said = |at: usize| self.comments.iter().any(|comment| comment.contains(&at));
        self.source[from..to].char_indices().all(|(i, c)| c.is_whitespace() || said(from + i))
    }
}

/// Text whose further lines are indented as far as its first.
fn indented(text: &str, indent: usize) -> String {
    text.replace('\n', &format!("\n{}", " ".repeat(indent)))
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

    fn changed(
        source: &str,
        name: &str,
        change: impl Fn(&mut Edits<'_>, &Node) -> Result<(), u32>,
    ) -> Result<String, u32> {
        let outline = outline(source).unwrap();
        let call = outline.calls.iter().find(|call| call.name == name).unwrap();
        let mut edits = Edits::new(source, &outline, |name| name == "edge");
        change(&mut edits, &call.arguments[0])?;
        let text = edits.apply().unwrap();
        super::outline(&text).unwrap_or_else(|_| panic!("{text}"));
        Ok(text)
    }

    fn set(source: &str, name: &str, path: &[Step], value: Value) -> Result<String, u32> {
        all(source, name, &[(path.to_vec(), What::Is(value))])
    }

    fn all(source: &str, name: &str, changes: &[Change]) -> Result<String, u32> {
        changed(source, name, |edits, node| edits.change(node, changes).map_err(|(_, line)| line))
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
    fn quoted_keys_are_the_same_fields() {
        let source = "part.form({ \"cage\": { \"points\": [[\"-20\"]], [\"next_id\"]: 9 } });";
        let read = outline(source).unwrap().calls[0].arguments[0].plain();
        assert_eq!(read, Some(json!({"cage": {"points": [["-20"]], "next_id": 9.0}})));
        let path = [field("cage"), field("points"), Step::Item(0), Step::Item(0)];
        assert_eq!(set(source, "form", &path, json!("-23")).unwrap(), source.replace("-20", "-23"));
    }

    #[test]
    fn a_field_goes_and_comes_and_its_neighbours_stay() {
        let without = |source: &str, name: &str| all(source, "hole", &[(vec![field(name)], What::Gone)]).unwrap();
        let line = "part.hole({ diameter: 5, depth: 3 }); // drilled\n";
        assert_eq!(without(line, "depth"), "part.hole({ diameter: 5 }); // drilled\n");
        assert_eq!(without(line, "diameter"), "part.hole({ depth: 3 }); // drilled\n");
        let lines = "part.hole({\n  diameter: 6.6, // clearance, for M6\n  depth: 5, // blind\n  tip: 1\n});\n";
        assert_eq!(without(lines, "tip"), lines.replace("  tip: 1\n", "").replace("5,", "5"));
        assert_eq!(without(lines, "depth"), lines.replace("depth: 5, ", ""));
        let added = set(lines, "hole", &[field("flip")], json!(true)).unwrap();
        assert_eq!(added, lines.replace("tip: 1\n", "tip: 1,\n  flip: true\n"));
        assert_eq!(set("part.hole({});", "hole", &[field("a")], json!(1)).unwrap(), "part.hole({ a: 1 });");
    }

    #[test]
    fn fields_of_one_call_change_together() {
        let gone = |name: &str| (vec![field(name)], What::Gone);
        let is = |name: &str, value: Value| (vec![field(name)], What::Is(value));
        // One goes and another comes in its place, at the end of a call of many lines.
        let hole = "part.hole({\n  diameter: 6,\n  depth: 12,\n  counterbore: { diameter: 11, depth: 4 },\n});\n";
        let sink = [gone("counterbore"), is("countersink", json!({ "angle": 90 }))];
        let sunk = hole.replace("counterbore: { diameter: 11, depth: 4 }", "countersink: { angle: 90 }");
        assert_eq!(all(hole, "hole", &sink).unwrap(), sunk);
        // Several last ones of one line.
        let row = "part.row({ spacing: 20, count: 3, second: [0, 1], second_spacing: 20, second_count: 2 });";
        let one = [gone("second"), gone("second_spacing"), gone("second_count")];
        assert_eq!(all(row, "row", &one).unwrap(), "part.row({ spacing: 20, count: 3 });");
        // Two that come after a last line with a comment, into nothing, and beside a change.
        let two = [is("a", json!(1)), is("b", json!(2))];
        let noted = "part.f({\n  x: 1 // one\n});";
        assert_eq!(all(noted, "f", &two).unwrap(), "part.f({\n  x: 1, // one\n  a: 1,\n  b: 2\n});");
        assert_eq!(all("part.f({});", "f", &two).unwrap(), "part.f({ a: 1, b: 2 });");
        let beside = [is("x", json!(5)), gone("y"), is("a", json!(1))];
        assert_eq!(all("part.f({ x: 1, y: 2 });", "f", &beside).unwrap(), "part.f({ x: 5, a: 1 });");
        // An item changes while others of its list go and come.
        let item = (vec![field("at"), Step::Item(1)], What::Is(json!(9)));
        let items = vec![(0, Item::Gone), (2, Item::New(json!(3)))];
        let list = (vec![field("at")], What::List { count: 2, items, whole: json!([9, 3]) });
        assert_eq!(all("part.f({ at: [1, 2] });", "f", &[item, list]).unwrap(), "part.f({ at: [9, 3] });");
    }

    #[test]
    fn a_list_changes_item_by_item() {
        let list = |source: &str, count, changes: &[(usize, Item)]| {
            let whole = json!([{ PROGRAM: "whole" }]);
            all(source, "hole", &[(vec![field("at")], What::List { count, items: changes.to_vec(), whole })])
        };
        let new = |text: &str| Item::New(json!({ PROGRAM: text }));
        let line = "part.hole({ at: [f(1), 2, g] });";
        for (changes, wanted) in [
            (vec![(0, Item::Gone)], "[2, g]"),
            (vec![(1, Item::Gone)], "[f(1), g]"),
            (vec![(2, Item::Gone)], "[f(1), 2]"),
            (vec![(1, Item::Gone), (2, Item::Gone)], "[f(1)]"),
            (vec![(0, Item::Gone), (1, Item::Gone), (2, Item::Gone)], "[]"),
            (vec![(3, new("x")), (3, new("y"))], "[f(1), 2, g, x, y]"),
            (vec![(0, new("x"))], "[x, f(1), 2, g]"),
            (vec![(2, Item::Gone), (3, new("x"))], "[f(1), 2, x]"),
            (vec![(0, Item::Gone), (0, new("x"))], "[x, 2, g]"),
            (vec![(0, Item::Gone), (1, Item::Gone), (2, Item::Gone), (3, new("x"))], "[x]"),
        ] {
            assert_eq!(list(line, 3, &changes).unwrap(), format!("part.hole({{ at: {wanted} }});"));
        }
        let lines = "part.hole({\n  at: [\n    [0, 0], // left, first\n    [9, 0] /* right */, // second\n  ],\n});\n";
        let more = list(lines, 2, &[(2, new("x"))]).unwrap();
        assert_eq!(more, lines.replace("// second\n", "// second\n    x,\n"));
        assert_eq!(list(lines, 2, &[(0, Item::Gone)]).unwrap(), lines.replace("[0, 0], //", "//"));
        assert_eq!(list(lines, 2, &[(1, new("x"))]).unwrap(), lines.replace("    [9", "    x,\n    [9"));
        let bare = lines.replace(" /* right */, // second", "");
        assert_eq!(list(&bare, 2, &[(2, new("x"))]).unwrap(), bare.replace("[9, 0]\n", "[9, 0],\n    x\n"));
        // Items from elsewhere can't be counted, and a question's answer is written out.
        assert_eq!(list("\npart.hole({ at: [...a, 2] });", 3, &[(0, Item::Gone)]), Err(2));
        assert_eq!(list("part.hole({ at: edge(1) });", 3, &[(0, Item::Gone)]).unwrap(), "part.hole({ at: [whole] });");
    }

    #[test]
    fn a_statement_goes_and_what_follows_does_not_take_its_place() {
        let gone = |source: &str| {
            let outline = outline(source).unwrap();
            let call = outline.calls.iter().find(|call| call.name == "fillet").unwrap();
            let mut edits = Edits::new(source, &outline, |_| false);
            call.statement
                .clone()
                .is_some_and(|statement| edits.remove(statement, call.bare))
                .then(|| edits.apply().unwrap())
        };
        assert_eq!(gone("a();\npart.fillet({});\nb();\n").unwrap(), "a();\nb();\n");
        for start in ["if (x)", "if (x) a(); else", "for (;;)", "while (x)", "for (const a of b)", "for (const a in b)"]
        {
            let source = format!("{start}\n  part.fillet({{}});\nb();\n");
            assert_eq!(gone(&source).unwrap(), format!("{start}\n  {{}}\nb();\n"));
        }
        // Something reads what these answer.
        assert_eq!(gone("const a = part.fillet({});\n"), None);
        assert_eq!(gone("const a = () => part.fillet({});\n"), None);
    }

    #[test]
    fn a_call_written_again_keeps_its_comments() {
        let source = "{\n  part.hole({\n    diameter: 6, // clearance\n  });\n}\n";
        let outline = outline(source).unwrap();
        let mut edits = Edits::new(source, &outline, |_| false);
        assert!(edits.rewrite(outline.calls[0].range.clone(), "part.add({})".into()));
        edits.insert_after(outline.calls[0].statement.as_ref().unwrap().end, "f({\n  a: 1,\n});");
        assert_eq!(edits.apply().unwrap(), "{\n  // clearance\n  part.add({});\n  f({\n    a: 1,\n  });\n}\n");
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

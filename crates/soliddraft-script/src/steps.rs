//! Makes the program say what is running, so that whoever stops it can name its line. The
//! engine's own stack traces place only calls and throws, so a program stopped in a loop, or a
//! process or worker ended from outside, would name the wrong line.
//!
//! The records are put into the finished JavaScript as text, and take nothing out. They add
//! no lines, so a line of the program is where it was without them. A record says one of:
//!
//! - the statement now beginning, before each statement;
//! - a function entered and left, so that the caller's line comes back, also when it throws.
//!   A generator or async function leaves at each `yield` or `await` and comes back after it;
//! - a loop entered and left, so that one that goes on can be named whatever runs inside it.
//!
//! A function that calls nothing, loops nowhere and throws nothing gets none: while it runs,
//! its caller's statement is what is running.

use oxc_allocator::Allocator;
use oxc_ast::AstKind;
use oxc_ast::ast::{
    ArrowFunctionBody, ArrowFunctionExpression, AwaitExpression, DoWhileStatement, Expression, ForInStatement,
    ForOfStatement, ForStatement, Function, FunctionBody, IfStatement, Program, Statement, StaticBlock, SwitchCase,
    TryStatement, VariableDeclaration, WhileStatement, YieldExpression,
};
use oxc_ast_visit::{Visit, walk};
use oxc_parser::Parser;
use oxc_semantic::ScopeFlags;
use oxc_span::{GetSpan, SourceType};

/// The names the records go by in one program, none of which the program uses.
#[derive(Clone, Debug)]
pub(crate) struct Names {
    /// `at(line)`: the statement on `line` begins.
    pub at: String,
    /// `enter(line)`: a function begins, on `line`. Gives the number it is known by.
    pub enter: String,
    /// `leave(function)`.
    pub leave: String,
    /// `suspend(function, value)`: the function is about to `yield` or `await` the value.
    pub suspend: String,
    /// `resumed(value, function, line)`: it goes on, on `line`, with the value.
    pub resumed: String,
    /// `resume(function)`: it goes on in a `catch` or `finally`.
    pub resume: String,
    /// `threw()`: a value is on its way out of a function.
    pub threw: String,
    /// `turning(line)`: a loop begins.
    pub turning: String,
    /// `turned()`: it has ended.
    pub turned: String,
    /// The number of the function, in its own body.
    function: String,
    error: String,
}

impl Names {
    pub fn unused_in(source: &str) -> Self {
        let mut prefix = "__sd".to_owned();
        let mut tried = 0;
        while source.contains(&prefix) {
            tried += 1;
            prefix = format!("__sd{tried}");
        }
        let name = |what: &str| format!("{prefix}_{what}");
        Self {
            at: name("at"),
            enter: name("in"),
            leave: name("out"),
            suspend: name("off"),
            resumed: name("back"),
            resume: name("on"),
            threw: name("threw"),
            turning: name("loop"),
            turned: name("done"),
            function: name("f"),
            error: name("e"),
        }
    }
}

/// A program with its records.
#[derive(Clone, Debug)]
pub(crate) struct Recorded {
    pub code: String,
    /// Where each piece put in ends in `code`, with the length of all pieces up to there.
    added: Vec<(u32, u32)>,
}

impl Recorded {
    /// A program left as it is, to compare a recorded one with.
    #[cfg(test)]
    pub fn none(code: &str) -> Self {
        Self { code: code.to_owned(), added: Vec::new() }
    }

    /// Whether the place `at` in `code` is in a record.
    pub fn is_record(&self, at: u32) -> bool {
        let next = self.added.partition_point(|(end, _)| *end <= at);
        let before = next.checked_sub(1).map_or(0, |last| self.added[last].1);
        self.added.get(next).is_some_and(|(end, total)| at >= end - (total - before))
    }

    /// Where the place `at` in `code` is in the program without its records.
    pub fn without(&self, at: u32) -> u32 {
        let before = self.added.partition_point(|(end, _)| *end <= at);
        at - before.checked_sub(1).map_or(0, |last| self.added[last].1)
    }
}

/// Adds the records to `code`, JavaScript as printed from a program without its types.
/// `written` gives the line of the program for a line and column of `code`, all from 1.
/// `None` if `code` cannot be read back, which would be a fault of the printer.
pub(crate) fn record(code: &str, names: &Names, written: &dyn Fn(u32, u32) -> u32) -> Option<Recorded> {
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, code, SourceType::mjs()).parse();
    if parsed.diagnostics.errors().next().is_some() {
        return None;
    }
    let ends = code.bytes().enumerate().filter(|(_, byte)| *byte == b'\n').map(|(at, _)| at as u32).collect();
    let mut steps =
        Steps { code, names, written, ends, pieces: Vec::new(), silent: false, framed: false, suspends: false };
    steps.visit_program(&parsed.program);
    let mut pieces = steps.pieces;
    // Stable, so pieces for one place stay in the order they were found: outer ones open
    // first and close last.
    pieces.sort_by_key(|(at, _)| *at);
    let length = code.len() + pieces.iter().map(|(_, piece)| piece.len()).sum::<usize>();
    let (mut with, mut added, mut copied, mut total) = (String::with_capacity(length), Vec::new(), 0, 0);
    for (at, piece) in pieces {
        with.push_str(&code[copied..at as usize]);
        copied = at as usize;
        with.push_str(&piece);
        total += piece.len() as u32;
        added.push((with.len() as u32, total));
    }
    with.push_str(&code[copied..]);
    Some(Recorded { code: with, added })
}

/// Whether running this can take a while or be where a program stops: it calls, loops or
/// throws. The bodies of functions written in it are their own.
#[derive(Default)]
struct Busy(bool);

impl<'a> Visit<'a> for Busy {
    fn enter_node(&mut self, kind: AstKind<'a>) {
        self.0 |= matches!(
            kind,
            AstKind::CallExpression(_)
                | AstKind::NewExpression(_)
                | AstKind::TaggedTemplateExpression(_)
                | AstKind::ImportExpression(_)
                | AstKind::AwaitExpression(_)
                | AstKind::YieldExpression(_)
                | AstKind::SpreadElement(_)
                | AstKind::BindingRestElement(_)
                | AstKind::AssignmentTargetRest(_)
                | AstKind::WhileStatement(_)
                | AstKind::DoWhileStatement(_)
                | AstKind::ForStatement(_)
                | AstKind::ForInStatement(_)
                | AstKind::ForOfStatement(_)
                | AstKind::ThrowStatement(_)
                | AstKind::Class(_)
        );
    }

    fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}

    fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}
}

/// The names `var` declares in one function.
#[derive(Default)]
struct Vars<'a>(Vec<&'a str>);

impl<'a> Visit<'a> for Vars<'a> {
    fn visit_variable_declaration(&mut self, it: &VariableDeclaration<'a>) {
        if it.kind.is_var() {
            for declared in &it.declarations {
                self.0.extend(declared.id.get_binding_identifiers().iter().map(|id| id.name.as_str()));
            }
        }
    }

    fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}

    fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}
}

/// Whether a body declares one name twice, once as a function. A function's body may, and a
/// block, which a record would make of it, may not.
fn declared_twice(statements: &[Statement<'_>]) -> bool {
    let mut vars = Vars::default();
    for statement in statements {
        vars.visit_statement(statement);
    }
    let mut names = vars.0;
    statements.iter().any(|statement| match statement {
        Statement::FunctionDeclaration(function) => function.id.as_ref().is_some_and(|id| {
            let twice = names.contains(&id.name.as_str());
            names.push(id.name.as_str());
            twice
        }),
        _ => false,
    })
}

fn is_loop(statement: &Statement<'_>) -> bool {
    match statement {
        Statement::WhileStatement(_)
        | Statement::DoWhileStatement(_)
        | Statement::ForStatement(_)
        | Statement::ForInStatement(_)
        | Statement::ForOfStatement(_) => true,
        Statement::LabeledStatement(labeled) => is_loop(&labeled.body),
        _ => false,
    }
}

/// A statement that runs where it stands.
fn runs(statement: &Statement<'_>) -> bool {
    !matches!(statement, Statement::FunctionDeclaration(_) | Statement::EmptyStatement(_))
}

struct Steps<'s> {
    code: &'s str,
    names: &'s Names,
    written: &'s dyn Fn(u32, u32) -> u32,
    /// Where each line of `code` ends, in bytes.
    ends: Vec<u32>,
    /// Each piece to put in, by where.
    pieces: Vec<(u32, String)>,
    /// In a function that gets no records.
    silent: bool,
    /// Whether the function being read is entered and left, and whether it can `yield` or
    /// `await`.
    framed: bool,
    suspends: bool,
}

impl Steps<'_> {
    /// The line of the program that is at `at` in `code`.
    fn line(&self, at: u32) -> u32 {
        let before = self.ends.partition_point(|end| *end < at);
        let start = before.checked_sub(1).map_or(0, |last| self.ends[last] + 1);
        (self.written)(before as u32 + 1, at - start + 1)
    }

    fn put(&mut self, at: u32, piece: String) {
        self.pieces.push((at, piece));
    }

    /// Where the next of `what` is, from `at`.
    fn next(&self, at: u32, what: char) -> u32 {
        at + self.code[at as usize..].find(what).unwrap_or(0) as u32
    }

    /// One statement, with what goes before it put at `at`.
    fn statement<'a>(&mut self, statement: &Statement<'a>, at: u32, recorded: bool) {
        let span = statement.span();
        if self.silent || !runs(statement) {
            return self.visit_statement(statement);
        }
        let line = self.line(span.start);
        // The `;` ends a statement before this one that was left open.
        if !recorded {
            self.put(at, format!(";{}({line});", self.names.at));
        }
        if !is_loop(statement) {
            return self.visit_statement(statement);
        }
        self.put(at, format!(";{{{}({line});try{{", self.names.turning));
        self.visit_statement(statement);
        self.put(span.end, format!("}}finally{{{}()}}}}", self.names.turned));
    }

    /// A list of statements that begins at `at`. `recorded` says the first one's line has
    /// been said already.
    fn list<'a>(&mut self, statements: &[Statement<'a>], mut at: u32, mut recorded: bool) {
        for statement in statements {
            self.statement(statement, at, recorded && runs(statement));
            recorded &= !runs(statement);
            at = statement.span().end;
        }
    }

    /// The body of an `if` or a loop, made a block if it is one statement, so that records
    /// can go before it.
    fn block<'a>(&mut self, body: &Statement<'a>) {
        if self.silent || matches!(body, Statement::BlockStatement(_) | Statement::FunctionDeclaration(_)) {
            return self.visit_statement(body);
        }
        let span = body.span();
        self.put(span.start, "{".into());
        self.statement(body, span.start, false);
        self.put(span.end, "}".into());
    }

    /// The test or update of a loop, which runs after statements of the body.
    fn head<'a>(&mut self, expression: &Expression<'a>) {
        let mut busy = Busy::default();
        busy.visit_expression(expression);
        if self.silent || !busy.0 {
            return self.visit_expression(expression);
        }
        let span = expression.span();
        self.put(span.start, format!("({}({}),", self.names.at, self.line(span.start)));
        self.visit_expression(expression);
        self.put(span.end, ")".into());
    }

    fn opening(&self, line: u32) -> String {
        format!("const {}={}({line});try{{", self.names.function, self.names.enter)
    }

    fn closing(&self) -> String {
        let Names { threw, leave, function, error, .. } = self.names;
        format!("}}catch({error}){{{threw}();throw {error}}}finally{{{leave}({function})}}")
    }

    /// The statements of a function or static block between the braces at `open` and
    /// `close`, the first of them after `at`.
    fn body<'a>(&mut self, statements: &[Statement<'a>], open: u32, at: u32, close: u32, suspends: bool) {
        let mut busy = Busy::default();
        for statement in statements {
            busy.visit_statement(statement);
        }
        let outer = (self.silent, self.framed, self.suspends);
        self.silent = !busy.0;
        self.framed = busy.0 && !declared_twice(statements);
        self.suspends = suspends;
        if self.framed {
            let first = statements.iter().find(|s| runs(s)).map_or(open, |s| s.span().start);
            let opening = self.opening(self.line(first));
            self.put(at, format!(";{opening}"));
            self.list(statements, at, true);
            let closing = self.closing();
            self.put(close, closing);
        } else {
            self.list(statements, at, false);
        }
        (self.silent, self.framed, self.suspends) = outer;
    }

    fn function_body<'a>(&mut self, body: &FunctionBody<'a>, suspends: bool) {
        let open = body.span.start;
        let at = body.directives.last().map_or(open + 1, |directive| directive.span.end);
        self.body(&body.statements, open, at, body.span.end - 1, suspends);
    }

    /// A `yield` or `await`: the function is left before it and come back to after it.
    fn suspension(&mut self, from: u32, to: u32, argument: Option<&Expression<'_>>) {
        if !(self.framed && self.suspends) {
            if let Some(argument) = argument {
                self.visit_expression(argument);
            }
            return;
        }
        let Names { suspend, resumed, function, .. } = self.names.clone();
        let line = self.line(from);
        self.put(from, format!("{resumed}("));
        match argument {
            Some(argument) => {
                let span = argument.span();
                self.put(span.start, format!("{suspend}({function},"));
                self.visit_expression(argument);
                self.put(span.end, ")".into());
            }
            None => self.put(to, format!(" {suspend}({function})")),
        }
        self.put(to, format!(",{function},{line})"));
    }
}

impl<'a> Visit<'a> for Steps<'_> {
    fn visit_program(&mut self, it: &Program<'a>) {
        let at = it.directives.last().map_or(0, |directive| directive.span.end);
        self.list(&it.body, at, false);
    }

    fn visit_statement(&mut self, it: &Statement<'a>) {
        match it {
            Statement::BlockStatement(block) => self.list(&block.body, block.span.start + 1, false),
            _ => walk::walk_statement(self, it),
        }
    }

    fn visit_switch_case(&mut self, it: &SwitchCase<'a>) {
        let from = it.test.as_ref().map_or(it.span.start, |test| test.span().end);
        if let Some(test) = &it.test {
            self.visit_expression(test);
        }
        self.list(&it.consequent, self.next(from, ':') + 1, false);
    }

    fn visit_function(&mut self, it: &Function<'a>, _: ScopeFlags) {
        walk::walk_formal_parameters(self, &it.params);
        if let Some(body) = &it.body {
            self.function_body(body, it.generator || it.r#async);
        }
    }

    fn visit_static_block(&mut self, it: &StaticBlock<'a>) {
        let open = self.next(it.span.start, '{');
        self.body(&it.body, open, open + 1, it.span.end - 1, false);
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        walk::walk_formal_parameters(self, &it.params);
        let expression = match &it.body {
            ArrowFunctionBody::FunctionBody(body) => return self.function_body(body, it.r#async),
            body => body.to_expression(),
        };
        let mut busy = Busy::default();
        busy.visit_expression(expression);
        let outer = (self.silent, self.framed, self.suspends);
        (self.silent, self.framed, self.suspends) = (!busy.0, busy.0, it.r#async);
        if busy.0 {
            // A block that returns the expression, so there is somewhere to leave from.
            let span = expression.span();
            let opening = self.opening(self.line(span.start));
            self.put(span.start, format!("{{{opening}return "));
            self.visit_expression(expression);
            let closing = self.closing();
            self.put(span.end, format!("{closing}}}"));
        } else {
            self.visit_expression(expression);
        }
        (self.silent, self.framed, self.suspends) = outer;
    }

    fn visit_try_statement(&mut self, it: &TryStatement<'a>) {
        if self.framed && self.suspends {
            let back = format!("{}({});", self.names.resume, self.names.function);
            if let Some(handler) = &it.handler {
                self.put(handler.body.span.start + 1, back.clone());
            }
            if let Some(finalizer) = &it.finalizer {
                self.put(finalizer.span.start + 1, back);
            }
        }
        self.list(&it.block.body, it.block.span.start + 1, false);
        if let Some(handler) = &it.handler {
            if let Some(param) = &handler.param {
                self.visit_catch_parameter(param);
            }
            self.list(&handler.body.body, handler.body.span.start + 1, false);
        }
        if let Some(finalizer) = &it.finalizer {
            self.list(&finalizer.body, finalizer.span.start + 1, false);
        }
    }

    fn visit_await_expression(&mut self, it: &AwaitExpression<'a>) {
        self.suspension(it.span.start, it.span.end, Some(&it.argument));
    }

    fn visit_yield_expression(&mut self, it: &YieldExpression<'a>) {
        self.suspension(it.span.start, it.span.end, it.argument.as_ref());
    }

    fn visit_if_statement(&mut self, it: &IfStatement<'a>) {
        self.visit_expression(&it.test);
        self.block(&it.consequent);
        if let Some(alternate) = &it.alternate {
            self.block(alternate);
        }
    }

    fn visit_while_statement(&mut self, it: &WhileStatement<'a>) {
        self.head(&it.test);
        self.block(&it.body);
    }

    fn visit_do_while_statement(&mut self, it: &DoWhileStatement<'a>) {
        self.block(&it.body);
        self.head(&it.test);
    }

    fn visit_for_statement(&mut self, it: &ForStatement<'a>) {
        if let Some(init) = &it.init {
            self.visit_for_statement_init(init);
        }
        if let Some(test) = &it.test {
            self.head(test);
        }
        if let Some(update) = &it.update {
            self.head(update);
        }
        self.block(&it.body);
    }

    fn visit_for_in_statement(&mut self, it: &ForInStatement<'a>) {
        self.visit_for_statement_left(&it.left);
        self.visit_expression(&it.right);
        self.block(&it.body);
    }

    fn visit_for_of_statement(&mut self, it: &ForOfStatement<'a>) {
        self.visit_for_statement_left(&it.left);
        self.visit_expression(&it.right);
        self.block(&it.body);
    }
}

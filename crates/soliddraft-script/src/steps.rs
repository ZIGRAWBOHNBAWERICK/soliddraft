//! Makes the program record the statement it is in as it runs, so that whoever stops it can
//! name its line. The engine's own stack traces place only calls and throws, so a program
//! stopped in a loop, or a process or worker ended from outside, would name the wrong line.
//!
//! A record goes before each statement. The test and update of a loop and the concise body of
//! an arrow function get one too when they call something; without a call they are part of the
//! statement or loop already recorded, and a record would only slow the loop. After a call of
//! the program's own code returns, the record goes back to the statement that called. Records
//! add no lines to what the engine's traces map back to.

use oxc_allocator::{Allocator, ArenaVec};
use oxc_ast::AstKind;
use oxc_ast::ast::{
    Argument, ArrowFunctionBody, ArrowFunctionExpression, ChainElement, DoWhileStatement, Expression, ForInStatement,
    ForOfStatement, ForStatement, IfStatement, MemberExpression, Program, Statement, WhileStatement, WithStatement,
};
use oxc_ast::builder::AstBuilder;
use oxc_ast_visit::{Visit, VisitMut, walk_mut};
use oxc_span::{GetSpan, SPAN, Span};

/// `__sd_at(line)`: the program is in the statement on `line`.
pub(crate) const AT: &str = "__sd_at";
/// [`AT`] for a statement of the program itself, not of a block or function in it.
pub(crate) const TOP: &str = "__sd_top";
/// `__sd_back(value, line)`: back in the statement on `line`, with `value`.
pub(crate) const BACK: &str = "__sd_back";

/// Whether an expression runs code that is not written in it.
struct Calls(bool);

impl<'a> Visit<'a> for Calls {
    fn enter_node(&mut self, kind: AstKind<'a>) {
        self.0 |= matches!(
            kind,
            AstKind::CallExpression(_)
                | AstKind::NewExpression(_)
                | AstKind::TaggedTemplateExpression(_)
                | AstKind::AwaitExpression(_)
                | AstKind::YieldExpression(_)
                | AstKind::SpreadElement(_)
        );
    }
}

/// Adds the records to a program whose types are gone.
pub(crate) struct Steps<'a> {
    allocator: &'a Allocator,
    builder: AstBuilder<'a>,
    /// Where each written line ends, in bytes.
    ends: Vec<u32>,
    /// Whether the program has functions or classes of its own, whose records a call must
    /// be followed back from.
    own_code: bool,
    /// The line of the statement being read.
    line: u32,
}

/// Records the statements of `program`, which was parsed from `source`.
pub(crate) fn record<'a>(allocator: &'a Allocator, program: &mut Program<'a>, source: &str, own_code: bool) {
    let ends = source.bytes().enumerate().filter(|(_, byte)| *byte == b'\n').map(|(at, _)| at as u32).collect();
    let builder = AstBuilder::from_program(allocator, program);
    let mut steps = Steps { allocator, builder, ends, own_code, line: 1 };
    steps.list(&mut program.body, TOP);
}

impl<'a> Steps<'a> {
    fn line_of(&self, span: Span) -> u32 {
        1 + self.ends.partition_point(|end| *end < span.start) as u32
    }

    fn number(&self, line: u32) -> Argument<'a> {
        Argument::new_numeric_literal(SPAN, f64::from(line), None, &self.builder)
    }

    fn call(&self, name: &'static str, arguments: impl IntoIterator<Item = Argument<'a>>) -> Expression<'a> {
        let mut list = ArenaVec::new_in(&self.allocator);
        list.extend(arguments);
        let callee = Expression::new_identifier(SPAN, name, &self.builder);
        Expression::new_call_expression(SPAN, callee, None, list, false, &self.builder)
    }

    fn mark(&self, name: &'static str, line: u32) -> Statement<'a> {
        Statement::new_expression_statement(SPAN, self.call(name, [self.number(line)]), &self.builder)
    }

    fn taken(&self, expression: &mut Expression<'a>) -> Expression<'a> {
        std::mem::replace(expression, Expression::new_void_0(SPAN, &self.builder))
    }

    /// `(__sd_at(line), expression)`, with the line it is written on, when it calls something.
    fn marked(&mut self, expression: &mut Expression<'a>) {
        let span = expression.span();
        let mut calls = Calls(false);
        calls.visit_expression(expression);
        if span.is_empty() || !calls.0 {
            return self.visit_expression(expression);
        }
        let line = self.line_of(span);
        let outer = std::mem::replace(&mut self.line, line);
        self.visit_expression(expression);
        self.line = outer;
        let mut both = ArenaVec::new_in(&self.allocator);
        both.push(self.call(AT, [self.number(line)]));
        both.push(self.taken(expression));
        *expression = Expression::new_sequence_expression(span, both, &self.builder);
    }

    /// Reads a list of statements and puts a record before each that runs.
    fn list(&mut self, statements: &mut ArenaVec<'a, Statement<'a>>, record: &'static str) {
        let outer = self.line;
        let read = std::mem::replace(statements, ArenaVec::new_in(&self.allocator));
        for mut statement in read {
            let span = statement.span();
            // A declared function runs nothing where it stands, and what the type remover
            // wrote stands nowhere.
            let runs = !span.is_empty()
                && !matches!(statement, Statement::FunctionDeclaration(_) | Statement::EmptyStatement(_));
            if runs {
                self.line = self.line_of(span);
                statements.push(self.mark(record, self.line));
            }
            self.visit_statement(&mut statement);
            statements.push(statement);
        }
        self.line = outer;
    }

    /// Makes a body that is one statement a block, so that a record can go before it.
    fn block(&mut self, body: &mut Statement<'a>) {
        if matches!(body, Statement::BlockStatement(_) | Statement::FunctionDeclaration(_)) {
            return;
        }
        let span = body.span();
        let one = std::mem::replace(
            body,
            Statement::new_block_statement(SPAN, ArenaVec::new_in(&self.allocator), &self.builder),
        );
        let mut list = ArenaVec::new_in(&self.allocator);
        list.push(one);
        *body = Statement::new_block_statement(span, list, &self.builder);
    }

    /// Whether, once it is done, the record may be somewhere in the program's own code.
    fn comes_back(&self, expression: &Expression<'a>) -> bool {
        if !self.own_code {
            return false;
        }
        match expression {
            // The app's own functions run none of the program.
            Expression::CallExpression(call) => !match &call.callee {
                Expression::StaticMemberExpression(member) => {
                    matches!(&member.object, Expression::Identifier(object) if object.name == "part")
                }
                Expression::Identifier(name) => name.name == "size",
                _ => false,
            },
            Expression::ChainExpression(_)
            | Expression::NewExpression(_)
            | Expression::TaggedTemplateExpression(_)
            | Expression::AwaitExpression(_)
            | Expression::YieldExpression(_) => true,
            _ => false,
        }
    }

    /// Reads a part of an optional chain. Nothing inside the chain is wrapped, as that would
    /// end the chain there; the whole of it is.
    fn chained(&mut self, expression: &mut Expression<'a>) {
        match expression {
            Expression::CallExpression(call) => {
                self.chained(&mut call.callee);
                for argument in &mut call.arguments {
                    self.visit_argument(argument);
                }
            }
            Expression::StaticMemberExpression(member) => self.chained(&mut member.object),
            Expression::PrivateFieldExpression(member) => self.chained(&mut member.object),
            Expression::ComputedMemberExpression(member) => {
                self.chained(&mut member.object);
                self.visit_expression(&mut member.expression);
            }
            other => self.visit_expression(other),
        }
    }

    fn chain_end(&mut self, element: &mut ChainElement<'a>) {
        match element {
            ChainElement::CallExpression(call) => {
                self.chained(&mut call.callee);
                for argument in &mut call.arguments {
                    self.visit_argument(argument);
                }
            }
            ChainElement::TSNonNullExpression(inner) => self.chained(&mut inner.expression),
            other => match other.to_member_expression_mut() {
                MemberExpression::StaticMemberExpression(member) => self.chained(&mut member.object),
                MemberExpression::PrivateFieldExpression(member) => self.chained(&mut member.object),
                MemberExpression::ComputedMemberExpression(member) => {
                    self.chained(&mut member.object);
                    self.visit_expression(&mut member.expression);
                }
            },
        }
    }
}

impl<'a> VisitMut<'a> for Steps<'a> {
    fn visit_statements(&mut self, statements: &mut ArenaVec<'a, Statement<'a>>) {
        self.list(statements, AT);
    }

    fn visit_expression(&mut self, expression: &mut Expression<'a>) {
        if let Expression::ChainExpression(chain) = expression {
            self.chain_end(&mut chain.expression);
        } else {
            walk_mut::walk_expression(self, expression);
        }
        if self.comes_back(expression) {
            let span = expression.span();
            let line = self.number(self.line);
            let value = Argument::from(self.taken(expression));
            *expression = self.call(BACK, [value, line]);
            // Where it stood, for the engine's traces.
            if let Expression::CallExpression(back) = expression {
                back.span = span;
            }
        }
    }

    fn visit_arrow_function_expression(&mut self, arrow: &mut ArrowFunctionExpression<'a>) {
        self.visit_formal_parameters(&mut arrow.params);
        match &mut arrow.body {
            ArrowFunctionBody::FunctionBody(body) => self.visit_function_body(body),
            body => self.marked(body.to_expression_mut()),
        }
    }

    fn visit_if_statement(&mut self, it: &mut IfStatement<'a>) {
        self.block(&mut it.consequent);
        if let Some(alternate) = &mut it.alternate {
            self.block(alternate);
        }
        walk_mut::walk_if_statement(self, it);
    }

    fn visit_while_statement(&mut self, it: &mut WhileStatement<'a>) {
        self.block(&mut it.body);
        self.marked(&mut it.test);
        self.visit_statement(&mut it.body);
    }

    fn visit_do_while_statement(&mut self, it: &mut DoWhileStatement<'a>) {
        self.block(&mut it.body);
        self.visit_statement(&mut it.body);
        self.marked(&mut it.test);
    }

    fn visit_for_statement(&mut self, it: &mut ForStatement<'a>) {
        self.block(&mut it.body);
        if let Some(init) = &mut it.init {
            self.visit_for_statement_init(init);
        }
        if let Some(update) = &mut it.update {
            self.marked(update);
        }
        if let Some(test) = &mut it.test {
            self.marked(test);
        }
        self.visit_statement(&mut it.body);
    }

    fn visit_for_in_statement(&mut self, it: &mut ForInStatement<'a>) {
        self.block(&mut it.body);
        walk_mut::walk_for_in_statement(self, it);
    }

    fn visit_for_of_statement(&mut self, it: &mut ForOfStatement<'a>) {
        self.block(&mut it.body);
        walk_mut::walk_for_of_statement(self, it);
    }

    fn visit_with_statement(&mut self, it: &mut WithStatement<'a>) {
        self.block(&mut it.body);
        walk_mut::walk_with_statement(self, it);
    }
}

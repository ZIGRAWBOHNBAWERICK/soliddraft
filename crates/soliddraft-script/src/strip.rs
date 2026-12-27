//! Turns a TypeScript program into the JavaScript the engine runs, and maps lines back.

use std::path::{Path, PathBuf};

use oxc_allocator::Allocator;
use oxc_ast::AstKind;
use oxc_ast::ast::{Argument, CallExpression, Expression, IdentifierReference, Str};
use oxc_ast::builder::AstBuilder;
use oxc_ast_visit::{Visit, VisitMut, walk_mut};
use oxc_codegen::{Codegen, CodegenOptions};
use oxc_diagnostics::OxcDiagnostic;
use oxc_parser::Parser;
use oxc_semantic::{Scoping, SemanticBuilder};
use oxc_span::{GetSpan, SPAN, SourceType};
use oxc_transformer::{TransformOptions, Transformer};

use crate::engine::Place;
use crate::steps::{Names, Recorded};
use crate::{Failure, steps};

/// The name the program goes by in the engine's stack traces.
pub(crate) const FILE: &str = "script.ts";

/// The longest program that runs, in bytes.
pub const MAX_BYTES: usize = 512 * 1024;

const NO_LOADING: &str = "A script can't load other files or packages. Everything it can use is on `part`.";

/// The script format this build runs.
pub const VERSION: u64 = 1;

const NESTED: &str = "This is nested too deeply to read. Split it into smaller steps.";

/// Why a size whose name or number is worked out is refused.
pub(crate) const PLAIN_SIZE: &str =
    "Write a size's name and number in the call itself, such as size(\"width\", 40), so the app can change the number.";

/// The version a program states with `version(1);` at the start of its first line. One that
/// states none is version 1. A later version may read differently after that call, so
/// nothing after it is looked at.
pub fn version(source: &str) -> Option<u64> {
    let first = source.lines().next()?.trim_start_matches('\u{feff}').trim_start();
    let call = first.strip_prefix("version")?.trim_start().strip_prefix('(')?;
    call.split_once(')')?.0.trim().parse().ok()
}

/// One call in the program as written.
#[derive(Clone, Debug)]
struct Call {
    name: String,
    /// All of it, in bytes.
    from: u32,
    to: u32,
    first: u32,
    last: u32,
    /// Where its function's name starts, in bytes.
    start: u32,
    /// Its first two arguments are a plain text and a plain number.
    plain: bool,
}

/// A program without its types.
#[derive(Clone, Debug)]
pub struct Stripped {
    /// The JavaScript.
    pub code: String,
    /// The JavaScript the engine runs: `code` with the records of what is running.
    pub(crate) recorded: Recorded,
    pub(crate) names: Names,
    /// Where each line of `recorded` begins, in bytes.
    starts: Vec<u32>,
    /// The version it states, if it states one.
    pub version: Option<u64>,
    /// For each line of `code`, the written line of each piece on it, by column.
    lines: Vec<Vec<(u32, u32)>>,
    /// Each call by name, in reading order.
    calls: Vec<Call>,
}

impl Stripped {
    /// Whether a place the engine names is in a record, which the program did not write.
    pub(crate) fn is_record(&self, line: u32, column: u32) -> bool {
        let start = line.checked_sub(1).and_then(|line| self.starts.get(line as usize));
        start.is_some_and(|start| self.recorded.is_record(start + column.saturating_sub(1)))
    }

    /// The line as written of a place the engine names, all from 1.
    pub fn written_line(&self, line: u32, column: u32) -> Option<u32> {
        // The records add no lines, so only the column is moved by them.
        let start = *self.starts.get(line.checked_sub(1)? as usize)?;
        let column = self.recorded.without(start + column.saturating_sub(1)) - self.recorded.without(start);
        written(&self.lines, line, column + 1)
    }

    /// Where a call of `name` stands that came with `tag`, or without one from `line`.
    pub fn place(&self, name: &str, tag: Option<&str>, line: Option<u32>) -> Place {
        let tagged = tag.and_then(|tag| tag.strip_prefix(TAG)?.parse::<u32>().ok());
        if let Some((call, at)) = tagged.and_then(|call| Some((call, self.calls.get(call as usize)?))) {
            return Place { line: Some(at.first), call: Some(call) };
        }
        let around = |line: &u32| {
            self.calls.iter().rev().find(|call| call.name == name && (call.first..=call.last).contains(line))
        };
        Place { line: line.map(|line| around(&line).map_or(line, |call| call.first)), call: None }
    }

    /// Whether a call gives a plain text and a plain number first, so the app can find and
    /// rewrite the number.
    pub fn is_rewritable(&self, place: Place) -> bool {
        place.call.and_then(|call| self.calls.get(call as usize)).is_some_and(|call| call.plain)
    }

    /// A function's text as the engine read it, without the records.
    pub(crate) fn without_records(&self, text: String) -> String {
        let found = self.recorded.code.find(&text);
        let plain = found.and_then(|from| {
            let (from, to) = (from as u32, (from + text.len()) as u32);
            self.code.get(self.recorded.without(from) as usize..self.recorded.without(to) as usize)
        });
        plain.map_or(text, str::to_owned)
    }
}

/// The line as written of a place in the printed code, all from 1, by the printer's `lines`.
fn written(lines: &[Vec<(u32, u32)>], line: u32, column: u32) -> Option<u32> {
    // A line with nothing on it, such as a comment, stands for the next one.
    let pieces = lines.get(line.checked_sub(1)? as usize..)?.iter().find(|pieces| !pieces.is_empty())?;
    let column = column.saturating_sub(1);
    let piece = pieces.iter().rev().find(|(start, _)| *start <= column).or_else(|| pieces.first())?;
    Some(piece.1 + 1)
}

pub(crate) fn line_at(source: &str, offset: u32) -> u32 {
    let end = (offset as usize).min(source.len());
    1 + source.as_bytes()[..end].iter().filter(|b| **b == b'\n').count() as u32
}

/// What a call's own number begins with. It goes to the engine as text, so nothing a program
/// passes by chance, such as the place `map` gives, is taken for one.
const TAG: &str = "call ";

/// Gives each call of the app's functions its number as one more argument. The engine then
/// says which call it is, however calls are nested, repeated or laid out.
struct Tagger<'t, 'a> {
    calls: &'t [Call],
    scoping: &'t Scoping,
    builder: &'t AstBuilder<'a>,
}

impl Tagger<'_, '_> {
    /// How many arguments the function called takes, when it is one of the app's.
    fn takes(&self, call: &CallExpression<'_>) -> Option<usize> {
        let own = |name: &IdentifierReference<'_>| {
            let reference = name.reference_id.get().map(|id| self.scoping.get_reference(id));
            reference.is_some_and(|reference| reference.symbol_id().is_none())
        };
        match &call.callee {
            Expression::StaticMemberExpression(member) => match &member.object {
                Expression::Identifier(object) if object.name == "part" && own(object) => Some(1),
                _ => None,
            },
            Expression::Identifier(name) if name.name == "size" && own(name) => Some(3),
            _ => None,
        }
    }
}

impl<'a> VisitMut<'a> for Tagger<'_, 'a> {
    fn visit_call_expression(&mut self, call: &mut CallExpression<'a>) {
        walk_mut::walk_call_expression(self, call);
        let Some(takes) = self.takes(call) else { return };
        let spread = call.arguments.iter().any(Argument::is_spread);
        let at = self.calls.iter().position(|own| (own.from, own.to) == (call.span.start, call.span.end));
        let Some(at) = at.filter(|_| !spread && call.arguments.len() <= takes) else { return };
        while call.arguments.len() < takes {
            call.arguments.push(Argument::from(Expression::new_void_0(SPAN, self.builder)));
        }
        let tag = Str::from_str_in(&format!("{TAG}{at}"), self.builder);
        call.arguments.push(Argument::new_string_literal(SPAN, tag, None, self.builder));
    }
}

/// What the program loads and calls.
struct Places<'s> {
    source: &'s str,
    loads: Option<u32>,
    calls: Vec<Call>,
}

impl<'a> Visit<'a> for Places<'_> {
    fn enter_node(&mut self, kind: AstKind<'a>) {
        match kind {
            AstKind::ImportExpression(import) => {
                self.loads.get_or_insert(import.span.start);
            }
            AstKind::CallExpression(call) => {
                // The function's own line: a chained call begins above it.
                let (name, start) = match &call.callee {
                    Expression::StaticMemberExpression(member) => {
                        (member.property.name.as_str(), member.property.span.start)
                    }
                    Expression::Identifier(name) => (name.name.as_str(), name.span.start),
                    _ => return,
                };
                let number = |argument: &Argument<'_>| match argument {
                    Argument::NumericLiteral(_) => true,
                    Argument::UnaryExpression(sign) => matches!(sign.argument, Expression::NumericLiteral(_)),
                    _ => false,
                };
                self.calls.push(Call {
                    name: name.to_owned(),
                    from: call.span.start,
                    to: call.span.end,
                    start,
                    first: line_at(self.source, start),
                    last: line_at(self.source, call.span.end),
                    plain: matches!(call.arguments.first(), Some(Argument::StringLiteral(_)))
                        && call.arguments.get(1).is_some_and(number),
                });
            }
            _ => {}
        }
    }
}

/// Removes the types from `source`. Types are not checked: a wrong argument is refused by
/// the function it is given to.
pub fn strip(source: &str) -> Result<Stripped, Failure> {
    if source.len() > MAX_BYTES {
        return Err(Failure::new(format!("The script is longer than {} KB.", MAX_BYTES / 1024), None));
    }
    if let Some(version) = version(source).filter(|version| *version != VERSION) {
        return Err(Failure::new(
            format!(
                "This script is version {version}, and this SolidDraft runs version {VERSION}. Update SolidDraft to run it."
            ),
            Some(1),
        ));
    }
    if let Some(place) = crate::depth::too_deep(source) {
        return Err(Failure::new(NESTED, Some(line_at(source, place as u32))));
    }
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, SourceType::ts()).parse();
    let refuse = |diagnostic: &OxcDiagnostic| {
        let line = diagnostic.labels.first().map(|label| line_at(source, label.offset()));
        Failure::new(format!("The script can't be read here: {}.", diagnostic.message.trim_end_matches('.')), line)
    };
    if let Some(first) = parsed.diagnostics.errors().next() {
        return Err(refuse(first));
    }
    let mut program = parsed.program;
    // An import comes first, so its line is the one to name.
    let loads = program.body.iter().find(|s| s.is_module_declaration()).map(|s| s.span().start);
    let mut places = Places { source, loads, calls: Vec::new() };
    places.visit_program(&program);
    let Places { loads, calls, .. } = places;
    if let Some(start) = loads {
        return Err(Failure::new(NO_LOADING, Some(line_at(source, start))));
    }
    let semantic = SemanticBuilder::new()
        .with_build_nodes(true)
        .with_check_syntax_error(true)
        .with_enum_eval(true)
        .build(&program);
    if let Some(first) = semantic.diagnostics.errors().next() {
        return Err(refuse(first));
    }
    // The program's own `size` is its own; the app's may only be called, with plain arguments.
    let sizes = semantic.semantic.scoping().root_unresolved_references().get("size");
    for reference in sizes.into_iter().flatten() {
        let node = semantic.semantic.scoping().get_reference(*reference).node_id();
        let start = semantic.semantic.nodes().kind(node).span().start;
        if !calls.iter().any(|call| call.start == start && call.plain) {
            return Err(Failure::new(PLAIN_SIZE, Some(line_at(source, start))));
        }
    }
    let scoping = semantic.semantic.into_scoping();
    let builder = AstBuilder::from_program(&allocator, &program);
    Tagger { calls: &calls, scoping: &scoping, builder: &builder }.visit_program(&mut program);
    let transformed = Transformer::new(&allocator, Path::new(FILE), &TransformOptions::default())
        .build_with_scoping(scoping, &mut program);
    if let Some(first) = transformed.diagnostics.errors().next() {
        return Err(refuse(first));
    }
    let options = CodegenOptions { source_map_path: Some(PathBuf::from(FILE)), ..CodegenOptions::default() };
    let printed = Codegen::new().with_options(options).build(&program);
    let mut lines: Vec<Vec<(u32, u32)>> = vec![Vec::new(); printed.code.lines().count() + 1];
    for token in printed.map.iter().flat_map(|map| map.get_tokens()) {
        if let Some(line) = lines.get_mut(token.get_dst_line() as usize) {
            line.push((token.get_dst_col(), token.get_src_line()));
        }
    }
    let names = Names::unused_in(&printed.code);
    let line_of = |line, column| written(&lines, line, column).unwrap_or(line);
    let recorded = steps::record(&printed.code, &names, &line_of)
        .ok_or_else(|| Failure::new("The script can't be read here.", None))?;
    let starts = std::iter::once(0).chain(recorded.code.match_indices('\n').map(|(at, _)| at as u32 + 1)).collect();
    Ok(Stripped { code: printed.code, recorded, names, starts, version: version(source), lines, calls })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn types_go_and_lines_map_back() {
        let source = "interface Size {\n  width: number;\n}\nconst a: Size = { width: 3 };\n\n\nenum Side { Left = 1 }\nconst b = (a.width as number)!;\n";
        let js = strip(source).unwrap();
        assert!(!js.code.contains("interface") && !js.code.contains(" as "), "{}", js.code);
        let at = |what: &str| {
            let line = js.code.lines().position(|l| l.contains(what)).unwrap() as u32 + 1;
            js.written_line(line, 1)
        };
        assert_eq!(at("const a"), Some(4));
        assert_eq!(at("const b"), Some(8));
    }

    #[test]
    fn a_program_nested_too_deeply_is_refused_before_it_is_read() {
        let source = format!("const b = 1;\nconst a = {}1{};", "(".repeat(2000), ")".repeat(2000));
        let refused = strip(&source).unwrap_err();
        assert_eq!((refused.message.as_str(), refused.line), (NESTED, Some(2)));
    }

    #[test]
    fn a_size_is_called_by_its_name_with_a_plain_number() {
        for source in [
            "\nconst a = size('a', 2 * 3), b = size('b', 3);",
            "\nsize('h', size('w', 40) / 2);",
            "\nconst s = size; s('w', 40);",
            "\n[size][0]('w', 40);",
        ] {
            let refused = strip(source).unwrap_err();
            assert_eq!((refused.message.as_str(), refused.line), (PLAIN_SIZE, Some(2)), "{source}");
        }
        for source in ["size('w', -4, { min: -5 });", "const size = 3; const b = size + 1;", "f({ size: 3 }).size;"] {
            strip(source).expect(source);
        }
    }

    #[test]
    fn the_version_is_read_whatever_follows_it() {
        for source in ["version(2);", "version (2);", "  version( 2 ) ; // two", "version(2); const a = 1;"] {
            assert!(strip(source).unwrap_err().message.contains("Update SolidDraft"), "{source}");
        }
        assert_eq!(strip("version (1); const a = 1;").unwrap().version, Some(1));
        assert_eq!(strip("versions(2);").unwrap().version, None);
    }

    #[test]
    fn unreadable_programs_and_imports_name_their_line() {
        assert_eq!(strip("const a = 1;\nconst = 2;\n").unwrap_err().line, Some(2));
        for source in ["\nimport fs from 'fs';", "\nconst f = import('fs');", "\nexport const a = 1;"] {
            let refused = strip(source).unwrap_err();
            assert_eq!((refused.message.as_str(), refused.line), (NO_LOADING, Some(2)), "{source}");
        }
    }
}

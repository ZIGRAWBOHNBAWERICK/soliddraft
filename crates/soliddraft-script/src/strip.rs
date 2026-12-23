//! Turns a TypeScript program into the JavaScript the engine runs, and maps lines back.

use std::path::{Path, PathBuf};

use oxc_allocator::Allocator;
use oxc_ast::AstKind;
use oxc_ast::ast::{Argument, Expression};
use oxc_ast_visit::Visit;
use oxc_codegen::{Codegen, CodegenOptions};
use oxc_diagnostics::OxcDiagnostic;
use oxc_parser::Parser;
use oxc_semantic::SemanticBuilder;
use oxc_span::{GetSpan, SourceType};
use oxc_transformer::{TransformOptions, Transformer};

use crate::Failure;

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
    /// The version it states, if it states one.
    pub version: Option<u64>,
    /// For each line of `code`, the written line of each piece on it, by column.
    lines: Vec<Vec<(u32, u32)>>,
    /// The first and last written line of each loop, in reading order.
    loops: Vec<(u32, u32)>,
    /// Each call by name, in reading order.
    calls: Vec<Call>,
}

impl Stripped {
    /// The line as written of a place in `code`, all from 1.
    pub fn written_line(&self, line: u32, column: u32) -> Option<u32> {
        // A line with nothing on it, such as a comment, stands for the next one.
        let pieces = self.lines.get(line.checked_sub(1)? as usize..)?.iter().find(|pieces| !pieces.is_empty())?;
        let column = column.saturating_sub(1);
        let piece = pieces.iter().rev().find(|(start, _)| *start <= column).or_else(|| pieces.first())?;
        Some(piece.1 + 1)
    }

    fn call(&self, name: &str, inside: u32) -> Option<&Call> {
        self.calls.iter().rev().find(|call| call.name == name && (call.first..=call.last).contains(&inside))
    }

    /// The line a call of `name` begins on, from a line inside it.
    pub fn call_line(&self, name: &str, inside: u32) -> u32 {
        self.call(name, inside).map_or(inside, |call| call.first)
    }

    /// Whether a call of `name` around that line gives a plain text and a plain number first,
    /// so the app can find and rewrite the number. A call by another name is not one.
    pub fn is_rewritable(&self, name: &str, inside: u32) -> bool {
        self.calls.iter().any(|call| call.plain && call.name == name && (call.first..=call.last).contains(&inside))
    }

    /// The line a stopped program was on. The engine only knows the last call it made in
    /// the function that was running, so a loop without calls is the next one after it.
    pub fn running_line(&self, called: u32) -> u32 {
        if self.loops.iter().any(|(first, last)| (*first..=*last).contains(&called)) {
            return called;
        }
        self.loops.iter().map(|(first, _)| *first).find(|first| *first >= called).unwrap_or(called)
    }
}

fn line_at(source: &str, offset: u32) -> u32 {
    let end = (offset as usize).min(source.len());
    1 + source.as_bytes()[..end].iter().filter(|b| **b == b'\n').count() as u32
}

/// What the program loads and where it repeats.
struct Places<'s> {
    source: &'s str,
    loads: Option<u32>,
    loops: Vec<(u32, u32)>,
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
                    start,
                    first: line_at(self.source, start),
                    last: line_at(self.source, call.span.end),
                    plain: matches!(call.arguments.first(), Some(Argument::StringLiteral(_)))
                        && call.arguments.get(1).is_some_and(number),
                });
            }
            AstKind::WhileStatement(_)
            | AstKind::DoWhileStatement(_)
            | AstKind::ForStatement(_)
            | AstKind::ForInStatement(_)
            | AstKind::ForOfStatement(_) => {
                let span = kind.span();
                self.loops.push((line_at(self.source, span.start), line_at(self.source, span.end)));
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
    let mut places = Places { source, loads, loops: Vec::new(), calls: Vec::new() };
    places.visit_program(&program);
    let Places { loads, loops, calls, .. } = places;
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
    Ok(Stripped { code: printed.code, version: version(source), lines, loops, calls })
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

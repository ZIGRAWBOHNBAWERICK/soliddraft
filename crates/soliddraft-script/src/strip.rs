//! Turns a TypeScript program into the JavaScript the engine runs, and maps lines back.

use std::path::{Path, PathBuf};

use oxc_allocator::Allocator;
use oxc_ast::AstKind;
use oxc_ast::ast::Expression;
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

/// A program without its types.
#[derive(Clone, Debug)]
pub struct Stripped {
    /// The JavaScript.
    pub code: String,
    /// For each line of `code`, the written line of each piece on it, by column.
    lines: Vec<Vec<(u32, u32)>>,
    /// The first and last written line of each loop, in reading order.
    loops: Vec<(u32, u32)>,
    /// The function, first and last written line of each `part` call, in reading order.
    calls: Vec<(String, u32, u32)>,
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

    /// The line a call of `part.<name>` begins on, from a line inside it.
    pub fn call_line(&self, name: &str, inside: u32) -> u32 {
        let around = |(called, first, last): &&(String, u32, u32)| called == name && (*first..=*last).contains(&inside);
        self.calls.iter().rev().find(around).map_or(inside, |(_, first, _)| *first)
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
    calls: Vec<(String, u32, u32)>,
}

impl<'a> Visit<'a> for Places<'_> {
    fn enter_node(&mut self, kind: AstKind<'a>) {
        match kind {
            AstKind::ImportExpression(import) => {
                self.loads.get_or_insert(import.span.start);
            }
            AstKind::CallExpression(call) => {
                if let Expression::StaticMemberExpression(member) = &call.callee {
                    // The function's own line: a chained call begins above it.
                    let first = line_at(self.source, member.property.span.start);
                    let last = line_at(self.source, call.span.end);
                    self.calls.push((member.property.name.to_string(), first, last));
                }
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
    let semantic = SemanticBuilder::new().with_check_syntax_error(true).with_enum_eval(true).build(&program);
    if let Some(first) = semantic.diagnostics.errors().next() {
        return Err(refuse(first));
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
    Ok(Stripped { code: printed.code, lines, loops, calls })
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
    fn unreadable_programs_and_imports_name_their_line() {
        assert_eq!(strip("const a = 1;\nconst = 2;\n").unwrap_err().line, Some(2));
        for source in ["\nimport fs from 'fs';", "\nconst f = import('fs');", "\nexport const a = 1;"] {
            let refused = strip(source).unwrap_err();
            assert_eq!((refused.message.as_str(), refused.line), (NO_LOADING, Some(2)), "{source}");
        }
    }
}

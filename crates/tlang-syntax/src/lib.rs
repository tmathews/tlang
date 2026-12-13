//! Front end for tlang: source files, spans, diagnostics, lexing and parsing.
//!
//! See `docs/syntax.md` for the language this crate parses.

pub mod ast;
pub mod diag;
mod dump;
mod fmt;
mod lexer;
mod parser;
mod render;
pub mod source;
pub mod token;

pub use diag::{Diagnostic, Label, Severity};
pub use dump::dump;
pub use fmt::{format, format_markdown};
pub use render::render;
pub use source::{FileId, SourceMap, Span};

/// Parse one source file. Always returns a tree, which is partial if
/// there were errors; every syntax error in the file is reported.
pub fn parse(file: FileId, sources: &SourceMap) -> (ast::File, Vec<Diagnostic>) {
    let mut diags = Vec::new();
    let tokens = lexer::lex(file, sources.text(file), &mut diags);
    let ast = parser::parse_tokens(file, tokens, &mut diags);
    (ast, diags)
}

/// Parse a data file: one expression, such as a sig construction
/// (`docs/serialize.md`). `None` if it had a syntax error, which is in the
/// diagnostics.
pub fn parse_value(file: FileId, sources: &SourceMap) -> (Option<ast::Expr>, Vec<Diagnostic>) {
    let mut diags = Vec::new();
    let tokens = lexer::lex(file, sources.text(file), &mut diags);
    if !diags.is_empty() {
        return (None, diags);
    }
    let expr = parser::parse_value_tokens(tokens, &mut diags);
    (expr, diags)
}

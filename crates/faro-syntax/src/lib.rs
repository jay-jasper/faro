pub mod ast;
pub mod lexer;
pub mod parser;
pub mod rustisms;
pub mod token;

use faro_diag::Diagnostic;

#[derive(Debug, Clone)]
pub struct ParseResult {
    pub file: ast::File,
    pub diagnostics: Vec<Diagnostic>,
}

pub fn parse_file(file_name: &str, source: &str) -> ParseResult {
    let lexed = lexer::lex(file_name, source);
    let mut diagnostics = lexed.diagnostics;
    let (file, parse_diags) = parser::parse_tokens(file_name, lexed.tokens);
    diagnostics.extend(parse_diags);
    ParseResult { file, diagnostics }
}

pub fn parse_file_with_verified_patches(file_name: &str, source: &str) -> ParseResult {
    let mut res = parse_file(file_name, source);
    rustisms::verify_syntax_patches(file_name, source, &mut res.diagnostics);
    res
}

use crate::token::{keyword_from_str, Token, TokenKind};
use faro_diag::{Diagnostic, Span};

#[derive(Debug, Clone)]
pub struct LexOutput {
    pub tokens: Vec<Token>,
    pub diagnostics: Vec<Diagnostic>,
}

#[derive(Debug, Clone)]
enum RawItem {
    Tok(Token),
    Newline(usize),
}

pub fn lex(file_name: &str, source: &str) -> LexOutput {
    let mut raw = Vec::new();
    let mut diagnostics = Vec::new();
    let bytes = source.as_bytes();
    let n = bytes.len();
    let mut i = 0;

    while i < n {
        let b = bytes[i];
        match b {
            b' ' | b'\t' | b'\r' => {
                i += 1;
            }
            b'\n' => {
                raw.push(RawItem::Newline(i));
                i += 1;
            }
            b'/' if i + 1 < n && bytes[i + 1] == b'/' => {
                i += 2;
                while i < n && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if i + 1 < n && bytes[i + 1] == b'*' => {
                let start = i;
                i += 2;
                let mut depth = 1usize;
                while i < n && depth > 0 {
                    if i + 1 < n && bytes[i] == b'/' && bytes[i + 1] == b'*' {
                        depth += 1;
                        i += 2;
                    } else if i + 1 < n && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                        depth -= 1;
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
                if depth != 0 {
                    diagnostics.push(Diagnostic::error(
                        "E_LEX_UNTERMINATED_COMMENT",
                        Span::new(file_name, start, start + 2),
                        "Unterminated block comment.",
                    ));
                }
            }
            b'"' => {
                let start = i;
                i += 1;
                let mut closed = false;
                while i < n && bytes[i] != b'\n' {
                    if bytes[i] == b'\\' && i + 1 < n && bytes[i + 1] != b'\n' {
                        let esc_len = source[i + 1..].chars().next().map_or(1, char::len_utf8);
                        i += 1 + esc_len;
                    } else if bytes[i] == b'"' {
                        i += 1;
                        closed = true;
                        break;
                    } else {
                        let ch_len = source[i..].chars().next().map_or(1, char::len_utf8);
                        i += ch_len;
                    }
                }
                if closed {
                    raw.push(RawItem::Tok(Token {
                        kind: TokenKind::StringLit,
                        span: Span::new(file_name, start, i),
                        lexeme: source[start..i].to_string(),
                        is_virtual_semi: false,
                    }));
                } else {
                    diagnostics.push(Diagnostic::error(
                        "E_LEX_UNTERMINATED_STRING",
                        Span::new(file_name, start, i),
                        "Unterminated string literal.",
                    ));
                }
            }
            b'\'' => {
                let start = i;
                // Distinguish char literal ('a', '\n', 'λ') from Rust lifetime ('a, 'static)
                let char_end = if i + 3 < n
                    && bytes[i + 1] == b'\\'
                    && bytes[i + 2] != b'\n'
                    && bytes[i + 3] == b'\''
                {
                    Some(i + 4)
                } else if let Some(ch) = source[i + 1..].chars().next() {
                    let after_ch = i + 1 + ch.len_utf8();
                    if ch != '\'' && ch != '\n' && after_ch < n && bytes[after_ch] == b'\'' {
                        Some(after_ch + 1)
                    } else {
                        None
                    }
                } else {
                    None
                };

                if let Some(end) = char_end {
                    raw.push(RawItem::Tok(Token {
                        kind: TokenKind::CharLit,
                        span: Span::new(file_name, start, end),
                        lexeme: source[start..end].to_string(),
                        is_virtual_semi: false,
                    }));
                    i = end;
                } else if i + 1 < n && (bytes[i + 1].is_ascii_alphabetic() || bytes[i + 1] == b'_')
                {
                    i += 2;
                    while i < n && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                        i += 1;
                    }
                    raw.push(RawItem::Tok(Token {
                        kind: TokenKind::Lifetime,
                        span: Span::new(file_name, start, i),
                        lexeme: source[start..i].to_string(),
                        is_virtual_semi: false,
                    }));
                } else {
                    i += 1;
                    diagnostics.push(Diagnostic::error(
                        "E_LEX_INVALID_CHAR",
                        Span::new(file_name, start, i),
                        "Invalid character literal.",
                    ));
                }
            }
            b'0'..=b'9' => {
                let start = i;
                if b == b'0'
                    && i + 1 < n
                    && matches!(bytes[i + 1], b'x' | b'X' | b'b' | b'B' | b'o' | b'O')
                {
                    let prefix = bytes[i + 1];
                    i += 2;
                    let mut digits = 0usize;
                    while i < n {
                        let c = bytes[i];
                        let ok = match prefix {
                            b'x' | b'X' => c.is_ascii_hexdigit(),
                            b'b' | b'B' => matches!(c, b'0' | b'1'),
                            b'o' | b'O' => matches!(c, b'0'..=b'7'),
                            _ => false,
                        };
                        if ok {
                            digits += 1;
                            i += 1;
                        } else if c == b'_' {
                            i += 1;
                        } else {
                            break;
                        }
                    }
                    if digits == 0 {
                        diagnostics.push(Diagnostic::error(
                            "E_LEX_INVALID_INT",
                            Span::new(file_name, start, i),
                            "Radix integer literal requires at least one digit.",
                        ));
                    } else {
                        raw.push(RawItem::Tok(Token {
                            kind: TokenKind::IntLit,
                            span: Span::new(file_name, start, i),
                            lexeme: source[start..i].to_string(),
                            is_virtual_semi: false,
                        }));
                    }
                } else {
                    while i < n && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                        i += 1;
                    }
                    let mut is_float = false;
                    // Do not lex `0..10` as a float: require `.` followed by an ASCII digit
                    if i + 1 < n && bytes[i] == b'.' && bytes[i + 1].is_ascii_digit() {
                        is_float = true;
                        i += 1;
                        while i < n && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                            i += 1;
                        }
                        if i < n && matches!(bytes[i], b'e' | b'E') {
                            let exp_start = i;
                            i += 1;
                            if i < n && matches!(bytes[i], b'+' | b'-') {
                                i += 1;
                            }
                            let mut exp_digits = 0usize;
                            while i < n && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                                if bytes[i].is_ascii_digit() {
                                    exp_digits += 1;
                                }
                                i += 1;
                            }
                            if exp_digits == 0 {
                                i = exp_start;
                            }
                        }
                    }
                    raw.push(RawItem::Tok(Token {
                        kind: if is_float {
                            TokenKind::FloatLit
                        } else {
                            TokenKind::IntLit
                        },
                        span: Span::new(file_name, start, i),
                        lexeme: source[start..i].to_string(),
                        is_virtual_semi: false,
                    }));
                }
            }
            c if c.is_ascii_alphabetic() || c == b'_' => {
                let start = i;
                i += 1;
                while i < n && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                let text = &source[start..i];
                let kind = keyword_from_str(text).unwrap_or(TokenKind::Ident);
                raw.push(RawItem::Tok(Token {
                    kind,
                    span: Span::new(file_name, start, i),
                    lexeme: text.to_string(),
                    is_virtual_semi: false,
                }));
            }
            _ => {
                let start = i;
                let two = if i + 1 < n && bytes[i].is_ascii() && bytes[i + 1].is_ascii() {
                    &source[i..i + 2]
                } else {
                    ""
                };
                let multi = match two {
                    "->" => Some(TokenKind::Arrow),
                    "=>" => Some(TokenKind::FatArrow),
                    ".." => Some(TokenKind::DotDot),
                    "||" => Some(TokenKind::PipePipe),
                    "&&" => Some(TokenKind::AmpAmp),
                    "==" => Some(TokenKind::EqEq),
                    "!=" => Some(TokenKind::BangEq),
                    "<=" => Some(TokenKind::LtEq),
                    ">=" => Some(TokenKind::GtEq),
                    "<<" => Some(TokenKind::Shl),
                    ">>" => Some(TokenKind::Shr),
                    "::" => Some(TokenKind::ColonColon),
                    _ => None,
                };
                if let Some(kind) = multi {
                    i += 2;
                    raw.push(RawItem::Tok(Token {
                        kind,
                        span: Span::new(file_name, start, i),
                        lexeme: two.to_string(),
                        is_virtual_semi: false,
                    }));
                } else {
                    let single = match b {
                        b'(' => Some(TokenKind::LParen),
                        b')' => Some(TokenKind::RParen),
                        b'{' => Some(TokenKind::LBrace),
                        b'}' => Some(TokenKind::RBrace),
                        b'[' => Some(TokenKind::LBracket),
                        b']' => Some(TokenKind::RBracket),
                        b',' => Some(TokenKind::Comma),
                        b':' => Some(TokenKind::Colon),
                        b';' => Some(TokenKind::Semi),
                        b'.' => Some(TokenKind::Dot),
                        b'@' => Some(TokenKind::At),
                        b'?' => Some(TokenKind::Question),
                        b'=' => Some(TokenKind::Eq),
                        b'+' => Some(TokenKind::Plus),
                        b'-' => Some(TokenKind::Minus),
                        b'*' => Some(TokenKind::Star),
                        b'/' => Some(TokenKind::Slash),
                        b'%' => Some(TokenKind::Percent),
                        b'!' => Some(TokenKind::Bang),
                        b'&' => Some(TokenKind::Amp),
                        b'|' => Some(TokenKind::Pipe),
                        b'^' => Some(TokenKind::Caret),
                        b'<' => Some(TokenKind::Lt),
                        b'>' => Some(TokenKind::Gt),
                        _ => None,
                    };
                    if let Some(kind) = single {
                        i += 1;
                        raw.push(RawItem::Tok(Token {
                            kind,
                            span: Span::new(file_name, start, i),
                            lexeme: source[start..i].to_string(),
                            is_virtual_semi: false,
                        }));
                    } else {
                        // Advance by full UTF-8 character width
                        let ch_len = source[i..].chars().next().map_or(1, char::len_utf8);
                        i += ch_len;
                        diagnostics.push(Diagnostic::error(
                            "E_LEX_UNEXPECTED_CHAR",
                            Span::new(file_name, start, i),
                            format!("Unexpected character {:?}.", &source[start..i]),
                        ));
                    }
                }
            }
        }
    }

    raw.push(RawItem::Tok(Token {
        kind: TokenKind::Eof,
        span: Span::new(file_name, n, n),
        lexeme: String::new(),
        is_virtual_semi: false,
    }));

    // Second pass: delimiter-stack automatic statement termination (lexer_spec.md §4)
    let mut tokens: Vec<Token> = Vec::with_capacity(raw.len());
    let mut delim_stack: Vec<TokenKind> = Vec::new();
    let mut idx = 0;

    while idx < raw.len() {
        match &raw[idx] {
            RawItem::Newline(nl_pos) => {
                let mut j = idx + 1;
                while j < raw.len() && matches!(raw[j], RawItem::Newline(_)) {
                    j += 1;
                }
                let next_kind = match &raw[j] {
                    RawItem::Tok(t) => t.kind,
                    RawItem::Newline(_) => TokenKind::Eof,
                };
                let in_stmt_context =
                    delim_stack.is_empty() || matches!(delim_stack.last(), Some(TokenKind::LBrace));
                let prev_can_end = tokens.last().is_some_and(|t| t.kind.can_end_stmt());
                if in_stmt_context && prev_can_end && !next_kind.suppresses_virtual_semi() {
                    tokens.push(Token {
                        kind: TokenKind::Semi,
                        span: Span::new(file_name, *nl_pos, *nl_pos + 1),
                        lexeme: "\n".to_string(),
                        is_virtual_semi: true,
                    });
                }
                idx = j;
            }
            RawItem::Tok(tok) => {
                match tok.kind {
                    TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => {
                        delim_stack.push(tok.kind);
                    }
                    TokenKind::RParen if delim_stack.last() == Some(&TokenKind::LParen) => {
                        delim_stack.pop();
                    }
                    TokenKind::RBracket if delim_stack.last() == Some(&TokenKind::LBracket) => {
                        delim_stack.pop();
                    }
                    TokenKind::RBrace if delim_stack.last() == Some(&TokenKind::LBrace) => {
                        delim_stack.pop();
                    }
                    _ => {}
                }
                tokens.push(tok.clone());
                idx += 1;
            }
        }
    }

    LexOutput {
        tokens,
        diagnostics,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use TokenKind::*;

    #[test]
    fn lexes_all_41_keywords_plus_booleans() {
        let src = "mod pub use fn struct enum trait impl type const static extern cap \
                   let mut self inout take unique view unsafe \
                   if else match for in while return break continue fail await \
                   uses with contract require ensure onfail invariant decreases comptime \
                   true false";
        let out = lex("kw.faro", src);
        assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
        // 41 keywords + 2 bools + Eof
        assert_eq!(out.tokens.len(), 44);
        assert_eq!(out.tokens[0].kind, KwMod);
        assert_eq!(out.tokens[40].kind, KwComptime);
        assert_eq!(out.tokens[41].kind, KwTrue);
        assert_eq!(out.tokens[42].kind, KwFalse);
        assert_eq!(out.tokens[43].kind, Eof);
    }

    #[test]
    fn inserts_virtual_semi_inside_closure_block_in_call() {
        let src = "fn f() { task.scope(|s| {\n a()\n b()\n}) }\n";
        let out = lex("t.faro", src);
        assert!(out.diagnostics.is_empty());
        assert!(out
            .tokens
            .iter()
            .any(|t| t.kind == Semi && t.is_virtual_semi));
    }

    #[test]
    fn suppresses_semi_before_contract_uses_else_invariant_decreases_dot_lbrace() {
        let src = "pub fn f() -> u64\nuses [Alloc]\ncontract {\n require true\n}\n{\n if true { return 1 }\n else { return 2 }\n}\n";
        let out = lex("t.faro", src);
        assert!(out.diagnostics.is_empty());
        // No Semi immediately before uses, contract, {, else
        for pair in out.tokens.windows(2) {
            if pair[0].kind == Semi && pair[0].is_virtual_semi {
                assert!(
                    !pair[1].kind.suppresses_virtual_semi(),
                    "unexpected virtual SEMI before {:?}",
                    pair[1]
                );
            }
        }
    }

    #[test]
    fn range_is_not_float_and_rejects_empty_radix_int() {
        let out = lex("r.faro", "0..10 0x1000_0000 3.14e-2");
        assert!(out.diagnostics.is_empty());
        let kinds: Vec<_> = out.tokens.iter().map(|t| t.kind).collect();
        assert_eq!(kinds, vec![IntLit, DotDot, IntLit, IntLit, FloatLit, Eof]);

        let bad = lex("bad.faro", "0x_");
        assert_eq!(bad.diagnostics.len(), 1);
        assert_eq!(bad.diagnostics[0].code, "E_LEX_INVALID_INT");
    }

    #[test]
    fn nested_block_comments_and_unterminated_span() {
        let ok = lex("c.faro", "/* outer /* inner */ still */ 42");
        assert!(ok.diagnostics.is_empty());
        assert_eq!(ok.tokens[0].kind, IntLit);

        let bad = lex("c.faro", "let x = /* unclosed\nstill open");
        assert_eq!(bad.diagnostics.len(), 1);
        assert_eq!(bad.diagnostics[0].code, "E_LEX_UNTERMINATED_COMMENT");
        assert_eq!(bad.diagnostics[0].span.start, 8);
    }

    #[test]
    fn detects_rust_lifetime_and_double_colon_tokens() {
        let out = lex("r.faro", "fn f<'a>(x: &'a u8) { Vec::new() }");
        assert!(out
            .tokens
            .iter()
            .any(|t| t.kind == Lifetime && t.lexeme == "'a"));
        assert!(out.tokens.iter().any(|t| t.kind == ColonColon));
    }

    #[test]
    fn lexes_utf8_and_escaped_chars_strings_and_unexpected_utf8() {
        let out = lex("u.faro", "'a' '\\n' 'λ' \"hi \\\"world\\\"\" 0b1010 0o755");
        assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
        let kinds: Vec<_> = out.tokens.iter().map(|t| t.kind).collect();
        assert_eq!(
            kinds,
            vec![CharLit, CharLit, CharLit, StringLit, IntLit, IntLit, Eof]
        );
        assert_eq!(out.tokens[2].lexeme, "'λ'");

        let bad = lex("bad.faro", "\"unterminated\n§");
        assert_eq!(bad.diagnostics.len(), 2);
        assert_eq!(bad.diagnostics[0].code, "E_LEX_UNTERMINATED_STRING");
        assert_eq!(bad.diagnostics[1].code, "E_LEX_UNEXPECTED_CHAR");
    }

    #[test]
    fn suppresses_virtual_semi_inside_parens_and_before_dot_or_explicit_semi() {
        let out = lex(
            "p.faro",
            "call(\n  a,\n  b\n)\nobj\n  .method()\nx = 1\n;\n",
        );
        assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
        let virtual_semis: Vec<_> = out
            .tokens
            .iter()
            .filter(|t| t.kind == Semi && t.is_virtual_semi)
            .collect();
        // Only after `)` and after `obj.method()`, NOT inside `call(...)`, NOT before `.method`, NOT before explicit `;`
        assert_eq!(virtual_semis.len(), 2);
    }

    #[test]
    fn handles_multibyte_unexpected_utf8_chars_without_panicking() {
        let out = lex("utf8.faro", "中 € 😀");
        assert_eq!(out.diagnostics.len(), 3);
        assert!(out
            .diagnostics
            .iter()
            .all(|d| d.code == "E_LEX_UNEXPECTED_CHAR"));
        assert_eq!(out.diagnostics[0].span, Span::new("utf8.faro", 0, 3));
        assert_eq!(out.diagnostics[1].span, Span::new("utf8.faro", 4, 7));
        assert_eq!(out.diagnostics[2].span, Span::new("utf8.faro", 8, 12));
        assert_eq!(out.tokens.len(), 1);
        assert_eq!(out.tokens[0].kind, Eof);
    }

    #[test]
    fn rejects_raw_newline_inside_char_escape() {
        let out = lex("nl_char.faro", "'\\\n'");
        assert!(
            !out.tokens.iter().any(|t| t.kind == CharLit),
            "expected no CharLit for escaped raw newline, got {:?}",
            out.tokens
        );
        assert!(!out.diagnostics.is_empty());
    }
}

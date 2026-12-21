use faro_diag::Diagnostic;
use faro_syntax::token::{Token, TokenKind};

/// Configuration options for the canonical Faro source formatter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormatOptions {
    pub indent_width: usize,
}

impl Default for FormatOptions {
    fn default() -> Self {
        Self { indent_width: 4 }
    }
}

/// Output produced by [`format_source`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormatResult {
    pub formatted: String,
    pub changed: bool,
}

/// Format a Faro source file canonically while preserving every comment verbatim.
///
/// Refuses to format inputs with lex or parse diagnostics, returning them in `Err`.
pub fn format_source(
    file_name: &str,
    source: &str,
    opts: &FormatOptions,
) -> Result<FormatResult, Vec<Diagnostic>> {
    let parsed = faro_syntax::parse_file(file_name, source);
    if !parsed.diagnostics.is_empty() {
        return Err(parsed.diagnostics);
    }

    let lexed = faro_syntax::lexer::lex(file_name, source);
    if !lexed.diagnostics.is_empty() {
        return Err(lexed.diagnostics);
    }

    let real_tokens: Vec<Token> = lexed
        .tokens
        .into_iter()
        .filter(|t| !t.is_virtual_semi && t.kind != TokenKind::Eof)
        .collect();

    let raw_stream = build_raw_stream(source, &real_tokens);
    let tagged_tokens = classify_tokens(&real_tokens, &raw_stream);
    let lines = group_into_lines(raw_stream, tagged_tokens);
    let formatted = render_lines(&lines, opts);
    let changed = formatted != source;

    Ok(FormatResult { formatted, changed })
}

/// Check whether `source` is already canonically formatted under `opts`.
pub fn check_formatted(
    file_name: &str,
    source: &str,
    opts: &FormatOptions,
) -> Result<bool, Vec<Diagnostic>> {
    format_source(file_name, source, opts).map(|res| !res.changed)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TokenRole {
    Normal,
    GenericLt,
    GenericGt,
    GenericShr,
    ClosureOpen,
    ClosureClose,
    ClosureEmpty,
    BinaryPipe,
    LogicalOr,
    UnaryBang,
    BinaryBang,
    UnaryMinus,
    BinaryMinus,
}

#[derive(Debug, Clone)]
struct FmtToken {
    kind: TokenKind,
    lexeme: String,
    role: TokenRole,
}

#[derive(Debug, Clone)]
enum RawItem {
    Token(usize), // index into real_tokens
    LineComment(String),
    BlockComment(String),
    Newline,
}

#[derive(Debug, Clone)]
enum LineItem {
    Token(FmtToken),
    LineComment(String),
    BlockComment(String),
}

#[derive(Debug, Clone)]
struct SourceLine {
    blank_before: usize,
    items: Vec<LineItem>,
}

/// Scan `source` gaps between real tokens to interleave verbatim comments and newlines.
fn build_raw_stream(source: &str, real_tokens: &[Token]) -> Vec<RawItem> {
    let mut items = Vec::new();
    let mut cursor = 0usize;

    for (idx, tok) in real_tokens.iter().enumerate() {
        scan_trivia_gap(source, cursor, tok.span.start, &mut items);
        items.push(RawItem::Token(idx));
        cursor = tok.span.end;
    }
    scan_trivia_gap(source, cursor, source.len(), &mut items);

    items
}

fn scan_trivia_gap(source: &str, start: usize, end: usize, out: &mut Vec<RawItem>) {
    let bytes = source.as_bytes();
    let mut i = start;
    while i < end {
        match bytes[i] {
            b' ' | b'\t' | b'\r' => {
                i += 1;
            }
            b'\n' => {
                out.push(RawItem::Newline);
                i += 1;
            }
            b'/' if i + 1 < end && bytes[i + 1] == b'/' => {
                let c_start = i;
                i += 2;
                while i < end && bytes[i] != b'\n' {
                    i += 1;
                }
                let mut c_end = i;
                if c_end > c_start && bytes[c_end - 1] == b'\r' {
                    c_end -= 1;
                }
                out.push(RawItem::LineComment(source[c_start..c_end].to_string()));
            }
            b'/' if i + 1 < end && bytes[i + 1] == b'*' => {
                let c_start = i;
                i += 2;
                let mut depth = 1usize;
                while i < end && depth > 0 {
                    if i + 1 < end && bytes[i] == b'/' && bytes[i + 1] == b'*' {
                        depth += 1;
                        i += 2;
                    } else if i + 1 < end && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                        depth -= 1;
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
                out.push(RawItem::BlockComment(source[c_start..i].to_string()));
            }
            _ => {
                i += 1;
            }
        }
    }
}

/// Check whether a token at `idx` was preceded by a newline outside comments/parens
/// in statement context (i.e. where a virtual semicolon was active).
fn token_newline_preceded(raw_stream: &[RawItem]) -> Vec<bool> {
    let mut result = Vec::new();
    let mut saw_newline = false;
    for item in raw_stream {
        match item {
            RawItem::Newline => saw_newline = true,
            RawItem::LineComment(_) | RawItem::BlockComment(_) => {}
            RawItem::Token(_) => {
                result.push(saw_newline);
                saw_newline = false;
            }
        }
    }
    result
}

/// Classify context-sensitive tokens (`<`, `>`, `>>`, `|`, `||`, `!`, `-`).
fn classify_tokens(tokens: &[Token], raw_stream: &[RawItem]) -> Vec<FmtToken> {
    let newline_before = token_newline_preceded(raw_stream);
    let mut roles = vec![TokenRole::Normal; tokens.len()];

    // Pass 1: Track generic angle brackets `<...>` alongside paren/bracket nesting.
    let mut generic_stack: Vec<(usize, usize)> = Vec::new();
    let mut paren_depth = 0usize;
    let mut bracket_depth = 0usize;

    for (i, tok) in tokens.iter().enumerate() {
        match tok.kind {
            TokenKind::LParen => paren_depth += 1,
            TokenKind::RParen => paren_depth = paren_depth.saturating_sub(1),
            TokenKind::LBracket => bracket_depth += 1,
            TokenKind::RBracket => bracket_depth = bracket_depth.saturating_sub(1),
            TokenKind::Lt => {
                if is_generic_open(tokens, i) {
                    roles[i] = TokenRole::GenericLt;
                    generic_stack.push((paren_depth, bracket_depth));
                }
            }
            TokenKind::Gt => {
                if generic_stack.last() == Some(&(paren_depth, bracket_depth)) {
                    generic_stack.pop();
                    roles[i] = TokenRole::GenericGt;
                }
            }
            TokenKind::Shr
                if generic_stack.len() >= 2
                    && generic_stack[generic_stack.len() - 1] == (paren_depth, bracket_depth)
                    && generic_stack[generic_stack.len() - 2] == (paren_depth, bracket_depth) =>
            {
                generic_stack.pop();
                generic_stack.pop();
                roles[i] = TokenRole::GenericShr;
            }
            _ => {}
        }
    }

    // Pass 2: Classify closures `|...|`/`||`, unary/binary `!`, and unary/binary `-`.
    let mut delim_stack: Vec<TokenKind> = Vec::new();
    let mut in_closure_params = false;

    for (i, tok) in tokens.iter().enumerate() {
        match tok.kind {
            TokenKind::Pipe => {
                if in_closure_params {
                    roles[i] = TokenRole::ClosureClose;
                    in_closure_params = false;
                } else if prev_starts_closure(tokens, i, newline_before[i], &delim_stack) {
                    roles[i] = TokenRole::ClosureOpen;
                    in_closure_params = true;
                } else {
                    roles[i] = TokenRole::BinaryPipe;
                }
            }
            TokenKind::PipePipe => {
                if prev_starts_closure(tokens, i, newline_before[i], &delim_stack) {
                    roles[i] = TokenRole::ClosureEmpty;
                } else {
                    roles[i] = TokenRole::LogicalOr;
                }
            }
            TokenKind::Bang => {
                roles[i] = if is_binary_bang(tokens, &roles, i) {
                    TokenRole::BinaryBang
                } else {
                    TokenRole::UnaryBang
                };
            }
            TokenKind::Minus => {
                roles[i] = if is_binary_minus(tokens, &roles, i) {
                    TokenRole::BinaryMinus
                } else {
                    TokenRole::UnaryMinus
                };
            }
            _ => {}
        }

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
    }

    tokens
        .iter()
        .enumerate()
        .map(|(i, tok)| FmtToken {
            kind: tok.kind,
            lexeme: tok.lexeme.clone(),
            role: roles[i],
        })
        .collect()
}

fn is_generic_open(tokens: &[Token], idx: usize) -> bool {
    if idx == 0 {
        return false;
    }
    let prev = &tokens[idx - 1];

    // `impl<T>`
    if prev.kind == TokenKind::KwImpl {
        return true;
    }

    // `fn foo<T>`, `struct Foo<T>`, `enum Foo<T>`, `trait Foo<T>`, `type Foo<T>`, `cap Foo<T>`
    if idx >= 2 && prev.kind == TokenKind::Ident {
        let prev2 = tokens[idx - 2].kind;
        if matches!(
            prev2,
            TokenKind::KwFn
                | TokenKind::KwStruct
                | TokenKind::KwEnum
                | TokenKind::KwTrait
                | TokenKind::KwType
                | TokenKind::KwCap
        ) {
            return true;
        }
    }

    // Uppercase type identifier followed by balanced type args: `Vec<T>`, `Option<Slice<u8>>`, etc.
    if prev.kind == TokenKind::Ident && prev.lexeme.starts_with(|c: char| c.is_ascii_uppercase()) {
        return is_balanced_type_args(tokens, idx);
    }

    false
}

fn is_balanced_type_args(tokens: &[Token], open_idx: usize) -> bool {
    let mut angle = 1usize;
    let mut paren = 0usize;
    let mut bracket = 0usize;
    let mut j = open_idx + 1;

    while j < tokens.len() {
        let k = tokens[j].kind;
        if paren == 0 && bracket == 0 {
            match k {
                TokenKind::Lt => angle += 1,
                TokenKind::Gt => {
                    angle -= 1;
                    if angle == 0 {
                        return true;
                    }
                }
                TokenKind::Shr => {
                    if angle <= 2 {
                        return true;
                    }
                    angle -= 2;
                }
                TokenKind::LParen => paren += 1,
                TokenKind::LBracket => bracket += 1,
                TokenKind::Ident
                | TokenKind::Dot
                | TokenKind::Comma
                | TokenKind::KwFn
                | TokenKind::KwStatic
                | TokenKind::KwUses
                | TokenKind::KwInout
                | TokenKind::KwTake
                | TokenKind::Arrow
                | TokenKind::Bang
                | TokenKind::Pipe => {}
                _ => return false,
            }
        } else {
            match k {
                TokenKind::LParen => paren += 1,
                TokenKind::RParen => {
                    if paren == 0 {
                        return false;
                    }
                    paren -= 1;
                }
                TokenKind::LBracket => bracket += 1,
                TokenKind::RBracket => {
                    if bracket == 0 {
                        return false;
                    }
                    bracket -= 1;
                }
                _ => {}
            }
        }
        j += 1;
    }

    false
}

fn prev_starts_closure(
    tokens: &[Token],
    idx: usize,
    had_newline_before: bool,
    delim_stack: &[TokenKind],
) -> bool {
    if idx == 0 {
        return true;
    }
    let prev = tokens[idx - 1].kind;
    if matches!(
        prev,
        TokenKind::LParen
            | TokenKind::LBracket
            | TokenKind::LBrace
            | TokenKind::Comma
            | TokenKind::Colon
            | TokenKind::Semi
            | TokenKind::Eq
            | TokenKind::FatArrow
            | TokenKind::KwReturn
            | TokenKind::KwFail
    ) {
        return true;
    }
    let in_stmt_context =
        delim_stack.is_empty() || matches!(delim_stack.last(), Some(TokenKind::LBrace));
    had_newline_before && in_stmt_context && prev.can_end_stmt()
}

fn is_binary_bang(tokens: &[Token], roles: &[TokenRole], idx: usize) -> bool {
    if idx == 0 {
        return false;
    }
    if matches!(roles[idx - 1], TokenRole::GenericGt | TokenRole::GenericShr) {
        return true;
    }
    matches!(
        tokens[idx - 1].kind,
        TokenKind::Ident | TokenKind::KwSelf | TokenKind::RParen | TokenKind::RBracket
    )
}

fn is_binary_minus(tokens: &[Token], roles: &[TokenRole], idx: usize) -> bool {
    if idx == 0 {
        return false;
    }
    if matches!(
        roles[idx - 1],
        TokenRole::ClosureClose | TokenRole::ClosureEmpty
    ) {
        return false;
    }
    matches!(
        tokens[idx - 1].kind,
        TokenKind::Ident
            | TokenKind::IntLit
            | TokenKind::FloatLit
            | TokenKind::StringLit
            | TokenKind::CharLit
            | TokenKind::KwTrue
            | TokenKind::KwFalse
            | TokenKind::KwSelf
            | TokenKind::RParen
            | TokenKind::RBracket
            | TokenKind::Question
            | TokenKind::KwAwait
    )
}

fn group_into_lines(raw_stream: Vec<RawItem>, tokens: Vec<FmtToken>) -> Vec<SourceLine> {
    let mut lines: Vec<SourceLine> = Vec::new();
    let mut cur_items: Vec<LineItem> = Vec::new();
    let mut pending_newlines = 0usize;
    let mut seen_any_content = false;
    let mut blank_before_cur = 0usize;

    for raw in raw_stream {
        match raw {
            RawItem::Newline => {
                if !cur_items.is_empty() {
                    lines.push(SourceLine {
                        blank_before: blank_before_cur,
                        items: std::mem::take(&mut cur_items),
                    });
                    pending_newlines = 1;
                    blank_before_cur = 0;
                } else {
                    pending_newlines += 1;
                }
            }
            RawItem::Token(idx) => {
                if cur_items.is_empty() {
                    blank_before_cur = if seen_any_content && pending_newlines >= 2 {
                        1
                    } else {
                        0
                    };
                    seen_any_content = true;
                    pending_newlines = 0;
                }
                cur_items.push(LineItem::Token(tokens[idx].clone()));
            }
            RawItem::LineComment(text) => {
                if cur_items.is_empty() {
                    blank_before_cur = if seen_any_content && pending_newlines >= 2 {
                        1
                    } else {
                        0
                    };
                    seen_any_content = true;
                    pending_newlines = 0;
                }
                cur_items.push(LineItem::LineComment(text));
            }
            RawItem::BlockComment(text) => {
                if cur_items.is_empty() {
                    blank_before_cur = if seen_any_content && pending_newlines >= 2 {
                        1
                    } else {
                        0
                    };
                    seen_any_content = true;
                    pending_newlines = 0;
                }
                cur_items.push(LineItem::BlockComment(text));
            }
        }
    }

    if !cur_items.is_empty() {
        lines.push(SourceLine {
            blank_before: blank_before_cur,
            items: cur_items,
        });
    }

    lines
}

#[derive(Debug, Clone, Copy)]
struct OpenDelim {
    kind: TokenKind,
    added_indent: bool,
    is_use_group: bool,
}

fn is_closing_delim(kind: TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace
    )
}

fn matching_open(close: TokenKind) -> TokenKind {
    match close {
        TokenKind::RParen => TokenKind::LParen,
        TokenKind::RBracket => TokenKind::LBracket,
        TokenKind::RBrace => TokenKind::LBrace,
        _ => close,
    }
}

fn render_lines(lines: &[SourceLine], opts: &FormatOptions) -> String {
    if lines.is_empty() {
        return String::new();
    }

    let mut out = String::new();
    let mut delim_stack: Vec<OpenDelim> = Vec::new();
    let mut indent_depth: usize = 0;
    let mut while_header_depth: Option<usize> = None;

    for (line_idx, line) in lines.iter().enumerate() {
        if line_idx > 0 && line.blank_before > 0 {
            out.push('\n');
        }

        // Count consecutive leading closing delimiters on this line so we dedent before emitting.
        let mut leading_closes = 0usize;
        for item in &line.items {
            match item {
                LineItem::Token(tok) if is_closing_delim(tok.kind) => {
                    leading_closes += 1;
                }
                _ => break,
            }
        }

        // Pop leading closers that match open delimiters from prior lines.
        let mut pop_sim = delim_stack.clone();
        let mut line_indent = indent_depth;
        for item in line.items.iter().take(leading_closes) {
            if let LineItem::Token(tok) = item {
                let expected = matching_open(tok.kind);
                if let Some(top) = pop_sim.last().copied() {
                    if top.kind == expected {
                        pop_sim.pop();
                        if top.added_indent {
                            line_indent = line_indent.saturating_sub(1);
                        }
                    }
                }
            }
        }

        // Indent loop invariant/decreases clauses attached to a `while` header before its `{`.
        if let Some(LineItem::Token(first_tok)) = line.items.first() {
            if matches!(
                first_tok.kind,
                TokenKind::KwInvariant | TokenKind::KwDecreases
            ) && while_header_depth == Some(pop_sim.len())
            {
                line_indent += 1;
            }
        }

        for _ in 0..(line_indent * opts.indent_width) {
            out.push(' ');
        }

        let mut line_open_start = delim_stack.len();
        let mut prev_item: Option<&LineItem> = None;
        let mut prev_tok_for_use: Option<TokenKind> = None;

        for item in &line.items {
            if let Some(prev) = prev_item {
                let top_is_use_group = delim_stack.last().is_some_and(|d| d.is_use_group);
                if needs_space_between(prev, item, top_is_use_group) {
                    out.push(' ');
                }
            }

            match item {
                LineItem::Token(tok) => {
                    out.push_str(&tok.lexeme);
                    match tok.kind {
                        TokenKind::KwWhile => {
                            while_header_depth = Some(delim_stack.len());
                        }
                        TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => {
                            if tok.kind == TokenKind::LBrace
                                && while_header_depth == Some(delim_stack.len())
                            {
                                while_header_depth = None;
                            }
                            let is_use_group = tok.kind == TokenKind::LBrace
                                && prev_tok_for_use == Some(TokenKind::Dot);
                            delim_stack.push(OpenDelim {
                                kind: tok.kind,
                                added_indent: false,
                                is_use_group,
                            });
                        }
                        TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                            let expected = matching_open(tok.kind);
                            if let Some(top) = delim_stack.last().copied() {
                                if top.kind == expected {
                                    delim_stack.pop();
                                    line_open_start = line_open_start.min(delim_stack.len());
                                    if top.added_indent {
                                        indent_depth = indent_depth.saturating_sub(1);
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                    prev_tok_for_use = Some(tok.kind);
                }
                LineItem::LineComment(text) => {
                    out.push_str(text);
                }
                LineItem::BlockComment(text) => {
                    out.push_str(text);
                }
            }

            prev_item = Some(item);
        }

        // If any delimiter opened on this line remains unclosed at end of line,
        // add exactly one indent level (attached to the outermost unclosed opener on this line).
        if delim_stack.len() > line_open_start
            && !delim_stack[line_open_start..]
                .iter()
                .any(|d| d.added_indent)
        {
            delim_stack[line_open_start].added_indent = true;
            indent_depth += 1;
        }

        out.push('\n');
    }

    out
}

fn needs_space_between(prev: &LineItem, cur: &LineItem, inside_use_group: bool) -> bool {
    match (prev, cur) {
        (_, LineItem::LineComment(_)) => true,
        (LineItem::LineComment(_), _) => false,
        (LineItem::BlockComment(_), LineItem::BlockComment(_)) => true,
        (LineItem::Token(pt), LineItem::BlockComment(_)) => {
            !no_space_after_token(pt, inside_use_group)
        }
        (LineItem::BlockComment(_), LineItem::Token(ct)) => {
            !no_space_before_token(ct, inside_use_group)
        }
        (LineItem::Token(pt), LineItem::Token(ct)) => needs_space_tokens(pt, ct, inside_use_group),
    }
}

fn no_space_after_token(tok: &FmtToken, inside_use_group: bool) -> bool {
    if tok.kind == TokenKind::LBrace && inside_use_group {
        return true;
    }
    if matches!(
        tok.role,
        TokenRole::GenericLt
            | TokenRole::ClosureOpen
            | TokenRole::UnaryBang
            | TokenRole::UnaryMinus
    ) {
        return true;
    }
    matches!(
        tok.kind,
        TokenKind::At
            | TokenKind::Dot
            | TokenKind::DotDot
            | TokenKind::LParen
            | TokenKind::LBracket
    )
}

fn no_space_before_token(tok: &FmtToken, inside_use_group: bool) -> bool {
    if tok.kind == TokenKind::RBrace && inside_use_group {
        return true;
    }
    if matches!(
        tok.role,
        TokenRole::GenericLt
            | TokenRole::GenericGt
            | TokenRole::GenericShr
            | TokenRole::ClosureClose
    ) {
        return true;
    }
    matches!(
        tok.kind,
        TokenKind::RParen
            | TokenKind::RBracket
            | TokenKind::Comma
            | TokenKind::Colon
            | TokenKind::Semi
            | TokenKind::Dot
            | TokenKind::DotDot
            | TokenKind::Question
    )
}

fn needs_space_tokens(prev: &FmtToken, cur: &FmtToken, inside_use_group: bool) -> bool {
    if no_space_after_token(prev, inside_use_group) || no_space_before_token(cur, inside_use_group)
    {
        return false;
    }

    // Empty block `{}` has no space inside.
    if prev.kind == TokenKind::LBrace && cur.kind == TokenKind::RBrace {
        return false;
    }

    // Tight `(` after call targets, function types, generics, postfix ops.
    if cur.kind == TokenKind::LParen {
        let tight_before_lparen = matches!(prev.role, TokenRole::GenericGt | TokenRole::GenericShr)
            || matches!(
                prev.kind,
                TokenKind::Ident
                    | TokenKind::KwFn
                    | TokenKind::RParen
                    | TokenKind::RBracket
                    | TokenKind::Question
            );
        return !tight_before_lparen;
    }

    // Tight `[` after index targets.
    if cur.kind == TokenKind::LBracket {
        let tight_before_lbracket = matches!(
            prev.kind,
            TokenKind::Ident
                | TokenKind::KwSelf
                | TokenKind::RParen
                | TokenKind::RBracket
                | TokenKind::Question
        );
        return !tight_before_lbracket;
    }

    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fmt(src: &str) -> String {
        format_source("test.faro", src, &FormatOptions::default())
            .expect("expected valid source")
            .formatted
    }

    #[test]
    fn empty_and_whitespace_only_format_to_empty() {
        for input in ["", "   ", "\n\n\t  \n"] {
            let res = format_source("empty.faro", input, &FormatOptions::default()).unwrap();
            assert_eq!(res.formatted, "");
            assert_eq!(res.changed, !input.is_empty());
        }
    }

    #[test]
    fn rejects_syntax_errors_without_formatting() {
        let bad = "fn broken(x: &u8) { Vec::new() }";
        let err = format_source("bad.faro", bad, &FormatOptions::default()).unwrap_err();
        assert!(!err.is_empty());
        assert!(check_formatted("bad.faro", bad, &FormatOptions::default()).is_err());
    }

    #[test]
    fn formats_functions_structs_enums_and_generics() {
        let messy = "\n\npub   enum   Result < T , E > { Ok(T) , Err(E) }\n\n\n\
pub   struct   Box < T > {\n  pub  val :  Option < Slice < u8 > > ,\n}\n\
pub   fn   wrap < T , U , cap  C > ( xs : Slice < T > , f : fn ( T ) -> U   uses [ C ] ) -> Result < Option < Slice < u8 > > , ErrA > ! ErrB | ErrC   uses [ Alloc , C ] {\n\
let  mut  out : Vec < U > = Vec . new ( )\n\
if true{\nreturn out\n}else{\nreturn out\n}\n}\n\n";
        let expected = "\
pub enum Result<T, E> { Ok(T), Err(E) }

pub struct Box<T> {
    pub val: Option<Slice<u8>>,
}
pub fn wrap<T, U, cap C>(xs: Slice<T>, f: fn(T) -> U uses [C]) -> Result<Option<Slice<u8>>, ErrA> ! ErrB | ErrC uses [Alloc, C] {
    let mut out: Vec<U> = Vec.new()
    if true {
        return out
    } else {
        return out
    }
}
";
        let out = fmt(messy);
        assert_eq!(out, expected);
        assert_eq!(fmt(&out), out);
        assert!(check_formatted("test.faro", &out, &FormatOptions::default()).unwrap());
    }

    #[test]
    fn distinguishes_generics_from_comparisons_and_shifts() {
        let src = "fn cmp(a:u64,b:u64,MAX:u64)->bool{\n\
let x=a<b&&b>0\n\
let y=(a<<2)>>1\n\
let z=MAX<a&&a>1\n\
return x&&y>0&&z\n}\n";
        let expected = "fn cmp(a: u64, b: u64, MAX: u64) -> bool {
    let x = a < b && b > 0
    let y = (a << 2) >> 1
    let z = MAX < a && a > 1
    return x && y > 0 && z
}
";
        let out = fmt(src);
        assert_eq!(out, expected);
        assert_eq!(fmt(&out), out);
    }

    #[test]
    fn distinguishes_closures_from_bitwise_and_error_unions() {
        let src = "fn demo(xs:Slice<u64>)->u64 ! ErrA|ErrB{\n\
let flags=0x01|0x02\n\
let ok=a||b\n\
s.spawn(||work())\n\
let f=|a,b|a+b\n\
let g=|inout x|{x=x+1}\n\
return ui.button(label:\"+\",on_click:||Ui.update(c,|v|v+1))\n}\n";
        let expected = "fn demo(xs: Slice<u64>) -> u64 ! ErrA | ErrB {
    let flags = 0x01 | 0x02
    let ok = a || b
    s.spawn(|| work())
    let f = |a, b| a + b
    let g = |inout x| { x = x + 1 }
    return ui.button(label: \"+\", on_click: || Ui.update(c, |v| v + 1))
}
";
        let out = fmt(src);
        assert_eq!(out, expected);
        assert_eq!(fmt(&out), out);
    }

    #[test]
    fn distinguishes_unary_and_binary_bang_and_minus() {
        let src = "fn ops(flag:bool,x:i64)->i64 ! MyErr\n\
contract{\n\
require !flag\n\
ensure result==x-1\n\
}{\n\
let a=-1\n\
let b=-x\n\
let c=x- -1\n\
let d=|v|!v\n\
let e=||-5\n\
if !flag&&x>0{return a-b}\n\
return c\n}\n";
        let expected = "fn ops(flag: bool, x: i64) -> i64 ! MyErr
contract {
    require !flag
    ensure result == x - 1
} {
    let a = -1
    let b = -x
    let c = x - -1
    let d = |v| !v
    let e = || -5
    if !flag && x > 0 { return a - b }
    return c
}
";
        let out = fmt(src);
        assert_eq!(out, expected);
        assert_eq!(fmt(&out), out);
    }

    #[test]
    fn formats_ranges_attributes_use_groups_and_contracts() {
        let src = "use std . collections . { Vec , Map }\n\
@ repr ( C )\n\
pub struct Regs {\n\
pub val : [ u8 ; 4 ] ,\n\
}\n\
@ export ( \"C\" )\n\
pub fn find(xs:Slice<u32>,key:u32)->Option<usize>{\n\
let mut i:usize=0\n\
while i<xs.len()\n\
invariant i<=xs.len()\n\
invariant forall(0..i,|j|xs[j]!=key)\n\
decreases xs.len()-i\n\
{\n\
if xs[i]==key{return Some(i)}\n\
i=i+1\n\
}\n\
while true{}\n\
return None\n}\n";
        let expected = "use std.collections.{Vec, Map}
@repr(C)
pub struct Regs {
    pub val: [u8; 4],
}
@export(\"C\")
pub fn find(xs: Slice<u32>, key: u32) -> Option<usize> {
    let mut i: usize = 0
    while i < xs.len()
        invariant i <= xs.len()
        invariant forall(0..i, |j| xs[j] != key)
        decreases xs.len() - i
    {
        if xs[i] == key { return Some(i) }
        i = i + 1
    }
    while true {}
    return None
}
";
        let out = fmt(src);
        assert_eq!(out, expected);
        assert_eq!(fmt(&out), out);
    }

    #[test]
    fn preserves_line_doc_and_nested_block_comments_verbatim() {
        let src = "/// Doc comment with   exact spacing\n\
fn commented() {\n\
// standalone comment\n\
let x=1   // inline trailing comment\n\
/* outer /* nested */ comment */\n\
let y=/* inline */ 2\n\n\n\n\
let z=3\n\
}\n";
        let expected = "/// Doc comment with   exact spacing
fn commented() {
    // standalone comment
    let x = 1 // inline trailing comment
    /* outer /* nested */ comment */
    let y = /* inline */ 2

    let z = 3
}
";
        let out = fmt(src);
        assert_eq!(out, expected);
        assert_eq!(fmt(&out), out);
    }

    #[test]
    fn formats_multiline_nested_calls_and_arrays_cleanly() {
        let src = "fn ui_test() -> View {\n\
return ui.vstack(gap:12,children:[\n\
ui.text(label),\n\
ui.button(\n\
label:\"+\",\n\
on_click:||Ui.update(q,|v|v+1),\n\
),\n\
])\n}\n";
        let expected = "fn ui_test() -> View {
    return ui.vstack(gap: 12, children: [
        ui.text(label),
        ui.button(
            label: \"+\",
            on_click: || Ui.update(q, |v| v + 1),
        ),
    ])
}
";
        let out = fmt(src);
        assert_eq!(out, expected);
        assert_eq!(fmt(&out), out);
    }
}

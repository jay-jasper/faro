# Faro SP1 Plan 2: Rust Workspace, Fault-Tolerant LL(1) Parser, Rustism Diagnostics & `faro check --json` Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build the zero-external-dependency Rust compiler frontend foundation (`faro-diag`, `faro-syntax`, `faro-cli`) implementing Faro v0.2's formal lexer, fault-tolerant LL(1) recursive-descent parser, typed span-annotated AST, `E_RUSTISM_*` false-friend diagnostics with speculative patch verification, `faro check --json`, and `faro spec --ai`.

**Architecture:** Three focused Cargo workspace crates with pure, immutable pass boundaries designed so Plan 3 (`faro-hir`/`faro-types`), Plan 4 (`faro-check`), and SP2 (Salsa incremental queries) plug in without rewriting the frontend:
- `faro-diag`: spans, diagnostics, verified patches, and a deterministic §10.3 JSON serializer.
- `faro-syntax`: `lexer_spec.md`-compliant lexer (exact byte spans, nested block comments, strict radix integer literals, delimiter-stack virtual `SEMI`), `faro.ebnf`-aligned LL(1) parser with `>>` splitting and error recovery, complete typed AST, `E_RUSTISM_*` false-friend detectors, and in-memory speculative syntax-patch verification.
- `faro-cli`: the `faro` binary exposing `faro check [--json] <paths>...` and `faro spec --ai` (embedding `spec/ai-primer.md`).

**Tech Stack:** Rust (`rustc 1.100+`, edition `2021`, **zero third-party crates** — stdlib only for offline builds and sub-second incremental tests).

## Global Constraints

- Exact reserved keyword count: **41** (`mod`, `pub`, `use`, `fn`, `struct`, `enum`, `trait`, `impl`, `type`, `const`, `static`, `extern`, `cap`, `let`, `mut`, `self`, `inout`, `take`, `unique`, `view`, `unsafe`, `if`, `else`, `match`, `for`, `in`, `while`, `return`, `break`, `continue`, `fail`, `await`, `uses`, `with`, `contract`, `require`, `ensure`, `onfail`, `invariant`, `decreases`, `comptime`). Boolean literals `true`/`false` are not keywords.
- Lexical rules must match `spec/grammar/lexer_spec.md` verbatim, plus strict radix integer literals (`0x`/`0b`/`0o` require at least one valid radix digit — reject `0x_`), and `CONTINUATION_TOKENS` includes `'uses'`.
- Grammar must match `spec/grammar/faro.ebnf` verbatim: no `async` keyword, no brace struct literals, no explicit generic arguments in expressions, no macros, no operator overloading, no call-site `take`, `non_fn_type` in `ret_type` and `impl_for_opt`, `fn_param_type` with `ParamMode` in `fn_type`, nested generic `>>` splitting.
- `faro check --json` output schema must match `docs/superpowers/specs/2026-12-08-faro-language-design.md` §10.3: top-level `{ "ok", "elapsed_ms", "diagnostics": [{ "code", "severity", "span": { "file", "start", "end" }, "message", "context", "verified_patches": [{ "title", "verified", "blocked_by"?, "edits": [{ "file", "start", "end", "replacement" }] }] }] }`.
- Every file in `spec/examples/valid/*.faro`, `spec/std/phase0a_prelude.faro`, and every ```` ```faro ```` block in `spec/ai-primer.md` must parse with **0 diagnostics**.
- Every file in `spec/examples/invalid/*.faro` must produce a dedicated `E_RUSTISM_*` diagnostic with `verified_patches` checked by speculative re-parsing.
- Single-file `faro check --json` latency target: **< 50ms**.
- Zero third-party crates in `Cargo.toml` (stdlib only).

---

## File Structure

```text
.gitignore                                     # Modify: ignore /target/
Cargo.toml                                     # Create: Cargo workspace root
crates/
  faro-diag/
    Cargo.toml                                 # Create: diagnostics & §10.3 JSON crate
    src/
      lib.rs                                   # Create: Span, Severity, PatchEdit, VerifiedPatch, JsonValue, Diagnostic, CheckReport, to_json()
  faro-syntax/
    Cargo.toml                                 # Create: lexer, AST, LL(1) parser & Rustism diagnostics crate
    src/
      lib.rs                                   # Create: ParseResult, parse_file(), verify_syntax_patches()
      token.rs                                 # Create: TokenKind (41 keywords + operators + Rustism tokens), Token
      lexer.rs                                 # Create: Lexer (nested comments, strict radix ints, delimiter-stack SEMI)
      ast.rs                                   # Create: Complete span-annotated typed AST for Faro v0.2
      parser.rs                                # Create: Fault-tolerant LL(1) recursive-descent parser + Rustism hooks
      rustisms.rs                              # Create: E_RUSTISM_* constructors & in-memory speculative patch verifier
    tests/
      corpus_tests.rs                          # Create: Integration tests over spec/examples/{valid,invalid}, phase0a_prelude.faro, ai-primer.md
  faro-cli/
    Cargo.toml                                 # Create: `faro` binary crate
    src/
      main.rs                                  # Create: `faro check [--json] <paths>...`, `faro spec --ai`, `--help`, `--version`
    tests/
      cli_tests.rs                             # Create: End-to-end binary tests (JSON schema, exit codes, latency, `faro spec --ai`)
```

---

### Task 1: Cargo Workspace & `faro-diag` Structured JSON Diagnostics Crate

**Files:**
- Modify: `.gitignore`
- Create: `Cargo.toml`
- Create: `crates/faro-diag/Cargo.toml`
- Create: `crates/faro-diag/src/lib.rs`

**Interfaces:**
- Consumes: Rust stdlib only (`std::collections::BTreeMap`, `std::fmt`).
- Produces: Crate `faro_diag` exporting:
  - `Span { pub file: String, pub start: usize, pub end: usize }` + `Span::new`, `Span::merge`
  - `Severity { Error, Warning }`
  - `PatchEdit { pub file: String, pub start: usize, pub end: usize, pub replacement: String }`
  - `VerifiedPatch { pub title: String, pub verified: bool, pub blocked_by: Option<String>, pub edits: Vec<PatchEdit> }`
  - `JsonValue { Str(String), Int(i64), Bool(bool), List(Vec<JsonValue>), Null }`
  - `Diagnostic { pub code: String, pub severity: Severity, pub span: Span, pub message: String, pub context: BTreeMap<String, JsonValue>, pub verified_patches: Vec<VerifiedPatch> }`
  - `CheckReport { pub ok: bool, pub elapsed_ms: u64, pub diagnostics: Vec<Diagnostic> }`
  - `CheckReport::to_json(&self) -> String`
  - `escape_json_str(s: &str) -> String`

- [ ] **Step 1: Add `/target/` to `.gitignore` and create workspace `Cargo.toml` + `crates/faro-diag/Cargo.toml`**

Append `/target/` to `.gitignore`.

Create `Cargo.toml`:

```toml
[workspace]
resolver = "2"
members = [
    "crates/faro-diag",
]
```

Create `crates/faro-diag/Cargo.toml`:

```toml
[package]
name = "faro-diag"
version = "0.1.0"
edition = "2021"

[dependencies]
```

- [ ] **Step 2: Write failing unit tests in `crates/faro-diag/src/lib.rs` (minimal stub + tests)**

Create `crates/faro-diag/src/lib.rs`:

```rust
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub file: String,
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchEdit {
    pub file: String,
    pub start: usize,
    pub end: usize,
    pub replacement: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedPatch {
    pub title: String,
    pub verified: bool,
    pub blocked_by: Option<String>,
    pub edits: Vec<PatchEdit>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JsonValue {
    Str(String),
    Int(i64),
    Bool(bool),
    List(Vec<JsonValue>),
    Null,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub code: String,
    pub severity: Severity,
    pub span: Span,
    pub message: String,
    pub context: BTreeMap<String, JsonValue>,
    pub verified_patches: Vec<VerifiedPatch>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckReport {
    pub ok: bool,
    pub elapsed_ms: u64,
    pub diagnostics: Vec<Diagnostic>,
}

impl CheckReport {
    pub fn to_json(&self) -> String {
        todo!()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serializes_empty_ok_report() {
        let report = CheckReport {
            ok: true,
            elapsed_ms: 4,
            diagnostics: vec![],
        };
        assert_eq!(
            report.to_json(),
            r#"{"ok":true,"elapsed_ms":4,"diagnostics":[]}"#
        );
    }

    #[test]
    fn serializes_diagnostic_matching_spec_10_3_schema() {
        let mut ctx = BTreeMap::new();
        ctx.insert("fn".into(), JsonValue::Str("console_log".into()));
        ctx.insert(
            "declared_caps".into(),
            JsonValue::List(vec![JsonValue::Str("Uart".into())]),
        );

        let diag = Diagnostic {
            code: "E_CAP_MISSING".into(),
            severity: Severity::Error,
            span: Span {
                file: "kernel/console.faro".into(),
                start: 214,
                end: 251,
            },
            message: "Call requires \"Alloc\"\nline2".into(),
            context: ctx,
            verified_patches: vec![
                VerifiedPatch {
                    title: "Fix A".into(),
                    verified: true,
                    blocked_by: None,
                    edits: vec![PatchEdit {
                        file: "kernel/console.faro".into(),
                        start: 214,
                        end: 251,
                        replacement: "ok()".into(),
                    }],
                },
                VerifiedPatch {
                    title: "Fix B".into(),
                    verified: false,
                    blocked_by: Some("E_CAP_MISSING at main.faro".into()),
                    edits: vec![],
                },
            ],
        };
        let report = CheckReport {
            ok: false,
            elapsed_ms: 12,
            diagnostics: vec![diag],
        };
        let json = report.to_json();
        assert!(json.contains(r#""ok":false"#));
        assert!(json.contains(r#""elapsed_ms":12"#));
        assert!(json.contains(r#""code":"E_CAP_MISSING""#));
        assert!(json.contains(r#""severity":"error""#));
        assert!(json.contains(r#""span":{"file":"kernel/console.faro","start":214,"end":251}"#));
        assert!(json.contains(r#""message":"Call requires \"Alloc\"\nline2""#));
        assert!(json.contains(r#""declared_caps":["Uart"]"#));
        assert!(json.contains(r#""verified":true,"edits":[{"#));
        assert!(!json.contains(r#""blocked_by":null"#));
        assert!(json.contains(r#""verified":false,"blocked_by":"E_CAP_MISSING at main.faro""#));
    }
}
```

- [ ] **Step 3: Run test to verify RED**

Run: `cargo test -p faro-diag`
Expected: FAIL with `not yet implemented`.

- [ ] **Step 4: Implement full `crates/faro-diag/src/lib.rs`**

Replace `crates/faro-diag/src/lib.rs` with:

```rust
use std::collections::BTreeMap;
use std::fmt::Write as _;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub file: String,
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub fn new(file: impl Into<String>, start: usize, end: usize) -> Self {
        Self {
            file: file.into(),
            start,
            end,
        }
    }

    pub fn merge(&self, other: &Span) -> Span {
        Span {
            file: self.file.clone(),
            start: self.start.min(other.start),
            end: self.end.max(other.end),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchEdit {
    pub file: String,
    pub start: usize,
    pub end: usize,
    pub replacement: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedPatch {
    pub title: String,
    pub verified: bool,
    pub blocked_by: Option<String>,
    pub edits: Vec<PatchEdit>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JsonValue {
    Str(String),
    Int(i64),
    Bool(bool),
    List(Vec<JsonValue>),
    Null,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub code: String,
    pub severity: Severity,
    pub span: Span,
    pub message: String,
    pub context: BTreeMap<String, JsonValue>,
    pub verified_patches: Vec<VerifiedPatch>,
}

impl Diagnostic {
    pub fn error(code: impl Into<String>, span: Span, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            severity: Severity::Error,
            span,
            message: message.into(),
            context: BTreeMap::new(),
            verified_patches: Vec::new(),
        }
    }

    pub fn with_context(mut self, key: impl Into<String>, value: JsonValue) -> Self {
        self.context.insert(key.into(), value);
        self
    }

    pub fn with_patch(mut self, patch: VerifiedPatch) -> Self {
        self.verified_patches.push(patch);
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckReport {
    pub ok: bool,
    pub elapsed_ms: u64,
    pub diagnostics: Vec<Diagnostic>,
}

pub fn escape_json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn write_json_value(out: &mut String, value: &JsonValue) {
    match value {
        JsonValue::Str(s) => out.push_str(&escape_json_str(s)),
        JsonValue::Int(n) => {
            let _ = write!(out, "{n}");
        }
        JsonValue::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        JsonValue::Null => out.push_str("null"),
        JsonValue::List(items) => {
            out.push('[');
            for (idx, item) in items.iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                write_json_value(out, item);
            }
            out.push(']');
        }
    }
}

fn write_patch_edit(out: &mut String, edit: &PatchEdit) {
    let _ = write!(
        out,
        r#"{{"file":{},"start":{},"end":{},"replacement":{}}}"#,
        escape_json_str(&edit.file),
        edit.start,
        edit.end,
        escape_json_str(&edit.replacement)
    );
}

fn write_verified_patch(out: &mut String, patch: &VerifiedPatch) {
    let _ = write!(
        out,
        r#"{{"title":{},"verified":{}"#,
        escape_json_str(&patch.title),
        if patch.verified { "true" } else { "false" }
    );
    if let Some(ref reason) = patch.blocked_by {
        let _ = write!(out, r#","blocked_by":{}"#, escape_json_str(reason));
    }
    out.push_str(r#","edits":["#);
    for (idx, edit) in patch.edits.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        write_patch_edit(out, edit);
    }
    out.push_str("]}");
}

fn write_diagnostic(out: &mut String, diag: &Diagnostic) {
    let _ = write!(
        out,
        r#"{{"code":{},"severity":{},"span":{{"file":{},"start":{},"end":{}}},"message":{},"context":{{"#,
        escape_json_str(&diag.code),
        escape_json_str(diag.severity.as_str()),
        escape_json_str(&diag.span.file),
        diag.span.start,
        diag.span.end,
        escape_json_str(&diag.message)
    );
    for (idx, (k, v)) in diag.context.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str(&escape_json_str(k));
        out.push(':');
        write_json_value(out, v);
    }
    out.push_str(r#"},"verified_patches":["#);
    for (idx, patch) in diag.verified_patches.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        write_verified_patch(out, patch);
    }
    out.push_str("]}");
}

impl CheckReport {
    pub fn to_json(&self) -> String {
        let mut out = String::new();
        let _ = write!(
            out,
            r#"{{"ok":{},"elapsed_ms":{},"diagnostics":["#,
            if self.ok { "true" } else { "false" },
            self.elapsed_ms
        );
        for (idx, diag) in self.diagnostics.iter().enumerate() {
            if idx > 0 {
                out.push(',');
            }
            write_diagnostic(&mut out, diag);
        }
        out.push_str("]}");
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serializes_empty_ok_report() {
        let report = CheckReport {
            ok: true,
            elapsed_ms: 4,
            diagnostics: vec![],
        };
        assert_eq!(
            report.to_json(),
            r#"{"ok":true,"elapsed_ms":4,"diagnostics":[]}"#
        );
    }

    #[test]
    fn serializes_diagnostic_matching_spec_10_3_schema() {
        let mut ctx = BTreeMap::new();
        ctx.insert("fn".into(), JsonValue::Str("console_log".into()));
        ctx.insert(
            "declared_caps".into(),
            JsonValue::List(vec![JsonValue::Str("Uart".into())]),
        );

        let diag = Diagnostic {
            code: "E_CAP_MISSING".into(),
            severity: Severity::Error,
            span: Span::new("kernel/console.faro", 214, 251),
            message: "Call requires \"Alloc\"\nline2".into(),
            context: ctx,
            verified_patches: vec![
                VerifiedPatch {
                    title: "Fix A".into(),
                    verified: true,
                    blocked_by: None,
                    edits: vec![PatchEdit {
                        file: "kernel/console.faro".into(),
                        start: 214,
                        end: 251,
                        replacement: "ok()".into(),
                    }],
                },
                VerifiedPatch {
                    title: "Fix B".into(),
                    verified: false,
                    blocked_by: Some("E_CAP_MISSING at main.faro".into()),
                    edits: vec![],
                },
            ],
        };
        let report = CheckReport {
            ok: false,
            elapsed_ms: 12,
            diagnostics: vec![diag],
        };
        let json = report.to_json();
        assert!(json.contains(r#""ok":false"#));
        assert!(json.contains(r#""elapsed_ms":12"#));
        assert!(json.contains(r#""code":"E_CAP_MISSING""#));
        assert!(json.contains(r#""severity":"error""#));
        assert!(json.contains(r#""span":{"file":"kernel/console.faro","start":214,"end":251}"#));
        assert!(json.contains(r#""message":"Call requires \"Alloc\"\nline2""#));
        assert!(json.contains(r#""declared_caps":["Uart"]"#));
        assert!(json.contains(r#""verified":true,"edits":[{"#));
        assert!(!json.contains(r#""blocked_by":null"#));
        assert!(json.contains(r#""verified":false,"blocked_by":"E_CAP_MISSING at main.faro""#));
    }

    #[test]
    fn escapes_control_characters_and_backslashes() {
        assert_eq!(escape_json_str("a\\b\t\r\x07"), r#""a\\b\t\r\u0007""#);
    }

    #[test]
    fn span_merge_combines_bounds() {
        let a = Span::new("a.faro", 10, 15);
        let b = Span::new("a.faro", 20, 30);
        assert_eq!(a.merge(&b), Span::new("a.faro", 10, 30));
    }
}
```

- [ ] **Step 5: Run tests to verify GREEN**

Run: `cargo test -p faro-diag`
Expected: `test result: ok. 4 passed; 0 failed`.

- [ ] **Step 6: Commit**

```bash
git add .gitignore Cargo.toml crates/faro-diag
git commit -m "feat(diag): add Cargo workspace and faro-diag §10.3 JSON crate"
```

---

### Task 2: `faro-syntax` Token Definitions & Formal Lexer (`token.rs`, `lexer.rs`)

**Files:**
- Modify: `Cargo.toml` (add `crates/faro-syntax` to workspace members)
- Create: `crates/faro-syntax/Cargo.toml`
- Create: `crates/faro-syntax/src/lib.rs`
- Create: `crates/faro-syntax/src/token.rs`
- Create: `crates/faro-syntax/src/lexer.rs`

**Interfaces:**
- Consumes: `faro_diag::{Diagnostic, Span, VerifiedPatch, PatchEdit}`
- Produces:
  - `faro_syntax::token::{Token, TokenKind, keyword_from_str}` (exact 41 keywords + `True`/`False`, literals, operators, `Semi`, `ColonColon`, `Lifetime`, `Eof`, `Error`)
  - `faro_syntax::lexer::{LexOutput, lex(file_name: &str, source: &str) -> LexOutput}` where `LexOutput { pub tokens: Vec<Token>, pub diagnostics: Vec<Diagnostic> }`

- [ ] **Step 1: Wire `crates/faro-syntax` into `Cargo.toml` and create `crates/faro-syntax/Cargo.toml`**

Update root `Cargo.toml`:

```toml
[workspace]
resolver = "2"
members = [
    "crates/faro-diag",
    "crates/faro-syntax",
]
```

Create `crates/faro-syntax/Cargo.toml`:

```toml
[package]
name = "faro-syntax"
version = "0.1.0"
edition = "2021"

[dependencies]
faro-diag = { path = "../faro-diag" }
```

- [ ] **Step 2: Create `crates/faro-syntax/src/token.rs` and `crates/faro-syntax/src/lib.rs`**

Create `crates/faro-syntax/src/token.rs`:

```rust
use faro_diag::Span;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TokenKind {
    // 41 Reserved Keywords
    KwMod,
    KwPub,
    KwUse,
    KwFn,
    KwStruct,
    KwEnum,
    KwTrait,
    KwImpl,
    KwType,
    KwConst,
    KwStatic,
    KwExtern,
    KwCap,
    KwLet,
    KwMut,
    KwSelf,
    KwInout,
    KwTake,
    KwUnique,
    KwView,
    KwUnsafe,
    KwIf,
    KwElse,
    KwMatch,
    KwFor,
    KwIn,
    KwWhile,
    KwReturn,
    KwBreak,
    KwContinue,
    KwFail,
    KwAwait,
    KwUses,
    KwWith,
    KwContract,
    KwRequire,
    KwEnsure,
    KwOnfail,
    KwInvariant,
    KwDecreases,
    KwComptime,

    // Boolean literals (not counted in 41 keywords)
    KwTrue,
    KwFalse,

    // Identifiers & Literals
    Ident,
    IntLit,
    FloatLit,
    StringLit,
    CharLit,

    // Delimiters & Separators
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Comma,
    Colon,
    Semi,
    Dot,
    DotDot,
    Arrow,
    FatArrow,
    At,
    Question,

    // Operators
    Eq,
    EqEq,
    BangEq,
    Lt,
    LtEq,
    Gt,
    GtEq,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Bang,
    Amp,
    AmpAmp,
    Pipe,
    PipePipe,
    Caret,
    Shl,
    Shr,

    // Rustism helper tokens (never valid Faro syntax; trigger E_RUSTISM_* in parser)
    ColonColon,
    Lifetime,

    Eof,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
    pub lexeme: String,
    pub is_virtual_semi: bool,
}

pub fn keyword_from_str(s: &str) -> Option<TokenKind> {
    use TokenKind::*;
    Some(match s {
        "mod" => KwMod,
        "pub" => KwPub,
        "use" => KwUse,
        "fn" => KwFn,
        "struct" => KwStruct,
        "enum" => KwEnum,
        "trait" => KwTrait,
        "impl" => KwImpl,
        "type" => KwType,
        "const" => KwConst,
        "static" => KwStatic,
        "extern" => KwExtern,
        "cap" => KwCap,
        "let" => KwLet,
        "mut" => KwMut,
        "self" => KwSelf,
        "inout" => KwInout,
        "take" => KwTake,
        "unique" => KwUnique,
        "view" => KwView,
        "unsafe" => KwUnsafe,
        "if" => KwIf,
        "else" => KwElse,
        "match" => KwMatch,
        "for" => KwFor,
        "in" => KwIn,
        "while" => KwWhile,
        "return" => KwReturn,
        "break" => KwBreak,
        "continue" => KwContinue,
        "fail" => KwFail,
        "await" => KwAwait,
        "uses" => KwUses,
        "with" => KwWith,
        "contract" => KwContract,
        "require" => KwRequire,
        "ensure" => KwEnsure,
        "onfail" => KwOnfail,
        "invariant" => KwInvariant,
        "decreases" => KwDecreases,
        "comptime" => KwComptime,
        "true" => KwTrue,
        "false" => KwFalse,
        _ => return None,
    })
}

impl TokenKind {
    pub fn can_end_stmt(self) -> bool {
        use TokenKind::*;
        matches!(
            self,
            Ident
                | IntLit
                | FloatLit
                | StringLit
                | CharLit
                | KwTrue
                | KwFalse
                | KwSelf
                | RParen
                | RBracket
                | RBrace
                | Question
                | KwBreak
                | KwContinue
                | KwReturn
                | KwAwait
                | Gt
        )
    }

    pub fn suppresses_virtual_semi(self) -> bool {
        use TokenKind::*;
        matches!(
            self,
            KwElse
                | KwContract
                | KwUses
                | KwInvariant
                | KwDecreases
                | LBrace
                | Dot
                | Semi
                | Eof
        )
    }
}
```

Create `crates/faro-syntax/src/lib.rs`:

```rust
pub mod lexer;
pub mod token;
```

- [ ] **Step 3: Write failing lexer tests in `crates/faro-syntax/src/lexer.rs` (stub + tests)**

Create `crates/faro-syntax/src/lexer.rs`:

```rust
use crate::token::{keyword_from_str, Token, TokenKind};
use faro_diag::{Diagnostic, Span};

#[derive(Debug, Clone)]
pub struct LexOutput {
    pub tokens: Vec<Token>,
    pub diagnostics: Vec<Diagnostic>,
}

pub fn lex(_file_name: &str, _source: &str) -> LexOutput {
    todo!()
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
        assert!(out.tokens.iter().any(|t| t.kind == Semi && t.is_virtual_semi));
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
        assert!(out.tokens.iter().any(|t| t.kind == Lifetime && t.lexeme == "'a"));
        assert!(out.tokens.iter().any(|t| t.kind == ColonColon));
    }
}
```

- [ ] **Step 4: Run test to verify RED**

Run: `cargo test -p faro-syntax`
Expected: FAIL with `not yet implemented`.

- [ ] **Step 5: Implement full `crates/faro-syntax/src/lexer.rs`**

Replace `crates/faro-syntax/src/lexer.rs` with:

```rust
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
                    if bytes[i] == b'\\' && i + 1 < n {
                        i += 2;
                    } else if bytes[i] == b'"' {
                        i += 1;
                        closed = true;
                        break;
                    } else {
                        i += 1;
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
                let char_end = if i + 2 < n && bytes[i + 1] == b'\\' && i + 3 < n && bytes[i + 3] == b'\'' {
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
                } else if i + 1 < n && (bytes[i + 1].is_ascii_alphabetic() || bytes[i + 1] == b'_') {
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
                if b == b'0' && i + 1 < n && matches!(bytes[i + 1], b'x' | b'X' | b'b' | b'B' | b'o' | b'O') {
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
                let two = if i + 1 < n { &source[i..i + 2] } else { "" };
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
                let in_stmt_context = delim_stack.is_empty()
                    || matches!(delim_stack.last(), Some(TokenKind::LBrace));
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
        assert!(out.tokens.iter().any(|t| t.kind == Semi && t.is_virtual_semi));
    }

    #[test]
    fn suppresses_semi_before_contract_uses_else_invariant_decreases_dot_lbrace() {
        let src = "pub fn f() -> u64\nuses [Alloc]\ncontract {\n require true\n}\n{\n if true { return 1 }\n else { return 2 }\n}\n";
        let out = lex("t.faro", src);
        assert!(out.diagnostics.is_empty());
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
        assert!(out.tokens.iter().any(|t| t.kind == Lifetime && t.lexeme == "'a"));
        assert!(out.tokens.iter().any(|t| t.kind == ColonColon));
    }
}
```

- [ ] **Step 6: Run tests to verify GREEN**

Run: `cargo test -p faro-syntax`
Expected: `test result: ok. 6 passed; 0 failed`.

- [ ] **Step 7: Commit**

```bash
git add Cargo.toml crates/faro-syntax
git commit -m "feat(syntax): add TokenKind and formal Faro v0.2 lexer"
```

---

### Task 3: Typed Span-Annotated AST (`crates/faro-syntax/src/ast.rs`)

**Files:**
- Create: `crates/faro-syntax/src/ast.rs`
- Modify: `crates/faro-syntax/src/lib.rs` (export `pub mod ast;`)

**Interfaces:**
- Consumes: `faro_diag::Span`
- Produces: Complete Faro v0.2 AST types in `faro_syntax::ast`:
  - `File`, `Attr`, `AttrArg`, `Item`, `ItemKind`, `FnDecl`, `FnSig`, `GenericParam`, `TypeBound`, `ParamMode`, `Param`, `RetType`, `Contract`, `ContractClause`, `StructMod`, `StructDecl`, `StructMember`, `FieldDecl`, `EnumDecl`, `EnumVariant`, `TraitDecl`, `ImplDecl`, `CapDecl`, `CapBody`, `TypeAliasDecl`, `ConstDecl`, `StaticDecl`, `ExternBlock`, `UseDecl`, `UseTree`, `ModDecl`, `TypePath`, `TypeExpr`, `FnParamType`, `Block`, `Stmt`, `StmtKind`, `LoopClause`, `WithBinding`, `Expr`, `ExprKind`, `UnaryOp`, `BinaryOp`, `CallArg`, `ClosureParam`, `MatchArm`, `ArmBody`, `Pattern`, `PatternKind`.

- [ ] **Step 1: Add `pub mod ast;` to `crates/faro-syntax/src/lib.rs` and write `crates/faro-syntax/src/ast.rs` with unit tests**

Update `crates/faro-syntax/src/lib.rs`:

```rust
pub mod ast;
pub mod lexer;
pub mod token;
```

Create `crates/faro-syntax/src/ast.rs`:

```rust
use faro_diag::Span;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct File {
    pub items: Vec<Item>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attr {
    pub name: String,
    pub args: Vec<AttrArg>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttrArg {
    Ident(String),
    Int(String),
    Float(String),
    Str(String),
    Char(String),
    Bool(bool),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub attrs: Vec<Attr>,
    pub is_pub: bool,
    pub kind: ItemKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ItemKind {
    Fn(FnDecl),
    Struct(StructDecl),
    Enum(EnumDecl),
    Trait(TraitDecl),
    Impl(ImplDecl),
    Cap(CapDecl),
    TypeAlias(TypeAliasDecl),
    Const(ConstDecl),
    Static(StaticDecl),
    Extern(ExternBlock),
    Use(UseDecl),
    Mod(ModDecl),
    Comptime(Block),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FnDecl {
    pub sig: FnSig,
    pub contract: Option<Contract>,
    pub body: Block,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FnSig {
    pub name: String,
    pub generics: Vec<GenericParam>,
    pub params: Vec<Param>,
    pub ret: Option<RetType>,
    pub uses: Vec<TypePath>,
    pub has_uses_clause: bool,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GenericParam {
    Type {
        name: String,
        bounds: Vec<TypeBound>,
        span: Span,
    },
    Cap {
        name: String,
        span: Span,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeBound {
    pub path: TypePath,
    pub args: Vec<TypeExpr>,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamMode {
    Borrow,
    Inout,
    Take,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Param {
    SelfParam {
        mode: ParamMode,
        span: Span,
    },
    Named {
        mode: ParamMode,
        name: String,
        ty: TypeExpr,
        span: Span,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetType {
    pub ty: TypeExpr,
    pub errors: Vec<TypePath>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contract {
    pub clauses: Vec<ContractClause>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContractClause {
    Require(Expr, Span),
    Ensure(Expr, Span),
    Onfail(Expr, Span),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StructMod {
    None,
    Unique,
    View,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructDecl {
    pub modifier: StructMod,
    pub name: String,
    pub generics: Vec<GenericParam>,
    pub members: Vec<StructMember>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StructMember {
    Field(FieldDecl),
    Invariant(Expr, Span),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldDecl {
    pub is_pub: bool,
    pub name: String,
    pub ty: TypeExpr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnumDecl {
    pub name: String,
    pub generics: Vec<GenericParam>,
    pub variants: Vec<EnumVariant>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnumVariant {
    pub name: String,
    pub payload: Vec<TypeExpr>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraitDecl {
    pub name: String,
    pub generics: Vec<GenericParam>,
    pub methods: Vec<FnSig>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImplDecl {
    pub generics: Vec<GenericParam>,
    pub target_or_trait: TypeExpr,
    pub for_type: Option<TypeExpr>,
    pub uses: Vec<TypePath>,
    pub methods: Vec<ImplMethod>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImplMethod {
    pub attrs: Vec<Attr>,
    pub is_pub: bool,
    pub func: FnDecl,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapDecl {
    pub name: String,
    pub body: CapBody,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CapBody {
    Ops(Vec<FnSig>),
    Alias(Vec<TypePath>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeAliasDecl {
    pub name: String,
    pub generics: Vec<GenericParam>,
    pub ty: TypeExpr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConstDecl {
    pub name: String,
    pub ty: TypeExpr,
    pub value: Expr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaticDecl {
    pub is_mut: bool,
    pub name: String,
    pub ty: TypeExpr,
    pub value: Expr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternBlock {
    pub abi: String,
    pub sigs: Vec<FnSig>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UseDecl {
    pub tree: UseTree,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UseTree {
    pub prefix: Vec<String>,
    pub group: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModDecl {
    pub name: String,
    pub items: Option<Vec<Item>>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypePath {
    pub segments: Vec<String>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FnParamType {
    pub mode: ParamMode,
    pub ty: TypeExpr,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypeExpr {
    Named {
        path: TypePath,
        args: Vec<TypeExpr>,
        span: Span,
    },
    Static {
        inner: Box<TypeExpr>,
        span: Span,
    },
    Tuple {
        elems: Vec<TypeExpr>,
        span: Span,
    },
    Array {
        elem: Box<TypeExpr>,
        len: Box<Expr>,
        span: Span,
    },
    Fn {
        params: Vec<FnParamType>,
        ret: Option<Box<RetType>>,
        uses: Vec<TypePath>,
        span: Span,
    },
    Error(Span),
}

impl TypeExpr {
    pub fn span(&self) -> &Span {
        match self {
            TypeExpr::Named { span, .. }
            | TypeExpr::Static { span, .. }
            | TypeExpr::Tuple { span, .. }
            | TypeExpr::Array { span, .. }
            | TypeExpr::Fn { span, .. }
            | TypeExpr::Error(span) => span,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub stmts: Vec<Stmt>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stmt {
    pub kind: StmtKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StmtKind {
    Let {
        is_mut: bool,
        pattern: Pattern,
        ty: Option<TypeExpr>,
        value: Expr,
    },
    Return(Option<Expr>),
    Fail(Expr),
    Break,
    Continue,
    While {
        cond: Expr,
        clauses: Vec<LoopClause>,
        body: Block,
    },
    For {
        is_inout: bool,
        pattern: Pattern,
        iter: Expr,
        body: Block,
    },
    With {
        bindings: Vec<WithBinding>,
        body: Block,
    },
    Assign {
        target: Expr,
        value: Expr,
    },
    Expr(Expr),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoopClause {
    Invariant(Expr, Span),
    Decreases(Expr, Span),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WithBinding {
    pub cap_name: String,
    pub is_inout: bool,
    pub value: Expr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnaryOp {
    Neg,
    Not,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryOp {
    Or,
    And,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Range,
    BitOr,
    BitXor,
    BitAnd,
    Shl,
    Shr,
    Add,
    Sub,
    Mul,
    Div,
    Rem,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallArg {
    pub name: Option<String>,
    pub is_inout: bool,
    pub value: Expr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClosureParam {
    pub is_inout: bool,
    pub name: String,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchArm {
    pub pattern: Pattern,
    pub body: ArmBody,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArmBody {
    Expr(Expr),
    Fail(Expr),
    Return(Option<Expr>),
    Break,
    Continue,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExprKind {
    Ident(String),
    SelfRef,
    Int(String),
    Float(String),
    Str(String),
    Char(String),
    Bool(bool),
    Tuple(Vec<Expr>),
    Array(Vec<Expr>),
    ArrayRepeat {
        elem: Box<Expr>,
        count: Box<Expr>,
    },
    Unary {
        op: UnaryOp,
        expr: Box<Expr>,
    },
    Binary {
        op: BinaryOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    Field {
        base: Box<Expr>,
        field: String,
    },
    Await(Box<Expr>),
    Try(Box<Expr>),
    Index {
        base: Box<Expr>,
        index: Box<Expr>,
    },
    Call {
        callee: Box<Expr>,
        args: Vec<CallArg>,
    },
    Closure {
        params: Vec<ClosureParam>,
        body: Box<Expr>,
    },
    If {
        cond: Box<Expr>,
        then_block: Block,
        else_branch: Option<Box<Expr>>,
    },
    Match {
        scrutinee: Box<Expr>,
        arms: Vec<MatchArm>,
    },
    Unsafe(Block),
    Comptime(Block),
    Block(Block),
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pattern {
    pub kind: PatternKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PatternKind {
    Ident(String),
    Path(Vec<String>),
    Call {
        path: Vec<String>,
        args: Vec<Pattern>,
    },
    Tuple(Vec<Pattern>),
    Int(String),
    Float(String),
    Str(String),
    Char(String),
    Bool(bool),
    Error,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn type_expr_span_returns_inner_span() {
        let s = Span::new("t.faro", 0, 3);
        let t = TypeExpr::Named {
            path: TypePath {
                segments: vec!["u64".into()],
                span: s.clone(),
            },
            args: vec![],
            span: s.clone(),
        };
        assert_eq!(t.span(), &s);
    }
}
```

- [ ] **Step 2: Run tests to verify AST compiles and passes**

Run: `cargo test -p faro-syntax`
Expected: `test result: ok. 7 passed; 0 failed`.

- [ ] **Step 3: Commit**

```bash
git add crates/faro-syntax/src/ast.rs crates/faro-syntax/src/lib.rs
git commit -m "feat(syntax): add complete span-annotated AST for Faro v0.2"
```

---

### Task 4: Fault-Tolerant LL(1) Recursive-Descent Parser (`crates/faro-syntax/src/parser.rs`)

**Files:**
- Create: `crates/faro-syntax/src/rustisms.rs` (minimal helper signatures for Task 4; expanded with speculative verification in Task 5)
- Create: `crates/faro-syntax/src/parser.rs`
- Modify: `crates/faro-syntax/src/lib.rs` (export `ParseResult`, `parse_file`)

**Interfaces:**
- Consumes: `faro_syntax::token::{Token, TokenKind}`, `faro_syntax::lexer::lex`, `faro_syntax::ast::*`, `faro_diag::{Diagnostic, Span}`
- Produces:
  - `faro_syntax::ParseResult { pub file: ast::File, pub diagnostics: Vec<Diagnostic> }`
  - `faro_syntax::parse_file(file_name: &str, source: &str) -> ParseResult`

- [ ] **Step 1: Create `crates/faro-syntax/src/rustisms.rs` with `E_RUSTISM_*` diagnostic constructors**

Create `crates/faro-syntax/src/rustisms.rs`:

```rust
use faro_diag::{Diagnostic, JsonValue, PatchEdit, Span, VerifiedPatch};

pub fn rustism_ref_borrow(span: Span, is_mut: bool, is_type_pos: bool) -> Diagnostic {
    let title = if is_mut {
        if is_type_pos {
            "Remove `&mut` from type and put `inout` before parameter name"
        } else {
            "Replace `&mut ` with `inout `"
        }
    } else {
        "Remove `&` (Faro borrows read-only by default)"
    };

    let mut diag = Diagnostic::error(
        "E_RUSTISM_REF_BORROW",
        span.clone(),
        if is_mut {
            "Faro does not use `&mut`; declare parameter `inout x: T` and pass `inout x` at call sites."
        } else {
            "Faro does not use `&`; values are borrowed read-only by default."
        },
    )
    .with_context("rust_syntax", JsonValue::Str(if is_mut { "&mut" } else { "&" }.into()));

    let replacement = if is_mut && !is_type_pos {
        "inout ".to_string()
    } else {
        String::new()
    };

    diag = diag.with_patch(VerifiedPatch {
        title: title.into(),
        verified: false,
        blocked_by: None,
        edits: vec![PatchEdit {
            file: span.file,
            start: span.start,
            end: span.end,
            replacement,
        }],
    });
    diag
}

pub fn rustism_deref(span: Span) -> Diagnostic {
    Diagnostic::error(
        "E_RUSTISM_DEREF",
        span.clone(),
        "Faro does not use prefix `*` dereference on borrows; use the value directly.",
    )
    .with_context("rust_syntax", JsonValue::Str("*x".into()))
    .with_patch(VerifiedPatch {
        title: "Remove prefix `*`".into(),
        verified: false,
        blocked_by: None,
        edits: vec![PatchEdit {
            file: span.file,
            start: span.start,
            end: span.end,
            replacement: String::new(),
        }],
    })
}

pub fn rustism_lifetime(span: Span, lexeme: &str) -> Diagnostic {
    Diagnostic::error(
        "E_RUSTISM_LIFETIME",
        span.clone(),
        format!("Faro has no lifetime annotations (`{lexeme}`); use `view struct`, `str`, or `Slice<T>`."),
    )
    .with_context("rust_syntax", JsonValue::Str(lexeme.into()))
    .with_patch(VerifiedPatch {
        title: format!("Remove lifetime `{lexeme}`"),
        verified: false,
        blocked_by: None,
        edits: vec![PatchEdit {
            file: span.file,
            start: span.start,
            end: span.end,
            replacement: String::new(),
        }],
    })
}

pub fn rustism_double_colon(span: Span) -> Diagnostic {
    Diagnostic::error(
        "E_RUSTISM_DOUBLE_COLON",
        span.clone(),
        "Faro uses `.` instead of `::` for module paths, associated methods, and enum variants.",
    )
    .with_context("rust_syntax", JsonValue::Str("::".into()))
    .with_patch(VerifiedPatch {
        title: "Replace `::` with `.`".into(),
        verified: false,
        blocked_by: None,
        edits: vec![PatchEdit {
            file: span.file,
            start: span.start,
            end: span.end,
            replacement: ".".into(),
        }],
    })
}

pub fn rustism_turbofish(span: Span) -> Diagnostic {
    Diagnostic::error(
        "E_RUSTISM_TURBOFISH",
        span.clone(),
        "Faro forbids explicit generic arguments in expressions (`::<T>`); annotate the target binding type instead.",
    )
    .with_context("rust_syntax", JsonValue::Str("::<T>".into()))
    .with_patch(VerifiedPatch {
        title: "Remove turbofish `::<...>`".into(),
        verified: false,
        blocked_by: None,
        edits: vec![PatchEdit {
            file: span.file,
            start: span.start,
            end: span.end,
            replacement: String::new(),
        }],
    })
}

pub fn rustism_brace_struct(open_brace: Span, close_brace: Span, type_name: &str) -> Diagnostic {
    let full = open_brace.merge(&close_brace);
    Diagnostic::error(
        "E_RUSTISM_BRACE_STRUCT",
        full,
        format!("Faro has no brace struct literals; construct `{type_name}` with parentheses: `{type_name}(field: value)`."),
    )
    .with_context("rust_syntax", JsonValue::Str("Foo { ... }".into()))
    .with_patch(VerifiedPatch {
        title: format!("Replace `{type_name} {{ ... }}` with `{type_name}(...)`"),
        verified: false,
        blocked_by: None,
        edits: vec![
            PatchEdit {
                file: open_brace.file.clone(),
                start: open_brace.start,
                end: open_brace.end,
                replacement: "(".into(),
            },
            PatchEdit {
                file: close_brace.file,
                start: close_brace.start,
                end: close_brace.end,
                replacement: ")".into(),
            },
        ],
    })
}

pub fn rustism_async_fn(async_span: Span) -> Diagnostic {
    Diagnostic::error(
        "E_RUSTISM_ASYNC_FN",
        async_span.clone(),
        "Faro has no `async` keyword; declare `uses [Async]` on the function signature instead.",
    )
    .with_context("rust_syntax", JsonValue::Str("async fn".into()))
    .with_patch(VerifiedPatch {
        title: "Remove `async` keyword".into(),
        verified: false,
        blocked_by: None,
        edits: vec![PatchEdit {
            file: async_span.file,
            start: async_span.start,
            end: async_span.end,
            replacement: String::new(),
        }],
    })
}

pub fn rustism_macro(span: Span, name: &str) -> Diagnostic {
    Diagnostic::error(
        "E_RUSTISM_MACRO",
        span,
        format!("Faro has no macros (`{name}!`); use regular functions like `String.fmt(...)` or `Vec.new()`."),
    )
    .with_context("rust_syntax", JsonValue::Str(format!("{name}!")))
}

pub fn rustism_as_cast(span: Span, target_type: &str) -> Diagnostic {
    Diagnostic::error(
        "E_RUSTISM_AS_CAST",
        span,
        format!("Faro has no `as` casts; use an explicit conversion method like `{target_type}.from_*(...)`."),
    )
    .with_context("rust_syntax", JsonValue::Str("as".into()))
}

pub fn rustism_dyn_impl_trait(span: Span, kw: &str) -> Diagnostic {
    Diagnostic::error(
        "E_RUSTISM_DYN_IMPL_TRAIT",
        span,
        format!("Faro has no `{kw} Trait` types; use generic bounds `<T: Trait>`, `enum`, or `cap`."),
    )
    .with_context("rust_syntax", JsonValue::Str(format!("{kw} Trait")))
}
```

- [ ] **Step 2: Update `crates/faro-syntax/src/lib.rs` and write failing parser tests in `crates/faro-syntax/src/parser.rs`**

Update `crates/faro-syntax/src/lib.rs`:

```rust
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
```

Create `crates/faro-syntax/src/parser.rs` initially as a stub with tests to verify RED:

```rust
use crate::ast::*;
use crate::token::Token;
use faro_diag::Diagnostic;

pub fn parse_tokens(_file_name: &str, _tokens: Vec<Token>) -> (File, Vec<Diagnostic>) {
    todo!()
}

#[cfg(test)]
mod tests {
    use crate::parse_file;

    #[test]
    fn parses_nested_generics_and_right_shift() {
        let src = "pub fn f(x: Option<Ref<Vec<u8>>>) -> u64 { return 16 >> 2 }\n";
        let res = parse_file("t.faro", src);
        assert!(res.diagnostics.is_empty(), "{:?}", res.diagnostics);
        assert_eq!(res.file.items.len(), 1);
    }

    #[test]
    fn parses_named_args_inout_closures_and_contracts() {
        let src = r#"
pub fn debit(inout acc: Account, amount: u64) -> u64 ! LedgerErr
uses [Clock]
contract {
    require amount > 0
    ensure result == old(acc.balance) - amount
    onfail acc.balance == old(acc.balance)
} {
    let v = Account(id: 1, balance: amount)
    let f = |x| x + 1
    return f(v.balance)
}
"#;
        let res = parse_file("debit.faro", src);
        assert!(res.diagnostics.is_empty(), "{:?}", res.diagnostics);
        assert_eq!(res.file.items.len(), 1);
    }

    #[test]
    fn recovers_and_reports_multiple_errors_in_one_file() {
        let src = "pub fn a() { let = 1 }\npub fn b() { return 2 }\npub fn c() { let = 3 }\n";
        let res = parse_file("multi.faro", src);
        assert!(res.diagnostics.len() >= 2, "{:?}", res.diagnostics);
        assert_eq!(res.file.items.len(), 3);
    }

    #[test]
    fn terminates_cleanly_on_malformed_struct_enum_and_trait() {
        let src = "struct S { 123 }\nenum E { 456 }\ntrait T { 789 }\n";
        let res = parse_file("bad.faro", src);
        assert!(!res.diagnostics.is_empty());
        assert_eq!(res.file.items.len(), 3);
    }
}
```

- [ ] **Step 3: Run test to verify RED**

Run: `cargo test -p faro-syntax`
Expected: FAIL with `not yet implemented`.

- [ ] **Step 4: Implement full fault-tolerant LL(1) parser in `crates/faro-syntax/src/parser.rs`**

Replace `crates/faro-syntax/src/parser.rs` with:

```rust
use crate::ast::*;
use crate::rustisms;
use crate::token::{Token, TokenKind};
use faro_diag::{Diagnostic, Span};

pub fn parse_tokens(file_name: &str, tokens: Vec<Token>) -> (File, Vec<Diagnostic>) {
    let mut p = Parser::new(file_name, tokens);
    let file = p.parse_file();
    (file, p.diagnostics)
}

struct Parser {
    file_name: String,
    tokens: Vec<Token>,
    pos: usize,
    diagnostics: Vec<Diagnostic>,
    /// True outside `if`/`while`/`for`/`match` headers so `Ident { field: val }` triggers E_RUSTISM_BRACE_STRUCT
    allow_brace_struct_hint: bool,
}

impl Parser {
    fn new(file_name: &str, tokens: Vec<Token>) -> Self {
        Self {
            file_name: file_name.to_string(),
            tokens,
            pos: 0,
            diagnostics: Vec::new(),
            allow_brace_struct_hint: true,
        }
    }

    fn cur(&self) -> &Token {
        self.tokens
            .get(self.pos)
            .unwrap_or_else(|| self.tokens.last().expect("EOF token"))
    }

    fn peek(&self, offset: usize) -> &Token {
        self.tokens
            .get(self.pos + offset)
            .unwrap_or_else(|| self.tokens.last().expect("EOF token"))
    }

    fn kind(&self) -> TokenKind {
        self.cur().kind
    }

    fn at(&self, k: TokenKind) -> bool {
        self.kind() == k
    }

    fn bump(&mut self) -> Token {
        let tok = self.cur().clone();
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        tok
    }

    fn eat(&mut self, k: TokenKind) -> Option<Token> {
        if self.at(k) {
            Some(self.bump())
        } else {
            None
        }
    }

    fn skip_semis(&mut self) {
        while self.at(TokenKind::Semi) {
            self.bump();
        }
    }

    fn skip_struct_seps(&mut self) {
        while self.at(TokenKind::Comma) || self.at(TokenKind::Semi) {
            self.bump();
        }
    }

    fn error_here(&mut self, msg: impl Into<String>) {
        let sp = self.cur().span.clone();
        self.diagnostics
            .push(Diagnostic::error("E_SYNTAX", sp, msg));
    }

    fn expect(&mut self, k: TokenKind, label: &str) -> Token {
        if self.at(k) {
            self.bump()
        } else {
            let cur = self.cur().clone();
            self.diagnostics.push(Diagnostic::error(
                "E_SYNTAX",
                cur.span.clone(),
                format!("Expected {label}, found {:?} ({:?}).", cur.kind, cur.lexeme),
            ));
            cur
        }
    }

    /// Split `>>` into two `>` tokens when closing nested generic type parameter/argument lists.
    fn expect_gt(&mut self) -> Token {
        if self.at(TokenKind::Shr) {
            let cur = self.cur().clone();
            let first = Token {
                kind: TokenKind::Gt,
                span: Span::new(&self.file_name, cur.span.start, cur.span.start + 1),
                lexeme: ">".into(),
                is_virtual_semi: false,
            };
            let second = Token {
                kind: TokenKind::Gt,
                span: Span::new(&self.file_name, cur.span.start + 1, cur.span.end),
                lexeme: ">".into(),
                is_virtual_semi: false,
            };
            self.tokens[self.pos] = first;
            self.tokens.insert(self.pos + 1, second);
        }
        self.expect(TokenKind::Gt, "`>`")
    }

    fn at_gt_or_shr(&self) -> bool {
        self.at(TokenKind::Gt) || self.at(TokenKind::Shr)
    }

    fn expect_ident(&mut self, label: &str) -> (String, Span) {
        if self.at(TokenKind::Ident) {
            let t = self.bump();
            (t.lexeme, t.span)
        } else {
            let cur = self.cur().clone();
            self.diagnostics.push(Diagnostic::error(
                "E_SYNTAX",
                cur.span.clone(),
                format!("Expected {label}, found {:?} ({:?}).", cur.kind, cur.lexeme),
            ));
            ("<error>".to_string(), cur.span)
        }
    }

    fn sync_to_item(&mut self) {
        while !self.at(TokenKind::Eof) && !self.at(TokenKind::RBrace) {
            if matches!(
                self.kind(),
                TokenKind::At
                    | TokenKind::KwPub
                    | TokenKind::KwFn
                    | TokenKind::KwUnique
                    | TokenKind::KwView
                    | TokenKind::KwStruct
                    | TokenKind::KwEnum
                    | TokenKind::KwTrait
                    | TokenKind::KwImpl
                    | TokenKind::KwCap
                    | TokenKind::KwType
                    | TokenKind::KwConst
                    | TokenKind::KwStatic
                    | TokenKind::KwExtern
                    | TokenKind::KwUse
                    | TokenKind::KwMod
                    | TokenKind::KwComptime
            ) {
                break;
            }
            self.bump();
        }
    }

    fn sync_to_stmt(&mut self) {
        while !self.at(TokenKind::Eof) && !self.at(TokenKind::RBrace) {
            if self.at(TokenKind::Semi) {
                self.bump();
                break;
            }
            if matches!(
                self.kind(),
                TokenKind::KwLet
                    | TokenKind::KwReturn
                    | TokenKind::KwFail
                    | TokenKind::KwWhile
                    | TokenKind::KwFor
                    | TokenKind::KwWith
            ) {
                break;
            }
            self.bump();
        }
    }

    // -----------------------------------------------------------------------
    // File & Top-level Items
    // -----------------------------------------------------------------------

    fn parse_file(&mut self) -> File {
        let mut items = Vec::new();
        self.skip_semis();
        while !self.at(TokenKind::Eof) {
            let before = self.pos;
            if let Some(item) = self.parse_item() {
                items.push(item);
            } else {
                self.sync_to_item();
                if self.pos == before && !self.at(TokenKind::Eof) {
                    self.bump();
                }
            }
            self.skip_semis();
        }
        File { items }
    }

    fn parse_item(&mut self) -> Option<Item> {
        let start_span = self.cur().span.clone();
        if self.at(TokenKind::KwComptime) {
            self.bump();
            let block = self.parse_block();
            let span = start_span.merge(&block.span);
            return Some(Item {
                attrs: vec![],
                is_pub: false,
                kind: ItemKind::Comptime(block),
                span,
            });
        }

        let attrs = self.parse_attr_list();
        let is_pub = self.eat(TokenKind::KwPub).is_some();

        // Rustism: `async fn`
        if self.at(TokenKind::Ident)
            && self.cur().lexeme == "async"
            && self.peek(1).kind == TokenKind::KwFn
        {
            let async_tok = self.bump();
            let mut del_span = async_tok.span.clone();
            // Include following single space if adjacent
            if self.cur().span.start == del_span.end + 1 {
                del_span.end += 1;
            }
            self.diagnostics.push(rustisms::rustism_async_fn(del_span));
        }

        let kind = match self.kind() {
            TokenKind::KwFn => ItemKind::Fn(self.parse_fn_decl()),
            TokenKind::KwUnique | TokenKind::KwView | TokenKind::KwStruct => {
                ItemKind::Struct(self.parse_struct_decl())
            }
            TokenKind::KwEnum => ItemKind::Enum(self.parse_enum_decl()),
            TokenKind::KwTrait => ItemKind::Trait(self.parse_trait_decl()),
            TokenKind::KwImpl => ItemKind::Impl(self.parse_impl_decl()),
            TokenKind::KwCap => ItemKind::Cap(self.parse_cap_decl()),
            TokenKind::KwType => ItemKind::TypeAlias(self.parse_type_alias()),
            TokenKind::KwConst => ItemKind::Const(self.parse_const_decl()),
            TokenKind::KwStatic => ItemKind::Static(self.parse_static_decl()),
            TokenKind::KwExtern => ItemKind::Extern(self.parse_extern_block()),
            TokenKind::KwUse => ItemKind::Use(self.parse_use_decl()),
            TokenKind::KwMod => ItemKind::Mod(self.parse_mod_decl()),
            _ => {
                self.error_here(format!(
                    "Expected top-level item, found {:?} ({:?}).",
                    self.kind(),
                    self.cur().lexeme
                ));
                return None;
            }
        };

        let end_span = self.tokens[self.pos.saturating_sub(1)].span.clone();
        Some(Item {
            attrs,
            is_pub,
            kind,
            span: start_span.merge(&end_span),
        })
    }

    fn parse_attr_list(&mut self) -> Vec<Attr> {
        let mut attrs = Vec::new();
        while self.at(TokenKind::At) {
            let start = self.bump().span;
            let (name, mut end) = self.expect_ident("attribute name");
            let mut args = Vec::new();
            if self.eat(TokenKind::LParen).is_some() {
                while !self.at(TokenKind::RParen) && !self.at(TokenKind::Eof) {
                    let arg = match self.kind() {
                        TokenKind::Ident => AttrArg::Ident(self.bump().lexeme),
                        TokenKind::IntLit => AttrArg::Int(self.bump().lexeme),
                        TokenKind::FloatLit => AttrArg::Float(self.bump().lexeme),
                        TokenKind::StringLit => AttrArg::Str(self.bump().lexeme),
                        TokenKind::CharLit => AttrArg::Char(self.bump().lexeme),
                        TokenKind::KwTrue => {
                            self.bump();
                            AttrArg::Bool(true)
                        }
                        TokenKind::KwFalse => {
                            self.bump();
                            AttrArg::Bool(false)
                        }
                        _ => {
                            self.error_here("Expected attribute argument.");
                            self.bump();
                            continue;
                        }
                    };
                    args.push(arg);
                    if self.eat(TokenKind::Comma).is_none() {
                        break;
                    }
                }
                end = self.expect(TokenKind::RParen, "`)`").span;
            }
            attrs.push(Attr {
                name,
                args,
                span: start.merge(&end),
            });
            self.skip_semis();
        }
        attrs
    }

    // -----------------------------------------------------------------------
    // Functions, Generics, Parameters & Contracts
    // -----------------------------------------------------------------------

    fn parse_fn_decl(&mut self) -> FnDecl {
        let sig = self.parse_fn_sig();
        let contract = if self.at(TokenKind::KwContract) {
            Some(self.parse_contract())
        } else {
            None
        };
        let body = self.parse_block();
        let span = sig.span.merge(&body.span);
        FnDecl {
            sig,
            contract,
            body,
            span,
        }
    }

    fn parse_fn_sig(&mut self) -> FnSig {
        let start = self.expect(TokenKind::KwFn, "`fn`").span;
        let (name, _) = self.expect_ident("function name");
        let generics = self.parse_generics_opt();
        self.expect(TokenKind::LParen, "`(`");
        let mut params = Vec::new();
        while !self.at(TokenKind::RParen) && !self.at(TokenKind::Eof) {
            params.push(self.parse_param());
            if self.eat(TokenKind::Comma).is_none() {
                break;
            }
        }
        let mut end = self.expect(TokenKind::RParen, "`)`").span;

        let ret = if self.eat(TokenKind::Arrow).is_some() {
            let r = self.parse_ret_type();
            end = r.span.clone();
            Some(r)
        } else {
            None
        };

        let (has_uses_clause, uses, uses_end) = self.parse_uses_opt();
        if let Some(uend) = uses_end {
            end = uend;
        }

        FnSig {
            name,
            generics,
            params,
            ret,
            uses,
            has_uses_clause,
            span: start.merge(&end),
        }
    }

    fn parse_generics_opt(&mut self) -> Vec<GenericParam> {
        let mut params = Vec::new();
        if self.eat(TokenKind::Lt).is_none() {
            return params;
        }
        while !self.at_gt_or_shr() && !self.at(TokenKind::Eof) {
            // Rustism: lifetime parameter `<'a>`
            if self.at(TokenKind::Lifetime) {
                let lt = self.bump();
                let mut del = lt.span.clone();
                if self.eat(TokenKind::Comma).is_some() {
                    del.end = self.tokens[self.pos - 1].span.end;
                }
                self.diagnostics
                    .push(rustisms::rustism_lifetime(del, &lt.lexeme));
                continue;
            }
            if self.at(TokenKind::KwCap) {
                let start = self.bump().span;
                let (name, end) = self.expect_ident("capability parameter name");
                params.push(GenericParam::Cap {
                    name,
                    span: start.merge(&end),
                });
            } else {
                let (name, start) = self.expect_ident("type parameter name");
                let mut end = start.clone();
                let mut bounds = Vec::new();
                if self.eat(TokenKind::Colon).is_some() {
                    loop {
                        let b = self.parse_type_bound();
                        end = b.span.clone();
                        bounds.push(b);
                        if self.eat(TokenKind::Plus).is_none() {
                            break;
                        }
                    }
                }
                params.push(GenericParam::Type {
                    name,
                    bounds,
                    span: start.merge(&end),
                });
            }
            if self.eat(TokenKind::Comma).is_none() {
                break;
            }
        }
        self.expect_gt();
        params
    }

    fn parse_type_bound(&mut self) -> TypeBound {
        let path = self.parse_type_path();
        let mut end = path.span.clone();
        let args = if self.at(TokenKind::Lt) {
            let (a, a_end) = self.parse_type_args();
            end = a_end;
            a
        } else {
            vec![]
        };
        TypeBound {
            span: path.span.merge(&end),
            path,
            args,
        }
    }

    fn parse_param_mode(&mut self) -> ParamMode {
        if self.eat(TokenKind::KwInout).is_some() {
            ParamMode::Inout
        } else if self.eat(TokenKind::KwTake).is_some() {
            ParamMode::Take
        } else {
            ParamMode::Borrow
        }
    }

    fn parse_param(&mut self) -> Param {
        let start = self.cur().span.clone();
        let mode = self.parse_param_mode();
        if let Some(s_tok) = self.eat(TokenKind::KwSelf) {
            return Param::SelfParam {
                mode,
                span: start.merge(&s_tok.span),
            };
        }
        let (name, _) = self.expect_ident("parameter name");
        self.expect(TokenKind::Colon, "`:`");
        let ty = self.parse_type();
        let span = start.merge(ty.span());
        Param::Named {
            mode,
            name,
            ty,
            span,
        }
    }

    fn parse_ret_type(&mut self) -> RetType {
        let ty = self.parse_non_fn_type();
        let mut end = ty.span().clone();
        let mut errors = Vec::new();
        if self.eat(TokenKind::Bang).is_some() {
            loop {
                let err_path = self.parse_type_path();
                end = err_path.span.clone();
                errors.push(err_path);
                if self.eat(TokenKind::Pipe).is_none() {
                    break;
                }
            }
        }
        RetType {
            span: ty.span().merge(&end),
            ty,
            errors,
        }
    }

    fn parse_uses_opt(&mut self) -> (bool, Vec<TypePath>, Option<Span>) {
        if self.eat(TokenKind::KwUses).is_none() {
            return (false, vec![], None);
        }
        self.expect(TokenKind::LBracket, "`[`");
        let mut caps = Vec::new();
        while !self.at(TokenKind::RBracket) && !self.at(TokenKind::Eof) {
            caps.push(self.parse_type_path());
            if self.eat(TokenKind::Comma).is_none() {
                break;
            }
        }
        let end = self.expect(TokenKind::RBracket, "`]`").span;
        (true, caps, Some(end))
    }

    fn parse_contract(&mut self) -> Contract {
        let start = self.expect(TokenKind::KwContract, "`contract`").span;
        self.expect(TokenKind::LBrace, "`{`");
        self.skip_semis();
        let mut clauses = Vec::new();
        while !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
            let c_start = self.cur().span.clone();
            match self.kind() {
                TokenKind::KwRequire => {
                    self.bump();
                    let e = self.parse_expr();
                    let sp = c_start.merge(&e.span);
                    clauses.push(ContractClause::Require(e, sp));
                }
                TokenKind::KwEnsure => {
                    self.bump();
                    let e = self.parse_expr();
                    let sp = c_start.merge(&e.span);
                    clauses.push(ContractClause::Ensure(e, sp));
                }
                TokenKind::KwOnfail => {
                    self.bump();
                    let e = self.parse_expr();
                    let sp = c_start.merge(&e.span);
                    clauses.push(ContractClause::Onfail(e, sp));
                }
                _ => {
                    self.error_here("Expected `require`, `ensure`, or `onfail` in contract block.");
                    self.sync_to_stmt();
                }
            }
            self.skip_semis();
        }
        let end = self.expect(TokenKind::RBrace, "`}`").span;
        Contract {
            clauses,
            span: start.merge(&end),
        }
    }

    // -----------------------------------------------------------------------
    // Struct, Enum, Trait, Impl, Cap, TypeAlias, Const, Static, Extern, Use, Mod
    // -----------------------------------------------------------------------

    fn parse_struct_decl(&mut self) -> StructDecl {
        let start = self.cur().span.clone();
        let modifier = if self.eat(TokenKind::KwUnique).is_some() {
            StructMod::Unique
        } else if self.eat(TokenKind::KwView).is_some() {
            StructMod::View
        } else {
            StructMod::None
        };
        self.expect(TokenKind::KwStruct, "`struct`");
        let (name, _) = self.expect_ident("struct name");
        let generics = self.parse_generics_opt();
        self.expect(TokenKind::LBrace, "`{`");
        self.skip_semis();
        let mut members = Vec::new();
        while !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
            let before = self.pos;
            let m_start = self.cur().span.clone();
            if self.eat(TokenKind::KwInvariant).is_some() {
                let expr = self.parse_expr();
                let sp = m_start.merge(&expr.span);
                members.push(StructMember::Invariant(expr, sp));
            } else {
                let is_pub = self.eat(TokenKind::KwPub).is_some();
                let (fname, _) = self.expect_ident("field name");
                self.expect(TokenKind::Colon, "`:`");
                let ty = self.parse_type();
                let sp = m_start.merge(ty.span());
                members.push(StructMember::Field(FieldDecl {
                    is_pub,
                    name: fname,
                    ty,
                    span: sp,
                }));
            }
            self.skip_struct_seps();
            if self.pos == before {
                self.bump();
            }
        }
        let end = self.expect(TokenKind::RBrace, "`}`").span;
        StructDecl {
            modifier,
            name,
            generics,
            members,
            span: start.merge(&end),
        }
    }

    fn parse_enum_decl(&mut self) -> EnumDecl {
        let start = self.expect(TokenKind::KwEnum, "`enum`").span;
        let (name, _) = self.expect_ident("enum name");
        let generics = self.parse_generics_opt();
        self.expect(TokenKind::LBrace, "`{`");
        self.skip_semis();
        let mut variants = Vec::new();
        while !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
            let before = self.pos;
            let (vname, vstart) = self.expect_ident("variant name");
            let mut vend = vstart.clone();
            let mut payload = Vec::new();
            if self.eat(TokenKind::LParen).is_some() {
                while !self.at(TokenKind::RParen) && !self.at(TokenKind::Eof) {
                    payload.push(self.parse_type());
                    if self.eat(TokenKind::Comma).is_none() {
                        break;
                    }
                }
                vend = self.expect(TokenKind::RParen, "`)`").span;
            }
            variants.push(EnumVariant {
                name: vname,
                payload,
                span: vstart.merge(&vend),
            });
            self.skip_struct_seps();
            if self.pos == before {
                self.bump();
            }
        }
        let end = self.expect(TokenKind::RBrace, "`}`").span;
        EnumDecl {
            name,
            generics,
            variants,
            span: start.merge(&end),
        }
    }

    fn parse_trait_decl(&mut self) -> TraitDecl {
        let start = self.expect(TokenKind::KwTrait, "`trait`").span;
        let (name, _) = self.expect_ident("trait name");
        let generics = self.parse_generics_opt();
        self.expect(TokenKind::LBrace, "`{`");
        self.skip_semis();
        let mut methods = Vec::new();
        while !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
            let before = self.pos;
            methods.push(self.parse_fn_sig());
            self.skip_semis();
            if self.pos == before {
                self.bump();
            }
        }
        let end = self.expect(TokenKind::RBrace, "`}`").span;
        TraitDecl {
            name,
            generics,
            methods,
            span: start.merge(&end),
        }
    }

    fn parse_impl_decl(&mut self) -> ImplDecl {
        let start = self.expect(TokenKind::KwImpl, "`impl`").span;
        let generics = self.parse_generics_opt();
        let target_or_trait = self.parse_named_type();
        let for_type = if self.eat(TokenKind::KwFor).is_some() {
            Some(self.parse_non_fn_type())
        } else {
            None
        };
        let (_, uses, _) = self.parse_uses_opt();
        self.expect(TokenKind::LBrace, "`{`");
        self.skip_semis();
        let mut methods = Vec::new();
        while !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
            let attrs = self.parse_attr_list();
            let is_pub = self.eat(TokenKind::KwPub).is_some();
            if self.at(TokenKind::Ident)
                && self.cur().lexeme == "async"
                && self.peek(1).kind == TokenKind::KwFn
            {
                let async_tok = self.bump();
                self.diagnostics
                    .push(rustisms::rustism_async_fn(async_tok.span));
            }
            if !self.at(TokenKind::KwFn) {
                self.error_here("Expected `fn` declaration in `impl` block.");
                self.bump();
                self.skip_semis();
                continue;
            }
            let func = self.parse_fn_decl();
            methods.push(ImplMethod {
                attrs,
                is_pub,
                func,
            });
            self.skip_semis();
        }
        let end = self.expect(TokenKind::RBrace, "`}`").span;
        ImplDecl {
            generics,
            target_or_trait,
            for_type,
            uses,
            methods,
            span: start.merge(&end),
        }
    }

    fn parse_cap_decl(&mut self) -> CapDecl {
        let start = self.expect(TokenKind::KwCap, "`cap`").span;
        let (name, _) = self.expect_ident("capability name");
        let (body, end) = if self.eat(TokenKind::Eq).is_some() {
            self.expect(TokenKind::LBracket, "`[`");
            let mut caps = Vec::new();
            while !self.at(TokenKind::RBracket) && !self.at(TokenKind::Eof) {
                caps.push(self.parse_type_path());
                if self.eat(TokenKind::Comma).is_none() {
                    break;
                }
            }
            let e = self.expect(TokenKind::RBracket, "`]`").span;
            (CapBody::Alias(caps), e)
        } else {
            self.expect(TokenKind::LBrace, "`{`");
            self.skip_semis();
            let mut ops = Vec::new();
            while !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
                let before = self.pos;
                ops.push(self.parse_fn_sig());
                self.skip_semis();
                if self.pos == before {
                    self.bump();
                }
            }
            let e = self.expect(TokenKind::RBrace, "`}`").span;
            (CapBody::Ops(ops), e)
        };
        CapDecl {
            name,
            body,
            span: start.merge(&end),
        }
    }

    fn parse_type_alias(&mut self) -> TypeAliasDecl {
        let start = self.expect(TokenKind::KwType, "`type`").span;
        let (name, _) = self.expect_ident("type alias name");
        let generics = self.parse_generics_opt();
        self.expect(TokenKind::Eq, "`=`");
        let ty = self.parse_type();
        let span = start.merge(ty.span());
        TypeAliasDecl {
            name,
            generics,
            ty,
            span,
        }
    }

    fn parse_const_decl(&mut self) -> ConstDecl {
        let start = self.expect(TokenKind::KwConst, "`const`").span;
        let (name, _) = self.expect_ident("const name");
        self.expect(TokenKind::Colon, "`:`");
        let ty = self.parse_type();
        self.expect(TokenKind::Eq, "`=`");
        let value = self.parse_expr();
        let span = start.merge(&value.span);
        ConstDecl {
            name,
            ty,
            value,
            span,
        }
    }

    fn parse_static_decl(&mut self) -> StaticDecl {
        let start = self.expect(TokenKind::KwStatic, "`static`").span;
        let is_mut = self.eat(TokenKind::KwMut).is_some();
        let (name, _) = self.expect_ident("static name");
        self.expect(TokenKind::Colon, "`:`");
        let ty = self.parse_type();
        self.expect(TokenKind::Eq, "`=`");
        let value = self.parse_expr();
        let span = start.merge(&value.span);
        StaticDecl {
            is_mut,
            name,
            ty,
            value,
            span,
        }
    }

    fn parse_extern_block(&mut self) -> ExternBlock {
        let start = self.expect(TokenKind::KwExtern, "`extern`").span;
        let abi = self.expect(TokenKind::StringLit, "ABI string literal").lexeme;
        self.expect(TokenKind::LBrace, "`{`");
        self.skip_semis();
        let mut sigs = Vec::new();
        while !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
            let before = self.pos;
            sigs.push(self.parse_fn_sig());
            self.skip_semis();
            if self.pos == before {
                self.bump();
            }
        }
        let end = self.expect(TokenKind::RBrace, "`}`").span;
        ExternBlock {
            abi,
            sigs,
            span: start.merge(&end),
        }
    }

    fn parse_use_decl(&mut self) -> UseDecl {
        let start = self.expect(TokenKind::KwUse, "`use`").span;
        let (first, mut end) = self.expect_ident("module path");
        let mut prefix = vec![first];
        let mut group = None;

        while self.at(TokenKind::Dot) || self.at(TokenKind::ColonColon) {
            if self.at(TokenKind::ColonColon) {
                let cc = self.bump();
                self.diagnostics.push(rustisms::rustism_double_colon(cc.span));
            } else {
                self.bump();
            }
            if self.eat(TokenKind::LBrace).is_some() {
                let mut names = Vec::new();
                while !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
                    let (n, _) = self.expect_ident("imported symbol");
                    names.push(n);
                    if self.eat(TokenKind::Comma).is_none() {
                        break;
                    }
                }
                end = self.expect(TokenKind::RBrace, "`}`").span;
                group = Some(names);
                break;
            } else {
                let (seg, seg_sp) = self.expect_ident("path segment");
                end = seg_sp;
                prefix.push(seg);
            }
        }

        UseDecl {
            tree: UseTree { prefix, group },
            span: start.merge(&end),
        }
    }

    fn parse_mod_decl(&mut self) -> ModDecl {
        let start = self.expect(TokenKind::KwMod, "`mod`").span;
        let (name, mut end) = self.expect_ident("module name");
        let items = if self.eat(TokenKind::LBrace).is_some() {
            let mut body = Vec::new();
            self.skip_semis();
            while !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
                let before = self.pos;
                if let Some(it) = self.parse_item() {
                    body.push(it);
                } else {
                    self.sync_to_item();
                    if self.pos == before && !self.at(TokenKind::RBrace) {
                        self.bump();
                    }
                }
                self.skip_semis();
            }
            end = self.expect(TokenKind::RBrace, "`}`").span;
            Some(body)
        } else {
            None
        };
        ModDecl {
            name,
            items,
            span: start.merge(&end),
        }
    }

    // -----------------------------------------------------------------------
    // Types
    // -----------------------------------------------------------------------

    fn parse_type(&mut self) -> TypeExpr {
        if self.at(TokenKind::KwFn) {
            self.parse_fn_type()
        } else {
            self.parse_non_fn_type()
        }
    }

    fn parse_fn_type(&mut self) -> TypeExpr {
        let start = self.expect(TokenKind::KwFn, "`fn`").span;
        self.expect(TokenKind::LParen, "`(`");
        let mut params = Vec::new();
        while !self.at(TokenKind::RParen) && !self.at(TokenKind::Eof) {
            let mode = self.parse_param_mode();
            let ty = self.parse_type();
            params.push(FnParamType { mode, ty });
            if self.eat(TokenKind::Comma).is_none() {
                break;
            }
        }
        let mut end = self.expect(TokenKind::RParen, "`)`").span;
        let ret = if self.eat(TokenKind::Arrow).is_some() {
            let r = self.parse_ret_type();
            end = r.span.clone();
            Some(Box::new(r))
        } else {
            None
        };
        let (_, uses, uses_end) = self.parse_uses_opt();
        if let Some(uend) = uses_end {
            end = uend;
        }
        TypeExpr::Fn {
            params,
            ret,
            uses,
            span: start.merge(&end),
        }
    }

    fn parse_non_fn_type(&mut self) -> TypeExpr {
        // Rustism: `&T`, `&mut T`, `&'a T`
        if self.at(TokenKind::Amp) {
            let amp = self.bump();
            let mut err_span = amp.span.clone();
            if self.at(TokenKind::Lifetime) {
                let lt = self.bump();
                self.diagnostics
                    .push(rustisms::rustism_lifetime(lt.span.clone(), &lt.lexeme));
            }
            let is_mut = if let Some(m) = self.eat(TokenKind::KwMut) {
                err_span = err_span.merge(&m.span);
                true
            } else {
                false
            };
            self.diagnostics
                .push(rustisms::rustism_ref_borrow(err_span, is_mut, true));
            return self.parse_non_fn_type();
        }
        // Rustism: `dyn Trait` / `impl Trait` in type position
        if (self.at(TokenKind::Ident) && self.cur().lexeme == "dyn" && self.peek(1).kind == TokenKind::Ident)
            || (self.at(TokenKind::KwImpl) && self.peek(1).kind == TokenKind::Ident)
        {
            let kw = self.bump();
            self.diagnostics
                .push(rustisms::rustism_dyn_impl_trait(kw.span, &kw.lexeme));
            return self.parse_named_type();
        }

        match self.kind() {
            TokenKind::KwStatic => {
                let start = self.bump().span;
                let inner = self.parse_named_type();
                let sp = start.merge(inner.span());
                TypeExpr::Static {
                    inner: Box::new(inner),
                    span: sp,
                }
            }
            TokenKind::LParen => {
                let start = self.bump().span;
                let mut elems = Vec::new();
                while !self.at(TokenKind::RParen) && !self.at(TokenKind::Eof) {
                    elems.push(self.parse_type());
                    if self.eat(TokenKind::Comma).is_none() {
                        break;
                    }
                }
                let end = self.expect(TokenKind::RParen, "`)`").span;
                TypeExpr::Tuple {
                    elems,
                    span: start.merge(&end),
                }
            }
            TokenKind::LBracket => {
                let start = self.bump().span;
                let elem = self.parse_type();
                self.expect(TokenKind::Semi, "`;`");
                let len = self.parse_expr();
                let end = self.expect(TokenKind::RBracket, "`]`").span;
                TypeExpr::Array {
                    elem: Box::new(elem),
                    len: Box::new(len),
                    span: start.merge(&end),
                }
            }
            TokenKind::Ident => self.parse_named_type(),
            _ => {
                let sp = self.cur().span.clone();
                self.error_here(format!(
                    "Expected type, found {:?} ({:?}).",
                    self.kind(),
                    self.cur().lexeme
                ));
                TypeExpr::Error(sp)
            }
        }
    }

    fn parse_named_type(&mut self) -> TypeExpr {
        let path = self.parse_type_path();
        let mut end = path.span.clone();
        let args = if self.at(TokenKind::Lt) {
            let (a, a_end) = self.parse_type_args();
            end = a_end;
            a
        } else {
            vec![]
        };
        TypeExpr::Named {
            span: path.span.merge(&end),
            path,
            args,
        }
    }

    fn parse_type_path(&mut self) -> TypePath {
        let (first, start) = self.expect_ident("type name");
        let mut end = start.clone();
        let mut segments = vec![first];
        while self.at(TokenKind::Dot) || self.at(TokenKind::ColonColon) {
            if self.at(TokenKind::ColonColon) {
                let cc = self.bump();
                self.diagnostics.push(rustisms::rustism_double_colon(cc.span));
            } else {
                self.bump();
            }
            let (seg, sp) = self.expect_ident("type path segment");
            end = sp;
            segments.push(seg);
        }
        TypePath {
            segments,
            span: start.merge(&end),
        }
    }

    fn parse_type_args(&mut self) -> (Vec<TypeExpr>, Span) {
        self.expect(TokenKind::Lt, "`<`");
        let mut args = Vec::new();
        while !self.at_gt_or_shr() && !self.at(TokenKind::Eof) {
            if self.at(TokenKind::Lifetime) {
                let lt = self.bump();
                self.diagnostics
                    .push(rustisms::rustism_lifetime(lt.span, &lt.lexeme));
                self.eat(TokenKind::Comma);
                continue;
            }
            args.push(self.parse_type());
            if self.eat(TokenKind::Comma).is_none() {
                break;
            }
        }
        let end = self.expect_gt().span;
        (args, end)
    }

    // -----------------------------------------------------------------------
    // Blocks & Statements
    // -----------------------------------------------------------------------

    fn parse_block(&mut self) -> Block {
        let start = self.expect(TokenKind::LBrace, "`{`").span;
        self.skip_semis();
        let mut stmts = Vec::new();
        while !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
            let before = self.pos;
            stmts.push(self.parse_stmt());
            if self.at(TokenKind::Semi) {
                self.skip_semis();
            } else if !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
                self.error_here("Expected newline or `;` between statements.");
                self.sync_to_stmt();
                if self.pos == before {
                    self.bump();
                }
            }
        }
        let end = self.expect(TokenKind::RBrace, "`}`").span;
        Block {
            stmts,
            span: start.merge(&end),
        }
    }

    fn parse_stmt(&mut self) -> Stmt {
        let start = self.cur().span.clone();
        let kind = match self.kind() {
            TokenKind::KwLet => {
                self.bump();
                let is_mut = self.eat(TokenKind::KwMut).is_some();
                let pattern = self.parse_pattern();
                let ty = if self.eat(TokenKind::Colon).is_some() {
                    Some(self.parse_type())
                } else {
                    None
                };
                self.expect(TokenKind::Eq, "`=`");
                let value = self.parse_expr();
                StmtKind::Let {
                    is_mut,
                    pattern,
                    ty,
                    value,
                }
            }
            TokenKind::KwReturn => {
                self.bump();
                let val = if self.starts_expr() {
                    Some(self.parse_expr())
                } else {
                    None
                };
                StmtKind::Return(val)
            }
            TokenKind::KwFail => {
                self.bump();
                StmtKind::Fail(self.parse_expr())
            }
            TokenKind::KwBreak => {
                self.bump();
                StmtKind::Break
            }
            TokenKind::KwContinue => {
                self.bump();
                StmtKind::Continue
            }
            TokenKind::KwWhile => {
                self.bump();
                let cond = self.parse_expr_no_brace_struct();
                let mut clauses = Vec::new();
                while self.at(TokenKind::KwInvariant) || self.at(TokenKind::KwDecreases) {
                    let c_start = self.cur().span.clone();
                    if self.eat(TokenKind::KwInvariant).is_some() {
                        let e = self.parse_expr_no_brace_struct();
                        let sp = c_start.merge(&e.span);
                        clauses.push(LoopClause::Invariant(e, sp));
                    } else {
                        self.bump();
                        let e = self.parse_expr_no_brace_struct();
                        let sp = c_start.merge(&e.span);
                        clauses.push(LoopClause::Decreases(e, sp));
                    }
                }
                let body = self.parse_block();
                StmtKind::While {
                    cond,
                    clauses,
                    body,
                }
            }
            TokenKind::KwFor => {
                self.bump();
                let is_inout = self.eat(TokenKind::KwInout).is_some();
                let pattern = self.parse_pattern();
                self.expect(TokenKind::KwIn, "`in`");
                let iter = self.parse_expr_no_brace_struct();
                let body = self.parse_block();
                StmtKind::For {
                    is_inout,
                    pattern,
                    iter,
                    body,
                }
            }
            TokenKind::KwWith => {
                self.bump();
                self.expect(TokenKind::LBrace, "`{`");
                self.skip_semis();
                let mut bindings = Vec::new();
                while !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
                    let (cap_name, b_start) = self.expect_ident("capability name");
                    self.expect(TokenKind::Colon, "`:`");
                    let is_inout = self.eat(TokenKind::KwInout).is_some();
                    let value = self.parse_expr();
                    let sp = b_start.merge(&value.span);
                    bindings.push(WithBinding {
                        cap_name,
                        is_inout,
                        value,
                        span: sp,
                    });
                    if self.at(TokenKind::Comma) || self.at(TokenKind::Semi) {
                        self.skip_struct_seps();
                    } else {
                        break;
                    }
                }
                self.expect(TokenKind::RBrace, "`}`");
                let body = self.parse_block();
                StmtKind::With { bindings, body }
            }
            _ => {
                let expr = self.parse_expr();
                if self.eat(TokenKind::Eq).is_some() {
                    let value = self.parse_expr();
                    StmtKind::Assign {
                        target: expr,
                        value,
                    }
                } else {
                    StmtKind::Expr(expr)
                }
            }
        };
        let end = self.tokens[self.pos.saturating_sub(1)].span.clone();
        Stmt {
            kind,
            span: start.merge(&end),
        }
    }

    // -----------------------------------------------------------------------
    // Expressions
    // -----------------------------------------------------------------------

    fn starts_expr(&self) -> bool {
        use TokenKind::*;
        matches!(
            self.kind(),
            PipePipe
                | Pipe
                | Minus
                | Bang
                | Amp
                | Star
                | IntLit
                | FloatLit
                | StringLit
                | CharLit
                | KwTrue
                | KwFalse
                | Ident
                | KwSelf
                | LParen
                | LBracket
                | KwIf
                | KwMatch
                | KwUnsafe
                | KwComptime
                | LBrace
        )
    }

    fn parse_expr_no_brace_struct(&mut self) -> Expr {
        let prev = self.allow_brace_struct_hint;
        self.allow_brace_struct_hint = false;
        let e = self.parse_expr();
        self.allow_brace_struct_hint = prev;
        e
    }

    fn parse_expr(&mut self) -> Expr {
        if self.at(TokenKind::PipePipe) || self.at(TokenKind::Pipe) {
            self.parse_closure()
        } else {
            self.parse_or_expr()
        }
    }

    fn parse_closure(&mut self) -> Expr {
        let start = self.cur().span.clone();
        let mut params = Vec::new();
        if self.eat(TokenKind::PipePipe).is_none() {
            self.expect(TokenKind::Pipe, "`|`");
            while !self.at(TokenKind::Pipe) && !self.at(TokenKind::Eof) {
                let p_start = self.cur().span.clone();
                let is_inout = self.eat(TokenKind::KwInout).is_some();
                let (name, p_end) = self.expect_ident("closure parameter");
                params.push(ClosureParam {
                    is_inout,
                    name,
                    span: p_start.merge(&p_end),
                });
                if self.eat(TokenKind::Comma).is_none() {
                    break;
                }
            }
            self.expect(TokenKind::Pipe, "`|`");
        }
        let body = self.parse_expr();
        let span = start.merge(&body.span);
        Expr {
            kind: ExprKind::Closure {
                params,
                body: Box::new(body),
            },
            span,
        }
    }

    fn parse_or_expr(&mut self) -> Expr {
        let mut lhs = self.parse_and_expr();
        while self.eat(TokenKind::PipePipe).is_some() {
            let rhs = self.parse_and_expr();
            let sp = lhs.span.merge(&rhs.span);
            lhs = Expr {
                kind: ExprKind::Binary {
                    op: BinaryOp::Or,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span: sp,
            };
        }
        lhs
    }

    fn parse_and_expr(&mut self) -> Expr {
        let mut lhs = self.parse_cmp_expr();
        while self.eat(TokenKind::AmpAmp).is_some() {
            let rhs = self.parse_cmp_expr();
            let sp = lhs.span.merge(&rhs.span);
            lhs = Expr {
                kind: ExprKind::Binary {
                    op: BinaryOp::And,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span: sp,
            };
        }
        lhs
    }

    fn parse_cmp_expr(&mut self) -> Expr {
        let lhs = self.parse_range_expr();
        let op = match self.kind() {
            TokenKind::EqEq => Some(BinaryOp::Eq),
            TokenKind::BangEq => Some(BinaryOp::Ne),
            TokenKind::Lt => Some(BinaryOp::Lt),
            TokenKind::LtEq => Some(BinaryOp::Le),
            TokenKind::Gt => Some(BinaryOp::Gt),
            TokenKind::GtEq => Some(BinaryOp::Ge),
            _ => None,
        };
        if let Some(op) = op {
            self.bump();
            let rhs = self.parse_range_expr();
            let sp = lhs.span.merge(&rhs.span);
            Expr {
                kind: ExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span: sp,
            }
        } else {
            lhs
        }
    }

    fn parse_range_expr(&mut self) -> Expr {
        let lhs = self.parse_bitor_expr();
        if self.eat(TokenKind::DotDot).is_some() {
            let rhs = self.parse_bitor_expr();
            let sp = lhs.span.merge(&rhs.span);
            Expr {
                kind: ExprKind::Binary {
                    op: BinaryOp::Range,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span: sp,
            }
        } else {
            lhs
        }
    }

    fn parse_bitor_expr(&mut self) -> Expr {
        let mut lhs = self.parse_bitxor_expr();
        while self.eat(TokenKind::Pipe).is_some() {
            let rhs = self.parse_bitxor_expr();
            let sp = lhs.span.merge(&rhs.span);
            lhs = Expr {
                kind: ExprKind::Binary {
                    op: BinaryOp::BitOr,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span: sp,
            };
        }
        lhs
    }

    fn parse_bitxor_expr(&mut self) -> Expr {
        let mut lhs = self.parse_bitand_expr();
        while self.eat(TokenKind::Caret).is_some() {
            let rhs = self.parse_bitand_expr();
            let sp = lhs.span.merge(&rhs.span);
            lhs = Expr {
                kind: ExprKind::Binary {
                    op: BinaryOp::BitXor,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span: sp,
            };
        }
        lhs
    }

    fn parse_bitand_expr(&mut self) -> Expr {
        let mut lhs = self.parse_shift_expr();
        while self.eat(TokenKind::Amp).is_some() {
            let rhs = self.parse_shift_expr();
            let sp = lhs.span.merge(&rhs.span);
            lhs = Expr {
                kind: ExprKind::Binary {
                    op: BinaryOp::BitAnd,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span: sp,
            };
        }
        lhs
    }

    fn parse_shift_expr(&mut self) -> Expr {
        let mut lhs = self.parse_add_expr();
        loop {
            let op = match self.kind() {
                TokenKind::Shl => BinaryOp::Shl,
                TokenKind::Shr => BinaryOp::Shr,
                _ => break,
            };
            self.bump();
            let rhs = self.parse_add_expr();
            let sp = lhs.span.merge(&rhs.span);
            lhs = Expr {
                kind: ExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span: sp,
            };
        }
        lhs
    }

    fn parse_add_expr(&mut self) -> Expr {
        let mut lhs = self.parse_mul_expr();
        loop {
            let op = match self.kind() {
                TokenKind::Plus => BinaryOp::Add,
                TokenKind::Minus => BinaryOp::Sub,
                _ => break,
            };
            self.bump();
            let rhs = self.parse_mul_expr();
            let sp = lhs.span.merge(&rhs.span);
            lhs = Expr {
                kind: ExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span: sp,
            };
        }
        lhs
    }

    fn parse_mul_expr(&mut self) -> Expr {
        let mut lhs = self.parse_unary_expr();
        loop {
            let op = match self.kind() {
                TokenKind::Star => BinaryOp::Mul,
                TokenKind::Slash => BinaryOp::Div,
                TokenKind::Percent => BinaryOp::Rem,
                _ => break,
            };
            self.bump();
            let rhs = self.parse_unary_expr();
            let sp = lhs.span.merge(&rhs.span);
            lhs = Expr {
                kind: ExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span: sp,
            };
        }
        lhs
    }

    fn parse_unary_expr(&mut self) -> Expr {
        match self.kind() {
            TokenKind::Minus => {
                let start = self.bump().span;
                let expr = self.parse_unary_expr();
                let sp = start.merge(&expr.span);
                Expr {
                    kind: ExprKind::Unary {
                        op: UnaryOp::Neg,
                        expr: Box::new(expr),
                    },
                    span: sp,
                }
            }
            TokenKind::Bang => {
                let start = self.bump().span;
                let expr = self.parse_unary_expr();
                let sp = start.merge(&expr.span);
                Expr {
                    kind: ExprKind::Unary {
                        op: UnaryOp::Not,
                        expr: Box::new(expr),
                    },
                    span: sp,
                }
            }
            // Rustism: `&x` / `&mut x`
            TokenKind::Amp => {
                let amp = self.bump();
                let mut err_span = amp.span.clone();
                let is_mut = if let Some(m) = self.eat(TokenKind::KwMut) {
                    err_span = err_span.merge(&m.span);
                    if self.cur().span.start == err_span.end + 1 {
                        err_span.end += 1;
                    }
                    true
                } else {
                    false
                };
                self.diagnostics
                    .push(rustisms::rustism_ref_borrow(err_span, is_mut, false));
                self.parse_unary_expr()
            }
            // Rustism: `*x`
            TokenKind::Star => {
                let star = self.bump();
                self.diagnostics.push(rustisms::rustism_deref(star.span));
                self.parse_unary_expr()
            }
            _ => self.parse_postfix_expr(),
        }
    }

    fn parse_postfix_expr(&mut self) -> Expr {
        let mut expr = self.parse_primary();
        loop {
            match self.kind() {
                TokenKind::Dot => {
                    self.bump();
                    if let Some(aw) = self.eat(TokenKind::KwAwait) {
                        let sp = expr.span.merge(&aw.span);
                        expr = Expr {
                            kind: ExprKind::Await(Box::new(expr)),
                            span: sp,
                        };
                    } else {
                        let (field, fsp) = self.expect_ident("field or method name");
                        let sp = expr.span.merge(&fsp);
                        expr = Expr {
                            kind: ExprKind::Field {
                                base: Box::new(expr),
                                field,
                            },
                            span: sp,
                        };
                    }
                }
                // Rustism: `::` or `::<T>`
                TokenKind::ColonColon => {
                    let cc = self.bump();
                    if self.at(TokenKind::Lt) {
                        let (_, gt_span) = self.parse_type_args();
                        self.diagnostics
                            .push(rustisms::rustism_turbofish(cc.span.merge(&gt_span)));
                    } else {
                        self.diagnostics
                            .push(rustisms::rustism_double_colon(cc.span));
                        let (field, fsp) = self.expect_ident("associated item name");
                        let sp = expr.span.merge(&fsp);
                        expr = Expr {
                            kind: ExprKind::Field {
                                base: Box::new(expr),
                                field,
                            },
                            span: sp,
                        };
                    }
                }
                // Rustism: macro `ident!(...)` or `ident![...]`
                TokenKind::Bang
                    if matches!(self.peek(1).kind, TokenKind::LParen | TokenKind::LBracket) =>
                {
                    let bang = self.bump();
                    let open = self.bump();
                    let close_kind = if open.kind == TokenKind::LParen {
                        TokenKind::RParen
                    } else {
                        TokenKind::RBracket
                    };
                    let mut depth = 1usize;
                    let mut last_span = open.span.clone();
                    while !self.at(TokenKind::Eof) && depth > 0 {
                        if self.kind() == open.kind {
                            depth += 1;
                        } else if self.kind() == close_kind {
                            depth -= 1;
                        }
                        last_span = self.bump().span;
                    }
                    let name = match &expr.kind {
                        ExprKind::Ident(s) => s.clone(),
                        _ => "macro".to_string(),
                    };
                    let sp = expr.span.merge(&last_span);
                    self.diagnostics
                        .push(rustisms::rustism_macro(bang.span.merge(&last_span), &name));
                    expr = Expr {
                        kind: ExprKind::Error,
                        span: sp,
                    };
                }
                // Rustism: `x as u64`
                TokenKind::Ident
                    if self.cur().lexeme == "as" && self.peek(1).kind == TokenKind::Ident =>
                {
                    let as_tok = self.bump();
                    let (ty_name, ty_sp) = self.expect_ident("target type");
                    let sp = as_tok.span.merge(&ty_sp);
                    self.diagnostics
                        .push(rustisms::rustism_as_cast(sp.clone(), &ty_name));
                    expr = Expr {
                        kind: ExprKind::Error,
                        span: expr.span.merge(&sp),
                    };
                }
                // Rustism: `Foo { a: 1 }`
                TokenKind::LBrace
                    if self.allow_brace_struct_hint
                        && matches!(expr.kind, ExprKind::Ident(_) | ExprKind::Field { .. })
                        && (self.peek(1).kind == TokenKind::RBrace
                            || (self.peek(1).kind == TokenKind::Ident
                                && self.peek(2).kind == TokenKind::Colon)) =>
                {
                    let open = self.bump().span;
                    let mut args = Vec::new();
                    self.skip_semis();
                    while !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
                        args.push(self.parse_call_arg());
                        if self.at(TokenKind::Comma) || self.at(TokenKind::Semi) {
                            self.skip_struct_seps();
                        } else {
                            break;
                        }
                    }
                    let close = self.expect(TokenKind::RBrace, "`}`").span;
                    let type_name = match &expr.kind {
                        ExprKind::Ident(s) => s.clone(),
                        _ => "Struct".to_string(),
                    };
                    self.diagnostics.push(rustisms::rustism_brace_struct(
                        open,
                        close.clone(),
                        &type_name,
                    ));
                    let sp = expr.span.merge(&close);
                    expr = Expr {
                        kind: ExprKind::Call {
                            callee: Box::new(expr),
                            args,
                        },
                        span: sp,
                    };
                }
                TokenKind::Question => {
                    let q = self.bump().span;
                    let sp = expr.span.merge(&q);
                    expr = Expr {
                        kind: ExprKind::Try(Box::new(expr)),
                        span: sp,
                    };
                }
                TokenKind::LBracket => {
                    self.bump();
                    let prev_hint = self.allow_brace_struct_hint;
                    self.allow_brace_struct_hint = true;
                    let index = self.parse_expr();
                    self.allow_brace_struct_hint = prev_hint;
                    let end = self.expect(TokenKind::RBracket, "`]`").span;
                    let sp = expr.span.merge(&end);
                    expr = Expr {
                        kind: ExprKind::Index {
                            base: Box::new(expr),
                            index: Box::new(index),
                        },
                        span: sp,
                    };
                }
                TokenKind::LParen => {
                    self.bump();
                    let prev_hint = self.allow_brace_struct_hint;
                    self.allow_brace_struct_hint = true;
                    let mut args = Vec::new();
                    while !self.at(TokenKind::RParen) && !self.at(TokenKind::Eof) {
                        args.push(self.parse_call_arg());
                        if self.eat(TokenKind::Comma).is_none() {
                            break;
                        }
                    }
                    self.allow_brace_struct_hint = prev_hint;
                    let end = self.expect(TokenKind::RParen, "`)`").span;
                    let sp = expr.span.merge(&end);
                    expr = Expr {
                        kind: ExprKind::Call {
                            callee: Box::new(expr),
                            args,
                        },
                        span: sp,
                    };
                }
                _ => break,
            }
        }
        expr
    }

    fn parse_call_arg(&mut self) -> CallArg {
        let start = self.cur().span.clone();
        if self.at(TokenKind::Ident) && self.peek(1).kind == TokenKind::Colon {
            let name = self.bump().lexeme;
            self.bump(); // `:`
            let is_inout = self.eat(TokenKind::KwInout).is_some();
            let value = self.parse_expr();
            let sp = start.merge(&value.span);
            CallArg {
                name: Some(name),
                is_inout,
                value,
                span: sp,
            }
        } else {
            let is_inout = self.eat(TokenKind::KwInout).is_some();
            let value = self.parse_expr();
            let sp = start.merge(&value.span);
            CallArg {
                name: None,
                is_inout,
                value,
                span: sp,
            }
        }
    }

    fn parse_primary(&mut self) -> Expr {
        let tok = self.cur().clone();
        match tok.kind {
            TokenKind::Ident => {
                self.bump();
                Expr {
                    kind: ExprKind::Ident(tok.lexeme),
                    span: tok.span,
                }
            }
            TokenKind::KwSelf => {
                self.bump();
                Expr {
                    kind: ExprKind::SelfRef,
                    span: tok.span,
                }
            }
            TokenKind::IntLit => {
                self.bump();
                Expr {
                    kind: ExprKind::Int(tok.lexeme),
                    span: tok.span,
                }
            }
            TokenKind::FloatLit => {
                self.bump();
                Expr {
                    kind: ExprKind::Float(tok.lexeme),
                    span: tok.span,
                }
            }
            TokenKind::StringLit => {
                self.bump();
                Expr {
                    kind: ExprKind::Str(tok.lexeme),
                    span: tok.span,
                }
            }
            TokenKind::CharLit => {
                self.bump();
                Expr {
                    kind: ExprKind::Char(tok.lexeme),
                    span: tok.span,
                }
            }
            TokenKind::KwTrue => {
                self.bump();
                Expr {
                    kind: ExprKind::Bool(true),
                    span: tok.span,
                }
            }
            TokenKind::KwFalse => {
                self.bump();
                Expr {
                    kind: ExprKind::Bool(false),
                    span: tok.span,
                }
            }
            TokenKind::LParen => {
                let start = self.bump().span;
                let prev_hint = self.allow_brace_struct_hint;
                self.allow_brace_struct_hint = true;
                let mut elems = Vec::new();
                while !self.at(TokenKind::RParen) && !self.at(TokenKind::Eof) {
                    elems.push(self.parse_expr());
                    if self.eat(TokenKind::Comma).is_none() {
                        break;
                    }
                }
                self.allow_brace_struct_hint = prev_hint;
                let end = self.expect(TokenKind::RParen, "`)`").span;
                Expr {
                    kind: ExprKind::Tuple(elems),
                    span: start.merge(&end),
                }
            }
            TokenKind::LBracket => {
                let start = self.bump().span;
                let prev_hint = self.allow_brace_struct_hint;
                self.allow_brace_struct_hint = true;
                let kind = if self.at(TokenKind::RBracket) {
                    ExprKind::Array(vec![])
                } else {
                    let first = self.parse_expr();
                    if self.eat(TokenKind::Semi).is_some() {
                        let count = self.parse_expr();
                        ExprKind::ArrayRepeat {
                            elem: Box::new(first),
                            count: Box::new(count),
                        }
                    } else {
                        let mut elems = vec![first];
                        while self.eat(TokenKind::Comma).is_some() {
                            if self.at(TokenKind::RBracket) || self.at(TokenKind::Eof) {
                                break;
                            }
                            elems.push(self.parse_expr());
                        }
                        ExprKind::Array(elems)
                    }
                };
                self.allow_brace_struct_hint = prev_hint;
                let end = self.expect(TokenKind::RBracket, "`]`").span;
                Expr {
                    kind,
                    span: start.merge(&end),
                }
            }
            TokenKind::KwIf => self.parse_if_expr(),
            TokenKind::KwMatch => self.parse_match_expr(),
            TokenKind::KwUnsafe => {
                let start = self.bump().span;
                let block = self.parse_block();
                let sp = start.merge(&block.span);
                Expr {
                    kind: ExprKind::Unsafe(block),
                    span: sp,
                }
            }
            TokenKind::KwComptime => {
                let start = self.bump().span;
                let block = self.parse_block();
                let sp = start.merge(&block.span);
                Expr {
                    kind: ExprKind::Comptime(block),
                    span: sp,
                }
            }
            TokenKind::LBrace => {
                let block = self.parse_block();
                let sp = block.span.clone();
                Expr {
                    kind: ExprKind::Block(block),
                    span: sp,
                }
            }
            _ => {
                self.error_here(format!(
                    "Expected expression, found {:?} ({:?}).",
                    tok.kind, tok.lexeme
                ));
                if !self.at(TokenKind::Eof) && !self.at(TokenKind::RBrace) && !self.at(TokenKind::Semi) {
                    self.bump();
                }
                Expr {
                    kind: ExprKind::Error,
                    span: tok.span,
                }
            }
        }
    }

    fn parse_if_expr(&mut self) -> Expr {
        let start = self.expect(TokenKind::KwIf, "`if`").span;
        let cond = self.parse_expr_no_brace_struct();
        let then_block = self.parse_block();
        let mut end = then_block.span.clone();
        let else_branch = if self.eat(TokenKind::KwElse).is_some() {
            let eb = if self.at(TokenKind::KwIf) {
                self.parse_if_expr()
            } else {
                let b = self.parse_block();
                let sp = b.span.clone();
                Expr {
                    kind: ExprKind::Block(b),
                    span: sp,
                }
            };
            end = eb.span.clone();
            Some(Box::new(eb))
        } else {
            None
        };
        Expr {
            kind: ExprKind::If {
                cond: Box::new(cond),
                then_block,
                else_branch,
            },
            span: start.merge(&end),
        }
    }

    fn parse_match_expr(&mut self) -> Expr {
        let start = self.expect(TokenKind::KwMatch, "`match`").span;
        let scrutinee = self.parse_expr_no_brace_struct();
        self.expect(TokenKind::LBrace, "`{`");
        self.skip_semis();
        let mut arms = Vec::new();
        while !self.at(TokenKind::RBrace) && !self.at(TokenKind::Eof) {
            let before = self.pos;
            let a_start = self.cur().span.clone();
            let pattern = self.parse_pattern();
            self.expect(TokenKind::FatArrow, "`=>`");
            let body = match self.kind() {
                TokenKind::KwFail => {
                    self.bump();
                    ArmBody::Fail(self.parse_expr())
                }
                TokenKind::KwReturn => {
                    self.bump();
                    let val = if self.starts_expr() {
                        Some(self.parse_expr())
                    } else {
                        None
                    };
                    ArmBody::Return(val)
                }
                TokenKind::KwBreak => {
                    self.bump();
                    ArmBody::Break
                }
                TokenKind::KwContinue => {
                    self.bump();
                    ArmBody::Continue
                }
                _ => ArmBody::Expr(self.parse_expr()),
            };
            let a_end = self.tokens[self.pos.saturating_sub(1)].span.clone();
            arms.push(MatchArm {
                pattern,
                body,
                span: a_start.merge(&a_end),
            });
            if self.at(TokenKind::Comma) || self.at(TokenKind::Semi) {
                self.skip_struct_seps();
            } else if !self.at(TokenKind::RBrace) {
                self.error_here("Expected `,` or newline after match arm.");
                self.sync_to_stmt();
            }
            if self.pos == before {
                self.bump();
            }
        }
        let end = self.expect(TokenKind::RBrace, "`}`").span;
        Expr {
            kind: ExprKind::Match {
                scrutinee: Box::new(scrutinee),
                arms,
            },
            span: start.merge(&end),
        }
    }

    // -----------------------------------------------------------------------
    // Patterns
    // -----------------------------------------------------------------------

    fn parse_pattern(&mut self) -> Pattern {
        let tok = self.cur().clone();
        match tok.kind {
            TokenKind::Ident => {
                self.bump();
                let mut segments = vec![tok.lexeme];
                let mut end = tok.span.clone();
                while self.at(TokenKind::Dot) || self.at(TokenKind::ColonColon) {
                    if self.at(TokenKind::ColonColon) {
                        let cc = self.bump();
                        self.diagnostics.push(rustisms::rustism_double_colon(cc.span));
                    } else {
                        self.bump();
                    }
                    let (seg, sp) = self.expect_ident("pattern segment");
                    end = sp;
                    segments.push(seg);
                }
                if self.eat(TokenKind::LParen).is_some() {
                    let mut args = Vec::new();
                    while !self.at(TokenKind::RParen) && !self.at(TokenKind::Eof) {
                        args.push(self.parse_pattern());
                        if self.eat(TokenKind::Comma).is_none() {
                            break;
                        }
                    }
                    end = self.expect(TokenKind::RParen, "`)`").span;
                    Pattern {
                        kind: PatternKind::Call {
                            path: segments,
                            args,
                        },
                        span: tok.span.merge(&end),
                    }
                } else if segments.len() == 1 {
                    Pattern {
                        kind: PatternKind::Ident(segments.pop().unwrap()),
                        span: tok.span,
                    }
                } else {
                    Pattern {
                        kind: PatternKind::Path(segments),
                        span: tok.span.merge(&end),
                    }
                }
            }
            TokenKind::IntLit => {
                self.bump();
                Pattern {
                    kind: PatternKind::Int(tok.lexeme),
                    span: tok.span,
                }
            }
            TokenKind::FloatLit => {
                self.bump();
                Pattern {
                    kind: PatternKind::Float(tok.lexeme),
                    span: tok.span,
                }
            }
            TokenKind::StringLit => {
                self.bump();
                Pattern {
                    kind: PatternKind::Str(tok.lexeme),
                    span: tok.span,
                }
            }
            TokenKind::CharLit => {
                self.bump();
                Pattern {
                    kind: PatternKind::Char(tok.lexeme),
                    span: tok.span,
                }
            }
            TokenKind::KwTrue => {
                self.bump();
                Pattern {
                    kind: PatternKind::Bool(true),
                    span: tok.span,
                }
            }
            TokenKind::KwFalse => {
                self.bump();
                Pattern {
                    kind: PatternKind::Bool(false),
                    span: tok.span,
                }
            }
            TokenKind::LParen => {
                let start = self.bump().span;
                let mut elems = Vec::new();
                while !self.at(TokenKind::RParen) && !self.at(TokenKind::Eof) {
                    elems.push(self.parse_pattern());
                    if self.eat(TokenKind::Comma).is_none() {
                        break;
                    }
                }
                let end = self.expect(TokenKind::RParen, "`)`").span;
                Pattern {
                    kind: PatternKind::Tuple(elems),
                    span: start.merge(&end),
                }
            }
            _ => {
                self.error_here(format!(
                    "Expected pattern, found {:?} ({:?}).",
                    tok.kind, tok.lexeme
                ));
                Pattern {
                    kind: PatternKind::Error,
                    span: tok.span,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::parse_file;

    #[test]
    fn parses_nested_generics_and_right_shift() {
        let src = "pub fn f(x: Option<Ref<Vec<u8>>>) -> u64 { return 16 >> 2 }\n";
        let res = parse_file("t.faro", src);
        assert!(res.diagnostics.is_empty(), "{:?}", res.diagnostics);
        assert_eq!(res.file.items.len(), 1);
    }

    #[test]
    fn parses_named_args_inout_closures_and_contracts() {
        let src = r#"
pub fn debit(inout acc: Account, amount: u64) -> u64 ! LedgerErr
uses [Clock]
contract {
    require amount > 0
    ensure result == old(acc.balance) - amount
    onfail acc.balance == old(acc.balance)
} {
    let v = Account(id: 1, balance: amount)
    let f = |x| x + 1
    return f(v.balance)
}
"#;
        let res = parse_file("debit.faro", src);
        assert!(res.diagnostics.is_empty(), "{:?}", res.diagnostics);
        assert_eq!(res.file.items.len(), 1);
    }

    #[test]
    fn recovers_and_reports_multiple_errors_in_one_file() {
        let src = "pub fn a() { let = 1 }\npub fn b() { return 2 }\npub fn c() { let = 3 }\n";
        let res = parse_file("multi.faro", src);
        assert!(res.diagnostics.len() >= 2, "{:?}", res.diagnostics);
        assert_eq!(res.file.items.len(), 3);
    }

    #[test]
    fn terminates_cleanly_on_malformed_struct_enum_and_trait() {
        let src = "struct S { 123 }\nenum E { 456 }\ntrait T { 789 }\n";
        let res = parse_file("bad.faro", src);
        assert!(!res.diagnostics.is_empty());
        assert_eq!(res.file.items.len(), 3);
    }
}
```

- [ ] **Step 5: Run tests to verify GREEN**

Run: `cargo test -p faro-syntax`
Expected: `test result: ok. 10 passed; 0 failed`.

- [ ] **Step 6: Commit**

```bash
git add crates/faro-syntax/src
git commit -m "feat(syntax): add fault-tolerant LL(1) parser and Rustism diagnostic hooks"
```

---

### Task 5: Speculative Syntax-Patch Verifier & Full `E_RUSTISM_*` Test Suite

**Files:**
- Modify: `crates/faro-syntax/src/rustisms.rs` (add `apply_edits` and `verify_syntax_patches` + unit tests for every `E_RUSTISM_*` code and speculative verification)
- Modify: `crates/faro-syntax/src/lib.rs` (add `parse_file_with_verified_patches`)

**Interfaces:**
- Consumes: `faro_syntax::parse_file`, `faro_diag::{Diagnostic, PatchEdit}`
- Produces:
  - `faro_syntax::rustisms::apply_edits(source: &str, edits: &[PatchEdit]) -> Option<String>`
  - `faro_syntax::rustisms::verify_syntax_patches(file_name: &str, source: &str, diagnostics: &mut [Diagnostic])`
  - `faro_syntax::parse_file_with_verified_patches(file_name: &str, source: &str) -> ParseResult`

- [ ] **Step 1: Add failing unit tests for speculative patch verification & all `E_RUSTISM_*` codes in `crates/faro-syntax/src/rustisms.rs`**

Append to `crates/faro-syntax/src/rustisms.rs`:

```rust
pub fn apply_edits(_source: &str, _edits: &[PatchEdit]) -> Option<String> {
    todo!()
}

pub fn verify_syntax_patches(_file_name: &str, _source: &str, _diagnostics: &mut [Diagnostic]) {
    todo!()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse_file_with_verified_patches;

    #[test]
    fn verifies_double_colon_patch_as_true() {
        let src = "pub fn f() -> Vec<u8> uses [Alloc] { return Vec::new() }\n";
        let res = parse_file_with_verified_patches("t.faro", src);
        assert_eq!(res.diagnostics.len(), 1);
        assert_eq!(res.diagnostics[0].code, "E_RUSTISM_DOUBLE_COLON");
        assert!(res.diagnostics[0].verified_patches[0].verified);
        assert!(res.diagnostics[0].verified_patches[0].blocked_by.is_none());
    }

    #[test]
    fn verifies_brace_struct_patch_as_true() {
        let src = "pub fn f() -> Account { return Account { id: 1, balance: 0 } }\n";
        let res = parse_file_with_verified_patches("t.faro", src);
        assert_eq!(res.diagnostics.len(), 1);
        assert_eq!(res.diagnostics[0].code, "E_RUSTISM_BRACE_STRUCT");
        assert!(res.diagnostics[0].verified_patches[0].verified);
    }

    #[test]
    fn marks_patch_blocked_when_other_error_remains() {
        let src = "pub fn bad(x: &u64) -> u64 { return *x }\n";
        let res = parse_file_with_verified_patches("t.faro", src);
        assert_eq!(res.diagnostics.len(), 2);
        assert_eq!(res.diagnostics[0].code, "E_RUSTISM_REF_BORROW");
        assert_eq!(res.diagnostics[1].code, "E_RUSTISM_DEREF");
        // Fixing only `&` still leaves `*x`, so verified=false with blocked_by
        assert!(!res.diagnostics[0].verified_patches[0].verified);
        assert!(res.diagnostics[0].verified_patches[0]
            .blocked_by
            .as_deref()
            .is_some_and(|b| b.contains("E_RUSTISM_DEREF")));
    }

    #[test]
    fn detects_all_remaining_rustism_codes() {
        let r_async = parse_file_with_verified_patches("a.faro", "pub async fn f() -> u64 { return 1 }\n");
        assert_eq!(r_async.diagnostics[0].code, "E_RUSTISM_ASYNC_FN");
        assert!(r_async.diagnostics[0].verified_patches[0].verified);

        let r_turbo = parse_file_with_verified_patches("b.faro", "pub fn f() -> Vec<u8> { return Vec::<u8>::new() }\n");
        let codes: Vec<_> = r_turbo.diagnostics.iter().map(|d| d.code.as_str()).collect();
        assert!(codes.contains(&"E_RUSTISM_TURBOFISH"), "{codes:?}");
        assert!(codes.contains(&"E_RUSTISM_DOUBLE_COLON"), "{codes:?}");

        let r_life = parse_file_with_verified_patches("c.faro", "pub fn f<'a>(x: &'a u8) -> u8 { return x }\n");
        assert!(r_life.diagnostics.iter().any(|d| d.code == "E_RUSTISM_LIFETIME"));

        let r_macro = parse_file_with_verified_patches("d.faro", "pub fn f() { println!(\"hi\") }\n");
        assert_eq!(r_macro.diagnostics[0].code, "E_RUSTISM_MACRO");

        let r_cast = parse_file_with_verified_patches("e.faro", "pub fn f(x: u32) -> u64 { return x as u64 }\n");
        assert_eq!(r_cast.diagnostics[0].code, "E_RUSTISM_AS_CAST");

        let r_dyn = parse_file_with_verified_patches("f.faro", "pub fn f(x: dyn Display) {}\n");
        assert_eq!(r_dyn.diagnostics[0].code, "E_RUSTISM_DYN_IMPL_TRAIT");
    }
}
```

Update `crates/faro-syntax/src/lib.rs` to export `parse_file_with_verified_patches`:

```rust
pub fn parse_file_with_verified_patches(file_name: &str, source: &str) -> ParseResult {
    let mut res = parse_file(file_name, source);
    rustisms::verify_syntax_patches(file_name, source, &mut res.diagnostics);
    res
}
```

- [ ] **Step 2: Run tests to verify RED**

Run: `cargo test -p faro-syntax`
Expected: FAIL with `not yet implemented`.

- [ ] **Step 3: Implement `apply_edits` and `verify_syntax_patches` in `crates/faro-syntax/src/rustisms.rs`**

Replace the two `todo!()` functions in `crates/faro-syntax/src/rustisms.rs` with:

```rust
pub fn apply_edits(source: &str, edits: &[PatchEdit]) -> Option<String> {
    if edits.is_empty() {
        return None;
    }
    let mut sorted: Vec<&PatchEdit> = edits.iter().collect();
    sorted.sort_by(|a, b| b.start.cmp(&a.start).then_with(|| b.end.cmp(&a.end)));

    let mut prev_start = source.len();
    let mut out = source.to_string();
    for edit in sorted {
        if edit.start > edit.end || edit.end > prev_start {
            return None;
        }
        if !out.is_char_boundary(edit.start) || !out.is_char_boundary(edit.end) {
            return None;
        }
        out.replace_range(edit.start..edit.end, &edit.replacement);
        prev_start = edit.start;
    }
    Some(out)
}

pub fn verify_syntax_patches(file_name: &str, source: &str, diagnostics: &mut [Diagnostic]) {
    for diag in diagnostics.iter_mut() {
        for patch in diag.verified_patches.iter_mut() {
            if patch.edits.is_empty() || patch.edits.iter().any(|e| e.file != file_name) {
                patch.verified = false;
                continue;
            }
            let Some(patched_src) = apply_edits(source, &patch.edits) else {
                patch.verified = false;
                patch.blocked_by = Some("Invalid or overlapping patch edit spans".into());
                continue;
            };
            let recheck = crate::parse_file(file_name, &patched_src);
            if recheck.diagnostics.is_empty() {
                patch.verified = true;
                patch.blocked_by = None;
            } else {
                let first = &recheck.diagnostics[0];
                patch.verified = false;
                patch.blocked_by = Some(format!(
                    "{} at {}:{}: {}",
                    first.code, first.span.file, first.span.start, first.message
                ));
            }
        }
    }
}
```

- [ ] **Step 4: Run tests to verify GREEN**

Run: `cargo test -p faro-syntax`
Expected: `test result: ok. 14 passed; 0 failed`.

- [ ] **Step 5: Commit**

```bash
git add crates/faro-syntax/src/rustisms.rs crates/faro-syntax/src/lib.rs
git commit -m "feat(syntax): add speculative syntax-patch verifier and E_RUSTISM_* tests"
```

---

### Task 6: Golden Corpus Integration Tests (`crates/faro-syntax/tests/corpus_tests.rs`)

**Files:**
- Create: `crates/faro-syntax/tests/corpus_tests.rs`

**Interfaces:**
- Consumes: `faro_syntax::{parse_file, parse_file_with_verified_patches}`, `spec/examples/valid/*.faro`, `spec/examples/invalid/*.faro`, `spec/std/phase0a_prelude.faro`, `spec/ai-primer.md`.
- Produces: Integration test suite proving 100% parity between the Rust LL(1) parser and the Plan 1 EBNF golden corpus.

- [ ] **Step 1: Write `crates/faro-syntax/tests/corpus_tests.rs`**

Create `crates/faro-syntax/tests/corpus_tests.rs`:

```rust
use faro_syntax::{parse_file, parse_file_with_verified_patches};
use std::fs;
use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

fn collect_faro_files(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", dir.display()))
        .map(|entry| entry.unwrap().path())
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("faro"))
        .collect();
    out.sort();
    out
}

#[test]
fn parses_all_valid_spec_examples_with_zero_diagnostics() {
    let dir = repo_root().join("spec/examples/valid");
    let files = collect_faro_files(&dir);
    assert!(files.len() >= 10, "expected >= 10 valid examples");
    for path in files {
        let src = fs::read_to_string(&path).unwrap();
        let name = path.file_name().unwrap().to_string_lossy();
        let res = parse_file(&name, &src);
        assert!(
            res.diagnostics.is_empty(),
            "unexpected diagnostics in {name}: {:#?}",
            res.diagnostics
        );
        assert!(!res.file.items.is_empty(), "{name} parsed zero items");
    }
}

#[test]
fn parses_phase0a_prelude_with_zero_diagnostics() {
    let path = repo_root().join("spec/std/phase0a_prelude.faro");
    let src = fs::read_to_string(&path).unwrap();
    let res = parse_file("phase0a_prelude.faro", &src);
    assert!(
        res.diagnostics.is_empty(),
        "unexpected diagnostics in phase0a_prelude.faro: {:#?}",
        res.diagnostics
    );
    assert!(res.file.items.len() >= 20);
}

#[test]
fn parses_all_faro_blocks_in_ai_primer() {
    let path = repo_root().join("spec/ai-primer.md");
    let md = fs::read_to_string(&path).unwrap();
    let mut blocks = Vec::new();
    let mut in_faro = false;
    let mut buf = String::new();
    for line in md.lines() {
        if !in_faro && line.trim_end() == "```faro" {
            in_faro = true;
            buf.clear();
        } else if in_faro && line.trim_end() == "```" {
            in_faro = false;
            blocks.push(buf.clone());
        } else if in_faro {
            buf.push_str(line);
            buf.push('\n');
        }
    }
    assert!(!blocks.is_empty(), "expected at least one ```faro block");
    for (idx, code) in blocks.iter().enumerate() {
        let name = format!("ai-primer-block-{idx}.faro");
        let res = parse_file(&name, code);
        assert!(
            res.diagnostics.is_empty(),
            "unexpected diagnostics in {name}: {:#?}",
            res.diagnostics
        );
    }
}

#[test]
fn rejects_all_invalid_rustism_examples_with_dedicated_codes() {
    let dir = repo_root().join("spec/examples/invalid");
    let expected = [
        ("01_rust_ref_borrow.faro", "E_RUSTISM_REF_BORROW"),
        ("02_rust_brace_struct.faro", "E_RUSTISM_BRACE_STRUCT"),
        ("03_rust_turbofish.faro", "E_RUSTISM_TURBOFISH"),
        ("04_rust_async_fn.faro", "E_RUSTISM_ASYNC_FN"),
    ];
    for (file, expected_code) in expected {
        let path = dir.join(file);
        let src = fs::read_to_string(&path).unwrap();
        let res = parse_file_with_verified_patches(file, &src);
        assert!(
            res.diagnostics.iter().any(|d| d.code == expected_code),
            "expected {expected_code} for {file}, got: {:#?}",
            res.diagnostics
        );
    }
}
```

- [ ] **Step 2: Run integration tests**

Run: `cargo test -p faro-syntax --test corpus_tests`
Expected: `test result: ok. 4 passed; 0 failed`.

- [ ] **Step 3: Commit**

```bash
git add crates/faro-syntax/tests/corpus_tests.rs
git commit -m "test(syntax): add golden corpus integration tests against spec examples and primer"
```

---

### Task 7: `faro-cli` Binary (`faro check --json` & `faro spec --ai`) + End-to-End Tests

**Files:**
- Modify: `Cargo.toml` (add `crates/faro-cli` to workspace members)
- Create: `crates/faro-cli/Cargo.toml`
- Create: `crates/faro-cli/src/main.rs`
- Create: `crates/faro-cli/tests/cli_tests.rs`

**Interfaces:**
- Consumes: `faro_diag::CheckReport`, `faro_syntax::parse_file_with_verified_patches`, `spec/ai-primer.md` (via `include_str!`).
- Produces: Binary `faro` supporting:
  - `faro check [--json] <file_or_dir>...` (exit `0` on clean check, `1` on diagnostics, `2` on CLI usage/IO error)
  - `faro spec --ai` (prints embedded `spec/ai-primer.md`, exit `0`)
  - `faro --version` / `faro --help`

- [ ] **Step 1: Add `crates/faro-cli` to workspace `Cargo.toml` and create `crates/faro-cli/Cargo.toml`**

Update root `Cargo.toml`:

```toml
[workspace]
resolver = "2"
members = [
    "crates/faro-diag",
    "crates/faro-syntax",
    "crates/faro-cli",
]
```

Create `crates/faro-cli/Cargo.toml`:

```toml
[package]
name = "faro-cli"
version = "0.1.0"
edition = "2021"

[[bin]]
name = "faro"
path = "src/main.rs"

[dependencies]
faro-diag = { path = "../faro-diag" }
faro-syntax = { path = "../faro-syntax" }
```

- [ ] **Step 2: Write failing end-to-end CLI tests in `crates/faro-cli/tests/cli_tests.rs` + minimal `main.rs` stub**

Create `crates/faro-cli/src/main.rs`:

```rust
fn main() {
    std::process::exit(2);
}
```

Create `crates/faro-cli/tests/cli_tests.rs`:

```rust
use std::path::{Path, PathBuf};
use std::process::Command;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

fn faro_bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_faro"))
}

#[test]
fn check_json_succeeds_on_valid_corpus_and_meets_latency_budget() {
    let valid_dir = repo_root().join("spec/examples/valid");
    let out = faro_bin()
        .args(["check", "--json", valid_dir.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(stdout.starts_with(r#"{"ok":true,"elapsed_ms":"#), "{stdout}");
    assert!(stdout.ends_with(r#","diagnostics":[]}"#) || stdout.trim_end().ends_with(r#","diagnostics":[]}"#), "{stdout}");

    // Single-file latency check (< 50ms target)
    let single = repo_root().join("spec/examples/valid/06_kernel_uart.faro");
    let out_single = faro_bin()
        .args(["check", "--json", single.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(out_single.status.code(), Some(0));
    let s = String::from_utf8(out_single.stdout).unwrap();
    let ms_str = s
        .split(r#""elapsed_ms":"#)
        .nth(1)
        .unwrap()
        .split(',')
        .next()
        .unwrap();
    let ms: u64 = ms_str.parse().unwrap();
    assert!(ms < 50, "expected single-file check < 50ms, got {ms}ms");
}

#[test]
fn check_json_reports_rustism_with_verified_patch_and_exit_1() {
    let invalid = repo_root().join("spec/examples/invalid/02_rust_brace_struct.faro");
    let out = faro_bin()
        .args(["check", "--json", invalid.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(stdout.contains(r#""ok":false"#), "{stdout}");
    assert!(stdout.contains(r#""code":"E_RUSTISM_BRACE_STRUCT""#), "{stdout}");
    assert!(stdout.contains(r#""verified":true"#), "{stdout}");
}

#[test]
fn spec_ai_prints_embedded_primer() {
    let out = faro_bin().args(["spec", "--ai"]).output().unwrap();
    assert_eq!(out.status.code(), Some(0));
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(stdout.contains("# Faro Language Primer"));
    assert!(stdout.contains("Rust \"False Friends\""));
}

#[test]
fn check_returns_exit_2_on_missing_path() {
    let out = faro_bin()
        .args(["check", "--json", "/nonexistent/does_not_exist.faro"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
}
```

- [ ] **Step 3: Run tests to verify RED**

Run: `cargo test -p faro-cli`
Expected: FAIL (exit code 2 on valid corpus / `spec --ai` / invalid file).

- [ ] **Step 4: Implement `crates/faro-cli/src/main.rs`**

Replace `crates/faro-cli/src/main.rs` with:

```rust
use faro_diag::{CheckReport, Diagnostic};
use faro_syntax::parse_file_with_verified_patches;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

const AI_PRIMER: &str = include_str!("../../../spec/ai-primer.md");

fn print_usage() {
    eprintln!(
        "Usage:\n  faro check [--json] <file_or_dir>...\n  faro spec --ai\n  faro --version\n  faro --help"
    );
}

fn collect_faro_paths(input: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    if !input.exists() {
        return Err(format!("Path does not exist: {}", input.display()));
    }
    if input.is_file() {
        out.push(input.to_path_buf());
        return Ok(());
    }
    let mut entries: Vec<PathBuf> = fs::read_dir(input)
        .map_err(|e| format!("Failed to read directory {}: {e}", input.display()))?
        .map(|res| res.map(|e| e.path()))
        .collect::<Result<_, _>>()
        .map_err(|e| format!("Failed to iterate {}: {e}", input.display()))?;
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect_faro_paths(&path, out)?;
        } else if path.extension().and_then(|s| s.to_str()) == Some("faro") {
            out.push(path);
        }
    }
    Ok(())
}

fn run_check(args: &[String]) -> ExitCode {
    let mut json_mode = false;
    let mut inputs: Vec<PathBuf> = Vec::new();
    for arg in args {
        if arg == "--json" {
            json_mode = true;
        } else if arg.starts_with('-') {
            eprintln!("Unknown option for `faro check`: {arg}");
            print_usage();
            return ExitCode::from(2);
        } else {
            inputs.push(PathBuf::from(arg));
        }
    }
    if inputs.is_empty() {
        eprintln!("`faro check` requires at least one file or directory.");
        print_usage();
        return ExitCode::from(2);
    }

    let mut files = Vec::new();
    for input in &inputs {
        if let Err(err) = collect_faro_paths(input, &mut files) {
            eprintln!("error: {err}");
            return ExitCode::from(2);
        }
    }
    if files.is_empty() {
        eprintln!("error: no `.faro` files found in specified path(s).");
        return ExitCode::from(2);
    }

    let start = Instant::now();
    let mut all_diags: Vec<Diagnostic> = Vec::new();
    for path in &files {
        let source = match fs::read_to_string(path) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("error: failed to read {}: {e}", path.display());
                return ExitCode::from(2);
            }
        };
        let display_name = path.to_string_lossy().to_string();
        let res = parse_file_with_verified_patches(&display_name, &source);
        all_diags.extend(res.diagnostics);
    }
    let elapsed_ms = start.elapsed().as_millis() as u64;
    let ok = all_diags.is_empty();

    if json_mode {
        let report = CheckReport {
            ok,
            elapsed_ms,
            diagnostics: all_diags,
        };
        println!("{}", report.to_json());
    } else if ok {
        println!("OK: checked {} file(s) in {elapsed_ms}ms", files.len());
    } else {
        for d in &all_diags {
            eprintln!(
                "{} [{}] {}:{}-{}: {}",
                d.severity.as_str(),
                d.code,
                d.span.file,
                d.span.start,
                d.span.end,
                d.message
            );
        }
    }

    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let Some(cmd) = args.first().map(String::as_str) else {
        print_usage();
        return ExitCode::from(2);
    };

    match cmd {
        "check" => run_check(&args[1..]),
        "spec" => {
            if args.get(1).map(String::as_str) == Some("--ai") && args.len() == 2 {
                print!("{AI_PRIMER}");
                ExitCode::SUCCESS
            } else {
                eprintln!("Usage: faro spec --ai");
                ExitCode::from(2)
            }
        }
        "--version" | "-V" => {
            println!("faro 0.1.0 (spec v0.2)");
            ExitCode::SUCCESS
        }
        "--help" | "-h" => {
            print_usage();
            ExitCode::SUCCESS
        }
        other => {
            eprintln!("Unknown subcommand: {other}");
            print_usage();
            ExitCode::from(2)
        }
    }
}
```

- [ ] **Step 5: Run full workspace test suite and CLI smoke commands**

Run: `cargo test --workspace && cargo run --quiet -p faro-cli -- check --json spec/examples/valid spec/std/phase0a_prelude.faro`
Expected:
- All unit & integration tests across `faro-diag`, `faro-syntax`, and `faro-cli` PASS (0 failures, 0 warnings).
- CLI prints `{"ok":true,"elapsed_ms":...,"diagnostics":[]}` and exits `0`.

- [ ] **Step 6: Commit**

```bash
git add Cargo.toml crates/faro-cli
git commit -m "feat(cli): add faro check --json and faro spec --ai binary"
```

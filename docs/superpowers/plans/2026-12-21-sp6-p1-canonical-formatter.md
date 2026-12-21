# SP6 Plan 1: Canonical Formatter (`crates/faro-fmt`) & `faro fmt` CLI (§13.9)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build the zero-dependency canonical Faro formatter (`crates/faro-fmt`) and `faro fmt [--check] [--stdout] <file_or_dir>...` CLI subcommand, verified for lossless comment preservation, AST/typecheck preservation, and strict `fmt(fmt(x)) == fmt(x)` idempotency across every valid `.faro` file in the repository (§13.9).

**Architecture:** `faro-fmt` parses input with `faro_syntax::parse_file` first (refusing to reformat files with syntax errors), extracts a lossless stream of tokens + line/doc/nested-block comments + blank-line boundaries, and renders canonical 4-space-indented Faro source with deterministic spacing around keywords, operators, punctuation, generics (`<T>`), closures (`|x|`), ranges (`0..n`), attributes (`@repr(C)`), contracts, and blocks. `faro-cli` exposes `faro fmt [--check] [--stdout] <file_or_dir>...`.

**Tech Stack:** Rust 2021 stdlib only (`crates/faro-fmt`, `crates/faro-syntax`, `crates/faro-diag`, `crates/faro-cli`).

## Global Constraints

- Zero third-party Rust crates across all workspace crates.
- Refuses to format files with lex/parse errors (returns diagnostics cleanly, exit `1` in CLI without modifying files).
- Preserves 100% of `//`, `///`, and nested `/* ... */` comments verbatim.
- Strictly idempotent (`format_source(format_source(src)) == format_source(src)`) and parse/check-preserving across every valid `.faro` file in `spec/`, `bench/phase0a/`, `bench/phase0b/`, and `bench/audit_study/`.
- Clean old build artifacts (`cargo clean`) after final verification.
- `cargo fmt --all -- --check`, `RUSTFLAGS="-D warnings" cargo test --workspace --locked`, and `cargo clippy --workspace --all-targets --locked -- -D warnings` must all pass cleanly.

---

### File Structure

- Modify: `Cargo.toml` — add `"crates/faro-fmt"` to workspace `members`.
- Create: `crates/faro-fmt/Cargo.toml` — zero external deps; depends on `faro-diag`, `faro-syntax` (plus `faro-check` in `[dev-dependencies]` for full corpus round-trip verification).
- Create: `crates/faro-fmt/src/lib.rs` — public API (`FormatOptions`, `FormatResult`, `format_source`, `check_formatted`) and lossless comment/token scanner + canonical formatter engine.
- Create: `crates/faro-fmt/tests/fmt_corpus_tests.rs` — idempotency, comment-preservation, and parse/check round-trip tests across all 90+ `.faro` files in the repository.
- Modify: `crates/faro-cli/Cargo.toml`, `Cargo.lock`, `crates/faro-cli/src/main.rs`, `crates/faro-cli/tests/cli_tests.rs` — wire `faro fmt [--check] [--stdout] <file_or_dir>...`.

---

### Task 1: `crates/faro-fmt` Core Canonical Formatter & Lossless Comment Preservation

**Files:**
- Modify: `Cargo.toml`
- Create: `crates/faro-fmt/Cargo.toml`
- Create: `crates/faro-fmt/src/lib.rs`

**Interfaces:**
- Produces:
  - `faro_fmt::FormatOptions { pub indent_width: usize }` (default `4`)
  - `faro_fmt::FormatResult { pub formatted: String, pub changed: bool }`
  - `faro_fmt::format_source(file_name: &str, source: &str, opts: &FormatOptions) -> Result<FormatResult, Vec<Diagnostic>>`
  - `faro_fmt::check_formatted(file_name: &str, source: &str, opts: &FormatOptions) -> Result<bool, Vec<Diagnostic>>`

- [ ] **Step 1: Scaffold `crates/faro-fmt` in workspace `Cargo.toml` and `crates/faro-fmt/Cargo.toml`**
  - Add `"crates/faro-fmt"` to `Cargo.toml` `members`.
  - Add zero-external-dep `crates/faro-fmt/Cargo.toml` (`faro-diag`, `faro-syntax`, dev-dep `faro-check`).

- [ ] **Step 2: Implement lossless comment+token scanner and canonical formatter in `crates/faro-fmt/src/lib.rs`**
  - First run `faro_syntax::parse_file(file_name, source)`; if `!res.diagnostics.is_empty()`, return `Err(res.diagnostics)` immediately.
  - Scan raw tokens (ignoring virtual semicolons synthesized by the lexer, keeping real `;` only when multiple statements share a line or preserving clean newline separation!) interleaved with `LineComment` (`//`, `///`), `BlockComment` (nested `/* ... */`), and `Newline` counts (collapsing `>= 2` consecutive blank lines to a single blank line).
  - Canonical formatting rules:
    - 4-space indentation tracked across `{ ... }`, multiline `(...)`, and multiline `[...]`.
    - Accurate context-sensitive spacing for:
      - `<` / `>` as generic brackets (`Vec<T>`, `Result<T, E>`, `Option<Slice<u8>>`, `fn foo<T>(...)`) vs binary comparison operators (`a < b`, `x > 0`, `a << 1`, `a >> 1`) — no spaces inside generic `<T>`!
      - `|` as closure parameter delimiters (`|| expr`, `|x| expr`, `|a, b| { ... }`, `|inout x| ...`) vs bitwise OR (`a | b`) / error union (`ErrA | ErrB`)!
      - Unary `-` / `!` vs binary `-` / `!` (fail union `-> T ! E` has spaces around `!`, unary `!cond` has no space!).
      - Range `..` (no spaces: `0..n`), member access `.` (no spaces: `a.b`, `.await`), `?` postfix (no space before `?`), attributes (`@repr(C)`, `@export("C")`, `@align(16)` — no space after `@`).
      - Trailing whitespace stripped, single `\n` at EOF (empty/whitespace-only files format to `""`).
    - Inline trailing comments (`code // comment`) preserved with 1 space before `//` (or preserved cleanly on the same line); standalone comments aligned to current indentation level.
  - Add comprehensive unit tests in `crates/faro-fmt/src/lib.rs` covering every syntax construct, generics, closures, error unions, attributes, comments, contracts, and syntax-error rejection.

- [ ] **Step 3: Verify & commit**
  - Run `cargo test -p faro-fmt` once to update `Cargo.lock`, then verify `cargo fmt --all -- --check && RUSTFLAGS="-D warnings" cargo test -p faro-fmt --locked && cargo clippy -p faro-fmt --all-targets --locked -- -D warnings`.
  - Commit: `feat(fmt): add canonical lossless faro-fmt crate`

---

### Task 2: `faro fmt` CLI Subcommand (`--check`, `--stdout`)

**Files:**
- Modify: `crates/faro-cli/Cargo.toml`
- Modify: `Cargo.lock`
- Modify: `crates/faro-cli/src/main.rs`
- Modify: `crates/faro-cli/tests/cli_tests.rs`

**Interfaces:**
- Produces:
  - CLI: `faro fmt [--check] [--stdout] <file_or_dir>...`
  - Default mode: formats `.faro` files in place (writing only when `changed == true`).
  - `--check`: does not write files; prints unformatted file paths to stderr and exits `1` if any file needs formatting, `0` if all formatted.
  - `--stdout`: prints formatted source to stdout (for single-file piping/editor integration; rejects `--check --stdout` or multiple files with `--stdout` cleanly with exit `2`).

- [ ] **Step 1: Wire `faro-fmt` into `crates/faro-cli` and implement `cmd_fmt`**
  - Update `USAGE` and dispatch `"fmt" => cmd_fmt(&args[1..])`.
  - Support `--check`, `--stdout`, reject unknown options / missing inputs / incompatible `--check --stdout` with exit `2`.
  - On syntax errors in any input file, print diagnostics to stderr and exit `1` without modifying files.

- [ ] **Step 2: Add CLI tests in `crates/faro-cli/tests/cli_tests.rs` & commit**
  - Test `faro fmt --stdout` on unformatted Faro source -> prints canonical output, original file untouched.
  - Test `faro fmt --check` returns exit `1` on unformatted file, then `faro fmt <file>` rewrites in place, then `faro fmt --check` returns exit `0`!
  - Test `faro fmt` on a file with syntax errors returns exit `1` and leaves file untouched.
  - Test CLI usage errors (`--check --stdout`, unknown option, missing path -> exit `2`).
  - Run `cargo test -p faro-cli` once to update `Cargo.lock`, then verify `cargo fmt --all -- --check && RUSTFLAGS="-D warnings" cargo test -p faro-fmt -p faro-cli --locked && cargo clippy -p faro-fmt -p faro-cli --all-targets --locked -- -D warnings`.
  - Commit: `feat(cli): add faro fmt [--check] [--stdout] subcommand`

---

### Task 3: Full-Repo EBNF Round-Trip, Comment-Preservation, & Idempotency Verification Suite (§13.9)

**Files:**
- Create: `crates/faro-fmt/tests/fmt_corpus_tests.rs`
- Modify: `crates/faro-fmt/src/lib.rs` (any formatting edge cases surfaced by real corpus files)

**Interfaces:**
- Verifies EVERY `.faro` file across `spec/examples/valid/`, `spec/std/phase0a_prelude.faro`, `bench/phase0a/references/faro/`, `bench/phase0b/references/faro/`, `bench/phase0b/tests/`, and `bench/audit_study/faro/` (90+ files!).

- [ ] **Step 1: Write `crates/faro-fmt/tests/fmt_corpus_tests.rs`**
  - Dynamically discover all `.faro` files across `spec/examples/valid`, `spec/std`, `bench/phase0a/references/faro`, `bench/phase0b/references/faro`, `bench/phase0b/tests`, and `bench/audit_study/faro` (asserting >= 90 files discovered!).
  - For EVERY SINGLE FILE:
    1. `let r1 = format_source(&name, &src, &FormatOptions::default()).unwrap();`
    2. **Strict Idempotency**: `let r2 = format_source(&name, &r1.formatted, &FormatOptions::default()).unwrap();` -> assert `r2.formatted == r1.formatted && !r2.changed`!
    3. **Parse Preservation**: `faro_syntax::parse_file(&name, &r1.formatted)` has `0` diagnostics!
    4. **Lossless Comment Preservation**: extract all `//` and `/* ... */` comment payloads from `src` and `r1.formatted` and assert exact sequence equality!
  - Additionally, for all self-contained checkable files (`spec/examples/valid/` + all 30 Phase 0b `(ref, test)` pairs + all 4 `audit_study` modules): assert `faro_check::check_workspace_detailed` on the formatted sources passes with `0` diagnostics!
  - Fix any formatting edge cases discovered by the 90+ file corpus!

- [ ] **Step 2: Run full workspace verification & commit**
  - Run `cargo fmt --all -- --check && RUSTFLAGS="-D warnings" cargo test --workspace --locked --quiet && cargo clippy --workspace --all-targets --locked -- -D warnings`.
  - Commit: `test(fmt): verify full-repo EBNF round-trip, comment preservation, and idempotency`

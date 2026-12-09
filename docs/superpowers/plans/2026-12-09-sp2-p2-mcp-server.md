# SP2 Plan 2: AI-Native MCP Server (`crates/faro-mcp` + `faro mcp`)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Deliver the §10.4 **`faro mcp`** stdio JSON-RPC 2.0 Model Context Protocol server (`crates/faro-mcp` + CLI `faro mcp [--root <dir>]`) exposing all 6 AI-native compiler tools (`query_audit`, `std_lookup`, `speculative_check`, `blast_radius`, `explain`, `run_contracts`) with zero third-party Rust crates.

**Architecture:**
- `crates/faro-mcp` (pure Rust 2021 stdlib + workspace crates `faro-audit`, `faro-check`, `faro-diag`, `faro-syntax`, `faro-types`):
  - `src/json.rs`: Strict RFC 8259 JSON DOM, parser (including `\uXXXX` + UTF-16 surrogate pairs, depth limit), and deterministic serializer reusing `faro_diag::escape_json_str`.
  - `src/explain.rs`: Complete diagnostic encyclopedia for all 77 compiler `E_*` codes (rule summary, valid/invalid examples, suggestions on unknown code).
  - `src/std_lookup.rs`: Prelude & primitive symbol lookup backed directly by `spec/std/phase0a_prelude.faro` + `faro-types` (`SymbolTable`, `type_props`).
  - `src/tools.rs`: Workspace loader + all 6 §10.4 tool handlers (`query_audit`, `std_lookup`, `speculative_check` strictly in-memory, `blast_radius` call-graph + capability chains + affected contracts, `explain`, `run_contracts` contract-extraction bridge ready for SP2 Plan 4 Tier 2).
  - `src/server.rs`: Stdio JSON-RPC 2.0 transport supporting both newline-delimited JSON (MCP stdio standard) and `Content-Length` framing, implementing `initialize`, `notifications/initialized`, `ping`, `tools/list`, and `tools/call`.
- `crates/faro-cli` wires `faro mcp [--root <dir>]` and tests live subprocess stdio JSON-RPC interaction end-to-end.

**Tech Stack:** Pure Rust 2021 stdlib only (zero third-party crates).

**Global Constraints:**
- Zero third-party Rust crates across the entire workspace.
- `speculative_check` MUST NEVER modify any file on disk.
- All tool responses MUST be deterministic and strictly valid JSON-RPC 2.0.
- `cargo fmt --all -- --check`, `RUSTFLAGS="-D warnings" cargo test --workspace --locked`, and `cargo clippy --workspace --all-targets --locked -- -D warnings` MUST stay clean.

---

### Task 1: RFC 8259 JSON Codec & `crates/faro-mcp` Crate Scaffold

**Files:**
- Modify: `Cargo.toml` (add `crates/faro-mcp` to `[workspace].members`)
- Modify: `Cargo.lock`
- Create: `crates/faro-mcp/Cargo.toml`
- Create: `crates/faro-mcp/src/json.rs`
- Create: `crates/faro-mcp/src/lib.rs`

**Interfaces:**
- `crates/faro-mcp/src/json.rs`:
  - `pub enum Json { Null, Bool(bool), Int(i64), Float(f64), Str(String), Array(Vec<Json>), Object(BTreeMap<String, Json>) }`
  - `pub fn parse_json(input: &str) -> Result<Json, String>` (strict RFC 8259: `\uXXXX` including UTF-16 surrogate pairs, rejects trailing tokens/leading zeros/control chars, max nesting depth 128)
  - `Json::to_json_string(&self) -> String` (uses `faro_diag::escape_json_str`; deterministic `BTreeMap` key order)
  - Ergonomic helpers: `as_obj()`, `as_array()`, `as_str()`, `as_i64()`, `as_u64()`, `as_bool()`, `get(key)`

- [ ] **Step 1: Add `crates/faro-mcp` to workspace `Cargo.toml`, create `crates/faro-mcp/Cargo.toml`, and write failing unit tests in `crates/faro-mcp/src/json.rs`**
- [ ] **Step 2: Implement `crates/faro-mcp/src/json.rs` and `crates/faro-mcp/src/lib.rs`, updating `Cargo.lock`**
- [ ] **Step 3: Verify `cargo fmt`, `RUSTFLAGS="-D warnings" cargo test --workspace --locked`, and `cargo clippy --workspace --all-targets --locked -- -D warnings`**
- [ ] **Step 4: Commit Task 1**

---

### Task 2: `explain(code)` Encyclopedia & `std_lookup(symbol)` Tool

**Files:**
- Create: `crates/faro-mcp/src/explain.rs`
- Create: `crates/faro-mcp/src/std_lookup.rs`
- Modify: `crates/faro-mcp/src/lib.rs` (export `pub mod explain; pub mod std_lookup;`)

**Interfaces:**
- `crates/faro-mcp/src/explain.rs`:
  - `pub struct ErrorExplanation { pub code: &'static str, pub category: &'static str, pub title: &'static str, pub rule: &'static str, pub bad_example: &'static str, pub good_example: &'static str }`
  - `pub fn explain_code(code: &str) -> Option<&'static ErrorExplanation>`
  - `pub fn suggest_codes(query: &str) -> Vec<&'static str>`
  - `pub fn all_codes() -> Vec<&'static str>`
  - Covers ALL 77 real compiler `E_*` diagnostic codes (lex, syntax, all 10 `E_RUSTISM_*`, symbols, types, value forms, error sets, contracts, capabilities, ownership, exclusivity, views, `unique` linearity).
- `crates/faro-mcp/src/std_lookup.rs`:
  - `pub struct StdSymbolDoc { pub symbol: String, pub kind: String, pub signature: String, pub value_form: Option<String>, pub sendable: Option<bool>, pub uses: Vec<String>, pub notes: String }`
  - `pub fn lookup_std_symbol(query: &str) -> Vec<StdSymbolDoc>`
  - Indexes `include_str!("../../../spec/std/phase0a_prelude.faro")` via `faro-syntax` + `faro-types` (`check_single_file`) plus built-in primitives/methods (`u64.from_u32`, `u64.to_string`, `i32.to_string`, `u32.to_string`, `assert`, `size_of`, `align_of`, `task.scope`, etc.), supporting exact lookup (`"Vec.push"`, `"Store"`, `"Ui.signal"`, `"ui.button"`), type-level listing (`"Vec"` returns `Vec` + all `Vec.*` methods), and case-insensitive substring/prefix fallback.

- [ ] **Step 1: Write failing unit tests in `explain.rs` (checking all 77 codes exist, non-empty rule & bad/good examples, unknown-code suggestions) and `std_lookup.rs` (checking `Vec.push`, `Store`, `Ui.signal`, `ui.button`, `str.slice`, `String.fmt`, `u64.from_u32`, unknown query)**
- [ ] **Step 2: Implement `explain.rs` and `std_lookup.rs`**
- [ ] **Step 3: Verify `cargo fmt`, `RUSTFLAGS="-D warnings" cargo test -p faro-mcp`, `clippy`**
- [ ] **Step 4: Commit Task 2**

---

### Task 3: Workspace Tools (`query_audit`, `speculative_check`, `blast_radius`, `run_contracts`)

**Files:**
- Create: `crates/faro-mcp/src/tools.rs`
- Modify: `crates/faro-mcp/src/lib.rs` (export `pub mod tools;`)

**Interfaces:**
- `pub struct McpWorkspace { root: PathBuf }`
  - Deterministic `.faro` file discovery + path normalization (preventing path traversal outside `root` unless explicit path allowed, normalizing relative paths cleanly).
- `pub fn call_tool(ws: &McpWorkspace, name: &str, args: &Json) -> Result<Json, ToolError>`:
  1. `query_audit`: `{ "module": "<rel_or_abs_path_or_dir>", "show_private"?: bool }` -> runs `faro_audit::audit_workspace`, returns `{ "ok", "text", "audit": <parsed AuditReport JSON> }`.
  2. `std_lookup`: `{ "symbol": "<query>" }` -> returns `{ "query", "matches": [...] }`.
  3. `speculative_check`: `{ "edits": [ { "file": "...", "content": "..." } | { "file": "...", "start": N, "end": M, "replacement": "..." } ], "paths"?: [...] }` -> loads base workspace files into memory, applies full-content or span-based edits (`faro_syntax::rustisms::apply_edits`) strictly in memory, runs `faro_check::check_workspace`, returns `{ "ok", "elapsed_ms", "diagnostics": [...] }`.
  4. `blast_radius`: `{ "symbol": "<fn | Type | Type.method | Cap | Cap.op>", "paths"?: [...] }` -> runs `faro_check::check_workspace_detailed`, scans all AST items/bodies to compute:
     - `direct_callers` / `direct_references` (`file`, `start`, `end`, `enclosing_fn`, `kind`)
     - `transitive_callers` (fixed-point reverse call graph)
     - `capability_chains` (caller -> callee chains with declared/inferred `uses`)
     - `affected_contracts` (functions/structs whose `contract` or `invariant` references or transitively depends on `symbol`).
  5. `explain`: `{ "code": "E_..." }` -> returns full explanation JSON or `{ "found": false, "suggestions": [...] }`.
  6. `run_contracts`: `{ "symbol": "<fn | Type | Type.method>", "paths"?: [...] }` -> runs `faro_audit::audit_workspace`, locates the target symbol's contracts/invariants and verification status, returns `{ "found", "symbol", "status": "tier2_pending_mir", "contracts": ..., "invariants": ..., "note": "Tier 2 MIR property/mutation execution will be enabled in SP2 Plan 4." }`.

- [ ] **Step 1: Write failing unit tests in `crates/faro-mcp/src/tools.rs`** covering all 6 tools (including verifying `speculative_check` fixes an `E_MISSING_INOUT` or exposes an `E_CAP_MISSING` without modifying disk files, and `blast_radius` tracing multi-file callers, capability chains, and affected contracts!).
- [ ] **Step 2: Implement `crates/faro-mcp/src/tools.rs`**
- [ ] **Step 3: Verify `cargo fmt`, `RUSTFLAGS="-D warnings" cargo test -p faro-mcp`, `clippy`**
- [ ] **Step 4: Commit Task 3**

---

### Task 4: Stdio JSON-RPC 2.0 Server (`server.rs`) & Integration Tests

**Files:**
- Create: `crates/faro-mcp/src/server.rs`
- Modify: `crates/faro-mcp/src/lib.rs` (export `pub mod server;`)
- Create: `crates/faro-mcp/tests/mcp_tests.rs`

**Interfaces:**
- `pub fn serve_stdio<R: BufRead, W: Write>(reader: R, writer: W, root: PathBuf) -> std::io::Result<()>`
- `pub fn handle_message(ws: &McpWorkspace, msg: &Json) -> Option<Json>`
- Protocol methods:
  - `initialize` -> `{ "protocolVersion": "2025-03-26", "capabilities": { "tools": {} }, "serverInfo": { "name": "faro-mcp", "version": "0.1.0" } }`
  - `notifications/initialized` -> `None` (notification)
  - `ping` -> `{}`
  - `tools/list` -> `{ "tools": [ ...all 6 tools with name, description, inputSchema... ] }`
  - `tools/call` -> `{ "content": [{ "type": "text", "text": "..." }], "structuredContent": <Json>, "isError": false|true }`
- Framing: automatically detects `Content-Length: N\r\n\r\n` vs newline-delimited JSON-RPC lines, responding in matching framing (default newline-delimited JSON for MCP stdio).
- Integration tests in `crates/faro-mcp/tests/mcp_tests.rs` test full multi-turn JSON-RPC sessions (both newline-delimited and `Content-Length` framed), all 6 tools, notifications, and error codes (`-32700`, `-32600`, `-32601`, `-32602`).

- [ ] **Step 1: Write failing integration tests in `crates/faro-mcp/tests/mcp_tests.rs`**
- [ ] **Step 2: Implement `crates/faro-mcp/src/server.rs`**
- [ ] **Step 3: Verify `cargo fmt`, `RUSTFLAGS="-D warnings" cargo test -p faro-mcp`, `clippy`**
- [ ] **Step 4: Commit Task 4**

---

### Task 5: Wire `faro mcp` into `faro-cli`, End-to-End Subprocess Tests & Final Review

**Files:**
- Modify: `crates/faro-cli/Cargo.toml` (add `faro-mcp = { path = "../faro-mcp" }`)
- Modify: `Cargo.lock`
- Modify: `crates/faro-cli/src/main.rs` (add `faro mcp [--root <dir>]` + `USAGE`)
- Modify: `crates/faro-cli/tests/cli_tests.rs` (live subprocess stdio MCP session tests)

**Interfaces:**
- `faro mcp [--root <dir>]`: starts stdio JSON-RPC MCP server rooted at `<dir>` (defaults to `std::env::current_dir()`). Rejects unknown flags or missing/non-directory `--root` with exit code `2` + usage on stderr.

- [ ] **Step 1: Wire `faro-mcp` into `crates/faro-cli/Cargo.toml`, `Cargo.lock`, and `crates/faro-cli/src/main.rs`**
- [ ] **Step 2: Add live subprocess stdio JSON-RPC tests in `crates/faro-cli/tests/cli_tests.rs`** (spawning `faro mcp --root <tmp>`, sending `initialize`, `tools/list`, `query_audit`, `std_lookup`, `speculative_check` verifying disk untouched, `blast_radius`, `explain`, `run_contracts`, plus `--bogus` exit 2)
- [ ] **Step 3: Verify `cargo fmt --all -- --check`, `RUSTFLAGS="-D warnings" cargo test --workspace --locked`, `cargo clippy --workspace --all-targets --locked -- -D warnings`**
- [ ] **Step 4: Commit Task 5 and run `pro` Final Whole-Branch Code Review**

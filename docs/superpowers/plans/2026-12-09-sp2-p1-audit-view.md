# SP2 Plan 1: Contract Audit View (`crates/faro-audit` + `faro audit`)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Implement the complete §3.6 **`faro audit`** contract-first audit view (`crates/faro-audit` + CLI subcommand `faro audit [--json] [--show-private] <paths>...`) so humans and AI agents can audit a Faro module's types, capabilities, exact inferred error variants, contracts, `with` capability bindings, `unsafe` inventory, and `unique` `discard` behavior without reading function implementations.

**Architecture:**
- `crates/faro-check` exposes a reusable `CheckedWorkspace` (`parsed`, `typed`, `cap_analysis`, `diagnostics`) via `check_workspace_detailed(files)` so `faro-audit`, `faro-mcp` (Plan 2), and `faro-mir` (Plan 3) all share one authoritative frontend pipeline.
- `crates/faro-audit` (zero third-party crates) builds on `faro-diag`, `faro-syntax`, `faro-types`, and `faro-check`:
  - `src/model.rs`: Strongly-typed audit data model covering all 7 §3.6 sections + verification status placeholder (to be populated by `faro-verify` in SP2 Plan 4).
  - `src/errors.rs`: Transitive fixed-point exact error-variant inference across `fail`, `?`, and `match` `Err(...)` re-fails.
  - `src/extract.rs`: Extracts all 7 audit sections from `CheckedWorkspace` + raw source text (for `///` doc comments, exact `contract` clause source snippets, `with` bindings & digested caps, `unsafe` inventory, and `unique` `discard` specs).
  - `src/render.rs`: Renders human-readable §3.6 text output (stripping all function bodies, collapsing/showing private inferred `uses`) and deterministic JSON output.
- `crates/faro-cli` adds `faro audit [--json] [--show-private] <paths>...` returning exit code `0` on valid code, `1` on check errors (emitting diagnostics), and `2` on usage/IO errors.

**Tech Stack:** Pure Rust 2021 stdlib only (zero third-party crates).

**Global Constraints:**
- Zero third-party Rust crates across the workspace.
- Deterministic output ordering (sorted maps/sets, source-order items) so `faro audit` diffs are stable.
- `cargo fmt --all -- --check`, `RUSTFLAGS="-D warnings" cargo test --workspace --locked`, and `cargo clippy --workspace --all-targets --locked -- -D warnings` MUST stay completely clean.

---

### Task 1: Reusable `CheckedWorkspace` API in `faro-check` & `crates/faro-audit` Scaffold

**Files:**
- Modify: `crates/faro-check/src/lib.rs`
- Modify: `Cargo.toml` (add `crates/faro-audit` to `[workspace].members`)
- Modify: `Cargo.lock`
- Create: `crates/faro-audit/Cargo.toml`
- Create: `crates/faro-audit/src/lib.rs`
- Create: `crates/faro-audit/src/model.rs`

**Interfaces:**
- In `crates/faro-check/src/lib.rs`:
  ```rust
  #[derive(Debug, Clone)]
  pub struct CheckedWorkspace {
      pub files: Vec<SourceFile>,
      pub parsed: Vec<(String, ast::File)>,
      pub typed: Option<faro_types::TypeCheckOutput>,
      pub cap_analysis: Option<caps::CapAnalysis>,
      pub diagnostics: Vec<Diagnostic>,
      pub inferred_private_uses: HashMap<(String, String), BTreeSet<String>>,
  }

  pub fn check_workspace_detailed(files: &[SourceFile]) -> CheckedWorkspace
  ```
  `check_workspace_no_patch_verify` delegates to `check_workspace_detailed` (no behavior change for existing callers).
- In `crates/faro-audit/src/model.rs`:
  - `AuditReport { ok: bool, elapsed_ms: u64, diagnostics: Vec<Diagnostic>, modules: Vec<ModuleAudit> }`
  - `ModuleAudit`:
    - `module: String`
    - `types: Vec<TypeAudit>` (struct/enum/view/unique/type_alias, `doc`, `value_form`, `sendable`, `fields` with `cross_module_readonly`, `variants`, `invariants`, `span`)
    - `pub_fns: Vec<FnAudit>` (`doc`, `name`, `owner: Option<String>` for `impl` methods, `is_pub`, `params`, `ret_ty`, `declared_errors`, `inferred_errors`, `declared_uses`, `expanded_uses`, `alloc: bool`, `suspends: bool`, `has_unsafe: bool`, `contract: Option<ContractAudit>`, `verification: VerificationStatus`, `span`)
    - `private_fns: Vec<PrivateFnAudit>` (`name`, `owner: Option<String>`, `inferred_uses: BTreeSet<String>`, `alloc: bool`, `suspends: bool`, `has_unsafe: bool`, `span`)
    - `cap_bindings: Vec<CapBindingAudit>` (`enclosing_fn`, `cap_name`, `impl_ty`, `is_inout`, `digested_caps: BTreeSet<String>`, `span`)
    - `unsafe_items: Vec<UnsafeItemAudit>` (`kind`: `UnsafeBlock` | `HardwareMap` | `HardwareAsm` | `StaticMut` | `ExternDecl` | `ExternCall`, `enclosing_fn: Option<String>`, `detail: String`, `span`)
    - `unique_discards: Vec<UniqueDiscardAudit>` (`type_name`, `custom_discard: bool`, `discard_caps: BTreeSet<String>`, `drop_order: Vec<String>`, `span`)
  - `VerificationStatus { tier2_passed: Option<bool>, kill_rate_pct: Option<u8>, tier3_status: String }` (default: `None`, `None`, `"not_enabled"`).

- [ ] **Step 1: Add `CheckedWorkspace` and `check_workspace_detailed` to `crates/faro-check/src/lib.rs` (keeping `check_workspace` & `check_single_source` behavior identical)**
- [ ] **Step 2: Create `crates/faro-audit/Cargo.toml`, `src/model.rs`, `src/lib.rs` (stub `audit_workspace` + unit tests for model defaults), and register in workspace `Cargo.toml` + `Cargo.lock`**
- [ ] **Step 3: Verify `cargo fmt --all -- --check`, `RUSTFLAGS="-D warnings" cargo test --workspace --locked`, and `cargo clippy --workspace --all-targets --locked -- -D warnings`**
- [ ] **Step 4: Commit Task 1**

---

### Task 2: Transitive Exact Error-Variant Inference (`crates/faro-audit/src/errors.rs`)

**Files:**
- Create: `crates/faro-audit/src/errors.rs`
- Modify: `crates/faro-audit/src/lib.rs` (export `pub mod errors;`)

**Interfaces:**
- `pub fn infer_exact_errors(parsed: &[(String, ast::File)], typed: &TypeCheckOutput) -> HashMap<(String, String), BTreeSet<String>>`
  - Keys: `(module_id, fn_key)` where `fn_key` is `fn_name` for top-level functions, `TypeName.method` for `impl` methods, and `mod_name::fn_name` for inline `mod` functions.
  - Values: sorted exact error variants such as `"LedgerErr.Frozen"`, `"LedgerErr.Insufficient"`, `"DbErr.NotFound"`, or fallback `"<ErrType>.*"` when a dynamic error variable of enum type `ErrType` is re-failed without narrowing.
- Rules handled:
  1. Direct `fail ErrEnum.Variant` or `fail ErrEnum.Variant(...)` -> records `"ErrEnum.Variant"`.
  2. `expr?` on a call to a known workspace function/method -> transitively unions callee's inferred error variants (fixed-point loop over call graph until convergence!).
  3. `expr?` on a capability op (`Db.insert_order(...).await?`) or extern/unknown fallible call -> records `ErrType.*` (or expands all variants of `ErrType` from `typed.symbols.enums` when `ErrType` is known, or `ErrType.<Variant>` — specifically: when calling a capability op whose signature declares `! DbErr` with no concrete body, list declared error enum variants or `"DbErr (cap op)"` — let's consistently expand `EnumName.<Variant>` for known `fail`s and `"EnumName.*"` for opaque/cap-op/param error sources so humans immediately distinguish exact static variants from opaque capability errors!).
  4. `match` on fallible call `match Db.find_user(...).await { Ok(u) => u, Err(DbErr.NotFound) => fail ApiErr.UserNotFound, Err(e) => fail e }`: tracks matched `Err(e)` bindings (subtracting earlier specific `Err(DbErr.NotFound)` arms from the scrutinee's error set!) so `fail e` propagates the remaining variants (or `DbErr.*` excluding `NotFound` when known) and `fail ApiErr.UserNotFound` records `"ApiErr.UserNotFound"`.
  5. `while` / `if` / `with` / `block` / `try` inside subexpressions all walked cleanly; closures do not leak inner `fail` into enclosing functions.

- [ ] **Step 1: Write failing unit tests in `crates/faro-audit/src/errors.rs`** covering:
  - Direct `fail LedgerErr.Frozen` + `fail LedgerErr.Insufficient` (`debit` from §3.6).
  - Transitive propagation across `helper() -> u64 ! E` called via `helper()?` (including partial subset: `E` has 3 variants `A, B, C`, helper only fails `A`, caller only infers `E.A`!).
  - `match` narrowing: `Err(DbErr.NotFound) => fail ApiErr.UserNotFound, Err(e) => fail e`.
  - Mutually recursive functions reaching fixed point without infinite loop.
  - Closure `fail` not leaking into enclosing function's inferred errors.
- [ ] **Step 2: Implement `crates/faro-audit/src/errors.rs`**
- [ ] **Step 3: Verify `cargo fmt`, `RUSTFLAGS="-D warnings" cargo test -p faro-audit`, `clippy`**
- [ ] **Step 4: Commit Task 2**

---

### Task 3: Complete 7-Section Audit Extractor (`crates/faro-audit/src/extract.rs`)

**Files:**
- Create: `crates/faro-audit/src/extract.rs`
- Modify: `crates/faro-audit/src/lib.rs` (export `pub mod extract;` and implement `audit_workspace` / `audit_single_source`)

**Interfaces:**
- `pub fn extract_audit(checked: &CheckedWorkspace, elapsed_ms: u64) -> AuditReport`
- `pub fn audit_workspace(files: &[SourceFile]) -> AuditReport`
- `pub fn audit_single_source(name: &str, content: &str) -> AuditReport`
- Must accurately extract all 7 §3.6 sections:
  1. **Doc comments (`///`)**: extract contiguous `///` lines immediately above an item/method (skipping `@attr` lines between doc comment and item!).
  2. **Exported types (`types`)**: all `pub struct` (with `view`/`unique`), `pub enum`, `pub type` aliases, including `ValueForm` + `sendable` from `typed.type_props`, `fields` (noting `is_pub` and cross-module read-only rule), `variants`, and exact source slices of `invariant <expr>`.
  3. **`pub` functions & methods (`pub_fns`)**: top-level `pub fn`, `impl` `pub fn` methods, and `pub mod` `pub fn`s — param modes & types, return type, declared errors, inferred exact errors (from `errors.rs`), declared `uses` AND expanded `uses` (expanding `cap` aliases + `impl ... uses [...]`), `alloc` (`expanded_uses.contains("Alloc")`), `suspends` (`expanded_uses.contains("Async")`), `has_unsafe` (body contains `unsafe` block), exact `contract` clauses (`require`, `ensure`, `onfail` sliced from raw source via spans), and `VerificationStatus` (`tier3_status = "enabled (@verify)"` if `@verify` attribute present, else `"not_enabled"`).
  4. **Private functions (`private_fns`)**: non-pub functions & private inherent methods with their inferred `uses` from `checked.inferred_private_uses` (and `alloc`/`suspends`/`has_unsafe`).
  5. **Capability bindings (`cap_bindings`)**: every `with { Cap: [inout] expr }` in every function/method, recording `enclosing_fn`, `cap_name`, concrete `impl_ty` (from `typed.expr_types`), `is_inout`, and `digested_caps` (capabilities required by `impl Cap for ImplTy` methods/impl-level `uses` that are encapsulated inside the `with` scope!).
  6. **Unsafe inventory (`unsafe_items`)**: every `ExprKind::Unsafe` block, `Hardware.map(...)` call (including address argument snippet), `Hardware.asm(...)` call (including instruction string snippet), `static mut` declaration, `extern "..."` declaration block, and direct calls to `extern` functions.
  7. **`unique` `discard` behavior (`unique_discards`)**: for every `unique` struct in the module, whether it defines a custom `discard(take self)` (plus its required capabilities from `cap_analysis.fn_available_caps`) vs default field-drop order (reverse field order!).

- [ ] **Step 1: Write failing unit tests in `crates/faro-audit/src/extract.rs`** covering all 7 sections (doc comments above `@verify`/`pub fn`, `Account`/`debit` from §3.6, `with { Db: db }` digested caps, `Ns16550` `Hardware.map`/`unsafe`/`unique` discard, `static mut` + `extern` calls, private inferred `uses`).
- [ ] **Step 2: Implement `crates/faro-audit/src/extract.rs` and wire `audit_workspace` / `audit_single_source` in `lib.rs`**
- [ ] **Step 3: Verify `cargo fmt`, `RUSTFLAGS="-D warnings" cargo test -p faro-audit`, `clippy`**
- [ ] **Step 4: Commit Task 3**

---

### Task 4: Text & JSON Renderers (`crates/faro-audit/src/render.rs`) & Corpus Tests

**Files:**
- Create: `crates/faro-audit/src/render.rs`
- Modify: `crates/faro-audit/src/lib.rs` (export `pub mod render;` + `AuditReport::to_text(show_private: bool)` & `AuditReport::to_json()`)
- Create: `crates/faro-audit/tests/audit_tests.rs`

**Interfaces:**
- `AuditReport::to_text(&self, show_private: bool) -> String`:
  - Renders §3.6 format cleanly for each module:
    - Module header (`=== module: <name> ===`)
    - Exported types (`struct Account [trivial · sendable]`, fields with `(cross-module read-only)` note, `invariant ...`, `enum ...`)
    - `pub` functions/methods: `///` doc summary, signature, `uses [...]   alloc: no · suspends: no · unsafe: none` (clean ASCII/UTF-8 readable format), `errors (inferred): ...`, `contract` (`require`/`ensure`/`onfail`), `verification: ...`
    - Private functions: collapsed summary count by default (`private fns: N (use --show-private to expand)`), or full inferred-`uses` listing when `show_private == true`
    - `cap bindings (with):` listing bound impl type and digested caps
    - `unsafe inventory:` listing kind, enclosing fn, detail, and byte span
    - `unique discard:` listing custom vs default reverse-field drop order and caps
  - NEVER includes function implementation bodies!
- `AuditReport::to_json(&self) -> String`:
  - Deterministic, properly escaped JSON (reusing `faro_diag::escape_json_str` / diagnostic serialization) containing `ok`, `elapsed_ms`, `diagnostics`, and `modules[]` with all 7 sections!
- `crates/faro-audit/tests/audit_tests.rs`:
  - Audits ALL 6 self-contained spec programs (`01`, `02`, `05`, `06`, `08`, `09`) + a multi-module service with `with { Db: db }` + `fail`/`?`.
  - Verifies JSON parses cleanly (via structural assertions + balanced JSON validation), function implementation body tokens never leak into text output, `01_ledger_contract.faro` reports `LedgerErr.Frozen | LedgerErr.Insufficient` and `require`/`ensure`/`onfail`, `06_kernel_uart.faro` reports `Hardware.map`, `unsafe`, `Ns16550` `unique` discard, `09_verify_find.faro` reports `@verify` Tier 3 enabled, and `05_systems_static_ffi.faro` reports `static mut` & `extern`.

- [ ] **Step 1: Write failing tests in `crates/faro-audit/tests/audit_tests.rs`**
- [ ] **Step 2: Implement `crates/faro-audit/src/render.rs` and wire `to_text` / `to_json` on `AuditReport`**
- [ ] **Step 3: Verify `cargo fmt`, `RUSTFLAGS="-D warnings" cargo test -p faro-audit`, `clippy`**
- [ ] **Step 4: Commit Task 4**

---

### Task 5: Wire `faro audit` into `faro-cli` & SP2 Plan 1 Final Whole-Branch Review

**Files:**
- Modify: `crates/faro-cli/Cargo.toml` (add `faro-audit = { path = "../faro-audit" }`)
- Modify: `Cargo.lock`
- Modify: `crates/faro-cli/src/main.rs` (add `faro audit [--json] [--show-private] <paths>...` + help text)
- Modify: `crates/faro-cli/tests/cli_tests.rs` (end-to-end CLI tests for `faro audit` text, `--json`, `--show-private`, error exit code 1, usage error exit code 2, and directory auditing)

**Interfaces:**
- `faro audit [--json] [--show-private] <paths>...`
  - Uses the same deterministic sorted/deduplicated `.faro` file collection as `faro check`.
  - On valid workspace: prints `report.to_json()` (if `--json`) or `report.to_text(show_private)` to stdout and exits `0`.
  - On invalid workspace (parse/type/check errors): prints `report.to_json()` to stdout (if `--json`) or formatted diagnostics to stderr and exits `1`.
  - On unknown flag / missing path / IO error: prints error + usage to stderr and exits `2`.

- [ ] **Step 1: Add `faro-audit` to `crates/faro-cli/Cargo.toml` and implement `cmd_audit` in `crates/faro-cli/src/main.rs`**
- [ ] **Step 2: Add end-to-end `faro audit` tests in `crates/faro-cli/tests/cli_tests.rs`**
- [ ] **Step 3: Run full workspace verification (`fmt`, `test --workspace --locked`, `clippy -- -D warnings`, CLI smoke runs on `01_ledger_contract.faro` and `06_kernel_uart.faro`)**
- [ ] **Step 4: Commit Task 5 and run `pro` final whole-branch code review**

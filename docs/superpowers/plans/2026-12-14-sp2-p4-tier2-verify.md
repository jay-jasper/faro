# SP2 Plan 4: Tier 2 Contract Property Testing, MIR Mutation Kill Rate & Tooling Integration

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build **`crates/faro-verify`** implementing §6.5 Tier 2 verification — deterministic `require`-guided boundary & property testing plus MIR mutation testing computing exact **contract kill rate** — and wire real Tier 2 results into `faro test --contracts`, `faro audit --verify`, and MCP `run_contracts(symbol)`.

**Architecture:**
- `crates/faro-verify` (pure Rust 2021 stdlib + `faro-check`, `faro-diag`, `faro-mir`, `faro-syntax`, `faro-types`):
  - `src/gen.rs`: Deterministic XorShift64 PRNG + boundary/random `Value` generator for Faro types (primitives, `str`/`String`, `Slice`/`Vec`/`Array`, `Option`, `Tuple`, `Enum`, `Struct` with `invariant` filtering).
  - `src/prop.rs`: `require`-guided property test runner executing candidate inputs on fresh `faro_mir::Interpreter`s (`ContractMode::All`), verifying `ensure`/`onfail`/`invariant` postconditions, capturing concrete `Counterexample`s on failures, and returning witness input sets for mutation testing.
  - `src/mutate.rs`: Deterministic MIR body mutant generator (`BinOpFlip`, `UnaryFlip`, `ConstPerturb`, `BranchInvert`, `DropStmt`) + kill-rate evaluator against both Tier 2 property witness inputs and workspace `@test`s.
  - `src/lib.rs`: Public `VerifyConfig`, `FnVerifyReport`, `WorkspaceVerifyReport`, `verify_workspace`, and `verify_single_source`.
- `crates/faro-audit`: Adds `AuditReport::apply_verification_results(...)` to populate `FnAudit.verification` (`tier2_passed`, `kill_rate_pct`) cleanly without circular dependencies.
- `crates/faro-mcp`: Upgrades `run_contracts(symbol)` from `"tier2_pending_mir"` to live `faro_verify::verify_workspace` execution returning property & mutation summaries.
- `crates/faro-cli`: Adds `--contracts` to `faro test` and `--verify` to `faro audit`.

**Tech Stack:** Pure Rust 2021 stdlib only (zero third-party crates).

**Global Constraints:**
- Zero third-party Rust crates across the entire workspace.
- 100% deterministic verification (seeded PRNG, deterministic mutant ordering, isolated `Interpreter` per trial).
- Real spec contracts (`01_ledger_contract.faro` `debit`, `09_verify_find.faro` `find`) MUST pass Tier 2 property testing and achieve `>= 80%` contract kill rate.
- `cargo fmt --all -- --check`, `RUSTFLAGS="-D warnings" cargo test --workspace --locked`, and `cargo clippy --workspace --all-targets --locked -- -D warnings` MUST stay clean.

---

### Task 1: `crates/faro-verify` Scaffold, Deterministic Value Generator (`gen.rs`) & Property Runner (`prop.rs`)

**Files:**
- Modify: `Cargo.toml` (add `crates/faro-verify` to `[workspace].members`)
- Modify: `Cargo.lock`
- Create: `crates/faro-verify/Cargo.toml`
- Create: `crates/faro-verify/src/gen.rs`
- Create: `crates/faro-verify/src/prop.rs`
- Create: `crates/faro-verify/src/lib.rs`

**Interfaces:**
- `src/gen.rs`:
  - `pub struct Rng(u64)` (deterministic XorShift64)
  - `pub fn generate_value(ty: &Ty, program: &MirProgram, rng: &mut Rng, depth: usize, boundary_bias: bool) -> Option<Value>`
  - `pub fn generate_args(func: &MirFn, program: &MirProgram, rng: &mut Rng, boundary_bias: bool) -> Option<Vec<Value>>`
  - Handles all primitives (`bool`, `char`, `i8..isize`, `u8..usize`, `f32`, `f64`, `Unit`), `str`/`String`, `Slice`/`Vec`/`Array`, `Option<T>`, `Tuple`, `Enum`, `Struct` (recursively constructing fields; returns `None` for non-generatable types like `Mmio`, `Ptr`, `MutPtr`, `Fn`, `TypeParam`).
- `src/prop.rs`:
  - `pub struct VerifyConfig { pub seed: u64, pub cases_per_fn: usize, pub max_attempts_factor: usize, pub max_steps_per_call: usize }`
  - `pub struct Counterexample { pub args: Vec<String>, pub trap_kind: String, pub message: String }`
  - `pub struct PropertyTestResult { pub fn_name: String, pub owner: Option<String>, pub module: String, pub passed: bool, pub skipped_reason: Option<String>, pub cases_run: usize, pub passed_cases: usize, pub fail_cases: usize, pub discarded_inputs: usize, pub counterexample: Option<Counterexample>, pub elapsed_ms: u64 }`
  - `pub fn run_property_tests(program: &MirProgram, fn_id: MirFnId, config: &VerifyConfig) -> (PropertyTestResult, Vec<Vec<Value>>)`
  - Evaluates candidate args: skips inputs violating `require` or struct `invariant` at entry (`discarded_inputs += 1`); counts `EvalOutcome::Return` (`passed_cases += 1`) and `EvalOutcome::Fail` (`fail_cases += 1`) when all `ensure`/`onfail`/`invariant` pass; fails immediately with `Counterexample` on `ContractViolation`, `InvariantViolation`, `AssertionFailed`, or unexpected arithmetic/OOB trap; marks `skipped_reason` cleanly if params aren't generatable or function traps `UnboundCapability`.

- [ ] **Step 1: Add `crates/faro-verify` to workspace `Cargo.toml`, create `Cargo.toml`, `gen.rs`, `prop.rs`, `lib.rs`, and update `Cargo.lock`**
- [ ] **Step 2: Write unit tests in `gen.rs` and `prop.rs` covering deterministic generation, `01_ledger_contract.faro` `debit` (passing + hitting both `Return` and `Fail` paths), `09_verify_find.faro` `find`, and a buggy function caught with a concrete `Counterexample`**
- [ ] **Step 3: Verify `cargo fmt`, `RUSTFLAGS="-D warnings" cargo test --workspace --locked`, `clippy`**
- [ ] **Step 4: Commit Task 1**

---

### Task 2: MIR Mutation Engine & Contract Kill-Rate Calculator (`mutate.rs`, `lib.rs`, `tests/verify_tests.rs`)

**Files:**
- Create: `crates/faro-verify/src/mutate.rs`
- Modify: `crates/faro-verify/src/lib.rs` (export `pub mod mutate;`, implement `verify_workspace` & `verify_single_source`)
- Create: `crates/faro-verify/tests/verify_tests.rs`

**Interfaces:**
- `src/mutate.rs`:
  - `pub enum MutantKind { BinOpFlip, UnaryFlip, ConstPerturb, BranchInvert, DropStmt }`
  - `pub struct MutantSummary { pub id: usize, pub kind: MutantKind, pub block: usize, pub description: String, pub killed: bool, pub killed_by: Option<String> }`
  - `pub struct MutationReport { pub total_mutants: usize, pub killed_mutants: usize, pub survived_mutants: usize, pub kill_rate_pct: u8, pub survivors: Vec<MutantSummary> }`
  - `pub fn run_mutation_tests(program: &MirProgram, fn_id: MirFnId, witnesses: &[Vec<Value>], config: &VerifyConfig) -> MutationReport`
  - Mutates ONLY `func.blocks` (never mutating `requires`/`ensures`/`onfails`/`old_captures` or `ContractCheck`/`InvariantCheck`/`PushCap`/`PopCap`/`DiscardUnique` statements).
  - Evaluates each mutant against witness inputs (`ContractMode::All`) and passing workspace `@test`s (killed if any witness or `@test` traps or fails where the original passed!).
- `src/lib.rs`:
  - `pub enum VerifyStatus { Passed, Failed, Skipped }`
  - `pub struct FnVerifyReport { pub fn_name: String, pub owner: Option<String>, pub module: String, pub status: VerifyStatus, pub property: PropertyTestResult, pub mutation: Option<MutationReport>, pub elapsed_ms: u64 }`
  - `pub struct WorkspaceVerifyReport { pub ok: bool, pub elapsed_ms: u64, pub diagnostics: Vec<Diagnostic>, pub results: Vec<FnVerifyReport> }`
  - `pub fn verify_workspace(files: &[SourceFile], symbol_filter: Option<&str>, config: &VerifyConfig) -> WorkspaceVerifyReport`
  - `pub fn verify_single_source(name: &str, content: &str, symbol_filter: Option<&str>, config: &VerifyConfig) -> WorkspaceVerifyReport`
  - Targets every function/method in the workspace that has at least one contract clause (`!requires.is_empty() || !ensures.is_empty() || !onfails.is_empty()`) or matches an explicit `symbol_filter`!

- [ ] **Step 1: Write unit & integration tests in `mutate.rs` and `tests/verify_tests.rs`** verifying:
  - `01_ledger_contract.faro` (`debit`): `VerifyStatus::Passed`, `kill_rate_pct >= 80`.
  - `09_verify_find.faro` (`find`): `VerifyStatus::Passed`, `kill_rate_pct >= 80`.
  - Buggy function: `VerifyStatus::Failed` with concrete `Counterexample`.
  - Weak-contract function: passes property tests but produces low `kill_rate_pct` with concrete `survivors`.
- [ ] **Step 2: Implement `mutate.rs` and `verify_workspace` / `verify_single_source` in `lib.rs`**
- [ ] **Step 3: Verify `cargo fmt`, `RUSTFLAGS="-D warnings" cargo test --workspace --locked`, `clippy`**
- [ ] **Step 4: Commit Task 2**

---

### Task 3: Integrate Tier 2 Verification into `faro-audit` & `faro-mcp` (`run_contracts`)

**Files:**
- Modify: `crates/faro-audit/src/model.rs` (add `AuditReport::apply_verification_results`)
- Modify: `crates/faro-mcp/Cargo.toml` (add `faro-verify = { path = "../faro-verify" }`)
- Modify: `Cargo.lock`
- Modify: `crates/faro-mcp/src/tools.rs` (upgrade `handle_run_contracts` to run `faro_verify::verify_workspace`)
- Modify: `crates/faro-mcp/tests/mcp_tests.rs` (update `run_contracts` assertions to verify real Tier 2 execution & kill rate!)

**Interfaces:**
- `AuditReport::apply_verification_results(&mut self, results: &[(String, String, Option<String>, bool, Option<u8>)])` updates matching `FnAudit.verification` (`tier2_passed`, `kill_rate_pct`).
- MCP `run_contracts(symbol, paths?)` now runs real `faro_verify::verify_workspace` for the target symbol and returns:
  - `found`, `symbol`, `status` (`"tier2_passed"` | `"tier2_failed"` | `"tier2_skipped"` | `"no_contracts"` | `"not_found"`), `contracts`, `invariants`, `verification` (`tier2_passed`, `kill_rate_pct`, `tier3_status`), `property`, `mutation`.

- [ ] **Step 1: Add `AuditReport::apply_verification_results` with unit test in `crates/faro-audit`**
- [ ] **Step 2: Wire `faro-verify` into `crates/faro-mcp` (`Cargo.toml`, `Cargo.lock`, `tools.rs`) and update `tools.rs` + `mcp_tests.rs` tests**
- [ ] **Step 3: Verify `cargo fmt`, `RUSTFLAGS="-D warnings" cargo test --workspace --locked`, `clippy`**
- [ ] **Step 4: Commit Task 3**

---

### Task 4: Wire `faro test --contracts` & `faro audit --verify` into `faro-cli`

**Files:**
- Modify: `crates/faro-cli/Cargo.toml` (add `faro-verify = { path = "../faro-verify" }`)
- Modify: `Cargo.lock`
- Modify: `crates/faro-cli/src/main.rs` (add `--contracts` flag on `faro test`, `--verify` flag on `faro audit`, update `USAGE`)
- Modify: `crates/faro-cli/tests/cli_tests.rs` (end-to-end tests for `faro test --contracts [--json]`, `faro audit --verify [--json]`, and updated `faro mcp` `run_contracts` assertion)

**Interfaces:**
- `faro test [--contracts] [--json] [--filter <substr>] [--contracts=all|pub|none] <file_or_dir>...`:
  - Note flag disambiguation: `--contracts` (bare flag, no `=` and next token not `all|pub|none`? Even cleaner & zero ambiguity: use `--verify-contracts` OR `--tier2`? Wait: check existing `run_test` which already has `--contracts=all|pub|none` and `--contracts all|pub|none`!).
  - To avoid ANY ambiguity with `--contracts all|pub|none`:
    - Use `--verify` on BOTH `faro test --verify [--json] ...` AND `faro audit --verify [--json] ...`! (Super clean, consistent, zero collision with `--contracts=all|pub|none`!)
- `faro test --verify [--json] ...`: runs `@test`s AND Tier 2 contract verification (`faro_verify::verify_workspace`), printing per-function Tier 2 PASS/FAIL + kill rate % (and including `"verification": [...]` in `--json`), exiting `0` iff all `@test`s AND all Tier 2 checks pass!
- `faro audit --verify [--json] [--show-private] ...`: runs Tier 2 verification and injects results into `AuditReport` via `apply_verification_results` before rendering text/JSON!

- [ ] **Step 1: Add `faro-verify` to `crates/faro-cli/Cargo.toml`, `Cargo.lock`, and implement `--verify` on `faro test` and `faro audit` in `crates/faro-cli/src/main.rs`**
- [ ] **Step 2: Add end-to-end CLI tests in `crates/faro-cli/tests/cli_tests.rs` for `faro test --verify [--json]`, `faro audit --verify [--json]`, and `faro mcp` `run_contracts`**
- [ ] **Step 3: Verify `cargo fmt`, `RUSTFLAGS="-D warnings" cargo test --workspace --locked`, `clippy`**
- [ ] **Step 4: Commit Task 4**

---

### Task 5: SP2 Plan 4 Final Whole-Branch Review (`pro`) & Full Verification

- [ ] **Step 1: Generate whole-branch review package and dispatch `pro` Final Whole-Branch Reviewer**
- [ ] **Step 2: Fix any Critical, Important, or triaged Fix-Now Minor findings in one commit**
- [ ] **Step 3: Run complete direct verification (`cargo fmt --check`, `RUSTFLAGS="-D warnings" cargo test --workspace --locked`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, CLI smoke runs on `01_ledger_contract.faro` and `09_verify_find.faro`, `python3 -B -m unittest discover -s tools/tests`, clean `git status`)**

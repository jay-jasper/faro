# SP2 Plan 3: MIR Lowering, Interpreter & `faro run` / `faro test`

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build the unified **MIR** intermediate representation and executable **MIR Interpreter** (`crates/faro-mir`) supporting runtime contract/invariant checking (`require`/`ensure`/`onfail`/`old`/`invariant`), §6.2 checked-arithmetic traps, `unique` auto-`discard`, `with` dynamic capability stacks, **simulated MMIO** (`Hardware.map`/`Volatile`), a **single-threaded cooperative async executor** (`.await`/`task.scope`), and **UI `Signal<T>` + `View` tree** runtime, wired into `faro run` and `faro test [--json]`.

**Architecture:**
- `crates/faro-mir` (pure Rust 2021 stdlib + `faro-check`, `faro-diag`, `faro-syntax`, `faro-types`):
  - `src/ir.rs`: Typed CFG MIR (`MirProgram`, `MirFn`, `BasicBlock`, `MirStmt`, `Terminator`, `Place`, `Projection`, `Rvalue`, `Operand`, explicit contract & `old()` capture specs, `unique` discard ops).
  - `src/value.rs`: Complete Faro runtime `Value` enum (primitives, `Str`, `Tuple`, `Array`, `Struct`, `Enum`, `Option`, `Result`, `Vec`, `Map`, `Slice`, `Shared`, generational `Store`+`Handle`, `Signal`, inspectable `ViewNode`, `Atomic`, `Mmio`/`Volatile`, `Closure`, `PlaceRef` for in-place `MutRef`/`MutSlice` mutation, `Range`) + `Trap` / `TrapKind`.
  - `src/lower.rs`: Lowers `faro_check::CheckedWorkspace` into `MirProgram` (functions, `impl`/trait/cap methods, inline `mod` fns, lifted closures with captures, `const`/`static` initializers, named-arg reordering, `for`/`while`/`match`/`if`/`with`/`?`/`.await`, contracts + `old()` snapshots, struct `invariant`s, `unique` failure-path `discard`).
  - `src/runtime.rs`: Simulated `MmioBus` (register read/write/scripted-reads/trace log + `Hardware.asm` log), `UiRuntime` (`Signal<T>` generational store + `ViewNode` builder + event dispatch helpers), and single-threaded cooperative `TaskScheduler` (`task.scope` / `spawn` / cancellation).
  - `src/builtins.rs`: Runtime implementations of all `phase0a_prelude.faro` and `faro-types` built-in methods (`str`, `String`, `Slice`, `MutSlice`, `Vec`, `Map`, `Shared`, `Store`, `Atomic`, `Clock`, `Ui`, `ui.*`, `Hardware`, `Volatile`, primitive conversions/checked/wrapping/saturating ops, `assert`, `forall`, `exists`, `size_of`, `align_of`).
  - `src/interp.rs`: Step-budgeted MIR interpreter (`Interpreter`) with `ContractMode` (`All`, `PubOnly`, `None`), `eval_fn`, `run_main`, and `run_tests`.
- `crates/faro-cli`: adds `faro run [--contracts=all|pub|none] <paths>...` and `faro test [--json] [--filter <substr>] [--contracts=all|pub|none] <paths>...`.

**Tech Stack:** Pure Rust 2021 stdlib only (zero third-party crates).

**Global Constraints:**
- Zero third-party Rust crates across the entire workspace.
- Deterministic execution (no OS-randomness in interpreter; `Clock.now()` deterministic by default; step limit protects against runaway loops).
- All 4 Phase 0b domains (ledger/contracts, parsers+Store/Handle graphs, simulated MMIO bare-metal driver, async+`with` capability doubles, UI `Signal`+`View` tree) must execute end-to-end on the MIR interpreter.
- `cargo fmt --all -- --check`, `RUSTFLAGS="-D warnings" cargo test --workspace --locked`, and `cargo clippy --workspace --all-targets --locked -- -D warnings` MUST stay clean.

---

### Task 1: MIR IR Model, Runtime Values & `crates/faro-mir` Scaffold

**Files:**
- Modify: `Cargo.toml` (add `crates/faro-mir` to `[workspace].members`)
- Modify: `Cargo.lock`
- Create: `crates/faro-mir/Cargo.toml`
- Create: `crates/faro-mir/src/ir.rs`
- Create: `crates/faro-mir/src/value.rs`
- Create: `crates/faro-mir/src/lib.rs`

**Interfaces:**
- `src/ir.rs`: `MirFnId(pub usize)`, `BlockId(pub usize)`, `LocalId(pub usize)`, `MirProgram`, `MirFn`, `MirParam`, `MirLocal`, `BasicBlock`, `MirStmt`, `Terminator`, `Place`, `Projection`, `Operand`, `Rvalue`, `MirCallee`, `MirContractClause`, `MirOldCapture`, `MirStructDef`, `MirStaticInit`, `MirConstInit`, `ContractKind` (`Require`, `Ensure`, `Onfail`, `LoopInvariant`, `LoopDecreases`).
- `src/value.rs`: `Value`, `StoreSlot`, `ViewNode`, `PlaceRef` (frame depth/id + `LocalId` + runtime projection path), `TrapKind`, `Trap`, `ContractMode` (`All`, `PubOnly`, `None`), `EvalOutcome` (`Return(Value)`, `Fail(Value)`).

- [ ] **Step 1: Add `crates/faro-mir` to workspace `Cargo.toml`, create `crates/faro-mir/Cargo.toml`, and write `src/ir.rs`, `src/value.rs`, `src/lib.rs` with unit tests for values, structural equality, Store generation checks, and MIR display/helpers**
- [ ] **Step 2: Update `Cargo.lock` and verify `cargo fmt --all -- --check`, `RUSTFLAGS="-D warnings" cargo test --workspace --locked`, `cargo clippy --workspace --all-targets --locked -- -D warnings`**
- [ ] **Step 3: Commit Task 1**

---

### Task 2: AST-to-MIR Lowering (`crates/faro-mir/src/lower.rs`)

**Files:**
- Create: `crates/faro-mir/src/lower.rs`
- Modify: `crates/faro-mir/src/lib.rs` (export `pub mod lower;` + `pub fn lower_workspace(checked: &CheckedWorkspace) -> Result<MirProgram, String>`)

**Interfaces:**
- `pub fn lower_workspace(checked: &CheckedWorkspace) -> Result<MirProgram, String>`
- Lowers:
  - Top-level `fn`, `impl` inherent/trait/cap methods (populating `MirProgram.cap_impls`), inline `mod` functions, `const`/`static` initializers, and lifted `ExprKind::Closure`s (identifying captured free variables in order).
  - Full CFG lowering for `let` (including tuple destructuring), `assign` (field, index, nested place, `Ref`/`MutRef` auto-deref), `if`/`else`, `while` (with `break`/`continue` + loop `invariant`/`decreases`), `for` / `for inout` over `Range`/`Vec`/`Slice`/`Array`, `match` (all `PatternKind` variants including `Ok`/`Err`/`Some`/`None`/enum variants/tuples/literals/wildcards), short-circuit `&&`/`||`, `?` (`Try`), `fail`, `return`, `with` (`PushCap`/`PopCap` with `inout` place write-back), `unsafe`/`comptime`/block expressions, `.await`, named argument reordering.
  - Contract lowering: extracts `old(<expr>)` subexpressions inside `ensure`/`onfail` into `MirOldCapture`s evaluated on function entry, lowers `require` checks at entry, `ensure` checks on normal return (binding `result`), `onfail` checks on error return (binding `err`), and struct `invariant` checks on construction and on `inout`/`take` exits of methods/functions in the defining module.
  - `unique` failure-path `DiscardUnique` emission in reverse declaration order before propagating `Fail`.

- [ ] **Step 1: Write failing unit tests in `crates/faro-mir/src/lower.rs`** verifying lowering of `01_ledger_contract.faro` (old captures + require/ensure/onfail), `02_view_lexer.faro`, `06_kernel_uart.faro`, `08_ui_counter_view.faro` (lifted closure), `09_verify_find.faro`, and `with` + `match` + `for` CFG blocks.
- [ ] **Step 2: Implement `crates/faro-mir/src/lower.rs`**
- [ ] **Step 3: Verify `cargo fmt`, `RUSTFLAGS="-D warnings" cargo test -p faro-mir --locked`, `clippy`**
- [ ] **Step 4: Commit Task 2**

---

### Task 3: Core MIR Interpreter & Built-In Runtime (`crates/faro-mir/src/builtins.rs`, `src/interp.rs`)

**Files:**
- Create: `crates/faro-mir/src/builtins.rs`
- Create: `crates/faro-mir/src/interp.rs`
- Modify: `crates/faro-mir/src/lib.rs` (export `pub mod builtins; pub mod interp;`)

**Interfaces:**
- `Interpreter::new(program: MirProgram, config: RuntimeConfig) -> Self`
- `Interpreter::call_fn_by_name(&mut self, name: &str, args: Vec<Value>) -> Result<EvalOutcome, Trap>`
- `Interpreter::run_main(&mut self) -> Result<EvalOutcome, Trap>`
- `Interpreter::run_tests(&mut self, filter: Option<&str>) -> TestSuiteReport`
- Implements:
  - Step-budgeted CFG interpreter with call stack, lexical `inout` write-back, live `PlaceRef` mutation for `MutRef`/`MutSlice`, `with` dynamic capability stack (including `inout` cap binding write-back on scope exit and dynamic dispatch to `cap_impls`!).
  - Checked arithmetic (§6.2 overflow, div-by-zero, shift >= width traps) + `wrapping_*`/`checked_*`/`saturating_*`, bounds-checked indexing, `forall`/`exists` quantifier evaluation over ranges, `assert`, `size_of`/`align_of`.
  - Complete prelude builtins (`str`, `String`, `Slice`, `MutSlice`, `Vec`, `Map`, `Shared`, `Store`+generational `Handle`, `Atomic`, `Clock`).
  - Contract & invariant enforcement honoring `ContractMode` (`All`, `PubOnly`, `None`) + `unique` auto-`discard` on `fail`/`?`.

- [ ] **Step 1: Write failing unit tests in `crates/faro-mir/src/interp.rs`** covering arithmetic + overflow/div-by-zero traps, `inout` + `MutRef`/`MutSlice` in-place mutation, `Vec`/`Map`/`Store`+generational `Handle`, `String.fmt`/`str.slice`/`parse_u64`, closures, `with` capability dispatch + `inout` write-back, contracts (`require`/`ensure`/`onfail`/`old`/`invariant`), and `unique` auto-`discard` on `fail`/`?`.
- [ ] **Step 2: Implement `crates/faro-mir/src/builtins.rs` and `crates/faro-mir/src/interp.rs`**
- [ ] **Step 3: Verify `cargo fmt`, `RUSTFLAGS="-D warnings" cargo test -p faro-mir --locked`, `clippy`**
- [ ] **Step 4: Commit Task 3**

---

### Task 4: Simulated MMIO, Single-Threaded Async Executor & UI `Signal`/`View` Runtime (`crates/faro-mir/src/runtime.rs`)

**Files:**
- Create: `crates/faro-mir/src/runtime.rs`
- Modify: `crates/faro-mir/src/builtins.rs` (wire `Hardware.map`/`asm`, `Volatile.read`/`write`, `Ui.*`, `ui.*`, `task.scope`/`TaskScope.spawn`/`spawn_parallel`)
- Modify: `crates/faro-mir/src/interp.rs` (integrate `RuntimeState { mmio, ui, clock, scheduler }` + expose inspector methods on `Interpreter`)
- Modify: `crates/faro-mir/src/lib.rs` (export `pub mod runtime;`)

**Interfaces:**
- `MmioBus`:
  - `write_u8/u16/u32/u64(addr, val)` / `read_u8/u16/u32/u64(addr)` / `seed_reads(addr, Vec<u64>)` (scripted register read sequence for status polling!)
  - `trace: Vec<MmioEvent>` (`Read { addr, width, value }`, `Write { addr, width, value }`, `Asm(String)`)
  - `@repr(C)` struct field layout computation (`Hardware.map<T>(addr)` computes field byte offsets & widths for `Volatile<U>` fields).
- `UiRuntime`:
  - Generational `Signal<T>` storage (`signal`, `read`, `try_read`, `set`, `update`, `dispose`; reading disposed signal traps `TrapKind::InvalidSignal`).
  - `ViewNode` tree builder for `ui.text`, `ui.vstack`, `ui.hstack`, `ui.button`, `ui.input`, `ui.checkbox`, retaining callable event closures so tests can trigger `fire_click`, `fire_change`, `fire_toggle` through `Interpreter`.
- Cooperative `TaskScheduler` (`task.scope` / `s.spawn` / `s.spawn_parallel`):
  - Collects spawned closure tasks during scope closure execution, runs them cooperatively on the single-threaded scheduler, cancels remaining tasks cleanly on first error (triggering `unique` `discard`), and returns `Ok(())` or propagates the first `Err(e)`.

- [ ] **Step 1: Write failing unit tests in `crates/faro-mir/src/runtime.rs`** covering scripted MMIO status polling + register write trace, UI `Signal` lifecycle + `InvalidSignal` trap after `dispose` + `View` button click callback updating `Signal`, and `task.scope` spawn + error cancellation.
- [ ] **Step 2: Implement `crates/faro-mir/src/runtime.rs` and wire into `builtins.rs` / `interp.rs`**
- [ ] **Step 3: Verify `cargo fmt`, `RUSTFLAGS="-D warnings" cargo test -p faro-mir --locked`, `clippy`**
- [ ] **Step 4: Commit Task 4**

---

### Task 5: End-to-End Full-Stack MIR Integration Tests (`crates/faro-mir/tests/interp_tests.rs`)

**Files:**
- Create: `crates/faro-mir/tests/interp_tests.rs`

**Interfaces:**
- Executes real Faro programs across all 4 Phase 0b domains on `faro-mir`:
  1. `spec/examples/valid/01_ledger_contract.faro`: `debit` success + `Frozen`/`Insufficient` `onfail` rollback + intentionally broken `debit` trapping `ContractViolation`!
  2. `spec/examples/valid/02_view_lexer.faro` + Phase 0a `p01_kv_lexer.faro`, `p03_http_header_parser.faro`, `g01_directed_weighted_graph.faro`, `g02_parent_child_tree.faro`, `g03_doubly_linked_store_list.faro`: real execution verifying exact parsed tokens and graph computations!
  3. `spec/examples/valid/06_kernel_uart.faro`-style `Ns16550` driver with pre-seeded MMIO LSR `0x20` verifying `MmioBus.trace` records exact UART THR write!
  4. `04_async_service_test.faro`-style `create_order` with `with { Db: FakeDb }` + `task.scope` cooperative execution + `unique` auto-`discard` on `fail`!
  5. `spec/examples/valid/08_ui_counter_view.faro` + `bench/phase0a/references/faro/u01_login_form.faro`: render `View` tree, fire button/input callbacks, re-render and verify updated `Text` nodes!
  6. `spec/examples/valid/09_verify_find.faro`: execute `find` verifying `ensure` quantifier `forall(0..xs.len(), |j| xs[j] != key)` and loop invariants pass for both `Some(idx)` and `None`!

- [ ] **Step 1: Write comprehensive tests in `crates/faro-mir/tests/interp_tests.rs` (fix any subtle lowering/interpreter bug uncovered by executing the real spec & Phase 0a programs!)**
- [ ] **Step 2: Verify `cargo fmt --all -- --check`, `RUSTFLAGS="-D warnings" cargo test --workspace --locked`, `cargo clippy --workspace --all-targets --locked -- -D warnings`**
- [ ] **Step 3: Commit Task 5**

---

### Task 6: Wire `faro run` and `faro test [--json]` into `faro-cli` & SP2 Plan 3 Final Review

**Files:**
- Modify: `crates/faro-cli/Cargo.toml` (add `faro-mir = { path = "../faro-mir" }`)
- Modify: `Cargo.lock`
- Modify: `crates/faro-cli/src/main.rs` (add `faro run [--contracts=all|pub|none] <paths>...` and `faro test [--json] [--filter <substr>] [--contracts=all|pub|none] <paths>...` + `USAGE`)
- Modify: `crates/faro-cli/tests/cli_tests.rs` (end-to-end tests for `faro run` and `faro test [--json]`)

**Interfaces:**
- `faro run [--contracts=all|pub|none] <file_or_dir>...`:
  - Checks workspace, lowers to MIR, invokes `main()`.
  - Exits `0` on `Ok(Return(_))`, `1` on check diagnostics / missing `main` / uncaught `Fail` / runtime `Trap`, `2` on CLI flag/IO error.
- `faro test [--json] [--filter <substr>] [--contracts=all|pub|none] <file_or_dir>...`:
  - Discovers and runs all `@test` functions in deterministic order.
  - Text mode prints per-test `PASS` / `FAIL` + summary; `--json` prints `{ "ok": bool, "elapsed_ms": N, "passed": P, "failed": F, "tests": [{ "name", "module", "passed", "elapsed_ms", "error"? }] }`.
  - Exits `0` iff check ok and `failed == 0`, `1` on check errors or test failure, `2` on CLI flag/IO error.

- [ ] **Step 1: Wire `faro-mir` into `crates/faro-cli/Cargo.toml`, `Cargo.lock`, and `crates/faro-cli/src/main.rs`**
- [ ] **Step 2: Add end-to-end CLI tests for `faro run` and `faro test [--json]` in `crates/faro-cli/tests/cli_tests.rs`**
- [ ] **Step 3: Verify `cargo fmt`, `RUSTFLAGS="-D warnings" cargo test --workspace --locked`, `cargo clippy --workspace --all-targets --locked -- -D warnings`**
- [ ] **Step 4: Commit Task 6 and run `pro` Final Whole-Branch Code Review**

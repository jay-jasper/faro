# SP3 Plan 3: Contracts, Capabilities (Dictionary Passing + Devirtualization), & C ABI Export (Entry Point A)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Complete hosted C11 codegen for Faro contracts (`--contracts=pub|all|none`), capability dictionary passing with static devirtualization, and standalone C ABI static-library + header export so a C11 host application can embed a Faro business-logic library (Entry Point A).

**Architecture:** `CodegenOptions` gains `contract_mode: faro_mir::ContractMode` to lower `require`/`ensure`/`onfail`/`old()`/`invariant`/`decreases` into C11 runtime checks (and omit disabled checks completely). A new `caps.rs` module lowers `PushCap`/`PopCap`/`CapOp` via a lightweight capability context stack with vtable dictionary passing and automatically devirtualizes capabilities that have a single static implementation into direct C function calls. A new `c_abi.rs` module generates a standalone public C11 header (`<name>.h`) and library `.c` (no `main()`), and `lib.rs` adds `compile_c11_static_lib` (`cc -c` + `ar rcs`) for end-to-end C host embedding verification.

**Tech Stack:** Rust 2021 stdlib only (`crates/faro-c11`), ISO C11 (`-std=c11 -Wall -Wextra -Werror -Wpedantic`), host `cc` + `ar`.

## Global Constraints

- Zero third-party Rust crates and zero third-party C libraries.
- All generated C11 headers, library `.c` files, and host C11 test programs compile cleanly under `cc -std=c11 -Wall -Wextra -Werror -Wpedantic`.
- Every normal-exiting native test and embedded C host program verifies `faro_rt_live_allocs() == 0`.
- `ContractMode::PubOnly` checks only `pub fn` `require` and `pub struct` constructor `invariant`; `ContractMode::None` emits zero contract checks; `ContractMode::All` checks all contracts including `ensure`, `onfail`, `old()`, loop `invariant`, and `decreases`.
- Capabilities with a single static implementation devirtualize to direct C calls (zero vtable indirection); capabilities with multiple implementations use dictionary passing.
- `cargo fmt --all -- --check`, `RUSTFLAGS="-D warnings" cargo test --workspace --locked`, and `cargo clippy --workspace --all-targets --locked -- -D warnings` must all pass cleanly.

---

### File Structure

- Modify: `crates/faro-c11/src/codegen.rs` — add `contract_mode: ContractMode` to `CodegenOptions`, lower contracts (`require`, `ensure`, `onfail`, `old()`, `InvariantCheck`, `ContractCheck` loop `invariant`/`decreases`), and wire capability lowering.
- Create: `crates/faro-c11/src/caps.rs` — capability analysis (static devirtualization detection + dynamic capability vtable & context stack emission for `PushCap`/`PopCap`/`CapOp`).
- Create: `crates/faro-c11/src/c_abi.rs` — `CAbiOptions`, `CAbiBundle`, `emit_c_abi_library` generating standalone C11 public `.h` header and `.c` library wrappers for `@repr(C)` types and exported `pub fn`s.
- Modify: `crates/faro-c11/src/lib.rs` — expose `pub mod caps; pub mod c_abi;`, add `compile_c11_static_lib` and `compile_c11_host_with_lib` helpers.
- Create: `crates/faro-c11/tests/contracts_and_caps_tests.rs` — differential tests for contracts (`pub|all|none`, `old()`, `onfail`, `invariant`, `decreases`) and capabilities (`01_ledger_contract.faro`, dynamic polymorphism, static devirtualization, `with { Cap: inout dev }`).
- Create: `crates/faro-c11/tests/c_abi_embed_tests.rs` — end-to-end Entry Point A C11 host embedding test compiling a Faro ledger library into `libfaro_ledger.a` + `faro_ledger.h` and linking an external C11 host program against it.

---

### Task 1: Runtime Contract Codegen (`--contracts=pub|all|none`)

**Files:**
- Modify: `crates/faro-c11/src/codegen.rs`
- Modify: `crates/faro-c11/src/rc.rs` (only if `Rvalue::ReadOld` needs RC classification)
- Create: `crates/faro-c11/tests/contracts_and_caps_tests.rs`

**Interfaces:**
- Consumes: `faro_mir::{ContractMode, ContractKind, MirContractClause, MirOldCapture, MirStmt::ContractCheck, MirStmt::InvariantCheck, Rvalue::ReadOld}`.
- Produces:
  - `CodegenOptions::contract_mode: ContractMode` (default `ContractMode::All`).
  - Full C11 emission for `requires`, `old_captures`, `ensures`, `onfails`, `InvariantCheck`, and `ContractCheck` (`LoopInvariant` / `LoopDecreases`), trapping with `faro_trap("contract", ...)` (exit `101`) on violation.

- [ ] **Step 1: Add `contract_mode: ContractMode` to `CodegenOptions` and update `collect_emitted_fns`**
  - Include `requires` / `ensures` / `onfails` / `old_captures` / struct `invariants` `eval_fn`s in `collect_emitted_fns` ONLY when active under `opts.contract_mode`:
    - `ContractMode::None`: none active.
    - `ContractMode::PubOnly`: `func.requires` (when `func.is_pub`) and `struct_def.invariants` (when `struct_def.is_pub` and `is_ctor == true`).
    - `ContractMode::All`: all `requires`, `old_captures`, `ensures`, `onfails`, `invariants`, `LoopInvariant`, `LoopDecreases`.

- [ ] **Step 2: Lower `old_captures`, `requires`, `ensures`, `onfails`, `InvariantCheck`, and `ContractCheck`**
  - Inspect `crates/faro-mir/src/lower.rs` and `crates/faro-mir/src/interp.rs` for the exact parameter layout of `eval_fn` for `requires`, `old_captures`, `ensures`, `onfails`, and `invariants` (params order, `result`/`err` param, `ReadOld` slots).
  - For functions with active `old_captures`: emit a small local snapshot struct `FaroOld_<fn_id>` populated at function entry (right after `requires` pass), pass `const FaroOld_<fn_id> *faro_old_ctx` to `ensures`/`onfails` `eval_fn`s so `Rvalue::ReadOld(slot)` reads `faro_old_ctx-><slot>` (duping if RC-managed!), and drop all RC-managed fields of `FaroOld_<fn_id>` on every `Return`/`Fail` exit (zero leaks!).
  - For `MirStmt::ContractCheck { kind: LoopInvariant, cond, .. }`: when `All`, trap if `!cond`.
  - For `MirStmt::ContractCheck { kind: LoopDecreases, cond, loop_header, .. }`: when `All`, track per-`loop_header` `bool has_prev` + `int64_t prev_val` (resetting if needed); trap if `cur < 0 || (has_prev && cur >= prev_val)`, else set `has_prev = true; prev_val = cur;`.
  - For `MirStmt::InvariantCheck { type_name, value, is_ctor, .. }`: invoke each `MirStructDef.invariants` `eval_fn` with `&value` (or `value`), trapping if false.

- [ ] **Step 3: Write differential & mode-gating tests in `crates/faro-c11/tests/contracts_and_caps_tests.rs`**
  - Test `require`, `ensure`, `onfail`, `old(...)` (both scalar and `String` snapshots with 0 leaks!), struct `invariant`, loop `invariant`, and `decreases`.
  - Test violation traps (`exit 101`) for each clause under `ContractMode::All`.
  - Test `ContractMode::PubOnly`: `pub fn` `require` and `pub struct` ctor `invariant` still trap (`101`), while `ensure`/`onfail` and private `fn` `require` do NOT trap (and emit 0 calls in C source).
  - Test `ContractMode::None`: zero contract checks emitted and no traps.

- [ ] **Step 4: Verify & commit**
  - Run `cargo fmt --all -- --check && RUSTFLAGS="-D warnings" cargo test -p faro-c11 --locked && cargo clippy -p faro-c11 --all-targets --locked -- -D warnings`.
  - Commit: `feat(c11): lower runtime contracts (require, ensure, onfail, old, invariant, decreases)`

---

### Task 2: Capability Dictionary Passing + Static Devirtualization (`caps.rs`)

**Files:**
- Create: `crates/faro-c11/src/caps.rs`
- Modify: `crates/faro-c11/src/codegen.rs`
- Modify: `crates/faro-c11/src/lib.rs`
- Modify: `crates/faro-c11/tests/contracts_and_caps_tests.rs`

**Interfaces:**
- Consumes: `MirProgram::cap_impls`, `MirStmt::PushCap`, `MirStmt::PopCap`, `MirCallee::CapOp`.
- Produces:
  - `faro_c11::caps`:
    - `pub enum CapDispatchMode { Devirtualized { impl_type: String, ops: BTreeMap<String, MirFnId> }, Dynamic }`
    - `pub struct CapAnalysis { pub caps: BTreeMap<String, CapDispatchMode>, pub cap_using_fns: BTreeSet<MirFnId>, pub op_order: BTreeMap<String, Vec<String>> }`
    - `pub fn analyze_caps(program: &MirProgram) -> CapAnalysis`
  - C11 lowering in `codegen.rs`:
    - For `CapDispatchMode::Devirtualized`: `MirCallee::CapOp` emits a direct C function call (`mangled(op_fn)(self_ptr, args...)`) with **zero vtable indirection**!
    - For `CapDispatchMode::Dynamic`: generates `FaroCapVtable_<Cap>` + `FaroCapFrame_<Cap>` linked stack on the C call stack (zero heap allocation for `with { Cap: impl }`!), passing `FaroCapCtx *faro_caps` only to functions in `cap_using_fns`, with `PushCap` pushing a stack frame (pointing to `&inout_place` for `with { Cap: inout dev }` or a local copy for value binding) and `PopCap` popping it (and dropping any owned value copy on pop!).

- [ ] **Step 1: Implement `crates/faro-c11/src/caps.rs` with unit tests**
  - Scan `program.cap_impls` to group implementations by `cap_name`.
  - Classify a capability as `Devirtualized` when it has exactly 1 concrete implementation in `program.cap_impls` (and no dynamic `PushCap` of another type); otherwise `Dynamic`.
  - Compute `cap_using_fns`: fixed-point transitive closure of functions containing `PushCap` or `CapOp` or calling another `cap_using_fn` (plus any closure/indirect call targets if needed).
  - Note: even for `Devirtualized`, the receiver `self` value is still bound by `PushCap` (e.g., `with { Clock: clk }` or `with { Clock: inout clk }` where `clk` is a runtime struct instance!), so `FaroCapCtx` carries the typed `self` pointer (`ImplType *`) while `CapOp` calls the concrete `mangled(op_fn)` **directly** without a vtable function pointer!

- [ ] **Step 2: Wire `caps.rs` into `codegen.rs`**
  - Emit `FaroCapCtx` struct + per-cap vtables (for `Dynamic` caps only) and typed receiver stack pointers (for `Devirtualized` caps).
  - Pass `FaroCapCtx *faro_caps` as an extra parameter to `cap_using_fns` (and initialize `FaroCapCtx faro_caps = {0};` in `main()` / `@test` harness).
  - Lower `MirStmt::PushCap`, `MirStmt::PopCap`, and `MirCallee::CapOp` (including `inout` receiver mutation, fallible cap ops with `unwind_fail_bb`, and proper RC cleanup on `PopCap` and early `Return`/`Fail`!).

- [ ] **Step 3: Write differential & devirtualization tests in `crates/faro-c11/tests/contracts_and_caps_tests.rs`**
  - Test `spec/examples/valid/01_ledger_contract.faro` (`debit` with `uses [Clock]`, `with { Clock: clk }`, full `require`/`ensure`/`onfail`/`old()` contracts) differentially against `faro-mir` with `check_leaks: true`!
  - Assert that single-impl `Clock` in `01_ledger_contract.faro` is **statically devirtualized** (no vtable struct emitted for `Clock`, direct C call emitted).
  - Test dynamic capability polymorphism: 2 distinct `impl StoreCap` / `impl Clock` selected via `if/else` at runtime, verifying both branches dispatch to the right implementation.
  - Test `with { CounterCap: inout counter }` mutating receiver state across nested calls and preserving state on return & `?` fail unwind, with `faro_rt_live_allocs() == 0`!

- [ ] **Step 4: Verify & commit**
  - Run `cargo fmt --all -- --check && RUSTFLAGS="-D warnings" cargo test -p faro-c11 --locked && cargo clippy -p faro-c11 --all-targets --locked -- -D warnings`.
  - Commit: `feat(c11): lower capabilities with dictionary passing and static devirtualization`

---

### Task 3: C ABI Library & Header Export (`c_abi.rs`) + Entry Point A Host Embedding Test

**Files:**
- Create: `crates/faro-c11/src/c_abi.rs`
- Modify: `crates/faro-c11/src/lib.rs`
- Create: `crates/faro-c11/tests/c_abi_embed_tests.rs`

**Interfaces:**
- Consumes: `emit_c11`, `CTypeRegistry`, `mangle_c_export_name`, `ContractMode`, `CcConfig`.
- Produces:
  - `faro_c11::c_abi`:
    - `pub struct CAbiOptions { pub header_guard: String, pub lib_prefix: String, pub contract_mode: ContractMode }`
    - `pub struct CAbiBundle { pub header_h: String, pub source_c: String, pub exported_fns: Vec<String>, pub exported_types: Vec<String> }`
    - `pub fn emit_c_abi_library(program: &MirProgram, opts: &CAbiOptions) -> Result<CAbiBundle, String>`
  - `faro_c11::compile_c11_static_lib(c_source: &Path, output_lib: &Path, config: &CcConfig) -> Result<(), String>`
  - `faro_c11::compile_c11_host_with_lib(host_c: &Path, include_dir: &Path, static_lib: &Path, output_exe: &Path, config: &CcConfig) -> Result<(), String>`

- [ ] **Step 1: Implement `crates/faro-c11/src/c_abi.rs`**
  - Generate standalone public C11 header (`header_h`):
    - Include guard (`#ifndef <GUARD> / #define <GUARD>`), `#include <stdint.h>`, `#include <stdbool.h>`, `#include <stddef.h>`, `#ifdef __cplusplus extern "C" { #endif`.
    - Export all `pub` `@repr(C)` structs and `pub` unit enums (and any `pub` plain-data structs referenced by exported `pub fn` signatures) with clean C names.
    - Export `<prefix>_init(void)`, `<prefix>_cleanup(void)`, `<prefix>_live_allocs(void)` lifecycle functions.
    - For each C-ABI-compatible top-level `pub fn` (excluding `@test`, `main`, closures, and functions taking non-C-ABI internal generics — or supporting `Result<T, E>` via a clean exported `typedef struct <prefix>_<fn>_result { bool is_ok; <OkT> ok; <ErrT> err; }`): emit its clean C prototype in `header_h` and its `extern` wrapper definition in `source_c` (bridging to the internal mangled Faro function and forwarding any capability struct or zero-cap context!).
    - Keep `source_c` self-contained (includes `"faro_rt.h"`, has NO `int main(void)`).

- [ ] **Step 2: Add `compile_c11_static_lib` and `compile_c11_host_with_lib` to `crates/faro-c11/src/lib.rs`**
  - `compile_c11_static_lib` compiles `c_source` -> `lib.o` and `faro_rt.c` -> `faro_rt.o` with `cc -c`, then runs `ar rcs <output_lib> lib.o faro_rt.o`.
  - `compile_c11_host_with_lib` compiles `host_c` with `-I <include_dir>` and links `<static_lib>` into `<output_exe>`.

- [ ] **Step 3: Write End-to-End Entry Point A Test (`crates/faro-c11/tests/c_abi_embed_tests.rs`)**
  - Compile a Faro business-logic ledger module (`@repr(C) pub struct Account`, `pub enum LedgerErr { Insufficient, Frozen }`, `pub fn debit(inout acc: Account, amount: u64, now: u64) -> u64 ! LedgerErr` with full `require`/`ensure`/`onfail`/`old()` contracts, plus a pure `pub fn can_debit(acc: Account, amount: u64) -> bool`) into `libfaro_ledger.a` + `faro_ledger.h`.
  - Compile an external C11 host program (`host_app.c`) with `-std=c11 -Wall -Wextra -Werror -Wpedantic` that `#include "faro_ledger.h"`, links `libfaro_ledger.a`, and verifies:
    1. `faro_ledger_init()` succeeds.
    2. Valid `debit(&acc, 30, 1000)` returns `is_ok == true`, `ok == 70`, `acc.balance == 70`, `acc.updated_at == 1000`.
    3. `debit(&acc, 999, 2000)` returns `is_ok == false`, `err == LedgerErr_Insufficient`, and `acc.balance == 70`, `acc.updated_at == 1000` (`onfail` preserved!).
    4. Frozen account returns `LedgerErr_Frozen`.
    5. `debit(&acc, 0, 3000)` traps (`exit 101`) due to `require amount > 0` under `ContractMode::PubOnly`!
    6. `faro_ledger_cleanup()` + `faro_ledger_live_allocs() == 0`!

- [ ] **Step 4: Run full workspace verification & commit**
  - Run `cc -std=c11 -Wall -Wextra -Werror -Wpedantic -c crates/faro-c11/runtime/faro_rt.c -o /dev/null`, `cargo fmt --all -- --check`, `RUSTFLAGS="-D warnings" cargo test --workspace --locked --quiet`, and `cargo clippy --workspace --all-targets --locked -- -D warnings`.
  - Commit: `feat(c11): add C ABI static library and header exporter (Entry Point A)`

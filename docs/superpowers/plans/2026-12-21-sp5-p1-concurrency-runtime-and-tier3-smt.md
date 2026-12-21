# SP5 Plan 1: Structured Concurrency C11 Runtime & Tier 3 SMT Verification (`@verify` + Z3)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Deliver SP5: a hosted structured concurrency C11 runtime (`kqueue`/`epoll` reactor + completion-style owned-buffer I/O + `FaroTaskScope` with cooperative `spawn` and `pthread` `spawn_parallel` + `faro_rc_mark_mt`) wired to `faro-c11`, AND a Tier 3 SMT-LIB2 VC generator + Z3 prover (`faro-verify::smt`) that proves `@verify` pure/array functions (including `09_verify_find.faro`), elides proven runtime contract checks in `faro-c11`, and integrates with `faro-cli` and `faro-mcp`.

**Architecture:** Hosted `faro_rt.{h,c}` adds `FaroReactor` (`kqueue` on Apple/BSD, `epoll` on Linux) and `FaroTaskScope` (`spawn` cooperative queue + `spawn_parallel` POSIX threads with `faro_rc_mark_mt` on closure environments), while freestanding `faro_rt_freestanding.h` remains untouched and zero-libc. `faro-mir` preserves `@verify` (`MirFn::is_verify`), `faro-verify/src/smt.rs` generates SMT-LIB2 verification conditions for pure/integer/slice/loop `@verify` functions and invokes `z3 -in` via `std::process::Command` (zero external Rust crates, graceful `SolverUnavailable` when `z3` is absent), and `faro-c11` elides runtime contract checks for `CodegenOptions::proven_fns`.

**Tech Stack:** Rust 2021 stdlib only, ISO C11 + POSIX `<pthread.h>` + `<sys/event.h>` (`kqueue`) / `<sys/epoll.h>` (`epoll`), Z3 SMT solver (`/opt/homebrew/bin/z3` or `z3` on `PATH`).

## Global Constraints

- Zero third-party Rust crates and zero third-party C libraries (only OS POSIX `pthread` / `kqueue` / `epoll`).
- `faro_rt_freestanding.h` remains strictly freestanding (zero POSIX/libc headers).
- All hosted C11 tests verify `faro_rt_live_allocs() == 0` (including across `spawn_parallel` pthreads with `faro_rc_mark_mt`).
- Remember to clean old build artifacts (`cargo clean`) after final verification.
- `cargo fmt --all -- --check`, `RUSTFLAGS="-D warnings" cargo test --workspace --locked`, and `cargo clippy --workspace --all-targets --locked -- -D warnings` must all pass cleanly.

---

### File Structure

- Modify: `crates/faro-c11/runtime/faro_rt.h` & `crates/faro-c11/runtime/faro_rt.c` — add `FaroReactor` (`kqueue`/`epoll` + owned-buffer I/O) and `FaroTaskScope` (`spawn`, `spawn_parallel` with `<pthread.h>` + `faro_rc_mark_mt`, cancellation, deterministic join).
- Modify: `crates/faro-c11/src/{lib,builtins,codegen,rc}.rs` — add `-pthread` support, lower `task.scope`, `TaskScope.spawn`, `TaskScope.spawn_parallel`, and add `CodegenOptions::proven_fns: BTreeSet<MirFnId>` for Tier 3 zero-cost contract elision.
- Create: `crates/faro-c11/tests/concurrency_c11_tests.rs` — host C11 runtime tests (`kqueue`/`epoll`, owned-buffer I/O, `FaroTaskScope`) and differential Faro `task.scope`/`spawn`/`spawn_parallel` tests.
- Modify: `crates/faro-mir/src/{ir,lower}.rs` — preserve `MirFn::is_verify: bool` from `@verify`.
- Create: `crates/faro-verify/src/smt.rs` & modify `crates/faro-verify/src/lib.rs` — Tier 3 SMT-LIB2 VC generator + Z3 prover (`prove_fn_tier3`, `prove_workspace_tier3`).
- Create: `crates/faro-verify/tests/tier3_smt_tests.rs` — Z3 proof tests (`09_verify_find.faro`, pure arithmetic, counterexample disproof).
- Modify: `crates/faro-mcp/src/tools.rs` & `crates/faro-cli/src/main.rs` & `crates/faro-cli/tests/cli_tests.rs` — wire Tier 3 into `run_contracts`, `faro test --tier3`, and `faro build --verify-elide`.

---

### Task 1: Structured Concurrency C11 Runtime (`FaroReactor` `kqueue`/`epoll` + `FaroTaskScope` + `pthread` `spawn_parallel`)

**Files:**
- Modify: `crates/faro-c11/runtime/faro_rt.h`
- Modify: `crates/faro-c11/runtime/faro_rt.c`
- Modify: `crates/faro-c11/src/lib.rs`
- Create: `crates/faro-c11/tests/concurrency_c11_tests.rs`

**Interfaces:**
- Produces in `faro_rt.h`:
  - `typedef void (*FaroTaskFn)(void *env);`
  - `FaroReactor *faro_reactor_new(void);`
  - `void faro_reactor_drop(FaroReactor *r);`
  - `int faro_reactor_wait_readable(FaroReactor *r, int fd, int timeout_ms);` (`1` = readable, `0` = timeout, `-1` = error; uses `kqueue` on Apple/BSD, `epoll` on Linux)
  - `size_t faro_io_read_owned(int fd, FaroVec *buf, size_t max_bytes);` (completion-style owned-buffer read into a `Vec<u8>`)
  - `size_t faro_io_write_owned(int fd, FaroVec buf);` (takes ownership of `Vec<u8>`, writes bytes, drops `buf`)
  - `FaroTaskScope *faro_task_scope_begin(void);`
  - `void faro_task_scope_spawn(FaroTaskScope *scope, FaroTaskFn fn, void *env);` (cooperative same-thread task; retains/releases `env` if non-NULL RC payload)
  - `void faro_task_scope_spawn_parallel(FaroTaskScope *scope, FaroTaskFn fn, void *env);` (marks `env` MT via `faro_rc_mark_mt(env)` when non-NULL, launches `pthread_create` worker)
  - `void faro_task_scope_cancel(FaroTaskScope *scope);`
  - `bool faro_task_scope_is_cancelled(const FaroTaskScope *scope);`
  - `void faro_task_scope_end(FaroTaskScope *scope);` (executes queued cooperative tasks, joins all parallel pthreads, drops all RC task envs, frees scope)

- [ ] **Step 1: Implement `FaroReactor` and `FaroTaskScope` in `crates/faro-c11/runtime/faro_rt.{h,c}`**
  - Ensure `faro_rt.c` compiles cleanly under `cc -std=c11 -Wall -Wextra -Werror -Wpedantic -pthread` on macOS (`kqueue`) and Linux (`epoll`, with `_POSIX_C_SOURCE 200809L` when needed).
  - Track internal allocations via `faro_rt_malloc`/`faro_rt_free` so `faro_rt_live_allocs() == 0` when all reactors and scopes end.
  - Ensure `faro_task_scope_spawn_parallel` calls `faro_rc_mark_mt(env)` BEFORE `pthread_create` (respecting the thread-confinement pre-share invariant!).
  - Add `-pthread` to `CcConfig::default()` in `crates/faro-c11/src/lib.rs` (skipping `-pthread` in `compile_c11_freestanding_obj` and `compile_c11_wasm`!).

- [ ] **Step 2: Write host C11 concurrency tests in `crates/faro-c11/tests/concurrency_c11_tests.rs` & commit**
  - Test `FaroReactor` with an OS `pipe()`: write bytes to write-end, `faro_reactor_wait_readable` returns `1`, `faro_io_read_owned` reads into `FaroVec`, `faro_io_write_owned` writes and drops `FaroVec`, verify `faro_rt_live_allocs() == 0`.
  - Test `FaroTaskScope`: cooperative `spawn` + parallel `spawn_parallel` across 4 pthreads sharing an `_Atomic uint64_t` counter and an RC-managed `FaroStr` capture (`faro_rc_mark_mt`), plus `faro_task_scope_cancel`, verifying all threads join before `faro_task_scope_end` returns and `faro_rt_live_allocs() == 0`.
  - Run `cc -std=c11 -Wall -Wextra -Werror -Wpedantic -pthread -c crates/faro-c11/runtime/faro_rt.c -o /dev/null`, `cargo fmt --all -- --check`, `RUSTFLAGS="-D warnings" cargo test -p faro-c11 --locked`, `cargo clippy -p faro-c11 --all-targets --locked -- -D warnings`.
  - Commit: `feat(c11): add kqueue/epoll FaroReactor and pthread FaroTaskScope to hosted runtime`

---

### Task 2: Lower `task.scope`, `TaskScope.spawn`, & `TaskScope.spawn_parallel` in `faro-c11`

**Files:**
- Modify: `crates/faro-c11/src/builtins.rs`
- Modify: `crates/faro-c11/src/codegen.rs`
- Modify: `crates/faro-c11/src/rc.rs`
- Modify: `crates/faro-c11/src/types.rs`
- Modify: `crates/faro-c11/tests/concurrency_c11_tests.rs`

**Interfaces:**
- Consumes: `FaroTaskScope` runtime API from Task 1, `MirCallee::Builtin { target: "task", method: "scope" }` and `MirCallee::Builtin { target: "TaskScope", method: "spawn" | "spawn_parallel" }`.
- Produces: full native C11 lowering of `task.scope(|s| { s.spawn(|| ...); s.spawn_parallel(|| ...); })`, including `faro_rc_mark_mt` on parallel-captured RC values and clean freestanding rejection.

- [ ] **Step 1: Lower `task.scope`, `TaskScope.spawn`, and `TaskScope.spawn_parallel`**
  - Map `TaskScope` in `types.rs` to `FaroTaskScope *` (so `s` passed into `task.scope(|s| ...)` is the live `FaroTaskScope *` handle!).
  - In `builtins.rs`:
    - `task.scope(body_closure)`: calls `FaroTaskScope *_sc = faro_task_scope_begin();`, invokes `body_closure(_sc)`, then calls `faro_task_scope_end(_sc);`, returning the body's result (reject in `freestanding` mode!).
    - `TaskScope.spawn(scope, task_closure)`: wraps `task_closure` and calls `faro_task_scope_spawn(scope, faro_task_tramp, env_or_box)`.
    - `TaskScope.spawn_parallel(scope, task_closure)`: marks any RC fields in `task_closure.env` MT (via a generated `faro_env_mark_mt_<id>` or `faro_rc_mark_mt` helper for `String`/`Vec`/`Shared`/closures!) and calls `faro_task_scope_spawn_parallel(scope, faro_task_tramp, env_or_box)`.
  - Ensure `rc.rs` `builtin_arg_mode` marks `("TaskScope", "spawn" | "spawn_parallel", 1) => ParamMode::Take` so the spawned closure is owned by the scope and dropped cleanly on `faro_task_scope_end`!

- [ ] **Step 2: Write Faro-to-C11 differential concurrency tests in `crates/faro-c11/tests/concurrency_c11_tests.rs` & commit**
  - Test real Faro source using `task.scope(|s| { s.spawn(|| ...); s.spawn_parallel(|| ...); })` with `static TICKS: Atomic<u64>` and captured `String` / `i64` values, verifying parity with `faro-mir` and `faro_rt_live_allocs() == 0`!
  - Run `cargo fmt --all -- --check && RUSTFLAGS="-D warnings" cargo test -p faro-c11 --locked && cargo clippy -p faro-c11 --all-targets --locked -- -D warnings`.
  - Commit: `feat(c11): lower task.scope, spawn, and parallel spawn_parallel to C11 runtime`

---

### Task 3: Tier 3 SMT-LIB2 VC Generator & Z3 Prover (`crates/faro-verify/src/smt.rs`)

**Files:**
- Modify: `crates/faro-mir/src/ir.rs` & `crates/faro-mir/src/lower.rs` (preserve `MirFn::is_verify: bool`)
- Create: `crates/faro-verify/src/smt.rs`
- Modify: `crates/faro-verify/src/lib.rs`
- Create: `crates/faro-verify/tests/tier3_smt_tests.rs`

**Interfaces:**
- Produces:
  - `MirFn::is_verify: bool`
  - `faro_verify::smt::{SmtStatus, SmtFnReport, prove_fn_tier3, prove_workspace_tier3, z3_available}`

- [ ] **Step 1: Preserve `MirFn::is_verify: bool` from `@verify` attribute in `faro-mir`**
  - Set `func.is_verify = true` in `crates/faro-mir/src/lower.rs` when `@verify` is present on a function.

- [ ] **Step 2: Implement `crates/faro-verify/src/smt.rs` (pure Rust SMT-LIB2 emitter + Z3 runner)**
  - Encode pure functions and integer/slice/array loops (covering `09_verify_find.faro` and pure arithmetic/branching/loop functions):
    - Map integer params/locals (`i64`/`u64`/`usize`/`u32`/etc.) to SMT `Int` with non-negativity axioms for unsigned types (`>= 0`).
    - Map `Slice<T>` to `(xs_len Int)` (`>= 0`) + `(xs_arr (Array Int Int))`.
    - Map `Option<T>` to `(opt_is_some Bool)` + `(opt_val Int)`.
    - Translate MIR expressions (`Binary`, `Unary`, `MatchTest`, `Len`, `Index`, `WrapOption`, `ExtractField`, `forall(lo..hi, |j| ...)` -> `(forall ((j Int)) (=> (and (<= lo j) (< j hi)) ...))`, `exists(lo..hi, |j| ...)` -> `(exists ((j Int)) (and (<= lo j) (< j hi) ...))`).
    - Generate sound Verification Conditions (VCs):
      1. **Loop Entry**: `requires ∧ pre_loop_state => loop_invariants`
      2. **Loop Preservation & Termination**: `requires ∧ loop_invariants ∧ loop_cond => (invariants_after_body ∧ decreases >= 0 ∧ decreases_after < decreases_before)` (and any early `return` inside the loop implies `ensures`!)
      3. **Post-Loop / Straight-Line Exit**: `requires ∧ (loop_invariants ∧ ¬loop_cond) => ensures`
    - For each VC, emit `(assert (not <vc>))` + `(check-sat)` and invoke `z3 -in -T:<timeout_secs>` via `std::process::Command`:
      - All VCs `unsat` -> `SmtStatus::Proved`
      - Any VC `sat` -> invoke `(get-model)` and return `SmtStatus::Counterexample(model)`
      - Timeout / `unknown` -> `SmtStatus::Unknown(reason)`
      - `z3` binary not found -> `SmtStatus::SolverUnavailable`

- [ ] **Step 3: Write Z3 proof tests in `crates/faro-verify/tests/tier3_smt_tests.rs` & commit**
  - `proves_09_verify_find_with_z3`: lowers `spec/examples/valid/09_verify_find.faro`, calls `prove_workspace_tier3`, and asserts `find` is `SmtStatus::Proved` (when `z3_available()` is true, which it is on this host!).
  - `proves_pure_arithmetic_clamp_and_abs_diff_with_z3`: proves straight-line branching `@verify` functions with `require` + `ensure`.
  - `disproves_buggy_verify_fn_with_counterexample`: mutates `find` or a clamp function to have an off-by-one bug and asserts `SmtStatus::Counterexample(...)`!
  - Run `cargo fmt --all -- --check && RUSTFLAGS="-D warnings" cargo test -p faro-mir -p faro-verify --locked && cargo clippy -p faro-mir -p faro-verify --all-targets --locked -- -D warnings`.
  - Commit: `feat(verify): add Tier 3 SMT-LIB2 VC generator and Z3 prover for @verify functions`

---

### Task 4: Wire Tier 3 Zero-Cost Elision (`faro-c11`), `faro-mcp` (`run_contracts`), & `faro-cli` (`--tier3` / `--verify-elide`)

**Files:**
- Modify: `crates/faro-c11/src/codegen.rs`
- Modify: `crates/faro-mcp/src/tools.rs` & `crates/faro-mcp/tests/mcp_tests.rs`
- Modify: `crates/faro-cli/src/main.rs` & `crates/faro-cli/tests/cli_tests.rs`

**Interfaces:**
- Consumes: `faro_verify::smt::{prove_workspace_tier3, SmtStatus}`.
- Produces:
  - `CodegenOptions::proven_fns: BTreeSet<MirFnId>` — skips runtime contract emission (`requires`, `ensures`, `onfails`, `old_captures`, `LoopInvariant`, `LoopDecreases`) for any `fn_id` proven by Tier 3 (per spec §6.4!).
  - `faro test --tier3 [--json] <file_or_dir>...`
  - `faro build --verify-elide ...`
  - `faro-mcp` `run_contracts` includes `tier3` proof status for `@verify` functions.

- [ ] **Step 1: Add `proven_fns: BTreeSet<MirFnId>` zero-cost contract elision in `crates/faro-c11/src/codegen.rs`**
  - When `opts.proven_fns.contains(&func.id)`, skip emitting `requires`, `old_captures`, `ensures`, `onfails`, `LoopInvariant`, and `LoopDecreases` checks inside `func` (and omit its unused contract `eval_fn`s in `collect_emitted_fns`!).
  - Add a test verifying `09_verify_find.faro` proven by Z3 -> `emit_c11` with `proven_fns` contains ZERO `faro_trap("contract"` in `find` and still passes all `@test`s natively with 0 leaks!

- [ ] **Step 2: Wire Tier 3 into `faro-mcp` (`run_contracts`) and `faro-cli` (`faro test --tier3`, `faro build --verify-elide`)**
  - `crates/faro-mcp/src/tools.rs`: in `run_contracts`, if any targeted function has `is_verify == true`, run `prove_fn_tier3` and include `"tier3": [{"fn_name": ..., "status": "proved"|"counterexample"|"unknown"|"solver_unavailable", ...}]` in the JSON result!
  - `crates/faro-cli/src/main.rs`:
    - Add `--tier3` flag to `faro test` (runs `prove_workspace_tier3` on `@verify` functions, reporting proved/counterexample/unknown in text and `--json`, exiting `1` on counterexample!).
    - Add `--verify-elide` flag to `faro build` (runs `prove_workspace_tier3` and populates `CodegenOptions::proven_fns` with all `SmtStatus::Proved` functions!).
  - Add end-to-end tests in `crates/faro-mcp/tests/mcp_tests.rs` and `crates/faro-cli/tests/cli_tests.rs` (testing `faro test --tier3 --json spec/examples/valid/09_verify_find.faro` and `faro build --verify-elide --emit=c`).

- [ ] **Step 3: Run full workspace verification & commit**
  - Run `cc -std=c11 -Wall -Wextra -Werror -Wpedantic -pthread -c crates/faro-c11/runtime/faro_rt.c -o /dev/null`, `cargo fmt --all -- --check`, `RUSTFLAGS="-D warnings" cargo test --workspace --locked --quiet`, and `cargo clippy --workspace --all-targets --locked -- -D warnings`.
  - Commit: `feat(c11,mcp,cli): wire Tier 3 Z3 verification and zero-cost contract elision`

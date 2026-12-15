# SP3 Plan 2: Core MIR → C11 Code Generator & Differential Execution Verification

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build the core MIR → ISO C11 code generator (`crates/faro-c11/src/{codegen,builtins}.rs`) covering functions, control flow, aggregates, Perceus RC emission, fallible `Result`/`Fail` unwinding, closures, `unique` linear discard, and hosted builtins, verified differentially against `faro-mir` with zero leaks.

**Architecture:** `emit_c11(program, opts)` uses `CTypeRegistry::from_program` (Task 3 of SP3 P1) for C11 type declarations + `dup`/`drop` helpers, `analyze_program_rc` (Task 4 of SP3 P1) for exact Perceus `Dup`/`Drop`/`DropOld`/`DupPlace`/`DropPlace`/`DropOldPlace`/`ResetReuse`/`edge_drops`/`after_term_drops`, and emits a self-contained ISO C11 translation unit compiling cleanly under `cc -std=c11 -Wall -Wextra -Werror`. Builtin lowering lives in `builtins.rs` (auto-generating per-type `FaroElemOps` descriptors for `Vec<T>`, `Map<K,V>`, `Store<T>`). A differential test suite compiles and runs native C11 binaries alongside `faro-mir::Interpreter` and asserts identical pass/fail/trap outcomes plus `faro_rt_live_allocs() == 0`.

**Tech Stack:** Rust 2021 stdlib only (`crates/faro-c11`), ISO C11 (`-std=c11 -Wall -Wextra -Werror`), `faro-mir` for differential verification.

## Global Constraints

- Zero third-party Rust crates and zero third-party C libraries.
- Every generated C11 file must compile cleanly with `cc -std=c11 -Wall -Wextra -Werror` (no unused variable/label/function warnings, no UB).
- Every normal-exiting native test must verify `faro_rt_live_allocs() == 0` (zero leaks, zero double-frees).
- Pure Copy / non-`Alloc` Faro functions emit zero RC calls (`faro_rc_*`, `faro_dup_*`, `faro_drop_*`).
- `cargo fmt --all -- --check`, `RUSTFLAGS="-D warnings" cargo test --workspace --locked`, and `cargo clippy --workspace --all-targets --locked -- -D warnings` must all pass cleanly.

---

### File Structure

- Create: `crates/faro-c11/src/codegen.rs` — `CodegenOptions`, `CodegenOutput`, `emit_c11`, C11 emitter for globals, functions, basic blocks, statements, rvalues, terminators, Perceus RC ops, fallible unwinding, closures, `DiscardUnique`, and host `main()` / `@test` runner harness.
- Create: `crates/faro-c11/src/builtins.rs` — C11 lowering for `MirCallee::Builtin` (`assert`, `forall`, `exists`, `size_of`, `align_of`, `str`/`String`, `Slice`/`MutSlice`, `Vec`, `Map`, `Store`, `Shared`, primitive methods) + `FaroElemOps` emitter per concrete element type.
- Modify: `crates/faro-c11/src/lib.rs` — expose `pub mod builtins; pub mod codegen;`, re-export `CodegenOptions`, `CodegenOutput`, `emit_c11`.
- Modify: `crates/faro-c11/runtime/faro_rt.h` & `crates/faro-c11/runtime/faro_rt.c` — only if small runtime helpers are needed by codegen/builtins (e.g., `faro_str_contains`, `faro_str_starts_with`, `faro_str_ends_with`, `faro_vec_with_capacity`, `faro_shared_new`/`faro_shared_get`).
- Create: `crates/faro-c11/tests/codegen_diff_tests.rs` — end-to-end differential test suite (`faro-mir` vs native C11 binary) with leak checking.

---

### Task 1: Core MIR → C11 Codegen (`codegen.rs` — Functions, CFG, Expressions, Aggregates, Globals, Perceus RC, & Test Harness)

**Files:**
- Create: `crates/faro-c11/src/codegen.rs`
- Modify: `crates/faro-c11/src/lib.rs`
- Create: `crates/faro-c11/tests/codegen_diff_tests.rs`

**Interfaces:**
- Consumes: `CTypeRegistry`, `analyze_program_rc`, `mangle_fn_name`, `mangle_field_name`, `mangle_ident`, `faro_rt.h`.
- Produces:
  - `pub struct CodegenOptions { pub emit_main: bool, pub emit_tests: bool, pub check_leaks: bool }` (with `Default`: `emit_main: true, emit_tests: false, check_leaks: true`)
  - `pub struct CodegenOutput { pub c_source: String, pub fn_names: BTreeMap<MirFnId, String> }`
  - `pub fn emit_c11(program: &MirProgram, opts: &CodegenOptions) -> Result<CodegenOutput, String>`

- [ ] **Step 1: Implement core `codegen.rs` structure**
  - Emit `#include "faro_rt.h"`, `CTypeRegistry::emit_decls()`, `static` global variable declarations + `const` storage + `static void faro_init_globals(void)` initializer.
  - Emit forward declarations for all `MirFn`s: `ParamMode::Inout` lowered as `<T> *`, `Borrow`/`Take` lowered as `<T>`.
  - Lower each `MirFn`:
    - Zero-initialize all non-param locals (`<T> _k = {0};` or `= 0;`), copy/alias params (`inout` param accessed via `(*p)`).
    - Emit basic blocks `bb0:`, `bb1:`, ... (suppressing unused-label warnings by only emitting labels targeted by `Goto`/`Branch`/`Call` or using `(void)0;`).
    - Lower `MirStmt::Assign`, `WriteStatic`, `Nop` (stub `DiscardUnique`, `PushCap`, `PopCap`, `ContractCheck`, `InvariantCheck` cleanly — `DiscardUnique` in Task 2, contracts/caps in SP3 P3!).
    - Lower `Rvalue`: `Use`, `Unary` (checked `neg`, `!`), `Binary` (checked integer ops via `faro_add_*`/`faro_sub_*`/`faro_mul_*`/`faro_div_*`/`faro_rem_*`, float ops, comparisons, `FaroStr` `==`/`!=`, bitwise, shifts, `Range`), `Tuple`, `Array`, `ArrayRepeat`, `Struct`, `Enum`, `WrapOption`, `WrapResult`, `PlaceRef`, `ReadStatic`, `ReadConst`, `Len`, `Discriminant`, `ExtractField`, `MatchTest`.
    - Lower `Terminator`: `Goto`, `Branch`, `Return`, `Call` (direct `MirCallee::Fn`), `Trap`, `Unreachable`.
    - Wire `FnRcPlan` (`Dup`, `Drop`, `DropOld`, `DupPlace`, `DropPlace`, `DropOldPlace`, `ResetReuse`, `edge_drops`, `after_term_drops`) into every block/stmt/terminator!
    - Emit host `int main(void)` when `opts.emit_main` or `opts.emit_tests` is true: run `faro_init_globals()`, invoke `entry_main` or every `@test` in `program.tests`, drop globals if needed, and assert `faro_rt_live_allocs() == 0` when `opts.check_leaks` is true (exiting non-zero with leak count if leaked).

- [ ] **Step 2: Write initial tests in `crates/faro-c11/tests/codegen_diff_tests.rs`**
  - Test arithmetic, loops (`while`/`for`/`break`/`continue`), `if`/`match`, structs (`@repr(C)` & normal), payloaded enums, tuples, fixed arrays, `Option`, `inout` mutation, `static`/`const`, and `String` RC ownership (zero leaks under `check_leaks: true`), verifying identical results between `faro-mir` and compiled C11 binary.

- [ ] **Step 3: Run tests & commit**
  - Run `cargo fmt --all -- --check && RUSTFLAGS="-D warnings" cargo test -p faro-c11 --locked && cargo clippy -p faro-c11 --all-targets --locked -- -D warnings`
  - Commit: `feat(c11): implement core MIR to C11 code generator with Perceus RC emission`

---

### Task 2: Fallible Functions (`Result`/`Fail`/`unwind_fail_bb`), Closures & Indirect Calls, and `DiscardUnique`

**Files:**
- Modify: `crates/faro-c11/src/codegen.rs`
- Modify: `crates/faro-c11/tests/codegen_diff_tests.rs`

**Interfaces:**
- Consumes: `MirFn::is_fallible`, `Terminator::Fail`, `Terminator::Call { unwind_fail_bb }`, `Rvalue::Closure`, `MirCallee::Indirect`, `MirStmt::DiscardUnique`, `MirStructDef::discard_fn`, `FaroClosure` in `types.rs`/`faro_rt.h`.
- Produces: full C11 lowering for `?` error propagation, closures with RC-managed captures, indirect function calls, and `unique` linear discard.

- [ ] **Step 1: Lower fallible functions (`is_fallible`, `Fail`, `unwind_fail_bb`)**
  - Fallible `MirFn` returns its `Result<OkTy, ErrTy>` C struct (`ret_ty` in MIR is the ok type or `Result` — check `faro-mir/src/lower.rs` so return type matches MIR `ret_ty` and `Fail` payload type!).
  - `Terminator::Return(v)` wraps `{ .is_ok = true, .u.ok = v }`; `Terminator::Fail(e)` wraps `{ .is_ok = false, .u.err = e }` (with `after_term_drops` applied after evaluating `v`/`e`!).
  - `Terminator::Call { unwind_fail_bb: Some(fb), .. }`: inspect `call_res.is_ok`; on true, store `call_res.u.ok` into `dst`, run `edge_drops[next_bb]`, `goto bb_next`; on false, store `call_res.u.err` into `dst`, run `edge_drops[fb]`, `goto bb_fb`.
  - `@test` harness: if a `@test` function is fallible and returns `!res.is_ok`, print failure and exit non-zero (matching `faro-mir`).

- [ ] **Step 2: Lower `Rvalue::Closure` & `MirCallee::Indirect`**
  - For each closure `MirFn` (which in `faro-mir` has captured values as leading `params[0..num_captures]`):
    - Generate a capture env struct `FaroEnv_<id>` + RC drop function `faro_env_drop_<id>` (dropping any RC-managed captured fields!).
    - Allocate the env via `faro_rc_alloc(sizeof(FaroEnv_<id>), FARO_TAG_CLOSURE, faro_env_drop_<id>)` (or `NULL` when zero captures — zero heap allocation for non-capturing closures!).
    - Generate a C trampoline `faro_tramp_<id>(void *env, ...call_args)` that unpacks captures from `env` and calls the closure `MirFn`, and store `{ .fn_ptr = (void (*)(void))faro_tramp_<id>, .env = env }` in `FaroClosure`.
  - For `MirCallee::Indirect(op)`: cast `closure.fn_ptr` to the exact C function pointer type matching `(void *, <arg_tys>...) -> <ret_ty>` and invoke with `closure.env` as the first argument.

- [ ] **Step 3: Lower `MirStmt::DiscardUnique`**
  - Look up `MirStructDef.discard_fn` for the local's struct type; if `Some(fn_id)`, emit a direct call passing the local (`take` or `inout` matching `discard_fn.params[0].mode`) and zero out the local if needed so it is not double-discarded.

- [ ] **Step 4: Add differential tests & commit**
  - Test fallible functions with `?` propagation, `match` on `Result`, `unwind_fail_bb` cleanup of RC locals (zero leaks on error path!), capturing closures (capturing `i64` + `String`), indirect calls, and `unique struct` `discard` invocation.
  - Run `cargo fmt --all -- --check && RUSTFLAGS="-D warnings" cargo test -p faro-c11 --locked && cargo clippy -p faro-c11 --all-targets --locked -- -D warnings`.
  - Commit: `feat(c11): lower fallible functions, closures, indirect calls, and DiscardUnique`

---

### Task 3: Hosted Builtins Lowering (`builtins.rs` + Runtime Helpers)

**Files:**
- Create: `crates/faro-c11/src/builtins.rs`
- Modify: `crates/faro-c11/src/codegen.rs`
- Modify: `crates/faro-c11/src/lib.rs`
- Modify: `crates/faro-c11/runtime/faro_rt.h` & `crates/faro-c11/runtime/faro_rt.c` (only minimal helpers needed by builtins, e.g., `faro_str_contains`, `faro_str_starts_with`, `faro_str_ends_with`, `faro_str_as_bytes`, `faro_vec_with_capacity`, `faro_shared_new`/`faro_shared_get`)
- Modify: `crates/faro-c11/tests/codegen_diff_tests.rs`

**Interfaces:**
- Consumes: `MirCallee::Builtin { target, method }`, `CTypeRegistry`, `faro_rt.h` (`FaroStr`, `FaroSlice`, `FaroVec`, `FaroMap`, `FaroStore`, `FaroHandle`).
- Produces:
  - `faro_c11::builtins`: helper emitting static `FaroElemOps` descriptors per concrete element type `T` (wiring `dup_elem`/`drop_elem`/`eq_elem`/`hash_elem` to `CTypeRegistry`) and lowering `MirCallee::Builtin` calls cleanly to ISO C11 statements/expressions.

- [ ] **Step 1: Add any small missing runtime helpers to `faro_rt.h` / `faro_rt.c`**
  - Keep `faro_rt.c` `-std=c11 -Wall -Wextra -Werror -Wpedantic` clean and zero-leak tracked.
  - Add `faro_str_contains`, `faro_str_starts_with`, `faro_str_ends_with`, `faro_str_as_bytes`, `faro_vec_with_capacity`, `faro_shared_new` / `faro_shared_dup` / `faro_shared_drop` / `faro_shared_get` (if `Shared<T>` builtins are used).

- [ ] **Step 2: Implement `crates/faro-c11/src/builtins.rs` and wire into `codegen.rs`**
  - Global builtins: `assert`, `forall`, `exists` (looping over `Range` and invoking the predicate `FaroClosure`), `size_of`, `align_of`.
  - `str` / `String`: `len`, `is_empty`, `eq`, `concat`, `slice`, `as_bytes`, `contains`, `starts_with`, `ends_with`, `copy`, `from_i64` / `to_string`.
  - `Slice` / `MutSlice`: `len`, `is_empty`, `get` (returning `Option<T>`), `slice`, `split_at`, `copy_from_slice` / `set` (for `MutSlice`).
  - `Vec`: `new`, `with_capacity`, `len`, `is_empty`, `push`, `try_push`, `pop`, `get` (returning `Option<T>` with `dup` if RC!), `set`, `clear`, `copy`, `as_slice`.
  - `Map`: `new`, `len`, `is_empty`, `contains`, `get` (returning `Option<V>` with `dup` if RC!), `insert`, `remove` (returning `Option<V>`), `copy`.
  - `Store`: `new`, `len`, `insert`, `get` (returning `Option<T>` with `dup` if RC!), `get_mut`, `remove` (returning `Option<T>`).
  - Primitive methods (`u8..usize`, `i8..i64`, `f32`, `f64`, `bool`, `char`): `min`, `max`, `abs`, `wrapping_add/sub/mul`, `saturating_add/sub/mul`, `to_string`, numeric conversions.

- [ ] **Step 3: Add differential tests for all hosted builtins & commit**
  - Test `assert`, `forall`/`exists`, `String` ops, `Slice` ops, `Vec<i64>` & `Vec<String>` (push/pop/get/set/copy/CoW), `Map<String, i64>` & `Map<String, String>`, `Store<Node>` + `Handle<Node>`, primitive methods — all verified differentially against `faro-mir` with `faro_rt_live_allocs() == 0`!
  - Run `cc -std=c11 -Wall -Wextra -Werror -Wpedantic -c crates/faro-c11/runtime/faro_rt.c -o /dev/null`, `cargo fmt --all -- --check`, `RUSTFLAGS="-D warnings" cargo test -p faro-c11 --locked`, `cargo clippy -p faro-c11 --all-targets --locked -- -D warnings`.
  - Commit: `feat(c11): lower hosted Faro builtins and per-type FaroElemOps descriptors`

---

### Task 4: Differential Corpus Verification (`faro-mir` vs Native C11 Binary on Real Faro Examples & Phase 0b Algorithms)

**Files:**
- Modify: `crates/faro-c11/tests/codegen_diff_tests.rs`
- Modify: `crates/faro-c11/src/codegen.rs` / `crates/faro-c11/src/builtins.rs` (any edge-case polish surfaced by real corpus programs)

**Interfaces:**
- Consumes: `spec/examples/valid/02_view_lexer.faro`, `spec/examples/valid/09_verify_find.faro`, and Phase 0b pure-algorithm references + hidden `@test` pairs (`bench/phase0b/references/faro/a*.faro` + `bench/phase0b/tests/a*_test.faro`).
- Produces: automated differential regression suite proving real non-trivial Faro programs compile with `-std=c11 -Wall -Wextra -Werror`, match `faro-mir` test results identically, and exit with `faro_rt_live_allocs() == 0`.

- [ ] **Step 1: Add real-corpus differential tests in `crates/faro-c11/tests/codegen_diff_tests.rs`**
  - Compile & run native C11 tests for `spec/examples/valid/02_view_lexer.faro` (with `@test` driver), `spec/examples/valid/09_verify_find.faro` (with `@test` driver), and all 8 Phase 0b `algorithms` pairs (`a01`–`a08`, skipping/handling any cap-only test if present, or running all 8 directly!).
  - Assert for every pair:
    1. `faro-mir::Interpreter::run_tests()` passes all `@test`s.
    2. `faro_c11::emit_c11` + `compile_c11_exe` (`-std=c11 -Wall -Wextra -Werror`) succeeds cleanly.
    3. Executing the native C11 binary exits `0` with `faro_rt_live_allocs() == 0`!
  - Fix any genuine MIR lowering / C11 codegen edge cases uncovered by the 8 real algorithm programs (e.g., nested loops, `Option`/`Result` pattern matching, slice/string indexing, `Vec`/`Map`/`Store` methods, char/u8 comparisons).

- [ ] **Step 2: Run full workspace verification & commit**
  - Run `cc -std=c11 -Wall -Wextra -Werror -Wpedantic -c crates/faro-c11/runtime/faro_rt.c -o /dev/null`, `cargo fmt --all -- --check`, `RUSTFLAGS="-D warnings" cargo test --workspace --locked --quiet`, and `cargo clippy --workspace --all-targets --locked -- -D warnings`.
  - Commit: `test(c11): add differential faro-mir vs native C11 corpus verification suite`

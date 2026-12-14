# SP3 Plan 1: Perceus C11 Runtime & `faro-c11` Foundation Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build the zero-dependency `crates/faro-c11` crate with the standalone hosted Perceus C11 runtime (`faro_rt.h` / `faro_rt.c`), deterministic C11 name mangling & type-layout emitter, and MIR-level Perceus RC/FBIP liveness and dup/drop/reuse analysis.

**Architecture:** `faro-c11` embeds `runtime/faro_rt.h` and `runtime/faro_rt.c` via `include_str!` so any generated C11 translation unit can compile standalone with `cc -std=c11 -Wall -Wextra -Werror` (zero third-party C or Rust dependencies). On the compiler side, `mangle.rs` maps Faro symbols to collision-free C11 identifiers, `types.rs` lowers `faro_types::ty::Ty` and `MirProgram` structs/enums/tuples/options/results into deterministic C11 `typedef`s (preserving `@repr(C)`), and `rc.rs` performs backward liveness + last-use analysis on `MirFn` to emit exact Perceus `Dup`/`Drop`/`Reuse` plans—producing zero RC operations for pure value (`Copy`) types and non-`Alloc` functions.

**Tech Stack:** Rust 2021 stdlib only (`crates/faro-c11`), ISO C11 (`-std=c11 -Wall -Wextra -Werror`, `<stdint.h>`, `<stdbool.h>`, `<stddef.h>`, `<stdatomic.h>`, `<stdlib.h>`, `<stdio.h>`, `<string.h>`), host `cc` / `clang` invoked via `std::process::Command` in integration tests.

## Global Constraints

- Zero third-party Rust crates across all workspace crates (`Cargo.toml` & `crates/faro-c11/Cargo.toml` use only workspace crates and Rust `std`).
- Zero third-party C libraries; runtime compiles cleanly under `cc -std=c11 -Wall -Wextra -Werror`.
- Non-atomic RC by default (`FaroRcHeader.rc` is plain `int64_t`), upgrading to atomic operations only when `FARO_RC_MT` flag is set (`faro_rc_mark_mt`).
- Functions without `Alloc` and types with `Copy` / value-only semantics emit zero RC instructions and zero heap allocations.
- All runtime tests must verify `faro_rt_live_allocs() == 0` on normal exit.
- `cargo fmt --all -- --check`, `RUSTFLAGS="-D warnings" cargo test --workspace --locked`, and `cargo clippy --workspace --all-targets --locked -- -D warnings` must all pass cleanly.

---

### File Structure

- Modify: `Cargo.toml` — add `"crates/faro-c11"` to workspace `members`.
- Create: `crates/faro-c11/Cargo.toml` — zero external deps; depends on `faro-diag`, `faro-syntax`, `faro-types`, `faro-check`, `faro-mir`.
- Create: `crates/faro-c11/runtime/faro_rt.h` — public C11 header for Perceus RC header/ops, traps, checked integer arithmetic, `FaroStr`, `FaroSlice`, `FaroVec`, `FaroMap`, `FaroStore`, `FaroHandle`, leak-counter API.
- Create: `crates/faro-c11/runtime/faro_rt.c` — C11 implementation of the hosted Perceus runtime with FBIP unique-in-place updates for `FaroVec`/`FaroMap`, generational `FaroStore`, and `faro_rt_live_allocs()`.
- Create: `crates/faro-c11/src/lib.rs` — public crate entry (`FARO_RT_H`, `FARO_RT_C`, `mangle`, `types`, `rc`, `CcConfig`, `compile_and_run_c11` test/build helper).
- Create: `crates/faro-c11/src/mangle.rs` — C11 keyword escaping and deterministic symbol/type mangling.
- Create: `crates/faro-c11/src/types.rs` — `CTypeRegistry` lowering `MirProgram` + `Ty` into topologically ordered C11 `typedef` declarations (preserving `@repr(C)` layouts, tagged unions for enums/Option/Result, tuples, slices, arrays, and RC classification).
- Create: `crates/faro-c11/src/rc.rs` — Perceus RC/FBIP analysis pass over `MirFn` computing `RcPlan` (`is_rc_type`, per-block liveness, per-stmt `Dup`/`Drop`/`Reuse` actions, exit drops, and zero-RC fast-path for pure value functions).
- Create: `crates/faro-c11/tests/runtime_c11_tests.rs` — end-to-end C11 host compilation & execution tests exercising `faro_rt.c` under `cc -std=c11 -Wall -Wextra -Werror`.
- Create: `crates/faro-c11/tests/types_and_rc_tests.rs` — integration tests compiling generated C11 type declarations + verifying Perceus RC plans on real Faro programs lowered via `faro-mir`.

---

### Task 1: Workspace Crate Scaffold & Hosted Perceus Runtime Core (`faro_rt.h` / `faro_rt.c` — RC, Traps, Checked Arithmetic, `FaroStr`, `FaroSlice`)

**Files:**
- Modify: `Cargo.toml`
- Create: `crates/faro-c11/Cargo.toml`
- Create: `crates/faro-c11/runtime/faro_rt.h`
- Create: `crates/faro-c11/runtime/faro_rt.c`
- Create: `crates/faro-c11/src/lib.rs`
- Test: `crates/faro-c11/tests/runtime_c11_tests.rs`

**Interfaces:**
- Produces:
  - `faro_c11::FARO_RT_H: &str` and `faro_c11::FARO_RT_C: &str`
  - `faro_c11::CcConfig`, `faro_c11::compile_c11_exe(&Path, &Path, &CcConfig) -> Result<(), String>`
  - C11 runtime symbols in `faro_rt.h`:
    - `typedef void (*FaroDropFn)(void *payload);`
    - `typedef struct FaroRcHeader { int64_t rc; uint32_t flags; uint32_t tag; FaroDropFn drop_fn; } FaroRcHeader;` (`FARO_RC_MT = 1u`)
    - `void *faro_rc_alloc(size_t payload_size, uint32_t tag, FaroDropFn drop_fn);`
    - `void faro_rc_inc(void *payload);`
    - `void faro_rc_dec(void *payload);`
    - `bool faro_rc_is_unique(const void *payload);`
    - `void *faro_rc_reset_reuse(void *payload, size_t new_size, uint32_t tag, FaroDropFn drop_fn);`
    - `void faro_rc_mark_mt(void *payload);`
    - `int64_t faro_rt_live_allocs(void);`
    - `void faro_rt_reset_stats(void);`
    - `_Noreturn void faro_trap(const char *kind, const char *msg, const char *file, uint32_t offset);`
    - Checked integer ops (`faro_add_i64`, `faro_sub_i64`, `faro_mul_i64`, `faro_div_i64`, `faro_rem_i64`, plus `i8/i16/i32/u8/u16/u32/u64/isize/usize` variants and `faro_neg_i64` etc.)
    - `FaroStr` (`faro_str_static`, `faro_str_from_bytes`, `faro_str_dup`, `faro_str_drop`, `faro_str_eq`, `faro_str_concat`, `faro_str_slice`, `faro_str_len`, `faro_str_is_empty`, `faro_str_from_i64`)
    - `FaroSlice` (`struct FaroSlice { const void *ptr; size_t len; }`, `faro_slice_bounds_check`)

- [ ] **Step 1: Add `crates/faro-c11` to `Cargo.toml` and create `crates/faro-c11/Cargo.toml`**
  - Add `"crates/faro-c11"` to workspace `members` in `Cargo.toml`.
  - Create `crates/faro-c11/Cargo.toml` with zero external crates (`faro-diag`, `faro-syntax`, `faro-types`, `faro-check`, `faro-mir`).

- [ ] **Step 2: Write `crates/faro-c11/runtime/faro_rt.h` and `crates/faro-c11/runtime/faro_rt.c` (RC + Traps + Checked Math + `FaroStr` + `FaroSlice`)**
  - Ensure `FaroRcHeader` is max-aligned (e.g., `sizeof(FaroRcHeader) == 24` or padded to `32` bytes so `payload` is 16-byte aligned for all C11 scalar/struct types).
  - Non-atomic RC fast path: check `(hdr->flags & FARO_RC_MT) == 0` first; if MT bit is set, use C11 `<stdatomic.h>` `atomic_fetch_add_explicit` / `atomic_fetch_sub_explicit` with `memory_order_acq_rel` on decrement.
  - `faro_rc_reset_reuse`: if `payload != NULL && faro_rc_is_unique(payload)` and the backing capacity is sufficient (store `size_t alloc_size` in `FaroRcHeader`), reuse the allocation in-place without calling `free`/`malloc` (updating `tag` and `drop_fn`); otherwise `faro_rc_dec(payload)` and `faro_rc_alloc(new_size, tag, drop_fn)`.
  - `FaroStr`: `{ const char *data; size_t len; bool is_heap; }`; `faro_str_static(lit, len)` has `is_heap = false` (zero allocations, `dup`/`drop` are no-ops); heap strings allocate `len + 1` bytes via `faro_rc_alloc` (NUL-terminated for C interop).
  - Checked arithmetic: detect signed/unsigned overflow, division by zero, and `INT_MIN / -1` without invoking C undefined behavior (cast signed ops to unsigned or check bounds before operating), calling `faro_trap("overflow", ...)` or `faro_trap("div_by_zero", ...)`.
  - `faro_trap`: prints `faro trap [<kind>]: <msg> at <file>:<offset>\n` to `stderr` and calls `abort()` (or `exit(101)`? Use `exit(101)` so host tests can inspect deterministic exit code `101` without generating macOS crash-report `.ips` files!).

- [ ] **Step 3: Write `crates/faro-c11/src/lib.rs` and `crates/faro-c11/tests/runtime_c11_tests.rs`**
  - Expose `FARO_RT_H`, `FARO_RT_C`, `CcConfig` (defaulting to `std::env::var("CC").unwrap_or("cc")`, flags `["-std=c11", "-Wall", "-Wextra", "-Werror"]`), and `compile_c11_exe`.
  - Write tests in `tests/runtime_c11_tests.rs` that compile C11 test drivers against `faro_rt.h` + `faro_rt.c` and run them:
    - RC alloc/inc/dec, drop callback invocation, `faro_rc_is_unique`, `faro_rc_reset_reuse` in-place address reuse vs fallback when shared, `faro_rc_mark_mt`, and `faro_rt_live_allocs() == 0`.
    - `FaroStr` static zero-alloc, heap alloc/concat/slice/eq/from_i64, dup/drop zero-leak.
    - Checked arithmetic normal cases + trap exit code `101` on `i64` overflow and div-by-zero.

- [ ] **Step 4: Run tests & commit**
  - Run `cargo fmt --all -- --check && RUSTFLAGS="-D warnings" cargo test -p faro-c11 --locked && cargo clippy -p faro-c11 --all-targets --locked -- -D warnings`
  - Commit: `feat(c11): scaffold faro-c11 crate and Perceus runtime core`

---

### Task 2: Hosted Runtime Collections (`FaroVec`, `FaroMap`, `FaroStore` / `FaroHandle`) with FBIP Unique-In-Place Mutation

**Files:**
- Modify: `crates/faro-c11/runtime/faro_rt.h`
- Modify: `crates/faro-c11/runtime/faro_rt.c`
- Modify: `crates/faro-c11/tests/runtime_c11_tests.rs`

**Interfaces:**
- Consumes: `FaroRcHeader`, `faro_rc_alloc`, `faro_rc_inc`, `faro_rc_dec`, `faro_rc_is_unique`, `faro_trap`, `faro_rt_live_allocs` from Task 1.
- Produces:
  - `FaroElemOps`: `{ size_t elem_size; void (*dup_elem)(void *dst, const void *src); void (*drop_elem)(void *elem); bool (*eq_elem)(const void *a, const void *b); uint64_t (*hash_elem)(const void *elem); }` (NULL callbacks mean trivial bitwise Copy / byte equality / FNV-1a byte hash).
  - `FaroVec`: RC-backed dynamic array (`faro_vec_new`, `faro_vec_dup`, `faro_vec_drop`, `faro_vec_copy`, `faro_vec_len`, `faro_vec_is_empty`, `faro_vec_push`, `faro_vec_pop`, `faro_vec_get`, `faro_vec_set`, `faro_vec_clear`, `faro_vec_as_slice`).
    - When `faro_rc_is_unique(vec)` is true, `push`/`pop`/`set`/`clear` mutate **in-place (FBIP)** without cloning; when shared (`rc > 1`), they detach into a fresh unique buffer first (copy-on-write value semantics) and decrement the old RC!
  - `FaroMap`: RC-backed open-addressed hash table (`faro_map_new`, `faro_map_dup`, `faro_map_drop`, `faro_map_copy`, `faro_map_len`, `faro_map_contains`, `faro_map_get`, `faro_map_insert`, `faro_map_remove`) with FBIP unique-in-place mutation and proper key/value `dup_elem`/`drop_elem` lifecycle.
  - `FaroHandle` (`struct FaroHandle { uint32_t index; uint32_t gen; }`) & `FaroStore`: generational arena (`faro_store_new`, `faro_store_dup`, `faro_store_drop`, `faro_store_insert`, `faro_store_get`, `faro_store_get_mut`, `faro_store_remove`, `faro_store_len`, `faro_store_stats`) where stale handles after `remove` + slot reuse return `NULL` (generation mismatch).

- [ ] **Step 1: Extend `faro_rt.h` and `faro_rt.c` with `FaroVec`, `FaroMap`, `FaroStore`, and `FaroHandle`**
  - Ensure all element copy/drop hooks are invoked cleanly on grow, detach (CoW), overwrite, remove, pop, clear, and final RC drop.
  - Ensure `FaroVec` and `FaroMap` maintain exact `faro_rt_live_allocs()` tracking (0 leaks when all handles dropped).
  - Ensure `FaroStore` starts generations at `1` (so zero-initialized `FaroHandle{0, 0}` is always invalid), increments generation on `remove`, and reuses freed slots via a freelist while rejecting stale handles.

- [ ] **Step 2: Add comprehensive C11 integration tests in `crates/faro-c11/tests/runtime_c11_tests.rs`**
  - Test `FaroVec`: push/grow/pop/get/set/clear, FBIP in-place address stability when unique, copy-on-write isolation when shared (`dup` then `push` does not mutate original), nested `FaroStr` elements with custom `dup_elem`/`drop_elem`, out-of-bounds trap (`101`), and `faro_rt_live_allocs() == 0`.
  - Test `FaroMap`: insert/overwrite/get/contains/remove/rehash over >64 keys, `FaroStr` keys + `FaroStr` values, shared detach isolation, and `faro_rt_live_allocs() == 0`.
  - Test `FaroStore`: insert/get/get_mut/remove/slot-reuse, stale handle detection (`get` returns `NULL`), nested `FaroStr` drop on remove & store drop, and `faro_rt_live_allocs() == 0`.

- [ ] **Step 3: Run tests & commit**
  - Run `cargo fmt --all -- --check && RUSTFLAGS="-D warnings" cargo test -p faro-c11 --locked && cargo clippy -p faro-c11 --all-targets --locked -- -D warnings`
  - Commit: `feat(c11): add FaroVec, FaroMap, and generational FaroStore to Perceus runtime`

---

### Task 3: Deterministic C11 Name Mangling & Type Layout Emitter (`mangle.rs`, `types.rs`)

**Files:**
- Create: `crates/faro-c11/src/mangle.rs`
- Create: `crates/faro-c11/src/types.rs`
- Modify: `crates/faro-c11/src/lib.rs`
- Create: `crates/faro-c11/tests/types_and_rc_tests.rs`

**Interfaces:**
- Consumes: `faro_types::ty::Ty`, `faro_mir::{MirProgram, MirStructDef, MirFn}`, `FARO_RT_H`, `compile_c11_exe`.
- Produces:
  - `faro_c11::mangle`:
    - `pub fn mangle_ident(raw: &str) -> String` (escapes C11 keywords like `int`, `struct`, `default`, `register`, `restrict`, `switch`, `_Atomic`, etc., and non-ASCII/punctuation like `::`, `.`, `-`)
    - `pub fn mangle_fn_name(program: &MirProgram, fn_id: MirFnId) -> String`
    - `pub fn mangle_type_name(name: &str) -> String`
    - `pub fn mangle_c_export_name(name: &str) -> String`
  - `faro_c11::types`:
    - `pub enum RcKind { Copy, RcHeap, Composite }` — classifies whether a `Ty` is bitwise copyable (zero RC), a direct RC heap type (`String`, `Vec`, `Map`, `Store`), or a composite struct/enum/tuple/Option/Result containing RC fields that needs generated `dup`/`drop` helpers.
    - `pub struct CTypeRegistry { ... }`
    - `impl CTypeRegistry`:
      - `pub fn from_program(program: &MirProgram) -> Result<Self, String>`
      - `pub fn c_type(&mut self, ty: &Ty) -> String` (maps primitives `i8..i64` -> `int8_t..int64_t`, `u8..u64` -> `uint8_t..uint64_t`, `isize/usize` -> `intptr_t/size_t`, `f32/f64` -> `float/double`, `bool` -> `bool`, `char` -> `uint32_t`, `()` -> `FaroUnit`, `str`/`String` -> `FaroStr`, `Slice<T>` -> `FaroSlice`, `Vec<T>` -> `FaroVec`, `Map<K,V>` -> `FaroMap`, `Store<T>` -> `FaroStore`, `Handle<T>` -> `FaroHandle`, structs, enums, tuples, `Option<T>`, `Result<T,E>`, fixed arrays `[T; N]`, pointers/refs)
      - `pub fn rc_kind(&self, ty: &Ty) -> RcKind`
      - `pub fn emit_decls(&self) -> String` (topologically ordered C11 `typedef`s + forward declarations + generated `dup`/`drop` inline functions for `Composite` types + `@repr(C)` preservation without extra wrapper fields)

- [ ] **Step 1: Implement `crates/faro-c11/src/mangle.rs` with unit tests**
  - Cover all ISO C11 keywords (`auto`, `break`, `case`, `char`, `const`, `continue`, `default`, `do`, `double`, `else`, `enum`, `extern`, `float`, `for`, `goto`, `if`, `inline`, `int`, `long`, `register`, `restrict`, `return`, `short`, `signed`, `sizeof`, `static`, `struct`, `switch`, `typedef`, `union`, `unsigned`, `void`, `volatile`, `while`, `_Alignas`, `_Alignof`, `_Atomic`, `_Bool`, `_Complex`, `_Generic`, `_Imaginary`, `_Noreturn`, `_Static_assert`, `_Thread_local`), plus reserved identifiers starting with `_` followed by uppercase or `_`.
  - Guarantee collision-free mangling across modules, inherent methods, trait impl methods, closures, and contract helper functions.

- [ ] **Step 2: Implement `crates/faro-c11/src/types.rs` with unit tests**
  - Topological sort of struct/enum/tuple/Option/Result/array dependencies so every emitted C11 `typedef` compiles cleanly without incomplete-type errors.
  - Preserve `@repr(C)` structs as plain C `struct`s with exact field names/order and zero hidden metadata fields.
  - Generate `static inline <T> faro_dup_<T>(<T> v)` and `static inline void faro_drop_<T>(<T> v)` for every `RcKind::Composite` type (recursing into RC fields/enum variants), and emit nothing for `RcKind::Copy` types.

- [ ] **Step 3: Add C11 compilation integration tests in `crates/faro-c11/tests/types_and_rc_tests.rs`**
  - Lower real Faro sources (`examples/01_ledger_contract.faro`, `examples/02_view_lexer.faro`, and a custom struct+enum+Option+Result+tuple+`@repr(C)` module) via `faro_check` + `faro_mir::lower_workspace`, run `CTypeRegistry::from_program` + `emit_decls()`, wrap in a tiny C11 `main()` that instantiates the generated structs/enums and calls generated `dup`/`drop`, compile with `cc -std=c11 -Wall -Wextra -Werror`, run, and assert `faro_rt_live_allocs() == 0` and `@repr(C)` `offsetof`/`sizeof` layout!

- [ ] **Step 4: Run tests & commit**
  - Run `cargo fmt --all -- --check && RUSTFLAGS="-D warnings" cargo test -p faro-c11 --locked && cargo clippy -p faro-c11 --all-targets --locked -- -D warnings`
  - Commit: `feat(c11): add deterministic C11 name mangling and type layout emitter`

---

### Task 4: Perceus RC/FBIP Liveness & Dup/Drop/Reuse MIR Analysis (`rc.rs`)

**Files:**
- Create: `crates/faro-c11/src/rc.rs`
- Modify: `crates/faro-c11/src/lib.rs`
- Modify: `crates/faro-c11/tests/types_and_rc_tests.rs`

**Interfaces:**
- Consumes: `faro_mir::{MirProgram, MirFn, BasicBlock, BlockId, LocalId, MirStmt, Terminator, Operand, Place, Rvalue}`, `CTypeRegistry::rc_kind`.
- Produces:
  - `faro_c11::rc`:
    - `#[derive(Debug, Clone, PartialEq, Eq)] pub enum RcOp { Dup(LocalId), Drop(LocalId), ResetReuse { src: LocalId, dst: LocalId } }`
    - `#[derive(Debug, Clone, Default, PartialEq, Eq)] pub struct BlockRcPlan { pub before_stmt: BTreeMap<usize, Vec<RcOp>>, pub after_stmt: BTreeMap<usize, Vec<RcOp>>, pub before_term: Vec<RcOp>, pub edge_drops: BTreeMap<BlockId, Vec<LocalId>> }`
    - `#[derive(Debug, Clone, PartialEq, Eq)] pub struct FnRcPlan { pub fn_id: MirFnId, pub managed_locals: BTreeSet<LocalId>, pub blocks: BTreeMap<BlockId, BlockRcPlan>, pub total_rc_ops: usize }`
    - `pub fn analyze_fn_rc(func: &MirFn, types: &CTypeRegistry) -> FnRcPlan`
    - `pub fn analyze_program_rc(program: &MirProgram, types: &CTypeRegistry) -> BTreeMap<MirFnId, FnRcPlan>`

- [ ] **Step 1: Implement backward liveness & Perceus RC analysis in `crates/faro-c11/src/rc.rs`**
  - Identify `managed_locals`: all `LocalId`s in `func.locals` whose `types.rc_kind(&local.ty) != RcKind::Copy` AND that are not borrowed-only parameters (`ParamMode::Borrow` / `ParamMode::Inout` are owned by caller, so the callee must NOT drop them on exit; `ParamMode::Take` IS owned by callee and dropped if unused/dead).
  - Fast path: if `managed_locals.is_empty()`, immediately return an empty `FnRcPlan` with `total_rc_ops == 0` (guarantees zero RC overhead for non-`Alloc` / Copy-only functions!).
  - Compute standard iterative backward dataflow liveness (`live_in[bb]`, `live_out[bb]`) over `managed_locals` across the CFG (`Goto`, `Branch`, `Call.next_bb`, `Call.unwind_fail_bb`).
  - Walk each block backward from `live_out[bb]`:
    - When a `managed_local` is read in an `Operand::Copy` / `Operand::Move` (or `Rvalue`/`Terminator`):
      - If it is **still live after** this statement/terminator (not its last use), emit `RcOp::Dup(local)` before the statement/terminator (so the consumer gets an owned reference without invalidating later uses).
      - If it is **NOT live after** this statement/terminator (last use!), transfer ownership directly (zero `Dup`, zero `Drop`!).
    - When a `managed_local` is overwritten by `MirStmt::Assign(Place { local, projections: [] }, rvalue)` or `Terminator::Call { dst, .. }`:
      - If `local` was already initialized and live before (Wait: if `local` is live-in / previously defined, drop old value before overwrite — or if the RHS is a fresh constructor of the same RC type and a source local in RHS is at its last use, emit `RcOp::ResetReuse { src, dst }`!).
      - If `local` is dead immediately after assignment, emit `RcOp::Drop(local)` in `after_stmt`.
    - At CFG branch edges (`bb -> succ`): any `managed_local` in `live_out[bb] - live_in[succ]` (live on the sibling branch, dead on `succ`) is recorded in `edge_drops[succ]` so no branch leaks!
    - At `Return(op)` / `Fail(op)` / `Trap`: drop all still-live owned `managed_locals` except the returned/failed local when transferred on last use.

- [ ] **Step 2: Write thorough unit and integration tests in `crates/faro-c11/src/rc.rs` and `crates/faro-c11/tests/types_and_rc_tests.rs`**
  - Verify pure value / non-`Alloc` functions (e.g., `09_verify_find.faro`, `01_ledger_contract.faro` arithmetic functions) produce `managed_locals.is_empty()` and `total_rc_ops == 0`.
  - Verify single-use owned `String` / `Vec<i64>` transfer produces **0 `Dup`** (ownership moved at last use) and drops on exit if not returned.
  - Verify multi-use `String` / `Vec<i64>` produces exact `Dup` before the first use and last-use move on the final use.
  - Verify `if/else` branch where a `String` is used only in `then_bb` records an `edge_drop` on `else_bb`.
  - Verify `take` parameter dropped when unused, while `borrow` / `inout` parameters are never dropped by the callee.

- [ ] **Step 3: Run full workspace verification & commit**
  - Run:
    - `cargo fmt --all -- --check`
    - `RUSTFLAGS="-D warnings" cargo test --workspace --locked --quiet`
    - `cargo clippy --workspace --all-targets --locked -- -D warnings`
  - Commit: `feat(c11): add Perceus RC liveness and dup/drop/reuse analysis pass`

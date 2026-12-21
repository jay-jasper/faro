# SP8 Plan 1: Hosted OS Capabilities (`Fs`, `Env`, `Process`, `Io`), `StringBuilder`, & First Self-Hosted Binary (`selfhost/faro_fmt`)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add compiler-grade hosted OS capabilities (`Fs`, `Env`, `Process`, `Io`) and `StringBuilder` across the prelude, `faro-check`, `faro-mir`, and `faro-c11`, then write and natively compile Faro's **first self-hosted tool binary** (`selfhost/faro_fmt`), verifying it formats real Faro sources (including itself) idempotently with zero memory leaks.

**Architecture:** `spec/std/phase0a_prelude.faro` declares `IoErr`, `ProcessOutput`, `StringBuilder`, and environment capabilities `Fs`, `Env`, `Process`, `Io`. `faro-check` grants them only to hosted `main` (keeping bare-metal and `@test` root caps strict). `faro-mir` and hosted `faro-c11` (`faro_rt.{h,c}`) implement them natively (leaving `faro_rt_freestanding.h` untouched), with generated C `main(int argc, char **argv)` passing CLI arguments into `faro_rt_set_args`. `selfhost/faro_fmt` is a standalone `faro.toml` package written 100% in Faro, compiled to a native binary by `faro-c11`, and verified end-to-end.

**Tech Stack:** Rust 2021 stdlib only, ISO C11 + POSIX (`faro_rt.c`), Faro (`selfhost/faro_fmt`).

## Global Constraints

- Zero third-party Rust crates and zero third-party C libraries.
- `faro_rt_freestanding.h` remains strictly freestanding (zero POSIX/libc); `Fs`/`Env`/`Process`/`Io`/`StringBuilder` are rejected cleanly in freestanding mode.
- All hosted C11 binaries and `selfhost/faro_fmt` runs verify `faro_rt_live_allocs() == 0` on normal exit.
- Clean old build artifacts (`cargo clean`) after final verification.
- `cargo fmt --all -- --check`, `RUSTFLAGS="-D warnings" cargo test --workspace --locked`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, and `python3 -B tools/grammar_parse_smoke.py` / `tools/check_primer_budget.py` must all pass cleanly.

---

### File Structure

- Modify: `spec/std/phase0a_prelude.faro` — declare `IoErr`, `ProcessOutput`, `StringBuilder`, and `cap Fs`, `cap Env`, `cap Process`, `cap Io`.
- Modify: `crates/faro-check/src/caps.rs` — add `"Env"`, `"Process"`, `"Io"` to `HOSTED_MAIN_ROOT_CAPS`.
- Modify: `crates/faro-mir/src/{value,builtins,interp}.rs` — support `StringBuilder` and `Fs`/`Env`/`Process`/`Io` builtins/cap ops in the MIR interpreter.
- Modify: `crates/faro-c11/runtime/faro_rt.{h,c}` & `crates/faro-c11/src/{types,rc,caps,builtins,codegen}.rs` — implement `FaroStringBuilder`, `faro_rt_set_args`, `Fs`/`Env`/`Process`/`Io` runtime & C11 lowering, and `main(int argc, char **argv)`.
- Create: `crates/faro-c11/tests/os_caps_tests.rs` — native C11 end-to-end tests for `Fs`, `Env`, `Process`, `Io`, and `StringBuilder` with `faro_rt_live_allocs() == 0`.
- Create: `selfhost/faro_fmt/faro.toml` & `selfhost/faro_fmt/src/main.faro` — Faro's first self-hosted CLI tool (canonical lossless Faro formatter written in Faro).
- Create: `crates/faro-c11/tests/selfhost_fmt_tests.rs` — compiles `selfhost/faro_fmt` to a native C11 binary and verifies formatting, idempotency, comment preservation, parse/check preservation, self-formatting, and `0` leaks.

---

### Task 1: Prelude, `faro-check`, & `faro-mir` Support for `Fs`, `Env`, `Process`, `Io`, & `StringBuilder`

**Files:**
- Modify: `spec/std/phase0a_prelude.faro`
- Modify: `crates/faro-check/src/caps.rs`
- Modify: `crates/faro-mir/src/{value,builtins,interp}.rs`

**Interfaces:**
- Produces in `spec/std/phase0a_prelude.faro`:
  - `pub enum IoErr { NotFound, PermissionDenied, AlreadyExists, InvalidInput, Other }`
  - `pub struct ProcessOutput { pub code: i32, pub stdout: String, pub stderr: String }`
  - `pub struct StringBuilder {}` with `new() -> StringBuilder uses [Alloc]`, `push_str(inout self, s: str) uses [Alloc]`, `push_byte(inout self, b: u8) uses [Alloc]`, `len(self) -> usize`, `is_empty(self) -> bool`, `finish(take self) -> String uses [Alloc]`
  - `pub cap Fs { fn read_to_string(self, path: str) -> String ! IoErr uses [Alloc]; fn write(self, path: str, content: str) -> () ! IoErr; fn exists(self, path: str) -> bool; fn is_dir(self, path: str) -> bool }`
  - `pub cap Env { fn args(self) -> Vec<String> uses [Alloc]; fn var(self, key: str) -> Option<String> uses [Alloc] }`
  - `pub cap Process { fn exec(self, program: str, args: Slice<str>) -> ProcessOutput ! IoErr uses [Alloc] }`
  - `pub cap Io { fn print(self, s: str); fn eprint(self, s: str); fn exit(self, code: i32) -> Never }`

- [ ] **Step 1: Add declarations to `spec/std/phase0a_prelude.faro` and root caps in `crates/faro-check/src/caps.rs`**
  - Verify `python3 -B tools/grammar_parse_smoke.py spec/std/phase0a_prelude.faro` passes cleanly.
  - Add `"Env"`, `"Process"`, `"Io"` to `HOSTED_MAIN_ROOT_CAPS` in `crates/faro-check/src/caps.rs`.
  - Check `crates/faro-types/src/value_form.rs` so `StringBuilder` is classified as `ValueForm::Owned` (like `Vec<T>`).

- [ ] **Step 2: Implement `StringBuilder` and `Fs`/`Env`/`Process`/`Io` in `crates/faro-mir`**
  - Add `Value::StringBuilder(Vec<u8>)` (or reuse `Vec<u8>` buffer) in `crates/faro-mir/src/value.rs`.
  - Implement `StringBuilder.{new, push_str, push_byte, len, is_empty, finish}` in `crates/faro-mir/src/builtins.rs`.
  - Implement default built-in `Fs`, `Env`, `Process`, `Io` cap ops in `crates/faro-mir/src/interp.rs` (when not overridden by a `with` fake).
  - Add unit tests in `crates/faro-mir/tests/interp_tests.rs`.

- [ ] **Step 3: Verify & commit**
  - Run `cargo fmt --all -- --check && RUSTFLAGS="-D warnings" cargo test -p faro-types -p faro-check -p faro-mir --locked && cargo clippy -p faro-types -p faro-check -p faro-mir --all-targets --locked -- -D warnings`.
  - Commit: `feat(std,mir): add Fs, Env, Process, Io capabilities and StringBuilder`

---

### Task 2: Hosted C11 Runtime & Codegen Lowering for `Fs`, `Env`, `Process`, `Io`, `StringBuilder`, & `argc`/`argv`

**Files:**
- Modify: `crates/faro-c11/runtime/faro_rt.h` & `crates/faro-c11/runtime/faro_rt.c`
- Modify: `crates/faro-c11/src/{types,rc,caps,builtins,codegen}.rs`
- Create: `crates/faro-c11/tests/os_caps_tests.rs`

**Interfaces:**
- Produces in `faro_rt.h` (hosted only):
  - `FaroStringBuilder` (`faro_sb_new`, `faro_sb_dup`, `faro_sb_drop`, `faro_sb_mark_mt`, `faro_sb_push_str`, `faro_sb_push_byte`, `faro_sb_len`, `faro_sb_is_empty`, `faro_sb_finish`)
  - `void faro_rt_set_args(int argc, char **argv);`
  - `FaroVec faro_env_args(void);`, `bool faro_env_var(FaroStr key, FaroStr *out);`
  - `bool faro_fs_read_to_string(FaroStr path, FaroStr *out, int32_t *err_code);`, `bool faro_fs_write(FaroStr path, FaroStr content, int32_t *err_code);`, `bool faro_fs_exists(FaroStr path);`, `bool faro_fs_is_dir(FaroStr path);`
  - `void faro_io_print(FaroStr s);`, `void faro_io_eprint(FaroStr s);`, `_Noreturn void faro_io_exit(int32_t code);`
  - `bool faro_process_exec(FaroStr prog, FaroSlice args, int32_t *out_code, FaroStr *out_stdout, FaroStr *out_stderr, int32_t *err_code);`

- [ ] **Step 1: Implement `FaroStringBuilder` and `Fs`/`Env`/`Process`/`Io` runtime functions in `faro_rt.{h,c}`**
  - All heap allocations tracked via `faro_rc_alloc` / `faro_rt_malloc` so `faro_rt_live_allocs() == 0` on exit.
  - Compiles cleanly under `cc -std=c11 -Wall -Wextra -Werror -Wpedantic -pthread -c`.

- [ ] **Step 2: Lower `StringBuilder` and `Fs`/`Env`/`Process`/`Io` in `faro-c11`**
  - Map `StringBuilder` to `FaroStringBuilder` (`RcKind::RcHeap`) in `types.rs`, mark `StringBuilder.finish(take self)` as `ParamMode::Take` in `rc.rs`, exempt built-in `Fs`/`Env`/`Process`/`Io` from `FaroCapCtx` when no user `impl` exists (while still allowing `with` fakes if a program defines `impl Fs for ...`!), and emit `int main(int argc, char **argv) { faro_rt_set_args(argc, argv); ... }` for hosted binaries.
  - Reject all of `StringBuilder`, `Fs`, `Env`, `Process`, `Io` cleanly in `freestanding` mode.

- [ ] **Step 3: Write native C11 tests in `crates/faro-c11/tests/os_caps_tests.rs` & commit**
  - Test a Faro CLI binary that parses `Env.args()`, reads an input file via `Fs.read_to_string`, builds output with `StringBuilder`, writes via `Fs.write`, prints via `Io.print`, invokes `Process.exec("/bin/echo", ...)`, handles `Fs.read_to_string` `IoErr.NotFound` via `match`, and exits `0` with `faro_rt_live_allocs() == 0`!
  - Run `cc -std=c11 -Wall -Wextra -Werror -Wpedantic -pthread -c crates/faro-c11/runtime/faro_rt.c -o /dev/null`, `cargo fmt --all -- --check`, `RUSTFLAGS="-D warnings" cargo test -p faro-c11 --locked`, `cargo clippy -p faro-c11 --all-targets --locked -- -D warnings`.
  - Commit: `feat(c11): lower hosted Fs, Env, Process, Io capabilities and StringBuilder`

---

### Task 3: First Self-Hosted Faro Binary — `selfhost/faro_fmt` + Native End-to-End Verification

**Files:**
- Create: `selfhost/faro_fmt/faro.toml`
- Create: `selfhost/faro_fmt/src/main.faro`
- Create: `crates/faro-c11/tests/selfhost_fmt_tests.rs`

**Interfaces:**
- Produces a standalone `faro.toml` package written 100% in Faro (`selfhost/faro_fmt`) that compiles to a native C11 executable (`faro_fmt_selfhost`) supporting `[--check] [--stdout] <file.faro>`.

- [ ] **Step 1: Write `selfhost/faro_fmt/faro.toml` and `selfhost/faro_fmt/src/main.faro`**
  - Implement a clean, lossless canonical Faro formatter in Faro using `StringBuilder`, `Vec`, `str`, `Fs`, `Env`, and `Io`:
    - Preserves all `//`, `///`, and nested `/* ... */` comments verbatim,
    - Normalizes 4-space `{ ... }` / multiline `(...)` / `[...]` indentation, collapses `>= 2` blank lines to 1, trims trailing spaces, normalizes spacing around operators/keywords/punctuation/generics/closures/attributes/ranges, and ensures a single trailing `\n` at EOF.
    - Supports `--stdout <file>`, `--check <file>`, and in-place `<file>`.

- [ ] **Step 2: Write `crates/faro-c11/tests/selfhost_fmt_tests.rs`**
  - Compile `selfhost/faro_fmt/src/main.faro` with `emit_c11` (`check_leaks: true`) + `compile_c11_exe` (`-std=c11 -Wall -Wextra -Werror`) into a native binary `faro_fmt_selfhost`.
  - Run `faro_fmt_selfhost --stdout <file>` on `01_ledger_contract.faro`, `02_view_lexer.faro`, `05_systems_static_ffi.faro`, `06_kernel_uart.faro`, `09_verify_find.faro`, AND `selfhost/faro_fmt/src/main.faro` (formatting itself!), asserting for every file:
    1. Exit code `0` (meaning `faro_rt_live_allocs() == 0` inside the self-hosted Faro formatter!),
    2. Strict idempotency (`selfhost_fmt(selfhost_fmt(x)) == selfhost_fmt(x)`),
    3. `faro_syntax::parse_file` produces `0` diagnostics and `faro_check::check_workspace_detailed` produces `0` diagnostics,
    4. Exact comment sequence preserved verbatim!
  - Also test `--check` (exits `1` on messy file, `0` after formatting).

- [ ] **Step 3: Full workspace verification, commit, push, & `cargo clean`**
  - Run `cc -std=c11 -Wall -Wextra -Werror -Wpedantic -pthread -c crates/faro-c11/runtime/faro_rt.c -o /dev/null`, `cargo fmt --all -- --check`, `RUSTFLAGS="-D warnings" cargo test --workspace --locked --quiet`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `python3 -B tools/check_primer_budget.py`.
  - Commit: `feat(selfhost): add first self-hosted Faro binary selfhost/faro_fmt`

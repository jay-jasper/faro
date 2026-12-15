# SP3 Plan 4: `faro build` CLI, `faro test --backend=c11`, Wasm32 Target Path, & Full SP3 Verification

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Wire the `faro-c11` backend into `faro-cli` via `faro build` (`--emit=bin|lib|c|wasm`, `--contracts=pub|all|none`, `--opt=0|2`, `--out`, `--header`, `--prefix`, `--cc`) and `faro test --backend=mir|c11` (with `--filter`, `--contracts`, and `--json`), completing the SP3 C11 backend + Perceus runtime + Entry Point A deliverable.

**Architecture:** `crates/faro-cli` adds a local workspace dependency on `faro-c11` (zero external crates). `faro-c11` gains optimization-level configuration (`CcConfig::with_opt`), Wasm32 compilation helper (`compile_c11_wasm`), and per-test filtering + structured test reporting in `CodegenOptions`. `faro-cli/src/main.rs` implements `faro build` (defaulting to `--emit=bin --contracts=pub --opt=0` per spec §6.1) and extends `faro test` with `--backend=mir|c11` (default `mir`).

**Tech Stack:** Rust 2021 stdlib only (`crates/faro-c11`, `crates/faro-cli`), ISO C11 (`-std=c11 -Wall -Wextra -Werror`), host `cc` / `ar` (and optional `clang --target=wasm32`).

## Global Constraints

- Zero third-party Rust crates and zero third-party C libraries.
- `faro build` defaults to `--contracts=pub` (per design spec §6.1); `faro test` defaults to `--contracts=all` and `--backend=mir`.
- All CLI usage errors exit `2`; compilation/check/test failures exit `1`; success exits `0`.
- `cargo fmt --all -- --check`, `RUSTFLAGS="-D warnings" cargo test --workspace --locked`, and `cargo clippy --workspace --all-targets --locked -- -D warnings` must all pass cleanly.

---

### File Structure

- Modify: `crates/faro-c11/src/lib.rs` — add `CcConfig::with_opt(u8)` and `compile_c11_wasm(c_source: &Path, output_wasm: &Path, config: &CcConfig) -> Result<(), String>`.
- Modify: `crates/faro-c11/src/codegen.rs` — add `pub test_filter: Option<String>` to `CodegenOptions` and emit deterministic `FARO_TEST_PASS <name>` lines in generated `@test` runner so `faro test --backend=c11` can report per-test pass counts in both text and `--json` modes.
- Modify: `crates/faro-cli/Cargo.toml` & `Cargo.lock` — add `faro-c11 = { path = "../faro-c11" }`.
- Modify: `crates/faro-cli/src/main.rs` — add `faro build` subcommand and `--backend=mir|c11` to `faro test`; update `USAGE`.
- Modify: `crates/faro-cli/tests/cli_tests.rs` — add end-to-end CLI tests for `faro build` (`bin`, `lib`+`header` host link, `c`, `wasm` error/smoke, arg validation) and `faro test --backend=c11` (`a05`, `s02`, `--filter`, `--json`, failing test).

---

### Task 1: `faro build` CLI Subcommand & Wasm32 Target Helper

**Files:**
- Modify: `crates/faro-c11/src/lib.rs`
- Modify: `crates/faro-cli/Cargo.toml`
- Modify: `Cargo.lock`
- Modify: `crates/faro-cli/src/main.rs`
- Modify: `crates/faro-cli/tests/cli_tests.rs`

**Interfaces:**
- Produces:
  - `faro_c11::CcConfig::with_opt(self, opt: u8) -> Self` (appends `-O0` or `-O2`)
  - `faro_c11::compile_c11_wasm(c_source: &Path, output_wasm: &Path, config: &CcConfig) -> Result<(), String>`
  - CLI: `faro build [--emit=bin|lib|c|wasm] [--contracts=pub|all|none] [--opt=0|2] [--out <path>] [--header <path>] [--prefix <name>] [--cc <compiler>] <file_or_dir>...`

- [ ] **Step 1: Add `CcConfig::with_opt` and `compile_c11_wasm` in `crates/faro-c11/src/lib.rs`**
  - `with_opt(mut self, opt: u8) -> Self`: appends `format!("-O{opt}")` to `self.flags`.
  - `compile_c11_wasm`: invokes compiler (default `clang` if `config.compiler == "cc"`, else `&config.compiler`) with `--target=wasm32`, `-std=c11`, `-Wall`, `-Wextra`, `-Werror`, `-nostdlib`, `-Wl,--no-entry`, `-Wl,--export-all` (plus `-O*` if set in `config.flags`), `-I <rt_dir>`, `c_source`, `faro_rt.c`, `-o <output_wasm>`, returning a clear actionable error message if the Wasm32 linker/sysroot is unavailable on the host.

- [ ] **Step 2: Wire `faro-c11` into `crates/faro-cli` and implement `faro build`**
  - Add `faro-c11 = { path = "../faro-c11" }` to `crates/faro-cli/Cargo.toml` and update `Cargo.lock`.
  - Implement `cmd_build` in `crates/faro-cli/src/main.rs`:
    - Parse `--emit=bin|lib|c|wasm` (default `bin`), `--contracts=pub|all|none` (default `pub`), `--opt=0|2` (default `0`), `--out <path>`, `--header <path>`, `--prefix <name>`, `--cc <compiler>`, rejecting duplicates/unknown flags with exit `2`.
    - Run `collect_and_check(&inputs)` + `lower_workspace` (exiting `1` on diagnostics/lowering errors).
    - Dispatch:
      - `bin`: `emit_c11` (`emit_main: true, emit_tests: false, check_leaks: false, contract_mode`) + `compile_c11_exe` to `--out` (default `./a.out`).
      - `lib`: `emit_c_abi_library` + `compile_c11_static_lib` to `--out` (default `lib<prefix>.a`) + write header to `--header` (default `<out_dir>/<prefix>.h`).
      - `c`: if `--header` is given, `emit_c_abi_library` and write both `.c` and `.h`; otherwise `emit_c11` and write `.c` to `--out` (default `<stem>.c`) + `write_runtime_files` in the output directory so the emitted `.c` compiles standalone immediately!
      - `wasm`: `emit_c_abi_library` + `compile_c11_wasm` to `--out` (default `<prefix>.wasm`), also writing `--header` if specified.

- [ ] **Step 3: Write end-to-end CLI tests in `crates/faro-cli/tests/cli_tests.rs`**
  - `build_emit_bin_compiles_and_runs_native_binary` (verifies `faro build --emit=bin --contracts=all --opt=2` produces an executable that exits `0`).
  - `build_emit_lib_and_header_links_external_c11_host` (runs `faro build --emit=lib --contracts=pub --prefix faro_ledger --out libfaro_ledger.a --header faro_ledger.h`, compiles a pure C11 host app against only those two files, verifies `debit` works and `amount == 0` traps with exit `101`!).
  - `build_emit_c_writes_standalone_c11_and_runtime` (verifies `--emit=c` writes `.c` + `faro_rt.{h,c}` that compiles cleanly with `cc -std=c11 -Wall -Wextra -Werror`).
  - `build_emit_wasm_and_arg_validation` (verifies invalid/duplicate flags exit `2` and `--emit=wasm` either succeeds or returns a clear non-panicking error mentioning wasm/linker/sysroot).

- [ ] **Step 4: Verify & commit**
  - Run `cargo fmt --all -- --check && RUSTFLAGS="-D warnings" cargo test -p faro-c11 -p faro-cli --locked && cargo clippy -p faro-c11 -p faro-cli --all-targets --locked -- -D warnings`.
  - Commit: `feat(cli): add faro build subcommand (bin, lib, c, wasm) backed by faro-c11`

---

### Task 2: `faro test --backend=mir|c11` Support & End-to-End Corpus Tests

**Files:**
- Modify: `crates/faro-c11/src/codegen.rs`
- Modify: `crates/faro-cli/src/main.rs`
- Modify: `crates/faro-cli/tests/cli_tests.rs`

**Interfaces:**
- Consumes: `CodegenOptions`, `emit_c11`, `compile_c11_exe`.
- Produces:
  - `CodegenOptions::test_filter: Option<String>` (default `None`)
  - CLI: `faro test [--backend=mir|c11] [--verify] [--json] [--filter <substr>] [--contracts=all|pub|none] <file_or_dir>...`

- [ ] **Step 1: Add `test_filter: Option<String>` and per-test pass markers to `CodegenOptions` / `emit_c11`**
  - In `crates/faro-c11/src/codegen.rs`: add `pub test_filter: Option<String>` to `CodegenOptions` (default `None`).
  - When `opts.emit_tests` is `true`, filter `program.tests` by `test_filter` (substring match on `func.name`, matching `faro-mir::Interpreter::run_tests(filter)`!).
  - For each executed `@test`, print `FARO_TEST_PASS <name>\n` to `stdout` on success (or `FARO_TEST_FAIL <name>\n` to `stderr` before exiting `103` on fallible failure).

- [ ] **Step 2: Wire `--backend=mir|c11` into `cmd_test` in `crates/faro-cli/src/main.rs`**
  - Parse `--backend=mir|c11` (default `mir`, reject duplicates/invalid values with exit `2`, reject `--backend=c11 --verify` with clear exit `2` message).
  - When `--backend=c11`:
    - Emit C11 with `CodegenOptions { emit_main: false, emit_tests: true, check_leaks: true, contract_mode, test_filter }`.
    - Compile into a temp dir via `compile_c11_exe`, execute the native test binary, parse `FARO_TEST_PASS <name>` lines, and report results cleanly in both human-readable text and `--json` format (matching `faro test --json` schema: `ok`, `passed`, `failed`, `cases`, `elapsed_ms`), exiting `0` on pass and `1` on trap/failure/leak!

- [ ] **Step 3: Add CLI tests in `crates/faro-cli/tests/cli_tests.rs`**
  - `test_backend_c11_runs_phase0b_algorithm_and_service_suites`: runs `faro test --backend=c11 --json` on `bench/phase0b/references/faro/a05_bounded_ring_buf.faro` + `a05_bounded_ring_buf_test.faro` AND `s02_ledger_transfer_atomic.faro` + `s02_ledger_transfer_atomic_test.faro`, verifying `ok: true`, `passed >= 2`, `failed == 0`, and also tests `--filter`!
  - `test_backend_c11_reports_failure_and_rejects_invalid_flags`: verifies a failing `@test` returns exit `1` with `ok: false` in `--json`, and `--backend=c11 --verify` / `--backend=invalid` exits `2`.

- [ ] **Step 4: Run full workspace verification & commit**
  - Run `cc -std=c11 -Wall -Wextra -Werror -Wpedantic -c crates/faro-c11/runtime/faro_rt.c -o /dev/null`, `cargo fmt --all -- --check`, `RUSTFLAGS="-D warnings" cargo test --workspace --locked --quiet`, and `cargo clippy --workspace --all-targets --locked -- -D warnings`.
  - Commit: `feat(cli): add --backend=c11 support to faro test`

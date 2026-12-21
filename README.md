# Faro

**Faro** is a systems-to-application programming language designed around two core principles: **AI writes it reliably, humans audit it accurately**.

- **Strict LL(1) grammar** (`spec/grammar/faro.ebnf`, 0 conflicts) with machine-verifiable JSON fix-patches (`faro check --json`) and a compact AI primer (`spec/ai-primer.md`, ≤ 6k tokens) + std card (`spec/ai-std-card.md`, ≤ 1.5k tokens).
- **Explicit capabilities & zero hidden allocation** (`uses [...]`, `with { Cap: impl }`): pure functions are visibly pure; functions without `Alloc` emit zero heap allocations and zero reference-counting instructions.
- **Perceus exact reference counting + FBIP** (non-atomic by default, upgrading to `<stdatomic.h>` via recursive `FARO_RC_MT` only across `spawn_parallel` threads), plus generational `Store<T>` / `Handle<T>` arenas, non-escaping `view` types, and path-sensitive `unique` linear resources.
- **Three-tier progressive verification**:
  - **Tier 1**: millisecond static checking (types, views, exclusivity, `unique` linearity, capabilities, error sets, match exhaustiveness).
  - **Tier 2**: runtime contracts (`require`, `ensure`, `onfail`, `old()`, `invariant`, `decreases`), property testing, and MIR mutation kill-rate scoring (`faro test --verify`, `faro audit --verify`).
  - **Tier 3**: SMT-LIB2 verification condition generation + Z3 solver proofs for `@verify` pure/array functions (`faro test --tier3`, `faro build --verify-elide`).
- **Dual C11 compilation targets**:
  - **Hosted C11** (Entry Point A): standalone binaries, C ABI static libraries (`.a` + zero-leakage `.h` header), Wasm32 target path, and structured concurrency (`kqueue`/`epoll` reactor + `pthread` `spawn_parallel`).
  - **Freestanding C11** (Entry Point B): zero-libc, zero-heap bare-metal object compilation (`faro build --freestanding`) with `Atomic<T>`, `Mmio<T>` / `Volatile<U>`, `Hardware.{map,asm}`, `extern "C"`, `@export`, `@section`, `@interrupt`, `@panic_handler`, and `comptime` `_Static_assert`.
- **Zero third-party dependencies**: all 12 Rust workspace crates use Rust `std` only; the C11 runtime uses ISO C11 / OS POSIX headers only; all benchmark & verification tooling uses pure Python 3 stdlib.

---

## Quick Start

```bash
# Build the CLI
cargo build -p faro-cli

# 1. Type, view, capability, linearity, and error-set check (JSON with verified patches)
cargo run -p faro-cli -- check --json spec/examples/valid/01_ledger_contract.faro

# 2. Human Audit View (signatures, capabilities, error sets, contracts, unsafe inventory)
cargo run -p faro-cli -- audit spec/examples/valid/01_ledger_contract.faro

# 3. Run @test suites on MIR interpreter or native C11 backend (with zero-leak check)
cargo run -p faro-cli -- test bench/phase0b/references/faro/a05_bounded_ring_buf.faro bench/phase0b/tests/a05_bounded_ring_buf_test.faro
cargo run -p faro-cli -- test --backend=c11 bench/phase0b/references/faro/a05_bounded_ring_buf.faro bench/phase0b/tests/a05_bounded_ring_buf_test.faro

# 4. Tier 2 mutation kill-rate verification & Tier 3 Z3 mathematical proof
cargo run -p faro-cli -- test --verify spec/examples/valid/09_verify_find.faro
cargo run -p faro-cli -- test --tier3 spec/examples/valid/09_verify_find.faro

# 5. Build native C11 binary, C ABI static library + header, or freestanding bare-metal .o
cargo run -p faro-cli -- build --emit=lib --contracts=pub --prefix faro_ledger --out /tmp/libfaro_ledger.a --header /tmp/faro_ledger.h spec/examples/valid/01_ledger_contract.faro
cargo run -p faro-cli -- build --freestanding --emit=obj --out /tmp/uart.o spec/examples/valid/06_kernel_uart.faro
cargo run -p faro-cli -- build --verify-elide --contracts=all --emit=c --out /tmp/find.c spec/examples/valid/09_verify_find.faro

# 6. Canonical lossless formatter
cargo run -p faro-cli -- fmt --check spec/examples/valid/

# 7. Start stdio JSON-RPC 2.0 MCP server for AI coding agents
cargo run -p faro-cli -- mcp --root .

# 8. Print embedded AI Primer
cargo run -p faro-cli -- spec --ai
```

---

## CLI Subcommands (`faro`)

| Command | Purpose |
| --- | --- |
| `faro init [--bin \| --lib \| --freestanding] [--name <pkg>] [dir]` | Scaffold a `faro.toml` package (`bin`, `lib`, or `freestanding`) |
| `faro check [--json] [--syntax-only \| --types-only] [paths...]` | Full frontend check with verified JSON fix-patches (auto-discovers `faro.toml` when no paths given) |
| `faro audit [--verify] [--json] [--show-private] <paths...>` | Human audit view (capabilities, errors, contracts, `unsafe`, kill rates) |
| `faro run [--contracts=all\|pub\|none] <paths...>` | Execute `main()` on the MIR interpreter |
| `faro test [--backend=mir\|c11] [--verify] [--tier3] [--json] [--filter <pat>] [--contracts=all\|pub\|none] <paths...>` | Run `@test` suites on MIR or native C11, Tier 2 mutation testing, or Tier 3 Z3 proofs |
| `faro build [--freestanding] [--verify-elide] [--emit=bin\|lib\|obj\|c\|wasm] [--contracts=pub\|all\|none] [--opt=0\|2] [--out <path>] [--header <path>] [--prefix <name>] [--cc <cc>] <paths...>` | Compile to native binary, C ABI static library + header, freestanding `.o`, standalone C11, or Wasm32 |
| `faro fmt [--check] [--stdout] <paths...>` | Canonical lossless formatter preserving all comments |
| `faro mcp [--root <dir>]` | Stdio JSON-RPC 2.0 MCP server (`query_audit`, `std_lookup`, `speculative_check`, `blast_radius`, `run_contracts`, `explain`) |
| `faro spec --ai` | Output the compact AI language primer |

---

## Workspace Architecture (12 Zero-Dependency Rust Crates)

| Crate | Responsibility |
| --- | --- |
| `crates/faro-diag` | Spans, structured diagnostics, JSON serialization, verified patch edits |
| `crates/faro-syntax` | Lexer, recursive-descent LL(1) parser, AST, `E_RUSTISM_*` fix-patches |
| `crates/faro-types` | Type checker, generics, `ValueForm` classification, error-set inference |
| `crates/faro-check` | Capabilities (`uses`/`with`), ownership/exclusivity, non-escaping `view`s, `unique` linearity |
| `crates/faro-audit` | Human audit model, transitive error-variant narrowing, text/JSON renderer |
| `crates/faro-mcp` | Zero-dep JSON parser, stdio JSON-RPC 2.0 MCP server, 78 `E_*` code explainers |
| `crates/faro-mir` | MIR IR, AST→MIR lowering, MIR interpreter (checked arithmetic, contracts, simulated MMIO/UI/async) |
| `crates/faro-verify` | Tier 2 property & MIR mutation tester + Tier 3 SMT-LIB2 VC generator & Z3 prover |
| `crates/faro-c11` | Hosted Perceus/FBIP & freestanding C11 runtimes, type layout, RC liveness pass, MIR→C11 codegen, capability devirtualization, C ABI exporter |
| `crates/faro-fmt` | Lossless canonical formatter verified idempotent across all 90 repo `.faro` files |
| `crates/faro-pkg` | `faro.toml` manifest parser, upward project discovery, topological path-dependency resolver, and `faro init` scaffolder |
| `crates/faro-cli` | Unified `faro` CLI binary |

---

## Standard Library (`std/`)

Modular, 100%-Faro standard library packages with explicit capabilities (`uses []` vs `uses [Alloc]`): `std/core` (math, ASCII, binary search; bare-metal `--freestanding` safe), `std/collections` (`DequeI64`, `OrderedMap`, `StringSet`, sorting), `std/text` (string helpers, hex/base64, JSON), `std/path`, `std/cli`, and `std/testing`. See [std/README.md](std/README.md) for the package catalog and `faro.toml` dependency usage.

---

## Self-Hosting (`selfhost/`) & Zero-Rust C11 Bootstrap (`bootstrap/`)

Faro's compiler frontend, tooling, and native C11 compiler are implemented in Faro under `selfhost/` and verified differentially against the Rust workspace:

| Package | Responsibility |
| --- | --- |
| `selfhost/faro_fmt` | Canonical lossless Faro formatter |
| `selfhost/faro_diag` | Spans, structured diagnostics, and JSON rendering |
| `selfhost/faro_syntax` | Lexer, flat-arena AST, and LL(1) recursive-descent parser |
| `selfhost/faro_check` | Type, capability, exclusivity, and linearity checker |
| `selfhost/faro_pkg` | `faro.toml` manifest parser and dependency resolver |
| `selfhost/faro_audit` | Human audit summary and capability/error/unsafe view |
| `selfhost/faroc` | Self-hosted Faro-to-C11 compiler (`check`, `emit-c`, `build`) |

`bootstrap/faroc.c` freezes the deterministic, zero-leak C11 output of `selfhost/faroc` so `faroc` can be built and verified at a 3-stage fixed point using only an ISO C11 compiler (see [bootstrap/README.md](bootstrap/README.md)):

```bash
cc -std=c11 -Wall -Wextra -Werror -O2 \
  -Icrates/faro-c11/runtime \
  bootstrap/faroc.c \
  crates/faro-c11/runtime/faro_rt.c \
  -pthread -o faroc
./faroc emit-c --check-leaks -o faroc_next.c \
  selfhost/faroc/src/ast.faro selfhost/faroc/src/lexer.faro \
  selfhost/faroc/src/parser.faro selfhost/faroc/src/codegen.faro \
  selfhost/faroc/src/main.faro && diff -u bootstrap/faroc.c faroc_next.c
```

---

## Benchmarks, Specs, & Verification Suites

- **Design Spec & Grammar**: `docs/superpowers/specs/2026-12-08-faro-language-design.md`, `spec/grammar/faro.ebnf`, `spec/ai-primer.md`, `spec/ai-std-card.md`, `spec/std/phase0a_prelude.faro`.
- **Phase 0a (15-problem AI stress suite + Rust baseline)**: `bench/phase0a/`, verified by `python3 -B tools/phase0a/verify_suite.py`.
- **Phase 0b (30-problem executable AI writability benchmark)**: `bench/phase0b/`, verified by `python3 -B tools/phase0b/verify_suite.py`.
- **Human Audit Defect-Seeding Study (4 Faro + 4 Rust modules, 11 planted defects)**: `bench/audit_study/`, verified by `python3 -B tools/audit_study/score_study.py --verify-kit`.

### Running Full Local Verification

```bash
# C11 runtime strict ISO C11 check
cc -std=c11 -Wall -Wextra -Werror -Wpedantic -pthread -c crates/faro-c11/runtime/faro_rt.c -o /dev/null

# Rust workspace format, tests (501 tests), clippy, and Phase 0a Rust baseline
cargo fmt --all -- --check
RUSTFLAGS="-D warnings" cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
RUSTFLAGS="-D warnings" cargo check --manifest-path bench/phase0a/rust_baseline/Cargo.toml --locked

# Grammar LL(1), primer token budget, Python tests (110 tests), and benchmark suite verifiers
python3 -B tools/ll1_check.py spec/grammar/faro.ebnf
python3 -B tools/check_primer_budget.py
RUSTFLAGS="-D warnings" python3 -B -m unittest discover -s tools/tests
python3 -B tools/phase0a/verify_suite.py
python3 -B tools/phase0b/verify_suite.py
python3 -B tools/audit_study/score_study.py --verify-kit
```

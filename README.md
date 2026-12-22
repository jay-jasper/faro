# Faro

**Faro** is a self-hosted systems-to-application programming language designed around two core principles: **AI writes it reliably, humans audit it accurately**.

- **100% Self-Hosted, Zero-Rust Build**: `faroc` is written in Faro (`compiler/faroc/`), compiles to deterministic ISO C11 linked against `runtime/faro_rt.{h,c}` (zero third-party dependencies), and bootstraps from the frozen C11 seed [`bootstrap/faroc.c`](bootstrap/faroc.c) using only a standard C11 compiler (`cc`).
  - *Historical note*: the original v1 Rust bootstrap compiler (`crates/`) is permanently preserved at git tag **`v1-rust-bootstrap`**.
- **Strict LL(1) grammar** (`spec/grammar/faro.ebnf`, 0 conflicts) with a compact AI primer (`spec/ai-primer.md`, ≤ 6k tokens) + std card (`spec/ai-std-card.md`, ≤ 1.5k tokens).
- **Explicit capabilities & zero hidden allocation** (`uses [...]`, `with { Cap: impl }`): pure functions are visibly pure; `--freestanding` functions emit zero heap allocations, zero libc imports, and zero reference-counting instructions.
- **Perceus exact reference counting + FBIP** (`runtime/faro_rt.{h,c}`) with automatic `--check-leaks` (`faro_rt_live_allocs() == 0`) verification across the compiler and all standard library tests.
- **Contracts & Freestanding Bare-Metal**: `contract { require ...; ensure ...; }`, payload `enum`s, `impl` methods, `for ..`/`..=`, `Option<T>`, `Slice<T>`, `@test`, `@export`, and zero-libc `--freestanding` C11 output (`runtime/faro_rt_freestanding.h`).

---

## Quick Start (`faroc 0.5.0`, Pure C11, Zero Rust Required)

```bash
# Bootstrap build/faroc, verify 3-stage fixed point, and run all std/, compiler/, C ABI, LSP, verify/doc, and example tests
make check-all

# Individual targets
make bootstrap          # cc -std=c11 bootstrap/faroc.c runtime/faro_rt.c -> build/faroc
make verify-fixed-point # diff -u bootstrap/faroc.c build/faroc_next.c (byte-for-byte identical)
make test-std           # runs all 18 std/* packages (65 @tests, 0 leaks) + freestanding std/core
make test-compiler      # runs compiler/faroc unit tests (30 @tests, 0 leaks)
make test-c-abi         # builds --emit=lib static library + C11 host embed test
make test-lsp           # runs pure-Faro faroc lsp JSON-RPC stdio smoke test (0 leaks)
make test-examples      # runs commercial showcase examples (examples/api_server, examples/csv_cli, 0 leaks)
make test-verify-doc    # runs faroc verify (Z3), faroc doc, and --debug #line smoke checks
make install            # installs faroc, runtime/, and std/ into $(PREFIX) (/usr/local)
make dist               # creates build/faro-0.5.0-dist.tar.gz release bundle
make clean              # removes build/
```

### Using `faroc`

```bash
./build/faroc --version
./build/faroc init [--lib] <dir>
./build/faroc run [--rt runtime] [--check-leaks] [--debug] <file_or_dir>
./build/faroc fmt [--check] <files...>
./build/faroc check <files...>
./build/faroc audit <files...>
./build/faroc verify <file_or_dir ...>
./build/faroc doc [-o <out.md>] [--title <T>] <file_or_dir ...>
./build/faroc emit-c [--check-leaks | --freestanding | --debug] -o <out.c> <files...>
./build/faroc build [--emit=bin|lib] [--check-leaks] [--debug] [--rt runtime] [--header <out.h>] [--prefix <name>] -o <out> <files...>
./build/faroc test --rt runtime [-o <out_bin>] <files...>
./build/faroc lsp
```

---

## Documentation

- [Faro Language & Toolchain Guide](docs/guide.md) — installation, quick start, language essentials, Tier 3 Z3 verification, concurrency, C ABI embedding, bare-metal, and editor setup
- [Standard Library Overview](std/README.md) & [Generated Std API Reference](docs/std-api.md) — all 18 `std/*` packages
- [Changelog](CHANGELOG.md) — release history (`v0.1.0` through `v0.5.0`)

---

## Repository Layout

| Directory | Responsibility |
| --- | --- |
| `bootstrap/` | Frozen pure-ISO-C11 self-hosted seed (`bootstrap/faroc.c`) & bootstrap guide ([bootstrap/README.md](bootstrap/README.md)) |
| `runtime/` | Zero-dependency ISO C11 hosted Perceus/FBIP runtime (`faro_rt.{h,c}`) & zero-libc freestanding header (`faro_rt_freestanding.h`) |
| `compiler/` | 100%-Faro self-hosted compiler & tools (`faroc` with `init`/`run`/`fmt`/`check`/`audit`/`verify`/`doc`/`emit-c`/`build`/`test`/`lsp`) |
| `std/` | Modular 100%-Faro standard library across 18 packages (`std/core`, `std/collections`, `std/text`, `std/path`, `std/cli`, `std/testing`, `std/crypto`, `std/time`, `std/log`, `std/fs`, `std/net`, `std/sync`, `std/http`, `std/csv`, `std/regex`, `std/toml`, `std/uuid`, `std/jwt`; see [std/README.md](std/README.md) & [docs/std-api.md](docs/std-api.md)) |
| `docs/` | Language & Toolchain Guide ([docs/guide.md](docs/guide.md)), auto-generated API Reference ([docs/std-api.md](docs/std-api.md)), and benchmarks |
| `spec/` | Language specification, LL(1) EBNF grammar (`spec/grammar/faro.ebnf`), AI primer, prelude, and valid/invalid examples |
| `examples/` | Commercial JSON REST API server (`examples/api_server/`), CSV data-processing CLI (`examples/csv_cli/`), bare-metal QEMU ARM64 PL011 UART kernel (`examples/baremetal_qemu_arm64/`), & `--emit=lib` C ABI embedding host (`examples/c_abi_embed/`) |
| `editors/` | VS Code (`editors/vscode-faro/`) & Zed (`editors/zed-faro/`) extensions wired to `faroc lsp` |
| `bench/` & `tools/` | Phase 0a/0b benchmark suites, Human Audit study kit, LL(1) checker, and baseline report generator (`tools/bench_report.py`) |

---

## Local Verification

```bash
# Strict pedantic C11 runtime check
cc -std=c11 -Wall -Wextra -Werror -Wpedantic -pthread -c runtime/faro_rt.c -o /dev/null

# Full zero-Rust bootstrap, 3-stage fixed point, all 18 std/* packages, freestanding std/core, compiler, C ABI, LSP, verify/doc, and example tests
make check-all && make dist && make clean

# Grammar LL(1), primer budget, and Python tool tests
python3 -B tools/ll1_check.py spec/grammar/faro.ebnf
python3 -B tools/check_primer_budget.py
python3 -B -m unittest tools/tests/test_ll1_check.py tools/tests/test_grammar_smoke.py tools/tests/test_primer_budget.py tools/tests/test_bench_report.py
```

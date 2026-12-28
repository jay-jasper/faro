# Faro

**Faro (`2.0.0`)** is a self-hosted systems-to-application programming language designed around two core principles: **AI writes it reliably, humans audit it accurately**.

- **100% Self-Hosted, Zero-Rust Build**: `faroc` is written in Faro (`compiler/faroc/`), compiles to deterministic ISO C11 linked against `runtime/faro_rt.{h,c}` (zero third-party dependencies), and bootstraps from the frozen C11 seed [`bootstrap/faroc.c`](bootstrap/faroc.c) using only a standard C11 compiler (`cc`).
  - *Historical note*: the original v1 Rust bootstrap compiler (`crates/`) is permanently preserved in the history, at commit **`0078cc4`**.
- **Strict LL(1) grammar** (`spec/grammar/faro.ebnf`, 0 conflicts) with a compact AI primer (`spec/ai-primer.md`, ≤ 6k tokens) + std card (`spec/ai-std-card.md`, ≤ 1.5k tokens).
- **Static Type, Capability & Exhaustiveness Checking**: `faroc` enforces types, immutability, exhaustive `match`, and explicit capability boundaries (`uses [Alloc, Clock, Env, Fs, Io, Net, Process, Rand]`) at compile time; `--freestanding` emits zero heap allocations, zero libc imports, and zero reference counting.
- **Perceus Exact Reference Counting + FBIP** (`runtime/faro_rt.{h,c}`) with automatic `--check-leaks` (`faro_rt_live_allocs() == 0`) verification across the compiler, the standard library, and all examples.
- **Native WebAssembly, Z3 Verification & AI/IDE Tooling**: Pure-Faro `.wasm` emitter (`faroc build --emit=wasm`), Tier 3 Z3 contract proving & runtime elision (`faroc verify`, `--verify-elide`), microbenchmark runner (`faroc bench`), LSP server (`faroc lsp`), and stdio MCP server (`faroc mcp`).

---

## Quick Start (`faroc 2.0.0`, Pure C11, Zero Rust Required)

### One-Step Zero-Rust Install

```bash
sh scripts/install.sh
# Installs faroc -> ~/.local/bin/faroc and runtime/std -> ~/.local/share/faro/
```

### Build & Verify from Source

```bash
# Bootstrap build/faroc, verify 3-stage fixed point, and run all std/, compiler/, C ABI, LSP, MCP, verify/doc, Wasm, and example tests
make check-all

# Individual targets
make bootstrap          # cc -std=c11 bootstrap/faroc.c runtime/faro_rt.c -> build/faroc
make verify-fixed-point # diff -u bootstrap/faroc.c build/faroc_next.c (byte-for-byte identical)
make test-std           # runs all std/* packages (0 leaks) + freestanding std/core
make test-compiler      # runs compiler/faroc unit tests (0 leaks)
make test-c-abi         # builds --emit=lib static library + C11 host embed test
make test-lsp           # runs pure-Faro faroc lsp 9-provider JSON-RPC smoke test (0 leaks)
make test-mcp           # runs pure-Faro faroc mcp JSON-RPC stdio smoke test (0 leaks)
make test-examples      # runs examples/api_server, examples/csv_cli, and examples/production_service (0 leaks)
make test-verify-doc    # runs faroc verify (Z3), --verify-elide, faroc doc, --debug, faroc bench, and test --json
make test-wasm          # compiles pure-Faro .wasm and runs Node.js WebAssembly.instantiate check
make site               # documentation and an in-browser playground -> build/site/ (needs a clang with wasm32)
make install            # installs faroc, runtime/, and std/ into $(PREFIX) (/usr/local)
make dist               # creates build/faro-2.0.0-dist.tar.gz release bundle
make clean              # removes build/
```

### Using `faroc`

```bash
./build/faroc --version
./build/faroc init [--lib] <dir>
./build/faroc run [--rt runtime] [--check-leaks] [--debug] <file_or_dir>
./build/faroc fmt [--check] <files_or_dirs...>
./build/faroc check [--json] <files_or_dirs...>
./build/faroc explain <error_code>
./build/faroc audit [--json] [--show-private] [--verify] <files_or_dirs...>
./build/faroc audit --baseline <old_file_or_dir> <files_or_dirs...>
./build/faroc audit --sbom <pkg_dir>
./build/faroc verify <file_or_dir ...>
./build/faroc doc [-o <out.md>] [--title <T>] <file_or_dir ...>
./build/faroc emit-c [--check-leaks | --freestanding [--heap=<bytes>] | --debug | --verify-elide] -o <out.c> <files...>
./build/faroc build [--emit=bin|lib|wasm|wasi|arm64-obj|arm64-elf|x64-obj|x64-elf] [--check-leaks] [--debug] [--verify-elide] [--rt runtime] [--header <out.h>] [--prefix <name>] -o <out> <files...>
./build/faroc test [--rt runtime] [--filter <substr>] [--json] [--verify] [-o <out_bin>] <files_or_dirs...>
./build/faroc bench [--rt runtime] [-o <out_bin>] <files_or_dirs...>
./build/faroc lsp
./build/faroc mcp
./build/faroc spec --ai
./build/faroc help [command]
```

---

## Documentation

- [Faro Language & Toolchain Guide](docs/guide.md) — installation, quick start, language essentials, Tier 3 Z3 verification, concurrency, C ABI embedding, bare-metal, and editor setup
- [Learn Faro](docs/tutorial.md) — a tour of half an hour; `make site-serve` shows it with a playground that compiles and runs programs in the browser
- [Standard Library Overview](std/README.md) & [Generated Std API Reference](docs/std-api.md) — all `std/*` packages
- [v1.0.0 Performance & Footprint Report](docs/benchmarks/v1_perf_report.md) — live `faroc bench`, bootstrap compile time, binary size, and package test metrics
- [Changelog](CHANGELOG.md) — release history since `v0.1.0`, and what to change for 2.0 in [docs/upgrade-2.0.md](docs/upgrade-2.0.md)

---

## Repository Layout

| Directory | Responsibility |
| --- | --- |
| `bootstrap/` | Frozen pure-ISO-C11 self-hosted seed (`bootstrap/faroc.c`) & bootstrap guide ([bootstrap/README.md](bootstrap/README.md)) |
| `runtime/` | Zero-dependency ISO C11 hosted Perceus/FBIP runtime (`faro_rt.{h,c}`) & zero-libc freestanding header (`faro_rt_freestanding.h`), and the runtime for bare metal with a heap (`bare/`) |
| `compiler/` | 100%-Faro self-hosted compiler & tools (`faroc` with `init`/`run`/`fmt`/`check`/`audit`/`verify`/`doc`/`emit-c`/`build`/`test`/`bench`/`lsp`/`mcp`) |
| `std/` | Modular 100%-Faro standard library across 23 packages (`std/core`, `std/collections`, `std/text`, `std/path`, `std/cli`, `std/testing`, `std/crypto`, `std/time`, `std/log`, `std/fs`, `std/net`, `std/sync`, `std/http`, `std/csv`, `std/regex`, `std/toml`, `std/uuid`, `std/jwt`, `std/kv`, `std/compress`, `std/db`, `std/tls`, `std/ui`; see [std/README.md](std/README.md) & [docs/std-api.md](docs/std-api.md)) |
| `scripts/` | Zero-Rust POSIX installer (`scripts/install.sh`) |
| `tools/site/` | Generator of the documentation site and its playground ([tools/site/README.md](tools/site/README.md)) |
| `docs/` | [Tutorial](docs/tutorial.md), Language & Toolchain Guide ([docs/guide.md](docs/guide.md)), auto-generated API Reference ([docs/std-api.md](docs/std-api.md)), and performance benchmarks ([docs/benchmarks/v1_perf_report.md](docs/benchmarks/v1_perf_report.md)) |
| `spec/` | Language specification, LL(1) EBNF grammar (`spec/grammar/faro.ebnf`), AI primer, prelude, and valid/invalid examples |
| `examples/` | Full-stack production service (`examples/production_service/`), JSON REST API microservice (`examples/api_server/`), CSV CLI (`examples/csv_cli/`), a to-do list with native controls (`examples/todo/`, macOS, Windows, Linux, iOS and Android), bare-metal QEMU ARM64 PL011 UART kernel (`examples/baremetal_qemu_arm64/`, and `examples/baremetal_qemu_riscv64/`), & `--emit=lib` C ABI embedding host (`examples/c_abi_embed/`), & apps for the iPhone and for Android around a Faro library (`examples/ios_app/`, `examples/android_app/`) |
| `editors/` | VS Code (`editors/vscode-faro/`), Zed (`editors/zed-faro/`), & Tree-sitter grammar (`editors/tree-sitter-faro/`) wired to `faroc lsp` (9 providers) |
| `bench/` & `tools/` | Phase 0a/0b benchmark suites, Human Audit study kit, LL(1) checker, and baseline report generator (`tools/bench_report.py`) |

---

## Local Verification

```bash
# Strict pedantic C11 runtime check
cc -std=c11 -Wall -Wextra -Werror -Wpedantic -pthread -c runtime/faro_rt.c -o /dev/null

# Full zero-Rust bootstrap, 3-stage fixed point, all std/* packages, freestanding std/core, compiler, C ABI, LSP, MCP, verify/doc, Wasm, and example tests
make clean && make check-all && make dist && sh scripts/install.sh && make clean

# Grammar LL(1), primer budget, and Python tool tests
python3 -B tools/ll1_check.py spec/grammar/faro.ebnf
python3 -B tools/check_primer_budget.py
python3 -B -m unittest tools/tests/test_ll1_check.py tools/tests/test_grammar_smoke.py tools/tests/test_primer_budget.py tools/tests/test_bench_report.py

# Editor JavaScript syntax checks
node --check editors/vscode-faro/extension.js
node --check editors/tree-sitter-faro/grammar.js
```

## License

[MIT](LICENSE). The test vectors in `tools/crypto_vectors/wycheproof.txt` and the schemas in `tools/schema/` come from other projects, under the Apache License 2.0.

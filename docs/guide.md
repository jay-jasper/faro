# Faro Language & Toolchain Guide (`v0.5.0`)

Faro is a self-hosted, memory-safe, zero-GC systems-to-application programming language designed around two principles: **AI writes it reliably, humans audit it accurately**. It compiles directly to deterministic ISO C11 with Perceus exact reference counting and FBIP (Functional But In-Place) reuse.

---

## 1. Installation (Zero Rust, Pure C11)

Building and installing `faroc` requires only a standard ISO C11 compiler (`cc`, e.g., `clang` or `gcc`) and `make`:

```bash
# Bootstrap from frozen C11 seed and install into ~/.local
make install PREFIX="$HOME/.local"
```

This installs:
- `~/.local/bin/faroc` — the self-hosted compiler, test runner, formatter, verifier, doc generator, and LSP server
- `~/.local/share/faro/runtime/` — `faro_rt.{h,c}` and `faro_rt_freestanding.h`
- `~/.local/share/faro/std/` — all 18 standard library packages

Make sure `~/.local/bin` is on your `PATH`. `faroc run`, `faroc build`, and `faroc test` automatically locate `PREFIX/share/faro/runtime` (or `./runtime` when running inside the repository) without requiring `--rt`.

To verify the full toolchain locally (3-stage fixed point, all 18 `std/*` packages, compiler tests, C ABI, LSP, Z3 verification, and examples):

```bash
make check-all
```

---

## 2. Quick Start

Scaffold a new binary or library package with `faroc init`:

```bash
faroc init hello_faro          # creates binary package (or --lib for a library)
cd hello_faro
```

Generated layout:
- `faro.toml` — package manifest (`[package]` and `[dependencies]`)
- `src/main.faro` — entry point (`pub fn main() uses [Io]`)
- `tests/basic_test.faro` — `@test` suite

Common workflow commands:

```bash
faroc run src/main.faro        # compile and run a file or package directory
faroc test .                   # compile and run all @test functions (with leak checking)
faroc fmt src/main.faro        # format in-place (--check to verify without modifying)
faroc check .                  # types, capabilities, moves (JSON output, every type error)
faroc audit .                  # capability, contract, and safety audit summary
```

For source-level debugging with `lldb` or `gdb`, pass `--debug` to emit `#line` directives into the generated C11:

```bash
faroc build --debug -o build/app .
```

---

## 3. Language Essentials

### Types & Mutability
- **Primitives**: `i8`..`i64`, `isize`, `u8`..`u64`, `usize`, `f32`, `f64`, `bool`, `char`, `str` (borrowed slice), `String` (heap-owned RC string).
- **Bindings**: `let x = 10` (immutable by default), `let mut y = 20` (mutable). No implicit numeric conversions (`i64.from_usize(n)`).
- **Integer overflow** traps for `+`, `-`, `*` and unary `-`, signed and unsigned, as do division by zero and shifts by at least the bit width. Where wrap-around is wanted, say so: `u32.wrapping_add(a, b)`, `wrapping_sub`, `wrapping_mul`.
- **Built-in collections**: `Vec<T>`, `Map<K, V>`, `StringBuilder`, `Option<T>` (`Some(v)` / `None`), `Result<T, E>` (`Ok(v)` / `Err(e)`).

### Structs, Enums, and `impl` Methods
All paths and enum variants use `.` (never `::`):

```faro
pub enum ParseErr {
    Empty,
    InvalidDigit,
}

pub struct Counter {
    pub value: i64,
}

impl Counter {
    pub fn new(start: i64) -> Counter {
        return Counter(value: start)
    }

    pub fn add(inout self, delta: i64) {
        self.value = self.value + delta
    }
}
```

At call sites, `inout` arguments are explicit (`increment(inout c)`), whereas `inout self` method calls use dot syntax (`c.add(5)`).

### Error Handling (`Result`, `?`) & `defer`
Propagate errors cleanly with `?` and guarantee LIFO cleanup on every exit path with `defer`:

```faro
fn read_port(path: str) -> Result<i64, IoErr> uses [Alloc, Fs] {
    let raw = Fs.read_to_string(path)?
    defer Io.print("finished reading config\n")
    match raw.as_str().trim().parse_i64() {
        Some(p) => return Ok(p),
        None => return Err(IoErr.InvalidInput),
    }
}
```

A function that can fail may also be written with `!`. `return v` gives the value, `fail e` the error,
and `|` joins several error types. `?` passes on an error whose set is part of that of the caller.

```faro
enum DbErr { NotFound, Timeout }
enum ApiErr { NoUser }

fn find(id: i64) -> i64 ! DbErr {
    if id == 0 { fail DbErr.NotFound }
    return id * 2
}

fn order(id: i64) -> i64 ! ApiErr | DbErr {
    let user = match find(id) {
        Ok(u) => u,
        Err(DbErr.NotFound) => fail ApiErr.NoUser,
        Err(e) => fail e,
    }
    return user + find(id)?
}
```

### Tuples, patterns and named arguments

```faro
fn min_max(a: i64, b: i64) -> (i64, i64) {
    return if a < b { (a, b) } else { (b, a) }
}

fn main() {
    let (low, high) = min_max(b: 3, a: 7)
    assert((low, high) == (3, 7))
}
```

### Generics & Closures
Generic structs and functions are monomorphized at compile time; closures support inline expressions or block bodies:

```faro
struct Box<T> {
    val: T,
}

fn identity<T>(x: T) -> T {
    return x
}

fn apply_twice(x: i64, f: fn(i64) -> i64) -> i64 {
    return f(f(x))
}

@test
fn test_generics_and_closures() {
    let b = Box<i64> { val: identity(21) }
    let doubled = apply_twice(b.val, |n: i64| n * 2)
    assert(doubled == 84)
}
```

### Explicit Capabilities (`uses [...]`)
Functions without `uses [...]` are **pure**—they cannot allocate, touch the filesystem, network, clock, or I/O. Side effects must be declared explicitly:

- `Alloc` — heap allocations (`String`, `Vec`, `Map`, `Shared`)
- `Io` — stdout/stderr/stdin/exit (`Io.print`, `Io.eprint`, `Io.exit`)
- `Fs` — filesystem (`Fs.read_to_string`, `Fs.write`, `Fs.exists`, ...)
- `Net` — POSIX TCP networking (`Net.tcp_listen`, `Net.tcp_connect`, ...)
- `Clock` — wall/monotonic clocks and sleep (`Clock.now_unix_ms`, `Clock.monotonic_ns`, `Clock.sleep_ms`)
- `Rand` — OS CSPRNG (`Rand.bytes`, `Rand.u64`)
- `Env` / `Process` — CLI args, environment variables, subprocess execution

### Contracts (`contract { require / ensure }`)
Attach preconditions and postconditions directly to function signatures (`result` refers to the return value):

```faro
pub fn clamp_i64(val: i64, lo: i64, hi: i64) -> i64
contract {
    require lo <= hi
    ensure result >= lo && result <= hi
} {
    if val < lo {
        return lo
    }
    if val > hi {
        return hi
    }
    return val
}
```

---

## 4. Tier 3 Z3 Contract Verification (`faroc verify`)

`faroc verify` proves functions that carry a `contract { ... }` block or `@total`. It translates them to SMT-LIB and runs `z3`:

```bash
faroc verify std/core
```

Example output:
```text
verify clamp_i64 ... PROVED (Z3)
verify abs_i64 ... PROVED (Z3)
verify gcd_i64 ... PROVED (Z3)
verify result: 3 proved; 0 failed; 0 skipped
```

- `PROVED`: the contract holds for every input that satisfies `require`, on every path that does not trap.
- `FAILED (counterexample)`: Z3 found values that break it. The command exits non-zero.
- `SKIPPED`: the function uses something the verifier does not model (for example `match`, `defer` or strings), or Z3 gave no answer. Nothing is claimed about it.
- `--bitvec` models machine integers bit by bit and also requires that no arithmetic overflows.
- **Requirements**: `z3` installed in `PATH` (or `/opt/homebrew/bin/z3` on macOS).

### Loops

A `while` loop can state what holds before every iteration (`invariant`) and a value that shrinks but never drops below zero (`decreases`):

```faro
pub fn count_up(n: i64) -> i64 contract {
    require n >= 0
    ensure result == n
} {
    let mut i: i64 = 0
    while i < n
        invariant i >= 0 && i <= n
        decreases n - i
    {
        i = i + 1
    }
    return i
}
```

After a loop the verifier knows only the invariants and that the condition is false, so a proof about a loop needs invariants strong enough to imply the `ensure`. Invariants are also checked at run time and trap with `loop invariant failed`. `decreases` is used only by the verifier.

`for i in a..b` takes `invariant` too. It holds before every pass and once more when the loop ends, with `i` equal to `b` (or to `a` if the range is empty). A `for` loop always ends, so it has no `decreases`. `a..=b` and `for x in list` cannot carry invariants.

More examples: [examples/verified_loops/verified_loops.faro](../examples/verified_loops/verified_loops.faro).

### Leaving out proved checks (`--verify-elide`)

`faroc build --verify-elide` removes a run-time check only where Z3 proved that this check cannot fail. `require` checks always stay, because callers may not be verified.

### Comparing contracts (`faroc audit --baseline`)

`faroc audit --baseline <old> <new>` exits non-zero if the new version promises less or demands more than the old one. Clauses are compared by meaning, so renaming a parameter or rewriting a condition is accepted, while replacing an `ensure` with `true` is reported as `ENSURE_WEAKENED`. A clause Z3 cannot compare must be unchanged. A changed function that a contract calls is reported as `CONTRACT_HELPER_CHANGED`.

### Bill of materials (`faroc audit --sbom`)

`faroc audit --sbom <pkg_dir>` prints a CycloneDX 1.5 JSON document that lists the package and all its dependencies. Each entry has the SHA-256 that `faro.lock` records, the capabilities its functions declare, and its number of `unsafe` blocks. The same sources always give the same bytes.

### Property tests

Where a proof is out of reach, `std/testing` checks a property on boundary values and random inputs:

```faro
@test
fn test_split_and_join() {
    prop_check_str(300, |s: str| str_join(str_split(s, ","), ",").as_str().eq(s))
}
```

On failure it shrinks the input first, and then traps with a message such as `property failed for [100, 7]`. The inputs are the same on every run. `prop_find_*` takes a seed and returns the shrunk input instead.

---

## 5. Concurrency (`AtomicI64`, `MutexI64`, `ChanI64`, `Task`)

Faro provides thread-safe reference-counted primitives in `runtime/faro_rt.{h,c}` and `std/sync`, plus structured OS-thread parallelism via `Task`:

- **`AtomicI64`** (`std/sync`: `atomic_counter_new`, `atomic_load`, `atomic_store`, `atomic_inc`, `atomic_dec`, `atomic_add`, `atomic_cas`)
- **`MutexI64`** (`std/sync`: `mutex_counter_new`, `mutex_get`, `mutex_set`, `mutex_add`)
- **`ChanI64`** (`std/sync`: `chan_new`, `chan_send`, `chan_try_recv`, `chan_recv`, `chan_close`, `chan_len`, `chan_drain_all`)
- **Structured task scopes**: `Task.scope_begin()`, `Task.spawn_parallel(scope, worker_fn, arg)`, and `Task.scope_end(scope)` (automatically joins all worker pthreads before returning):

```faro
let sc = Task.scope_begin()
Task.spawn_parallel(sc, worker_fn, listener_fd)
// ... main thread continues work ...
Task.scope_end(sc)
```

See [examples/api_server/](../examples/api_server/) for a complete multi-threaded HTTP microservice using `Task.spawn_parallel` and `std/net`.

---

## 6. Commercial C ABI Embedding & Bare-Metal Targets

### Static Library + Standalone C11 Header (`--emit=lib`)
Compile any Faro package into a standalone `.a` static library and `.h` header for embedding in existing C/C++ applications (no `faro_rt.h` include required by the host):

```bash
faroc build --emit=lib --prefix faro_core --header build/faro_core_api.h -o build/libfaro_core.a std/core
cc -std=c11 -Wall -Wextra -Werror -Ibuild examples/c_abi_embed/host.c build/libfaro_core.a -pthread -o build/c_abi_host
./build/c_abi_host
```

See [examples/c_abi_embed/](../examples/c_abi_embed/) for the complete host example.

### Bare-Metal Freestanding (`--freestanding`)
Pure (`uses []`) Faro code can be emitted with zero libc imports, zero heap allocation, and zero reference counting using `--freestanding`:

```bash
faroc emit-c --freestanding -o build/std_core_fs.c std/core
cc -std=c11 -ffreestanding -fno-builtin -Wall -Wextra -Werror -Iruntime -c build/std_core_fs.c -o build/std_core_fs.o
```

See [examples/baremetal_qemu_arm64/](../examples/baremetal_qemu_arm64/) for an AArch64 PL011 UART kernel (`Mmio<T>`, `Volatile<u32>`, `@panic_handler`, `@export("kernel_main")`).

---

## 7. Standard Library & API Docs

Faro ships **18 modular packages** under `std/` (see [std/README.md](../std/README.md) and the full auto-generated reference [docs/std-api.md](std-api.md)).

Generate Markdown API docs for your own packages anytime with:

```bash
faroc doc --title "My Package API" -o docs/api.md my_pkg
```

---

## 8. Editor Setup (`faroc lsp`)

Both editor extensions connect directly to `faroc lsp` over stdio JSON-RPC (diagnostics, hover, go-to-definition, formatting, dot/symbol completion, and capability inlay hints):

- **Zed** ([editors/zed-faro/README.md](../editors/zed-faro/README.md)):
  1. Run `make install PREFIX="$HOME/.local"`.
  2. In Zed, open the Command Palette (`Cmd+Shift+P` / `Ctrl+Shift+P`) → **`zed: install dev extension`** → select `editors/zed-faro`.
  3. Includes syntax queries (`highlights.scm`, `indents.scm`, `brackets.scm`, `outline.scm`) and gutter ▶ Run/Test buttons (`runnables.scm`).
- **VS Code** ([editors/vscode-faro/README.md](../editors/vscode-faro/README.md)):
  1. Run `make install PREFIX="$HOME/.local"`.
  2. Symlink `editors/vscode-faro` into `~/.vscode/extensions/vscode-faro` (or press `F5` inside `editors/vscode-faro`).
  3. Set `"faro.serverPath"` in VS Code settings if `faroc` is not on your default `PATH`.

# SP4 Plan 1: Bare-Metal Slice & Freestanding C11 Backend (Entry Point B)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Deliver Faro's bare-metal slice (Entry Point B): preserve systems metadata in `faro-mir`, add a zero-libc freestanding C11 runtime header (`faro_rt_freestanding.h`), lower `Atomic<T>`, `Mmio<T>`/`Volatile<U>`, `Hardware.{map,asm}`, `extern "C"`, `@export`/`@section`/`@interrupt`/`@panic_handler`/`@packed`/`@align`, and `comptime` `_Static_assert` in `faro-c11`, wire `faro build --freestanding [--emit=obj|c|lib]`, and verify `05_systems_static_ffi.faro` and `06_kernel_uart.faro` compile to zero-heap, zero-libc freestanding object files and execute against a simulated RAM MMIO harness.

**Architecture:** `faro-mir` preserves lightweight systems attributes (`export_abi`, `section`, `is_interrupt`, `is_panic_handler`, `is_packed`, `align`, `extern_fns`, `comptime_asserts`). `faro-c11` embeds `runtime/faro_rt_freestanding.h` (using only ISO C11 freestanding headers `<stdint.h>`, `<stdbool.h>`, `<stddef.h>`, `<stdatomic.h>`), maps `Atomic<T>` to C11 `_Atomic`, `Volatile<U>` to `volatile`, `Mmio<T>` to `<T> *`, and routes `faro_trap` to the user's `@panic_handler`. `faro-cli` exposes `faro build --freestanding [--emit=obj|c|lib]`.

**Tech Stack:** Rust 2021 stdlib only (`faro-mir`, `faro-c11`, `faro-cli`), ISO C11 freestanding (`-std=c11 -ffreestanding -Wall -Wextra -Werror`), host `cc` / `nm`.

## Global Constraints

- Zero third-party Rust crates and zero third-party C libraries.
- `faro_rt_freestanding.h` must use ONLY ISO C11 freestanding headers (`<stdint.h>`, `<stdbool.h>`, `<stddef.h>`, `<stdatomic.h>`) — zero `<stdio.h>`, `<stdlib.h>`, `<string.h>`, `malloc`, `free`, or `exit`.
- Freestanding C11 output for `05_systems_static_ffi.faro` and `06_kernel_uart.faro` must compile cleanly with `cc -std=c11 -ffreestanding -Wall -Wextra -Werror -c` and contain ZERO undefined references to `malloc`, `free`, `printf`, `exit`, or `faro_rc_*`.
- `cargo fmt --all -- --check`, `RUSTFLAGS="-D warnings" cargo test --workspace --locked`, and `cargo clippy --workspace --all-targets --locked -- -D warnings` must all pass cleanly.

---

### File Structure

- Modify: `crates/faro-mir/src/ir.rs` & `crates/faro-mir/src/lower.rs` — preserve `MirExternFn`, `MirComptimeSizeAssert`, `MirStructDef::{is_packed, align}`, `MirFn::{export_abi, section, is_interrupt, is_panic_handler}`, and `MirProgram::{extern_fns, panic_handler, comptime_asserts}`.
- Create: `crates/faro-c11/runtime/faro_rt_freestanding.h` — standalone freestanding C11 runtime header (checked integer arithmetic, `FaroUnit`, `FaroStr` static-only, `FaroSlice`, `FaroPanicInfo`, `faro_slice_bounds_check`, `faro_trap` -> `faro_user_panic_handler`).
- Modify: `crates/faro-c11/src/lib.rs` — embed `FARO_RT_FREESTANDING_H`, add `write_freestanding_runtime_header` and `compile_c11_freestanding_obj`.
- Modify: `crates/faro-c11/src/{types,builtins,codegen}.rs` — freestanding mode (`CodegenOptions::freestanding`), `Atomic<T>` (`<stdatomic.h>`), `Volatile<U>` / `Mmio<T>`, `Hardware.{map,asm}`, `extern "C"`, `@export`/`@section`/`@interrupt`/`@panic_handler`/`@packed`/`@align`, `comptime` `_Static_assert`, and `Never` (`_Noreturn` / infinite loop).
- Modify: `crates/faro-cli/src/main.rs` & `crates/faro-cli/tests/cli_tests.rs` — add `--freestanding` and `--emit=obj` to `faro build`.
- Create: `crates/faro-c11/tests/bare_metal_tests.rs` — freestanding object compilation, `nm` zero-libc symbol audit, and live RAM-MMIO + Atomic ISR + `@panic_handler` execution tests.

---

### Task 1: Systems Metadata in `faro-mir` & Freestanding Runtime Header (`faro_rt_freestanding.h`)

**Files:**
- Modify: `crates/faro-mir/src/ir.rs`
- Modify: `crates/faro-mir/src/lower.rs`
- Create: `crates/faro-c11/runtime/faro_rt_freestanding.h`
- Modify: `crates/faro-c11/src/lib.rs`
- Test: `crates/faro-c11/tests/bare_metal_tests.rs`

**Interfaces:**
- Produces:
  - `faro_mir::MirExternFn { pub name: String, pub abi: String, pub params: Vec<(String, ParamMode, Ty)>, pub ret_ty: Ty, pub span: Span }`
  - `faro_mir::MirComptimeSizeAssert { pub type_name: String, pub is_align: bool, pub expected: usize, pub span: Span }`
  - `MirStructDef::{is_packed: bool, align: Option<usize>}`
  - `MirFn::{export_abi: Option<String>, section: Option<String>, is_interrupt: bool, is_panic_handler: bool}`
  - `MirProgram::{extern_fns: Vec<MirExternFn>, panic_handler: Option<MirFnId>, comptime_asserts: Vec<MirComptimeSizeAssert>}`
  - `faro_c11::FARO_RT_FREESTANDING_H: &str`
  - `faro_c11::compile_c11_freestanding_obj(c_source: &Path, output_obj: &Path, config: &CcConfig) -> Result<(), String>`

- [ ] **Step 1: Extend `crates/faro-mir/src/ir.rs` and `lower.rs` to preserve systems attributes, `extern` decls, and `comptime` size/align asserts**
  - Inspect AST `Attribute` representation in `crates/faro-syntax/src/ast.rs` and `ExternBlock` / `ComptimeBlock` lowering in `crates/faro-mir/src/lower.rs`.
  - Populate `is_packed`, `align`, `export_abi`, `section`, `is_interrupt`, `is_panic_handler`, `extern_fns`, `panic_handler`, and `comptime_asserts` (`comptime { assert(size_of(T) == N) }` / `align_of(T) == N`).
  - Keep all existing `faro-mir` tests passing with 0 regressions.

- [ ] **Step 2: Create `crates/faro-c11/runtime/faro_rt_freestanding.h` and `compile_c11_freestanding_obj`**
  - Include ONLY `<stdatomic.h>`, `<stdbool.h>`, `<stddef.h>`, `<stdint.h>`.
  - Define `FaroUnit`, `FaroStr` (static-literal only: `faro_str_static`, `faro_str_len`, `faro_str_is_empty`, `faro_str_eq`, `faro_str_as_bytes`, `faro_str_byte_at`, `faro_str_slice` — zero `malloc`!), `FaroSlice`, `FaroPanicInfo` (`{ FaroStr message; FaroStr file; uint32_t line; }`), UB-free checked integer arithmetic (`faro_add_*` .. `faro_rem_*`, `faro_neg_*`), `faro_slice_bounds_check`, and `faro_trap`:
    - If `FARO_HAS_PANIC_HANDLER` is defined (emitted by codegen when `@panic_handler` exists), `faro_trap` constructs `FaroPanicInfo` and calls `faro_user_panic_handler(info)`.
    - Otherwise `faro_trap` calls `__builtin_trap()` (under `__GNUC__`/`__clang__`) or enters `for (;;) {}`.
  - Expose `FARO_RT_FREESTANDING_H`, `write_freestanding_runtime_header`, and `compile_c11_freestanding_obj` in `crates/faro-c11/src/lib.rs`.

- [ ] **Step 3: Write initial tests in `crates/faro-c11/tests/bare_metal_tests.rs` & commit**
  - Verify `faro-mir` preserves all systems metadata on `05_systems_static_ffi.faro` and `06_kernel_uart.faro`.
  - Verify `faro_rt_freestanding.h` compiles cleanly under `cc -std=c11 -ffreestanding -Wall -Wextra -Werror -Wpedantic -c` with zero undefined host libc symbols.
  - Run `cargo fmt --all -- --check && RUSTFLAGS="-D warnings" cargo test -p faro-mir -p faro-c11 --locked && cargo clippy -p faro-mir -p faro-c11 --all-targets --locked -- -D warnings`.
  - Commit: `feat(mir,c11): preserve bare-metal metadata and add freestanding C11 runtime header`

---

### Task 2: Lower `Atomic<T>`, `Mmio<T>`/`Volatile<U>`, `Hardware.{map,asm}`, `extern "C"`, Attributes, & Freestanding Mode in `faro-c11`

**Files:**
- Modify: `crates/faro-c11/src/types.rs`
- Modify: `crates/faro-c11/src/builtins.rs`
- Modify: `crates/faro-c11/src/codegen.rs`
- Modify: `crates/faro-c11/src/rc.rs` (only if `Volatile`/`Atomic`/`extern` arg modes need updates)
- Modify: `crates/faro-c11/tests/bare_metal_tests.rs`

**Interfaces:**
- Consumes: Task 1 `MirProgram` systems metadata and `FARO_RT_FREESTANDING_H`.
- Produces:
  - `CodegenOptions::freestanding: bool` (default `false`).
  - Full C11 lowering of `Atomic<T>`, `Volatile<U>`, `Mmio<T>`, `Hardware.{map,asm}`, `extern "C"`, `@packed`, `@align(N)`, `@export("C")`, `@section(...)`, `@interrupt`, `@panic_handler`, `comptime` `_Static_assert`, and `Never` return type.

- [ ] **Step 1: Update `types.rs` for `@packed`, `@align(N)`, `Atomic<T>`, `Volatile<U>`, `Mmio<T>`, `PanicInfo`, and `Never`**
  - `@packed` -> `__attribute__((packed))` on the struct typedef; `@align(N)` -> `_Alignas(N)` on the struct typedef.
  - `Atomic<T>` -> `_Atomic <c_elem>` (e.g., `_Atomic uint64_t`, `_Atomic bool`) — `RcKind::Copy` (non-RC).
  - `Volatile<U>` -> `volatile <c_elem>` (inside `@repr(C)` MMIO register structs, e.g. `volatile uint8_t thr;`) — `RcKind::Copy`.
  - `Mmio<T>` -> `<c_T> *` (pointer to register layout struct, e.g., `Ns16550Regs *`) — `RcKind::Copy`.
  - `PanicInfo` -> `FaroPanicInfo` (defined in `faro_rt.h` and `faro_rt_freestanding.h`, `RcKind::Copy`!).
  - `Never` -> `void` return type with `_Noreturn` attribute on functions returning `Never` (and `FaroUnit` if ever used as a dummy local).

- [ ] **Step 2: Lower `Atomic`, `Volatile`, `Mmio`, `Hardware`, `extern "C"`, attributes, and `comptime` asserts in `builtins.rs` & `codegen.rs`**
  - `CodegenOptions::freestanding`:
    - Emits `#include "faro_rt_freestanding.h"` instead of `#include "faro_rt.h"`, and `#define FARO_HAS_PANIC_HANDLER 1` when `program.panic_handler.is_some()`.
    - Rejects any heap-allocating RC builtin (`Vec`, `Map`, `Store`, `Shared`, `String.concat`/`from_*`) cleanly with `Err(...)` in freestanding mode.
  - `extern "C"` declarations: emit `extern <ret> <name>(<params...>);` at top of generated C, and lower `MirCallee::Builtin { target: "extern", method }` to a direct C call!
  - `Atomic` builtins: lower `Atomic.new(v)`, `.load(ord)`, `.store(v, ord)`, `.fetch_add(v, ord)`, `.fetch_sub(v, ord)`, `.swap(v, ord)`, `.compare_exchange(cur, new, succ, fail)` to C11 `<stdatomic.h>` `atomic_*_explicit` with `Ordering` mapped to `memory_order_*`!
  - `Volatile` builtins & `Mmio` field access: accessing `regs.lsr` on `Mmio<Ns16550Regs>` (`Ns16550Regs *`) uses `->` (`regs->lsr`), `Volatile.read()` reads `(*(volatile <U> *)&place)`, `Volatile.write(v)` writes `(*(volatile <U> *)&place = v)`.
  - `Hardware.map(addr)` -> `(<T> *)(uintptr_t)(addr)`; `Hardware.asm(lit)` -> `__asm__ volatile(<lit>);` (guarded cleanly when compiling for host architecture or emitted directly in freestanding mode — note: on arm64 macOS `wfi` is a valid ARM64 instruction!).
  - Attributes:
    - `@export("C")`: emit non-`static` C function with exact exported name (e.g., `void kmain(void)`, `int32_t faro_ledger_debit(...)`).
    - `@section(sec)`: emit `__attribute__((section("<sec>")))` (on Mach-O/Apple targets, skip or map `.text.boot` -> `__TEXT,__text_boot` when compiling on macOS, or emit `__attribute__((section("<sec>")))` guarded by `#if !defined(__APPLE__)` so host macOS `cc -ffreestanding -c` compiles `.text.boot` cleanly while ELF targets get the exact ELF section!).
    - `@interrupt`: emit non-`static` function with `__attribute__((used))`.
    - `@panic_handler`: emit `_Noreturn void faro_user_panic_handler(FaroPanicInfo p_0)` (forwarding to or defining the handler!).
  - `comptime` asserts: emit `_Static_assert(sizeof(<T>) == <N>, "comptime size_of assert");` (and `_Alignof`) at file scope!
  - Static initializers for `static TICKS: Atomic<u64> = Atomic.new(0)` and `static mut BOOT_STACK: [u8; 16384] = [0; 16384]`: emit C11 static constant initializers (`= ATOMIC_VAR_INIT(0)` or `= 0` and `= {0}`) so freestanding code needs ZERO runtime constructor to initialize `TICKS` or `BOOT_STACK`!

- [ ] **Step 3: Add unit & bare-metal tests in `crates/faro-c11/tests/bare_metal_tests.rs` & commit**
  - Compile `05_systems_static_ffi.faro` and `06_kernel_uart.faro` in freestanding mode to `.o` object files under `-std=c11 -ffreestanding -Wall -Wextra -Werror`.
  - Run `nm` on both `.o` files to verify exported symbols (`faro_ledger_debit`, `timer_isr`, `on_panic`, `kmain`) and ZERO undefined references to `malloc`/`free`/`printf`/`exit`/`faro_rc_*`!
  - Run `cargo fmt --all -- --check && RUSTFLAGS="-D warnings" cargo test -p faro-c11 --locked && cargo clippy -p faro-c11 --all-targets --locked -- -D warnings`.
  - Commit: `feat(c11): lower bare-metal Atomic, Mmio, Volatile, extern, attributes, and freestanding mode`

---

### Task 3: `faro build --freestanding [--emit=obj|c|lib]` CLI Support

**Files:**
- Modify: `crates/faro-cli/src/main.rs`
- Modify: `crates/faro-cli/tests/cli_tests.rs`

**Interfaces:**
- Consumes: `CodegenOptions::freestanding`, `write_freestanding_runtime_header`, `compile_c11_freestanding_obj`.
- Produces:
  - CLI: `faro build [--freestanding] [--emit=bin|lib|obj|c|wasm] [--contracts=pub|all|none] [--opt=0|2] [--out <path>] [--header <path>] [--prefix <name>] [--cc <compiler>] <file_or_dir>...`

- [ ] **Step 1: Wire `--freestanding` and `--emit=obj` into `cmd_build` in `crates/faro-cli/src/main.rs`**
  - Update `USAGE`.
  - Parse `--freestanding` (boolean flag; reject `--freestanding --emit=bin` with a clear exit `2` message since freestanding builds don't link a hosted `main()` binary).
  - When `--freestanding` is set and `--emit` is omitted, default to `EmitKind::Obj` (output `<prefix>.o`).
  - For `EmitKind::Obj`: emit C11 (`freestanding: true` or `false`, `emit_main: false, emit_tests: false, check_leaks: false, contract_mode`) and compile via `compile_c11_freestanding_obj` (or `cc -c` when hosted) to `--out`.
  - For `EmitKind::C` with `--freestanding`: write `faro_rt_freestanding.h` alongside the emitted `.c` file (no `faro_rt.c`!).

- [ ] **Step 2: Add CLI tests in `crates/faro-cli/tests/cli_tests.rs` & commit**
  - Test `faro build --freestanding --emit=obj` on `spec/examples/valid/05_systems_static_ffi.faro` and `spec/examples/valid/06_kernel_uart.faro`, verifying exit `0` and non-empty `.o` output!
  - Test `faro build --freestanding --emit=c` writes `.c` + `faro_rt_freestanding.h` (and NOT `faro_rt.c`).
  - Test `faro build --freestanding --emit=bin` exits `2`.
  - Run `cargo fmt --all -- --check && RUSTFLAGS="-D warnings" cargo test -p faro-c11 -p faro-cli --locked && cargo clippy -p faro-c11 -p faro-cli --all-targets --locked -- -D warnings`.
  - Commit: `feat(cli): add --freestanding and --emit=obj to faro build`

---

### Task 4: Live RAM-MMIO + Atomic ISR + `@panic_handler` Execution Test & Full SP4 Verification

**Files:**
- Modify: `crates/faro-c11/tests/bare_metal_tests.rs`

**Interfaces:**
- Consumes: freestanding `.o` compiled by `faro-c11`, host C11 test harness simulating RAM-backed MMIO registers.
- Produces: end-to-end Entry Point B behavioral proof (not just compilation, but live execution of freestanding Faro driver + ISR + FFI + panic handler!).

- [ ] **Step 1: Add live bare-metal execution tests in `crates/faro-c11/tests/bare_metal_tests.rs`**
  - Test 1 (`freestanding_uart_driver_and_atomic_isr_execute_against_ram_mmio`):
    - Compile a freestanding Faro bare-metal module containing:
      - `@repr(C) pub struct Ns16550Regs { thr: Volatile<u8>, _reserved: [u8; 4], lsr: Volatile<u8> }` + `comptime { assert(size_of(Ns16550Regs) == 6) }`
      - `static TICKS: Atomic<u64> = Atomic.new(0)`
      - `extern "C" { fn memcmp(a: Ptr<u8>, b: Ptr<u8>, n: usize) -> i32 }`
      - `@export("C") pub fn write_uart_byte(base_addr: usize, b: u8) uses [Hardware]` mapping `base_addr` via `Hardware.map(base_addr)`, polling `lsr & 0x20`, and writing `b` to `thr`!
      - `@interrupt pub fn timer_isr() uses [Global]` incrementing `TICKS` and `@export("C") pub fn read_ticks() -> u64 uses [Global]` reading `TICKS.load(Ordering.Acquire)`!
      - `@export("C") pub fn check_memcmp(a: Ptr<u8>, b: Ptr<u8>, n: usize) -> i32 uses [Ffi]` calling `unsafe { memcmp(a, b, n) }`!
      - `@panic_handler pub fn on_panic(info: PanicInfo) -> Never uses [Ffi]` calling an `extern "C" fn host_panic_hook(code: i32) -> Never`!
    - Compile to `driver.o` with `-std=c11 -ffreestanding -Wall -Wextra -Werror -c`.
    - Link `driver.o` with a tiny C11 host test harness (`host_mmio.c`) that allocates a 6-byte `Ns16550Regs` buffer in RAM with `lsr = 0x20`, passes `(uintptr_t)&regs` to `write_uart_byte`, asserts `regs.thr == 'F'`, calls `timer_isr()` 3 times, asserts `read_ticks() == 3`, verifies `check_memcmp("abc", "abc", 3) == 0`, and in a second run triggers a Faro `require` / overflow trap to verify `on_panic` -> `host_panic_hook` fires deterministically!

- [ ] **Step 2: Run full workspace verification & commit**
  - Run `cc -std=c11 -Wall -Wextra -Werror -Wpedantic -c crates/faro-c11/runtime/faro_rt.c -o /dev/null`, `cargo fmt --all -- --check`, `RUSTFLAGS="-D warnings" cargo test --workspace --locked --quiet`, and `cargo clippy --workspace --all-targets --locked -- -D warnings`.
  - Commit: `test(c11): add live freestanding RAM-MMIO, Atomic ISR, FFI, and panic_handler tests`

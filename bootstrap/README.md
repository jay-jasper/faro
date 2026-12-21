# Zero-Rust C11 Bootstrap Seed

`bootstrap/faroc.c` is the frozen, deterministic C11 emission of the self-hosted Faro compiler (`selfhost/faroc`), compiled with Perceus reference counting and leak checking enabled.

It allows bootstrapping `faroc` from scratch on any machine with only an ISO C11 compiler (`cc`) and POSIX threads — **no Rust toolchain required**.

## Quick Start (Zero-Rust Workflow)

From the repository root, run the full zero-Rust bootstrap, fixed-point verification, standard library test suite, freestanding C11 compilation check, and self-hosted compiler frontend tests:

```sh
make check-all
```

Individual targets:
- `make bootstrap`: compiles `bootstrap/faroc.c` + `runtime/faro_rt.c` into `build/faroc`.
- `make verify-fixed-point`: re-emits `build/faroc_next.c` from `selfhost/faroc/src/*.faro` with `--check-leaks` and diffs against `bootstrap/faroc.c`.
- `make test-std`: runs tests for all 6 `std/*` packages and verifies freestanding zero-libc compilation of `std/core` (`faroc emit-c --freestanding`).
- `make test-selfhost`: runs `selfhost/faroc/tests/frontend_test.faro`.
- `make clean`: removes `build/`.

## Build `faroc` without Rust

From the repository root:

```sh
cc -std=c11 -Wall -Wextra -Werror -O2 \
  -Iruntime \
  bootstrap/faroc.c \
  runtime/faro_rt.c \
  -pthread -o faroc
```

## Verify Fixed-Point Self-Compilation

Re-emit `faroc` from its Faro sources using the seed binary and verify byte-for-byte identity against `bootstrap/faroc.c` (with `--check-leaks` enabled):

```sh
./faroc emit-c --check-leaks -o faroc_next.c \
  selfhost/faroc/src/ast.faro \
  selfhost/faroc/src/lexer.faro \
  selfhost/faroc/src/parser.faro \
  selfhost/faroc/src/codegen.faro \
  selfhost/faroc/src/main.faro && \
  diff -u bootstrap/faroc.c faroc_next.c
```

## Compile a Faro Program with the Seed

```sh
./faroc build --check-leaks --rt runtime -o hello path/to/hello.faro
```

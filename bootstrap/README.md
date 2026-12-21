# Zero-Rust C11 Bootstrap Seed

`bootstrap/faroc.c` is the frozen, deterministic C11 emission of the self-hosted Faro compiler (`selfhost/faroc`), compiled with Perceus reference counting and leak checking enabled.

It allows bootstrapping `faroc` from scratch on any machine with only an ISO C11 compiler (`cc`) and POSIX threads — **no Rust toolchain required**.

## Build `faroc` without Rust

From the repository root:

```sh
cc -std=c11 -Wall -Wextra -Werror -O2 \
  -Icrates/faro-c11/runtime \
  bootstrap/faroc.c \
  crates/faro-c11/runtime/faro_rt.c \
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
./faroc build --check-leaks --rt crates/faro-c11/runtime -o hello path/to/hello.faro
```

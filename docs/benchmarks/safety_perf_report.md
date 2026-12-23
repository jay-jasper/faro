# Speed before and after the safety and optimization work

- **Old:** `faroc` built from commit `52e2afa`, before the work. **New:** `faroc` with all changes up to inlined overflow checks.
- **Date:** 2026-12-22, `Darwin 27.3.0 arm64`, Apple clang, `-O2` (`--release`: `-O3` with link-time optimization).
- **Method:** least CPU time (user and system) of 4 rounds; runs of the versions alternate. The machine was under other load, so small differences (a few percent) mean nothing.

## Compiler

| | old | new |
| --- | ---: | ---: |
| Translate the 13 old compiler sources to C | 1.47 s | 0.32 s |
| `faroc` binary | 1,897,432 bytes | 2,223,224 bytes |

`faroc build` also reuses C objects now. For `examples/verified_ai/verified_math.faro`, a build took 2.85 s with an empty cache and 0.17 s when repeated (one measurement each, wall time).

## Compiled programs

| Workload | old | new | new `--release` | new / old |
| --- | ---: | ---: | ---: | ---: |
| integer loop (100M steps) | 0.337 s | 0.325 s | 0.325 s | 0.96 |
| recursion (fib 38) | 0.107 s | 0.130 s | 0.130 s | 1.21 |
| sieve (5M, 4 rounds) | 0.365 s | 0.332 s | 0.279 s | 0.91 |
| structs in a vector (40M reads) | 0.310 s | 0.063 s | 0.023 s | 0.20 |
| strings (3M short ones) | 0.334 s | 0.347 s | 0.314 s | 1.04 |

- Reading structs out of a vector is five times as fast, because reads that only borrow no longer touch reference counts.
- `+`, `-` and `*` now trap on overflow, signed and unsigned, which the old compiler left unchecked. The checks are inlined, so loops do not get slower. Recursion that does little but add pays about 20%.
- Where `faroc verify` proves that a check cannot fail, `--verify-elide` removes it.

## Small objects

A later measurement (2026-12-23, least CPU time of 3 rounds) compares the runtime before and after it began to keep freed blocks of up to 256 bytes per thread:

| Workload | before | after | after / before |
| --- | ---: | ---: | ---: |
| strings (3M short ones) | 0.451 s | 0.356 s | 0.79 |
| small lists (3M of 4 numbers) | 0.187 s | 0.127 s | 0.68 |
| characters as texts (5M) | 0.149 s | 0.061 s | 0.40 |

Compiled code also reads and writes the elements of a `Vec` itself instead of calling the runtime. CPU time before and after:

| Workload | before | after | after / before |
| --- | ---: | ---: | ---: |
| sieve (5M, 4 rounds) | 0.434 s | 0.127 s | 0.29 |
| structs in a vector (40M reads) | 0.069 s | 0.023 s | 0.33 |
| small lists (3M of 4 numbers) | 0.124 s | 0.084 s | 0.68 |

Texts are not stored inside the `String` value itself: views (`str`) and C code hold the address of the bytes, which would change whenever the value moves.

## Run it again

```bash
git worktree add ../faro-old 52e2afa
cc -std=c11 -O2 -I../faro-old/runtime ../faro-old/bootstrap/faroc.c ../faro-old/runtime/faro_rt.c -pthread -o ../faro-old/faroc
python3 tools/perf_compare.py --old ../faro-old/faroc --old-rt ../faro-old/runtime \
    --new build/faroc --new-rt runtime --sources ../faro-old/compiler/faroc/src/*.faro
```

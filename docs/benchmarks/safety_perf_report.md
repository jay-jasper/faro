# Speed before and after the safety and optimization work

- **Old:** `faroc` built from commit `52e2afa`, before the work. **New:** `faroc` with all changes up to property testing and SBOM.
- **Date:** 2026-12-22, `Darwin 27.3.0 arm64`, Apple clang, `-O2` (`--release`: `-O3` with link-time optimization).
- **Method:** least CPU time (user and system) of 5 rounds; runs of the versions alternate. The machine was under other load, so small differences (a few percent) mean nothing.

## Compiler

| | old | new |
| --- | ---: | ---: |
| Translate the 13 old compiler sources to C | 1.50 s | 0.31 s |
| `faroc` binary | 1,897,432 bytes | 2,168,344 bytes |

`faroc build` also reuses C objects now. For `examples/verified_ai/verified_math.faro`, a build took 2.85 s with an empty cache and 0.17 s when repeated (one measurement each, wall time).

## Compiled programs

| Workload | old | new | new `--release` | new / old |
| --- | ---: | ---: | ---: | ---: |
| integer loop (100M steps) | 0.357 s | 0.401 s | 0.369 s | 1.12 |
| recursion (fib 38) | 0.110 s | 0.279 s | 0.173 s | 2.53 |
| sieve (5M, 4 rounds) | 0.400 s | 0.394 s | 0.250 s | 0.98 |
| structs in a vector (40M reads) | 0.306 s | 0.101 s | 0.036 s | 0.33 |
| strings (3M short ones) | 0.368 s | 0.381 s | 0.339 s | 1.03 |

- Reading structs out of a vector is three times as fast, because reads that only borrow no longer touch reference counts.
- Signed `+`, `-` and `*` now trap on overflow, which the old compiler left unchecked. Integer loops pay about 12% for it. Recursion that does nothing but add is the worst case: 2.5 times slower.
- Where `faroc verify` proves that a check cannot fail, `--verify-elide` removes it.

## Run it again

```bash
git worktree add ../faro-old 52e2afa
cc -std=c11 -O2 -I../faro-old/runtime ../faro-old/bootstrap/faroc.c ../faro-old/runtime/faro_rt.c -pthread -o ../faro-old/faroc
python3 tools/perf_compare.py --old ../faro-old/faroc --old-rt ../faro-old/runtime \
    --new build/faroc --new-rt runtime --sources ../faro-old/compiler/faroc/src/*.faro
```

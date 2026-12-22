# Faro v1.0.0 GA Performance & Footprint Benchmark Report

- **Version:** `faroc 1.0.0` (`bootstrap/faroc.c` 3-stage fixed point)
- **Date:** `2026-12-22`
- **Host Environment:** `Darwin 27.3.0 arm64`
- **C11 Toolchain:** `Apple clang version 21.0.0 (clang-2100.5.3.3)` (`-std=c11 -Wall -Wextra -Werror -O2 -pthread`)
- **Leak Verification:** `faro_rt_live_allocs() == 0` across all compiler, standard library, and example test runs

---

## 1. Toolchain Footprint & Self-Hosting Build Speed

| Metric | Measured Value | Command / Source |
| --- | ---: | --- |
| Frozen C11 bootstrap seed (`bootstrap/faroc.c`) | `3,575,937 bytes` (`3.41 MiB`, `76,434 lines`) | `compiler/faroc/src/*.faro` (12 files) |
| Hosted C11 runtime (`runtime/faro_rt.{h,c}`) | `159,735 bytes` (`156.0 KiB`) | Perceus RC + FBIP + POSIX Reactor/TCP/Sync |
| Bootstrap C11 compile time (`-O2`) | `29.820 s` | `cc -std=c11 -Wall -Wextra -Werror -O2 -Iruntime bootstrap/faroc.c runtime/faro_rt.c -pthread` |
| Compiled `faroc` binary size | `1,525,352 bytes` (`1.45 MiB`) | `build/faroc` |
| Self-hosting `emit-c --check-leaks` time | `4.355 s` | `./build/faroc emit-c --check-leaks` (all 12 compiler sources) |
| 3-stage fixed-point verification | `0 bytes diff` | `diff -u build/faroc3.c build/faroc4.c` |

---

## 2. Live `faroc bench` Microbenchmarks

Executed with `./build/faroc bench --rt runtime <pkg>` (compiled with `-O2` and Perceus exact reference counting):

| Benchmark | Package | Workload per Op | Measured Latency | Throughput |
| --- | --- | --- | ---: | ---: |
| `bench_clamp_and_gcd` | `std/core` | 64 iterations of `clamp_i64` + `gcd_i64` | `515 ns/op` | `1,941,747 ops/sec` |
| `bench_sha256` | `std/crypto` | 64 SHA-256 digests (`43-byte` input) | `265,841 ns/op` | `3,761 ops/sec` |

---

## 3. End-to-End Compile + Test Wall Times (Zero Leaks)

Measured end-to-end (`faroc test --rt runtime` C11 emission + `cc -O2` compilation + native execution with `faro_rt_live_allocs() == 0`):

| Package / Example | Tests Passed | Compile + Run Wall Time | Highlights Verified |
| --- | ---: | ---: | --- |
| `std/regex` | `4 / 4` | `1.984 s` | Thompson NFA linear-time ReDoS immunity, anchors, character classes |
| `std/kv` | `4 / 4` | `1.879 s` | `O(1)` `Fs.append` WAL writes, SHA-256 checksums, crash recovery, atomic `Fs.rename` compaction |
| `std/db` | `3 / 3` | `2.063 s` | Collection isolation, CRUD, substring query, disk reopen persistence |
| `examples/production_service` | `1 / 1` | `2.431 s` | HTTP `POST /users` (UUIDv4 + PBKDF2-HMAC-SHA256 + HS256 JWT + `std/db`), `GET /me`, `GET /health` CORS, Z3-proved `ledger_apply_delta` |

---

## 4. Reproducing These Measurements

```bash
# Bootstrap faroc 1.0.0 from the frozen C11 seed
make bootstrap

# Run live microbenchmarks
./build/faroc bench --rt runtime std/core
./build/faroc bench --rt runtime std/crypto

# Verify full toolchain, 3-stage fixed point, 21 std packages, and examples
make check-all
```

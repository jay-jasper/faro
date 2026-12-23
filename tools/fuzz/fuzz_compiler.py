#!/usr/bin/env python3
"""Deterministic compiler frontend fuzzing gate for faroc check."""

from __future__ import annotations

import argparse
import os
import random
import subprocess
import sys
import tempfile
import time


SEED_PROGRAMS = [
    b"pub fn add(a: i64, b: i64) -> i64 { return a + b }\n",
    b"struct S { x: i64 }\nenum E { A, B(i64) }\nfn f(e: E) -> i64 { match e { E.A => return 0, E.B(v) => return v } }\n",
    b"@total\npub fn safe(n: i64) -> i64 contract { require n >= 0 ensure result >= 0 } { return n }\n",
    b"fn g(inout x: i64) uses [Alloc, Io] { x = x + 1 }\n",
]

TOKENS = [
    b"fn", b"pub", b"struct", b"enum", b"trait", b"impl", b"let", b"mut",
    b"if", b"else", b"while", b"for", b"in", b"return", b"match", b"inout",
    b"take", b"uses", b"as", b"contract", b"require", b"ensure", b"decreases",
    b"true", b"false", b"unsafe", b"extern", b"static", b"defer", b"@total",
    b"(", b")", b"{", b"}", b"[", b"]", b":", b";", b",", b".", b"..", b"..=",
    b"->", b"=>", b"==", b"!=", b"<=", b">=", b"&&", b"||", b"+", b"-", b"*",
    b"/", b"%", b"?", b"=", b"i64", b"str", b"String", b"Vec", b"Option",
    b"foo", b"bar", b"0", b"42", b"0xFF", b"\"str\"", b"\n", b" ",
]


def build_cases(rng: random.Random) -> list[tuple[str, bytes]]:
    cases: list[tuple[str, bytes]] = []

    # 1. Explicit adversarial structural cases
    cases.append(("deep_parens_320", b"fn f() -> i64 {\n  return " + b"(" * 320 + b"1" + b")" * 320 + b"\n}\n"))
    cases.append(("deep_braces_320", b"fn f() {\n  " + b"{" * 320 + b" let x = 1 " + b"}" * 320 + b"\n}\n"))
    cases.append(("deep_brackets_320", b"fn f() {\n  let x = " + b"[" * 320 + b"1" + b"]" * 320 + b"\n}\n"))
    cases.append(("deep_mixed_360", b"fn f() { let x = " + (b"({[" * 120) + b"1" + (b"]})" * 120) + b" }\n"))
    cases.append(("unterminated_str_eof", b"fn f() { let s = \"hello\\"))
    cases.append(("unterminated_str_nl", b"fn f() { let s = \"hello\nlet y = 1 }\n"))
    cases.append(("unterminated_block_comment", b"/* /* nested comment"))
    cases.append(("weird_attrs", b"@\n@123\n@total(x)\n@export_name(\"a\x00b\")\n@unknown_attr\nfn f() {}\n"))
    cases.append(("malformed_contracts", b"fn f(x: i64) -> i64 contract { require ensure decreases } { return x }\n"))
    cases.append(("empty", b""))
    cases.append(("nul_bytes", b"\x00\x00\x00fn\x00f()\x00{}\x00"))
    cases.append(("high_bytes", b"\x80\x81\xbf\xc0\xfe\xff fn \x80() { \xff }\n"))
    cases.append(("token_before_cont_byte", b"fn\x80 123\x80 +\x80 ==\x80"))

    # 2. Random token soup (70 cases)
    for i in range(70):
        n_toks = rng.randint(5, 80)
        buf = b" ".join(rng.choice(TOKENS) for _ in range(n_toks))
        cases.append((f"tok_soup_{i}", buf))

    # 3. Random binary bytes (60 cases)
    for i in range(60):
        n_bytes = rng.randint(1, 256)
        buf = bytes(rng.getrandbits(8) for _ in range(n_bytes))
        cases.append((f"bin_rand_{i}", buf))

    # 4. Mutated valid programs (110 cases)
    for i in range(110):
        base = bytearray(rng.choice(SEED_PROGRAMS))
        for _ in range(rng.randint(1, 6)):
            op = rng.randint(0, 4)
            if op == 0 and base:
                idx = rng.randrange(len(base))
                base[idx] ^= rng.randint(1, 255)
            elif op == 1 and base:
                idx = rng.randrange(len(base))
                del base[idx : idx + rng.randint(1, 4)]
            elif op == 2:
                idx = rng.randrange(len(base) + 1)
                ins = rng.choice([b"(", b")", b"{", b"}", b"\"", b"\\", b"\x00", b"\x80", b"\xff", b"@", b"contract"])
                base[idx:idx] = ins
            elif op == 3 and len(base) > 4:
                idx = rng.randrange(len(base) - 2)
                chunk = base[idx : idx + rng.randint(1, 4)]
                pos = rng.randrange(len(base) + 1)
                base[pos:pos] = chunk
            elif base:
                cut = rng.randrange(len(base) + 1)
                base = base[:cut]
        cases.append((f"mut_seed_{i}", bytes(base)))

    return cases


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--faroc", default="./build/faroc", help="Path to faroc binary")
    args = parser.parse_args()

    rng = random.Random(0xFA202026)
    cases = build_cases(rng)
    assert len(cases) >= 240, f"expected >= 240 cases, got {len(cases)}"

    env = os.environ.copy()
    env.setdefault("ASAN_OPTIONS", "detect_leaks=0")
    env.setdefault("UBSAN_OPTIONS", "print_stacktrace=1:halt_on_error=1")

    t0 = time.monotonic()
    with tempfile.TemporaryDirectory(prefix="faro_fuzz_") as tmpdir:
        fuzz_path = os.path.join(tmpdir, "fuzz_input.faro")
        ok_count = 0
        err_count = 0
        for name, payload in cases:
            with open(fuzz_path, "wb") as fh:
                fh.write(payload)
            proc = subprocess.run(
                [args.faroc, "check", fuzz_path],
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                env=env,
                timeout=10,
                check=False,
            )
            if proc.returncode not in (0, 1):
                sys.stderr.write(
                    f"FUZZ CRASH on case '{name}' (rc={proc.returncode}):\n"
                    f"stderr={proc.stderr.decode('utf-8', errors='replace')}\n"
                    f"stdout={proc.stdout.decode('utf-8', errors='replace')}\n"
                )
                return 1
            stderr_txt = proc.stderr.decode("utf-8", errors="replace")
            if "AddressSanitizer" in stderr_txt or "UndefinedBehaviorSanitizer" in stderr_txt or "runtime error:" in stderr_txt:
                sys.stderr.write(f"SANITIZER FINDING on case '{name}':\n{stderr_txt}\n")
                return 1
            if proc.returncode == 0:
                ok_count += 1
            else:
                err_count += 1

        # The longest chain that is allowed goes through every pass.
        chain = "struct A { x: i64 }\nimpl A { fn f(self) -> A { return self } }\nfn main() {\n let a = A(x: 1)\n let b = a" + ".f()" * 250 + "\n assert(b.x == 1)\n}\n"
        with open(fuzz_path, "w") as fh:
            fh.write(chain)
        for args_tail in (["emit-c", "-o", os.path.join(tmpdir, "c.c")], ["build", "--emit=x64-elf", "-o", os.path.join(tmpdir, "c.o")]):
            rc = subprocess.run([args.faroc, *args_tail, fuzz_path], stdout=subprocess.DEVNULL, env=env, timeout=30, check=False).returncode
            if rc != 0:
                sys.stderr.write(f"FUZZ: {args_tail[0]} of a chain of 250 calls ended with {rc}\n")
                return 1

    elapsed = time.monotonic() - t0
    print(f"fuzz_compiler ok: {len(cases)} cases (ok={ok_count}, rejected={err_count}) in {elapsed:.2f}s")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

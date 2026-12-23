#!/usr/bin/env python3
"""Differential test: the C11, ARM64 and Wasm backends must agree on every result and every trap.

Generates scalar Faro functions, compiles them with each backend and calls them with the same
arguments. ARM64 needs an arm64 Mac and Wasm needs node; a backend that cannot run is reported.
"""
import argparse
import json
import platform
import random
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
TYPES = {"i64": (64, True), "u64": (64, False), "i32": (32, True), "u32": (32, False), "u8": (8, False), "bool": (1, False)}
CTYPE = {"i64": "int64_t", "u64": "uint64_t", "i32": "int32_t", "u32": "uint32_t", "u8": "uint8_t", "bool": "bool"}
INTS = ["i64", "u64", "i32", "u32", "u8"]

# Shapes that were miscompiled before, plus the edges random programs rarely reach.
FIXED = """
pub fn for_sum(n: i64) -> i64 {
    let mut s: i64 = 0
    for i in 0..n % 50 {
        if i == 7 { continue }
        if i > 40 { break }
        s = s + i
    }
    return s
}
pub fn for_incl_u8(a: u8) -> i64 {
    let mut s: i64 = 0
    for i in a..=255 { s = s + i64.from_u8(i) }
    return s
}
pub fn for_invariant(a: i64, b: u8) -> i64 {
    let mut s: i64 = 0
    for i in a..5
        invariant i != 3 && s < 40
    {
        if i == -4 { continue }
        if i == -9 { break }
        s = s + 7
    }
    for j in b..100 invariant j != 50 { s = s + 1 }
    return s
}
pub fn for_incl_invariant(a: u8, b: i64) -> i64 {
    let mut s: i64 = 0
    for i in a..=255 invariant i != 3 && s < 200 { s = s + 1 }
    for j in 5..=b % 9 invariant j < 8 && s >= 0 {
        if j == 6 { continue }
        s = s + j
    }
    return s
}
pub fn pick(n: i64) -> i64 {
    match n {
        1 => { return 10 },
        -1 => { return 30 },
        _ => { return 20 },
    }
}
pub fn pick_bool(b: bool) -> i64 {
    match b {
        true => { return 1 },
        false => { return 2 },
    }
}
pub fn guarded(a: i64, b: i64) -> i64 contract {
    require b != 3
    ensure result != 4
} {
    return a / b + a % b
}
pub fn trap_only(a: i64, b: i64) -> i64 {
    let _ = guarded(a, b)
    return 1
}
pub fn hidden_param(a: i64) -> i64 contract {
    ensure result != a
} {
    let a: i64 = a / 2
    return a
}
pub fn fold_i32(a: i32) -> i32 {
    return a & ((7 + 2147483647) % 3)
}
pub fn fold_u8(a: u8) -> u8 {
    return a / (255 + 1)
}
pub fn fold_u32(a: u32) -> u32 {
    return a + (4294967295 + 1) / 2
}
pub fn asserted(a: i32) -> i32 {
    assert(a != 5)
    return -a
}
pub fn fact(n: i64) -> i64 {
    if n <= 1 || n > 30 { return 1 }
    return n * fact(n - 1)
}
pub fn many_locals(a: i64, b: i64) -> i64 {
""" + "".join(f"    let v{i} = (a ^ {i * 5000}) & (b | {i})\n" for i in range(24)) + "    return " + " ^ ".join(f"v{i}" for i in range(24)) + """
}
pub fn eight(a: i64, b: u8, c: i32, d: u32, e: u64, f: bool, g: i64, h: u8) -> i64 {
    if f { return pick(a) ^ i64.from_u8(b) ^ i64.from_i32(c) ^ i64.from_u32(d) }
    return i64.from_u64(e) ^ g ^ i64.from_u8(h) ^ for_sum(pick(g))
}
"""

# Every checked and wrapping operation on every type, with known answers.
ARITH = {"add": ("+", int.__add__), "sub": ("-", int.__sub__), "mul": ("*", int.__mul__)}
FIXED += "".join(
    f"pub fn chk_{op}_{t}(a: {t}, b: {t}) -> {t} {{ return a {sym} b }}\n"
    f"pub fn wrap_{op}_{t}(a: {t}, b: {t}) -> {t} {{ return {t}.wrapping_{op}(a, b) }}\n"
    for t in INTS for op, (sym, _) in ARITH.items())


def arith_answer(name, args):
    kind, op, ty = name.split("_")
    bits, signed = TYPES[ty]
    lo = -(2 ** (bits - 1)) if signed else 0
    v = ARITH[op][1](*args)
    if kind == "chk" and not lo <= v < lo + 2**bits:
        return "trap"
    v = (v - lo) % 2**bits + lo
    return str(v - 2**64 if v >= 2**63 else v)


class Gen:
    def __init__(self, rng):
        self.rng = rng
        self.fns = []
        self.n = 0

    def lit(self, ty):
        r = self.rng
        if ty == "bool":
            return r.choice(["true", "false"])
        bits, signed = TYPES[ty]
        top = 2 ** (bits - signed) - 1
        v = r.choice([0, 1, 2, 3, 7, bits - 1, 100, 4095, 4096, 65535])
        if r.random() < 0.1:
            v = r.choice([top, top - 1, r.randint(0, top)])
        return str(min(v, top))

    def expr(self, ty, env, depth, typed=True):
        """`typed` is false where the context gives a literal no type."""
        r = self.rng
        names = [n for n, t in env if t == ty]
        if depth <= 0 or r.random() < 0.15:
            if names and (not typed or r.random() < 0.7):
                return r.choice(names)
            if typed or ty == "i64":
                return self.lit(ty)
            return f"{ty}.from_i64({self.lit('u8')})" if ty != "bool" else "(1 == 1)"
        d = depth - 1
        k = r.random()
        if ty == "bool":
            if k < 0.6:
                t = r.choice(INTS)
                return f"({self.expr(t, env, d, False)} {r.choice(['==', '!=', '<', '<=', '>', '>='])} {self.expr(t, env, d)})"
            if k < 0.9:
                return f"({self.expr('bool', env, d)} {r.choice(['&&', '||'])} {self.expr('bool', env, d)})"
            return f"!{self.expr('bool', env, d)}"
        if k < 0.55:
            op = r.choice(["+", "-", "+", "-", "*", "/", "%", "&", "|", "^", "&", "^"])
            if op in "+-*" and r.random() < (0.3 if TYPES[ty][1] else 0.8):
                return f"{ty}.wrapping_{ {'+': 'add', '-': 'sub', '*': 'mul'}[op]}({self.expr(ty, env, d)}, {self.expr(ty, env, d)})"
            # Mostly small right-hand sides: a program that always traps compares nothing.
            if op in "*/%" and r.random() < 0.85:
                return f"({self.expr(ty, env, d, typed)} {op} {r.choice([1, 2, 3, 7, 10, 64])})"
            return f"({self.expr(ty, env, d, typed)} {op} {self.expr(ty, env, d)})"
        if k < 0.65:
            amt = str(r.randrange(TYPES[ty][0])) if r.random() < 0.9 else self.expr(ty, env, 0)
            return f"({self.expr(ty, env, d, typed)} {r.choice(['<<', '>>'])} {amt})"
        if k < 0.78:
            src = r.choice([t for t in INTS if t != ty])
            return f"{ty}.from_{src}({self.expr(src, env, d, False)})"
        if k < 0.84 and TYPES[ty][1]:
            return f"(-{self.expr(ty, env, d, typed)})"
        if k < 0.92 and typed:
            return f"if {self.expr('bool', env, d)} {{ {self.expr(ty, env, d)} }} else {{ {self.expr(ty, env, d)} }}"
        callees = [f for f in self.fns if f[2] == ty]
        if callees:
            name, params, _ = r.choice(callees)
            return f"{name}({', '.join(self.expr(t, env, min(d, 1)) for t in params)})"
        return self.expr(ty, env, d, typed)

    def block(self, env, muts, depth, loop, ind):
        r = self.rng
        out = []
        env = list(env)
        muts = list(muts)
        pad = "    " * ind
        for _ in range(r.randint(1, 3)):
            k = r.random()
            if k < 0.35:
                ty = r.choice(list(TYPES))
                self.n += 1
                name = f"v{self.n}"
                mut = r.random() < 0.6
                out.append(f"{pad}let {'mut ' if mut else ''}{name}: {ty} = {self.expr(ty, env, 3)}")
                env.append((name, ty))
                if mut:
                    muts.append((name, ty))
            elif k < 0.65 and muts:
                name, ty = r.choice(muts)
                out.append(f"{pad}{name} = {self.expr(ty, env, 3)}")
            elif k < 0.8 and depth > 0:
                out.append(f"{pad}if {self.expr('bool', env, 2)} {{")
                out += self.block(env, muts, depth - 1, loop, ind + 1)
                if r.random() < 0.5:
                    out.append(f"{pad}}} else {{")
                    out += self.block(env, muts, depth - 1, loop, ind + 1)
                out.append(f"{pad}}}")
            elif k < 0.88 and depth > 0:
                self.n += 1
                i = f"i{self.n}"
                dots = r.choice(["..", "..="])
                out.append(f"{pad}for {i} in {r.randint(0, 3)}{dots}{r.randint(0, 6)} {{")
                out += self.block(env + [(i, "i64")], muts, depth - 1, True, ind + 1)
                out.append(f"{pad}}}")
            elif k < 0.95 and depth > 0:
                out.append(f"{pad}match {self.expr('i64', env, 1, False)} {{")
                for p in r.sample([0, 1, 2, 7, 100], 2) + ["_"]:
                    out.append(f"{pad}    {p} => {{")
                    out += self.block(env, muts, 0, loop, ind + 2)
                    out.append(f"{pad}    }},")
                out.append(f"{pad}}}")
            elif loop:
                out.append(f"{pad}if {self.expr('bool', env, 1)} {{ {r.choice(['break', 'continue'])} }}")
        return out or [f"{pad}assert(true)"]

    def function(self):
        r = self.rng
        params = [r.choice(list(TYPES)) for _ in range(r.randint(1, 4))]
        ret = r.choice(list(TYPES))
        name = f"f{len(self.fns)}"
        env = [(f"p{i}", t) for i, t in enumerate(params)]
        self.n += 1
        acc = f"r{self.n}"
        body = [f"    let mut {acc}: {ret} = {self.expr(ret, env, 2)}"]
        env.append((acc, ret))
        body += self.block(env, [(acc, ret)], 2, False, 1)
        body.append(f"    return {self.expr(ret, env, 3)}")
        self.fns.append((name, params, ret))
        sig = ", ".join(f"p{i}: {t}" for i, t in enumerate(params))
        return f"pub fn {name}({sig}) -> {ret} {{\n" + "\n".join(body) + "\n}\n"


def edge(ty, rng):
    if ty == "bool":
        return rng.randint(0, 1)
    bits, signed = TYPES[ty]
    lo, hi = (-(2 ** (bits - 1)), 2 ** (bits - 1) - 1) if signed else (0, 2**bits - 1)
    v = rng.choice([0, 1, 2, 3, 5, 7, 8, 31, 32, 63, 64, 100, 255, -1, -2, rng.randint(-1000, 1000), rng.randint(-1000, 1000)])
    if rng.random() < 0.2:
        v = rng.choice([lo, lo + 1, hi, hi - 1, rng.randint(lo, hi)])
    return max(lo, min(hi, v))


def c_lit(ty, v):
    if ty == "i64":
        return f"(int64_t){v % 2**64}ULL"
    return f"({CTYPE[ty]}){v % 2**64}ULL"


# A trap kills the child; the parent records it and carries on after that case.
HOST = """#include <signal.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <sys/mman.h>
#include <sys/wait.h>
#include <unistd.h>
%(decls)s
typedef struct { int64_t v; int done; } Res;
/* Exit instead of crashing: a crash report per trap would take most of the run time. */
static void on_trap(int sig) { _exit(100 + sig); }
int main(void) {
    enum { N = %(n)d };
    Res *res = mmap(NULL, sizeof(Res) * N, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_ANON, -1, 0);
    volatile int *pos = mmap(NULL, sizeof(int), PROT_READ | PROT_WRITE, MAP_SHARED | MAP_ANON, -1, 0);
    while (*pos < N) {
        pid_t pid = fork();
        if (pid == 0) {
            (void)!freopen("/dev/null", "w", stderr);
            alarm(20);
            signal(SIGTRAP, on_trap);
            signal(SIGILL, on_trap);
            while (*pos < N) {
                int i = *pos;
                switch (i) {
%(cases)s
                }
                res[i].done = 1;
                *pos = i + 1;
            }
            _exit(0);
        }
        int st;
        waitpid(pid, &st, 0);
        if (WIFSIGNALED(st) && WTERMSIG(st) == 14) { fprintf(stderr, "case %%d timed out\\n", *pos); return 1; }
        if (!(WIFEXITED(st) && WEXITSTATUS(st) == 0)) { *pos = *pos + 1; }
    }
    for (int i = 0; i < N; i++) {
        if (res[i].done) { printf("%%lld\\n", (long long)res[i].v); } else { puts("trap"); }
    }
    return 0;
}
"""

WASM = """const fs = require("fs");
const cases = JSON.parse(fs.readFileSync(process.argv[3]));
WebAssembly.instantiate(fs.readFileSync(process.argv[2])).then(({ instance }) => {
  for (const [name, args, ptys, ret] of cases) {
    let out;
    try {
      const wide = (t) => t === "i64" || t === "u64";
      const r = instance.exports[name](...args.map((a, i) => (wide(ptys[i]) ? BigInt(a) : Number(a) | 0)));
      if (wide(ret)) out = BigInt.asIntN(64, r).toString();
      else out = (ret === "u32" ? r >>> 0 : r).toString();
    } catch (e) {
      if (!(e instanceof WebAssembly.RuntimeError)) throw e;
      out = "trap";
    }
    console.log(out);
  }
}).catch((e) => { console.error(e); process.exit(1); });
"""


def run(cmd):
    p = subprocess.run([str(c) for c in cmd], capture_output=True, text=True, cwd=ROOT)
    if p.returncode != 0:
        sys.exit(f"command failed ({p.returncode}): {' '.join(map(str, cmd))}\n{p.stdout[-2000:]}{p.stderr[-3000:]}")
    return p


def host(cc, work, tag, prefix, sigs, cases, link):
    decls = "\n".join(f"extern {CTYPE[r]} {prefix}{n}({', '.join(CTYPE[t] for t in ps)});" for n, ps, r in sigs)
    body = "\n".join(
        f"                case {i}: res[i].v = (int64_t){prefix}{n}({', '.join(c_lit(t, a) for t, a in zip(ps, args))}); break;"
        for i, (n, args, ps, _) in enumerate(cases)
    )
    src = work / f"host_{tag}.c"
    src.write_text(HOST % {"decls": decls, "n": len(cases), "cases": body})
    exe = work / f"host_{tag}"
    # -O0 for this harness only: one huge switch takes the optimizer most of a minute.
    run([cc, "-std=gnu11", "-O0", src, *link, "-pthread", "-o", exe])
    return run([exe]).stdout.split()


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--faroc", default="build/faroc")
    ap.add_argument("--cc", default="cc")
    ap.add_argument("--work", default="build/diff_backends")
    ap.add_argument("--seed", type=int, default=1)
    ap.add_argument("--functions", type=int, default=120)
    ap.add_argument("--calls", type=int, default=25)
    a = ap.parse_args()

    rng = random.Random(a.seed)
    gen = Gen(rng)
    work = ROOT / a.work
    work.mkdir(parents=True, exist_ok=True)
    src = work / "gen.faro"
    src.write_text(FIXED + "".join(gen.function() for _ in range(a.functions)))
    i64 = "i64"
    sigs = [("for_sum", [i64], i64), ("for_incl_u8", ["u8"], i64), ("for_invariant", [i64, "u8"], i64), ("pick", [i64], i64), ("pick_bool", ["bool"], i64),
            ("guarded", [i64, i64], i64), ("trap_only", [i64, i64], i64), ("hidden_param", [i64], i64), ("fold_i32", ["i32"], "i32"), ("fold_u8", ["u8"], "u8"), ("fold_u32", ["u32"], "u32"), ("asserted", ["i32"], "i32"), ("fact", [i64], i64), ("many_locals", [i64, i64], i64),
            ("eight", [i64, "u8", "i32", "u32", "u64", "bool", i64, "u8"], i64)] + gen.fns
    sigs += [(f"{kind}_{op}_{t}", [t, t], t) for kind in ("chk", "wrap") for op in ARITH for t in INTS]
    cases = [(n, [edge(t, rng) for t in ps], ps, r) for n, ps, r in sigs for _ in range(a.calls)]

    results = {}
    run([a.faroc, "build", "--emit=lib", "--prefix", "c", "-o", work / "libc11.a", src])
    results["c11"] = host(a.cc, work, "c11", "c_", sigs, cases, [work / "libc11.a"])
    if platform.system() == "Darwin" and platform.machine() == "arm64":
        p = run([a.faroc, "build", "--emit=arm64-obj", "-o", work / "gen.o", src])
        if p.stderr:
            sys.exit(f"arm64 left functions out:\n{p.stderr}")
        results["arm64"] = host(a.cc, work, "arm64", "", sigs, cases, [work / "gen.o"])
    else:
        print("skipping arm64 (requires an arm64 Mac)")
    if shutil.which("node"):
        p = run([a.faroc, "build", "--emit=wasm", "-o", work / "gen.wasm", src])
        if p.stderr:
            sys.exit(f"wasm left functions out:\n{p.stderr}")
        (work / "cases.json").write_text(json.dumps([(n, [str(v) for v in args], ps, r) for n, args, ps, r in cases]))
        (work / "run.js").write_text(WASM)
        results["wasm"] = run(["node", work / "run.js", work / "gen.wasm", work / "cases.json"]).stdout.split()
    else:
        print("skipping wasm (requires node)")

    bad = 0
    for i, (n, args, _, _) in enumerate(cases):
        got = {b: r[i] for b, r in results.items()}
        if n.startswith(("chk_", "wrap_")):
            got["expected"] = arith_answer(n, args)
        if len(set(got.values())) != 1:
            bad += 1
            if bad <= 10:
                print(f"MISMATCH {n}({', '.join(map(str, args))}): {got}")
    traps = results["c11"].count("trap")
    print(f"diff-backends: seed {a.seed}, {len(cases)} calls, {traps} traps, {bad} mismatches across {', '.join(results)}")
    if len(results) < 2:
        print("nothing to compare against on this machine")
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()

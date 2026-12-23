#!/usr/bin/env python3
"""Soundness test for `faroc verify`: a proved contract must hold on every call that is run.

Generates functions with loops, invariants and guessed `ensure` clauses, about half of them
wrong, and builds them three ways: without contracts, with them, and with the proved checks
left out. A call that returns without contracts but traps with them breaks a contract, so
the functions behind it must not all be proved. Leaving proved checks out must change nothing.
"""
import argparse
import random
import re
import shutil
import subprocess
import sys

from diff_backends import ROOT, TYPES, Gen, edge, host, run

OPS = {"==": lambda a, b: a == b, "!=": lambda a, b: a != b, "<": lambda a, b: a < b,
       "<=": lambda a, b: a <= b, ">": lambda a, b: a > b, ">=": lambda a, b: a >= b}


class ContractGen(Gen):
    """Lines that start with a tab belong to a contract."""

    def expr(self, ty, env, depth, typed=True):
        r = self.rng
        names = [n for n, t in env if t == ty]
        if depth <= 0 or r.random() < 0.3:
            if names and r.random() < 0.75:
                return r.choice(names)
            return self.lit(ty) if typed or ty in ("i64", "bool") else f"{ty}.from_i64({self.lit('u8')})"
        d = depth - 1
        k = r.random()
        if ty == "bool":
            if k < 0.7:
                t = r.choice(["i64", "i64", "u8", "i32", "u64", "u32"])
                return f"({self.expr(t, env, d, False)} {r.choice(list(OPS))} {self.expr(t, env, d)})"
            if k < 0.9:
                return f"({self.expr('bool', env, d)} {r.choice(['&&', '||'])} {self.expr('bool', env, d)})"
            return f"!{self.expr('bool', env, d)}"
        if k < 0.5:
            if r.random() < (0.2 if TYPES[ty][1] else 0.6):
                return f"{ty}.wrapping_{r.choice(['add', 'sub'])}({self.expr(ty, env, d)}, {self.expr(ty, env, d)})"
            return f"({self.expr(ty, env, d, typed)} {r.choice('+-')} {self.expr(ty, env, d)})"
        if k < 0.66:
            return f"({self.expr(ty, env, d, typed)} {r.choice('*/%')} {r.choice([1, 2, 3, 7, 10])})"
        if k < 0.76:
            src = r.choice([t for t in ("i64", "u8", "i32", "u32", "u64") if t != ty])
            return f"{ty}.from_{src}({self.expr(src, env, d, False)})"
        if k < 0.8 and TYPES[ty][1]:
            return f"(-{self.expr(ty, env, d, typed)})"
        if k < 0.9 and typed:
            return f"if {self.expr('bool', env, d)} {{ {self.expr(ty, env, d)} }} else {{ {self.expr(ty, env, d)} }}"
        callees = [f for f in self.fns if f[2] == ty]
        if callees:
            name, params, _ = r.choice(callees)
            return f"{name}({', '.join(self.expr(t, env, min(d, 1)) for t in params)})"
        return self.expr(ty, env, d, typed)

    def block(self, env, muts, depth, loop, ind):
        r = self.rng
        out, env, muts, pad = [], list(env), list(muts), "    " * ind
        for _ in range(r.randint(1, 3)):
            k = r.random()
            self.n += 1
            if k < 0.25:
                ty = r.choice(["i64", "i64", "u8", "i32", "bool", "u64"])
                # Sometimes hides an outer variable.
                hide = [n for n, _ in env if n[0] != "i"]
                name = r.choice(hide) if hide and r.random() < 0.15 else f"v{self.n}"
                if ind == 1 and name in hide:
                    ty = dict(env)[name]  # `return acc` follows in this scope
                out.append(f"{pad}let mut {name}: {ty} = {self.expr(ty, env, 2)}")
                env = [e for e in env if e[0] != name] + [(name, ty)]
                muts = [e for e in muts if e[0] != name] + [(name, ty)]
            elif k < 0.55:
                name, ty = r.choice(muts)
                out.append(f"{pad}{name} = {self.expr(ty, env, 2)}")
            elif k < 0.75 and depth > 0:
                out.append(f"{pad}if {self.expr('bool', env, 2)} {{")
                out += self.block(env, muts, depth - 1, loop, ind + 1)
                if r.random() < 0.6:
                    out.append(f"{pad}}} else {{")
                    out += self.block(env, muts, depth - 1, loop, ind + 1)
                out.append(f"{pad}}}")
            elif k < 0.8:
                out += [f"{pad}unsafe {{", *self.block(env, muts, 0, loop, ind + 1), f"{pad}}}"]
            elif k < 0.84 and self.ret:
                out.append(f"{pad}if {self.expr('bool', env, 1)} {{ return {self.expr(self.ret, env, 1)} }}")
            elif k < 0.89 and depth > 0:
                i, lo, hi, dots = f"i{self.n}", r.randint(0, 2), r.randint(0, 4), r.choice(["..", "..", "..="])
                out.append(f"{pad}for {i} in {lo}{dots}{hi}")
                if dots == "..":
                    out.append(f"\t invariant {i} >= {lo} && {i} <= {max(lo, hi) - r.choice([0, 0, 0, 1])}")
                    for name, ty in r.sample(muts, min(len(muts), r.randint(0, 2))):
                        if ty != "bool":
                            out.append(f"\t invariant {name} {r.choice(['>=', '<=', '!=', '<', '>'])} {r.choice([0, 0, 1, 100] + [i] * (ty == 'i64'))}")
                out.append(f"{pad}{{")
                out += self.block(env + [(f"i{self.n}", "i64")], muts, depth - 1, "for", ind + 1)
                out.append(f"{pad}}}")
            elif k < 0.96 and depth > 0:
                i, top = f"i{self.n}", r.randint(0, 5)
                out += [f"{pad}let mut {i}: i64 = 0", f"{pad}while {i} < {top}", f"\t invariant {i} >= 0 && {i} <= {top}"]
                for name, ty in r.sample(muts, min(len(muts), r.randint(0, 2))):
                    if ty != "bool":
                        out.append(f"\t invariant {name} {r.choice(['>=', '<=', '!=', '<', '>'])} {r.choice([0, 0, 1, 100])}")
                out += [f"\t decreases {top} - {i}", f"{pad}{{"]
                out += self.block(env + [(i, "i64")], muts, depth - 1, "while", ind + 1)
                out += [f"{pad}    {i} = {i} + 1", f"{pad}}}"]
            elif loop:
                out.append(f"{pad}if {self.expr('bool', env, 1)} {{ {'break' if loop == 'while' else r.choice(['break', 'continue'])} }}")
        return out or [f"{pad}assert(true)"]

    def function(self):
        r = self.rng
        params = [r.choice(["i64", "i64", "u8", "i32", "bool", "u64"]) for _ in range(r.randint(1, 3))]
        self.ret = ret = r.choice(["i64", "i64", "i64", "u8", "i32", "u64"])
        name = f"f{len(self.fns)}"
        env = [(f"p{i}", t) for i, t in enumerate(params)]
        body = [f"    let mut acc: {ret} = {self.expr(ret, env, 1)}"]
        body += self.block(env + [("acc", ret)], [("acc", ret)], 2, False, 1)
        body.append(f"    return {r.choice(['acc', 'acc', self.expr(ret, env + [('acc', ret)], 2)])}")
        self.fns.append((name, params, ret))
        sig = ", ".join(f"p{i}: {t}" for i, t in enumerate(params))
        return [f"pub fn {name}({sig}) -> {ret}", f"\tENSURE {name}", "{", *body, "}"]


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--faroc", default="build/faroc")
    ap.add_argument("--cc", default="cc")
    ap.add_argument("--work", default="build/verify_sound")
    ap.add_argument("--seed", type=int, default=1)
    ap.add_argument("--functions", type=int, default=60)
    ap.add_argument("--calls", type=int, default=40)
    a = ap.parse_args()
    if not shutil.which("z3"):
        print("z3 not found; skipping verify-sound")
        return

    rng = random.Random(a.seed)
    gen = ContractGen(rng)
    work = ROOT / a.work / str(a.seed)
    work.mkdir(parents=True, exist_ok=True)
    fns = [gen.function() for _ in range(a.functions)]
    cases = [(n, [edge(t, rng) for t in ps], ps, r) for n, ps, r in gen.fns for _ in range(a.calls)]

    def build(tag, lines, *flags):
        src = work / f"{tag}.faro"
        src.write_text("\n".join(lines) + "\npub fn main() {}\n")
        run([a.faroc, "emit-c", *flags, "-o", work / f"{tag}.c", src])
        obj = work / f"{tag}.o"
        run([a.cc, "-std=c11", "-Wall", "-Wextra", "-Werror", "-O1", "-Dmain=faro_main", "-Iruntime", "-c", work / f"{tag}.c", "-o", obj])
        return host(a.cc, work, tag, "faro_fn_", gen.fns, cases, [obj, "runtime/faro_rt.c", "-Iruntime"])

    plain = build("plain", [ln for f in fns for ln in f if not ln.startswith("\t")])

    # Guess from what the calls returned: some clauses fit every sample and some do not.
    ensures = {}
    for n, ps, ret in gen.fns:
        seen = [(args, int(v)) for (m, args, _, _), v in zip(cases, plain) if m == n and v != "trap"]
        seen = [(args, v % 2**64 if ret == "u64" else v) for args, v in seen]
        same = [i for i, t in enumerate(ps) if t == ret]
        want = rng.random() < 0.6
        for _ in range(30):
            op = rng.choice(list(OPS))
            if same and rng.random() < 0.4:
                i = rng.choice(same)
                text, good = f"result {op} p{i}", [OPS[op](v, args[i]) for args, v in seen]
            else:
                k = rng.choice([v for _, v in seen] or [0]) + rng.choice([0, 0, 1, -1])
                k = max(-(2**63) + 1 if TYPES[ret][1] else 0, min(k, 2 ** (TYPES[ret][0] - TYPES[ret][1]) - 1))
                text, good = f"result {op} {k}", [OPS[op](v, k) for _, v in seen]
            if all(good) == want:
                break
        ensures[n] = text
    full = [f"contract {{ ensure {ensures[ln.split()[1]]} }}" if ln.startswith("\tENSURE") else ln for f in fns for ln in f]

    checked = build("checked", full)
    elided = build("elided", full, "--verify-elide")
    # Exits 1 when a contract is refuted, which is expected here.
    report = subprocess.run([a.faroc, "verify", str(work / "checked.faro")], capture_output=True, text=True, cwd=ROOT).stdout
    status = dict(re.findall(r"verify (\w+) \.\.\. (\w+)", report))
    calls = {f[0].split()[2].split("(")[0]: set(re.findall(r"\b(f\d+)\(", "\n".join(f[1:]))) for f in fns}

    def behind(n, seen):
        if n not in seen:
            seen.add(n)
            for m in calls[n]:
                behind(m, seen)
        return seen

    bad = broken = 0
    for (n, args, _, _), p, c, e in zip(cases, plain, checked, elided):
        why = None
        if p != "trap" and c == "trap":
            broken += 1
            if all(status[m] == "PROVED" for m in behind(n, set())):
                why = "proved, but the call breaks a contract"
        if c != e:
            why = f"result {c} became {e} without the proved checks"
        if why:
            bad += 1
            if bad <= 10:
                print(f"UNSOUND {n}({', '.join(map(str, args))}): {why}")
    count = {s: list(status.values()).count(s) for s in ("PROVED", "FAILED", "SKIPPED")}
    print(f"verify-sound: seed {a.seed}, {count['PROVED']} proved, {count['FAILED']} failed, {count['SKIPPED']} skipped; "
          f"{len(cases)} calls, {broken} broke a contract, {bad} unsound")
    if len(status) != len(gen.fns) or count["PROVED"] == 0:
        sys.exit("verify-sound: the verifier did not judge every function")
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()

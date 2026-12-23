#!/usr/bin/env python3
"""A program large enough to be compiled in parts: it runs, shares its statics and closures between the parts,
compiles one part again after a change in one function, and names the source line of a failed check."""
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
FAROC = Path(sys.argv[1]).resolve()
WORK = ROOT / "build" / "parts"
OBJS = WORK / ".faro-cache" / "obj"
N = 1500


def program(odd=1):
    fns = "".join(
        f"""fn f{i}(n: i64) -> i64 uses [Alloc, Global] {{
    let _ = calls.fetch_add(1, Ordering.Relaxed)
    let mut v: Vec<i64> = [n, n + {odd if i == N // 2 else 1}]
    let add = |a: i64, b: i64| a + b
    v.push(add(v[0], v[1]))
    return v[2] % 1000
}}
""" for i in range(N))
    calls = "".join(f"    t = t + f{i}(t)\n" for i in range(N))
    return ("static calls: Atomic<i64> = Atomic.new(0)\n" + fns
            + "fn greeter(name: String) -> fn(i64) -> String uses [Alloc] {\n"
            + "    return |n: i64| String.concat(name.as_str(), n.to_string().as_str())\n}\n"
            + "pub fn main() uses [Alloc, Global, Io] {\n    let mut t: i64 = 0\n" + calls
            + "    println(t.to_string().as_str())\n    println(calls.load(Ordering.Relaxed).to_string().as_str())\n"
            + "    let g = greeter(\"n\".to_string())\n    println(g(7).as_str())\n"
            + "    assert(calls.load(Ordering.Relaxed) < 1)\n}\n")


def expected(odd):
    t = 0
    for i in range(N):
        t += (2 * t + (odd if i == N // 2 else 1)) % 1000
    return f"{t}\n{N}\nn7\n"


def build(src):
    (WORK / "big.faro").write_text(src)
    subprocess.run([FAROC, "build", "--rt", ROOT / "runtime", "-o", "big", "big.faro"], cwd=WORK, check=True)
    p = subprocess.run([WORK / "big"], capture_output=True, text=True)
    return p, {f.name for f in OBJS.glob("*.o")}


WORK.mkdir(parents=True, exist_ok=True)
for f in OBJS.glob("*"):
    f.unlink()
first, objs = build(program())
line = program().split("\n").index("    assert(calls.load(Ordering.Relaxed) < 1)") + 1
assert first.stdout == expected(1), first
assert first.returncode == 101 and f"at big.faro:{line}" in first.stderr, first
assert len(objs) > 3, f"expected several parts, found {len(objs)} objects"
second, more = build(program(odd=5))
assert second.stdout == expected(5), second
assert len(more - objs) == 1, f"one changed function compiled {len(more - objs)} parts again"
print(f"build parts: ok, {len(objs)} objects, 1 compiled again")

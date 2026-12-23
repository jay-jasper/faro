#!/usr/bin/env python3
"""Compare the speed of programs built by two faroc versions, and of the compilers themselves.

Runs of the versions alternate, and each figure is the least CPU time of all rounds, so other
load on the machine changes the result little. Prints Markdown.

With --base the old version is that of a git revision, and the run fails if a workload became
slower. It then counts instructions where the system can (macOS), which other load does not change.
"""
import argparse
import io
import os
from pathlib import Path
import re
import resource
import subprocess
import sys
import tarfile

MAIN = "pub fn main() uses [Alloc, Io] {\n    Io.print(run().to_string().as_str())\n}\n"
WORKLOADS = {
    "integer loop (100M steps)": """fn run() -> i64 {
    let mut a: i64 = 1
    let mut i: i64 = 0
    while i < 100000000 {
        a = (a * 31 + i) % 1000003
        i = i + 1
    }
    return a
}
""",
    "recursion (fib 38)": """fn fib(n: i64) -> i64 {
    if n < 2 { return n }
    return fib(n - 1) + fib(n - 2)
}
fn run() -> i64 { return fib(38) }
""",
    "sieve (5M, 4 rounds)": """fn run() -> i64 uses [Alloc] {
    let mut total: i64 = 0
    let mut round: i64 = 0
    while round < 4 {
        let mut s: Vec<bool> = Vec.new()
        let mut i: usize = 0
        while i < 5000000 { s.push(true); i = i + 1 }
        i = 2
        while i < 5000000 {
            if s[i] {
                total = total + 1
                let mut j = i + i
                while j < 5000000 { s[j] = false; j = j + i }
            }
            i = i + 1
        }
        round = round + 1
    }
    return total
}
""",
    "structs in a vector (40M reads)": """struct Item { name: String, weight: i64, tag: bool }
fn weigh(xs: Vec<Item>) -> i64 {
    let mut sum: i64 = 0
    let mut i: usize = 0
    while i < xs.len() {
        let x = xs[i]
        if x.tag { sum = sum + x.weight } else { sum = sum - i64.from_usize(x.name.len()) }
        i = i + 1
    }
    return sum
}
fn run() -> i64 uses [Alloc] {
    let mut xs: Vec<Item> = Vec.new()
    let mut i: i64 = 0
    while i < 1000 { xs.push(Item(name: i.to_string(), weight: i, tag: i % 3 == 0)); i = i + 1 }
    let mut total: i64 = 0
    i = 0
    while i < 40000 { total = total + weigh(xs); i = i + 1 }
    return total
}
""",
    "strings (3M short ones)": """fn run() -> i64 uses [Alloc] {
    let mut total: i64 = 0
    let mut i: i64 = 0
    while i < 3000000 {
        let mut sb = StringBuilder.new()
        sb.push_str("item-")
        sb.push_str(i.to_string().as_str())
        let s = sb.finish()
        if s.as_str().ends_with("7") { total = total + i64.from_usize(s.len()) }
        i = i + 1
    }
    return total
}
""",
    "small lists (3M of 4 numbers)": """fn four(i: i64) -> Vec<i64> uses [Alloc] {
    let mut v: Vec<i64> = Vec.new()
    v.push(i)
    v.push(i + 1)
    v.push(i + 2)
    v.push(i + 3)
    return v
}
fn run() -> i64 uses [Alloc] {
    let mut total: i64 = 0
    for i in 0..3000000 {
        let v = four(i)
        total = total + v[3] - v[1]
    }
    return total
}
""",
    "characters as texts (5M)": """fn run() -> i64 uses [Alloc] {
    let s = "abcdefghij"
    let mut total: i64 = 0
    for i in 0..5000000 {
        let at = usize.from_i64(i % 10)
        let c = s.slice(at, at + 1).to_string()
        if c.as_str() == "c" { total = total + 1 }
    }
    return total
}
""",
}


def cpu(cmd, cwd=None):
    before = resource.getrusage(resource.RUSAGE_CHILDREN)
    p = subprocess.run([str(c) for c in cmd], capture_output=True, text=True, cwd=cwd)
    after = resource.getrusage(resource.RUSAGE_CHILDREN)
    if p.returncode:
        sys.exit(f"failed: {' '.join(map(str, cmd))}\n{p.stderr[-800:]}")
    return after.ru_utime - before.ru_utime + after.ru_stime - before.ru_stime, p.stdout


def instructions(cmd):
    """The instructions that a program executes, in thousand millions, or None."""
    if sys.platform != "darwin":
        return None
    p = subprocess.run(["/usr/bin/time", "-l", *map(str, cmd)], capture_output=True, text=True)
    m = re.search(r"(\d+)  instructions retired", p.stderr)
    return int(m[1]) / 1e9 if m and p.returncode == 0 else None


def checkout(rev, work):
    """Builds the compiler of a git revision; returns it and its runtime."""
    root = Path(__file__).resolve().parent.parent
    tree = work.resolve() / "base"
    data = subprocess.run(["git", "archive", rev, "bootstrap", "runtime"], cwd=root, capture_output=True, check=True).stdout
    with tarfile.open(fileobj=io.BytesIO(data)) as tar:
        tar.extractall(tree, filter="data")
    faroc = tree / "faroc"
    subprocess.run([os.environ.get("CC", "cc"), "-std=c11", "-O2", f"-I{tree}/runtime", tree / "bootstrap/faroc.c",
                    tree / "runtime/faro_rt.c", "-pthread", "-o", faroc], check=True)
    return faroc, tree / "runtime"


def gate(a, old, old_rt):
    """Exits 1 if a workload takes more than --limit times what it took in the old version."""
    slow = []
    for n, (name, src) in enumerate(WORKLOADS.items()):
        f = a.work.resolve() / f"g{n}.faro"
        f.write_text(src + MAIN)
        bins = []
        for tag, faroc, rt in (("old", old, old_rt), ("new", a.new.resolve(), a.new_rt.resolve())):
            bins.append(a.work.resolve() / f"g{n}_{tag}")
            cpu([faroc, "build", "--rt", rt, "-o", bins[-1], f], cwd=a.work)
        counts, unit, limit = [instructions([b]) for b in bins], "G instructions", a.limit
        if None in counts:
            rounds = [[cpu([b])[0] for b in bins] for _ in range(a.rounds)]
            counts, unit, limit = [min(r[i] for r in rounds) for i in (0, 1)], "s", max(a.limit, 1.3)
        ratio = counts[1] / counts[0]
        print(f"{ratio:.2f}  {name}: {counts[0]:.3f} {unit} before, {counts[1]:.3f} now", flush=True)
        if ratio > limit:
            slow.append(name)
    if slow:
        sys.exit(f"perf: slower than before: {', '.join(slow)}")
    print("perf: ok")


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--base", help="git revision to compare with, in place of --old and --old-rt")
    ap.add_argument("--limit", default=1.05, type=float, help="for --base; times are allowed 1.3 at least")
    ap.add_argument("--old", type=Path)
    ap.add_argument("--old-rt", type=Path)
    ap.add_argument("--new", required=True, type=Path)
    ap.add_argument("--new-rt", required=True, type=Path)
    ap.add_argument("--work", default="build/perf", type=Path)
    ap.add_argument("--rounds", default=5, type=int)
    ap.add_argument("--sources", nargs="*", default=[], help="compiler sources that both versions translate to C")
    a = ap.parse_args()
    a.work.mkdir(parents=True, exist_ok=True)
    if a.base:
        gate(a, *checkout(a.base, a.work))
        return
    if not a.old or not a.old_rt:
        ap.error("give --base, or --old and --old-rt")
    old, new = a.old.resolve(), a.new.resolve()
    variants = [("old", old, a.old_rt.resolve(), []), ("new", new, a.new_rt.resolve(), []),
                ("new --release", new, a.new_rt.resolve(), ["--release"])]

    if a.sources:
        best = [float("inf")] * 2
        for _ in range(a.rounds):
            for i, faroc in enumerate((old, new)):
                best[i] = min(best[i], cpu([faroc, "emit-c", "-o", a.work / f"self{i}.c", *a.sources])[0])
        print(f"Translating {len(a.sources)} compiler sources to C: {best[0]:.2f} s old, {best[1]:.2f} s new\n", flush=True)

    print("| Workload | " + " | ".join(v[0] for v in variants) + " | new / old |")
    print("| --- |" + " ---: |" * (len(variants) + 1))
    for n, (name, src) in enumerate(WORKLOADS.items()):
        f = a.work.resolve() / f"w{n}.faro"
        f.write_text(src + MAIN)
        bins = []
        for i, (_, faroc, rt, flags) in enumerate(variants):
            out = a.work.resolve() / f"w{n}_{i}"
            cpu([faroc, "build", *flags, "--rt", rt, "-o", out, f], cwd=a.work)
            bins.append(out)
        best = [float("inf")] * len(bins)
        outputs = set()
        for _ in range(a.rounds):
            for i, b in enumerate(bins):
                t, text = cpu([b])
                best[i] = min(best[i], t)
                outputs.add(text)
        if len(outputs) != 1:
            sys.exit(f"{name}: the versions print different results: {outputs}")
        print(f"| {name} | " + " | ".join(f"{t:.3f} s" for t in best) + f" | {best[1] / best[0]:.2f} |", flush=True)


if __name__ == "__main__":
    main()

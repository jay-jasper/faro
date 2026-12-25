#!/usr/bin/env python3
"""Random programs on lists, maps and text, through C and through WASI: both have to print the same.

Values are copied, changed and nested all the time, which is what a backend that shares memory
between copies gets wrong. In most of them memory is collected all the time. usage: wasi_heap_test.py [seed] [programs] [compiler]
"""
import os
import random
import struct
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor

OUT = "build/wasi_heap"
HEAD = """struct Box {
    n: i64,
    xs: Vec<i64>,
    grid: Vec<Vec<i64>>,
    names: Map<i64, String>,
}

enum Part {
    None0,
    One(i64),
    Many(Vec<i64>),
    Deep(Box),
}

fn list_text(xs: Vec<i64>) -> String uses [Alloc] {
    let mut out = StringBuilder.new()
    for x in xs {
        out.push_str(x.to_string().as_str())
        out.push_str(" ")
    }
    return out.finish()
}

fn grid_text(g: Vec<Vec<i64>>) -> String uses [Alloc] {
    let mut parts: Vec<String> = Vec.new()
    for row in g {
        parts.push(list_text(row))
        parts.push("/".to_string())
    }
    return String.concat(parts)
}

fn names_text(m: Map<i64, String>) -> String uses [Alloc] {
    let mut out = m.len().to_string()
    for k in 0..12 {
        match m.get(k) {
            Some(v) => { out = String.concat([out.as_str(), " ", k.to_string().as_str(), "=", v.as_str()]) },
            None => {},
        }
    }
    for (k, v) in m { out = String.concat([out.as_str(), " ", k.to_string().as_str(), ":", v.as_str()]) }
    return String.concat([out.as_str(), " ", m.keys().len().to_string().as_str(), String.concat(m.values()).as_str()])
}

fn box_text(b: Box) -> String uses [Alloc] {
    return String.concat([b.n.to_string().as_str(), "|", list_text(b.xs).as_str(), "|", grid_text(b.grid).as_str(), "|", names_text(b.names).as_str()])
}

fn part_text(p: Part) -> String uses [Alloc] {
    match p {
        Part.None0 => return "none".to_string(),
        Part.One(n) => return n.to_string(),
        Part.Many(xs) => return list_text(xs),
        Part.Deep(b) => return box_text(b),
    }
}

fn same(xs: Vec<i64>) -> Vec<i64> {
    return xs
}

fn add(inout xs: Vec<i64>, v: i64) {
    xs.push(v)
    if xs.len() > 1 { xs[0] = xs[0] + 1 }
}

fn both(xs: Vec<i64>, inout ys: Vec<i64>) -> i64 {
    if ys.len() > 0 { ys[0] = 77 }
    return if xs.len() > 0 { xs[0] } else { -1 }
}

fn grown(b: Box) -> Box {
    let mut out = b
    out.xs.push(b.n)
    out.n = out.n + 1
    return out
}

fn each(xs: Vec<i64>, f: fn(i64) -> i64) -> Vec<i64> uses [Alloc] {
    let mut out: Vec<i64> = Vec.new()
    for x in xs { out.push(f(x)) }
    return out
}

fn using(b: Box, f: fn(Box, Vec<i64>) -> Box) -> Box {
    return f(b, b.xs)
}

fn later(inout xs: Vec<i64>, v: i64) -> Vec<i64> {
    defer { xs.push(v); xs[0] = v }
    return xs
}

fn at(xs: Vec<i64>, i: usize) -> i64 {
    return if i < xs.len() { xs[i] } else { -5 }
}

"""


class Gen:
    def __init__(self, seed):
        self.r = random.Random(seed)
        self.n = 0
        self.lines = []
        self.vars = {"list": ["l0", "l1"], "grid": ["g0"], "map": ["m0"], "box": ["b0"], "part": ["p0"]}
        self.count = 0

    def lit(self):
        return str(self.r.randint(-9, 99))

    def list_place(self):
        r = self.r
        k = r.randint(0, 3)
        if k < 2:
            return r.choice(self.vars["list"]), None
        if k == 2:
            return r.choice(self.vars["box"]) + ".xs", None
        g = self.grid_place()
        i = r.randint(0, 2)
        return f"{g}[{i}]", f"{g}.len() > {i}"

    def grid_place(self):
        r = self.r
        return r.choice(self.vars["grid"]) if r.random() < 0.6 else r.choice(self.vars["box"]) + ".grid"

    def map_place(self):
        r = self.r
        return r.choice(self.vars["map"]) if r.random() < 0.6 else r.choice(self.vars["box"]) + ".names"

    def list_value(self):
        r = self.r
        k = r.randint(0, 4)
        if k == 0:
            return "[" + ", ".join(self.lit() for _ in range(r.randint(1, 5))) + "]"
        if k == 1:
            return f"[{self.lit()}; {r.randint(1, 6)}]"
        name = r.choice(self.vars["list"] + [v + ".xs" for v in self.vars["box"]])
        return f"same({name})" if k == 2 else name

    def put(self, cond, stmt):
        self.lines.append(f"if {cond} {{ {stmt} }}" if cond else stmt)

    def fresh(self, kind):
        self.n += 1
        name = f"{kind[0]}{self.n + 10}"
        return name

    def step(self):
        r = self.r
        k = r.randint(0, 30)
        if k <= 2:
            p, c = self.list_place()
            self.put(c, f"{p}.push({self.lit()})")
        elif k == 3:
            p, c = self.list_place()
            i = r.randint(0, 3)
            c2 = f"{p}.len() > {i}"
            inner = f"if {c2} {{ {p}[{i}] = {self.lit()} }}"
            self.put(c, inner)
        elif k == 4:
            p, c = self.list_place()
            v = self.list_value()
            self.put(c, f"{p} = {v}")
        elif k == 5:
            name = self.fresh("list")
            self.lines.append(f"let mut {name} = {self.list_value()}")
            self.vars["list"].append(name)
        elif k == 6:
            g = self.grid_place()
            self.lines.append(f"{g}.push({self.list_value()})")
        elif k == 7:
            g, h = r.choice(self.vars["grid"]), self.grid_place()
            if g != h:
                self.lines.append(f"{g} = {h}")
        elif k == 8:
            m = self.map_place()
            key = r.randint(0, 11)
            self.lines.append(f'println({m}.insert({key}, "v{r.randint(0, 99)}".to_string()).to_string().as_str())')
        elif k == 9:
            m = self.map_place()
            self.lines.append(f"println({m}.remove({r.randint(0, 11)}).to_string().as_str())")
        elif k == 10:
            m, o = r.choice(self.vars["map"]), self.map_place()
            if m != o:
                self.lines.append(f"{m} = {o}")
        elif k == 11:
            name = self.fresh("box")
            v = r.choice(self.vars["box"])
            self.lines.append(f"let mut {name} = " + (f"grown({v})" if r.random() < 0.5 else v))
            self.vars["box"].append(name)
        elif k == 12:
            p, c = self.list_place()
            self.put(c, f"add(inout {p}, {self.lit()})")
        elif k == 13:
            a, b = r.sample(self.vars["list"], 2)
            self.lines.append(f"println(both({a}, inout {b}).to_string().as_str())")
        elif k == 14:
            p, c = self.list_place()
            self.put(c, f"match {p}.pop() {{ Some(v) => println(v.to_string().as_str()), None => println(\"empty\") }}")
        elif k == 15:
            g = r.choice(self.vars["grid"])
            self.lines.append(f"match {g}.pop() {{ Some(v) => {{ let mut w = v; w.push(1); println(list_text(w).as_str()); {g}.push(v) }}, None => {{}} }}")
        elif k == 16:
            name = self.fresh("part")
            what = r.choice([f"Part.One({self.lit()})", f"Part.Many({self.list_value()})", f"Part.Deep({r.choice(self.vars['box'])})", "Part.None0"])
            self.lines.append(f"let mut {name} = {what}")
            self.vars["part"].append(name)
        elif k == 17:
            p = r.choice(self.vars["part"])
            t = r.choice(self.vars["list"])
            self.lines.append(f"match {p} {{ Part.Many(v) => {{ {t} = v; {t}.push(3) }}, Part.Deep(b) => {{ let mut c = b; c.xs.push(4); println(box_text(c).as_str()) }}, _ => {{}} }}")
        elif k == 18:
            p = self.r.choice(self.vars["list"])
            self.lines.append(f"for v in {p} {{ if {p}.len() < 20 {{ {p}.push(v); {p}[0] = v + 1 }} }}")
        elif k == 19:
            g = r.choice(self.vars["grid"])
            self.lines.append(f"for inout row in {g} {{ row.push({self.lit()}); row[0] = row[0] * 2 }}")
        elif k == 20:
            p = self.r.choice(self.vars["list"])
            i = r.randint(0, 3)
            self.lines.append(f"if {p}.len() > {i} {{ println({p}.take_at({i}).to_string().as_str()); {p}.push({self.lit()}); {p}.swap(0, {p}.len() - 1) }}")
        elif k == 21:
            g = r.choice(self.vars["grid"])
            p = self.r.choice(self.vars["list"])
            self.lines.append(f"if {g}.len() > 0 {{ let part = {g}[0..{g}.len() - 1]; {g}[0] = {p}; for row in part {{ println(list_text(row).as_str()) }} }}")
        elif k == 22:
            b = r.choice(self.vars["box"])
            self.lines.append(f"{b} = Box(n: {b}.n + 1, xs: {self.list_value()}, grid: {self.grid_place()}, names: {self.map_place()})")
        elif k == 23:
            p = r.choice(self.vars["list"])
            q = r.choice(self.vars["list"])
            self.lines.append(f"{p} = if at({q}, 0) > 20 {{ {q} }} else {{ {self.list_value()} }}")
        elif k == 24:
            r.choice(self.vars["list"])
            self.lines.append(f"{r.choice(self.vars['list'] )}.clear()" if r.random() < 0.3 else f"{self.map_place()}.clear()" if r.random() < 0.3 else "println(\"-\")")
        elif k == 25:
            a, b = r.choice(self.vars["list"]), r.choice(self.vars["list"])
            self.lines.append(f"{a} = each({b}, |x: i64| {{ let mut ys = {a}; ys.push(x); return at(ys, 1) + i64.from_usize(ys.len()) + {self.lit()} }})")
        elif k == 26:
            b, m = r.choice(self.vars["box"]), self.map_place()
            self.lines.append(f"{b} = using({b}, |c: Box, ys: Vec<i64>| {{ let mut d = c; d.xs.push(at(ys, 0)); d.names = {m}; let _ = d.names.insert({r.randint(0, 11)}, \"c\".to_string()); return d }})")
        elif k == 27:
            a, b = r.sample(self.vars["list"], 2)
            self.lines.append(f"{a} = later(inout {b}, {self.lit()})")
        elif k == 28:
            a = r.choice(self.vars["list"])
            name = self.fresh("held")
            self.lines.append(f"let {name} = |x: i64| at({a}, 0) + x")
            self.lines.append(f"{a} = [{self.lit()}, {name}(1)]")
            self.lines.append(f"println({name}(2).to_string().as_str())")
        elif k == 29:
            m, p = self.map_place(), r.choice(self.vars["list"])
            self.lines.append(f"for (k, v) in {m} {{ if k % 2 == {r.randint(0, 1)} {{ let _ = {m}.remove(k) }} else {{ let _ = {m}.insert(k + {r.randint(0, 3)}, v); {p}.push(k) }} }}")
        else:
            bits = r.getrandbits(64) if r.random() < 0.5 else struct.unpack("<Q", struct.pack("<d", r.choice([1, -1]) * r.randint(0, 10**r.randint(1, 17)) / 10 ** r.randint(0, 9)))[0]
            v = struct.unpack("<d", struct.pack("<Q", bits))[0]
            if v == v and abs(v) != float("inf"):
                text = repr(v)
                self.lines.append(f"println(({text if '.' in text or 'e' in text else text + '.0'}).to_string().as_str())")
            v = struct.unpack("<f", struct.pack("<I", r.getrandbits(32)))[0]
            if v == v and abs(v) != float("inf"):
                name = self.fresh("small")
                self.lines.append(f"let {name}: f32 = {v!r}")
                self.lines.append(f"println({name}.to_string().as_str())")

    def show(self):
        out = []
        for name in self.vars["list"]:
            out.append(f"println(list_text({name}).as_str())")
        for name in self.vars["grid"]:
            out.append(f"println(grid_text({name}).as_str())")
        for name in self.vars["map"]:
            out.append(f"println(names_text({name}).as_str())")
        for name in self.vars["box"]:
            out.append(f"println(box_text({name}).as_str())")
        for name in self.vars["part"]:
            out.append(f"println(part_text({name}).as_str())")
        return out

    def program(self):
        for _ in range(60):
            self.step()
        start = [
            "let mut l0: Vec<i64> = [1, 2, 3]", "let mut l1: Vec<i64> = Vec.new()",
            "let mut g0: Vec<Vec<i64>> = [[4], [5, 6]]", "let mut m0: Map<i64, String> = Map.new()",
            "let mut b0 = Box(n: 1, xs: [7, 8], grid: g0, names: m0)", "let mut p0 = Part.Many(l0)",
        ]
        body = start + self.lines + self.show()
        return HEAD + "pub fn main() uses [Alloc, Io] {\n" + "".join("    " + s + "\n" for s in body) + "}\n"


def run(cmd, **env):
    p = subprocess.run(cmd, capture_output=True, text=True, errors="replace", timeout=60, env={**os.environ, **env})
    return p.returncode, p.stdout, p.stderr


def one(seed, faroc):
    base = f"{OUT}/p{seed}"
    with open(base + ".faro", "w") as f:
        f.write(Gen(seed).program())
    for cmd in ([faroc, "build", "--check-leaks", "-o", base, base + ".faro"], [faroc, "build", "--emit=wasi", "-o", base + ".wasm", base + ".faro"]):
        code, out, err = run(cmd)
        if code != 0:
            return f"{base}.faro: does not build: {(out + err).strip()[:400]}"
    c = run([base])
    w = run(["node", "--no-warnings", "tools/wasi_stress.mjs", base + ".wasm"], FARO_STRESS=str(seed % 4))
    if c[:2] == w[:2]:
        return ""
    a, b = c[1].split("\n"), w[1].split("\n")
    at = next((i for i, (x, y) in enumerate(zip(a, b)) if x != y), min(len(a), len(b)) - 1)
    return f"{base}.faro: exit {c[0]} and {w[0]}, line {at + 1} is {a[at]!r} through C and {b[at]!r} through WASI {w[2][:200]}"


def main():
    seed = int(sys.argv[1]) if len(sys.argv) > 1 else 1
    count = int(sys.argv[2]) if len(sys.argv) > 2 else 40
    faroc = sys.argv[3] if len(sys.argv) > 3 else "./build/faroc"
    os.makedirs(OUT, exist_ok=True)
    with ThreadPoolExecutor(max_workers=min(8, os.cpu_count() or 1)) as pool:
        bad = [m for m in pool.map(lambda s: one(s, faroc), range(seed, seed + count)) if m]
    for m in bad[:5]:
        print(m)
    print(f"wasi heap: {count} programs, {len(bad)} wrong")
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()

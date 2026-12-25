#!/usr/bin/env python3
"""Differential test: every backend must agree on every result and every trap.

Generates Faro functions, compiles them through C, to WebAssembly and to ARM64 and x86-64 objects,
and calls them with the same arguments. What crosses into C and JavaScript are numbers; structs,
enums and text stay between Faro functions. Wasm needs node, and x86-64 on an arm64 Mac needs
Rosetta; the last line names what ran.
"""
import argparse
import json
import os
import math
import platform
import random
import shutil
import struct
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
TYPES = {"i64": (64, True), "u64": (64, False), "i32": (32, True), "u32": (32, False), "u8": (8, False), "bool": (1, False),
         "i8": (8, True), "i16": (16, True), "u16": (16, False), "usize": (64, False), "isize": (64, True)}
CTYPE = {"i64": "int64_t", "u64": "uint64_t", "i32": "int32_t", "u32": "uint32_t", "u8": "uint8_t", "bool": "bool",
         "i8": "int8_t", "i16": "int16_t", "u16": "uint16_t", "usize": "size_t", "isize": "ptrdiff_t", "f64": "double", "f32": "float"}
INTS = [t for t in TYPES if t != "bool"]
FLOATS = ["f64", "f32"]
WIDE = ["i64", "u64", "usize", "isize"]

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
pub fn float_bits_roundtrip(x: f64, y: f32) -> u64 {
    let bx = x.to_bits()
    let by = y.to_bits()
    let x2 = f64.from_bits(bx ^ 0x8000000000000000)
    let y2 = f32.from_bits(by ^ 0x80000000)
    return x2.to_bits() ^ u64.from_u32(y2.to_bits())
}
"""

FIXED += """
struct P {
    x: i64,
    y: f64,
}
struct Line {
    from: P,
    name: static str,
    to: P,
}
enum Shape {
    Dot,
    Circle(f64),
    Rect(f64, f64),
    Named(str, P),
}
enum Color {
    Red,
    Green,
}
impl P {
    fn len2(self) -> f64 { return f64.from_i64(self.x) * f64.from_i64(self.x) + self.y * self.y }
    fn shift(inout self, by: i64) { self.x = self.x + by }
}
fn area(s: Shape) -> f64 {
    match s {
        Shape.Dot => { return 0.0 },
        Shape.Circle(r) => { return 3.14159 * r * r },
        Shape.Rect(w, h) => { return w * h },
        Shape.Named(n, p) => { return p.len2() + f64.from_usize(n.len()) },
    }
}
fn make_shape(n: i64) -> Shape {
    if n == 0 { return Shape.Dot }
    if n == 1 { return Shape.Circle(2.0) }
    if n == 2 { return Shape.Rect(1.5, 1e-3) }
    return Shape.Named("héllo", P(x: n, y: 0.1))
}
pub fn t_area(n: i64) -> f64 { return area(make_shape(n)) }
fn half(x: i64) -> Result<i64, str> {
    if x % 2 != 0 { return Err("odd") }
    return Ok(x / 2)
}
fn quarter(x: i64) -> Result<i64, str> contract {
    ensure x != 6 || is_fine(result)
} {
    let h = half(x)?
    return half(h)
}
fn is_fine(r: Result<i64, str>) -> bool {
    return match r {
        Ok(_) => true,
        Err(_) => false,
    }
}
fn sixth(x: i64) -> Result<i64, str> contract {
    ensure x != 7 || is_fine(result)
} {
    return Ok(half(x)? / 3)
}
pub fn t_quarter(x: i64) -> i64 {
    return match quarter(x) {
        Ok(v) => v,
        Err(e) => if e == "odd" { -1 } else { -2 },
    }
}
pub fn t_sixth(x: i64) -> bool { return is_fine(sixth(x)) }
fn choose<T>(c: bool, a: T, b: T) -> T {
    if c { return a }
    return b
}
pub fn t_generic(n: i64) -> i64 {
    let p = choose(n > 3, P(x: n, y: 1.0), P(x: 7, y: 2.0))
    let s = choose(n > 4, "long", "s")
    return p.x + choose(n > 5, 100, 200) + i64.from_usize(s.len())
}
pub fn t_text(n: usize) -> i64 {
    let s = "  the quick brown fox "
    let t = s.trim().slice(4, 9)
    let mut r: i64 = 0
    if t == "quick" { r = r + 1 }
    if s.contains("fox") { r = r + 2 }
    if s.starts_with("  t") && s.ends_with("x ") && !s.contains("foxy") { r = r + 4 }
    return r * 1000 + i64.from_u8(t.byte_at(n))
}
pub fn t_cut(a: usize, b: usize) -> usize { return "añb€c".slice(a, b).len() }
pub fn t_inout(n: i64) -> i64 {
    let mut p = P(x: n, y: 0.5)
    p.shift(3)
    p.shift(p.x)
    let q = p
    p.x = 0
    return q.x * 10 + p.x
}
fn bump(inout x: i64) -> i64 {
    x = x + 10
    return x
}
fn two(a: i64, b: i64) -> i64 { return a * 1000 + b }
pub fn t_order(n: i64) -> i64 {
    let mut x = n
    let a = x + bump(inout x)
    let b = two(x, bump(inout x))
    let c = if x < bump(inout x) { 1 } else { 0 }
    return a ^ (b * 7) ^ (c + i64.wrapping_mul(x, bump(inout x)))
}
fn root(n: i64) -> Option<i64> {
    for i in 0..10 {
        if i * i == n { return Some(i) }
    }
    return None
}
pub fn t_leave(n: i64) -> i64 {
    let mut total: i64 = 0
    for i in 0..n {
        total = total + two(total % 3, i + match root(i) {
            Some(v) => {
                if v == 5 { break }
                if v == 4 && n == 99 { return total * 2 }
                v
            },
            None => { continue },
        })
    }
    return total
}
pub fn t_float(a: f64, b: f32) -> f64 {
    let c: f32 = 1.1
    return if a < 1.5 { a / 3.0 - f64.from_f32(b * c) } else { -a }
}
pub fn t_fused(a: f64, b: f64) -> f64 { return a * b + b * 0.1 - a }
// Floats that live across calls, in loops, in more registers than there are, and that change places.
fn wave(n: i64, x: f64) -> f64 {
    let mut a: f64 = x
    let mut b: f64 = 1.0
    for i in 0..(n & 15) {
        let c = a * 0.75 + b
        a = b - f64.from_i64(i) * 0.125
        b = c
    }
    return a - b
}
fn turned(a: f64, b: f64, c: f32) -> (f64, f64, i64, f32) { return (b, a, 7, -c) }
pub fn t_waves(n: i64, x: f64, y: f32) -> f64 {
    let mut s: f64 = 0.0
    let mut t: f64 = x
    let mut u: f32 = y
    let mut w: f64 = 3.0
    for i in 0..(n & 7) {
        s = s + wave(i, t) * w
        let (a, b, k, v) = turned(s, t, u)
        s = b
        t = a * 0.5 + f64.from_i64(k)
        u = v + 0.25
        w = w - wave(i + 3, w)
        if s > t || u != u {
            t = t - 1.0
        }
    }
    return s + t * f64.from_f32(u) - w
}
pub fn t_crowd(a: f64, b: f64, c: f64, d: f64, e: f64, f: f64, g: f64, h: f64, i: f64, j: f32) -> f64 {
    let k = a * b
    let l = c - d
    let m = e + f
    let o = g * h
    let mut p = k - l
    for q in 0..3 {
        p = p - (a - (b - (c - (d - (e - (f - (g - (h - (i - (k - (l - (m - (o - p * f64.from_i64(q))))))))))))))
    }
    return p + f64.from_f32(j - 1.5) + a + b * c + d * e + f * g + h * i
}
pub fn t_literals(n: i64) -> f64 {
    if n == 0 { return 5e-324 }
    if n == 1 { return 1.7976931348623157e308 }
    if n == 2 { return 2.2250738585072011e-308 }
    if n == 3 { return 9007199254740993.0 }
    if n == 5 { return 123456789012345678901234567890.0 }
    if n == 7 { return 0.1 }
    if n == 8 { return 2.2250738585072014e-308 }
    if n == 31 { return 7.2057594037927945e16 }
    return -1.0
}
pub fn t_color(b: bool) -> i32 {
    let c = if b { Color.Red } else { Color.Green }
    if c == Color.Green { return 5 }
    return c as i32
}
fn turn(l: Line) -> Line { return Line(from: l.to, name: l.name, to: l.from) }
pub fn t_line(n: i64) -> f64 {
    let mut l = Line(to: P(x: n, y: 0.25), name: "ab", from: P(x: 1, y: 2.0))
    l = turn(l)
    l.from = l.to
    l.to.y = 3.0
    l = Line(from: l.to, name: l.name, to: l.from)
    return l.from.y * 100.0 + l.to.y + f64.from_i64(l.from.x) + f64.from_usize(l.name.len())
}
fn swapped(a: (i64, str)) -> (str, i64) {
    let (x, y) = a
    return (y, x)
}
pub fn t_tuple(n: i64) -> i64 {
    let (s, k) = swapped((n, "abc"))
    return k ^ i64.from_usize(s.len())
}
fn next(p: P) -> P contract {
    require p.x > 0
    ensure result.x == p.x + 1
} {
    if p.x == 7 { return p }
    return P(x: p.x + 1, y: p.y)
}
pub fn t_contract(n: i64) -> i64 { return next(P(x: n, y: 0.0)).x }
pub fn t_many(a: i64, b: u8, c: i32, d: u32, e: u64, f: bool, g: i64, h: u8, i: i8, j: u16, k: bool, l: i64, m: f32, n: f64, o: f64, p: f64, q: f64, r: f64, s: f64, t: f64, u: f32, v: f64, w: i16) -> f64 {
    let x = i64.wrapping_add(a ^ l, i64.from_i8(i) * 3 - i64.from_u16(j) * 5 + i64.from_i16(w) * 7)
    let y = if k { m + u * 2.0 } else { u - m }
    if f { return t_many(l, h, c, d, e, false, g, b, i, j, !k, a, u, v, o, p, q, r, s, t, m, n, w) / 2.0 }
    return f64.from_i64(x) + f64.from_f32(y) + v * 4.0 + n
}
fn left(n: i64, inout log: i64) -> Result<i64, str> contract { ensure log % 10 == 1 } {
    let mark: i64 = 1
    defer log = log * 10 + mark
    for i in 0..4 {
        defer { log = log * 10 + 2 }
        if i == n { continue }
        let mark: i64 = 3
        if i > n {
            defer log = log * 10 + mark
            break
        }
    }
    let h = half(n)?
    let mark: i64 = 4
    log = log + mark
    return Ok(h)
}
pub fn t_defer(n: i64) -> i64 {
    let mut log: i64 = 5
    return match left(n, inout log) {
        Ok(v) => log * 100 + v,
        Err(_) => -log,
    }
}
pub fn t_shift(a: i64, n: u8) -> i64 { return (a << n) ^ (a >> n) }
"""
SMALL = ["t_defer", "t_area", "t_quarter", "t_sixth", "t_generic", "t_text", "t_cut", "t_inout", "t_order", "t_leave", "t_literals", "t_line", "t_tuple", "t_contract"]
FIXED += "".join(f"pub fn to_{t}_{f}(a: {f}) -> {t} {{ return {t}.from_{f}(a) }}\npub fn as_{f}_{t}(a: {t}) -> {f} {{ return {f}.from_{t}(a) }}\n"
                 for t in INTS for f in FLOATS)

# Texts of every length around the 16 bytes that are compared at once, with one odd byte.
FIXED += f"""
pub fn t_wide(at: u8) -> i64 {{
    let same = "{'a' * 80}"
    let odd = "{'a' * 40}b{'a' * 39}"
    let from = usize.from_u8(at % 48)
    let mut h: i64 = 0
    let most: usize = 32
    for n in 0..=most {{
        if same.slice(0, n) == odd.slice(from, from + n) {{ h = h + 1 }}
        if odd.slice(from, 80).starts_with(same.slice(0, n)) {{ h = h + 100 }}
        if odd.ends_with(same.slice(0, n + from)) {{ h = h + 10000 }}
    }}
    return h
}}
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


def conv_answer(name, v):
    how, a, b = name.split("_")
    if how == "as":
        # Python rounds to f64 once; f32 needs the one step from the integer, so only small ones are certain.
        return str(f_bits(float(v) if a == "f64" else as_f32(float(v)))) if a == "f64" or abs(v) < 2**53 else None
    bits, signed = TYPES[a]
    lo = -(2 ** (bits - 1)) if signed else 0
    if math.isnan(v) or math.isinf(v) or not lo <= math.trunc(v) < lo + 2**bits:
        return "trap"
    v = math.trunc(v)
    return str(v - 2**64 if v >= 2**63 else v)


LITERALS = {0: 5e-324, 1: 1.7976931348623157e308, 2: 2.2250738585072011e-308, 3: 9007199254740993.0, 5: 123456789012345678901234567890.0,
            7: 0.1, 8: 2.2250738585072014e-308, 31: 7.2057594037927945e16}


class Gen:
    def __init__(self, rng):
        self.rng = rng
        self.fns = []
        self.n = 0
        self.structs = {}
        self.enums = {}

    def lit(self, ty):
        r = self.rng
        if ty == "bool":
            return r.choice(["true", "false"])
        if ty in FLOATS:
            return r.choice(["0.0", "1.0", "0.5", "2.0", "0.1", "3.75", "1e10", "1.5e-7", "255.9", f"{r.randint(0, 999)}.{r.randint(0, 999)}"])
        if ty == "str":
            return r.choice(['""', '"a"', '"ab"', '"abc"', '"b"', '" ab "', '"é€"'])
        if ty == "Option<i64>":
            return "None"
        if ty in self.structs:
            return self.build(ty, [], 0)
        if ty in self.enums:
            return self.build(ty, [], 0)
        bits, signed = TYPES[ty]
        top = 2 ** (bits - signed) - 1
        v = r.choice([0, 1, 2, 3, 7, bits - 1, 100, 4095, 4096, 65535])
        if r.random() < 0.1:
            v = r.choice([top, top - 1, r.randint(0, top)])
        return str(min(v, top))

    def declare(self):
        """Structs and enums; later ones hold earlier ones."""
        r = self.rng
        out = []
        for n in range(3):
            pool = list(TYPES) + FLOATS + list(self.structs) + list(self.enums)
            fields = [r.choice(pool) for _ in range(r.randint(1, 4))]
            pool.append("str")  # Only a `view struct` may hold one.
            self.structs[f"S{n}"] = fields
            out.append(f"struct S{n} {{\n" + "".join(f"    a{i}: {t},\n" for i, t in enumerate(fields)) + "}\n")
            variants = [[r.choice(pool) for _ in range(r.randint(0, 2))] for _ in range(r.randint(1, 3))] + [[r.choice(INTS)]]
            self.enums[f"E{n}"] = variants
            out.append(f"enum E{n} {{\n" + "".join(f"    V{i}{'(' + ', '.join(ts) + ')' if ts else ''},\n" for i, ts in enumerate(variants)) + "}\n")
        return "".join(out)

    def build(self, ty, env, d):
        r = self.rng
        if ty in self.structs:
            order = list(enumerate(self.structs[ty]))
            r.shuffle(order)
            return f"{ty}({', '.join(f'a{i}: {self.expr(t, env, d)}' for i, t in order)})"
        if ty in self.enums:
            v = r.randrange(len(self.enums[ty]))
            args = ", ".join(self.expr(t, env, d) for t in self.enums[ty][v])
            return f"{ty}.V{v}" + (f"({args})" if args else "")
        return f"Some({self.expr('i64', env, d)})"

    def matched(self, ty, env, d):
        """A `match` on an enum or an Option that gives a value of type `ty`."""
        r = self.rng
        on = r.choice(list(self.enums) + ["Option<i64>"])
        scrut = self.expr(on, env, d, False)
        if scrut.startswith(("None", "Some", "E")) or "(" in scrut:
            self.n += 1
            scrut = f"({scrut})"
        arms = []
        cases = [("None", []), ("Some", ["i64"])] if on == "Option<i64>" else [(f"{on}.V{i}", ts) for i, ts in enumerate(self.enums[on])]
        for name, ts in cases:
            binds = []
            for t in ts:
                self.n += 1
                binds.append((f"b{self.n}", t))
            arms.append(f"{name}{'(' + ', '.join(b for b, _ in binds) + ')' if binds else ''} => {self.expr(ty, env + binds, d)}")
        return f"match {scrut} {{ {', '.join(arms)} }}"

    def expr(self, ty, env, depth, typed=True):
        """`typed` is false where the context gives a literal no type."""
        r = self.rng
        names = [n for n, t in env if t == ty]
        # Fields of local structs count as names.
        names += [f"{n}.a{i}" for n, t in env if t in self.structs for i, ft in enumerate(self.structs[t]) if ft == ty]
        plain = ty in TYPES
        if depth <= 0 or r.random() < 0.15:
            if names and (not typed or r.random() < 0.7):
                return r.choice(names)
            if ty in ("Option<i64>",) and not typed:
                return "root(4)"
            if typed or not plain or ty == "i64":
                return self.lit(ty) if typed or ty != "f32" else "f32.from_f64(0.5)"
            return f"{ty}.from_i64({self.lit('u8') if ty != 'i8' else 7})" if ty != "bool" else "(1 == 1)"
        d = depth - 1
        k = r.random()
        callees = [f for f in self.fns if f[2] == ty and not f[3]]
        if callees and k > 0.94:
            name, params, _, _ = r.choice(callees)
            return f"{name}({', '.join(self.expr(t, env, min(d, 1)) for t in params)})"
        if typed and k > 0.90:
            return self.matched(ty, env, min(d, 1))
        if typed and k > 0.84:
            return f"if {self.expr('bool', env, d)} {{ {self.expr(ty, env, d)} }} else {{ {self.expr(ty, env, d)} }}"
        if ty == "str":
            if k < 0.3:
                return f"{self.expr('str', env, d)}.trim()"
            return r.choice(names) if names else self.lit(ty)
        if ty in self.structs or ty in self.enums or ty == "Option<i64>":
            return r.choice(names) if names and k < 0.3 else self.build(ty, env, d)
        if ty in FLOATS:
            if k < 0.55:
                return f"({self.expr(ty, env, d, typed)} {r.choice('+-*/')} {self.expr(ty, env, d)})"
            if k < 0.65:
                return f"(-{self.expr(ty, env, d, typed)})"
            src = r.choice([t for t in INTS + FLOATS if t != ty])
            return f"{ty}.from_{src}({self.expr(src, env, d, False)})"
        if ty == "bool":
            if k < 0.45:
                t = r.choice(INTS + FLOATS)
                return f"({self.expr(t, env, d, False)} {r.choice(['==', '!=', '<', '<=', '>', '>='])} {self.expr(t, env, d)})"
            if k < 0.55:
                return f"({self.expr('str', env, d)} {r.choice(['==', '!='])} {self.expr('str', env, d)})"
            if k < 0.6:
                return f"{self.expr('str', env, 0)}.{r.choice(['contains', 'starts_with', 'ends_with'])}({self.expr('str', env, d)})"
            if k < 0.8:
                return f"({self.expr('bool', env, d)} {r.choice(['&&', '||'])} {self.expr('bool', env, d)})"
            return f"!{self.expr('bool', env, d)}"
        if ty == "usize" and k < 0.1:
            return f"{self.expr('str', env, 0)}.len()"
        if k < 0.52:
            op = r.choice(["+", "-", "+", "-", "*", "/", "%", "&", "|", "^", "&", "^"])
            if op in "+-*" and r.random() < (0.3 if TYPES[ty] in ((64, True), (32, True)) else 0.8):
                return f"{ty}.wrapping_{ {'+': 'add', '-': 'sub', '*': 'mul'}[op]}({self.expr(ty, env, d)}, {self.expr(ty, env, d)})"
            # Mostly small right-hand sides: a program that always traps compares nothing.
            if op in "*/%" and r.random() < 0.85:
                return f"({self.expr(ty, env, d, typed)} {op} {r.choice([1, 2, 3, 7, 10, 64])})"
            return f"({self.expr(ty, env, d, typed)} {op} {self.expr(ty, env, d)})"
        if k < 0.62:
            amt = str(r.randrange(TYPES[ty][0])) if r.random() < 0.9 else self.expr(ty, env, 0)
            return f"({self.expr(ty, env, d, typed)} {r.choice(['<<', '>>'])} {amt})"
        if k < 0.76:
            src = r.choice([t for t in INTS if t != ty])
            return f"{ty}.from_{src}({self.expr(src, env, d, False)})"
        if k < 0.78:
            return f"{ty}.from_f64({self.expr('f64', env, 0)})"
        if TYPES[ty][1]:
            return f"(-{self.expr(ty, env, d, typed)})"
        return self.expr(ty, env, d, typed)

    def block(self, env, muts, depth, loop, ind):
        r = self.rng
        out = []
        env = list(env)
        muts = list(muts)
        pad = "    " * ind
        for _ in range(r.randint(1, 3)):
            if muts and r.random() < 0.08:
                name, ty = r.choice(muts)
                out.append(f"{pad}defer {{ {name} = {self.expr(ty, env, 1)} }}")
                continue
            k = r.random()
            if k < 0.35:
                ty = r.choice(self.all_types())
                self.n += 1
                name = f"v{self.n}"
                if ind > 1 and env and r.random() < 0.15:
                    # Hides an outer variable, which a `defer` further out still means.
                    name = r.choice(env)[0]
                    init = self.expr(ty, env, 3)
                    env = [e for e in env if e[0] != name] + [(name, ty)]
                    muts = [e for e in muts if e[0] != name] + [(name, ty)]
                    out.append(f"{pad}let mut {name}: {ty} = {init}")
                    continue
                mut = r.random() < 0.6
                out.append(f"{pad}let {'mut ' if mut else ''}{name}: {ty} = {self.expr(ty, env, 3)}")
                env.append((name, ty))
                if mut:
                    muts.append((name, ty))
            elif k < 0.65 and muts:
                name, ty = r.choice(muts)
                changers = [f for f in self.fns if f[3] == ty]
                if ty in self.structs and r.random() < 0.4:
                    i = r.randrange(len(self.structs[ty]))
                    out.append(f"{pad}{name}.a{i} = {self.expr(self.structs[ty][i], env, 2)}")
                elif changers and r.random() < 0.5:
                    fname, params, ret, _ = r.choice(changers)
                    self.n += 1
                    # The first argument is the `inout` one, so the others must leave it alone.
                    rest = [e for e in env if e[0] != name]
                    args = "".join(", " + self.expr(t, rest, 1) for t in params[1:])
                    out.append(f"{pad}let v{self.n}: {ret} = {fname}(inout {name}{args})")
                    env.append((f"v{self.n}", ret))
                else:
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
                i = f"at{self.n}"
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

    def all_types(self):
        return list(TYPES) + FLOATS + ["str", "Option<i64>"] + list(self.structs) * 2 + list(self.enums) * 2

    def function(self, inner):
        """An inner function takes and returns anything; the others are what C and JavaScript call."""
        r = self.rng
        pool = self.all_types() if inner else list(TYPES) + FLOATS
        params = [r.choice(pool) for _ in range(r.randint(1, 3 if inner else 4))]
        ret = r.choice(pool)
        inout = params[0] if inner and r.random() < 0.4 else None
        name = f"f{len(self.fns)}"
        env = [(f"p{i}", t) for i, t in enumerate(params)]
        self.n += 1
        acc = f"r{self.n}"
        body = [f"    let mut {acc}: {ret} = {self.expr(ret, env, 2)}"]
        env.append((acc, ret))
        body += self.block(env, [(acc, ret)] + ([("p0", inout)] if inout else []), 2, False, 1)
        body.append(f"    return {self.expr(ret, env, 3)}")
        self.fns.append((name, params, ret, inout))
        sig = ", ".join(f"{'inout ' if inout and i == 0 else ''}p{i}: {t}" for i, t in enumerate(params))
        return f"{'' if inner else 'pub '}fn {name}({sig}) -> {ret} {{\n" + "\n".join(body) + "\n}\n"


def small(ty, rng):
    return rng.choice([0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 31, 40, 99])


def as_f32(v):
    try:
        return struct.unpack("f", struct.pack("f", v))[0]
    except OverflowError:
        return math.copysign(math.inf, v)


def f_bits(v):
    return struct.unpack("<q", struct.pack("<d", v))[0]


def edge(ty, rng):
    if ty == "bool":
        return rng.randint(0, 1)
    if ty in FLOATS:
        v = rng.choice([0.0, -0.0, 1.0, 0.5, -1.5, 2.0, 255.0, 256.0, -128.9, -129.0, 0.1, 1e10, 3e-9, rng.uniform(-1000, 1000), rng.uniform(-1e20, 1e20)])
        if rng.random() < 0.25:
            v = rng.choice([math.inf, -math.inf, math.nan, 5e-324, 1.7e308, 2147483647.0, 2147483648.0, -2147483649.0, 4294967295.5, 4294967296.0,
                            9223372036854774784.0, 9223372036854775808.0, -9223372036854775808.0, -9223372036854777856.0, 18446744073709549568.0, 18446744073709551616.0, -0.99])
        return v if ty == "f64" else as_f32(v)
    bits, signed = TYPES[ty]
    lo, hi = (-(2 ** (bits - 1)), 2 ** (bits - 1) - 1) if signed else (0, 2**bits - 1)
    v = rng.choice([0, 1, 2, 3, 5, 7, 8, 31, 32, 63, 64, 100, 255, -1, -2, rng.randint(-1000, 1000), rng.randint(-1000, 1000)])
    if rng.random() < 0.2:
        v = rng.choice([lo, lo + 1, hi, hi - 1, rng.randint(lo, hi)])
    return max(lo, min(hi, v))


def c_lit(ty, v):
    if ty in FLOATS:
        return f"({CTYPE[ty]})from_bits({f_bits(v) % 2**64}ULL)"
    if ty == "i64":
        return f"(int64_t){v % 2**64}ULL"
    return f"({CTYPE[ty]}){v % 2**64}ULL"


# A trap kills the child; the parent records it and carries on after that case.
HOST = """#ifdef _WIN32
#include <windows.h>
#else
#include <signal.h>
#include <sys/mman.h>
#include <sys/wait.h>
#include <unistd.h>
#endif
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
%(decls)s
typedef struct { int64_t v; int done; } Res;
static inline double from_bits(uint64_t b) { double d; memcpy(&d, &b, sizeof(d)); return d; }
/* Every NaN counts as the same. */
static inline int64_t bits_of(double d) { int64_t b = 0; if (d == d) { memcpy(&b, &d, sizeof(b)); } else { b = 1; } return b; }
enum { N = %(n)d };
static void run_cases(Res *res, volatile int *pos) {
            while (*pos < N) {
                int i = *pos;
                switch (i) {
%(cases)s
                }
                res[i].done = 1;
                *pos = i + 1;
            }
}
#ifdef _WIN32
/* Windows has no fork: the program starts itself again, with the name of the memory that both see. */
static LONG WINAPI on_fault(EXCEPTION_POINTERS *e) {
    DWORD what = e->ExceptionRecord->ExceptionCode;
    bool is_trap = what == EXCEPTION_ILLEGAL_INSTRUCTION || what == EXCEPTION_BREAKPOINT || what == EXCEPTION_INT_DIVIDE_BY_ZERO || what == EXCEPTION_INT_OVERFLOW;
    ExitProcess(is_trap ? 101 : 11);
}
int main(int argc, char **argv) {
    char name[64], line[400] = "\\"", *end = line + 1;
    snprintf(name, sizeof(name), "faro-host-%%lu", argc > 1 ? strtoul(argv[1], NULL, 10) : GetCurrentProcessId());
    HANDLE both = CreateFileMappingA(INVALID_HANDLE_VALUE, NULL, PAGE_READWRITE, 0, sizeof(int64_t) + sizeof(Res) * N, name);
    volatile int *pos = both == NULL ? NULL : MapViewOfFile(both, FILE_MAP_ALL_ACCESS, 0, 0, 0);
    if (pos == NULL) { fprintf(stderr, "no shared memory\\n"); return 1; }
    Res *res = (Res *)((char *)pos + sizeof(int64_t));
    if (argc > 1) {
        (void)!freopen("NUL", "w", stderr);
        SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX);
        SetUnhandledExceptionFilter(on_fault);
        run_cases(res, pos);
        return 0;
    }
    end += GetModuleFileNameA(NULL, end, 300);
    snprintf(end, 60, "\\" %%lu", GetCurrentProcessId());
    while (*pos < N) {
        STARTUPINFOA si = {.cb = sizeof(si)};
        PROCESS_INFORMATION child;
        DWORD code = 1;
        if (!CreateProcessA(NULL, line, NULL, NULL, FALSE, 0, NULL, NULL, &si, &child)) { fprintf(stderr, "no process\\n"); return 1; }
        if (WaitForSingleObject(child.hProcess, 20000) != WAIT_OBJECT_0) { fprintf(stderr, "case %%d timed out\\n", *pos); return 1; }
        GetExitCodeProcess(child.hProcess, &code);
        CloseHandle(child.hThread);
        CloseHandle(child.hProcess);
        if (code != 0 && code != 101) { res[*pos].done = -(int)code; }
        if (code != 0) { *pos = *pos + 1; }
    }
#else
/* Exit instead of crashing: a crash report per trap would take most of the run time. */
static void on_trap(int sig) { _exit(100 + sig); }
%(loader)s
int main(void) {
    %(load)s
    Res *res = mmap(NULL, sizeof(Res) * N, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_ANON, -1, 0);
    volatile int *pos = mmap(NULL, sizeof(int), PROT_READ | PROT_WRITE, MAP_SHARED | MAP_ANON, -1, 0);
    int tries = 0;
    int crashes = 0;
    while (*pos < N) {
        pid_t pid = fork();
        if (pid == 0) {
            (void)!freopen("/dev/null", "w", stderr);
            alarm(20);
            signal(SIGTRAP, on_trap);
            signal(SIGILL, on_trap);
            signal(SIGFPE, on_trap); /* x86-64 divides trap by themselves */
            run_cases(res, pos);
            _exit(0);
        }
        /* No process to be had right now: that says nothing about the case. */
        if (pid < 0 && tries++ < 3000) { usleep(10000); continue; }
        if (pid < 0) { perror("fork"); return 1; }
        int st;
        waitpid(pid, &st, 0);
        if (WIFSIGNALED(st) && WTERMSIG(st) == 14) { fprintf(stderr, "case %%d timed out\\n", *pos); return 1; }
        /* No trap ends like this. Code that is wrong does it every time; a system under load may do it once. */
        if (WIFSIGNALED(st)) {
            fprintf(stderr, "case %%d ended with signal %%d\\n", *pos, WTERMSIG(st));
            if (crashes++ < 3) { continue; }
            res[*pos].done = -WTERMSIG(st);
        }
        crashes = 0;
        if (!(WIFEXITED(st) && WEXITSTATUS(st) == 0)) { *pos = *pos + 1; }
    }
#endif
    for (int i = 0; i < N; i++) {
        if (res[i].done < 0) { printf("signal%%d\\n", -res[i].done); } else if (res[i].done) { printf("%%lld\\n", (long long)res[i].v); } else { puts("trap"); }
    }
    return 0;
}
"""

# Stands in for the linker where ELF is foreign: the objects hold no relocations, so .text only has to be put into memory.
LOADER = """#include <elf_mini.h>
static char *text;
static const char *file;
static void load(const char *path) {
    int fd = open(path, O_RDONLY);
    struct stat st;
    if (fd < 0 || fstat(fd, &st) != 0) { exit(3); }
    file = mmap(NULL, (size_t)st.st_size, PROT_READ, MAP_PRIVATE, fd, 0);
    const Shdr *sh = (const Shdr *)(file + ((const Ehdr *)file)->shoff);
    if (memcmp(file, "\\177ELF", 4) != 0 || ((const Ehdr *)file)->shnum != 6 || sh[1].type != 1) { exit(4); }
#ifdef __aarch64__
    text = mmap(NULL, sh[1].size, PROT_READ | PROT_WRITE | PROT_EXEC, MAP_PRIVATE | MAP_ANON | MAP_JIT, -1, 0);
    pthread_jit_write_protect_np(0);
    memcpy(text, file + sh[1].offset, sh[1].size);
    pthread_jit_write_protect_np(1);
    sys_icache_invalidate(text, sh[1].size);
#else
    text = mmap(NULL, sh[1].size, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANON, -1, 0);
    memcpy(text, file + sh[1].offset, sh[1].size);
    mprotect(text, sh[1].size, PROT_READ | PROT_EXEC);
#endif
}
static void *find(const char *name) {
    const Shdr *sh = (const Shdr *)(file + ((const Ehdr *)file)->shoff);
    const Sym *sym = (const Sym *)(file + sh[2].offset);
    for (size_t i = sh[2].info; i < sh[2].size / sizeof(Sym); i++) {
        if (strcmp(file + sh[3].offset + sym[i].name, name) == 0) { return text + sym[i].value; }
    }
    fprintf(stderr, "no global symbol %s\\n", name);
    exit(5);
}
"""
ELF_MINI = """#include <fcntl.h>
#include <libkern/OSCacheControl.h>
#include <pthread.h>
#include <stdlib.h>
#include <sys/stat.h>
typedef struct { unsigned char ident[16]; uint16_t type, machine; uint32_t version; uint64_t entry, phoff, shoff; uint32_t flags; uint16_t ehsize, phentsize, phnum, shentsize, shnum, shstrndx; } Ehdr;
typedef struct { uint32_t name, type; uint64_t flags, addr, offset, size; uint32_t link, info; uint64_t addralign, entsize; } Shdr;
typedef struct { uint32_t name; unsigned char info, other; uint16_t shndx; uint64_t value, size; } Sym;
"""

WASM = """const fs = require("fs");
const view = new DataView(new ArrayBuffer(8));
const fromBits = (b) => (view.setBigInt64(0, BigInt(b)), view.getFloat64(0));
const bitsOf = (d) => (view.setFloat64(0, d), view.getBigInt64(0));
const cases = JSON.parse(fs.readFileSync(process.argv[3]));
WebAssembly.instantiate(fs.readFileSync(process.argv[2])).then(({ instance }) => {
  for (const [name, args, ptys, ret] of cases) {
    let out;
    try {
      const wide = (t) => t === "i64" || t === "u64" || t === "usize" || t === "isize";
      const float = (t) => t === "f64" || t === "f32";
      const r = instance.exports[name](...args.map((a, i) => (float(ptys[i]) ? fromBits(a) : wide(ptys[i]) ? BigInt(a) : Number(a) | 0)));
      if (float(ret)) out = (Number.isNaN(r) ? 1n : bitsOf(r)).toString();
      else if (wide(ret)) out = BigInt.asIntN(64, r).toString();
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


def host(cc, work, tag, prefix, sigs, cases, link, flags=(), elf=None):
    """`elf` is loaded by hand instead of linked."""
    if elf:
        decls = "\n".join(f"static {CTYPE[r]} (*{n})({', '.join(CTYPE[t] for t in ps)});" for n, ps, r in sigs)
    else:
        decls = "\n".join(f"extern {CTYPE[r]} {prefix}{n}({', '.join(CTYPE[t] for t in ps)});" for n, ps, r in sigs)
    load = f'load("{elf}"); ' + " ".join(f'{n} = ({CTYPE[r]} (*)({", ".join(CTYPE[t] for t in ps)}))find("{n}");' for n, ps, r in sigs) if elf else ""
    body = "\n".join(
        f"                case {i}: res[i].v = {'bits_of' if r in FLOATS else '(int64_t)'}({prefix}{n}({', '.join(c_lit(t, a) for t, a in zip(ps, args))})); break;"
        for i, (n, args, ps, r) in enumerate(cases)
    )
    src = work / f"host_{tag}.c"
    (work / "elf_mini.h").write_text(ELF_MINI)
    src.write_text(HOST % {"decls": decls, "n": len(cases), "cases": body, "loader": LOADER if elf else "", "load": load})
    exe = work / f"host_{tag}"
    # -O0 for this harness only: one huge switch takes the optimizer most of a minute.
    run([cc, "-std=gnu11", "-O0", *flags, "-I", work, src, *link, "-pthread", *(["-static", "-lws2_32", "-lbcrypt", "-lshell32"] if os.name == "nt" else []), "-o", exe])
    p = run([exe])
    if p.stderr:
        print(f"{tag}: {p.stderr.strip()}")
    return p.stdout.split()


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
    # Two inner functions for each one that gets called.
    src.write_text(FIXED + gen.declare() + "".join(gen.function(i % 3 != 2) for i in range(a.functions * 3)))
    i64 = "i64"
    sigs = [("for_sum", [i64], i64), ("for_incl_u8", ["u8"], i64), ("for_invariant", [i64, "u8"], i64), ("pick", [i64], i64), ("pick_bool", ["bool"], i64),
            ("guarded", [i64, i64], i64), ("trap_only", [i64, i64], i64), ("hidden_param", [i64], i64), ("fold_i32", ["i32"], "i32"), ("fold_u8", ["u8"], "u8"), ("fold_u32", ["u32"], "u32"), ("asserted", ["i32"], "i32"), ("fact", [i64], i64), ("many_locals", [i64, i64], i64),
            ("eight", [i64, "u8", "i32", "u32", "u64", "bool", i64, "u8"], i64)] + [(n, ps, r) for i, (n, ps, r, _) in enumerate(gen.fns) if i % 3 == 2]
    sigs += [(n, [i64], i64) for n in ("t_quarter", "t_generic", "t_inout", "t_order", "t_leave", "t_tuple", "t_contract")]
    sigs += [("t_area", [i64], "f64"), ("t_literals", [i64], "f64"), ("t_line", [i64], "f64"), ("t_sixth", [i64], "bool"), ("t_text", ["usize"], i64), ("t_cut", ["usize", "usize"], "usize"),
             ("t_float", ["f64", "f32"], "f64"), ("t_fused", ["f64", "f64"], "f64"), ("t_waves", [i64, "f64", "f32"], "f64"), ("t_crowd", ["f64"] * 9 + ["f32"], "f64"), ("t_color", ["bool"], "i32"),
             ("t_many", [i64, "u8", "i32", "u32", "u64", "bool", i64, "u8", "i8", "u16", "bool", i64, "f32", "f64", "f64", "f64", "f64", "f64", "f64", "f64", "f32", "f64", "i16"], "f64"), ("t_shift", [i64, "u8"], i64), ("t_wide", ["u8"], i64)]
    sigs += [s for t in INTS for f in FLOATS for s in ((f"to_{t}_{f}", [f], t), (f"as_{f}_{t}", [t], f))]
    sigs += [(f"{kind}_{op}_{t}", [t, t], t) for kind in ("chk", "wrap") for op in ARITH for t in INTS]
    cases = [(n, [small(t, rng) if n in SMALL else edge(t, rng) for t in ps], ps, r) for n, ps, r in sigs for _ in range(a.calls)]

    results = {}
    run([a.faroc, "build", "--emit=lib", "--prefix", "c", "-o", work / "libc11.a", src])
    results["c11"] = host(a.cc, work, "c11", "c_", sigs, cases, [work / "libc11.a"])
    def native(kind, *flags, elf=False):
        obj = work / f"gen.{kind}"
        p = run([a.faroc, "build", f"--emit={kind}", "-o", obj, src])
        if p.stderr:
            sys.exit(f"{kind} left functions out:\n{p.stderr}")
        # Apple's own convention for arguments on the stack differs from the one ELF objects follow.
        mine = [i for i, c in enumerate(cases) if not (elf and kind.startswith("arm64") and c[0] == "t_many")]
        used = {cases[i][0] for i in mine}
        out = host("cc" if flags else a.cc, work, kind, "", [s for s in sigs if s[0] in used], [cases[i] for i in mine], [] if elf else [obj], flags, obj if elf else None)
        got = dict(zip(mine, out))
        results[kind] = [got.get(i) for i in range(len(cases))]

    machine = {"arm64": "arm64", "aarch64": "arm64", "x86_64": "x64"}.get(platform.machine())
    if platform.system() == "Darwin":
        native(f"{machine}-obj")
        native(f"{machine}-elf", elf=True)
        if machine == "arm64" and subprocess.run(["arch", "-x86_64", "/usr/bin/true"], capture_output=True).returncode == 0:
            native("x64-obj", "-arch", "x86_64")
            native("x64-elf", "-arch", "x86_64", elf=True)
    elif machine:
        native(f"{machine}-elf")
    else:
        # On Windows, whose name for x86-64 is AMD64, functions get their arguments elsewhere.
        print("skipping native objects (requires arm64 or x86-64, and not Windows)")
    if shutil.which("node"):
        p = run([a.faroc, "build", "--emit=wasm", "-o", work / "gen.wasm", src])
        if p.stderr:
            sys.exit(f"wasm left functions out:\n{p.stderr}")
        (work / "cases.json").write_text(json.dumps([(n, [str(f_bits(v) if t in FLOATS else v) for t, v in zip(ps, args)], ps, r) for n, args, ps, r in cases]))
        (work / "run.js").write_text(WASM)
        results["wasm"] = run(["node", work / "run.js", work / "gen.wasm", work / "cases.json"]).stdout.split()
    else:
        print("skipping wasm (requires node)")

    bad = 0
    for i, (n, args, _, _) in enumerate(cases):
        got = {b: r[i] for b, r in results.items()}
        if n.startswith(("chk_", "wrap_")):
            got["expected"] = arith_answer(n, args)
        if n.startswith(("to_", "as_")):
            got["expected"] = conv_answer(n, args[0])
        if n == "t_literals":
            got["expected"] = str(f_bits(LITERALS.get(args[0], -1.0)))
        if len(set(v for v in got.values() if v is not None)) != 1:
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

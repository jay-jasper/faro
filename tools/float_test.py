#!/usr/bin/env python3
"""Verify `str.parse_f64()` rounding against Python and bit-exact math parity across C and WASI."""

import math
import os
import random
import struct
import subprocess
import sys
import tempfile

FAROC = sys.argv[1] if len(sys.argv) > 1 else "./build/faroc"


def f64_to_bits(x: float) -> int:
    return struct.unpack("<Q", struct.pack("<d", x))[0]


def bits_to_f64(u: int) -> float:
    return struct.unpack("<d", struct.pack("<Q", u))[0]


def ulp_diff(a_bits: int, b_bits: int) -> int:
    a = bits_to_f64(a_bits)
    b = bits_to_f64(b_bits)
    if math.isnan(a) and math.isnan(b):
        return 0
    if math.isnan(a) or math.isnan(b):
        return 10**9
    if a == b:
        return 0
    # Signed magnitude to ordered int
    def order(u):
        return -(u & 0x7FFFFFFFFFFFFFFF) if (u >> 63) else u
    return abs(order(a_bits) - order(b_bits))


def generate_parse_cases():
    rng = random.Random(20261225)
    cases = [
        "0", "-0", "+0", "0.0", "-0.0", "1", "-1", "0.5", "0.1", "0.2", "0.3",
        "1.", ".5", "+.25", "-.125", "1e0", "1E+0", "1e-0",
        "5e-324", "2.5e-324", "2.499999999999999e-324", "2.500000000000001e-324",
        "2.2250738585072014e-308", "2.225073858507201e-308", "2.2250738585072009e-308",
        "1.7976931348623157e308", "1.7976931348623158e308", "1.7976931348623159e308",
        "1e309", "-1e309", "1e-325", "-1e-325", "1e999999", "1e-999999",
        "9007199254740991", "9007199254740992", "9007199254740993",
        "9007199254740992.5", "9007199254740993.5", "9007199254740994.5",
        "0.49999999999999994", "0.5000000000000001",
        "inf", "-inf", "+inf", "Infinity", "-Infinity", "NaN", "nan",
    ]
    # Random IEEE-754 floats formatted via repr (shortest round-trip)
    for _ in range(400):
        exp = rng.randint(0, 2046)
        mant = rng.getrandbits(52)
        sign = rng.randint(0, 1)
        u = (sign << 63) | (exp << 52) | mant
        cases.append(repr(bits_to_f64(u)))
    # Random decimal strings with 1..30 digits and wide exponents
    for _ in range(400):
        sign = rng.choice(["", "-", "+"])
        nd = rng.randint(1, 28)
        digs = "".join(str(rng.randint(0, 9)) for _ in range(nd))
        dot = rng.randint(0, nd)
        s = digs[:dot] + "." + digs[dot:] if dot < nd else digs
        exp = rng.randint(-330, 315)
        e = f"e{exp}" if rng.random() < 0.7 else ""
        cases.append(sign + s + e)
    return cases


def generate_math_cases():
    rng = random.Random(20261226)
    vals = [
        0.0, -0.0, 1.0, -1.0, 0.5, -0.5, 2.0, -2.0, 0.1, 3.141592653589793,
        -3.141592653589793, 1.5707963267948966, 0.7853981633974483,
        10.0, 100.0, -100.0, 1e-10, 1e10, 0.999999, -0.999999,
        bits_to_f64(1), bits_to_f64(0x0010000000000000),
    ]
    for _ in range(60):
        vals.append(rng.uniform(-20.0, 20.0))
    for _ in range(30):
        vals.append(math.exp(rng.uniform(-50.0, 50.0)))
    return vals


def main():
    parse_cases = generate_parse_cases()
    math_vals = generate_math_cases()

    lines = [
        "use std.core",
        "fn main() uses [Alloc, Io] {",
    ]
    # 1. parse_f64 cases
    for s in parse_cases:
        esc = s.replace("\\", "\\\\").replace('"', '\\"')
        lines.append(
            f'    match "{esc}".parse_f64() {{ '
            f'Some(v) => println(v.to_bits().to_string().as_str()), '
            f'None => println("NONE") }}'
        )
    # 2. round-trip to_string -> parse_f64
    lines.append('    println("---RT---")')
    for idx, x in enumerate(math_vals):
        u = f64_to_bits(x)
        lines.append(
            f'    let rx{idx} = f64.from_bits({u})\n'
            f'    match rx{idx}.to_string().as_str().parse_f64() {{ '
            f'Some(y) => assert(y.to_bits() == rx{idx}.to_bits()), '
            f'None => panic("rt") }}'
        )
    lines.append('    println("RT_OK")')
    # 3. math functions
    lines.append('    println("---MATH---")')
    for idx, x in enumerate(math_vals):
        u = f64_to_bits(x)
        lines.append(
            f'    let mx{idx} = f64.from_bits({u})\n'
            f'    println(String.concat(['
            f'mx{idx}.trunc().to_bits().to_string().as_str(), ",", '
            f'mx{idx}.floor().to_bits().to_string().as_str(), ",", '
            f'mx{idx}.ceil().to_bits().to_string().as_str(), ",", '
            f'mx{idx}.round().to_bits().to_string().as_str(), ",", '
            f'mx{idx}.sqrt().to_bits().to_string().as_str(), ",", '
            f'mx{idx}.exp().to_bits().to_string().as_str(), ",", '
            f'mx{idx}.log().to_bits().to_string().as_str(), ",", '
            f'mx{idx}.sin().to_bits().to_string().as_str(), ",", '
            f'mx{idx}.cos().to_bits().to_string().as_str(), ",", '
            f'mx{idx}.tan().to_bits().to_string().as_str(), ",", '
            f'mx{idx}.atan().to_bits().to_string().as_str(), ",", '
            f'mx{idx}.asin().to_bits().to_string().as_str(), ",", '
            f'mx{idx}.acos().to_bits().to_string().as_str(), ",", '
            f'mx{idx}.atan2(1.25).to_bits().to_string().as_str(), ",", '
            f'mx{idx}.abs().pow(1.37).to_bits().to_string().as_str()'
            f']).as_str())'
        )
    lines.append("}")
    src = "\n".join(lines) + "\n"

    with tempfile.TemporaryDirectory(prefix="faro_float_test_") as tmp:
        pkg_dir = os.path.join(tmp, "app")
        os.makedirs(os.path.join(pkg_dir, "src"))
        with open(os.path.join(pkg_dir, "faro.toml"), "w", encoding="utf-8") as f:
            f.write(
                '[package]\nname = "float_test"\nversion = "0.1.0"\n\n'
                '[dependencies]\nstd_core = { path = "'
                + os.path.abspath("std/core").replace("\\", "/")
                + '" }\n'
            )
        with open(os.path.join(pkg_dir, "src", "main.faro"), "w", encoding="utf-8") as f:
            f.write(src)

        c_bin = os.path.join(tmp, "app_c")
        wasm_path = os.path.join(tmp, "app.wasm")

        bc = subprocess.run([FAROC, "build", "--check-leaks", "--rt", "runtime", "-o", c_bin, pkg_dir], capture_output=True, text=True)
        if bc.returncode != 0:
            sys.stderr.write(f"C build failed:\n{bc.stdout}{bc.stderr}\n")
            return 1
        rc = subprocess.run([c_bin], capture_output=True, text=True)
        if rc.returncode != 0:
            sys.stderr.write(f"C run failed ({rc.returncode}):\n{rc.stdout}{rc.stderr}\n")
            return 1

        bw = subprocess.run([FAROC, "build", "--emit=wasi", "-o", wasm_path, pkg_dir], capture_output=True, text=True)
        if bw.returncode != 0:
            sys.stderr.write(f"WASI build failed:\n{bw.stdout}{bw.stderr}\n")
            return 1
        rw = subprocess.run(["node", "--no-warnings", "examples/wasi_text/run.mjs", wasm_path], capture_output=True, text=True)
        if rw.returncode != 0:
            sys.stderr.write(f"WASI run failed ({rw.returncode}):\n{rw.stdout}{rw.stderr}\n")
            return 1

        if rc.stdout != rw.stdout:
            sys.stderr.write("FAIL: C and WASI outputs differ!\n")
            c_lines = rc.stdout.splitlines()
            w_lines = rw.stdout.splitlines()
            for idx, (cl, wl) in enumerate(zip(c_lines, w_lines)):
                if cl != wl:
                    sys.stderr.write(f"  first diff at line {idx}: C={cl!r} vs WASI={wl!r}\n")
                    break
            return 1

        out_lines = rc.stdout.splitlines()
        # Verify parse_f64 against Python float()
        for idx, s in enumerate(parse_cases):
            got_s = out_lines[idx]
            want = float(s)
            if got_s == "NONE":
                sys.stderr.write(f"FAIL parse_f64({s!r}): got None, want {want!r}\n")
                return 1
            got_bits = int(got_s)
            want_bits = f64_to_bits(want)
            if math.isnan(want):
                if not math.isnan(bits_to_f64(got_bits)):
                    sys.stderr.write(f"FAIL parse_f64({s!r}): expected NaN, got {bits_to_f64(got_bits)!r}\n")
                    return 1
            elif got_bits != want_bits:
                sys.stderr.write(
                    f"FAIL parse_f64({s!r}):\n"
                    f"  want: {want!r} (0x{want_bits:016x})\n"
                    f"  got:  {bits_to_f64(got_bits)!r} (0x{got_bits:016x})\n"
                )
                return 1

        rt_idx = out_lines.index("---RT---")
        assert out_lines[rt_idx + 1] == "RT_OK"
        math_idx = out_lines.index("---MATH---") + 1

        names = ["trunc", "floor", "ceil", "round", "sqrt", "exp", "log", "sin", "cos", "tan", "atan", "asin", "acos", "atan2", "pow"]
        max_ulp = {n: 0 for n in names}

        def py_fn(name, x):
            if name == "trunc": return float(math.trunc(x)) if math.isfinite(x) else x
            if name == "floor": return float(math.floor(x)) if math.isfinite(x) else x
            if name == "ceil": return float(math.ceil(x)) if math.isfinite(x) else x
            if name == "round":
                if not math.isfinite(x) or x == 0.0: return x
                t = float(math.trunc(x))
                d = x - t
                if d >= 0.5: return t + 1.0
                if d <= -0.5: return t - 1.0
                return t
            if name == "sqrt": return math.nan if x < 0.0 else math.sqrt(x)
            if name == "exp":
                try: return math.exp(x)
                except OverflowError: return math.inf
            if name == "log":
                if x < 0.0: return math.nan
                if x == 0.0: return -math.inf
                return math.log(x)
            if name == "sin": return math.sin(x)
            if name == "cos": return math.cos(x)
            if name == "tan": return math.tan(x)
            if name == "atan": return math.atan(x)
            if name == "asin": return math.nan if abs(x) > 1.0 else math.asin(x)
            if name == "acos": return math.nan if abs(x) > 1.0 else math.acos(x)
            if name == "atan2": return math.atan2(x, 1.25)
            if name == "pow":
                try: return math.pow(abs(x), 1.37)
                except OverflowError: return math.inf

        limits = {
            "trunc": 0, "floor": 0, "ceil": 0, "round": 0, "sqrt": 0,
            "exp": 2, "log": 2, "sin": 2, "cos": 2, "tan": 3,
            "atan": 2, "asin": 3, "acos": 3, "atan2": 2, "pow": 4,
        }

        for row_i, x in enumerate(math_vals):
            cols = [int(c) for c in out_lines[math_idx + row_i].split(",")]
            for col_i, name in enumerate(names):
                if name in ("sin", "cos", "tan") and abs(x) > 1e14:
                    continue
                got_b = cols[col_i]
                want_f = py_fn(name, x)
                want_b = f64_to_bits(want_f)
                d = ulp_diff(got_b, want_b)
                if d > max_ulp[name]:
                    max_ulp[name] = d
                if d > limits[name]:
                    sys.stderr.write(
                        f"FAIL {name}({x!r}): ulp={d} > {limits[name]}\n"
                        f"  want: {want_f!r} (0x{want_b:016x})\n"
                        f"  got:  {bits_to_f64(got_b)!r} (0x{got_b:016x})\n"
                    )
                    return 1

    print(f"float_test ok ({len(parse_cases)} parse_f64 + {len(math_vals)}x15 math, C == WASI bit-identical, max_ulp={max_ulp})")
    return 0


if __name__ == "__main__":
    sys.exit(main())

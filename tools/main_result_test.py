#!/usr/bin/env python3
"""Verify `main() -> Result<T, E>` exit codes, stderr output, and leak-free cleanup in C and WASI."""

import os
import subprocess
import sys
import tempfile

FAROC = sys.argv[1] if len(sys.argv) > 1 else "./build/faroc"

CASES = [
    (
        "enum_err",
        """enum E { Bad, Worse }
fn f() -> Result<(), E> { return Err(E.Bad) }
fn main() -> Result<(), E> {
    f()?
    return Ok(())
}
""",
        1,
        "",
        "Bad\n",
    ),
    (
        "payload_enum_err",
        """enum E { Okish, Msg(String) }
fn main() -> Result<(), E> {
    return Err(E.Msg("oops".to_string()))
}
""",
        1,
        "",
        'Msg("oops")\n',
    ),
    (
        "struct_err",
        """struct E { why: String, line: i64 }
fn main() -> Result<(), E> {
    return Err(E(why: "no \\"end\\"", line: 3))
}
""",
        1,
        "",
        'E(why: "no \\"end\\"", line: 3)\n',
    ),
    (
        "string_err",
        """fn main() -> Result<(), String> {
    return Err("boom".to_string())
}
""",
        1,
        "",
        "boom\n",
    ),
    (
        "str_err",
        """fn main() -> Result<(), str> {
    return Err("static err")
}
""",
        1,
        "",
        "static err\n",
    ),
    (
        "int_err",
        """fn main() -> Result<(), i64> {
    return Err(42)
}
""",
        1,
        "",
        "42\n",
    ),
    (
        "ok_unit",
        """enum E { Bad }
fn main() -> Result<(), E> {
    return Ok(())
}
""",
        0,
        "",
        "",
    ),
    (
        "ok_i32",
        """enum E { Bad }
fn main() -> Result<i32, E> {
    return Ok(3)
}
""",
        3,
        "",
        "",
    ),
]


def run(cmd):
    return subprocess.run(cmd, capture_output=True, text=True)


def main():
    with tempfile.TemporaryDirectory(prefix="faro_main_res_") as tmp:
        for name, src, want_code, want_out, want_err in CASES:
            src_path = os.path.join(tmp, f"{name}.faro")
            c_bin = os.path.join(tmp, f"{name}_c")
            wasm_path = os.path.join(tmp, f"{name}.wasm")
            with open(src_path, "w", encoding="utf-8") as f:
                f.write(src)

            # C backend with --check-leaks
            b_c = run([FAROC, "build", "--check-leaks", "--rt", "runtime", "-o", c_bin, src_path])
            if b_c.returncode != 0:
                sys.stderr.write(f"FAIL [{name}] C build failed:\n{b_c.stdout}{b_c.stderr}\n")
                return 1
            r_c = run([c_bin])
            if r_c.returncode != want_code or r_c.stdout != want_out or r_c.stderr != want_err:
                sys.stderr.write(
                    f"FAIL [{name}] C mismatch:\n"
                    f"  want: code={want_code} out={want_out!r} err={want_err!r}\n"
                    f"  got:  code={r_c.returncode} out={r_c.stdout!r} err={r_c.stderr!r}\n"
                )
                return 1

            # WASI backend
            b_w = run([FAROC, "build", "--emit=wasi", "-o", wasm_path, src_path])
            if b_w.returncode != 0:
                sys.stderr.write(f"FAIL [{name}] WASI build failed:\n{b_w.stdout}{b_w.stderr}\n")
                return 1
            r_w = run(["node", "--no-warnings", "examples/wasi_text/run.mjs", wasm_path])
            if r_w.returncode != want_code or r_w.stdout != want_out or r_w.stderr != want_err:
                sys.stderr.write(
                    f"FAIL [{name}] WASI mismatch:\n"
                    f"  want: code={want_code} out={want_out!r} err={want_err!r}\n"
                    f"  got:  code={r_w.returncode} out={r_w.stdout!r} err={r_w.stderr!r}\n"
                )
                return 1

    print(f"main_result_test ok ({len(CASES)} cases x C & WASI)")
    return 0


if __name__ == "__main__":
    sys.exit(main())

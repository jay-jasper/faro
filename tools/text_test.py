#!/usr/bin/env python3
"""Verify A3 text features (Unicode case, multiline/raw/f-strings, debug to_string, fmt) on C & WASI."""

import json
import os
import subprocess
import sys
import tempfile

FAROC = sys.argv[1] if len(sys.argv) > 1 else "./build/faroc"

PROGRAM = '''use std.text

struct Point { x: i64, y: i64 }
enum Mode { Idle, Busy(String) }

fn main() uses [Alloc, Io] {
    let n: i64 = 7
    let p = Point(x: 3, y: 4)
    let m = Mode.Busy("run".to_string())
    println(f"n={n} p={p} m={m} lit={{ok}}".as_str())
    println("plain {n}")
    println(r"raw\\n\\t")
    println(r#"raw "quote" \\x"#)
    let ml = """
a
b"""
    println(ml)
    println("straße".to_upper().as_str())
    println("AÉ1z".to_lower().as_str())
    println("ﬁle".to_upper().as_str())
}
'''

FMT_SAMPLE = '''fn main() {
    let a = """
  keep indent
    and {braces}
"""
    let b = r#"
  raw {
    line
"#
    let c = f"val = {1 + 2}"
    println(a)
    println(b)
    println(c.as_str())
}
'''


def main():
    # Validate VS Code TextMate grammar JSON
    with open("editors/vscode-faro/syntaxes/faro.tmLanguage.json", encoding="utf-8") as f:
        json.load(f)

    with tempfile.TemporaryDirectory(prefix="faro_text_test_") as tmp:
        pkg_dir = os.path.join(tmp, "app")
        os.makedirs(os.path.join(pkg_dir, "src"))
        with open(os.path.join(pkg_dir, "faro.toml"), "w", encoding="utf-8") as f:
            f.write(
                '[package]\nname = "text_test"\nversion = "0.1.0"\n\n'
                '[dependencies]\nstd_text = { path = "'
                + os.path.abspath("std/text").replace("\\", "/")
                + '" }\n'
            )
        with open(os.path.join(pkg_dir, "src", "main.faro"), "w", encoding="utf-8") as f:
            f.write(PROGRAM)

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

        want = (
            'n=7 p=Point(x: 3, y: 4) m=Busy("run") lit={ok}\n'
            'plain {n}\n'
            'raw\\n\\t\n'
            'raw "quote" \\x\n'
            'a\n'
            'b\n'
            'STRASSE\n'
            'aé1z\n'
            'FILE\n'
        )
        if rc.stdout != want:
            sys.stderr.write(f"C output mismatch:\nwant:\n{want!r}\ngot:\n{rc.stdout!r}\n")
            return 1
        if rw.stdout != rc.stdout:
            sys.stderr.write(f"WASI output mismatch:\nC:\n{rc.stdout!r}\nWASI:\n{rw.stdout!r}\n")
            return 1

        # Verify `faroc fmt --check` preserves multiline/raw/f-string indentation cleanly
        fmt_file = os.path.join(tmp, "fmt_test.faro")
        with open(fmt_file, "w", encoding="utf-8", newline="\n") as f:
            f.write(FMT_SAMPLE)
        rf = subprocess.run([FAROC, "fmt", "--check", fmt_file], capture_output=True, text=True)
        if rf.returncode != 0:
            sys.stderr.write(f"faroc fmt --check failed:\n{rf.stdout}{rf.stderr}\n")
            return 1

    print("text_test ok (C == WASI + faroc fmt + tmLanguage JSON)")
    return 0


if __name__ == "__main__":
    sys.exit(main())

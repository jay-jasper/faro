#!/usr/bin/env python3
"""wasi_files_test.py <faroc>: files, arguments, clocks and input are the same through C and through WASI."""

import os
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
faroc = str(Path(sys.argv[1]).resolve())
# Which directories the program sees, and by which names, is up to the host.
HOST = """
import { readFileSync } from "node:fs";
import { WASI } from "node:wasi";
const [file, dirs, ...args] = process.argv.slice(1);
const wasi = new WASI({ version: "preview1", args: [file, ...args], env: process.env, preopens: JSON.parse(dirs) });
const host = wasi.getImportObject();
if (process.env.FARO_EARLY) host.wasi_snapshot_preview1.poll_oneoff = () => 0;
const { instance } = await WebAssembly.instantiate(readFileSync(file), host);
process.exitCode = wasi.start(instance);
"""
SMALL = """
fn main() uses [Fs, Io] {
    println(f"{Fs.read_to_string("%s")} {Fs.write("%s", "x")}".as_str())
}
"""


def build(tmp: str, name: str, source: str, *kind: str) -> str:
    (Path(tmp) / f"{name}.faro").write_text(source)
    out = f"{tmp}/{name}{'.wasm' if kind else ''}"
    subprocess.run([faroc, "build", *(kind or ("--check-leaks", "--rt", str(ROOT / "runtime"))), "-o", out, f"{tmp}/{name}.faro"], check=True)
    return out


def run(cmd: list[str], cwd: str) -> tuple[int, bytes, bytes]:
    os.makedirs(cwd)
    env = {**os.environ, "FARO_TEST": "é = 1", "TMPDIR": "/some/where"}
    done = subprocess.run(cmd, cwd=cwd, env=env, input=b"abc one\r\ntwo\n\n" + b"long" * 3000 + b"\nlast", capture_output=True)
    return done.returncode, done.stdout, done.stderr


def host(wasm: str, dirs: str, *args: str) -> list[str]:
    return ["node", "--no-warnings", "--input-type=module", "-e", HOST, "--", wasm, dirs, *args]


with tempfile.TemporaryDirectory() as tmp:
    source = (ROOT / "tools/wasi_files.faro").read_text()
    if os.name == "nt":
        # Node.js cannot list a directory for WASI there.
        source = source.replace("    lists()?\n", "")
    through_c = run([build(tmp, "files", source), "x", "y z", ""], f"{tmp}/c")
    through_wasi = run(host(build(tmp, "files", source, "--emit=wasi"), '{".": "."}', "x", "y z", ""), f"{tmp}/w")
    assert through_c[0] == 1 and through_c == through_wasi, (through_c, through_wasi)

    (Path(tmp) / "seen").mkdir()
    (Path(tmp) / "seen/in").write_text("in it")
    places = [
        ('{"/data": "../seen"}', "/data/in", 'Ok("in it") Ok(())'),
        ('{"/": "../seen/..", "/data": "../seen"}', "/data//in", 'Ok("x") Ok(())'),
        ('{"/": "../seen"}', "in", 'Ok("x") Ok(())'),
        ('{"/data": "../seen"}', "/database/in", "Err(NotFound) Err(NotFound)"),
        ('{"/data": "../seen"}', "in", "Err(NotFound) Err(NotFound)"),
        ("{}", "in", "Err(NotFound) Err(NotFound)"),
        ('{".": "../seen"}', "../w/work/big", "Err(PermissionDenied) Err(PermissionDenied)"),
    ]
    for i, (dirs, path, want) in enumerate(places):
        code, out, err = run(host(build(tmp, f"place{i}", SMALL % (path, path), "--emit=wasi"), dirs), f"{tmp}/p{i}")
        assert code == 0 and out.decode().strip() == want, (dirs, path, out, err)

    # Hosts wake a program a little too early now and then, and this one does not wait at all.
    slept = build(tmp, "slept", """fn main() uses [Clock, Io] {
    let start = Clock.monotonic_ns()
    Clock.sleep_ms(30)
    println((Clock.monotonic_ns() - start >= 30000000).to_string().as_str())
}
""", "--emit=wasi")
    done = subprocess.run(host(slept, "{}"), env={**os.environ, "FARO_EARLY": "1"}, capture_output=True)
    assert done.returncode == 0 and done.stdout == b"true\n", done

    (Path(tmp) / "no.faro").write_text('fn main() uses [Process] {\n    let _ = Process.run("ls", [])\n}\n')
    no = subprocess.run([faroc, "build", "--emit=wasi", "-o", f"{tmp}/no.wasm", f"{tmp}/no.faro"], capture_output=True, text=True)
    assert no.returncode != 0 and "calls `Process.run`, which this backend cannot compile" in no.stderr, no.stderr
    (Path(tmp) / "raw.faro").write_text("fn main() {\n    let _ = __load8(0)\n}\n")
    raw = subprocess.run([faroc, "build", "--emit=wasi", "-o", f"{tmp}/raw.wasm", f"{tmp}/raw.faro"], capture_output=True, text=True)
    assert raw.returncode != 0 and "undefined function '__load8'" in raw.stderr, raw.stderr
print("wasi files ok: same answers as the C build")

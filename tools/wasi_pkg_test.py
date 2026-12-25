#!/usr/bin/env python3
"""wasi_pkg_test.py <faroc> <package>...: runs the @test functions of packages compiled for WASI."""

import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def run(faroc: str, package: Path) -> int:
    manifest = (package / "faro.toml").read_text()
    manifest = re.sub(r'path = "([^"]+)"', lambda m: f'path = "{(package / m[1]).resolve().as_posix()}"', manifest)
    manifest = manifest.replace('kind = "lib"', 'kind = "bin"')
    source = "\n".join(p.read_text() for d in ("src", "tests") for p in sorted((package / d).glob("*.faro")))
    tests = re.findall(r"^@test\nfn (\w+)\(", source, re.M)
    assert tests, f"{package} has no tests"
    calls = "".join(f'    {t}()\n    println("{t}")\n' for t in tests)
    source = source.replace("@test\n", "") + f"\nfn main() {{\n{calls}}}\n"
    with tempfile.TemporaryDirectory() as tmp:
        (Path(tmp) / "src").mkdir()
        (Path(tmp) / "faro.toml").write_text(manifest)
        (Path(tmp) / "src" / "main.faro").write_text(source)
        built = subprocess.run([faroc, "build", "--emit=wasi", "-o", f"{tmp}/out.wasm", tmp], capture_output=True, text=True)
        assert built.returncode == 0, built.stderr
        ran = subprocess.run(
            ["node", "--no-warnings", str(ROOT / "tools/wasi_stress.mjs"), f"{tmp}/out.wasm"],
            capture_output=True,
            text=True,
            cwd=tmp,
            env={**os.environ, "TMPDIR": ".", "FARO_STRESS": "50"},
        )
    assert ran.returncode == 0 and ran.stdout.split() == tests, ran.stdout + ran.stderr
    return len(tests)


if __name__ == "__main__":
    for name in sys.argv[2:]:
        print(f"wasi {name}: {run(sys.argv[1], ROOT / name)} tests passed")

"""Every error and warning of the compiler has a section in spec/errors.md, and its examples do what it says."""
import json
import re
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
FAROC = Path(sys.argv[1] if len(sys.argv) > 1 else ROOT / "build/faroc").resolve()

# A string that begins with a code, but not where the compiler only compares with one.
said = set()
for f in (ROOT / "compiler/faroc/src").glob("*.faro"):
    said |= set(re.findall(r'(?<!starts_with\()"([EW]_[A-Z][A-Z0-9_]+)(?=[":])', f.read_text()))
text = (ROOT / "spec/errors.md").read_text()
sections = dict(re.findall(r"^## ([EW]_\w+)\n(.*?)(?=^## |\Z)", text, re.M | re.S))
assert said == set(sections), f"not explained: {sorted(said - set(sections))}, not in the compiler: {sorted(set(sections) - said)}"


def codes(source, where):
    if where.name.startswith("W_"):
        # So far all warnings are about std/ui.
        where = where.with_suffix("")
        (where / "src").mkdir(parents=True)
        (where / "faro.toml").write_text(f'[package]\nname = "shown"\nversion = "0.1.0"\nkind = "bin"\n\n[dependencies]\nstd_ui = {{ path = "{ROOT.as_posix()}/std/ui" }}\n')
        (where / "src/main.faro").write_text(source)
    else:
        where.write_text(source)
    out = json.loads(subprocess.run([str(FAROC), "check", str(where)], capture_output=True, text=True, timeout=60).stdout)
    return [e["code"] for e in out.get("errors", []) + out.get("warnings", [])]


def wrong(item):
    code, body = item
    blocks = re.findall(r"```(\w+)\n(.*?)```", body, re.S)
    assert len(blocks) == 2, code
    if blocks[0][0] == "text":
        return []
    bad, good = (codes(src, Path(tmp) / f"{code}_{i}.faro") for i, (_, src) in enumerate(blocks))
    return ([f"{code}: the wrong example gives {bad}"] if code not in bad else []) + ([f"{code}: the right example gives {good}"] if good else [])


with tempfile.TemporaryDirectory() as tmp, ThreadPoolExecutor(8) as pool:
    problems = [p for ps in pool.map(wrong, sections.items()) for p in ps]
assert not problems, "\n".join(problems)
shown = subprocess.run([str(FAROC), "explain", "e_await"], capture_output=True, text=True, cwd=ROOT)
assert shown.returncode == 0 and shown.stdout.startswith("E_AWAIT\n") and "nap().await" in shown.stdout, shown
unknown = subprocess.run([str(FAROC), "explain", "E_AWIAT"], capture_output=True, text=True, cwd=ROOT)
assert unknown.returncode == 1 and "E_AWAIT" in unknown.stderr, unknown
print(f"errors: {len(sections)} codes explained, examples checked")

#!/usr/bin/env python3
"""Checks editors/tree-sitter-faro with the `tree-sitter` command: every Faro file here parses without an error, and the
queries for the editors fit the grammar."""
import re
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
FROM = ROOT / "editors" / "tree-sitter-faro"
WORK = ROOT / "build" / "tree-sitter-faro"

if not shutil.which("tree-sitter"):
    print("grammar: no tree-sitter; not tested")
    sys.exit(0)
shutil.rmtree(WORK, ignore_errors=True)
shutil.copytree(FROM, WORK, ignore=shutil.ignore_patterns("node_modules"))


def run(*args):
    return subprocess.run(["tree-sitter", *map(str, args)], cwd=WORK, capture_output=True, text=True)


p = run("generate")
if p.returncode != 0:
    sys.exit(p.stdout + p.stderr)
names = subprocess.run(["git", "ls-files", "*.faro"], cwd=ROOT, capture_output=True, text=True, check=True).stdout.split("\n")
files = sorted(ROOT / n for n in names if n)
(WORK / "files").write_text("".join(f"{f}\n" for f in files))
p = run("parse", "--quiet", "--paths", "files")
wrong = [line for line in (p.stdout + p.stderr).split("\n") if "ERROR" in line or "MISSING" in line]
bad = len(wrong) > 0 or p.returncode != 0
for line in wrong[:60]:
    at = re.search(r"\[(\d+), (\d+)\]", line)
    path = line.split("\t")[0].strip()
    text = Path(path).read_text().split("\n")[int(at[1])] if at and Path(path).is_file() else ""
    print(re.sub(r"\s+", " ", line).replace(f"{ROOT}/", ""), "|", text.strip()[:140])
if p.returncode != 0 and not wrong:
    print(p.stdout + p.stderr)
sample = ROOT / "compiler" / "faroc" / "tests" / "lang" / "trait_types_test.faro"
for query in sorted([*WORK.glob("queries/*.scm"), *(ROOT / "editors/zed-faro/languages/faro").glob("*.scm")]):
    p = run("query", query, sample)
    if p.returncode != 0:
        bad = True
        print(f"{query.relative_to(ROOT)}: {(p.stderr or p.stdout).strip()[-400:]}")
print(f"grammar: {len(files)} files, {len(wrong)} with errors" + (": FAILED" if bad else ": ok"))
sys.exit(bad)

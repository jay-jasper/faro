#!/usr/bin/env python3
"""usage: version_test.py <faroc> <version>. The compiler, its manifest and the editor packages carry that version."""
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
faroc, want = sys.argv[1:]
found = {"faroc --version": subprocess.run([faroc, "--version"], capture_output=True, text=True).stdout.strip().removeprefix("faroc ")}
for name in ["compiler/faroc/faro.toml", "editors/vscode-faro/package.json", "editors/tree-sitter-faro/tree-sitter.json",
             "editors/zed-faro/extension.toml", "editors/zed-faro/Cargo.toml"]:
    found[name] = re.search(r'^\s*"?version"?\s*[=:]\s*"([^"]+)"', (ROOT / name).read_text(), re.M).group(1)
wrong = {name: version for name, version in found.items() if version != want}
sys.exit(f"not {want}: {wrong}" if wrong else print(f"version ok: {want} in {len(found)} places"))

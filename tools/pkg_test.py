#!/usr/bin/env python3
"""A registry in a local git repository: publish, versions, integrity, and hostile manifests."""
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
FAROC = Path(sys.argv[1]).resolve()
WORK = ROOT / "build" / "registry"
# As git comes on Windows: files in a working directory end their lines with CR LF.
CRLF = {"GIT_CONFIG_COUNT": "1", "GIT_CONFIG_KEY_0": "core.autocrlf", "GIT_CONFIG_VALUE_0": "true"}
ENV = {**os.environ, **CRLF, "GIT_AUTHOR_NAME": "faro", "GIT_AUTHOR_EMAIL": "faro@local", "GIT_COMMITTER_NAME": "faro", "GIT_COMMITTER_EMAIL": "faro@local"}


def run(*cmd, cwd=WORK, code=0):
    p = subprocess.run([str(c) for c in cmd], cwd=cwd, env=ENV, capture_output=True, text=True)
    assert (p.returncode == 0) == (code == 0), (cmd, p.returncode, p.stdout, p.stderr)
    return p.stdout + p.stderr


def git(repo, *args):
    return run("git", "-C", repo, *args)


def empty_cache(path):
    """Git makes files that are read-only, which Windows does not remove."""
    if path.exists():
        for p in path.rglob("*"):
            p.chmod(0o755 if p.is_dir() else 0o644)
        shutil.rmtree(path)


def write(path, text):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text)


def package(name, version, code, deps="", sub="."):
    """A commit with this version in the repository of the package."""
    repo = WORK / name
    if not repo.exists():
        repo.mkdir()
        git(repo, "init", "--quiet")
        git(repo, "remote", "add", "origin", repo)
    write(repo / sub / "faro.toml", f'[package]\nname = "{name}"\nversion = "{version}"\n\n[dependencies]\n{deps}')
    write(repo / sub / "src" / "lib.faro", code)
    git(repo, "add", ".")
    git(repo, "commit", "--quiet", "-m", version)
    code_file = repo / sub / "src" / "lib.faro"
    code_file.unlink()
    git(repo, "checkout", "--quiet", "--", ".")
    assert b"\r\n" in code_file.read_bytes()


def publish(name, sub=".", code=0):
    return run(FAROC, "pkg", "publish", WORK / "registry", WORK / name / sub, code=code)


def app(deps, code="", registry="../registry"):
    write(WORK / "app" / "faro.toml", f'[package]\nname = "app"\nversion = "0.1.0"\n\n[registry]\nurl = "{registry}"\n\n[dependencies]\n{deps}')
    if code:
        write(WORK / "app" / "src" / "main.faro", code)


def run_app(code=0):
    return run(FAROC, "run", "--rt", ROOT / "runtime", ".", cwd=WORK / "app", code=code)


def fn(name, value):
    return f"pub fn {name}() -> i64 {{\n    return {value}\n}}\n"


empty_cache(WORK)
(WORK / "registry").mkdir(parents=True)
git(WORK / "registry", "init", "--quiet")
git(WORK / "registry", "commit", "--quiet", "--allow-empty", "-m", "start")

for version, value in (("1.0.0", 100), ("1.2.0", 120), ("1.3.0", 130), ("2.0.0", 200)):
    package("low", version, fn("low", value), sub="pkg")
    publish("low", "pkg")
assert "never changes" in publish("low", "pkg", code=1)
MID_REG = '\n[registry]\nurl = "../registry"\n'
package("mid", "0.3.1", "pub fn mid() -> i64 {\n    return low() + 1\n}\n", 'low = "1.2"\n' + MID_REG)
publish("mid")

MAIN = "fn main() uses [Io, Alloc] {\n    println((mid() + low() * 1000).to_string().as_str())\n}\n"
# `mid` needs 1.2 and the program 1.0: one `low`, the lowest that is enough for both.
app('low = "1.0"\nmid = { version = "0.3", allow_caps = [] }\n', MAIN)
assert run_app() == "120121\n"
run(FAROC, "pkg", "lock", ".", cwd=WORK / "app")
lock = (WORK / "app" / "faro.lock").read_text()
assert 'source = "../registry#low@1.2.0"' in lock and 'source = "../registry#mid@0.3.1"' in lock, lock

# Without the registry and the repositories a frozen build still works, and gives the same.
for name in ("low", "registry"):
    (WORK / name).rename(WORK / f"{name}.away")
run(FAROC, "build", "--frozen", "--rt", ROOT / "runtime", "-o", "app", ".", cwd=WORK / "app")
assert run(WORK / "app" / "app") == "120121\n"
for name in ("low", "registry"):
    (WORK / f"{name}.away").rename(WORK / name)

# `fmt` leaves fetched code alone; the commands that only read stop if a dependency is missing.
cached = WORK / "app" / ".faro_cache" / "pkgs" / "low-1.2.0" / "pkg" / "src" / "lib.faro"
before = cached.read_text()
run(FAROC, "fmt", ".", cwd=WORK / "app")
assert cached.read_text() == before


def editor_says():
    """The diagnostics for the program, from the language server."""
    main = WORK / "app" / "src" / "main.faro"
    asks = [
        {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}},
        {"jsonrpc": "2.0", "method": "textDocument/didOpen", "params": {"textDocument": {"uri": main.as_uri(), "languageId": "faro", "version": 1, "text": main.read_text()}}},
        {"jsonrpc": "2.0", "id": 2, "method": "shutdown"},
        {"jsonrpc": "2.0", "method": "exit"},
    ]
    data = b"".join(b"Content-Length: %d\r\n\r\n%s" % (len(b), b) for b in (json.dumps(a).encode() for a in asks))
    out = subprocess.run([str(FAROC), "lsp"], input=data, capture_output=True, timeout=60).stdout.decode()
    return out[out.index("publishDiagnostics"):]


assert '"diagnostics":[]' in editor_says()
cache = WORK / "app" / ".faro_cache"
cache.rename(WORK / "cache.away")
assert "run `faroc check`" in editor_says() and not cache.exists()
(WORK / "registry").rename(WORK / "registry.away")
for command in ("audit", "verify", "doc", "fmt"):
    assert "git clone failed" in run(FAROC, command, ".", cwd=WORK / "app", code=1), command
(WORK / "registry.away").rename(WORK / "registry")
empty_cache(cache)
(WORK / "cache.away").rename(cache)

# A changed file in the cache does not match the registry.
good = cached.read_text()
cached.write_text(good.replace("120", "666"))
assert "is not what the registry has" in run_app(code=1)
cached.write_text(good)
# The same if the entry in the registry is about other code.
index = WORK / "registry" / "index" / "low"
text = index.read_text()
index.write_text(text.replace(text.split("\n")[1].split()[2], "0" * 64))
git(WORK / "registry", "commit", "--quiet", "-am", "bad hash")
empty_cache(WORK / "app" / ".faro_cache")
assert "expected sha256 0000" in run_app(code=1)
git(WORK / "registry", "revert", "--no-edit", "HEAD")
empty_cache(WORK / "app" / ".faro_cache")

# Two versions that do not fit each other.
app('low = "2.0"\nmid = "0.3"\n')
out = run_app(code=1)
assert "this package needs 'low' 2.0.0, and mid needs 1.2" in out, out
app('low = "3.0"\n')
assert "no version of 'low' that is enough for 3.0" in run_app(code=1)

# add, update, search, yank
app("")
assert 'low = "2.0.0"' in run(FAROC, "pkg", "add", "low", cwd=WORK / "app")
assert 'low = "1.2.0"' in run(FAROC, "pkg", "add", "low@1.1", cwd=WORK / "app")
run(FAROC, "pkg", "add", "mid", cwd=WORK / "app")
manifest = (WORK / "app" / "faro.toml").read_text()
assert manifest.count("low =") == 1 and 'low = "1.2.0"\n' in manifest and 'mid = "0.3.1"\n' in manifest, manifest
run(FAROC, "pkg", "yank", WORK / "registry", "low", "1.3.0")
run(FAROC, "pkg", "update", cwd=WORK / "app")
assert 'low = "1.2.0"\n' in (WORK / "app" / "faro.toml").read_text()
package("low", "1.4.0", fn("low", 140), sub="pkg")
publish("low", "pkg")
assert 'low = "1.4.0"' in run(FAROC, "pkg", "update", cwd=WORK / "app")
assert run_app() == "140141\n"
assert run(FAROC, "pkg", "search", "lo", cwd=WORK / "app") == "low 2.0.0\n"

# What may not be published.
write(WORK / "low" / "pkg" / "src" / "lib.faro", fn("low", 1))
assert "commit the package first" in publish("low", "pkg", code=1) or "never changes" in publish("low", "pkg", code=1)
package("local", "1.0.0", fn("f", 1), 'low = { path = "../low/pkg" }\n')
assert "has no version" in publish("local", code=1)
package("wrong", "1.0.0", "pub fn f() -> i64 {\n    return true\n}\n")
assert "E_RET_MISMATCH" in publish("wrong", code=1)

# A manifest from somebody else cannot run commands.
mark = WORK / "owned"
for url in (f"ext::sh -c touch% {mark}", f"--upload-pack=touch {mark}"):
    app(f'evil = {{ git = "{url}" }}\n')
    assert "git clone failed" in run_app(code=1)
    app('low = "1.0"\n', registry=url)
    assert "git clone failed" in run_app(code=1)
app(f'evil = {{ git = "../low", rev = "--upload-pack=touch {mark}" }}\n')
assert "starts with '-'" in run_app(code=1)
assert not mark.exists()

# Another revision of a git dependency is other code.
revs = git(WORK / "mid", "log", "--format=%H").split()
write(WORK / "plain" / "faro.toml", '[package]\nname = "plain"\nversion = "1.0.0"\n')
for value in (1, 2):
    write(WORK / "plain" / "src" / "lib.faro", fn("plain", value))
    if value == 1:
        git(WORK / "plain", "init", "--quiet")
    git(WORK / "plain", "add", ".")
    git(WORK / "plain", "commit", "--quiet", "-m", str(value))
new, old = git(WORK / "plain", "log", "--format=%H").split()
for rev, value in ((old, 1), (new, 2)):
    app(f'plain = {{ git = "../plain", rev = "{rev}" }}\n', "fn main() uses [Io, Alloc] {\n    println(plain().to_string().as_str())\n}\n")
    assert run_app() == f"{value}\n"

# One file of a package stands for the package: its other files and dependencies come along, its other tests do not.
one = WORK / "one"
write(one / "faro.toml", '[package]\nname = "one"\nversion = "0.1.0"\n\n[dependencies]\nplain = { path = "../plain" }\n')
write(one / "src" / "main.faro", "fn main() uses [Io, Alloc] {\n    println((plain() + more()).to_string().as_str())\n}\n")
write(one / "src" / "more.faro", "fn more() -> i64 {\n    return 40\n}\n")
for name, value in (("good", 40), ("bad", 41)):
    write(one / "tests" / f"{name}_test.faro", f"@test\nfn test_{name}() {{\n    println(\"{name}\")\n    assert(more() == {value})\n}}\n")
for where, start in ((one, ""), (one / "src", "../"), (WORK, "one/")):
    assert run(FAROC, "run", "--rt", ROOT / "runtime", f"{start}src/main.faro", cwd=where) == "42\n"
    assert '"ok":true' in run(FAROC, "check", f"{start}src/more.faro", cwd=where).replace(" ", "")
    assert '"ok":true' in run(FAROC, "check", f"{start}tests/good_test.faro", cwd=where).replace(" ", "")
    run(FAROC, "test", "--rt", ROOT / "runtime", f"{start}tests/good_test.faro", cwd=where)
    run(FAROC, "test", "--rt", ROOT / "runtime", f"{start}tests/bad_test.faro", cwd=where, code=1)
print("registry: ok")

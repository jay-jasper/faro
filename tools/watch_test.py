#!/usr/bin/env python3
"""Coverage, profile and debugger, each on a small program. The debugger part needs lldb or gdb."""
import os
import re
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
FAROC = Path(sys.argv[1]).resolve()
WORK = ROOT / "build" / "watch"

LIB = """pub fn grade(n: i64) -> str {
    if n > 90 {
        return "a"
    } else if n > 50 {
        return "b"
    }
    return "c"
}

pub fn never(n: i64) -> i64 uses [Alloc] {
    let a = n + 1
    let f = |x: i64| x + a

    return f(a)
}

pub fn twice<T>(x: T) -> T {
    return x
}
"""
TESTS = """@test
fn test_grade() {
    assert(grade(95) == "a")
    assert(grade(10) == "c")
    assert(twice(3) == 3)
    assert(twice("x") == "x")
}
"""
HOT = """fn spin(n: i64) -> i64 {
    let mut h: i64 = 7
    for i in 0..n {
        h = (h * 31 + i) % 1000003
    }
    return h
}

fn outer(n: i64) -> i64 {
    return spin(n) + 1
}

fn main() uses [Io, Async, Alloc] {
    let mut a: i64 = 0
    let mut b: i64 = 0
    task.scope(|s| {
        s.spawn_parallel(|| { a = spin(100000000) })
        b = outer(100000000)
    })
    println(if a + 1 == b { "same" } else { "different" })
    Io.exit(3)
}
"""
BUGGY = """struct Pt { x: i64, name: String }

enum Tree { Leaf(i64), Node(Vec<Tree>), Empty }

fn work(p: Pt, inout n: i64) -> i64 {
    let words: Vec<String> = ["ab".to_string(), "c".to_string()]
    let part: str = words[0].as_str()
    let some: Option<Vec<u8>> = Some([1, 2])
    let none: Option<i64> = None
    let good: Result<i64, String> = Ok(4)
    let bad: Result<i64, String> = Err("no".to_string())
    let tree = Tree.Node([Tree.Leaf(1), Tree.Empty])
    let both = (true, 2.5)
    let mut ages: Map<String, i64> = Map.new()
    let _ = ages.insert("eve", 41)
    let sign = 'q'
    let mut total: i64 = n
    for w in words {
        total = total + i64.from_usize(w.len())
    }
    let late = total
    n = late + p.x + i64.from_usize(ages.len()) + i64.from_usize(part.len())
    return n
}

fn main() uses [Io, Alloc] {
    let mut start: i64 = 5
    println(work(Pt(x: 3, name: "pt".to_string()), inout start).to_string().as_str())
}
"""
WANT = {
    "p": 'Pt = Pt(x: 3, name: "pt")', "n": "i64 = 5", "words": 'Vec<String> = ["ab", "c"]', "part": 'str = "ab"',
    "some": "Option<Vec<u8>> = Some([1, 2])", "none": "Option<i64> = None", "good": "Result<i64, String> = Ok(4)",
    "bad": 'Result<i64, String> = Err("no")', "tree": "Tree = Tree.Node([Tree.Leaf(1), Tree.Empty])",
    "both": "(bool, f64) = (true, 2.5)", "ages": 'Map<String, i64> = {"eve": 41}', "sign": "char = 'q'",
    "total": "i64 = 5", "w": 'String = "ab"',
}


def run(*cmd, code=0, **kw):
    p = subprocess.run([str(c) for c in cmd], capture_output=True, text=True, cwd=WORK, **kw)
    assert p.returncode == code, (cmd, p.returncode, p.stdout, p.stderr)
    return p


def test_full_stack():
    head = "fn deep(n: i64) -> i64 {\n    if n == 0 { return 0 }\n    return 1 + deep(n - 1)\n}\n"
    wait = "fn late(n: i64) -> i64 uses [Async, Clock] {\n    Clock.sleep_ms(1).await\n    return deep(n)\n}\n"
    print_t = "println(t.to_string().as_str())"
    for name, main in (
        ("main", "let mut t = deep(100000)\nPRINT\nt = deep(100000000)\nPRINT"),
        ("thread", "let mut t = 0\ntask.scope(|s| { s.spawn_parallel(|| { t = deep(20000) }) })\nPRINT\ntask.scope(|s| { s.spawn_parallel(|| { t = deep(100000000) }) })\nPRINT"),
        ("task", "let mut t = 0\ntask.scope(|s| { s.spawn(|| { t = late(5000).await }) })\nPRINT\ntask.scope(|s| { s.spawn(|| { t = late(100000000).await }) })\nPRINT"),
    ):
        (WORK / f"full_{name}.faro").write_text(head + wait + "fn main() {\n" + main.replace("PRINT", print_t) + "\n}\n")
        p = run(FAROC, "run", "--rt", ROOT / "runtime", f"full_{name}.faro", code=101)
        assert p.stdout.count("\n") == 1 and "faro trap [stack]" in p.stderr, (name, p)


def test_coverage():
    (WORK / "src").mkdir()
    (WORK / "tests").mkdir()
    (WORK / "faro.toml").write_text('[package]\nname = "watch"\nversion = "0.1.0"\n')
    (WORK / "src" / "lib.faro").write_text(LIB)
    (WORK / "tests" / "t.faro").write_text(TESTS)
    out = run(FAROC, "test", "--rt", ROOT / "runtime", "--coverage=cov.info", ".").stdout
    assert "src/lib.faro  not run: 5, 11-14\n" in out and "of lines (5 of 9)" in out, out
    lines = (WORK / "cov.info").read_text().split("\n")
    assert lines[0] == "SF:src/lib.faro" and "DA:2,2" in lines and "DA:5,0" in lines and "LF:9" in lines, lines
    # A failing test still gives the coverage, and `--json` keeps the standard output for the result.
    (WORK / "tests" / "t.faro").write_text(TESTS.replace('grade(10) == "c"', 'grade(10) == "z"'))
    p = run(FAROC, "test", "--rt", ROOT / "runtime", "--json", "--coverage", ".", code=101)
    assert "coverage: " in p.stderr and "coverage" not in p.stdout, p


def test_run_uses_the_terminal():
    """`faroc run` passes the input on, and the output comes while the program runs."""
    (WORK / "echo.faro").write_text("""fn main() uses [Io, Alloc] {
    println("ready")
    match Io.read_line() {
        Some(line) => println(line.as_str()),
        None => println("nothing"),
    }
}
""")
    p = subprocess.Popen([FAROC, "run", "--rt", ROOT / "runtime", "echo.faro"], cwd=WORK, text=True, stdin=subprocess.PIPE, stdout=subprocess.PIPE)
    p.stdin.write("hello\n")
    p.stdin.flush()
    assert p.stdout.read() == "ready\nhello\n"
    assert p.wait() == 0


def test_profile():
    (WORK / "hot.faro").write_text(HOT)
    p = run(FAROC, "run", "--rt", ROOT / "runtime", "--profile=stacks.txt", "hot.faro", code=3)
    assert p.stdout == "same\n", p.stdout
    rows = [r.split() for r in p.stderr.split("\n") if "%" in r]
    assert rows[0][2] == "spin" and float(rows[0][0][:-1]) > 90, p.stderr
    stacks = dict(r.rsplit(" ", 1) for r in (WORK / "stacks.txt").read_text().splitlines())
    here, there = (sum(int(n) for s, n in stacks.items() if s.endswith(end)) for end in ("main;outer;spin", ":17;spin"))
    # The same work in two threads.
    assert min(here, there) > 0.4 * max(here, there) > 4, stacks


def test_debugger(name):
    (WORK / "buggy.faro").write_text(BUGGY)
    line = BUGGY.split("\n").index("        total = total + i64.from_usize(w.len())") + 1
    run(FAROC, "build", "--rt", ROOT / "runtime", "--debug", "-o", "buggy", "buggy.faro")
    is_gdb = name == "gdb"
    load = f"source {ROOT.as_posix()}/runtime/faro_gdb.py" if is_gdb else f"command script import {ROOT.as_posix()}/runtime/faro_lldb.py"
    # In a file, since a gdb for Windows can lose the quotes of its arguments.
    (WORK / "steps").write_text("\n".join([load, f"b buggy.faro:{line}", "run", "locals", "locals words", "bt", "kill"]) + "\n")
    cmd = [name, *(["-q", "-batch", "-x"] if is_gdb else ["-b", "-s"]), "steps", "./buggy"]
    p = subprocess.run(cmd, capture_output=True, text=True, cwd=WORK)
    if "not in executable format" in p.stderr:
        print(f"watch: {name} is for another processor; not tested")
        return
    assert p.returncode == 0, p
    got = dict(r.split(": ", 1) for r in p.stdout.split("\n") if ": " in r and " = " in r and r.split(": ")[0] in WANT)
    if not re.search(r"^Breakpoint 1(\.\d+)?, " if is_gdb else "stop reason = breakpoint", p.stdout, re.M):
        assert "breakpoint" in p.stdout.lower(), p
        print(f"watch: {name} may not run programs here; debugger not tested\n" + p.stderr)
        return
    assert got == WANT, "\n".join(f"{k}: {got.get(k)}" for k in WANT if got.get(k) != WANT[k]) + p.stdout
    for at in (line, BUGGY.count("\n") - 1):
        assert re.search(rf"at (\S*/)?buggy\.faro:{at}\b", p.stdout), p.stdout


shutil.rmtree(WORK, ignore_errors=True)
WORK.mkdir(parents=True)
test_coverage()
test_run_uses_the_terminal()
test_full_stack()
test_profile()
# The lldb of FreeBSD knows Lua only.
PYTHON = {"lldb": ["-b", "-o", "script import sys"], "gdb": ["-batch", "-ex", "python import sys"]}
debuggers = [d for d in PYTHON if shutil.which(d) and (p := subprocess.run([d, *PYTHON[d]], capture_output=True, text=True)).returncode == 0 and "rror" not in p.stderr]
for d in debuggers:
    test_debugger(d)
print(f"watch: debuggers tested: {', '.join(debuggers) or 'none'}")
print("watch: ok")

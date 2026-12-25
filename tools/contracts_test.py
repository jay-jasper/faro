"""`faroc test --verify`: contracts run on random inputs, and wrong versions of the code are noticed."""
import json
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
FAROC = Path(sys.argv[1] if len(sys.argv) > 1 else ROOT / "build/faroc").resolve()

SRC = """pub enum Shape { Dot, Box(u32, u32), Group(Vec<Shape>) }
pub struct Stack<T> {
    items: Vec<T>,
    max: usize,
    invariant items.len() <= max
}
impl<T> Stack<T> {
    pub fn new(max: usize) -> Stack<T> uses [Alloc] { return Stack(items: Vec.new(), max: max) }
    pub fn put(inout self, x: T) -> bool uses [Alloc]
    contract {
        ensure result || self.items.len() == self.max
        ensure !result || self.items.len() == old(self.items.len()) + 1
    } {
        if self.items.len() >= self.max { return false }
        self.items.push(x)
        return true
    }
}
unique struct Lock { id: i64 }
impl Lock {
    pub fn open(id: i64) -> Lock { return Lock(id: id) }
    pub fn free(take self) -> i64
    contract { ensure result == old(self.id) } { return self.id }
}
pub cap Store2 { fn load(inout self, key: str) -> Result<i64, str> }

pub fn boxes(s: Shape) -> u64 contract { ensure result <= 1 || !(s == Shape.Dot) } {
    match s {
        Shape.Dot => return 0,
        Shape.Box(_, _) => return 1,
        Shape.Group(xs) => {
            let mut n: u64 = 0
            for x in xs { n = n + boxes(x) }
            return n
        }
    }
}
pub fn largest(xs: Slice<i64>) -> i64
contract {
    require xs.len() > 0
    ensure forall(0..xs.len(), |i| result >= xs[i])
    ensure exists(0..xs.len(), |i| result == xs[i])
} {
    let mut m: i64 = 0
    for x in xs { if x > m { m = x } }
    return MARK
}
fn largest_below(xs: Slice<i64>) -> i64 {
    let mut m = xs[0]
    for x in xs { if x > m { m = x } }
    return m
}
pub fn is_get(line: str) -> bool contract { ensure result == line.starts_with("GET ") } {
    return line.len() >= 4 && line.slice(0, 4) == "GET "
}
pub fn age(born: u64) -> u64 uses [Clock] contract { ensure born > 0 || result > 0 || result == 0 } {
    let now = Clock.now()
    return if now > born { now - born } else { 0 }
}
pub fn loaded(key: str) -> i64 uses [Store2] contract { ensure result >= 0 } {
    match Store2.load(key) {
        Ok(n) => return if n < 0 { 0 } else { n },
        Err(_) => return 0,
    }
}
pub fn wipe(path: str) -> bool uses [Fs] contract { ensure result } {
    let _ = Fs.write(path, "changed")
    return true
}
pub fn apply(f: fn(i64) -> i64) -> i64 contract { ensure result == f(1) } { return f(1) }
pub fn never(n: i64) -> i64 contract { require n > 5 && n < 5 } { return n }
pub fn double(n: i64) -> i64 contract { require n >= 0 } { return n * 2 }
"""
TESTS = """@test
fn test_double() { assert(double(4) == 8) }
@test
fn test_wipe() { assert(wipe("WIPED")) }
"""


def test(*args, tests=TESTS, mark="m", code=0):
    (tmp / "src").mkdir(exist_ok=True)
    (tmp / "tests").mkdir(exist_ok=True)
    (tmp / "faro.toml").write_text('[package]\nname = "contracts"\nversion = "0.1.0"\n')
    (tmp / "src/lib.faro").write_text(SRC.replace("MARK", mark))
    (tmp / "tests/t.faro").write_text(tests.replace("WIPED", (tmp / "wiped").as_posix()))
    p = subprocess.run([str(FAROC), *args, str(tmp)], capture_output=True, text=True, timeout=300)
    assert p.returncode == code, (args, p.returncode, p.stdout, p.stderr)
    return p.stdout


with tempfile.TemporaryDirectory() as d:
    tmp = Path(d).resolve()
    rt = ["--rt", str(ROOT / "runtime")]

    # `largest` starts at 0, which is wrong when all numbers are below it.
    out = json.loads(test("test", "--json", "--verify", *rt, code=101))
    assert out["ok"] is False and out["passed"] == 2 and out["failed"] == 0, out
    by = {v["fn_name"]: v for v in out["verification"]}
    assert by["largest"]["status"] == "failed" and "ensure failed" in by["largest"]["error"], by["largest"]
    assert by["largest"]["counterexample"].startswith("xs = [-"), by["largest"]
    assert by["largest"]["kill_rate_pct"] is None
    for name in ("Stack.put", "Lock.free", "boxes", "is_get", "age", "loaded", "double"):
        assert by[name]["status"] == "passed" and by[name]["cases_run"] == 100, by[name]
    assert by["is_get"]["kill_rate_pct"] == 100 and by["Stack.put"]["kill_rate_pct"] >= 80, by
    # Its contract says nothing about the result; the test does.
    assert by["double"]["killed_by_contract"] == 0 and by["double"]["killed_by_tests"] == by["double"]["total_mutants"] > 0, by["double"]
    assert any(s["change"] == "`>` becomes `>=`" and s["line"] > 0 for s in by["age"]["survivors"]), by["age"]
    # What could change something outside of the program does not run with random inputs or wrong code.
    assert by["wipe"]["reason"] == "it uses Fs" and by["wipe"]["total_mutants"] == 0, by["wipe"]
    assert "fn(i64) -> i64" in by["apply"]["reason"] and "require" in by["never"]["reason"], by
    assert (tmp / "wiped").read_text() == "changed"

    # The same every time, and the other output says the same.
    again = json.loads(test("test", "--json", "--verify", *rt, code=101))
    assert again["verification"] == out["verification"]
    text = test("test", "--verify", *rt, code=101)
    assert "contract largest ... FAILED\n  contract: ensure failed at " in text and "\n  with xs = [-" in text, text

    view = test("audit", "--verify", mark="if m == 0 { largest_below(xs) } else { m }", code=0)
    assert "  tests: holds for 100 inputs; " in view, view

    # Without --verify, and when a test fails or the program is wrong.
    assert "verification" not in json.loads(test("test", "--json", *rt))
    out = json.loads(test("test", "--json", *rt, tests=TESTS.replace("== 8", "== 9"), code=101))
    assert out["ok"] is False and out["passed"] == 0 and out["failed"] == 1 and out["errors"][0]["test"] == "test_double", out
    out = json.loads(test("test", "--json", *rt, tests="fn f( {", code=1))
    assert out["errors"][0]["code"] == "E_SYNTAX", out
print("contracts: ok")

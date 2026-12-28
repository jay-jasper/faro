#!/usr/bin/env python3
"""Talks to `faroc lsp` as an editor does: members by type, jumps into another package, and renames that
leave other things of the same name alone, help with arguments, symbols, and what each name is."""
import json
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
FAROC = Path(sys.argv[1]).resolve()
# Editors write the space as %20.
WORK = ROOT / "build" / "lsp test"

SHAPES = """pub struct Point { pub x: i64, pub y: i64 }

pub enum Shape { Dot(Point), Empty }

impl Point {
    pub fn origin() -> Point { return Point(x: 0, y: 0) }
    pub fn norm(self) -> i64 { return self.x * self.x + self.y * self.y }
}
"""
# `x` is a parameter, a local variable, and a field of two structs.
APP = """struct Pixel { x: i64 }

fn area(s: Shape) -> i64 {
    match s {
        Shape.Dot(p) => return p.norm(),
        Shape.Empty => return 0,
    }
}

fn far(p: Point, x: i64) -> i64 {
    let names: Vec<String> = ["a".to_string()]
    let q = Point(x: x, y: 2)
    let first = names[0].as_str()
    let mut px = Pixel(x: 7)
    px.x = px.x + area(Shape.Dot(q)) + area(Shape.Empty)
    return p.x + q.norm() + x + px.x + i64.from_usize(first.len())
}

fn other() -> i64 {
    let mut x: i64 = 1
    x = x + 1
    let add = |a: i64, x: i64| a + x
    return add(x, 2)
}

pub fn main() uses [Io] {
    println(if far(Point.origin(), 3) > other() { "a" } else { "b" })
}
"""


def setup():
    shutil.rmtree(WORK, ignore_errors=True)
    for name, deps, src in (("shapes", "", SHAPES), ("app", '\n[dependencies]\nshapes = { path = "../shapes" }\n', APP)):
        (WORK / name / "src").mkdir(parents=True)
        (WORK / name / "faro.toml").write_text(f'[package]\nname = "{name}"\nversion = "0.1.0"\n{deps}')
        (WORK / name / "src" / ("lib.faro" if name == "shapes" else "main.faro")).write_text(src)


APP_URI = (WORK / "app/src/main.faro").as_uri()
SHAPES_URI = (WORK / "shapes/src/lib.faro").as_uri()


def session(requests, text=APP, uri=APP_URI):
    """Opens `text` and sends (method, line, column, extra) requests; returns their results."""
    msgs = [{"id": 0, "method": "initialize", "params": {}},
            {"method": "textDocument/didOpen", "params": {"textDocument": {"uri": uri, "languageId": "faro", "version": 1, "text": text}}}]
    for i, (method, line, col, extra) in enumerate(requests):
        msgs.append({"id": i + 1, "method": method if "/" in method and "semantic" not in method else f"textDocument/{method}",
                     "params": {"textDocument": {"uri": uri}, "position": {"line": line, "character": col}, **extra}})
    msgs += [{"id": 999, "method": "shutdown"}, {"method": "exit"}]
    data = b""
    for m in msgs:
        body = json.dumps({"jsonrpc": "2.0", **m}).encode()
        data += b"Content-Length: %d\r\n\r\n" % len(body) + body
    p = subprocess.run([FAROC, "lsp"], input=data, capture_output=True, cwd=ROOT)
    assert p.returncode == 0, p.stderr.decode()
    out, results = p.stdout, {}
    while out:
        head, _, rest = out.partition(b"\r\n\r\n")
        n = int(head.split(b":")[1])
        m = json.loads(rest[:n])
        out = rest[n:]
        if m.get("method") == "textDocument/publishDiagnostics":
            results["diagnostics"] = m["params"]["diagnostics"]
        elif "id" in m:
            results[m["id"]] = m["result"]
    return [results["diagnostics"], *(results[i + 1] for i in range(len(requests)))]


def at(text, before, word, nth=0):
    """Line and column of the nth `word` in the first line that contains `before`."""
    for n, line in enumerate(text.split("\n")):
        if before in line:
            col = -1
            for _ in range(nth + 1):
                col = line.index(word, col + 1)
            return n, col
    raise AssertionError(before)


def labels(items):
    return {i["label"]: i.get("detail") for i in items}


def complete(line, text=APP):
    """Completion at the end of `line`, which stands in place of `return p.x ...` in `far`."""
    lines = text.split("\n")
    n = next(i for i, t in enumerate(lines) if "return p.x" in t)
    lines[n] = line
    typed = line.split("\n")
    return labels(session([("completion", n + len(typed) - 1, len(typed[-1]), {})], "\n".join(lines))[1])


def renamed(before, word, nth=0, new="zz", text=APP, uri=APP_URI):
    """The files after a rename, by address."""
    res = session([("rename", *at(text, before, word, nth), {"newName": new})], text, uri)[1]
    if res is None:
        return None
    out = {}
    for u, edits in res["changes"].items():
        lines = {APP_URI: APP, SHAPES_URI: SHAPES, uri: text}[u].split("\n")
        for e in sorted(edits, key=lambda e: (e["range"]["start"]["line"], -e["range"]["start"]["character"])):
            s, t = e["range"]["start"], e["range"]["end"]
            lines[s["line"]] = lines[s["line"]][:s["character"]] + e["newText"] + lines[s["line"]][t["character"]:]
        out[u] = "\n".join(lines)
    return out


setup()
hover = session([("hover", *at(APP, "return p.x", "norm"), {}), ("hover", *at(APP, "return p.x", "first"), {}),
                 ("hover", *at(APP, "return p.x", "p.x", 0)[:1], at(APP, "return p.x", "p.x")[1] + 2, {}),
                 ("hover", *at(APP, "return p.x", "len"), {}),
                 ("definition", *at(APP, "return p.x", "norm"), {}), ("definition", *at(APP, "return p.x", "first"), {}),
                 ("definition", at(APP, "return p.x", "p.x")[0], at(APP, "return p.x", "p.x")[1] + 2, {}),
                 ("definition", *at(APP, "println", "origin"), {}), ("definition", *at(APP, "x = x + 1", "x"), {})])
assert hover[0] == [], hover[0]
texts = [h["contents"]["value"] for h in hover[1:5]]
assert "pub fn Point.norm(self) -> i64" in texts[0], texts[0]
assert "let first: str" in texts[1], texts[1]
assert "Point.x: i64" in texts[2], texts[2]
assert "str.len() -> usize" in texts[3], texts[3]
places = [(d["uri"], d["range"]["start"]["line"], d["range"]["start"]["character"]) for d in hover[5:]]
assert places == [(SHAPES_URI, *at(SHAPES, "fn norm", "norm")), (APP_URI, *at(APP, "let first", "first")),
                  (SHAPES_URI, *at(SHAPES, "pub struct Point", "x")), (SHAPES_URI, *at(SHAPES, "fn origin", "origin")),
                  (APP_URI, *at(APP, "let mut x", "x"))], places

# The type that a trait leaves open goes by its name in the source.
OPEN = """trait Source {
    type Item
    fn next(inout self) -> Option<Self.Item>
}
fn all<S: Source, const N: usize>(s: S, k: [i64; N]) -> Vec<S.Item> uses [Alloc] {
    let mut from = s
    let mut out: Vec<S.Item> = []
    for x in from { out.push(x) }
    let size = N
    assert(size == N)
    return out
}
"""
got = session([("hover", *at(OPEN, "for x", "x"), {}), ("hover", *at(OPEN, "let mut out", "out"), {}),
               ("hover", *at(OPEN, "let size", "size"), {}), ("hover", *at(OPEN, "fn all", "all"), {}),
               ("completion", *at(OPEN, "for x", "push"), {})], OPEN)
assert got[0] == [], got[0]
texts = [h["contents"]["value"] for h in got[1:5]]
assert "let x: S.Item" in texts[0] and "let out: Vec<S.Item>" in texts[1] and "let size: usize" in texts[2], texts
assert "fn all<S: Source, const N: usize>(s: S, k: [i64; N]) -> Vec<S.Item>" in texts[3], texts
assert labels(got[5])["push"] == "(S.Item)", got[5]

# Lines as they are while someone types them; most break the syntax.
got = complete("    return p.")
assert got.keys() == {"x", "y", "norm"} and got["x"] == "i64", got
assert complete("    if p.").keys() == {"x", "y", "norm"}
assert complete("    let z = far(p, q.no").keys() == {"x", "y", "norm"}
got = complete("    names[0].")
assert got["byte_at"] == "(usize) -> u8" and "push" not in got, got
got = complete("    names.")
assert got["pop"] == "() -> Option<String>" and got["push"] == "(String)" and "x" not in got, got
assert complete("    let s = Shape.").keys() == {"Dot", "Empty"}
assert "origin" in complete("    let s = Point."), complete("    let s = Point.")
got = complete("    let s = fi")
assert got["first"] == "str" and got["names"] == "Vec<String>" and "add" not in got and "far" in got, got

# Lines before it are not finished either.
got = complete("    names.\n    p.")
assert got.keys() == {"x", "y", "norm"}, got
got = complete("    let a = far(\n    names.\n    p.")
assert got.keys() == {"x", "y", "norm"}, got

# The local x in `other`: not the closure's own, which a rename keeps apart by renaming it alike.
got = renamed("let mut x", "x")[APP_URI]
assert got == APP.replace("""    let mut x: i64 = 1
    x = x + 1
    let add = |a: i64, x: i64| a + x
    return add(x, 2)""", """    let mut zz: i64 = 1
    zz = zz + 1
    let add = |a: i64, zz: i64| a + zz
    return add(zz, 2)"""), got
# The parameter x of `far`, but not the fields.
got = renamed("fn far", "x: i64")[APP_URI]
assert got == APP.replace("fn far(p: Point, x: i64)", "fn far(p: Point, zz: i64)").replace("Point(x: x,", "Point(x: zz,").replace("q.norm() + x +", "q.norm() + zz +"), got
# The field x of Point, in both packages, but not that of Pixel.
got = renamed("q.norm() + x", "x")
assert got == {APP_URI: APP.replace("Point(x: x,", "Point(zz: x,").replace("return p.x", "return p.zz"),
               SHAPES_URI: SHAPES.replace("pub x: i64", "pub zz: i64").replace("Point(x: 0", "Point(zz: 0").replace("self.x * self.x", "self.zz * self.zz")}, got
assert renamed("fn far", "far")[APP_URI] == APP.replace("far(", "zz(")
assert renamed("fn far", "far", new="not a name") is None
broken = APP.replace("let mut x: i64 = 1", "let mut x: i64 = ")
assert session([("rename", *at(broken, "fn far", "far"), {"newName": "zz"})], broken)[1] is None
refs = session([("references", *at(APP, "return p.x", "norm"), {"context": {"includeDeclaration": True}})])[1]
norms = [n for n, line in enumerate(APP.split("\n")) if "norm()" in line]
assert [(r["uri"], r["range"]["start"]["line"]) for r in refs] == [(APP_URI, n) for n in norms] + [(SHAPES_URI, 6)], refs
# The field of Pixel, where it is written too.
got = renamed("struct Pixel", "x", 1)
assert got == {APP_URI: APP.replace("Pixel { x:", "Pixel { zz:").replace("Pixel(x:", "Pixel(zz:").replace("px.x", "px.zz")}, got
assert renamed("px.x = ", "x", 1) == got
# A variant, in patterns too.
got = renamed("Shape.Dot(p) =>", "Dot")
assert got == {APP_URI: APP.replace("Shape.Dot", "Shape.zz"), SHAPES_URI: SHAPES.replace("Dot(", "zz(")}, got

# A misspelt name, one fix each.
for good, bad in (("p.norm()", "p.nrom()"), ("Shape.Empty)", "Shape.Emtpy)"), ("Point(x: x,", "Point(xx: x,"), ("a + x\n", "a + xx\n"), ("names[0]", "nmaes[0]"), ("area(Shape.Dot(q))", "aera(Shape.Dot(q))")):
    wrong = APP.replace(good, bad, 1)
    got = session([("codeAction", 0, 0, {"range": {}, "context": {"diagnostics": []}})], wrong)
    assert got[0] and len(got[1]) == 1, (bad, got)
    e = got[1][0]["edit"]["changes"][APP_URI][0]
    lines = wrong.split("\n")
    n, a, b = e["range"]["start"]["line"], e["range"]["start"]["character"], e["range"]["end"]["character"]
    lines[n] = lines[n][:a] + e["newText"] + lines[n][b:]
    assert "\n".join(lines) == APP, (bad, got)

# Help with the arguments of a call that is being written.
def call_help(line, text=APP):
    lines = text.split("\n")
    n = next(i for i, t in enumerate(lines) if "return p.x" in t)
    lines[n] = line
    got = session([("signatureHelp", n, len(line), {})], "\n".join(lines))[1]
    if got is None:
        return None
    sig, = got["signatures"]
    return sig["label"], [p["label"] for p in sig["parameters"]], got["activeParameter"]


assert call_help("    let a = far(") == ("far(p: Point, x: i64) -> i64", ["p: Point", "x: i64"], 0), call_help("    let a = far(")
assert call_help("    let a = far(Point(x: 1, y: 2), ")[2] == 1
assert call_help("    let a = far(q, [names[0], ")[::2] == ("far(p: Point, x: i64) -> i64", 1)
assert call_help("    let a = far(Point(x: 1, ") == ("Point(x: i64, y: i64)", ["x: i64", "y: i64"], 1)
assert call_help("    let a = q.norm(") == ("Point.norm(self) -> i64", [], 0)
assert call_help("    let a = first.slice(1, ") == ("slice(usize, usize) -> str", ["usize", "usize"], 1), call_help("    let a = first.slice(1, ")
assert call_help("    let a = Shape.Dot(") == ("Shape.Dot(Point)", ["Point"], 0)
assert call_help("    let a = (1, ") is None
closure = APP.replace("    let q = Point", "    let add = |a: i64, b: i64| a + b\n    let q = Point")
assert call_help("    let a = add(1, ", closure)[1:] == (["i64", "i64"], 1), call_help("    let a = add(1, ", closure)

# Symbols of all packages, by letters in their order.
syms = session([("workspace/symbol", 0, 0, {"query": "ptno"}), ("workspace/symbol", 0, 0, {"query": "OTHER"}), ("workspace/symbol", 0, 0, {"query": "zz"})])[1:]
assert [(s["name"], s["location"]["uri"], s["location"]["range"]["start"]) for s in syms[0]] == [("Point.norm", SHAPES_URI, dict(zip(("line", "character"), at(SHAPES, "fn norm", "norm"))))], syms[0]
assert [s["name"] for s in syms[1]] == ["other"] and syms[2] == [], syms


def colors(text, broken=False):
    """`word:kind` for every name that the server tells the kind of."""
    msgs = session([("semanticTokens/full", 0, 0, {})], text)
    assert broken or msgs[0] == [], msgs[0]
    kinds = "type enum interface struct typeParameter parameter variable property enumMember function method namespace".split()
    data, line, col, out = msgs[1]["data"], 0, 0, []
    for i in range(0, len(data), 5):
        line, col = line + data[i], data[i + 1] + (0 if data[i] else col)
        unit = text.split("\n")[line].encode("utf-16-le")[col * 2:(col + data[i + 2]) * 2].decode("utf-16-le")
        out.append(f"{unit}:{kinds[data[i + 3]]}")
    return " ".join(out)


got = colors("""use shapes

trait Named { fn name(self) -> str }
struct Tag<T> { id: T }
const TOP: i64 = 3
fn mix<T>(p: Point, n: i64) -> Option<i64> {
    let 你 = "x"; let s = "你好😀"; let q = n + TOP
    match Shape.Dot(p) { Shape.Dot(d) => return Some(d.x + d.norm() + q), Shape.Empty => return None }
}
fn go() -> i64 { return shapes.Point(x: 1, y: 2).x }
""".replace("你 =", "w ="))
assert got == ("Named:interface name:method Tag:struct T:typeParameter id:property T:typeParameter TOP:variable mix:function T:typeParameter "
               "p:parameter Point:struct n:parameter Option:type w:variable s:variable q:variable n:parameter TOP:variable "
               "Shape:enum Dot:enumMember p:parameter Shape:enum Dot:enumMember d:variable Some:enumMember d:variable x:property d:variable norm:method q:variable "
               "Shape:enum Empty:enumMember None:enumMember go:function shapes:namespace Point:struct x:property y:property x:property"), got
assert "far:function" in colors(APP.replace("let q = Point", "let = Point"), True)

# A method of a trait is one name for all types that have it, and for `T: Area`.
traits = """trait Area {
    fn size(self) -> i64
    fn twice(self) -> i64 { return self.size() * 2 }
}
struct Sq { a: i64 }
struct Ci { size: i64 }
struct Al { a: i64 }
impl Area for Sq { fn size(self) -> i64 { return self.a * self.a } }
impl Area for Ci { fn size(self) -> i64 { return self.size * 3 } }
impl Al { fn size(self) -> i64 { return self.a } }
fn sum<T: Area>(x: T, y: Sq) -> i64 { return x.size() + y.size() + Al(a: 1).size() }
fn main() { println((sum(Ci(size: 2), Sq(a: 1)) + Sq(a: 2).twice()).to_string().as_str()) }
"""
want = traits.replace("fn size(self) -> i64\n", "fn zz(self) -> i64\n").replace("self.size()", "self.zz()").replace("Sq { fn size", "Sq { fn zz").replace("Ci { fn size", "Ci { fn zz").replace("x.size() + y.size()", "x.zz() + y.zz()")
for before, nth in (("fn size(self) -> i64", 0), ("impl Area for Ci", 0), ("fn sum", 0), ("fn sum", 1)):
    got = renamed(before, "size", nth, text=traits)
    assert got == {APP_URI: want}, (before, nth, got)
# The field of the same name.
assert renamed("struct Ci", "size", text=traits)[APP_URI] == traits.replace("Ci { size:", "Ci { zz:").replace("self.size *", "self.zz *").replace("Ci(size:", "Ci(zz:")
assert renamed("impl Al", "size", text=traits)[APP_URI] == traits.replace("Al { fn size", "Al { fn zz").replace("Al(a: 1).size", "Al(a: 1).zz")
# Two traits ask for the same method of one type, or the language does.
assert renamed("impl Area for Ci", "size", text=traits + "trait Big { fn size(self) -> i64 }\nimpl Big for Al { fn size(self) -> i64 { return 1 } }\n") == {APP_URI: want + "trait Big { fn size(self) -> i64 }\nimpl Big for Al { fn size(self) -> i64 { return 1 } }\n"}
adds = "struct M { a: i64 }\nimpl Add for M { fn add(self, b: M) -> M { return M(a: self.a + b.a) } }\nfn main() { println((M(a: 1) + M(a: 2)).a.to_string().as_str()) }\n"
assert renamed("impl Add", "add", text=adds) is None

# Two packages with a `Point` and a `make`: jumps and renames go to the right one.
(WORK / "app" / "src" / "main.faro").write_text("")
(WORK / "app" / "src" / "more.faro").write_text("struct Own { v: i64 }\npub fn make() -> i64 { return 1 }\n")
(WORK / "shapes" / "src" / "lib.faro").write_text("pub fn make() -> i64 { return 2 }\n")
two = "use shapes\n\nfn go() -> i64 {\n    return make() + shapes.make()\n}\n"
res = session([("definition", 3, 12, {}), ("definition", 3, 28, {}), ("rename", 3, 12, {"newName": "zz"}), ("rename", 3, 28, {"newName": "zz"})], two)
assert res[0] == [], res[0]
MORE_URI = (WORK / "app/src/more.faro").as_uri()
assert res[1]["uri"] == MORE_URI and res[2]["uri"] == SHAPES_URI, res
spots = [{u: [tuple(e["range"][k][p] for k, p in (("start", "line"), ("start", "character"), ("end", "character"))) for e in edits] for u, edits in r["changes"].items()} for r in res[3:]]
assert spots == [{APP_URI: [(3, 11, 15)], MORE_URI: [(1, 7, 11)]}, {APP_URI: [(3, 27, 31)], SHAPES_URI: [(0, 7, 11)]}], spots
# The same for a type, its fields and its methods, and for a name in `use`.
(WORK / "app" / "src" / "more.faro").write_text("pub struct Point { v: i64 }\nimpl Point { pub fn get(self) -> i64 { return self.v } }\n")
(WORK / "shapes" / "src" / "lib.faro").write_text("pub struct Point { pub v: i64 }\nimpl Point { pub fn get(self) -> i64 { return self.v } }\npub fn side() -> i64 { return 1 }\n")
two = "use shapes\nuse shapes.{side}\n\nfn go(a: Point, b: shapes.Point) -> i64 {\n    return a.get() + b.get() + a.v + b.v + side()\n}\n"
res = session([("rename", 4, 24, {"newName": "zz"}), ("rename", 4, 39, {"newName": "zz"}), ("rename", 3, 27, {"newName": "zz"}), ("rename", 1, 13, {"newName": "zz"})], two)
assert res[0] == [], res[0]
spots = [{u: [(e["range"]["start"]["line"], e["range"]["start"]["character"]) for e in edits] for u, edits in r["changes"].items()} for r in res[1:]]
assert spots == [{APP_URI: [(4, 23)], SHAPES_URI: [(1, 20)]}, {APP_URI: [(4, 39)], SHAPES_URI: [(0, 23), (1, 51)]},
                 {APP_URI: [(3, 26)], SHAPES_URI: [(0, 11), (1, 5)]}, {APP_URI: [(1, 12), (4, 43)], SHAPES_URI: [(2, 7)]}], spots
# Columns count UTF-16 units, also after text that needs more than one byte or unit.
wide = 'fn f(name: str) -> i64 {\n    let q: str = "你好😀"; let k = name; let z: i64 = q\n    return i64.from_usize(k.len())\n}\n'
col = lambda word: len(wide.split("\n")[1].split(word)[0].encode("utf-16-le")) // 2
res = session([("rename", 1, col("name"), {"newName": "zz"})], wide)
assert [d["range"]["start"]["character"] for d in res[0]] == [col("q\n") - 1], res[0]
edits = [(e["range"]["start"]["line"], e["range"]["start"]["character"], e["range"]["end"]["character"]) for e in res[1]["changes"][APP_URI]]
assert edits == [(0, 5, 9), (1, col("name"), col("name") + 4)], edits
# A value in a format string is code: a rename reaches it, and an error in it has its place.
fmt = 'fn main() {\n    let n = 3\n    println(f"n = {n}")\n}\n'
assert renamed("let n", "n", text=fmt)[APP_URI] == fmt.replace("let n", "let zz").replace("{n}", "{zz}")
# `P(a, ..)` names a field and a variable at once; a rename of one keeps the other.
pat = """struct P { a: i64, b: i64 }

fn f(p: P) -> i64 {
    return match p {
        P(a: 1, b) | P(b, a: 2) if b > 2 => b,
        P(a, ..) if a > 5 => a + 1,
        P(..) => p.a,
    }
}
"""
field = pat.replace("{ a:", "{ zz:").replace("P(a: ", "P(zz: ").replace(", a: 2", ", zz: 2").replace("P(a, ", "P(zz: a, ").replace("p.a", "p.zz")
assert renamed("struct P", "a:", text=pat)[APP_URI] == field, renamed("struct P", "a:", text=pat)
got = renamed("a > 5", "a >", text=pat)[APP_URI]
assert "P(a: zz, ..) if zz > 5 => zz + 1" in got, got

# While more input waits there is one check for all changes, and it covers every open file: an error
# in `more.faro` because of `main.faro` shows up there, and goes away with a change of `main.faro`.
def flood(*texts):
    msgs = [{"id": 0, "method": "initialize", "params": {}}]
    for uri, text in texts:
        msgs.append({"method": "textDocument/didChange", "params": {"textDocument": {"uri": uri}, "contentChanges": [{"text": text}]}})
    msgs += [{"id": 9, "method": "shutdown"}, {"method": "exit"}]
    data = b""
    for m in msgs:
        body = json.dumps({"jsonrpc": "2.0", **m}).encode()
        data += b"Content-Length: %d\r\n\r\n" % len(body) + body
    out = subprocess.run([FAROC, "lsp"], input=data, capture_output=True, cwd=ROOT, check=True).stdout.decode()
    got = {}
    for part in out.split("Content-Length: ")[1:]:
        m = json.loads(part.split("\r\n\r\n", 1)[1])
        if m.get("method") == "textDocument/publishDiagnostics":
            got.setdefault(m["params"]["uri"], []).append([d["message"] for d in m["params"]["diagnostics"]])
    return got


(WORK / "app" / "src" / "more.faro").write_text("")
uses, has, hasnt = "fn more() -> i64 { return main_has() }\n", "fn main_has() -> i64 { return 1 }\n", "fn main_no() -> i64 { return 1 }\n"
got = flood((MORE_URI, uses), *[(APP_URI, has + "//" * n) for n in range(50)], (APP_URI, hasnt))
assert len(got[MORE_URI]) == 1 and "main_has" in got[MORE_URI][0][0] and got[APP_URI] == [[]], got
assert flood((MORE_URI, uses), (APP_URI, hasnt), (APP_URI, has)) == {MORE_URI: [[]], APP_URI: [[]]}
# Files without a package find what they use in the files beside them, but not in other programs.
loose = WORK / "loose"
loose.mkdir()
(loose / "part.faro").write_text("fn part() -> i64 { return 1 }\n")
(loose / "two.faro").write_text("fn main() { let _ = part() + 1 }\n")
one = (loose / "one.faro").as_uri()
assert flood((one, "fn main() { let _ = part() }\n")) == {one: [[]]}
assert "nowhere" in flood((one, "fn main() { let _ = nowhere() }\n"))[one][0][0]

print("lsp: members, jumps, renames, arguments, symbols and colors ok")

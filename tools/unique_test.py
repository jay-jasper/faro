"""Programs with `unique` values: the wrong ones are refused, and the right ones print what they give back."""
import json
import os
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
FAROC = Path(sys.argv[1] if len(sys.argv) > 1 else ROOT / "build/faroc").resolve()
MOVED, LOST, SHARED = "E_USE_AFTER_MOVE", "E_UNIQUE_NOT_CONSUMED", "E_UNIQUE_IN_NON_UNIQUE"

# Before every program.
HEAD = '''
unique struct D { id: i64 }
impl D { fn close(take self) { println("close") }
fn peek(self) -> i64 { return self.id }
fn bump(inout self) { self.id = self.id + 1 }
fn discard(take self) { println("discard") } }
unique struct R { id: i64 }
fn end(take r: R) { println("end") }
fn mk(n: i64) -> D { return D(id: n) }
fn try_mk(n: i64) -> D ! str { if n > 5 { fail "no" }
 return D(id: n) }
fn may(b: bool) -> i64 ! str { if b { fail "x" }
 return 1 }
fn say(n: i64) { println(n.to_string().as_str()) }
fn show(r: Result<i64, str>) { match r { Ok(n) => say(n), Err(e) => println(e) } }
'''

# `MAIN` stands for `fn main() uses [Alloc] {`.
# What `faroc check` says about it.
REFUSED = [
    ("double", MOVED, '''MAIN let a = mk(1)
a.close()
a.close() }'''),
    ("never", LOST, '''MAIN let a = mk(1) }'''),
    ("stmt", LOST, '''MAIN mk(1) }'''),
    ("under", LOST, '''MAIN let _ = mk(1) }'''),
    ("temp", LOST, '''MAIN say(mk(1).peek()) }'''),
    ("tempfield", LOST, '''MAIN say(mk(1).id) }'''),
    ("inout", MOVED, '''fn f(inout d: D) { d.close() }
MAIN let mut a = mk(1)
f(inout a)
a.close() }'''),
    ("inoutlet", MOVED, '''fn f(inout d: D) { let e = d
e.close() }
fn main() { }'''),
    ("inoutlose", LOST, '''fn f(inout d: D) { d = mk(2) }
fn main() { }'''),
    ("inoutfail", MOVED, '''fn f(inout d: D) -> i64 ! str { d.close()
let n = may(true)?
d = mk(3)
return n }
fn main() { }'''),
    ("plain", MOVED, '''fn f(d: D) { d.close() }
fn main() { }'''),
    ("plainret", MOVED, '''fn f(d: D) -> D { return d }
fn main() { }'''),
    ("plainarg", LOST, '''MAIN say2(mk(1)) }
fn say2(d: D) { say(d.peek()) }'''),
    ("field", MOVED, '''unique struct H { d: D }
fn f(inout h: H) { h.d.close() }
fn main() { }'''),
    ("fieldlocal", MOVED, '''unique struct H { d: D }
impl H { fn end(take self) { self.d.close() } }
MAIN let h = H(d: mk(1))
h.d.close()
h.end() }'''),
    ("fieldlost", LOST, '''unique struct H { d: D }
fn f(take h: H) { }
fn main() { }'''),
    ("fieldtwice", MOVED, '''unique struct H { d: D }
fn f(take h: H) { h.d.close()
h.d.close() }
fn main() { }'''),
    ("fieldset", LOST, '''unique struct H { d: D }
fn f(inout h: H) { h.d = mk(1) }
fn main() { }'''),
    ("nonunique", SHARED, '''struct H { d: D }
fn main() { }'''),
    ("nonunique2", SHARED, '''struct H { d: Vec<Option<D>> }
fn main() { }'''),
    ("index", MOVED, '''MAIN let v = [mk(1)]
v[0].close()
for d in v { d.close() } }'''),
    ("indexlet", MOVED, '''MAIN let v = [mk(1)]
let d = v[0]
d.close()
for d in v { d.close() } }'''),
    ("at", MOVED, '''MAIN let v = [mk(1)]
let d = v.at(0)
d.close()
for d in v { d.close() } }'''),
    ("indexset", LOST, '''MAIN let mut v = [mk(1)]
v[0] = mk(2)
for d in v { d.close() } }'''),
    ("clear", LOST, '''MAIN let mut v = [mk(1)]
v.clear() }'''),
    ("copy", LOST, '''MAIN let v = [mk(1)]
let w = v.copy() }'''),
    ("vec2", MOVED, '''MAIN let v = [mk(1)]
let w = v
for d in v { d.close() }
for d in w { d.close() } }'''),
    ("vecnever", LOST, '''MAIN let v = [mk(1)] }'''),
    ("for2", MOVED, '''MAIN let v = [mk(1), mk(2)]
for d in v { d.close() }
for d in v { d.close() } }'''),
    ("forsome", LOST, '''MAIN let v = [mk(1), mk(2)]
for d in v { if d.peek() == 1 { d.close() } } }'''),
    ("forbreak", LOST, '''MAIN let v = [mk(1), mk(2)]
for d in v { d.close()
if 1 < 2 { break } } }'''),
    ("fortry", LOST, '''fn f(take v: Vec<D>) -> i64 ! str { for d in v { d.close()
let n = may(true)? }
return 1 }
fn main() { }'''),
    ("closure", MOVED, '''MAIN let a = mk(1)
let f = || a.close()
f()
f() }'''),
    ("closure2", MOVED, '''MAIN let a = mk(1)
let f = || a.close()
f()
a.close() }'''),
    ("clparam", MOVED, '''MAIN let f = |d: D| { d.close()
d.close() }
f(mk(1)) }'''),
    ("cllocal", LOST, '''MAIN let f = || { let a = mk(1) }
f() }'''),
    ("matchtwice", MOVED, '''MAIN let o = Some(mk(1))
match o { Some(d) => d.close(), None => {} }
match o { Some(d) => d.close(), None => {} } }'''),
    ("matchbind2", MOVED, '''MAIN let mut v = [mk(1)]
match v.pop() { Some(d) => { d.close()
d.close() }, None => {} }
for d in v { d.close() } }'''),
    ("matchdrop", LOST, '''MAIN let mut v = [mk(1)]
match v.pop() { Some(_) => {}, None => {} }
for d in v { d.close() } }'''),
    ("matchwild", LOST, '''MAIN let mut v = [mk(1)]
match v.pop() { None => {}, _ => {} }
for d in v { d.close() } }'''),
    ("matchunused", LOST, '''MAIN let mut v = [mk(1)]
match v.pop() { Some(d) => { say(d.peek()) }, None => {} }
for d in v { d.close() } }'''),
    ("popstmt", LOST, '''MAIN let mut v = [mk(1)]
v.pop()
for d in v { d.close() } }'''),
    ("matchinout", MOVED, '''fn f(inout o: Option<D>) { match o { Some(d) => d.close(), None => {} } }
fn main() { }'''),
    ("enum", MOVED, '''enum E { A(D), B }
MAIN let e = E.A(mk(1))
match e { E.A(d) => d.close(), E.B => {} }
match e { E.A(d) => d.close(), E.B => {} } }'''),
    ("enumwild", LOST, '''enum E { A(D), B }
MAIN let e = E.A(mk(1))
match e { E.B => {}, _ => {} } }'''),
    ("enumlose", LOST, '''enum E { A(D), G(D), B }
fn f(take e: E) { match e { E.A(d) => d.close(), _ => {} } }
fn main() { }'''),
    ("resultlost", LOST, '''MAIN let r = try_mk(1) }'''),
    ("resultval", LOST, '''MAIN match try_mk(1) { Ok(_) => {}, Err(e) => {} } }'''),
    ("trystmt", LOST, '''fn f() -> i64 ! str { try_mk(1)?
return 1 }
fn main() { }'''),
    ("trylet", LOST, '''fn f() -> i64 ! str { let d = try_mk(1)?
return 1 }
fn main() { }'''),
    ("tuple", MOVED, '''MAIN let (a, n) = (mk(1), 2)
a.close()
a.close() }'''),
    ("tuple2", LOST, '''MAIN let (a, n) = (mk(1), 2) }'''),
    ("tuple3", LOST, '''MAIN let t = (mk(1), 2) }'''),
    ("shared", SHARED, '''MAIN let s = Shared.new(mk(1)) }'''),
    ("map", SHARED, '''MAIN let mut m: Map<str, D> = Map.new()
m.insert("a", mk(1)) }'''),
    ("mutex", SHARED, '''MAIN let m = Mutex.new(mk(1)) }'''),
    ("box", MOVED, '''struct Box<T> { v: T }
MAIN let b = Box(v: mk(1))
b.v.close()
b.v.close() }'''),
    ("box2", LOST, '''struct Box<T> { v: T }
MAIN let b = Box(v: mk(1)) }'''),
    ("gencopy", MOVED, '''fn dup<T>(take x: T) -> (T, T) { return (x, x) }
MAIN let (a, b) = dup(mk(1))
a.close()
b.close() }'''),
    ("gendrop", LOST, '''fn drop_it<T>(take x: T) { }
MAIN drop_it(mk(1)) }'''),
    ("genplain", LOST, '''fn id<T>(x: T) -> T { return x }
MAIN let a = id(mk(1))
a.close() }'''),
    ("genmeth", MOVED, '''struct Box<T> { v: T }
impl<T> Box<T> { fn get(self) -> T { return self.v } }
MAIN let b = Box(v: mk(1))
b.get().close()
b.v.close() }'''),
    ("genmeth2", MOVED, '''fn two<T>(take x: T) -> Vec<T> uses [Alloc] { return one(x) }
fn one<T>(take x: T) -> Vec<T> uses [Alloc] { return [x, x] }
MAIN for d in two(mk(1)) { d.close() } }'''),
    ("storelost", LOST, '''MAIN let mut s: Store<D> = Store.new()
let h = s.insert(mk(1)) }'''),
    ("storeget", MOVED, '''MAIN let mut s: Store<D> = Store.new()
let h = s.insert(mk(1))
match s.get(h) { Some(d) => d.close(), None => {} }
stop(s) }
fn stop(take s: Store<D>) { }'''),
    ("static", MOVED, '''static mut S: Option<D> = None
fn f() uses [] { unsafe { match S { Some(d) => d.close(), None => {} } } }
fn main() { }'''),
    ("nested", MOVED, '''MAIN let o = Some((mk(1), 2))
match o { Some((d, n)) => d.close(), None => {} }
match o { Some((d, n)) => d.close(), None => {} } }'''),
    ("branch", LOST, '''MAIN let a = mk(1)
if 1 < 2 { a.close() } }'''),
    ("loop", MOVED, '''MAIN let a = mk(1)
for i in 0..2 { a.close() } }'''),
    ("reassign", LOST, '''MAIN let mut a = mk(1)
a = mk(2)
a.close() }'''),
    ("ifmove", MOVED, '''MAIN let a = mk(1)
let b = if 1 < 2 { a } else { mk(2) }
b.close()
a.close() }'''),
    ("structlit", MOVED, '''unique struct H { d: D }
fn e(take h: H) { h.d.close() }
MAIN let a = mk(1)
let h = H(d: a)
e(h)
a.close() }'''),
    ("tempinout", LOST, '''MAIN mk(1).bump() }'''),
    ("elemnested", MOVED, '''unique struct H { d: D, n: i64 }
fn f(take h: H) { h.d.close()
say(h.d.id) }
fn main() { }'''),
    ("wholeafter", MOVED, '''unique struct H { d: D, n: i64 }
impl H { fn all(self) -> i64 { return self.d.peek() } }
fn f(take h: H) { h.d.close()
say(h.all()) }
fn main() { }'''),
    ("setafter", MOVED, '''unique struct H { d: D, n: i64 }
fn f(take h: H) { let mut k = h
k.d.close()
k.d.id = 4 }
fn main() { }'''),
    ("inoutafter", MOVED, '''unique struct H { d: D, n: i64 }
fn g(inout d: D) { }
fn f(inout h: H) { h.d.close()
g(inout h.d)
h.d = mk(1) }
fn main() { }'''),
    ("retlocal", LOST, '''fn f() -> i64 { let d = mk(1)
return 1 }
fn main() { }'''),
    ("armreturn", LOST, '''MAIN let o = Some(mk(1))
match o { Some(d) => { return }, None => {} } }'''),
    ("continue", LOST, '''MAIN let v = [mk(1), mk(2)]
for d in v { if d.peek() == 1 { continue }
d.close() } }'''),
    ("shadow", LOST, '''MAIN let a = mk(1)
if 1 < 2 { let a = mk(2)
a.close() } }'''),
    ("optret", MOVED, '''fn f(d: D) -> Option<D> { return Some(d) }
fn main() { }'''),
    ("tupret", MOVED, '''fn f(d: D) -> (D, i64) { return (d, 1) }
fn main() { }'''),
    ("arrtwice", MOVED, '''MAIN let a = mk(1)
let v = [a, a]
for d in v { d.close() } }'''),
    ("argtwice", MOVED, '''fn two(take a: D, take b: D) { a.close()
b.close() }
MAIN let a = mk(1)
two(a, a) }'''),
    ("genenum", MOVED, '''enum T<X> { Leaf(X), Nil }
MAIN let t = T.Leaf(mk(1))
match t { T.Leaf(d) => d.close(), T.Nil => {} }
match t { T.Leaf(d) => d.close(), T.Nil => {} } }'''),
    ("genenum2", LOST, '''enum T<X> { Leaf(X), Nil }
MAIN let t = T.Leaf(mk(1)) }'''),
    ("fnvalue", MOVED, '''fn stop(take d: D) { d.close() }
MAIN let f = stop
let a = mk(1)
f(a)
f(a) }'''),
    ("closureset", "E_CLOSURE_WRITE", '''MAIN let mut a = mk(1)
let f = || { a = mk(2) }
f()
a.close() }'''),
    ("closurematch", MOVED, '''MAIN let o = Some(mk(1))
let f = || { match o { Some(d) => d.close(), None => {} } }
f()
match o { Some(d) => d.close(), None => {} } }'''),
    ("closurefield", MOVED, '''unique struct H { d: D }
fn f(take h: H) { let g = || h.d.close()
g()
g()
h.d.close() }
fn main() { }'''),
    ("matchself", MOVED, '''enum E { A(D), B }
impl E { fn look(self) { match self { E.A(d) => d.close(), E.B => {} } } }
fn main() { }'''),
    ("forparam", MOVED, '''fn f(v: Vec<D>) { for d in v { d.close() } }
fn main() { }'''),
    ("forinout", MOVED, '''fn f(inout v: Vec<D>) { for d in v { d.close() } }
fn main() { }'''),
    ("whilematch", MOVED, '''MAIN let o = Some(mk(1))
let mut i = 0
while i < 2 { match o { Some(d) => d.close(), None => {} }
i = i + 1 } }'''),
    ("exprmatchlost", MOVED, '''MAIN let o = Some(mk(1))
let n = match o { Some(d) => { let x = d
x.close()
1 }, None => 0 }
match o { Some(d) => d.close(), None => {} } }'''),
    ("pushborrow", MOVED, '''fn f(d: D, inout v: Vec<D>) uses [Alloc] { v.push(d) }
fn main() { }'''),
    ("structborrow", MOVED, '''unique struct H { d: D }
fn f(d: D) -> H { return H(d: d) }
fn main() { }'''),
    ("nestedvec", MOVED, '''MAIN let v = [[mk(1)], [mk(2)]]
for w in v { w[0].close() } }'''),
    ("nestedvec2", LOST, '''MAIN let v = [[mk(1)], [mk(2)]]
for w in v { } }'''),
    ("trymoved", MOVED, '''fn f(take d: D) -> i64 ! str { d.close()
let n = may(true)?
d.close()
return n }
fn main() { }'''),
    ("traitself", MOVED, '''trait End { fn end_it(take self) }
impl End for D { fn end_it(take self) { self.close() } }
fn twice<T: End>(take x: T) { x.end_it()
x.end_it() }
MAIN twice(mk(1)) }'''),
    ("traitborrow", MOVED, '''trait End { fn end_it(take self) }
impl End for D { fn end_it(take self) { self.close() } }
fn stop<T: End>(x: T) { x.end_it() }
MAIN let a = mk(1)
stop(a)
a.close() }'''),
    ("genclosure", MOVED, '''fn each<T>(take v: Vec<T>, f: fn(T)) { for x in v { f(x)
f(x) } }
MAIN each([mk(1)], |d: D| d.close()) }'''),
    ("asynctwice", MOVED, '''fn work(take d: D) -> i64 uses [Async, Io] { let n = d.peek()
d.close()
return n }
fn main() uses [Async, Alloc, Io] { let a = mk(1)
say(work(a).await)
say(work(a).await) }'''),
    ("closurelate", MOVED, '''MAIN let a = mk(1)
let f = || a.peek()
a.close()
say(f()) }'''),
    ("closurelate2", MOVED, '''MAIN let a = mk(1)
let f = || a.peek()
let g = f
a.close()
say(g()) }'''),
    ("closurelatefield", MOVED, '''unique struct H { d: D }
fn f(take h: H) { let g = || h.d.peek()
h.d.close()
say(g()) }
fn main() { }'''),
]

# What it prints, one line after the other.
ACCEPTED = [
    ("plain", "1|1|close", '''fn see(d: D) { say(d.peek()) }
MAIN let a = mk(1)
see(a)
see(a)
a.close() }'''),
    ("inout", "2|close", '''fn f(inout d: D) { d.bump() }
MAIN let mut a = mk(1)
f(inout a)
say(a.peek())
a.close() }'''),
    ("refill", "close|7|close", '''fn f(inout d: D) { d.close()
d = mk(7) }
MAIN let mut a = mk(1)
f(inout a)
say(a.peek())
a.close() }'''),
    ("refield", "close|2|close|1", '''unique struct H { d: D, n: i64 }
impl H { fn next(inout self) { let was = self.d
self.d = mk(was.peek() + 1)
self.n = self.n + 1
was.close() }
fn end(take self) { self.d.close()
say(self.n) } }
MAIN let mut h = H(d: mk(1), n: 0)
h.next()
say(h.d.peek())
h.end() }'''),
    ("slot", "close|close", '''unique struct P { slot: Option<D> }
impl P { fn put(inout self, take d: D) { match self.slot { Some(old) => old.close(), None => {} }
self.slot = Some(d) }
fn end(take self) { match self.slot { Some(old) => old.close(), None => {} } } }
MAIN let mut p = P(slot: None)
p.put(mk(1))
p.put(mk(2))
p.end() }'''),
    ("peekopt", "4|close", '''MAIN let o = Some(mk(4))
match o { Some(d) => say(d.peek()), None => {} }
match o { Some(d) => d.close(), None => {} } }'''),
    ("peekval", "4|close", '''MAIN let o = Some(mk(4))
let n = match o { Some(d) => d.peek(), None => 0 }
say(n)
match o { Some(d) => d.close(), None => {} } }'''),
    ("wildafter", "close", '''MAIN let o = Some(mk(4))
match o { Some(d) => d.close(), _ => {} } }'''),
    ("enum", "close|3", '''enum E { A(D), B(i64) }
impl E { fn end(take self) { match self { E.A(d) => d.close(), E.B(n) => say(n) } } }
MAIN let e = E.A(mk(1))
e.end()
let f = E.B(3)
f.end() }'''),
    ("for", "1|2|close|close", '''MAIN let v = [mk(1), mk(2)]
for d in v { say(d.peek()) }
for d in v { d.close() } }'''),
    ("forvar", "3|1|close|close|close", '''MAIN let mut v: Vec<D> = Vec.new()
for i in 0..3 { v.push(mk(i)) }
for inout d in v { d.bump() }
say(v[2].peek())
say(v.at(0).peek())
let x = v.take_at(0)
x.close()
for d in v { d.close() } }'''),
    ("pop", "close|close", '''MAIN let mut v = [mk(1), mk(2)]
while v.len() > 1 { match v.pop() { Some(d) => d.close(), None => {} } }
for d in v { d.close() } }'''),
    ("empty", "none", '''MAIN let v: Vec<D> = Vec.new()
for d in v { d.close() }
let o: Option<D> = None
match o { Some(d) => d.close(), None => println("none") } }'''),
    ("takevec", "close|close", '''fn end_all(take v: Vec<D>) { for d in v { d.close() } }
MAIN end_all([mk(1), mk(2)]) }'''),
    ("closure", "10|close", '''MAIN let a = mk(5)
let f = || a.peek()
say(f() + f())
a.close() }'''),
    ("clparam", "close|close", '''MAIN let f = |d: D| d.close()
f(mk(1))
f(mk(2)) }'''),
    ("clret", "2|close", '''MAIN let a = mk(1)
let f = |n: i64| { return n + 1 }
say(f(1))
a.close() }'''),
    ("try", "close|1|discard|x", '''fn f(b: bool) -> i64 ! str { let d = try_mk(1)?
let n = may(b)?
d.close()
return n }
MAIN show(f(false))
show(f(true)) }'''),
    ("takefail", "discard|x|close|1", '''fn f(take d: D, b: bool) -> i64 ! str { let n = may(b)?
d.close()
return n }
MAIN show(f(mk(1), true))
show(f(mk(1), false)) }'''),
    ("takefail2", "close|discard|x|close|close|1", '''unique struct H { a: D, b: D }
fn f(take h: H, b: bool) -> i64 ! str { h.a.close()
let n = may(b)?
h.b.close()
return n }
MAIN show(f(H(a: mk(1), b: mk(2)), true))
show(f(H(a: mk(1), b: mk(2)), false)) }'''),
    ("failstmt", "discard|one|close|2", '''fn f(take d: D) -> i64 ! str { if d.peek() == 1 { fail "one" }
d.close()
return 2 }
MAIN show(f(mk(1)))
show(f(mk(2))) }'''),
    ("tuple", "close|close|5|close", '''MAIN let (a, b) = (mk(1), mk(2))
a.close()
b.close()
let t = (mk(1), 5)
let (c, n) = t
say(n)
c.close() }'''),
    ("box", "1|close|close", '''struct Box<T> { v: T }
impl<T> Box<T> { fn out(take self) -> T { return self.v } }
MAIN let b = Box(v: mk(1))
say(b.v.peek())
b.out().close()
let c = Box(v: mk(1))
c.v.close() }'''),
    ("gen", "close|close|3", '''fn id<T>(take x: T) -> T { return x }
fn wrap<T>(take x: T) -> Option<T> { return Some(x) }
MAIN let a = id(mk(1))
a.close()
match wrap(mk(2)) { Some(d) => d.close(), None => {} }
say(id(3)) }'''),
    ("gentrait", "8|close", '''trait End { fn end_it(take self)
fn id_of(self) -> i64 }
impl End for D { fn end_it(take self) { self.close() }
fn id_of(self) -> i64 { return self.id } }
fn stop<T: End>(take x: T) { say(x.id_of())
x.end_it() }
MAIN stop(mk(8)) }'''),
    ("store", "6|7|close", '''fn stop(take s: Store<D>) { let mut t = s
for h in t.handles() { match t.remove(h) { Some(d) => d.close(), None => {} } }
end_store(t) }
fn end_store(take s: Store<D>) { }
MAIN let mut s: Store<D> = Store.new()
let h = s.insert(mk(6))
match s.get(h) { Some(d) => say(d.peek()), None => {} }
match s.get_mut(h) { Some(d) => { d.bump() }, None => {} }
match s.get(h) { Some(d) => say(d.peek()), None => {} }
stop(s) }'''),
    ("advance", "close|close|3|close", '''fn step(take d: D) -> D { let n = d.peek() + 1
d.close()
return mk(n) }
MAIN let mut a = mk(1)
a = step(a)
a = step(a)
say(a.peek())
a.close() }'''),
    ("loopre", "close|close|2|close", '''MAIN let mut a = mk(0)
for i in 0..2 { a.close()
a = mk(i + 1) }
say(a.peek())
a.close() }'''),
    ("branch", "close", '''MAIN let a = mk(1)
if 1 < 2 { a.close() } else { a.discard() } }'''),
    ("ifval", "close|1|close", '''MAIN let a = mk(1)
let b = mk(2)
let c = if 1 < 2 { b.close()
a } else { a.close()
b }
say(c.peek())
c.close() }'''),
    ("defer", "1|close", '''MAIN let a = mk(1)
defer a.close()
say(a.peek()) }'''),
    ("nested", "5|close", '''MAIN let o = Some((mk(3), 2))
match o { Some((d, n)) => say(d.peek() + n), None => {} }
match o { Some((d, n)) => d.close(), None => {} } }'''),
    ("result", "close|no", '''MAIN match try_mk(1) { Ok(d) => d.close(), Err(e) => println(e) }
match try_mk(9) { Ok(d) => d.close(), Err(e) => println(e) } }'''),
    ("with", "9|close", '''cap Out { fn put(inout self, n: i64) }
impl Out for D { fn put(inout self, n: i64) { self.id = self.id + n } }
fn work() uses [Out] { Out.put(4) }
MAIN let mut d = mk(1)
with { Out: inout d } { work()
work() }
say(d.peek())
d.close() }'''),
    ("nonuniq_generic", "7|close", '''struct Box<T> { v: T }
impl<T> Box<T> { fn get(self) -> T { return self.v } }
fn dup<T>(x: T) -> (T, T) { return (x, x) }
MAIN let a = mk(1)
let (x, y) = dup(2)
say(x + y + Box(v: 3).get())
a.close() }'''),
    ("noDiscard", "end", '''fn f() { let r = R(id: 1)
end(r) }
MAIN f() }'''),
    ("optsome", "some|close", '''MAIN let o = Some(mk(1))
if o.is_some() { println("some") }
match o { Some(d) => d.close(), None => {} } }'''),
    ("rec", "close|close", '''enum L { Nil, Cons(D, Vec<L>) }
fn end_list(take l: L) { match l { L.Nil => {}, L.Cons(d, rest) => { d.close()
for r in rest { end_list(r) } } } }
MAIN end_list(L.Cons(mk(1), [L.Cons(mk(2), [L.Nil])])) }'''),
    ("async", "close|1", '''fn work(take d: D) -> i64 uses [Async, Io] { let n = d.peek()
d.close()
return n }
fn main() uses [Async, Alloc, Io] { let a = mk(1)
say(work(a).await) }'''),
    ("genclosure", "close|close", '''fn each<T>(take v: Vec<T>, f: fn(T)) { for x in v { f(x) } }
MAIN each([mk(1), mk(2)], |d: D| d.close()) }'''),
    ("armval", "close|3|0", '''fn f(take o: Option<D>) -> i64 { let d = match o { Some(x) => x, None => { return 0 } }
let n = d.peek()
d.close()
return n }
MAIN say(f(Some(mk(3))))
say(f(None)) }'''),
    ("whilepop", "close|close", '''MAIN let mut v = [mk(1), mk(2)]
while true { let o = v.pop()
match o { Some(d) => d.close(), None => { break } } }
for d in v { d.close() } }'''),
    ("continue", "discard|close", '''MAIN let v = [mk(1), mk(2)]
for d in v { if d.peek() == 1 { d.discard()
continue }
d.close() } }'''),
    ("shadow", "close|close", '''MAIN let a = mk(1)
if 1 < 2 { let a = mk(2)
a.close() }
a.close() }'''),
    ("nestedvec", "close|close", '''MAIN let v = [[mk(1)], [mk(2)]]
for w in v { for d in w { d.close() } } }'''),
    ("ifvec", "close", '''MAIN let v = if 1 < 2 { [mk(1)] } else { Vec.new() }
for d in v { d.close() } }'''),
    ("genenum", "close", '''enum T<X> { Leaf(X), Nil }
MAIN let t = T.Leaf(mk(1))
match t { T.Leaf(d) => d.close(), T.Nil => {} } }'''),
    ("fnvalue", "close", '''fn stop(take d: D) { d.close() }
MAIN let f = stop
f(mk(1)) }'''),
    ("inmatch", "3|close|close", '''MAIN let o = Some(mk(1))
let p = Some(mk(2))
match o { Some(a) => { match p { Some(b) => { say(a.peek() + b.peek())
a.close()
b.close() }, None => { a.close() } } }, None => { match p { Some(b) => b.close(), None => {} } } } }'''),
    ("inoutfield", "12|close", '''unique struct H { d: D }
impl H { fn end(take self) { self.d.close() } }
fn g(inout d: D) { d.bump() }
fn f(inout h: H) { g(inout h.d) }
MAIN let mut h = H(d: mk(1))
f(inout h)
h.d.id = h.d.id + 10
say(h.d.id)
h.end() }'''),
    ("failloop", "close|close|4|close|x", '''fn f(take v: Vec<D>, b: bool) -> i64 ! str { let mut n = 0
for d in v { n = n + d.peek() }
for d in v { d.close() }
let x = may(b)?
return n + x }
MAIN show(f([mk(1), mk(2)], false))
show(f([mk(1)], true)) }'''),
    ("two", "3|close|close", '''unique struct P { a: D, b: D }
impl P { fn split(take self) -> (D, D) { return (self.a, self.b) } }
MAIN let p = P(a: mk(1), b: mk(2))
let (x, y) = p.split()
say(x.peek() + y.peek())
x.close()
y.close() }'''),
    ("result2", "close|2", '''enum Er { Bad(D), No }
fn f(n: i64) -> i64 ! Er { if n == 1 { fail Er.Bad(mk(4)) }
return n }
MAIN match f(1) { Ok(n) => say(n), Err(e) => { match e { Er.Bad(d) => d.close(), Er.No => {} } } }
match f(2) { Ok(n) => say(n), Err(e) => { match e { Er.Bad(d) => d.close(), Er.No => {} } } } }'''),
    ("contract", "5|close", '''fn f(d: D) -> i64 contract { require d.id > 0
ensure result == d.id } { return d.id }
MAIN let a = mk(5)
say(f(a))
a.close() }'''),
    ("closurenext", "1|close|2|close", '''MAIN let mut a = mk(1)
let f = || a.peek()
say(f())
a.close()
a = mk(2)
let g = || a.peek()
say(g())
a.close() }'''),
]


def run(case):
    name, want, body = case
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp) / "main.faro"
        path.write_text(HEAD + body.replace("MAIN ", "fn main() uses [Alloc] {\n") + "\n")
        if case in REFUSED:
            p = subprocess.run([str(FAROC), "check", str(path)], capture_output=True, text=True, timeout=60)
            got = json.loads(p.stdout).get("code", "accepted")
        else:
            args = [str(FAROC), "run", "--check-leaks", "--rt", str(ROOT / "runtime"), str(path)]
            p = subprocess.run(args, capture_output=True, text=True, timeout=120)
            got = p.stdout.strip().replace("\n", "|") if p.returncode == 0 else p.stderr
    return None if got == want else f"{name}: expected {want}, got {got}"


with ThreadPoolExecutor(min(8, os.cpu_count() or 2)) as pool:
    wrong = [w for w in pool.map(run, REFUSED + ACCEPTED) if w]
print("\n".join(wrong))
print(f"unique: {len(REFUSED)} programs refused, {len(ACCEPTED)} run, {len(wrong)} wrong")
sys.exit(1 if wrong else 0)

# Faro Language & Toolchain Guide

Faro is a self-hosted, memory-safe, zero-GC systems-to-application programming language designed around two principles: **AI writes it reliably, humans audit it accurately**. It compiles directly to deterministic ISO C11 with Perceus exact reference counting and FBIP (Functional But In-Place) reuse.

---

## 1. Installation (Zero Rust, Pure C11)

Building and installing `faroc` requires only a standard ISO C11 compiler (`cc`, e.g., `clang` or `gcc`) and `make`:

```bash
# Bootstrap from frozen C11 seed and install into ~/.local
make install PREFIX="$HOME/.local"
```

This installs:
- `~/.local/bin/faroc` — the self-hosted compiler, test runner, formatter, verifier, doc generator, and LSP server
- `~/.local/share/faro/runtime/` — `faro_rt.{h,c}` and `faro_rt_freestanding.h`
- `~/.local/share/faro/std/` — the standard library

Make sure `~/.local/bin` is on your `PATH`. `faroc run`, `faroc build`, and `faroc test` automatically locate `PREFIX/share/faro/runtime` (or `./runtime` when running inside the repository) without requiring `--rt`.

`faroc` calls `cc`, or the compiler that the environment variable `CC` names (`CC=gcc-16 faroc build app.faro`).

To verify the full toolchain locally (3-stage fixed point, all `std/*` packages, compiler tests, C ABI, LSP, Z3 verification, and examples):

```bash
make check-all
```

Programs written for 1.0 need a few changes: see [From Faro 1.0 to 2.0](upgrade-2.0.md).

---

## 2. Quick Start

Scaffold a new binary or library package with `faroc init`:

```bash
faroc init hello_faro          # creates binary package (or --lib for a library)
cd hello_faro
```

Generated layout:
- `faro.toml` — package manifest (`[package]` and `[dependencies]`)
- `src/main.faro` — entry point (`pub fn main() uses [Io]`)
- `tests/basic_test.faro` — `@test` suite

Common workflow commands:

```bash
faroc run src/main.faro        # compile and run a file or package directory
faroc test .                   # compile and run all @test functions (with leak checking)
faroc fmt src/main.faro        # format in-place (--check to verify without modifying)
faroc check .                  # every error as JSON, with the edits that mend it
faroc check src/main.faro      # the same with one file: the rest of its package comes along
faroc test tests/basic_test.faro   # the tests of one file
faroc explain E_AWAIT          # what an error means, with a wrong and a right example
faroc audit .                  # what a reviewer needs to see: everything but the bodies
```

To see what a program does:

```bash
faroc debug src/main.faro               # lldb (or gdb) with breakpoints on Faro lines: b main.faro:12
faroc test --verify .                   # contracts on random inputs, and what they would not notice
faroc test --coverage .                 # which lines the tests did not run
faroc test --coverage=lcov.info .       # the same, as LCOV for editors and CI
faroc run --profile src/main.faro       # which functions use the processor
faroc run --profile=stacks.txt src/main.faro   # the stacks, for flamegraph.pl or speedscope
```

In lldb and gdb, `locals` shows the variables of the function with their Faro names, types and values, and `locals name` shows one. For a program that you build yourself, use `faroc build --debug -o build/app .` and load the command with `command script import <runtime>/faro_lldb.py` or, in gdb, `source <runtime>/faro_gdb.py`; in VS Code the CodeLLDB extension takes that line in `initCommands`.

The profile takes samples of CPU time, so waiting does not show, and very small functions look a little slower than they are. A program that a signal ends writes neither file.

---

## 3. Language Essentials

### Types & Mutability
- **Primitives**: `i8`..`i64`, `isize`, `u8`..`u64`, `usize`, `f32`, `f64`, `bool`, `char`, `str` (borrowed slice), `String` (heap-owned RC string).
- **Bindings**: `let x = 10` (immutable, with its fields and elements), `let mut y = 20` (mutable). No implicit numeric conversions (`i64.from_usize(n)`).
- **Integer overflow** traps for `+`, `-`, `*` and unary `-`, signed and unsigned, as do division by zero and shifts by at least the bit width. Where wrap-around is wanted, say so: `u32.wrapping_add(a, b)`, `wrapping_sub`, `wrapping_mul`.
- **Built-in collections**: `Vec<T>`, `Map<K, V>`, `StringBuilder`, `Option<T>` (`Some(v)` / `None`), `Result<T, E>` (`Ok(v)` / `Err(e)`). `for x in list` and `for (k, v) in map` go over them; a map keeps the order in which its keys came.
- **Strings**: ordinary `"..."` (no interpolation), multiline `"""..."""`, raw `r"..."` / `r#"..."#` / `r"""..."""`, and interpolated `f"n = {n}"` / `f"""..."""` (`{{`/`}}` for literal braces). The escapes are `\n`, `\r`, `\t`, `\0`, `\\`, `\"`, `\'`, `\x41` and `\u{1F600}`; any other is an error, so a pattern is `r"\d+"`. Every value but a `unique` one has `.to_string()`: `Point(x: 3, y: 4)`, `[Some(1), None]`. A `to_string` method of your own comes first.
- **`std/collections`** adds methods to lists of any type (`xs.filter(|x| x > 1).map(|x| x * 2)`, `fold`, `find`, `sorted`, `sorted_by` and more), `Deque<T>` and `Set<K>`. **`std/text`** adds `split`, `lines`, `find`, `replace` and more to text, and **`std/core`** `abs`, `min` and `max` to numbers.

### Structs, Enums, and `impl` Methods
All paths and enum variants use `.` (never `::`):

```faro
pub enum ParseErr {
    Empty,
    InvalidDigit,
}

pub struct Counter {
    pub value: i64,
}

impl Counter {
    pub fn new(start: i64) -> Counter {
        return Counter(value: start)
    }

    pub fn add(inout self, delta: i64) {
        self.value = self.value + delta
    }
}
```

At call sites, `inout` arguments are explicit (`increment(inout c)`), whereas `inout self` method calls use dot syntax (`c.add(5)`).

### Error Handling (`Result`, `?`) & `defer`
Propagate errors cleanly with `?` and guarantee LIFO cleanup on every exit path with `defer`. If `main` returns `Result<T, E>`, an `Err` goes to standard error with what it holds, and the program exits with code 1.

```faro
fn read_port(path: str) -> Result<i64, IoErr> uses [Alloc, Fs] {
    let raw = Fs.read_to_string(path)?
    defer Io.print("finished reading config\n")
    match raw.as_str().trim().parse_i64() {
        Some(p) => return Ok(p),
        None => return Err(IoErr.InvalidInput),
    }
}
```

A function that can fail may also be written with `!`. `return v` gives the value, `fail e` the error,
and `|` joins several error types. `?` passes on an error whose set is part of that of the caller.

In a function that returns an `Option`, `x?` on another `Option` gives its value or returns `None`.
`std/core` has `map`, `and_then` and `unwrap_or` for both types, `filter` and `ok_or` for an `Option`, and `is_ok`,
`is_err`, `map_err` and `ok` for a `Result`: `port.ok_or(IoErr.InvalidInput)?`.

```faro
enum DbErr { NotFound, Timeout }
enum ApiErr { NoUser }

fn find(id: i64) -> i64 ! DbErr {
    if id == 0 { fail DbErr.NotFound }
    return id * 2
}

fn order(id: i64) -> i64 ! ApiErr | DbErr {
    let user = match find(id) {
        Ok(u) => u,
        Err(DbErr.NotFound) => fail ApiErr.NoUser,
        Err(e) => fail e,
    }
    return user + find(id)?
}
```

### Tuples, patterns and named arguments

```faro
fn min_max(a: i64, b: i64) -> (i64, i64) {
    return if a < b { (a, b) } else { (b, a) }
}

fn main() {
    let (low, high) = min_max(b: 3, a: 7)
    assert((low, high) == (3, 7))
    let both = min_max(1, 2)
    assert(both.0 == 1 && both.1 == 2)
}
```

`Point(..p, x: 3)` is a copy of `p` with another `x`. `m["a"] = 1` puts a value in a `Map` and `m["a"]` reads it. If the
key is not there, the program stops and names it; `m.get("a")` gives an `Option` instead. A value in a `Map` does not
change in place: change a copy, then put it back.

### What `for` goes over

`for` goes over ranges, lists, maps, and every type with a method `next(inout self) -> Option<T>`, until that
gives `None`. It works on a copy, so `it` is the same after `for x in it`. After `in`, a list or a range in
parentheses can have `.enumerate()`, `.rev()`, `.step(n)` and `.zip(other)`, one after the other. They make no new list.

`@name` before a `for` or `while` gives that loop a name, for `break @name` and `continue @name` in the loops inside.

```faro
struct Halves {
    n: i64,
}

impl Halves {
    fn next(inout self) -> Option<i64> {
        self.n = self.n / 2
        return if self.n == 0 { None } else { Some(self.n) }
    }
}

fn first_negative(rows: Vec<Vec<i64>>) -> Option<(usize, usize)> {
    let mut found: Option<(usize, usize)> = None
    @rows for (y, row) in rows.enumerate() {
        for (x, cell) in row.enumerate() {
            if cell < 0 {
                found = Some((y, x))
                break @rows
            }
        }
    }
    return found
}

fn main() {
    let mut seen: Vec<i64> = Vec.new()
    for n in Halves(n: 9) { seen.push(n) }
    for i in (0..=6).rev().step(3) { seen.push(i) }
    assert(seen == [4, 2, 1, 6, 3, 0])
    assert(first_negative([[1, 2], [3, -4]]) == Some((1, 1)))
}
```

A function can stand inside another one and is known in that block only. It does not see the variables around it; a
closure does.

### Generics & Closures
Generic structs and functions are monomorphized at compile time; closures support inline expressions or block bodies:

```faro
struct Box<T> {
    val: T,
}

fn identity<T>(x: T) -> T {
    return x
}

fn apply_twice(x: i64, f: fn(i64) -> i64) -> i64 {
    return f(f(x))
}

@test
fn test_generics_and_closures() {
    let b = Box<i64> { val: identity(21) }
    let doubled = apply_twice(b.val, |n: i64| n * 2)
    assert(doubled == 84)
}
```

A closure has its own copy of the variables around it and cannot change them (`E_CLOSURE_WRITE`): it gives new values back as its result. The closures of `task.scope` can change them.

Enums take type parameters too:

```faro
enum Tree<T> {
    Leaf(T),
    Node(Vec<Tree<T>>),
}

fn count<T>(t: Tree<T>) -> i64 {
    return match t {
        Tree.Leaf(_) => 1,
        Tree.Node(kids) => {
            let mut n: i64 = 0
            for k in kids { n = n + count(k) }
            n
        },
    }
}
```

A type parameter can be a number too. `const N: usize` is one, for the length of an array, and the body
uses `N` as a value. A call finds it from its arguments, or gets it as in `zeros<8>()`:

```faro
struct Ring<T, const N: usize> { at: [T; N], n: usize }

impl<T, const N: usize> Ring<T, N> {
    fn of(empty: T) -> Self { return Self(at: [empty; N], n: 0) }
    fn push(inout self, x: T) {
        self.at[self.n % N] = x
        self.n = self.n + 1
    }
}

fn sum<const N: usize>(xs: [i64; N]) -> i64 {
    let mut s = 0
    for x in xs { s = s + x }
    return s
}

fn zeros<const N: usize>() -> [u8; N] { return [0; N] }

fn main() {
    let mut last: Ring<i64, 3> = Ring.of(0)
    for i in 1..=5 { last.push(i) }
    assert(sum(last.at) == 12 && sum([1, 2]) == 3)
    assert(zeros<8>().len() == 8)
}
```

What stands for `N` is a number, a constant or another such parameter, but no calculation: `[u8; N + 1]` is an error.

A pattern of `match` can stand for several values with `|`, for a range of integers or characters, and
for the fields of a struct. Fields go by name, and `..` stands for the ones that are left. An arm with
`if` runs only when its condition holds:

```faro
struct Point { x: i64, y: i64 }

fn size(n: u8) -> str {
    return match n {
        0 | 1 => "tiny",
        2..=99 => "small",
        n if n % 100 == 0 => "round",
        100..=255 => "big",
    }
}

fn place(p: Point) -> String {
    return match p {
        Point(x: 0, y: 0) => "origin",
        Point(x: 0, y: n) | Point(x: n, y: 0) => f"axis {n}",
        Point(x, ..) if x < 0 => f"left {x}",
        Point(x, y) => f"{x},{y}",
    }
}

fn main() {
    assert(size(1) == "tiny" && size(200) == "round" && size(201) == "big")
    assert(place(Point(x: 3, y: 0)) == "axis 3" && place(Point(x: 3, y: 4)) == "3,4")
}
```

The compiler counts the values: `size` needs no `_`, since its arms take everything from 0 to 255. An
arm with `if` never counts. Every side of a `|` binds the same names. A number in a pattern ends at
9223372036854775807, also for `u64`, so a `match` on `u64` or `usize` always has a `_`.

A generic function can use an operator on its type parameter. Each call is checked with the types that it
has: `==` works on everything but functions and `unique` values, `<` on numbers, `char` and text (by its
bytes). Built-in types can have methods and traits too, also `impl<T> Vec<T>`, `impl Vec<String>` or
`impl<K, V> Map<K, V>`. A name that a built-in method has, such as `len`, is taken:

```faro
struct Point { x: i64, y: i64 }

trait Show { fn show(self) -> String }
impl Show for i64 { fn show(self) -> String { return self.to_string() } }
impl Show for str { fn show(self) -> String { return String.concat(["'", self, "'"]) } }

fn largest<T: Show>(xs: Vec<T>) -> String {
    let mut best = xs[0]
    for x in xs { if x > best { best = x } }
    return best.show()
}

fn position<T>(xs: Vec<T>, wanted: T) -> Option<usize> {
    for i in 0..xs.len() { if xs[i] == wanted { return Some(i) } }
    return None
}

fn main() {
    assert(largest([3, 9, 4]) == "9" && largest(["ab", "b"]) == "'b'")
    assert(position([Point(x: 1, y: 2), Point(x: 3, y: 4)], Point(x: 3, y: 4)) == Some(1))
}
```

`largest` of points is an error at the call: `'>' does not work on Point, and 'largest' uses it`.

### Traits: methods they write themselves, and operators

A trait can write a method itself, with a body that uses the others. An `impl` can leave such a method
out or write its own. `Self` is the type of the `impl`:

```faro
trait Shape {
    fn area(self) -> f64
    fn is_larger(self, other: Self) -> bool { return self.area() > other.area() }
}

struct Square { side: f64 }

impl Square { fn unit() -> Self { return Self(side: 1.0) } }
impl Shape for Square { fn area(self) -> f64 { return self.side * self.side } }

fn main() {
    assert(Square(side: 2.0).is_larger(Square.unit()))
}
```

A trait can leave a type open with `type`. Each `impl` says what it is, before its functions, and a
generic function calls it by its type parameter, as in `S.Item`:

```faro
trait Source {
    type Item
    fn next(inout self) -> Option<Self.Item>
}

struct Upto { at: i64, end: i64 }

impl Source for Upto {
    type Item = i64
    fn next(inout self) -> Option<i64> {
        if self.at >= self.end { return None }
        self.at = self.at + 1
        return Some(self.at)
    }
}

fn collect<S: Source>(from: S) -> Vec<S.Item> uses [Alloc] {
    let mut source = from
    let mut out: Vec<S.Item> = []
    for x in source { out.push(x) }
    return out
}

fn main() {
    assert(collect(Upto(at: 0, end: 3)) == [1, 2, 3])
}
```

`type Item: Show` asks for a type that has the trait `Show`. A field of a struct cannot be an `S.Item`;
give the struct a type parameter of its own for it.

Eight traits give your structs and enums an operator. You need no `use` for them:

| Operator | Trait and method |
| :--- | :--- |
| `+` `-` `*` `/` `%` | `Add.add`, `Sub.sub`, `Mul.mul`, `Div.div`, `Rem.rem`: `fn add(self, other: Self) -> Self` |
| `-x` | `Neg.neg`: `fn neg(self) -> Self` |
| `==` `!=` | `Eq.eq`: `fn eq(self, other: Self) -> bool` |
| `<` `<=` `>` `>=` | `Ord.cmp`: `fn cmp(self, other: Self) -> i64`, below 0 when `self` comes first |

```faro
struct Money { cents: i64, note: String }

impl Add for Money {
    fn add(self, other: Self) -> Self { return Money(cents: self.cents + other.cents, note: self.note) }
}
impl Eq for Money { fn eq(self, other: Self) -> bool { return self.cents == other.cents } }
impl Ord for Money { fn cmp(self, other: Self) -> i64 { return self.cents - other.cents } }

fn sum<T: Add>(xs: Vec<T>) -> T {
    let mut s = xs[0]
    for i in 1..xs.len() { s = s + xs[i] }
    return s
}

fn main() {
    let bus = Money(cents: 290, note: "bus")
    let tea = Money(cents: 180, note: "tea")
    assert(sum([bus, tea, tea]).cents == 650 && sum([1, 2, 3]) == 6)
    assert(tea < bus && [bus] == [Money(cents: 290, note: "train")])
}
```

Both sides have the same type. Without an `Eq` of its own, a type is equal when all of its fields are;
with one, lists and other values around it use it too. Such a type cannot be the key of a `Map`.

### Types that contain themselves

```faro
enum Expr { Num(i64), Plus(Expr, Expr), Minus(Expr) }

fn value(e: Expr) -> i64 {
    return match e {
        Expr.Num(n) => n,
        Expr.Plus(a, b) => value(a) + value(b),
        Expr.Minus(a) => -value(a),
    }
}

struct Node { value: i64, next: Option<Node> }

fn main() {
    assert(value(Expr.Plus(Expr.Num(5), Expr.Minus(Expr.Num(2)))) == 3)
    let list = Node(value: 1, next: Some(Node(value: 2, next: None)))
    assert(match list.next { Some(n) => n.value == 2, None => false })
}
```

There is no `Box` to write. The compiler keeps the inner values on the heap, so making one needs
`Alloc`. `faroc verify` skips functions that use such a type.

### Characters and text that never goes away

A `char` is one Unicode character: `'a'`, `'\n'`, `'é'`, `'\u{1F600}'`. `s.chars()` splits text into them, `sb.push_char(c)` and `c.to_string()` go back, `u32.from_char(c)` gives the number, and `char.from_u32(n)` traps when `n` is no character.

A `str` is borrowed, so a struct cannot keep one. `static str` can go anywhere; only literals and other `static str` values fit it.

```faro
struct Command { name: static str, key: char }

fn main() uses [Io] {
    let quit = Command(name: "quit", key: 'q')
    if quit.key == 'q' { println(quit.name) }
}
```

### Packages and names (`pub`, `use`, `mod`)

A package is everything under one `faro.toml`. What is not `pub` stays inside its package. Another package can read a `pub` field of a struct but not change it, so it has to call a method; it can build the struct only when all fields are `pub`.

The `pub` names of a dependency can be used directly. When two dependencies define the same name, say which one you mean:

```faro
use std.text             // text.split(...)
use std.csv.{parse}      // parse(...) is the one of std_csv

mod limits {
    pub const MAX: i64 = 10      // limits.MAX
}
```

`use std.text` refers to the package that calls itself `std_text`. Inside a package its own names come first.

### Explicit Capabilities (`uses [...]`)
A `pub` function without `uses [...]` is **pure**: it cannot allocate, nor touch files, the network, the clock or the console, and neither can anything that it calls. What a `pub` function or its callees need, it has to declare (`E_MISSING_CAP`). That goes for the methods of traits too: a generic function needs what the trait declares, and its caller needs what the methods of its own types use:

- `Alloc` — heap allocations (`String`, `Vec`, `Map`, `Shared`)
- `Io` — stdout/stderr/stdin/exit (`println`, `Io.print`, `Io.eprint`, `Io.exit`)
- `Fs` — filesystem (`Fs.read_to_string`, `Fs.read_at`, `Fs.write`, `Fs.exists`, `Fs.modified_ms`, ...)
- `Net` — POSIX TCP networking (`Net.tcp_listen`, `Net.tcp_connect`, ...)
- `Clock` — wall/monotonic clocks, the local time zone and sleep (`Clock.now_unix_ms`, `Clock.monotonic_ns`, `Clock.utc_offset_s`, `Clock.sleep_ms`)
- `Rand` — OS CSPRNG (`Rand.bytes`, `Rand.u64`)
- `Env` / `Process` — CLI args, environment variables, subprocess execution (`Process.exec`; `Process.exec_input` gives the program a text to read)

### Capabilities of your own (`cap`, `with`)

`cap` declares operations that a function may need without saying who carries them out. `with` binds a
value for the length of a block. Tests bind a fake in the same way. A type whose methods take
`inout self` is bound with `inout`, and the block has it to itself.

```faro
pub cap Journal {
    fn note(inout self, line: str)
}

struct Lines {
    all: Vec<String>,
}

impl Journal for Lines {
    fn note(inout self, line: str) {
        self.all.push(line.to_string())
    }
}

pub fn close_day(total: i64) uses [Journal, Alloc] {
    Journal.note(String.fmt("closed with {}", [total.to_string()]))
}

fn main() {
    let mut lines = Lines(all: Vec.new())
    with { Journal: inout lines } {
        close_day(12)
    }
    assert(lines.all[0] == "closed with 12")
}
```

A `pub` function, or one with `uses`, has to name every capability that it or its callees need, built in or
your own. A private function without `uses` gets them from its body, `main` and tests may use all of them, and
`faroc audit` and the limits of a package on its dependencies count what a function gets this way as well.
A closure that takes variables along keeps them in memory from the heap, so it asks for `Alloc`. One thing takes memory without
asking: writing to an element of a list that has a second owner copies the list.

### Contracts (`contract { require / ensure }`)
Attach preconditions and postconditions directly to function signatures (`result` refers to the return value):

```faro
pub fn clamp_i64(val: i64, lo: i64, hi: i64) -> i64
contract {
    require lo <= hi
    ensure result >= lo && result <= hi
} {
    if val < lo {
        return lo
    }
    if val > hi {
        return hi
    }
    return val
}
```

In `ensure`, `old(e)` is what `e` was when the function began. In a function that can fail, `ensure` speaks
about success and `onfail` about failure. A struct can carry an `invariant`, and `forall(a..b, |i| ...)` and
`exists(...)` range over integers:

```faro
enum MoveErr { Short }

struct Account {
    cents: i64,
    invariant cents >= 0
}

fn shift(inout from: Account, inout to: Account, n: i64) -> () ! MoveErr contract {
    require n >= 0
    ensure from.cents + to.cents == old(from.cents + to.cents)
    onfail from.cents == old(from.cents)
} {
    if from.cents < n { fail MoveErr.Short }
    from.cents = from.cents - n
    to.cents = to.cents + n
}
```

The invariant is checked where a literal builds the struct and after each function that takes it as `inout`,
not after an assignment to a field elsewhere.

### Values that must be given back (`unique`)

A `unique struct` is never copied, and every path has to consume it by passing it to a `take` parameter.
If it has a method `discard(take self)`, then `fail` and `?` call that on the way out, also for a value that came in as a `take` parameter.

- A parameter without `take` only looks at the value, and the caller still has it afterwards. `inout` may also change it.
- A struct with a unique value in a field is a `unique struct` too. In a function that got the whole with `take`, each such field has to be given away.
- An enum, `Option`, `Vec`, `Store` or tuple with a unique value in it follows the same rules. `match` and `for` leave such a value where it is, unless the body gives a part of it away; then they take the whole. `for d in list { d.close() }` is how a list ends.
- With `inout self` a method may give a field away if it puts a new value there: `let old = self.conn`, `self.conn = open()`, `old.close()`.
- A generic function can get a unique value if it treats its `T` like one: it must not return `x` twice or forget it.

```faro
unique struct Lease {
    id: i64,
}

impl Lease {
    fn discard(take self) {
        println(self.id.to_string().as_str())
    }
}

fn step(ok: bool) -> i64 ! String {
    if !ok { fail "stopped" }
    return 1
}

fn work(ok: bool) -> i64 ! String {
    let lease = Lease(id: 7)
    let n = step(ok)?
    lease.discard()
    return n
}
```

### Work done while compiling (`comptime`)

`const` values, `comptime { ... }`, `size_of(T)` and `align_of(T)` are computed by the compiler. It runs integer,
`bool` and text code, with calls and loops. A failing `assert` in a top-level `comptime` block stops the build.

```faro
const SIDE: usize = 4

struct Grid {
    cells: [u8; SIDE],
}

comptime { assert(size_of(Grid) == SIDE) }
```

### Collections with handles, places and slices

```faro
struct Item {
    n: i64,
}

fn main() {
    let mut store: Store<Item> = Store.new()
    let key = store.insert(Item(n: 1))
    match store.get_mut(key) {
        Some(item) => { item.n = 5 }
        None => {}
    }
    let gone = store.remove(key)
    assert(gone.is_some() && store.get(key).is_none())

    let mut xs: Vec<i64> = [1, 2, 3, 4]
    for inout x in xs { x = x * 10 }
    let middle = xs[1..3]
    assert(middle.len() == 2 && middle[0] == 20)
}
```

---

## 4. Tier 3 Z3 Contract Verification (`faroc verify`)

`faroc verify` proves functions that carry a `contract { ... }` block, `@total` or a loop with an `invariant`. It translates them to SMT-LIB and runs `z3`:

```bash
faroc verify std/core
```

Example output:
```text
verify clamp_i64 ... PROVED (Z3)
verify abs_i64 ... PROVED (Z3)
verify gcd_i64 ... PROVED (Z3)
verify result: 3 proved; 0 failed; 0 skipped
```

- `PROVED`: the contract holds for every input that satisfies `require`, on every path that does not trap.
- `FAILED (counterexample)`: Z3 found values that break it, and the next line shows them: `with s = Shape.Box(5), xs = [7]`. The command exits non-zero.
- `SKIPPED`: the function uses something the verifier does not model, or a function with a loop and no `ensure`, or Z3 gave no answer. Nothing is claimed about it.
- `--bitvec` models machine integers bit by bit and also requires that no arithmetic overflows.
- **Requirements**: `z3` installed in `PATH` (or `/opt/homebrew/bin/z3` on macOS).

The verifier knows integers of every width, `bool`, `char`, structs, enums, tuples, `Option`, `Result`, `Vec`, slices and fixed arrays, `match`, `?`, `defer`, `old`, methods, `inout` parameters, and `forall` and `exists` in contracts and invariants. Of a text it knows the length, the bytes and whether two are the same value. A call is replaced by the contract of the function, and by its body if it has none. Floats, `Map`, shared values, types that contain themselves and closures that change captured variables are not modelled.

### Loops

A `while` loop can state what holds before every iteration (`invariant`) and a value that shrinks but never drops below zero (`decreases`):

```faro
pub fn count_up(n: i64) -> i64 contract {
    require n >= 0
    ensure result == n
} {
    let mut i: i64 = 0
    while i < n
        invariant i >= 0 && i <= n
        decreases n - i
    {
        i = i + 1
    }
    return i
}
```

After a loop the verifier knows only the invariants and that the condition is false, so a proof about a loop needs invariants strong enough to imply the `ensure`. If they are missing, `faroc verify` tries simple ones itself (signs, which of two variables is larger, lengths) and prints those it used: `found for the loop in line 7: invariant i <= n && i >= 0`. Invariants are also checked at run time and trap with `loop invariant failed`. `decreases` is used only by the verifier.

`for i in a..b` takes `invariant` too. It holds before every pass and once more when the loop ends, with `i` equal to `b` (or to `a` if the range is empty). A `for` loop always ends, so it has no `decreases`. In `a..=b` the invariant is checked before every pass, and the proof also has it afterwards for `i` equal to `b + 1`, a value that need not fit the type; `--bitvec` skips such loops. In `for x in list` it is checked before every pass and at the end, and cannot use `x`.

More examples: [examples/verified_loops/verified_loops.faro](../examples/verified_loops/verified_loops.faro).

### Leaving out proved checks (`--verify-elide`)

`faroc build --verify-elide` removes a run-time check only where Z3 proved that this check cannot fail. `require` checks always stay, because callers may not be verified.

Functions need no contract for this: in `while i < v.len() { t = t + v[i]; i = i + 1 }` the check of `v[i]` goes and that of `t + v[i]` stays. The solver looks at every function, which takes minutes for a program of tens of thousands of lines. `--release` does the same only for functions with a contract.

### The audit view (`faroc audit`)

`faroc audit <files_or_dirs...>` prints a program without its function bodies, for the person who reviews it:

```text
pub fn try_debit(inout acc: Account, amount: u64) -> u64 ! LedgerErr
  uses []                                allocates: no, waits: no, unsafe: no
  errors: LedgerErr.Insufficient | LedgerErr.ZeroAmount
```

- Every type, with how its values are copied (`trivial`, `owned`, `unique` and so on) and whether they may go to another thread.
- Every public function with its comment, signature, capabilities, contract, and what is known about the proof of the contract.
- The errors that can really come out of it. `LedgerErr` has four variants; the compiler followed the calls and found that two of them get here. Where it cannot tell, it lists all that the signature allows, so none is missing.
- Every `with`: which value stands in for a capability, and what that value uses itself.
- Every `unsafe` block, raw hardware access and `static mut`, with its line.

`--show-private` lists private functions too, `--verify` asks Z3 about the contracts and tries them out first, and `--json` prints the same facts for tools.

### Trying contracts out (`faroc test --verify`)

A contract is a claim. `faroc test --verify` runs the tests, and then every function with a contract on 100 random inputs that meet its `require`:

```text
contract largest ... FAILED
  contract: ensure failed at src/lib.faro:12
  with xs = [-1]
contract RingBuf.new ... holds for 100 inputs; 9 of 10 wrong versions caught (90%)
  nothing notices at src/ring.faro:26:23 that `0` becomes `1`
```

- It makes numbers, text, lists, maps, structs and enums. For a struct with an `invariant` or private fields it calls the functions of its `impl`, as a program would. A `Clock` shows any time, and a `cap` of the program gives any answer.
- "Wrong versions" are the function with one change: `<` instead of `<=`, a number off by one, a condition turned round, an assignment left out. If neither the contract nor a test fails with it, the contract says too little there. Some changes make no difference to any caller, so 100% is not always possible.
- The inputs are the same every time. 64-bit integers stay below 2^31; `faroc verify` proves the rest.
- A function that uses `Io`, `Fs`, `Net` or `Process` does not run this way, and neither do wrong versions of it.

`--json` adds `verification` with the same facts. `faroc audit --verify` shows them next to the proof.

### Errors and the edits that mend them (`faroc check`, `faroc explain`)

`faroc check` prints JSON. `errors` has each error with its `code`, its place (`line` and `col` start at 0) and `verified_patches`:

```json
{"title": "Change '::' to '.'", "verified": true, "edits": [{"file": "a.faro", "start": 27, "end": 29, "replacement": "."}]}
```

- `start` and `end` are byte offsets in the file as it is now.
- `verified` is true if the compiler made the edit, checked the whole program again and found nothing wrong. If something else is wrong too, `verified` is false and `blocked_by` names the first error that is left.
- The first ten errors get patches. An error without an obvious edit has an empty list.

`faroc explain E_UNIQUE_NOT_CONSUMED` prints the rule behind an error with a wrong and a right example. [spec/errors.md](../spec/errors.md) has all of them on one page. Rust written out of habit has codes of its own, `E_RUSTISM_*`, that say what to write instead.

A model that writes Faro gets the language on a few pages from `faroc spec --ai`. `faroc mcp` offers the same as tools: `faro_check` returns the patches and `faro_explain` the explanations.

### Comparing contracts (`faroc audit --baseline`)

`faroc audit --baseline <old> <new>` exits non-zero if the new version promises less or demands more than the old one. Clauses are compared by meaning, so renaming a parameter or rewriting a condition is accepted, while replacing an `ensure` with `true` is reported as `ENSURE_WEAKENED`. A clause Z3 cannot compare must be unchanged. A changed function, method, constant or static that a contract uses is reported as `CONTRACT_HELPER_CHANGED`.

### Dependencies

```toml
[registry]
url = "https://example.com/faro-registry.git"

[dependencies]
json = "1.2"                                        # from the registry: 1.2.0 or later, below 2.0.0
http = { version = "0.4", allow_caps = ["Net"] }    # 0.4.0 or later, below 0.5.0
util = "../util"                                    # a directory
tool = { git = "https://example.com/tool.git", rev = "v1.0" }
```

```bash
faroc pkg add json              # the newest version; json@1.2 for the lowest that is enough
faroc pkg update                # raises the versions in faro.toml to the newest compatible ones
faroc pkg search js
faroc pkg lock                  # writes faro.lock, which --frozen builds and `pkg verify` check
```

A program holds every package once. Its version is the lowest that is enough for all who ask for it, so the same manifests always give the same versions. If two packages need versions that do not fit each other, the build stops and names both. Only the `[registry]` of the program itself counts, not those of its dependencies.

A registry is a git repository with one text file for each package, `index/<name>`, and one line in it for each version: version, commit, SHA-256, directory, address. The code stays in the repositories of its authors, and must have the recorded SHA-256. To publish, clone the registry and run:

```bash
faroc pkg publish ../registry .             # one commit in the clone; push it, or open a pull request
faroc pkg yank ../registry json 1.3.0       # no new program picks this version
```

`publish` refuses code that does not compile, uncommitted changes, a version that exists already, and dependencies that are not from a registry. `yank` also stops programs that need that version and have no compatible later one. There is no public registry yet.

### Bill of materials (`faroc audit --sbom`)

`faroc audit --sbom <pkg_dir>` prints a CycloneDX 1.5 JSON document that lists the package and all its dependencies. Each entry has the SHA-256 that `faro.lock` records, the capabilities its functions declare, and its number of `unsafe` blocks. The same sources always give the same bytes.

### Property tests

Where a proof is out of reach, `std/testing` checks a property on boundary values and random inputs:

```faro
@test
fn test_split_and_join() {
    prop_check_str(300, |s: str| str_join(str_split(s, ","), ",").as_str().eq(s))
}
```

On failure it shrinks the input first, and then traps with a message such as `property failed for [100, 7]`. The inputs are the same on every run. `prop_find_*` takes a seed and returns the shrunk input instead.

---

## 5. Concurrency (`AtomicI64`, `MutexI64`, `ChanI64`, `Task`)

Faro provides thread-safe reference-counted primitives in `runtime/faro_rt.{h,c}` and `std/sync`, plus structured OS-thread parallelism via `Task`:

- **`AtomicI64`** (`std/sync`: `atomic_counter_new`, `atomic_load`, `atomic_store`, `atomic_inc`, `atomic_dec`, `atomic_add`, `atomic_cas`)
- **`MutexI64`** (`std/sync`: `mutex_counter_new`, `mutex_get`, `mutex_set`, `mutex_add`)
- **`ChanI64`** (`std/sync`: `chan_new`, `chan_send`, `chan_try_recv`, `chan_recv`, `chan_close`, `chan_len`, `chan_drain_all`)
- **Structured task scopes**: `Task.scope_begin()`, `Task.spawn_parallel(scope, worker_fn, arg)`, and `Task.scope_end(scope)` (automatically joins all worker pthreads before returning):

```faro
let sc = Task.scope_begin()
Task.spawn_parallel(sc, worker_fn, listener_fd)
// ... main thread continues work ...
Task.scope_end(sc)
```

`task.scope` starts tasks from closures and waits for all of them. A task can change variables around it:

```faro
let mut total = 0
let mut names: Vec<String> = []
task.scope(|s| {
    s.spawn_parallel(|| { total = add_up(numbers) })
    s.spawn_parallel(|| { names.push("done") })
    s.spawn_parallel(|| check(numbers))    // Result<i64, CheckErr>
})?
```

- `s.spawn_parallel` runs the task on a thread of its own. `s.spawn` keeps it on the thread of the scope: with an `.await` inside it is a task that waits beside others, and without one it runs in place.
- A task that gives an `Err` ends the scope with that error. Tasks after it that have not started do not start. Threads that run already are waited for; of their errors the first in the order of the code counts, unless an `s.spawn` failed.
- What a parallel task changes belongs to it until the scope ends (`E_INOUT_ALIAS`), and the new value is there after the scope. Such a task starts directly in the scope, not in a loop. In a loop, collect through an `AtomicI64` or a channel.
- A parallel task cannot use a `Signal`, a register, a `unique` value or a closure from outside, nor a capability whose value changes itself (`E_NOT_SENDABLE`).

### Tasks that wait

A function with `uses [Async]` may wait. Its caller writes `.await` and needs `Async` too (`E_AWAIT`, `E_MISSING_CAP`):

```faro
fn fetch(pool: ConnPool, path: str) -> i64 uses [Alloc, Async, Net] {
    return http_pool_get(pool, path).await.status
}

fn main() uses [Alloc, Async, Io, Net] {
    let pool = conn_pool_new("127.0.0.1", 8080, 10)
    task.scope(|s| {
        for path in ["/a", "/b", "/c"] {
            s.spawn(|| {
                let status = fetch(pool, path).await
                println(String.concat([path, " ", status.to_string().as_str()]).as_str())
            })
        }
    })
}
```

- Tasks of one thread take turns. Another one runs only while a task waits: for the network, for a channel, or in `Clock.sleep_ms`. Between two waits nothing else changes your data, so these tasks may share values that threads may not.
- Work that computes for long, or reads files, holds up the others on its thread. Give it to `s.spawn_parallel`.
- A waiting task costs its stack: 1 MiB of addresses, of which only the pages it used take memory.
- On processors other than ARM64 and x86-64, and in Wasm, a task runs to its end before the next one starts.

### User interfaces (`std/ui`)

A function turns the state of the program into a `View`. The state is in signals, and a button or field has a closure that
changes them. Nothing changes the screen directly.

```text
fn counter(count: Signal<i64>) -> View uses [Alloc, Ui] {
    return column([
        text(f"Count: {Ui.read(count)}").style(TextStyle.Title),
        row([
            button("Less", || Ui.update(count, |n| n - 1)).enabled(Ui.read(count) > 0),
            button("More", || Ui.update(count, |n| n + 1)),
        ]).gap(8),
    ]).gap(12).padding(16)
}
```

`Screen.show` compares the new view with the last one and tells a `Backend` which controls to make, change, place and
remove. A control stays as long as its kind does, with its focus and cursor; in a list that changes, `.key(id)` says which
is which. `ui_render_html` and `ui_render_ansi` give a view as text, and `view.press("key")` presses a button in a test.
[examples/gui_demo](../examples/gui_demo) shows its view in a browser.

`ui_run` opens a window with the controls of the system, and comes back when a person closes it. It works on macOS, Windows and iOS and,
with GTK 4, on Linux (`libgtk-4-dev` on Debian and Ubuntu, `gtk4-devel` on Fedora, `gtk4` on Arch); elsewhere the build stops
with a message. Only a program that calls it is linked with the window system.

```text
fn main() uses [Alloc, Ui] {
    let count = Ui.signal(0)
    ui_run(App(title: "Counter", width: 320, height: 200), || counter(count))
    Ui.dispose(count)
}
```

`ui_test` takes the same arguments and makes the same controls, but shows nothing. A test uses them like a person:

```text
let t = ui_test(App(title: "Counter", width: 320, height: 200), || counter(count))
t.press("More")
assert(t.has("Count: 1") && t.is_enabled("Less"))
t.close()
```

On Linux a test needs a screen; without one, run it with `xvfb-run -a`.
`press`, `type_text`, `submit`, `text`, `is_enabled` and `is_checked` find a control by its text, its label or its key.
`pick`, `value`, `choose`, `asked` and `answer` do the same for the controls, menus and questions below, `scroll_to` scrolls, and `wait_for("Done")` lets the tasks run until the
window has such a control.
[examples/todo](../examples/todo) is a whole program, and [tools/ui/controls](../tools/ui/controls) has every control in
one window. While an input method puts letters together, the program hears
nothing and cannot change the field; the finished word is one change.

The other controls work like a field: they show a value of the state, and tell a closure the new one.

```text
column([
    text_area(Ui.read(notes), |s| Ui.set(notes, s)).label("Notes").grow(1),
    select(["Red", "Green"], Ui.read(color), |i| Ui.set(color, i)).label("Color"),
    slider(Ui.read(volume), 0, 10, |n| Ui.set(volume, n)).label("Volume"),
    progress(done, total),
    image("cover.png", "The cover of the book"),
])
```

`select` counts from 0, and -1 is nothing. `progress(0, 0)` moves for as long as nobody knows how much there is. `.label` is
what a screen reader says; `faroc check` and editors warn about a control in a list of views without one (`W_NO_LABEL`).
A picture without a meaning is `image_decorative(path)`.

The outermost view can have menus. On macOS they stand at the top of the screen, on Linux in the window. The shortcut is
Command with the letter on macOS and Control on Linux; a capital letter adds Shift.

```text
.menus([
    menu("File", [
        menu_item("Open…", || ui_open_file("Which file?", |path| Ui.set(name, path))).shortcut("o"),
        menu_line(),
        menu_item("Clear", || ui_confirm("Clear the notes?", "They are gone then.", "Clear", "Keep", || Ui.set(notes, ""))),
    ]),
])
```

`ui_alert`, `ui_confirm`, `ui_open_file` and `ui_save_file` ask in a window of the system. They come back at once, and the
closure runs when the person has answered, or never if they say no. `ui_save_file` gives only the path; the program writes
the file.

`ui_spawn` runs a closure as a task. It waits for the network or a time with `.await`, and the window goes on meanwhile. What
the task changes shows when it waits again or ends:

```text
button("Refresh", || ui_spawn(|| {
    Ui.set(state, "Loading…")
    Ui.set(state, load(address).await)
}))
```

A task that goes on for as long as the window asks `while ui_is_open()`. When the window closes, sleeping ends at once,
connections count as closed and channels as empty, and `ui_run` comes back when all tasks have ended. Work that keeps the
processor busy stops the window, so it belongs in `s.spawn_parallel` inside of the task, which hands its result over by a
channel.

`list(count, row_height, |i| ...)` scrolls through any number of rows. Only the rows that show exist, so keep what a person
types into one in the state. A hundred thousand rows are fine:

```text
list(i64.from_usize(files.len()), 24, |i| row([text(name_of(files, i)).grow(1), button("Open", || open(i))])).grow(1)
```

`ui_window` opens another window, on macOS, Windows and Linux; a phone shows only one. The window is there for as long as
a `Signal<bool>` is true. A person who closes the window clears it, and so can the program. What happens in one window shows
in the others too, because they have the same state. When the first window closes, all of them do:

```text
button("Edit", || ui_window(App(title: "Edit", width: 300, height: 200), is_editing, || column([
    text_field(Ui.read(name), |s| Ui.set(name, s)).label("Name"),
    button("Done", || Ui.set(is_editing, false)),
])))
```

`ui_window` does nothing while the signal is true. The menus are those of the first window, and their shortcuts work in all
of them. In a test, `press` and the others look for a control in every window, and `t.close_window("Name")` closes the one
that has it.

`ui_copy(text)` and `ui_paste(|text| ...)` use the clipboard. In `ui_test`, no question shows and the clipboard of the
person stays as it is.

### HTTP servers

`std/http` has a server for HTTP/1.1 and HTTP/2:

```faro
fn answer(inout x: HttpExchange) uses [Alloc, Net] {
    if x.path.as_str().eq("/hello") {
        let _ = http_reply(inout x, 200, "text/plain", "hello\n")
    } else {
        let _ = http_reply(inout x, 404, "text/plain", "not found\n")
    }
}

fn main() uses [Alloc, Async, Clock, Io, Net] {
    match http_listen("127.0.0.1", 8080, http_default_limits()) {
        Ok(server) => http_serve(server, |inout x: HttpExchange| answer(inout x)).await,
        Err(_) => println("port 8080 is taken"),
    }
}
```

- `http_body(inout x, max)` reads the whole request body, and `http_next(inout x)` the next part of it. `http_start` and `http_write` send an answer in parts. Both wait when the other side does not keep up, so neither large uploads nor large downloads fill the memory.
- `HttpLimits` bounds the size of the headers, the time a client may stay silent, and how many connections and requests run at one time. A client that breaks the protocol gets an error and is cut off.
- For more processors, call `http_serve` with the same server in several `s.spawn_parallel` tasks. `http_stop(server)` ends them all once their requests are answered.
- Without TLS, HTTP/2 works for clients that start with it (`curl --http2-prior-knowledge`, or a proxy in front). On open networks use HTTPS.
- `conn_pool_new(host, port, max)` in `std/net` shares connections between tasks and threads, for any protocol: `conn_pool_take`, then `conn_pool_give`. `http_pool_get` and `http_pool_send` use it to keep connections to a server open.

A proxy answers `CONNECT`, over HTTP/1.1 and HTTP/2, with `http_tunnel`. The path is the address that the client asks for, and the program decides who may go where:

```text
if x.method == "CONNECT" && x.path == "example.com:443" {
    match tcp_connect("example.com", 443) {
        Ok(to) => { let _ = http_tunnel(inout x, to) },
        Err(_) => { let _ = http_reply(inout x, 502, "text/plain", "") },
    }
}
```

### HTTPS and TLS

`std/tls` uses the TLS that the system has: Network.framework on macOS and iOS, OpenSSL 1.1.1 or newer on Linux, Schannel on Windows. Only a program that depends on `std/tls` is linked with it. On Linux it is found when the program first needs it; if it is missing, the error names the package.

```faro
fn main() uses [Alloc, Async, Io, Net] {
    let r = https_get("https://example.com/")
    println(if r.ok { r.body } else { r.error })

    // Connections that stay open.
    let pool = https_pool("example.com", 443, 4, "")
    println(f"{http_pool_get(pool, "/").await.status}")
    conn_pool_close(pool)
}
```

A server needs its certificate and key as PEM texts. It answers with HTTP/2 or HTTP/1.1, as the client likes:

```faro
fn serve(cert: str, key: str) uses [Alloc, Async, Clock, Io, Net] {
    match https_listen("0.0.0.0", 8443, cert, key, http_default_limits()) {
        Ok(server) => http_serve(server, |inout x: HttpExchange| answer(inout x)).await,
        Err(why) => println(why),
    }
}
```

- The certificate of a server is always checked, with its name and dates. To reach a server with an authority of your own, or one that signs its own certificate, give that certificate as the last argument of `https_pool` or `tls_connect`.
- `tls_connect(host, port, "")` and `tls_listen(host, port, cert, key)` are for other protocols. They give descriptors for `tcp_accept`, `tcp_read_chunk`, `tcp_write_all` and `tcp_close`.
- Let a length say where a message ends, not the end of the connection. On macOS and iOS the system ends both directions at once, so no answer comes after `tcp_shutdown(fd, true)`, and it does not tell a connection that someone cut from one that ended. Elsewhere reading gives an error after a cut.
- The oldest version is TLS 1.2. Windows has 1.3 since Windows 11 and Server 2022. While a server runs there, its key is in the key store of the user.

### Encryption and signatures

Keys, nonces and signatures are texts of raw bytes. `hex_encode` in `std/text` makes them readable.

```faro
// `key` comes from `random_bytes(32)`, or from `x25519` through `hkdf_sha256`.
fn seal_letter(key: str, text: str) -> Option<String> uses [Alloc, Rand] {
    let nonce = random_bytes(12)
    return match chacha20_poly1305_seal(key, nonce.as_str(), text, "") {
        Some(sealed) => Some(String.concat(nonce.as_str(), sealed.as_str())),
        None => None,
    }
}
```

- A nonce is for one message only. Random ones are fine for up to four billion messages with one key.
- `chacha20_poly1305_open` and `ed25519_verify` say no to anything that was changed.
- In this code no branch and no index depends on a secret. The C compiler and the processor are not checked for that, and nobody outside the project has audited it. For high stakes, use a library that has been.

### Statics

A `static` holds plain data that the compiler can compute: numbers, structs, enums without values, arrays, `static str`, and tables of type `static Slice<T>`. For state that threads share there are three types. Using one needs `uses [Global]`:

```faro
static TICKS: Atomic<u64> = Atomic.new(0)
static TOTALS: Mutex<Totals> = Mutex.new(Totals(sum: 0, count: 0))

fn record(n: i64) uses [Global] {
    let _ = TICKS.fetch_add(1, Ordering.Relaxed)
    TOTALS.with(|inout t| { t.sum = t.sum + n })
}

fn sum() -> i64 uses [Global] {
    return TOTALS.with(|t| t.sum)
}
```

- `Atomic<T>` of an integer type or `bool` has `load`, `store`, `swap` and `compare_exchange(expected, new, on_success, on_failure)`, which gives `Ok(old)` or `Err(found)`. Integers also have `fetch_add` and `fetch_sub`. The orders are those of C11.
- `Mutex<T>` lets other threads run while it waits. `SpinLock<T>` does not, and also works without an operating system. A lock inside its own `with` waits forever.
- A `static mut` can only be used in `unsafe { ... }` and with `uses [RawMem]`. `Hardware.addr_of(X)` needs neither.

See [examples/api_server/](../examples/api_server/) for a complete multi-threaded HTTP microservice using `Task.spawn_parallel` and `std/net`.

---

## 6. Commercial C ABI Embedding & Bare-Metal Targets

### Static Library + Standalone C11 Header (`--emit=lib`)
Compile any Faro package into a standalone `.a` static library and `.h` header for embedding in existing C/C++ applications (no `faro_rt.h` include required by the host):

```bash
faroc build --emit=lib --prefix faro_core --header build/faro_core_api.h -o build/libfaro_core.a std/core
cc -std=c11 -Wall -Wextra -Werror -Ibuild examples/c_abi_embed/host.c build/libfaro_core.a -pthread -o build/c_abi_host
./build/c_abi_host
```

See [examples/c_abi_embed/](../examples/c_abi_embed/) for the complete host example.

The functions of a library take and return numbers, `bool`, `char` and raw pointers; the header leaves others out.

### iOS (`--target=ios`, `--target=ios-sim`)

On a Mac with Xcode, `--target=ios` builds for an iPhone or iPad with iOS 15 or newer, and `--target=ios-sim` for the simulator. A library goes into a project of Xcode with its header:

```bash
faroc build --target=ios --emit=lib --prefix primes --header build/primes_api.h -o build/libprimes.a examples/ios_app
faroc test --target=ios-sim std/text      # in the simulator that is started
```

`Process.exec`, `Process.exec_input` and `Process.run` are errors there, since iOS lets no program start another.

`std/ui` works there with the controls of iOS: `faroc build --target=ios-sim -o Todo.app/todo examples/todo` makes the program, and a file `Info.plist` beside it makes the directory an app. It is the one of `examples/ios_app` with other names and without `UISceneConfigurations`. The window has the size of the screen without its edges and the keyboard. Menus are behind a button at the top, `ui_save_file` asks for a name in the documents of the app, and `ui_run` does not come back, since iOS ends an app from outside.

See [examples/ios_app/](../examples/ios_app/) for a whole app.

### Android (`--target=android`, `--target=android-x64`)

With the Android NDK, whose directory `ANDROID_NDK_HOME` names, `--target=android` builds for phones with ARM64 and Android 9 or newer, and `--target=android-x64` for the emulator on a PC. An app links the library into its own `.so`:

```bash
faroc build --target=android --emit=lib --prefix primes --header build/primes_api.h -o build/libprimes.a examples/ios_app
faroc test --target=android-x64 std/text      # on the phone or emulator that adb finds
```

An app sets `TMPDIR` to its cache directory before it uses `Env.temp_dir()`.

`std/ui` works there with the controls of Android. The program is a library that `runtime/android/FaroActivity.java` loads, the only Java that an app needs; `libfaro_app.so` is the name that it looks for:

```bash
mkdir -p build/apk/lib/arm64-v8a build/classes
faroc build --target=android -o build/apk/lib/arm64-v8a/libfaro_app.so examples/todo
javac --release 8 -cp $ANDROID_HOME/platforms/android-35/android.jar -d build/classes runtime/android/FaroActivity.java
$ANDROID_HOME/build-tools/35.0.0/d8 --min-api 28 --output build/apk build/classes/faro/*.class
```

Then `aapt2`, `zip`, `zipalign` and `apksigner` make the app as in [examples/android_app/](../examples/android_app/), with `runtime/android/AndroidManifest.xml`. In a project of Android Studio, put the Java file and the library in their directories instead.

- What the program writes goes to the log: `adb logcat -s faro`. `Env.temp_dir()` is the cache directory of the app, and relative paths begin in its directory for files.
- Pictures with a relative path can also be in the assets of the app.
- Menus are behind a button at the top, `ui_open_file` gives a copy of the file, `ui_save_file` asks for a name in the directory of the app, and `ui_run` does not come back, since Android ends an app from outside.
- `std/tls` uses the TLS of Java there, so it works only in an app and not in a program that `adb shell` starts. An app that begins in C itself, as a native activity does, calls `faro_tls_android(vm)` first. Servers offer no HTTP/2 on Android 9.
- `faroc test` runs no tests with a window there; `tools/phone_test.py` puts them into an app.

See [examples/android_app/](../examples/android_app/) for a whole app.

### Windows (`--target=windows`, `--target=windows-arm64`)

`faroc` runs on 64-bit Windows 10 and newer with MinGW-w64, whose `gcc` must be in `PATH`. In a shell of Git or MSYS2, `mingw32-make bootstrap` builds it. On other systems with MinGW-w64, `--target=windows` makes programs for Windows:

```sh
faroc build --target=windows -o app.exe examples/csv_cli
```

On computers with an ARM64 processor, `faroc` needs [llvm-mingw](https://github.com/mstorsjo/llvm-mingw) instead, and `--target=windows-arm64` uses its `aarch64-w64-mingw32-gcc` on every system. The C compiler of Visual Studio does not work, since the runtime needs `__attribute__`, `__builtin_*` and the threads of POSIX that MinGW-w64 has.

The programs need nothing but Windows. Texts are UTF-8 there too, and paths from `Env.current_dir()` and `Env.temp_dir()` have `/` between their parts, which Windows takes. `Process.exec` starts no `.bat` and `.cmd` files, because their arguments cannot be quoted safely. The windows of `std/ui` have the light look of Windows, also when the system is dark, and a dangerous button looks like the others.

### WebAssembly and native objects (`--emit=wasm`, `wasi`, `arm64-obj`, `x64-obj`, `arm64-elf`, `x64-elf`)

These write machine code themselves, without a C compiler:

```bash
faroc build --emit=wasm -o app.wasm app.faro      # functions for a host such as a browser
faroc build --emit=wasi -o app.wasm app.faro      # a program for a WASI host, started from `main`
faroc build --emit=arm64-obj -o app.o app.faro    # Mach-O for Apple silicon; `x64-obj` for Intel Macs
faroc build --emit=x64-elf -o app.o app.faro      # ELF for Linux on x86-64; `arm64-elf` for ARM64
```

They compile functions on numbers, `bool`, `char`, `str`, structs, enums, tuples, `Option` and `Result`, with generics, methods, `match`, `?`, `defer`, `inout` and contracts. Checks trap as they do through C. In a library what needs the heap (`String`, `Vec`, `Map`, closures) is left out, and `faroc` says which public function was left out and why.

Only `pub` functions are exported. Each number is passed on its own: a struct is its fields in order, a `str` is an address and a length, an enum is the number of its variant followed by the values of all variants, and `Option` and `Result` begin with a `bool`. A function with several results returns them as WebAssembly's multiple values, and in `x0`, `x1`, … and `d0`, `d1`, … on ARM64, where the ninth and later ones go on the stack above the arguments. On x86-64 they are in `rax`, `rdx`, `rsi`, `rdi`, `r8`, `r9` and `xmm0` to `xmm7`. An `inout` parameter is passed in and returned after the result.

Every module exports its `memory`. Addresses from the exported global `__heap_base` on are free for the host:

```js
const [at, length] = exports.greet(1);                 // pub fn greet(formal: bool) -> static str
const text = new TextDecoder().decode(new Uint8Array(exports.memory.buffer, Number(at), Number(length)));

const bytes = new TextEncoder().encode("banana");      // pub fn count(text: str, b: u8) -> i64
new Uint8Array(exports.memory.buffer).set(bytes, exports.__heap_base.value);
exports.count(BigInt(exports.__heap_base.value), BigInt(bytes.length), 97);
```

A WASI program also has `println`, `Io.print`, `Io.eprint`, `Io.exit`, `panic` with its message, and values on the heap: `String`, `StringBuilder`, `Vec`, `Map`, slices and closures, which behave as they do through C. So do `Fs`, `Env`, `Clock`, `Rand` and `Io.read_line`, on the functions of `wasi_snapshot_preview1`. A program finds only files in the directories that its host opened for it, under the names that the host gave them; anything else is `NotFound`. WASI has no modes of files (`Fs.mode` and `Fs.set_mode` are `Err(IoErr.Other)`) and no time zone (`Clock.utc_offset_s` is 0). Node.js on Windows cannot list a directory (`Fs.read_dir`) for such a program. Other programs, threads and the network are missing, since `wasi_snapshot_preview1` has no functions for them. Memory that nothing refers to any more is collected while the program runs. When `main` needs something that is missing, `faroc` says what and writes nothing. [examples/wasi_text/](../examples/wasi_text/) runs one with Node.js.

The modules use the bulk memory and SIMD instructions, which every current engine has.

### Calling C, and raw pointers

`Ptr<T>` and `MutPtr<T>` are `const` and plain pointers on the C side. Calling an `extern` function needs `unsafe` and `uses [Ffi]`. Making a pointer from an address, `read()` and `write(v)` need `unsafe` and `uses [RawMem]`. `@export("C")` gives a function its own name as a C symbol.

```faro
extern "C" {
    fn strlen(s: Ptr<u8>) -> usize
}

@export("C")
pub fn is_blank(s: Ptr<u8>) -> bool uses [Ffi] {
    return unsafe { strlen(s) } == 0
}
```

### Bare-Metal Freestanding (`--freestanding`)
Pure (`uses []`) Faro code can be emitted with zero libc imports, zero heap allocation, and zero reference counting using `--freestanding`:

```bash
faroc emit-c --freestanding -o build/std_core_fs.c std/core
cc -std=c11 -ffreestanding -fno-builtin -Wall -Wextra -Werror -Iruntime -c build/std_core_fs.c -o build/std_core_fs.o
```

See [examples/baremetal_qemu_arm64/](../examples/baremetal_qemu_arm64/) for AArch64 kernels that write to a UART, and [examples/baremetal_qemu_riscv64/](../examples/baremetal_qemu_riscv64/) for RISC-V 64.

`Hardware.mmio_read_u32(addr)` and its siblings reach the devices, and `Hardware.read_reg("cntfrq_el0")`, `Hardware.write_reg("mie", v)` and `Hardware.asm("wfi")` the processor (ARM64 and RISC-V). They need `unsafe`, and the names are literals. A function with `@interrupt` is a plain function for C: the vector code of the board saves the registers and calls it, as `boot.S` does in both examples. What it shares with the rest of the program lies in a `static mut`, through `Hardware.atomic_load_u64(Hardware.addr_of(TICKS))` and the like.

`--heap=64K` gives such a program a heap: a block of that size (`65536`, `64K`, `2M`) that is part of the program. `String`, `Vec`, `Map`, closures and `to_string()` work there as elsewhere, with reference counts. The program needs a `@panic_handler`, which every trap calls, also the one of a full heap (`out of memory`). It is compiled together with `runtime/bare/faro_bare.c`, which needs no C library:

```bash
faroc emit-c --freestanding --heap=64K -o build/app.c app.faro
aarch64-linux-gnu-gcc -std=c11 -ffreestanding -nostdlib -O2 -mstrict-align -mno-outline-atomics \
    -Iruntime/bare -Iruntime -T linker.ld boot.S build/app.c runtime/bare/faro_bare.c -lgcc -o app.elf
```

Functions with `@export("name")` or `@interrupt` get a C name, and take and return numbers, `bool`, `char` and raw pointers. They cannot use `Fs`, `Net`, `Io`, `Clock` or another capability that needs an operating system. The boot code has to clear `.bss` and to allow floating-point instructions first. A function with `@interrupt` can use `Alloc`: no interrupt comes while the heap changes. On ARM64, RISC-V in machine mode, Cortex-M and x86-64 the runtime turns them off itself; for others, or with `-DFARO_BARE_OWN`, the program brings `faro_bare_irq_off` and `faro_bare_irq_back` in C.

For several processors, compile the C files and `boot.S` with `-DFARO_BARE_CORES=2`. They share the heap, and the boot code of each one calls `faro_bare_core(n)` first, on ARM64 and RISC-V. The linker script says how much each has for itself, with `__tbss_size = SIZEOF(.tbss);`. On an ARM64 board the MMU and the caches have to be on, or the processors do not see each other's locks. `cores_demo.faro` in the example for ARM64 has it all.

---

## 7. Standard Library & API Docs

Faro ships 23 packages under `std/` (see [std/README.md](../std/README.md) and the full auto-generated reference [docs/std-api.md](std-api.md)).

Generate Markdown API docs for your own packages anytime with:

```bash
faroc doc --title "My Package API" -o docs/api.md my_pkg
```

---

## 8. Editor Setup (`faroc lsp`)

Both editor extensions connect directly to `faroc lsp` over stdio JSON-RPC (diagnostics, hover, go-to-definition, references, rename, quick fixes, formatting, completion by type, help with arguments, symbols of all packages, colors by what a name is, and capability inlay hints):

- **Zed** ([editors/zed-faro/README.md](../editors/zed-faro/README.md)):
  1. Run `make install PREFIX="$HOME/.local"`.
  2. In Zed, open the Command Palette (`Cmd+Shift+P` / `Ctrl+Shift+P`) → **`zed: install dev extension`** → select `editors/zed-faro`.
  3. Includes syntax queries (`highlights.scm`, `indents.scm`, `brackets.scm`, `outline.scm`) and gutter ▶ Run/Test buttons (`runnables.scm`).
- **VS Code** ([editors/vscode-faro/README.md](../editors/vscode-faro/README.md)):
  1. Run `make install PREFIX="$HOME/.local"`.
  2. Symlink `editors/vscode-faro` into `~/.vscode/extensions/vscode-faro` (or press `F5` inside `editors/vscode-faro`).
  3. Set `"faro.serverPath"` in VS Code settings if `faroc` is not on your default `PATH`.

A rename answers with nothing rather than with half of the places. That happens while the package has a syntax error, for methods of a trait, for names that two packages define, and when the type of a value before `.name` is not known. The server reads the whole package again for every request; for the 29,000 lines of the compiler a completion takes about 0.4 seconds of CPU time.

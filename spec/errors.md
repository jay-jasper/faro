# Errors of `faroc`

`faroc explain <code>` prints one of these sections. `make test-errors` compiles every example: the first one of a section has the error, and the second one has none.

Codes that begin with `E_RUSTISM_` are for what one writes out of habit from Rust. Codes that begin with `W_` are warnings: the program is correct and runs. `faroc check` lists them in `warnings`, and editors show them.

## E_AMBIGUOUS_NAME

Two packages that the program uses define this name. Say which one you mean with `use`.

Wrong:

```text
let r = parse(s)            // json and csv both have a 'parse'
```

Right:

```text
use json.{parse}

let r = parse(s)
```

## E_ARG_MISMATCH

A call gives too many or too few arguments, one of the wrong type, or one without `inout` where the function changes it. `inout` stands in the function and in the call.

Wrong:

```faro
fn add_one(inout n: i64) { n = n + 1 }

fn main() {
    let mut a = 1
    add_one(a)
}
```

Right:

```faro
fn add_one(inout n: i64) { n = n + 1 }

fn main() {
    let mut a = 1
    add_one(inout a)
}
```

## E_AWAIT

A function with `uses [Async]` can wait. It is called with `.await`, and only such a function is.

Wrong:

```faro
fn nap() uses [Async, Clock] { Clock.sleep_ms(1).await }

fn main() uses [Async, Clock] {
    nap()
}
```

Right:

```faro
fn nap() uses [Async, Clock] { Clock.sleep_ms(1).await }

fn main() uses [Async, Clock] {
    nap().await
}
```

## E_BUILTIN_OPERATOR

`impl Add`, `Eq` and the other traits of operators are for your own structs and enums. What `+` and `==` mean for numbers, text and lists cannot change.

Wrong:

```faro
impl Eq for f64 {
    fn eq(self, other: Self) -> bool { return self - other < 0.001 && other - self < 0.001 }
}

fn main() { }
```

Right:

```faro
struct Metres { n: f64 }

impl Eq for Metres {
    fn eq(self, other: Self) -> bool { return self.n - other.n < 0.001 && other.n - self.n < 0.001 }
}

fn main() { }
```

## E_CANNOT_INFER

Nothing around the value says what type it has. Write the type at the variable.

Wrong:

```faro
fn main() {
    let x = None
}
```

Right:

```faro
fn main() {
    let x: Option<i64> = None
}
```

## E_CAP_FIREWALL

A dependency uses a capability that `allow_caps` in `faro.toml` does not give it. Check why it needs the capability before you allow it.

Wrong:

```text
[dependencies]
json = { path = "../json", allow_caps = [] }          # but json reads files
```

Right:

```text
[dependencies]
json = { path = "../json", allow_caps = ["Fs"] }
```

## E_CAP_IMPL

`with` puts a value in the place of a capability. The type of the value must implement that capability, and every operation of a `cap` takes `self`.

Wrong:

```faro
cap Log { fn put(inout self, n: i64) }
struct Mem { n: i64 }

fn main() {
    let mut m = Mem(n: 0)
    with { Log: inout m } { Log.put(1) }
}
```

Right:

```faro
cap Log { fn put(inout self, n: i64) }
struct Mem { n: i64 }
impl Log for Mem { fn put(inout self, n: i64) { self.n = n } }

fn main() {
    let mut m = Mem(n: 0)
    with { Log: inout m } { Log.put(1) }
}
```

## E_CLOSURE_WRITE

A closure has its own copy of the variables around it, and starts with that copy each time it runs. A change to one would be lost. Give the new value back as the result, or take the variable as an `inout` parameter. The closures of `task.scope` can change variables around them.

Wrong:

```faro
fn each(xs: Vec<i64>, f: fn(i64)) {
    for x in xs { f(x) }
}

fn main() uses [Alloc] {
    let mut sum = 0
    each([1, 2], |x| { sum = sum + x })
}
```

Right:

```faro
fn fold(xs: Vec<i64>, start: i64, f: fn(i64, i64) -> i64) -> i64 {
    let mut total = start
    for x in xs { total = f(total, x) }
    return total
}

fn main() uses [Alloc] {
    let sum = fold([1, 2], 0, |total, x| total + x)
}
```

## E_COMPTIME

The value must be known while compiling, and this one is not, or computing it fails.

Wrong:

```faro
const N: i64 = 1 / 0

fn main() { }
```

Right:

```faro
const N: i64 = 10 / 2

fn main() { }
```

## E_CONTRACT_IMPURE

Contracts are checked and may be left out, so they must not change anything: no capabilities, and no methods that change their receiver. They cannot leave the function with `?` either.

Wrong:

```faro
fn now() -> i64 uses [Clock] { return Clock.now_unix_ms() }

fn f(n: i64) -> i64 contract { require n < now() } { return n }

fn main() { }
```

Right:

```faro
fn f(n: i64, now: i64) -> i64 contract { require n < now } { return n }

fn main() { }
```

## E_DUPLICATE_DEF

Two things in one package, or two fields or variants of one type, have the same name.

Wrong:

```faro
fn size() -> i64 { return 1 }
fn size() -> i64 { return 2 }

fn main() { }
```

Right:

```faro
fn size() -> i64 { return 1 }
fn big_size() -> i64 { return 2 }

fn main() { }
```

## E_ENDLESS_TYPE

Every value of this type would contain another one of the same type, and so on. A type can contain itself, but some value has to end: put the inner one in an `Option` or a `Vec`, or give the enum a variant without one. A `unique` struct cannot contain itself, only a `Vec` of its own type.

Wrong:

```faro
struct Node { value: i64, next: Node }

fn main() { }
```

Right:

```faro
struct Node { value: i64, next: Option<Node> }

enum Expr { Num(i64), Add(Expr, Expr) }

fn main() { }
```

## E_IMMUTABLE_ASSIGN

Only `let mut` variables, `inout` parameters and `static mut` can change. That holds for their fields and elements too, for `inout` arguments, and for methods that change their value, such as `push`.

Wrong:

```faro
fn main() {
    let n = 1
    n = 2
}
```

Right:

```faro
fn main() {
    let mut n = 1
    n = 2
}
```

## E_INOUT_ALIAS

While a function changes a value through `inout`, no other argument may be that value or a part of it. For two elements of a list there is `v.swap(i, j)`.

Wrong:

```faro
fn move_to(inout a: i64, inout b: i64) { b = a }

fn main() {
    let mut n = 1
    move_to(inout n, inout n)
}
```

Right:

```faro
fn move_to(inout a: i64, inout b: i64) { b = a }

fn main() {
    let mut n = 1
    let mut m = 2
    move_to(inout n, inout m)
}
```

## E_MISSING_CAP

A function names in `uses [...]` what it and the functions it calls do to the world: `Alloc` for memory from the heap, `Fs` for files, `Clock` for time. Only `pub` functions, `main` and tests have to; for private ones the compiler finds out.

Wrong:

```faro
pub fn stamp() -> i64 { return Clock.now_unix_ms() }

fn main() { }
```

Right:

```faro
pub fn stamp() -> i64 uses [Clock] { return Clock.now_unix_ms() }

fn main() { }
```

## E_MISSING_FIELD

A new struct needs a value for each field.

Wrong:

```faro
struct P { x: i64, y: i64 }

fn main() {
    let p = P(x: 1)
}
```

Right:

```faro
struct P { x: i64, y: i64 }

fn main() {
    let p = P(x: 1, y: 2)
}
```

## E_MISSING_RETURN

Every way through the function must end with `return`. The last expression of a body is not its result. The same goes for a closure with a body in `{ }`; `|n| n * 2` needs no `return`.

Wrong:

```faro
fn double(n: i64) -> i64 {
    n * 2
}

fn main() { }
```

Right:

```faro
fn double(n: i64) -> i64 {
    return n * 2
}

fn main() { }
```

## E_MISSING_TRAIT_METHOD

An `impl Trait for Type` has all methods of the trait. It can leave out those that the trait writes itself. It also says what each `type` of the trait is, as in `type Item = i64`.

Wrong:

```faro
trait Shape {
    fn area(self) -> i64
    fn sides(self) -> i64
}
struct Square { a: i64 }
impl Shape for Square {
    fn area(self) -> i64 { return self.a * self.a }
}

fn main() { }
```

Right:

```faro
trait Shape {
    fn area(self) -> i64
    fn sides(self) -> i64
}
struct Square { a: i64 }
impl Shape for Square {
    fn area(self) -> i64 { return self.a * self.a }
    fn sides(self) -> i64 { return 4 }
}

fn main() { }
```

## E_NON_EXHAUSTIVE_MATCH

A `match` has an arm for every value there can be. `_` stands for all that are left. An arm with `if` does not count, since its condition can be false. Ranges count: `0..=255` is every `u8`.

Wrong:

```faro
enum Light { Red, Green }

fn go(l: Light) -> bool {
    return match l {
        Light.Green => true,
    }
}

fn main() { }
```

Right:

```faro
enum Light { Red, Green }

fn go(l: Light) -> bool {
    return match l {
        Light.Green => true,
        Light.Red => false,
    }
}

fn main() { }
```

## E_NOT_SENDABLE

A parallel task runs on another thread and gets its own copy of what it uses. Closures, `unique` values, views and pointers cannot go there.

Wrong:

```faro
fn main() uses [Alloc, Async] {
    let k = 2
    let f = |x: i64| x * k
    task.scope(|s| {
        s.spawn_parallel(|| f(3))
    }).await
}
```

Right:

```faro
fn main() uses [Alloc, Async] {
    let k = 2
    task.scope(|s| {
        s.spawn_parallel(|| 3 * k)
    }).await
}
```

## E_PRIVATE

What has no `pub` belongs to its package. Use what the package offers, or make the name `pub` if the package is yours.

Wrong:

```text
// in package bank
fn check(id: u64) -> bool { ... }

// in another package
let ok = bank.check(7)
```

Right:

```text
// in package bank
pub fn check(id: u64) -> bool { ... }

// in another package
let ok = bank.check(7)
```

## E_READONLY_FIELD

Other packages can read a `pub` field of this type, and change it only through its methods.

Wrong:

```text
account.balance = 10          // in another package
```

Right:

```text
account.deposit(10)
```

## E_RECURSION_LIMIT

More than 256 levels of brackets, or links of one chain. Split the expression up with `let`.

Wrong:

```text
let n = ((((... 300 brackets ...))))
```

Right:

```text
let inner = ...
let n = (inner)
```

## E_RET_MISMATCH

`return` gives a value of another type than the function announces.

Wrong:

```faro
fn size(s: str) -> usize {
    return "many"
}

fn main() { }
```

Right:

```faro
fn size(s: str) -> usize {
    return s.len()
}

fn main() { }
```

## E_RUSTISM_ASYNC_FN

There is no `async`. A function that can wait has `uses [Async]`.

Wrong:

```faro
async fn load() { }

fn main() { }
```

Right:

```faro
fn load() uses [Async] { }

fn main() { }
```

## E_RUSTISM_ATTRIBUTE

Attributes are written `@name`. Comparing and copying need no `derive`.

Wrong:

```faro
#[derive(Clone, PartialEq)]
struct P { x: i64 }

fn main() { }
```

Right:

```faro
struct P { x: i64 }

fn main() { }
```

## E_RUSTISM_CLONE

Assigning a value or passing it on copies it, and the memory is shared until one of the two changes.

Wrong:

```faro
fn main() uses [Alloc] {
    let a = [1, 2]
    let mut b = a.clone()
    b.push(3)
}
```

Right:

```faro
fn main() uses [Alloc] {
    let a = [1, 2]
    let mut b = a
    b.push(3)
}
```

## E_RUSTISM_COMPOUND_ASSIGN

There is no `+=`, `-=`, `*=`, `/=` or `%=`.

Wrong:

```faro
fn main() {
    let mut n = 1
    n += 2
}
```

Right:

```faro
fn main() {
    let mut n = 1
    n = n + 2
}
```

## E_RUSTISM_DEREF

Borrowed values are used like any other; there is no `*`.

Wrong:

```faro
fn set(inout n: i64) {
    *n = 3
}

fn main() { }
```

Right:

```faro
fn set(inout n: i64) {
    n = 3
}

fn main() { }
```

## E_RUSTISM_DOUBLE_COLON

Packages, types and variants are joined with `.`.

Wrong:

```faro
fn main() uses [Alloc] {
    let v: Vec<u8> = Vec::new()
}
```

Right:

```faro
fn main() uses [Alloc] {
    let v: Vec<u8> = Vec.new()
}
```

## E_RUSTISM_DYN_IMPL_TRAIT

A trait is not a type. Write a generic parameter, or an enum of the types it can be.

Wrong:

```faro
trait Shape { fn area(self) -> i64 }

fn show(s: dyn Shape) -> i64 { return s.area() }

fn main() { }
```

Right:

```faro
trait Shape { fn area(self) -> i64 }

fn show<T: Shape>(s: T) -> i64 { return s.area() }

fn main() { }
```

## E_RUSTISM_IF_LET

Patterns stand in `match` only.

Wrong:

```faro
fn f(o: Option<i64>) -> i64 {
    if let Some(n) = o { return n }
    return 0
}

fn main() { }
```

Right:

```faro
fn f(o: Option<i64>) -> i64 {
    return match o {
        Some(n) => n,
        None => 0,
    }
}

fn main() { }
```

## E_RUSTISM_ITER

`for` goes through a list directly. `for inout x in list` changes the elements.

Wrong:

```faro
fn sum(v: Vec<i64>) -> i64 {
    let mut t = 0
    for x in v.iter() { t = t + x }
    return t
}

fn main() { }
```

Right:

```faro
fn sum(v: Vec<i64>) -> i64 {
    let mut t = 0
    for x in v { t = t + x }
    return t
}

fn main() { }
```

## E_RUSTISM_LABEL

A label starts with `@` and has no `:` after it, also in `break @rows` and `continue @rows`.

Wrong:

```faro
fn main() {
    'rows: for i in 0..3 {
        break 'rows
    }
}
```

Right:

```faro
fn main() {
    @rows for i in 0..3 {
        break @rows
    }
}
```

## E_RUSTISM_LIFETIME

There are no lifetimes. A type that holds a `str` or a `Slice` is a `view struct`.

Wrong:

```faro
struct Word<'a> { text: &'a str }

fn main() { }
```

Right:

```faro
view struct Word { text: str }

fn main() { }
```

## E_RUSTISM_LOOP

There is no `loop`.

Wrong:

```faro
fn main() {
    loop { break }
}
```

Right:

```faro
fn main() {
    while true { break }
}
```

## E_RUSTISM_MACRO

There are no macros. `println`, `assert` and `panic` are functions, `[a, b]` makes a list, and `String.fmt` puts text into the places marked `{}`.

Wrong:

```faro
fn main() uses [Alloc] {
    println!("{} apples", 3)
}
```

Right:

```faro
fn main() uses [Alloc] {
    println(String.fmt("{} apples", [3.to_string()]).as_str())
}
```

## E_RUSTISM_MOVE

There is no `move`. A closure always has its own copy of what it uses.

Wrong:

```faro
fn main() uses [Alloc] {
    let a = 1
    let f = move || a
}
```

Right:

```faro
fn main() uses [Alloc] {
    let a = 1
    let f = || a
}
```

## E_RUSTISM_MUT_PARAM

A parameter does not change, unless it is `inout`, and then the caller sees it.

Wrong:

```faro
fn f(mut n: i64) -> i64 {
    n = n + 1
    return n
}

fn main() { }
```

Right:

```faro
fn f(n: i64) -> i64 {
    let mut m = n
    m = m + 1
    return m
}

fn main() { }
```

## E_RUSTISM_PUB_CRATE

What is not `pub` can be used in the whole package already.

Wrong:

```faro
pub(crate) fn f() { }

fn main() { }
```

Right:

```faro
fn f() { }

fn main() { }
```

## E_RUSTISM_REF_BORROW

There is no `&`. A parameter only borrows what it gets, and `inout` lets a function change it.

Wrong:

```faro
fn grow(n: &mut i64) { n = n + 1 }

fn main() { }
```

Right:

```faro
fn grow(inout n: i64) { n = n + 1 }

fn main() { }
```

## E_RUSTISM_STRING_ADD

`+` is for numbers. `String.concat` joins text.

Wrong:

```faro
fn hello(name: str) -> String uses [Alloc] {
    return "hello " + name
}

fn main() { }
```

Right:

```faro
fn hello(name: str) -> String uses [Alloc] {
    return String.concat("hello ", name)
}

fn main() { }
```

## E_RUSTISM_TURBOFISH

A call does not name types. The variable does.

Wrong:

```faro
fn main() uses [Alloc] {
    let v = Vec::<u8>::new()
}
```

Right:

```faro
fn main() uses [Alloc] {
    let v: Vec<u8> = Vec.new()
}
```

## E_RUSTISM_UNWRAP

`match` says what happens if there is no value. `?` passes the error of a `Result`, or `None`, on. `std/core` has `unwrap_or(other)`.

Wrong:

```faro
fn age(m: Map<str, i64>) -> i64 {
    return m.get("ann").unwrap()
}

fn main() { }
```

Right:

```faro
fn age(m: Map<str, i64>) -> i64 {
    return match m.get("ann") {
        Some(n) => n,
        None => 0,
    }
}

fn main() { }
```

## E_RUSTISM_WHERE

What a type parameter must be able to do stands at the parameter.

Wrong:

```faro
trait Shape { fn area(self) -> i64 }

fn show<T>(s: T) -> i64 where T: Shape { return s.area() }

fn main() { }
```

Right:

```faro
trait Shape { fn area(self) -> i64 }

fn show<T: Shape>(s: T) -> i64 { return s.area() }

fn main() { }
```

## E_STATIC_TYPE

A `static` lies in the program itself and holds plain data. Lists, maps and text built while running need memory from the heap.

Wrong:

```faro
static NAMES: Vec<i64> = [1, 2]

fn main() { }
```

Right:

```faro
static NAMES: static Slice<i64> = [1, 2]

fn main() { }
```

## E_SYNTAX

The text does not follow the grammar. The message says what the parser expected at that place; the cause is there or right before it.

Wrong:

```faro
fn main() {
    let = 3
}
```

Right:

```faro
fn main() {
    let n = 3
}
```

## E_TOTAL_IMPURE

A `@total` function always ends and depends on its arguments only, so it has no `uses [...]`.

Wrong:

```faro
@total
fn f(n: i64) -> i64 uses [Clock] { return n }

fn main() { }
```

Right:

```faro
@total
fn f(n: i64) -> i64 { return n }

fn main() { }
```

## E_TRAIT_SIGNATURE

A method in `impl Trait for Type` takes and gives the types that the trait says. `Self` in the trait stands for the type of the `impl`.

Wrong:

```faro
trait Shape { fn scaled(self, by: i64) -> Self }
struct Square { a: i64 }
impl Shape for Square {
    fn scaled(self, by: i64) -> i64 { return self.a * by }
}

fn main() { }
```

Right:

```faro
trait Shape { fn scaled(self, by: i64) -> Self }
struct Square { a: i64 }
impl Shape for Square {
    fn scaled(self, by: i64) -> Self { return Square(a: self.a * by) }
}

fn main() { }
```

## E_TYPE_ARGS

A generic type gets as many types in `<...>` as it has parameters. For `const N: usize` it gets a number, a constant or another constant parameter, and the length of an array is one of these too.

Wrong:

```faro
struct Pair<A, B> { a: A, b: B }

fn f(p: Pair<i64>) { }

fn main() { }
```

Right:

```faro
struct Pair<A, B> { a: A, b: B }

fn f(p: Pair<i64, bool>) { }

fn main() { }
```

## E_TYPE_MISMATCH

A value has another type than its place needs. Nothing is converted silently: write `i64.from_u32(x)`, `s.as_str()`, `n.to_string()`.

Wrong:

```faro
fn main() {
    let a: u32 = 1
    let b: i64 = a
}
```

Right:

```faro
fn main() {
    let a: u32 = 1
    let b: i64 = i64.from_u32(a)
}
```

## E_UNDEFINED_IDENT

Nothing here has this name. Check the spelling, whether the variable ended with its block, and whether the package is in `faro.toml`.

Wrong:

```faro
fn main() {
    let count = 1
    let next = cuont + 1
}
```

Right:

```faro
fn main() {
    let count = 1
    let next = count + 1
}
```

## E_UNIQUE_IN_NON_UNIQUE

A struct with a `unique` value in a field is one itself, and has to say so: `unique struct`. `Shared`, `Map`, `Signal`, `Atomic`, `Mutex` and `SpinLock` hand out copies of what they hold, so no unique value can go there; `Vec`, `Store`, `Option` and tuples can have one.

Wrong:

```faro
unique struct Door { id: i64 }

struct House { door: Door }

fn main() { }
```

Right:

```faro
unique struct Door { id: i64 }

unique struct House { door: Door }

fn main() { }
```

## E_UNIQUE_NOT_CONSUMED

A `unique` value stands for something that must be given back, such as a lock or a file. Every way out of the function passes it to someone with `take`. That is true for a list, an `Option` or a tuple with such a value in it too: `for x in xs` and `match` take them apart.

The error also comes where a unique value would vanish without a trace: `make()` as a statement, `let _ = make()`, `Some(_)` in a pattern, or `x = make()` while `x` still has one.

Wrong:

```faro
unique struct Door { id: i64 }
impl Door { fn close(take self) { } }

fn main() {
    let d = Door(id: 1)
}
```

Right:

```faro
unique struct Door { id: i64 }
impl Door { fn close(take self) { } }

fn main() {
    let d = Door(id: 1)
    d.close()
}
```

## E_UNKNOWN_FIELD

The struct has no field of this name.

Wrong:

```faro
struct P { width: i64 }

fn f(p: P) -> i64 { return p.widht }

fn main() { }
```

Right:

```faro
struct P { width: i64 }

fn f(p: P) -> i64 { return p.width }

fn main() { }
```

## E_UNKNOWN_METHOD

The type has no method or function of this name. [docs/std-api.md](../docs/std-api.md) and `faroc doc` list what there is.

Wrong:

```faro
fn main() uses [Alloc] {
    let v = [1, 2]
    let n = v.length()
}
```

Right:

```faro
fn main() uses [Alloc] {
    let v = [1, 2]
    let n = v.len()
}
```

## E_UNKNOWN_TRAIT

`impl X for Type` needs a trait or capability `X`.

Wrong:

```faro
struct A { x: i64 }
impl Sizes for A { fn size(self) -> i64 { return self.x } }

fn main() { }
```

Right:

```faro
trait Sizes { fn size(self) -> i64 }
struct A { x: i64 }
impl Sizes for A { fn size(self) -> i64 { return self.x } }

fn main() { }
```

## E_UNKNOWN_TYPE

There is no type of this name. The numbers are `i8` to `i64`, `u8` to `u64`, `isize`, `usize`, `f32` and `f64`.

Wrong:

```faro
fn f(n: int) { }

fn main() { }
```

Right:

```faro
fn f(n: i64) { }

fn main() { }
```

## E_UNKNOWN_VARIANT

The enum has no variant of this name.

Wrong:

```faro
enum Light { Red, Green }

fn main() {
    let l = Light.Gren
}
```

Right:

```faro
enum Light { Red, Green }

fn main() {
    let l = Light.Green
}
```

## E_UNREACHABLE_ARM

An arm of a `match` never runs, because the arms before it take all of its values: it repeats a pattern, or stands after `_`. A last `_` may stand after arms that take everything already.

Wrong:

```faro
fn name(n: i64) -> str {
    return match n {
        1 => "one",
        _ => "many",
        2 => "two",
    }
}

fn main() { println(name(2)) }
```

Right:

```faro
fn name(n: i64) -> str {
    return match n {
        1 => "one",
        2 => "two",
        _ => "many",
    }
}

fn main() { println(name(2)) }
```

## E_UNSAFE_REQUIRED

Raw memory, hardware registers and C functions can break what the compiler promises. The call stands in `unsafe { ... }`, which `faroc audit` lists.

Wrong:

```faro
fn poke(at: usize) uses [Hardware] {
    Hardware.mmio_write_u32(at, 1)
}

fn main() { }
```

Right:

```faro
fn poke(at: usize) uses [Hardware] {
    unsafe { Hardware.mmio_write_u32(at, 1) }
}

fn main() { }
```

## E_UNUSED_VALUE

A statement gives a value that nothing uses. If it is a `Result`, nobody sees whether the call failed: use `?`, `match`, or `let _ = ...` to say that it does not matter. Otherwise the statement does nothing, like `x == 5` for `x = 5`.

Wrong:

```faro
fn save(n: i64) -> Result<(), str> {
    return if n > 0 { Ok(()) } else { Err("nothing to save") }
}

fn main() {
    save(0)
}
```

Right:

```faro
fn save(n: i64) -> Result<(), str> {
    return if n > 0 { Ok(()) } else { Err("nothing to save") }
}

fn main() {
    match save(0) {
        Ok(_) => println("saved"),
        Err(why) => println(why),
    }
}
```

## E_USE_AFTER_MOVE

`take` gave the `unique` value away, so it is no longer here.

The error also comes where a value is not this function's to give: a parameter without `take`, an element of a list (`pop` and `take_at` take one out), or a variable from around a closure. A function may give away what it got as `inout`, or a field of it, if it puts a new value there before it ends.

Wrong:

```faro
unique struct Door { id: i64 }
impl Door { fn close(take self) { } }

fn main() {
    let d = Door(id: 1)
    d.close()
    d.close()
}
```

Right:

```faro
unique struct Door { id: i64 }
impl Door { fn close(take self) { } }

fn main() {
    let d = Door(id: 1)
    d.close()
}
```

## E_VIEW_ESCAPE

A view type looks at memory that belongs to someone else. Only a `view struct` can hold one; other types own what they hold.

Wrong:

```faro
view struct Word { text: str }
struct Page { first: Word }

fn main() { }
```

Right:

```faro
view struct Word { text: str }
view struct Page { first: Word }

fn main() { }
```

## W_NO_LABEL

A text field, a text area, a slider or a list of options of `std/ui` stands in a window without a name. A person who sees the window may guess what it is for; a screen reader has nothing to say.

Wrong:

```faro
fn page() -> View uses [Alloc] {
    return column([text("Your name"), text_field("", |_| {})])
}

fn main() { }
```

Right:

```faro
fn page() -> View uses [Alloc] {
    return column([text("Your name"), text_field("", |_| {}).label("Your name")])
}

fn main() { }
```

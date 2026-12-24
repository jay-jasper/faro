# Learn Faro

This tour takes about half an hour. Every program on this page is complete: open it in the [playground](../tools/site/README.md) and change it there, or save it as `app.faro` and start it with `faroc run app.faro`. The text under a program is what it prints.

You should have written a few programs in some language before. Which one does not matter.

## Say hello

```faro
fn main() uses [Io] {
    println("Hello, Faro")
}
```

```text
Hello, Faro
```

A program starts in `main`. `println` writes a line.

The part to look at is `uses [Io]`. It says what a function does to the world outside, and writing to the console is one of those things. `main` may do everything, so it does not have to say so. A function that other files can call, which is what `pub` means, has to:

```faro
pub fn greet(name: str) {
    println(name)
}

fn main() {
    greet("Ada")
}
```

```text
E_MISSING_CAP
```

Write `pub fn greet(name: str) uses [Io] {` and it compiles. So you can read the first line of a function and know what it cannot do. We come back to this in [What a function may do](#what-a-function-may-do).

## Values and functions

```faro
fn area(width: i64, height: i64) -> i64 {
    return width * height
}

fn main() uses [Alloc, Io] {
    let width = 6
    let mut height = 7
    height = height + 1
    println(area(width, height).to_string().as_str())
}
```

```text
48
```

`let` gives a value a name for good. Only `let mut` can change later.

Numbers have a size: `i64` is a whole number of 64 bits, and there are `i8` to `i64`, `u8` to `u64` without a sign, `usize` for lengths and positions, and `f32` and `f64` with a fraction. Faro never turns one into another behind your back. You write `i64.from_usize(n)`.

`to_string()` makes text, which needs memory, and the name for that is `Alloc`.

A number that gets too big stops the program instead of wrapping around to a wrong value:

```faro
fn main() uses [Alloc, Io] {
    let mut n = 1
    while true {
        n = n * 10
        if n > 1000000000000000000 { println("the next step does not fit") }
    }
}
```

```text
trap
```

## Text

```faro
fn greeting(name: str, times: i64) -> String uses [Alloc] {
    let mut out = StringBuilder.new()
    for i in 0..times {
        if i > 0 { out.push_str(", ") }
        out.push_str("hello ")
        out.push_str(name)
    }
    return out.finish()
}

fn main() uses [Alloc, Io] {
    let line = greeting("Ada", 2)
    println(line.as_str())
    println(line.len().to_string().as_str())
    println(line.as_str().slice(0, 5))
    println(String.fmt("{} has {} letters", ["Ada".to_string(), 3.to_string()]).as_str())
}
```

```text
hello Ada, hello Ada
20
hello
Ada has 3 letters
```

A `String` is text that your program made. A `str` is a view of text that is somewhere already, so functions that only read take a `str`, and `as_str()` gives them one. A `StringBuilder` puts long text together without copying it again and again.

`0..times` counts from 0 up to and without `times`.

## Structs and methods

```faro
struct Account {
    owner: String,
    cents: i64,
}

impl Account {
    fn text(self) -> String uses [Alloc] {
        return String.concat([self.owner.as_str(), ": ", self.cents.to_string().as_str()])
    }

    fn deposit(inout self, cents: i64) {
        self.cents = self.cents + cents
    }
}

fn main() uses [Alloc, Io] {
    let mut a = Account(owner: "Ada".to_string(), cents: 100)
    let before = a
    a.deposit(50)
    println(a.text().as_str())
    println(before.text().as_str())
}
```

```text
Ada: 150
Ada: 100
```

You make a struct by naming its fields. A method that changes its value says `inout self`; one that says `self` can only read it.

Look at `before`. It is a value of its own, and nothing that happens to `a` can reach it. This holds for everything in Faro, for lists and maps too. The copy costs nothing until one of the two changes.

## Changing what the caller has

A function gets values, so it cannot change your variables, unless both sides say `inout`:

```faro
fn double_all(inout xs: Vec<i64>) {
    for inout x in xs {
        x = x * 2
    }
}

fn main() uses [Alloc, Io] {
    let mut xs = [1, 2, 3]
    double_all(inout xs)
    for x in xs {
        println(x.to_string().as_str())
    }
}
```

```text
2
4
6
```

When you read a call, the word `inout` shows you which arguments may be different afterwards.

## Lists

```faro
fn sort(inout xs: Vec<i64>) {
    let mut i: usize = 1
    while i < xs.len() {
        let mut j = i
        while j > 0 && xs[j - 1] > xs[j] {
            xs.swap(j - 1, j)
            j = j - 1
        }
        i = i + 1
    }
}

fn main() uses [Alloc, Io] {
    let mut xs: Vec<i64> = Vec.new()
    for n in [5, 3, 8, 1] {
        xs.push(n)
    }
    sort(inout xs)
    println(xs[0].to_string().as_str())
    match xs.pop() {
        Some(last) => println(last.to_string().as_str()),
        None => println("the list is empty"),
    }
    println(xs.len().to_string().as_str())
}
```

```text
1
8
3
```

`Vec<i64>` is a list of `i64`. `push`, `pop`, `swap`, `len` and `xs[i]` do what you expect, and an index that is not there stops the program.

`pop` cannot always give you something, so its result is an `Option`: `Some` value or `None`. There is no null in Faro. You have to look before you get the value, and `match` is how you look.

## One of several things

```faro
enum Shape {
    Circle(f64),
    Rect(f64, f64),
}

fn area(s: Shape) -> f64 {
    match s {
        Shape.Circle(r) => return 3.14159 * r * r,
        Shape.Rect(w, h) => return w * h,
    }
}

fn main() uses [Alloc, Io] {
    for s in [Shape.Circle(1.0), Shape.Rect(2.0, 3.5)] {
        println(area(s).to_string().as_str())
    }
}
```

```text
3.14159
7
```

An `enum` value is one of its variants, each with values of its own. `match` has to handle all of them. Add `Square(f64)` to `Shape` and the compiler tells you that `area` does not know about it yet.

## Maps

```faro
fn count(words: Vec<String>) -> Map<String, i64> uses [Alloc] {
    let mut seen: Map<String, i64> = Map.new()
    for w in words {
        let n = match seen.get(w) {
            Some(n) => n,
            None => 0,
        }
        let _ = seen.insert(w, n + 1)
    }
    return seen
}

fn main() uses [Alloc, Io] {
    let seen = count(["sea".to_string(), "light".to_string(), "sea".to_string()])
    println(seen.len().to_string().as_str())
    match seen.get("sea") {
        Some(n) => println(n.to_string().as_str()),
        None => println("no sea"),
    }
    for (word, n) in seen {
        println(String.concat([word.as_str(), ": ", n.to_string().as_str()]).as_str())
    }
}
```

```text
2
2
sea: 2
light: 1
```

`insert` answers whether the key is new. `let _ =` says that you do not need an answer. A loop goes over the entries in the order in which their keys came. After a `remove`, the last entry has the place of the one that left. `seen.keys()` and `seen.values()` give lists.

## When something can fail

```faro
fn parse_age(text: str) -> Result<i64, String> uses [Alloc] {
    match text.parse_i64() {
        Some(n) => {
            if n < 0 { return Err("an age is not negative".to_string()) }
            return Ok(n)
        },
        None => return Err(String.concat(["'", text, "' is not a number"])),
    }
}

fn years_between(a: str, b: str) -> Result<i64, String> uses [Alloc] {
    let x = parse_age(a)?
    let y = parse_age(b)?
    return Ok(if x > y { x - y } else { y - x })
}

fn show(r: Result<i64, String>) uses [Alloc, Io] {
    match r {
        Ok(n) => println(n.to_string().as_str()),
        Err(why) => println(why.as_str()),
    }
}

fn main() uses [Alloc, Io] {
    show(years_between("36", "12"))
    show(years_between("36", "twelve"))
}
```

```text
24
'twelve' is not a number
```

A function that can fail returns a `Result`: `Ok` with a value or `Err` with the reason. The `?` after a call takes the value out, or returns the error to your own caller. There are no exceptions, so every place where a function can end early is visible.

## What a function may do

```faro
pub fn total(prices: Vec<i64>) -> i64 {
    let mut sum = 0
    for p in prices { sum = sum + p }
    return sum
}

pub fn report(prices: Vec<i64>) uses [Alloc, Io] {
    println(total(prices).to_string().as_str())
}

fn main() uses [Alloc, Io] {
    report([120, 80, 45])
}
```

```text
245
```

`total` has no `uses`, so it can only calculate. It cannot read a file, open a connection, look at the clock or print. The compiler checks this through every call: what a function calls, it has to declare too. For a function without `pub` it works out the list by itself, so there you may leave it out.

The names you will meet most are `Alloc` for memory, `Io` for the console, `Fs` for files, `Net` for the network, `Clock`, `Rand`, `Env` and `Process`. When a change to a program adds one of them somewhere, you see it in the diff. `faroc audit` lists them for a whole package.

## Promises that are checked

```faro
fn withdraw(balance: i64, amount: i64) -> i64
contract {
    require amount >= 0 && amount <= balance
    ensure result >= 0 && result <= balance
} {
    return balance - amount
}

fn main() uses [Alloc, Io] {
    println(withdraw(100, 30).to_string().as_str())
    println(withdraw(100, 130).to_string().as_str())
}
```

```text
70
trap
```

`require` is what the caller has to keep, `ensure` what the function gives in return. Both are checked while the program runs, and the second call breaks its promise, so the program stops there.

On your own computer `faroc verify app.faro` goes further. It proves with the solver Z3 that `ensure` holds for every input that `require` lets in, not only for those that you tried, and shows you an input where it does not.

## Work with any type

```faro
struct Pair<A, B> {
    first: A,
    second: B,
}

fn swap<A, B>(p: Pair<A, B>) -> Pair<B, A> {
    return Pair(first: p.second, second: p.first)
}

fn main() uses [Alloc, Io] {
    let p = swap(Pair(first: 7, second: "seven".to_string()))
    println(p.first.as_str())
    println(p.second.to_string().as_str())
}
```

```text
seven
7
```

`A` and `B` stand for any types. The compiler makes a copy of the code for each pair that you use, so this costs nothing while the program runs.

## Go on from here

The playground runs one file, without files, network or closures. The rest needs Faro on your computer. In a copy of the repository:

```bash
make install PREFIX="$HOME/.local"
faroc init hello
cd hello
faroc run src/main.faro
faroc test .
```

- The [guide](guide.md) has everything that this tour left out: closures, traits, packages, tests, tasks and threads, HTTP servers, C libraries and programs without an operating system.
- The [standard library](std-api.md) lists every function with what it uses.
- An editor with `faroc lsp` shows errors, types and missing `uses` while you type. The guide says how to [set it up](guide.md#8-editor-setup-faroc-lsp).

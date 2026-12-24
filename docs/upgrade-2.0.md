# From Faro 1.0 to 2.0

`faroc check` lists everything that has to change in a package, all at once, with file and line. In an editor with `faroc lsp`, a missing capability is one click. This page says what the errors mean.

## Say what a function uses

Most changes will be this one. In 1.0 a `pub` function without `uses` could still print, or write a file through another function. Now `uses` covers everything that a function and its callees do, with `println` and memory from the heap (`Alloc`) among it. The error is `E_MISSING_CAP`.

```faro
pub fn label(n: i64) -> String {
    return n.to_string()
}

fn main() {
    println(label(3).as_str())
}
```

```text
E_MISSING_CAP
```

Add what the error names:

```faro
pub fn label(n: i64) -> String uses [Alloc] {
    return n.to_string()
}

fn main() {
    println(label(3).as_str())
}
```

```text
3
```

Private functions can leave `uses` out, and get it from their bodies. If a dependency has `allow_caps` in your `faro.toml`, that limit now sees what its private functions do, and can refuse a package that passed before (`E_CAP_FIREWALL`).

Three names are new in `uses`: `Global` for a static with an `Atomic`, `SpinLock` or `Mutex`, `RawMem` for `static mut` and raw pointers, and `Ffi` for calling C. The last two also need `unsafe { ... }`.

## `let mut` for everything that changes

In 1.0 `let` refused only `x = ...`. Now it also covers fields, elements, `inout` arguments and methods that change the value. The error is `E_IMMUTABLE_ASSIGN`.

```faro
fn main() uses [Alloc] {
    let xs: Vec<i64> = []
    xs.push(1)
}
```

```text
E_IMMUTABLE_ASSIGN
```

Write `let mut`, which editors offer as an edit:

```faro
fn main() {
    let mut xs: Vec<i64> = []
    xs.push(1)
    println(xs.len().to_string().as_str())
}
```

```text
1
```

A closure that changes a variable around it gets `E_CLOSURE_WRITE`. In 1.0 such a change was lost. Give the new value back as the result of the closure.

## A `Result` that nobody looks at

A call that gives a `Result` cannot stand alone any more (`E_UNUSED_VALUE`), since its error would be lost. Use `?` or `match`, or write `let _ = save()` if it does not matter.

## Numbers that do not fit

`+`, `-`, `*` and unary `-` stop the program when the result does not fit its type, for signed and unsigned types, and so do a division by zero and a shift by too many bits. In 1.0 they wrapped, or did something undefined. Hashes and random numbers that need to wrap say so:

```faro
fn hash(text: str) -> u32 {
    let mut h: u32 = 2166136261
    for b in text.bytes() {
        h = u32.wrapping_mul(h ^ u32.from_u8(b), 16777619)
    }
    return h
}

fn main() {
    println(hash("faro").to_string().as_str())
}
```

```text
4220528147
```

## What is not `pub` stays inside

Functions, methods and fields without `pub` cannot be reached from another package (`E_PRIVATE`). Another package can read a `pub` field, but only the package that defines a struct can change it (`E_READONLY_FIELD`). Give the struct a method for the change.

## `unique` values are followed everywhere

The compiler used to lose sight of a `unique` value in a list, an `Option`, a field, a pattern or a closure. Now it reports every one that is consumed twice or never. Three things to change:

- A parameter without `take` only looks at the value. Write `take` where the function consumes it; callers that pass a value to a plain parameter still have to consume it.
- A struct with a `unique` field is a `unique struct`.
- `for d in list { d.close() }` ends a list of unique values, and `match` an `Option`. Neither may just be forgotten.

## Types are checked before C

1.0 let many wrong programs through to the C compiler. The errors now come from `faroc`, and `build`, `run`, `test`, `bench`, `emit-c` and `verify` refuse a program that `check` refuses. A common one is an operation on two integers of different types (`E_TYPE_MISMATCH`). Convert one of them, for example with `i64.from_u32(n)`.

## The library and the C side

- `base64_decode` and `base64url_decode_str` refuse text that the matching encoder would not have written. They used to accept several texts for the same bytes.
- `@export("C")` gives a C function the name of the Faro function. It was `C`.
- The generated C and the runtime need GCC or Clang, and the header `runtime/faro_arith.h` beside `faro_rt.h`.
- The runtime and the std packages refuse inputs that are very large or nested very deep.

The [changelog](../CHANGELOG.md) has the full list, with what is new.

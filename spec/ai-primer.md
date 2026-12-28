# Faro Language Primer (`faroc spec --ai`)

Faro is a memory-safe, zero-GC, zero-lifetime-annotation systems-to-application language. One canonical way to write every construct. No macros, no `null`, no implicit conversions.

`faroc check` prints errors as JSON with a `code`, and in `verified_patches` the edits that mend them. `faroc explain <code>` shows a wrong and a right example.

## 1. Reserved Keywords (41)

- Declarations: `mod` `pub` `use` `fn` `struct` `enum` `trait` `impl` `type` `const` `static` `extern` `cap`
- Bindings & Value Forms: `let` `mut` `self` `inout` `take` `unique` `view` `unsafe`
- Control Flow & Concurrency: `if` `else` `match` `for` `in` `while` `return` `break` `continue` `fail` `await`
- Capabilities, Contracts & Comptime: `uses` `with` `contract` `require` `ensure` `onfail` `invariant` `decreases` `comptime`

Primitives: `u8` `u16` `u32` `u64` `usize` `i8` `i16` `i32` `i64` `isize` `f32` `f64` `bool` `char` `Never`, `static str`, `str`, `String`.
Literals: `true`, `false`, `123`, `0xff`, `"utf8"`, `'a'`.
Generics: `fn f<T: Show, const N: usize>(xs: [T; N])`; a trait's `type Item` is `Self.Item` inside and `S.Item` for `S: Trait`; an `impl` sets it with `type Item = i64`.

Built-in generics: `Option<T>`, `Shared<T>`, `Slice<T>`, `MutSlice<T>`, `Ref<T>`, `MutRef<T>`, `Vec<T>`, `Map<K, V>`, `Store<T>`, `Handle<T>`, `Signal<T>`, `Mmio<T>`, `Volatile<T>`, `Atomic<T>`, `Ptr<T>`, `MutPtr<T>`.
Predeclared names (cannot be shadowed): `old`, `forall`, `exists`, `result`, `err`, `Self`, `size_of`, `align_of`, `Some`, `None`, `Ok`, `Err`, `assert`.
Closed attributes: `@packed`, `@align(N)`, `@repr(C)`, `@section("...")`, `@export("C")`, `@interrupt`, `@panic_handler`, `@verify`, `@total`, `@test`.

## 2. Syntax Rules (LL(1) Canonical Core)

- **Statements** end at newlines (or `;` on one line). No trailing semicolons needed.
- **Dot everywhere**: module paths, static methods, and enum variants all use `.` (never `::`): `Vec.new()`, `LedgerErr.Frozen`, `use std.io`.
- **Struct construction** uses call syntax with named args (never `{}`): `Account(id: 1, balance: 0)`.
- **No turbofish in expressions**: annotate the binding instead: `let v: Vec<u8> = Vec.new()`.
- **No implicit numeric conversion**: call `u64.from_u32(x)`. Integer/string literals type-check by expected type.
- **No string `+`**: use `f"x={n}"` (`{{` is a brace) or `String.concat([a, b])`. `r"\d"` has no escapes, `"""` text has several lines.
- **Patterns**: `1 | 3`, `1..=5`, `n if n > 2`, `P(x, y: 0)`, `P(x, ..)`, `Some(1 | 2)`. Ranges count for exhaustiveness; an arm with `if` does not.
- **`x.to_string()`** works on every value but `unique` ones: `Point(x: 1, y: 2)`. `main() -> Result<(), E>` prints its error and exits with 1.
- **Traits** can write methods themselves; `Self` is the type of the `impl`. Operators of own types: `impl Add for P { fn add(self, other: Self) -> Self { ... } }`, also `Sub` `Mul` `Div` `Rem` `Neg`, `Eq` (`eq -> bool`), `Ord` (`cmp -> i64`, below 0 is less). Types can contain themselves without a box: `enum E { Num(i64), Add(E, E) }`.
- **Function types as return types**: parenthesize if returning a `fn` type: `-> (fn(u32) -> u32)`.
- **Closed `pub` fields**: `pub` struct fields are read-only outside their package; other packages change them through methods. What has no `pub` can be used in the whole package.
- **Explicit `pub` signatures**: `pub` items must declare full types, error sets, and `uses`. Private `fn`s declare param/return types and **omit** `uses` (inferred).
- **Empty values need a type**: `let v: Vec<i64> = Vec.new()`, `let x: Option<i64> = None` (`E_CANNOT_INFER`).
- **A body ends with `return`**: the last expression of a function is not its result (`E_MISSING_RETURN`). Closures and `match` arms give their last value.

## 3. Value Forms & Copy / Move Rules

| Form | Types | Copy / Move Rule |
| :--- | :--- | :--- |
| `trivial` | scalars, `static str`, `Handle<T>`, `Signal<T>`, structs/enums of trivial fields | Copied. |
| `shared` | `Shared<T>`, `String`, composites of trivial+shared | Copied by counting: both share the memory. |
| `owned` | `Vec<T>`, `Map<K, V>`, `Store<T>`, composites containing them | `let b = a` keeps both usable. They share the memory until one of them changes; then that one gets its own. No `.clone()`. |
| `unique` | `unique struct` | Never copied. **Must** be given away exactly once on every normal way out (`E_UNIQUE_NOT_CONSUMED`), and not used after that (`E_USE_AFTER_MOVE`). On `fail`/`?` its `discard(take self)` is called. The same goes for a `Vec`, `Option`, enum or tuple with one inside: `for d in v { d.close() }`, `match o { Some(d) => d.close(), None => {} }`. |
| `view` | `view struct`, `str`, `Slice<T>` | Looks at memory of someone else. Copied freely. |

## 4. Parameter Conventions, Exclusivity & Views

- `x: T` (default): read-only borrow, zero copy, freezes caller binding during call.
- `inout x: T`: exclusive mutable borrow. **Caller MUST write `inout`** at the call site: `debit(inout acc, 100)`. Method receiver `inout self` requires a `let mut` receiver (no call-site keyword).
- `take x: T`: moves ownership into callee. **Caller does NOT write `take`.** Needed for `unique` values only.
- **Exclusivity**: never pass the same root place as `inout` alongside another borrow of that root (`swap(inout v[i], inout v[j])` is rejected; use `v.swap(i, j)`).
- **Built-in `for`**: `for x in xs` binds each element; `for (k, v) in map` each entry; `for inout x in xs` changes the elements in place; `for i in 0..n`. Own types: `for x in it` calls `next(inout self) -> Option<T>` until `None`.
- **After `in`** a list or `(a..b)` can have `.enumerate()`, `.rev()`, `.step(n)`, `.zip(ys)`: `for (i, x) in xs.enumerate()`, `for i in (0..n).rev()`. They make no list.
- **Labels**: `@rows for r in rows { for c in r { if c == 0 { continue @rows } } }`, also `break @rows`.
- **Maps**: `m[k] = v` sets, `m[k]` traps without the key (`m.get(k)` gives an `Option`). A value inside does not change in place: copy, change, put back.
- **Tuples**: `t.0`, `let (a, b): (u8, str) = t`. **Copy with other fields**: `P(..p, x: 3)`. A `fn` inside a `fn` sees no variables around it.

### Views (Zero Lifetime Annotations)

- Views **may** be locals, parameters, results, and fields of a `view struct`.
- A non-`view` struct or a `static` cannot hold one (`E_VIEW_ESCAPE`): store a `String` or a `Vec<T>` there.
- `static str` and `static Slice<T>` lie in the program itself and are storable anywhere (`static str` coerces to `str`).
- A method with `inout self` may return a view of the text that the struct looks at, and callers keep it while they go on:

```faro
pub view struct Lexer {
    src: str,
    pos: usize,
}

impl Lexer {
    pub fn next_word(inout self) -> Option<str> {
        let start = self.pos
        while self.pos < self.src.len() && self.src.byte_at(self.pos) != 0x20 {
            self.pos = self.pos + 1
        }
        if self.pos == start { return None }
        return Some(self.src.slice(start, self.pos))
    }
}
```

## 5. Shared Data, Graphs & UI State

- `Shared<T>`: `Shared.new(v)`, `s.get().field`, `Shared.update(s, |inout v| { ... })`, which gives the new value.
- **Mutable graphs & cycles**: use `Store<T>` + `Handle<T>`, which is a number and copied freely. `store.get(h)` returns an `Option`; so does `store.get_mut(h)`, and a change to its value changes the store.
- **UI reactive state**: `Signal<T>` is accessed via `Ui.read(sig)`, `Ui.try_read(sig)`, `Ui.set(sig, v)`, `Ui.update(sig, |v| ...)`.
- **Closures** have their own copy of what they use, and need `Alloc` if they use anything. They cannot change variables around them (`E_CLOSURE_WRITE`); tasks can (section 7).

## 6. Capabilities (`cap` / `uses` / `with`)

- **Structural** (`Alloc`, `Async`): **never encapsulated** by `with`; must propagate up `uses [...]`.
- **Environment** (`Clock`, `Fs`, `Net`, `Ui`, `Global`, user `cap`): encapsulated via `with { Cap: impl_val } { ... }` (or `with { Cap: inout v }` if any op takes `inout self`).
- **Privileged** (`Hardware`, `RawMem`, `Ffi`): encapsulable via `with`, and raw operations also require `unsafe { ... }`.
- `pub fn` without `uses` is **pure** (no external effects).
- Capability polymorphism: `pub fn map<T, U, cap C>(xs: Slice<T>, f: fn(T) -> U uses [C]) -> Vec<U> uses [Alloc, C]`.
- Capability alias: `pub cap Backend = [Alloc, Async, Db]`.
- Entry roots: `main` gets `[Alloc, Async, Clock, Fs, Net, Ui, Global, RawMem, Ffi]`; `@test` gets `[Alloc, Async, Global, Hardware, Ui]` (simulated `Hardware`/`Ui` test roots; bind other fakes with `with`); bare-metal `@export`/`@interrupt`/`@panic_handler` get `[Hardware, Global, RawMem, Ffi]`.

## 7. Errors, Contracts & Async

- **Error sets**: `-> T ! E1 | E2` (enums only). Return value with `return v`, error with `fail e`.
- `opt?` returns `None` from a function that returns an `Option`. `opt.ok_or(err)?` (`std/core`) turns it into an error.
- `?` propagates only when callee's error set is a **subset** of caller's (no implicit conversion). Handle exhaustively with `match r { Ok(v) => ..., Err(E1.A) => ... }`.
- **Traps/panics** (overflow, div-by-zero, OOB, too deep recursion, contract violation, `assert`): unrecoverable abort (`@panic_handler` on bare metal).
- **Contracts**: `contract { require ... ensure ... onfail ... }` before function body; `invariant ...` in `struct`; `invariant ... decreases ...` on `while`; `invariant` on `for i in a..b`. Contract expressions must be pure; `old(e)` requires implicitly copyable `e`.
- **Async**: no `async` keyword; functions with `uses [Async]` must be called with immediate `.await` (futures are not first-class values) or spawned inside `task.scope(|s| { s.spawn(|| { a = f().await }) }).await`. A task hands its result back by assigning to a variable around the scope. `s.spawn_parallel` uses another thread.

```faro
pub enum ParseErr { Empty, BadDigit }

pub fn parse_first(input: str) -> u64 ! ParseErr
contract {
    require !input.is_empty()
} {
    if input.len() == 0 { fail ParseErr.Empty }
    return match input.parse_u64() {
        Some(n) => n,
        None => fail ParseErr.BadDigit,
    }
}
```

### AI Verification Integrity Rules (Rattle Guardrail)

- Never weaken or delete `ensure`, `decreases`, or `@total`, never strengthen `require` to exclude valid callers, and never expand `uses [...]` to make `faroc verify` or tests pass.
- `faroc test --verify` runs contracts on random inputs and lists wrong versions of the code that nothing notices; strengthen `ensure` there.
- Verify contract preservation with `faroc audit --baseline <old> <new>` or MCP tool `faro_audit_diff`.

## 8. Rust "False Friends" Quick Table

| Don't write (Rust) | Write (Faro) |
| :--- | :--- |
| `&x`, `&mut x` | `x` (default read borrow) / `inout x` (param AND call site) |
| `'a`, `&'a T` | delete lifetimes; use `view struct` / `str` / `Slice<T>` |
| `x.clone()` | `x` (copied when one of the two changes) |
| `Result<T, E>`, `return Err(e)` | `T ! E`, `fail e` |
| `Foo { a: 1 }` | `Foo(a: 1)` |
| `x.unwrap()`, `if let Some(v) = x` | `match x { Some(v) => ..., None => ... }` |
| `v.iter()`, `loop`, `a += 1` | `for x in v`, `while true`, `a = a + 1` |
| `Type::method()`, `Enum::Var` | `Type.method()`, `Enum.Var` |
| `Vec::<u8>::new()` | `let v: Vec<u8> = Vec.new()` |
| `format!()`, `vec![]`, `println!()` | no macros: `f"{n}"`, `[a, b]`, `println(s)` |
| `a + b` (strings) | `String.concat(a, b)` or `String.concat([a, b, c])` |
| `async fn f()` | `fn f() uses [Async]` + immediate `.await` |
| `x as u64` | `u64.from_u32(x)` |
| `impl Trait` / `dyn Trait` | generics `<T: Bound>` / `enum` or `cap` |

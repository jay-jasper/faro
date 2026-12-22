# Faro Language Primer (`faro spec --ai`)

Faro is a memory-safe, zero-GC, zero-lifetime-annotation systems-to-application language. One canonical way to write every construct. No macros, no operator overloading, no `null`, no implicit conversions.

## 1. Reserved Keywords (41)

- Declarations: `mod` `pub` `use` `fn` `struct` `enum` `trait` `impl` `type` `const` `static` `extern` `cap`
- Bindings & Value Forms: `let` `mut` `self` `inout` `take` `unique` `view` `unsafe`
- Control Flow & Concurrency: `if` `else` `match` `for` `in` `while` `return` `break` `continue` `fail` `await`
- Capabilities, Contracts & Comptime: `uses` `with` `contract` `require` `ensure` `onfail` `invariant` `decreases` `comptime`

Primitives: `u8` `u16` `u32` `u64` `usize` `i8` `i16` `i32` `i64` `isize` `f32` `f64` `bool` `char` `Never`, `static str`, `str`, `String`.
Literals: `true`, `false`, `123`, `0xff`, `"utf8"`, `'a'`.
Built-in generics: `Option<T>`, `Shared<T>`, `Slice<T>`, `MutSlice<T>`, `Ref<T>`, `MutRef<T>`, `Vec<T>`, `Map<K, V>`, `Store<T>`, `Handle<T>`, `Signal<T>`, `Mmio<T>`, `Volatile<T>`, `Atomic<T>`, `Ptr<T>`, `MutPtr<T>`.
Predeclared names (cannot be shadowed): `old`, `forall`, `exists`, `result`, `err`, `Self`, `size_of`, `align_of`, `Some`, `None`, `Ok`, `Err`, `assert`.
Closed attributes: `@packed`, `@align(N)`, `@repr(C)`, `@section("...")`, `@export("C")`, `@interrupt`, `@panic_handler`, `@verify`, `@total`, `@test`.

## 2. Syntax Rules (LL(1) Canonical Core)

- **Statements** end at newlines (or `;` on one line). No trailing semicolons needed.
- **Dot everywhere**: module paths, static methods, and enum variants all use `.` (never `::`): `Vec.new()`, `LedgerErr.Frozen`, `use std.io`.
- **Struct construction** uses call syntax with named args (never `{}`): `Account(id: 1, balance: 0)`.
- **No turbofish in expressions**: annotate the binding instead: `let v: Vec<u8> = Vec.new()`.
- **No implicit numeric conversion**: call `u64.from_u32(x)`. Integer/string literals type-check by expected type.
- **No string `+`**: use `String.fmt("x={}", [n.to_string()])` or `String.concat([a, b])`.
- **Function types as return types**: parenthesize if returning a `fn` type: `-> (fn(u32) -> u32)`.
- **Closed `pub` fields**: `pub` struct fields are read-only outside their defining module; cross-module mutation must go through methods.
- **Explicit `pub` signatures**: `pub` items must declare full types, error sets, and `uses`. Private `fn`s declare param/return types and **omit** `uses` (inferred per module).

## 3. Value Forms & Copy / Move Rules

| Form | Types | Copy / Move Rule |
| :--- | :--- | :--- |
| `trivial` | scalars, `static str`, `Handle<T>`, `Signal<T>`, structs/enums of trivial fields | Implicit bitwise copy (always free). |
| `shared` | `Shared<T>`, `String`, composites of trivial+shared | Implicit copy = RC +1. **Allowed only when `Alloc` is available.** Without `Alloc`, read-only borrow only. |
| `owned` | `Vec<T>`, `Map<K, V>`, `Store<T>`, composites containing them | Never implicitly copied. Moved at last use; otherwise `E_USE_AFTER_MOVE`. Call `.copy()` explicitly (requires `Alloc`). |
| `unique` | `unique struct` (and structs/generics containing one) | Never copied. Path-sensitive linear: **must** be consumed on normal exit (`E_UNIQUE_NOT_CONSUMED`), auto-`discard`ed on `fail`/`?`/cancel. |
| `view` | `view struct`, `str`, `Slice<T>`, `MutSlice<T>`, `Ref<T>`, `MutRef<T>`, non-escaping closures | Second-class borrows. Read-only views copy freely; mutable views (`MutSlice`/`MutRef`) never copy. |

**Implicit copy NEVER allocates and NEVER deep-copies.**

## 4. Parameter Conventions, Exclusivity & Views

- `x: T` (default): read-only borrow, zero copy, freezes caller binding during call.
- `inout x: T`: exclusive mutable borrow. **Caller MUST write `inout`** at the call site: `debit(inout acc, 100)`. Method receiver `inout self` requires a `let mut` receiver (no call-site keyword).
- `take x: T`: moves ownership into callee. **Caller does NOT write `take`.**
- **Exclusivity**: never pass the same root place as `inout` alongside another borrow of that root (`swap(inout v[i], inout v[j])` is rejected; use `v.swap(i, j)`).
- **Indexing non-copy elements**: `let x = v[i]` fails for `owned`/`unique` elements; use `v.at(i)` (view), `v[i].copy()`, or `v.take_at(i)`.
- **Built-in `for`**: `for x in xs` binds read-only views/copies; `for inout x in xs` binds exclusive mutable elements.

### Second-Class Views (Zero Lifetime Annotations)

- Views **may** be locals, parameters, fields of a `view struct`, captured by non-escaping closures, or live across `.await`.
- Views **may not** be stored in a non-`view` struct/enum (`E_VIEW_IN_NON_VIEW`), `Shared<T>`, `Vec<T>`, `Store<T>`, `static`, or escaping closures.
- Exception: `static str` and `static Slice<T>` are `trivial` and storable anywhere (`static str` coerces to `str`).
- **Content-Origin Derivation Rule** (when returning a view):
  1. A returned view derives from all borrowed arguments (`x` and `inout x`).
  2. If an argument is itself a `view` type, the returned view derives from that argument's **content origin**, NOT from the view variable itself (so a `view struct Lexer` can advance via `inout self` while callers keep previously yielded `Word` views!).
  3. Returning a reference to a `view` parameter's own storage is forbidden (`E_VIEW_SELF_REF`).
  4. Mutable views (`MutRef`/`MutSlice`) returned from `inout self` derive from `self` itself (at most one active mutable view).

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

- `Shared<T>` requires `T` to be **deeply immutable** (no `unique`, `view`, `Atomic`, or locks) — reference cycles are impossible. Update via `Shared.update(s, |inout v| ...)` (in-place when RC == 1).
- **Mutable graphs & cycles**: use `Store<T>` + `Handle<T>` (64-bit generational handle, `trivial`, `Sendable`). `store.get(h)` returns `Option<Ref<T>>`; `store.get_mut(h)` returns `Option<MutRef<T>>`.
- **UI reactive state**: `Signal<T>` is `trivial` (non-`Sendable`), accessed via `Ui.read(sig)`, `Ui.try_read(sig)`, `Ui.set(sig, v)`, `Ui.update(sig, |v| ...)`.
- **Escaping closures** (`take f: fn(...) uses [...]`) cannot capture borrows; captured `trivial`/`shared` values copy, `owned` values move at last use. Capabilities of a closure are resolved at its **call site**.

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
- `?` propagates only when callee's error set is a **subset** of caller's (no implicit conversion). Handle exhaustively with `match r { Ok(v) => ..., Err(E1.A) => ... }`.
- **Traps/panics** (overflow, div-by-zero, OOB, contract violation, `assert`): unrecoverable abort (`@panic_handler` on bare metal).
- **Contracts**: `contract { require ... ensure ... onfail ... }` before function body; `invariant ...` in `struct`; `invariant ... decreases ...` on `while`; `invariant` on `for i in a..b`. Contract expressions must be pure; `old(e)` requires implicitly copyable `e`.
- **Async**: no `async` keyword; functions with `uses [Async]` must be called with immediate `.await` (futures are not first-class values) or spawned inside `task.scope(|s| { ... }).await`.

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
- Verify contract preservation with `faroc audit --baseline <old> <new>` or MCP tool `faro_audit_diff`.

## 8. Rust "False Friends" Quick Table

| Don't write (Rust) | Write (Faro) |
| :--- | :--- |
| `&x`, `&mut x` | `x` (default read borrow) / `inout x` (param AND call site) |
| `'a`, `&'a T` | delete lifetimes; use `view struct` / `str` / `Slice<T>` |
| `x.clone()` | `x.copy()` (only for `owned`, needs `Alloc`) |
| `Result<T, E>`, `return Err(e)` | `T ! E`, `fail e` |
| `Foo { a: 1 }` | `Foo(a: 1)` |
| `Type::method()`, `Enum::Var` | `Type.method()`, `Enum.Var` |
| `Vec::<u8>::new()` | `let v: Vec<u8> = Vec.new()` |
| `format!()`, `vec![]`, `println!()` | no macros: `String.fmt(...)`, `Vec.new()` |
| `a + b` (strings) | `String.fmt("{}{}", [a, b])` or `String.concat([a, b])` |
| `async fn f()` | `fn f() uses [Async]` + immediate `.await` |
| `x as u64` | `u64.from_u32(x)` |
| `impl Trait` / `dyn Trait` | generics `<T: Bound>` / `enum` or `cap` |
